use std::path::Path;

use v2_bot::engine::BotEngine;
use v2_bot::pipeline::EngineDecisionPolicy;
use v2_bot::probes::LeagueItemFocus;
use v2_bot::scenarios::my_league::MyLeagueScenario;
use v2_bot::shadow::run_zero_input_shadow;
use v2_bot::{Observation, Word};
use v2_core::AppConfig;
use v2_vision::{load_image_bgra, Ep, Vision, VisionOptions};

fn my_league_engine() -> BotEngine {
    let mut cfg = AppConfig::default();
    cfg.dry_run = true;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));
    engine
}

fn words_obs(texts: &[&str]) -> Observation {
    let words = texts
        .iter()
        .enumerate()
        .map(|(i, text)| Word {
            text: (*text).to_string(),
            x: 0.25,
            y: 0.20 + (i as f32) * 0.06,
            w: 0.20,
            h: 0.035,
            score: 0.96,
        })
        .collect();
    let mut obs = Observation {
        words,
        width: 1280,
        height: 720,
        ..Observation::default()
    };
    obs.probes.has_pixels = true;
    obs
}

#[test]
fn v3_0_myleague_real_fixture_zero_input_shadow_parity() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    let testdata = repo.join("tests/EfootballBot.Tests/TestData");
    let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions::default())
        .expect("load CPU vision");

    let fixtures = [
        "user_focus_go.png",
        "match_start_page.png",
        "fulltime_user_1.png",
        "difficulty_2.png",
        "purchase_flow_8.png",
        "myleague_exp_result_page.png",
        "keymatch_ok_focused.png",
        "keymatch_cancel_focused.png",
    ];

    let mut base_obs_engine = my_league_engine();
    let mut frames = Vec::with_capacity(fixtures.len());
    for name in fixtures {
        let (bgra, w, h) = load_image_bgra(&testdata.join(name)).expect("load fixture");
        let frame = v2_vision::Frame {
            bgra,
            w,
            h,
            stride: w * 4,
            dbg: String::new(),
        };
        let obs = base_obs_engine
            .observe(&frame, &mut vision)
            .expect("observe real fixture");
        frames.push((name.to_string(), obs));
    }

    let mut baseline = my_league_engine();
    let mut policy = EngineDecisionPolicy::new(my_league_engine());
    let report = run_zero_input_shadow(&mut baseline, &mut policy, &frames);
    assert_eq!(report.total_steps, fixtures.len());
    assert_eq!(report.page_divergences, 0, "{:?}", report.first_divergence);
    assert_eq!(report.action_divergences, 0, "{:?}", report.first_divergence);
    assert_eq!(report.stop_divergences, 0, "{:?}", report.first_divergence);
}

#[test]
fn v3_0_myleague_trajectory_zero_input_shadow_parity() {
    let mut item_4x = words_obs(&["我的联赛物品", "经验值", "4×", "1000"]);
    item_4x.probes.league_item_focus = Some(LeagueItemFocus { row: 2, in_use: false });

    let mut insufficient = words_obs(&["我的联赛物品", "经验值", "4×", "积分不足"]);
    insufficient.probes.league_item_focus = Some(LeagueItemFocus { row: 2, in_use: false });

    let mut popup = words_obs(&["确认", "取消"]);
    popup.probes.dialog_panel_on_black = true;
    popup.probes.unlabelled_popup_button = true;

    let mut stale = words_obs(&["我的联赛", "前往比赛"]);
    stale.evidence_stale = true;

    let frames = vec![
        ("home".into(), words_obs(&["我的联赛", "前往比赛", "比赛记录", "兑换积分"])),
        ("difficulty".into(), words_obs(&["选择赛事等级", "传奇", "下一步"])),
        ("match_start".into(), words_obs(&["设置", "球场", "下一步"])),
        ("in_match".into(), words_obs(&["上半场", "12:34"])),
        ("fulltime".into(), words_obs(&["全场", "球员评价", "下一步"])),
        ("item_4x".into(), item_4x),
        ("insufficient".into(), insufficient),
        ("popup".into(), popup),
        ("stale".into(), stale),
        ("recovered_home".into(), words_obs(&["我的联赛", "前往比赛", "比赛记录", "兑换积分"])),
    ];

    let mut baseline = my_league_engine();
    let mut policy = EngineDecisionPolicy::new(my_league_engine());
    let report = run_zero_input_shadow(&mut baseline, &mut policy, &frames);
    assert_eq!(report.total_steps, frames.len());
    assert_eq!(report.page_divergences, 0, "{:?}", report.first_divergence);
    assert_eq!(report.action_divergences, 0, "{:?}", report.first_divergence);
    assert_eq!(report.stop_divergences, 0, "{:?}", report.first_divergence);
}

#[test]
fn v3_0_1_real_popup_samples_confirm_fast() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    let testdata = repo.join("tests/EfootballBot.Tests/TestData");
    let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions::default())
        .expect("load CPU vision");

    let samples = [
        "myleague_gp_reward_popup.png",
        "weekly/popup_inbox_ok_1109.png",
        "intlboot/inbox_popup.png",
        "intlboot/login_bonus_popup.png",
        "keymatch_ok_focused.png",
    ];

    for name in samples {
        let (bgra, w, h) = load_image_bgra(&testdata.join(name)).expect("load popup sample");
        let frame = v2_vision::Frame {
            bgra,
            w,
            h,
            stride: w * 4,
            dbg: String::new(),
        };
        let mut engine = my_league_engine();
        let obs = engine.observe(&frame, &mut vision).expect("observe popup sample");
        let buttons = v2_bot::popup_brain::PopupBrain::find_buttons_with_frame(&obs, &frame);
        assert!(
            buttons.iter().any(|b| b.is_confirm),
            "{name} should detect a confirm button, got buttons={buttons:?}, words={:?}",
            obs.words
        );
        let mut popup = v2_bot::popup_brain::PopupBrain::new();
        let action = popup.decide(&obs);
        assert!(
            action.is_confirm() && action.wait_ms() <= 700,
            "{name} should confirm fast (<=700ms), got {action:?}, buttons={buttons:?}"
        );
    }
}

#[test]
fn v3_0_2_yolo_popup_samples_confirm_fast() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions::default())
        .expect("load CPU vision");

    let tracked_samples = [
        "training/dataset/images/val/s20261127_HasConfirm_213103_689_HasConfirm_1282x759.jpg",
        "training/dataset/images/train/popup_inbox_popup.png",
        "training/dataset/images/train/popup_login_bonus_popup.png",
    ];
    let optional_samples = [
        "training/benchmark/images/batch-20261214-bench__005759188586400_27184_000000000000007d.png",
        "training/benchmark/images/batch-20261214-bench__005807648065500_27184_0000000000000081.png",
        "training/benchmark/images/batch-20261214-bench__005716376416500_27184_000000000000006a.png",
        "training/benchmark/images/batch-20261214-bench__005718490031900_27184_000000000000006b.png",
    ];

    let mut samples: Vec<(&str, bool)> = tracked_samples.into_iter().map(|p| (p, true)).collect();
    samples.extend(optional_samples.into_iter().map(|p| (p, false)));

    for (rel, required) in samples {
        let path = repo.join(rel);
        if !path.exists() {
            assert!(!required, "required tracked YOLO popup sample missing: {}", path.display());
            println!("skipping optional untracked sample: {rel}");
            continue;
        }
        let (bgra, w, h) = load_image_bgra(&path).expect("load YOLO popup sample");
        let frame = v2_vision::Frame {
            bgra,
            w,
            h,
            stride: w * 4,
            dbg: String::new(),
        };
        let mut engine = my_league_engine();
        let obs = engine.observe(&frame, &mut vision).expect("observe YOLO popup sample");
        let page = v2_bot::match_brain::MatchBrain::new().classify(&obs);
        let buttons = v2_bot::popup_brain::PopupBrain::find_buttons_with_frame(&obs, &frame);
        let mut popup = v2_bot::popup_brain::PopupBrain::new();
        let action = popup.decide(&obs);
        println!(
            "YOLO popup sample {rel}: {w}x{h} page={page:?} buttons={buttons:?} action={action:?}"
        );
        assert!(
            buttons.iter().any(|b| b.is_confirm),
            "{rel} should detect a confirm button, got buttons={buttons:?}, words={:?}",
            obs.words
        );
        assert!(
            action.is_confirm() && action.wait_ms() <= 700,
            "{rel} should confirm fast (<=700ms), got {action:?}, page={page:?}, buttons={buttons:?}"
        );
    }
}
