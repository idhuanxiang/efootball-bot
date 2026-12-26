use std::path::Path;

use v2_bot::engine::BotEngine;
use v2_bot::match_brain::PageKind;
use v2_bot::pipeline::{DecisionOutput, DecisionPolicy, EngineDecisionPolicy};
use v2_bot::probes::LeagueItemFocus;
use v2_bot::scenarios::ai_ladder::AiLadderScenario;
use v2_bot::scenarios::my_league::MyLeagueScenario;
use v2_bot::scenarios::stud::StudScenario;
use v2_bot::scenarios::weekly::WeeklyScenario;
use v2_bot::shadow::{
    run_zero_input_shadow, verify_shadow_against_expectations, ExpectedAction, ExpectedStep,
};
use v2_bot::{BotAction, Observation, Scenario, Word};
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

    let private = std::env::var_os("EFB_POPUP_DIR").map(std::path::PathBuf::from);
    let mut skipped = 0;
    for rel in tracked_samples.into_iter().chain(optional_samples) {
        let path = match &private {
            Some(dir) if optional_samples.contains(&rel) => dir.join(Path::new(rel).file_name().unwrap()),
            _ => repo.join(rel),
        };
        if !path.exists() && optional_samples.contains(&rel) && private.is_none() {
            skipped += 1;
            continue;
        }
        assert!(path.is_file(), "missing requested popup fixture: {rel}");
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
    println!("popup fixtures: tested={}, skipped={skipped}", tracked_samples.len()+optional_samples.len()-skipped);
}

#[test]
#[ignore = "private fixture: set EFB_WEEKLY_SAMPLE and run with --include-ignored"]
fn r1_real_weekly_event_main_reward_done_tiny_and_small() {
    let sample = std::env::var_os("EFB_WEEKLY_SAMPLE").expect("set EFB_WEEKLY_SAMPLE");
    let sample = Path::new(&sample);
    assert!(sample.is_file(), "missing weekly sample");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = repo.join("src/EfootballBot/models");
    let (bgra, w, h) = load_image_bgra(sample).expect("load weekly-event-main-reward-done.png");
    let frame = v2_vision::Frame {
        bgra,
        w,
        h,
        stride: w * 4,
        dbg: "weekly-event-main-reward-done.png".into(),
    };

    for tier in [v2_core::config::OcrModelTier::Tiny, v2_core::config::OcrModelTier::Small] {
        let opts = VisionOptions {
            tier,
            ..VisionOptions::default()
        };
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, opts).expect("load vision");
        let mut engine = my_league_engine();
        let obs = engine.observe(&frame, &mut vision).expect("observe R1 weekly frame");
        let wk = v2_bot::scenarios::weekly::classify_weekly(&obs);
        let done = v2_bot::scenarios::weekly::is_main_reward_done(&obs);
        println!(
            "R1 real sample ({tier:?}): {w}x{h} wk={wk:?} main_reward_done={done} green_check={} words={:?}",
            obs.probes.weekly_main_reward_green_check,
            obs.words.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(wk, v2_bot::scenarios::weekly::WkScreen::EventHome, "{tier:?}");
        assert!(done, "{tier:?} must detect main reward done on real EventHome sample");

        let mut weekly = v2_bot::scenarios::weekly::WeeklyScenario::new();
        let cfg = AppConfig::default();
        // Verify AtHome and LaunchReady both retire with Back, never Confirm.
        assert_eq!(weekly.step(&obs, &cfg), v2_bot::BotAction::Wait(800));
        assert_eq!(weekly.step(&obs, &cfg), v2_bot::BotAction::Wait(600));
        assert_eq!(weekly.step(&obs, &cfg), v2_bot::BotAction::Wait(150));
        assert_eq!(weekly.step(&obs, &cfg), v2_bot::BotAction::Back);
        assert!(weekly.done_slots().contains(&0));
    }
}

fn scenario_engine(id: &str, stop_after_matches: i32) -> BotEngine {
    let mut cfg = AppConfig::default();
    cfg.dry_run = true;
    cfg.my_league.stop_after_matches = stop_after_matches;
    cfg.weekly.stop_after_matches = stop_after_matches;
    cfg.ai_ladder.stop_after_matches = stop_after_matches;
    let mut engine = BotEngine::new(cfg);
    engine.register(Box::new(MyLeagueScenario::new()));
    engine.register(Box::new(WeeklyScenario::new()));
    engine.register(Box::new(AiLadderScenario::new()));
    engine.register(Box::new(StudScenario::buy()));
    assert!(engine.set_active(id), "failed to activate scenario {id}");
    engine
}

#[test]
fn four_scenarios_reject_interrupted_confirm_sequences() {
    for id in ["intl", "intlweekly", "intlladder", "intlstudbuy"] {
        let mut engine = scenario_engine(id, 1);
        let mut stale = words_obs(&["设置", "球场", "下一步"]);
        stale.evidence_stale = true;
        let mut black = words_obs(&[]);
        black.mostly_black = true;
        let mut popup = words_obs(&["确认", "取消"]);
        popup.evidence_stale = true;
        for obs in [&stale, &black, &black, &popup, &stale] {
            let action = engine.tick(obs);
            assert!(!action.is_confirm(), "{id}: {action:?}");
            assert_eq!(engine.matches_done(), 0, "{id}");
        }
    }
}

struct FaultInjectingPolicy {
    inner: EngineDecisionPolicy,
    inject_step: usize,
    override_action: Option<BotAction>,
    override_stopped: Option<bool>,
    step: usize,
}

impl DecisionPolicy for FaultInjectingPolicy {
    fn policy_name(&self) -> &'static str {
        "fault-injecting-shadow"
    }

    fn evaluate(&mut self, obs: &Observation) -> DecisionOutput {
        let mut out = self.inner.evaluate(obs);
        if self.step == self.inject_step {
            if let Some(a) = &self.override_action {
                out.action = a.clone();
            }
            if let Some(s) = self.override_stopped {
                out.stopped = s;
            }
        }
        self.step += 1;
        out
    }
}

#[test]
fn r4_shadow_catches_single_side_and_both_wrong_faults() {
    let mut stale = words_obs(&["我的联赛", "前往比赛"]);
    stale.evidence_stale = true;
    let frames = vec![
        ("home".into(), words_obs(&["我的联赛", "前往比赛", "比赛记录", "兑换积分"])),
        ("stale".into(), stale.clone()),
    ];

    // 1) 单边错误动作注入：必须检出 action_divergences == 1 且定位到 step #1。
    let mut base1 = scenario_engine("intl", 0);
    let mut pol1 = FaultInjectingPolicy {
        inner: EngineDecisionPolicy::new(scenario_engine("intl", 0)),
        inject_step: 1,
        override_action: Some(BotAction::Confirm),
        override_stopped: None,
        step: 0,
    };
    let rep1 = run_zero_input_shadow(&mut base1, &mut pol1, &frames);
    assert_eq!(rep1.action_divergences, 1);
    assert_eq!(rep1.first_divergence.as_ref().map(|d| d.step), Some(1));

    // 2) 单边提前停机注入：必须检出 stop_divergences == 1。
    let mut base2 = scenario_engine("intl", 0);
    let mut pol2 = FaultInjectingPolicy {
        inner: EngineDecisionPolicy::new(scenario_engine("intl", 0)),
        inject_step: 1,
        override_action: None,
        override_stopped: Some(true),
        step: 0,
    };
    let rep2 = run_zero_input_shadow(&mut base2, &mut pol2, &frames);
    assert_eq!(rep2.stop_divergences, 1);

    // 3) 反例：两边同时犯错（都在 stale 帧误按或都输出相同动作，分歧=0），独立预期仍必须拦截。
    struct ConstantPolicy(BotAction);
    impl DecisionPolicy for ConstantPolicy {
        fn policy_name(&self) -> &'static str {
            "constant-shadow"
        }

        fn evaluate(&mut self, _obs: &Observation) -> DecisionOutput {
            DecisionOutput {
                page: PageKind::Unknown,
                action: self.0.clone(),
                stopped: false,
                stop_reason: None,
            }
        }
    }
    let mut base_both_wrong = scenario_engine("intl", 0);
    let mut pol_both_wrong = ConstantPolicy(BotAction::Nothing);
    let same_frames = vec![("stale_only".into(), stale)];
    let wrong_expected = vec![ExpectedStep {
        page: Some(PageKind::LeaguePage),
        action: ExpectedAction::AnyConfirm,
        stopped: Some(false),
        matches_done: Some(0),
    }];
    // Both baseline (Nothing on stale) and ConstantPolicy(Nothing) agree (0 divergences),
    // yet independent expectation expects Confirm -> must fail at step #0!
    let diff = verify_shadow_against_expectations(
        &mut base_both_wrong,
        &mut pol_both_wrong,
        &same_frames,
        &wrong_expected,
    )
    .unwrap_err();
    assert!(diff.contains("step #0 (stale_only)"), "got={diff}");

    // 4) 拒绝空轨迹 & 校验重复计数预期。
    let mut b_empty = scenario_engine("intl", 0);
    let mut p_empty = EngineDecisionPolicy::new(scenario_engine("intl", 0));
    assert!(verify_shadow_against_expectations(&mut b_empty, &mut p_empty, &[], &[]).is_err());

    let dup_frames = vec![
        ("fulltime".into(), words_obs(&["全场", "球员评价", "下一步"])),
    ];
    let bad_count_expected = vec![ExpectedStep {
        page: Some(PageKind::FullTime),
        action: ExpectedAction::AnyConfirm,
        stopped: Some(false),
        matches_done: Some(2), // deliberate wrong expected count to prove count mismatch is caught
    }];
    let mut b_cnt = scenario_engine("intl", 0);
    let mut p_cnt = EngineDecisionPolicy::new(scenario_engine("intl", 0));
    let cnt_err = verify_shadow_against_expectations(
        &mut b_cnt,
        &mut p_cnt,
        &dup_frames,
        &bad_count_expected,
    )
    .unwrap_err();
    assert!(cnt_err.contains("matches_done mismatch"), "got={cnt_err}");
}

#[test]
fn e_four_scenarios_zero_input_shadow_parity_with_expectations() {
    let w_at = |text: &str, x: f32, y: f32| Word {
        text: text.to_string(),
        x,
        y,
        w: 0.12,
        h: 0.035,
        score: 0.96,
    };
    let make_obs = |words: Vec<Word>| {
        let mut o = Observation {
            words,
            width: 1280,
            height: 720,
            ..Observation::default()
        };
        o.probes.has_pixels = true;
        o
    };

    let mut cancel_popup = make_obs(vec![
        w_at("确认", 0.40, 0.70),
        w_at("取消", 0.60, 0.70),
    ]);
    cancel_popup.probes.dialog_panel_on_black = true;
    cancel_popup.probes.unlabelled_popup_button = true;
    cancel_popup.detects = vec![v2_bot::Detect {
        c: 2,
        x: 0.40,
        y: 0.70,
        w: 0.14,
        h: 0.05,
        s: 0.95,
    }];
    cancel_popup.popup_buttons = vec![
        v2_bot::popup_brain::PopupButton {
            label: "确认".into(),
            is_confirm: true,
            center_x: 0.40,
            center_y: 0.70,
            w: 0.14,
            h: 0.05,
            luma: 140,
            accent: 0.2,
        },
        v2_bot::popup_brain::PopupButton {
            label: "取消".into(),
            is_confirm: false,
            center_x: 0.60,
            center_y: 0.70,
            w: 0.14,
            h: 0.05,
            luma: 140,
            accent: 0.2,
        },
    ];

    let mut ml_home = make_obs(vec![
        w_at("我的联赛", 0.20, 0.10),
        w_at("前往比赛", 0.15, 0.24),
        w_at("比赛记录", 0.45, 0.24),
        w_at("兑换积分", 0.20, 0.72),
    ]);
    ml_home.probes.league_go_match_focused = true;

    let match_start = make_obs(vec![
        w_at("设置", 0.20, 0.20),
        w_at("球场", 0.50, 0.50),
        w_at("下一步", 0.86, 0.92),
    ]);
    let mut in_match = make_obs(vec![
        w_at("上半场", 0.10, 0.08),
        w_at("0 - 0", 0.13, 0.08),
        w_at("12:34", 0.16, 0.08),
    ]);
    in_match.probes.has_pixels = true;
    in_match.probes.pitch_like = true;
    let fulltime = make_obs(vec![
        w_at("全场", 0.62, 0.08),
        w_at("球员评价", 0.50, 0.30),
        w_at("下一步", 0.86, 0.92),
    ]);

    let mut stale_league = ml_home.clone();
    stale_league.evidence_stale = true;

    // 1) 我的联赛：正常开赛/终场计数 + 弹窗 + 旧帧 + 达到场次上限停机。
    let my_league_frames = vec![
        ("ml_home".into(), ml_home),
        ("ml_start".into(), match_start.clone()),
        ("ml_in_match".into(), in_match.clone()),
        ("ml_fulltime".into(), fulltime.clone()),
        ("ml_popup".into(), cancel_popup.clone()),
        ("ml_stale".into(), stale_league),
    ];
    let my_league_exp = vec![
        ExpectedStep { page: Some(PageKind::LeaguePage), action: ExpectedAction::Dpad, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::MatchStartPage), action: ExpectedAction::AnyConfirm, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::InMatch), action: ExpectedAction::IdleTap, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::FullTime), action: ExpectedAction::Nothing, stopped: Some(true), matches_done: Some(1) },
        ExpectedStep { page: Some(PageKind::FullTime), action: ExpectedAction::Nothing, stopped: Some(true), matches_done: Some(1) },
        ExpectedStep { page: Some(PageKind::FullTime), action: ExpectedAction::Nothing, stopped: Some(true), matches_done: Some(1) },
    ];

    // 2) 每周活动：已完成主页(含主要奖励已获得)退槽 + 弹窗 + 旧帧。
    let mut wk_done_home = make_obs(vec![
        w_at("前往比赛", 0.15, 0.24),
        w_at("获得的主要奖励", 0.75, 0.66),
        w_at("距离下个奖励还差910点积分", 0.67, 0.41),
        Word { w: 0.049, ..w_at("100 GP", 0.73, 0.49) },
    ]);
    wk_done_home.probes.league_go_match_focused = true;
    wk_done_home.probes.weekly_main_reward_green_check = true;
    let mut wk_stale = make_obs(vec![
        w_at("对阵AI", 0.20, 0.08),
        w_at("对阵玩家", 0.40, 0.08),
        w_at("返回", 0.10, 0.92),
    ]);
    wk_stale.evidence_stale = true;
    let weekly_frames = vec![
        ("wk_done_1".into(), wk_done_home.clone()),
        ("wk_done_2".into(), wk_done_home.clone()),
        ("wk_done_review".into(), wk_done_home.clone()),
        ("wk_done_retire".into(), wk_done_home),
        ("wk_popup".into(), cancel_popup.clone()),
        ("wk_stale".into(), wk_stale),
    ];
    let weekly_exp = vec![
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::AnyBack, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::HasConfirm), action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
    ];

    // 3) AI 天梯：组别主页 -> 比赛 -> 终场停机。
    let mut al_home = make_obs(vec![
        w_at("eFootball联赛", 0.20, 0.10),
        w_at("当前组别", 0.30, 0.20),
        w_at("前往比赛", 0.15, 0.24),
    ]);
    al_home.probes.league_go_match_focused = true;
    let mut al_stale = al_home.clone();
    al_stale.evidence_stale = true;
    let al_frames = vec![
        ("al_home_settle".into(), al_home.clone()),
        ("al_home".into(), al_home),
        ("al_start".into(), match_start),
        ("al_in_match".into(), in_match),
        ("al_fulltime".into(), fulltime),
        ("al_stale".into(), al_stale),
    ];
    let al_exp = vec![
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::Dpad, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::MatchStartPage), action: ExpectedAction::AnyConfirm, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::InMatch), action: ExpectedAction::IdleTap, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::FullTime), action: ExpectedAction::Nothing, stopped: Some(true), matches_done: Some(1) },
        ExpectedStep { page: Some(PageKind::FullTime), action: ExpectedAction::Nothing, stopped: Some(true), matches_done: Some(1) },
    ];

    // 4) 球员培训（买种马）：主菜单导航 + 弹窗 + 旧帧。
    let mut stud_main = make_obs(vec![
        w_at("比赛", 0.15, 0.12),
        w_at("合约", 0.35, 0.12),
        w_at("我的球队", 0.55, 0.12),
    ]);
    stud_main.detects.push(v2_vision::Detect {
        c: 3,
        s: 0.92,
        x: 0.10,
        y: 0.10,
        w: 0.20,
        h: 0.10,
    });
    let mut stud_stale = stud_main.clone();
    stud_stale.evidence_stale = true;
    let stud_frames = vec![
        ("stud_main".into(), stud_main),
        ("stud_popup".into(), cancel_popup),
        ("stud_stale".into(), stud_stale),
    ];
    let stud_exp = vec![
        ExpectedStep { page: None, action: ExpectedAction::Dpad, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: Some(PageKind::HasConfirm), action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
        ExpectedStep { page: None, action: ExpectedAction::Wait, stopped: Some(false), matches_done: Some(0) },
    ];

    for (id, stop_n, frames, exp) in [
        ("intl", 1, my_league_frames, my_league_exp),
        ("intlweekly", 0, weekly_frames, weekly_exp),
        ("intlladder", 1, al_frames, al_exp),
        ("intlstudbuy", 0, stud_frames, stud_exp),
    ] {
        let mut baseline = scenario_engine(id, stop_n);
        let mut policy = EngineDecisionPolicy::new(scenario_engine(id, stop_n));
        let report = verify_shadow_against_expectations(&mut baseline, &mut policy, &frames, &exp)
            .unwrap_or_else(|e| panic!("scenario {id} shadow failed:\n{e}"));
        assert!(report.total_steps > 0);
        assert_eq!(report.page_divergences, 0, "{id}: {:?}", report.first_divergence);
        assert_eq!(report.action_divergences, 0, "{id}: {:?}", report.first_divergence);
        assert_eq!(report.stop_divergences, 0, "{id}: {:?}", report.first_divergence);
        println!(
            "Shadow parity [{id}]: steps={} div=0/0/0 base_p50={}us p95={}us | shadow_p50={}us p95={}us",
            report.total_steps,
            report.baseline_p50_us,
            report.baseline_p95_us,
            report.shadow_p50_us,
            report.shadow_p95_us
        );
    }
}
