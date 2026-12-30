//! A delayed action belongs only to the session token that scheduled it.
use super::*;
use super::super::power_action::{wait_slice, PowerKind};

/// A task can finish, be eligible for a bounded retry, or stop without either.
/// Publish once under the same session token, after saving daily stats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionEnd {
    Stopped,
    NavigationStall,
    Completed { at_home: bool },
}

impl SessionEnd {
    fn classify_state(
        stopped: bool,
        saved: bool,
        dry_run: bool,
        task_completed: bool,
        faulted: bool,
        at_home: bool,
        queue_navigation_stalled: bool,
    ) -> Self {
        if !stopped || !saved || dry_run { return Self::Stopped; }
        if task_completed && !faulted {
            Self::Completed { at_home }
        } else if !task_completed && queue_navigation_stalled {
            Self::NavigationStall
        } else {
            Self::Stopped
        }
    }

    pub(super) fn classify(engine: Option<&BotEngine>, stopped: bool, saved: bool) -> Self {
        let Some(e) = engine else { return Self::Stopped };
        let at_home = !e.match_active()
            && e.last_page_kind() == v2_bot::match_brain::PageKind::MainMenu;
        Self::classify_state(
            stopped,
            saved,
            e.config().dry_run,
            e.task_completed(),
            e.is_faulted(),
            at_home,
            e.queue_navigation_stalled(),
        )
    }

    // True only for a standalone task still allowed to run completion actions.
    pub(super) fn publish(self, st: &mut HostState, stop: &Arc<AtomicBool>) -> bool {
        if !Arc::ptr_eq(&st.stop, stop) { return false; }
        let valid = !stop.load(Ordering::Acquire) && st.last_error.is_none();
        st.rotation_completed = valid && matches!(self, Self::Completed { .. });
        st.rotation_view.at_home = valid && self == Self::Completed { at_home: true };
        st.rotation_view.recoverable = valid && self == Self::NavigationStall;
        st.rotation_completed && owns_completion(st, stop)
    }
}

#[test]
fn terminal_state_rejects_stale_canceled_and_failed_workers() {
    let mut st = HostState::default();
    let token = st.stop.clone();
    let goal = SessionEnd::Completed { at_home: true };
    assert!(goal.publish(&mut st, &token));
    assert!(!SessionEnd::Stopped.publish(&mut st, &Arc::new(AtomicBool::new(false))));
    assert!(st.rotation_completed && st.rotation_view.at_home);
    st.rotation_owner = Some(Arc::new(AtomicBool::new(false)));
    assert!(!goal.publish(&mut st, &token));
    assert!(st.rotation_completed);
    assert!(!SessionEnd::NavigationStall.publish(&mut st, &token));
    assert!(st.rotation_view.recoverable && !st.rotation_completed && !st.rotation_view.at_home);
    st.last_error = Some("failed".into());
    assert!(!goal.publish(&mut st, &token));
    assert!(!st.rotation_completed && !st.rotation_view.recoverable);
    st.last_error = None;
    token.store(true, Ordering::Release);
    assert!(!goal.publish(&mut st, &token));
    assert!(!st.rotation_completed);
}

#[test]
fn faulted_handoff_timeout_is_not_classified_as_completed() {
    let outcome = SessionEnd::classify_state(
        true, true, false, true, true, true, false,
    );
    assert_eq!(outcome, SessionEnd::Stopped);
    let mut st = HostState::default();
    let token = st.stop.clone();
    assert!(!outcome.publish(&mut st, &token));
    assert!(!st.rotation_completed);
}

#[test]
fn recoverable_navigation_fault_is_classified_as_navigation_stall() {
    // Ordinary faulted navigation stall retains bounded retry classification.
    let recoverable = SessionEnd::classify_state(
        true, true, false, false, true, false, true,
    );
    assert_eq!(recoverable, SessionEnd::NavigationStall);
    let mut st = HostState::default();
    let token = st.stop.clone();
    assert!(!recoverable.publish(&mut st, &token));
    assert!(st.rotation_view.recoverable && !st.rotation_completed && !st.rotation_view.at_home);

    // Non-recoverable fault stops without retry.
    assert_eq!(
        SessionEnd::classify_state(true, true, false, false, true, false, false),
        SessionEnd::Stopped
    );

    // Handoff fault (task_completed=true, faulted=true) must never complete or retry,
    // even if a stale queue_navigation_stalled bit were passed.
    let handoff = SessionEnd::classify_state(
        true, true, false, true, true, true, true,
    );
    assert_eq!(handoff, SessionEnd::Stopped);
    let mut st2 = HostState::default();
    let token2 = st2.stop.clone();
    assert!(!handoff.publish(&mut st2, &token2));
    assert!(!st2.rotation_completed && !st2.rotation_view.recoverable);

    // Clean completion remains intact.
    assert_eq!(
        SessionEnd::classify_state(true, true, false, true, false, true, false),
        SessionEnd::Completed { at_home: true }
    );
}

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

/// Only allow unattended sleep on outage when `OutageWatch` actually stopped
/// a real standalone run and the user explicitly opted in.
pub(super) fn engine_stopped_on_outage(engine: Option<&BotEngine>, stopped: bool) -> bool {
    let Some(e) = engine else { return false };
    stopped
        && !e.config().dry_run
        && e.config().sleep_on_outage
        && e.last_fault_cause() == Some(v2_bot::engine::fault_diag::FaultCause::ServerOutage)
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
    schedule_sleep_with_reason(
        state,
        stop,
        auto_close,
        "达标完成，60 秒后请求睡眠。启动新任务会取消本次睡眠",
    )
}

pub(super) fn schedule_sleep_with_reason(
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    auto_close: bool,
    reason_log: &str,
) -> bool {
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
            crate::audio::restore_game_audio_before_exit();
            file_log::sync();
            std::process::exit(0);
        }
    });
    match result {
        Ok(_) => {
            lock(state).push_log("info", reason_log);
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
            crate::audio::restore_game_audio_before_exit();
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
