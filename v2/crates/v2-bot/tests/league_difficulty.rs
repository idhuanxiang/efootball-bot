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
