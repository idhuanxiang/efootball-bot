//! Single-flight cache for device probes. Its lock is never taken by the bot,
//! settings writer or webview thread; callers enter from the blocking pool.
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Entry<K, V> {
    fingerprint: K,
    completed: Instant,
    value: V,
}

pub(super) struct ProbeCache<K, V> {
    entry: Mutex<Option<Entry<K, V>>>,
}

impl<K: Eq, V: Clone> ProbeCache<K, V> {
    pub(super) const fn new() -> Self {
        Self { entry: Mutex::new(None) }
    }

    pub(super) fn get<S>(
        &self,
        requested: Instant,
        force: bool,
        ttl: Duration,
        identify: impl FnOnce() -> (K, S),
        probe: impl FnOnce(S) -> V,
    ) -> V {
        let mut entry = self.entry.lock().unwrap_or_else(|err| err.into_inner());
        // Identify under the gate so a waiter cannot probe an old queued
        // configuration or associate a newer result with an older fingerprint.
        let (fingerprint, input) = identify();
        if let Some(cached) = entry.as_ref() {
            if cached.fingerprint == fingerprint
                && ((!force && cached.completed.elapsed() < ttl)
                    || (force && cached.completed >= requested))
            {
                return cached.value.clone();
            }
        }
        let value = probe(input);
        *entry = Some(Entry {
            fingerprint,
            completed: Instant::now(),
            value: value.clone(),
        });
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::thread;

    const TTL: Duration = Duration::from_secs(15);

    #[test]
    fn blocked_and_concurrent_forced_requests_share_one_physical_probe() {
        let cache = Arc::new(ProbeCache::new());
        let pending = Arc::clone(&cache);
        let (entered, entered_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let first = thread::spawn(move || pending.get(Instant::now(), false, TTL, || (1, 7), |n| {
            entered.send(()).unwrap();
            release_rx.recv().unwrap();
            n
        }));
        entered_rx.recv().unwrap();
        let requested = Instant::now();
        let forced = thread::spawn(move || cache.get(requested, true, TTL, || (1, ()), |_| {
            panic!("a duplicate physical probe ran")
        }));
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), 7);
        assert_eq!(forced.join().unwrap(), 7);
    }

    #[test]
    fn force_bypasses_completed_results_and_fingerprint_changes_refresh() {
        let cache = ProbeCache::new();
        assert_eq!(cache.get(Instant::now(), false, TTL, || (1, 1), |n| n), 1);
        assert_eq!(cache.get(Instant::now(), false, TTL, || (1, 2), |n| n), 1);
        // Ensure the forced request arrives after the cached completion.
        let requested = Instant::now() + Duration::from_nanos(1);
        assert_eq!(cache.get(requested, true, TTL, || (1, 2), |n| n), 2);
        assert_eq!(cache.get(Instant::now(), false, TTL, || (2, 3), |n| n), 3);
        assert_eq!(cache.get(Instant::now(), false, Duration::ZERO, || (2, 4), |n| n), 4);
    }
}
