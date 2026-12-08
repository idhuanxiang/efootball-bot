use std::path::Path;

use v2_bot::engine::BotEngine;
use v2_bot::scenarios::weekly::{classify_weekly, is_main_reward_done, WeeklyScenario, WkScreen};
use v2_bot::{BotAction, Observation, Scenario};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{default_ep, load_image_bgra, Frame, Vision, VisionOptions};

fn observe(vision: &mut Vision, config: &AppConfig, root: &Path, name: &str) -> Observation {
    let path = root
        .join("tests/EfootballBot.Tests/TestData/weekly")
        .join(name);
    let (bgra, w, h) = load_image_bgra(&path).expect("weekly screenshot fixture");
    BotEngine::new(config.clone())
        .observe(
            &Frame {
                w,
                h,
                stride: w * 4,
                bgra,
                dbg: String::new(),
            },
            vision,
        )
        .expect("capture-to-observation pipeline")
}

#[test]
fn weekly_reward_and_intro_screen_regression_in_both_shipping_tiers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut config = AppConfig::default();
        config.ocr_tier = tier;
        let mut vision = Vision::from_models_dir(
            &models,
            default_ep(),
            VisionOptions {
                tier,
                line_reread: false,
                ..VisionOptions::default()
            },
        )
        .expect("load bundled ONNX models using ORT_DYLIB_PATH");
        assert_eq!(vision.ocr_tier(), tier, "do not silently test Small twice");

        for name in ["weekly_home_titani_done.png", "weekly_reward_done.png"] {
            let mut done = observe(&mut vision, &config, &root, name);
            assert_eq!(
                classify_weekly(&done),
                WkScreen::EventHome,
                "{tier:?} {name}"
            );
            assert!(
                done.probes.weekly_main_reward_green_check,
                "{tier:?} {name}"
            );
            // Exercise the text path, not a pass caused by the already-good pixel probe.
            done.probes.weekly_main_reward_green_check = false;
            assert!(
                done.contains_joined("获得的主要奖励"),
                "{tier:?} {name}: {}",
                done.joined_text()
            );
            assert!(is_main_reward_done(&done), "{tier:?} {name}");
            let mut scenario = WeeklyScenario::new();
            assert_eq!(scenario.step(&done, &config), BotAction::Wait(800));
            assert_eq!(scenario.step(&done, &config), BotAction::Wait(600));
            assert_eq!(scenario.step(&done, &config), BotAction::Back);
            assert!(scenario.done_slots().contains(&scenario.slot_index()));
        }

        let pending = observe(&mut vision, &config, &root, "weekly_event_home.png");
        assert_eq!(classify_weekly(&pending), WkScreen::EventHome, "{tier:?}");
        assert!(!is_main_reward_done(&pending), "{tier:?}");
        let mut scenario = WeeklyScenario::new();
        assert_eq!(scenario.step(&pending, &config), BotAction::Wait(800));
        assert_eq!(scenario.step(&pending, &config), BotAction::Wait(600));
        assert_eq!(scenario.step(&pending, &config), BotAction::PressX);
        assert!(scenario.done_slots().is_empty());

        let intro = observe(&mut vision, &config, &root, "weekly_intro_vsai_body.png");
        assert!(
            intro.contains_joined("这是一个对阵AI活动"),
            "{tier:?}: {}",
            intro.joined_text()
        );
        assert_eq!(classify_weekly(&intro), WkScreen::EventIntro, "{tier:?}");
    }
}
