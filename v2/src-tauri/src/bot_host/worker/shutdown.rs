use super::*;

/// Keep game audio muted independently of the input/vision loop. An audio
/// endpoint or a new session can appear after a match, even with the same PID.
/// No audio calls while disabled, no blocking the worker, no old-generation
/// session can mute after stop. Only changed sessions generate logs.
#[cfg(windows)]
pub(super) fn spawn_audio_maintenance(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>) {
    let (policy, initial_matches) = {
        let st = lock(state);
        (Arc::clone(&st.audio_maintain), st.matches_done)
    };
    let worker_state = Arc::clone(state);
    let worker_stop = Arc::clone(stop);
    let result = thread::Builder::new().name("game-audio-maintenance".into()).spawn(move || {
        let mut last_scan = Instant::now();
        let mut previous_matches = initial_matches;
        let mut previous_enabled = false;
        loop {
            thread::sleep(Duration::from_millis(500));
            let matches = {
                let st = lock(&worker_state);
                if worker_stop.load(Ordering::Acquire) || !Arc::ptr_eq(&st.stop, &worker_stop)
                    || !st.running || st.stopping { return; }
                st.matches_done
            };
            let enabled = policy.load(Ordering::Acquire);
            let due = audio_maintenance_due(enabled, previous_enabled, matches != previous_matches, last_scan.elapsed());
            previous_enabled = enabled;
            previous_matches = matches;
            if !due { continue; }
            last_scan = Instant::now();
            let eligible = || policy.load(Ordering::Acquire) && !worker_stop.load(Ordering::Acquire);
            let (changed, message) = crate::audio::set_game_muted_if(true, eligible);
            if changed {
                let mut st = lock(&worker_state);
                if Arc::ptr_eq(&st.stop, &worker_stop) && st.running && !st.stopping && eligible() {
                    st.game_muted_by_bot = true;
                    st.push_log("info", format!("[音频维护] {message}"));
                }
            }
        }
    });
    if let Err(err) = result {
        lock(state).push_log("warn", format!("无法启动游戏音频维护线程：{err}"));
    }
}


#[cfg(any(windows, test))]
pub(super) fn audio_maintenance_due(enabled: bool, previously_enabled: bool, finished_match: bool, elapsed: Duration) -> bool {
    enabled && (!previously_enabled || finished_match || elapsed >= Duration::from_secs(10))
}

#[test]
pub(super) fn audio_maintenance_is_low_frequency_and_checks_on_match_completion() {
    assert!(!audio_maintenance_due(false, true, true, Duration::from_secs(30)));
    assert!(audio_maintenance_due(true, false, false, Duration::ZERO));
    assert!(!audio_maintenance_due(true, true, false, Duration::from_millis(9999)));
    assert!(audio_maintenance_due(true, true, false, Duration::from_secs(10)));
    assert!(audio_maintenance_due(true, true, true, Duration::ZERO));
}
