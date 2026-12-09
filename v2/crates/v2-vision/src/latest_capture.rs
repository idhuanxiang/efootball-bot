//! WGC/DXGI run independently of OCR, keeping a single newest frame.

use std::io;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vision_svc::capture::GrabResult;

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
                loop {
                    let started = Instant::now();
                    let (buffer, last_read) = {
                        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if state.stopped {
                            break;
                        }
                        (std::mem::take(&mut state.recycle), state.last_read)
                    };
                    let result = capture(ACTIVE_INTERVAL.as_millis() as u32, buffer);
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if state.stopped {
                        break;
                    }
                    match result {
                        Ok(Some(frame)) => {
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
                    let idle = last_read
                        .is_none_or(|at| started.saturating_duration_since(at) >= IDLE_AFTER);
                    let interval = if idle { IDLE_INTERVAL } else { ACTIVE_INTERVAL };
                    let remaining = interval.saturating_sub(started.elapsed());
                    let _ = changed.wait_timeout_while(state, remaining, |state| {
                        !state.stopped && (!idle || state.last_read == last_read)
                    })
                        .unwrap_or_else(|e| e.into_inner());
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
        changed.notify_all();
        loop {
            if let Some(err) = state.error.take() {
                return Err(err);
            }
            if let Some((at, mut frame)) = state.latest.take() {
                let age = at.elapsed();
                if age <= MAX_AGE {
                    frame.dbg.push_str(&format!(" cache_age={}ms", age.as_millis()));
                    return Ok(Some(frame));
                }
                state.recycle = frame.bgra;
            }
            if self.worker.is_finished() {
                return Err(io::Error::other("后台抓帧线程已退出"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let (next, _) = changed.wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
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
