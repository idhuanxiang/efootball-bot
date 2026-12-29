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
