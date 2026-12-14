//! A delayed action belongs only to the session that scheduled it.
use super::*;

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

fn wait_cancellable_delay(
    state: &Mutex<HostState>,
    stop: &Arc<AtomicBool>,
    total_secs: u64,
    sleep_step: impl Fn(Duration),
) -> bool {
    for _ in 0..total_secs {
        if !owns_completion(&lock(state), stop) {
            return false;
        }
        sleep_step(Duration::from_secs(1));
    }
    owns_completion(&lock(state), stop)
}

fn after_delay_action(
    state: &Mutex<HostState>,
    stop: &Arc<AtomicBool>,
    auto_close: bool,
    fail_msg: &str,
    action: impl FnOnce() -> bool,
) -> bool {
    if !owns_completion(&lock(state), stop) {
        return false;
    }
    // Never hold the host lock across power/shutdown actions.
    if !action() {
        lock(state).push_log("warn", fail_msg);
        return false;
    }
    auto_close && owns_completion(&lock(state), stop)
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

pub(super) fn schedule_sleep(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, auto_close: bool) {
    let host = Arc::clone(state);
    let token = Arc::clone(stop);
    let result = thread::Builder::new().name("power-sleep-delay".into()).spawn(move || {
        if !wait_cancellable_delay(&host, &token, DELAY_SECS, thread::sleep) {
            return;
        }
        if after_delay_action(
            &host,
            &token,
            auto_close,
            "系统拒绝睡眠请求，保留应用以便排查",
            || {
                // SAFETY: boolean flags only. Request sleep, allow wake events and do not force.
                unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) }
            },
        ) {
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

pub(super) fn schedule_shutdown(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, auto_close: bool) {
    let host = Arc::clone(state);
    let token = Arc::clone(stop);
    let result = thread::Builder::new().name("power-shutdown-delay".into()).spawn(move || {
        if !wait_cancellable_delay(&host, &token, DELAY_SECS, thread::sleep) {
            return;
        }
        if after_delay_action(
            &host,
            &token,
            auto_close,
            "系统拒绝关机请求，保留应用以便排查",
            run_nonforced_shutdown,
        ) {
            let st = lock(&host);
            if owns_completion(&st, &token) {
                std::process::exit(0);
            }
        }
    });
    match result {
        Ok(_) => lock(state).push_log("info", "达标完成，60 秒后执行关机（应用内倒计时）。启动新任务会取消本次关机"),
        Err(e) => lock(state).push_log("warn", format!("无法安排关机：{e}")),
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
        stop.store(true, Ordering::Release);
        assert!(!after_delay_action(&state, &stop, true, "fail", || panic!("cancelled")));
        stop.store(false, Ordering::Release);
        lock(&state).stop = Arc::new(AtomicBool::new(false));
        assert!(!after_delay_action(&state, &stop, true, "fail", || panic!("superseded")));
    }

    #[test]
    fn cancellable_delay_aborts_early_on_new_session_and_fires_once_when_uninterrupted() {
        let state = Mutex::new(HostState::default());
        let stop = Arc::clone(&lock(&state).stop);
        let calls = AtomicUsize::new(0);
        assert!(wait_cancellable_delay(&state, &stop, 5, |_| {}));
        assert!(after_delay_action(&state, &stop, true, "fail", || {
            calls.fetch_add(1, Ordering::Relaxed);
            true
        }));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Cancel mid-countdown: action must not run.
        let ticks = AtomicUsize::new(0);
        let ok = wait_cancellable_delay(&state, &stop, 5, |_| {
            if ticks.fetch_add(1, Ordering::Relaxed) == 1 {
                lock(&state).starting = true;
            }
        });
        assert!(!ok);
        assert_eq!(ticks.load(Ordering::Relaxed), 2);
        assert!(!after_delay_action(&state, &stop, true, "fail", || {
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
        assert!(after_delay_action(&state, &stop, true, "fail", || true));
        assert!(!after_delay_action(&state, &stop, false, "fail", || true));
        assert!(!after_delay_action(&state, &stop, true, "fail", || false));
        assert!(!after_delay_action(&state, &stop, true, "fail", || {
            lock(&state).starting = true;
            true
        }));
    }
}
