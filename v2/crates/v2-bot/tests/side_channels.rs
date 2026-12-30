//! M3 边信道单测：`Scenario` trait 钩子 → `BotEngine::poll_side_channels` → 停机 /
//! 接力 / 重启回调，以及 `note_match_done` 后的场次停止判定。
//!
//! 离线测试，不碰真机/手柄/捕获。真重启是 Windows 进程操作、v2 尚未接入：
//! 重启请求只被消费并上报（`restart_requested`），不产生失败回调
//!（旧实现恒调 `on_restarted(false)`，每场烧掉 OnlyKeyMatches 一次熔断额度，B5）。
//! 有接力时接力优先，停机信号属于旧场景、本轮丢弃（B2）。

use std::sync::{Arc, Mutex};

use v2_bot::engine::BotEngine;
use v2_bot::scenarios::{AiLadderScenario, WeeklyScenario};
use v2_bot::{BotAction, Observation, Scenario};
use v2_core::AppConfig;

/// 可编程的桩场景：边信道信号由测试预设，`on_restarted` 的回调值记下来断言。
struct Stub {
    id: &'static str,
    stop: bool,
    handoff: Option<String>,
    restart: bool,
    restarted_with: Arc<Mutex<Option<bool>>>,
    started: Arc<Mutex<bool>>,
    ended: Arc<Mutex<bool>>,
}

impl Stub {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            stop: false,
            handoff: None,
            restart: false,
            restarted_with: Arc::new(Mutex::new(None)),
            started: Arc::new(Mutex::new(false)),
            ended: Arc::new(Mutex::new(false)),
        }
    }
}

impl Scenario for Stub {
    fn id(&self) -> &'static str {
        self.id
    }

    fn reset(&mut self) {}

    fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
        BotAction::Nothing
    }

    fn should_stop(&self) -> bool {
        self.stop
    }

    fn take_handoff(&mut self) -> Option<String> {
        self.handoff.take()
    }

    fn take_restart_request(&mut self) -> bool {
        let r = self.restart;
        self.restart = false;
        r
    }

    fn on_restarted(&mut self, success: bool) {
        *self.restarted_with.lock().unwrap() = Some(success);
    }

    fn on_match_started(&mut self) {
        *self.started.lock().unwrap() = true;
    }

    fn on_match_ended(&mut self, _cfg: &AppConfig) {
        *self.ended.lock().unwrap() = true;
    }

    fn is_at_menu(&self, obs: &Observation) -> bool {
        obs.words.iter().any(|w| w.text.contains("前往比赛"))
    }
}

fn engine() -> BotEngine {
    BotEngine::new(AppConfig::default())
}

/// 词块（中心坐标）。
fn w(text: &str, cx: f32, cy: f32) -> v2_bot::Word {
    v2_bot::Word {
        text: text.to_string(),
        x: cx - 0.05,
        y: cy - 0.015,
        w: 0.1,
        h: 0.03,
        score: 0.9,
    }
}

fn obs(words: Vec<v2_bot::Word>) -> Observation {
    Observation {
        words,
        ..Default::default()
    }
}

/// 比赛内画面：左上比分框时钟 + 队名缩写。
fn in_match_obs() -> Observation {
    obs(vec![
        w("12:34", 0.15, 0.08),
        w("RMA", 0.08, 0.08),
        w("BAR", 0.30, 0.08),
    ])
}

/// 全场结束画面：左上「全场」+ 右下「下一步」。
fn full_time_obs() -> Observation {
    obs(vec![w("全场", 0.62, 0.074), w("下一步", 0.86, 0.92)])
}

/// 联赛主页（真主页）：带「前往比赛」。
fn league_home_obs() -> Observation {
    obs(vec![w("我的联赛", 0.30, 0.20), w("前往比赛", 0.50, 0.85)])
}

/// 非终场、非菜单的普通帧（加载中）。
fn plain_obs() -> Observation {
    obs(vec![w("加载中", 0.50, 0.50), w("请稍候", 0.50, 0.60)])
}

#[test]
fn poll_side_channels_stop_request_stops_engine() {
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.stop = true;
    e.register(Box::new(stub));
    let out = e.poll_side_channels();
    assert!(out.stop_requested);
    assert!(e.is_stopped());
    assert!(out.handoff_switched.is_none());
    assert!(!out.restart_requested);
}

#[test]
fn poll_side_channels_handoff_switches_registered_scenario() {
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.handoff = Some("b".to_string());
    e.register(Box::new(stub));
    e.register(Box::new(Stub::new("b")));
    assert_eq!(e.active_scenario_id(), Some("a"));
    let out = e.poll_side_channels();
    assert_eq!(out.handoff_switched.as_deref(), Some("b"));
    assert_eq!(e.active_scenario_id(), Some("b"));
    assert!(!e.is_stopped());
}

#[test]
fn poll_side_channels_handoff_to_unknown_id_does_not_crash() {
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.handoff = Some("nope".to_string());
    e.register(Box::new(stub));
    let out = e.poll_side_channels();
    assert_eq!(out.handoff_unknown.as_deref(), Some("nope"));
    assert!(out.handoff_switched.is_none());
    assert_eq!(e.active_scenario_id(), Some("a"));
    assert!(!e.is_stopped());
}

#[test]
fn poll_side_channels_restart_request_is_consumed_without_failure_callback() {
    // B5：真重启未接入时，重启请求只被消费并上报，绝不调 `on_restarted(false)`
    // 冒充失败（旧实现每场烧掉 OnlyKeyMatches 一次熔断额度）。
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.restart = true;
    let restarted_with = Arc::clone(&stub.restarted_with);
    e.register(Box::new(stub));
    let out = e.poll_side_channels();
    assert!(out.restart_requested);
    assert_eq!(*restarted_with.lock().unwrap(), None);
    assert!(!e.is_stopped());
}

#[test]
fn poll_side_channels_handoff_wins_over_stop_and_restart() {
    // B2：有接力时接力优先——切到新场景，本轮停机信号属于旧场景、丢弃；
    // 重启请求也被消费掉，不产生失败回调。
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.stop = true;
    stub.handoff = Some("b".to_string());
    stub.restart = true;
    let restarted_with = Arc::clone(&stub.restarted_with);
    e.register(Box::new(stub));
    e.register(Box::new(Stub::new("b")));
    let out = e.poll_side_channels();
    assert_eq!(out.handoff_switched.as_deref(), Some("b"));
    assert_eq!(e.active_scenario_id(), Some("b"));
    assert!(!out.stop_requested);
    assert!(!out.restart_requested);
    assert!(!e.is_stopped());
    assert_eq!(*restarted_with.lock().unwrap(), None);
}

#[test]
fn poll_side_channels_unknown_handoff_falls_through_to_stop() {
    // 接力目标未注册：记 `handoff_unknown`，继续处理停机信号（不停在原地）。
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.stop = true;
    stub.handoff = Some("nope".to_string());
    e.register(Box::new(stub));
    let out = e.poll_side_channels();
    assert_eq!(out.handoff_unknown.as_deref(), Some("nope"));
    assert!(out.handoff_switched.is_none());
    assert!(out.stop_requested);
    assert!(e.is_stopped());
    assert_eq!(e.active_scenario_id(), Some("a"));
}

#[test]
fn note_match_done_triggers_match_stop_threshold() {
    // 周活动：StopAfterMatches=2，打满 2 场后引擎直接停机。
    let mut cfg = AppConfig::default();
    cfg.weekly.stop_after_matches = 2;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(WeeklyScenario::new()));
    e.note_match_done(false);
    assert!(!e.is_stopped());
    e.note_match_done(false);
    assert!(e.is_stopped());
    assert_eq!(e.matches_done(), 2);
}

#[test]
fn note_match_done_triggers_key_match_stop_threshold() {
    // 我的联赛：StopAfterKeyMatches=1，打满 1 场关键比赛后停机；
    // 普通比赛不触发。
    let mut cfg = AppConfig::default();
    cfg.my_league.stop_after_key_matches = 1;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(v2_bot::scenarios::MyLeagueScenario::new()));
    e.note_match_done(false);
    assert!(!e.is_stopped());
    e.note_match_done(true);
    assert!(e.is_stopped());
    assert_eq!(e.key_matches(), 1);
}

#[test]
fn note_match_done_without_threshold_keeps_running() {
    // 无场次上限时，note_match_done 只记账不停机（M2 回归：记账单测同款）。
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_after_matches = 0;
    let mut e = BotEngine::new(cfg);
    e.register(Box::new(AiLadderScenario::new()));
    e.note_match_done(false);
    e.note_match_done(true);
    assert!(!e.is_stopped());
    assert_eq!(e.matches_done(), 2);
    assert_eq!(e.key_matches(), 1);
}

// ---- B3：终场转移检测（tick → 会话跟踪 → 记账 + on_match_ended）----

#[test]
fn tick_full_time_ends_match_and_counts() {
    // InMatch → FullTime：会话关闭、记账 1 场、调场景 `on_match_ended`。
    let mut e = engine();
    let stub = Stub::new("a");
    let started = Arc::clone(&stub.started);
    let ended = Arc::clone(&stub.ended);
    e.register(Box::new(stub));
    e.tick(&in_match_obs());
    assert!(e.match_active());
    assert!(*started.lock().unwrap());
    e.tick(&full_time_obs());
    assert!(!e.match_active());
    assert_eq!(e.matches_done(), 1);
    assert!(*ended.lock().unwrap());
}

#[test]
fn tick_menu_close_before_60s_does_not_count() {
    // 开赛 10 秒就回到联赛主页：C# `MenuCloseMinDuration` 60s 兜底——
    // 进球庆祝 CG 误判成主页也不能关场，会话保持、场次不计。
    let mut e = engine();
    e.register(Box::new(Stub::new("a")));
    e.tick(&in_match_obs());
    e.force_match_started_secs_ago(10);
    e.tick(&league_home_obs());
    assert!(e.match_active());
    assert_eq!(e.matches_done(), 0);
}

#[test]
fn tick_menu_close_after_60s_counts() {
    // 开赛 70 秒后回到联赛主页：可信关场，记账 1 场、调 `on_match_ended`。
    let mut e = engine();
    let stub = Stub::new("a");
    let ended = Arc::clone(&stub.ended);
    e.register(Box::new(stub));
    e.tick(&in_match_obs());
    e.force_match_started_secs_ago(70);
    e.tick(&league_home_obs());
    assert!(!e.match_active());
    assert_eq!(e.matches_done(), 1);
    assert!(*ended.lock().unwrap());
}

#[test]
fn tick_timeout_after_5min_without_match_feature_does_not_count() {
    // 6 分钟没见比赛特征（非终场、非菜单的普通帧）：超时只关会话，
    // 不计场次、不调 `on_match_ended`（C# `EndedTrusted=false` 同款）。
    let mut e = engine();
    let stub = Stub::new("a");
    let ended = Arc::clone(&stub.ended);
    e.register(Box::new(stub));
    e.tick(&in_match_obs());
    e.force_match_started_secs_ago(6 * 60);
    e.tick(&plain_obs());
    assert!(!e.match_active());
    assert_eq!(e.matches_done(), 0);
    assert!(!*ended.lock().unwrap());
}
