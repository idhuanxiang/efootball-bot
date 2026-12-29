//! Windows 真机主循环逐拍执行体（从 `worker.rs` 拆出）。
use super::*;
use super::setup::{error_backoff_ms, SleepInhibitor};
use super::runtime_ops;

/// Windows 真机循环的每拍部分（`worker_loop_windows` 的循环体抽出，
/// 以便调用方在循环结束后统一做 `panic_release`）。
/// 返回 `true` 表示引擎自停（`is_stopped`），调用方据此判断 AutoCloseWhenDone。
#[cfg(target_os = "windows")]
pub(super) fn worker_loop_windows_tick(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    tick: &mut WindowsTickState,
    vision: &mut v2_vision::Vision,
    // R1-①：取具体类型 `WorkerPad` 而不是 `dyn PadSink`——看门狗要调
    // `WorkerPad::proxy_seen`（`PadSink` trait 里没有这个方法，pad.rs 不在本组可改范围）。
    // 传给引擎 `run_step` 时仍按 `&mut dyn PadSink` 走（自动强转）。
    pad: &mut WorkerPad,
    mut plan: super::super::calibration::Plan,
) -> (bool, StopReason) {
    let mut adaptive = super::super::adaptive::Adaptive::default();
    let mut load = super::super::adaptive::Load::default();
    let mut engine_stopped = false;
    let mut recorder = checkpoint::Recorder::new(tick.collection.is_none() && lock(state).rotation_owner.is_none());
    let mut last_step_errored = false;
    let mut consecutive_tick_errors: u32 = 0;
    let (mut compat_mode, allow_screen_capture) = lock(engine).as_ref().map_or((false, false), |e| {
        let cfg = e.config();
        (cfg.timing.compat_mode, cfg.capture_mode == v2_core::config::CaptureMode::Dxgi
            && !cfg.background_parking.enabled)
    });
    let mut verifying_unpark = false;
    let mut sleep_inhibitor = SleepInhibitor::default();
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let mut last_tick_wall = std::time::SystemTime::now();
    let sampling_origin = last_heartbeat;
    let mut next_memory_sample = 0;
    let mut auto_dump_armed = false;
    let reason = loop {
        let wall_now = std::time::SystemTime::now();
        if let Ok(gap) = wall_now.duration_since(last_tick_wall) {
            if gap >= Duration::from_secs(10) {
                // A pre-suspend button or cached dialog must not survive a long gap.
                pad.publish(&v2_input::PadState::neutral());
                pad.heartbeat(v2_input::shm::tick_ms());
                adaptive.invalidate_samples();
                load = Default::default();
                tick.resize_sample = None;
                if let Some(e) = lock(engine).as_mut() { e.capture_rebound(); }
                tick.proxy_watch.wake(Instant::now());
                lock(state).push_log(
                    "info",
                    format!(
                        "[手柄] 检测到系统唤醒或时钟跳变（间隔 {}s），已释放按键并刷新心跳",
                        gap.as_secs()
                    ),
                );
            }
        }
        last_tick_wall = wall_now;
        let prevent_sleep = lock(engine).as_ref().is_some_and(|e| e.config().prevent_sleep);
        sleep_inhibitor.set_enabled(prevent_sleep, state);
        let elapsed = sampling_origin.elapsed().as_secs();
        if elapsed >= next_memory_sample {
            next_memory_sample = elapsed + 300;
            if let Some((threads, handles)) = crate::tools::process_counts() {
                let mut st = lock(state);
                if st.resource_samples.len() >= 289 {
                    st.resource_samples.pop_front();
                }
                st.resource_samples.push_back((elapsed, threads, handles));
            }
            if let Some((mb, _)) = crate::tools::process_memory_mb() {
                let mut st = lock(state);
                if st.memory_samples.len() >= 289 {
                    st.memory_samples.pop_front();
                }
                st.memory_samples.push_back((elapsed, mb.round() as u64));
            }
        }
        if stop.load(Ordering::Relaxed) {
            break StopReason::UserStop;
        }
        if tick.steam_input.as_ref().is_some_and(|session| !session.verified()) {
            stop_for_changed_steam_account(state, stop);
            break StopReason::SteamAccountChanged;
        }
        // N17：热键每拍轮询一次（见 `poll_hotkey`）。
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(state) {
            if apply_hotkey_outcome(state, stop, outcome) {
                continue;
            }
        }
        // 游戏进程存活检查。整屏 DXGI 捕获在游戏退出后照样出桌面帧，
        // 「无新帧 → 停止」那条链走不到；不额外判存活就会继续对着桌面
        // 按键（C# `GameWindow.IsGameWindowAlive` 就是为这个加的）。
        // 用进程表而不是 `find_game_window`：后者排除最小化与屏外停靠。
        if tick.last_game_check.is_none_or(|t| t.elapsed() >= GAME_CHECK_INTERVAL) {
            tick.last_game_check = Some(Instant::now());
            if game_process_gone(
                &mut tick.game_gone_since,
                Instant::now(),
                crate::restart::is_game_running(),
                GAME_GONE_GRACE,
            ) {
                pad.publish(&v2_input::PadState::neutral());
                lock(state).note_stop_reason(
                    "游戏进程已退出，自动停止挂机".to_string(),
                );
                break StopReason::GameWindowGone;
            }
        }
        // 游戏进程已消失、正在等待 3 秒确认窗口期间：保持手柄归中，跳过本拍捕获/识别/操作，
        // 避免触发捕获重建刷屏或误按键。
        if tick.game_gone_since.is_some() {
            pad.publish(&v2_input::PadState::neutral());
            thread::sleep(TICK_INTERVAL);
            continue;
        }
        if tick.proxy_watch.first_due(Instant::now()) {
            if let (Some(pid), Some((reply, now_ms))) =
                (game_pid_from_window(), pad.timed_proxy_reply())
            {
                let fresh = reply.fresh(now_ms, PROXY_SEEN_FRESH_MS);
                let loaded = if fresh { None } else { probe_proxy_module(pid).0 };
                {
                    let mut st = lock(state);
                    let ph = &mut st.diagnostic_telemetry.pad_health;
                    ph.backend = "xinput-proxy".to_string();
                    ph.record_proxy_reply(reply, now_ms, fresh, loaded);
                }
                if !fresh {
                    let detail = proxy_diagnostic(reply, now_ms, Some(pid), loaded);
                    let message = format!("[手柄代理] 启动检查未收到近期回报（{detail}）");
                    if loaded == Some(false) {
                        lock(state).note_error(format!("{message}。请完全退出游戏后重启。{STEAM_INPUT_HELP}"));
                    } else if reply.pid == pid && reply.state_calls > 0 {
                        lock(state).push_log("info", format!("[手柄代理] 游戏已读取输入，等待下一次回报（{detail}）"));
                    } else {
                        lock(state).push_log(if loaded.is_some() { "info" } else { "warn" }, message);
                    }
                }
            }
        }
        let now = Instant::now();
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(state));
            file_log::write("info", &line);
        }
        // 持续收到黑帧不等于捕获正常。短暂过场仍由引擎安全等待；
        // 超时才走同一套重建节流与熔断，避免一直显示运行中。
        let last_poll = tick.capturer.take_poll_attempt();
        // 低帧率设备的加载过场可能持续数秒。只有持续收到黑帧才延长等待，
        // 断流、窗口更换和进程退出仍走各自的恢复路径。
        let (no_frames, mut persistent_black, black_timeout) = tick.stale.lock()
            .map(|mut tracker| capture_recovery::capture_health(
                &mut tracker, now, last_poll, tick.rebind_required, compat_mode, verifying_unpark,
            ))
            .unwrap_or_default();
        if !tick.rebind_required && last_poll == (true, Some(false)) && tick.last_hwnd_gone.take().is_some() {
            tick.capture_retry.recovered();
            let mut st = lock(state);
            st.task_status.finish_capture();
            st.push_log("info", "原捕获会话已收到有效帧，清除窗口丢失计时");
        }
        if persistent_black && !no_frames && !tick.rebind_required
            && matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough)
        {
            if let Some(mut parked) = tick.parker.take() {
                tick.blind_unparked = true;
                if parked.stop_checked() {
                    verifying_unpark = true;
                    lock(state).push_log("info", format!(
                        "透明穿透停靠期间连续黑屏 {} 秒。本次挂机已关闭停靠，正在检查画面。",
                        black_timeout.as_secs()
                    ));
                    if let Ok(mut stale) = tick.stale.lock() {
                        stale.note_frame(Instant::now());
                    }
                    persistent_black = false;
                } else {
                    lock(state).push_log("warn", "透明穿透停靠后持续黑屏，未能确认窗口已还原。请检查游戏窗口。");
                }
            }
        }
        if let Some(reason) = runtime_ops::maybe_rebuild_capture(
            engine,
            state,
            stop,
            pad,
            tick,
            &mut verifying_unpark,
            runtime_ops::CaptureRebuildRequest {
                no_frames,
                persistent_black,
                compat_mode,
                allow_screen_capture,
                now,
            },
        ) {
            break reason;
        }
        if tick.collection.as_ref().is_some_and(|run| run.is_cancelled()) {
            break StopReason::UserStop;
        }
        // Never feed the old process's images to the new game's input loop.
        if tick.rebind_required {
            pad.publish(&v2_input::PadState::neutral());
            thread::sleep(TICK_INTERVAL);
            continue;
        }
        let sampled_at = Instant::now();
        let constrained = tick.collection.is_none() && load.sample(sampled_at);
        let sources = tick.collection.is_none().then(|| load.sources(sampled_at));
        adaptive.constrained = constrained;
        let mut steam_blocked = false;
        if recorder.waiting() {
            let started = lock(engine).as_ref().is_none_or(|e|
                e.match_active() || e.matches_started() > 0 || e.task_counts() != (0, 0));
            recorder.retry_initial_account(started, checkpoint::account);
        }
        let mut checkpoint_update = None;
        let mut capture_pending = false;
        let mut change = None;
        let mut reload_requested = false;
        let tick_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut sample = None;
            let (input, observed, popup, fault, live, decision_code);
            let ocr_miss;
            let hard_case;
            let (action_desc, action_info, error_desc, outcome, stopped, counters, park_restore, dump, stop_note, manual_ticket) = {
                let mut guard = lock(engine);
                let e = guard.as_mut()?;
                apply_pending_controls(e, state);
                e.set_pressure_level(if constrained { load.pressure_level(sampled_at) } else { 0 });
                lock(&tick.ring).configure_history(e.config().learning.diagnostic_replay);
                // G-教学：每拍同步游戏窗口是否前台（录制门）。
                if tick.collection.is_none() {
                    if e.config().frame_dump.enabled {
                        if !auto_dump_armed {
                            auto_dump_armed = true;
                            let already_active = tick.sampling.lock().unwrap_or_else(|e| e.into_inner()).active;
                            if !already_active {
                                let _ = sampling::start_manual(
                                    &tick.sampling,
                                    &tick.data_dir,
                                    e.config().frame_dump.interval_ms as i64,
                                );
                            }
                        }
                    } else {
                        auto_dump_armed = false;
                    }
                }
                let manual_ticket = tick.collection.is_none().then(|| {
                    let mut sampling = tick.sampling.lock().unwrap_or_else(|e| e.into_inner());
                    sampling.set_standalone_stop(None);
                    sampling.interval_ms = sampling::normalized_interval_ms(i64::from(e.config().frame_dump.interval_ms));
                    sampling.manual_ticket(
                        Instant::now(),
                        e.config().learning.max_frames_per_day.max(1) as u32,
                    )
                }).flatten();
                let flow_due = tick.collection.as_ref().is_some_and(|run| run.wants_sample(Instant::now()));
                let collect = (manual_ticket.is_some() || flow_due).then_some(|paired| sample = Some(paired));
                let seq = e.observed_page_seq();
                let mut probe = super::super::worker_pad::InputProbe::new(pad, tick.hwnd);
                let step = if let Some(session) = tick.steam_input.as_ref() {
                    let check = || session.verified();
                    let mut guarded = SteamGuardedPad { inner: &mut probe, verified: &check, stop, blocked: false };
                    let result = e.run_step_with_sample(&mut tick.capturer, vision, &mut guarded, collect);
                    steam_blocked = guarded.blocked;
                    result
                } else {
                    e.run_step_with_sample(&mut tick.capturer, vision, &mut probe, collect)
                };
                probe.sample();
                let probe_at = probe.at;
                let probe_failed = probe.failed || steam_blocked;
                let probe_read = if probe_failed { None } else { probe.read };
                input = probe_at.map(|at| {
                    e.note_pad_delivery(!probe_failed, probe_read);
                    if let Some((reply, now_ms)) = pad.timed_proxy_reply() {
                        e.note_proxy_heartbeat(reply.fresh(now_ms, 5_000));
                    }
                    (at, !probe_failed, probe_read)
                });
                observed = seq != e.observed_page_seq();
                live = e.live_decision();
                decision_code = e.decision_code();
                popup = e.last_popup_basis().cloned();
                fault = e.last_fault_cause().map(|f| f.code());
                let samples = e.take_inference_samples();
                if tick.collection.is_none() && !e.is_stopped() && !e.is_paused() {
                    let idle = step.as_ref().is_ok_and(|action| matches!(action.inner(), v2_bot::BotAction::Wait(_) | v2_bot::BotAction::Nothing));
                    let failed = matches!(&step, Err(v2_bot::engine::EngineError::Inference(_)));
                    let now = Instant::now();
                    let actual = [vision.yolo_ep, vision.ocr_ep];
                    for (i, sample) in samples.iter().enumerate() {
                        if actual[i] == Some(v2_vision::Ep::Dml) {
                            if let Some(s) = sample.as_ref() {
                                load.record_gpu_sample(now, i, *s, vision.ocr_tier() == v2_core::config::OcrModelTier::Small);
                            }
                        }
                    }
                    adaptive.constrained = load.pressure_level(now) > 0;
                    // Leave the calibration result pending during load spikes.
                    // The fallback path still observes failures and can return to CPU.
                    if idle && !adaptive.constrained && plan.poll() {
                        change = Some(([false; 2], "启动测速已完成".to_owned()));
                    } else {
                        let auto = plan.auto_gpu();
                        let enabled = [0, 1].map(|i| auto[i] &&
                            (adaptive.cpu[i] || actual[i] == Some(v2_vision::Ep::Dml)));
                        change = adaptive.observe(now, samples, enabled, idle || failed);
                    }
                }
                let (action_desc, action_info, error_desc) = match step {
                    Ok(action) => {
                        let wait_ms = match &action {
                            v2_bot::BotAction::Wait(ms) => Some(*ms),
                            v2_bot::BotAction::WaitAfter(_, ms) => Some(*ms),
                            _ => None,
                        };
                        (
                            Some(format!("{action:?}")),
                            Some(super::super::dto::ActionInfoDto {
                                kind: action.kind_code(),
                                wait_ms,
                            }),
                            None,
                        )
                    }
                    Err(err) => (None, None, Some(err.to_string())),
                };
                // A click during capture/inference must be seen before terminal publication.
                apply_pending_finish_current(e, state);
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    // O1：数值版组别（见降级循环同处注释）。
                    e.division_number(),
                    e.rating(),
                    // G-match_id：当前对局 id（无对局为 `None`）。
                    e.current_match_id().map(str::to_string),
                    // P2-9：累计开赛次数（每开赛一次 +1）。
                    e.matches_started().max(0) as u32,
                    e.last_page_label(),
                    task_status::TaskSample::read(e, samples.map(|sample| sample
                        .filter(|s| !s.failed).map_or(0, |s| s.elapsed.as_millis() as u64))),
                    (e.observed_page_seq(), e.last_page_kind()),
                    e.stud_progress(),
                );
                ocr_miss = e.take_ocr_miss();
                hard_case = e.take_hard_case();
                checkpoint_update = recorder.snapshot(e);
                reload_requested = e.take_vision_reload_request();
                compat_mode = e.config().timing.compat_mode;
                let park_restore = e.take_park_restore_request();
                let requested = e.take_failure_dump_request();
                let dump = requested || (stopped && !e.task_completed() && !e.finish_current_match_stopped()
                    && !stop.load(Ordering::Acquire) && lock(state).rotation_owner.is_some());
                // 停机原因（用户可读）。只在真的停机那一拍取一次，
                // 由下面写进运行日志与 `stop_reason` 字段。
                let stop_note = if stopped { e.take_stop_note() } else { None };
                (
                    action_desc,
                    action_info,
                    error_desc,
                    outcome,
                    stopped,
                    counters,
                    park_restore,
                    dump,
                    stop_note,
                    manual_ticket,
                )
            };
            let had_error = error_desc.is_some();
            if tick.resize_pending && !stopped && !stop.load(Ordering::Acquire) {
                let (seq, page) = counters.12;
                if page != v2_bot::match_brain::PageKind::InMatch
                    && tick.resize_started_at.elapsed() >= capture_recovery::StartupWindowTracker::MAX_WAIT
                {
                    tick.resize_pending = false;
                    tick.park_after_resize = false;
                    lock(state).push_log("warn", "等待游戏加载及稳定画面超时，保留当前窗口尺寸");
                } else {
                    // A failed inference or pause cannot lend old OCR evidence to
                    // a later size poll. Keep the pending resize, not its baseline.
                    let size = if had_error || counters.4 || (observed && !live.0) || (!observed && tick.resize_sample.is_none()) {
                        None
                    } else {
                        client_size_of(tick.hwnd)
                    };
                    if capture_recovery::ready_to_resize(&mut tick.resize_sample, seq, page, size) {
                        tick.resize_pending = false;
                        let target = tick.resize_target.expect("pending resize has a target");
                        let mut resize_ok = false;
                        match tick.window720.bind(tick.hwnd) {
                            Ok(()) => match super::verify_post_resize_render(
                                &mut tick.capturer, target, stop, Duration::from_millis(2500),
                            ) {
                                Ok(()) => {
                                    resize_ok = true;
                                    lock(state).push_log("info", format!("游戏已加载，挂机窗口已核验 {}×{} 且画面完整", target.0, target.1));
                                    if let Some(e) = lock(engine).as_mut() { e.capture_rebound(); }
                                }
                                Err(err) => {
                                    let _ = tick.window720.rollback_and_release();
                                    lock(state).push_log("warn", format!("调整挂机窗口后渲染核验失败，已回滚原窗口（不重试）：{err}"));
                                }
                            },
                            Err(e) => lock(state).push_log("warn", format!("无法调整挂机窗口，保留当前画面：{e}")),
                        }
                        if resize_ok && std::mem::take(&mut tick.park_after_resize) && matches!(tick.capturer.backend_name(), "wgc" | "gdi") {
                            let park_target = if matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough)
                                && tick.capturer.backend_name() != "wgc"
                            {
                                parker::ParkTarget::Offscreen
                            } else {
                                tick.park_target
                            };
                            match parker::Parker::start_with_options(tick.hwnd, &tick.data_dir, park_target, tick.park_interval) {
                                Ok(p) => {
                                    if let Some(err) = p.record_save_error() {
                                        lock(state).push_log("error", format!("停靠记录保存失败：{err}"));
                                    }
                                    tick.parker = Some(p);
                                }
                                Err(e) => lock(state).push_log("warn", format!("停靠失败，继续前台挂机：{e}")),
                            }
                        } else if !resize_ok {
                            tick.park_after_resize = false;
                        }
                    }
                }
            }
            {
                let mut st = lock(state);
                st.yolo_inference_ms = vision.yolo.as_ref().map(|e| e.last_infer_ms).filter(|ms| *ms > 0.);
                st.ocr_inference_ms = vision.ocr_timings().map(|t| (t.detect + t.recognize).as_secs_f64() * 1000.).filter(|ms| *ms > 0.);
                let telemetry = &mut st.diagnostic_telemetry;
                telemetry.last_progress_fault = fault;
                if let Some(p) = popup {
                    if !telemetry.last_popup.as_ref().is_some_and(|prev|
                        prev.kind == p.kind && prev.basis == p.basis && prev.blocked_reason == p.blocked_reason)
                    {
                        telemetry.last_popup = Some(super::super::host_state::PopupTelemetry {
                            kind: p.kind.into(), basis: p.basis.into(), blocked_reason: p.blocked_reason,
                        });
                    }
                }
                if !had_error && (observed || decision_code.is_some()) {
                    if observed && live.0 {
                        telemetry.observe_current_input(counters.10, live.3, counters.5.as_deref());
                    }
                    telemetry.record_decision(super::super::host_state::LiveDecision {
                        frame: live.3, task: counters.5.clone(), fresh: live.0, notice: live.1, detail: live.2,
                        code: decision_code, consecutive: 1,
                    });
                } else if had_error { telemetry.decision = None; }
                if let Some((at_ms, submitted, game_read)) = input {
                    telemetry.record_input(super::super::host_state::InputTimelineEntry {
                        frame: live.3, task: counters.5.clone(), observed_frame: None, delayed_page: None, delayed_frame: None,
                        at_ms, submitted, game_read,
                        action: action_desc.as_deref().unwrap_or("input_error").chars().take(96).collect(),
                        page_before: counters.10.into(), page_after: String::new(),
                        fault_cause: (!submitted).then(|| "input_submit_failed".into()),
                    });
                }
                if let Some(action) = action_desc {
                    // 动作序列日志：PerfTrace 每 60s 才一条，出问题时日志里只剩
                    // 一串“挂机中”什么也看不出——用户实机“依旧不行”时无法判断
                    // 到底按没按 B、按了几下。动作类型变化记一条（Wait 与具体
                    // 按键交替时不重复），1.2s 节流防比赛中 IdleTap 刷屏。
                    let kind = action.split('(').next().unwrap_or("");
                    let prev_kind = st
                        .last_action
                        .as_deref()
                        .map(|s| s.split('(').next().unwrap_or(""));
                    let due = st
                        .last_action_log_at
                        .is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(1200));
                    if prev_kind != Some(kind) && due {
                        st.last_action_log_at = Some(Instant::now());
                        st.push_log("info", format_action_log(&action));
                    }
                    st.last_action = Some(action);
                    st.last_action_info = action_info;
                    if last_step_errored {
                        st.last_error = None;
                    }
                }
                last_step_errored = had_error;
                if let Some(err) = error_desc.clone() {
                    st.note_error(err);
                }
                // 停机原因：既进运行日志（用户能翻到），也进 `stop_reason`
                // 供挂机页/首页显示「停止原因」。用户自己按停止时没有原因，
                // 这里保持 `None`，界面按普通停止显示。
                if let Some(note) = stop_note.clone() {
                    st.note_stop_reason(note);
                }
                // 缓存写回（合入 HEAD 的 `bot_status` 缓存读）：与降级循环同口径。
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.transition(SessionEvent::Pause(counters.4));
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32; // O1: counters.6 已是数值版组别
                st.rating = counters.7 as i32;
                st.current_match_id = counters.8;
                st.last_screen = Some(counters.10.to_string());
                st.last_page_kind = Some(counters.12.1.code());
                st.stud_progress = counters.13;
                st.task_status.update(counters.11, counters.4);
                st.task_status.pressure_sources = sources.filter(|_| !counters.4);
                capture_pending = st.task_status.capture_attempts > 0;
                st.capture_active = Some(tick.capturer.backend_name());
                st.engine_stopped = stopped;
                apply_side_channel(&mut st, &outcome);
                if let (Some(completed), Some(next)) =
                    (&outcome.queue_task_completed, &outcome.handoff_switched)
                {
                    if st.rotation_owner.is_some() {
                        let stats = (st.matches_done, st.key_matches, st.maxed_count);
                        match super::super::rotation::on_seamless_handoff(
                            &mut st.rotation_view,
                            completed,
                            next,
                            stats,
                        ) {
                            Ok(Some(log_line)) => {
                                st.rotation_view.previous_task = Some(serde_json::json!({
                                    "task": completed, "next": next, "inputs": st.diagnostic_telemetry.recent_inputs,
                                }));
                                st.push_log("info", log_line);
                            }
                            Ok(None) => {}
                            Err(reason) => {
                                if let Some(owner) = &st.rotation_owner {
                                    owner.store(true, Ordering::Release);
                                }
                                stop.store(true, Ordering::Release);
                                st.note_error(reason.to_owned());
                                st.note_stop_reason(reason.to_owned());
                                checkpoint_update = None;
                            }
                        }
                    }
                }
            }
            let stop_reason_snap = stop_note.or_else(|| lock(state).stop_reason.clone());
            // G23：观测状态变迁（场次/满级/停机/错误）。
            // P2-9：开赛事件——新增开赛时记一条运行日志（通知通道待 Feed 接线）。
            let new_starts = tick.watcher.observe(
                &tick.notify,
                counters.0,
                counters.1,
                counters.3,
                counters.9,
                stopped,
                error_desc.as_deref(),
                stop_reason_snap.as_deref(),
            );
            if new_starts > 0 {
                lock(state).push_log(
                    "info",
                    format!("比赛开始（累计开赛 {} 场）", counters.9),
                );
            }
            // 透明穿透只使用上面的持续黑帧计时，避免三次慢采样提前解除停靠。
            if park_restore && !tick.backend_wgc
                && !matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough)
                && tick.parker.take().is_some()
            {
                tick.blind_unparked = true;
                lock(state).push_log("info", "持续黑屏，本次挂机已关闭后台停靠。");
            }
            // G39 + G25-②: snapshot only. PNG encoding and all disk I/O
            // occur on the bounded diagnostic writer, even during a fault.
            if dump {
                tick.diagnostics.dump(&tick.ring, state);
            }
            if had_error || ocr_miss.is_some() || hard_case.is_some() {
                let cfg = lock(engine).as_ref().map(|e| e.config().learning.clone());
                if let Some(lc) = cfg.filter(|cfg| cfg.collect_suspicious) {
                    tick.diagnostics.unpaired(
                        &tick.ring,
                        state,
                        &tick.sampling,
                        error_desc.as_deref().or(ocr_miss).or(hard_case.as_deref()).unwrap_or_default(),
                        lc.throttle_seconds.max(1) as u64,
                        lc.max_frames_per_day.max(1) as u32,
                    );
                }
            }
            // A due manual sample retries on later ticks if evidence was
            // cached, absent, or black. Nothing is written to the training directory.
            if let Some(paired) = sample {
                if let Some(run) = tick.collection.as_ref() {
                    run.sample(paired, Instant::now());
                } else if let Some(ticket) = manual_ticket {
                    sampling::enqueue_manual(&tick.sampling, ticket, paired);
                }
            }
            Some((stopped, had_error, outcome.restart_requested))
        }));
        if steam_blocked || tick.steam_input.as_ref().is_some_and(|session| !session.verified()) {
            stop_for_changed_steam_account(state, stop);
            break StopReason::SteamAccountChanged;
        }
        match tick_result {
            Ok(None) => break StopReason::EngineStop,
            Ok(Some((stopped, had_error, restart_requested))) => {
                apply_finished_match(engine, state, tick.archive.as_ref());
                if let Some(value) = checkpoint_update { recorder.persist(&tick.data_dir, value); }
                if stopped {
                    // The request may arrive after the last step but before its
                    // status is published. Recheck it before queue completion.
                    let still_stopped = {
                        let mut guard = lock(engine);
                        if let Some(e) = guard.as_mut() {
                            apply_pending_finish_current(e, state);
                            e.is_stopped()
                        } else { true }
                    };
                    if !still_stopped { continue; }
                    if lock(engine).as_ref().is_some_and(BotEngine::finish_current_match_stopped) {
                        let st = lock(state);
                        if let Some(owner) = st.rotation_owner.as_ref() {
                            owner.store(true, Ordering::Release);
                        }
                    }
                    engine_stopped = true;
                    break StopReason::EngineStop;
                }
                if let Some(reason) = runtime_ops::reload_or_schedule_vision(
                    engine,
                    state,
                    stop,
                    pad,
                    tick,
                    vision,
                    &plan,
                    &mut adaptive,
                    &mut load,
                    reload_requested,
                    change,
                ) {
                    break reason;
                }
                // G32：虚拟手柄提交失败计数与重建（3 次失败重建，
                // 2 次重建失败记错停机；返回 true = 已放弃）。
                if handle_pad_rebuild(engine, state, pad, tick, now, stop) {
                    break StopReason::EngineStop;
                }
                // G11：场景请求重启 → 在 worker 循环内执行重启编排。
                if restart_requested {
                    if tick.collection.is_some() {
                        lock(state).note_error("采集期间不自动重启游戏。已停止以保留现场。".into());
                        break StopReason::EngineStop;
                    }
                    lock(state).transition(SessionEvent::Activity(WorkerActivity::Restarting));
                    let (ok, _) = do_restart_game(engine, state, tick, stop);
                    lock(state).transition(SessionEvent::Activity(WorkerActivity::Running));
                    tick.game_gone_since = None;
                    tick.last_game_check = Some(Instant::now());
                    if !ok {
                        // 杀不干净时继续跑（C# 口径：不因重启失败停机，
                        // 场景保持请求标记、熔断 3 次后停用）；
                        // 拉起/等窗失败时 do_restart 已记 error，引擎侧熔断后
                        // 会自停，这里只记一条日志并继续循环。
                        lock(state).push_log("info", "重启游戏未成功（原因见上条日志），继续挂机");
                    }
                    // 重启后（无论成败）不补睡，直接进下一拍。
                    continue;
                }
                // G24：停靠盲视看门狗（每拍检查，间隔 ≥1s 才计一次）。
                let fresh_frame_black = tick.capturer.frame_black();
                if fresh_frame_black == Some(false) {
                    if verifying_unpark {
                        verifying_unpark = false;
                        lock(state).push_log("info", "游戏画面已恢复。本次挂机不再停靠，下次启动仍按原设置运行。");
                    }
                    tick.last_hwnd_gone = None;
                    tick.capture_retry.recovered();
                    if capture_pending && !tick.rebind_required {
                        lock(state).task_status.finish_capture();
                    }
                }
                if tick.parker.is_some()
                    && !tick.backend_wgc
                    && !matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough)
                    && !tick.blind_unparked
                    && fresh_frame_black
                        .is_some_and(|black| tick.blind.observe(true, false, black, now))
                {
                    if let Some(p) = tick.parker.take() {
                        drop(p);
                        tick.blind_unparked = true;
                        lock(state).push_log(
                            "info",
                            "停靠盲视：连续 3 帧全黑，已还原游戏窗口（本会话不再停靠）",
                        );
                    }
                }
                // 成功时 `run_step` 自带 200ms 取帧超时做节拍，不再补睡；
                // 连续报错时渐进退避（上限 1s，分段响应停机信号），恢复正常拍立即归零。
                if had_error {
                    consecutive_tick_errors = consecutive_tick_errors.saturating_add(1);
                    let wait_ms = error_backoff_ms(consecutive_tick_errors);
                    let mut slept = 0u64;
                    while slept < wait_ms && !stop.load(Ordering::Acquire) {
                        let slice = (wait_ms - slept).min(50);
                        thread::sleep(Duration::from_millis(slice));
                        slept += slice;
                    }
                } else {
                    consecutive_tick_errors = 0;
                }
            }
            Err(e) => {
                pad.panic_release();
                drop(tick.parker.take());
                lock(state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
    };
    (engine_stopped, reason)
}
