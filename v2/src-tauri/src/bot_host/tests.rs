#[test]
fn overlapping_measurement_cannot_reset_cancellation() {
    let state = super::AtomicU8::new(super::MEASURE_IDLE);
    let first = super::MeasureRun::begin(&state).unwrap();
    assert!(super::MeasureRun::begin(&state).is_err());
    super::MeasureRun::cancel(&state);
    assert!(first.cancelled());
    assert!(super::MeasureRun::begin(&state).is_err());
    assert!(first.cancelled());
    drop(first);
    super::MeasureRun::cancel(&state);
    let next = super::MeasureRun::begin(&state).unwrap();
    assert!(!next.cancelled());
}

#[cfg(target_os = "windows")]
use super::worker::wait_for_game_window_stop_aware;
use super::*;

#[test]
fn panicking_blocking_task_yields_err() {
    // P1-7：阻塞任务 panic 应变成 Err，而不是让调用方 panic/永久挂起。
    let result: Result<i32, String> = tauri::async_runtime::block_on(join_blocking(
        tauri::async_runtime::spawn_blocking(|| -> i32 { panic!("boom-panic-test") }),
    ));
    let err = result.expect_err("panic 的阻塞任务应返回 Err");
    assert!(err.contains("阻塞任务失败"), "错误应说明阻塞任务失败：{err}");
}

#[test]
fn stop_during_startup_cancels_only_the_admitted_generation() {
    let state = Arc::new(Mutex::new(HostState {
        starting: true,
        ..HostState::default()
    }));
    let first = Arc::clone(&lock(&state).stop);
    assert!(startup_result(&lock(&state), &first, false).is_ok());
    let status = stop_inner_with_timeout(&state, &Arc::new(Feed::new()), Duration::ZERO);
    assert!(status.stop_pending);
    assert_eq!(status.session_phase, "stopping");
    assert!(!status.running);
    assert!(first.load(Ordering::Acquire));
    assert_eq!(startup_result(&lock(&state), &first, false).unwrap_err(), "启动已取消");
    let second = Arc::new(AtomicBool::new(false));
    lock(&state).stop = Arc::clone(&second);
    assert!(startup_result(&lock(&state), &first, false).is_err());
    assert!(startup_result(&lock(&state), &second, false).is_ok());
}

#[test]
fn stalled_capture_or_ocr_does_not_hold_status_or_stop() {
    use std::sync::mpsc;
    let state = Arc::new(Mutex::new(HostState::default()));
    let stop = Arc::clone(&lock(&state).stop);
    let engine = Arc::new(Mutex::new(()));
    let worker_engine = Arc::clone(&engine);
    let worker_stop = Arc::clone(&stop);
    let (ready_tx, ready_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        // Same lock scope as the Windows worker during capture/OCR.
        let _engine = lock(&worker_engine);
        ready_tx.send(()).unwrap();
        resume_rx.recv().unwrap();
        assert!(worker_stop.load(Ordering::Acquire));
    });
    {
        let mut st = lock(&state);
        st.running = true;
        st.active_scenario = Some("weekly".into());
        st.worker = Some(handle);
    }
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(engine.try_lock().is_err());
    assert!(status_snapshot(&state).running);
    let (done_tx, done_rx) = mpsc::channel();
    let cmd_state = Arc::clone(&state);
    let command = thread::spawn(move || {
        let result = stop_inner_with_timeout(&cmd_state, &Arc::new(Feed::new()), Duration::from_millis(30));
        done_tx.send(result).unwrap();
    });
    let status = done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(stop.load(Ordering::Acquire));
    assert!(!status.running);
    assert!(status.stop_pending);
    assert!(status.stop_reason.as_deref().unwrap().contains("后台仍卡"));
    assert!(state.lock().unwrap().worker.is_some(), "hung worker must remain tracked");
    resume_tx.send(()).unwrap();
    command.join().unwrap();
    let worker = lock(&state).worker.take().unwrap();
    worker.join().unwrap();
    assert!(!status_snapshot(&state).stop_pending);
}

#[test]
fn update_handoff_keeps_start_blocked_and_checks_real_worker_exit() {
    let host = BotHost::new();
    let (release, block) = std::sync::mpsc::channel::<()>();
    lock(&host.state).worker = Some(thread::spawn(move || { let _ = block.recv(); }));
    let guard = host.begin_update_quiesce().unwrap();
    assert!(!host.quiesced_for_update(), "running=false alone is not enough");
    assert!(host.start("intl").unwrap_err().contains("正在安装更新"));
    release.send(()).unwrap();
    let handle = lock(&host.state).worker.take().unwrap();
    handle.join().unwrap();
    assert!(host.quiesced_for_update());
    drop(guard);
    assert!(!lock(&host.state).updating);
}

#[test]
fn session_status_distinguishes_wait_restart_and_stop() {
    let state = Arc::new(Mutex::new(HostState::default()));
    assert_eq!(status_snapshot(&state).session_phase, "idle");
    {
        let mut st = lock(&state);
        st.starting = true;
        st.session_generation = 2;
    }
    assert_eq!(status_snapshot(&state).session_phase, "starting");
    {
        let mut st = lock(&state);
        st.starting = false;
        st.running = true;
    }
    assert_eq!(status_snapshot(&state).session_phase, "waiting_for_game");
    lock(&state).worker_activity = WorkerActivity::Restarting;
    assert_eq!(status_snapshot(&state).session_phase, "restarting");
    lock(&state).stopping = true;
    let status = status_snapshot(&state);
    assert_eq!(status.session_phase, "stopping");
    assert_eq!(status.session_generation, 2);
}

#[test]
fn rejects_colliding_hotkeys_and_keeps_distinct_actions() {
    use v2_input::hotkey::{match_hotkey, HotkeyAction};
    let mut cfg = v2_core::config::HotkeyConfig::default();
    cfg.resume_virtual_key = cfg.virtual_key;
    cfg.resume_modifiers = cfg.modifiers;
    assert!(input_hotkey_config(&cfg).is_err());
    cfg.resume_modifiers |= 4;
    let binding = input_hotkey_config(&cfg).unwrap();
    assert_eq!(match_hotkey(&binding, binding.virtual_key, binding.modifiers, false),
        Some(HotkeyAction::PauseStop));
    assert_eq!(match_hotkey(&binding, binding.resume_virtual_key, binding.resume_modifiers, false),
        Some(HotkeyAction::Resume));
}

#[test]
fn pause_and_hot_config_acknowledge_without_waiting_for_blocked_engine() {
    use std::sync::mpsc;
    let dir = std::env::temp_dir().join(format!(
        "v2-pending-controls-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
    ));
    // Keep the process-global log writer on the same path as the other
    // host tests; only config writes use this test's isolated directory.
    let mut host = BotHost::new();
    host.data_dir = dir.clone();
    let host = Arc::new(host);
    let original = AppConfig::default();
    let mut engine = BotEngine::new(original.clone());
    for scenario in all_scenarios() {
        engine.register(scenario);
    }
    assert!(engine.set_active("intl"));
    *lock(&host.engine) = Some(engine);
    lock(&host.state).running = true;

    let (locked_tx, locked_rx) = mpsc::channel();
    let (unlock_tx, unlock_rx) = mpsc::channel();
    let blocked = Arc::clone(&host);
    let worker = thread::spawn(move || {
        let mut engine = lock(&blocked.engine);
        locked_tx.send(()).unwrap();
        unlock_rx.recv().unwrap();
        apply_pending_controls(engine.as_mut().unwrap(), &blocked.state);
    });
    locked_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (result_tx, result_rx) = mpsc::channel();
    let client = Arc::clone(&host);
    let control = thread::spawn(move || {
        let first = client.pause();
        let switch = client.switch_scenario("intlladder").unwrap();
        let mut cfg = original;
        cfg.dry_run = !cfg.dry_run;
        let receipt = client.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
        result_tx.send((first, switch, receipt, cfg.dry_run)).unwrap();
    });
    let result = result_rx.recv_timeout(Duration::from_secs(3));
    // Always unblock the simulated native call, even when the assertion is about latency.
    unlock_tx.send(()).unwrap();
    worker.join().unwrap();
    control.join().unwrap();
    let (first, switch, receipt, dry_run) = result.expect("controls waited for stalled engine");
    assert!(!first.paused);
    assert_eq!(first.pause_pending, Some(true));
    assert_eq!(switch.scenario_pending.as_deref(), Some("intlladder"));
    assert!(receipt.pending);
    assert!(receipt.applied.is_empty());
    let confirmed = host.status();
    assert!(confirmed.paused);
    assert_eq!(confirmed.pause_pending, None);
    assert_eq!(confirmed.scenario_pending, None);
    assert_eq!(confirmed.active_scenario.as_deref(), Some("intlladder"));
    assert!(!confirmed.config_pending);
    assert!(confirmed.config_applied.is_some_and(|report| report.applied.contains(&"dry_run".into())));
    assert_eq!(lock(&host.engine).as_ref().unwrap().config().dry_run, dry_run);
    let resume = host.resume();
    assert!(resume.paused);
    assert_eq!(resume.pause_pending, Some(false));
    apply_pending_controls(lock(&host.engine).as_mut().unwrap(), &host.state);
    assert!(!host.status().paused);
    lock(&host.state).running = false;
    drop(host);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn paused_manual_step_cannot_cross_pending_or_active_scenario_handoff() {
    let host = BotHost::new();
    let mut engine = BotEngine::new(AppConfig::default());
    for scenario in all_scenarios() { engine.register(scenario); }
    assert!(engine.set_active("intl"));
    engine.set_paused(true);
    let from = host.state.clone();
    {
        let mut st = lock(&from);
        st.running = true;
        st.paused = true;
        st.active_scenario = Some("intl".into());
    }
    // Stage A: a manual step has already been delivered to the paused engine.
    step_inner(&from);
    apply_pending_controls(&mut engine, &from);
    assert!(engine.step_pending());
    // Queue B, then request a step while the switch is not yet committed.
    host.switch_scenario("intlladder").unwrap();
    assert!(lock(&from).pause_signal.load(Ordering::Acquire));
    step_inner(&from);
    assert!(!lock(&from).pending_step);
    apply_pending_controls(&mut engine, &from);
    assert!(engine.is_paused());
    assert_eq!(engine.active_scenario_id(), Some("intlladder"));
    assert!(!engine.step_pending());
    assert!(!lock(&from).pending_step);
    assert!(lock(&from).pending_scenario.is_none());
    // B may receive a new deliberate step, but a subsequent direct switch
    // (scenario queue handoff) must also revoke it.
    step_inner(&from);
    apply_pending_controls(&mut engine, &from);
    assert!(engine.step_pending());
    assert!(engine.set_active("intl"));
    assert!(!engine.step_pending());
    assert!(engine.is_paused());
    lock(&from).running = false;
}

#[test]
fn finish_current_request_works_with_worker_owned_engine_and_is_idempotent() {
    use v2_bot::{Observation, Word};
    let host = BotHost::new();
    let cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg);
    for scenario in all_scenarios() { engine.register(scenario); }
    assert!(engine.set_active("intl"));
    let obs = Observation {
        words: vec![
            Word { text: "上半场".into(), x: 0.10, y: 0.10, w: 0.10, h: 0.04, score: 0.9 },
            Word { text: "00:12".into(), x: 0.20, y: 0.10, w: 0.10, h: 0.04, score: 0.9 },
        ],
        width: 1280, height: 720, ..Default::default()
    };
    let _ = engine.tick(&obs);
    let id = engine.current_match_id().expect("match must be recognized").to_string();
    // Exact production topology: running engine lives in the worker only,
    // not in the host's idle slot.
    assert!(lock(&host.engine).is_none());
    {
        let mut st = lock(&host.state);
        st.transition(SessionEvent::Begin);
        st.transition(SessionEvent::Started);
        st.current_match_id = Some(id.clone());
    }
    assert!(request_finish_current_inner(&host.state).unwrap().finish_current_pending);
    assert!(request_finish_current_inner(&host.state).unwrap().finish_current_pending);
    assert_eq!(lock(&host.state).finish_current_request.as_deref(), Some(id.as_str()));
    apply_pending_controls(&mut engine, &host.state);
    assert!(host.status().finish_current_pending);
    assert!(lock(&host.state).finish_current_request.is_none());
    // Repeating the IPC after worker confirmation must not enqueue again.
    assert!(request_finish_current_inner(&host.state).unwrap().finish_current_pending);
    assert!(lock(&host.state).finish_current_request.is_none());
    assert!(engine.request_finish_current_match_for(&id));
    lock(&host.state).transition(SessionEvent::Finished);
    assert!(!host.status().finish_current_pending);
}

#[test]
fn finish_current_request_clears_stale_id_and_does_not_cross_sessions() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let mut engine = BotEngine::new(AppConfig::default());
    assert!(request_finish_current_inner(&state).is_err());
    {
        let mut st = lock(&state);
        st.transition(SessionEvent::Begin);
        st.transition(SessionEvent::Started);
    }
    assert!(request_finish_current_inner(&state).is_err());
    lock(&state).current_match_id = Some("stale".into());
    assert!(request_finish_current_inner(&state).unwrap().finish_current_pending);
    apply_pending_finish_current(&mut engine, &state);
    assert!(!status_snapshot(&state).finish_current_pending);
    assert!(!engine.is_stopped());
    assert!(request_finish_current_inner(&state).unwrap().finish_current_pending);
    lock(&state).transition(SessionEvent::StopRequested);
    apply_pending_finish_current(&mut engine, &state);
    {
        let mut st = lock(&state);
        st.transition(SessionEvent::Finished);
        st.transition(SessionEvent::Joined);
        st.transition(SessionEvent::Begin);
        assert!(st.finish_current_request.is_none());
        assert!(!st.finish_current_pending);
    }
}

#[test]
fn notify_watcher_reports_match_starts() {
    // P2-9：开赛计数上涨时返回新增次数；其余计数不变时返回 0。
    // Feed 未 session_start 时事件方法为空操作，只验计数逻辑。
    let feed = Feed::new();
    let mut w = NotifyWatcher::from_state(&HostState::default());
    assert_eq!(w.observe(&feed, 0, 0, 0, 0, false, None, None), 0);
    assert_eq!(w.observe(&feed, 0, 0, 0, 1, false, None, None), 1);
    assert_eq!(w.observe(&feed, 0, 0, 0, 1, false, None, None), 0);
    assert_eq!(w.observe(&feed, 0, 0, 0, 3, false, None, None), 2);
    // 开赛计数不影响场次/满级 watch：场次上涨仍走 match_done 路径（无 panic 即过）。
    assert_eq!(w.observe(&feed, 1, 0, 0, 3, false, None, None), 0);
}

#[test]
fn list_modules_matches_registry() {
    let modules = list_modules();
    // W3-A 注册了 intlswaptest / intlmanualsample 后总数为 7：
    // 5 个核心 id 在位 + 总数 ≥5（不要锁死总数，注册表是唯一来源）。
    assert!(modules.len() >= 5, "模块总数应 ≥5，实际 {}", modules.len());
    let ids: Vec<&str> = modules.iter().map(|m| m.id).collect();
    for core in [
        "intl",
        "intlweekly",
        "intlladder",
        "intlstudbuy",
        "intlstudtrain",
    ] {
        assert!(ids.contains(&core), "核心模块 {core} 应在注册表");
    }
    assert!(
        ids.contains(&"intlswaptest"),
        "intlswaptest 应已注册（G36）"
    );
    assert_eq!(modules[0].id, "intl");
    assert_eq!(modules[1].id, "intlweekly");
    assert_eq!(modules[2].id, "intlladder");
    assert_eq!(modules[3].id, "intlstudbuy");
    assert_eq!(modules[4].id, "intlstudtrain");
    assert!(modules[0].handoff_eligible);
    assert!(!modules[1].handoff_eligible);
    // snake_case 序列化：display_name / handoff_eligible（与前端一致）。
    let json = serde_json::to_value(modules[0]).unwrap();
    assert_eq!(json["display_name"], "我的联赛");
    assert_eq!(json["handoff_eligible"], true);
}

#[test]
fn parking_settings_patch_moves_only_on_switch_even_while_paused() {
    use crate::parker::{ParkingLifecycle, ParkingTransition::*};
    let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("v2-park-settings-{}-{nonce}", std::process::id()));
    let mut host = BotHost::new();
    host.data_dir = dir.clone();
    let mut cfg = AppConfig::default();
    cfg.background_parking.enabled = true;
    host.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
    let mut engine = BotEngine::new(cfg);
    let mut parking = ParkingLifecycle::new(true, false);
    lock(&host.state).running = true;
    for paused in [true, false] {
        lock(&host.state).pending_pause = Some(paused);
        apply_pending_controls(&mut engine, &host.state);
        assert_eq!(engine.is_paused(), paused);
        assert_eq!(parking.plan(engine.config().background_parking.enabled, true), None);
        for enabled in [false, true] {
            host.write_config(serde_json::json!({"BackgroundParking": {"Enabled": enabled}}), true).unwrap();
            assert!(lock(&host.state).config_pending);
            apply_pending_controls(&mut engine, &host.state);
            assert_eq!(engine.is_paused(), paused);
            assert_eq!(engine.config().background_parking.enabled, enabled);
            assert_eq!(host.load_config().background_parking.enabled, enabled);
            assert_eq!(parking.plan(enabled, !enabled), if enabled { TryPark } else { ShowDisabled });
            parking.complete();
            let st = lock(&host.state);
            let receipt = st.config_applied.as_ref().unwrap();
            assert!(receipt.applied.iter().any(|k| k == "background_parking.enabled"));
            assert!(!receipt.needs_restart.iter().any(|k| k.starts_with("background_parking")));
            assert!(st.running && !st.config_pending);
        }
    }
    lock(&host.state).running = false;
    drop(host);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn set_config_returns_hot_apply_receipt() {
    // 未在跑时：写盘成功，回执 applied/needs_restart 为空，并说明下次启动生效。
    let host = BotHost::new();
    let cfg = host.config_json();
    let result = host.save_config(cfg).expect("写盘应成功");
    assert!(result.applied.is_empty());
    assert!(result.needs_restart.is_empty());
    assert!(result.message.contains("下次启动"));
    let json = serde_json::to_value(&result).unwrap();
    assert_eq!(json["applied"], serde_json::Value::Array(vec![]));
    assert_eq!(json["needs_restart"], serde_json::Value::Array(vec![]));
}

#[test]
fn preview_frame_errors_without_frame() {
    let host = BotHost::new();
    assert!(host.preview_frame().is_err());
}

/// 独立预览：闲置时状态如实报未运行、无帧、无错误。
#[test]
fn preview_status_idle_reports_not_running() {
    let host = BotHost::new();
    let s = host.preview_status();
    assert!(!s.running);
    assert!(!s.has_frame);
    assert!(!s.black);
    assert!(!s.stale);
    assert!(s.error.is_none());
}

/// 独立预览：Linux 上捕获本身不支持，开启即明确拒绝（不是静默无帧）。
#[test]
#[cfg(not(target_os = "windows"))]
fn preview_start_rejected_on_linux() {
    let host = BotHost::new();
    let err = host
        .preview_start()
        .expect_err("Linux 上应拒绝开启独立预览");
    assert!(err.contains("仅支持 Windows"), "实际：{err}");
}

/// 独立预览：停止是幂等的（没开过也安全）。
#[test]
fn preview_stop_is_idempotent() {
    let host = BotHost::new();
    host.preview_stop().unwrap();
    host.preview_stop().unwrap();
    assert!(!host.preview_status().running);
}

#[test]
fn weekday_label_known_dates() {
    // 2026-12-04 是周五（与 v2-core 的 CalDate 单测同一基准）。
    let friday = CalDate {
        year: 2026,
        month: 12,
        day: 4,
    };
    assert_eq!(weekday_label(friday), "周五");
    assert_eq!(weekday_label(friday.add_days(-1)), "周四");
    assert_eq!(weekday_label(friday.add_days(2)), "周日");
    assert_eq!(
        weekday_label(CalDate {
            year: 1970,
            month: 1,
            day: 1
        }),
        "周四"
    );
}

#[test]
fn runtime_log_hides_diagnostics_and_keeps_progress_and_errors() {
    use super::runtime_log_text;
    assert_eq!(runtime_log_text("info", "[比赛页定位] backend=wgc age=28ms"), None);
    assert_eq!(runtime_log_text("info", "[AI天梯] 界面=None/MatchHub · 词10=比赛"), None);
    assert_eq!(runtime_log_text("info", "手柄 方向右（等待 350ms）"), None);
    assert_eq!(runtime_log_text("info", "界面：比赛页（OCR 25 词 / YOLO 1 框）"), Some("界面：比赛页"));
    assert_eq!(runtime_log_text("info", "等待 eFootball 窗口打开并还原"), Some("等待 eFootball 窗口打开并还原"));
    assert_eq!(runtime_log_text("warn", "[周活动] 识别失败，已停止"), Some("[周活动] 识别失败，已停止"));
}

#[test]
fn log_entry_json_keeps_old_shape_and_carries_structured_fields() {
    // B2：未填结构化字段时 JSON 与原来一字不差（旧前端只读 ts/level/message）。
    // 注意：`BotHost::new` 会先写一行“应用启动”进环，这里按 message
    // 找条目，不锁死环内总数。
    let host = BotHost::new();
    host.log("info", "hello");
    let logs = host.logs(10);
    let hello = logs
        .iter()
        .find(|l| l.message == "hello")
        .expect("hello 应进环");
    let json = serde_json::to_value(hello).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "ts": hello.ts,
            "level": "info",
            "message": "hello",
        })
    );
    // 填了结构化字段时同样进环，`get_logs` 与 `bot-event` 同源。
    host.log_full(
        "info",
        "bot_host",
        "lifecycle",
        "start",
        Some("intl".to_string()),
        "启动场景 intl",
    );
    let logs = host.logs(10);
    let started = logs
        .iter()
        .find(|l| l.message == "启动场景 intl")
        .expect("启动场景 intl 应进环");
    let json = serde_json::to_value(started).unwrap();
    assert_eq!(json["module"], "bot_host");
    assert_eq!(json["kind"], "lifecycle");
    assert_eq!(json["action"], "start");
    assert_eq!(json["session_id"], "intl");
    assert_eq!(json["message"], "启动场景 intl");
}

#[test]
fn completed_workshop_is_in_log_but_only_incomplete_stops_are_issues() {
    let state = Arc::new(Mutex::new(HostState::default()));
    for message in ["球员购买任务已完成，自动停止挂机", "已完成 1 次球员培训，达到设定数量"] {
        lock(&state).note_terminal_reason(message.into(), true);
        assert!(status_snapshot(&state).recent_issue.is_none());
        assert!(logs_inner(&state, 8).iter().any(|e| e.level == "info" && e.message.contains(message)));
    }
    lock(&state).note_terminal_reason("未核验筛选列表末尾，完成 1 次培训后已停止".into(), false);
    assert_eq!(status_snapshot(&state).recent_issue.unwrap().level, "warn");
}

#[test]
fn verified_match_boundary_is_information_but_unverified_stops_still_warn() {
    let state = Arc::new(Mutex::new(HostState::default()));
    lock(&state).note_terminal_reason("本场已结算，已按请求停止挂机".into(), false);
    assert!(status_snapshot(&state).recent_issue.is_none());
    assert_eq!(status_snapshot(&state).stop_reason.as_deref(), Some("本场已结算，已按请求停止挂机"));
    for reason in ["本场已结束，未核验结算返回；已停止且不再开赛", "比赛画面长时间未确认，已停止且未记为结算完成"] {
        lock(&state).note_terminal_reason(reason.into(), false);
        let issue = status_snapshot(&state).recent_issue.unwrap();
        assert!(issue.level == "warn" && issue.message.contains(reason));
    }
}

#[test]
fn completed_weekly_stops_are_visible_without_becoming_an_issue() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let completed = v2_bot::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON;
    lock(&state).note_stop_reason(completed.into());
    assert_eq!(status_snapshot(&state).stop_reason.as_deref(), Some(completed));
    assert!(status_snapshot(&state).recent_issue.is_none());
    assert!(logs_inner(&state, 8).iter().any(|entry|
        entry.level == "info" && entry.message.contains(completed)));

    let gap = "游戏进程已退出，自动停止挂机";
    lock(&state).note_stop_reason(gap.into());
    lock(&state).note_stop_reason(completed.into());
    let status = status_snapshot(&state);
    let issue = status.recent_issue.expect("a real failure stays visible");
    assert_eq!(issue.level, "warn");
    assert!(issue.message.contains(gap));
}

#[test]
fn bot_status_shape_is_snake_case() {
    let host = BotHost::new();
    let status = host.status();
    assert!(!status.running);
    assert!(!status.stopped);
    assert_eq!(status.active_scenario, None);
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["active_scenario"], serde_json::Value::Null);
    assert_eq!(json["matches_done"], 0);
    assert_eq!(json["last_error"], serde_json::Value::Null);
    // N17 / BotStatus 扩展：新字段 snake_case、无数据时填 false/0/空数组。
    assert_eq!(json["hotkey_available"], false);
    assert_eq!(json["maxed_count"], 0);
    assert_eq!(json["division"], 0);
    assert_eq!(json["rating"], 0);
    assert_eq!(json["warnings"], serde_json::Value::Array(vec![]));
}

#[test]
fn start_stop_cycle_updates_state_and_records_events() {
    // Windows 上游戏窗口最小化时，启动门禁会拒绝启停测试。
    #[cfg(target_os = "windows")]
    if crate::tools::game_window_minimized() {
        eprintln!("跳过：本机游戏窗口最小化，启动门禁按设计拒绝");
        return;
    }
    let host = BotHost::new();
    // 未知 id 拒绝。
    assert!(host.start("nope").is_err());
    // 未启动时 pause/resume/stop 都是无操作，只返回当前状态。
    assert!(!host.pause().running);
    assert!(!host.resume().running);
    assert!(!host.stop().running);
    assert!(host.switch_scenario("intl").is_err());

    let started = host.start("intl").unwrap();
    assert!(started.running);
    assert!(!started.stopped);
    assert_eq!(started.active_scenario.as_deref(), Some("intl"));
    // 无游戏窗口时，Windows 等待游戏，Linux 进入捕获不可用的降级循环。
    #[cfg(not(target_os = "windows"))]
    {
        let mut status = host.status();
        for _ in 0..40 {
            if status.last_error.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
            status = host.status();
        }
        assert!(status.running);
        assert!(status.last_error.is_some(), "降级循环应记录捕获不可用");
    }
    // 已在跑时再次 start 返回当前状态，不重启。
    let again = host.start("intlladder").unwrap();
    assert!(again.running);
    assert_eq!(again.active_scenario.as_deref(), Some("intl"));
    // 切场景（运行中）走 set_active。
    host.switch_scenario("intlladder").unwrap();
    let switch_deadline = Instant::now() + Duration::from_secs(4);
    while host.status().active_scenario.as_deref() != Some("intlladder") {
        assert!(Instant::now() < switch_deadline, "scenario switch was not confirmed: {:?}",
            host.logs(8).iter().map(|l| &l.message).collect::<Vec<_>>());
        thread::sleep(Duration::from_millis(20));
    }
    // Commands may return before the worker confirms the requested state.
    fn wait_for_pause(host: &BotHost, target: bool) {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let status = host.status();
            if status.paused == target && status.pause_pending.is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "pause/resume not confirmed: {status:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = host.pause();
    wait_for_pause(&host, true);
    assert!(host.step_once().paused);
    let _ = host.resume();
    wait_for_pause(&host, false);
    // 停止后 stopped=true，计数保持。
    let stopped = host.stop();
    assert!(!stopped.running);
    assert!(stopped.stopped);
    // 日志里有启动/切场景/停止事件，且无每节拍刷屏。
    let logs = host.logs(500);
    let messages: Vec<&str> = logs.iter().map(|l| l.message.as_str()).collect();
    assert!(messages.iter().any(|m| m.contains("启动场景 intl")));
    assert!(messages.iter().any(|m| m.contains("切换场景")));
    assert!(messages.iter().any(|m| m.contains("已停止")));
    assert!(
        logs.len() < 50,
        "生命周期日志不应刷屏，实际 {} 条",
        logs.len()
    );
}

#[test]
fn session_terminal_reports_the_engine_trigger_without_reusing_an_old_error() {
    let mut st = HostState {
        last_error: Some("较早的捕获失败".into()),
        ..Default::default()
    };
    let (_, unknown) = session_terminal_line(&st, StopReason::EngineStop);
    assert!(unknown.contains("停机触发条件：未记录具体触发条件"));
    assert!(!unknown.contains("较早的捕获失败"));

    st.stop_reason = Some("进度保护已停止挂机：原因未确认".into());
    let (_, known) = session_terminal_line(&st, StopReason::EngineStop);
    assert!(known.contains("停机触发条件：进度保护已停止挂机：原因未确认"));
    let (_, manual) = session_terminal_line(&st, StopReason::UserStop);
    assert!(manual.contains("原因=用户停止"));
    assert!(!manual.contains("进度保护"));
}

#[test]
fn format_stop_notice_includes_reason_only_when_present() {
    assert_eq!(
        NotifyWatcher::format_stop_notice(None, 4, 1, 2),
        "场次 4（关键 1）· 满级 2"
    );
    assert_eq!(
        NotifyWatcher::format_stop_notice(Some("   "), 4, 1, 2),
        "场次 4（关键 1）· 满级 2"
    );
    assert_eq!(
        NotifyWatcher::format_stop_notice(Some("用户手动停止"), 4, 1, 2),
        "原因：用户手动停止 · 场次 4（关键 1）· 满级 2"
    );
}

/// G31：一次启停在文件里留下配对的会话开始/终态行（Linux 走降级循环，
/// 终态原因=降级退出）；会话头带版本/系统/exe。
#[test]
fn file_log_session_lines_on_start_stop() {
    #[cfg(target_os = "windows")]
    if crate::tools::game_window_minimized() {
        eprintln!("跳过：本机游戏窗口最小化，启动门禁按设计拒绝");
        return;
    }
    #[cfg(target_os = "windows")]
    let waiting_for_game = crate::tools::find_game_window().is_none();
    let host = BotHost::new();
    let started = host.start("intl").expect("启动应成功");
    assert!(started.running);
    let stopped = host.stop();
    assert!(!stopped.running);
    // 终态行由 worker 线程的 finish_worker 写：最多等 2 秒让它落环。
    let mut terminal = None;
    for _ in 0..40 {
        let logs = host.logs(500);
        if let Some(l) = logs.iter().find(|l| l.message.contains("=== 会话结束")) {
            terminal = Some(l.message.clone());
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let terminal = terminal.expect("终态行应进内存环");
    #[cfg(not(target_os = "windows"))]
    assert!(
        terminal.contains("原因=降级退出"),
        "Linux 降级循环停机原因应为降级退出，实际：{terminal}"
    );
    #[cfg(target_os = "windows")]
    if waiting_for_game {
        assert!(
            terminal.contains("原因=用户停止"),
            "等待游戏窗口时应可由用户停止，实际：{terminal}"
        );
    }
    assert!(terminal.contains("场次 0"), "终态行应含场次汇总");
    assert!(terminal.contains("运行时长"), "终态行应含运行时长");
    // 文件里有配对的会话开始/终态行（当前段；同一进程内各测试共用一段）。
    let path = file_log::current_path().expect("文件日志应已初始化");
    let text = fs::read_to_string(&path).expect("日志文件应可读");
    assert!(text.contains("=== 会话开始"), "文件应有会话开始行");
    assert!(text.contains("=== 会话结束"), "文件应有会话结束行");
    assert!(
        text.contains(&format!("version: \"{}\"", crate::app_version::current())),
        "会话头应有版本"
    );
    assert!(text.contains("os: \""), "会话头应有系统");
}

/// 启动零日志：`BotHost::new`（应用启动）即写一行应用会话起始行；
/// 只打开应用、不启动挂机时文件里也不再只有会话头。
/// 行文刻意不含“=== 会话开始”（那是挂机会话的标记），不干扰
/// “上次会话未正常结束”检测。
#[test]
fn app_start_writes_session_start_line() {
    let _host = BotHost::new();
    let path = file_log::current_path().expect("文件日志应已初始化");
    let text = fs::read_to_string(&path).expect("日志文件应可读");
    let line = text
        .lines()
        .find(|l| l.contains("应用已就绪"))
        .expect("文件应有应用启动行");
    assert!(
        !line.contains(file_log::SESSION_START_MARKER),
        "应用启动行不应含挂机会话开始标记，实际：{line}"
    );
    // N14：启动行与原版同款——版本 + 系统 + 日志目录三要素齐全。
    assert!(
        line.contains(&format!("V{}", crate::app_version::current()))
            && line.contains("日志目录："),
        "启动行应含版本与日志目录，实际：{line}"
    );
}

/// G31：`finish_worker` 按传入原因写终态行，每个会话只写一次。
#[test]
fn finish_worker_writes_terminal_line_once() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let stop = lock(&state).stop.clone();
    {
        let mut st = lock(&state);
        st.session_start = Some(SystemTime::now());
        st.matches_done = 12;
        st.key_matches = 3;
        st.maxed_count = 1;
        st.running = true;
    }
    finish_worker(&state, &stop, StopReason::UserStop);
    assert!(!lock(&state).running);
    let terminal_logs = || logs_inner(&state, 10).into_iter().filter(|l| l.message.contains("=== 会话结束")).collect::<Vec<_>>();
    let logs = terminal_logs();
    assert_eq!(logs.len(), 1);
    assert!(
        logs[0].message.contains("=== 会话结束：原因=用户停止"),
        "终态行原因应为用户停止，实际：{}",
        logs[0].message
    );
    assert!(logs[0].message.contains("场次 12（关键 3）"));
    assert!(logs[0].message.contains("满级 1"));
    assert!(logs[0].message.contains("运行时长"));
    // 再调一次不重复写。
    finish_worker(&state, &stop, StopReason::UserStop);
    assert_eq!(terminal_logs().len(), 1);
    // 旧代线程的 finish_worker 不动新会话的状态。
    let other_stop = Arc::new(AtomicBool::new(false));
    finish_worker(&state, &other_stop, StopReason::EngineStop);
    assert_eq!(terminal_logs().len(), 1);
}

#[test]
fn finish_worker_clears_game_muted_flag_only_for_current_generation() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let stop = lock(&state).stop.clone();
    {
        let mut st = lock(&state);
        st.running = true;
        st.game_muted_by_bot = true;
    }
    let other_stop = Arc::new(AtomicBool::new(false));
    finish_worker(&state, &other_stop, StopReason::EngineStop);
    assert!(lock(&state).game_muted_by_bot);
    assert!(logs_inner(&state, 10).is_empty());

    finish_worker(&state, &stop, StopReason::EngineStop);
    assert!(!lock(&state).game_muted_by_bot);
    assert!(
        !logs_inner(&state, 10).is_empty(),
        "结束工作线程应写入取消游戏静音结果日志"
    );
}

/// P1-5：重启等窗 120s 可打断——stop 置位时立即放弃，不等满超时；
/// 未置位时窗口立即可见即返回；无窗口时等满短超时才返回 None。
/// Windows-only（`wait_for_game_window_stop_aware` 只在 Windows 编译）。
#[test]
#[cfg(target_os = "windows")]
fn restart_window_wait_aborts_on_stop() {
    // stop 已置位：即使窗口立即可见也立即放弃。
    let stop = Arc::new(AtomicBool::new(true));
    let found = wait_for_game_window_stop_aware(
        &|| Some((123, "eFootball".to_string())),
        &|_| Some((1280, 720)),
        &stop,
        Duration::from_secs(120),
    );
    assert!(found.is_none(), "stop 已置位时应立即放弃等窗口");
    // 未置位：窗口立即可见 → 立即返回。
    let stop = Arc::new(AtomicBool::new(false));
    let found = wait_for_game_window_stop_aware(
        &|| Some((123, "eFootball".to_string())),
        &|_| Some((1280, 720)),
        &stop,
        Duration::from_secs(120),
    );
    assert_eq!(found, Some((123, "eFootball".to_string())));
    // 无窗口：等满短超时才返回 None（不等 120s）。
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let found =
        wait_for_game_window_stop_aware(&|| None, &|_| None, &stop, Duration::from_millis(600));
    assert!(found.is_none());
    assert!(start.elapsed() < Duration::from_secs(5), "短超时应快速返回");
}

#[test]
fn daily_stats_missing_file_is_all_zero_week() {
    let host = BotHost::new();
    let stats = host.daily_stats(7, "all");
    assert_eq!(stats.days.len(), 7);
    assert_eq!(stats.week_total_matches, 0);
    assert_eq!(stats.week_total_minutes, 0.0);
    assert_eq!(stats.last_mode, "");
    // 日期连续 7 天、label 为星期简称。
    assert!(stats.days.iter().all(|d| d.label.starts_with('周')));
    assert!(stats.days.iter().all(|d| d.matches == 0));
    // 区间参数：30 天返回 30 条；超界钳制到 60 天。
    assert_eq!(host.daily_stats(30, "all").days.len(), 30);
    assert_eq!(host.daily_stats(0, "all").days.len(), 1);
    assert_eq!(host.daily_stats(999, "all").days.len(), 60);
}

/// 批量测速的结果要落到目标表上（真机踩到：测完「已测 160/155」但每行还显示 —），
/// 且「已测节点」只数服务器行，5 个 GitHub 验证域不计入。
#[test]
fn measured_latency_shows_on_target_list_and_counts_servers_only() {
    let host = BotHost::new();
    let targets = host.ensure_net_targets().expect("目标表应能加载");
    let servers: Vec<ProbeTarget> = targets
        .iter()
        .filter(|t| t.kind != TargetKind::Domain)
        .take(2)
        .cloned()
        .collect();
    let domain = targets
        .iter()
        .find(|t| t.kind == TargetKind::Domain)
        .cloned();
    assert_eq!(servers.len(), 2, "播种后应有服务器行");
    {
        let mut map = lock(&host.net_last_ms);
        map.clear();
        map.insert(servers[0].id, 42);
        map.insert(servers[1].id, -1);
        if let Some(d) = &domain {
            map.insert(d.id, 300);
        }
    }
    let listed = host.net_target_list().expect("目标表应能加载");
    assert_eq!(
        listed
            .iter()
            .find(|r| r.id == servers[0].id)
            .map(|r| r.last_ms),
        Some(42)
    );
    assert_eq!(
        listed
            .iter()
            .find(|r| r.id == servers[1].id)
            .map(|r| r.last_ms),
        Some(-1),
        "失败目标要如实回 -1，不能显示成 0"
    );
    let net = net_status_inner(&host);
    assert_eq!(net.servers_tested, 2, "验证域不计入已测服务器数");
    assert_eq!(net.servers_total, 155);
}

#[test]
fn net_status_defaults_are_honest() {
    // Assert the shipped seed in isolation; other host tests can write targets.
    let dir = std::env::temp_dir().join(format!("efb-net-defaults-{}-{}",
        std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let mut host = BotHost::new();
    host.data_dir = dir.clone();
    let net = net_status_inner(&host);
    assert!(!net.connected);
    assert!(!net.reason.is_empty());
    // 播种后目标表为 155 条服务器（+ 5 个验证域不计入 servers_total）。
    assert_eq!(net.servers_total, 155);
    assert_eq!(net.servers_tested, 0);
    assert!(!net.monitoring);
    assert_eq!(net.delay_ms, -1);
    assert_eq!(net.server_rtt_ms, -1);
    assert!(net.recent_matches.is_empty());
    // snake_case 序列化：前端按此契约消费。
    let json = serde_json::to_value(&net).unwrap();
    assert_eq!(json["servers_total"], 155);
    assert_eq!(json["delay_ms"], -1);
    assert_eq!(json["servers_tested"], 0);
    assert_eq!(json["monitoring"], false);
    // 通道状态：未监控时一律 unknown，不编造。
    assert_eq!(json["game_channel"], "unknown");
    assert_eq!(json["github_channel"], "unknown");
    assert_eq!(json["update_source_channel"], "unknown");
    drop(host);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn workshop_switch_and_queue_commit_together_without_reinterpreting_counts() {
    let dir = std::env::temp_dir().join(format!("efb-workshop-{}", std::process::id()));
    let host = BotHost::with_data_dir(dir.clone());
    let save = |v| host.write_config(v, true).unwrap();
    let tasks = || AppConfig::load_from(&config_path(&dir), false).unwrap().steam_rotation_tasks;
    // Start with a train-only profile even when a fresh installation enables both stages.
    save(serde_json::json!({
        "SteamRotationTasks":["intlweekly","intlstudtrain","intl"],
        "StudTraining":{"BuyEnabled":false,"TrainEnabled":true}
    }));
    save(serde_json::json!({"StudTraining":{"BuyOutfieldCount":1,"SkillCardCount":3}}));
    assert_eq!(tasks(), ["intlweekly","intlstudtrain","intl"]);
    save(serde_json::json!({"StudTraining":{"BuyEnabled":true,"TrainEnabled":true}}));
    assert_eq!(tasks(), ["intlweekly","intlstud","intl"]);
    save(serde_json::json!({"StudTraining":{"TrainEnabled":false}}));
    assert_eq!(tasks(), ["intlweekly","intlstudbuy","intl"]);
    drop(host);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn config_patch_preserves_saved_fields_and_replaces_lan_credentials() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    fn available_port() -> u16 {
        TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
    }
    fn post(port: u16, token: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let body = r#"{"action":"pause"}"#;
        write!(stream, "POST /api/command HTTP/1.1\r\nHost: localhost\r\nX-Token: {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("v2-config-patch-{}-{nonce}", std::process::id()));
    let host = BotHost::with_data_dir(dir.clone());
    let first_port = available_port();
    host.write_config(serde_json::json!({
        "Monitor": { "Enabled": true, "Port": first_port, "Token": "old-token" },
        "Theme": "Sky"
    }), true).unwrap();
    host.ensure_lan_server().unwrap();
    assert!(post(first_port, "old-token").starts_with("HTTP/1.1 200"));

    host.write_config(serde_json::json!({
        "Monitor": { "Token": "new-token" },
        "MyLeague": { "StopAfterMatches": 7 }
    }), true).unwrap();
    assert!(post(first_port, "old-token").starts_with("HTTP/1.1 401"));
    assert!(post(first_port, "new-token").starts_with("HTTP/1.1 200"));
    assert_eq!(host.load_config().theme, "Sky");
    assert_eq!(host.load_config().my_league.stop_after_matches, 7);

    // Hold a real listening socket to reproduce a failed port switch.
    let conflict = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let blocked = conflict.local_addr().unwrap().port();
    let before = fs::read(config_path(&dir)).unwrap();
    let err = host.write_config(serde_json::json!({
        "Monitor": {"Port": blocked, "Token": "rejected-token"},
        "MyLeague": {"StopAfterMatches": 12}
    }), true).unwrap_err();
    assert!(err.contains("已被占用"), "{err}");
    assert_eq!(fs::read(config_path(&dir)).unwrap(), before);
    assert_eq!(host.lan_status().port, first_port);
    assert!(post(first_port, "new-token").starts_with("HTTP/1.1 200"));
    assert!(post(first_port, "rejected-token").starts_with("HTTP/1.1 401"));
    drop(conflict);

    // A change from all interfaces to loopback on the same port cannot
    // reserve a second socket. Tell the user to stop it rather than lose it.
    let err = host.write_config(serde_json::json!({
        "Monitor": {"Token": ""}
    }), true).unwrap_err();
    assert!(err.contains("请先停止 LAN 监控"), "{err}");
    assert_eq!(fs::read(config_path(&dir)).unwrap(), before);
    assert!(post(first_port, "new-token").starts_with("HTTP/1.1 200"));

    // If disk work fails after staging a free port, drop the staged socket.
    let staged_port = available_port();
    let backup = PathBuf::from(format!("{}.bak", config_path(&dir).display()));
    fs::remove_file(&backup).unwrap();
    fs::create_dir(&backup).unwrap();
    let err = host.write_config(serde_json::json!({
        "Monitor": {"Port": staged_port}
    }), true).unwrap_err();
    assert!(err.contains("备份旧配置失败"), "{err}");
    assert_eq!(fs::read(config_path(&dir)).unwrap(), before);
    assert!(post(first_port, "new-token").starts_with("HTTP/1.1 200"));
    let staged = TcpListener::bind(("127.0.0.1", staged_port)).unwrap();
    drop(staged);
    fs::remove_dir(&backup).unwrap();

    let second_port = available_port();
    host.write_config(serde_json::json!({"Monitor": {"Port": second_port}}), true).unwrap();
    assert_eq!(host.lan_status().port, second_port);
    assert!(post(second_port, "new-token").starts_with("HTTP/1.1 200"));

    host.write_config(serde_json::json!({"Monitor": {"Enabled": false}}), true).unwrap();
    assert!(!host.lan_status().running);
    assert!(TcpStream::connect(("127.0.0.1", second_port)).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn net_target_list_returns_result() {
    // N7：加载成功时 Ok；目标表播种后应有 160 行。
    let host = BotHost::new();
    let targets = host.net_target_list().expect("目标表应能加载");
    assert_eq!(targets.len(), 160);
}

#[test]
fn start_net_monitor_with_monitored_target_reports_monitoring() {
    let host = BotHost::new();
    let targets = host.net_target_list().unwrap();
    let first = targets[0].id;
    host.set_net_monitor_flag(first, true).unwrap();
    host.start_net_monitor(false).expect("应能启动监控");
    assert!(net_status_inner(&host).monitoring);
    // note 里如实标注未接线的抓包/STUN/内存读（N4）。
    assert!(
        net_status_inner(&host).note.contains("未接线"),
        "监控中 note 应标注未接线字段"
    );
    host.stop_net_monitor().unwrap();
    assert!(!net_status_inner(&host).monitoring);
    // 清理：把 monitor 标志复位，不影响其他单测（共享 data 目录）。
    host.set_net_monitor_flag(first, false).unwrap();
}

#[test]
fn match_summary_dto_converts_from_v2_net() {
    let m = MatchSummary {
        started_at: "12:00".to_string(),
        mode: "服务器".to_string(),
        remote: "1.2.3.4:5735".to_string(),
        region: "日本 · 东京".to_string(),
        min_ms: 30,
        avg_ms: 42,
        max_ms: 80,
        p95_ms: 70,
        jitter_ms: 5,
        loss_pct: 0.0,
        samples: 120,
        duration_sec: 300,
        grade: "优秀".to_string(),
        curve: vec![30, 42],
        server_rtt_ms: 40,
        est_bars: 4.5,
        tcping_ms: 41,
    };
    let dto = MatchSummaryDto::from(&m);
    assert_eq!(dto.samples, 120);
    assert_eq!(dto.duration_sec, 300);
    assert_eq!(dto.bars, 4.5);
    assert_eq!(dto.tcping_ms, 41);
    assert_eq!(dto.grade, "优秀");
}

#[test]
fn ensure_lexicon_override_template_creates_valid_json_without_overwriting() {
    let dir = std::env::temp_dir().join(format!("v2-lex-tmpl-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = ensure_lexicon_override_template(&dir).unwrap();
    assert!(path.is_file());
    let first = fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert!(parsed.get("phrase_aliases").is_some());
    assert!(parsed.get("extra_lexicon").is_some());
    assert!(parsed.get("never_rewrite").is_some());

    fs::write(&path, "{\"phrase_aliases\":{\"甲\":\"乙\"}}\n").unwrap();
    let _ = ensure_lexicon_override_template(&dir).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "{\"phrase_aliases\":{\"甲\":\"乙\"}}\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_and_reload_lexicon_overrides_validates_before_overwriting() {
    let dir = std::env::temp_dir().join(format!("v2-lex-sync-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let initial = "{\n  \"version\": 1,\n  \"phrase_aliases\": {\"甲\": \"乙\"},\n  \"extra_lexicon\": [\"赛季巡回\"],\n  \"never_rewrite\": []\n}\n";
    let count = save_and_reload_lexicon_overrides(&dir, initial).unwrap();
    assert_eq!(count, 2);

    let dest = dir.join("lexicon-overrides.json");
    assert_eq!(fs::read_to_string(&dest).unwrap(), initial);

    // Invalid payload must return Err and leave existing file untouched.
    assert!(save_and_reload_lexicon_overrides(&dir, "{bad json").is_err());
    assert_eq!(fs::read_to_string(&dest).unwrap(), initial);

    let _ = fs::remove_dir_all(&dir);
    let _ = v2_bot::ocr_norm::load_lexicon_overrides(&dir);
}

#[test]
fn lexicon_sync_urls_has_primary_and_cdn_fallback() {
    assert!(LEXICON_SYNC_URLS.iter().any(|u| u.contains("raw.githubusercontent.com")));
    assert!(LEXICON_SYNC_URLS.iter().any(|u| u.contains("cdn.jsdelivr.net")));
}

#[test]
fn recent_issue_filters_non_impactful_warnings_and_resets_on_new_session() {
    let state = Arc::new(Mutex::new(HostState::default()));

    // Non-impactful warnings must not pollute recent_issue.
    {
        let mut st = lock(&state);
        st.push_log("warn", "最小化到托盘失败（窗口保持显示）：access denied");
        st.push_log("warn", "对局未归档（m1）：disk busy");
        st.push_log("warn", "虚拟显示器不可用，已回退到屏外停靠");
        st.push_log("warn", "游戏静音失败（不影响挂机）");
        st.push_log("warn", "[词典] 启动静默同步跳过：network timeout");
        st.push_log("warn", "捕获停滞：尝试 WGC，等待首张可用画面");
    }
    assert!(status_snapshot(&state).recent_issue.is_none());

    // Actionable root-cause or capture verification failure must appear.
    lock(&state).push_log("warn", "[根因告警] 连续 3 次按键后焦点未移动");
    let issue = status_snapshot(&state).recent_issue.expect("root cause warning should surface");
    assert!(issue.message.contains("焦点未移动"));

    // Starting a new session resets stale prior-session issues.
    lock(&state).push_log_full(
        "info",
        LogFields {
            module: Some("bot_host"),
            kind: Some("lifecycle"),
            action: Some("start"),
            session_id: Some("intl".into()),
            ..Default::default()
        },
        "启动场景 intl",
    );
    assert!(status_snapshot(&state).recent_issue.is_none());

    // Errors in the new session always surface.
    lock(&state).push_log("error", "捕获连续黑帧，请检查游戏窗口");
    let err_issue = status_snapshot(&state).recent_issue.expect("error should surface");
    assert_eq!(err_issue.level, "error");
}

#[test]
fn config_export_strips_secrets_and_import_preserves_local_secrets() {
    let dir = std::env::temp_dir().join(format!("v2-cfg-exp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut local = AppConfig::default();
    local.notify.webhook_url = "https://example.com/secret-hook".into();
    local.monitor.token = "secret-lan-token".into();
    local.save_to(&config_path(&dir)).unwrap();

    let raw_local = fs::read_to_string(config_path(&dir)).unwrap();
    let exported = sanitize_config_json(&raw_local).unwrap();
    assert!(!exported.contains("secret-hook"));
    assert!(!exported.contains("secret-lan-token"));

    // Import the sanitized config back: local secrets must stay preserved.
    import_config_json(&dir, &exported).unwrap();
    let reloaded = AppConfig::load_from(&config_path(&dir), false).unwrap();
    assert_eq!(reloaded.notify.webhook_url, "https://example.com/secret-hook");
    assert_eq!(reloaded.monitor.token, "secret-lan-token");
    assert!(config_path(&dir).with_extension("json.bak").exists());

    let mut external = local.clone();
    external.notify.webhook_url = "https://example.com/other".into();
    external.monitor.token = "other".into();
    external.preview_interval_ms = 250;
    let raw = serde_json::to_string(&external).unwrap();
    import_config_json(&dir, &raw).unwrap();
    let path = config_path(&dir);
    let cfg = AppConfig::load_from(&path, false).unwrap();
    assert_eq!(cfg.notify.webhook_url, local.notify.webhook_url);
    assert_eq!(cfg.monitor.token, local.monitor.token);
    assert_eq!(cfg.preview_interval_ms, 250);
    let before = fs::read(&path).unwrap();
    for wrong in ["null", "{}", r#"{"name":"unrelated"}"#, r#"{"SchemaVersion":999,"PreviewIntervalMs":50}"#] {
        assert!(import_config_json(&dir, wrong).is_err());
    }
    let backup = path.with_extension("json.bak");
    fs::remove_file(&backup).unwrap();
    fs::create_dir(&backup).unwrap();
    assert!(import_config_json(&dir, &exported).unwrap_err().contains("备份"));
    assert_eq!(fs::read(&path).unwrap(), before);

    // Invalid JSON import is rejected without touching config.json.
    assert!(import_config_json(&dir, "{bad json").is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_config_transfer_writes_sanitized_copy_and_protects_live_files() {
    let dir = std::env::temp_dir().join(format!("v2-cfg-native-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let current = config_path(&dir);
    let backup = current.with_extension("json.bak");
    let mut local = AppConfig::default();
    local.notify.webhook_url = "https://example.com/private".into();
    local.monitor.token = "private-token".into();
    local.save_to(&current).unwrap();
    let before = fs::read(&current).unwrap();
    let raw = String::from_utf8(before.clone()).unwrap();
    let copy = dir.join("native-export.json");

    lexicon_io::write_config_export(&dir, &copy, &raw).unwrap();
    let text = lexicon_io::read_config_transfer_file(&copy).unwrap();
    assert!(!text.contains("example.com/private"));
    assert!(!text.contains("private-token"));
    // A second export may overwrite only the explicitly selected export file.
    lexicon_io::write_config_export(&dir, &copy, &raw).unwrap();
    assert!(lexicon_io::write_config_export(&dir, &current, &raw).is_err());
    assert!(lexicon_io::write_config_export(&dir, &backup, &raw).is_err());
    assert_eq!(fs::read(&current).unwrap(), before);
    assert!(!backup.exists());

    import_config_json(&dir, &text).unwrap();
    let restored = AppConfig::load_from(&current, false).unwrap();
    assert_eq!(restored.notify.webhook_url, local.notify.webhook_url);
    assert_eq!(restored.monitor.token, local.monitor.token);
    assert_eq!(fs::read(&backup).unwrap(), before);

    fs::write(&copy, [0xff, 0xfe]).unwrap();
    assert!(lexicon_io::read_config_transfer_file(&copy).is_err());
    fs::File::options().write(true).open(&copy).unwrap().set_len(16 * 1024 * 1024 + 1).unwrap();
    assert!(lexicon_io::read_config_transfer_file(&copy).is_err());
    assert!(lexicon_io::read_config_transfer_file(&dir).is_err());
    for path in [&copy, &backup, &current] { fs::remove_file(path).unwrap(); }
    fs::remove_dir(&dir).unwrap();
}

#[test]
fn missing_game_gate_refuses_only_when_no_game_and_no_bypass() {
    assert!(lifecycle::should_refuse_missing_game(false, false, false, false, false));
    assert!(!lifecycle::should_refuse_missing_game(true, false, false, false, false));
    assert!(!lifecycle::should_refuse_missing_game(false, true, false, false, false));
    assert!(!lifecycle::should_refuse_missing_game(false, false, true, false, false));
    assert!(!lifecycle::should_refuse_missing_game(false, false, false, true, false));
    assert!(!lifecycle::should_refuse_missing_game(false, false, false, false, true));
}

#[test]
fn restart_remute_and_stop_restores_audio_once_and_resets_session_state() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let stop = lock(&state).stop.clone();
    {
        let mut st = lock(&state);
        st.running = true;
        st.paused = true;
        st.game_muted_by_bot = true;
        st.resume_account = Some(1);
    }
    finish_worker(&state, &stop, StopReason::EngineStop);
    {
        let mut st = lock(&state);
        assert!(!st.running);
        assert!(!st.paused);
        assert!(!st.game_muted_by_bot);
        assert!(st.resume_account.is_none());
        // Second take must be false so audio is never double-unmuted.
        assert!(!std::mem::take(&mut st.game_muted_by_bot));
    }
}

#[test]
fn v2_9_lan_dto_and_legacy_config_compatibility() {
    let state = Arc::new(Mutex::new(HostState::default()));
    let snap = status_snapshot(&state);
    let snap_json = serde_json::to_value(&snap).expect("serialize BotStatus");
    for key in [
        "running",
        "paused",
        "session_phase",
        "active_scenario",
        "matches_done",
        "recent_matches",
        "hotkey_available",
    ] {
        assert!(snap_json.get(key).is_some(), "BotStatus missing {key}");
    }

    let entry = LogEntry {
        ts: "2026-12-14T08:00:00+08:00".into(),
        level: "info".into(),
        module: None,
        kind: None,
        action: None,
        session_id: None,
        match_id: None,
        message: "ok".into(),
    };
    let entry_json = serde_json::to_value(&entry).expect("serialize LogEntry");
    assert_eq!(entry_json.get("ts").and_then(|v| v.as_str()), Some("2026-12-14T08:00:00+08:00"));
    assert_eq!(entry_json.get("level").and_then(|v| v.as_str()), Some("info"));
    assert_eq!(entry_json.get("message").and_then(|v| v.as_str()), Some("ok"));
    assert!(entry_json.get("module").is_none());

    let preview = PreviewFrameDto {
        png_base64: "AAAA".into(),
        width: 640,
        height: 360,
        black: false,
        at: "2026-12-14T00:00:00Z".into(),
        screen: Some("主菜单".into()),
    };
    let preview_json = serde_json::to_value(&preview).expect("serialize PreviewFrameDto");
    assert_eq!(preview_json.get("png_base64").and_then(|v| v.as_str()), Some("AAAA"));
    assert_eq!(preview_json.get("screen").and_then(|v| v.as_str()), Some("主菜单"));

    let legacy_raw = r#"{"SchemaVersion":2,"Theme":"Dark","FileLogEnabled":false}"#;
    let legacy_cfg = AppConfig::from_json(legacy_raw).expect("legacy 2.x config must load");
    assert_eq!(legacy_cfg.theme, "Dark");
    assert!(!legacy_cfg.file_log_enabled);

    let dir = std::env::temp_dir().join(format!("efootball-v29-compat-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg_file = config_path(&dir);
    legacy_cfg.save_to(&cfg_file).unwrap();
    assert!(import_config_json(&dir, "{corrupt json").is_err());
    let reloaded = AppConfig::load_from(&cfg_file, false).unwrap();
    assert_eq!(reloaded.theme, "Dark");
    assert!(!reloaded.file_log_enabled);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r3_host_startup_upgrades_legacy_config_once_and_guards_readonly_corrupt_and_future() {
    let base = std::env::temp_dir().join(format!("efootball-r3-host-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);

    // 1) 旧版 v2 配置：首次启动升级到 v3 并保留精确 .v2.bak；再次启动幂等且不覆盖 .v2.bak。
    let legacy_dir = base.join("legacy");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_raw = "{\n  \"SchemaVersion\": 2,\n  \"Theme\": \"Ocean\",\n  \"FileLogEnabled\": false\n}\n";
    let legacy_path = config_path(&legacy_dir);
    fs::write(&legacy_path, legacy_raw).unwrap();

    let host1 = BotHost::with_data_dir(legacy_dir.clone());
    let bak = v2_core::migration::backup_path_for(&legacy_path);
    assert!(bak.is_file(), "startup migration must create .v2.bak");
    assert_eq!(fs::read_to_string(&bak).unwrap(), legacy_raw);
    let loaded1 = host1.load_config();
    assert_eq!(loaded1.schema_version, v2_core::config::CURRENT_SCHEMA_VERSION);
    assert_eq!(loaded1.theme, "Ocean");
    assert!(!loaded1.file_log_enabled);

    let after_first = fs::read_to_string(&legacy_path).unwrap();
    let _host2 = BotHost::with_data_dir(legacy_dir.clone());
    assert_eq!(fs::read_to_string(&legacy_path).unwrap(), after_first);
    assert_eq!(fs::read_to_string(&bak).unwrap(), legacy_raw);

    // 2) 当前版 v3 配置：不重写、不建 .v2.bak。
    let current_dir = base.join("current");
    fs::create_dir_all(&current_dir).unwrap();
    let current_raw = format!("{{\"SchemaVersion\":{},\"Theme\":\"Dark\"}}", v2_core::config::CURRENT_SCHEMA_VERSION);
    let current_path = config_path(&current_dir);
    fs::write(&current_path, &current_raw).unwrap();
    let _host_cur = BotHost::with_data_dir(current_dir.clone());
    assert_eq!(fs::read_to_string(&current_path).unwrap(), current_raw);
    assert!(!v2_core::migration::backup_path_for(&current_path).exists());

    // 3) 未知未来版本 (99)：不降级、不覆盖。
    let future_dir = base.join("future");
    fs::create_dir_all(&future_dir).unwrap();
    let future_raw = r#"{"SchemaVersion":99,"Theme":"Aurora"}"#;
    let future_path = config_path(&future_dir);
    fs::write(&future_path, future_raw).unwrap();
    let _host_fut = BotHost::with_data_dir(future_dir.clone());
    assert_eq!(fs::read_to_string(&future_path).unwrap(), future_raw);
    assert!(!v2_core::migration::backup_path_for(&future_path).exists());

    // 4) 损坏 JSON：不静默写回默认值，且无 .v2.bak（由 load_from 隔离为 .bad 留档）。
    let corrupt_dir = base.join("corrupt");
    fs::create_dir_all(&corrupt_dir).unwrap();
    let corrupt_path = config_path(&corrupt_dir);
    fs::write(&corrupt_path, "{broken json").unwrap();
    let host_cor = BotHost::with_data_dir(corrupt_dir.clone());
    assert!(!corrupt_path.exists(), "corrupt config must not be overwritten with defaults");
    assert_eq!(fs::read_to_string(corrupt_dir.join("config.json.bad")).unwrap(), "{broken json");
    assert!(!v2_core::migration::backup_path_for(&corrupt_path).exists());
    let _ = host_cor.load_config();
    assert!(!corrupt_path.exists(), "load_config must not write defaults back");

    // 5) 只读旧版配置：迁移失败但不破坏原文件，也不静默写回默认配置。
    let ro_dir = base.join("readonly");
    fs::create_dir_all(&ro_dir).unwrap();
    let ro_path = config_path(&ro_dir);
    fs::write(&ro_path, legacy_raw).unwrap();
    let original_permissions = fs::metadata(&ro_path).unwrap().permissions();
    let mut perms = original_permissions.clone();
    perms.set_readonly(true);
    fs::set_permissions(&ro_path, perms).unwrap();
    let host_ro = BotHost::with_data_dir(ro_dir.clone());
    assert_eq!(fs::read_to_string(&ro_path).unwrap(), legacy_raw);
    assert!(host_ro.logs(100).into_iter().any(|l| l.message.contains("启动迁移失败")));
    fs::set_permissions(&ro_path, original_permissions).unwrap();

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn r7_cancel_power_action_clears_countdown_and_marks_stop() {
    let dir = std::env::temp_dir().join(format!("eb-r7-cancel-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = BotHost::with_data_dir(dir.clone());
    {
        let mut st = lock(&host.state);
        st.stop.store(false, Ordering::Release);
        st.pending_power_action = Some("shutdown");
        st.pending_power_remaining_secs = Some(42);
    }
    assert_eq!(host.status().pending_power_action, Some("shutdown"));
    assert_eq!(host.status().pending_power_remaining_secs, Some(42));

    let after = host.cancel_power_action();
    assert_eq!(after.pending_power_action, None);
    assert_eq!(after.pending_power_remaining_secs, None);
    assert!(lock(&host.state).stop.load(Ordering::Acquire));
    assert!(host.logs(20).into_iter().any(|l| l.message.contains("取消待执行的自动关机/睡眠倒计时")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn r10_multi_fault_combo_pause_settlement_audio_and_rotation_stop() {
    let dir = std::env::temp_dir().join(format!("eb-r10-combo-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = BotHost::with_data_dir(dir.clone());

    // 1) Duplicate stop + cancel_power_action must leave no residual pending state.
    let rot_stop = Arc::new(AtomicBool::new(false));
    {
        let mut st = lock(&host.state);
        st.stop.store(false, Ordering::Release);
        st.pending_power_action = Some("shutdown");
        st.pending_power_remaining_secs = Some(15);
        st.rotation_owner = Some(Arc::clone(&rot_stop));
    }
    let s1 = host.cancel_power_action();
    assert_eq!(s1.pending_power_action, None);
    let s2 = host.stop();
    assert!(rot_stop.load(Ordering::Acquire), "stop must signal active rotation owner");
    assert!(s2.stop_pending);
    assert_eq!(s2.pending_power_action, None);
    lock(&host.state).rotation_owner = None;
    assert!(!host.stop().running);

    // 2) Audio tracker preserves pre-muted session even across PID change + duplicate stop.
    let mut tracker = crate::audio::AudioMuteTracker::default();
    let pre_muted = (101, "game-pre".to_string());
    let bot_muted = (101, "game-bot".to_string());
    assert!(!tracker.mute_session(pre_muted.clone(), Some(true), || panic!("must not touch pre-muted")));
    assert!(tracker.mute_session(bot_muted.clone(), Some(false), || true));
    tracker.retain_live_pids(&[202]); // Simulate game restart with new PID
    assert!(!tracker.restore_session(&pre_muted, Some(true), || panic!("must not unmute pre-muted")));
    assert!(!tracker.restore_session(&bot_muted, Some(true), || panic!("old PID pruned")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stop_cancels_pending_power_action_token() {
    let dir = std::env::temp_dir().join(format!("eb-stop-power-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let host = BotHost::with_data_dir(dir.clone());
    let token = {
        let mut st = lock(&host.state);
        st.stop.store(false, Ordering::Release);
        st.pending_power_action = Some("sleep");
        st.pending_power_remaining_secs = Some(42);
        Arc::clone(&st.stop)
    };
    let status = host.stop();
    assert!(token.load(Ordering::Acquire), "stop must cancel pending completion timer");
    assert_eq!(status.pending_power_action, None);
    let _ = fs::remove_dir_all(&dir);
}


/// Reproduce a game that was already muted before the bot started: switching
/// OFF must use the all-game restore route, even with no ownership flag.
#[cfg(windows)]
#[test]
fn audio_hot_toggle_restores_preexisting_mute_and_disables_maintenance() {
    let dir = std::env::temp_dir().join(format!("v2-hot-audio-{}-{}",
        std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&dir).unwrap();
    let mut host = BotHost::new();
    host.data_dir = dir.clone();
    let mut cfg = AppConfig::default();
    cfg.audio.mute_game = true;
    cfg.save_to(&config_path(&dir)).unwrap();
    {
        let mut st = lock(&host.state);
        st.running = true;
        st.game_muted_by_bot = false;
        st.audio_maintain.store(true, Ordering::Release);
    }
    let policy = Arc::clone(&lock(&host.state).audio_maintain);
    cfg.audio.mute_game = false;
    host.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
    assert!(!policy.load(Ordering::Acquire));
    assert!(!lock(&host.state).game_muted_by_bot);
    assert!(host.logs(10).iter().any(|l| l.message.contains("恢复全部游戏音频会话（模拟）")));
    assert!(!AppConfig::load_from(&config_path(&dir), false).unwrap().audio.mute_game);
    cfg.audio.mute_game = true;
    host.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
    assert!(policy.load(Ordering::Acquire));
    cfg.audio.mute_game = false;
    host.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
    assert!(!policy.load(Ordering::Acquire));
    assert_eq!(host.logs(20).iter().filter(|l| l.message.contains("恢复全部游戏音频会话（模拟）")).count(), 2);
    // Saving an unrelated config while OFF must not perform another audio operation.
    host.save_config(serde_json::to_value(&cfg).unwrap()).unwrap();
    assert_eq!(host.logs(20).iter().filter(|l| l.message.contains("恢复全部游戏音频会话（模拟）")).count(), 2);
    lock(&host.state).running = false;
    drop(host);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn bot_status_dto_and_modules_preserve_ipc_contract() {
    let modules = list_modules();
    let ids: Vec<&str> = modules.iter().map(|m| m.id).collect();
    assert!(ids.contains(&"intl"));
    assert!(ids.contains(&"intlweekly"));
    assert!(ids.contains(&"intlladder"));
    assert!(ids.contains(&"intlstudbuy"));
    assert!(ids.contains(&"intlstudtrain"));
    assert!(ids.contains(&"intlstud"));

    let host = BotHost::new();
    let status = host.status();
    let value = serde_json::to_value(&status).expect("serialize BotStatus");
    for key in [
        "running",
        "paused",
        "stop_pending",
        "stopped",
        "active_scenario",
        "matches_done",
        "key_matches",
        "last_error",
        "warnings",
    ] {
        assert!(value.get(key).is_some(), "BotStatus missing expected JSON key '{key}'");
    }
}
