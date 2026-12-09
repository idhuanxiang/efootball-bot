//! Small bounded queue for best-effort diagnostics. Dropping the producer
//! disconnects the queue without waiting on a slow or stuck filesystem.

use std::io;
use std::sync::mpsc::{self, SyncSender};
use std::thread;

pub(super) const CAPACITY: usize = 4;

pub(super) fn spawn<T: Send + 'static>(
    mut write: impl FnMut(T) + Send + 'static,
) -> io::Result<SyncSender<T>> {
    let (tx, rx) = mpsc::sync_channel(CAPACITY);
    thread::Builder::new()
        .name("bot-diagnostics".into())
        .spawn(move || {
            for job in rx {
                write(job);
            }
        })?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::TrySendError;
    use std::time::Duration;

    #[test]
    fn a_blocked_writer_never_blocks_submission_or_stop() {
        let (entered, entered_rx) = mpsc::channel();
        let (gate, gate_rx) = mpsc::channel();
        let (written, written_rx) = mpsc::channel();
        let tx = spawn(move |job| {
            if job == 0 {
                entered.send(()).unwrap();
                gate_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            written.send(job).unwrap();
        })
        .unwrap();
        tx.try_send(0).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for job in 1..=CAPACITY {
            tx.try_send(job).unwrap();
        }
        assert_eq!(tx.try_send(99), Err(TrySendError::Full(99)));
        drop(tx); // The writer is still blocked, as on a stalled disk.
        assert!(written_rx.try_recv().is_err());
        gate.send(()).unwrap();
        for job in 0..=CAPACITY {
            assert_eq!(
                written_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                job
            );
        }
        assert_eq!(
            written_rx.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
