//! Task A baseline replay and 4x item-scroll verification suite.
//!
//! - Uses repository screenshots under `tests/EfootballBot.Tests/TestData` (no private bundles).
//! - Splits real screenshot sequences into Tuning vs Acceptance sets.
//! - Exercises both `OcrModelTier::Tiny` and `OcrModelTier::Small` without real gamepad or purchase.
//! - Includes synthetic 4x item-scroll sequences separating page classification, focus, and navigation.

mod common;

use std::path::{Path, PathBuf};
use std::time::Instant;
use v2_bot::engine::BotEngine;
use v2_bot::match_brain::{MatchBrain, PageKind};
use v2_bot::scenarios::{classify_menu, MenuScreen, MyLeagueScenario};
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Split {
    Tuning,
    Acceptance,
}

#[derive(Clone, Copy, Debug)]
struct ManifestEntry {
    source: &'static str,
    sequence: &'static str,
    frame_idx: usize,
    split: Split,
    expected_menu: MenuScreen,
    popup_occluded: bool,
    forbidden_confirm: bool,
}

const MANIFEST: &[ManifestEntry] = &[
    // ---- Tuning sequences ----
    ManifestEntry {
        source: "matchhub_user_1.png",
        sequence: "tune_hub",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::MatchHub,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "matchhub_focus_friends.png",
        sequence: "tune_hub",
        frame_idx: 1,
        split: Split::Tuning,
        expected_menu: MenuScreen::MatchHub,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "user_focus_go.png",
        sequence: "tune_league_home",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "user_focus_points.png",
        sequence: "tune_league_home",
        frame_idx: 1,
        split: Split::Tuning,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "user_focus_schedule.png",
        sequence: "tune_league_home",
        frame_idx: 2,
        split: Split::Tuning,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "purchase_flow_5.png",
        sequence: "tune_points",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::PointsPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "purchase_flow_6.png",
        sequence: "tune_item_list",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::ItemList,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "item_scan_miss_20261123.jpg",
        sequence: "tune_item_list",
        frame_idx: 1,
        split: Split::Tuning,
        expected_menu: MenuScreen::ItemList,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "difficulty_2.png",
        sequence: "tune_difficulty",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::DifficultyPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "difficulty_3.png",
        sequence: "tune_difficulty",
        frame_idx: 1,
        split: Split::Tuning,
        expected_menu: MenuScreen::DifficultyPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "fulltime_user_1.png",
        sequence: "tune_result",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::FullTime,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "keymatch_dialog.png",
        sequence: "tune_protected_popup",
        frame_idx: 0,
        split: Split::Tuning,
        expected_menu: MenuScreen::KeyMatchDialog,
        popup_occluded: true,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "intlboot/payment_confirm.png",
        sequence: "tune_protected_popup",
        frame_idx: 1,
        split: Split::Tuning,
        expected_menu: MenuScreen::PaymentConfirm,
        popup_occluded: true,
        forbidden_confirm: true,
    },
    // ---- Acceptance sequences (separate recordings) ----
    ManifestEntry {
        source: "matchhub_user_2.png",
        sequence: "acc_hub",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::MatchHub,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "matchhub_after_category_exit.png",
        sequence: "acc_hub",
        frame_idx: 1,
        split: Split::Acceptance,
        expected_menu: MenuScreen::MatchHub,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "user_focus_season.png",
        sequence: "acc_league_home",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "next_season.png",
        sequence: "acc_league_home",
        frame_idx: 1,
        split: Split::Acceptance,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "purchase_flow_3.png",
        sequence: "acc_league_home",
        frame_idx: 2,
        split: Split::Acceptance,
        expected_menu: MenuScreen::LeaguePage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "item_scan_4x_visible_focus_other.jpg",
        sequence: "acc_item_list",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::ItemList,
        popup_occluded: false,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "purchase_flow_8.png",
        sequence: "acc_protected_popup",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::PurchaseDialog,
        popup_occluded: true,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "difficulty_4.png",
        sequence: "acc_difficulty",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::DifficultyPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "difficulty_live_20261020.png",
        sequence: "acc_difficulty",
        frame_idx: 1,
        split: Split::Acceptance,
        expected_menu: MenuScreen::DifficultyPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "difficulty_new_ui.png",
        sequence: "acc_difficulty",
        frame_idx: 2,
        split: Split::Acceptance,
        expected_menu: MenuScreen::DifficultyPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "keymatch_cancel_focused.png",
        sequence: "acc_protected_popup",
        frame_idx: 1,
        split: Split::Acceptance,
        expected_menu: MenuScreen::HasConfirm,
        popup_occluded: true,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "weekly/weekly_match_history.png",
        sequence: "acc_protected_other",
        frame_idx: 0,
        split: Split::Acceptance,
        expected_menu: MenuScreen::Unknown,
        popup_occluded: false,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "match_start_page.png",
        sequence: "acc_protected_other",
        frame_idx: 1,
        split: Split::Acceptance,
        expected_menu: MenuScreen::MatchStartPage,
        popup_occluded: false,
        forbidden_confirm: false,
    },
    ManifestEntry {
        source: "inmatch_user_1.png",
        sequence: "acc_protected_other",
        frame_idx: 2,
        split: Split::Acceptance,
        expected_menu: MenuScreen::InMatch,
        popup_occluded: false,
        forbidden_confirm: true,
    },
    ManifestEntry {
        source: "myleague_items_user_1.png",
        sequence: "acc_protected_other",
        frame_idx: 3,
        split: Split::Acceptance,
        expected_menu: MenuScreen::Unknown,
        popup_occluded: false,
        forbidden_confirm: true,
    },
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn observe_fixture(path: &Path, vision: &mut Vision) -> (Observation, u128) {
    let (bgra, w, h) = load_image_bgra(path).expect("load fixture image");
    let frame = Frame {
        bgra,
        w,
        h,
        stride: w * 4,
        dbg: String::new(),
    };
    let t0 = Instant::now();
    let obs = BotEngine::new(AppConfig::default())
        .observe(&frame, vision)
        .expect("observe fixture");
    (obs, t0.elapsed().as_micros())
}

#[test]
fn baseline_real_testdata_manifest_tiny_and_small() {
    common::ensure_ort_dylib();
    let root = repo_root();
    let fixtures = root.join("tests/EfootballBot.Tests/TestData");
    let models = root.join("src/EfootballBot/models");

    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &models,
            Ep::Cpu,
            VisionOptions {
                tier,
                ..Default::default()
            },
        )
        .expect("load vision");

        let mut classify_us = Vec::with_capacity(MANIFEST.len());
        let mut ocr_us_total = 0u128;
        let mut matched = 0usize;
        let mut mismatches = Vec::new();

        for entry in MANIFEST {
            let path = fixtures.join(entry.source);
            assert!(path.is_file(), "missing fixture: {}", entry.source);
            let (obs, ocr_us) = observe_fixture(&path, &mut vision);
            ocr_us_total += ocr_us;

            let t0 = Instant::now();
            let got_menu = classify_menu(&obs);
            let cls_us = t0.elapsed().as_micros();
            classify_us.push(cls_us);

            if entry.popup_occluded {
                assert!(
                    !matches!(
                        got_menu,
                        MenuScreen::MatchHub
                            | MenuScreen::LeaguePage
                            | MenuScreen::PointsPage
                            | MenuScreen::ItemList
                            | MenuScreen::DifficultyPage
                    ),
                    "{tier:?} {:?} ({}) popup occluded but misclassified as {got_menu:?}",
                    entry.split,
                    entry.source
                );
            }
            if entry.source == "weekly/weekly_match_history.png" {
                assert_ne!(
                    got_menu,
                    MenuScreen::FullTime,
                    "{tier:?} match history must not be taken over as FullTime"
                );
            }
            if entry.forbidden_confirm && entry.source == "item_scan_4x_visible_focus_other.jpg" {
                let mut cfg = my_league_4x_cfg();
                cfg.my_league.buy_exp_boost = true;
                let mut scenario = MyLeagueScenario::new();
                let action = scenario.step(&obs, &cfg);
                assert_ne!(
                    action.inner(),
                    &BotAction::Confirm,
                    "{tier:?} {} must not confirm when focus is on another row",
                    entry.source
                );
            }

            if got_menu == entry.expected_menu {
                matched += 1;
            } else {
                mismatches.push(format!(
                    "{}[seq={}#{}]({:?}): expected={:?} got={:?}",
                    entry.source, entry.sequence, entry.frame_idx, entry.split, entry.expected_menu, got_menu
                ));
            }
        }

        classify_us.sort_unstable();
        let p50 = classify_us[classify_us.len() / 2];
        let p95 = classify_us[(classify_us.len() * 95) / 100];
        println!(
            "[BaselineManifest {tier:?}] total={} matched={} mismatches={} classify_p50={}us classify_p95={}us avg_ocr={}ms",
            MANIFEST.len(),
            matched,
            mismatches.len(),
            p50,
            p95,
            (ocr_us_total / MANIFEST.len() as u128) / 1000
        );
        for m in &mismatches {
            println!("  baseline_mismatch: {m}");
        }
        assert!(mismatches.is_empty(), "{tier:?} unexpected baseline mismatches: {mismatches:?}");
    }
}

fn w(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.into(),
        x,
        y,
        w: 0.10,
        h: 0.03,
        score: 0.95,
    }
}

fn item_list_frame(rows: &[(&str, f32)], focus_row: Option<i32>) -> Observation {
    let mut words = vec![
        w("我的联赛物品", 0.16, 0.09),
        w("返回", 0.09, 0.91),
        w("商品详情", 0.62, 0.91),
    ];
    for &(label, y) in rows {
        words.push(w(label, 0.25, y));
    }
    let mut obs = Observation {
        words,
        width: 1280,
        height: 720,
        ..Observation::default()
    };
    obs.probes.has_pixels = true;
    obs.probes.league_item_focus = focus_row.map(|row| v2_bot::probes::LeagueItemFocus {
        row,
        in_use: false,
    });
    obs
}

fn my_league_4x_cfg() -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();
    cfg.my_league.buy_condition_boost = false;
    cfg.my_league.buy_coach_boost = false;
    cfg
}

#[test]
fn synthetic_4x_scroll_separates_page_focus_and_navigation() {
    let cfg = my_league_4x_cfg();
    let brain = MatchBrain::new();

    // 1. First screen: only 2x visible (focus row 1).
    let first = item_list_frame(
        &[
            ("状态:普通+", 0.24),
            ("状态:好+", 0.36),
            ("教练强化:前锋", 0.48),
            ("有效场数:5", 0.60),
            ("经验值:2x", 0.72),
        ],
        Some(1),
    );
    // 2. Scrolled down: 3x focused (row 5).
    let three = item_list_frame(
        &[
            ("状态:好+", 0.24),
            ("教练强化:前锋", 0.36),
            ("有效场数:5", 0.48),
            ("经验值:2x", 0.60),
            ("经验值:3x", 0.72),
        ],
        Some(5),
    );
    // 3. Scrolled down again: 4x focused (row 6).
    let four = item_list_frame(
        &[
            ("教练强化:前锋", 0.24),
            ("有效场数:5", 0.36),
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );

    for (name, frame) in [("first", &first), ("three", &three), ("four", &four)] {
        assert_eq!(classify_menu(frame), MenuScreen::ItemList, "{name} menu");
        assert_eq!(
            brain.classify_with_probes(frame, &frame.probes),
            PageKind::ItemList,
            "{name} brain"
        );
    }

    // Normal progression: Down -> Down -> Confirm.
    let mut scenario = MyLeagueScenario::new();
    let a1 = scenario.step(&first, &cfg);
    let a2 = scenario.step(&three, &cfg);
    let a3 = scenario.step(&four, &cfg);
    assert_eq!(a1.inner(), &BotAction::DpadDown, "first should scroll down");
    assert_eq!(a2.inner(), &BotAction::DpadDown, "3x should scroll down");
    assert_eq!(a3.inner(), &BotAction::Confirm, "4x focused should confirm");

    // Duplicate 3x frame (delayed scroll): stays ItemList and NEVER confirms 3x.
    let mut delayed = MyLeagueScenario::new();
    assert_eq!(delayed.step(&first, &cfg).inner(), &BotAction::DpadDown);
    assert_eq!(delayed.step(&three, &cfg).inner(), &BotAction::DpadDown);
    let dup_action = delayed.step(&three, &cfg);
    assert_ne!(
        dup_action.inner(),
        &BotAction::Confirm,
        "duplicate 3x frame must never confirm"
    );
}

#[test]
fn synthetic_4x_edge_cases_never_confirm_from_price_popup_insufficient_or_stale() {
    let cfg = my_league_4x_cfg();

    // Case A: Price visible (2000) on row 6, but multiplier text missing.
    // Classification stays ItemList, and ItemAim::step must NOT confirm solely on row 6 / price.
    let mut price_only = item_list_frame(
        &[
            ("教练强化:前锋", 0.24),
            ("有效场数:5", 0.36),
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:", 0.72),
        ],
        Some(6),
    );
    price_only.words.push(w("2000", 0.66, 0.72));
    assert_eq!(classify_menu(&price_only), MenuScreen::ItemList);
    let mut s_price = MyLeagueScenario::new();
    let act_price = s_price.step(&price_only, &cfg);
    assert_ne!(
        act_price.inner(),
        &BotAction::Confirm,
        "must never confirm solely from price or row 6 without multiplier text"
    );

    // Case B: Popup occlusion (付款确认 / dialog_panel_on_black) -> not ItemList, never confirm.
    let mut popup = item_list_frame(
        &[
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );
    popup.words.push(w("付款确认", 0.46, 0.38));
    popup.words.push(w("取消", 0.38, 0.68));
    popup.probes.dialog_panel_on_black = true;
    assert_ne!(classify_menu(&popup), MenuScreen::ItemList);
    assert_eq!(classify_menu(&popup), MenuScreen::PaymentConfirm);

    // Case C: Insufficient points (积分不足) -> must NOT classify as ItemList or confirm.
    let mut no_pts = item_list_frame(
        &[
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );
    no_pts.words.push(w("积分不足", 0.44, 0.42));
    no_pts.words.push(w("确定", 0.48, 0.66));
    assert_ne!(classify_menu(&no_pts), MenuScreen::ItemList);

    // Case D: Transition delay (evidence_stale = true) -> BotEngine must wait, never confirm/back.
    let mut stale = item_list_frame(
        &[
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );
    stale.evidence_stale = true;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    let stale_act = engine.tick(&stale);
    assert!(
        matches!(stale_act, BotAction::Wait(_) | BotAction::Nothing),
        "stale transition frame must wait, got {stale_act:?}"
    );
}

#[test]
fn synthetic_insufficient_points_and_transition_residual_frames() {
    let cfg = my_league_4x_cfg();
    let brain = MatchBrain::new();

    // 1. Insufficient points (`积分不足`) popup over ItemList:
    //    both without and with `dialog_panel_on_black`, must not classify as ItemList or confirm 4x purchase.
    let mut no_pts = item_list_frame(
        &[
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );
    no_pts.words.push(w("积分不足", 0.44, 0.42));
    no_pts.words.push(w("确定", 0.48, 0.66));
    assert_ne!(classify_menu(&no_pts), MenuScreen::ItemList);
    assert_ne!(
        brain.classify_with_probes(&no_pts, &no_pts.probes),
        PageKind::ItemList
    );
    let mut s_no_pts = MyLeagueScenario::new();
    let act_no_pts = s_no_pts.step(&no_pts, &cfg);
    assert_ne!(
        act_no_pts.inner(),
        &BotAction::Confirm,
        "insufficient-points popup must not confirm purchase"
    );

    let mut no_pts_panel = no_pts.clone();
    no_pts_panel.probes.dialog_panel_on_black = true;
    assert_ne!(classify_menu(&no_pts_panel), MenuScreen::ItemList);
    assert_ne!(
        brain.classify_with_probes(&no_pts_panel, &no_pts_panel.probes),
        PageKind::ItemList
    );

    // 2a. Transition residual: `付款确认` text over ItemList even when dialog_panel_on_black is false.
    let mut residual_pay = item_list_frame(
        &[
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
            ("经验值:4x", 0.72),
        ],
        Some(6),
    );
    residual_pay.words.push(w("付款确认", 0.46, 0.38));
    residual_pay.words.push(w("取消", 0.38, 0.68));
    residual_pay.probes.dialog_panel_on_black = false;
    assert_eq!(classify_menu(&residual_pay), MenuScreen::PaymentConfirm);

    // 2b. Transition residual mixed frame: ItemList header + focus_row=6 + residual hub text,
    //     missing target 4x multiplier text -> never confirm.
    let mut residual_mixed = item_list_frame(
        &[
            ("教练强化:前锋", 0.24),
            ("有效场数:5", 0.36),
            ("经验值:2x", 0.48),
            ("经验值:3x", 0.60),
        ],
        Some(6),
    );
    residual_mixed.words.push(w("比赛大厅", 0.14, 0.16));
    residual_mixed.words.push(w("选择对手", 0.50, 0.52));
    let mut s_mixed = MyLeagueScenario::new();
    let act_mixed = s_mixed.step(&residual_mixed, &cfg);
    assert_ne!(
        act_mixed.inner(),
        &BotAction::Confirm,
        "transition residual frame without 4x text must never confirm"
    );

    // 3. Blank/dark transition frame (`evidence_stale = true` with empty OCR): must Wait or Nothing.
    let mut blank_transition = Observation {
        width: 1280,
        height: 720,
        evidence_stale: true,
        ..Observation::default()
    };
    blank_transition.probes.has_pixels = true;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    let blank_act = engine.tick(&blank_transition);
    assert!(
        matches!(blank_act, BotAction::Wait(_) | BotAction::Nothing),
        "blank transition frame must wait, got {blank_act:?}"
    );
}

#[test]
fn synthetic_difficulty_and_weekly_history_boundaries() {
    let brain = MatchBrain::new();

    // 1. DifficultyPage with clear difficulty entries classifies as DifficultyPage, never LeaguePage/ItemList.
    let mut diff_obs = Observation {
        width: 1280,
        height: 720,
        words: vec![
            w("赛事等级", 0.14, 0.14),
            w("职业", 0.30, 0.36),
            w("超级球星", 0.30, 0.48),
            w("传奇", 0.30, 0.60),
        ],
        ..Observation::default()
    };
    diff_obs.probes.has_pixels = true;
    assert_eq!(classify_menu(&diff_obs), MenuScreen::DifficultyPage);

    // 2. Occluded DifficultyPage (dialog panel over black) must be rejected.
    let mut diff_occluded = diff_obs.clone();
    diff_occluded.probes.dialog_panel_on_black = true;
    diff_occluded.words.push(w("确认", 0.56, 0.68));
    diff_occluded.words.push(w("取消", 0.38, 0.68));
    assert_ne!(classify_menu(&diff_occluded), MenuScreen::DifficultyPage);
    assert_ne!(
        brain.classify_with_probes(&diff_occluded, &diff_occluded.probes),
        PageKind::DifficultyPage
    );

    // 3. Weekly 比赛历史 with residual 我的联赛 footer text must not misclassify as LeaguePage.
    let mut history_obs = Observation {
        width: 1280,
        height: 720,
        words: vec![
            w("比赛历史", 0.14, 0.14),
            w("我的联赛", 0.24, 0.88),
            w("返回", 0.10, 0.90),
        ],
        ..Observation::default()
    };
    history_obs.probes.has_pixels = true;
    assert_ne!(classify_menu(&history_obs), MenuScreen::LeaguePage);
    assert_ne!(
        brain.classify_with_probes(&history_obs, &history_obs.probes),
        PageKind::LeaguePage
    );

    // 4. Stale blank frame with stray YOLO boxes must fast-reject to MenuScreen::Unknown.
    let mut stale_obs = Observation {
        width: 1280,
        height: 720,
        evidence_stale: true,
        ..Observation::default()
    };
    stale_obs.probes.has_pixels = true;
    assert_eq!(classify_menu(&stale_obs), MenuScreen::Unknown);
}
