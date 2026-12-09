//! Single-writer mailbox for the latest daily statistics snapshot.
//! Never hold the mailbox lock while serializing or touching the filesystem.

use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::daily_stats::{write_snapshot, DailyStatsData, DailyStatsStore};

struct Mailbox {
    latest: Arc<DailyStatsData>,
    offered: u64,
    written: u64,
    closed: bool,
}

struct Shared {
    state: Mutex<Mailbox>,
    changed: Condvar,
}

struct Sender(Arc<Shared>);

impl Drop for Sender {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        self.0.changed.notify_all();
    }
}

/// One instance lives with the host, across all sequential bot sessions.
/// At most one write is active and only the latest pending snapshot is retained.
#[derive(Clone)]
pub struct DailyStatsWriter {
    sender: Arc<Sender>,
}

impl DailyStatsWriter {
    /// Read the initial disk state once, before connecting an engine.
    pub fn new(path: &Path) -> io::Result<Self> {
        let initial = DailyStatsStore::new(path).data().clone();
        let path = path.to_path_buf();
        Self::spawn(initial, move |snapshot| write_snapshot(&path, snapshot))
    }

    fn spawn(
        initial: DailyStatsData,
        mut write: impl FnMut(&DailyStatsData) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(Mailbox {
                latest: Arc::new(initial),
                offered: 0,
                written: 0,
                closed: false,
            }),
            changed: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        thread::Builder::new().name("daily-stats".into()).spawn(move || {
            let mut state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                while state.offered == state.written && !state.closed {
                    state = worker.changed.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                if state.offered == state.written {
                    break;
                }
                let revision = state.offered;
                let snapshot = Arc::clone(&state.latest);
                drop(state);
                let saved = write(&snapshot).is_ok();
                state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                if saved {
                    state.written = revision;
                    worker.changed.notify_all();
                } else if state.closed {
                    if revision == state.offered {
                        break;
                    }
                } else {
                    // Avoid repeated retries on a full disk; an offer or sender
                    // shutdown can still wake the worker immediately.
                    let (next, _) = worker.changed.wait_timeout_while(
                        state, Duration::from_secs(1),
                        |s| !s.closed && s.offered == revision,
                    ).unwrap_or_else(|e| e.into_inner());
                    state = next;
                }
            }
        })?;
        Ok(Self { sender: Arc::new(Sender(shared)) })
    }

    #[must_use]
    pub fn snapshot(&self) -> Arc<DailyStatsData> {
        let shared = &self.sender.0;
        Arc::clone(&shared.state.lock().unwrap_or_else(|e| e.into_inner()).latest)
    }

    pub(crate) fn offer(&self, snapshot: DailyStatsData) {
        let shared = &self.sender.0;
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.offered += 1;
        state.latest = Arc::new(snapshot);
        shared.changed.notify_all();
    }

    /// Bounded shutdown/stop wait. Call outside the engine lock.
    pub fn wait_until_saved(&self, timeout: Duration) -> bool {
        let shared = &self.sender.0;
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let revision = state.offered;
        let (state, _) = shared.changed.wait_timeout_while(state, timeout, |s| {
            s.written < revision
        }).unwrap_or_else(|e| e.into_inner());
        state.written >= revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::SystemTime;

    #[test]
    fn stalled_writer_coalesces_latest_across_sessions_and_stop_wait_is_bounded() {
        let (entered, observed) = mpsc::channel();
        let (release, permitted) = mpsc::channel();
        let writer = DailyStatsWriter::spawn(DailyStatsData::default(), move |snapshot| {
            entered.send(snapshot.last_mode.clone()).unwrap();
            if snapshot.last_mode == "first" {
                permitted.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            Ok(())
        }).unwrap();
        let offer = |mode: &str| writer.offer(DailyStatsData { last_mode: mode.into(), ..Default::default() });
        offer("first");
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), "first");
        offer("second");
        offer("third");
        assert_eq!(writer.snapshot().last_mode, "third");
        assert!(!writer.wait_until_saved(Duration::from_millis(20)));
        release.send(()).unwrap();
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), "third");
        assert!(writer.wait_until_saved(Duration::from_secs(2)));
        assert!(observed.try_recv().is_err());
    }

    #[test]
    fn failed_write_retries_without_losing_latest_snapshot() {
        let mut attempts = 0;
        let writer = DailyStatsWriter::spawn(DailyStatsData::default(), move |_| {
            attempts += 1;
            if attempts == 1 { Err(io::Error::other("simulated full disk")) } else { Ok(()) }
        }).unwrap();
        writer.offer(DailyStatsData { last_mode: "ai".into(), ..Default::default() });
        assert!(!writer.wait_until_saved(Duration::from_millis(50)));
        assert_eq!(writer.snapshot().last_mode, "ai");
        assert!(writer.wait_until_saved(Duration::from_secs(3)));
    }

    #[test]
    fn next_session_and_home_snapshot_see_unwritten_totals() {
        let (release, permitted) = mpsc::channel();
        let (entered, observed) = mpsc::channel();
        let mut first_write = true;
        let writer = DailyStatsWriter::spawn(DailyStatsData::default(), move |snapshot| {
            let count = snapshot.days.values().map(|day| day.matches).sum::<i32>();
            entered.send(count).unwrap();
            if first_write {
                first_write = false;
                permitted.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            Ok(())
        }).unwrap();
        let start = SystemTime::now();
        let mut first = DailyStatsStore::from_writer(writer.clone());
        first.observe(start, Some(start), 1, 0, 0, "ai");
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        first.observe(start + Duration::from_secs(1), Some(start), 2, 0, 0, "ai");
        first.end_session(start + Duration::from_secs(1));
        let home = writer.snapshot();
        assert_eq!(home.days.values().map(|day| day.matches).sum::<i32>(), 2);

        let mut next = DailyStatsStore::from_writer(writer.clone());
        next.observe(start + Duration::from_secs(2), Some(start + Duration::from_secs(2)), 1, 0, 0, "league");
        next.end_session(start + Duration::from_secs(2));
        release.send(()).unwrap();
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), 3);
        assert!(writer.wait_until_saved(Duration::from_secs(2)));
    }
}
