//! M3 边信道单测：`Scenario` trait 钩子 → `BotEngine::poll_side_channels` → 停机 /
//! 接力 / 重启回调，以及 `note_match_done` 后的场次停止判定。
//!
//! 离线测试，不碰真机/手柄/捕获。重启回调只断言“按失败回调”，真重启是
//! Windows 进程操作、v2 尚未接入（见 `BotEngine::poll_side_channels` 文档）。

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
}

impl Stub {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            stop: false,
            handoff: None,
            restart: false,
            restarted_with: Arc::new(Mutex::new(None)),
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
}

fn engine() -> BotEngine {
    BotEngine::new(AppConfig::default())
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
fn poll_side_channels_restart_request_calls_back_with_failure() {
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.restart = true;
    let restarted_with = Arc::clone(&stub.restarted_with);
    e.register(Box::new(stub));
    let out = e.poll_side_channels();
    assert!(out.restart_requested);
    assert_eq!(*restarted_with.lock().unwrap(), Some(false));
    assert!(!e.is_stopped());
}

#[test]
fn poll_side_channels_stop_wins_over_handoff_and_restart() {
    let mut e = engine();
    let mut stub = Stub::new("a");
    stub.stop = true;
    stub.handoff = Some("b".to_string());
    stub.restart = true;
    let restarted_with = Arc::clone(&stub.restarted_with);
    e.register(Box::new(stub));
    e.register(Box::new(Stub::new("b")));
    let out = e.poll_side_channels();
    assert!(out.stop_requested);
    assert!(e.is_stopped());
    // 停机优先：不切场景、不回调重启（信号本轮已被取走，但会话已结束，无动作）。
    assert_eq!(e.active_scenario_id(), Some("a"));
    assert_eq!(*restarted_with.lock().unwrap(), None);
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
