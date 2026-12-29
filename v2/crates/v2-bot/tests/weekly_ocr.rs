mod common;

use std::path::Path;

use v2_bot::engine::BotEngine;
use v2_bot::scenarios::weekly::{classify_weekly, is_main_reward_done, WeeklyScenario, WkScreen};
use v2_bot::{BotAction, Observation, Scenario};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{default_ep, load_image_bgra, Frame, Vision, VisionOptions};

fn observe(vision: &mut Vision, config: &AppConfig, root: &Path, name: &str) -> Observation {
    observe_game_frame(vision, config, root, &format!("weekly/{name}"))
}

fn observe_game_frame(vision: &mut Vision, config: &AppConfig, root: &Path, relative: &str) -> Observation {
    let path = root.join("tests/EfootballBot.Tests/TestData").join(relative);
    let (bgra, w, h) = load_image_bgra(&path).unwrap_or_else(|err| panic!("{relative}: {err}"));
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

// This private case was previously housed in the retired shadow parity suite.
// Keep it with the live weekly OCR path used by run_private_replay.ps1.
#[test]
#[ignore = "private fixture: set EFB_WEEKLY_SAMPLE and run with --include-ignored"]
fn r1_real_weekly_event_main_reward_done_tiny_and_small() {
    let sample = std::env::var_os("EFB_WEEKLY_SAMPLE").expect("set EFB_WEEKLY_SAMPLE");
    let sample = Path::new(&sample);
    assert!(sample.is_file(), "missing weekly sample");
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/EfootballBot/models");
    let (bgra, w, h) = load_image_bgra(sample).expect("load weekly event home");
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    common::ensure_ort_dylib();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &models, v2_vision::Ep::Cpu, VisionOptions { tier, ..Default::default() },
        ).expect("load vision");
        assert_eq!(vision.ocr_tier(), tier);
        let mut engine = BotEngine::new(AppConfig { dry_run: true, ocr_tier: tier, ..Default::default() });
        engine.register(Box::new(v2_bot::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));
        let obs = engine.observe(&frame, &mut vision).expect("observe R1 weekly frame");
        assert_eq!(classify_weekly(&obs), WkScreen::EventHome, "{tier:?}");
        assert!(is_main_reward_done(&obs), "{tier:?} must detect completed main reward");
        let mut weekly = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert_eq!(weekly.step(&obs, &cfg), BotAction::Wait(800));
        assert_eq!(weekly.step(&obs, &cfg), BotAction::Wait(600));
        assert_eq!(weekly.step(&obs, &cfg), BotAction::Wait(150));
        assert_eq!(weekly.step(&obs, &cfg), BotAction::Back);
        assert!(weekly.done_slots().contains(&0));
    }
}

// Keep the private reward screen out of the repository. Probe the captured
// frame and one-pixel crop/scale differences in the actual league decision path.
#[test]
#[ignore = "private fixture: set EFB_LOGIN_GRID to a full-screen login reward grid"]
fn local_login_reward_grid_tiny_and_small() {
    let sample = std::env::var_os("EFB_LOGIN_GRID").expect("set EFB_LOGIN_GRID");
    let (bgra, w, h) = load_image_bgra(Path::new(&sample)).expect("load login reward grid");
    let original = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/EfootballBot/models");
    common::ensure_ort_dylib();
    let mut failures = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &models, v2_vision::Ep::Cpu, VisionOptions { tier, ..Default::default() },
        ).expect("load vision");
        assert_eq!(vision.ocr_tier(), tier);
        let mut check = |frame: &Frame, dx: i32, dy: i32| {
            let cfg = AppConfig { dry_run: true, ocr_tier: tier, ..Default::default() };
            let mut engine = BotEngine::new(cfg);
            for scenario in v2_bot::scenarios::all_scenarios() {
                engine.register(scenario);
            }
            assert!(engine.set_active("intl"));
            let case = format!("{tier:?} {}x{} ({dx},{dy})", frame.w, frame.h);
            for attempt in 0..3 {
                let obs = engine.observe(frame, &mut vision).expect("observe reward grid");
                let screen = classify_weekly(&obs);
                let action = engine.tick(&obs);
                eprintln!("{case} attempt={} {:?} {:?} {screen:?} {action:?}", attempt + 1,
                    obs.probes.weekly_list_focus, obs.probes.weekly_card_green_checks);
                if screen == WkScreen::None && action.is_confirm() { break; }
                if screen == WkScreen::None && attempt < 2 {
                    if let BotAction::Wait(ms) = action {
                        if ms <= 300 {
                            std::thread::sleep(std::time::Duration::from_millis(ms + 20));
                            continue;
                        }
                    }
                }
                failures.push(format!("{case} {screen:?} {action:?}"));
                break;
            }
        };
        check(&original, 0, 0);
        let (w, h) = (1280u32, 720u32);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let mut bgra = vec![0; (w * h * 4) as usize];
                for y in 0..h {
                    let sy = y.saturating_add_signed(dy).min(h - 1) * original.h / h;
                    for x in 0..w {
                        let sx = x.saturating_add_signed(dx).min(w - 1) * original.w / w;
                        let src = (sy * original.stride + sx * 4) as usize;
                        let dst = ((y * w + x) * 4) as usize;
                        bgra[dst..dst + 4].copy_from_slice(&original.bgra[src..src + 4]);
                    }
                }
                check(&Frame { bgra, w, h, stride: w * 4, dbg: String::new() }, dx, dy);
            }
        }
    }
    assert!(failures.is_empty(), "expected A on login rewards: {failures:?}");
}

#[test]
fn weekly_reward_and_intro_screen_regression_in_both_shipping_tiers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        crate::common::ensure_ort_dylib();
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
            let done = observe(&mut vision, &config, &root, name);
            assert_eq!(
                classify_weekly(&done),
                WkScreen::EventHome,
                "{tier:?} {name}"
            );
            assert!(
                done.probes.weekly_main_reward_green_check,
                "{tier:?} {name}"
            );
            let mut no_check = done.clone();
            no_check.probes.weekly_main_reward_green_check = false;
            assert!(!is_main_reward_done(&no_check), "{tier:?} {name}: text is not a green check");
            assert!(
                done.contains_joined("获得的主要奖励"),
                "{tier:?} {name}: {}",
                done.joined_text()
            );
            assert!(is_main_reward_done(&done), "{tier:?} {name}");
            let mut scenario = WeeklyScenario::new();
            assert_eq!(scenario.step(&done, &config), BotAction::Wait(800));
            assert_eq!(scenario.step(&done, &config), BotAction::Wait(600));
            assert_eq!(scenario.step(&done, &config), BotAction::Wait(150));
            assert_eq!(scenario.step(&done, &config), BotAction::Back);
            assert!(scenario.done_slots().contains(&scenario.slot_index()));

            // Production review must force OCR even for a byte-identical capture.
            let mut engine = BotEngine::new(config.clone());
            engine.register(Box::new(WeeklyScenario::new()));
            let path = root.join("tests/EfootballBot.Tests/TestData/weekly").join(name);
            let (bgra, w, h) = load_image_bgra(&path).unwrap();
            let frame = Frame { w, h, bgra, stride: w * 4, dbg: String::new() };
            let first = engine.observe(&frame, &mut vision).unwrap();
            for delay in [800, 600, 150] {
                assert_eq!(engine.tick(&first), BotAction::Wait(delay));
            }
            let before = vision.small_line_reviews();
            let reviewed = engine.observe(&frame, &mut vision).unwrap();
            if tier == OcrModelTier::Tiny {
                assert!(vision.small_line_reviews().0 > before.0);
            }
            assert_eq!(engine.tick(&reviewed), BotAction::Back, "{tier:?} {name}");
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
    crate::common::ensure_ort_dylib();
    let mut vision = Vision::from_models_dir(
        root.join("src/EfootballBot/models"),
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
        Observation { words, probes: o.probes, ..Default::default() }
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
    let known = Observation { words, probes: o.probes, ..Default::default() };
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
        let cfg = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        crate::common::ensure_ort_dylib();
        let mut vis = Vision::from_models_dir(&models, default_ep(), VisionOptions { tier, ..Default::default() })
            .expect("load bundled OCR");
        assert_eq!(vis.ocr_tier(), tier);
        let list = observe(&mut vis, &cfg, &root, "wk_difficulty_list.png");
        let cancel = observe(&mut vis, &cfg, &root, "wk_difficulty_confirm.png");
        let enter = observe(&mut vis, &cfg, &root, "wk_difficulty_confirm2.png");
        let mut scenario = WeeklyScenario::new();
        let _ = scenario.step(&list, &cfg);
        assert_eq!(scenario.step(&cancel, &cfg), BotAction::DpadUp.with_wait(250), "{tier:?} {:?}", cancel.popup_buttons);
        assert_eq!(scenario.step(&cancel, &cfg), BotAction::Wait(450), "{tier:?}: unchanged Cancel focus");
        let stale_enter = Observation { evidence_stale: true, ..enter.clone() };
        assert_eq!(scenario.step(&stale_enter, &cfg), BotAction::Wait(300), "{tier:?}: stale Enter evidence");
        assert_eq!(scenario.step(&enter, &cfg), BotAction::Confirm.with_wait(2600), "{tier:?} {:?}", enter.popup_buttons);
        for _ in 0..6 {
            assert_eq!(scenario.step(&enter, &cfg), BotAction::Wait(450), "{tier:?}: no extra A/B");
        }
        // 核验窗口是墙钟（默认 12 秒），不是步进次数：窗口内只等不重复按键、
        // 不停机；过期停机由 weekly 单元测试强制过期 deadline 覆盖。
        assert_eq!(scenario.step(&enter, &cfg), BotAction::Wait(450), "{tier:?}: wall-clock window");
        assert!(!scenario.should_stop());
    }
}

#[test]
fn weekly_intro_and_next_screen_replay_without_back_or_second_confirm() {
    // Independently reviewed game screenshots. This order defines a controlled
    // test, not a claim that they were captured in the same live session.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, ..AppConfig::default() };
        crate::common::ensure_ort_dylib();
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"),
            default_ep(),
            VisionOptions { tier, line_reread: false, ..VisionOptions::default() },
        ).unwrap();
        assert_eq!(vision.ocr_tier(), tier);
        let mut lists = vec![observe(&mut vision, &cfg, &root, "weekly_events_list_vsplayers.png")];
        if let Some(path) = std::env::var_os("WEEKLY_PLAYERS_WINDOW") {
            lists.push(client_observation(Path::new(&path), &cfg, &mut vision));
        }
        for list in lists {
            let mut engine = BotEngine::new(cfg.clone());
            engine.register(Box::new(WeeklyScenario::new()));
            let action = engine.tick(&list);
            eprintln!("{tier:?} {:?} {:?} {action:?}", classify_weekly(&list), list.probes.weekly_list_focus);
            assert_eq!(classify_weekly(&list), WkScreen::EventsList);
            assert_eq!(action.inner(), &BotAction::DpadUp);
        }
        if let Some(path) = std::env::var_os("WEEKLY_LEVEL_WINDOW") {
            let mut settings = cfg.clone();
            settings.weekly.event_level = "超级球星".into();
            let o = client_observation(Path::new(&path), &settings, &mut vision);
            assert_eq!(classify_weekly(&o), WkScreen::EventSettings);
            assert_eq!(o.probes.weekly_dropdown_focus, Some(6));
            let mut engine = BotEngine::new(settings);
            engine.register(Box::new(WeeklyScenario::new()));
            assert!(matches!(engine.tick(&o), BotAction::Wait(_)));
            assert_eq!(engine.tick(&o).inner(), &BotAction::DpadUp);
        }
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
        let stale_next = Observation { evidence_stale: true, ..next.clone() };
        assert_eq!(scenario.step(&stale_next, &cfg), BotAction::Wait(250));
        assert_eq!(scenario.step(&next, &cfg), BotAction::Wait(800));
        assert!(scenario.take_pending_logs().iter().any(|line| line.contains("入场成功")));
    }
}

#[test]
fn weekly_team_confirmation_rechecks_real_dialog_focus_in_both_tiers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, ..AppConfig::default() };
        crate::common::ensure_ort_dylib();
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), default_ep(),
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


#[test]
fn real_fulltime_with_missing_score_advances_only_on_current_evidence() {
    use v2_bot::match_brain::{MatchBrain, PageKind};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, ..AppConfig::default() };
        crate::common::ensure_ort_dylib();
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
            VisionOptions { tier, ..Default::default() },
        ).expect("load shipped model tier");
        assert_eq!(vision.ocr_tier(), tier);
        let original = observe_game_frame(&mut vision, &cfg, &root, "fulltime_user_1.png");
        assert_eq!(MatchBrain::new().classify(&original), PageKind::FullTime, "{tier:?}");
        // Real screenshot, with deliberately withheld numeric text. Rebuild the
        // observation so the full-text caches cannot reintroduce the original score.
        let words = original.words.iter().cloned().map(|mut word| {
            word.text.retain(|c| !c.is_ascii_digit() && !('０'..='９').contains(&c));
            word
        }).filter(|w| w.text.chars().any(char::is_alphabetic)).collect();
        let no_score = Observation {
            words,
            joined_normalized: Default::default(),
            joined_normalized_lower: Default::default(),
            ..original
        };
        assert_eq!(MatchBrain::new().classify(&no_score), PageKind::FullTime, "{tier:?}");
        let stale = Observation { evidence_stale: true, ..no_score.clone() };
        let mut engine = BotEngine::new(cfg);
        engine.force_match_started_secs_ago(120);
        assert_eq!(engine.tick(&stale), BotAction::Wait(100), "{tier:?}: pre-settlement stale");
        assert_eq!(engine.matches_done(), 0);
        assert!(engine.tick(&no_score).is_confirm(), "{tier:?}: valid FullTime");
        assert_eq!(engine.matches_done(), 1);
        assert_eq!(engine.tick(&stale), BotAction::Wait(100), "{tier:?}: no extra A/B");
        // V2.2.4 can retry A if a *fresh*, verified FullTime page really stays up.
        // What must remain invariant is never B and never counting that match twice.
        assert!(!engine.tick(&no_score).is_back(), "{tier:?}: still in settlement");
        assert_eq!(engine.matches_done(), 1);
    }
}

#[test]
#[ignore = "LEAGUE_CHALLENGE_WINDOW: 1280x759 challenge complete window"]
fn local_league_challenge() {
    common::ensure_ort_dylib();
    let path = std::env::var("LEAGUE_CHALLENGE_WINDOW").unwrap();
    let (pixels, w, h) = load_image_bgra(Path::new(&path)).unwrap();
    assert_eq!((w, h), (1280, 759));
    let stride = w * 4;
    let frame = Frame {
        w, h: 720, stride,
        bgra: pixels[38 * stride as usize..758 * stride as usize].to_vec(),
        dbg: String::new(),
    };
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let mut e = BotEngine::new(AppConfig { ocr_tier: tier, ..Default::default() });
        for s in v2_bot::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let mut o = e.observe(&frame, &mut vision).unwrap();
        o.detects.clear(); // The live trace did not consistently detect a confirm button.
        let a = e.tick(&o);
        assert!(a.is_confirm(), "{tier:?} {a:?} {:?}", o.popup_buttons);
        assert!(!e.tick(&o).is_confirm());
    }
}

#[test]
#[ignore = "WEEKLY_POINTS, WEEKLY_REWARD and WEEKLY_TRACK: 1280x759 local window screenshots"]
fn local_weekly_reward_chain() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let mut engine = BotEngine::new(config.clone());
        engine.register(Box::new(WeeklyScenario::new()));
        for key in ["WEEKLY_POINTS", "WEEKLY_REWARD", "WEEKLY_TRACK"] {
            let path = std::env::var(key).unwrap();
            let (pixels, w, h) = load_image_bgra(Path::new(&path)).unwrap();
            let stride = w * 4;
            assert_eq!((w, h), (1280, 759));
            let frame = Frame {
                w, h: 720, stride,
                bgra: pixels[38 * stride as usize..758 * stride as usize].to_vec(),
                dbg: String::new(),
            };
            // Replay the 220 ms wait asserted after each confirm. Faster machines
            // otherwise observe the next screenshot inside early_ui_refresh_due's cooldown.
            if key != "WEEKLY_POINTS" {
                std::thread::sleep(std::time::Duration::from_millis(220));
            }
            let o = engine.observe(&frame, &mut vision).unwrap();
            assert!(!o.evidence_stale, "{tier:?} {key} should refresh after confirm");
            if key == "WEEKLY_TRACK" {
                assert_eq!(classify_weekly(&o), WkScreen::RewardTrack,
                    "{tier:?} {:?} {:?}", o.probes, o.popup_buttons);
                let mut standalone = BotEngine::new(config.clone());
                standalone.register(Box::new(WeeklyScenario::new()));
                assert_eq!(standalone.tick(&o), BotAction::Confirm, "{tier:?} standalone track");
                assert_eq!(engine.tick(&o), BotAction::Confirm, "{tier:?} track");
                for id in ["intl", "intlladder", "intlstudbuy", "intlstudtrain"] {
                    let mut task = BotEngine::new(config.clone());
                    for scenario in v2_bot::scenarios::all_scenarios() { task.register(scenario); }
                    assert!(task.set_active(id), "{id}");
                    assert!(task.tick(&o).is_confirm(), "{tier:?} {id} track");
                    assert_eq!(task.tick(&o), BotAction::Wait(220), "{tier:?} {id}");
                }
                assert_eq!(engine.tick(&o), BotAction::Wait(220));
                continue;
            }
            assert_eq!(classify_weekly(&o), WkScreen::EntryPopup, "{tier:?} {key}");
            if key == "WEEKLY_POINTS" {
                let home = Observation {
                    words: vec![
                        v2_bot::Word { text: "前往比赛".into(), x: 0.1, y: 0.23, w: 0.10, h: 0.03, score: 0.95 },
                        v2_bot::Word { text: "总活动积分".into(), x: 0.6, y: 0.54, w: 0.10, h: 0.03, score: 0.95 },
                    ],
                    ..Default::default()
                };
                for count in 0..=3 {
                    let mut e = BotEngine::new(config.clone());
                    e.register(Box::new(WeeklyScenario::new()));
                    for _ in 0..count {
                        let _ = e.tick(&home);
                    }
                    assert_eq!(e.tick(&o), BotAction::Confirm, "{tier:?} homes={count}");
                    assert_eq!(e.tick(&o), BotAction::Wait(220));
                }
                assert_eq!(engine.tick(&o), BotAction::Confirm);
            } else {
                assert_eq!(engine.tick(&o), BotAction::Wait(220));
                std::thread::sleep(std::time::Duration::from_millis(1050));
                assert_eq!(engine.tick(&o), BotAction::Confirm, "{tier:?} reward");
                for id in ["intl", "intlladder"] {
                    let mut task = BotEngine::new(config.clone());
                    for scenario in v2_bot::scenarios::all_scenarios() { task.register(scenario); }
                    assert!(task.set_active(id));
                    assert!(task.tick(&o).is_confirm(), "{tier:?} {id} receipt");
                    assert!(!task.tick(&o).is_confirm(), "{tier:?} {id} repeat");
                }
                assert_eq!(engine.tick(&o), BotAction::Wait(220));
            }
        }
    }
}

#[test]
#[ignore = "PLAN_NOTICE: local weekly entry game-window screenshot"]
fn local_plan_notice() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    let path = std::env::var("PLAN_NOTICE").unwrap();
    let (bgra, w, h) = load_image_bgra(Path::new(&path)).unwrap();
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    let mut ok = true;
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let mut engine = BotEngine::new(config);
        engine.register(Box::new(WeeklyScenario::new()));
        let o = engine.observe(&frame, &mut vision).unwrap();
        let home = Observation {
            words: vec![
                v2_bot::Word { text: "前往比赛".into(), x: 0.1, y: 0.23, w: 0.1, h: 0.03, score: 0.99 },
                v2_bot::Word { text: "总活动积分".into(), x: 0.6, y: 0.54, w: 0.1, h: 0.03, score: 0.99 },
            ],
            ..Default::default()
        };
        let mut words = o.words.clone();
        words.push(v2_bot::Word { text: "赛事等级奖励".into(), x: 0.52, y: 0.20, w: 0.1, h: 0.03, score: 0.99 });
        let overlay = Observation { words, joined_normalized: Default::default(), joined_normalized_lower: Default::default(), ..o.clone() };
        for input in [&o, &overlay] {
            engine.reset_session();
            engine.tick(&home);
            engine.tick(&home);
            let a = engine.tick(input);
            let repeat = engine.tick(input);
            println!("{tier:?} {:?} {a:?} {repeat:?}", classify_weekly(input));
            ok &= a.is_confirm() && matches!(repeat, BotAction::Wait(_));
        }
    }
    assert!(ok);
}

#[test]
#[ignore = "WEEKLY_FRAMES: difficulty, expanded list, auto and flexible window screenshots"]
fn local_weekly_settings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let mut config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        config.weekly.event_level = "超级球星".into();
        let mut engine = BotEngine::new(config.clone());
        engine.register(Box::new(WeeklyScenario::new()));
        use v2_bot::probes::WeeklySettingsRow::*;
        let paths: Vec<_> = std::env::split_paths(&std::env::var_os("WEEKLY_FRAMES").unwrap()).collect();
        assert_eq!(paths.len(), 4);
        let mut observations = Vec::new();
        for path in paths {
            let o = window_observation(&path, &config, &mut vision);
            assert_eq!(classify_weekly(&o), WkScreen::EventSettings);
            observations.push(o);
        }
        let [closed, open, auto, flexible] = observations.as_slice() else { unreachable!() };
        assert!(matches!(engine.tick(closed), BotAction::Wait(_)));
        assert!(engine.tick(closed).is_confirm());
        assert_eq!(open.probes.weekly_dropdown_focus, Some(6));
        assert_eq!(engine.tick(open).inner(), &BotAction::DpadUp);
        config.weekly.event_level = "传奇".into();
        for (o, row) in [(closed, Difficulty), (auto, Auto), (flexible, Flexible)] {
            assert_eq!(o.probes.weekly_settings_focus, Some(row));
            let settings = v2_bot::scenarios::weekly::parse_activity_settings(o);
            assert_eq!(settings.level.as_deref(), Some("传奇"));
            assert_eq!((settings.auto_control, settings.flexible_auto_control), (Some(true), Some(false)));
            let mut s = WeeklyScenario::new();
            assert!(matches!(s.step(o, &config), BotAction::Wait(_)));
            assert!(s.step(o, &config).is_back(), "{tier:?} {row:?}");
        }
        let mut s = WeeklyScenario::new();
        assert!(matches!(s.step(open, &config), BotAction::Wait(_)));
        assert!(s.step(open, &config).is_confirm());
        assert!(matches!(s.step(open, &config), BotAction::Wait(_)));
        assert!(matches!(s.step(closed, &config), BotAction::Wait(_)));
        assert!(s.step(closed, &config).is_back());
    }
}

fn client_observation(path: &Path, cfg: &AppConfig, vision: &mut Vision) -> Observation {
    let (pixels, w, h) = load_image_bgra(path).unwrap();
    let stride = w * 4;
    let (bgra, h) = match (w, h) {
        (1280, 759) => (pixels[38 * stride as usize..758 * stride as usize].to_vec(), 720),
        _ => (pixels, h),
    };
    BotEngine::new(cfg.clone()).observe(&Frame { bgra, w, h, stride, dbg: String::new() }, vision).unwrap()
}

fn window_observation(path: &Path, config: &AppConfig, vision: &mut Vision) -> Observation {
    let (pixels, w, h) = load_image_bgra(path).unwrap();
    assert_eq!((w, h), (1283, 765));
    let bgra = pixels.chunks_exact(w as usize * 4).skip(44).take(720)
        .flat_map(|row| row[4..4+5120].iter().copied()).collect();
    let frame = Frame { bgra, w: 1280, h: 720, stride: 5120, dbg: String::new() };
    BotEngine::new(config.clone()).observe(&frame, vision).unwrap()
}

#[test]
#[ignore = "WEEKLY_FRAMES: tour intro, team, contract and missions"]
fn local_weekly_routes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        let paths: Vec<_> = std::env::split_paths(&std::env::var_os("WEEKLY_FRAMES").unwrap()).collect();
        assert_eq!(paths.len(), 4);
        for (idx, path) in paths.iter().enumerate() {
            let o = window_observation(path, &config, &mut vision);
            for id in ["intlweekly", "intl", "intlladder", "intlstudbuy", "intlstudtrain"] {
                if idx == 0 && id != "intlweekly" { continue; }
                let mut engine = BotEngine::new(config.clone());
                for task in v2_bot::scenarios::all_scenarios() { engine.register(task); }
                assert!(engine.set_active(id));
                let first = engine.tick(&o);
                if idx == 0 { assert!(first.is_confirm()); }
                else if (idx, id) == (1, "intlstudtrain") || (idx, id) == (2, "intlstudbuy") {
                    assert!(!first.is_back(), "{tier:?} {idx} {id} {first:?}");
                    continue;
                } else { assert!(first.is_back(), "{tier:?} {idx} {id} {first:?}"); }
                assert!(matches!(engine.tick(&o), BotAction::Wait(_)));
            }
        }
    }
}

#[test]
#[ignore = "WEEKLY_FRAMES: campaign game window with bottom-right Next"]
fn local_next_footer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    common::ensure_ort_dylib();
    let path = std::env::var("WEEKLY_FRAMES").unwrap();
    let (bgra, w, h) = load_image_bgra(Path::new(&path)).unwrap();
    assert_eq!((w, h), (1280, 759));
    let frame = Frame { bgra: bgra[38*5120..758*5120].to_vec(), w, h: 720, stride: 5120, dbg: String::new() };
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let config = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        let o = BotEngine::new(config.clone()).observe(&frame, &mut vision).unwrap();
        let footer = Observation {
            words: o.words.iter().filter(|w| w.y > 0.85).cloned().collect(),
            joined_normalized: Default::default(), joined_normalized_lower: Default::default(),
            detects: vec![], ..o.clone()
        };
        println!("{tier:?} blue={} {:?}", o.probes.blue_advance_button, footer.words);
        for input in [&o, &footer] {
            for id in ["intlweekly", "intl", "intlladder", "intlstudbuy", "intlstudtrain"] {
                let mut engine = BotEngine::new(config.clone());
                for task in v2_bot::scenarios::all_scenarios() { engine.register(task); }
                assert!(engine.set_active(id));
                let first = engine.tick(input);
                assert!(first.is_confirm(), "{tier:?} {id} {:?} {first:?}", classify_weekly(input));
                assert!(!engine.tick(input).is_confirm(), "{tier:?} {id}");
            }
        }
    }
}

#[test]
#[ignore = "WEEKLY_INBOX: fullscreen activity inbox reward screenshot"]
fn local_inbox_fullscreen() {
    common::ensure_ort_dylib();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let path = std::env::var("WEEKLY_INBOX").unwrap();
    let (pixels, width, height) = load_image_bgra(Path::new(&path)).unwrap();
    let mut misses = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig {
            ocr_tier: tier,
            ..AppConfig::default()
        };
        let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"),
            default_ep(), VisionOptions { tier, ..Default::default() }).unwrap();
        for w in [1280, 1600, 1920, 2240, 2560] {
            let h = w * 9 / 16;
            let mut bgra = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * height / h * width + x * width / w) * 4) as usize;
                    bgra.extend_from_slice(&pixels[i..i+4]);
                }
            }
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let mut e = BotEngine::new(cfg.clone());
            e.register(Box::new(WeeklyScenario::new()));
            let o = e.observe(&frame, &mut vision).unwrap();
            let a = e.tick(&o);
            eprintln!("{tier:?} {w} {a:?} {:?}", o.words.iter().map(|v| &v.text).collect::<Vec<_>>());
            if !a.is_confirm() || e.tick(&o).is_confirm() { misses.push((tier, w)); }
        }
    }
    assert!(misses.is_empty(), "{misses:?}");
}
