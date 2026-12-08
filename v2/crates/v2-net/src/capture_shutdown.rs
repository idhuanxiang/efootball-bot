//! Bounded shutdown for packet workers, including a stalled native driver.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The last owner releases the process-wide slot only after native cleanup.
pub(crate) struct CapturePermit(&'static AtomicBool);

impl CapturePermit {
    pub(crate) fn acquire(slot: &'static AtomicBool) -> Option<Arc<Self>> {
        slot.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Arc::new(Self(slot)))
    }
}

impl Drop for CapturePermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Wait for the group with one shared deadline; never join a running thread.
/// Dropping unfinished handles detaches workers, which still own their resources.
pub(crate) fn join_until_finished(mut workers: Vec<JoinHandle<()>>, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        let mut i = 0;
        while i < workers.len() {
            if workers[i].is_finished() {
                let _ = workers.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
        if workers.is_empty() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn blocked_native_worker_does_not_hold_stop_but_blocks_restart_until_cleanup() {
        static SLOT: AtomicBool = AtomicBool::new(false);
        let permit = CapturePermit::acquire(&SLOT).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            ready_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            // Models returning from the last native call and closing its handle.
            drop(permit);
            closed_tx.send(()).unwrap();
        });
        ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let start = Instant::now();
        assert!(!join_until_finished(
            vec![worker],
            Duration::from_millis(25)
        ));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(CapturePermit::acquire(&SLOT).is_none());
        release_tx.send(()).unwrap();
        closed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(CapturePermit::acquire(&SLOT).is_some());
    }
}
