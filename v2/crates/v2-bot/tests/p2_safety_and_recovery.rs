use v2_bot::contracts::InputReceiptTracker;
use v2_bot::engine::BotEngine;
use v2_bot::{BotAction, DecisionReason, Observation, PopupButton, Scenario, Word};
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

fn button(label: &str, is_confirm: bool, cx: f32, cy: f32, luma: i32, accent: f32) -> PopupButton {
    PopupButton {
        label: label.into(),
        is_confirm,
        center_x: cx,
        center_y: cy,
        w: 0.10,
        h: 0.04,
        luma,
        accent,
    }
}

fn make_engine(active: &str) -> BotEngine {
    let mut engine = BotEngine::new(AppConfig {
        dry_run: true,
        ..Default::default()
    });
    for s in v2_bot::scenarios::all_scenarios() {
        engine.register(s);
    }
    assert!(engine.set_active(active), "failed to activate {active}");
    engine
}

fn single_ok_receipt() -> Observation {
    let mut obs = Observation {
        words: vec![
            word("活动奖励", 0.42, 0.20, 0.16, 0.04),
            word("奖励已发送至收件箱", 0.36, 0.32, 0.28, 0.04),
            word("OK", 0.47, 0.90, 0.06, 0.04),
        ],
        popup_buttons: vec![button("ok", true, 0.50, 0.92, 240, 0.85)],
        ..Default::default()
    };
    obs.probes.has_pixels = true;
    obs.probes.activity_inbox_overlay = true;
    obs
}

#[test]
fn low_risk_single_button_confirms_once_and_respects_reread_guards() {
    // 1. Clean fresh focused single-button receipt confirms once, then waits cooldown.
    let mut engine = make_engine("intl");
    let clean = single_ok_receipt();
    let first = engine.tick(&clean);
    assert!(first.is_confirm(), "expected clean single OK confirm, got {first:?}");
    let second = engine.tick(&clean);
    assert!(
        !second.is_confirm(),
        "unchanged receipt must wait cooldown instead of double-confirming: {second:?}"
    );

    // 2. Guards: black, stale, loading, competing cancel, unlabelled popup, missing pixels.
    let mut black = clean.clone();
    black.mostly_black = true;
    assert!(!make_engine("intl").tick(&black).is_confirm(), "black frame must never confirm");

    let mut stale = clean.clone();
    stale.evidence_stale = true;
    assert!(!make_engine("intl").tick(&stale).is_confirm(), "stale frame must never confirm");

    let mut loading = clean.clone();
    loading.probes.corner_loading_spinner = true;
    loading.probes.corner_loading_verified = true;
    assert!(!make_engine("intl").tick(&loading).is_confirm(), "verified loading must never confirm");

    let mut comp_words = clean.words.clone();
    comp_words.push(word("取消", 0.28, 0.90, 0.08, 0.04));
    let competing = Observation {
        words: comp_words,
        popup_buttons: clean.popup_buttons.clone(),
        probes: clean.probes.clone(),
        ..Default::default()
    };
    let mut comp_eng = make_engine("intl");
    let comp_act = comp_eng.tick(&competing);
    assert!(
        !comp_act.is_confirm(),
        "competing cancel label must block single-button confirm: action={comp_act:?} reason={:?}",
        comp_eng.decision_code()
    );

    let mut unlabelled = clean.clone();
    unlabelled.probes.unlabelled_popup_button = true;
    assert!(
        !make_engine("intl").tick(&unlabelled).is_confirm(),
        "unlabelled popup button must block single-button confirm"
    );

    let mut half_frame = clean.clone();
    half_frame.probes.has_pixels = false;
    assert!(
        !make_engine("intl").tick(&half_frame).is_confirm(),
        "missing pixel evidence (animation half-frame) must never confirm"
    );
}

#[test]
fn decision_reason_stays_within_static_sanitized_vocabulary() {
    let reason = DecisionReason::new("stale_evidence", Some("比赛页"), "识别证据未与当前画面对应，等待新识别。");
    let json = serde_json::to_value(reason).expect("serialize DecisionReason");
    assert_eq!(json["code"], "stale_evidence");
    assert_eq!(json["page"], "比赛页");
    // DecisionReason carries only &'static str fields, preventing runtime OCR/account leaks.
    let text = json.to_string();
    assert!(!text.contains("steam_id") && !text.contains("password"));
}

#[test]
fn stud_zero_gp_only_and_nonzero_or_unknown_price_never_confirm() {
    let mut cfg = AppConfig::default();
    cfg.stud_training.buy_enabled = Some(true);
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 1;

    // Non-zero GP payment must never confirm.
    for price_label in ["10,000 GP", "500 GP", "?? GP"] {
        let mut s = v2_bot::scenarios::StudScenario::buy();
        let mut obs = Observation {
            words: vec![
                word("付款确认", 0.45, 0.25, 0.12, 0.04),
                word(price_label, 0.45, 0.45, 0.14, 0.04),
                word("取消", 0.35, 0.65, 0.08, 0.04),
                word("签下", 0.55, 0.65, 0.08, 0.04),
            ],
            popup_buttons: vec![
                button("取消", false, 0.39, 0.67, 120, 0.0),
                button("签下", true, 0.59, 0.67, 240, 0.8),
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.stud_transaction_focus = Some(true);
        let action = s.step(&obs, &cfg);
        assert!(
            !action.is_confirm(),
            "stud payment with price {price_label:?} must never confirm: {action:?}"
        );
    }
}

#[test]
fn my_league_exp_purchase_rejects_insufficient_or_unknown_price_or_unfocused_debit() {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();

    // Insufficient points veto.
    let mut insufficient = Observation {
        words: vec![
            word("使用物品", 0.45, 0.25, 0.12, 0.04),
            word("积分不足", 0.44, 0.45, 0.12, 0.04),
            word("取消", 0.35, 0.65, 0.08, 0.04),
            word("确定", 0.55, 0.65, 0.08, 0.04),
        ],
        ..Default::default()
    };
    insufficient.probes.has_pixels = true;
    insufficient.probes.league_debit_focus = Some(true);
    let action = v2_bot::scenarios::MyLeagueScenario::new().step(&insufficient, &cfg);
    assert!(!action.is_confirm(), "insufficient points must never confirm: {action:?}");

    // Unknown / non-9000 price with no verified focus must never confirm.
    let mut unknown_price = Observation {
        words: vec![
            word("使用物品", 0.45, 0.25, 0.12, 0.04),
            word("消耗我的联赛积分", 0.38, 0.42, 0.24, 0.04),
            word("覆盖目前的物品", 0.40, 0.50, 0.20, 0.04),
            word("取消", 0.35, 0.65, 0.08, 0.04),
            word("确定", 0.55, 0.65, 0.08, 0.04),
        ],
        ..Default::default()
    };
    unknown_price.probes.has_pixels = true;
    unknown_price.probes.league_debit_focus = None;
    let action = v2_bot::scenarios::MyLeagueScenario::new().step(&unknown_price, &cfg);
    assert!(
        !matches!(action.inner(), BotAction::Confirm),
        "unknown price/focus overwrite dialog must never confirm: {action:?}"
    );
}

#[test]
fn input_receipt_tracker_rejects_late_duplicate_and_cross_session_reconciliation() {
    let mut tracker = InputReceiptTracker::default();
    tracker.begin_session();
    let s1 = tracker.session_id();
    let r1 = tracker.record_submission(100, true, Some(true), Some(1));
    assert_eq!(r1.game_changed, None, "proxy_read must never imply game_changed");

    // Duplicate/wrong sequence rejected.
    assert!(!tracker.reconcile_game_observation(s1, r1.sequence + 1, 10, true));
    assert!(!tracker.reconcile_game_observation(s1 + 99, r1.sequence, 10, true));

    // Exact match reconciles once, duplicate replay rejected.
    assert!(tracker.reconcile_game_observation(s1, r1.sequence, 10, true));
    assert!(!tracker.reconcile_game_observation(s1, r1.sequence, 11, true));
    assert_eq!(tracker.last().and_then(|r| r.game_changed), Some(true));

    // New session invalidates pending receipts from the prior session.
    let r2 = tracker.record_submission(200, true, Some(false), Some(2));
    tracker.begin_session();
    assert!(!tracker.reconcile_game_observation(s1, r2.sequence, 20, true));
    assert!(tracker.pending().is_none());
}
