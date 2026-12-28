use std::time::Instant;
use v2_bot::{
    engine::BotEngine,
    probes::{LeagueItemFocus, ScreenProbes},
    scenarios::{my_league::MyLeagueScenario, weekly::WeeklyScenario},
    BotAction, Detect, Observation, Scenario, Word,
};
use v2_core::config::AppConfig;

fn word_at(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w: 0.12,
        h: 0.04,
        score: 0.96,
    }
}

fn obs_from(words: &[(&str, f32, f32)]) -> Observation {
    Observation {
        width: 1280,
        height: 720,
        probes: ScreenProbes {
            has_pixels: true,
            ..Default::default()
        },
        words: words.iter().map(|(t, x, y)| word_at(t, *x, *y)).collect(),
        ..Default::default()
    }
}

#[test]
fn gate_a_stop_conditions_duplicate_fulltime_and_popup_at_boundary() {
    let mut cfg = AppConfig {
        dry_run: true,
        ..Default::default()
    };
    cfg.my_league.stop_after_matches = 1;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));

    let match_start = obs_from(&[("设置", 0.20, 0.20), ("球场", 0.50, 0.50), ("下一步", 0.86, 0.92)]);
    let mut in_match = obs_from(&[("上半场", 0.10, 0.08), ("0 - 0", 0.13, 0.08), ("12:34", 0.16, 0.08)]);
    in_match.probes.pitch_like = true;
    let fulltime = obs_from(&[("全场", 0.62, 0.08), ("球员评价", 0.50, 0.30), ("下一步", 0.86, 0.92)]);

    let _ = engine.tick(&match_start);
    let _ = engine.tick(&in_match);

    // Duplicate FullTime frames must count exactly once and stay stopped.
    for i in 0..3 {
        let out = engine.tick(&fulltime);
        assert_eq!(engine.matches_done(), 1, "step {i}: duplicate fulltime must not double-count");
        assert!(engine.is_stopped(), "step {i}: engine must stop at 1 match");
        assert_eq!(out, BotAction::Nothing);
    }

    // Popup interruption after stop boundary must never misconfirm or restart.
    let mut popup = obs_from(&[("确定", 0.50, 0.72), ("取消", 0.35, 0.72)]);
    popup.probes.dialog_panel_on_black = true;
    assert_eq!(engine.tick(&popup), BotAction::Nothing);
    assert_eq!(engine.matches_done(), 1);
    assert!(engine.is_stopped());

    // Weekly completed event must retire without launching another match.
    let mut wk = WeeklyScenario::new();
    let mut wk_done = obs_from(&[
        ("前往比赛", 0.15, 0.24),
        ("获得的主要奖励", 0.75, 0.66),
        ("距离下个奖励还差910点积分", 0.67, 0.41),
        ("100 GP", 0.73, 0.49),
    ]);
    wk_done.probes.league_go_match_focused = true;
    wk_done.words[3].w = 0.049;
    wk_done.probes.weekly_main_reward_green_check = true;
    let wk_cfg = AppConfig::default();
    let mut actions = Vec::new();
    for _ in 0..4 {
        actions.push(wk.step(&wk_done, &wk_cfg));
    }
    assert!(
        !actions.iter().any(|a| a.is_confirm()),
        "completed weekly event must never emit Confirm: {actions:?}"
    );
}

#[test]
fn gate_b_navigation_2x_to_3x_to_4x_zero_misconfirm_and_metrics() {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();
    cfg.my_league.buy_condition_boost = false;
    cfg.my_league.buy_coach_boost = false;

    let mut s = MyLeagueScenario::new();
    let mut dpad_count = 0usize;
    let mut back_count = 0usize;
    let mut confirm_count = 0usize;
    let mut latencies_us = Vec::new();

    // 1) First screen only shows 2x (row 2) -> must scroll down, zero Confirm/Back.
    let mut frame_2x = obs_from(&[
        ("我的联赛物品", 0.14, 0.10),
        ("经验值", 0.25, 0.45),
        ("2×", 0.35, 0.45),
    ]);
    frame_2x.probes.league_item_focus = Some(LeagueItemFocus { row: 2, in_use: false });
    let t0 = Instant::now();
    let a0 = s.step(&frame_2x, &cfg);
    latencies_us.push(t0.elapsed().as_micros());
    assert!(!a0.is_confirm() && !matches!(a0, BotAction::Back), "2x must not confirm or exit: {a0:?}");
    if matches!(a0, BotAction::DpadDown | BotAction::DpadUp | BotAction::DpadLeft | BotAction::DpadRight) {
        dpad_count += 1;
    }

    // 2) Scrolled to 3x (row 4) -> still not 4x, must not confirm 3x or exit.
    let mut frame_3x = obs_from(&[
        ("我的联赛物品", 0.14, 0.10),
        ("经验值", 0.25, 0.50),
        ("3×", 0.35, 0.50),
    ]);
    frame_3x.probes.league_item_focus = Some(LeagueItemFocus { row: 4, in_use: false });
    let t1 = Instant::now();
    let a1 = s.step(&frame_3x, &cfg);
    latencies_us.push(t1.elapsed().as_micros());
    assert!(!a1.is_confirm() && !matches!(a1, BotAction::Back), "3x must not confirm or exit: {a1:?}");
    if matches!(a1, BotAction::DpadDown | BotAction::DpadUp | BotAction::DpadLeft | BotAction::DpadRight) {
        dpad_count += 1;
    }

    // 3) Scrolled to 4x (row 6), first with stale flag -> zero Confirm; then fresh -> allows Confirm.
    let mut frame_4x_stale = obs_from(&[
        ("我的联赛物品", 0.14, 0.10),
        ("经验值", 0.25, 0.55),
        ("4×", 0.35, 0.55),
    ]);
    frame_4x_stale.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
    frame_4x_stale.evidence_stale = true;
    let t2 = Instant::now();
    let a2 = s.step(&frame_4x_stale, &cfg);
    latencies_us.push(t2.elapsed().as_micros());
    assert!(!a2.is_confirm(), "stale 4x must not confirm: {a2:?}");

    let mut frame_4x = frame_4x_stale;
    frame_4x.evidence_stale = false;
    for _ in 0..4 {
        let t = Instant::now();
        let a = s.step(&frame_4x, &cfg);
        latencies_us.push(t.elapsed().as_micros());
        if matches!(a, BotAction::Back) {
            back_count += 1;
        } else if a.is_confirm() {
            confirm_count += 1;
            break;
        } else if matches!(a, BotAction::DpadDown | BotAction::DpadUp | BotAction::DpadLeft | BotAction::DpadRight) {
            dpad_count += 1;
        }
    }
    assert_eq!(back_count, 0, "normal 2x->3x->4x path must not exit/re-enter before Confirm");
    assert!(confirm_count >= 1, "fresh focused 4x must reach Confirm");

    latencies_us.sort_unstable();
    let p50 = latencies_us[latencies_us.len() / 2];
    let p95 = latencies_us[(latencies_us.len() * 95 / 100).min(latencies_us.len() - 1)];
    println!("Gate B [2x->3x->4x]: dpad={dpad_count} confirm={confirm_count} back={back_count} p50={p50}us p95={p95}us");
}

#[test]
fn gate_c_vision_coordination_blocks_stale_black_and_popup_conflict() {
    let cfg = AppConfig {
        dry_run: true,
        ..Default::default()
    };
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    assert!(engine.set_active("intl"));

    // Fresh GoMatch -> then stale/black/popup conflict must never reuse old confirm box.
    let mut go_match = obs_from(&[("前往比赛", 0.50, 0.80), ("我的联赛", 0.20, 0.10)]);
    go_match.probes.league_go_match_focused = true;
    go_match.detects.push(Detect { c: 0, s: 0.95, x: 0.40, y: 0.75, w: 0.20, h: 0.10 });
    let _ = engine.tick(&go_match);

    let mut stale = go_match.clone();
    stale.evidence_stale = true;
    let a_stale = engine.tick(&stale);
    assert!(!a_stale.is_confirm(), "stale frame must not confirm: {a_stale:?}");

    let black = Observation {
        mostly_black: true,
        ..Default::default()
    };
    let a_black = engine.tick(&black);
    assert!(!a_black.is_confirm(), "black frame must not confirm: {a_black:?}");

    let mut popup_conflict = obs_from(&[("确定", 0.50, 0.72), ("取消", 0.35, 0.72)]);
    popup_conflict.probes.dialog_panel_on_black = true;
    popup_conflict.probes.unlabelled_popup_button = true;
    let a_popup = engine.tick(&popup_conflict);
    assert!(!a_popup.is_confirm(), "unlabelled popup conflict must not confirm: {a_popup:?}");

    // Fresh MatchStartPage resumes cleanly.
    let ms = obs_from(&[("设置", 0.20, 0.20), ("球场", 0.50, 0.50), ("下一步", 0.86, 0.92)]);
    let a_resume = engine.tick(&ms);
    assert_ne!(a_resume, BotAction::Nothing);
}

#[test]
fn gate_b_weekly_offscreen_tile_swallowed_key_and_insufficient_points() {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();

    // 1) Swallowed key: identical 2x frame after DpadDown still keeps navigating without misconfirming.
    let mut ml = MyLeagueScenario::new();
    let mut frame_2x = obs_from(&[
        ("我的联赛物品", 0.14, 0.10),
        ("经验值", 0.25, 0.45),
        ("2×", 0.35, 0.45),
    ]);
    frame_2x.probes.league_item_focus = Some(LeagueItemFocus { row: 2, in_use: false });
    let a0 = ml.step(&frame_2x, &cfg);
    let a1 = ml.step(&frame_2x, &cfg); // Swallowed key -> same frame again
    assert!(!a0.is_confirm() && !a1.is_confirm(), "swallowed key must never confirm: {a0:?}, {a1:?}");

    // 2) Insufficient points popup: zero Confirm + bounded exit/back.
    let mut ins = obs_from(&[("积分不足", 0.45, 0.48), ("确认", 0.50, 0.70)]);
    ins.probes.dialog_panel_on_black = true;
    for i in 0..3 {
        let a = ml.step(&ins, &cfg);
        assert!(!a.is_confirm(), "insufficient points step {i} must never confirm: {a:?}");
    }

    // 3) Weekly offscreen tile: activity list with target not yet visible -> scrolls/navigates without misconfirming.
    let mut wk = WeeklyScenario::new();
    let wk_list = obs_from(&[
        ("对阵AI", 0.20, 0.08),
        ("对阵玩家", 0.40, 0.08),
        ("主题活动", 0.25, 0.35),
        ("返回", 0.10, 0.92),
    ]);
    for i in 0..2 {
        let a = wk.step(&wk_list, &cfg);
        assert!(!a.is_confirm(), "offscreen weekly tile step {i} must not blind-confirm: {a:?}");
    }
}

#[test]
fn gate_c_real_testdata_tiny_small_yolo_conflict_bounded_review() {
    use std::path::Path;
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    let sample = repo.join("tests/EfootballBot.Tests/TestData/myleague_gp_reward_popup.png");
    assert!(sample.exists(), "missing fixture: {}", sample.display());

    let (bgra, w, h) = load_image_bgra(&sample).expect("load TestData fixture");
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: "myleague_gp_reward_popup.png".into() };

    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..VisionOptions::default() })
            .expect("load vision");
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = engine.observe(&frame, &mut vision).expect("observe real fixture");
        // Inject conflict: stale evidence flag + unlabelled popup probe -> must NOT emit Confirm!
        obs.evidence_stale = true;
        obs.probes.unlabelled_popup_button = true;
        let a_conflict = engine.tick(&obs);
        assert!(!a_conflict.is_confirm(), "{tier:?}: conflict/stale must block Confirm: {a_conflict:?}");
        println!("Gate C real fixture ({tier:?}): {w}x{h} conflict_action={a_conflict:?}");
    }
}
