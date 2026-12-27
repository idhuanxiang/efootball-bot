//! Offline real-device regression suite for v4.9.0.
//! Pins the exact failure modes observed in v4.8.0/v4.8.1 audits and real-device diagnostics.

use v2_bot::engine::BotEngine;
use v2_bot::hub_tiles::is_real_match_hub;
use v2_bot::match_brain::{MatchBrain, PageKind};
use v2_bot::popup_brain::PopupButton;
use v2_bot::scenarios::all_scenarios;
use v2_bot::{Observation, Word};
use v2_core::config::AppConfig;

fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word {
        text: text.to_owned(),
        x,
        y,
        w,
        h,
        score: 0.98,
    }
}

fn post_purchase_receipt_obs() -> Observation {
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.words = vec![
        word("我的联赛物品", 0.08, 0.06, 0.16, 0.04),
        word("使用物品", 0.44, 0.35, 0.12, 0.04),
        word("下场开始5场比赛内获得四倍经验值。", 0.33, 0.46, 0.34, 0.04),
        word("OK", 0.47, 0.58, 0.06, 0.04),
        word("经验值:4x", 0.25, 0.62, 0.14, 0.04),
        word("9,000", 0.62, 0.62, 0.08, 0.04),
        word("有效场数：5场", 0.25, 0.68, 0.16, 0.04),
        word("返回", 0.08, 0.92, 0.06, 0.04),
    ];
    obs.popup_buttons.push(PopupButton {
        label: "ok".into(),
        is_confirm: true,
        center_x: 0.50,
        center_y: 0.60,
        w: 0.08,
        h: 0.05,
        luma: 220,
        accent: 0.72,
    });
    obs
}

#[test]
fn post_purchase_item_receipt_classifies_as_has_confirm_and_not_match_hub() {
    let obs = post_purchase_receipt_obs();
    let page = MatchBrain::new().classify(&obs);
    assert_eq!(page, PageKind::HasConfirm, "must not misclassify as MatchHub");
    assert!(!is_real_match_hub(&obs, true), "header 我的联赛物品 must not satisfy is_real_match_hub");

    let mut engine = BotEngine::new(AppConfig::default());
    for s in all_scenarios() {
        engine.register(s);
    }
    assert!(engine.set_active("intl"));
    let action = engine.tick(&obs);
    assert!(action.is_confirm(), "expected Confirm on verified item-use receipt, got {action:?}");
}

#[test]
fn actual_league_debit_prompt_stays_purchase_dialog_and_never_confirms_without_approval() {
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.words = vec![
        word("使用物品", 0.44, 0.31, 0.12, 0.04),
        word("消耗我的联赛积分以使用物品", 0.36, 0.43, 0.28, 0.04),
        word("9,000", 0.46, 0.53, 0.08, 0.04),
        word("取消", 0.47, 0.64, 0.06, 0.04),
    ];
    let page = MatchBrain::new().classify(&obs);
    assert_eq!(page, PageKind::PurchaseDialog);
    let mut engine = BotEngine::new(AppConfig::default());
    assert!(engine.tick(&obs).is_back());
}

#[test]
fn hub_tiles_rejects_league_items_and_points_headers() {
    for header in ["我的联赛物品", "我的联赛积分"] {
        let obs = Observation {
            words: vec![word(header, 0.08, 0.06, 0.16, 0.04)],
            ..Default::default()
        };
        assert!(!is_real_match_hub(&obs, true), "{header} must not trigger MatchHub");
    }
}

#[test]
fn english_sensitive_phrases_never_confirm_across_all_scenarios() {
    for task in ["intl", "intlweekly", "intlladder", "intlstudtrain", "intlstudbuy"] {
        for phrase in ["Buy now", "Purchase now", "Pay 100 GP", "Cancel order", "Exit match"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for s in all_scenarios() {
                engine.register(s);
            }
            assert!(engine.set_active(task));
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.probes.blue_advance_button = true;
            obs.words = vec![
                word("下一步", 0.84, 0.90, 0.08, 0.04),
                word(phrase, 0.35, 0.40, 0.30, 0.05),
            ];
            let action = engine.tick(&obs);
            assert!(
                !action.is_confirm(),
                "task {task} must NOT confirm on sensitive phrase {phrase:?}, got {action:?}"
            );
        }
    }
}

#[test]
fn ai_ladder_promotion_skip_modal_classifies_as_has_confirm_not_match_hub() {
    let obs = Observation {
        words: vec![
            word("组别5", 0.12, 0.06, 0.08, 0.04),
            word("比赛场次", 0.86, 0.21, 0.07, 0.03),
            word("跳过剩余比赛", 0.41, 0.34, 0.18, 0.05),
            word("结束本轮前往下一轮？", 0.41, 0.43, 0.18, 0.03),
            word("pallr\"联赛", 0.78, 0.42, 0.08, 0.03),
            word("跳过", 0.48, 0.53, 0.05, 0.03),
            word("取消", 0.48, 0.63, 0.05, 0.03),
        ],
        ..Default::default()
    };
    assert_eq!(
        MatchBrain::new().classify(&obs),
        PageKind::HasConfirm,
        "AI ladder skip modal must not be misclassified as MatchHub"
    );
    assert!(!is_real_match_hub(&obs, true));
}
