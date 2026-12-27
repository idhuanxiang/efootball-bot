//! v4.10.0 全量审核回归测试：判页、日志一致性与各模块运行时缺陷修复。

use v2_bot::hub_tiles::collect_tiles;
use v2_bot::match_brain::{MatchBrain, PageKind};
use v2_bot::popup_brain::PopupButton;
use v2_bot::post_match::PostMatchActivityController;
use v2_bot::scenarios::ai_ladder::{classify_ai_ladder, AlScreen};
use v2_bot::scenarios::stud::{classify_stud, is_skill_result, StudScreen};
use v2_bot::scenarios::weekly::{classify_weekly, is_team_confirm_popup, WkScreen};
use v2_bot::scenarios::{classify_menu, MenuScreen};
use v2_bot::{BotAction, Detect, Observation, Scenario, Word};
use v2_core::AppConfig;

const CLASS_BTN_BACK: i32 = 1;
const CLASS_BTN_CONFIRM: i32 = 2;
const CLASS_MAIN_MENU: i32 = 3;
const CLASS_ITEM_ROW: i32 = 4;

fn w(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w: 0.14,
        h: 0.04,
        score: 0.99,
    }
}

fn d(c: i32, s: f32, x: f32, y: f32) -> Detect {
    Detect {
        c,
        s,
        x,
        y,
        w: 0.1,
        h: 0.05,
    }
}

fn ok_btn(y: f32) -> PopupButton {
    PopupButton {
        label: "ok".to_string(),
        is_confirm: true,
        center_x: 0.50,
        center_y: y,
        w: 0.12,
        h: 0.05,
        luma: 240,
        accent: 0.9,
    }
}

#[test]
fn foreground_modals_override_background_menus_in_both_classifiers() {
    let brain = MatchBrain::new();

    // 1) 物品已过期盖在主菜单上（YOLO 仍检测到 main_menu 框，漏检 btn_confirm）
    let main_modal = Observation {
        words: vec![
            w("游戏主菜单", 0.10, 0.06),
            w("商店", 0.30, 0.06),
            w("学院", 0.45, 0.06),
            w("物品已过期", 0.42, 0.38),
        ],
        detects: vec![d(CLASS_MAIN_MENU, 0.9, 0.05, 0.05)],
        popup_buttons: vec![ok_btn(0.70)],
        ..Observation::default()
    };
    assert_eq!(brain.classify(&main_modal), PageKind::HasConfirm);
    assert_eq!(classify_menu(&main_modal), MenuScreen::HasConfirm);

    // 2) 积分不足盖在物品列表上（仍有 2 个 item_row + 1 个 btn_back）
    let item_modal = Observation {
        words: vec![w("我的联赛物品", 0.10, 0.08), w("积分不足", 0.42, 0.42)],
        detects: vec![
            d(CLASS_ITEM_ROW, 0.8, 0.2, 0.3),
            d(CLASS_ITEM_ROW, 0.8, 0.2, 0.45),
            d(CLASS_BTN_BACK, 0.8, 0.05, 0.90),
        ],
        ..Observation::default()
    };
    assert_eq!(brain.classify(&item_modal), PageKind::HasConfirm);
    assert_eq!(classify_menu(&item_modal), MenuScreen::HasConfirm);

    // 3) 跳过剩余比赛盖在 AI 排位组别主页上
    let ladder_skip = Observation {
        words: vec![
            w("组别5", 0.10, 0.08),
            w("前往比赛", 0.10, 0.28),
            w("当前积分", 0.55, 0.28),
            w("比赛场次", 0.78, 0.28),
            w("跳过剩余比赛", 0.40, 0.38),
            w("结束本轮前往下一轮", 0.38, 0.46),
        ],
        ..Observation::default()
    };
    assert_eq!(brain.classify(&ladder_skip), PageKind::HasConfirm);
    assert_eq!(classify_menu(&ladder_skip), MenuScreen::HasConfirm);
    assert_eq!(classify_ai_ladder(&ladder_skip), AlScreen::None);

    // 4) 付款确认盖在首发站位页上
    let squad_pay = Observation {
        words: vec![
            w("替补球员", 0.10, 0.20),
            w("整体实力", 0.75, 0.20),
            w("付款确认", 0.42, 0.35),
        ],
        ..Observation::default()
    };
    assert_eq!(brain.classify(&squad_pay), PageKind::PaymentConfirmDialog);
    assert_eq!(classify_menu(&squad_pay), MenuScreen::PaymentConfirm);

    // 5) 比赛历史页在 classify_menu 里绝不误判成 MatchHub / LeaguePage
    let history = Observation {
        words: vec![
            w("比赛历史", 0.10, 0.08),
            w("我的联赛", 0.30, 0.40),
            w("返回", 0.08, 0.90),
        ],
        detects: vec![d(CLASS_BTN_BACK, 0.8, 0.05, 0.90)],
        ..Observation::default()
    };
    assert_eq!(brain.classify(&history), PageKind::MatchHistory);
    assert_eq!(classify_menu(&history), MenuScreen::Unknown);

    // 6) 「选择要使用的物品」不落入 PurchaseDialog（避免阻塞子菜单退出守卫）
    let skill_select = Observation {
        words: vec![
            w("选择要使用的物品", 0.36, 0.24),
            w("技巧训练", 0.40, 0.32),
            w("选择", 0.32, 0.50),
            w("随机", 0.58, 0.50),
            w("取消", 0.46, 0.72),
        ],
        detects: vec![d(CLASS_BTN_CONFIRM, 0.8, 0.30, 0.50)],
        ..Observation::default()
    };
    assert_ne!(brain.classify(&skill_select), PageKind::PurchaseDialog);
    assert_ne!(classify_menu(&skill_select), MenuScreen::PurchaseDialog);
}

#[test]
fn hub_tiles_reject_substrings_and_accept_traditional_chinese() {
    let fake_obs = Observation {
        words: vec![
            w("我的联赛奖励", 0.20, 0.50),
            w("我的联赛简介", 0.50, 0.50),
            w("我的赛季", 0.80, 0.50),
        ],
        ..Observation::default()
    };
    assert!(collect_tiles(&fake_obs).is_empty());

    let trad_obs = Observation {
        words: vec![w("我的聯賽", 0.20, 0.50), w("錦標賽", 0.60, 0.50)],
        ..Observation::default()
    };
    let titles: Vec<String> = collect_tiles(&trad_obs).into_iter().map(|(_, t)| t).collect();
    assert!(titles.contains(&"我的联赛".to_string()));
    assert!(titles.contains(&"锦标赛".to_string()));
}

#[test]
fn stud_and_weekly_classifiers_avoid_substring_traps() {
    let item_receipt = Observation {
        words: vec![
            w("使用物品", 0.42, 0.30),
            w("使你的球队获得四倍经验值", 0.30, 0.44),
            w("OK", 0.48, 0.72),
        ],
        ..Observation::default()
    };
    assert!(!is_skill_result(&item_receipt));
    assert_ne!(classify_stud(&item_receipt), StudScreen::SkillResult);
    assert_ne!(classify_stud(&item_receipt), StudScreen::AcquiredPopup);

    let reward_ok = Observation {
        words: vec![w("获得奖励", 0.42, 0.35), w("OK", 0.48, 0.72)],
        ..Observation::default()
    };
    assert_ne!(classify_stud(&reward_ok), StudScreen::AcquiredPopup);

    let post_acquire_with_cancel = Observation {
        words: vec![
            w("下一步", 0.72, 0.90),
            w("球员动作", 0.30, 0.90),
            w("切换显示", 0.50, 0.90),
            w("取消", 0.48, 0.72),
        ],
        ..Observation::default()
    };
    assert_ne!(
        classify_stud(&post_acquire_with_cancel),
        StudScreen::PostAcquireDetail
    );

    let use_item_confirm = Observation {
        words: vec![w("要使用该物品吗？", 0.38, 0.35)],
        ..Observation::default()
    };
    assert!(!is_team_confirm_popup(&use_item_confirm));

    let mut challenge_with_points = Observation {
        words: vec![
            w("挑战清单", 0.12, 0.10),
            w("返回", 0.08, 0.90),
            w("获得的活动积分", 0.43, 0.52),
            w("OK", 0.48, 0.75),
        ],
        popup_buttons: vec![ok_btn(0.75)],
        ..Observation::default()
    };
    challenge_with_points.probes.has_pixels = true;
    assert_eq!(classify_weekly(&challenge_with_points), WkScreen::EntryPopup);
}

#[test]
fn my_league_invalid_key_match_difficulty_stops_instead_of_blind_confirming() {
    let mut s = v2_bot::scenarios::MyLeagueScenario::new();
    let mut cfg = AppConfig::default();
    cfg.my_league.key_match_difficulty = "不存在的难度".to_string();

    let key_dialog = Observation {
        words: vec![
            w("下一场是关键比赛", 0.35, 0.30),
            w("超级球星", 0.45, 0.45),
            w("OK", 0.48, 0.72),
        ],
        popup_buttons: vec![ok_btn(0.72)],
        ..Observation::default()
    };
    let _ = s.step(&key_dialog, &cfg);

    let diff_page = Observation {
        words: vec![
            w("选择赛事等级", 0.10, 0.08),
            w("新手", 0.12, 0.25),
            w("业余", 0.12, 0.35),
            w("标准", 0.12, 0.45),
            w("超级球星", 0.12, 0.65),
        ],
        ..Observation::default()
    };
    let action = s.step(&diff_page, &cfg);
    assert!(
        !action.is_confirm(),
        "invalid key_match_difficulty must never blind-confirm: {action:?}"
    );
    assert!(s.should_stop());
    assert!(s
        .stop_reason()
        .as_deref()
        .is_some_and(|r| r.contains("关键比赛难度")));
}

#[test]
fn post_match_activity_popup_exit_resets_after_bounded_retries() {
    let mut pm = PostMatchActivityController::new();
    let popup = Observation {
        words: vec![
            w("获取机会交易", 0.38, 0.30),
            w("OK", 0.48, 0.72),
        ],
        ..Observation::default()
    };
    // First call enters AwaitPopup and emits DpadUp.
    assert!(pm.step(&popup, true).is_some());
    // Second call confirms popup and enters AwaitPopupExit.
    assert!(pm.step(&popup, true).is_some());
    // Repeated persistent popup must eventually reset and return None (no infinite spin).
    let mut saw_none = false;
    let mut backs = 0;
    for _ in 0..15 {
        match pm.step(&popup, true) {
            None => {
                saw_none = true;
                break;
            }
            Some(a) if a.is_back() => backs += 1,
            Some(BotAction::Wait(_)) => {}
            Some(_) => {}
        }
    }
    assert!(saw_none, "AwaitPopupExit must exit cleanly instead of spinning forever");
    assert!(backs >= 2, "expected bounded Back retries before resetting, got {backs}");
}
