mod common;

#[test]
#[ignore = "KEY_DIFFICULTY_FRAME: five choices, Legend checked, Confirm focused"]
fn restricted_five_row_key_match() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    let path = std::env::var("KEY_DIFFICULTY_FRAME").unwrap();
    let (bgra, w, h) = load_image_bgra(Path::new(&path)).unwrap();
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(&root.join("src/EfootballBot/models"), Ep::Cpu,
            VisionOptions { tier, ..Default::default() }).unwrap();
        let words = vision.recognize(&frame.as_bgra()).unwrap();
        let probes = compute_screen_probes(&frame, &words);
        let p = probes.league_difficulty;
        assert_eq!((p.rows, p.checked, p.focus), (124, Some(6), Some(LeagueDifficultyFocus::Confirm)),
            "{tier:?} {:?}", words.iter().map(|w| &w.text).collect::<Vec<_>>());
        let mut cfg = v2_core::AppConfig::default();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        let mut s = MyLeagueScenario::new();
        let obs = Observation { words, probes, ..Default::default() };
        assert_eq!(s.step(&obs, &cfg).inner(), &BotAction::DpadUp);
        assert!(s.next_match_is_key(), "{tier:?} {:?}", obs.words.iter().map(|w| &w.text).collect::<Vec<_>>());
        cfg.my_league.key_match_difficulty = "传奇".into();
        assert!(MyLeagueScenario::new().step(&obs, &cfg).is_confirm());
    }
}

use std::path::Path;
use v2_bot::probes::{compute_screen_probes, LeagueDifficultyFocus};
use v2_bot::scenarios::my_league::MyLeagueScenario;
use v2_bot::{BotAction, Observation, Scenario};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

#[test]
fn league_difficulty_real_frames_separate_cursor_from_check() {
    use LeagueDifficultyFocus::{Confirm, Row};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let fixtures = root.join("tests/EfootballBot.Tests/TestData");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        crate::common::ensure_ort_dylib();
        let mut vision = Vision::from_models_dir(
            &root.join("src/EfootballBot/models"), Ep::Cpu,
            VisionOptions { tier, ..Default::default() },
        ).unwrap();
        for (name, focus, checked) in [
            ("difficulty_2.png", Confirm, 6),
            ("difficulty_3.png", Row(0), 6),
            ("difficulty_4.png", Row(0), 0),
            ("difficulty_live_20261020.png", Row(0), 6),
            ("difficulty_new_ui.png", Row(6), 6),
        ] {
            let (bgra, w, h) = load_image_bgra(&fixtures.join(name)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let words = vision.recognize(&frame.as_bgra()).unwrap();
            let probes = compute_screen_probes(&frame, &words);
            let p = probes.league_difficulty;
            assert_eq!(p.focus, Some(focus), "{tier:?}: {name}");
            assert_eq!(p.checked, Some(checked), "{tier:?}: {name}");
            if name == "difficulty_2.png" {
                let obs = Observation { probes, words, ..Default::default() };
                let mut config = v2_core::AppConfig::default();
                config.my_league.difficulty = "新手".to_string();
                let mut scenario = MyLeagueScenario::new();
                assert_eq!(scenario.step(&obs, &config), BotAction::DpadUp.with_wait(380));
            }
        }
    }
}

#[test]
fn league_missing_target_row_moves_once_and_still_requires_fresh_evidence() {
    use v2_bot::{probes::LeagueDifficultyProbe, Word};
    use LeagueDifficultyFocus::{Confirm, Row};
    let w = |text: &str, y| Word { text: text.into(), x: 0.30, y, h: 0.04, w: 0.15, score: 0.99 };
    let mut obs = Observation { words: vec![
        w("选择赛事等级", 0.10), w("新手", 0.30), w("业余", 0.38), w("取消", 0.80), w("确定", 0.80),
    ], ..Default::default() };
    obs.probes.league_difficulty = LeagueDifficultyProbe { rows: 0b11, checked: Some(0), focus: Some(Row(0)) };
    let mut cfg = v2_core::AppConfig::default();
    cfg.my_league.difficulty = "传奇".into();
    let mut scenario = MyLeagueScenario::new();
    assert_eq!(scenario.step(&obs, &cfg), BotAction::DpadDown.with_wait(420));
    assert_eq!(scenario.step(&obs, &cfg), BotAction::Wait(500));
    obs.probes.league_difficulty.focus = Some(Row(1));
    assert_eq!(scenario.step(&obs, &cfg), BotAction::DpadDown.with_wait(420));
    obs.words.push(w("传奇", 0.64));
    obs.probes.league_difficulty = LeagueDifficultyProbe { rows: 0b1000011, checked: Some(6), focus: Some(Confirm) };
    assert_eq!(scenario.step(&obs, &cfg), BotAction::Confirm.with_wait(1200));
    assert_eq!(scenario.step(&obs, &cfg), BotAction::Wait(650));
}
