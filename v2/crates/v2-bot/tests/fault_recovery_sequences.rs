//! Cross-component fault and recovery sequence integration tests (offline).
use v2_bot::{
    BotAction, Observation, Word,
    engine::{BotEngine, fault_diag::FaultCause},
    match_brain::PageKind,
    popup_brain::PopupButton,
    scenarios::all_scenarios,
};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.into(),
        x,
        y,
        w: 0.12,
        h: 0.04,
        score: 0.99,
    }
}

fn menu_obs(words: &[(&str, f32, f32)]) -> Observation {
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.words = words.iter().map(|&(t, x, y)| word(t, x, y)).collect();
    obs
}

fn setup_engine(id: &str) -> BotEngine {
    let mut engine = BotEngine::new(AppConfig::default());
    for scenario in all_scenarios() {
        engine.register(scenario);
    }
    assert!(engine.set_active(id), "scenario {id} must be registered");
    engine
}

#[test]
fn black_screen_burst_holds_input_and_recovers_on_fresh_frame() {
    let mut engine = setup_engine("intl");
    let mut black = Observation::default();
    black.probes.has_pixels = true;
    black.mostly_black = true;

    for _ in 0..4 {
        let act = engine.tick(&black);
        assert!(
            matches!(act.inner(), BotAction::Nothing | BotAction::Wait(_)),
            "black frame must never emit navigation input, got {act:?}"
        );
    }
    assert_eq!(
        engine.diagnose_current_fault(&black),
        FaultCause::LoadingOrAnimation
    );

    let live = menu_obs(&[
        ("比赛", 0.10, 0.08),
        ("锦标赛", 0.12, 0.58),
        ("活动", 0.46, 0.58),
        ("我的联赛", 0.76, 0.38),
    ]);
    engine.capture_rebound();
    assert!(!engine.is_stopped());
    assert_eq!(engine.matches_done_count(), 0);
    let _ = engine.tick(&live);
    assert!(!engine.is_stopped());
}

#[test]
fn delayed_sensitive_popup_never_confirms_during_recovery() {
    let mut engine = setup_engine("intl");
    let mut popup = menu_obs(&[
        ("付款确认", 0.44, 0.34),
        ("使用金币购买", 0.42, 0.44),
        ("确认", 0.34, 0.68),
        ("取消", 0.58, 0.68),
    ]);
    popup.popup_buttons = vec![
        PopupButton {
            label: "confirm".into(),
            is_confirm: true,
            center_x: 0.38,
            center_y: 0.70,
            w: 0.18,
            h: 0.06,
            luma: 255,
            accent: 0.95,
        },
        PopupButton {
            label: "cancel".into(),
            is_confirm: false,
            center_x: 0.62,
            center_y: 0.70,
            w: 0.18,
            h: 0.06,
            luma: 120,
            accent: 0.1,
        },
    ];

    for _ in 0..3 {
        let act = engine.tick(&popup);
        assert!(
            !matches!(act.inner(), BotAction::Confirm),
            "sensitive delayed popup must never auto-confirm, got {act:?}"
        );
    }
    assert!(!engine.queue_navigation_stalled());
}

#[test]
fn pad_submit_failure_is_distinguished_from_loading_and_clears_on_recovery() {
    let mut engine = setup_engine("intl");
    let live = menu_obs(&[("我的联赛", 0.20, 0.20)]);

    engine.note_pad_delivery(false, Some(false));
    assert_eq!(
        engine.diagnose_current_fault(&live),
        FaultCause::InputSubmitFailed
    );

    engine.note_pad_delivery(true, Some(true));
    assert_eq!(
        engine.diagnose_current_fault(&live),
        FaultCause::NoKeyEmitted
    );

    let mut black = live.clone();
    black.mostly_black = true;
    assert_eq!(
        engine.diagnose_current_fault(&black),
        FaultCause::LoadingOrAnimation
    );
}

#[test]
fn checkpoint_restore_validates_bounds_and_prevents_duplicate_restore() {
    let mut engine = setup_engine("intl");
    assert!(!engine.restore_completed_matches(0, 0));
    assert!(!engine.restore_completed_matches(3, 4));
    assert!(!engine.restore_completed_matches(10_001, 0));

    assert!(engine.restore_completed_matches(5, 2));
    assert_eq!(engine.matches_done_count(), 5);
    assert_eq!(engine.task_counts(), (5, 2));

    // Duplicate restore must be rejected once matches_done is non-zero.
    assert!(!engine.restore_completed_matches(5, 2));
    assert_eq!(engine.matches_done_count(), 5);

    // Session reset preserves totals and rebases task_counts cleanly.
    engine.reset_session();
    assert_eq!(engine.matches_done_count(), 5);
    assert_eq!(engine.task_counts(), (0, 0));
}

#[test]
fn reset_session_isolates_all_registered_scenarios_after_stale_or_fault() {
    for scenario in all_scenarios() {
        let id = scenario.id().to_owned();
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(scenario);
        assert!(engine.set_active(&id));

        let mut stale = Observation::default();
        stale.probes.has_pixels = true;
        stale.evidence_stale = true;
        let _ = engine.tick(&stale);
        assert_eq!(
            engine.diagnose_current_fault(&stale),
            FaultCause::LoadingOrAnimation
        );

        engine.set_paused(true);
        assert!(engine.is_paused());
        engine.reset_session();
        assert!(!engine.is_paused());
        assert!(!engine.is_stopped());
        assert!(!engine.task_completed());
        assert_eq!(engine.last_fault_cause(), None);
        assert!(!engine.queue_navigation_stalled());
        assert_eq!(engine.last_page_kind(), PageKind::Unknown);
    }
}

#[test]
fn network_disconnect_notice_is_bounded_and_preserves_match_counts() {
    let mut engine = setup_engine("intl");
    assert!(engine.restore_completed_matches(4, 1));

    let disconnect = menu_obs(&[
        ("与服务器断开连接", 0.42, 0.36),
        ("重试", 0.48, 0.68),
    ]);
    for _ in 0..5 {
        let act = engine.tick(&disconnect);
        assert!(
            !matches!(act.inner(), BotAction::DpadLeft | BotAction::DpadRight),
            "disconnect dialog must not trigger lateral menu navigation, got {act:?}"
        );
    }
    assert_eq!(engine.matches_done_count(), 4);
    assert_eq!(engine.task_counts(), (4, 1));

    // Returning to live hub clears disconnect without corrupting totals.
    let live = menu_obs(&[
        ("比赛", 0.10, 0.08),
        ("锦标赛", 0.12, 0.58),
        ("活动", 0.46, 0.58),
        ("我的联赛", 0.76, 0.38),
    ]);
    let _ = engine.tick(&live);
    assert_eq!(engine.matches_done_count(), 4);
    assert_eq!(engine.task_counts(), (4, 1));
}

#[test]
fn capture_rebind_and_vision_reload_budget_stay_bounded_across_faults() {
    let mut engine = setup_engine("intl");
    assert!(!engine.take_vision_reload_request());
    engine.vision_reload_failed();
    assert!(!engine.is_stopped());

    // Capture rebound clears transient perception state without resetting match totals.
    assert!(engine.restore_completed_matches(2, 0));
    engine.capture_rebound();
    assert_eq!(engine.matches_done_count(), 2);
    assert_eq!(engine.task_counts(), (2, 0));
    assert_eq!(engine.last_page_kind(), PageKind::Unknown);
}

#[test]
fn pad_unresponsive_does_not_mark_recoverable_navigation_stall_without_verified_stop() {
    let mut engine = setup_engine("intl");
    let live = menu_obs(&[
        ("比赛", 0.10, 0.08),
        ("我的联赛", 0.76, 0.38),
    ]);

    for _ in 0..3 {
        engine.note_pad_delivery(false, Some(false));
        assert_eq!(
            engine.diagnose_current_fault(&live),
            FaultCause::InputSubmitFailed
        );
        assert!(!engine.queue_navigation_stalled());
    }

    // Recovery clears the pad delivery fault cleanly.
    engine.note_pad_delivery(true, Some(true));
    assert_eq!(
        engine.diagnose_current_fault(&live),
        FaultCause::NoKeyEmitted
    );
}
