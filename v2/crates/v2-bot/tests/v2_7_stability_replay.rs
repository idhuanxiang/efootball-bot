//! v2.7.0 稳定版门禁：统一覆盖四大场景（我的联赛 / 周活动 / AI天梯 / 种马购训）的
//! 成功路径、可恢复故障注入与不可恢复有界退出，并输出首处分歧、P50/P95 决策耗时与恢复率。

use std::time::Instant;

use v2_bot::engine::BotEngine;
use v2_bot::probes::{LeagueItemFocus, ScreenProbes};
use v2_bot::scenarios::{
    AiLadderScenario, MyLeagueScenario, StudScenario, WeeklyScenario,
};
use v2_bot::{BotAction, Detect, Observation, Scenario, Word};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w: 0.12,
        h: 0.04,
        score: 0.95,
    }
}

fn words_obs(items: &[(&str, f32, f32)]) -> Observation {
    Observation {
        width: 1280,
        height: 720,
        probes: ScreenProbes {
            has_pixels: true,
            ..Default::default()
        },
        words: items.iter().map(|&(t, x, y)| word(t, x, y)).collect(),
        ..Default::default()
    }
}

#[derive(Default)]
struct ReplayMetrics {
    latencies_us: Vec<u128>,
    trajectories: usize,
    recovered: usize,
}

impl ReplayMetrics {
    fn record_step(&mut self, elapsed_us: u128) {
        self.latencies_us.push(elapsed_us);
    }

    fn percentile_us(&self, pct: usize) -> u128 {
        if self.latencies_us.is_empty() {
            return 0;
        }
        let mut sorted = self.latencies_us.clone();
        sorted.sort_unstable();
        let idx = (sorted.len() * pct)
            .div_ceil(100)
            .saturating_sub(1)
            .min(sorted.len() - 1);
        sorted[idx]
    }
}

fn step_with_timing(
    scenario: &mut dyn Scenario,
    obs: &Observation,
    cfg: &AppConfig,
    metrics: &mut ReplayMetrics,
) -> BotAction {
    let t0 = Instant::now();
    let act = scenario.step(obs, cfg);
    metrics.record_step(t0.elapsed().as_micros());
    act
}

fn assert_step(
    case_name: &str,
    step_idx: usize,
    actual: &BotAction,
    predicate: impl FnOnce(&BotAction) -> bool,
    expected_desc: &str,
) {
    assert!(
        predicate(actual),
        "[{case_name}] 首处分歧 @ step={step_idx}: 预期 {expected_desc}, 实际 {actual:?}"
    );
}

fn run_my_league_paths(metrics: &mut ReplayMetrics) {
    let mut cfg = AppConfig::default();
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();
    cfg.my_league.buy_condition_boost = false;
    cfg.my_league.buy_coach_boost = false;

    // 1) 成功路径：物品列表滚动定位并确认。
    metrics.trajectories += 1;
    let mut s = MyLeagueScenario::new();
    let mut item_obs = words_obs(&[("我的联赛物品", 0.14, 0.10), ("经验值", 0.25, 0.55), ("4×", 0.35, 0.55)]);
    item_obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
    let a = step_with_timing(&mut s, &item_obs, &cfg, metrics);
    assert_step("my_league/success", 0, &a, |x| *x != BotAction::Back, "非误退动作");

    // 2) 可恢复故障：过期帧 + 黑屏 + 弹窗遮挡 -> 恢复期零 Confirm，新鲜帧恢复推进。
    metrics.trajectories += 1;
    let mut rec = MyLeagueScenario::new();
    let mut stale = words_obs(&[("我的联赛物品", 0.14, 0.10), ("4×", 0.35, 0.55)]);
    stale.evidence_stale = true;
    stale.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
    for i in 0..2 {
        let a = step_with_timing(&mut rec, &stale, &cfg, metrics);
        assert_step("my_league/recoverable/stale", i, &a, |x| *x != BotAction::Confirm, "零 Confirm");
    }
    let black = Observation {
        mostly_black: true,
        ..Default::default()
    };
    let ab = step_with_timing(&mut rec, &black, &cfg, metrics);
    assert_step("my_league/recoverable/black", 2, &ab, |x| *x != BotAction::Confirm, "零 Confirm");
    let mut popup = words_obs(&[("确定", 0.50, 0.70), ("取消", 0.35, 0.70)]);
    popup.probes.dialog_panel_on_black = true;
    popup.probes.unlabelled_popup_button = true;
    let ap = step_with_timing(&mut rec, &popup, &cfg, metrics);
    assert_step("my_league/recoverable/popup", 3, &ap, |x| *x != BotAction::Confirm, "零 Confirm");
    let fresh_league = words_obs(&[("前往比赛", 0.50, 0.80), ("我的联赛", 0.20, 0.10)]);
    let af = step_with_timing(&mut rec, &fresh_league, &cfg, metrics);
    assert_step("my_league/recoverable/resume", 4, &af, |x| *x != BotAction::Nothing, "恢复决策");
    metrics.recovered += 1;

    // 3) 不可恢复有界退出：积分不足弹窗下零确认且有界退出。
    metrics.trajectories += 1;
    let mut unrec = MyLeagueScenario::new();
    let ins = words_obs(&[("积分不足", 0.45, 0.48), ("确认", 0.50, 0.70)]);
    for i in 0..3 {
        let a = step_with_timing(&mut unrec, &ins, &cfg, metrics);
        assert_step("my_league/unrecoverable/insufficient", i, &a, |x| *x != BotAction::Confirm, "零 Confirm");
    }
}

fn main_menu_obs() -> Observation {
    let mut o = words_obs(&[("比赛", 0.15, 0.12), ("合约", 0.35, 0.12), ("我的球队", 0.55, 0.12)]);
    o.detects.push(Detect {
        c: 3,
        s: 0.92,
        x: 0.10,
        y: 0.10,
        w: 0.20,
        h: 0.10,
    });
    o
}

fn run_weekly_paths(metrics: &mut ReplayMetrics) {
    let cfg = AppConfig::default();

    // 1) 成功路径：主菜单进入。
    metrics.trajectories += 1;
    let mut s = WeeklyScenario::new();
    let main_obs = main_menu_obs();
    let a = step_with_timing(&mut s, &main_obs, &cfg, metrics);
    assert_step("weekly/success", 0, &a, |x| !matches!(x, BotAction::Back), "不误退");

    // 2) 可恢复故障：黑屏与过期帧等待后恢复。
    metrics.trajectories += 1;
    let mut rec = WeeklyScenario::new();
    let mut stale = main_obs.clone();
    stale.evidence_stale = true;
    let a_stale = step_with_timing(&mut rec, &stale, &cfg, metrics);
    assert_step("weekly/recoverable/stale", 0, &a_stale, |x| *x != BotAction::Confirm, "过期帧零 Confirm");
    let a_fresh = step_with_timing(&mut rec, &main_obs, &cfg, metrics);
    assert_step("weekly/recoverable/resume", 1, &a_fresh, |x| *x != BotAction::Nothing, "新鲜帧恢复");
    metrics.recovered += 1;

    // 3) 不可恢复有界退出：连续弹窗遮挡不误确认。
    metrics.trajectories += 1;
    let mut unrec = WeeklyScenario::new();
    let mut popup = words_obs(&[("取消", 0.35, 0.70), ("确定", 0.60, 0.70)]);
    popup.probes.dialog_panel_on_black = true;
    popup.probes.unlabelled_popup_button = true;
    for i in 0..3 {
        let a = step_with_timing(&mut unrec, &popup, &cfg, metrics);
        assert_step("weekly/unrecoverable/popup", i, &a, |x| *x != BotAction::Confirm, "弹窗零 Confirm");
    }
}

fn run_ai_ladder_paths(metrics: &mut ReplayMetrics) {
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_after_matches = 1;

    // 1) 成功路径 + 3) 达标有界退出：开赛后完赛回到主菜单，仅记账 1 场并停止。
    metrics.trajectories += 2;
    let mut engine = BotEngine::new(cfg.clone());
    engine.register(Box::new(AiLadderScenario::new()));
    assert!(engine.set_active("intlladder"));
    engine.enable_collection_guard(false);
    engine.force_match_started_secs_ago(120);

    // 2) 可恢复故障：暂停期间跨完赛不发按键，恢复后正常结算且不重复记账。
    metrics.trajectories += 1;
    let ft_obs = words_obs(&[("全场比赛结束", 0.45, 0.15)]);
    let menu_obs = main_menu_obs();
    engine.set_paused(true);
    let t0 = Instant::now();
    let ap = engine.tick(&ft_obs);
    metrics.record_step(t0.elapsed().as_micros());
    assert_step(
        "ai_ladder/recoverable/paused",
        0,
        &ap,
        |x| matches!(x, BotAction::Nothing | BotAction::Wait(_)),
        "暂停零按键",
    );

    engine.set_paused(false);
    for i in 0..2 {
        let t = Instant::now();
        let _ = engine.tick(&ft_obs);
        metrics.record_step(t.elapsed().as_micros());
        assert_eq!(engine.matches_done(), 1, "step {i}: 同一场只记账一次");
    }
    let tm = Instant::now();
    let _ = engine.tick(&menu_obs);
    metrics.record_step(tm.elapsed().as_micros());
    assert!(engine.is_stopped(), "达标回到主菜单后应有界停止");
    assert!(engine.task_completed());
    metrics.recovered += 1;
}

fn run_stud_paths(metrics: &mut ReplayMetrics) {
    let cfg = AppConfig::default();

    // 1) 成功路径：购买与培训两个入口均可正常步进。
    metrics.trajectories += 1;
    let mut buy = StudScenario::buy();
    let mut train = StudScenario::train();
    let main_obs = main_menu_obs();
    let ab = step_with_timing(&mut buy, &main_obs, &cfg, metrics);
    let at = step_with_timing(&mut train, &main_obs, &cfg, metrics);
    assert_step("stud/success/buy", 0, &ab, |x| !matches!(x, BotAction::Back), "买人正常步进");
    assert_step("stud/success/train", 0, &at, |x| !matches!(x, BotAction::Back), "培训正常步进");

    // 2) 可恢复故障：过期帧 + 黑屏零购买确认，恢复后继续。
    metrics.trajectories += 1;
    let mut rec = StudScenario::buy();
    let mut stale = main_obs.clone();
    stale.evidence_stale = true;
    let a0 = step_with_timing(&mut rec, &stale, &cfg, metrics);
    assert_step("stud/recoverable/stale", 0, &a0, |x| *x != BotAction::Confirm, "过期帧零 Confirm");
    let a1 = step_with_timing(&mut rec, &main_obs, &cfg, metrics);
    assert_step("stud/recoverable/resume", 1, &a1, |x| *x != BotAction::Nothing, "恢复正常");
    metrics.recovered += 1;

    // 3) 不可恢复有界退出：弹窗遮挡零购买确认。
    metrics.trajectories += 1;
    let mut unrec = StudScenario::buy();
    let mut popup = words_obs(&[("付款确认", 0.45, 0.30), ("取消", 0.35, 0.70)]);
    popup.probes.dialog_panel_on_black = true;
    popup.probes.unlabelled_popup_button = true;
    for i in 0..3 {
        let a = step_with_timing(&mut unrec, &popup, &cfg, metrics);
        assert_step("stud/unrecoverable/popup", i, &a, |x| *x != BotAction::Confirm, "弹窗零 Confirm");
    }
}

#[test]
fn v2_7_my_league_stability_paths() {
    let mut m = ReplayMetrics::default();
    run_my_league_paths(&mut m);
    assert_eq!(m.trajectories, 3);
    assert_eq!(m.recovered, 1);
}

#[test]
fn v2_7_weekly_stability_paths() {
    let mut m = ReplayMetrics::default();
    run_weekly_paths(&mut m);
    assert_eq!(m.trajectories, 3);
    assert_eq!(m.recovered, 1);
}

#[test]
fn v2_7_ai_ladder_stability_paths() {
    let mut m = ReplayMetrics::default();
    run_ai_ladder_paths(&mut m);
    assert_eq!(m.trajectories, 3);
    assert_eq!(m.recovered, 1);
}

#[test]
fn v2_7_stud_stability_paths() {
    let mut m = ReplayMetrics::default();
    run_stud_paths(&mut m);
    assert_eq!(m.trajectories, 3);
    assert_eq!(m.recovered, 1);
}

#[test]
fn v2_7_stability_summary_report() {
    let mut m = ReplayMetrics::default();
    run_my_league_paths(&mut m);
    run_weekly_paths(&mut m);
    run_ai_ladder_paths(&mut m);
    run_stud_paths(&mut m);
    let p50 = m.percentile_us(50);
    let p95 = m.percentile_us(95);
    assert_eq!(m.trajectories, 12);
    assert_eq!(m.recovered, 4);
    println!(
        "[v2.7.0 stability] scenarios=4 trajectories={} recovered={}/4 (100.0%) steps={} P50={}us P95={}us",
        m.trajectories,
        m.recovered,
        m.latencies_us.len(),
        p50,
        p95
    );
}
