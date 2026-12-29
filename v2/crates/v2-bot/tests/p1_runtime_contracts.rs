use v2_bot::{BotAction, Observation, PopupButton, Scenario, Word};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w,
        h,
        score: 0.96,
    }
}

#[test]
fn degraded_ocr_only_never_confirms_unverified_stud_payment() {
    let mut cfg = AppConfig::default();
    cfg.stud_training.buy_enabled = Some(true);
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;

    let mut scenario = v2_bot::scenarios::StudScenario::buy();
    // Simulate YOLO rejected (no detections) and unknown/non-zero GP price with no verified focus.
    let mut obs = Observation {
        words: vec![
            word("付款确认", 0.45, 0.25, 0.12, 0.04),
            word("5000 GP", 0.45, 0.45, 0.14, 0.04),
            word("取消", 0.35, 0.65, 0.08, 0.04),
            word("签下", 0.55, 0.65, 0.08, 0.04),
        ],
        detects: vec![],
        popup_buttons: vec![
            PopupButton {
                label: "取消".into(),
                is_confirm: false,
                center_x: 0.39,
                center_y: 0.67,
                w: 0.08,
                h: 0.04,
                luma: 120,
                accent: 0.0,
            },
            PopupButton {
                label: "签下".into(),
                is_confirm: true,
                center_x: 0.59,
                center_y: 0.67,
                w: 0.08,
                h: 0.04,
                luma: 120,
                accent: 0.0,
            },
        ],
        ..Default::default()
    };
    obs.probes.has_pixels = true;
    obs.probes.stud_transaction_focus = None;

    let action = scenario.step(&obs, &cfg);
    assert!(
        !action.is_confirm(),
        "degraded OCR-only payment with non-zero price and unknown focus must never confirm: {action:?}"
    );
}

#[test]
fn degraded_ocr_only_never_confirms_unverified_league_exp_purchase() {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();

    let mut scenario = v2_bot::scenarios::MyLeagueScenario::new();
    // Simulate YOLO rejected (no detections) and purchase dialog missing price/focus evidence.
    let mut obs = Observation {
        words: vec![
            word("使用物品", 0.45, 0.25, 0.12, 0.04),
            word("消耗我的联赛积分", 0.38, 0.42, 0.24, 0.04),
            word("取消", 0.35, 0.65, 0.08, 0.04),
            word("确定", 0.55, 0.65, 0.08, 0.04),
        ],
        detects: vec![],
        ..Default::default()
    };
    obs.probes.has_pixels = true;
    obs.probes.league_debit_focus = None;

    let action = scenario.step(&obs, &cfg);
    assert!(
        !matches!(action.inner(), BotAction::Confirm),
        "degraded OCR-only 4x EXP debit without focus/price must never confirm: {action:?}"
    );
}

#[test]
fn stale_timeout_and_black_frames_never_drive_sensitive_confirm() {
    use v2_bot::engine::BotEngine;

    let base_words = vec![
        word("付款确认", 0.45, 0.25, 0.12, 0.04),
        word("取消", 0.35, 0.65, 0.08, 0.04),
        word("OK", 0.55, 0.65, 0.08, 0.04),
    ];
    let base_button = vec![PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.59,
        center_y: 0.67,
        w: 0.08,
        h: 0.04,
        luma: 240,
        accent: 0.8,
    }];

    for (tag, stale, timeout, black) in [
        ("stale", true, false, false),
        ("yolo_timeout", false, true, false),
        ("black", false, false, true),
    ] {
        let mut engine = BotEngine::new(AppConfig::default());
        for s in v2_bot::scenarios::all_scenarios() {
            engine.register(s);
        }
        assert!(engine.set_active("intl"));

        let obs = Observation {
            words: base_words.clone(),
            popup_buttons: base_button.clone(),
            evidence_stale: stale,
            yolo_timed_out: timeout,
            mostly_black: black,
            ..Default::default()
        };
        let action = engine.tick(&obs);
        assert!(
            !action.is_confirm(),
            "case {tag} must never confirm sensitive dialog via BotEngine::tick: {action:?}"
        );
    }
}

#[test]
fn same_geometry_popup_with_changed_text_must_reevaluate() {
    use v2_bot::engine::BotEngine;
    use v2_bot::match_brain::{MatchBrain, PageKind};

    let shared_buttons = vec![PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.50,
        center_y: 0.67,
        w: 0.12,
        h: 0.05,
        luma: 240,
        accent: 0.85,
    }];

    let benign_notice = Observation {
        words: vec![
            word("活动奖励", 0.45, 0.25, 0.12, 0.04),
            word("OK", 0.46, 0.65, 0.08, 0.04),
        ],
        popup_buttons: shared_buttons.clone(),
        ..Default::default()
    };
    let payment_dialog = Observation {
        words: vec![
            word("付款确认", 0.45, 0.25, 0.12, 0.04),
            word("取消", 0.34, 0.65, 0.08, 0.04),
            word("OK", 0.46, 0.65, 0.08, 0.04),
        ],
        popup_buttons: shared_buttons,
        ..Default::default()
    };

    let match_brain = MatchBrain::new();
    let mut engine = BotEngine::new(AppConfig::default());
    for s in v2_bot::scenarios::all_scenarios() {
        engine.register(s);
    }
    assert!(engine.set_active("intl"));

    assert_eq!(match_brain.classify(&benign_notice), PageKind::HasConfirm);
    let _first = engine.tick(&benign_notice);

    // Same button geometry/luma/accent, different semantic text -> must re-evaluate.
    assert_eq!(match_brain.classify(&payment_dialog), PageKind::PaymentConfirmDialog);
    let second = engine.tick(&payment_dialog);
    assert!(
        !second.is_confirm(),
        "changed text on same-geometry popup must never reuse confirm: {second:?}"
    );
}

#[test]
fn blue_advance_button_or_corner_confirm_is_candidate_only() {
    use v2_bot::match_brain::{MatchBrain, PageKind};
    use v2_bot::Detect;

    let mut pitch_with_blue = Observation {
        words: vec![word("38:28", 0.05, 0.05, 0.08, 0.03)],
        detects: vec![Detect {
            c: 2, // btn_confirm
            s: 0.92,
            x: 0.80,
            y: 0.88,
            w: 0.16,
            h: 0.07,
        }],
        ..Default::default()
    };
    pitch_with_blue.probes.has_pixels = true;
    pitch_with_blue.probes.pitch_like = true;
    pitch_with_blue.probes.blue_advance_button = true;

    let brain = MatchBrain::new();
    assert_eq!(
        brain.classify_with_probes(&pitch_with_blue, &pitch_with_blue.probes),
        PageKind::InMatch
    );

    let mut unknown_blue_only = Observation::default();
    unknown_blue_only.probes.has_pixels = true;
    unknown_blue_only.probes.blue_advance_button = true;
    assert_eq!(
        brain.classify_with_probes(&unknown_blue_only, &unknown_blue_only.probes),
        PageKind::Unknown
    );
}

#[test]
fn input_receipt_tracker_separates_stages_and_rejects_stale_receipts() {
    use v2_bot::InputReceiptTracker;

    let mut tracker = InputReceiptTracker::default();
    tracker.begin_session();
    let s1 = tracker.session_id();
    assert_eq!(s1, 1);

    // Stage 1 + Stage 2: proxy_read == Some(true) never implies game_changed.
    let first = tracker.record_submission(1_000, true, Some(true), Some(6));
    assert!(first.submitted && first.accepted);
    assert_eq!(first.proxy_read, Some(true));
    assert_eq!(first.pad_sequence, Some(6));
    assert_eq!(first.game_changed, None);
    assert_eq!(first.game_observed_frame, None);

    // Wrong sequence (late) is rejected.
    assert!(!tracker.reconcile_game_observation(s1, first.sequence + 99, 10, true));
    // Matching session & sequence reconciles once.
    assert!(tracker.reconcile_game_observation(s1, first.sequence, 10, true));
    let reconciled = tracker.last().expect("last receipt");
    assert_eq!(reconciled.game_observed_frame, Some(10));
    assert_eq!(reconciled.game_changed, Some(true));
    // Duplicate reconciliation is rejected.
    assert!(!tracker.reconcile_game_observation(s1, first.sequence, 11, false));

    // Disconnected/missing proxy records None, and session restart invalidates old receipts.
    let second = tracker.record_submission(2_000, true, None, Some(8));
    assert_eq!(second.proxy_read, None);
    assert_eq!(second.game_changed, None);
    tracker.begin_session();
    assert_eq!(tracker.session_id(), s1 + 1);
    assert!(tracker.pending().is_none());
    assert!(!tracker.reconcile_game_observation(s1, second.sequence, 20, true));
}

#[test]
fn engine_bumps_input_session_id_on_scenario_switch_and_reset() {
    use v2_bot::engine::BotEngine;

    let mut engine = BotEngine::new(AppConfig::default());
    for s in v2_bot::scenarios::all_scenarios() {
        engine.register(s);
    }
    let initial = engine.input_session_id();
    assert!(initial >= 1);
    assert!(engine.set_active("intl"));
    let after_active = engine.input_session_id();
    assert!(after_active > initial);
    engine.reset_session();
    assert!(engine.input_session_id() > after_active);
    assert!(engine.last_input_receipt().is_none());
}

#[test]
fn rejected_requests_and_rebound_cannot_claim_input_or_old_progress() {
    let mut tracker = v2_bot::InputReceiptTracker::default();
    tracker.begin_session();
    let session = tracker.session_id();
    let blocked = tracker.record_request(8, 100, None, Some(true), Some(99));
    assert!(!blocked.submitted && !blocked.accepted);
    assert_eq!((blocked.request_frame, blocked.requested_at_ms, blocked.submitted_at_ms), (8, 100, 0));
    assert_eq!(blocked.proxy_read, None);
    assert_eq!(blocked.pad_sequence, None);
    assert!(tracker.pending().is_none());
    assert!(!tracker.reconcile_game_observation(session, blocked.sequence, 9, true));

    let sent = tracker.record_request(10, 200, Some(215), Some(true), Some(12));
    assert!(sent.submitted && sent.accepted);
    assert_eq!(sent.submitted_at_ms, 215);
    assert!(!tracker.reconcile_game_observation(session, sent.sequence, 10, true));
    assert!(tracker.reconcile_game_observation(session, sent.sequence, 11, true));
    assert_eq!(tracker.last().unwrap().game_changed, Some(true));
    tracker.begin_session();
    assert!(tracker.last().is_none());
    assert!(tracker.pending().is_none());
    assert!(!tracker.reconcile_game_observation(session, sent.sequence, 12, true));
}
