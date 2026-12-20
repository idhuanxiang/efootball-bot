//! A delayed action belongs only to the session token that scheduled it.
use super::*;
use super::super::power_action::{wait_slice, PowerKind};

const DELAY_SECS: u64 = 60;

fn owns_completion(st: &HostState, stop: &Arc<AtomicBool>) -> bool {
    Arc::ptr_eq(&st.stop, stop)
        && !stop.load(Ordering::Acquire)
        && !st.running
        && !st.starting
        && !st.stopping
        && st.rotation_owner.is_none()
        && !st.collection.as_ref().is_some_and(|run| run.is_running())
}

fn clear_pending_power(st: &mut HostState) {
    st.pending_power_action = None;
    st.pending_power_remaining_secs = None;
}

fn wait_cancellable_delay(
    state: &Mutex<HostState>,
    stop: &Arc<AtomicBool>,
    token: u64,
    kind: PowerKind,
    total_secs: u64,
) -> bool {
    let (wake_lock, wake_cv, mut epoch) = {
        let st = lock(state);
        let (wl, wcv) = st.power_ctrl.wait_handle();
        let ep = wl.lock().map(|g| *g).unwrap_or(0);
        (wl, wcv, ep)
    };
    for elapsed in 0..total_secs {
        let remaining = total_secs - elapsed;
        {
            let mut st = lock(state);
            if !owns_completion(&st, stop) || !st.power_ctrl.update_remaining(token, remaining) {
                if st.power_ctrl.current_token() == token {
                    clear_pending_power(&mut st);
                }
                return false;
            }
            st.pending_power_action = Some(kind.as_str());
            st.pending_power_remaining_secs = Some(remaining);
        }
        wait_slice(&wake_lock, &wake_cv, &mut epoch, Duration::from_secs(1));
    }
    let mut st = lock(state);
    if !owns_completion(&st, stop) || !st.power_ctrl.begin_execute(token) {
        if st.power_ctrl.current_token() == token {
            clear_pending_power(&mut st);
        }
        return false;
    }
    clear_pending_power(&mut st);
    true
}

fn after_delay_action(
    state: &Mutex<HostState>,
    stop: &Arc<AtomicBool>,
    token: u64,
    auto_close: bool,
    fail_msg: &str,
    action: impl FnOnce() -> bool,
) -> bool {
    {
        let st = lock(state);
        if !owns_completion(&st, stop) || !st.power_ctrl.is_executing(token) {
            return false;
        }
    }
    // Never hold the host lock across power/shutdown actions.
    let ok = action();
    let mut st = lock(state);
    let still_valid = st.power_ctrl.finish_execute(token);
    if !ok {
        st.push_log("warn", fail_msg);
        return false;
    }
    still_valid && auto_close && owns_completion(&st, stop)
}

#[cfg(target_os = "windows")]
fn run_nonforced_shutdown() -> bool {
    let mut cmd = std::process::Command::new("shutdown");
    v2_core::hide_console_window(&mut cmd);
    cmd.args(["/s", "/t", "0"])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(target_os = "windows"))]
fn run_nonforced_shutdown() -> bool {
    false
}

pub(super) fn schedule_sleep(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, auto_close: bool) -> bool {
    let token = {
        let mut st = lock(state);
        if !owns_completion(&st, stop) {
            return false;
        }
        let tok = st.power_ctrl.schedule(PowerKind::Sleep, DELAY_SECS, auto_close);
        st.pending_power_action = Some(PowerKind::Sleep.as_str());
        st.pending_power_remaining_secs = Some(DELAY_SECS);
        tok
    };
    let host = Arc::clone(state);
    let stop_tok = Arc::clone(stop);
    let result = thread::Builder::new().name("power-sleep-delay".into()).spawn(move || {
        if !wait_cancellable_delay(&host, &stop_tok, token, PowerKind::Sleep, DELAY_SECS) {
            return;
        }
        if after_delay_action(
            &host,
            &stop_tok,
            token,
            auto_close,
            "系统拒绝睡眠请求，保留应用以便排查",
            || {
                // SAFETY: boolean flags only. Request sleep, allow wake events and do not force.
                unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) }
            },
        ) {
            file_log::sync();
            std::process::exit(0);
        }
    });
    match result {
        Ok(_) => {
            lock(state).push_log("info", "达标完成，60 秒后请求睡眠。启动新任务会取消本次睡眠");
            true
        }
        Err(e) => {
            let mut st = lock(state);
            if st.power_ctrl.current_token() == token {
                st.power_ctrl.rollback_scheduled(token);
                clear_pending_power(&mut st);
            }
            st.push_log("warn", format!("无法安排睡眠：{e}"));
            false
        }
    }
}

pub(super) fn schedule_shutdown(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, auto_close: bool) -> bool {
    let token = {
        let mut st = lock(state);
        if !owns_completion(&st, stop) {
            return false;
        }
        let tok = st.power_ctrl.schedule(PowerKind::Shutdown, DELAY_SECS, auto_close);
        st.pending_power_action = Some(PowerKind::Shutdown.as_str());
        st.pending_power_remaining_secs = Some(DELAY_SECS);
        tok
    };
    let host = Arc::clone(state);
    let stop_tok = Arc::clone(stop);
    let result = thread::Builder::new().name("power-shutdown-delay".into()).spawn(move || {
        if !wait_cancellable_delay(&host, &stop_tok, token, PowerKind::Shutdown, DELAY_SECS) {
            return;
        }
        if after_delay_action(
            &host,
            &stop_tok,
            token,
            auto_close,
            "系统拒绝关机请求，保留应用以便排查",
            run_nonforced_shutdown,
        ) {
            file_log::sync();
            std::process::exit(0);
        }
    });
    match result {
        Ok(_) => {
            lock(state).push_log("info", "达标完成，60 秒后执行关机（应用内倒计时）。启动新任务会取消本次关机");
            true
        }
        Err(e) => {
            let mut st = lock(state);
            if st.power_ctrl.current_token() == token {
                st.power_ctrl.rollback_scheduled(token);
                clear_pending_power(&mut st);
            }
            st.push_log("warn", format!("无法安排关机：{e}"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn stale_or_cancelled_timer_never_requests_power_action() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        let t1 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 60, true);
        stop.store(true, Ordering::Release);
        assert!(!after_delay_action(&state, &stop, t1, true, "fail", || panic!("cancelled")));
        stop.store(false, Ordering::Release);
        lock(&state).stop = Arc::new(AtomicBool::new(false));
        assert!(!after_delay_action(&state, &stop, t1, true, "fail", || panic!("superseded")));
    }

    #[test]
    fn cancellable_delay_aborts_early_on_new_session_and_fires_once_when_uninterrupted() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        let calls = AtomicUsize::new(0);
        let t1 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 1, true);
        assert!(wait_cancellable_delay(&state, &stop, t1, PowerKind::Shutdown, 0));
        assert!(lock(&state).pending_power_action.is_none());
        assert!(lock(&state).pending_power_remaining_secs.is_none());
        assert!(after_delay_action(&state, &stop, t1, true, "fail", || {
            calls.fetch_add(1, Ordering::Relaxed);
            true
        }));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Cancel mid-countdown: action must not run and pending countdown is cleared.
        let t2 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 5, true);
        lock(&state).power_ctrl.cancel();
        let ok = wait_cancellable_delay(&state, &stop, t2, PowerKind::Shutdown, 1);
        assert!(!ok);
        assert!(lock(&state).pending_power_action.is_none());
        assert!(lock(&state).pending_power_remaining_secs.is_none());
        assert!(!after_delay_action(&state, &stop, t2, true, "fail", || {
            calls.fetch_add(1, Ordering::Relaxed);
            true
        }));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn close_requires_success_and_unchanged_session_after_action() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        stop.store(false, Ordering::Release);
        let t1 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 0, true);
        assert!(lock(&state).power_ctrl.begin_execute(t1));
        assert!(after_delay_action(&state, &stop, t1, true, "fail", || true));
        let t2 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 0, false);
        assert!(lock(&state).power_ctrl.begin_execute(t2));
        assert!(!after_delay_action(&state, &stop, t2, false, "fail", || true));
        let t3 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 0, true);
        assert!(lock(&state).power_ctrl.begin_execute(t3));
        assert!(!after_delay_action(&state, &stop, t3, true, "fail", || false));
        let t4 = lock(&state).power_ctrl.schedule(PowerKind::Shutdown, 0, true);
        assert!(lock(&state).power_ctrl.begin_execute(t4));
        assert!(!after_delay_action(&state, &stop, t4, true, "fail", || {
            lock(&state).starting = true;
            true
        }));
    }
}
