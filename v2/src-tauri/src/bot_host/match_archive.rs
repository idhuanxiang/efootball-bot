//! Ordered, bounded, app-scoped match archive. No filesystem work on the bot loop.
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::PathBuf,
    sync::{mpsc, Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

const CAPACITY: usize = 32;

#[derive(Clone)]
pub(super) struct MatchArchive {
    sender: mpsc::SyncSender<(String, String)>,
    pending: Arc<(Mutex<usize>, Condvar)>,
}

impl MatchArchive {
    pub(super) fn start(path: PathBuf, warn: impl Fn(String) + Send + 'static) -> io::Result<Self> {
        Self::with_writer(
            CAPACITY,
            move |line| {
                let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
                file.write_all(line.as_bytes())
            },
            warn,
        )
    }

    fn with_writer(
        capacity: usize,
        mut write: impl FnMut(&str) -> io::Result<()> + Send + 'static,
        warn: impl Fn(String) + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<(String, String)>(capacity);
        let pending = Arc::new((Mutex::new(0), Condvar::new()));
        let worker_pending = Arc::clone(&pending);
        thread::Builder::new()
            .name("v2-match-archive".into())
            .spawn(move || {
                while let Ok((id, line)) = receiver.recv() {
                    if let Err(err) = write(&line) {
                        warn(format!("对局归档写入失败（{id}）：{err}"));
                    }
                    let (count, changed) = &*worker_pending;
                    *count.lock().unwrap_or_else(|poison| poison.into_inner()) -= 1;
                    changed.notify_all();
                }
            })?;
        Ok(Self { sender, pending })
    }

    pub(super) fn enqueue(&self, id: &str, mut line: String) -> Result<(), &'static str> {
        line.push('\n');
        let mut pending = self
            .pending
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match self.sender.try_send((id.into(), line)) {
            Ok(()) => {
                *pending += 1;
                Ok(())
            }
            Err(mpsc::TrySendError::Full(_)) => Err("归档队列已满"),
            Err(mpsc::TrySendError::Disconnected(_)) => Err("归档线程已退出"),
        }
    }

    pub(super) fn wait_until_empty(&self, timeout: Duration) -> bool {
        let (count, changed) = &*self.pending;
        let pending = count.lock().unwrap_or_else(|poison| poison.into_inner());
        if *pending == 0 {
            return true;
        }
        *changed
            .wait_timeout_while(pending, timeout, |n| *n != 0)
            .unwrap_or_else(|poison| poison.into_inner())
            .0
            == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_writer_preserves_order_and_bounds_the_queue() {
        let (seen, lines) = mpsc::channel();
        let (release, unblocked) = mpsc::channel();
        let mut first = true;
        let writer = MatchArchive::with_writer(
            1,
            move |line| {
                seen.send(line.to_string()).unwrap();
                if first {
                    first = false;
                    unblocked.recv_timeout(Duration::from_secs(2)).unwrap();
                }
                Ok(())
            },
            |_| {},
        )
        .unwrap();
        writer.enqueue("one", "first".into()).unwrap();
        assert_eq!(
            lines.recv_timeout(Duration::from_secs(2)).unwrap(),
            "first\n"
        );
        writer.enqueue("two", "second".into()).unwrap();
        assert_eq!(writer.enqueue("three", "third".into()), Err("归档队列已满"));
        assert!(!writer.wait_until_empty(Duration::ZERO));
        release.send(()).unwrap();
        assert!(writer.wait_until_empty(Duration::from_secs(2)));
        assert_eq!(
            lines.recv_timeout(Duration::from_secs(2)).unwrap(),
            "second\n"
        );
    }

    #[test]
    fn warns_on_failed_write_and_continues() {
        let (warn, messages) = mpsc::channel();
        let mut first = true;
        let writer = MatchArchive::with_writer(
            2,
            move |_| {
                if std::mem::take(&mut first) {
                    Err(io::Error::other("simulated disk failure"))
                } else {
                    Ok(())
                }
            },
            move |msg| {
                let _ = warn.send(msg);
            },
        )
        .unwrap();
        writer.enqueue("one", "first".into()).unwrap();
        writer.enqueue("two", "second".into()).unwrap();
        assert!(writer.wait_until_empty(Duration::from_secs(2)));
        let msg = messages.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(msg.contains("one") && msg.contains("simulated disk failure"));
        assert!(messages.try_recv().is_err());
    }

    #[test]
    fn appends_after_an_existing_record() {
        let path = std::env::temp_dir().join(format!(
            "v2-test-match-archive-{}.jsonl",
            std::process::id()
        ));
        std::fs::write(&path, "existing\n").unwrap();
        let writer = MatchArchive::start(path.clone(), |_| {}).unwrap();
        writer.enqueue("one", "new-record".into()).unwrap();
        assert!(writer.wait_until_empty(Duration::from_secs(2)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "existing\nnew-record\n"
        );
        std::fs::remove_file(path).unwrap();
    }
}
