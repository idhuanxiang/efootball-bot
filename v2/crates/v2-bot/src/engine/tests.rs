use super::*;

#[test]
fn hot_settings_apply_match_targets_and_preserve_workshop_batch() {
    let mut engine = test_engine();
    let batch = engine.cfg.stud_training.clone();
    let mut edit = engine.cfg.clone();
    edit.my_league.stop_after_matches = 3;
    edit.weekly.stop_after_matches = 4;
    edit.ai_ladder.stop_after_matches = 5;
    edit.stud_training.buy_outfield_count += 2;
    edit.stud_training.skill_card_all = !batch.skill_card_all;
    let report = engine.apply_hot_config(&edit);
    assert_eq!(engine.cfg.my_league, edit.my_league);
    assert_eq!(engine.cfg.weekly, edit.weekly);
    assert_eq!(engine.cfg.ai_ladder, edit.ai_ladder);
    assert_eq!(engine.cfg.stud_training, batch);
    for name in ["my_league", "weekly", "ai_ladder"] {
        assert!(report.applied.iter().any(|key| key == name));
    }
    assert!(!report.applied.iter().any(|key| key == "stud_training"));
}

#[test]
fn stable_menu_pace_only_adds_gap_to_menu_input_and_hot_applies() {
    use v2_core::config::MenuInputPace;

    let mut engine = test_engine();
    engine.cfg.timing.human_pacing_enabled = false;
    engine.cfg.timing.tap_gap_ms = 220;
    engine.last_page = PageKind::PurchaseDialog;
    let action = BotAction::DpadUp.with_wait(250);
    assert_eq!(engine.press_gap_ms(&action), 220);
    let directional_hold = engine.press_hold_ms(&action);

    let mut stable = engine.cfg.clone();
    stable.timing.menu_input_pace = MenuInputPace::Stable;
    assert!(engine.apply_hot_config(&stable).applied.iter().any(|x| x == "timing"));
    assert_eq!(engine.press_gap_ms(&action), 320);
    assert_eq!(engine.press_hold_ms(&action), directional_hold);
    assert_eq!(engine.press_gap_ms(&BotAction::RsFlickRight), 300);
    assert_eq!(engine.press_gap_ms(&BotAction::Wait(250)), 220);
    for page in [PageKind::InMatch, PageKind::MatchPause, PageKind::FullTime, PageKind::Unknown] {
        engine.last_page = page;
        assert_eq!(engine.press_gap_ms(&BotAction::Confirm), 220);
    }
    engine.last_page = PageKind::HasConfirm;
    engine.match_active = true;
    assert_eq!(engine.press_gap_ms(&BotAction::Confirm), 220);
    engine.match_active = false;
    engine.last_page = PageKind::MainMenu;
    engine.collection_guard = true;
    assert_eq!(engine.press_gap_ms(&BotAction::Confirm), 220);
    engine.collection_guard = false;
    stable.timing.menu_input_pace = MenuInputPace::Smooth;
    engine.apply_hot_config(&stable);
    assert_eq!(engine.press_gap_ms(&BotAction::Confirm), 220);
}

#[test]
fn release_replay_background_parking_enable_hot_applies_without_changing_active_mode_or_interval() {
    let mut engine = test_engine();
    engine.cfg.background_parking.enabled = true;
    let original = engine.cfg.background_parking.clone();
    let mut changed = engine.cfg.clone();
    changed.background_parking.enabled = false;
    changed.background_parking.transparent_click_through = !original.transparent_click_through;
    changed.background_parking.watchdog_interval_ms = original.watchdog_interval_ms + 500;
    let report = engine.apply_hot_config(&changed);
    assert!(!engine.cfg.background_parking.enabled);
    assert_eq!(engine.cfg.background_parking.transparent_click_through, original.transparent_click_through);
    assert_eq!(engine.cfg.background_parking.watchdog_interval_ms, original.watchdog_interval_ms);
    assert!(report.applied.iter().any(|field| field == "background_parking.enabled"));
    assert!(report.needs_restart.iter().any(|field| field == "background_parking.mode_or_interval"));
    changed.background_parking = original;
    let report = engine.apply_hot_config(&changed);
    assert!(engine.cfg.background_parking.enabled);
    assert!(report.applied.iter().any(|field| field == "background_parking.enabled"));
    assert!(!report.needs_restart.iter().any(|field| field.starts_with("background_parking")));
}

#[test]
fn smart_idle_tap_tightens_on_transition_and_relaxes_when_steady() {
    use v2_core::config::IdleTapMode;

    let mut engine = test_engine();
    assert_eq!(engine.cfg.timing.idle_tap_mode, IdleTapMode::Smart);

    // 1) 过场/切换期（streak < 6）：区间收紧到 1000..=2500ms
    engine.steady_in_match_streak = 2;
    assert_eq!(engine.idle_tap_bounds_ms(), (1_000, 2_500));
    for _ in 0..20 {
        let iv = engine.next_idle_tap_interval_ms();
        assert!((1_000..=2_500).contains(&iv), "transition interval {iv}");
    }

    // 2) 稳态踢球期（streak >= 6）：区间放宽到 10000..=15000ms
    engine.steady_in_match_streak = 6;
    assert_eq!(engine.idle_tap_bounds_ms(), (10_000, 15_000));
    for _ in 0..20 {
        let iv = engine.next_idle_tap_interval_ms();
        assert!((10_000..=15_000).contains(&iv), "steady interval {iv}");
    }

    // 3) 稳态刚抽了 12s 长间隔后进入过场（streak 清零）：超过 2.5s 即到期，不等满 12s
    engine.idle_tap_next_interval_ms = 12_000;
    engine.last_idle_tap_at = Some(Instant::now() - Duration::from_millis(2_600));
    assert!(!engine.idle_tap_due());
    engine.steady_in_match_streak = 0;
    assert!(engine.idle_tap_due());

    // 4) 自定义模式不受 steady_in_match_streak 影响，始终按配置区间
    let mut custom = engine.cfg.clone();
    custom.timing.idle_tap_mode = IdleTapMode::Custom;
    custom.timing.idle_tap_min_ms = 1_200;
    custom.timing.idle_tap_max_ms = 3_200;
    engine.apply_hot_config(&custom);
    engine.steady_in_match_streak = 20;
    assert_eq!(engine.idle_tap_bounds_ms(), (1_200, 3_200));
    for _ in 0..20 {
        let iv = engine.next_idle_tap_interval_ms();
        assert!((1_200..=3_200).contains(&iv), "custom interval {iv}");
    }
}

#[test]
fn stagnation_diagnostic_records_evidence_without_guessing_the_cause() {
    let stable = stall_observation(PageKind::HasConfirm, 3, Duration::from_secs(45), false);
    assert!(stable.contains("45 秒") && stable.contains("3 次操作"));
    assert!(stable.contains("采样的画面特征与焦点提示未观察到变化"));
    let changed = stall_observation(PageKind::HasConfirm, 4, Duration::from_secs(46), true);
    assert!(changed.contains("观测到部分画面特征或焦点提示变化"));
    assert!(changed.contains("无法据此确认游戏是否收到输入"));
    assert!(INPUT_DEAD_NOTE.contains("原因未确认"));
}

#[test]
fn frame_transition_policy_tracks_hub_recovery_and_dialogs_but_not_match_input() {
    assert_eq!(transition_expectation(PageKind::MatchHub, &BotAction::Confirm), Some("模块入口"));
    assert_eq!(transition_expectation(PageKind::Unknown, &BotAction::Back.with_wait(2200)), Some("上一级页面"));
    assert_eq!(transition_expectation(PageKind::FullTime, &BotAction::Confirm), Some("确认后的页面"));
    assert_eq!(transition_expectation(PageKind::InMatch, &BotAction::Back), None);
    for page in [PageKind::LeaguePage, PageKind::PointsPage, PageKind::ItemList, PageKind::DifficultyPage] {
        assert_eq!(transition_expectation(page, &BotAction::DpadDown.with_wait(100)), Some("目标焦点"));
    }
    assert_eq!(transition_expectation(PageKind::InMatch, &BotAction::DpadDown), None);
}
use std::sync::{Arc, Mutex};
use std::time::Instant;

use v2_vision::{Frame, Vision};

#[test]
fn runtime_logs_do_not_report_stale_ocr_and_are_throttled() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let out = Arc::clone(&lines);
    let mut engine = BotEngine::new(AppConfig::default());
    engine.set_perf_trace_sink(Box::new(move |s| out.lock().unwrap().push(s.to_owned())));
    let now = Instant::now();
    let mut obs = Observation {
        evidence_stale: true,
        words: vec![Word { text: "比赛历史".to_owned(), x: 0.2, y: 0.2, w: 0.1, h: 0.03, score: 0.98 }],
        ..Observation::default()
    };
    engine.log_runtime_observation(PageKind::Unknown, &obs, now);
    assert!(lines.lock().unwrap().is_empty());
    engine.log_runtime_observation(PageKind::Unknown, &obs, now + Duration::from_millis(1200));
    assert_eq!(lines.lock().unwrap().len(), 1);
    obs.evidence_stale = false;
    engine.last_page = PageKind::MatchHistory;
    engine.runtime_raw_ocr.push("比賽歷史".to_owned());
    engine.log_runtime_observation(PageKind::Unknown, &obs, now + Duration::from_secs(2));
    engine.log_runtime_observation(PageKind::MatchHistory, &obs, now + Duration::from_secs(3));
    let log = lines.lock().unwrap();
    assert_eq!(log.len(), 4);
    assert!(log[1].contains("同帧识别已恢复"));
    assert!(log[2].contains("界面：比赛历史页"));
    assert!(log[3].contains("[OCR原文] 比賽歷史"));
}

/// 只记调用次数与累计时长的 `PadSink`：证明执行段耗时来自动作
/// 自身的等待，而不是某次 `publish`/`heartbeat` 被拖住。
struct RecordingPad {
    publish_calls: u32,
    publish_total: Duration,
    heartbeat_calls: u32,
}

impl RecordingPad {
    fn new() -> Self {
        Self {
            publish_calls: 0,
            publish_total: Duration::ZERO,
            heartbeat_calls: 0,
        }
    }
}

impl PadSink for RecordingPad {
    fn publish(&mut self, _state: &PadState) {
        let t0 = Instant::now();
        self.publish_calls += 1;
        self.publish_total += t0.elapsed();
    }

    fn heartbeat(&mut self, _now_ms: u64) {
        self.heartbeat_calls += 1;
    }

    fn panic_release(&mut self) {}
}

#[test]
fn pending_pause_interrupts_wait_and_prevents_later_non_neutral_input() {
    use std::cell::RefCell;
    #[derive(Default)]
    struct InputLog(RefCell<Vec<PadState>>);
    impl PadSink for InputLog {
        fn publish(&mut self, state: &PadState) { self.0.borrow_mut().push(*state); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let mut engine = BotEngine::new(AppConfig::default());
    let pause = Arc::new(AtomicBool::new(true));
    engine.set_pause_requested_flag(Arc::clone(&pause));
    let mut output = InputLog::default();
    engine.execute(BotAction::Confirm, &mut output);
    assert_eq!(&*output.0.borrow(), &[PadState::neutral()]);
    assert!(engine.sleep_interruptible(5000));

    pause.store(false, Ordering::Release);
    assert!(!engine.sleep_interruptible(0));
    assert!(!engine.is_stopped());
}

#[test]
fn releases_previous_input_before_native_capture_can_stall() {
    use std::cell::Cell;
    struct ProbePad<'a>(&'a Cell<PadState>);
    impl PadSink for ProbePad<'_> {
        fn publish(&mut self, state: &PadState) { self.0.set(*state); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    struct StalledCapture<'a>(&'a Cell<PadState>);
    impl Capturer for StalledCapture<'_> {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
            assert_eq!(self.0.get(), PadState::neutral());
            Err(io::Error::new(io::ErrorKind::TimedOut, "simulated capture stall"))
        }
        fn backend_name(&self) -> &'static str { "fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
    }
    let state = Cell::new(BotEngine::action_to_pad_state(BotAction::Confirm));
    let result = capture_with_released_input(&mut StalledCapture(&state), &mut ProbePad(&state));
    assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::TimedOut));
    assert_eq!(state.get(), PadState::neutral());
}

#[test]
fn phase_probe_distinguishes_capture_and_inference_and_resets() {
    let probe = EnginePhaseProbe::default();
    {
        let _reset = ClearPhase(probe.clone());
        probe.mark(EnginePhase::Capture);
        assert_eq!(probe.label(), Some("抓图"));
        probe.mark(EnginePhase::Inference);
        assert_eq!(probe.label(), Some("OCR / YOLO 识别"));
    }
    assert_eq!(probe.label(), None);
}

fn test_engine() -> BotEngine {
    BotEngine::new(AppConfig::default())
}

#[test]
fn account_rotation_requires_real_completion_and_survives_side_channel_poll() {
    let mut cfg = AppConfig::default();
    cfg.weekly.stop_after_matches = 1;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(engine.set_active("intlweekly"));
    assert!(!engine.task_completed());
    engine.note_match_done(false);
    assert!(engine.is_stopped());
    assert!(engine.task_completed());
    let _ = engine.poll_side_channels();
    assert!(engine.task_completed());
    engine.reset_session();
    assert!(!engine.task_completed());
    engine.session.stopped = true;
    assert!(!engine.task_completed());
}

/// 任务 5 的算术证据：`Wait(1500)` 执行耗时 ≈1500ms（复验 3 采到的
/// 执行段 1516ms 就是它 + 约 16ms 线程调度超调），而 `publish`
/// 本身几乎不耗时——执行段不是代理确认超时。
#[test]
fn wait_1500_costs_about_1500ms_and_pad_publish_is_free() {
    let mut engine = test_engine();
    let mut pad = RecordingPad::new();
    let t0 = Instant::now();
    engine.execute(BotAction::Wait(1500), &mut pad);
    let elapsed = t0.elapsed();
    assert!(
        elapsed >= Duration::from_millis(1400),
        "Wait(1500) 至少等满 1500ms，实测 {}ms",
        elapsed.as_millis()
    );
    assert!(
        elapsed < Duration::from_millis(3000),
        "Wait(1500) 不应远超 1500ms，实测 {}ms",
        elapsed.as_millis()
    );
    assert!(
        pad.publish_total < Duration::from_millis(100),
        "publish 累计耗时应可忽略，实测 {}ms",
        pad.publish_total.as_millis()
    );
    assert_eq!(pad.publish_calls, 1, "Wait 只发一次中性状态");
}

/// 对照：一次普通按键（hold ≤130ms + gap ≤220ms，抖动有上限）远不到
/// 1516ms，所以复验 3 的执行段不可能是“按键本身慢”。
#[test]
fn plain_press_costs_far_less_than_1500ms() {
    let mut engine = test_engine();
    let mut pad = RecordingPad::new();
    let t0 = Instant::now();
    engine.execute(BotAction::Confirm, &mut pad);
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(1000),
        "单次按键应 <1000ms，实测 {}ms",
        elapsed.as_millis()
    );
}

/// 任务 7：接了 sink 后 PerfTrace 行走 sink，不再只打 `eprintln!`；
/// 节流门首条放行、60s 内拦下、60s 后再次放行。
#[test]
fn perf_trace_sink_receives_line_and_gate_throttles() {
    let mut engine = test_engine();
    let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let lines2 = Arc::clone(&lines);
    engine.set_perf_trace_sink(Box::new(move |line: &str| {
        lines2.lock().unwrap().push(line.to_string());
    }));
    assert!(engine.perf_trace_due(), "首条应放行");
    engine.emit_perf_trace(&BotEngine::perf_trace_segments_line(
        7,
        360,
        16,
        1516,
        &BotAction::Wait(1500),
    ));
    {
        let got = lines.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].contains("执行 1516ms"), "行里应有执行段：{}", got[0]);
        assert!(
            got[0].contains("动作 Wait(1500)"),
            "行里应标明动作：{}",
            got[0]
        );
    }
    engine.perf_last_log_at = Some(Instant::now());
    assert!(!engine.perf_trace_due(), "60s 内第二条应拦下");
    engine.perf_last_log_at = Some(Instant::now() - Duration::from_secs(61));
    assert!(engine.perf_trace_due(), "60s 后应再次放行");
}

/// G-match_id：id 格式 `M{YYYYMMDD}-{HHMMSS}-{seq:03}`。
#[test]
fn format_match_id_shape() {
    let id = format_match_id(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000),
        7,
    );
    assert!(id.starts_with('M'), "id 应以 M 开头：{id}");
    assert!(id.ends_with("-007"), "seq 应为 3 位：{id}");
    assert_eq!(
        id.len(),
        "M20261205-123045-007".len(),
        "id 长度应固定：{id}"
    );
}

fn empty_obs() -> Observation {
    Observation {
        ..Default::default()
    }
}

/// G-match_id：开赛生成 id → FullTime 可信关场排出记录（含 id/时长/关键场），
/// 取走后不再重复排出。
#[test]
fn successful_restart_counts_the_active_match_as_skipped_once() {
    let mut engine = test_engine();
    let obs = empty_obs();
    engine.match_brain.observe_page(PageKind::InMatch, &obs);
    engine.observe_match_session(PageKind::InMatch, &obs);
    engine.force_match_started_secs_ago(300);
    engine.note_restart_result(false);
    assert!(engine.match_active());
    assert_eq!(engine.skipped_matches(), 0);
    engine.note_restart_result(true);
    engine.note_restart_result(true);
    engine.observe_match_session(PageKind::MatchHub, &obs);
    assert_eq!(engine.skipped_matches(), 1);
    assert_eq!(engine.matches_done(), 0);
    assert!(!engine.match_brain.in_match_recently());
}

#[test]
fn textless_reconnect_never_guesses_a_button() {
    let mut engine = test_engine();
    let mut obs = empty_obs();
    obs.probes.has_pixels = true;
    obs.probes.dialog_panel_on_black = true;
    assert_eq!(engine.tick(&obs), BotAction::Wait(RECONNECT_PENDING_WAIT_MS));
    assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
}

#[test]
fn reaching_target_after_handoff_records_both_matches_and_stops_without_confirm() {
    let path = std::env::temp_dir().join(format!(
        "v2-stats-handoff-{}-{}.json",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let mut cfg = AppConfig::default();
    cfg.weekly.stop_after_matches = 1;
    let mut engine = BotEngine::new(cfg);
    let writer = DailyStatsWriter::new(&path).unwrap();
    engine.set_daily_stats_writer(writer.clone(), 0);
    engine.register(Box::new(PlainScenario));
    engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    let mut full_time = words_obs(&["Full Time"]);
    full_time.words[0].y = 0.10;
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    engine.force_match_started_secs_ago(300);
    engine.tick(&full_time);
    assert_eq!(engine.matches_done(), 1);

    assert!(engine.set_active("intlweekly"));
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    engine.force_match_started_secs_ago(300);
    assert_eq!(engine.tick(&full_time), BotAction::Nothing);
    assert!(engine.is_stopped());
    assert!(writer.wait_until_saved(Duration::from_secs(2)));
    let store = DailyStatsStore::new(&path);
    assert_eq!(store.data().days.values().map(|day| day.matches).sum::<i32>(), 2);
    let _ = std::fs::remove_file(path);
}

#[test]
fn release_replay_settlement_is_recorded_once() {
    let mut engine = test_engine();
    let obs = empty_obs();
    engine.observe_match_session(PageKind::InMatch, &obs);
    let id = engine
        .current_match_id()
        .expect("开赛应生成 match_id")
        .to_string();
    assert!(id.starts_with('M'));
    // 关键场证据：本场见过关键比赛文案。
    engine.observe_match_session(PageKind::KeyMatchDialog, &obs);
    engine.force_match_started_secs_ago(300);
    engine.observe_match_session(PageKind::FullTime, &obs);
    assert_eq!(engine.current_match_id(), None, "关场应清掉当前 id");
    let done = engine
        .take_finished_match()
        .expect("可信关场应排出 FinishedMatch");
    assert_eq!(done.match_id, id);
    assert!(done.key_match, "见过关键比赛证据应记关键场");
    assert!(
        done.duration_secs >= 300,
        "时长应按开赛时刻算：{}",
        done.duration_secs
    );
    for _ in 0..3 {
        engine.observe_match_session(PageKind::FullTime, &obs);
        assert_eq!(engine.take_finished_match(), None, "重复终场画面不重复归档");
    }
    // 下一场 seq 递增，id 不同（先复位清掉 90s 重开冷却与须见菜单门，
    // 否则同一拍内重开会被门挡住——门本身是既有行为）。
    engine.reset_match_session();
    engine.observe_match_session(PageKind::InMatch, &obs);
    let id2 = engine.current_match_id().expect("第二场应有新 id");
    assert_ne!(id2, id, "两场 id 不应相同");
    assert!(id2.ends_with("-002"), "第二场 seq 应为 002：{id2}");
}

/// G-match_id：超时关场（5 分钟无比赛特征）不清场次也不产生记录，但 id 清掉。
#[test]
fn match_id_timeout_closes_without_record() {
    let mut engine = test_engine();
    let obs = empty_obs();
    engine.observe_match_session(PageKind::InMatch, &obs);
    assert!(engine.current_match_id().is_some());
    engine.force_match_started_secs_ago(600);
    // 5 分钟无比赛特征：任意非比赛页即超时收尾。
    engine.observe_match_session(PageKind::Unknown, &obs);
    assert_eq!(engine.current_match_id(), None);
    assert_eq!(engine.take_finished_match(), None, "超时关场不应产生记录");
    assert_eq!(engine.matches_done(), 0, "超时关场不计场次");
}

/// 分段行格式：复验 3 的三条采样应原样落进同一行。
#[test]
fn perf_trace_lines_format() {
    let total = BotEngine::perf_trace_total_line(1751, 0);
    assert_eq!(total, "[PerfTrace] run_step 总耗时 1751ms（连续异常 0 次）");
    let seg = BotEngine::perf_trace_segments_line(3, 229, 1, 1516, &BotAction::Wait(1500));
    assert_eq!(
        seg,
        "[PerfTrace] 捕获 3ms / 感知 229ms / 决策 1ms / 执行 1516ms / 动作 Wait(1500)"
    );
}

// ---- P1-4：LeaguePage 菜单认领走场景 `is_at_menu` ----

/// P1-4 测试桩：认领“含前往比赛的帧”为菜单（组别主页形态），其余帧不认领。
struct ClaimMenuScenario;

impl Scenario for ClaimMenuScenario {
    fn id(&self) -> &'static str {
        "stub-menu"
    }

    fn reset(&mut self) {}

    fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
        BotAction::Nothing
    }

    fn is_at_menu(&self, obs: &Observation) -> bool {
        obs.contains_joined("前往比赛")
    }
}

/// P1-4 测试桩：不重写 `is_at_menu`（默认 false，永不认领）。
struct PlainScenario;

impl Scenario for PlainScenario {
    fn id(&self) -> &'static str {
        "stub-plain"
    }

    fn reset(&mut self) {}

    fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
        BotAction::Nothing
    }
}

/// 含给定词块的观测（P1-4：LeaguePage + 前往比赛 = 组别主页形态）。
fn words_obs(texts: &[&str]) -> Observation {
    let words = texts
        .iter()
        .enumerate()
        .map(|(i, t)| Word {
            text: (*t).to_string(),
            x: 0.1 + i as f32 * 0.1,
            y: 0.1,
            w: 0.1,
            h: 0.05,
            score: 0.9,
        })
        .collect();
    Observation {
        words,
        ..Default::default()
    }
}

#[test]
fn active_match_fast_confirm_handles_clear_and_unknown_transitions() {
    let mut engine = test_engine();
    let mut skip = words_obs(&["跳过"]);
    skip.words[0].y = 0.85;
    assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &skip, true).is_none());

    engine.force_match_started_secs_ago(60);
    engine.match_brain.observe_page(PageKind::InMatch, &empty_obs());
    let expected = Some(BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS));
    assert_eq!(engine.fast_match_transition_confirm(PageKind::Unknown, &skip, true), expected);
    assert_eq!(engine.confirm_pacing, ConfirmPacing::Cutscene);

    let mut unknown = words_obs(&["下半场"]);
    unknown.probes.pitch_like = true;
    assert_eq!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, true), expected);
    assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, false).is_none());
    unknown.probes.dialog_panel_on_black = true;
    assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, true).is_none());

    let no_old_frame = Observation { evidence_stale: true, ..skip.clone() };
    assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &no_old_frame, true).is_none());
    for page in [PageKind::KeyMatchDialog, PageKind::DifficultyPage, PageKind::FullTime, PageKind::MatchPause] {
        assert!(engine.fast_match_transition_confirm(page, &skip, true).is_none());
    }
    let risky = words_obs(&["退出", "跳过"]);
    assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &risky, true).is_none());
    let mut incomplete = skip.clone();
    incomplete.probes.unlabelled_popup_button = true;
    assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &incomplete, true).is_none());
    let mut dual = skip.clone();
    dual.detects = [0.4, 0.6].into_iter().map(|x| Detect {
        c: 2, s: 0.9, x, y: 0.70, w: 0.05, h: 0.05,
    }).collect();
    assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &dual, true).is_none());
    engine.match_brain.observe_page(PageKind::FullTime, &words_obs(&["全场结束"]));
    assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &skip, true).is_none());
}

#[test]
fn cutscene_wait_preserves_input_and_original_fallback() {
    #[derive(Default)]
    struct Source(Option<Instant>);
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "cutscene fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
        fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
    }
    #[derive(Default)]
    struct Pad(Vec<PadState>);
    impl PadSink for Pad {
        fn publish(&mut self, s: &PadState) { self.0.push(*s); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }

    let mut cfg = AppConfig::default();
    cfg.timing.human_pacing_enabled = false;
    cfg.timing.tap_hold_ms = 30;
    cfg.timing.tap_gap_ms = 40;
    let mut engine = BotEngine::new(cfg);
    let mut pad = Pad::default();
    let mut source = Source::default();
    let mut old = words_obs(&["比赛回放", "跳过"]);
    old.words[1].y = 0.85;
    engine.force_match_started_secs_ago(60);
    engine.match_brain.observe_page(PageKind::InMatch, &old);
    let action = BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS);
    assert!(engine.can_watch_cutscene_confirm(PageKind::HasConfirm, &old, &action));
    assert!(!engine.can_watch_cutscene_confirm(PageKind::MatchPause, &old, &action));
    assert!(!engine.can_watch_cutscene_confirm(PageKind::HasConfirm, &words_obs(&["付款确认"]), &action));

    assert_eq!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &old, true), Some(action.clone()));
    let start = Instant::now();
    let evidence = FrameEvidence::from_observation(&old, true, false, false);
    let (sent, _) = engine.execute_on_observation(action, &old, evidence, 0, &mut source, &mut pad);
    assert_eq!(sent, BotAction::Confirm);
    assert_eq!(pad.0, [PadState::neutral().with_button(buttons::A), PadState::neutral()]);
    assert!(start.elapsed() >= Duration::from_millis(30), "hold unchanged");
    let released = source.0.unwrap();
    assert_eq!(engine.next_input_at, Some(released + Duration::from_millis(40)));
    let deadline = engine.confirm_watch.unwrap().expires;
    assert_eq!(deadline, released + Duration::from_millis(640));
    let t = deadline - Duration::from_millis(300);
    let no_update = empty_obs();
    assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&old), true, t), Some(BotAction::Wait(100)));
    assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&no_update), true, t), Some(BotAction::Wait(100)));
    let stale = Observation { evidence_stale: true, ..words_obs(&["全场结束"]) };
    assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&stale), true, t), Some(BotAction::Wait(100)));
    let black = Observation { mostly_black: true, ..Default::default() };
    assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&black), true, t), Some(BotAction::Wait(100)));
    let poll = engine.tick(&old);
    assert!(matches!(poll, BotAction::Wait(_)));
    engine.execute(poll, &mut pad);
    assert_eq!(pad.0.iter().filter(|p| **p != PadState::neutral()).count(), 1);
    assert!(engine.cutscene_observation_wait(&FramePage::new(&old), true, deadline).is_none());
    assert!(engine.confirm_watch.is_none());
}

#[test]
fn cutscene_wait_releases_only_on_fresh_real_destination() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [v2_core::config::OcrModelTier::Tiny, v2_core::config::OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).expect("shipping models");
        let now = Instant::now();
        let live = test_engine().observe(&match_wake_fixture("inmatch_user_1.png"), &mut vision).unwrap();
        let replay = test_engine().observe(&match_wake_fixture("inmatch_popup_tr.png"), &mut vision).unwrap();
        let mut engine = test_engine();
        engine.match_brain.observe_page(PageKind::InMatch, &live);
        engine.confirm_watch = ConfirmPacing::Cutscene.begin(now, now);
        let t = now + Duration::from_millis(150);
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&replay), true, t), Some(BotAction::Wait(100)), "{tier:?} replay");
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&live), false, t), Some(BotAction::Wait(100)), "{tier:?} cached live");
        assert!(engine.cutscene_observation_wait(&FramePage::new(&live), true, t).is_none(), "{tier:?} fresh live");
        assert!(engine.confirm_watch.is_none());
    }
}

#[test]
fn page_capture_settle_does_not_delay_navigation_focus_or_live_skips() {
    assert_eq!(PAGE_CAPTURE_SETTLE, Duration::from_secs(1));
    for action in [BotAction::DpadRight, BotAction::DpadUp] {
        assert!(!wait_for_page_capture(PageKind::MatchHub, &action, false));
    }
    assert!(wait_for_page_capture(PageKind::MatchHub, &BotAction::Confirm, false));
    assert!(wait_for_page_capture(PageKind::Unknown, &BotAction::Confirm, true));
    assert!(!wait_for_page_capture(PageKind::InMatch, &BotAction::Confirm, false));
    assert!(!wait_for_page_capture(PageKind::HasConfirm, &BotAction::Confirm, false));
    assert!(!wait_for_page_capture(PageKind::InMatch, &BotAction::Back, false));
}

#[test]
fn confirmation_pacing_keeps_ordinary_fixed_and_replay_deadlines_distinct() {
    let press = Instant::now();
    let input_ready = press + Duration::from_millis(350);
    for wait in [ORDINARY_CONFIRM_WAIT_MS, crate::popup_brain::ORDINARY_CONFIRM_RETRY_WAIT_MS] {
        assert!(!ConfirmPacing::Ordinary.deferred(&BotAction::Confirm.with_wait(wait)));
    }
    assert!(ConfirmPacing::Ordinary.begin(press, input_ready).is_none());
    let replay = ConfirmPacing::VerifiedReplay.begin(press, input_ready).unwrap();
    assert_eq!(replay.expires, press + Duration::from_millis(ORDINARY_CONFIRM_WAIT_MS));
    let cutscene = ConfirmPacing::Cutscene.begin(press, input_ready).unwrap();
    assert_eq!(cutscene.expires, input_ready + Duration::from_millis(600));
    for policy in [ConfirmPacing::VerifiedReplay, ConfirmPacing::Cutscene] {
        assert!(!policy.deferred(&BotAction::Back.with_wait(policy.recheck_ms())));
    }
}

#[test]
fn post_release_gap_checks_new_pixels_but_never_sends_a_second_key_early() {
    let mut engine = test_engine();
    let start = Instant::now();
    let ready = start + Duration::from_secs(1);
    let settlement = words_obs(&["全场结束", "比赛数据"]);
    engine.next_input_at = Some(ready);
    engine.confirm_watch = ConfirmPacing::Cutscene.begin(start, ready);
    engine.last_ocr_frame = Some(42);
    let frame = FramePage::new(&settlement);
    assert_eq!(engine.gap_observation_wait(&frame, true, start), Some(BotAction::Wait(100)));
    assert_eq!(engine.confirmed_after_release, Some(42));
    let mut pad = RecordingPad::new();
    engine.execute(BotAction::Confirm, &mut pad);
    assert_eq!(engine.progress.actions, 0, "dispatch did not press during the gap");

    // The capture after the gap may reuse the proof only with identical
    // pixels and current probes, not a changed or unreadable image.
    assert!(engine.gap_observation_wait(&frame, false, ready).is_none());
    engine.last_ocr_frame = Some(43);
    assert_eq!(engine.cutscene_observation_wait(&frame, false, ready), Some(BotAction::Wait(100)));
    assert_eq!(engine.confirmed_after_release, None);
    assert!(engine.cutscene_observation_wait(&frame, true, ready).is_none());

    engine.next_input_at = Some(ready);
    engine.reset_session();
    assert_eq!(engine.next_input_at, Some(ready), "switch/reset cannot shorten physical gap");
}

#[test]
fn post_release_verified_popup_reuses_identical_proof_after_the_gap() {
    let mut engine = test_engine();
    let now = Instant::now();
    let ready = now + Duration::from_millis(220);
    let settlement = words_obs(&["全场结束", "比赛数据"]);
    engine.confirm_watch = ConfirmPacing::VerifiedReplay.begin(now, ready);
    engine.next_input_at = Some(ready);
    engine.last_ocr_frame = Some(100);
    let frame = FramePage::new(&settlement);
    assert!(engine.gap_observation_wait(&frame, true, now).is_some());
    assert_eq!(engine.confirmed_after_release, Some(100));
    assert!(engine.gap_observation_wait(&frame, false, ready).is_none());
    assert!(engine.wait_after_popup_confirm(PageKind::FullTime, &settlement, false).is_none());
    assert!(engine.confirm_watch.is_none());
}

#[test]
fn same_frame_page_rechecks_context_and_uses_new_evidence() {
    let o = words_obs(&["继续"]);
    let frame = FramePage::new(&o);
    let mut brain = MatchBrain::new();
    assert_eq!(frame.get(&brain), PageKind::Unknown);
    brain.observe_page(PageKind::BootSplash, &o);
    assert_eq!(frame.get(&brain), PageKind::HasConfirm);

    let mut next = o.clone();
    next.replace_words(words_obs(&["付款确认"]).words);
    assert_eq!(FramePage::new(&next).get(&brain), PageKind::PaymentConfirmDialog);

    let mut pitch = empty_obs();
    pitch.probes.top_right_has_content = true;
    let memo = FramePage::new(&pitch);
    assert_eq!(memo.get(&brain), PageKind::Unknown);
    brain.observe_page(PageKind::InMatch, &pitch);
    assert_eq!(memo.get(&brain), PageKind::InMatch);

    let scored = Observation {
        detects: vec![Detect { c: crate::match_brain::CLASS_MAIN_MENU, s: 0.6, x: 0.2, y: 0.2, w: 0.1, h: 0.1 }],
        ..Default::default()
    };
    brain.set_min_score(0.5);
    let memo = FramePage::new(&scored);
    assert_eq!(memo.get(&brain), PageKind::MainMenu);
    brain.set_min_score(0.9);
    assert_eq!(memo.get(&brain), PageKind::Unknown);
}

#[test]
fn release_replay_real_frames_match_uncached_decisions() {
    use crate::scenarios::{MyLeagueScenario, WeeklyScenario, AiLadderScenario};
    use v2_core::config::OcrModelTier;

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    // Keep frames in flow order with both real focus changes and mode switches.
    let fixtures = [
        ("intlboot/boot_splash.png", 0),
        ("intlboot/inbox_popup.png", 0),
        ("matchhub_user_1.png", 0),
        ("matchhub_user_2.png", 0),
        ("user_focus_go.png", 0),
        ("keymatch_p3.png", 0),
        ("difficulty_3.png", 0),
        ("difficulty_2.png", 0),
        ("match_start_page.png", 0),
        ("inmatch_user_1.png", 0),
        ("inmatch_popup_tr.png", 0),
        ("fulltime_user_1.png", 0),
        ("postmatch_popup_2.png", 0),
        ("weekly/weekly_hub.png", 1),
        ("weekly/weekly_event_home_popup.png", 1),
        ("weekly/wk_difficulty_focus.png", 1),
        ("cnmatch/cn_ladder_mode_select_20261120.png", 2),
        ("rank_progress_20261107.png", 2),
        ("cnmatch/cn_reconnect_popup_20261120.png", 2),
    ];
    let mut prepared = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).expect("load shipped OCR and YOLO");
        for (file, mode) in fixtures {
            let frame = match_wake_fixture(file);
            let mut observer = test_engine();
            let observation = observer.observe(&frame, &mut vision).expect(file);
            assert!(!observation.evidence_stale, "{tier:?} {file}");
            prepared.push((file, mode, tier, observation));
        }
    }

    fn replay(
        prepared: &[(&str, usize, OcrModelTier, Observation)], bypass: bool,
    ) -> (Vec<String>, Duration) {
        let mut engines = [test_engine(), test_engine(), test_engine()];
        engines[0].register(Box::new(MyLeagueScenario::new()));
        engines[1].register(Box::new(WeeklyScenario::new()));
        engines[2].register(Box::new(AiLadderScenario::new()));
        let mut trace = Vec::new();
        let mut time = Duration::ZERO;
        for (i, (file, mode, tier, obs)) in prepared.iter().enumerate() {
            if i > 0 && tier != &prepared[i - 1].2 {
                for engine in &mut engines { engine.reset_session(); }
            }
            let engine = &mut engines[*mode];
            let mut page = FramePage::new(obs);
            page.bypass = bypass;
            let start = Instant::now();
            let action = engine.tick_frame(&page, true, &mut |_| None);
            time += start.elapsed();
            trace.push(format!("{tier:?} {file} {action:?} {:?} {:?} {:?} {:?} {} {} {}",
                engine.last_page, page.get(&engine.match_brain), obs.focused_hub_slot,
                obs.probes.league_difficulty, engine.division_number(), engine.rating(),
                engine.matches_done()));
        }
        (trace, time)
    }
    let (old, _) = replay(&prepared, true);
    let (new, _) = replay(&prepared, false);
    assert_eq!(new, old);

    if std::env::var_os("V2_SAME_FRAME_BENCH").is_some() {
        let mut baseline = Vec::new();
        let mut cached = Vec::new();
        for i in 0..101 {
            // Alternate which path runs first to reduce thermal/order effects.
            let (a, b) = if i % 2 == 0 {
                (replay(&prepared, true), replay(&prepared, false))
            } else {
                let b = replay(&prepared, false);
                (replay(&prepared, true), b)
            };
            assert_eq!(a.0, b.0);
            if i > 0 {
                baseline.push(a.1.as_secs_f64() * 1e6 / prepared.len() as f64);
                cached.push(b.1.as_secs_f64() * 1e6 / prepared.len() as f64);
            }
        }
        baseline.sort_unstable_by(f64::total_cmp);
        cached.sort_unstable_by(f64::total_cmp);
        eprintln!("decision only ({} real observations): baseline median {:.2} µs P95 {:.2} µs; same-frame median {:.2} µs P95 {:.2} µs",
            prepared.len(), baseline[49], baseline[94], cached[49], cached[94]);
    }
}

#[test]
#[ignore = "requires local EFB_FAILED_CHALLENGE detail, list and reset home screenshots"]
fn local_failed_challenge() {
    use v2_core::config::OcrModelTier;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let paths = std::env::var_os("EFB_FAILED_CHALLENGE").unwrap();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).unwrap();
        let mut reader = test_engine();
        let frames: Vec<_> = std::env::split_paths(&paths).map(|file| {
            let (bgra,w,h) = v2_vision::load_image_bgra(&file).unwrap();
            let frame = Frame { bgra, w, h, stride: w*4, dbg: String::new() };
            let o = reader.observe_with_quality(&frame, &mut vision, true, Some(false)).unwrap().observation;
            let p = &o.probes;
            println!("{tier:?} {:?} words={:?} buttons={:?} checks={:?} focus={:?} launch={}",
                crate::scenarios::weekly::classify_weekly(&o),
                o.words.iter().map(|w| &w.text).collect::<Vec<_>>(), o.popup_buttons,
                p.weekly_challenge_checks, [p.weekly_challenge_first_focused,p.weekly_challenge_second_focused],
                p.league_go_match_focused);
            o
        }).collect();
        // Feed the real failed-home → challenge-list transition to the
        // post-input scheduler, including the original 650 ms Back budget.
        let now = Instant::now();
        let mut pending = input_review::MenuSettleReview::begin(Some("intlweekly"), PageKind::Unknown,
            &frames[0], &BotAction::Back.with_wait(650), None, false, now);
        assert!(pending.is_some(), "{tier:?}");
        let poll = now + Duration::from_millis(150);
        assert_eq!(input_review::MenuSettleReview::check(&mut pending, Some("intlweekly"),
            PageKind::Unknown, &frames[0], true, false, poll), input_review::Outcome::Wait);
        assert_eq!(input_review::MenuSettleReview::check(&mut pending, Some("intlweekly"),
            PageKind::Unknown, &frames[1], true, false, poll), input_review::Outcome::Proceed);
        let mut path = r2_engine("intlweekly");
        assert!((0..2).any(|_| path.tick(&frames[0]).is_back()));
        let submit = (0..4).find_map(|_| {
            let a = path.tick(&frames[1]);
            assert!(a.is_confirm() || matches!(a, BotAction::Wait(_)));
            a.is_confirm().then_some(a)
        }).expect("未重进原挑战");
        assert_entry_submitted(&mut path, &frames[1], submit);
        let transition = &mut path.page_transition.menu_settle;
        assert!(transition.is_some(), "{tier:?} re-entry must watch the submitted card");
        let poll = Instant::now() + Duration::from_millis(250);
        let check = |pending: &mut Option<input_review::MenuSettleReview>, o: &Observation| {
            input_review::MenuSettleReview::check(pending, Some("intlweekly"),
                PageKind::Unknown, o, true, false, poll)
        };
        assert_eq!(check(transition, &frames[1]), input_review::Outcome::Wait);
        let mut blocked = frames[2].clone();
        blocked.probes.corner_loading_verified = true;
        assert_eq!(check(transition, &blocked), input_review::Outcome::Wait);
        assert_eq!(check(transition, &frames[2]), input_review::Outcome::Proceed);
        // The actual screenshot has no right check. Keep OCR, focus and
        // geometry unchanged and simulate only the post-win check.
        let mut won = frames[1].clone();
        assert_eq!(won.probes.weekly_challenge_checks, [true, false]);
        won.probes.weekly_challenge_checks[1] = true;
        let mut after_win = r2_engine("intlweekly");
        let mut moves = 0;
        let mut returned = false;
        for _ in 0..8 {
            let action = after_win.tick(&won);
            println!("{tier:?} simulated second check {action:?}");
            match action.inner() {
                BotAction::DpadRight => moves += 1,
                BotAction::Wait(_) => {}
                BotAction::Back => { returned = true; break; }
                _ => panic!("unexpected completed list action {action:?}"),
            }
        }
        assert!(returned && moves == 2);

        for via_list in [true,false] {
            let mut e = test_engine();
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlweekly"));
            let review = |e: &mut BotEngine, n: usize| {
                let a = e.tick(&frames[n]);
                println!("{tier:?} frame={n} {a:?} {:?}", e.last_decision_reason);
                a
            };
            let a = review(&mut e, 0);
            assert!(a.is_back() || (matches!(a, BotAction::Wait(_)) && review(&mut e, 0).is_back()));
            assert!(matches!(review(&mut e, 0), BotAction::Wait(_)));
            if via_list {
                assert!((0..4).any(|_| {
                    let a = review(&mut e, 1);
                    assert!(a.is_confirm() || matches!(a, BotAction::Wait(_)));
                    a.is_confirm()
                }));
                assert!(matches!(review(&mut e, 1), BotAction::Wait(_)));
            }
            assert!((0..6).any(|_| {
                let a = review(&mut e, 2);
                assert!(a.is_confirm() || matches!(a, BotAction::Wait(_)));
                a.is_confirm()
            }));
        }
    }
}

#[test]
fn v509_match_modes_wait_on_live_update_and_do_not_enter_during_pairing() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let mut engine = r2_engine(mode);
        let mut update = words_obs(&["实时更新正在进行", "应用实时更新", "2%", "按“确认”按钮", "法律及隐私政策"]);
        update.probes.has_pixels = true;
        for _ in 0..3 {
            assert!(matches!(engine.tick(&update), BotAction::Wait(_)), "{mode}");
        }
        let mut pairing = words_obs(&["配对中..", "返回"]);
        pairing.probes.has_pixels = true;
        pairing.detects.push(crate::Detect { c: 1, s: 0.97, x: 0.07, y: 0.91, w: 0.12, h: 0.05 });
        let mut engine = r2_engine(mode);
        assert_eq!(engine.match_brain.classify_with_probes(&pairing, &pairing.probes), PageKind::Unknown);
        assert_eq!(crate::scenarios::classify_menu(&pairing), crate::scenarios::MenuScreen::Unknown);
        for _ in 0..3 {
            assert!(matches!(engine.tick(&pairing), BotAction::Wait(_)));
            assert_ne!(engine.last_page_kind(), PageKind::LeaguePage);
        }
    }
}

#[test]
fn league_back_fallback_rejects_transition_frames_in_both_classifiers() {
    use crate::scenarios::{classify_menu, MenuScreen};
    for words in [
        &["B", "返回"][..], &["跳过", "A"], &["C", "跳过A>"], &["跳过 >"],
        &["FPS", "120", "CPU", "86℃", "GPU", "84℃", "返回"],
        &["跳过", "返回", "0", "0", "0"], &["下一步", "返回"],
        &["联赛排名", "最佳射手", "助攻王", "返回"],
    ] {
        let mut o = words_obs(words);
        o.probes.has_pixels = true;
        o.detects.push(crate::Detect { c: 1, s: 0.97, x: 0.07, y: 0.91, w: 0.12, h: 0.05 });
        assert_ne!(MatchBrain::new().classify(&o), PageKind::LeaguePage, "{words:?}");
        assert_ne!(classify_menu(&o), MenuScreen::LeaguePage, "{words:?}");
    }
}

#[test]
fn league_back_fallback_preserves_home_and_does_not_navigate_on_return_alone() {
    use crate::scenarios::{classify_menu, MenuScreen};
    for mode in ["intlweekly", "intlladder", "intl", "intlstud"] {
        let mut e = r2_engine(mode);
        let mut o = words_obs(&["B", "返回"]);
        o.probes.has_pixels = true;
        o.detects.push(crate::Detect { c: 1, s: 0.97, x: 0.07, y: 0.91, w: 0.12, h: 0.05 });
        for _ in 0..3 {
            let a = e.tick(&o);
            assert_ne!(e.last_page_label(), "联赛主页", "{mode}: {a:?}");
            assert!(matches!(a, BotAction::Wait(_) | BotAction::Nothing), "{mode}: {a:?}");
        }
    }
    for text in [&["赛程表", "赛季记录", "返回"], &["前往比赛", "比赛记录", "赛程表"], &["下个赛季", "赛程表", "赛季纪录"]] {
        let mut o = words_obs(text);
        o.detects.push(crate::Detect { c: 1, s: 0.97, x: 0.07, y: 0.91, w: 0.12, h: 0.05 });
        assert_eq!(MatchBrain::new().classify(&o), PageKind::LeaguePage);
        assert_eq!(classify_menu(&o), MenuScreen::LeaguePage);
    }
}

#[test]
fn v509_weak_league_does_not_mask_transition() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let league = words_obs(&["赛程表", "赛季记录", "比赛记录", "跳过"]);
        assert_eq!(FramePage::for_scenario(&league, Some(mode))
            .with_scenario_override(PageKind::LeaguePage), PageKind::LeaguePage);
        for text in ["配对中..", "跳过", "正在匹配", "正在结算", "加载中"] {
            let o = words_obs(&[text]);
            let page = FramePage::for_scenario(&o, Some(mode));
            assert_eq!(page.with_scenario_override(PageKind::LeaguePage), PageKind::Unknown);
            assert_eq!(page.with_scenario_override(PageKind::FullTime), PageKind::FullTime);
            assert_eq!(FramePage::for_scenario(&o, Some("intlstud"))
                .with_scenario_override(PageKind::LeaguePage), PageKind::LeaguePage);
        }
    }
}


#[test]
fn v509_weekly_retry_grace_needs_submission_and_ends_by_fifth_pair() {
    use crate::scenario::ScenarioFrame;
    use PageKind::{HasConfirm, LeaguePage};
    let mut failed = words_obs(&["未能完成挑战2", "活动信息", "前往比赛", "主要奖励", "返回", "比赛历史"]);
    let mut list = words_obs(&["挑战清单", "以1胜为目标", "比赛次数上限:1", "返回"]);
    let mut reset = words_obs(&["完成的条件", "前往比赛", "主要奖励", "胜场", "0/1"]);
    reset.words[4].x = 0.8;
    reset.words[4].y = 0.26;
    for o in [&mut failed, &mut list, &mut reset] { o.probes.has_pixels = true; }
    for accepted in [true, false] {
        let mut e = r2_engine("intlweekly");
        for o in [&failed, &failed] {
            e.record_page_history(HasConfirm, None);
            e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(o)));
        }
        e.input_receipts.record_submission(100, accepted, None, None);
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(&list)));
        assert_eq!(e.last_loop_diag_at.is_none(), accepted);
        if !accepted { continue; }
        e.input_receipts.record_submission(200, true, None, None);
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(&reset)));
        assert!(e.last_loop_diag_at.is_none());
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(&list)));
        assert!(e.last_loop_diag_at.is_some());
    }
}

#[test]
fn v509_entry_status_counts_publications_only() {
    let mut e = r2_engine("intlweekly");
    for expected in ["比赛入口 · 已提交", "比赛入口 · 已重试 1/2", "比赛入口 · 已重试 2/2"] {
        e.match_entry.candidate = Some(match_entry::Entry::Hub);
        e.match_entry.submitted(Instant::now());
        for _ in 0..3 {
            assert!(matches!(e.tick(&r2_hub()), BotAction::Wait(_)));
            assert_eq!(e.last_decision_reason.unwrap().page, Some(expected));
        }
    }
}


fn r2_engine(mode: &str) -> BotEngine {
    let mut e = test_engine();
    for s in crate::scenarios::all_scenarios() { e.register(s); }
    assert!(e.set_active(mode));
    e
}

#[test]
fn r2_hub_budget_is_shared_across_flicker_and_fires_on_three_presses() {
    for (mode, slot) in [("intlweekly",0), ("intlladder",1), ("intl",2)] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = Some(slot);
        for attempt in 1..=3 {
            assert!(!e.tick(&hub).is_confirm());
            assert!(!e.tick_with_fragment_reread(&hub, false, &mut |_| None).is_confirm());
            assert!(!e.tick(&hub).is_confirm());
            let mut a = e.tick(&hub);
            // The first scenario visit has its own carousel settle delay.
            if a == BotAction::Wait(500) { a = e.tick(&hub); }
            assert!(a.is_confirm(), "{mode} {attempt} {a:?} {:?}", e.last_decision_reason);
            assert_eq!(e.match_entry.candidate, Some(match_entry::Entry::Hub));
            e.match_entry.submitted(Instant::now());
            assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
            let mut dark = hub.clone();
            dark.focused_hub_slot = None;
            dark.probes.corner_loading_verified = true;
            assert!(matches!(e.tick(&dark), BotAction::Wait(_)));
            e.match_entry.elapse(4);
        }
        assert_eq!(e.tick(&hub), BotAction::Nothing);
        assert!(e.session.faulted && e.session.failure_dump_requested);
    }
}

#[test]
fn r2_launch_waits_for_pairing_without_back_or_repeated_a() {
    let mut e = r2_engine("intlweekly");
    let mut home = words_obs(&["前往比赛","赛程","下一场比赛","赛事等级"]);
    home.probes.has_pixels = true;
    home.probes.league_go_match_focused = true;
    home.words[0].y = 0.22;
    assert!((0..9).any(|_| e.tick(&home).is_confirm()), "{:?}", e.last_decision_reason);
    assert_eq!(e.match_entry.candidate, Some(match_entry::Entry::Launch));
    e.match_entry.submitted(Instant::now());
    e.match_entry.elapse(4);
    for _ in 0..8 { assert!(matches!(e.tick(&home), BotAction::Wait(_))); }
    let mut search = words_obs(&["配对中..","返回"]);
    search.probes.has_pixels = true;
    for _ in 0..3 {
        assert!(matches!(e.tick(&search), BotAction::Wait(_)));
        assert!(matches!(e.tick(&home), BotAction::Wait(_)));
        e.match_entry.elapse(30);
    }
    assert_eq!(e.tick(&search), BotAction::Nothing);
    assert!(e.session.faulted);
}

#[test]
fn r2_weekly_entry_deadline_survives_lost_focus_and_unknown_page() {
    let mut e = r2_engine("intlweekly");
    let mut hub = r2_hub();
    assert!((0..5).any(|_| e.tick(&hub).is_confirm()));
    e.match_entry.submitted(Instant::now());
    e.match_entry.elapse(4);
    hub.focused_hub_slot = Some(1);
    let action = e.tick(&hub);
    assert!(!action.is_confirm() && !action.is_back());
    let mut unknown = words_obs(&["返回"]);
    unknown.probes.has_pixels = true;
    assert!(matches!(e.tick(&unknown), BotAction::Wait(_)));
    e.match_entry.elapse(17);
    assert_eq!(e.tick(&hub), BotAction::Nothing);
    assert!(e.session.faulted);
}

fn r2_hub() -> Observation {
    let mut hub = words_obs(&["比赛", "活动", "eFootball联赛", "我的联赛", "自定义锦标赛"]);
    for (i, x) in [(1, 0.095), (2, 0.458), (3, 0.72)] {
        hub.words[i].x = x;
        hub.words[i].y = 0.70;
    }
    hub.focused_hub_slot = Some(0);
    hub.probes.has_pixels = true;
    hub
}

struct EntryFixture;
impl Capturer for EntryFixture {
    fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
    fn backend_name(&self) -> &'static str { "fixture" }
    fn recycle(&mut self, _: Vec<u8>) {}
}

fn assert_entry_submitted(e: &mut BotEngine, o: &Observation, action: BotAction) {
    let evidence = FrameEvidence::from_observation(o, true, false, false);
    let mut pad = RecordingPad::new();
    let (sent, _) = e.execute_on_observation(action.clone(), o, evidence, 0, &mut EntryFixture, &mut pad);
    assert_eq!(sent.inner(), action.inner());
    assert!(e.last_feedback_submitted && pad.publish_calls > 0);
}

fn notice_sample(loan: bool) -> Observation {
    let mut o = Observation::default();
    o.probes.has_pixels = true;
    let (heading, body) = if loan {
        ("有新的租借球员可供签下", "通过转至[兑换积分]>[租借球员]签下租借球员。")
    } else {
        ("联赛信息已更新", "通过转至[兑换积分]查看详情。")
    };
    for (text, y, h) in [(heading, 0.565, 0.06), (body, 0.66, 0.03), ("OK", 0.76, 0.03)] {
        o.words.push(crate::Word { text: text.into(), x: 0.47, y: y - h/2.0, w: 0.06, h, score: 0.99 });
    }
    o.popup_buttons.push(crate::popup_brain::PopupButton {
        label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.76,
        w: 0.06, h: 0.03, luma: 155, accent: 0.9,
    });
    o
}

#[test]
fn notice_retry_requires_two_submitted_b_and_only_one_a() {
    let mut e = r2_engine("intl");
    let o = notice_sample(false);
    for _ in 0..2 {
        // Decisions alone cannot consume an attempt.
        for _ in 0..3 { assert!(e.tick(&o).is_back(), "{:?}", e.last_decision_reason); }
        assert_entry_submitted(&mut e, &o, BotAction::Back);
    }
    assert!(matches!(e.tick_with_fragment_reread(&o, false, &mut |_| None), BotAction::Wait(_)));
    let a = e.tick(&o);
    assert!(a.is_confirm(), "{a:?} {:?}", e.last_decision_reason);
    assert_eq!(e.last_decision_reason.as_ref().unwrap().code, "popup_back_retry_ok");
    assert_entry_submitted(&mut e, &o, a);
    assert!(matches!(e.tick(&o), BotAction::Wait(_)));
    let later = Instant::now() + Duration::from_secs(7);
    assert_eq!(e.review_return_retry(&o, PageKind::HasConfirm, true, later), Some(BotAction::Nothing));
    assert!(e.session.stopped);
}

#[test]
fn notice_retry_keeps_sensitive_and_ambiguous_cases_blocked() {
    for loan in [true, false] {
        for variant in 0..9 {
            let mut e = r2_engine("intl");
            let mut o = notice_sample(loan);
            match variant {
                0 => o.popup_buttons.push(crate::popup_brain::PopupButton {
                    label: "取消".into(), is_confirm: false, center_x: 0.7, ..o.popup_buttons[0].clone()
                }),
                1 => o.probes.unlabelled_popup_button = true,
                2 => o.popup_buttons[0].accent = 0.0,
                3 => o.words[1].text.push_str("是否消耗积分？"),
                4 => o.words[1].text.push_str("兑换球员"),
                5 => o.words[2].score = 0.4,
                6 => o.words[1].text.push_str("500 GP"),
                7 => o.probes.weekly_footer_unlabelled_button = true,
                _ => o.words[1].text.push_str("签约"),
            }
            let now = Instant::now();
            assert!(!e.tick(&o).is_confirm(), "{loan} {variant}");
            e.last_page = PageKind::HasConfirm;
            for _ in 0..2 { e.note_popup_press(&o, &BotAction::Back, now); }
            // Losing the second option or the price on the next frame is not approval.
            let clean = notice_sample(loan);
            let action = e.review_return_retry(&clean, PageKind::HasConfirm, true, now);
            assert_eq!(action, Some(BotAction::Nothing), "{loan} {variant}");
            assert!(e.session.stopped);
        }
    }
}

#[test]
fn notice_retry_does_not_transfer_to_changed_body_or_count_rejected_input() {
    struct Rejected;
    impl PadSink for Rejected {
        fn publish(&mut self, _: &PadState) {}
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
        fn submission_evidence(&self) -> Option<(bool, Option<bool>)> { Some((false, None)) }
    }
    let mut e = r2_engine("intl");
    let o = notice_sample(false);
    assert!(e.tick(&o).is_back());
    let evidence = FrameEvidence::from_observation(&o, true, false, false);
    e.execute_on_observation(BotAction::Back, &o, evidence, 0, &mut EntryFixture, &mut Rejected);
    assert_entry_submitted(&mut e, &o, BotAction::Back);
    assert!(e.tick(&o).is_back());
    assert_entry_submitted(&mut e, &o, BotAction::Back);
    let mut other = notice_sample(false);
    other.words[1].text = "通过转至[兑换积分]查看记录。".into();
    assert_eq!(e.tick(&other), BotAction::Nothing);
    assert!(e.session.stopped);
}

#[test]
fn notice_retry_waits_for_departure_and_excludes_other_modes() {
    let o = notice_sample(true);
    for mode in ["intlweekly", "intlladder", "intlstud"] {
        let mut e = r2_engine(mode);
        assert_eq!(e.review_return_retry(&o, PageKind::HasConfirm, true, Instant::now()), None);
    }
    let mut e = r2_engine("intl");
    let a = e.tick(&o);
    assert!(a.is_confirm());
    assert_entry_submitted(&mut e, &o, a);
    e.observe_popup_departure(&Observation::default(), PageKind::Unknown, true);
    assert!(matches!(e.tick(&o), BotAction::Wait(_)));
    e.observe_popup_departure(&Observation::default(), PageKind::LeaguePage, true);
    assert!(e.tick(&o).is_confirm());
}

#[test]
#[ignore = "EFB_LOAN_NOTICE contains the local league notice frames"]
fn local_loan_notice_confirms_only_once() {
    use v2_core::config::OcrModelTier;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = std::path::PathBuf::from(std::env::var_os("EFB_LOAN_NOTICE").unwrap());
    let mut failed = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu, v2_vision::VisionOptions { tier, ..Default::default() }).unwrap();
        for name in ["before-1.png", "screenshot.png", "1440p.png"] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&dir.join(name)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let mut e = r2_engine("intl");
            e.cfg.ocr_tier = tier;
            let o = e.observe(&frame, &mut vision).unwrap();
            let a = e.tick(&o);
            eprintln!("{tier:?} {name} {a:?} {:?}", e.last_decision_reason);
            assert_eq!(popup_safety::sensitive_reason(&o), Some("兑换"));
            if !a.is_confirm() { failed.push((tier, name)); continue; }
            assert_entry_submitted(&mut e, &o, a);
            assert!(matches!(e.tick(&o), BotAction::Wait(_)));
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
#[ignore = "EFB_LADDER_FRAMES must contain private promotion.png and hub.png"]
fn ladder_fix_local_frames() {
    use v2_core::config::OcrModelTier;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = std::path::PathBuf::from(std::env::var_os("EFB_LADDER_FRAMES").unwrap());
    let mut failures = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).unwrap();
        for name in ["promotion.png", "hub.png"] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&dir.join(name)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let mut e = r2_engine("intlladder");
            e.cfg.ocr_tier = tier;
            e.cfg.ai_ladder.auto_skip_division = true;
            if name == "hub.png" { e.cfg.ai_ladder.stop_at_rating = 2300; }
            let o = e.observe(&frame, &mut vision).unwrap();
            if name == "hub.png" {
                for mode in ["intl", "intlweekly", "intlladder", "intlstud"] {
                    for label in ["GPU", "GPU 86°C", "100 GP"] {
                        let price = label == "100 GP";
                        let page = o.with_additional_words([Word {
                            text: label.into(), x: 0.52, y: if price { 0.4 } else { 0.005 },
                            w: 0.085, h: 0.02, score: 0.99,
                        }]);
                        let mut bot = r2_engine(mode);
                        bot.cfg.ocr_tier = tier;
                        let first = (0..5).map(|_| bot.tick(&page)).find(|a| !matches!(a, BotAction::Wait(_)));
                        match first {
                            None if price => {}
                            Some(a) if !price && match mode {
                                "intlstud" => a.is_back(),
                                "intlweekly" => a.is_confirm(),
                                _ => matches!(a.inner(), BotAction::DpadRight),
                            } => assert_entry_submitted(&mut bot, &page, a),
                            a => failures.push(format!("{tier:?} {mode} {label} {a:?}")),
                        }
                    }
                }
                for mode in ["intlstud", "intlstudbuy", "intlstudtrain"] {
                    let mut workshop = r2_engine(mode);
                    workshop.cfg.ocr_tier = tier;
                    let action = (0..4).map(|_| workshop.tick(&o)).find(|a| !matches!(a, BotAction::Wait(_)));
                    match action {
                        Some(a) if a.is_back() => assert_entry_submitted(&mut workshop, &o, a),
                        a => failures.push(format!("{tier:?} {mode} {a:?} {:?} {:?}", workshop.last_decision_reason,
                            o.words.iter().map(|w| &w.text).collect::<Vec<_>>())),
                    }
                }
            }
            let first = (0..3).map(|_| e.tick(&o)).find(|a| !matches!(a, BotAction::Wait(_)));
            match first {
                Some(a) if matches!(a.inner(), BotAction::DpadRight) => assert_entry_submitted(&mut e, &o, a),
                other => failures.push(format!("{tier:?} {name} {other:?} {:?}", e.last_decision_reason)),
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn r5_workshop_hub_promo_back_only() {
    let mut hub = promo_hub();
    hub.words.push(Word { text: "GPU".into(), x: 0.52, y: 0.005, w: 0.03, h: 0.02, score: 0.99 });
    hub.words.push(Word { text: "返回".into(), x: 0.06, y: 0.92, w: 0.06, h: 0.03, score: 0.99 });
    hub.probes.back_only_footer = true;
    for mode in ["intlstud", "intlstudbuy", "intlstudtrain"] {
        let mut engine = r2_engine(mode);
        let steps: Vec<_> = (0..5).map(|_| engine.tick(&hub)).collect();
        assert!(steps.iter().any(|a| a.is_back()), "{mode}: {steps:?}");
        assert!(steps.iter().all(|a| !a.is_confirm()));
        let mut e = r2_engine(mode);
        let back = (0..5).map(|_| e.tick(&hub)).find(|a| a.is_back()).unwrap();
        assert_entry_submitted(&mut e, &hub, back);
    }
    for case in 0..9 {
        let mut invalid = hub.clone();
        match case {
            0 => invalid.words[5].text = "SIGN".into(),
            1 => invalid.words[5].y = 0.4,
            2 => invalid.words[6].text = "100 GP".into(),
            3 => invalid.words[7].text = "".into(),
            4 => invalid.evidence_stale = true,
            5 => invalid.probes.dialog_panel_on_black = true,
            6 => invalid.words[6].text = "确认签约".into(),
            7 | 8 => {
                invalid.words[3].text = "初出茅庐".into();
                invalid.words.push(Word { text: "赢得比赛并签下球员。".into(),
                    x: if case == 7 { 0.4 } else { 0.69 }, y: if case == 7 { 0.77 } else { 0.41 },
                    w: 0.19, h: 0.035, score: 0.98 });
            }
            _ => unreachable!(),
        }
        let mut engine = r2_engine("intlstud");
        for _ in 0..4 {
            let a = engine.tick(&invalid);
            assert!(!a.is_back() && !a.is_confirm(), "{case}: {a:?}");
        }
    }
}

fn promo_hub() -> Observation {
    let mut hub = r2_hub();
    hub.words.push(Word { text: "SIGN 1 RANDOM PLAYER!".into(), x: 0.09, y: 0.55,
        w: 0.21, h: 0.04, score: 0.95 });
    hub
}

#[test]
fn v512_activity_copy_tracks_slot_and_rechecks_all_other_words() {
    for slot in [0, 1, 2] {
        let mut hub = promo_hub();
        let left = crate::hub_tiles::HUB_SLOT_RANGES[slot].0;
        hub.words[slot + 1].text = hub.words[1].text.clone();
        if slot != 0 { hub.words[1].text = "初出茅庐".into(); }
        hub.focused_hub_slot = Some(slot);
        let ad = hub.words.last_mut().unwrap();
        ad.x = left + 0.02;
        ad.text = "Sign 3 Random Players!".into();
        let mut e = r2_engine("intlweekly");
        assert!(!e.tick(&hub).is_confirm());
        assert!((0..4).any(|_| e.tick(&hub).is_confirm()), "slot {slot}");
    }
    let mut split = promo_hub();
    let mut ad = split.words.pop().unwrap();
    ad.text = "SIGN".into();
    ad.w = 0.06;
    split.words.push(ad.clone());
    ad.x = 0.155;
    ad.w = 0.16;
    ad.text = "A RANDOM PLAYER!".into();
    split.words.push(ad);
    let mut e = r2_engine("intlweekly");
    assert!((0..5).any(|_| e.tick(&split).is_confirm()));
    for text in ["SIGN", "SIGN NOW", "SIGN 2 RANDOM PLAYERS FOR 100 GP", "SIGN 2 RANDOM PLAYERS! PAY"] {
        let mut h = promo_hub();
        h.words.last_mut().unwrap().text = text.into();
        let mut e = r2_engine("intlweekly");
        assert!((0..5).all(|_| !e.tick(&h).is_confirm()), "{text}");
    }
}

#[test]
fn v512_hub_exit_requires_two_matching_clear_reads_and_then_allows_a_new_visit() {
    for (second, fresh, modal, exited) in [
        (PageKind::MainMenu, true, false, true),
        (PageKind::LeaguePage, true, false, false),
        (PageKind::MainMenu, false, false, false),
        (PageKind::MainMenu, true, true, false),
    ] {
        let mut e = r2_engine("intlladder");
        let mut hub = r2_hub();
        hub.focused_hub_slot = None;
        e.tick(&hub);
        e.match_entry.elapse(31);
        let mut other = words_obs(&["比赛", "我的球队", "合约", "任务"]);
        other.probes.has_pixels = true;
        e.review_match_entry(&e.frame_page(&other), PageKind::MainMenu, true, None, Instant::now());
        other.probes.unlabelled_popup_button = modal;
        e.review_match_entry(&e.frame_page(&other), second, fresh, None, Instant::now());
        e.tick(&hub);
        assert_eq!(e.session.faulted, !exited);
    }
}

#[test]
fn v512_single_other_page_cannot_rearm_hub_recovery() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = None;
        let mut other = words_obs(&["比赛", "我的球队", "合约", "任务"]);
        other.probes.has_pixels = true;
        e.tick(&hub);
        e.match_entry.elapse(13);
        e.tick(&hub);
        for _ in 0..2 {
            e.review_match_entry(&e.frame_page(&other), PageKind::MainMenu, true, None, Instant::now());
            e.match_entry.elapse(9);
            e.tick(&hub);
        }
        assert!(e.session.faulted, "{mode}: 31 seconds with no confirmed departure");
        assert_eq!(e.poll_side_channels().logs.iter().filter(|s| s.contains("重新定位一次")).count(), 1);
    }
}

#[test]
fn v512_hub_recovery_once_without_input_or_new_deadline() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = None;
        assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        e.match_entry.elapse(13);
        assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        assert!(e.last_decision_reason.as_ref().unwrap().detail.contains("重新定位"), "{mode}");
        e.match_entry.elapse(13);
        assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        assert!(!e.last_decision_reason.as_ref().unwrap().detail.contains("重新定位"));
        e.match_entry.elapse(5);
        assert_eq!(e.tick(&hub), BotAction::Nothing);
        assert!(e.session.faulted);
        let log = e.poll_side_channels().logs.join(" ");
        assert!(log.contains("焦点") && log.contains("按键") && log.contains("目标"), "{log}");
    }
}

#[test]
fn v512_hub_recovery_cannot_rearm_a_sensitive_page() {
    let mut e = r2_engine("intlladder");
    let mut hub = r2_hub();
    hub.focused_hub_slot = None;
    e.tick(&hub);
    e.match_entry.elapse(14);
    let mut pay = hub.clone();
    let mut words = pay.words.clone();
    words.push(Word { text: "Pay 100 GP".into(), x: 0.42, y: 0.5, w: 0.1, h: 0.04, score: 0.99 });
    pay.replace_words(words);
    for frame in [&pay, &hub] {
        assert!(matches!(e.tick(frame), BotAction::Wait(_)));
        assert_eq!(e.last_decision_reason.as_ref().unwrap().detail.contains("重新定位"), std::ptr::eq(frame, &hub));
    }
    hub.focused_hub_slot = Some(1);
    assert!(!e.tick(&hub).is_confirm());
    assert!((0..4).any(|_| e.tick(&hub).is_confirm()));
}

#[test]
fn v512_clearing_a_loop_on_match_progress_does_not_collect_a_new_incident() {
    let mut e = r2_engine("intlladder");
    e.cfg.dry_run = false;
    e.cfg.learning.collect_suspicious = true;
    e.session.paused = false;
    e.last_loop_diag_at = Some(Instant::now());
    e.matches_done += 1;
    e.tick(&r2_hub());
    assert!(e.last_loop_diag_at.is_none());
    assert_eq!(e.take_hard_case(), None);
}

#[test]
fn v512_new_match_separates_loop_history_but_same_count_never_renews_it() {
    use PageKind::*;
    let mut e = r2_engine("intlladder");
    let now = Instant::now();
    let o = r2_hub();
    for round in 0..3 {
        if round == 1 { e.matches_done += 1; }
        e.record_page_history(MainMenu, None);
        for _ in 0..3 {
            e.loop_watch.pressed(MainMenu, &o, &BotAction::Confirm, now);
            e.loop_watch.pressed(MatchHub, &o, &BotAction::Back, now);
        }
        let action = e.review_loop(MainMenu, &o, true, now);
        assert_eq!(action, Some(if round == 2 { BotAction::Nothing } else { BotAction::Wait(120) }));
    }
}

#[test]
fn ladder_fix_activity_art_preserves_target_and_two_frame_review() {
    for (mode, slot) in [("intlweekly", 0), ("intlladder", 1), ("intl", 2)] {
        let mut hub = promo_hub();
        hub.focused_hub_slot = Some(slot);
        assert!(dialog_review::protected(&hub));
        let mut e = r2_engine(mode);
        assert!(!e.tick(&hub).is_confirm());
        let confirm = (0..4).map(|_| e.tick(&hub)).find(BotAction::is_confirm).expect(mode);
        assert_entry_submitted(&mut e, &hub, confirm);
        assert!(dialog_review::protected(&hub));
    }
}

#[test]
fn ladder_fix_never_confirms_spend_or_unverified_art() {
    for text in ["Sign", "SIGN 1 RANDOM PLAYER!", "Buy now", "Pay 100 GP", "付款", "是否签约", "取消", "确认"] {
        let mut hub = promo_hub();
        hub.words.push(Word { text: text.into(), x: 0.45, y: 0.5, w: 0.1, h: 0.04, score: 0.95 });
        let mut e = r2_engine("intlweekly");
        assert!((0..5).all(|_| !e.tick(&hub).is_confirm()), "{text}");
    }
    for (x, y) in [(0.40, 0.55), (0.09, 0.75), (0.23, 0.55)] {
        let mut hub = promo_hub();
        let ad = hub.words.last_mut().unwrap();
        ad.x = x;
        ad.y = y;
        let mut e = r2_engine("intlweekly");
        assert!((0..5).all(|_| !e.tick(&hub).is_confirm()), "{x} {y}");
    }
    for case in ["modal", "conflict", "no pixels", "no header", "stale"] {
        let mut hub = promo_hub();
        match case {
            "modal" => hub.probes.unlabelled_popup_button = true,
            "conflict" => hub.hub_focus_needs_retry = true,
            "no pixels" => hub.probes.has_pixels = false,
            "no header" => hub.words[0].text.clear(),
            _ => hub.evidence_stale = true,
        }
        let mut e = r2_engine("intlweekly");
        assert!((0..5).all(|_| !e.tick(&hub).is_confirm()), "{case}");
    }
}

#[test]
fn r2_weekly_hub_rechecks_after_a_real_press_without_advancing() {
    let mut e = test_engine();
    e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(e.set_active("intlweekly"));
    let hub = r2_hub();
    let mut pad = RecordingPad::new();
    let confirm = (0..5).map(|_| e.tick(&hub)).find(BotAction::is_confirm).expect("first A");
    let evidence = FrameEvidence::from_observation(&hub, true, false, false);
    e.execute_on_observation(confirm, &hub, evidence, 0, &mut EntryFixture, &mut pad);
    assert!(e.last_feedback_submitted);
    e.match_entry.elapse(4);
    let actions: Vec<_> = (0..5).map(|_| e.tick(&hub)).collect();
    assert!(actions.iter().any(BotAction::is_confirm), "{actions:?}");
}

#[test]
fn borderline_hub_waits_once_for_a_fresh_observation() {
    let mut engine = test_engine();
    let hub = Observation {
        hub_focus_needs_retry: true,
        ..words_obs(&["比赛", "活动", "我的联赛"])
    };
    assert_eq!(engine.tick(&hub), BotAction::Wait(150));
    let stale = Observation { evidence_stale: true, ..hub.clone() };
    assert_eq!(engine.tick(&stale), BotAction::Wait(100));
    assert_ne!(engine.tick(&hub), BotAction::Wait(150));
    let certain = Observation { hub_focus_needs_retry: false, ..hub.clone() };
    assert_ne!(engine.tick(&certain), BotAction::Wait(150));
    assert_eq!(engine.tick(&hub), BotAction::Wait(150));
}

#[test]
fn league_fragment_reread_runs_only_after_fresh_observation_reaches_scenario() {
    let mut engine = test_engine();
    for scenario in crate::scenarios::all_scenarios() {
        engine.register(scenario);
    }
    assert!(engine.set_active("intl"));
    let unknown = words_obs(&["a", "b"]);
    let stale = Observation { evidence_stale: true, ..unknown.clone() };
    let calls = std::cell::Cell::new(0);
    let mut reread = |base: &Observation| {
        assert!(!base.evidence_stale);
        calls.set(calls.get() + 1);
        Some(words_obs(&["前往比赛", "比赛记录"]))
    };
    engine.tick_with_fragment_reread(&unknown, true, &mut reread);
    assert_eq!(calls.get(), 0);
    assert_eq!(engine.tick_with_fragment_reread(&stale, false, &mut reread), BotAction::Wait(100));
    assert_eq!(calls.get(), 0);
    assert_ne!(engine.tick_with_fragment_reread(&unknown, true, &mut reread), BotAction::Wait(600));
    assert_eq!(calls.get(), 1);
}

fn dialog_task(id: &str) -> BotEngine {
    let mut engine = test_engine();
    for task in crate::scenarios::all_scenarios() { engine.register(task); }
    assert!(engine.set_active(id));
    engine
}

#[test]
fn ordinary_popup_requires_new_focus_and_remembers_the_sibling() {
    for id in ["intl", "intlweekly", "intlladder", "intlstudbuy", "intlstudtrain"] {
        let mut engine = dialog_task(id);
        let mut obs = generic_popup_observation(false);
        obs.popup_buttons[0].center_x = 0.63;
        let mut cancel = obs.popup_buttons[0].clone();
        cancel.label = "取消".into();
        cancel.is_confirm = false;
        cancel.center_x = 0.37;
        obs.popup_buttons[0].accent = 0.0;
        obs.popup_buttons.push(cancel);
        assert_eq!(engine.tick(&obs).inner(), &BotAction::DpadRight, "{id}");
        assert!(engine.dialog_review.needs_read(), "{id}");
        obs.popup_buttons[0].luma = 245;
        obs.popup_buttons[0].accent = 0.8;
        let mut cancel = obs.popup_buttons.pop().unwrap();
        assert!(!engine.tick(&obs).is_confirm(), "{id}");
        cancel.accent = 0.0;
        obs.popup_buttons.push(cancel);
        assert!(engine.tick(&obs).is_confirm(), "{id}");
        assert!(!engine.tick(&obs).is_confirm(), "{id}");
    }
}

fn generic_popup_observation(ambiguous: bool) -> Observation {
    let mut obs = Observation {
        words: vec![Word {
            text: "OK".into(), x: 0.47, y: 0.54, w: 0.06, h: 0.035, score: 0.99,
        }],
        ..Default::default()
    };
    obs.probes.has_pixels = true;
    obs.probes.unlabelled_popup_button = ambiguous;
    obs.popup_buttons = PopupBrain::find_buttons(&obs);
    obs.popup_buttons[0].luma = 235;
    obs.popup_buttons[0].accent = 0.8;
    obs
}

#[test]
fn unread_extra_button_only_blocks_current_frame_without_stopping() {
    let mut engine = test_engine();
    let ambiguous = generic_popup_observation(true);
    for _ in 0..8 {
        assert_eq!(engine.tick(&ambiguous), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    }
    assert!(!engine.is_stopped());
    assert!(!engine.take_failure_dump_request());
    let stale = Observation { evidence_stale: true, ..generic_popup_observation(false) };
    assert!(!engine.tick(&stale).is_confirm());
    assert_eq!(engine.tick(&generic_popup_observation(false)), BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
}

#[test]
fn regular_two_button_popup_confirms_only_after_focus_moves() {
    let mut engine = test_engine();
    let mut both = generic_popup_observation(false);
    both.words.push(Word {
        text: "取消".into(), x: 0.47, y: 0.65, w: 0.06, h: 0.035, score: 0.99,
    });
    both.popup_buttons = PopupBrain::find_buttons(&both);
    for button in &mut both.popup_buttons {
        button.luma = if button.is_confirm { 70 } else { 235 };
    }
    assert_eq!(engine.tick(&both), BotAction::DpadUp.with_wait(250));
    for button in &mut both.popup_buttons {
        button.luma = if button.is_confirm { 235 } else { 70 };
    }
    assert_eq!(engine.tick(&both), BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
}

#[test]
fn fragment_reread_reclassifies_from_new_text_not_cloned_caches() {
    let base = words_obs(&["旧界面", "UNKNOWN AI"]);
    assert!(base.contains_joined("旧界面"));
    assert!(base.contains_joined("unknown ai"));
    let frame = Frame {
        w: 160,
        h: 90,
        stride: 160 * 4,
        bgra: vec![64; 160 * 90 * 4],
        dbg: String::new(),
    };
    let words = words_obs(&["前往比赛", "比赛记录", "VS AI"]).words;

    let updated = BotEngine::enrich_fragment_ocr(&base, &frame, words);

    assert!(updated.contains_joined("前往比赛"));
    assert!(updated.contains_joined("vs ai"));
    assert!(!updated.contains_joined("旧界面"));
    assert!(!updated.contains_joined("unknown ai"));
    assert!(base.contains_joined("unknown ai"));
}

#[test]
fn release_replay_dialog_never_confirms_old_focus_or_repeats_while_waiting() {
    use crate::popup_brain::PopupButton;

    #[derive(Default)]
    struct Source(Vec<Instant>);
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "replay fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
        fn discard_frames_before(&mut self, at: Instant) { self.0.push(at); }
    }

    #[derive(Default)]
    struct Pad(Vec<(PadState, Instant)>);
    impl PadSink for Pad {
        fn publish(&mut self, state: &PadState) { self.0.push((*state, Instant::now())); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }

    let mut cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    cfg.timing.human_pacing_enabled = false;
    cfg.timing.tap_hold_ms = 30;
    cfg.timing.tap_gap_ms = 40;
    let mut engine = BotEngine::new(cfg);
    let mut obs = words_obs(&["精彩回放"]);
    engine.match_brain.observe_page(PageKind::InMatch, &obs);
    obs.detects = [0.4, 0.6]
        .into_iter()
        .map(|x| Detect {
            c: 2,
            s: 0.9,
            x,
            y: 0.70,
            w: 0.05,
            h: 0.05,
        })
        .collect();
    for _ in 0..MATCH_POPUP_FAST_RECHECKS {
        assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    }
    assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));

    obs.popup_buttons = [(false, 0.4, 240), (true, 0.6, 80)]
        .into_iter()
        .map(|(is_confirm, center_x, luma)| PopupButton {
            label: if is_confirm { "确认" } else { "取消" }.to_owned(),
            is_confirm,
            center_x,
            center_y: 0.73,
            w: 0.05,
            h: 0.04,
            luma,
            accent: 0.0,
        })
        .collect();
    assert_eq!(engine.tick(&obs), BotAction::DpadRight.with_wait(250));
    // 移动没生效，不发送已排队的 A。
    assert_eq!(engine.tick(&obs), BotAction::DpadRight.with_wait(250));
    obs.popup_buttons[0].luma = 80;
    obs.popup_buttons[1].luma = 240;
    let action = engine.tick(&obs);
    assert_eq!(action, BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS));
    assert_eq!(engine.confirm_pacing, ConfirmPacing::VerifiedReplay);
    let mut source = Source::default();
    let mut pad = Pad::default();
    let evidence = FrameEvidence::from_observation(&obs, true, false, false);
    let (sent, _) = engine.execute_on_observation(action, &obs, evidence, 0, &mut source, &mut pad);
    assert_eq!(sent, BotAction::Confirm);
    assert_eq!(pad.0.len(), 2, "one press and one release");
    assert_eq!(pad.0[0].0, PadState::neutral().with_button(buttons::A));
    assert_eq!(pad.0[1].0, PadState::neutral());
    let cutoff = *source.0.iter().max().expect("old captures must be discarded");
    assert!(cutoff >= pad.0[1].1, "discard through A release, not only key down");
    let ready = engine.next_input_at.expect("minimum input gap");
    assert_eq!(ready, cutoff + Duration::from_millis(40));
    let watch = engine.confirm_watch.expect("executor must arm the replay watch");
    assert_eq!(watch.policy, ConfirmPacing::VerifiedReplay);
    assert_eq!(engine.confirm_pacing, ConfirmPacing::Ordinary);

    // Script observation timestamps rather than sleeping through the watch.
    // Keep the waiting assertion away from expiry, even on a slow CI runner.
    let t = watch.expires - Duration::from_millis(500);
    let settlement = words_obs(&["全场结束", "比赛结果", "控球率", "射门"]);
    for (page, frame, fresh) in [
        (PageKind::HasConfirm, &obs, true),
        (PageKind::Unknown, &empty_obs(), true),
        (PageKind::FullTime, &settlement, false),
    ] {
        let wait = engine.confirm_observation_wait(ConfirmPacing::VerifiedReplay, page, frame, fresh, t);
        assert_eq!(wait, Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
    }
    assert!(engine.confirm_observation_wait(ConfirmPacing::VerifiedReplay, PageKind::FullTime, &settlement, true, t).is_none());
    assert!(engine.confirm_watch.is_none());
}

#[test]
fn popup_post_press_watch_discards_old_captures_only_after_real_input() {
    #[derive(Default)]
    struct Source(Option<Instant>);
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
        fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
    }
    let mut engine = test_engine();
    let mut source = Source::default();
    let mut pad = RecordingPad::new();
    let obs = empty_obs();
    let evidence = FrameEvidence::from_observation(&obs, true, false, false);
    let confirm = engine.watch_verified_popup_confirm(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    engine.execute_on_observation(confirm, &obs, evidence, 0, &mut source, &mut pad);
    assert!(source.0.is_some());
    assert!(source.0.unwrap() >= (engine.confirm_watch.unwrap().expires - Duration::from_millis(ORDINARY_CONFIRM_WAIT_MS)));
    assert!(engine.wait_after_popup_confirm(PageKind::Unknown, &obs, true).is_some());
    engine.confirm_watch.as_mut().unwrap().expires = Instant::now();
    assert!(engine.wait_after_popup_confirm(PageKind::Unknown, &obs, true).is_none());
}

/// P1-4：场景认领的 LeaguePage 主页帧清掉「须见菜单」门；不含主页词的
/// LeaguePage 帧（钩子不认领）不清门。
#[test]
fn league_page_clears_menu_gate_only_when_scenario_claims_menu() {
    let mut engine = test_engine();
    engine.register(Box::new(ClaimMenuScenario));
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    assert_eq!(engine.matches_started(), 1, "开赛应计一次");
    engine.observe_match_session(PageKind::FullTime, &empty_obs());
    assert_eq!(engine.matches_done(), 1);
    assert!(engine.match_need_menu, "关场后应立起须见菜单门");
    // 无主页词的 LeaguePage：钩子不认领，门不清。
    engine.observe_match_session(PageKind::LeaguePage, &empty_obs());
    assert!(engine.match_need_menu, "无认领的 LeaguePage 不应清门");
    // 组别主页帧（LeaguePage + 前往比赛）：场景认领，门清掉。
    engine.observe_match_session(PageKind::LeaguePage, &words_obs(&["前往比赛"]));
    assert!(!engine.match_need_menu, "场景认领的菜单帧应清掉须见菜单门");
}

/// P1-4：场景不重写 `is_at_menu`（默认 false）时，LeaguePage 帧
/// （哪怕印着前往比赛）不清门、不关场，下一场也被门挡住；
/// MatchHub 仍是无歧义菜单页，不走钩子也能清门。
#[test]
fn league_page_without_menu_claim_keeps_menu_gate() {
    let mut engine = test_engine();
    engine.register(Box::new(PlainScenario));
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    engine.observe_match_session(PageKind::FullTime, &empty_obs());
    assert!(engine.match_need_menu);
    engine.observe_match_session(PageKind::LeaguePage, &words_obs(&["前往比赛"]));
    assert!(engine.match_need_menu, "无场景认领时 LeaguePage 不应清门");
    // 90s 重开冷却已过、门仍在：InMatch 不开新场。
    engine.match_last_end_at = Some(Instant::now() - Duration::from_secs(120));
    engine.match_need_menu_since = Some(Instant::now());
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    assert_eq!(engine.matches_started(), 1, "门未清时不应开新场");
    assert!(!engine.match_active());
    // MatchHub 不走钩子，直接清门。
    engine.observe_match_session(PageKind::MatchHub, &empty_obs());
    assert!(!engine.match_need_menu, "MatchHub 应直接清门");
}

// ---- P1-9 / P1-14：observe 的 OCR 复用上限与 YOLO 节流 ----

/// 只装 YOLO 的 Vision（OCR 引擎为 None，`recognize` 恒失败；用仓库
/// 真实 yolo26n.onnx，需 ORT dylib——与 popup_engine 测试同款前置）。
/// 每个调用方用独立临时目录，避免并行测试同时复制模型文件互相干扰。
fn yolo_only_vision() -> Vision {
    static DIR_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dylib = match std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
        Some(v) => std::path::PathBuf::from(v),
        None => {
            #[cfg(windows)]
            {
                repo.join("v2/vendor/onnxruntime.dll")
            }
            #[cfg(not(windows))]
            {
                let home = std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default();
                home.join(".cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so")
            }
        }
    };
    assert!(
        dylib.exists(),
        "找不到 ORT 动态库：请设置 ORT_DYLIB_PATH 或放到 {dylib:?}"
    );
    std::env::set_var("ORT_DYLIB_PATH", &dylib);
    let dir = std::env::temp_dir().join(format!("v2-bot-yolo-only-models-{n}"));
    let yolo_dir = dir.join("yolo");
    std::fs::create_dir_all(&yolo_dir).expect("建临时模型目录");
    let model = repo.join("src/EfootballBot/models/yolo/yolo26n.onnx");
    assert!(model.exists(), "仓库 YOLO 模型缺失：{model:?}");
    std::fs::copy(&model, yolo_dir.join("yolo26n.onnx")).expect("复制 YOLO 模型");
    std::fs::copy(model.with_file_name("classes.txt"), yolo_dir.join("classes.txt"))
        .expect("复制 YOLO 类别表");
    Vision::from_models_dir(
        &dir,
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .expect("YOLO-only Vision 应装配成功")
}

/// 64×64 中灰帧：`mostly_black=false`，探针/焦点格计算便宜。
fn gray_frame() -> Frame {
    Frame {
        w: 64,
        h: 64,
        stride: 64 * 4,
        bgra: vec![128u8; 64 * 64 * 4],
        dbg: String::new(),
    }
}

/// 一份“上次词块”（模拟首次 OCR 成功后的状态）。
fn seeded_words() -> Vec<Word> {
    vec![Word {
        text: "前往比赛".to_string(),
        x: 0.4,
        y: 0.8,
        w: 0.2,
        h: 0.05,
        score: 0.9,
    }]
}

#[test]
fn collection_guard_stops_on_payment_and_never_changes_regular_run() {
    let mut engine = test_engine();
    let obs = words_obs(&["付款确认"]);
    assert!(!engine.collection_blocked(&FramePage::new(&obs)));
    engine.enable_collection_guard(false);
    assert!(engine.collection_blocked(&FramePage::new(&obs)));
    assert!(!engine.collection_blocked(&FramePage::new(&words_obs(&["我的联赛"]))));
}

#[test]
fn foreground_rating_confirm_reaches_pad_over_unfocused_match_hub() {
    struct Fixture;
    impl Capturer for Fixture {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
    }
    #[derive(Default)]
    struct Pad(Vec<PadState>);
    impl PadSink for Pad {
        fn publish(&mut self, state: &PadState) { self.0.push(*state); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let mut engine = test_engine();
    engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
    let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.15, h: 0.03, score: 0.99 };
    let obs = Observation {
        words: vec![word("我的联赛", 0.10, 0.18), word("实力评分保持不变", 0.42, 0.43)],
        popup_buttons: vec![crate::popup_brain::PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.69,
            w: 0.05, h: 0.03, luma: 242, accent: 0.9,
        }],
        ..Observation::default()
    };
    let mut pad = Pad::default();
    let evidence = FrameEvidence::from_observation(&obs, true, false, false);
    assert!(!evidence.visual_focus);
    let action = engine.tick(&obs);
    assert_eq!(engine.last_page, PageKind::MatchHub);
    assert_eq!(action, BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    let (sent, _) = engine.execute_on_observation(action, &obs, evidence, 0, &mut Fixture, &mut pad);
    assert!(sent.is_confirm());
    assert_eq!(pad.0.iter().filter(|state| **state != PadState::neutral()).count(), 1);
    assert!(engine.page_transition.observation.is_none());
    assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let destination = words_obs(&["前往比赛", "比赛记录", "赛程表"]);
    let last_read = Instant::now();
    engine.last_ocr_attempt_at = Some(last_read);
    assert!(!engine.foreground_notice_ocr_due(false, last_read));
    let due = last_read + Duration::from_millis(VERIFIED_POPUP_RECHECK_MS);
    assert!(engine.foreground_notice_ocr_due(false, due));
    assert!(!engine.foreground_notice_ocr_due(true, due));
    engine.tick(&destination);
    assert!(!engine.foreground_notice_ocr_due(false, due), "one fresh new page releases the previous notice");
}

#[test]
fn observation_dispatch_rejects_stale_and_cancelled_navigation() {
    #[derive(Default)]
    struct CaptureBarrier(Option<Instant>);
    impl Capturer for CaptureBarrier {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "fixture" }
        fn recycle(&mut self, _: Vec<u8>) {}
        fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
    }
    let mut engine = test_engine();
    engine.last_page = PageKind::MatchHub;
    let stop = Arc::new(AtomicBool::new(false));
    engine.set_stop_flag(Arc::clone(&stop));
    let mut source = CaptureBarrier::default();
    let mut pad = RecordingPad::new();
    let stale = Observation { evidence_stale: true, ..Observation::default() };
    let stale_evidence = FrameEvidence::from_observation(&stale, false, false, true);
    let (action, _) = engine.execute_on_observation(BotAction::Confirm, &stale, stale_evidence, 0, &mut source, &mut pad);
    assert_eq!(action, BotAction::Nothing);
    assert!(source.0.is_none() && engine.page_transition.observation.is_none());

    stop.store(true, Ordering::Release);
    let fresh = Observation { focused_hub_slot: Some(0), ..Observation::default() };
    let evidence = FrameEvidence::from_observation(&fresh, true, false, true);
    let (action, _) = engine.execute_on_observation(BotAction::Confirm, &fresh, evidence, 0, &mut source, &mut pad);
    assert_eq!(action, BotAction::Nothing);
    assert!(source.0.is_none() && engine.page_transition.observation.is_none());

    stop.store(false, Ordering::Release);
    let started = Instant::now();
    let (action, _) = engine.execute_on_observation(BotAction::Confirm, &fresh, evidence, 0, &mut source, &mut pad);
    assert_eq!(action, BotAction::Confirm);
    assert!(source.0.is_some_and(|at| at >= started));
    assert!(engine.page_transition.capture_not_before.is_some_and(|ready| ready >= started + PAGE_CAPTURE_SETTLE));
    assert_eq!(engine.page_transition.observation.unwrap().expected, "模块入口");
}

#[test]
fn capture_storage_returns_on_inference_failure_and_after_capture_stop() {
    struct Fixture {
        frame: Option<Frame>,
        released: Vec<Vec<u8>>,
        stop_on_capture: Option<Arc<AtomicBool>>,
    }
    impl Capturer for Fixture {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
            if let Some(stop) = &self.stop_on_capture {
                stop.store(true, Ordering::Release);
            }
            Ok(self.frame.take())
        }
        fn backend_name(&self) -> &'static str { "fixture" }
        fn recycle(&mut self, buf: Vec<u8>) { self.released.push(buf); }
    }
    struct NoInput;
    impl PadSink for NoInput {
        fn publish(&mut self, state: &PadState) { assert_eq!(*state, PadState::neutral()); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let mut vision = yolo_only_vision();
    for stop_on_capture in [false, true] {
        let mut engine = test_engine();
        let stop = Arc::new(AtomicBool::new(false));
        engine.set_stop_flag(stop.clone());
        let frame = gray_frame();
        let pixels = frame.bgra.clone();
        let mut capture = Fixture {
            frame: Some(frame),
            released: Vec::new(),
            stop_on_capture: stop_on_capture.then_some(stop),
        };
        let res = engine.run_step_inner(&mut capture, &mut vision, &mut NoInput, None::<fn(TrainingFrame)>);
        if stop_on_capture {
            assert!(matches!(res, Ok(BotAction::Nothing)));
        } else {
            assert!(matches!(res, Err(EngineError::Inference(_))));
        }
        let samples = engine.take_inference_samples();
        assert_eq!(samples[1].map(|s| s.failed), (!stop_on_capture).then_some(true));
        assert_eq!(engine.take_inference_samples(), [None, None]);
        assert_eq!(capture.released, vec![pixels]);
    }
}

#[test]
fn training_frame_never_pairs_cached_or_black_evidence() {
    for (fresh_ocr, fresh_yolo, stale, black, accepted) in [
        (true, true, false, false, true),
        (false, true, false, false, false),
        (true, false, false, false, false),
        (true, true, true, false, false),
        (true, true, false, true, false),
    ] {
        let mut frame = gray_frame();
        frame.bgra[0] = 77;
        let mut observation = words_obs(&["当前帧"]);
        observation.evidence_stale = stale;
        observation.mostly_black = black;
        let mut owned = Some(frame);
        let sample = TrainingFrame::from_fresh(
            &mut owned, observation, |_| PageKind::MatchHub, fresh_ocr, fresh_yolo,
        );
        assert_eq!(sample.is_some(), accepted);
        assert_eq!(owned.is_none(), accepted);
        if let Some(sample) = sample {
            let (frame, observation, page) = sample.into_parts();
            assert_eq!(frame.bgra[0], 77);
            assert_eq!(observation.words[0].text, "当前帧");
            assert_eq!(page, PageKind::MatchHub);
        }
    }
}

/// P1-9：OCR 连续失败时，陈旧词块只复用 3 次，第 4 次起 `observe`
/// 返回错误（让 run_step 的连续错误计数/退避/failure-dump 接管）；
/// 耗尽后继续失败仍返回错误，不再悄悄复用。
#[test]
fn ocr_failures_reuse_stale_words_only_up_to_cap_then_error() {
    let mut engine = test_engine();
    let mut vision = yolo_only_vision();
    let frame = gray_frame();
    engine.last_words = seeded_words();
    for i in 1..=3 {
        let obs = engine
            .observe(&frame, &mut vision)
            .expect("3 次内应复用旧词块");
        assert_eq!(obs.words.len(), 1);
        assert_eq!(obs.words[0].text, "前往比赛");
        assert_eq!(engine.ocr_stale_failures, i, "第 {i} 次失败应计 1 次");
    }
    let err = engine
        .observe(&frame, &mut vision)
        .expect_err("第 4 次连续失败应返回错误");
    assert!(
        matches!(err, EngineError::Inference(_)),
        "应为 Inference 错误：{err}"
    );
    assert!(
        engine.observe(&frame, &mut vision).is_err(),
        "耗尽后仍应报错"
    );
}

/// P1-9：单次偶发 OCR 失败仍复用上次词块一次，不丢整帧。
#[test]
fn single_ocr_failure_still_reuses_last_words_once() {
    let mut engine = test_engine();
    let mut vision = yolo_only_vision();
    let frame = gray_frame();
    engine.last_words = seeded_words();
    let obs = engine
        .observe(&frame, &mut vision)
        .expect("单次 OCR 失败应复用上次词块");
    assert_eq!(obs.words.len(), 1);
    assert_eq!(obs.words[0].text, "前往比赛");
    assert_eq!(engine.ocr_stale_failures, 1);
}

#[test]
fn required_ocr_does_not_accept_cached_words_after_a_failed_fresh_read() {
    let mut engine = test_engine();
    engine.cfg.yolo.enabled = false;
    engine.cfg.timing.ocr_interval_ms = 60_000;
    let mut vision = yolo_only_vision();
    let frame = gray_frame();
    engine.last_words = seeded_words();
    engine.last_ocr_at = Some(Instant::now());
    engine.last_ocr_frame = Some(BotEngine::evidence_frame_key(&frame));
    assert!(!engine.observe(&frame, &mut vision).unwrap().evidence_stale);
    assert!(engine.observe_with_request(&frame, &mut vision, true).is_err());
    assert!(engine.last_ocr_at.is_none() && engine.last_ocr_frame.is_none());
    assert!(engine.last_detect_frame.is_none());
    let after = engine.observe_with_request(&frame, &mut vision, false).unwrap();
    assert!(after.observation.evidence_stale && !after.fresh_ocr,
        "an identical capture must not reuse pre-failure evidence");
}

#[test]
fn static_ocr_reuses_only_identical_menu_pixels_and_keeps_focus_current() {
    let mut engine = test_engine();
    engine.cfg.timing.ocr_interval_ms = 0;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    ).unwrap();
    let mut frame = match_wake_fixture("matchhub_user_1.png");
    let first = engine.observe_with_request(&frame, &mut vision, false).unwrap();
    assert!(first.fresh_ocr && first.fresh_yolo);
    assert_eq!(first.observation.focused_hub_slot, Some(0));
    assert!(engine.static_ocr_pixels.is_some(), "{:?}",
        engine.match_brain.classify_with_probes(&first.observation, &first.observation.probes));
    let ocr_at = engine.last_ocr_at;
    let attempted_at = engine.last_ocr_attempt_at;
    let repeated = engine.observe_with_request(&frame, &mut vision, false).unwrap();
    assert!(!repeated.fresh_ocr && !repeated.fresh_yolo);
    assert!(!repeated.observation.evidence_stale);
    assert_eq!(engine.last_ocr_at, ocr_at);
    assert_eq!(engine.last_ocr_attempt_at, attempted_at);
    assert!(engine.costs.ocr.is_none());
    assert_eq!(first.observation.joined_text(), repeated.observation.joined_text());
    assert_eq!(first.observation.probes, repeated.observation.probes);
    assert_eq!(repeated.observation.focused_hub_slot, Some(0));

    engine.progress.observe(PageKind::MatchHub, &first.observation, Instant::now() - Duration::from_secs(4));
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    assert!(!engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);

    // With a long configured interval, a change following two exact
    // repeats must still wake inference after the short UI cooldown.
    assert!(!engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    engine.cfg.timing.ocr_interval_ms = 30_000;
    engine.last_ocr_attempt_at = Some(Instant::now() - Duration::from_millis(140));
    for _ in 0..2 {
        engine.static_ocr_pixels.as_mut().unwrap().set_cost(Duration::from_millis(100));
    }
    assert!(engine.static_ocr_pixels.as_ref().unwrap().under_pressure());
    // Repaint only the highlight band of the same real fixture: keep
    // the underlying tiles and all other pixels, but move the high spot.
    for y in (frame.h as usize * 14 / 100)..(frame.h as usize * 19 / 100) {
        for x in (frame.w as usize / 25)..(frame.w as usize * 24 / 25) {
            let offset = y * frame.stride as usize + x * 4;
            let value = if (40..60).contains(&(x * 100 / frame.w as usize)) { 225 } else { 25 };
            frame.bgra[offset..offset + 3].fill(value);
        }
    }
    let changed = engine.observe_with_request(&frame, &mut vision, false).unwrap();
    assert!(changed.fresh_ocr && changed.fresh_yolo);
    assert!(!changed.observation.evidence_stale);
    assert_eq!(changed.observation.focused_hub_slot, Some(1));
}

#[test]
fn changed_menu_after_input_respects_recent_cost_and_pixel_equality() {
    let mut engine = test_engine();
    engine.cfg.timing.ocr_interval_ms = 30_000;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu, v2_vision::VisionOptions::default(),
    ).unwrap();
    let mut frame = match_wake_fixture("matchhub_user_1.png");
    assert!(engine.observe_with_request(&frame, &mut vision, true).unwrap().fresh_ocr);
    engine.pending_ui_refresh = true;
    engine.static_ocr_pixels.as_mut().unwrap().set_cost(Duration::from_millis(25));
    engine.last_ocr_attempt_at = Some(Instant::now() - Duration::from_millis(160));
    assert!(!engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    assert!(engine.pending_ui_refresh);
    frame.bgra[0] ^= 1;
    let changed = engine.observe_with_request(&frame, &mut vision, false).unwrap();
    assert!(changed.fresh_ocr && !changed.observation.evidence_stale);
    assert!(!engine.pending_ui_refresh);
}

#[test]
fn static_ocr_bypass_keeps_requested_refreshes_and_failure_retries() {
    let mut engine = test_engine();
    engine.cfg.timing.ocr_interval_ms = 0;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    ).unwrap();
    let frame = match_wake_fixture("matchhub_user_1.png");
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    assert!(engine.static_ocr_pixels.is_some());
    engine.pending_ui_refresh = true;
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    engine.pending_ui_refresh = false;
    assert!(engine.observe_with_request(&frame, &mut vision, true).unwrap().fresh_ocr);
    // Saturate the simulated error path without touching the OCR model.
    engine.ocr_stale_failures = 1;
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    assert_eq!(engine.ocr_stale_failures, 0);
    engine.session.step_once = true;
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
    engine.session.step_once = false;

    let modal = match_wake_fixture("keymatch_ok_focused.png");
    assert!(engine.observe_with_request(&modal, &mut vision, false).unwrap().fresh_ocr);
    assert!(engine.static_ocr_pixels.is_none());
    let modal_repeat = engine.observe_with_request(&modal, &mut vision, false).unwrap();
    assert!(modal_repeat.fresh_ocr, "modal must not use full-frame dedup");
    engine.reset_session();
    assert!(engine.static_ocr_pixels.is_none());
}

#[test]
fn new_frame_refreshes_yolo_without_waiting_for_ocr() {
    let mut engine = test_engine();
    // 即使慢速 CI 跑模型也确定仍在 OCR 间隔内。
    engine.cfg.timing.ocr_interval_ms = 60_000;
    let mut vision = yolo_only_vision();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData/match_start_page.png");
    let (bgra, w, h) = v2_vision::load_image_bgra(&fixture).expect("读取仓库开赛截图");
    let mut frame = Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
    let original_key = BotEngine::evidence_frame_key(&frame);
    let ocr_at = Instant::now();
    engine.last_words = seeded_words();
    engine.last_ocr_at = Some(ocr_at);
    engine.last_ocr_frame = Some(original_key);

    let first = engine.observe(&frame, &mut vision).expect("首拍检测");
    assert!(!first.evidence_stale);
    assert!(first.detects.iter().any(|d| d.c == 2 && d.s >= 0.45));
    assert_eq!(engine.last_ocr_at, Some(ocr_at));

    let mut config = engine.config().clone();
    engine.apply_hot_config(&config);
    assert_eq!(engine.last_detect_frame, Some(original_key));
    config.yolo.score_threshold = 1.0;
    engine.apply_hot_config(&config);
    assert!(engine.last_detect_frame.is_none() && engine.last_detects.is_empty());
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_yolo);
    config.yolo.nms_iou = 0.2;
    engine.apply_hot_config(&config);
    assert!(engine.last_detect_frame.is_none());
    config.yolo.score_threshold = 0.25;
    engine.apply_hot_config(&config);
    assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_yolo);

    // 相同像素不重跑；消掉缓存后，结果保留为空直到确实换帧。
    engine.last_detects.clear();
    assert!(engine.observe(&frame, &mut vision).unwrap().detects.is_empty());
    frame.bgra[37] ^= 1;
    let changed_key = BotEngine::evidence_frame_key(&frame);
    assert_ne!(changed_key, original_key);
    let changed = engine.observe(&frame, &mut vision).expect("新鲜 YOLO 应独立刷新");
    assert!(changed.detects.iter().any(|d| d.c == 2 && d.s >= 0.45));
    assert_eq!(engine.last_detect_frame, Some(changed_key));
    assert_eq!(engine.last_ocr_at, Some(ocr_at));
    assert_eq!(engine.last_ocr_frame, Some(original_key));
    assert_eq!(engine.ocr_stale_failures, 0);
    assert!(changed.evidence_stale, "旧 OCR 不得配合新 YOLO 执行");
    assert_eq!(engine.tick(&changed), BotAction::Wait(100));
}

#[test]
fn early_refresh_requires_a_navigation_change_and_is_rate_limited() {
    let now = Instant::now();
    let prior = Some(now.checked_sub(Duration::from_millis(300)).unwrap());
    assert!(!BotEngine::early_ui_refresh_due(false, true, 900, prior));
    assert!(!BotEngine::early_ui_refresh_due(true, false, 900, prior));
    assert!(!BotEngine::early_ui_refresh_due(true, true, 900, Some(now)));
    assert!(BotEngine::early_ui_refresh_due(true, true, 900, prior));
}

#[test]
fn changed_pixels_invalidate_cached_evidence_before_any_decision() {
    let mut engine = test_engine();
    let mut frame = gray_frame();
    let original_key = BotEngine::evidence_frame_key(&frame);
    engine.last_ocr_frame = Some(original_key);
    engine.last_detect_frame = Some(original_key);
    assert!(!engine.evidence_is_stale(original_key, true));

    frame.bgra[37] ^= 1;
    let changed_key = BotEngine::evidence_frame_key(&frame);
    assert!(engine.evidence_is_stale(changed_key, true));
    engine.last_ocr_frame = Some(changed_key);
    assert!(engine.evidence_is_stale(changed_key, true));
    assert!(!engine.evidence_is_stale(changed_key, false));

    let changed = Observation {
        words: seeded_words(),
        evidence_stale: engine.evidence_is_stale(changed_key, true),
        ..Default::default()
    };
    assert!(changed.contains_joined("前往比赛"));
    assert_eq!(engine.tick(&changed), BotAction::Wait(100));
    assert_eq!(engine.last_page, PageKind::Unknown);

    engine.last_detect_frame = Some(changed_key);
    assert!(!engine.evidence_is_stale(changed_key, true));
}

// ---- P2-8：超时收尾分原因 ----

/// P2-8：超时收尾分原因——开赛后整个窗口再无比赛画面 = 卡住/未开赛；
/// 曾持续见比赛画面后丢失 = 检测丢失；两种都不计场次。
#[test]
fn match_timeout_cause_distinguishes_stuck_from_detection_lost() {
    // 卡住/未开赛：开赛帧之后 600s 再无比赛画面（特征跨度 0s）。
    let mut engine = test_engine();
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    engine.force_match_started_secs_ago(600);
    engine.observe_match_session(PageKind::Unknown, &empty_obs());
    assert_eq!(
        engine.last_match_timeout_cause(),
        Some(MatchTimeoutCause::Stuck)
    );
    assert_eq!(engine.matches_done(), 0, "超时收尾不计场次");
    // 检测丢失：曾持续见比赛画面 300s，之后 400s 全无。
    let mut engine = test_engine();
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    let now = Instant::now();
    engine.match_started_at = Some(now - Duration::from_secs(700));
    engine.match_last_in_match_at = Some(now - Duration::from_secs(400));
    engine.observe_match_session(PageKind::Unknown, &empty_obs());
    assert_eq!(
        engine.last_match_timeout_cause(),
        Some(MatchTimeoutCause::DetectionLost)
    );
    assert_eq!(engine.matches_done(), 0, "超时收尾不计场次");
}

/// P2-8：超时收尾日志行格式（原因 + 特征跨度 + 不计场次）。
#[test]
fn match_timeout_lines_format() {
    let lost = BotEngine::match_timeout_line(
        MatchTimeoutCause::DetectionLost,
        "M20261206-120000-001",
        642,
    );
    assert_eq!(
        lost,
        "[MatchSession] 超时收尾（5分钟无比赛特征）：M20261206-120000-001 原因=检测丢失，曾持续见比赛画面约 642s 后丢失；不计场次"
    );
    let stuck =
        BotEngine::match_timeout_line(MatchTimeoutCause::Stuck, "M20261206-120000-001", 0);
    assert_eq!(
        stuck,
        "[MatchSession] 超时收尾（5分钟无比赛特征）：M20261206-120000-001 原因=疑似未开赛/卡住，见比赛画面仅约 0s；不计场次"
    );
}

// ---- P2-9：开赛计数与日志 ----

/// P2-9：开赛计数恰好每场 +1——同一场内反复 InMatch 不重复计，
/// 关场再开一场才 +1。
#[test]
fn matches_started_counts_exactly_one_per_match_start() {
    let mut engine = test_engine();
    assert_eq!(engine.matches_started(), 0);
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    assert_eq!(engine.matches_started(), 1);
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    assert_eq!(engine.matches_started(), 1, "同一场内不应重复计");
    engine.observe_match_session(PageKind::FullTime, &empty_obs());
    engine.reset_match_session();
    engine.observe_match_session(PageKind::InMatch, &empty_obs());
    assert_eq!(engine.matches_started(), 2);
}

/// P2-9：开赛日志行格式（对局 id + 累计场次 + 场景）。
#[test]
fn match_started_line_format() {
    let line = BotEngine::match_started_line("M20261206-120000-001", 3, "myleague");
    assert_eq!(
        line,
        "[MatchSession] 比赛开始：M20261206-120000-001（本进程第 3 场，场景 myleague）"
    );
}

fn match_wake_fixture(name: &str) -> Frame {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData")
        .join(name);
    let (bgra, w, h) = v2_vision::load_image_bgra(&path)
        .unwrap_or_else(|err| panic!("{name}: {err}"));
    Frame { w, h, stride: w * 4, bgra, dbg: name.to_owned() }
}

fn steady_match_engine(pitch: &Frame) -> BotEngine {
    let mut engine = test_engine();
    // Prove the wake is independent of normal OCR timing.
    engine.cfg.timing.ocr_interval_ms = 60_000;
    engine.last_idle_tap_at = Some(Instant::now());
    engine.idle_tap_next_interval_ms = 60_000;
    engine.last_page = PageKind::InMatch;
    engine.match_brain.observe_page(PageKind::InMatch, &Observation::default());
    engine.steady_in_match_streak = STEADY_IN_MATCH_MIN_STREAK;
    engine.last_words = words_obs(&["35:10"]).words;
    engine.last_ocr_at = Some(Instant::now());
    engine.last_ocr_attempt_at = engine.last_ocr_at;
    engine.last_ocr_frame = Some(BotEngine::evidence_frame_key(pitch));
    engine
}

#[test]
fn match_wake_samples_distinguish_live_pitch_replays_and_centered_panels() {
    let pitch = match_wake_fixture("inmatch_user_1.png");
    let live = probe_match_wake(&pitch);
    assert!(live.ordinary_pitch && !live.popup_hint());
    for name in ["inmatch_popup_tr.png", "postmatch_popup_2.png", "cnmatch/cn_skip_popup.png"] {
        let probe = probe_match_wake(&match_wake_fixture(name));
        assert!(!probe.ordinary_pitch && probe.popup_hint(), "{name}: {probe:?}");
    }
    // This sample is the crowd/goal celebration, not the replay control.
    let celebration = probe_match_wake(&match_wake_fixture("postmatch_popup_1.png"));
    assert!(!celebration.ordinary_pitch);

    // Small light or dark centered dialogs still leave abundant green
    // pixels around them: neither full-screen brightness nor black-base
    // detection can be relied upon as the sole wake trigger.
    for panel in [[208, 208, 208, 255], [34, 39, 50, 255]] {
        let mut frame = Frame {
            w: 400,
            h: 300,
            stride: 1600,
            bgra: [34, 125, 38, 255].repeat(400 * 300),
            dbg: String::new(),
        };
        for y in 96..171 {
            for x in 125..275 {
                let offset = (y * 400 + x) * 4;
                frame.bgra[offset..offset + 4].copy_from_slice(&panel);
            }
        }
        let full = compute_screen_probes(&frame, &[]);
        assert!(full.pitch_like && !full.mostly_light_page && !full.dialog_panel_on_black);
        let quick = probe_match_wake(&frame);
        assert!(!quick.ordinary_pitch && quick.popup_hint(), "{panel:?}: {quick:?}");
    }
}

#[test]
fn running_match_wakes_real_replay_before_interval_and_rechecks_current_frame() {
    let live = match_wake_fixture("inmatch_user_1.png");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .expect("load Tiny and YOLO");
    let mut engine = steady_match_engine(&live);
    let skipped = engine.observe(&live, &mut vision).expect("steady pitch");
    assert!(engine.steady_observation_skipped && skipped.evidence_stale);
    assert!(skipped.words.is_empty() && skipped.detects.is_empty());
    assert_eq!(
        engine.tick(&skipped),
        BotAction::Wait(decision::STEADY_IN_MATCH_SKIP_WAIT_MS)
    );
    assert!(engine.costs.ocr.is_none() && engine.costs.yolo.is_none());

    // When OCR is throttled on an ordinary pitch frame in InMatch, YOLO is also skipped
    // rather than burning CPU when evidence_stale is guaranteed true.
    let mut throttled_engine = test_engine();
    throttled_engine.match_brain.observe_page(PageKind::InMatch, &Observation::default());
    throttled_engine.last_page = PageKind::InMatch;
    throttled_engine.last_ocr_at = Some(Instant::now());
    throttled_engine.last_ocr_attempt_at = Some(Instant::now());
    throttled_engine.last_ocr_frame = Some(123);
    let old = match_wake_fixture("match_start_page.png");
    throttled_engine.last_detects = vision.detect(&old.as_bgra(), 0.25, 0.45).unwrap();
    assert!(!throttled_engine.last_detects.is_empty());
    throttled_engine.last_detect_frame = Some(BotEngine::evidence_frame_key(&old));
    let changed_obs = throttled_engine.observe(&live, &mut vision).expect("throttled pitch frame");
    assert!(changed_obs.detects.is_empty(), "never return the old menu's confirm button");
    let black = throttled_engine.observe_with_quality(&old, &mut vision, false, Some(true)).unwrap();
    assert!(!black.fresh_yolo && black.observation.detects.is_empty());
    assert!(black.observation.mostly_black && black.observation.evidence_stale);
    assert!(changed_obs.evidence_stale);
    for _ in 0..8 {
        let transition = throttled_engine.observe_with_quality(&old, &mut vision, false, Some(true)).unwrap();
        assert!(!transition.fresh_ocr && !transition.fresh_yolo);
        assert!(transition.observation.words.is_empty() && transition.observation.detects.is_empty());
        assert!(!throttled_engine.tick(&transition.observation).is_confirm());
    }
    assert!(throttled_engine.costs.ocr.is_none());
    assert!(throttled_engine.costs.yolo.is_none(), "ordinary pitch YOLO must skip when OCR is throttled");

    let restored = throttled_engine.observe_with_quality(&old, &mut vision, false, Some(false)).unwrap();
    assert!(restored.fresh_ocr && restored.fresh_yolo && !restored.observation.evidence_stale);

    for (i, name) in ["inmatch_popup_tr.png", "postmatch_popup_2.png"].into_iter().enumerate() {
        let frame = match_wake_fixture(name);
        if i > 0 {
            // The next replay during settlement bypasses the regular
            // interval too, without requiring a fresh steady streak.
            engine.match_brain.observe_page(PageKind::FullTime, &Observation::default());
            engine.last_page = PageKind::FullTime;
            engine.last_ocr_attempt_at = Some(Instant::now() - Duration::from_millis(200));
        }
        let obs = engine.observe(&frame, &mut vision).expect("fresh replay inference");
        assert!(crate::match_brain::is_replay_cutscene(&obs), "{name}: {:?}", obs.words);
        assert!(!obs.evidence_stale);
        assert!(engine.costs.ocr.is_some() && engine.costs.yolo.is_some());
        let key = Some(BotEngine::evidence_frame_key(&frame));
        assert_eq!(engine.last_ocr_frame, key);
        assert_eq!(engine.last_detect_frame, key);
    }
}

#[test]
fn positive_transition_wakes_before_repeat_floor_without_touching_login_or_steady_pitch() {
    let pitch = match_wake_fixture("inmatch_user_1.png");
    let replay = match_wake_fixture("inmatch_popup_tr.png");
    let dialog = match_wake_fixture("cnmatch/cn_skip_popup.png");
    let final_score = match_wake_fixture("fulltime_user_1.png");
    assert_eq!(probe_match_wake(&replay).cue, Some(MatchWakeCue::Replay));
    assert_eq!(probe_match_wake(&dialog).cue, Some(MatchWakeCue::Dialog));
    assert_eq!(probe_match_wake(&final_score).cue, Some(MatchWakeCue::Settlement));
    let mut vision = yolo_only_vision(); // Intentionally fail OCR: wake never grants input.
    let mut engine = steady_match_engine(&pitch);
    engine.cfg.yolo.enabled = false;
    engine.steady_in_match_streak = 0;
    engine.last_page = PageKind::MatchPause;
    engine.last_ocr_attempt_at = Some(Instant::now());
    let missed_before = engine.observe(&dialog, &mut vision).unwrap();
    assert!(engine.costs.ocr.is_some(), "fresh pause overlay must beat the retry floor");
    assert!(missed_before.evidence_stale);
    assert_eq!(engine.tick(&missed_before), BotAction::Wait(100));

    let mut engine = steady_match_engine(&pitch);
    engine.cfg.yolo.enabled = false;
    engine.steady_in_match_streak = 0;
    engine.last_ocr_attempt_at = Some(Instant::now());
    let obs = engine.observe(&final_score, &mut vision).unwrap();
    assert!(engine.costs.ocr.is_some(), "new settlement tile wakes without steady streak");
    assert!(obs.evidence_stale);
    assert_eq!(engine.tick(&obs), BotAction::Wait(100));

    let mut engine = steady_match_engine(&pitch);
    engine.cfg.yolo.enabled = false;
    engine.steady_in_match_streak = 0;
    engine.last_page = PageKind::NotLoggedIn;
    engine.last_ocr_attempt_at = Some(Instant::now());
    let obs = engine.observe(&dialog, &mut vision).unwrap();
    assert!(obs.evidence_stale);
    assert!(engine.costs.ocr.is_none(), "no match wake on login");
}

#[test]
fn match_wake_replay_title_rereads_real_crop_and_rejects_unsafe_contexts() {
    use crate::match_transition_ocr::recover_replay_title;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .expect("load Tiny and YOLO");
    let frame = match_wake_fixture("inmatch_popup_tr.png");
    let mut obs = words_obs(&["球员甲"]);
    let title = recover_replay_title(&frame, &obs, PageKind::Unknown, |crop| {
        assert!(crop.w < frame.w / 5 && crop.h <= frame.h / 16);
        vision.recognize(crop).ok()
    })
    .expect("real replay title from its bounded crop");
    assert!((0.070..0.253).contains(&title.x));
    assert!((0.075..0.125).contains(&title.y));
    let mut augmented = obs.clone();
    augmented.replace_words(obs.words.iter().cloned().chain([title.clone()]).collect());
    assert!(crate::match_brain::is_replay_cutscene(&augmented));
    let engine = test_engine();
    assert_eq!(engine.match_brain.classify(&obs), PageKind::Unknown);
    assert_eq!(engine.match_brain.classify(&augmented), PageKind::HasConfirm);
    assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
        Some(vec![title.clone(), title.clone()])
    })
    .is_none());
    obs.replace_words(words_obs(&["取消"]).words);
    assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
        panic!("must not crop with competing controls")
    })
    .is_none());
    obs.replace_words(Vec::new());
    assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
        panic!("must not crop a frame without any readable full-frame OCR")
    })
    .is_none());
    obs.replace_words(words_obs(&["球员甲"]).words);
    obs.evidence_stale = true;
    assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
        panic!("must not crop if full-frame OCR is stale")
    })
    .is_none());
}

#[test]
fn match_wake_edges_deduplicate_and_bound_flicker() {
    let mut engine = test_engine();
    let now = Instant::now();
    assert!(engine.match_wake_edge_due(Some(MatchWakeCue::Replay), true, now));
    assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Replay), false, now));
    assert!(!engine.match_wake_edge_due(None, true, now));
    engine.last_match_wake_cue = Some(MatchWakeCue::Replay);
    engine.last_match_wake_edge = Some(now);
    assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Dialog), true, now));
    assert!(engine.match_wake_edge_due(Some(MatchWakeCue::Dialog), true, now + MATCH_WAKE_EDGE_FLOOR));
    assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Replay), true, now + MATCH_WAKE_EDGE_FLOOR));
}

#[test]
fn match_wake_waits_if_replay_recognition_fails_or_a_tap_would_use_old_pixels() {
    let live = match_wake_fixture("inmatch_user_1.png");
    let mut vision = yolo_only_vision(); // Deliberately cannot run OCR.
    let mut engine = steady_match_engine(&live);
    engine.cfg.yolo.enabled = false;
    let replay = match_wake_fixture("inmatch_popup_tr.png");
    let obs = engine.observe(&replay, &mut vision).expect("cached words for diagnosis only");
    assert!(engine.costs.ocr.is_some() && obs.evidence_stale && !obs.mostly_black);
    assert_eq!(engine.tick(&obs), BotAction::Wait(100));
    assert_eq!(engine.last_page, PageKind::InMatch, "stale text must not advance policy");

    let mut engine = steady_match_engine(&live);
    engine.cfg.yolo.enabled = false;
    engine.last_idle_tap_at = None; // Tap is due now.
    engine.last_ocr_frame = None;   // Evidence is not from this screenshot.
    let obs = engine.observe(&live, &mut vision).expect("no usable fresh OCR");
    assert!(engine.costs.ocr.is_some() && obs.evidence_stale);
    assert_eq!(engine.tick(&obs), BotAction::Wait(100), "no A on stale pitch");
}

#[test]
fn startup_pitch_without_hud_does_not_block_weekly_queue() {
    let mut e = test_engine();
    let mut pitch = Observation::default();
    pitch.probes.has_pixels = true;
    pitch.probes.pitch_like = true;
    for _ in 0..2 {
        let _ = e.tick(&pitch);
        assert!(!e.match_active());
        assert_eq!(e.matches_started(), 0);
    }
}

#[test]
fn steady_in_match_streak_activates_and_resets_on_non_pitch() {
    let mut engine = test_engine();
    let mut pitch_obs = Observation {
        words: vec![Word {
            text: "35:10".to_string(),
            x: 0.05,
            y: 0.05,
            w: 0.05,
            h: 0.03,
            score: 0.9,
        }],
        ..Default::default()
    };
    pitch_obs.probes.has_pixels = true;
    pitch_obs.probes.pitch_like = true;
    for _ in 0..STEADY_IN_MATCH_MIN_STREAK {
        let _ = engine.tick(&pitch_obs);
    }
    assert_eq!(engine.steady_in_match_streak, STEADY_IN_MATCH_MIN_STREAK);

    let mut popup_obs = Observation {
        words: vec![Word {
            text: "确定".to_string(),
            x: 0.45,
            y: 0.6,
            w: 0.1,
            h: 0.04,
            score: 0.9,
        }],
        ..Default::default()
    };
    popup_obs.probes.has_pixels = true;
    popup_obs.probes.mostly_light_page = true;
    let _ = engine.tick(&popup_obs);
    assert_eq!(engine.steady_in_match_streak, 0);
}

#[test]
fn suspicious_context_is_opt_in_fresh_and_throttled() {
    let mut engine = test_engine();
    engine.cfg.dry_run = false;
    engine.session.paused = false;
    let mut obs = Observation::default();
    engine.cfg.learning.collect_suspicious = false;
    engine.note_hard_case(&obs, PageKind::MatchHub, true);
    assert!(engine.take_hard_case().is_none());
    engine.cfg.learning.collect_suspicious = true;
    obs.evidence_stale = true;
    engine.note_hard_case(&obs, PageKind::MatchHub, true);
    assert!(engine.take_hard_case().is_none());
    obs.evidence_stale = false;
    engine.note_hard_case(&obs, PageKind::Unknown, false);
    assert!(engine.take_hard_case().is_none());
    engine.hard_case.unknown_since = Some(Instant::now() - Duration::from_secs(6));
    engine.note_hard_case(&obs, PageKind::Unknown, false);
    assert!(engine.take_hard_case().unwrap().contains("unknown-page"));
    engine.note_hard_case(&obs, PageKind::MatchHub, true);
    assert!(engine.take_hard_case().is_none());
    engine.hard_case.last_at = None;
    engine.note_hard_case(&obs, PageKind::MatchHub, true);
    assert!(engine.take_hard_case().unwrap().contains("navigation-loop"));
}

#[test]
fn league_kickoff_conflicting_weekly_detection_must_not_escape() {
    let mut engine = test_engine();
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    // The 07:59:29 trace had InMatch at the engine, weekly=true in
    // navigation, and no counted match yet. Supply synthetic weekly text.
    let mut obs = words_obs(&["对阵AI", "对阵玩家", "巡回活动"]);
    obs.probes.has_pixels = true;
    assert!(crate::scenarios::my_league::is_weekly_residual(&obs));
    let frame = FramePage::new(&obs);
    frame.known.set(Some((engine.match_brain.page_classifier_context(), PageKind::InMatch)));
    let action = engine.tick_frame(&frame, true, &mut |_| None);
    assert_eq!(engine.last_page, PageKind::InMatch);
    assert!(!engine.match_active());
    assert!(matches!(action, BotAction::Wait(_)), "unexpected kickoff action {action:?}");
    let menu = FramePage::new(&obs);
    menu.known.set(Some((engine.match_brain.page_classifier_context(), PageKind::Unknown)));
    let exit = engine.tick_frame(&menu, true, &mut |_| None);
    assert_eq!(exit.inner(), &BotAction::Back);
}

#[test]
fn league_long_settlement_without_live_hud_never_opens_or_skips_a_match() {
    let mut engine = test_engine();
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    engine.force_match_started_secs_ago(800);
    let ft = words_obs(&["全场", "球员评价", "下一步"]);
    engine.match_brain.observe_page(PageKind::FullTime, &ft);
    engine.observe_match_session(PageKind::FullTime, &ft);
    assert_eq!(engine.matches_done(), 1);
    // R3: ratings stalled for seven minutes, exceeding both restart gates.
    let end = Instant::now() - Duration::from_secs(426);
    engine.match_last_end_at = Some(end);
    engine.match_need_menu_since = Some(end);
    let mut obs = words_obs(&["FPS 120 CPU 86 GPU 79"]);
    obs.probes.has_pixels = true;
    obs.probes.pitch_like = true;
    for _ in 0..158 {
        let frame = FramePage::new(&obs);
        frame.known.set(Some((engine.match_brain.page_classifier_context(), PageKind::InMatch)));
        let a = engine.tick_frame(&frame, true, &mut |_| None);
        assert!(!engine.match_active(), "settlement opened a phantom match: {a:?}");
        assert!(matches!(a, BotAction::Wait(_) | BotAction::Nothing), "{a:?}");
    }
    assert!(!engine.is_stopped());
    assert_eq!(engine.matches_started, 0);
    obs.replace_words(vec![Word { text: "35:10".into(), x: 0.05, y: 0.05, w: 0.05, h: 0.03, score: 0.99 }]);
    for _ in 0..STEADY_IN_MATCH_MIN_STREAK { engine.tick(&obs); }
    assert!(engine.match_active());
    assert_eq!(engine.matches_started, 1);
}

#[test]
fn league_kickoff_repeated_conflicts_do_not_start_a_phantom_match() {
    let mut engine = test_engine();
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    let mut obs = words_obs(&["对阵AI", "对阵玩家", "巡回活动"]);
    obs.probes.has_pixels = true;
    obs.probes.pitch_like = true;
    assert!(!crate::match_brain::has_live_match_hud(&obs));
    for _ in 0..=STEADY_IN_MATCH_MIN_STREAK {
        let frame = FramePage::new(&obs);
        frame.known.set(Some((engine.match_brain.page_classifier_context(), PageKind::InMatch)));
        engine.tick_frame(&frame, true, &mut |_| None);
        assert!(!engine.match_active(), "ambiguous pitch opened a match");
    }
    obs.replace_words(vec![Word { text: "35:10".into(), x: 0.05, y: 0.05, w: 0.05, h: 0.03, score: 0.99 }]);
    for _ in 0..STEADY_IN_MATCH_MIN_STREAK { engine.tick(&obs); }
    assert!(engine.match_active());
    assert_eq!(engine.matches_started, 1);
}

#[test]
fn league_kickoff_conflict_does_not_freeze_requested_settlement_stop() {
    let mut engine = test_engine();
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    engine.force_match_started_secs_ago(120);
    assert!(engine.request_finish_current_match());
    engine.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
    assert!(engine.finish_current_settling_at.is_some() && !engine.match_active());
    engine.finish_current_settling_at = Some(Instant::now() - MATCH_STOP_SETTLEMENT_MAX_WAIT);
    let mut obs = words_obs(&["对阵AI", "对阵玩家", "巡回活动"]);
    obs.probes.has_pixels = true;
    obs.probes.pitch_like = true;
    let frame = FramePage::new(&obs);
    frame.known.set(Some((engine.match_brain.page_classifier_context(), PageKind::InMatch)));
    engine.tick_frame(&frame, true, &mut |_| None);
    assert!(engine.is_stopped() && engine.finish_current_match_stopped());
    assert!(engine.stop_note().unwrap().contains("未核验结算"));
}

#[test]
fn late_league_evidence_fills_one_visit_without_renewing_loop_budget() {
    use PageKind::{HasConfirm, LeaguePage};
    let mut e = test_engine();
    e.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(e.set_active("intl"));
    let table = words_obs(&["排名", "球队", "场数", "净胜球"]);
    let home = words_obs(&["排名", "比赛记录", "最近5场比赛", "前往比赛", "积分"]);
    e.record_page_history(HasConfirm, None);
    e.record_page_history(LeaguePage, None);
    let original = e.page_history.back().unwrap().at;
    e.record_page_history(LeaguePage, Some(&crate::scenario::ScenarioFrame::new(&table)));
    assert_eq!(e.page_history.back().unwrap().at, original);
    for _ in 0..2 {
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, Some(&crate::scenario::ScenarioFrame::new(&home)));
    }
    assert!(e.last_loop_diag_at.is_none(), "late standings evidence lost");
    e.record_page_history(HasConfirm, None);
    e.record_page_history(LeaguePage, Some(&crate::scenario::ScenarioFrame::new(&home)));
    assert!(e.last_loop_diag_at.is_some());
}

#[test]
fn league_kickoff_conflict_watchdog_excludes_real_pitch_and_stops_stalled_menu() {
    let mut engine = test_engine();
    engine.cfg.dry_run = false;
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    let i = engine.active.unwrap();
    let mut obs = words_obs(&["对阵AI", "对阵玩家", "巡回活动"]);
    obs.probes.has_pixels = true;
    let start = Instant::now();
    for n in 0..=190 {
        obs.probes.pitch_like = n < 100;
        engine.review_short_wait(i, PageKind::InMatch, &obs, &BotAction::Wait(150), start + Duration::from_secs(n));
        assert_eq!(engine.session.stopped, n == 190, "unexpected watchdog state at {n}s");
    }
    assert!(engine.take_failure_dump_request());
}

#[test]
fn cross_page_league_settlement_replay_distinguishes_progress_from_repetition() {
    use PageKind::{DifficultyPage, HasConfirm, LeaguePage};
    // Replay the classified pages and OCR anchors from the 07:58:59–07:59:07
    // trace. The standings and actual hub share the same LeaguePage label.
    let table = words_obs(&["降级", "排名", "球队", "场数", "胜", "平", "负", "净胜球"]);
    let home = words_obs(&["排名", "比赛记录", "最近5场比赛", "前往比赛", "积分"]);
    let next = words_obs(&["下一步"]);
    let run = |second: &Observation, last: &Observation, fresh: bool| {
        let mut e = test_engine();
        e.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(e.set_active("intl"));
        for (page, obs) in [(HasConfirm, &next), (LeaguePage, &table),
            (HasConfirm, &table), (LeaguePage, second),
            (HasConfirm, &next), (LeaguePage, last)] {
            let frame = FramePage::new(obs);
            frame.known.set(Some((e.match_brain.page_classifier_context(), page)));
            e.tick_frame(&frame, fresh, &mut |_| None);
            assert_eq!(e.last_page, page);
        }
        e
    };
    let warned = |e: &mut BotEngine| e.poll_side_channels().logs.iter().any(|s| s.contains("跨页循环"));
    let mut normal = run(&home, &home, true);
    assert!(!warned(&mut normal), "settlement progressed to the real league hub");
    assert!(normal.last_loop_diag_at.is_none());
    let difficulty = words_obs(&["选择赛事等级", "传奇"]);
    let frame = FramePage::new(&difficulty);
    frame.known.set(Some((normal.match_brain.page_classifier_context(), DifficultyPage)));
    normal.tick_frame(&frame, true, &mut |_| None);
    assert_eq!(normal.last_page, DifficultyPage);
    assert!(!warned(&mut normal));

    let partial = words_obs(&["排名", "积分"]);
    assert!(!warned(&mut run(&home, &partial, true)), "a partial read cannot undo observed progress");
    assert!(warned(&mut run(&table, &table, true)), "same standings repeatedly");
    assert!(warned(&mut run(&home, &table, true)), "returned to the original standings");
    assert!(warned(&mut run(&home, &home, false)), "cached OCR is not progress");
    let mut stale = home.clone();
    stale.evidence_stale = true;
    // Stale frames are discarded before dispatch. They must neither advance
    // nor erase the repeated standings sequence.
    let mut interrupted = test_engine();
    interrupted.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(interrupted.set_active("intl"));
    for _ in 0..3 {
        for (page, obs) in [(HasConfirm, &next), (LeaguePage, &table)] {
            let frame = FramePage::new(obs);
            frame.known.set(Some((interrupted.match_brain.page_classifier_context(), page)));
            interrupted.tick_frame(&frame, true, &mut |_| None);
        }
        let before = interrupted.page_history.len();
        assert!(matches!(interrupted.tick(&stale), BotAction::Wait(_)));
        assert_eq!(interrupted.page_history.len(), before);
    }
    assert!(warned(&mut interrupted), "stale OCR must not break a real loop");
    // Even conflicting content must not keep renewing a grace period.
    let mut looping = run(&table, &home, true);
    assert!(!warned(&mut looping));
    for (page, obs) in [(HasConfirm, &next), (LeaguePage, &home)] {
        let frame = FramePage::new(obs);
        frame.known.set(Some((looping.match_brain.page_classifier_context(), page)));
        looping.tick_frame(&frame, true, &mut |_| None);
    }
    assert!(warned(&mut looping));
    assert!(looping.last_loop_diag_at.is_some());
}

#[test]
fn cross_page_weekly_progress_delays_only_the_first_warning() {
    use PageKind::{HasConfirm, LeaguePage};
    let run = |progress: bool, fresh: bool| {
        let mut e = test_engine();
        e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        assert!(e.set_active("intlweekly"));
        let list = words_obs(&["挑战清单", "以1胜为目标", "比赛次数上限:1", "返回"]);
        let home = words_obs(&["前往比赛", "主要奖励", "完成的条件", "胜场", "0/1"]);
        let popup = words_obs(&["OK"]);
        for (page, obs) in [(HasConfirm, &popup), (LeaguePage, &list),
            (HasConfirm, &popup), (LeaguePage, if progress { &home } else { &list }),
            (HasConfirm, &popup), (LeaguePage, if progress { &home } else { &list })] {
            let frame = FramePage::new(obs);
            frame.known.set(Some((e.match_brain.page_classifier_context(), page)));
            e.tick_frame(&frame, fresh, &mut |_| None);
            assert_eq!(e.last_page, page);
        }
        e
    };
    let mut normal = run(true, true);
    assert!(normal.last_loop_diag_at.is_none());
    normal.record_page_history(HasConfirm, None);
    normal.record_page_history(LeaguePage, None);
    assert!(normal.last_loop_diag_at.is_some());
    assert!(run(false, true).last_loop_diag_at.is_some());
    assert!(run(true, false).last_loop_diag_at.is_some());
}

#[test]
fn cross_page_weekly_settings_needs_new_input_and_two_forward_changes() {
    use PageKind::{HasConfirm, LeaguePage};
    use crate::scenario::ScenarioFrame;
    let run = |accepted: bool, reverse: bool| {
        let mut e = test_engine();
        e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        assert!(e.set_active("intlweekly"));
        let list = words_obs(&["挑战清单", "返回", "以1胜为目标"]);
        let home = words_obs(&["前往比赛", "主要奖励", "胜场"]);
        let settings = words_obs(&["活动设置", "赛事等级"]);
        for frame in [&list, &home, &home] {
            e.record_page_history(HasConfirm, None);
            e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(frame)));
        }
        assert!(e.last_loop_diag_at.is_none());
        e.input_receipts.record_submission(100, accepted, None, None);
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, Some(&ScenarioFrame::new(if reverse { &list } else { &settings })));
        e
    };
    let mut e = run(true, false);
    assert!(e.last_loop_diag_at.is_none(), "settings opened after navigation");
    for _ in 0..2 {
        e.record_page_history(HasConfirm, None);
        e.record_page_history(LeaguePage, None);
    }
    assert!(e.last_loop_diag_at.is_some(), "the grace cannot renew");
    assert!(run(false, false).last_loop_diag_at.is_some());
    assert!(run(true, true).last_loop_diag_at.is_some());
}

#[test]
fn cross_page_history_does_not_bridge_a_match() {
    let mut engine = test_engine();
    use PageKind::{HasConfirm, InMatch, MatchStartPage};
    // A real transition into play interrupts the sequence of menu pages.
    for page in [MatchStartPage, HasConfirm, MatchStartPage, HasConfirm,
        MatchStartPage, InMatch, HasConfirm] {
        engine.record_page_history(page, None);
    }
    assert!(!engine.poll_side_channels().logs.iter().any(|l| l.contains("跨页循环")));
    assert!(engine.last_loop_diag_at.is_none());
    // A new, uninterrupted alternating sequence must still be reported.
    for page in [MatchStartPage, HasConfirm, MatchStartPage, HasConfirm, MatchStartPage] {
        engine.record_page_history(page, None);
    }
    assert!(engine.poll_side_channels().logs.iter().any(|l| l.contains("跨页循环")));
}

#[test]
fn cross_page_ping_pong_emits_root_cause_warning() {
    let mut engine = test_engine();
    for _ in 0..3 {
        engine.record_page_history(PageKind::MatchHub, None);
        engine.record_page_history(PageKind::LeaguePage, None);
    }
    let outcome = engine.poll_side_channels();
    assert!(
        outcome
            .logs
            .iter()
            .any(|l| l.contains("[进度告警]") && l.contains("跨页循环") && l.contains("原因未确认")),
        "expected cross-page loop warning, got {:?}",
        outcome.logs
    );
}

#[test]
fn restored_counts_stop_at_goal_without_recounting_daily_totals() {
    let mut cfg = AppConfig::default();
    cfg.weekly.stop_after_matches = 5;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(e.set_active("intlweekly"));
    e.reset_session();
    assert!(!e.restore_completed_matches(2, 3));
    assert!(e.restore_completed_matches(3, 1));
    assert!(!e.restore_completed_matches(3, 1));
    assert_eq!(e.task_counts(), (3, 1));
    assert_eq!((e.stats_matches_baseline, e.stats_key_matches_baseline), (3, 1));
    e.note_match_done(false);
    assert!(!e.is_stopped());
    e.note_match_done(false);
    assert!(e.task_completed());
    assert_eq!(e.matches_done() - e.stats_matches_baseline, 2);
}

#[test]
fn rebound_preserves_checkpoint_and_discards_perception() {
    let mut engine = test_engine();
    engine.last_luma_grid = Some([240; 16]);
    engine.matches_done = 7;
    engine.key_matches = 2;
    engine.matches_baseline = 3;
    engine.last_ocr_frame = Some(123);
    engine.last_detect_frame = Some(123);
    engine.last_page = PageKind::LeaguePage;
    engine.progress.actions = 3;
    engine.progress.reopen_pending = true;
    assert!(engine.take_capture_reopen_request());
    assert!(!engine.take_capture_reopen_request());
    engine.capture_rebound();
    assert!(engine.last_luma_grid.is_none());
    assert_eq!((engine.matches_done(), engine.key_matches_done(), engine.matches_baseline), (7, 2, 3));
    assert_eq!(engine.progress.actions, 3);
    assert!(engine.last_ocr_frame.is_none() && engine.last_detect_frame.is_none());
    assert_eq!(engine.last_page, PageKind::Unknown);
    assert!(engine.pending_ui_refresh);
    engine.note_restart_result(true);
    assert_eq!(engine.progress.actions, 0);
    assert_eq!(engine.matches_done(), 7);
}

#[test]
fn same_page_no_response_attributes_static_vs_changed_visual() {
    let mut engine = test_engine();
    let mut obs = Observation {
        words: vec![Word {
            text: "前往比赛设置查看详情当前不可用请重试确认".to_string(),
            x: 0.3,
            y: 0.5,
            w: 0.3,
            h: 0.04,
            score: 0.9,
        }],
        ..Default::default()
    };
    obs.probes.light_share = 0.2;
    let _ = engine.tick(&obs);
    engine.progress.since = Some(Instant::now() - Duration::from_secs(25));
    engine.progress.actions = 3;
    let _ = engine.tick(&obs);
    let first = engine.poll_side_channels();
    assert!(
        first.logs.iter().any(|l| l.contains("画面特征与焦点提示未观察到变化") && l.contains("原因未确认")),
        "expected static frame attribution, got {:?}",
        first.logs
    );

    engine.progress.last_warning = None;
    obs.probes.light_share = 0.45;
    let _ = engine.tick(&obs);
    let second = engine.poll_side_channels();
    assert!(
        second.logs.iter().any(|l| l.contains("部分画面特征或焦点提示变化") && l.contains("原因未确认")),
        "expected visual-changed attribution, got {:?}",
        second.logs
    );

    engine.progress.since = Some(Instant::now() - Duration::from_secs(45));
    assert_eq!(engine.tick(&obs), BotAction::Nothing);
    assert!(engine.is_stopped());
    let note = engine.take_stop_note().expect("progress stop records its trigger");
    assert!(note.contains("原因未确认") && note.contains("3 次操作"));
    assert!(engine.take_failure_dump_request());
    assert!(!engine.take_failure_dump_request());
    assert!(!note.contains("Steam Input") && !note.contains("没有收到任何"));
}

#[test]
fn league_wait_reopens_once_then_skips_only_with_verified_home() {
    let start = Instant::now();
    for blocked in [false, true] {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.dry_run = false;
        let mut scenario = crate::scenarios::MyLeagueScenario::new();
        let mut home = words_obs(&["比赛记录", "前往比赛", "赛程表", "赛季纪录", "兑换积分", "使用的物品", "没有正在使用的物品"]);
        home.probes.has_pixels = true;
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(1200));
        assert!(scenario.navigation_wait_reason().is_some());
        let mut engine = BotEngine::new(cfg);
        engine.register(Box::new(scenario));
        let mut reopened = 0;
        for n in 0..=45 {
            home.probes.dialog_panel_on_black = blocked || n < 30;
            engine.review_short_wait(0, PageKind::LeaguePage, &home, &BotAction::Wait(250), start + Duration::from_secs(n));
            if n == 5 || n == 10 {
                assert!(std::mem::take(&mut engine.wait_watch.force_read));
            }
            if engine.take_capture_reopen_request() {
                reopened += 1;
                engine.capture_rebound();
            }
        }
        assert_eq!(reopened, 1);
        assert_eq!(engine.session.stopped, blocked);
        assert_eq!(engine.take_failure_dump_request(), blocked);
        assert_eq!(engine.scenarios[0].navigation_wait_reason().is_some(), blocked);
    }
}

#[test]
fn sustained_wait_in_engine_survives_alternating_short_and_long_waits() {
    let cfg = AppConfig { dry_run: false, ..Default::default() };
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    let i = engine.active.unwrap();
    let mut obs = words_obs(&["\u{524d}\u{5f80}\u{6bd4}\u{8d5b}", "\u{6bd4}\u{8d5b}\u{8bb0}\u{5f55}", "\u{8d5b}\u{7a0b}\u{8868}", "\u{8d5b}\u{5b63}\u{7eaa}\u{5f55}"]);
    obs.probes.has_pixels = true;
    assert!(engine.scenarios[i].menu_wait_reason(&obs).is_some());
    let start = Instant::now();
    for n in 0..=90 {
        let wait = if n % 2 == 0 { 250 } else { 1200 };
        engine.review_short_wait(i, PageKind::LeaguePage, &obs, &BotAction::Wait(wait), start + Duration::from_secs(n));
        assert_eq!(engine.session.stopped, n == 90, "unexpected watchdog state at {n}s");
    }
    assert!(engine.take_failure_dump_request());
}

#[test]
fn navigation_faults_monitor_only_recognized_non_transactional_menus() {
    use crate::scenarios::all_scenarios;
    let mut engine = test_engine();
    engine.cfg.dry_run = false;
    for scenario in all_scenarios() { engine.register(scenario); }
    let start = Instant::now();
    for (id, words) in [
        ("intl", vec!["前往比赛", "比赛记录", "赛程表", "赛季纪录"]),
        ("intlweekly", vec!["对阵AI", "对阵玩家", "活动列表"]),
        ("intlladder", vec!["前往比赛", "组别分布"]),
        ("intlstudbuy", vec!["游戏主菜单", "合约", "我的球队"]),
        ("intlstudtrain", vec!["游戏主菜单", "合约", "我的球队"]),
    ] {
        assert!(engine.set_active(id));
        let i = engine.active.unwrap();
        let mut o = words_obs(&words);
        o.probes.has_pixels = true;
        assert!(engine.scenarios[i].menu_wait_reason(&o).is_some(), "{id}");
        for n in 0..=20 {
            engine.review_short_wait(i, PageKind::Unknown, &o, &BotAction::Wait(900), start+Duration::from_secs(n));
        }
        assert!(engine.take_capture_reopen_request(), "{id}");
        assert!(!engine.take_capture_reopen_request());
        engine.set_paused(true);
        engine.set_paused(false);
        for n in 21..=72 {
            engine.review_short_wait(i, PageKind::PaymentConfirmDialog, &o, &BotAction::Wait(300), start+Duration::from_secs(n));
        }
        assert!(!engine.session.stopped && !engine.take_capture_reopen_request());
    }
}

#[test]
fn verified_points_loop_can_skip_only_an_unsubmitted_optional_task() {
    use BotAction::*;
    use PageKind::*;
    let mut cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();
    let mut home = words_obs(&["比赛记录", "前往比赛", "赛程表", "赛季纪录", "兑换积分", "使用的物品", "没有正在使用的物品"]);
    home.probes.has_pixels = true;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    assert_eq!(engine.scenarios[0].step(&home, &engine.cfg), Wait(1200));
    let now = Instant::now();
    for _ in 0..3 {
        engine.loop_watch.pressed(LeaguePage, &home, &Confirm, now);
        engine.loop_watch.pressed(PointsPage, &home, &Back, now);
    }
    assert!(engine.review_loop(LeaguePage, &home, false, now).is_none());
    assert!(engine.scenarios[0].navigation_wait_reason().is_some());
    assert_eq!(engine.review_loop(LeaguePage, &home, true, now), Some(Wait(120)));
    assert!(engine.scenarios[0].navigation_wait_reason().is_none());
    assert!(engine.wait_watch.force_read && !engine.session.stopped);
}

#[test]
fn navigation_faults_only_escalate_on_verified_repeated_round_trips() {
    use BotAction::*;
    use PageKind::*;
    let mut e = test_engine();
    e.cfg.dry_run = false;
    let mut o = words_obs(&["赛程表", "兑换积分", "赛季纪录"]);
    o.probes.has_pixels = true;
    let now = Instant::now();
    for round in 0..2 {
        for n in 0..3 {
            let t=now+Duration::from_secs(round*12+n*2);
            e.loop_watch.pressed(LeaguePage,&o,&Confirm,t);
            e.loop_watch.pressed(PointsPage,&o,&Back,t+Duration::from_secs(1));
            assert!(e.review_loop(LeaguePage,&o,false,t+Duration::from_secs(2)).is_none());
        }
        let t=now+Duration::from_secs(round*12+6);
        o.probes.dialog_panel_on_black=true;
        assert!(e.review_loop(LeaguePage,&o,true,t).is_none());
        o.probes.dialog_panel_on_black=false;
        assert_eq!(e.review_loop(LeaguePage,&o,true,t), Some(if round==0 { Wait(120) } else { Nothing }));
        assert_eq!(e.is_stopped(),round==1);
    }
    assert!(e.take_failure_dump_request());
}

#[test]
fn finish_current_keeps_settlement_and_does_not_complete_the_task() {
    let mut cfg = AppConfig::default();
    cfg.weekly.stop_after_matches = 1;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(e.set_active("intlweekly"));
    assert!(!e.request_finish_current_match(), "do not arm before a match");
    e.force_match_started_secs_ago(120);
    assert!(e.request_finish_current_match());
    let full_time = words_obs(&["全场比赛结束"]);
    e.observe_match_session(PageKind::FullTime, &full_time);
    assert_eq!(e.matches_done(), 1);
    assert!(!e.is_stopped(), "do not stop before settlement even when a match limit is reached");
    let mut covered_menu = words_obs(&["比赛", "合约", "我的球队"]);
    covered_menu.probes.unlabelled_popup_button = true;
    e.observe_match_session(PageKind::MainMenu, &covered_menu);
    assert!(!e.is_stopped(), "do not stop under a modal");
    covered_menu.probes.unlabelled_popup_button = false;
    covered_menu.evidence_stale = true;
    e.observe_match_session(PageKind::MainMenu, &covered_menu);
    assert!(!e.is_stopped(), "do not use a stale home frame");
    covered_menu.evidence_stale = false;
    e.observe_match_session(PageKind::MainMenu, &covered_menu);
    assert!(e.is_stopped() && e.finish_current_match_stopped());
    assert!(!e.task_completed(), "a user stop must not advance the queue or trigger power actions");
    assert_eq!(e.tick(&covered_menu), BotAction::Nothing);
}

#[test]
fn finish_current_will_not_start_another_match_if_settlement_is_uncertain() {
    let mut e = BotEngine::new(AppConfig::default());
    e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(e.set_active("intlweekly"));
    e.force_match_started_secs_ago(120);
    assert!(e.request_finish_current_match());
    e.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
    e.observe_match_session(PageKind::MatchStartPage, &Observation::default());
    assert!(e.is_stopped() && e.finish_current_match_stopped());
    assert!(!e.task_completed());
}

#[test]
fn finish_current_arms_settlement_on_fulltime_and_stops_on_clean_menu() {
    let mut e = BotEngine::new(AppConfig::default());
    e.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
    assert!(e.set_active("intlweekly"));
    e.force_match_started_secs_ago(120);
    assert!(e.request_finish_current_match());
    // End of match on FullTime (not a clean menu yet): must arm settling timer.
    e.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
    assert!(!e.is_stopped());
    // Popup over menu must not stop yet.
    let mut modal = words_obs(&["比赛", "合约", "我的球队"]);
    modal.probes.unlabelled_popup_button = true;
    e.observe_match_session(PageKind::MainMenu, &modal);
    assert!(!e.is_stopped());
    // Clean menu afterwards MUST stop with finish_current_match_stopped == true.
    modal.probes.unlabelled_popup_button = false;
    e.observe_match_session(PageKind::MainMenu, &modal);
    assert!(e.is_stopped() && e.finish_current_match_stopped());
    assert!(!e.task_completed());
}

#[test]
fn ai_ladder_stop_after_match_waits_for_post_match_menu_exit() {
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_after_matches = 1;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::ai_ladder::AiLadderScenario::new()));
    assert!(engine.set_active("intlladder"));
    engine.enable_collection_guard(false);
    engine.force_match_started_secs_ago(120);

    let ft_obs = words_obs(&["全场比赛结束"]);
    engine.match_brain.observe_page(PageKind::FullTime, &ft_obs);
    engine.observe_match_session(PageKind::FullTime, &ft_obs);

    assert_eq!(engine.matches_done(), 1);
    assert!(!engine.is_stopped(), "完赛页刚触发记账时不应立即停机，须先退出结算链");
    assert!(engine.pending_match_stop);
    assert!(engine.match_brain.in_settlement_chain());
    assert!(!engine.poll_side_channels().stop_requested);

    let menu_obs = words_obs(&["比赛", "合约", "我的球队"]);
    engine.match_brain.observe_page(PageKind::MainMenu, &menu_obs);
    engine.observe_match_session(PageKind::MainMenu, &menu_obs);

    assert!(engine.is_stopped(), "退出完赛页回到菜单后应立即停机");
    assert!(engine.task_completed());
    assert!(!engine.pending_match_stop);
}

#[test]
fn pending_match_stop_falls_back_after_settlement_timeout() {
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_after_matches = 1;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::ai_ladder::AiLadderScenario::new()));
    assert!(engine.set_active("intlladder"));
    engine.enable_collection_guard(false);
    engine.force_match_started_secs_ago(120);

    let ft_obs = words_obs(&["全场比赛结束"]);
    engine.match_brain.observe_page(PageKind::FullTime, &ft_obs);
    engine.observe_match_session(PageKind::FullTime, &ft_obs);
    assert!(!engine.is_stopped());
    assert!(engine.pending_match_stop);

    engine.pending_match_stop_since = Instant::now().checked_sub(Duration::from_secs(91));
    let unknown_obs = Observation::default();
    engine.observe_match_session(PageKind::Unknown, &unknown_obs);

    assert!(engine.is_stopped(), "超过 90s 仍未见菜单时应兜底停机");
    assert!(engine.task_completed());
    assert!(!engine.pending_match_stop);
}

#[test]
fn pause_across_match_settlement_counts_match_once_and_emits_no_keys_while_paused() {
    let mut cfg = AppConfig::default();
    cfg.my_league.stop_after_matches = 2;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    engine.enable_collection_guard(false);
    engine.force_match_started_secs_ago(120);

    let ft_obs = words_obs(&["全场比赛结束"]);
    let menu_obs = words_obs(&["比赛", "合约", "我的球队"]);

    engine.set_paused(true);
    assert!(matches!(
        engine.tick(&ft_obs),
        BotAction::Nothing | BotAction::Wait(_)
    ));
    assert!(matches!(
        engine.tick(&menu_obs),
        BotAction::Nothing | BotAction::Wait(_)
    ));

    engine.set_paused(false);
    let _ = engine.tick(&ft_obs);
    let _ = engine.tick(&ft_obs);
    let _ = engine.tick(&menu_obs);
    assert_eq!(engine.matches_done(), 1);
}

#[test]
fn capture_freeze_followed_by_popup_never_confirms_stale_focus() {
    let mut engine = BotEngine::new(AppConfig::default());
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));

    let mut stale_item = words_obs(&["我的联赛物品", "经验值", "4×", "1000"]);
    stale_item.evidence_stale = true;
    stale_item.probes.has_pixels = true;
    stale_item.probes.league_item_focus =
        Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
    for _ in 0..3 {
        let act = engine.tick(&stale_item);
        assert_ne!(act, BotAction::Confirm);
    }

    let mut popup_obs = words_obs(&["确认", "取消"]);
    popup_obs.probes.has_pixels = true;
    popup_obs.probes.dialog_panel_on_black = true;
    popup_obs.probes.unlabelled_popup_button = true;
    popup_obs.probes.league_item_focus =
        Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
    let act = engine.tick(&popup_obs);
    assert_ne!(act, BotAction::Confirm);
}

#[test]
fn supports_incremental_ocr_allows_static_pages_and_blocks_dialogs_and_match() {
    for page in [
        PageKind::MainMenu,
        PageKind::MatchHub,
        PageKind::LeaguePage,
        PageKind::PointsPage,
        PageKind::FullTime,
        PageKind::ItemList,
        PageKind::DifficultyPage,
        PageKind::MatchStartPage,
        PageKind::LeagueSquadPage,
        PageKind::MatchHistory,
        PageKind::CampaignGridPage,
    ] {
        assert!(
            super::observation::supports_incremental_ocr(page),
            "{page:?} should allow incremental OCR"
        );
    }
    for page in [
        PageKind::InMatch,
        PageKind::HasConfirm,
        PageKind::PurchaseDialog,
        PageKind::KeyMatchDialog,
        PageKind::PaymentConfirmDialog,
        PageKind::TitleScreen,
        PageKind::NotLoggedIn,
        PageKind::Unknown,
        PageKind::Watermark,
        PageKind::Black,
        PageKind::BootSplash,
        PageKind::MatchPause,
        PageKind::GachaPage,
        PageKind::LeagueInfoPage,
        PageKind::AnnouncementPage,
    ] {
        assert!(
            !super::observation::supports_incremental_ocr(page),
            "{page:?} must not allow incremental OCR"
        );
    }
}

#[test]
fn fulltime_incremental_ocr_reuses_exact_lines_without_text_drift() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .unwrap();
    let mut frame = match_wake_fixture("fulltime_user_1.png");
    let cold = vision.recognize_frame(&frame.as_bgra(), false).unwrap();
    let cold_text: Vec<String> = cold.iter().map(|w| w.text.clone()).collect();
    assert!(!cold_text.is_empty());

    // First incremental call seeds the line cache for FullTime.
    let seeded = vision.recognize_frame(&frame.as_bgra(), true).unwrap();
    let seeded_text: Vec<String> = seeded.iter().map(|w| w.text.clone()).collect();
    assert_eq!(seeded_text, cold_text);

    // Second incremental call on an unchanged/near-identical FullTime frame must reuse lines with zero drift.
    frame.bgra[0] ^= 1;
    let reused = vision.recognize_frame(&frame.as_bgra(), true).unwrap();
    let reused_text: Vec<String> = reused.iter().map(|w| w.text.clone()).collect();
    assert_eq!(reused_text, cold_text);
    let timings = vision.ocr_timings().unwrap();
    assert!(timings.cached > 0, "expected incremental line reuse on FullTime, got {timings:?}");
}

#[test]
fn dangerous_generic_popup_rejects_centered_destructive_word_and_ignores_edge() {
    let cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg);
    let mut obs = Observation {
        words: vec![
            Word { text: "确定要解约这名球员吗？".into(), x: 0.35, y: 0.35, w: 0.30, h: 0.05, score: 0.99 },
            Word { text: "确认".into(), x: 0.35, y: 0.62, w: 0.12, h: 0.05, score: 0.99 },
            Word { text: "取消".into(), x: 0.55, y: 0.62, w: 0.12, h: 0.05, score: 0.99 },
        ],
        ..Default::default()
    };
    obs.popup_buttons = vec![
        crate::popup_brain::PopupButton {
            label: "确认".into(),
            is_confirm: true,
            center_x: 0.41,
            center_y: 0.645,
            w: 0.12,
            h: 0.05,
            luma: 240,
            accent: 0.0,
        },
        crate::popup_brain::PopupButton {
            label: "取消".into(),
            is_confirm: false,
            center_x: 0.61,
            center_y: 0.645,
            w: 0.12,
            h: 0.05,
            luma: 80,
            accent: 0.0,
        },
    ];
    obs.probes.has_pixels = true;
    obs.evidence_stale = false;
    // 1) pre_scenario_popup must never confirm a centered destructive dialog.
    assert!(!engine.tick(&obs).is_confirm());

    // 2) Single-OK shape with centered destructive text must also not confirm.
    let mut single_ok = obs.clone();
    single_ok.popup_buttons.truncate(1);
    single_ok.popup_buttons[0].label = "ok".into();
    assert!(!engine.tick(&single_ok).is_confirm());

    // 3) Predicate detects centered destructive words and ignores edge words.
    assert!(super::popup_safety::is_sensitive_generic_popup(&obs));
    let edge = Observation {
        words: vec![
            Word { text: "解约".into(), x: 0.02, y: 0.02, w: 0.06, h: 0.03, score: 0.99 },
        ],
        ..Default::default()
    };
    assert!(!super::popup_safety::is_sensitive_generic_popup(&edge));
}

#[test]
fn previous_match_abandoned_single_ok_notice_confirms_instead_of_backing_out() {
    let cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg);
    let mut obs = Observation {
        words: vec![
            Word { text: "上一场比赛被放弃".into(), x: 0.36, y: 0.37, w: 0.28, h: 0.06, score: 0.99 },
            Word { text: "无法返回比赛。你败北了。".into(), x: 0.39, y: 0.49, w: 0.22, h: 0.03, score: 0.99 },
            Word { text: "OK".into(), x: 0.47, y: 0.59, w: 0.06, h: 0.04, score: 0.99 },
            Word { text: "按“确认”按钮".into(), x: 0.42, y: 0.80, w: 0.16, h: 0.04, score: 0.95 },
            Word { text: "法律及隐私政策".into(), x: 0.43, y: 0.89, w: 0.14, h: 0.03, score: 0.90 },
        ],
        ..Default::default()
    };
    obs.detects = vec![v2_vision::Detect {
        c: crate::match_brain::CLASS_BTN_CONFIRM,
        s: 0.95,
        x: 0.33,
        y: 0.57,
        w: 0.34,
        h: 0.08,
    }];
    obs.popup_buttons = vec![crate::popup_brain::PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.50,
        center_y: 0.61,
        w: 0.06,
        h: 0.04,
        luma: 235,
        accent: 0.85,
    }];
    obs.probes.has_pixels = true;
    obs.evidence_stale = false;

    let action = engine.tick(&obs);
    assert!(
        action.is_confirm(),
        "expected Confirm for single-OK previous match abandoned notice, got {action:?}"
    );
}

#[test]
fn daily_login_reward_with_coins_and_inbox_coin_receipt_confirm() {
    let cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg.clone());

    let mut login_reward = Observation {
        words: vec![
            Word { text: "游戏主菜单".into(), x: 0.08, y: 0.08, w: 0.12, h: 0.04, score: 0.99 },
            Word { text: "商店".into(), x: 0.40, y: 0.08, w: 0.06, h: 0.04, score: 0.99 },
            Word { text: "学院".into(), x: 0.60, y: 0.08, w: 0.06, h: 0.04, score: 0.99 },
            Word { text: "登录奖励".into(), x: 0.42, y: 0.28, w: 0.16, h: 0.05, score: 0.99 },
            Word { text: "50 金币".into(), x: 0.44, y: 0.50, w: 0.12, h: 0.04, score: 0.99 },
        ],
        ..Default::default()
    };
    login_reward.probes.has_pixels = true;
    login_reward.evidence_stale = false;
    let action = engine.tick(&login_reward);
    assert!(
        action.is_confirm(),
        "expected Confirm for login reward overlay with coins, got {action:?}"
    );

    let mut engine2 = BotEngine::new(cfg);
    let mut inbox_receipt = Observation {
        words: vec![
            Word { text: "奖励已发送至收件箱。".into(), x: 0.40, y: 0.34, w: 0.20, h: 0.04, score: 0.99 },
            Word { text: "50 金币".into(), x: 0.44, y: 0.48, w: 0.12, h: 0.04, score: 0.99 },
            Word { text: "OK".into(), x: 0.47, y: 0.62, w: 0.06, h: 0.04, score: 0.99 },
        ],
        ..Default::default()
    };
    inbox_receipt.detects = vec![v2_vision::Detect {
        c: crate::match_brain::CLASS_BTN_CONFIRM,
        s: 0.95,
        x: 0.33,
        y: 0.60,
        w: 0.34,
        h: 0.08,
    }];
    inbox_receipt.popup_buttons = vec![crate::popup_brain::PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.50,
        center_y: 0.64,
        w: 0.06,
        h: 0.04,
        luma: 235,
        accent: 0.85,
    }];
    inbox_receipt.probes.has_pixels = true;
    inbox_receipt.evidence_stale = false;
    let action2 = engine2.tick(&inbox_receipt);
    assert!(
        action2.is_confirm(),
        "expected Confirm for inbox coin reward receipt, got {action2:?}"
    );
}

#[cfg(windows)]
#[test]
fn pad_tick_ms_matches_win32_tick_clock_not_unix_epoch() {
    let hb = super::pad_tick_ms();
    let now = v2_input::shm::tick_ms();
    assert!(
        now >= hb && now - hb <= 1000,
        "expected pad_tick_ms ({hb}) to match Win32 GetTickCount64 ({now})"
    );
    let snap = v2_input::pad::PadSharedV1 {
        heartbeat_ms: hb as i64,
        ..Default::default()
    };
    assert!(snap.heartbeat_fresh(now, v2_input::pad::HEARTBEAT_TIMEOUT_MS));
}

#[cfg(windows)]
#[test]
fn engine_execute_publishes_fresh_win32_heartbeat_to_shared_mapping() {
    let cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg);

    let mut buf = [0u8; v2_input::pad::STRUCT_SIZE];
    {
        let mut writer = v2_input::pad::PadWriter::new(&mut buf).unwrap();
        writer.init(std::process::id());
        writer.set_targets(v2_input::pad::TARGET_GLOBAL);
        writer.set_active(true, false);
        engine.execute(BotAction::Confirm, &mut writer);
    }
    let reader = v2_input::pad::PadReader::new(&buf).unwrap();
    let snap = reader.read_snapshot().unwrap();
    let (magic, version, struct_size, seq) = (snap.magic, snap.version, snap.struct_size, snap.seq);
    assert_eq!(magic, v2_input::pad::MAGIC);
    assert_eq!(version, v2_input::pad::VERSION);
    assert_eq!(struct_size, v2_input::pad::STRUCT_SIZE as u32);
    assert!(seq > 0);
    assert!(snap.heartbeat_fresh(v2_input::shm::tick_ms(), v2_input::pad::HEARTBEAT_TIMEOUT_MS));
}

#[test]
fn release_replay_failed_navigation_read_retries_without_full_interval() {
    let mut engine = test_engine();
    engine.cfg.yolo.enabled = false;
    engine.cfg.timing.ocr_interval_ms = 60_000;
    let mut missing = yolo_only_vision();
    let mut frame = gray_frame();
    let old_key = BotEngine::evidence_frame_key(&frame);
    let now = Instant::now();
    engine.last_words = seeded_words();
    engine.last_ocr_at = Some(now);
    engine.last_ocr_frame = Some(old_key);
    engine.last_ocr_attempt_at = Some(now - Duration::from_millis(300));
    engine.pending_ui_refresh = true;
    frame.bgra[37] ^= 1;
    let first = engine.observe_with_request(&frame, &mut missing, false).unwrap();
    assert!(first.observation.evidence_stale && !first.fresh_ocr);
    assert_eq!(engine.ocr_stale_failures, 1);
    assert!(engine.pending_ui_refresh, "failed navigation read must not consume refresh");
    assert_eq!(engine.tick(&first.observation), BotAction::Wait(100));
    // Do not hammer a failed provider on consecutive immediate captures.
    engine.last_ocr_attempt_at = Some(Instant::now());
    let next = engine.observe_with_request(&frame, &mut missing, false).unwrap();
    assert!(next.observation.evidence_stale && !next.fresh_ocr);
    assert_eq!(engine.ocr_stale_failures, 1);
    // The retry must not wait for the one-minute configured OCR interval.
    engine.last_ocr_attempt_at = Some(Instant::now() - Duration::from_millis(300));
    let retry = engine.observe_with_request(&frame, &mut missing, false).unwrap();
    assert!(retry.observation.evidence_stale && !retry.fresh_ocr);
    assert_eq!(engine.ocr_stale_failures, 2);
    assert_eq!(engine.last_ocr_frame, Some(old_key));
    assert!(engine.pending_ui_refresh);
}

#[test]
fn release_replay_evidence_reports_soft_yolo_timeout_as_unavailable() {
    let obs = Observation { yolo_timed_out: true, ..Default::default() };
    let e = FrameEvidence::from_observation(&obs, true, false, true);
    assert_eq!(e.ocr, EvidenceOrigin::CurrentFrame);
    assert_eq!(e.yolo, EvidenceOrigin::StaleOrUnavailable);
    assert_eq!(FrameEvidence::from_observation(&obs, true, false, false).yolo,
        EvidenceOrigin::Disabled);
    let mut recovered = obs;
    recovered.yolo_timed_out = false;
    assert_eq!(FrameEvidence::from_observation(&recovered, false, false, true).yolo,
        EvidenceOrigin::IdenticalFrame);
    assert_eq!(FrameEvidence::from_observation(&recovered, false, true, true).yolo,
        EvidenceOrigin::CurrentFrame);
}


#[test]
fn release_replay_league_shop_unavailable_skips_purchase_until_next_match() {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    let mut notice = generic_popup_observation(false);
    notice.words[0].y = 0.58;
    notice.words.extend([
        Word { text: "我的联赛物品".into(), x: 0.14, y: 0.08, w: 0.2, h: 0.05, score: 0.98 },
        Word { text: "无法使用".into(), x: 0.44, y: 0.38, w: 0.12, h: 0.04, score: 0.98 },
        Word { text: "我的联赛积分不足。".into(), x: 0.44, y: 0.48, w: 0.12, h: 0.03, score: 0.98 },
    ]);
    notice.replace_words(notice.words.clone());
    notice.popup_buttons = PopupBrain::find_buttons(&notice);
    notice.popup_buttons[0].luma = 145;
    notice.popup_buttons[0].accent = 0.9;
    let stale = Observation { evidence_stale: true, ..notice.clone() };
    assert!(!engine.tick(&stale).is_confirm());
    assert_ne!(engine.pre_match_status(), Some("积分不足，本场跳过购买"));
    assert!(notice.contains_joined("我的联赛物品") && notice.contains_joined("无法使用"));
    assert!(engine.tick(&notice).is_confirm());
    assert_eq!(engine.pre_match_status(), Some("积分不足，本场跳过购买"), "page={:?} buttons={:?}", MatchBrain::new().classify(&notice), notice.popup_buttons);
    let mut list = words_obs(&["我的联赛物品", "经验值:4x", "有效场数:5场", "商品详情", "返回"]);
    list.probes.has_pixels = true;
    list.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
    assert!(!engine.tick(&list).is_confirm());
    assert_eq!(engine.pre_match_status(), Some("积分不足，本场跳过购买"));
    engine.scenarios[engine.active.unwrap()].on_match_ended(&engine.cfg);
    assert_ne!(engine.pre_match_status(), Some("积分不足，本场跳过购买"));
}


#[test]
fn release_replay_adaptive_menu_wait_sends_one_key_and_rechecks_until_destination() {
    #[derive(Default)]
    struct Source(Vec<Instant>);
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
        fn backend_name(&self) -> &'static str { "local replay" }
        fn recycle(&mut self, _: Vec<u8>) {}
        fn discard_frames_before(&mut self, at: Instant) { self.0.push(at); }
    }
    #[derive(Default)]
    struct Pad(Vec<(PadState, Instant)>);
    impl PadSink for Pad {
        fn publish(&mut self, state: &PadState) { self.0.push((*state, Instant::now())); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let mut cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    cfg.timing.human_pacing_enabled = false;
    cfg.timing.tap_hold_ms = 30;
    cfg.timing.tap_gap_ms = 40;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(e.set_active("intl"));
    let mut main = words_obs(&["游戏主菜单", "商店", "我的球队", "比赛"]);
    main.probes.has_pixels = true;
    e.last_page = PageKind::MainMenu;
    let action = BotAction::Confirm.with_wait(3000);
    let evidence = FrameEvidence::from_observation(&main, true, false, false);
    let mut source = Source::default();
    let mut pad = Pad::default();
    let started = Instant::now();
    let _ = e.execute_on_observation(action, &main, evidence, 0, &mut source, &mut pad);
    assert!(started.elapsed() < Duration::from_millis(2500), "did not block for 3 s");
    assert!(e.page_transition.menu_settle.is_some());
    assert_eq!(pad.0.len(), 2, "one press and one release");
    assert_eq!(pad.0[0].0, PadState::neutral().with_button(buttons::A));
    assert_eq!(pad.0[1].0, PadState::neutral());
    assert!(source.0.iter().any(|at| *at >= pad.0[1].1));
    assert!(e.page_transition.capture_not_before.is_some_and(|at| at >= pad.0[1].1));
    let page = FramePage::for_scenario(&main, Some("intl"));
    for _ in 0..3 {
        assert_eq!(e.reviewed_decision(&page, true, &mut |_| None), BotAction::Wait(120));
    }
    assert_eq!(pad.0.len(), 2);
    let mut hub = words_obs(&["比赛", "活动", "eFootball联赛", "我的联赛"]);
    hub.probes.has_pixels = true;
    assert_eq!(input_review::MenuSettleReview::check(&mut e.page_transition.menu_settle,
        Some("intl"), PageKind::MatchHub, &hub, false, false, Instant::now()), input_review::Outcome::Wait);
    assert_eq!(input_review::MenuSettleReview::check(&mut e.page_transition.menu_settle,
        Some("intl"), PageKind::MatchHub, &hub, true, false, Instant::now()), input_review::Outcome::Proceed);
    assert!(e.page_transition.menu_settle.is_none());
    // Pure A also used to force a one-second capture delay. It should use
    // the same short-review budget, not a blind immediate second key.
    e.last_page = PageKind::MainMenu;
    let mut pad = Pad::default();
    let _ = e.execute_on_observation(BotAction::Confirm, &main, evidence, 0, &mut source, &mut pad);
    assert_eq!(pad.0.len(), 2);
    assert!(e.page_transition.menu_settle.is_some());
    assert_eq!(e.reviewed_decision(&page, true, &mut |_| None), BotAction::Wait(120));
    assert_eq!(input_review::MenuSettleReview::check(&mut e.page_transition.menu_settle,
        Some("intl"), PageKind::MatchHub, &hub, true, false, Instant::now()), input_review::Outcome::Proceed);
}

#[test]
fn progress_stop_detail_uses_proxy_receipt_state() {
    let mut e = BotEngine::new(AppConfig::default());
    let base = "连续 45 秒识别文字未变，期间记录 9 次操作（界面=LeaguePage）；采样的画面特征与焦点提示未观察到变化。无法据此确认游戏是否收到输入。";
    let (_, unknown) = e.progress_stop_detail(base);
    assert!(unknown.contains("无法据此确认游戏是否收到输入。"));

    e.note_pad_delivery(true, Some(false));
    let (s_stale, d_stale) = e.progress_stop_detail(base);
    assert!(s_stale.contains("未读取手柄代理输入"));
    assert!(d_stale.contains("禁用 Steam 输入"));

    // A fresh heartbeat cannot confirm a newly submitted key; an older
    // negative receipt is also not evidence about that new submission.
    e.note_pad_delivery(true, None);
    e.note_proxy_heartbeat(true);
    let (s_unknown, d_unknown) = e.progress_stop_detail(base);
    assert!(s_unknown.contains("未确认游戏是否收到输入"));
    assert!(d_unknown.contains("代理近期有心跳"));
    assert!(!d_unknown.contains("游戏已读取代理输入"));
    e.note_proxy_heartbeat(false);
    assert!(e.progress_stop_detail(base).1.contains("心跳检查异常"));

    e.note_pad_delivery(true, Some(true));
    e.note_proxy_heartbeat(false); // Watchdog must not erase the exact receipt.
    let (s_ok, d_ok) = e.progress_stop_detail(base);
    assert!(s_ok.contains("已读取代理输入"));
    assert!(d_ok.contains("焦点偏移"));

    e.note_pad_delivery(false, Some(true));
    e.note_proxy_heartbeat(true); // A heartbeat cannot clear a submit failure.
    let (s_fail, d_fail) = e.progress_stop_detail(base);
    assert!(s_fail.contains("提交失败"));
    assert!(d_fail.contains("手柄输入提交失败"));
}

#[test]
#[ignore = "requires local EFB_CHALLENGE_FRAMES and OCR models"]
fn local_challenge_receipts_confirm_once_over_league_home() {
    use v2_core::config::OcrModelTier;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let samples = std::env::var_os("EFB_CHALLENGE_FRAMES").unwrap();
    let mut errors = 0;
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).unwrap();
        for file in std::env::split_paths(&samples) {
            let (bgra,w,h) = v2_vision::load_image_bgra(&file).unwrap();
            let mut frames = Vec::new();
            if w == 1280 && h == 759 {
                // Remove the 38px window title bar and bottom border.
                frames.push(Frame { bgra: bgra[(38*w*4) as usize..(758*w*4) as usize].to_vec(),
                    w, h: 720, stride: w*4, dbg: "client-area crop".into() });
            }
            frames.push(Frame { bgra, w, h, stride: w * 4, dbg: String::new() });
            for frame in frames {
                let mut e = BotEngine::new(AppConfig::default());
                for s in crate::scenarios::all_scenarios() { e.register(s); }
                assert!(e.set_active("intl"));
                let obs = e.observe_with_quality(&frame, &mut vision, true, Some(false)).unwrap().observation;
                let expected = if obs.contains_joined("挑战失败") { "挑战失败" }
                    else { assert!(obs.contains_joined("挑战已完成")); "挑战已完成" };
                let action = e.tick(&obs);
                println!("{tier:?} {}x{} {:?} {:?} {action:?}", frame.w, frame.h, e.last_page, e.popup.notice_status());
                errors += usize::from(!action.is_confirm() || e.popup.notice_status().map(|n| n.0) != Some(expected)
                    || e.tick(&obs).is_confirm());
                // Reproduce the background LeaguePage from the runtime log.
                let mut e = BotEngine::new(AppConfig::default());
                for s in crate::scenarios::all_scenarios() { e.register(s); }
                assert!(e.set_active("intl"));
                errors += usize::from(!e.review_foreground_notice(&obs, PageKind::LeaguePage, true)
                    .is_some_and(|a| a.is_confirm()));
                errors += usize::from(e.review_foreground_notice(&obs, PageKind::LeaguePage, true)
                    .is_some_and(|a| a.is_confirm()));
            }
        }
    }
    assert_eq!(errors, 0);
}

#[test]
#[ignore = "requires local EFB_SEASON_FRAMES screenshots and OCR models"]
fn local_season_end_over_league_home() {
    use v2_core::config::OcrModelTier;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let paths = std::env::var_os("EFB_SEASON_FRAMES").unwrap();
    let mut checked = 0;
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() }).unwrap();
        for file in std::env::split_paths(&paths) {
            let (bgra,w,h) = v2_vision::load_image_bgra(&file).unwrap();
            let frame = Frame {bgra,w,h,stride:w*4,dbg:String::new()};
            let mut e = BotEngine::new(AppConfig {ocr_tier:tier, ..Default::default()});
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intl"));
            let mut obs = e.observe_with_quality(&frame, &mut vision, true, Some(false)).unwrap().observation;
            obs.detects.clear();
            let action = e.tick(&obs);
            println!("{tier:?} {w}x{h} {action:?} {:?} {:?}",e.popup.notice_status(),obs.popup_buttons);
            assert!(action.is_confirm(), "{:?} {:?}",e.popup.notice_wait(),obs.words);
            assert_eq!(e.popup.notice_status().map(|n|n.0),Some("赛季结束"));
            assert!(!e.tick(&obs).is_confirm());
            checked += 1;
        }
    }
    assert!(checked >= 2);
}

#[test]
fn release_replay_stud_unmodified_public_transaction_frames_use_real_ocr() {
    use v2_core::config::OcrModelTier;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).unwrap();
        for name in ["stud_09_payment.png", "stud_32_skill_confirm.png"] {
            let frame = match_wake_fixture(&format!("stud/{name}"));
            let mut e = test_engine();
            let read = e.observe_with_quality(&frame, &mut vision, true, Some(false)).unwrap();
            assert!(read.fresh_ocr && read.observation.probes.has_pixels);
            assert_eq!(read.observation.probes.stud_transaction_focus, Some(false),
                "{tier:?}/{name}: {:?}", read.observation.words);
        }
    }
}

#[test]
fn stud_buy_on_contract_list_misclassified_as_league_page_never_freezes() {
    let mut cfg = AppConfig::default();
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(crate::scenarios::stud::StudScenario::buy_and_train()));
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.replace_words(vec![
        Word { text: "普通球员".into(), x: 0.1, y: 0.08, w: 0.18, h: 0.04, score: 0.99 },
        Word { text: "筛选".into(), x: 0.72, y: 0.91, w: 0.06, h: 0.04, score: 0.99 },
        Word { text: "排序".into(), x: 0.80, y: 0.91, w: 0.06, h: 0.04, score: 0.99 },
        Word { text: "返回".into(), x: 0.06, y: 0.91, w: 0.06, h: 0.04, score: 0.99 },
    ]);
    assert!(crate::scenarios::stud::owns_buy_menu(&obs));
    let page = FramePage::new(&obs);
    // Simulate Progress already holding input on a misclassified LeaguePage.
    let now = Instant::now();
    e.progress.observe(PageKind::LeaguePage, &obs, now);
    for _ in 0..3 { e.progress.note_press(now); }
    let _ = e.progress.observe(PageKind::LeaguePage, &obs, now + Duration::from_secs(4));
    assert!(e.progress.hold_input());
    // Decision must reset Progress and keep dispatching instead of returning Nothing.
    let action = e.reviewed_decision(&page, true, &mut |_| None);
    assert!(!e.progress.hold_input());
    assert_ne!(action, BotAction::Nothing);
}

#[test]
fn finish_current_worker_request_targets_match_and_handles_late_settlement() {
    let mut cfg = AppConfig {
        dry_run: false,
        ..Default::default()
    };
    cfg.my_league.stop_after_matches = 1;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(e.set_active("intl"));
    assert!(!e.request_finish_current_match_for("stale"));
    e.observe_match_session(PageKind::InMatch, &Observation::default());
    let id = e.current_match_id().unwrap().to_string();
    assert!(!e.request_finish_current_match_for("other-match"));
    e.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
    assert_eq!(e.matches_done(), 1);
    // Archive consumption must not discard the binding for a late click.
    assert!(e.take_finished_match().is_some());
    assert!(e.request_finish_current_match_for(&id));
    assert!(!e.is_stopped(), "finish settling even if the match limit was reached");
    let mut menu = words_obs(&["比赛", "签约", "我的球队"]);
    menu.probes.unlabelled_popup_button = true;
    e.observe_match_session(PageKind::MainMenu, &menu);
    assert!(!e.is_stopped());
    menu.probes.unlabelled_popup_button = false;
    e.observe_match_session(PageKind::MainMenu, &menu);
    assert!(e.finish_current_match_stopped() && e.is_stopped());
    assert!(!e.task_completed());
    assert_eq!(e.matches_done(), 1);
    e.reset_session();
    assert!(!e.request_finish_current_match_for(&id));
}

#[test]
fn finish_current_worker_request_rejects_wrong_match_and_stops_after_clean_boundary() {
    let mut e = BotEngine::new(AppConfig::default());
    e.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
    assert!(e.set_active("intl"));
    e.observe_match_session(PageKind::InMatch, &Observation::default());
    let id = e.current_match_id().unwrap().to_string();
    assert!(!e.request_finish_current_match_for("different-id"));
    e.force_match_started_secs_ago(120);
    e.observe_match_session(PageKind::MainMenu, &Observation::default());
    assert_eq!(e.current_match_id(), None);
    assert!(e.request_finish_current_match_for(&id));
    assert!(e.is_stopped() && e.finish_current_match_stopped());
    assert!(!e.task_completed());
}

#[test]
fn stud_delivery_distinguishes_press_from_read_and_release_failure() {
    use crate::scenario::StudDelivery::*;
    assert_eq!(BotEngine::stud_delivery(false, Some((true, Some(true)))), BlockedBeforePress);
    assert_eq!(BotEngine::stud_delivery(true, None), Unknown);
    assert_eq!(BotEngine::stud_delivery(true, Some((false, None))), Unknown);
    assert_eq!(BotEngine::stud_delivery(true, Some((true, None))), Submitted);
    assert_eq!(BotEngine::stud_delivery(true, Some((true, Some(false)))), Submitted);
    assert_eq!(BotEngine::stud_delivery(true, Some((true, Some(true)))), ProxyRead);
}


// A foreground rating settlement over the dimmed ladder home must override
// the background date/history, even when no exact change phrase is readable.
fn ladder_rating_receipt_fixture(message: Option<&str>, score: &str) -> Observation {
    let word = |text: &str, x, y, w, h| Word { text: text.into(), x, y, w, h, score: 0.99 };
    let mut obs = Observation {
        words: vec![word("组别1", 0.11, 0.04, 0.08, 0.06),
            word("阶段5:2026/12/03 10:00",0.11,0.11,0.18,0.03),
            word("前往比赛",0.10,0.22,0.06,0.04), word("比赛历史",0.08,0.36,0.06,0.03),
            word("排名",0.10,0.62,0.03,0.04), word("Madrid Chamartin B",0.41,0.40,0.17,0.04),
            word(score,0.41,0.48,0.17,0.13), word("OK",0.48,0.75,0.04,0.04)],
        detects: vec![v2_vision::Detect {c:crate::match_brain::CLASS_POPUP_PANEL,s:0.96,x:0.21,y:0.13,w:0.58,h:0.73},
            v2_vision::Detect {c:crate::match_brain::CLASS_BUTTON_FOCUSED,s:0.97,x:0.323,y:0.728,w:0.346,h:0.083}],
        popup_buttons: vec![crate::popup_brain::PopupButton {label:"ok".into(),is_confirm:true,
            center_x:0.5,center_y:0.77,w:0.03,h:0.04,luma:255,accent:0.08}],
        ..Default::default()
    };
    if let Some(message) = message { obs.words.push(word(message, 0.44,0.65,0.12,0.03)); }
    obs.probes.has_pixels = true;
    obs
}

#[test]
fn release_replay_ladder_rating_layout_not_change_wording_owns_page_and_input() {
    for (message,score) in [(Some("实力评分保持不变。"),"1,800"), (Some("+24"),"1,824"),
        (Some("-25"),"1,775"), (Some("分数已更新"),"1820"), (None,"1799")] {
        let obs = ladder_rating_receipt_fixture(message,score);
        let mut engine = test_engine();
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intlladder"));
        assert!(PopupBrain::verified_ladder_rating_layout(&obs), "{message:?}");
        assert_eq!(FramePage::for_scenario(&obs,Some("intlladder")).get(&engine.match_brain),PageKind::HasConfirm);
        assert!(engine.tick(&obs).is_confirm(), "{message:?}");
        assert_eq!(engine.matches_started(),0);
        // A changing score/message is animation of this one notice, not a
        // different receipt or permission to rapidly submit another key.
        let changed = ladder_rating_receipt_fixture(Some("另一种提示"),"1,825");
        assert!(!engine.tick(&changed).is_confirm());
        assert!(!engine.tick(&obs).is_confirm());
    }
}

#[test]
fn release_replay_ladder_rating_layout_rejects_unverified_and_sensitive_controls() {
    let safe = ladder_rating_receipt_fixture(None,"1,800");
    for case in 0..9 {
        let mut obs = safe.clone();
        match case {
            0 => obs.evidence_stale = true,
            1 => obs.probes.pitch_like = true,
            2 => obs.probes.unlabelled_popup_button = true,
            3 => obs.popup_buttons[0].luma = 160,
            4 => { obs.detects.remove(0); },
            5 => { obs.words.retain(|w| !w.text.contains("1,800")); },
            6 => { obs.words.retain(|w| !w.text.contains("组别")); },
            7 => obs.words.push(Word {text:"支付 100 GP".into(),x:0.43,y:0.65,w:0.14,h:0.04,score:0.99}),
            _ => obs.popup_buttons.push(crate::popup_brain::PopupButton {label:"取消".into(),is_confirm:false,
                center_x:0.3,..safe.popup_buttons[0].clone()}),
        }
        assert_eq!(PopupBrain::verified_ladder_rating_layout(&obs), case == 3, "case {case}");
        assert!(!PopupBrain::new().arbitrate_foreground_notice(&obs,true,false,true).is_some_and(|a|a.is_confirm()), "case {case}");
    }
    let mut engine = test_engine();
    for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
    assert!(engine.set_active("intlweekly"));
    assert!(engine.review_foreground_notice(&safe,PageKind::HasConfirm,true).is_none());
}


#[test]
#[ignore = "user-provided original rating receipt; EFB_RATING_SAMPLE"]
fn local_ladder_rating_receipt() {
    let path = std::path::PathBuf::from(std::env::var_os("EFB_RATING_SAMPLE").expect("EFB_RATING_SAMPLE"));
    let (bgra,w,h) = v2_vision::load_image_bgra(&path).unwrap();
    let frame = Frame {bgra,w,h,stride:w*4,dbg:String::new()};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [v2_core::config::OcrModelTier::Tiny,v2_core::config::OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,v2_vision::VisionOptions {tier,..Default::default()}).unwrap();
        assert!(vision.has_ocr() && vision.ocr_tier() == tier && vision.yolo.is_some());
        let mut engine = BotEngine::new(AppConfig {ocr_tier:tier,..Default::default()});
        for scenario in crate::scenarios::all_scenarios() {engine.register(scenario);}
        assert!(engine.set_active("intlladder"));
        let obs = engine.observe(&frame,&mut vision).unwrap();
        assert!(PopupBrain::verified_ladder_rating_layout(&obs),"{tier:?}");
        assert!(engine.tick(&obs).is_confirm(),"{tier:?}");
        assert_eq!(engine.last_page,PageKind::HasConfirm);
        assert_eq!(engine.matches_started(),0);
        assert!(!engine.tick(&obs).is_confirm());
    }
}


#[test]
fn release_replay_ladder_rating_fading_panel_waits_for_the_same_bright_ok() {
    let stable = ladder_rating_receipt_fixture(None,"1,800");
    let mut dim = ladder_rating_receipt_fixture(Some("实力评分提高了20点。"),"1,780");
    dim.popup_buttons[0].luma = 208;
    let mut engine = test_engine();
    for scenario in crate::scenarios::all_scenarios() {engine.register(scenario);}
    assert!(engine.set_active("intlladder"));
    assert!(PopupBrain::verified_ladder_rating_layout(&dim));
    assert!(!engine.tick(&dim).is_confirm());
    assert_eq!(engine.last_page,PageKind::HasConfirm);
    assert!(!engine.tick(&dim).is_confirm());
    assert!(engine.tick(&stable).is_confirm());
    assert!(!engine.tick(&dim).is_confirm());
    assert!(!engine.tick(&stable).is_confirm());
    assert_eq!(engine.matches_started(),0);
}

#[test]
#[ignore = "historical actual rating screenshots; EFB_RATING_HISTORY"]
fn local_ladder_rating_history() {
    let paths: Vec<_> = std::env::split_paths(&std::env::var_os("EFB_RATING_HISTORY").expect("EFB_RATING_HISTORY")).collect();
    assert_eq!(paths.len(),22);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [v2_core::config::OcrModelTier::Tiny,v2_core::config::OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,v2_vision::VisionOptions {tier,..Default::default()}).unwrap();
        assert!(vision.has_ocr() && vision.ocr_tier() == tier && vision.yolo.is_some());
        for (idx,path) in paths.iter().enumerate() {
            let (bgra,w,h) = v2_vision::load_image_bgra(path).unwrap();
            let frame = Frame {bgra,w,h,stride:w*4,dbg:String::new()};
            let mut engine = BotEngine::new(AppConfig {ocr_tier:tier,..Default::default()});
            for scenario in crate::scenarios::all_scenarios() {engine.register(scenario);}
            assert!(engine.set_active("intlladder"));
            let obs = engine.observe(&frame,&mut vision).unwrap();
            assert!(PopupBrain::verified_ladder_rating_layout(&obs),"{tier:?} fixture {}",idx+1);
            let action = engine.tick(&obs);
            assert_eq!(action.is_confirm(),idx!=4,"{tier:?} fixture {} action {action:?}",idx+1);
            assert_eq!(engine.last_page,PageKind::HasConfirm);
            assert_eq!(engine.matches_started(),0);
            assert!(!engine.tick(&obs).is_confirm(),"{tier:?} fixture {} repeated key",idx+1);
        }
    }
}

// The independently reproduced v5.0.1 counterexample: a scenario emits a
// restart and the input gate rejects its capture identity. This is a real
// run_step, with a synthetic frame and a neutral-only pad, never a real game.
struct RestartProbeScenario {
    requested: bool,
    cancelled: Arc<std::sync::atomic::AtomicUsize>,
    failures: Arc<std::sync::atomic::AtomicUsize>,
}
impl Scenario for RestartProbeScenario {
    fn id(&self) -> &'static str { "fake-restart" }
    fn reset(&mut self) { self.requested = false; }
    fn step(&mut self, _: &Observation, _: &AppConfig) -> BotAction {
        self.requested = true;
        BotAction::Wait(0)
    }
    fn take_restart_request(&mut self) -> bool { std::mem::take(&mut self.requested) }
    fn on_restart_cancelled(&mut self) { self.cancelled.fetch_add(1, Ordering::SeqCst); }
    fn on_restarted(&mut self, success: bool) {
        if !success { self.failures.fetch_add(1, Ordering::SeqCst); }
    }
}

#[test]
fn v512_run_step_ladder_commits_only_accepted_key_down() {
    struct Approval(Option<bool>);
    impl Scenario for Approval {
        fn id(&self) -> &'static str { "intlladder" }
        fn reset(&mut self) { self.0 = None; }
        fn step(&mut self, _: &Observation, _: &AppConfig) -> BotAction { BotAction::Nothing }
        fn priority_control(&mut self, _: &Observation, _: &AppConfig) -> Option<BotAction> {
            Some(BotAction::Confirm.with_wait(350))
        }
        fn ladder_approval_pending(&self) -> bool { true }
        fn finish_ladder_approval(&mut self, accepted: bool) { assert!(self.0.replace(accepted).is_none()); }
        fn priority_control_detail(&self) -> &'static str {
            match self.0 { Some(true) => "sent", Some(false) => "blocked", None => "pending" }
        }
    }
    struct Source(bool);
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
            Ok(Some(Frame { w: 1280, h: 720, stride: 5120,
                bgra: vec![124; 1280 * 720 * 4], dbg: String::new() }))
        }
        fn input_target_valid(&self) -> bool { self.0 }
        fn backend_name(&self) -> &'static str { "test" }
        fn recycle(&mut self, _: Vec<u8>) {}
    }
    struct Pad { down: bool, accept: bool, presses: usize }
    impl PadSink for Pad {
        fn publish(&mut self, state: &PadState) {
            self.down = *state != PadState::neutral();
            self.presses += usize::from(self.down);
        }
        fn submission_evidence(&self) -> Option<(bool, Option<bool>)> {
            Some((if self.down { self.accept } else { !self.accept }, Some(false)))
        }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu, v2_vision::VisionOptions {
            tier: v2_core::config::OcrModelTier::Tiny, ..Default::default()
        }).unwrap();
    for (valid, accept, expected) in [(false, true, "blocked"), (true, false, "blocked"), (true, true, "sent")] {
        let mut engine = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
        engine.register(Box::new(Approval(None)));
        let mut pad = Pad { down: false, accept, presses: 0 };
        engine.run_step(&mut Source(valid), &mut vision, &mut pad).unwrap();
        assert_eq!(engine.scenarios[0].priority_control_detail(), expected);
        assert_eq!(pad.presses, usize::from(valid));
    }
}

#[test]
fn rejected_capture_frame_cannot_publish_a_restart_request() {
    struct Source;
    impl Capturer for Source {
        fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
            Ok(Some(Frame { w: 1280, h: 720, stride: 5120,
                bgra: vec![124; 1280 * 720 * 4], dbg: String::new() }))
        }
        fn input_target_valid(&self) -> bool { false }
        fn backend_name(&self) -> &'static str { "test" }
        fn recycle(&mut self, _: Vec<u8>) {}
    }
    struct NeutralPad;
    impl PadSink for NeutralPad {
        fn publish(&mut self, state: &PadState) { assert_eq!(*state, PadState::neutral()); }
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(repo.join("src/EfootballBot/models"),
        v2_vision::Ep::Cpu, v2_vision::VisionOptions {
            tier: v2_core::config::OcrModelTier::Tiny, ..Default::default()
        }).unwrap();
    let cancelled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut engine = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
    engine.register(Box::new(RestartProbeScenario {
        requested: false, cancelled: Arc::clone(&cancelled), failures: Arc::clone(&failures),
    }));
    let action = engine.run_step(&mut Source, &mut vision, &mut NeutralPad).unwrap();
    assert_eq!(action, BotAction::Nothing);
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(failures.load(Ordering::SeqCst), 0);
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(engine.restart_evidence_at(), None);
}

#[test]
fn stale_restart_evidence_is_cancelled_and_fresh_evidence_is_one_shot() {
    let cancelled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut engine = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
    engine.register(Box::new(RestartProbeScenario {
        requested: false, cancelled: Arc::clone(&cancelled), failures: Arc::clone(&failures),
    }));
    let origin = Instant::now();
    let obs = Observation::default();
    let cfg = engine.config().clone();
    let i = engine.active.unwrap();
    engine.scenarios[i].step(&obs, &cfg);
    engine.settle_restart_evidence(origin, origin + Duration::from_millis(5001), true,
        || panic!("stale origin must stop before target inspection"));
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(failures.load(Ordering::SeqCst), 0);

    engine.scenarios[i].step(&obs, &cfg);
    engine.settle_restart_evidence(origin, origin, true, || true);
    assert!(engine.poll_side_channels().restart_requested);
    assert_eq!(engine.restart_evidence_at(), Some(origin));
    assert!(!engine.poll_side_channels().restart_requested);
    engine.capture_rebound();
    assert_eq!(engine.restart_evidence_at(), None);
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(cancelled.load(Ordering::SeqCst), 2);
    assert_eq!(failures.load(Ordering::SeqCst), 0);

    engine.scenarios[i].step(&obs, &cfg);
    engine.settle_restart_evidence(origin, origin, true, || true);
    assert!(engine.poll_side_channels().restart_requested);
    engine.set_paused(true);
    assert_eq!(engine.restart_evidence_at(), None);
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(cancelled.load(Ordering::SeqCst), 3);
    assert_eq!(failures.load(Ordering::SeqCst), 0);

    engine.set_paused(false);
    engine.scenarios[i].step(&obs, &cfg);
    engine.settle_restart_evidence(origin, origin, true, || true);
    engine.restart_evidence_at = Some(Instant::now() - Duration::from_secs(6));
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(cancelled.load(Ordering::SeqCst), 4);

    engine.scenarios[i].step(&obs, &cfg);
    engine.settle_restart_evidence(origin, origin, true, || true);
    engine.finish_current_requested = true;
    assert!(!engine.poll_side_channels().restart_requested);
    assert_eq!(cancelled.load(Ordering::SeqCst), 5);
    assert_eq!(failures.load(Ordering::SeqCst), 0);
}

#[test]
fn navigation_recovers_gpu_overlay_without_discarding_prices() {
    for mode in ["intl", "intlweekly", "intlladder", "intlstud"] {
        for (label, y, titled, allowed) in [
            ("GPU", 0.005, false, true), ("GPU 86°C", 0.005, false, true), ("GPU 86℃", 0.005, false, true),
            ("GPU 100 GP", 0.005, false, false), ("100 GP", 0.4, false, false), ("GPU", 0.4, false, false),
            ("GPU", 0.055, true, true), ("GPU 86°C", 0.055, true, true),
            ("GPU 100 GP", 0.055, true, false), ("100 GP", 0.4, true, false), ("GPU", 0.4, true, false),
        ] {
            let mut hub = promo_hub();
            hub.words.push(Word { text: "返回".into(), x: 0.06, y: 0.92, w: 0.06, h: 0.03, score: 0.99 });
            hub.probes.back_only_footer = true;
            if titled {
                hub.probes.client_y_offset = 39.0 / 759.0;
                hub.probes.client_y_scale = 720.0 / 759.0;
            }
            hub.words.push(Word { text: label.into(), x: 0.52, y, w: 0.085, h: 0.02, score: 0.99 });
            let mut e = r2_engine(mode);
            let first = (0..5).map(|_| e.tick(&hub)).find(|a| a.is_back() || a.is_confirm()
                || matches!(a.inner(), BotAction::DpadRight | BotAction::DpadLeft));
            assert_eq!(first.is_some(), allowed, "{mode} {label} {y}: {first:?}");
            if let Some(a) = first {
                assert_eq!(a.is_back(), mode == "intlstud");
                assert_entry_submitted(&mut e, &hub, a);
            }
        }
    }
}

#[test]
fn navigation_recovers_conflicting_focus_once_without_pressing_or_renewing() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.hub_focus_needs_retry = true;
        for seconds in [0, 13, 13] {
            e.match_entry.elapse(seconds);
            assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        }
        assert_eq!(e.poll_side_channels().logs.iter().filter(|s| s.contains("重新定位一次")).count(), 1);
        e.match_entry.elapse(5);
        e.tick(&hub);
        assert!(e.is_stopped());
    }
}

#[test]
fn v516_rebound_requires_new_focus_without_resetting_navigation() {
    for (mode, slot) in [("intlweekly", 0), ("intlladder", 1), ("intl", 2)] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = Some(slot);
        assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        assert!(e.match_entry.focus.is_some());
        e.match_entry.elapse(19);
        e.capture_rebound();
        assert!(e.match_entry.focus.is_none());
        assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
        assert!(e.last_decision_reason.as_ref().unwrap().detail.contains("连续两帧"));
        e.match_entry.elapse(12);
        assert_eq!(e.tick(&hub), BotAction::Nothing);
        assert!(e.session.faulted);
    }
}

#[test]
fn v516_loading_preserves_entry_until_destination_or_fixed_limit() {
    for (mode, slot) in [("intlweekly", 0), ("intlladder", 1), ("intl", 2)] {
        for real in [false, true] {
            let mut e = r2_engine(mode);
            let mut hub = r2_hub();
            hub.focused_hub_slot = Some(slot);
            assert!((0..6).any(|_| e.tick(&hub).is_confirm()));
            e.match_entry.submitted(Instant::now());
            e.match_entry.elapse(19);
            let mut loader = words_obs(&["加载中"]);
            loader.probes.has_pixels = true;
            loader.probes.corner_loading_spinner = true;
            loader.probes.corner_loading_verified = real;
            assert!(matches!(e.tick(&loader), BotAction::Wait(_)));
            e.match_entry.elapse(2);
            let a = e.tick(&hub);
            if !real {
                assert_eq!(a, BotAction::Nothing);
                assert!(e.session.faulted);
                continue;
            }
            assert!(matches!(a, BotAction::Wait(_)), "{mode}: {a:?}");
            assert!(!e.session.faulted);
            e.capture_rebound();
            e.match_entry.elapse(11);
            assert!(matches!(e.tick(&loader), BotAction::Wait(_)));
            e.match_entry.elapse(4);
            assert_eq!(e.tick(&loader), BotAction::Nothing);
            assert!(e.session.faulted);
        }
    }
}

#[test]
fn v516_pairing_backoff_ends_on_new_page_and_keeps_timeout() {
    let mut e = r2_engine("intlladder");
    let mut search = words_obs(&["配对中", "返回"]);
    search.probes.has_pixels = true;
    assert_eq!(e.tick(&search), BotAction::Wait(200));
    e.match_entry.elapse(4);
    for _ in 0..3 { assert_eq!(e.tick(&search), BotAction::Wait(400)); }
    e.match_entry.elapse(87);
    assert_eq!(e.tick(&search), BotAction::Nothing);
    assert!(e.session.faulted);
    let mut e = r2_engine("intlweekly");
    e.tick(&search);
    e.match_entry.elapse(5);
    assert_eq!(e.tick(&search), BotAction::Wait(400));
    assert!((0..5).any(|_| e.tick(&r2_hub()).is_confirm()));
}

#[test]
fn v516_pairing_with_verified_loading_keeps_original_timeout() {
    for (mode, slot) in [("intlweekly", 0), ("intlladder", 1), ("intl", 2)] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = Some(slot);
        assert!((0..6).any(|_| e.tick(&hub).is_confirm()));
        e.match_entry.submitted(Instant::now());

        let mut pairing = words_obs(&["配对中", "返回"]);
        pairing.probes.has_pixels = true;
        pairing.probes.corner_loading_verified = true;
        assert!(matches!(e.tick(&pairing), BotAction::Wait(_)));
        e.match_entry.elapse(36);
        assert!(matches!(e.tick(&pairing), BotAction::Wait(_)), "{mode} real pairing must not stop at entry timeout");
        assert!(!e.is_stopped());

        // A temporary missed OCR word must neither clear nor renew the search timer.
        let mut loader = words_obs(&["加载中"]);
        loader.probes.has_pixels = true;
        loader.probes.corner_loading_verified = true;
        e.match_entry.elapse(52);
        assert!(matches!(e.tick(&loader), BotAction::Wait(_)));
        assert!(!e.is_stopped());
        e.match_entry.elapse(3);
        assert_eq!(e.tick(&pairing), BotAction::Nothing);
        assert!(e.session.faulted);
    }
}

#[test]
fn v516_missing_title_recovers_once_on_a_real_hub() {
    let mut e = r2_engine("intlweekly");
    let mut hub = r2_hub();
    hub.focused_hub_slot = Some(1);
    hub.words[2].text = String::new();
    assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
    e.match_entry.elapse(13);
    for _ in 0..3 { assert!(matches!(e.tick(&hub), BotAction::Wait(_))); }
    assert_eq!(e.poll_side_channels().logs.iter().filter(|s| s.contains("重新定位一次")).count(), 1);
    assert!((0..6).any(|_| e.tick(&r2_hub()).is_confirm()));
}

#[test]
fn v516_late_destination_after_verified_loading_can_still_advance() {
    for age in [25, 34] {
        for (mode, slot) in [("intlweekly", 0), ("intlladder", 1), ("intl", 2)] {
            let mut e = r2_engine(mode);
            let mut hub = r2_hub();
            hub.focused_hub_slot = Some(slot);
            assert!((0..6).any(|_| e.tick(&hub).is_confirm()));
            e.match_entry.submitted(Instant::now());
            let mut loading = hub.clone();
            loading.probes.corner_loading_verified = true;
            e.match_entry.elapse(18);
            assert!(matches!(e.tick(&loading), BotAction::Wait(_)));
            e.capture_rebound();
            e.match_entry.elapse(age - 18);
            assert!(matches!(e.tick(&hub), BotAction::Wait(_)));
            let mut pairing = words_obs(&["配对中", "返回"]);
            pairing.probes.has_pixels = true;
            assert_eq!(e.tick(&pairing), BotAction::Wait(200));
            e.match_entry.elapse(4);
            assert_eq!(e.tick(&pairing), BotAction::Wait(400));
            assert!(!e.is_stopped(), "{mode} {age}");
        }
    }
}

#[test]
fn v516_reconnected_matches_retire_pairing_at_each_confirmed_start() {
    for mode in ["intlweekly", "intlladder", "intl"] {
        let mut e = r2_engine(mode);
        let mut pairing = words_obs(&["配对中", "返回"]);
        pairing.probes.has_pixels = true;
        let mut previous = None;
        for game in 1..=6 {
            assert_eq!(e.tick(&pairing), BotAction::Wait(200));
            e.match_entry.elapse(85);
            e.capture_rebound();
            assert_eq!(e.tick(&pairing), BotAction::Wait(400));
            // Match accounting runs before navigation and can short-circuit it.
            e.observe_match_session(PageKind::InMatch, &Observation::default());
            assert!(e.match_active());
            let id = e.current_match_id().unwrap().to_owned();
            assert_ne!(previous.as_ref(), Some(&id));
            e.capture_rebound();
            e.match_entry.elapse(100);
            e.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
            e.observe_match_session(PageKind::FullTime, &words_obs(&["全场比赛结束"]));
            assert_eq!(e.matches_done(), game);
            assert_eq!(e.take_finished_match().unwrap().match_id, id);
            assert!(e.take_finished_match().is_none());
            previous = Some(id);
            e.observe_match_session(PageKind::MainMenu, &Observation::default());
            e.observe_match_session(PageKind::InMatch, &Observation::default());
            assert!(!e.match_active(), "cooldown must reject a leftover pitch frame");
            e.match_last_end_at = Some(Instant::now() - MATCH_RESTART_COOLDOWN);
            assert!(!e.is_stopped(), "{mode} {game}");
        }
    }
}

#[test]
fn v516_late_hub_receipt_releases_original_input_after_reconnect() {
    for (mode, slot, target) in [
        ("intlweekly", 0, vec!["对阵AI", "对阵玩家", "活动列表"]),
        ("intlladder", 1, vec!["前往比赛", "组别分布"]),
        ("intl", 2, vec!["前往比赛", "比赛记录", "赛程表", "赛季纪录"]),
    ] {
        let mut e = r2_engine(mode);
        let mut hub = r2_hub();
        hub.focused_hub_slot = Some(slot);
        assert!((0..6).any(|_| e.tick(&hub).is_confirm()));
        e.match_entry.submitted(Instant::now());
        let mut receipt = words_obs(&target);
        receipt.probes.has_pixels = true;
        receipt.probes.corner_loading_verified = true;
        e.match_entry.elapse(16);
        assert!(matches!(e.tick(&receipt), BotAction::Wait(_)));
        e.capture_rebound();
        e.match_entry.elapse(17);
        assert!(matches!(e.tick(&receipt), BotAction::Wait(_)));
        assert!(e.match_entry.blocks_retry(&BotAction::Back));
        receipt.probes.corner_loading_verified = false;
        e.match_entry.elapse(1);
        e.tick(&receipt);
        assert!(!e.match_entry.blocks_retry(&BotAction::Back), "{mode} {:?}", e.last_decision_reason);
        assert!(!e.is_stopped(), "{mode}");
    }
}

// Reconstructed from diagnostic fields, not a private frame or a full OCR dump.
fn split_standings() -> Observation {
    let mut o = Observation::default();
    o.probes.has_pixels = true;
    o.probes.blue_advance_button = true;
    o.probes.corner_loading_spinner = true;
    o.detects = vec![
        Detect { c: 1, s: 0.5195, x: 0.78145, y: 0.90166, w: 0.18398, h: 0.06406 },
        Detect { c: 5, s: 0.62, x: 0.1, y: 0.1, w: 0.8, h: 0.7 },
    ];
    o.replace_words([
        ("排名", 0.09), ("球队", 0.32), ("场数", 0.53), ("胜", 0.59), ("平", 0.64),
        ("负", 0.68), ("得", 0.72), ("失", 0.76), ("净胜球", 0.82), ("积分", 0.88),
        ("下-", 0.835), ("步", 0.868), ("2", 0.95),
    ].into_iter().enumerate().map(|(i, (text, x))| crate::Word {
        text: text.into(), x, y: if i < 10 { 0.18 } else { 0.92 },
        w: if i == 10 { 0.03 } else { 0.018 }, h: 0.03, score: 0.96,
    }).collect());
    o
}

#[test]
fn audit516_split_standings_routes_and_handoff() {
    let o = split_standings();
    let mut e = r2_engine("intl");
    assert_eq!(e.match_brain.classify(&o), PageKind::HasConfirm);
    assert_eq!(crate::scenarios::classify_menu(&o), crate::scenarios::MenuScreen::HasConfirm);
    let action = e.tick(&o);
    assert!(action.is_confirm(), "{action:?}");
    assert_entry_submitted(&mut e, &o, BotAction::Confirm);
    assert!(!e.tick(&o).is_confirm());
    for next in ["intlladder", "intlweekly", "intlstudtrain"] {
        let mut e = r2_engine("intl");
        e.queue_return = Some(queue_return::QueueReturn::for_chain("intl".into(), next.into()));
        assert!(e.tick(&o).is_confirm(), "{next}");
        assert!(!e.tick(&o).is_confirm());
        assert_eq!(e.active_scenario_id(), Some("intl"));
    }
}

#[test]
fn audit516_split_standings_vetoes() {
    for variant in 0..10 {
        let mut o = split_standings();
        match variant {
            0 => o.probes.corner_loading_verified = true,
            1 => o.evidence_stale = true,
            2 => o.probes.dialog_panel_on_black = true,
            3 => o.probes.unlabelled_popup_button = true,
            4..=7 => {
                let text = ["支付", "取消", "返回", "购买"][variant - 4];
                o = o.with_additional_words([crate::Word {
                    text: text.into(), x: 0.08, y: 0.92, w: 0.06, h: 0.03, score: 0.99,
                }]);
            }
            8 => o.words[11].y = 0.86,
            _ => o.words[11].x = 0.965,
        }
        for queue in [false, true] {
            let mut e = r2_engine("intl");
            if queue {
                e.queue_return = Some(queue_return::QueueReturn::for_chain("intl".into(), "intlweekly".into()));
            }
            for _ in 0..12 {
                let a = e.tick(&o);
                assert!(!a.is_confirm() && !a.is_back(), "{variant} queue={queue}: {a:?}");
            }
        }
    }
}

fn login_sample(controller: bool) -> Observation {
    let mut o = Observation::default();
    o.probes.has_pixels = true;
    o.probes.not_logged_in_focus = crate::probes::LoginButtonFocus::Login;
    let words = if controller {
        vec!["添加控制器", "指令配置", "主场", "客场", "返回", "下-", "步"]
    } else {
        vec!["未登录", "请检查你的网络环境并登录游戏。", "登录", "退出游戏", "友谊赛"]
    };
    o.replace_words(words.into_iter().enumerate().map(|(i, s)| crate::Word {
        text: s.into(), x: 0.1 + i as f32 * 0.12, y: 0.55, w: 0.08, h: 0.03, score: 0.99,
    }).collect());
    o
}

#[test]
fn audit516_login_only_counts_submitted_round_trips() {
    for mode in ["intl", "intlweekly", "intlladder"] {
        let mut e = r2_engine(mode);
        let login = login_sample(false);
        let controller = login_sample(true);
        for _ in 0..5 {
            assert!(e.tick(&login).is_confirm());
        }
        for _ in 0..3 {
            assert!(e.tick(&login).is_confirm());
            assert_entry_submitted(&mut e, &login, BotAction::Confirm);
            assert!(e.tick(&controller).is_back());
            assert_entry_submitted(&mut e, &controller, BotAction::Back);
            assert!(!e.tick(&controller).is_back());
        }
        assert_eq!(e.tick(&login), BotAction::Nothing);
        assert!(e.session.stopped && !e.session.task_completed);
        assert!(e.session.stop_note.as_deref().unwrap().contains("控制器"));
    }
}

#[test]
fn audit516_login_never_queues_blind_confirm() {
    use crate::probes::LoginButtonFocus;
    let mut e = r2_engine("intl");
    let mut o = login_sample(false);
    o.probes.not_logged_in_focus = LoginButtonFocus::ExitGame;
    assert_eq!(e.tick(&o).inner(), &BotAction::DpadUp);
    o.probes.not_logged_in_focus = LoginButtonFocus::None;
    for _ in 0..5 { assert!(!e.tick(&o).is_confirm()); }
    o.probes.not_logged_in_focus = LoginButtonFocus::Login;
    o.evidence_stale = true;
    assert!(!e.tick(&o).is_confirm());
    o.evidence_stale = false;
    assert!(e.tick(&o).is_confirm());
}

#[test]
fn audit516_login_verified_destination_and_outage() {
    let mut e = r2_engine("intl");
    let login = login_sample(false);
    let controller = login_sample(true);
    for attempt in 0..4 {
        let a = e.tick(&login);
        assert!(a.is_confirm(), "{attempt}: {a:?} {:?} {:?}", e.decision_code(), e.session.stop_note);
        assert_entry_submitted(&mut e, &login, BotAction::Confirm);
        assert!(e.tick(&controller).is_back());
        assert_entry_submitted(&mut e, &controller, BotAction::Back);
        let a = e.tick(&r2_hub());
        assert_eq!(e.last_page, PageKind::MatchHub, "{a:?} {:?}", e.decision_code());
        assert!(!e.session.stopped);
    }
    let offline = login.with_additional_words([crate::Word {
        text: "无法连接到服务器".into(), x: 0.35, y: 0.45, w: 0.30, h: 0.04, score: 0.98,
    }]);
    assert!(outage_watch::OutageWatch::classify(PageKind::NotLoggedIn, &offline).is_some());
    assert!(outage_watch::OutageWatch::classify(PageKind::NotLoggedIn, &login).is_none());
}

#[test]
fn audit516_ratings_require_focus_and_two_columns() {
    let mut o = Observation::default();
    o.probes.has_pixels = true;
    o.detects.push(Detect { c: 6, s: 0.88, x: 0.037, y: 0.06, w: 0.20, h: 0.39 });
    let word = |text: &str, x, y| crate::Word {
        text: text.into(), x, y, w: 0.018, h: 0.026, score: 0.99,
    };
    let mut words = vec![word("步", 0.138, 0.274), word("下", 0.112, 0.273), word("球員评价", 0.60, 0.29)];
    for y in [0.35, 0.42, 0.49, 0.58] {
        words.extend([word("6.0", 0.53, y), word("5.5", 0.89, y)]);
    }
    o.replace_words(words);
    for mode in ["intl", "intlweekly", "intlladder"] {
        let mut e = r2_engine(mode);
        assert!(e.tick(&o).is_confirm(), "{mode}");
        assert_eq!(e.last_page, PageKind::FullTime);
        for label in ["取消", "支付", "购买", "返回"] {
            let guarded = o.with_additional_words([word(label, 0.1, 0.92)]);
            assert!(!r2_engine(mode).tick(&guarded).is_confirm());
        }
        let mut blocked = o.clone();
        blocked.probes.corner_loading_verified = true;
        assert!(!r2_engine(mode).tick(&blocked).is_confirm());
    }
    let mut incomplete = o.clone();
    incomplete.words.retain(|w| w.x < 0.8);
    assert!(!crate::screen_predicates::is_full_time_header(&incomplete));
    o.detects[0].y = 0.50;
    assert!(!crate::screen_predicates::is_full_time_header(&o));
}
