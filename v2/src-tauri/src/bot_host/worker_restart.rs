//! 重启游戏编排与游戏窗口等待/前台判定辅助（从 `worker.rs` 拆出，v2.9.0）。

use super::*;
use super::worker::WindowsTickState;

pub(super) use crate::restart::wait_for_game_window_stop_aware;

/// Host generation and Arc identity must agree. A stale worker cannot
/// initiate a restart for a newer session.
fn restart_owner_current(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, generation: u64) -> bool {
    let st = lock(state);
    st.session_generation == generation && Arc::ptr_eq(&st.stop, stop)
}

fn restart_admitted(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    generation: u64,
) -> bool {
    if stop.load(Ordering::Acquire) { return false; }
    {
        let st = lock(state);
        if st.session_generation != generation || !Arc::ptr_eq(&st.stop, stop)
            || st.stopping || st.paused || st.pause_signal.load(Ordering::Acquire)
            || st.pending_scenario.is_some() || st.pending_hot_config.is_some()
            || st.finish_current_pending || st.finish_current_request.is_some()
        {
            return false;
        }
    }
    lock(engine).as_ref().is_some_and(|e| e.restart_evidence_at().is_some())
}

fn cancel_restart(engine: &Arc<Mutex<Option<BotEngine>>>) {
    if let Some(e) = lock(engine).as_mut() { e.cancel_pending_restart_request(); }
}

fn restart_failed_with_parking_restored(restored: bool, pending: bool) -> Result<(), StopReason> {
    if restored && !pending { Ok(()) } else { Err(StopReason::WindowUnavailable) }
}

fn restore_failed_restart(tick: &mut WindowsTickState, state: &Arc<Mutex<HostState>>, was_parked: bool) -> Result<(), StopReason> {
    // An unsuccessful restart never re-parks a possibly inaccessible window.
    if was_parked {
        tick.blind_unparked = true;
        tick.park_after_resize = false;
    }
    let restored = super::worker::stop_parking_checked(&mut tick.parker, state, "重启失败");
    let result = restart_failed_with_parking_restored(restored, parker::recovery_pending(&tick.data_dir));
    if result.is_err() {
        let message = "自动重启未成功，停靠恢复未核实；停止挂机，保留恢复记录";
        lock(state).note_error(message.into());
        lock(state).note_stop_reason(message.into());
    }
    result
}

/// Stop parking's watchdog, terminate only the original retained game
/// process if the latest validated decision authorizes it, and rebind capture.
/// Ok means continue (possibly skipping a cancelled attempt); Err is a real
/// terminal stop and the worker must not send another input.
pub(super) fn do_restart_game(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    tick: &mut WindowsTickState,
    stop: &Arc<AtomicBool>,
    generation: u64,
) -> Result<(), StopReason> {
    let log = |state: &Arc<Mutex<HostState>>, level: &str, msg: String| {
        lock(state).push_log(level, msg);
    };
    let stop_or_replaced = || stop.load(Ordering::Acquire)
        || !restart_owner_current(state, stop, generation);
    if stop_or_replaced() { return Err(StopReason::UserStop); }
    if tick.rebind_required || !restart_admitted(engine, state, stop, generation) {
        cancel_restart(engine);
        log(state, "info", "重启请求的帧或会话已失效，重新取帧".into());
        return Ok(());
    }
    let Some(bound) = tick.restart_target.as_ref() else {
        cancel_restart(engine);
        let message = "未能绑定捕获对应的原游戏进程；为避免误关闭，已停止挂机";
        lock(state).note_error(message.into());
        lock(state).note_stop_reason(message.into());
        return Err(StopReason::WindowUnavailable);
    };
    if !bound.still_matches(tick.hwnd, tick.capture_pid) {
        cancel_restart(engine);
        tick.rebind_required = true;
        log(state, "info", "原游戏窗口身份已变化，取消重启并重新绑定".into());
        return Ok(());
    }
    let was_parked = tick.parker.is_some() && !tick.blind_unparked;
    if let Some(p) = tick.parker.as_mut() { p.stop_watchdog_only(); }
    // The API retains the same process handle and checks this admission again
    // immediately before terminating. A fresh process found by name is never used.
    let (killed, attempted, kill_msg) = bound.terminate_stop_aware(
        || !tick.rebind_required && restart_admitted(engine, state, stop, generation)
            && tick.steam_input.as_ref().is_none_or(|session| session.verified()),
        stop_or_replaced,
    );
    log(state, "info", format!("重启游戏：{kill_msg}"));
    if stop_or_replaced() { return Err(StopReason::UserStop); }
    if !killed {
        if attempted {
            note_restart(engine, false);
            if !restart::is_elevated() {
                log(state, "warn", "重启失败：无法确认原游戏进程已退出，且本程序未提权；请检查权限".into());
            }
        } else {
            cancel_restart(engine);
            if !bound.still_matches(tick.hwnd, tick.capture_pid) {
                tick.rebind_required = true;
            }
        }
        restore_failed_restart(tick, state, was_parked)?;
        log(state, "info", "重启游戏未成功，停靠恢复已核实，继续挂机".into());
        return Ok(());
    }
    tick.restart_target = None;
    // 旧进程已杀干净：立即清除旧停靠实例，防止后续步骤失败时 Parker::drop 对死/复用 HWND 调 SetWindowPos。
    if let Some(mut p) = tick.parker.take() { p.disarm_after_kill(); }
    if parker::recovery_pending(&tick.data_dir) {
        let message = "原游戏已结束，但停靠记录清理失败；停止以免错误应用到新窗口";
        lock(state).note_error(message.into());
        lock(state).note_stop_reason(message.into());
        note_restart(engine, false);
        return Err(StopReason::WindowUnavailable);
    }
    // No other game may inherit this restart after the original process
    // terminated. Unknown inventory is not proof that the game is absent.
    match restart::game_presence() {
        Ok(false) => {}
        other => {
            let message = format!("原游戏结束后无法确认游戏已全部退出，不启动其他实例：{other:?}");
            lock(state).note_error(message.clone());
            lock(state).note_stop_reason(message);
            note_restart(engine, false);
            return Err(StopReason::WindowUnavailable);
        }
    }
    if stop_or_replaced() { return Err(StopReason::UserStop); }
    if lock(state).pause_signal.load(Ordering::Acquire) {
        let message = "重启期间收到暂停：原游戏已退出，不自动拉起；停止挂机";
        lock(state).note_error(message.into());
        lock(state).note_stop_reason(message.into());
        return Err(StopReason::EngineStop);
    }
    // ③ 拉起：Steam 链路优先，等 8s 见进程才报成功，否则回退 exe 直启。
    let launch = if let Some(session) = tick.steam_input.as_ref() {
        session.restart_game_client(stop).map(|()| "已用核对过的 Steam 会话启动游戏。".into())
    } else {
        let cfg = AppConfig::load_from(&config_path(&tick.data_dir), false).unwrap_or_default();
        crate::tools::try_launch_game(&cfg)
    };
    match launch {
        Ok(msg) => log(state, "info", format!("重启游戏：{msg}")),
        Err(e) => {
            let message = format!("重启游戏拉起失败：{e}");
            lock(state).note_error(message.clone());
            lock(state).note_stop_reason(message);
            note_restart(engine, false);
            return Err(StopReason::WindowUnavailable);
        }
    }
    if stop_or_replaced() {
        return Err(StopReason::UserStop);
    }
    // ④ 等窗口 120s（客户区>100×100），可打断版（见上）。
    let found = wait_for_game_window_stop_aware(
        &|| crate::tools::find_game_window().map(|h| (h.0 as isize, String::new())),
        &|hwnd| client_size_of(hwnd),
        stop,
        restart::WINDOW_WAIT,
    );
    let Some((new_hwnd, _)) = found else {
        if stop_or_replaced() { return Err(StopReason::UserStop); }
        let message = "重启游戏：120s 内未等到游戏窗口，停机";
        lock(state).note_error(message.into());
        lock(state).note_stop_reason(message.into());
        note_restart(engine, false);
        return Err(StopReason::WindowUnavailable);
    };
    tick.proxy_watch.restarted(Instant::now());
    tick.pad_last_rebuild_attempt = None;
    tick.hwnd = new_hwnd;
    let new_pid = crate::window720::window_pid(new_hwnd);
    tick.rebind_required = true;
    if stop_or_replaced() {
        return Err(StopReason::UserStop);
    }
    debug_assert!(tick.parker.is_none(), "old parking was disarmed before launch");
    tick.resize_pending = tick.resize_target.is_some();
    tick.resize_wait = capture_recovery::ResizeWaitBudget::new(Instant::now());
    tick.resize_sample = None;
    tick.park_after_resize |= was_parked && tick.resize_pending;
    let restart_target = restart::BoundGameProcess::bind(new_hwnd, new_pid).ok();
    // ⑤ 重绑捕获/停靠（偏好文件落真实数据目录，与首选打开同口径）。
    let (opened, budget) = {
        let guard = lock(engine);
        match guard.as_ref() {
            Some(e) => (
                if capture_recovery::capture_identity_matches(new_hwnd, new_pid)
                    && crate::window720::verified_capture_window(new_hwnd).is_some()
                {
                    e.open_capturer_with_data_dir(new_hwnd, &tick.data_dir)
                } else {
                    Err(std::io::Error::new(std::io::ErrorKind::NotFound,
                        "重启后捕获前游戏窗口身份核验失败").into())
                },
                capture_recovery::first_frame_budget(e.config().timing.compat_mode, false),
            ),
            None => return Err(StopReason::EngineStop),
        }
    };
    let rebuilt = opened.and_then(|session| {
        log(state, "info", "重启后捕获连接成功；等待两张新鲜完整画面".to_string());
        capture_recovery::validate_session(session, budget, new_hwnd, new_pid,
            || stop.load(Ordering::Acquire)).map_err(Into::into)
    });
    let capture_rebound = rebuilt.is_ok()
        && capture_recovery::capture_identity_matches(new_hwnd, new_pid);
    tick.rebind_required = !capture_rebound;
    tick.capture_retry = Default::default();
    match rebuilt {
        Ok(c) if capture_rebound => {
            tick.capture_pid = new_pid;
            tick.restart_target = restart_target.filter(|bound| bound.still_matches(new_hwnd, new_pid));
            if let Some(e) = lock(engine).as_mut() { e.capture_rebound(); }
            tick.backend_wgc = c.backend_name() == "wgc";
            tick.capturer = frame_ring::TappingCapturer::with_tracker(
                c,
                Arc::clone(&tick.ring),
                Arc::clone(&tick.stale),
            );
            tick.capturer.bind_input_target(new_hwnd, new_pid);
            v2_vision::Capturer::discard_frames_before(&mut tick.capturer, Instant::now());
            if let Ok(mut stale) = tick.stale.lock() {
                stale.note_frame(Instant::now());
            }
            tick.last_hwnd_gone = None;
            tick.hwnd = new_hwnd;
        }
        Ok(_) => {
            log(state, "warn", "重启后验证完成但游戏窗口身份已变化，继续阻止旧流输入".to_string());
        }
        Err(e) => {
            // C# 口径：捕获重绑失败仍返回 true（主循环自动重建）。
            log(
                state,
                "warn",
                format!("重启后捕获重绑失败（主循环将自动重建）：{e}"),
            );
        }
    }
    // Restore parking through the normal foreground/readiness path on the
    // next tick, rather than moving the newly rebound game immediately.
    // This shares both pre/post-render validation and the neutral heartbeat.
    if was_parked {
        tick.parking_lifecycle.rearm();
    }
    let policy = Arc::clone(&lock(state).audio_maintain);
    if policy.load(Ordering::Acquire) {
        let (ok, msg) = audio::set_game_muted_if(true, || policy.load(Ordering::Acquire) && !stop.load(Ordering::Acquire));
        if ok {
            lock(state).game_muted_by_bot = true;
        }
        log(state, if ok { "info" } else { "warn" }, format!("重启后游戏静音：{msg}"));
    }
    note_restart(engine, true);
    log(state, "info", if capture_rebound { "重启游戏成功，画面已核验，继续挂机" }
        else { "重启游戏成功，捕获尚未核验，暂停操作直至重绑" }.to_string());
    Ok(())
}

/// 契约 3 回调（引擎侧消费：失败时场景保持请求标记、熔断 3 次停用）。
pub(super) fn note_restart(engine: &Arc<Mutex<Option<BotEngine>>>, restarted: bool) {
    if let Some(e) = lock(engine).as_mut() {
        e.note_restart_result(restarted);
    }
}

/// 取窗口客户区尺寸（等窗口 120s 时用；失败返回 None）。
pub(super) fn client_size_of(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let mut rect = RECT::default();
    unsafe { GetClientRect(h, &mut rect) }.ok()?;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_failure_requires_verified_unpark_before_any_continuation() {
        assert_eq!(restart_failed_with_parking_restored(true, false), Ok(()));
        assert_eq!(restart_failed_with_parking_restored(false, false), Err(StopReason::WindowUnavailable));
        assert_eq!(restart_failed_with_parking_restored(false, true), Err(StopReason::WindowUnavailable));
        assert_eq!(restart_failed_with_parking_restored(true, true), Err(StopReason::WindowUnavailable));
    }

    #[test]
    fn restart_owner_cannot_inherit_a_replaced_host_generation() {
        let state = Arc::new(Mutex::new(HostState::default()));
        let stop = Arc::clone(&lock(&state).stop);
        let generation = lock(&state).session_generation;
        assert!(restart_owner_current(&state, &stop, generation));
        lock(&state).session_generation += 1;
        assert!(!restart_owner_current(&state, &stop, generation));
        let next_generation = lock(&state).session_generation;
        assert!(restart_owner_current(&state, &stop, next_generation));
        lock(&state).stop = Arc::new(AtomicBool::new(false));
        assert!(!restart_owner_current(&state, &stop, next_generation));
    }
}
