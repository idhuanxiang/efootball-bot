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
            BotAction::Confirm.with_wait(2800)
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
    assert_eq!(league.step(&hidden, &cfg), BotAction::DpadRight);
    let neighbor = right_layout(1);
    assert_card(&neighbor, LEAGUE, Some(2), STARTER);
    assert_eq!(
        league.step(&neighbor, &cfg),
        BotAction::DpadRight.with_wait(1200)
    );
    // The first batch's last press did not move focus in this replay.
    assert_eq!(
        league.step(&neighbor, &cfg),
        BotAction::DpadRight.with_wait(1200)
    );
    let focused = right_layout(2);
    assert_card(&focused, LEAGUE, Some(2), LEAGUE);
    assert_eq!(
        league.step(&focused, &cfg),
        BotAction::Confirm.with_wait(2800)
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
        BotAction::Confirm.with_wait(2800)
    );
    let category = page(&[
        ("对阵AI类别", 0.50, 0.10),
        ("联赛", 0.30, 0.50),
        ("杯赛", 0.60, 0.50),
    ]);
    assert_eq!(ladder.step(&category, &cfg), BotAction::Wait(800));
    assert_eq!(ladder.step(&category, &cfg), BotAction::DpadLeft);
}
