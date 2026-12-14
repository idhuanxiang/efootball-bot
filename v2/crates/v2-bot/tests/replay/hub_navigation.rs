//! Navigation replays through the public scenario API. These are modeled sequences,
//! not recorded input sessions: the anchor layouts/focuses below are transcribed
//! from repository and Colab training captures, with synthesized transitions between them.
//! They do not exercise the OCR model, pixel probe, or a live controller.

use v2_bot::hub_tiles::{is_focused_on_target, title_at_slot, visible_tile_slot};
use v2_bot::scenarios::{AiLadderScenario, MyLeagueScenario, WeeklyScenario};
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.into(),
        x,
        y,
        w: 0.09,
        h: 0.04,
        score: 0.95,
    }
}

fn page(labels: &[(&str, f32, f32)]) -> Observation {
    Observation {
        words: labels.iter().map(|&(s, x, y)| word(s, x, y)).collect(),
        width: 1280,
        height: 720,
        ..Observation::default()
    }
}

fn hub(tiles: &[(&str, f32, f32)], focus: usize) -> Observation {
    let mut obs = page(tiles);
    obs.words.push(word("比赛", 0.08, 0.08));
    obs.focused_hub_slot = Some(focus);
    obs
}

const TOURNAMENT: &str = "锦标赛";
const ACTIVITY: &str = "活动";
const LADDER: &str = "eFootball联赛";
const STARTER: &str = "初出茅庐";
const LEAGUE: &str = "我的联赛";

fn left_layout(focus: usize) -> Observation {
    // Colab dataset: images/train/s20261202_MatchHub_0182.jpg
    hub(
        &[
            (TOURNAMENT, 0.07, 0.70),
            (ACTIVITY, 0.37, 0.70),
            (LADDER, 0.67, 0.71),
        ],
        focus,
    )
}

fn right_layout(focus: usize) -> Observation {
    // Colab dataset: images/train/s20261203_MatchHub_0291.jpg and ...0292.jpg
    hub(
        &[
            (LADDER, 0.08, 0.70),
            (STARTER, 0.37, 0.71),
            (LEAGUE, 0.68, 0.42),
        ],
        focus,
    )
}

fn no_tournament_layout(focus: usize) -> Observation {
    // training/dataset/images/train/s20261128_train_match_hub_032312_349_train_match_hub_1280x720.jpg
    hub(
        &[
            (ACTIVITY, 0.08, 0.70),
            (LADDER, 0.38, 0.71),
            (LEAGUE, 0.68, 0.42),
        ],
        focus,
    )
}

fn league_home() -> Observation {
    page(&[
        (LEAGUE, 0.08, 0.08),
        ("前往比赛", 0.46, 0.52),
        ("赛程表", 0.24, 0.62),
        ("使用的物品", 0.45, 0.76),
    ])
}

fn assert_card(obs: &Observation, target: &str, slot: Option<usize>, selected: &str) {
    assert_eq!(visible_tile_slot(obs, target), slot);
    assert_eq!(
        title_at_slot(obs, obs.focused_hub_slot.unwrap()).as_deref(),
        Some(selected),
    );
    assert_eq!(
        is_focused_on_target(obs, obs.focused_hub_slot, target),
        Some(selected == target),
    );
}

#[test]
fn weekly_returns_from_other_modes_and_relocates_when_the_left_card_disappears() {
    let league_home = league_home();
    let ai_home = page(&[
        ("组别8", 0.10, 0.10),
        ("组别分布", 0.50, 0.10),
        ("前往比赛", 0.46, 0.52),
    ]);
    let cfg = AppConfig::default();
    for residual in [league_home, ai_home] {
        let mut weekly = WeeklyScenario::new();
        assert_eq!(
            weekly.step(&residual, &cfg),
            BotAction::Back.with_wait(2400)
        );

        let target_offscreen = right_layout(2);
        assert_card(&target_offscreen, ACTIVITY, None, LEAGUE);
        assert_eq!(weekly.step(&target_offscreen, &cfg), BotAction::Wait(500));
        assert_eq!(
            weekly.step(&target_offscreen, &cfg),
            BotAction::DpadLeft.with_wait(350)
        );

        let target_one = left_layout(2);
        assert_card(&target_one, ACTIVITY, Some(1), LADDER);
        assert_eq!(
            weekly.step(&target_one, &cfg),
            BotAction::DpadLeft.with_wait(350)
        );

        // Tournament disappeared. The highlight is still on the ladder card,
        // although slot 1 held the target on the previous frame. Re-read offsets.
        let target_zero = no_tournament_layout(1);
        assert_card(&target_zero, ACTIVITY, Some(0), LADDER);
        assert_eq!(
            weekly.step(&target_zero, &cfg),
            BotAction::DpadLeft.with_wait(350)
        );

        let focused = no_tournament_layout(0);
        assert_card(&focused, ACTIVITY, Some(0), ACTIVITY);
        assert_eq!(
            weekly.step(&focused, &cfg),
            BotAction::Confirm
        );
        let events = page(&[
            (ACTIVITY, 0.50, 0.03),
            ("对阵AI", 0.25, 0.08),
            ("对阵玩家", 0.75, 0.08),
            ("奖励", 0.50, 0.60),
        ]);
        assert_eq!(weekly.step(&events, &cfg), BotAction::DpadDown);
    }
}

#[test]
fn league_scrolls_right_when_target_is_offscreen_and_waits_for_the_correct_card() {
    let cfg = AppConfig::default();
    let mut league = MyLeagueScenario::new();
    let hidden = left_layout(2);
    assert_card(&hidden, LEAGUE, None, LADDER);
    assert_eq!(league.step(&hidden, &cfg), BotAction::Wait(500));
    assert_eq!(league.step(&hidden, &cfg), BotAction::DpadRight.with_wait(450));
    let neighbor = right_layout(1);
    assert_card(&neighbor, LEAGUE, Some(2), STARTER);
    assert_eq!(
        league.step(&neighbor, &cfg),
        BotAction::DpadRight.with_wait(450)
    );
    // The first press did not move focus in this replay.
    assert_eq!(
        league.step(&neighbor, &cfg),
        BotAction::DpadRight.with_wait(450)
    );
    let focused = right_layout(2);
    assert_card(&focused, LEAGUE, Some(2), LEAGUE);
    assert_eq!(
        league.step(&focused, &cfg),
        BotAction::Confirm.with_wait(1500)
    );
    assert_eq!(league.step(&league_home(), &cfg), BotAction::DpadLeft);
}

#[test]
fn ladder_rechecks_current_focus_after_tournament_card_is_inserted() {
    let cfg = AppConfig::default();
    let mut ladder = AiLadderScenario::new();
    let initial = no_tournament_layout(0);
    assert_card(&initial, LADDER, Some(1), ACTIVITY);
    assert_eq!(ladder.step(&initial, &cfg), BotAction::Wait(500));
    assert_eq!(
        ladder.step(&initial, &cfg),
        BotAction::DpadRight.with_wait(350)
    );

    let mut inserted = left_layout(1);
    assert_card(&inserted, LADDER, Some(2), ACTIVITY);
    inserted.evidence_stale = true;
    assert_eq!(ladder.step(&inserted, &cfg), BotAction::Wait(350));
    inserted.evidence_stale = false;
    assert_eq!(
        ladder.step(&inserted, &cfg),
        BotAction::DpadRight.with_wait(350)
    );

    let focused = left_layout(2);
    assert_card(&focused, LADDER, Some(2), LADDER);
    assert_eq!(
        ladder.step(&focused, &cfg),
        BotAction::Confirm.with_wait(1500)
    );
    let category = page(&[
        ("对阵AI类别", 0.50, 0.10),
        ("联赛", 0.30, 0.50),
        ("杯赛", 0.60, 0.50),
    ]);
    assert_eq!(ladder.step(&category, &cfg), BotAction::Wait(800));
    assert_eq!(ladder.step(&category, &cfg), BotAction::DpadLeft);
}

#[test]
fn hub_entry_rejects_tournament_confirm_and_unrecognized_destination_in_all_modes() {
    let cfg = AppConfig::default();
    let tournament = page(&[
        (TOURNAMENT, 0.10, 0.10),
        ("自定义锦标赛", 0.4, 0.45),
        ("确认", 0.50, 0.82),
    ]);
    let unknown = page(&[
        ("欧洲", 0.10, 0.10),
        ("苏格兰足球超级联赛", 0.40, 0.50),
        ("返回", 0.10, 0.90),
    ]);
    for (mut scenario, focused) in [
        (Box::new(WeeklyScenario::new()) as Box<dyn Scenario>, left_layout(1)),
        (Box::new(AiLadderScenario::new()) as Box<dyn Scenario>, left_layout(2)),
        (Box::new(MyLeagueScenario::new()) as Box<dyn Scenario>, right_layout(2)),
    ] {
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Wait(500));
        assert!(scenario.step(&focused, &cfg).is_confirm());
        let mut stale = tournament.clone();
        stale.evidence_stale = true;
        assert!(matches!(scenario.step(&stale, &cfg), BotAction::Wait(_)));
        for _ in 0..4 {
            assert!(scenario.step(&tournament, &cfg).is_back());
        }
        assert!(!scenario.step(&unknown, &cfg).is_confirm());
    }
}

#[test]
fn unknown_destination_waits_then_backs_out_before_shared_confirmation() {
    let cfg = AppConfig::default();
    let unknown = page(&[("苏格兰足球超级联赛", 0.40, 0.50), ("返回", 0.10, 0.90)]);
    for (mut scenario, focused) in [
        (Box::new(WeeklyScenario::new()) as Box<dyn Scenario>, left_layout(1)),
        (Box::new(AiLadderScenario::new()) as Box<dyn Scenario>, left_layout(2)),
        (Box::new(MyLeagueScenario::new()) as Box<dyn Scenario>, right_layout(2)),
    ] {
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Wait(500));
        assert!(scenario.step(&focused, &cfg).is_confirm());
        if scenario.id() == "intlweekly" {
            // Weekly keeps observing early, but does not start fallback during the settling window.
            for _ in 0..4 {
                assert!(matches!(scenario.step(&unknown, &cfg), BotAction::Wait(_)));
            }
            continue;
        }
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert!(scenario.step(&unknown, &cfg).is_back());
        assert!(scenario.step(&unknown, &cfg).is_back());
    }
}

#[test]
fn league_keeps_recovering_when_controller_selection_goes_back_to_another_wrong_page() {
    let cfg = AppConfig::default();
    let mut league = MyLeagueScenario::new();
    let focused = right_layout(2);
    assert_eq!(league.step(&focused, &cfg), BotAction::Wait(500));
    assert!(league.step(&focused, &cfg).is_confirm());

    let controllers = page(&[
        ("主场", 0.20, 0.10),
        ("客场", 0.70, 0.10),
        ("添加控制器", 0.25, 0.40),
    ]);
    assert!(league.step(&controllers, &cfg).is_back());

    let region = page(&[
        ("欧洲", 0.20, 0.10),
        ("返回", 0.10, 0.90),
        ("设置", 0.30, 0.90),
        ("随机", 0.50, 0.90),
    ]);
    assert!(league.step(&region, &cfg).is_back());
    assert!(!league.step(&right_layout(1), &cfg).is_confirm());
}

#[test]
fn remaining_on_hub_after_confirm_waits_before_moving_again() {
    let cfg = AppConfig::default();
    for (mut scenario, focused) in [
        (Box::new(WeeklyScenario::new()) as Box<dyn Scenario>, left_layout(1)),
        (Box::new(AiLadderScenario::new()) as Box<dyn Scenario>, left_layout(2)),
        (Box::new(MyLeagueScenario::new()) as Box<dyn Scenario>, right_layout(2)),
    ] {
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Wait(500));
        assert!(scenario.step(&focused, &cfg).is_confirm());
        for _ in 0..2 {
            assert!(matches!(scenario.step(&focused, &cfg), BotAction::Wait(_)));
        }
    }
}

#[test]
fn c_edition_hub_frames_preserve_focus_and_target_direction() {
    for tier in [v2_core::config::OcrModelTier::Tiny, v2_core::config::OcrModelTier::Small] {
        assert_hub_frame_navigation(tier);
    }
}

fn assert_hub_frame_navigation(tier: v2_core::config::OcrModelTier) {
    use std::path::Path;
    use v2_bot::hub_tiles::plan_one_shot_move;
    use v2_bot::probes::{compute_screen_probes, find_focused_slot_with_diag};
    use v2_vision::{Frame, Vision, VisionOptions};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    let fixtures = root.join("tests/EfootballBot.Tests/TestData");
    crate::common::ensure_ort_dylib();
    let mut vision = Vision::from_models_dir(
        &models,
        v2_vision::default_ep(),
        VisionOptions { tier, ..VisionOptions::default() },
    )
        .expect("load vision");
    assert_eq!(vision.ocr_engine(), v2_core::config::OcrEngineKind::RustOcr);
    let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join("intlboot/boot_splash.png"))
        .expect("C edition login screen");
    let boot = Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
    let words = vision.recognize(&boot.as_bgra()).expect("login OCR");
    let obs = Observation { words, width: w, height: h, ..Observation::default() };
    assert_eq!(v2_bot::scenarios::classify_menu(&obs), v2_bot::scenarios::MenuScreen::TitleScreen);

    // C# HubTileFocusTests uses these exact same screenshots and expected slots.
    for (name, target, expected_slot, expected_delta) in [
        ("matchhub_user_1.png", ACTIVITY, 0, 1),
        ("matchhub_user_2.png", LEAGUE, 2, 0),
        ("matchhub_after_category_exit.png", LEAGUE, 2, 2),
        ("matchhub_focus_friends.png", LEAGUE, 2, -2),
    ] {
        let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(name)).expect(name);
        let frame = Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
        let (focus, diag) = find_focused_slot_with_diag(&frame);
        assert_eq!(focus, Some(expected_slot), "{name}: {diag}");
        let words = vision.recognize(&frame.as_bgra()).expect(name);
        let probes = compute_screen_probes(&frame, &words);
        let obs = Observation { words, probes, focused_hub_slot: focus, width: w, height: h,
            ..Observation::default() };
        let plan = plan_one_shot_move(&obs, focus, target, &diag);
        assert_eq!(plan.as_ref().map(|plan| plan.delta), Some(expected_delta), "{name}: {plan:?}, OCR: {}", obs.joined_text());
        let cfg = AppConfig::default();
        let mut scenario: Box<dyn Scenario> = if target == ACTIVITY {
            Box::new(WeeklyScenario::new())
        } else {
            Box::new(MyLeagueScenario::new())
        };
        assert_eq!(scenario.step(&obs, &cfg), BotAction::Wait(500), "{name}: {}", obs.joined_text());
        let expected_action = match expected_delta {
            0 => BotAction::Confirm,
            d if d > 0 => BotAction::DpadRight,
            _ => BotAction::DpadLeft,
        };
        assert_eq!(scenario.step(&obs, &cfg).inner(), &expected_action, "{name}: {diag}");
    }
}
