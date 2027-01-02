//! Capture rebuild and vision reload orchestration extracted from `worker.rs`.
//! Keeps `worker_loop_windows_tick` focused on the main session loop while
//! routing all lifecycle state changes through `HostState::transition`.
use super::*;

/// A window move must happen with the proxy released. A previous pause
/// already owns the lease. Never take another one or change its target.
#[derive(Default)]
pub(super) struct InputHandoff {
    pub(super) lease: Option<super::super::worker_pad::PausePadLease>,
    pub(super) target: Option<(isize, u32)>,
    pub(super) verifying_unpark: bool,
    pub(super) awaiting_capture: bool,
}

impl InputHandoff {
    fn release(&mut self, pad: &mut WorkerPad, state: &Arc<Mutex<HostState>>,
        target: (isize, u32), switch_backend: bool) -> Result<(), String> {
        if !pad.pause_is_native() {
            pad.publish(&v2_input::PadState::neutral());
            return Ok(());
        }
        if self.lease.is_none() {
            self.lease = Some(pad.release_for_pause(state)?);
        }
        if !self.lease.as_ref().is_some_and(|lease| pad.unpark_release_confirmed(lease, state)) {
            return Err("解除停靠前输入释放未核实".into());
        }
        if target.0 == 0 || target.1 == 0 || self.target.is_some_and(|bound| bound != target) {
            return Err("解除停靠期间游戏窗口已变化".into());
        }
        self.target = Some(target);
        self.awaiting_capture |= switch_backend;
        Ok(())
    }

    pub(super) fn unpark(&mut self, tick: &mut WindowsTickState, pad: &mut WorkerPad,
        state: &Arc<Mutex<HostState>>, stop: &AtomicBool, cause: &str,
        destination: Option<(isize, u32)>) -> Result<(), String> {
        if tick.parker.is_none() { return Ok(()); }
        self.release(pad, state, destination.unwrap_or((tick.hwnd, tick.capture_pid)), destination.is_some())?;
        if self.target.is_some() {
            tick.proxy_watch = ProxyWatch::default();
            lock(state).push_log("info", format!("[输入恢复] {cause}前已释放 XInput 接管"));
        }
        super::stop_parking_checked_with_cancel(&mut tick.parker, state, cause, || stop.load(Ordering::Acquire))?;
        v2_vision::Capturer::discard_frames_before(&mut tick.capturer, Instant::now());
        Ok(())
    }

    pub(super) fn failed(state: &Arc<Mutex<HostState>>, detail: String) -> StopReason {
        let message = format!("解除停靠未核实，停止挂机：{detail}");
        let mut st = lock(state);
        st.note_error(message.clone());
        st.note_stop_reason(message);
        StopReason::WindowUnavailable
    }
}

#[cfg(test)]
#[test]
fn automatic_unpark_releases_before_backend_replacement_and_preserves_pause() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let owner = std::process::id();
    for paused in [false, true] {
        let mut storage = [0u8; v2_input::pad::STRUCT_SIZE];
        let mut writer = v2_input::PadWriter::new(&mut storage).unwrap();
        writer.init(owner);
        writer.set_active(true, false);
        writer.publish(&v2_input::PadState::neutral().with_button(1));
        let mut pad = WorkerPad::Proxy(writer);
        let mut pending = InputHandoff::default();
        if paused { pending.lease = Some(pad.release_for_pause(&state).unwrap()); }
        let bound = (2163650, 34684);
        pending.release(&mut pad, &state, bound, true).unwrap();
        assert!(pending.awaiting_capture);
        assert!(pad.unpark_release_confirmed(pending.lease.as_ref().unwrap(), &state));
        assert!(matches!(&pad, WorkerPad::Proxy(w) if !w.is_owned(owner)));
        // Neither an unrelated window nor another recovery attempt can
        // authorize use of the old black stream.
        assert!(pending.release(&mut pad, &state, (bound.0, 77), true).is_err());
        assert_eq!(pending.target, Some(bound));
        pending.release(&mut pad, &state, bound, false).unwrap();
        assert!(pending.awaiting_capture);
        lock(&state).session_generation += 1;
        assert!(pending.release(&mut pad, &state, bound, true).is_err());
        assert!(matches!(&pad, WorkerPad::Proxy(w) if w.release_confirmed()));
    }
}

pub(super) struct CaptureRebuildRequest {
    pub(super) no_frames: bool,
    pub(super) persistent_black: bool,
    pub(super) compat_mode: bool,
    pub(super) allow_screen_capture: bool,
    pub(super) now: Instant,
}

/// Rebuild the capture session when frames stall, go black, rebind, or a
/// menu-stall probe is requested. Returns `Some(StopReason)` if the session
/// must terminate.
pub(super) fn maybe_rebuild_capture(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    pad: &mut WorkerPad,
    tick: &mut WindowsTickState,
    input: &mut InputHandoff,
    req: CaptureRebuildRequest,
) -> Option<StopReason> {
    let CaptureRebuildRequest {
        no_frames,
        persistent_black,
        compat_mode,
        allow_screen_capture,
        now,
    } = req;
    // Never reclaim against the old stream if opening the replacement failed.
    let no_frames = no_frames || input.awaiting_capture;
    if !capture_recovery::capture_identity_matches(tick.hwnd, tick.capture_pid) {
        tick.rebind_required = true;
    }
    let ready = tick.capture_retry.ready(now);
    let menu_stall = ready
        && tick.collection.is_none()
        && lock(engine)
            .as_mut()
            .is_some_and(BotEngine::take_capture_reopen_request);
    if !(ready && (no_frames || persistent_black || tick.rebind_required || menu_stall)) {
        return None;
    }
    tick.capture_retry.begin(now);
    let recover_black = persistent_black && !no_frames;
    // Release before enumeration for a known outage, or immediately upon
    // discovering a different window during a menu-only probe.
    let probing = menu_stall && !no_frames && !persistent_black && !tick.rebind_required;
    if !probing {
        pad.publish(&v2_input::PadState::neutral());
        tick.resize_sample = None;
    }
    let window = crate::tools::find_game_window().or_else(|| {
        if tick.rebind_required || !matches!(tick.capturer.backend_name(), "wgc" | "gdi") {
            return None;
        }
        let original = crate::window720::verified_capture_window(tick.hwnd)?;
        lock(state).push_log("info", "窗口枚举未命中，已核实原游戏窗口，尝试恢复捕获");
        Some(original)
    });
    tick.rebind_required = capture_recovery::requires_rebind(
        tick.rebind_required, tick.hwnd, window.map(|h| h.0 as isize),
    );
    let probe_only = probing && !tick.rebind_required;
    if probing && tick.rebind_required {
        pad.publish(&v2_input::PadState::neutral());
        tick.resize_sample = None;
    }
    let cause = if tick.rebind_required {
        "窗口已更换"
    } else if probe_only {
        "菜单停滞"
    } else if recover_black {
        "持续黑屏"
    } else {
        "无新帧"
    };
    {
        let mut st = lock(state);
        st.task_status.begin_capture();
        if (no_frames || persistent_black)
            && !tick.rebind_required
            && tick.hwnd != 0
            && crate::window720::is_window_hung(tick.hwnd)
        {
            st.task_status.capture_reason = Some("游戏窗口无响应");
            st.push_log(
                "warn",
                "[游戏窗口] 检测到游戏窗口无响应（IsHungAppWindow=true），画面可能卡死或着色器编译阻塞，等待恢复或请重启游戏",
            );
        } else {
            st.task_status.capture_reason = Some(cause);
        }
    }
    let mut parked_source = None;
    let rebuilt = match window {
        Some(h) => {
            let hwnd = h.0 as isize;
            let pid = crate::window720::window_pid(hwnd);
            tick.last_hwnd_gone = None;
            let backend = tick.capture_retry.backend(
                tick.capturer.backend_name(),
                recover_black,
                probe_only,
                allow_screen_capture,
            );
            lock(state).push_log(
                "warn",
                format!("捕获{cause}：尝试连接 {backend}，等待两张新鲜完整画面"),
            );
            let changed = hwnd != tick.hwnd || pid != tick.capture_pid;
            if input.target.is_some_and(|bound| bound != (hwnd, pid)) {
                return Some(InputHandoff::failed(state, "捕获重建期间窗口再次变化".into()));
            }
            if tick.parker.is_some() && (changed || (!probe_only && backend != "wgc")) {
                if !probe_only && backend != "wgc" {
                    tick.parking_lifecycle.wait_for_toggle();
                    parked_source = Some((tick.hwnd, tick.capture_pid));
                }
                let why = if changed { "游戏窗口换绑" } else { "捕获后端切换" };
                if let Err(err) = input.unpark(tick, pad, state, stop, why, Some((hwnd, pid))) {
                    return Some(InputHandoff::failed(state, err));
                }
                tick.park_after_resize |= changed && tick.resize_target.is_some();
            }
            // Open the process binding before a capture stream may provide its
            // first decision. A failed binding disables automatic termination,
            // but does not suppress ordinary capture recovery.
            let restart_target = restart::BoundGameProcess::bind(hwnd, pid).ok();
            let opened = if capture_recovery::capture_identity_matches(hwnd, pid)
                && crate::window720::verified_capture_window(hwnd).is_some()
            {
                v2_vision::open_capturer_with_data_dir(backend, hwnd, tick.data_dir.clone())
            } else {
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, "打开捕获前游戏窗口身份核验失败"))
            };
            let result = opened
                .and_then(|session| {
                    lock(state).push_log("info", format!("捕获后端已连接 {backend}，尚未允许继续操作"));
                    capture_recovery::validate_session(
                        session,
                        capture_recovery::first_frame_budget(compat_mode, probe_only),
                        hwnd, pid,
                        || {
                            stop.load(Ordering::Acquire)
                                || tick.collection.as_ref().is_some_and(|run| run.is_cancelled())
                        },
                    )
                })
                .and_then(|session| {
                    if !capture_recovery::capture_identity_matches(hwnd, pid) {
                        tick.rebind_required = true;
                        return Err(std::io::Error::new(std::io::ErrorKind::NotFound,
                            "首帧验证期间游戏窗口已失效，等待重新绑定"));
                    }
                    let restart_target = restart_target.filter(|bound| bound.still_matches(hwnd, pid));
                    Ok((session, hwnd, pid, restart_target))
                });
            Some(result)
        }
        None if tick.rebind_required => Some(Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "原游戏窗口已失效，暂未找到可重绑的窗口",
        ))),
        None if probe_only => {
            lock(state).task_status.finish_capture();
            return None;
        }
        None => {
            lock(state).task_status.capture_reason = Some("等待游戏窗口");
            if tick.last_hwnd_gone.is_none() {
                lock(state).diagnostic_telemetry.record_recovery("capture", false, "未找到窗口，等待重新枚举");
            }
            if let Some(first) = tick.last_hwnd_gone {
                if now.saturating_duration_since(first) >= restart::WINDOW_WAIT {
                    let reason = "捕获中断后 120 秒仍未找到游戏窗口，已停止并请求保存诊断";
                    pad.publish(&v2_input::PadState::neutral());
                    lock(state).note_error(reason.into());
                    lock(state).note_stop_reason(reason.into());
                    tick.diagnostics.dump(&tick.ring, state);
                    return Some(StopReason::WindowUnavailable);
                }
            } else {
                tick.last_hwnd_gone = Some(now);
                if tick.parker.is_some() && crate::window720::is_minimized(tick.hwnd) {
                    pad.publish(&v2_input::PadState::neutral());
                    lock(state).note_stop_reason("停靠中的游戏被最小化，停止操作并恢复窗口和输入".into());
                    return Some(StopReason::WindowUnavailable);
                }
                if tick.parker.is_none() && crate::window720::restore_minimized_game(tick.hwnd) {
                    lock(state).push_log("info", "游戏窗口已最小化，已请求还原，等待捕获恢复");
                } else {
                    lock(state).push_log("warn", "捕获重建未找到游戏窗口，最多等待 120 秒");
                }
            }
            None
        }
    };
    let outcome = match rebuilt {
        Some(Ok((c, hwnd, pid, restart_target))) => {
            if !capture_recovery::capture_identity_matches(hwnd, pid) {
                tick.rebind_required = true;
                tick.resize_sample = None;
                pad.publish(&v2_input::PadState::neutral());
                return None;
            }
            if tick.hwnd != hwnd || tick.capture_pid != pid {
                tick.resize_pending = tick.resize_target.is_some();
                tick.resize_wait = capture_recovery::ResizeWaitBudget::new(Instant::now());
                tick.resize_sample = None;
                tick.proxy_watch.restarted(Instant::now());
                tick.pad_last_rebuild_attempt = None;
            }
            tick.hwnd = hwnd;
            tick.capture_pid = pid;
            tick.restart_target = restart_target;
            tick.rebind_required = false;
            if let Some(e) = lock(engine).as_mut() {
                e.capture_rebound();
            }
            tick.capture_retry.recovered();
            {
                let mut st = lock(state);
                st.diagnostic_telemetry
                    .record_recovery("capture", true, c.backend_name());
                st.task_status.finish_capture();
                st.capture_active = Some(c.backend_name());
                st.push_log(
                    "info",
                    format!("捕获已恢复：{} 已核实两张新鲜完整画面，{}", c.backend_name(),
                        if input.target.is_some() { "等待输入恢复核验" } else { "可以继续操作" }),
                );
            }
            input.verifying_unpark = false;
            if parked_source.is_some() && tick.parking_lifecycle.verified_fallback(
                parked_source == Some((hwnd, pid)), tick.capturer.backend_name(), c.backend_name(),
            ) {
                lock(state).push_log("info", "GDI 画面已恢复，输入就绪后将核验并重试一次后台停靠");
            }
            tick.backend_wgc = c.backend_name() == "wgc";
            if !matches!(c.backend_name(), "wgc" | "gdi") && tick.parker.is_some() {
                if let Err(err) = input.unpark(tick, pad, state, stop, "桌面捕获切换", None) {
                    return Some(InputHandoff::failed(state, err));
                }
            }
            tick.capturer = frame_ring::TappingCapturer::with_tracker(
                c,
                Arc::clone(&tick.ring),
                Arc::clone(&tick.stale),
            );
            tick.capturer.bind_input_target(hwnd, pid);
            // Validate frames were consumed; only post-validation frames
            // may become live decision evidence.
            v2_vision::Capturer::discard_frames_before(&mut tick.capturer, Instant::now());
            input.awaiting_capture = false;
            tick.stale
                .lock()
                .map(|mut s| s.note_rebuild(true, Instant::now()))
                .unwrap_or(frame_ring::RebuildOutcome::Ok)
        }
        Some(Err(_))
            if stop.load(Ordering::Acquire)
                || tick.collection.as_ref().is_some_and(|run| run.is_cancelled()) =>
        {
            return Some(StopReason::UserStop);
        }
        Some(Err(e)) if probe_only && !tick.rebind_required
            && capture_recovery::capture_identity_matches(tick.hwnd, tick.capture_pid) => {
            lock(state).task_status.finish_capture();
            lock(state).push_log("warn", format!("菜单停滞复核失败，保留原捕获会话：{e}"));
            frame_ring::RebuildOutcome::Ok
        }
        Some(Err(e)) => {
            if !capture_recovery::capture_identity_matches(tick.hwnd, tick.capture_pid) {
                tick.rebind_required = true;
            }
            tick.capture_retry.failed();
            {
                let mut st = lock(state);
                st.diagnostic_telemetry
                    .record_recovery("capture", false, "首帧验证失败");
                if st.task_status.capture_reason != Some("游戏窗口无响应") {
                    st.task_status.capture_reason = Some("等待可用首帧");
                }
                st.push_log("warn", format!("捕获重建未通过首帧验证：{e}"));
            }
            tick.stale
                .lock()
                .map(|mut s| s.note_rebuild(false, now))
                .unwrap_or(frame_ring::RebuildOutcome::Ok)
        }
        None => frame_ring::RebuildOutcome::Ok,
    };
    if let frame_ring::RebuildOutcome::Fuse(reason) = outcome {
        pad.publish(&v2_input::PadState::neutral());
        {
            let mut st = lock(state);
            st.note_error(reason.to_string());
            st.note_stop_reason(reason.to_string());
        }
        tick.diagnostics.dump(&tick.ring, state);
        return Some(StopReason::EngineStop);
    }
    None
}

/// Reload or reschedule vision models outside engine/state locks with neutral
/// pad input. Returns `Some(StopReason::UserStop)` if cancelled mid-load.
#[allow(clippy::too_many_arguments)]
pub(super) fn reload_or_schedule_vision(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    pad: &mut WorkerPad,
    tick: &WindowsTickState,
    vision: &mut v2_vision::Vision,
    plan: &super::super::calibration::Plan,
    adaptive: &mut super::super::adaptive::Adaptive,
    load: &mut super::super::adaptive::Load,
    reload_requested: bool,
    change: Option<([bool; 2], String)>,
) -> Option<StopReason> {
    if !((reload_requested || change.is_some()) && !stop.load(Ordering::Acquire)) {
        return None;
    }
    // No held input or engine/state lock while ORT constructs new sessions.
    pad.publish(&v2_input::PadState::neutral());
    let reason_text = change.as_ref().map(|(_, r)| r.as_str()).unwrap_or("连续推理失败重载");
    let target = if let Some((target, reason)) = &change {
        let note = if reload_requested {
            format!("[自动调度] 合并重载并尝试切换{reason}")
        } else {
            format!("[自动调度] 尝试切换{reason}")
        };
        lock(state).push_log("info", note);
        *target
    } else {
        lock(state).push_log(
            "warn",
            "[识别恢复] 连续推理失败，已释放输入并尝试重载模型",
        );
        adaptive.cpu
    };
    let next = plan.load(target);
    if stop.load(Ordering::Acquire)
        || tick.collection.as_ref().is_some_and(|run| run.is_cancelled())
    {
        return Some(StopReason::UserStop);
    }
    let next = next.and_then(|candidate| {
        plan.validate_replacement(vision, candidate, change.is_some(), target, adaptive.cpu)
    });
    adaptive.finish_with_reason(Instant::now(), target, next.is_ok(), reason_text);
    match next {
        Ok(mut replacement) => {
            load.sessions_replaced();
            replacement.set_stop_flag(Arc::clone(stop));
            *vision = replacement;
            if let Some(e) = lock(engine).as_mut() {
                e.vision_reloaded(vision.ep_diagnostic());
            }
            if let Ok(ring) = tick.ring.lock() {
                if let Some(perf) = &ring.performance {
                    perf.record_recovery(true);
                    perf.record_switch_event(format!("vision_ok:{reason_text}"));
                }
            }
            let mut st = lock(state);
            st.diagnostic_telemetry
                .record_recovery("vision", true, reason_text);
            super::super::calibration::publish(&mut st, vision, adaptive.cpu);
            st.push_log(
                "info",
                format!(
                    "[识别恢复] 模型已重载，等待新画面验证。{}",
                    vision.ep_diagnostic()
                ),
            );
        }
        Err(err) => {
            if reload_requested {
                if let Some(e) = lock(engine).as_mut() {
                    e.vision_reload_failed();
                }
            }
            if let Ok(ring) = tick.ring.lock() {
                if let Some(perf) = &ring.performance {
                    perf.record_recovery(false);
                    perf.record_switch_event(format!("vision_err:{reason_text}"));
                }
            }
            let mut st = lock(state);
            st.diagnostic_telemetry
                .record_recovery("vision", false, &err);
            st.push_log("warn", format!("视觉模型重载失败，保留原会话：{err}"));
        }
    }
    None
}
