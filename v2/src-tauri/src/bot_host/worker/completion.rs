//! A delayed action belongs only to the session that scheduled it.
use super::*;

fn owns_completion(st: &HostState, stop: &Arc<AtomicBool>) -> bool {
    Arc::ptr_eq(&st.stop, stop)
        && !stop.load(Ordering::Acquire)
        && !st.running
        && !st.starting
        && !st.stopping
        && st.rotation_owner.is_none()
        && !st.collection.as_ref().is_some_and(|run| run.is_running())
}

fn after_delay(
    state: &Mutex<HostState>,
    stop: &Arc<AtomicBool>,
    auto_close: bool,
    suspend: impl FnOnce() -> bool,
) -> bool {
    if !owns_completion(&lock(state), stop) {
        return false;
    }
    // Never hold the host lock across suspend/resume.
    if !suspend() {
        lock(state).push_log("warn", "系统拒绝睡眠请求，保留应用以便排查");
        return false;
    }
    auto_close && owns_completion(&lock(state), stop)
}

pub(super) fn schedule_sleep(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, auto_close: bool) {
    let host = Arc::clone(state);
    let token = Arc::clone(stop);
    let result = thread::Builder::new().name("power-sleep-delay".into()).spawn(move || {
        thread::sleep(Duration::from_secs(60));
        if after_delay(&host, &token, auto_close, || {
            // SAFETY: boolean flags only. Request sleep, allow wake events and do not force.
            unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) }
        }) {
            let st = lock(&host);
            if owns_completion(&st, &token) {
                std::process::exit(0);
            }
        }
    });
    match result {
        Ok(_) => lock(state).push_log("info", "达标完成，60 秒后请求睡眠。启动新任务会取消本次睡眠"),
        Err(e) => lock(state).push_log("warn", format!("无法安排睡眠：{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_or_cancelled_timer_never_requests_sleep() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        stop.store(true, Ordering::Release);
        assert!(!after_delay(&state, &stop, true, || panic!("cancelled")));
        stop.store(false, Ordering::Release);
        lock(&state).stop = Arc::new(AtomicBool::new(false));
        assert!(!after_delay(&state, &stop, true, || panic!("superseded")));
    }

    #[test]
    fn close_requires_success_and_unchanged_session_after_resume() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        stop.store(false, Ordering::Release);
        assert!(after_delay(&state, &stop, true, || true));
        assert!(!after_delay(&state, &stop, false, || true));
        assert!(!after_delay(&state, &stop, true, || false));
        assert!(!after_delay(&state, &stop, true, || {
            lock(&state).starting = true;
            true
        }));
    }
}
