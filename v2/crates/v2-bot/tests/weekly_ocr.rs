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

#[test]
fn sampling_consumer_gets_exact_capture_and_rejects_cached_evidence() {
    use v2_input::pad::{PadSink, PadState};
    use v2_vision::Capturer;

    struct FixtureCapture {
        frame: Option<Frame>,
        returned: Vec<Vec<u8>>,
    }
    impl FixtureCapture {
        fn new(frame: Option<Frame>) -> Self {
            Self { frame, returned: Vec::new() }
        }
    }
    impl Capturer for FixtureCapture {
        fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
            Ok(self.frame.take())
        }
        fn backend_name(&self) -> &'static str {
            "test"
        }
        fn recycle(&mut self, buf: Vec<u8>) {
            self.returned.push(buf);
        }
    }

    struct NoInput;
    impl PadSink for NoInput {
        fn publish(&mut self, _: &PadState) {}
        fn heartbeat(&mut self, _: u64) {}
        fn panic_release(&mut self) {}
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(
        &root.join("src/EfootballBot/models"),
        default_ep(),
        VisionOptions::default(),
    )
    .expect("load bundled OCR and YOLO");
    let file = root.join("tests/EfootballBot.Tests/TestData/weekly/weekly_event_home.png");
    let (bgra, w, h) = load_image_bgra(&file).expect("load fixture");
    let make_frame = || Frame {
        w,
        h,
        stride: w * 4,
        bgra: bgra.clone(),
        dbg: "fixture_capture".into(),
    };
    let mut cfg = AppConfig::default();
    cfg.yolo.enabled = true;
    cfg.timing.ocr_interval_ms = 60_000;
    let expected = BotEngine::new(cfg.clone())
        .observe(&make_frame(), &mut vision)
        .expect("infer directly from fixture");
    let mut engine = BotEngine::new(cfg);
    let mut paired = None;
    let mut capture = FixtureCapture::new(Some(make_frame()));
    engine
        .run_step_with_sample(
            &mut capture,
            &mut vision,
            &mut NoInput,
            Some(|sample| paired = Some(sample)),
        )
        .expect("process capture");
    assert!(capture.returned.is_empty(), "sample owns the original buffer");
    let (frame, obs, _) = paired.expect("fresh inference yields a sample").into_parts();
    assert_eq!(frame.bgra, bgra);
    assert!(!expected.words.is_empty());
    assert_eq!(obs.joined_text(), expected.joined_text());
    assert_eq!(obs.detects.len(), expected.detects.len());

    for (frame, expect_recycle) in [(None, false), (Some(make_frame()), true)] {
        let mut capture = FixtureCapture::new(frame);
        engine
            .run_step_with_sample(
                &mut capture,
                &mut vision,
                &mut NoInput,
                Some(|_| panic!("no new evidence must not yield a training sample")),
            )
            .expect("no sample is not an engine error");
        if expect_recycle {
            assert_eq!(capture.returned, vec![bgra.clone()]);
        } else {
            assert!(capture.returned.is_empty());
        }
    }
    let mut capture = FixtureCapture::new(Some(make_frame()));
    engine.run_step(&mut capture, &mut vision, &mut NoInput).unwrap();
    assert_eq!(capture.returned, vec![bgra]);
}

#[test]
fn weekly_challenge_unreadable_first_card_replays_visual_focus_and_bounded_recovery() {
    use v2_bot::probes::compute_screen_probes;
    use v2_bot::Word;

    fn word(text: &str, x: f32, y: f32, h: f32) -> Word {
        Word { text: text.into(), x, y, h, w: 0.12, score: 0.9 }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = root.join("tests/EfootballBot.Tests/TestData/weekly");
    let read_frame = |name: &str| {
        let (bgra, w, h) = load_image_bgra(&dir.join(name)).unwrap();
        Frame { w, h, stride: w * 4, bgra, dbg: String::new() }
    };
    // Use the real game screenshot; inject the incomplete words from the
    // feedback instead of assuming our local OCR will reproduce the miss.
    let words = vec![
        word("挑战清单", 0.06, 0.08, 0.06),
        word("0", 0.08, 0.22, 0.11),
        word("1C", 0.11, 0.22, 0.11),
        word("以1胜为目标", 0.09, 0.38, 0.05),
        word("返回", 0.06, 0.93, 0.04),
    ];
    let o = Observation {
        probes: compute_screen_probes(&read_frame("challenge_list.png"), &words),
        words,
        ..Default::default()
    };
    let c = AppConfig::default();
    assert!(o.probes.weekly_challenge_first_focused);
    assert!(!o.probes.weekly_challenge_locks[0]);
    assert!(o.probes.weekly_challenge_locks[1]);
    assert!(o.probes.weekly_challenge_second_visible);

    let begin = |obs: &Observation| {
        let mut scenario = WeeklyScenario::new();
        assert_eq!(scenario.step(obs, &c), BotAction::Wait(800));
        assert!(scenario.ui_ocr_request(obs, &c).is_none(), "no crop before left alignment");
        for _ in 0..6 {
            assert_eq!(scenario.step(obs, &c), BotAction::DpadLeft);
            assert!(scenario.ui_ocr_request(obs, &c).is_none(), "do not crop while moving");
        }
        assert_eq!(scenario.step(obs, &c), BotAction::Wait(650));
        assert!(scenario.ui_ocr_request(obs, &c).is_some(), "one opportunity after alignment");
        scenario
    };

    let with_title = |title: &str| {
        let mut words = o.words.clone();
        words[0].text = title.into();
        Observation { words, probes: o.probes.clone(), ..Default::default() }
    };
    let partial = with_title("挑战清");
    assert_eq!(classify_weekly(&partial), WkScreen::ChallengeList);
    let unrelated = with_title("挑战奖励");
    assert_ne!(classify_weekly(&unrelated), WkScreen::ChallengeList);
    let mut scenario = begin(&partial);
    assert_eq!(scenario.step(&partial, &c), BotAction::Confirm);
    assert!(scenario.suppress_popup_brain(&Observation::default()));
    assert!(scenario.ui_ocr_request(&partial, &c).is_none(), "no crop after trial A");

    let mut recovered = begin(&o);
    let mut words = o.words.clone();
    words.drain(1..3);
    words.push(word("01", 0.10, 0.22, 0.11));
    // Build a new observation so cached joined text cannot influence the fixture.
    let known = Observation { words, probes: o.probes.clone(), ..Default::default() };
    assert_eq!(recovered.step(&known, &c), BotAction::Confirm, "already aligned: no second six-left sequence");

    let mut locked = begin(&o);
    let mut locked_frame = o.clone();
    locked_frame.probes.weekly_challenge_locks[0] = true;
    assert!(locked.ui_ocr_request(&locked_frame, &c).is_none());
    assert_eq!(locked.step(&locked_frame, &c), BotAction::Wait(650));

    let stale = Observation { evidence_stale: true, ..o.clone() };
    assert_eq!(scenario.step(&stale, &c), BotAction::Wait(300));
    // One genuinely wrong frame amid transition noise is insufficient.
    let wrong = Observation { words: vec![word("参加锦标赛", 0.09, 0.13, 0.05)], ..Default::default() };
    assert_eq!(scenario.step(&wrong, &c), BotAction::Wait(650));
    assert_eq!(scenario.step(&Observation::default(), &c), BotAction::Wait(650));
    let difficulty = Observation {
        words: vec![
            word("选择赛事等级", 0.08, 0.10, 0.05),
            word("新手", 0.08, 0.26, 0.04),
            word("业余", 0.08, 0.38, 0.04),
        ],
        ..Default::default()
    };
    assert_eq!(classify_weekly(&difficulty), WkScreen::EventDifficulty);
    assert!(!scenario.step(&difficulty, &c).is_back());
    assert!(scenario.take_pending_logs().iter().any(|l| l.contains("已确认进入挑战流程")));
    assert!(!scenario.should_stop());

    let mut wrong_scenario = begin(&o);
    assert!(wrong_scenario.step(&o, &c).is_confirm());
    assert_eq!(wrong_scenario.step(&wrong, &c), BotAction::Wait(650));
    assert_eq!(wrong_scenario.step(&wrong, &c), BotAction::Back.with_wait(1200));
    assert_eq!(wrong_scenario.step(&o, &c), BotAction::Nothing);
    assert!(wrong_scenario.should_stop());
    assert!(wrong_scenario.done_slots().is_empty());

    let mut unchanged = begin(&o);
    assert!(unchanged.step(&o, &c).is_confirm());
    for _ in 0..8 {
        assert_eq!(unchanged.step(&o, &c), BotAction::Wait(650));
    }
    assert_eq!(unchanged.step(&o, &c), BotAction::Nothing);
    assert!(unchanged.should_stop());
    assert!(unchanged.done_slots().is_empty());

    // Simulate a real left-complete layout with a missing next-card number.
    let mut left_done = o.clone();
    left_done.probes.weekly_challenge_checks = [true, false];
    left_done.probes.weekly_challenge_locks = [false, false];
    let mut later = WeeklyScenario::new();
    assert_eq!(later.step(&left_done, &c), BotAction::Wait(800));
    assert_eq!(later.step(&left_done, &c), BotAction::DpadRight.with_wait(650));
    assert_eq!(later.step(&left_done, &c), BotAction::Wait(600));
    let mut right_focused = left_done.clone();
    right_focused.probes.weekly_challenge_first_focused = false;
    right_focused.probes.weekly_challenge_second_focused = true;
    assert_eq!(later.step(&right_focused, &c), BotAction::Confirm);
    assert!(!later.step(&difficulty, &c).is_back());

    let mut starts_on_right = WeeklyScenario::new();
    let mut known_left = right_focused.clone();
    known_left.words.push(word("01", 0.09, 0.22, 0.11));
    assert_eq!(starts_on_right.step(&known_left, &c), BotAction::Wait(800));
    assert_eq!(starts_on_right.step(&known_left, &c), BotAction::Confirm);
    assert_eq!(starts_on_right.step(&known_left, &c), BotAction::Wait(650));
    assert!(starts_on_right.done_slots().is_empty());

    // Persistent unreadable locked card is not evidence that the list ended.
    let mut locked_right = known_left.clone();
    locked_right.probes.weekly_challenge_locks[1] = true;
    let mut locked = WeeklyScenario::new();
    for _ in 0..35 {
        let action = locked.step(&locked_right, &c);
        assert!(!action.is_confirm() && !action.is_back());
        if locked.should_stop() { break; }
    }
    assert!(locked.should_stop());
    assert!(locked.done_slots().is_empty());

    // Re-create the two completion badges at the positions observed in the
    // user's finished-screen example. Keep the original white left focus.
    let mut completed_frame = read_frame("challenge_list.png");
    for (cx, cy) in [(0.334, 0.189), (0.628, 0.205)] {
        let cx = (cx * f64::from(completed_frame.w)) as i32;
        let cy = (cy * f64::from(completed_frame.h)) as i32;
        let r = (0.013 * f64::from(completed_frame.w)) as i32;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if (x - cx).pow(2) + (y - cy).pow(2) <= r.pow(2) {
                    let i = y as usize * completed_frame.stride as usize + x as usize * 4;
                    completed_frame.bgra[i..i + 4].copy_from_slice(&[80, 218, 24, 255]);
                }
            }
        }
    }
    let completed = Observation {
        probes: compute_screen_probes(&completed_frame, &o.words),
        words: o.words.clone(),
        ..Default::default()
    };
    assert!(completed.probes.weekly_challenge_first_focused);
    assert_eq!(completed.probes.weekly_challenge_checks, [true, true]);
    let mut no_ocr = WeeklyScenario::new();
    for _ in 0..20 {
        let action = no_ocr.step(&completed, &c);
        assert!(!action.is_confirm() && !action.is_back());
        if no_ocr.should_stop() { break; }
    }
    assert!(no_ocr.should_stop());
    assert!(no_ocr.done_slots().is_empty(), "don't guess the end of an unreadable list");

    let mut readable_completed = completed.clone();
    readable_completed.words.extend([
        word("01", 0.09, 0.22, 0.11),
        word("02", 0.39, 0.22, 0.11),
    ]);
    let mut finished = WeeklyScenario::new();
    let actions: Vec<_> = (0..24).map(|_| finished.step(&readable_completed, &c)).collect();
    assert!(!actions.iter().any(BotAction::is_confirm));
    assert!(actions.iter().any(BotAction::is_back));
    assert!(finished.done_slots().contains(&finished.slot_index()));

    // A visible locked 02 does not prevent the independent left-card trial.
    let mut right_number = o.clone();
    let mut words = o.words.clone();
    words.push(word("02", 0.39, 0.22, 0.11));
    right_number.words = words;
    assert!(begin(&right_number).step(&right_number, &c).is_confirm());
    for (locked, checked, no_focus) in [(true, false, false), (false, true, false), (false, false, true)] {
        let mut blocked = o.clone();
        blocked.probes.weekly_challenge_locks[0] = locked;
        blocked.probes.weekly_challenge_checks[0] = checked;
        blocked.probes.weekly_challenge_first_focused = !no_focus;
        let mut scenario = WeeklyScenario::new();
        for _ in 0..4 { assert_eq!(scenario.step(&blocked, &c), BotAction::Wait(800)); }
        for _ in 0..6 { assert_eq!(scenario.step(&blocked, &c), BotAction::DpadLeft); }
        for _ in 0..3 { assert_eq!(scenario.step(&blocked, &c), BotAction::Wait(650)); }
        assert_eq!(scenario.step(&blocked, &c), BotAction::Nothing);
        assert!(scenario.should_stop());
    }
}

#[test]
fn weekly_difficulty_layout_allows_navigation_with_only_the_title() {
    use v2_bot::{probes::compute_screen_probes, Word};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData/weekly");
    let words = vec![Word { text: "赛事等级".into(), x: 0.08, y: 0.08,
        w: 0.20, h: 0.05, score: 0.95 }];
    let observation = |name| {
        let (bgra, w, h) = load_image_bgra(&dir.join(name)).unwrap();
        let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
        Observation { words: words.clone(), probes: compute_screen_probes(&frame, &words), ..Default::default() }
    };
    let rows = observation("wk_difficulty_list.png");
    assert!(rows.probes.weekly_difficulty_layout);
    assert_eq!(classify_weekly(&rows), WkScreen::EventDifficulty);
    assert!(!observation("wk_difficulty_confirm2.png").probes.weekly_difficulty_layout);
    let mut s = WeeklyScenario::new();
    let c = AppConfig::default();
    assert_eq!(s.step(&rows, &c), BotAction::DpadDown.with_wait(1200));
    assert!(!s.should_stop());
}


#[test]
fn weekly_difficulty_modal_follows_real_highlight_in_both_tiers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut cfg = AppConfig::default();
        cfg.ocr_tier = tier;
        let mut vis = Vision::from_models_dir(&models, default_ep(), VisionOptions { tier, ..Default::default() })
            .expect("load bundled OCR");
        assert_eq!(vis.ocr_tier(), tier);
        let list = observe(&mut vis, &cfg, &root, "wk_difficulty_list.png");
        let cancel = observe(&mut vis, &cfg, &root, "wk_difficulty_confirm.png");
        let enter = observe(&mut vis, &cfg, &root, "wk_difficulty_confirm2.png");
        let mut scenario = WeeklyScenario::new();
        let _ = scenario.step(&list, &cfg);
        assert_eq!(scenario.step(&cancel, &cfg), BotAction::DpadUp.with_wait(250), "{tier:?} {:?}", cancel.popup_buttons);
        assert!(!scenario.step(&cancel, &cfg).is_confirm());
        assert_eq!(scenario.step(&enter, &cfg), BotAction::Confirm.with_wait(2600), "{tier:?} {:?}", enter.popup_buttons);
        assert!(!scenario.step(&enter, &cfg).is_confirm());
    }
}

#[test]
fn weekly_intro_and_next_screen_replay_without_back_or_second_confirm() {
    // Independently reviewed game screenshots. This order defines a controlled
    // test, not a claim that they were captured in the same live session.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, ..AppConfig::default() };
        let mut vision = Vision::from_models_dir(
            &root.join("src/EfootballBot/models"),
            default_ep(),
            VisionOptions { tier, line_reread: false, ..VisionOptions::default() },
        ).unwrap();
        assert_eq!(vision.ocr_tier(), tier);
        let intro = observe(&mut vision, &cfg, &root, "challenge_intro.png");
        let next = observe(&mut vision, &cfg, &root, "challenge_list.png");
        assert_eq!(classify_weekly(&intro), WkScreen::EventIntro, "{tier:?}");
        assert_eq!(classify_weekly(&next), WkScreen::ChallengeList, "{tier:?}");
        let mut scenario = WeeklyScenario::new();
        assert_eq!(scenario.step(&intro, &cfg), BotAction::Confirm.with_wait(180));
        // One incomplete/black observation must not repeat A or cause a B.
        assert_eq!(
            scenario.step(&Observation { mostly_black: true, ..Default::default() }, &cfg),
            BotAction::Wait(250),
        );
        assert_eq!(scenario.step(&intro, &cfg), BotAction::Wait(250));
        assert_eq!(scenario.step(&next, &cfg), BotAction::Wait(800));
        assert!(scenario.take_pending_logs().iter().any(|line| line.contains("入场成功")));
    }
}

#[test]
fn weekly_team_confirmation_rechecks_real_dialog_focus_in_both_tiers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, ..AppConfig::default() };
        let mut vision = Vision::from_models_dir(
            &root.join("src/EfootballBot/models"), default_ep(),
            VisionOptions { tier, ..VisionOptions::default() },
        ).unwrap();
        let source = observe(&mut vision, &cfg, &root, "wk_teampick_confirm.png");
        assert_eq!(classify_weekly(&source), WkScreen::TeamConfirm, "{tier:?}: {:?}", source.popup_buttons);
        let mut scenario = WeeklyScenario::new();
        assert_eq!(scenario.step(&source, &cfg), BotAction::DpadUp.with_wait(250),
            "{tier:?}: {:?}", source.popup_buttons);
        assert!(matches!(scenario.step(&source, &cfg), BotAction::Wait(_)));
        let mut enter = source;
        // The original screenshot shows Cancel highlighted. Swap only the
        // measured focus values to exercise the already-on-Enter path.
        for button in &mut enter.popup_buttons {
            (button.luma, button.accent) = if button.is_confirm { (145, 0.9) } else { (245, 0.0) };
        }
        assert_eq!(scenario.step(&enter, &cfg), BotAction::Confirm);
        assert!(matches!(scenario.step(&enter, &cfg), BotAction::Wait(_)));
        assert_eq!(WeeklyScenario::new().step(&enter, &cfg), BotAction::Confirm);
    }
}
