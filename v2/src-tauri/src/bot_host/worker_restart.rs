//! 重启游戏编排与游戏窗口等待/前台判定辅助（从 `worker.rs` 拆出，v2.9.0）。

use super::*;
use super::worker::WindowsTickState;

pub(super) use crate::restart::wait_for_game_window_stop_aware;

/// G11：重启游戏编排（C# `BotEngine.RestartGameAsync` 分步口径）。
/// 顺序：停停靠看门狗（不还原）→ 杀整棵进程树等 15s → 拉起（Steam→等 8s→exe）
/// → 等窗口 120s（客户区>100×100）→ 重绑捕获/停靠 → 契约 3 回调。
/// 返回 `(成功, 新 hwnd)`；失败时已调 `note_restart_result(false)`，
/// 调用方按 C# 口径决定是否停机（拉起/等窗失败 → 停机；杀不干净 → 不停机，继续跑）。
/// P1-5：编排全程可打断——每步之间查 `stop`，等窗 120s 走
/// `wait_for_game_window_stop_aware`；用户点停止时立即放弃重启回循环顶
/// 退出；等待游戏进程退出时同样定期检查停止标志。
pub(super) fn do_restart_game(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    tick: &mut WindowsTickState,
    stop: &Arc<AtomicBool>,
) -> (bool, isize) {
    let log = |state: &Arc<Mutex<HostState>>, level: &str, msg: String| {
        lock(state).push_log(level, msg);
    };
    // 停机信号已置位：直接放弃重启（调用方 `continue` 回循环顶即退出）。
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ① 停停靠看门狗（不还原；C# `StopWatchdogOnly`）。
    let was_parked = tick.parker.is_some() && !tick.blind_unparked;
    if let Some(p) = tick.parker.as_mut() {
        p.stop_watchdog_only();
    }
    // ② 杀整棵进程树，等 15s。
    let (killed, kill_msg) = restart::kill_game_tree_stop_aware(|| stop.load(Ordering::Relaxed));
    log(state, "info", format!("重启游戏：{kill_msg}"));
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    if !killed {
        // 未退干净：放弃重启，恢复停靠（C# 同款），场景保持请求标记，
        // 熔断在引擎侧（契约 3 传 false 即烧一次额度）。
        if !restart::is_elevated() {
            log(
                state,
                "warn",
                "重启失败：游戏进程 15s 内未退干净，且本程序未提权（可能被 UIPI 挡住），请以管理员身份运行后重试"
                    .to_string(),
            );
        }
        if let Some(p) = tick.parker.take() {
            drop(p); // 还原窗口（Parker::drop → stop）。
        }
        // 旧窗口还在：重新停靠（尽力而为；沿用本次会话的停靠目标）。
        if was_parked && tick.hwnd != 0 {
            match parker::Parker::start_with_target(tick.hwnd, &tick.data_dir, tick.park_target) {
                Ok(p) => {
                    // P2-14：停靠记录落盘失败要记 error（崩溃后无法按记录还原窗口）。
                    if let Some(e) = p.record_save_error() {
                        log(
                            state,
                            "error",
                            format!("停靠记录保存失败（崩溃后无法自动还原窗口）：{e}"),
                        );
                    }
                    tick.parker = Some(p);
                }
                Err(e) => log(state, "warn", format!("重启放弃后重新停靠失败：{e}")),
            }
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // 旧进程已杀干净：立即清除旧停靠实例，防止后续步骤失败时 Parker::drop 对死/复用 HWND 调 SetWindowPos。
    let _ = tick.parker.take();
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
            log(state, "error", format!("重启游戏拉起失败：{e}"));
            note_restart(engine, false);
            return (false, tick.hwnd);
        }
    }
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ④ 等窗口 120s（客户区>100×100），可打断版（见上）。
    let found = wait_for_game_window_stop_aware(
        &|| crate::tools::find_game_window().map(|h| (h.0 as isize, String::new())),
        &|hwnd| client_size_of(hwnd),
        stop,
        restart::WINDOW_WAIT,
    );
    let Some((new_hwnd, _)) = found else {
        if stop.load(Ordering::Relaxed) {
            log(state, "info", "重启游戏已取消（用户停止）".to_string());
        } else {
            log(
                state,
                "error",
                "重启游戏：120s 内未等到游戏窗口，停机".to_string(),
            );
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    };
    tick.proxy_watch.restarted(Instant::now());
    tick.pad_last_rebuild_attempt = None;
    tick.hwnd = new_hwnd;
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    drop(tick.parker.take());
    tick.resize_pending = tick.resize_target.is_some();
    tick.resize_started_at = Instant::now();
    tick.resize_sample = None;
    tick.park_after_resize |= was_parked && tick.resize_pending;
    // ⑤ 重绑捕获/停靠（偏好文件落真实数据目录，与首选打开同口径）。
    let (opened, budget) = {
        let guard = lock(engine);
        match guard.as_ref() {
            Some(e) => (
                e.open_capturer_with_data_dir(new_hwnd, &tick.data_dir),
                capture_recovery::first_frame_budget(e.config().timing.compat_mode, false),
            ),
            None => return (false, tick.hwnd),
        }
    };
    let rebuilt = opened.and_then(|session| {
        capture_recovery::validate_session(session, budget, || stop.load(Ordering::Acquire))
            .map_err(Into::into)
    });
    let capture_rebound = rebuilt.is_ok();
    tick.rebind_required = !capture_rebound;
    tick.capture_retry = Default::default();
    match rebuilt {
        Ok(c) => {
            tick.backend_wgc = c.backend_name() == "wgc";
            tick.capturer = frame_ring::TappingCapturer::with_tracker(
                c,
                Arc::clone(&tick.ring),
                Arc::clone(&tick.stale),
            );
            if let Ok(mut stale) = tick.stale.lock() {
                stale.note_frame(Instant::now());
            }
            tick.last_hwnd_gone = None;
            tick.hwnd = new_hwnd;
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
    if was_parked && !tick.resize_pending && capture_rebound && matches!(tick.capturer.backend_name(), "wgc" | "gdi") {
        let park_target = if matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough)
            && tick.capturer.backend_name() != "wgc"
        {
            parker::ParkTarget::Offscreen
        } else {
            tick.park_target
        };
        match parker::Parker::start_with_target(new_hwnd, &tick.data_dir, park_target) {
            Ok(p) => {
                // P2-14：停靠记录落盘失败要记 error（崩溃后无法按记录还原窗口）。
                if let Some(e) = p.record_save_error() {
                    log(
                        state,
                        "error",
                        format!("停靠记录保存失败（崩溃后无法自动还原窗口）：{e}"),
                    );
                }
                tick.parker = Some(p);
            }
            Err(e) => log(state, "warn", format!("重启后重新停靠失败：{e}")),
        }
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
    log(state, "info", "重启游戏成功，继续挂机".to_string());
    (true, new_hwnd)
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
