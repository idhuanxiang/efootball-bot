//! WGC/DXGI run independently of OCR, keeping a single newest frame.

use std::io;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vision_core::capture::GrabResult;

const ACTIVE_INTERVAL: Duration = Duration::from_millis(50);
const IDLE_INTERVAL: Duration = Duration::from_millis(300);
const IDLE_AFTER: Duration = Duration::from_secs(2);
const MAX_AGE: Duration = Duration::from_millis(150);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct State {
    latest: Option<(Instant, GrabResult)>,
    recycle: Vec<u8>,
    error: Option<io::Error>,
    cutoff: Option<Instant>,
    last_read: Option<Instant>,
    pending_read_until: Option<Instant>,
    active_interval: Option<Duration>,
    readback_counter: Option<Arc<std::sync::atomic::AtomicU64>>,
    stopped: bool,
}

type Shared = (Mutex<State>, Condvar);

pub(crate) struct LatestCapture {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

impl LatestCapture {
    pub(crate) fn open<F>(
        name: &str,
        open: impl FnOnce() -> io::Result<F> + Send + 'static,
    ) -> io::Result<Self>
    where
        F: FnMut(u32, Vec<u8>) -> io::Result<Option<GrabResult>>,
    {
        Self::open_filtered(name, false, move || {
            let mut capture = open()?;
            Ok(move |timeout, buffer, _| capture(timeout, buffer))
        })
    }

    pub(crate) fn open_on_demand<F>(
        name: &str,
        open: impl FnOnce() -> io::Result<F> + Send + 'static,
    ) -> io::Result<Self>
    where
        F: FnMut(u32, Vec<u8>, Option<Instant>) -> io::Result<Option<GrabResult>>,
    {
        Self::open_filtered(name, true, open)
    }

    fn open_filtered<F>(
        name: &str,
        demand_only: bool,
        open: impl FnOnce() -> io::Result<F> + Send + 'static,
    ) -> io::Result<Self>
    where
        F: FnMut(u32, Vec<u8>, Option<Instant>) -> io::Result<Option<GrabResult>>,
    {
        let state = State {
            last_read: Some(Instant::now()),
            ..State::default()
        };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let worker_shared = Arc::clone(&shared);
        let (ready, opened) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name(format!("v2-{name}-capture"))
            .spawn(move || {
                let mut capture = match open() {
                    Ok(capture) => capture,
                    Err(err) => {
                        let _ = ready.send(Err(err));
                        return;
                    }
                };
                if ready.send(Ok(())).is_err() {
                    return;
                }
                let (lock, changed) = &*worker_shared;
                let mut last_started: Option<Instant> = None;
                'capture: loop {
                    let (started, buffer, cutoff, timeout_ms) = {
                        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if state.stopped {
                                break 'capture;
                            }
                            let now = Instant::now();
                            let pending = state.pending_read_until.filter(|end| *end > now);
                            if demand_only && (pending.is_none() || state.latest.is_some() || state.error.is_some()) {
                                state = changed.wait(state).unwrap_or_else(|e| e.into_inner());
                                continue;
                            }
                            let idle = !demand_only && state.last_read
                                .is_none_or(|at| now.saturating_duration_since(at) >= IDLE_AFTER);
                            let interval = if idle {
                                IDLE_INTERVAL
                            } else {
                                state.active_interval.unwrap_or(ACTIVE_INTERVAL)
                            };
                            if let Some(wait) = last_started.and_then(|at| (at + interval).checked_duration_since(now))
                                .filter(|wait| !wait.is_zero())
                            {
                                let (next, _) = changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
                                state = next;
                                continue;
                            }
                            let timeout = if demand_only {
                                ACTIVE_INTERVAL.min(pending.unwrap().saturating_duration_since(now))
                            } else {
                                ACTIVE_INTERVAL
                            };
                            last_started = Some(now);
                            break (now, std::mem::take(&mut state.recycle), state.cutoff,
                                (timeout.as_millis() as u32).max(1));
                        }
                    };
                    let result = capture(timeout_ms, buffer, cutoff);
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if state.stopped {
                        break;
                    }
                    match result {
                        Ok(Some(frame)) => {
                            if let Some(counter) = &state.readback_counter {
                                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            let at = frame.captured_at.unwrap_or(started);
                            if state.cutoff.is_some_and(|cutoff| at < cutoff)
                                || state.latest.as_ref().is_some_and(|(latest, _)| at <= *latest)
                            {
                                state.recycle = frame.bgra;
                            } else {
                                if let Some((_, previous)) = state.latest.replace((at, frame)) {
                                    state.recycle = previous.bgra;
                                }
                                state.error = None;
                                changed.notify_all();
                            }
                        }
                        Err(err) => {
                            if let Some((_, previous)) = state.latest.take() {
                                state.recycle = previous.bgra;
                            }
                            state.error = Some(err);
                            changed.notify_all();
                        }
                        Ok(None) => {}
                    }
                }
            })?;
        // The handle must exist before returning on timeout so Drop stops a late startup.
        let capture = Self { shared, worker };
        opened.recv_timeout(STARTUP_TIMEOUT).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => io::Error::new(io::ErrorKind::TimedOut, "后台抓帧初始化超时"),
            mpsc::RecvTimeoutError::Disconnected => io::Error::other("后台抓帧线程初始化失败"),
        })??;
        Ok(capture)
    }

    pub(crate) fn next_frame(&self, timeout_ms: u32) -> io::Result<Option<GrabResult>> {
        let (lock, changed) = &*self.shared;
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.last_read = Some(Instant::now());
        state.pending_read_until = (timeout_ms > 0).then_some(deadline);
        changed.notify_all();
        loop {
            if let Some(err) = state.error.take() {
                state.pending_read_until = None;
                return Err(err);
            }
            if let Some((at, mut frame)) = state.latest.take() {
                let age = at.elapsed();
                if age <= MAX_AGE {
                    state.pending_read_until = None;
                    frame.dbg.push_str(&format!(" cache_age={}ms", age.as_millis()));
                    return Ok(Some(frame));
                }
                state.recycle = frame.bgra;
            }
            if self.worker.is_finished() {
                state.pending_read_until = None;
                return Err(io::Error::other("后台抓帧线程已退出"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                state.pending_read_until = None;
                return Ok(None);
            }
            let (next, _) = changed.wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn set_min_frame_interval(&self, interval: Duration) {
        let (lock, changed) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        let interval = Some(interval.max(ACTIVE_INTERVAL));
        if state.active_interval != interval {
            state.active_interval = interval;
            changed.notify_all();
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn set_readback_counter(&self, counter: Arc<std::sync::atomic::AtomicU64>) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).readback_counter = Some(counter);
    }

    pub(crate) fn discard_frames_before(&self, cutoff: Instant) {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.cutoff = Some(cutoff);
        if state.latest.as_ref().is_some_and(|(at, _)| *at < cutoff) {
            if let Some((_, frame)) = state.latest.take() {
                state.recycle = frame.bgra;
            }
        }
    }

    pub(crate) fn recycle(&self, buffer: Vec<u8>) {
        if buffer.capacity() > 0 {
            self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).recycle = buffer;
        }
    }
}

impl Drop for LatestCapture {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
        self.shared.1.notify_all();
        // Native drivers can stall. The owning thread releases its handles on exit.
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: u8, at: Instant) -> GrabResult {
        GrabResult {
            w: 1,
            h: 1,
            stride: 4,
            bgra: vec![value; 4],
            dbg: String::new(),
            captured_at: Some(at),
        }
    }

    #[test]
    fn keeps_only_the_latest_frame_while_consumer_is_busy() {
        let (produced, notices) = mpsc::channel();
        let capture = LatestCapture::open("test", move || {
            let mut number = 0;
            Ok(move |_, _| {
                number += 1;
                if number <= 4 {
                    produced.send(number).unwrap();
                }
                Ok((number <= 3).then(|| frame(number, Instant::now())))
            })
        }).unwrap();
        for expected in 1..=4 {
            assert_eq!(notices.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        }
        assert_eq!(capture.next_frame(0).unwrap().unwrap().bgra, vec![3; 4]);
        assert!(capture.next_frame(0).unwrap().is_none());
    }

    #[test]
    fn live_interval_switch_applies_to_native_reads() {
        let (sent, observed) = mpsc::channel();
        let capture = LatestCapture::open_on_demand("test", move || {
            Ok(move |_, _, _: Option<Instant>| {
                let at = Instant::now();
                let _ = sent.send(at);
                Ok(Some(frame(1, at)))
            })
        }).unwrap();
        capture.set_min_frame_interval(Duration::from_millis(200));
        capture.next_frame(1000).unwrap().unwrap();
        capture.next_frame(1000).unwrap().unwrap();
        let first = observed.recv().unwrap();
        let second = observed.recv().unwrap();
        assert!(second.duration_since(first) >= Duration::from_millis(200));

        capture.set_min_frame_interval(Duration::from_millis(50));
        capture.next_frame(1000).unwrap().unwrap();
        let third = observed.recv().unwrap();
        assert!(third.duration_since(second) >= Duration::from_millis(50));
    }

    #[test]
    fn on_demand_does_not_read_back_during_idle_or_on_cutoff() {
        let (sent, observed) = mpsc::channel();
        let capture = LatestCapture::open_on_demand("test", move || {
            Ok(move |_, _, _: Option<Instant>| {
                let _ = sent.send(());
                Ok(Some(frame(1, Instant::now())))
            })
        }).unwrap();
        capture.discard_frames_before(Instant::now());
        assert!(observed.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(capture.next_frame(500).unwrap().unwrap().bgra, vec![1; 4]);
        assert!(observed.recv_timeout(Duration::from_millis(100)).is_ok());
        assert!(observed.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(capture.next_frame(0).unwrap().is_none());
        assert!(observed.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn forwards_navigation_cutoff_before_native_readback() {
        let old = Instant::now() - Duration::from_millis(10);
        let cutoff = Instant::now();
        let (sent, observed) = mpsc::channel();
        let capture = LatestCapture::open_on_demand("test", move || {
            Ok(move |_, _, min: Option<Instant>| {
                let _ = sent.send(min);
                // Model the WGC pre-copy timestamp check.
                Ok((min.is_some_and(|min| old < min)).then(|| frame(2, Instant::now())))
            })
        }).unwrap();
        capture.discard_frames_before(cutoff);
        assert_eq!(capture.next_frame(1000).unwrap().unwrap().bgra, vec![2; 4]);
        assert!(observed.try_iter().any(|min| min == Some(cutoff)));
    }

    #[test]
    fn discards_an_in_flight_frame_from_before_navigation() {
        let (begun, waiting) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        let capture = LatestCapture::open("test", move || {
            let mut number = 0;
            Ok(move |_, _| {
                number += 1;
                let at = Instant::now();
                if number == 1 {
                    begun.send(()).unwrap();
                    release.recv_timeout(Duration::from_secs(2)).unwrap();
                }
                Ok((number <= 2).then(|| frame(number, at)))
            })
        }).unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        capture.discard_frames_before(Instant::now());
        resume.send(()).unwrap();
        assert_eq!(capture.next_frame(500).unwrap().unwrap().bgra, vec![2; 4]);
    }
}
