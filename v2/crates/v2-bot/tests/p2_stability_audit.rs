use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, Instant};
use v2_bot::engine::BotEngine;
use v2_bot::home_guide::{ReturnToHomeGuide, MAX_TOTAL_ESCAPE_ATTEMPTS};
use v2_bot::match_brain::{MatchBrain, PageKind};
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::AppConfig;
use v2_input::{PadSink, PadState};

fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word { text: text.to_string(), x, y, w, h, score: 0.96 }
}

#[derive(Default)]
struct RecordingPad {
    heartbeats: Vec<Instant>,
    published: Vec<PadState>,
}

impl PadSink for RecordingPad {
    fn publish(&mut self, state: &PadState) {
        self.published.push(*state);
    }

    fn heartbeat(&mut self, _now_ms: u64) {
        self.heartbeats.push(Instant::now());
    }

    fn panic_release(&mut self) {}
}

#[test]
fn wait_and_wait_after_refresh_pad_heartbeat_without_blocking_stop() {
    let mut engine = BotEngine::new(AppConfig::default());
    let mut pad = RecordingPad::default();
    engine.execute(BotAction::Wait(650), &mut pad);
    assert!(
        pad.heartbeats.len() >= 3,
        "expected >=3 heartbeats during 650ms neutral wait, got {}",
        pad.heartbeats.len()
    );
    for pair in pad.heartbeats.windows(2) {
        assert!(
            pair[1].duration_since(pair[0]) <= Duration::from_millis(300),
            "heartbeat gap too large: {:?}",
            pair[1].duration_since(pair[0])
        );
    }
    assert!(pad.published.iter().all(|s| *s == PadState::neutral()));

    // Stop flag interrupts immediately without refreshing more heartbeats.
    let stop = Arc::new(AtomicBool::new(true));
    engine.set_stop_flag(stop);
    let mut stopped_pad = RecordingPad::default();
    let started = Instant::now();
    engine.execute(BotAction::Wait(2500), &mut stopped_pad);
    assert!(started.elapsed() < Duration::from_millis(200));
}

#[test]
fn home_guide_never_fires_blind_back_on_unknown_frame_and_caps_total_budget() {
    let mut g = ReturnToHomeGuide::new();
    // Single residual frame fires Back.
    assert!(matches!(
        g.step(false, false, true, false, false),
        Some(BotAction::WaitAfter(ref inner, _)) if **inner == BotAction::Back
    ));
    // Next unknown/fade frame has NO other-module evidence: must clear guiding and return None!
    assert_eq!(g.step(false, false, false, false, false), None);
    assert!(!g.is_guiding());

    // Persistent other-module loop caps at MAX_TOTAL_ESCAPE_ATTEMPTS instead of resurrecting forever.
    let mut g2 = ReturnToHomeGuide::new();
    let mut backs = 0u32;
    for _ in 0..30 {
        if let Some(BotAction::WaitAfter(inner, _)) = g2.step(false, false, true, false, false) {
            if *inner == BotAction::Back {
                backs += 1;
            }
        }
    }
    assert_eq!(backs, MAX_TOTAL_ESCAPE_ATTEMPTS);
    assert!(!g2.is_guiding());
}

#[test]
fn match_brain_clears_settlement_chain_on_division_home_and_new_match_start() {
    let mut brain = MatchBrain::new();
    let full_time = Observation {
        words: vec![word("全场", 0.45, 0.10, 0.10, 0.05), word("下一步", 0.85, 0.90, 0.10, 0.04)],
        ..Default::default()
    };
    brain.observe_page(PageKind::FullTime, &full_time);
    assert!(brain.in_settlement_chain());

    // Genuine settlement receipt keeps chain alive.
    let rating = Observation {
        words: vec![word("实力评分", 0.45, 0.25, 0.12, 0.04), word("OK", 0.47, 0.78, 0.06, 0.04)],
        ..Default::default()
    };
    brain.observe_page(PageKind::HasConfirm, &rating);
    assert!(brain.in_settlement_chain());

    // Returning to AI Ladder DivisionHome (even classified as Unknown) clears chain.
    let div_home = Observation {
        words: vec![
            word("前往比赛", 0.12, 0.28, 0.12, 0.04),
            word("当前积分", 0.18, 0.45, 0.12, 0.04),
        ],
        ..Default::default()
    };
    brain.observe_page(PageKind::Unknown, &div_home);
    assert!(!brain.in_settlement_chain());

    // Also cleared directly on MatchStartPage.
    brain.observe_page(PageKind::FullTime, &full_time);
    assert!(brain.in_settlement_chain());
    // HUD-less InMatch frame MUST NOT clear settlement chain prematurely.
    let hudless_in_match = Observation {
        words: vec![word("动画", 0.45, 0.50, 0.10, 0.04)],
        ..Default::default()
    };
    brain.observe_page(PageKind::InMatch, &hudless_in_match);
    assert!(brain.in_settlement_chain());
    // Modal-covered DivisionHome MUST NOT clear settlement chain prematurely.
    let modal_div_home = Observation {
        words: vec![
            word("前往比赛", 0.12, 0.28, 0.12, 0.04),
            word("当前积分", 0.18, 0.45, 0.12, 0.04),
            word("OK", 0.47, 0.78, 0.06, 0.04),
        ],
        ..Default::default()
    };
    brain.observe_page(PageKind::Unknown, &modal_div_home);
    assert!(brain.in_settlement_chain());

    let match_start = Observation {
        words: vec![word("下一步", 0.85, 0.90, 0.10, 0.04)],
        ..Default::default()
    };
    brain.observe_page(PageKind::MatchStartPage, &match_start);
    assert!(!brain.in_settlement_chain());
}

#[test]
fn opponent_preview_does_not_fire_back_in_weekly_or_my_league() {
    let cfg = AppConfig::default();
    let mut dim_preview = Observation {
        words: vec![
            word("对手", 0.06, 0.08, 0.08, 0.04),
            word("整体实力:3336", 0.16, 0.27, 0.16, 0.04),
            word("值得关注的球员", 0.06, 0.40, 0.18, 0.04),
        ],
        ..Default::default()
    };
    dim_preview.probes.has_pixels = true;
    dim_preview.probes.blue_advance_button = false;

    let mut weekly = v2_bot::scenarios::WeeklyScenario::new();
    let mut league = v2_bot::scenarios::MyLeagueScenario::new();
    assert!(!weekly.step(&dim_preview, &cfg).is_back());
    assert!(!league.step(&dim_preview, &cfg).is_back());
}

#[test]
fn progress_and_reward_track_gates_handle_noise_and_unsubmitted_rollback() {
    // Non-menu OCR overlay noise test is covered inside engine::progress::tests;
    // here verify engine-level RewardTrack submission rollback doesn't burn retries.
    let mut eng = BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
    for s in v2_bot::scenarios::all_scenarios() {
        eng.register(s);
    }
    assert!(eng.set_active("intl"));
    assert_eq!(eng.active_scenario_id(), Some("intl"));

    // Exercise the concrete Scenario contract that the engine completes after
    // inspecting its pad receipt. Reject more than the 3-press budget: every
    // pre-press cancellation must restore both attempt count and cooldown.
    let cfg = AppConfig::default();
    let mut weekly = v2_bot::scenarios::WeeklyScenario::new();
    let mut reward = Observation {
        words: vec![
            word("奖励", 0.76, 0.06, 0.08, 0.04),
            word("下一步", 0.85, 0.91, 0.08, 0.04),
        ],
        ..Default::default()
    };
    reward.probes.has_pixels = true;
    for _ in 0..6 {
        assert_eq!(weekly.step(&reward, &cfg), BotAction::Confirm);
        assert!(weekly.reward_track_confirm_pending());
        weekly.finish_reward_track_confirm(false);
        assert!(!weekly.reward_track_confirm_pending());
        assert!(!weekly.should_stop());
    }
    // Recovery permits one new confirmation immediately, but a submitted
    // press with no observed page transition must not reopen its reservation.
    assert_eq!(weekly.step(&reward, &cfg), BotAction::Confirm);
    assert!(weekly.reward_track_confirm_pending());
    weekly.finish_reward_track_confirm(true);
    assert!(!weekly.reward_track_confirm_pending());
    for _ in 0..8 {
        assert_eq!(weekly.step(&reward, &cfg), BotAction::Wait(220));
        assert!(!weekly.reward_track_confirm_pending());
        assert!(!weekly.should_stop());
    }
}
