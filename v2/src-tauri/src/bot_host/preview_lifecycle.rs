use super::lock;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// The slot remains occupied until the actual preview thread finishes. A driver
/// can ignore the capture deadline, so dropping a JoinHandle is not a stop.
pub(super) struct StandalonePreview {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) handle: JoinHandle<()>,
    pub(super) last_error: Arc<Mutex<Option<String>>>,
}

pub(super) const STOP_TIMEOUT: Duration = Duration::from_millis(1500);
pub(super) const STOP_TIMEOUT_MESSAGE: &str =
    "独立预览停止超时：后台抓图或驱动仍未退出，窗口仍可操作；退出前不会开启第二路抓图";

pub(super) fn reap_finished(slot: &mut Option<StandalonePreview>) {
    if slot
        .as_ref()
        .is_some_and(|entry| entry.handle.is_finished())
    {
        // is_finished is true only after the thread has completely returned.
        if let Some(entry) = slot.take() {
            let _ = entry.handle.join();
        }
    }
}

pub(super) fn stop_preview(
    slot: &Mutex<Option<StandalonePreview>>,
    timeout: Duration,
) -> Result<(), &'static str> {
    let stop = {
        let mut guard = lock(slot);
        reap_finished(&mut guard);
        let Some(entry) = guard.as_ref() else {
            return Ok(());
        };
        entry.stop.store(true, Ordering::Release);
        Arc::clone(&entry.stop)
    };
    let deadline = Instant::now() + timeout;
    loop {
        {
            let mut guard = lock(slot);
            // Another stop can reap this generation. Never stop or take its replacement.
            if !guard
                .as_ref()
                .is_some_and(|entry| Arc::ptr_eq(&entry.stop, &stop))
            {
                return Ok(());
            }
            reap_finished(&mut guard);
            if guard.is_none() {
                return Ok(());
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(STOP_TIMEOUT_MESSAGE);
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn stalled_capture_keeps_slot_and_deadline_then_reaps_on_exit() {
        let (release_tx, release_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let slot = Mutex::new(Some(StandalonePreview {
            stop: Arc::clone(&stop),
            handle: thread::spawn(move || {
                let _ = release_rx.recv();
            }),
            last_error: Arc::new(Mutex::new(None)),
        }));
        let now = Instant::now();
        assert_eq!(
            stop_preview(&slot, Duration::from_millis(25)),
            Err(STOP_TIMEOUT_MESSAGE)
        );
        assert!(
            now.elapsed() < Duration::from_secs(2),
            "stop command was blocked by capture"
        );
        assert!(stop.load(Ordering::Acquire));
        // A second start may reap a finished worker, but cannot take a still running slot.
        reap_finished(&mut lock(&slot));
        assert!(
            lock(&slot).is_some(),
            "a second capturer could otherwise open"
        );
        release_tx.send(()).unwrap();
        assert_eq!(stop_preview(&slot, Duration::from_secs(2)), Ok(()));
        assert!(lock(&slot).is_none());
        assert_eq!(stop_preview(&slot, Duration::ZERO), Ok(()));
    }
}
