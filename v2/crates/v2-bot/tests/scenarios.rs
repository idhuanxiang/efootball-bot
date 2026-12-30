//! M2 五个场景的对照测试：合成 Observation 夹具 + TestData 实机帧离线对照。
//!
//! 对照基准：C# 单测（`tests/EfootballBot.Tests/` 的 `MyLeagueBrainTests`、
//! `MyLeagueRealFrameTests`、`WeeklyBrainTests`、`WeeklyRealFrameTests`、
//! `WeeklyIntroFocusTests`、`MyLeagueItemsAnalysisTests`、`StudTrainingTests`、
//! `AiLadderBrainTests`）与导出在 `/tmp/m2_ref*` 的 C# 原文。
//!
//! 运行：`cargo test --release -p v2-bot --test scenarios`（本 crate 内）。
//! 优先使用 ORT_DYLIB_PATH，Windows 默认加载仓库 v2/vendor/onnxruntime.dll。

mod common;
use common::ensure_ort_dylib;
use std::path::{Path, PathBuf};
use std::time::Duration;

use v2_bot::scenarios::ai_ladder::{classify_ai_ladder, parse_division, parse_home_rating};
use v2_bot::scenarios::stud::{
    classify_stud, is_rating_filter, is_skill_result, is_training_filter, read_skill_result_name,
    read_visible_player_count, sort_arrow_up,
};
use v2_bot::scenarios::weekly::{
    classify_weekly, has_challenge_list_card_numbers, is_activity_completed, is_weekly_only,
    parse_activity_settings, scan_challenge_cards, WkScreen,
};
use v2_bot::scenarios::my_league::is_weekly_residual;
use v2_bot::scenarios::MenuScreen;
use v2_bot::scenarios::{
    all_scenarios, classify_menu, find_module, is_scenario_mode, AiLadderScenario,
    MyLeagueScenario, StudScenario, WeeklyScenario,
};
use v2_bot::{BotAction, Detect, Observation, Scenario, Word};
use v2_core::AppConfig;

// ---------- 夹具 ----------

fn w(text: &str, x: f32, y: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w: 0.10,
        h: 0.04,
        score: 0.9,
    }
}

fn w2(text: &str, x: f32, y: f32, ww: f32, hh: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w: ww,
        h: hh,
        score: 0.9,
    }
}

fn obs(words: Vec<Word>) -> Observation {
    Observation {
        words,
        detects: vec![],
        mostly_black: false,
        width: 1280,
        height: 720,
        ..Default::default()
    }
}

fn obs_d(words: Vec<Word>, detects: Vec<Detect>) -> Observation {
    Observation {
        words,
        detects,
        mostly_black: false,
        width: 1280,
        height: 720,
        ..Default::default()
    }
}

fn det(c: i32, s: f32, x: f32, y: f32) -> Detect {
    Detect {
        c,
        s,
        x,
        y,
        w: 0.08,
        h: 0.05,
    }
}

fn cfg() -> AppConfig {
    AppConfig::default()
}

/// 用同一帧连续调 `n` 次 step，返回最后一次动作。
fn pump<S: Scenario>(s: &mut S, o: &Observation, c: &AppConfig, n: usize) -> BotAction {
    let mut a = BotAction::Nothing;
    for _ in 0..n {
        a = s.step(o, c);
    }
    a
}

// ---------- 注册表 ----------

#[test]
fn registry_lists_five_scenarios_in_catalog_order() {
    // G36：`intlswaptest`（`MyLeagueScenario::swap_test()`）已注册进
    // `all_scenarios()`；`intlmanualsample` 是工具页，无 Scenario 实现，
    // 仅在 MODULES 元数据里。
    let ids: Vec<&str> = all_scenarios().iter().map(|s| s.id()).collect();
    assert_eq!(
        ids,
        [
            "intl",
            "intlweekly",
            "intlladder",
            "intlstudbuy",
            "intlstudtrain",
            "intlstud",
            "intlswaptest"
        ]
    );
    assert!(is_scenario_mode("intl"));
    assert!(is_scenario_mode("intlstudbuy"));
    assert!(is_scenario_mode("intlstud"));
    assert!(is_scenario_mode("intlswaptest"));
    assert!(find_module("intlmanualsample").is_some());
    assert!(find_module("intlswaptest").is_some());
    let intl = find_module("intl").expect("intl 应在注册表");
    assert!(intl.handoff_eligible);
    let ladder = find_module("intlladder").expect("intlladder 应在注册表");
    assert!(ladder.handoff_eligible);
    let weekly = find_module("intlweekly").expect("intlweekly 应在注册表");
    assert!(!weekly.handoff_eligible);
    assert!(find_module("不存在").is_none());
}

// ---------- MyLeague：夹具 ----------

fn ml_main_menu() -> Observation {
    // 主菜单分类要 YOLO main_menu 框（类别 4），见 classify_menu。
    obs_d(
        vec![
            w("游戏主菜单", 0.50, 0.05),
            w("比赛", 0.20, 0.50),
            w("锦标赛", 0.40, 0.50),
            w("我的联赛", 0.60, 0.50),
            w("我的球队", 0.80, 0.50),
        ],
        vec![det(3, 0.90, 0.50, 0.50)],
    )
}

fn ml_league_home() -> Observation {
    obs(vec![
        w("我的联赛", 0.50, 0.10),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
        w("使用的物品", 0.50, 0.80),
        w("经验值加成", 0.50, 0.85),
        w("4x", 0.70, 0.85),
    ])
}

fn ml_league_home_missing_boost() -> Observation {
    obs(vec![
        w("我的联赛", 0.50, 0.10),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
        w("使用的物品", 0.50, 0.80),
        w("经验值加成", 0.50, 0.85),
        w("2x", 0.70, 0.85),
    ])
}

fn ml_keymatch_dialog() -> Observation {
    // 关键比赛弹窗分类要「关键比赛」+ OK 按钮（OCR OK 或 YOLO btn_confirm）。
    obs(vec![
        w("关键比赛", 0.50, 0.40),
        w("OK", 0.50, 0.75),
        w("确认", 0.50, 0.70),
        w("取消", 0.30, 0.70),
    ])
}

fn ml_match_start() -> Observation {
    obs(vec![w("球场", 0.50, 0.30), w("下一步", 0.50, 0.90)])
}

fn ml_inmatch() -> Observation {
    obs(vec![w("上半场", 0.10, 0.10), w("00:12", 0.20, 0.10)])
}

fn ml_inmatch_key_evidence() -> Observation {
    obs(vec![
        w("上半场", 0.10, 0.10),
        w("00:12", 0.20, 0.10),
        w("关键比赛", 0.50, 0.50),
    ])
}

fn ml_difficulty() -> Observation {
    obs(vec![
        // 难度页分类要顶部（cy<0.15）含「选择赛事等级」的词。
        w("选择赛事等级", 0.50, 0.10),
        w("新手", 0.30, 0.30),
        w("业余", 0.30, 0.40),
        w("标准", 0.30, 0.50),
        w("职业", 0.30, 0.60),
        w("顶尖球员", 0.30, 0.70),
        w("超级球星", 0.30, 0.80),
        w("传奇", 0.30, 0.90),
    ])
}

#[test]
fn my_league_main_menu_starts_navigation_down() {
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&ml_main_menu(), &c), BotAction::DpadDown);
}

#[test]
fn my_league_league_home_goes_to_match_after_item_check() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.buy_exp_boost = true;
    c.my_league.exp_boost_level = "4x".to_string();
    // G17：面板显示 4x 已满足——先核验满足后 `RsFlick(Left)` 收回面板，
    // 下一拍直接进前往比赛盲归位（左×4 首键）。
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::RsFlickLeft);
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::DpadLeft);
}

#[test]
fn my_league_match_pause_defers_to_match_brain() {
    // B4：暂停菜单不无条件按 B——回 Nothing 交 MatchBrain；
    // 只有 MatchBrain 本身回 Back 的那一拍，引擎才置位 `skip_blocked_this_match`。
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    let pause = obs(vec![w("跳过比赛", 0.50, 0.30), w("比赛回放", 0.50, 0.50)]);
    assert_eq!(s.step(&pause, &c), BotAction::Nothing);
    assert!(!s.skip_blocked_this_match());
}

// ---------- G04/G06/G07/G15②/G16（W3-A） ----------

/// 暂停菜单三种子态的词夹具（分类层都判 MatchPause；子态拆分在 MatchBrain）：
/// 跳过（跳过比赛+比赛回放）、重开（跳过比赛+重新开始）、放弃（跳过比赛+放弃）。
fn pause_obs(second: &str) -> Observation {
    obs(vec![w("跳过比赛", 0.50, 0.30), w(second, 0.50, 0.50)])
}

#[test]
fn weekly_match_pause_defers_to_match_brain() {
    // G04：Weekly 的 MatchPause 改回 Nothing（与 MyLeague B4 同款），
    // 跳过/重开/放弃三子态均走到 MatchBrain 分支。
    for second in ["比赛回放", "重新开始", "放弃"] {
        let mut s = WeeklyScenario::new();
        let c = cfg();
        let o = pause_obs(second);
        assert_eq!(classify_menu(&o), MenuScreen::MatchPause);
        assert_eq!(s.step(&o, &c), BotAction::Nothing, "子态 {second}");
    }
}

#[test]
fn ai_ladder_match_pause_defers_to_match_brain() {
    // G04：AiLadder 同款。
    for second in ["比赛回放", "重新开始", "放弃"] {
        let mut s = AiLadderScenario::new();
        let c = cfg();
        let o = pause_obs(second);
        assert_eq!(classify_menu(&o), MenuScreen::MatchPause);
        assert_eq!(s.step(&o, &c), BotAction::Nothing, "子态 {second}");
    }
}

/// 赛后活动任务页地图夹具：「当前位置」+「下一步」+「总积分」行，
/// 其上方 0.10 行有一枚纯数字词「3」（剩余可前进 3 步）。
fn post_match_map_obs() -> Observation {
    obs(vec![
        w("当前位置", 0.50, 0.50),
        w("下一步", 0.50, 0.80),
        w("总积分", 0.50, 0.40),
        w("3", 0.20, 0.30),
    ])
}

#[test]
fn weekly_post_match_map_intercepts_before_flow() {
    // G06：step 开头优先拦截赛后活动任务页——首拍按 Y 回当前位置（1500ms），
    // 而不是走周活动正常流程。
    let mut s = WeeklyScenario::new();
    let mut c = cfg();
    c.post_match_activity.auto_advance_weekly_tasks = true;
    assert_eq!(
        s.step(&post_match_map_obs(), &c),
        BotAction::WaitAfter(Box::new(BotAction::PressY), 1500)
    );
}

#[test]
fn my_league_post_match_map_intercepts_before_flow() {
    // G06：MyLeague 同款拦截。
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.post_match_activity.auto_advance_weekly_tasks = true;
    assert_eq!(
        s.step(&post_match_map_obs(), &c),
        BotAction::WaitAfter(Box::new(BotAction::PressY), 1500)
    );
}

#[test]
fn my_league_home_guide_backs_out_of_other_module_page() {
    // G07：启动时停在别的模块页（活动列表/挑战清单）→ B 收敛（2400ms），
    // 不把该页当成「前往比赛」直接开赛。
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    let o = obs(vec![w("活动列表", 0.50, 0.30), w("挑战清单", 0.50, 0.50)]);
    assert_eq!(
        s.step(&o, &c),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400)
    );
    // 共用比赛流程界面（比赛中）立即放行，不 B 踢回主页。
    let m = obs(vec![w("上半场", 0.20, 0.10), w("进球", 0.50, 0.50)]);
    assert_eq!(s.step(&m, &c), BotAction::Nothing);
}

#[test]
fn weekly_home_guide_backs_out_of_league_page() {
    // G07：Weekly 启动时停在联赛站位页 → B 收敛。
    let mut s = WeeklyScenario::new();
    let c = cfg();
    let o = obs(vec![w("替补球员", 0.10, 0.50), w("整体实力", 0.85, 0.20)]);
    assert_eq!(classify_menu(&o), MenuScreen::LeagueSquadPage);
    assert_eq!(
        s.step(&o, &c),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400)
    );
}

#[test]
fn title_screen_defers_to_engine_grace() {
    // G16：三场景的 TitleScreen 臂都改回 Nothing，宽限走引擎/共享层
    // 统一逻辑（`TitleGrace`：3 分钟流程记忆 + 30s/90s 两档）。
    let title = obs(vec![w("eFootball", 0.50, 0.50), w("PRESS", 0.50, 0.60)]);
    assert_eq!(classify_menu(&title), MenuScreen::TitleScreen);
    let c = cfg();
    assert_eq!(MyLeagueScenario::new().step(&title, &c), BotAction::Nothing);
    assert_eq!(WeeklyScenario::new().step(&title, &c), BotAction::Nothing);
    assert_eq!(AiLadderScenario::new().step(&title, &c), BotAction::Nothing);
}

/// 站位页夹具：满级证据（等级 26/26、能力点 5 未用完）。
fn squad_maxed_obs() -> Observation {
    obs(vec![
        w("替补球员", 0.10, 0.50),
        w("整体实力", 0.85, 0.20),
        w("等级", 0.30, 0.35),
        w("26/26", 0.30, 0.42),
        w("能力点", 0.70, 0.35),
        w("5", 0.70, 0.42),
    ])
}

#[test]
fn my_league_swap_test_patrol_starts_and_detects_maxed() {
    // G15②：11 人巡逻控制器已落地，站位页不再安全退出——门将位进详情、
    // X 开球员动作、弹窗「等级训练完成」判满级（能力点 0 直接换人），
    // 满级计数经 `take_maxed_delta` 交给引擎。
    let mut s = MyLeagueScenario::swap_test();
    let c = cfg();
    let o = squad_maxed_obs();
    assert_eq!(classify_menu(&o), MenuScreen::LeagueSquadPage);
    assert_eq!(s.step(&o, &c), BotAction::Wait(900));
    // Inspect：站位页 Y 进详情（门将位）。
    assert_eq!(s.step(&o, &c), BotAction::PressY.with_wait(1300));
    // DetailRead：详情页 X 开球员动作（「整体实力」是详情页右侧实有词，
    // 保证 classify_menu 仍认站位页、启动引导不抢 B）。
    let detail = obs(vec![
        w("球员动作", 0.50, 0.90),
        w("整体实力", 0.85, 0.20),
        w("等级", 0.30, 0.35),
        w("26/26", 0.30, 0.42),
        w("能力点", 0.70, 0.35),
        w("12", 0.70, 0.42),
    ]);
    assert_eq!(s.step(&detail, &c), BotAction::PressX.with_wait(1100));
    // ActionPopup：满级 + 无橙圈徽标 → B 关弹窗直接换人。
    let popup = obs(vec![
        w("球员动作", 0.50, 0.30),
        w("等级训练完成", 0.50, 0.40),
        w("整体实力", 0.85, 0.20),
        w("取消", 0.50, 0.80),
    ]);
    assert_eq!(s.step(&popup, &c), BotAction::Back.with_wait(1100));
    assert!(s.swap_maxed_seen());
    assert_eq!(s.take_maxed_delta(), 1);
    assert_eq!(s.take_maxed_delta(), 0);
    // LineupSelect：回站位页 A 选中该球员。
    assert_eq!(s.step(&o, &c), BotAction::Confirm.with_wait(1300));
}

#[test]
fn my_league_seq_guard_clears_queue_when_screen_changes() {
    // B8：主菜单导航序列（下×2 左×6 A）只发了首键就切到联赛主页：
    // 队列清空交回决策，下一拍是前往比赛的左×4 首键，不是残留的下键。
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&ml_main_menu(), &c), BotAction::DpadDown);
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::DpadLeft);
}

#[test]
fn my_league_missing_boost_goes_to_points_shop() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.buy_exp_boost = true;
    c.my_league.exp_boost_level = "4x".to_string();
    // G17：面板只有 2x：先核验不通过直接进 `GoingPoints`（Wait(1200)），
    // 下一拍先归位左上前往比赛（首键 DpadLeft）。
    assert_eq!(
        s.step(&ml_league_home_missing_boost(), &c),
        BotAction::Wait(1200)
    );
    assert_eq!(
        s.step(&ml_league_home_missing_boost(), &c),
        BotAction::DpadLeft
    );
}

#[test]
fn my_league_points_fallback_does_not_restart_after_pressing_a() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.buy_exp_boost = true;
    c.my_league.exp_boost_level = "4x".into();
    let home = ml_league_home_missing_boost();
    assert_eq!(s.step(&home, &c), BotAction::Wait(1200));
    let mut confirmed = false;
    for _ in 0..16 {
        if s.step(&home, &c) == BotAction::Confirm {
            confirmed = true;
            break;
        }
    }
    assert!(confirmed);
    assert_eq!(s.step(&home, &c), BotAction::Wait(250));
}

#[test]
fn my_league_key_match_dialog_marks_key_and_defers_to_match_brain() {
    // B6：关键比赛弹窗回 Nothing 交 MatchBrain（Up+A 是唯一关法），
    // 本场景只置位 `next_match_is_key`，不盲按 A。
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&ml_keymatch_dialog(), &c), BotAction::Nothing);
    assert!(s.next_match_is_key());
}

#[test]
fn my_league_difficulty_first_visit_without_focus_waits() {
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::Wait(500));
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::Wait(500));
}

#[test]
fn my_league_difficulty_key_match_respects_game_difficulty() {
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&ml_keymatch_dialog(), &c), BotAction::Nothing);
    assert!(s.next_match_is_key());
    // 关键比赛：尊重游戏内难度，首访不盲改选，直接确认腿第 1 轮纯 A；
    // 第 2 轮仍走改选腿（上×9 首键）。
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::DpadUp);
}

#[test]
fn my_league_check_match_stop_thresholds() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.stop_after_matches = 2;
    c.my_league.stop_after_key_matches = 1;
    assert!(!s.check_match_stop(1, 0, &c));
    assert!(s.check_match_stop(2, 0, &c));
    let mut s2 = MyLeagueScenario::new();
    assert!(s2.check_match_stop(0, 1, &c));
}

#[test]
fn my_league_stop_reason_is_human_readable() {
    // 2026-12-05：按设定场次停机时界面只显示「已停止」，与崩溃无法区分。
    // 现在场景要给出原因，引擎原样带到日志与「停止原因」。
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.stop_after_matches = 2;
    assert!(s.stop_reason().is_none());
    assert!(s.check_match_stop(2, 0, &c));
    let reason = s.stop_reason().expect("达标必须有原因");
    assert!(reason.contains('2'), "原因里要有场次数：{reason}");
    assert!(reason.contains("停止"), "原因要说清是自动停止：{reason}");

    // 关键场次优先覆盖总场次那一条（更贴近用户设定）。
    let mut s2 = MyLeagueScenario::new();
    c.my_league.stop_after_key_matches = 1;
    assert!(s2.check_match_stop(0, 1, &c));
    assert!(s2.stop_reason().expect("原因").contains("关键比赛"));
}

// ---------- MyLeague：OnlyKeyMatches 重启保护 ----------

fn skip_cfg() -> AppConfig {
    let mut c = cfg();
    c.my_league.only_key_matches = true;
    c.my_league.skip_normal_match_delay_seconds = 60;
    c
}

/// 普通比赛 + 倒计时满 → 请求重启；再喂同场不重复请求。
#[test]
fn only_key_matches_normal_match_requests_restart_once() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    s.set_skip_delay_override_secs(Some(0));
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Wait(1500));
    assert!(s.restart_requested());
    assert!(s.take_restart_request());
    assert!(!s.take_restart_request());
    // 同场再调：已请求，不再重复；比赛中回 Nothing 交 MatchBrain（B1）。
    assert!(!s.restart_requested());
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
}

/// 关键比赛证据（画面含「关键比赛」）否决跳过；比赛中回 Nothing 交 MatchBrain。
#[test]
fn only_key_matches_key_evidence_vetoes_skip() {
    let mut s = MyLeagueScenario::new();
    s.set_skip_delay_override_secs(Some(0));
    s.force_in_match_since_secs_ago(70);
    let c = skip_cfg();
    assert_eq!(s.step(&ml_inmatch_key_evidence(), &c), BotAction::Nothing);
    assert!(!s.restart_requested());
}

/// 上一场已在关键比赛弹窗确认过：本场不跳过；弹窗只置位，不盲按 A。
#[test]
fn only_key_matches_known_key_match_never_skips() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    assert_eq!(s.step(&ml_keymatch_dialog(), &c), BotAction::Nothing);
    s.set_skip_delay_override_secs(Some(0));
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert!(!s.restart_requested());
}

/// 倒计时未满：不请求。
#[test]
fn only_key_matches_countdown_not_elapsed_no_restart() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    // 倒计时 60s、只走了 10s：不请求，比赛中回 Nothing 交 MatchBrain。
    s.set_skip_delay_override_secs(Some(60));
    s.force_in_match_since_secs_ago(10);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert!(!s.restart_requested());
}

/// 重启成功：计数 +1、清会话；新一场普通比赛可再次请求。
#[test]
fn only_key_matches_restart_success_clears_session() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    s.set_skip_delay_override_secs(Some(0));
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Wait(1500));
    assert!(s.take_restart_request());
    s.on_restarted(true);
    assert_eq!(s.skip_count(), 1);
    assert!(!s.next_match_is_key());
    // 新一场：重设进场时间后可再次请求。
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Wait(1500));
    assert!(s.take_restart_request());
}

/// 连续重启失败 ≥3 次：停用跳过。
#[test]
fn only_key_matches_three_failed_restarts_disable_skip() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    s.set_skip_delay_override_secs(Some(0));
    for _ in 0..3 {
        s.force_in_match_since_secs_ago(70);
        assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Wait(1500));
        assert!(s.take_restart_request());
        s.on_restarted(false);
        // 离开比赛页（进比赛起始页）清「本场已请求」标记，模拟下一场；
        // 起始页只回 Confirm，不排导航键，不污染下一轮。
        assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    }
    // 第 4 场：即使倒计时满也不再请求，比赛中回 Nothing 交 MatchBrain。
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert!(!s.restart_requested());
}

/// 每运行最多跳过 30 场（第 31 次不再请求）。
#[test]
fn only_key_matches_skip_cap_thirty() {
    let mut s = MyLeagueScenario::new();
    let c = skip_cfg();
    s.set_skip_delay_override_secs(Some(0));
    for _ in 0..30 {
        s.force_in_match_since_secs_ago(70);
        assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Wait(1500));
        assert!(s.take_restart_request());
        s.on_restarted(true);
    }
    assert_eq!(s.skip_count(), 30);
    s.force_in_match_since_secs_ago(70);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert!(!s.restart_requested());
}

// ---------- WeeklyEvent：夹具 ----------

fn wk_events_list() -> Observation {
    obs(vec![
        w("活动", 0.50, 0.03),
        w("对阵AI", 0.25, 0.08),
        w("对阵玩家", 0.75, 0.08),
        w("奖励", 0.50, 0.60),
    ])
}

fn wk_intro() -> Observation {
    obs(vec![
        w("活动介绍", 0.50, 0.10),
        w("进入", 0.25, 0.74),
        w("详情", 0.25, 0.84),
    ])
}

fn wk_event_home() -> Observation {
    // EventHome 分类要「前往比赛」+ 积分/奖励栏词（总活动积分等）。
    obs(vec![
        w("活动主页", 0.50, 0.05),
        w("总活动积分", 0.50, 0.20),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
    ])
}

fn wk_team_effort_home(completed: bool) -> Observation {
    let mut words = vec![
        w("团队努力", 0.50, 0.05),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
        w("下一场比赛", 0.50, 0.70),
    ];
    if completed {
        words.push(w("活动已完成", 0.50, 0.30));
    }
    obs(words)
}

fn wk_settings(level: &str, auto: &str, flex: &str) -> Observation {
    obs(vec![
        w("活动设置", 0.50, 0.10),
        w("赛事等级", 0.50, 0.30),
        w(level, 0.60, 0.36),
        w("自动控制", 0.50, 0.50),
        w(auto, 0.60, 0.56),
        w("弹性自动控制", 0.50, 0.70),
        w(flex, 0.60, 0.76),
    ])
}

fn wk_challenge_list() -> Observation {
    // 卡号判定要左右两张卡号 + 含「返回」。
    obs(vec![
        w("挑战清单", 0.50, 0.05),
        w2("01", 0.11, 0.20, 0.08, 0.12),
        w2("02", 0.42, 0.20, 0.08, 0.12),
        w("返回", 0.10, 0.90),
    ])
}

fn wk_main_menu() -> Observation {
    obs_d(
        vec![
            w("游戏主菜单", 0.50, 0.05),
            w("比赛", 0.50, 0.50),
            w("我的联赛", 0.30, 0.50),
        ],
        vec![det(3, 0.90, 0.50, 0.50)],
    )
}

#[test]
fn weekly_events_list_enters_first_slot() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(
        classify_weekly(&wk_events_list()),
        v2_bot::scenarios::weekly::WkScreen::EventsList
    );
    // 进卡：下×1 首键（槽位 0 不右移）。
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::DpadDown);
}

#[test]
fn weekly_intro_presses_enter() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    // 列表进卡后到介绍页：介绍页首轮按 A 进入。
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::DpadDown);
    let _ = pump(&mut s, &wk_events_list(), &c, 7);
    assert_eq!(s.step(&wk_intro(), &c), BotAction::Confirm.with_wait(180));
}

#[test]
fn weekly_settings_all_correct_goes_back_to_launch() {
    let mut s = WeeklyScenario::new();
    let c = cfg(); // 默认 赛事等级=传奇，自动控制开，弹性关
    let st = parse_activity_settings(&wk_settings("传奇", "开", "关"));
    assert_eq!(st.level.as_deref(), Some("传奇"));
    assert_eq!(st.auto_control, Some(true));
    assert_eq!(st.flexible_auto_control, Some(false));
    // 活动主页：首拍等 800ms、次拍进 AtHome（等 600ms）、第三拍按 X 打开设置；
    // 再喂设置页：三项全对 → B 回主页待开赛。
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(600));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::PressX);
    assert_eq!(
        s.step(&wk_settings("传奇", "开", "关"), &c),
        BotAction::Back
    );
}

#[test]
fn weekly_settings_level_mismatch_opens_dropdown() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    let st = parse_activity_settings(&wk_settings("标准", "开", "关"));
    assert_eq!(st.level.as_deref(), Some("标准"));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(600));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::PressX);
    use v2_bot::probes::WeeklySettingsRow;

    let mut frame = wk_settings("标准", "开", "关");
    frame.probes.has_pixels = true;
    // Without a verified highlight, do not move or confirm.
    assert_eq!(s.step(&frame, &c), BotAction::Wait(600));

    frame.probes.weekly_settings_focus = Some(WeeklySettingsRow::Team);
    assert_eq!(s.step(&frame, &c), BotAction::DpadUp.with_wait(400));

    frame.probes.weekly_settings_focus = Some(WeeklySettingsRow::Difficulty);
    assert_eq!(s.step(&frame, &c), BotAction::Confirm.with_wait(450));
}

#[test]
fn weekly_completed_team_effort_retires_slot() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert!(is_activity_completed(&wk_team_effort_home(true)));
    assert!(!is_activity_completed(&wk_team_effort_home(false)));
    assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Wait(600));
    // 第三拍：已完成 → 拉黑槽位 0、B 退列表。
    assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Back);
    assert!(s.done_slots().contains(&0));
}

#[test]
fn weekly_challenge_list_scans_cards_and_enters_first() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    let cards = scan_challenge_cards(&wk_challenge_list());
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].index, 1);
    assert_eq!(cards[1].index, 2);
    assert!(has_challenge_list_card_numbers(&wk_challenge_list()));
    // 列表页首拍等 800ms（进 ChallengeList 阶段），第二拍进卡 1（左×6 首键）。
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::DpadLeft);
}

#[test]
fn weekly_handoff_after_all_four_slots_done() {
    let mut s = WeeklyScenario::new();
    let mut c = cfg();
    c.weekly.after_complete_module = "intl".to_string();
    for slot in 0..4 {
        // 列表进卡：下×1 + 左×6 + 右×slot + A。
        let n = 8 + slot as usize;
        assert_eq!(pump(&mut s, &wk_events_list(), &c, n), BotAction::Confirm);
        // 介绍页按 A。
        assert_eq!(s.step(&wk_intro(), &c), BotAction::Confirm.with_wait(180));
        // 团队努力主页（已完成）：IntroPopups 阶段直接进 AtHome（等 600ms），
        // 再一拍拉黑退列表。
        assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Wait(600));
        assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Back);
        assert!(s.done_slots().contains(&slot));
        // 回列表：槽位 +1。
        assert_eq!(s.step(&wk_events_list(), &c), BotAction::Wait(800));
        assert_eq!(s.slot_index(), slot + 1);
    }
    // 4 槽全刷完：再进列表触发完成 → Handoff（先 B）。
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::Back);
    // 到主菜单后交出接力目标 intl；B2：交接力时不置停机（停机信号会盖掉接力）。
    assert_eq!(s.step(&wk_main_menu(), &c), BotAction::Nothing);
    assert_eq!(s.take_handoff().as_deref(), Some("intl"));
    assert!(!s.should_stop());
}

#[test]
fn weekly_handoff_blocked_exits_anyway_after_eight_backs() {
    // 退出受阻也照样交班（C# `HandleHandoffAsync` 同款）：Handoff 阶段
    // 在非中性页连 Back 8 次仍回不去，第 9 拍置强制交班，下一拍交出目标；
    // 全程不在未知落点盲按 A。
    let mut s = WeeklyScenario::new();
    let mut c = cfg();
    c.weekly.after_complete_module = "intl".to_string();
    for slot in 0..4 {
        let n = 8 + slot as usize;
        assert_eq!(pump(&mut s, &wk_events_list(), &c, n), BotAction::Confirm);
        assert_eq!(s.step(&wk_intro(), &c), BotAction::Confirm.with_wait(180));
        assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Wait(600));
        assert_eq!(s.step(&wk_team_effort_home(true), &c), BotAction::Back);
        assert_eq!(s.step(&wk_events_list(), &c), BotAction::Wait(800));
    }
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::Back);
    let unknown = obs(vec![w("加载中", 0.50, 0.50), w("请稍候", 0.50, 0.60)]);
    for _ in 0..8 {
        assert_eq!(s.step(&unknown, &c), BotAction::Back);
    }
    assert_eq!(s.step(&unknown, &c), BotAction::Nothing);
    assert_eq!(s.step(&unknown, &c), BotAction::Nothing);
    assert_eq!(s.take_handoff().as_deref(), Some("intl"));
    assert!(!s.should_stop());
}

#[test]
fn weekly_check_match_stop_threshold() {
    let mut s = WeeklyScenario::new();
    let mut c = cfg();
    c.weekly.stop_after_matches = 2;
    assert!(!s.check_match_stop(1, &c));
    assert!(s.check_match_stop(2, &c));
    assert!(s.should_stop());
}

// ---------- AiLadder：夹具 ----------

fn al_category() -> Observation {
    obs(vec![
        w("对阵AI类别", 0.50, 0.10),
        w("联赛", 0.30, 0.50),
        w("杯赛", 0.60, 0.50),
    ])
}

fn al_division_home(division: &str, rating: Option<&str>) -> Observation {
    let mut words = vec![
        w("组别分布", 0.50, 0.10),
        w(division, 0.10, 0.10),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
    ];
    if let Some(r) = rating {
        words.push(w("当前实力评分", 0.525, 0.240));
        words.push(w(r, 0.538, 0.284));
    }
    obs(words)
}

fn al_hub() -> Observation {
    // 词数须 >8，否则含 eFootball 的词会把分类抢成 TitleScreen。
    obs(vec![
        w("比赛", 0.50, 0.10),
        w("锦标赛", 0.20, 0.50),
        w("我的联赛", 0.40, 0.50),
        w("eFootball联赛", 0.60, 0.50),
        w("赛季", 0.20, 0.70),
        w("排名", 0.40, 0.70),
        w("奖励", 0.60, 0.70),
        w("设置", 0.80, 0.70),
        w("梦幻球队", 0.80, 0.30),
    ])
}

#[test]
fn ai_ladder_parse_division_and_rating() {
    assert_eq!(parse_division(&al_division_home("组别3", None)), Some(3));
    assert_eq!(parse_division(&al_division_home("组别8", None)), Some(8));
    assert_eq!(parse_division(&al_division_home("组别分布", None)), None);
    assert_eq!(
        parse_home_rating(&al_division_home("组别3", Some("1869"))),
        Some(1869)
    );
    assert_eq!(parse_home_rating(&al_division_home("组别3", None)), None);
}

#[test]
fn ai_ladder_category_select_goes_left_twice_then_confirm() {
    let mut s = AiLadderScenario::new();
    let c = cfg();
    assert_eq!(
        classify_ai_ladder(&al_category()),
        v2_bot::scenarios::ai_ladder::AlScreen::CategorySelect
    );
    assert_eq!(s.step(&al_category(), &c), BotAction::Wait(800));
    // 类别页：左×2 首键。
    assert_eq!(s.step(&al_category(), &c), BotAction::DpadLeft);
    assert_eq!(s.step(&al_category(), &c), BotAction::DpadLeft);
    assert_eq!(s.step(&al_category(), &c), BotAction::Confirm);
}

#[test]
fn ai_ladder_home_first_round_confirms_match() {
    let mut s = AiLadderScenario::new();
    let c = cfg();
    // Flow 阶段首拍进 Home（等 700ms），次拍首轮直接 A。
    assert_eq!(
        s.step(&al_division_home("组别8", None), &c),
        BotAction::Wait(700)
    );
    assert_eq!(
        s.step(&al_division_home("组别8", None), &c),
        BotAction::Confirm
    );
}

#[test]
fn ai_ladder_division_target_stops() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_at_division = 3;
    assert_eq!(
        s.step(&al_division_home("组别3", None), &c),
        BotAction::Wait(700)
    );
    // 组别 3 ≤ 目标 3（数字越小越高）：停机。
    assert_eq!(
        s.step(&al_division_home("组别3", None), &c),
        BotAction::Nothing
    );
    assert!(s.should_stop());
    assert_eq!(s.last_division(), Some(3));
}

#[test]
fn ai_ladder_division_below_target_keeps_playing() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_at_division = 3;
    assert_eq!(
        s.step(&al_division_home("组别8", None), &c),
        BotAction::Wait(700)
    );
    assert_eq!(
        s.step(&al_division_home("组别8", None), &c),
        BotAction::Confirm
    );
    assert!(!s.should_stop());
}

#[test]
fn ai_ladder_rating_target_stops() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_at_rating = 1500;
    assert_eq!(
        s.step(&al_division_home("组别3", Some("1869")), &c),
        BotAction::Wait(700)
    );
    // 实测评分 1869 ≥ 目标 1500：停机。
    assert_eq!(
        s.step(&al_division_home("组别3", Some("1869")), &c),
        BotAction::Nothing
    );
    assert!(s.should_stop());
    assert_eq!(s.last_rating(), Some(1869));
}

#[test]
fn ai_ladder_hub_locates_league_tile_once() {
    let mut s = AiLadderScenario::new();
    let c = cfg();
    assert_eq!(s.step(&al_hub(), &c), BotAction::Wait(500));
    // eFootball联赛 在第 3 格（锦标赛 0、我的联赛 1、eFootball联赛 2）：
    // 左×6 + 右×2 + A（共 9 键）。
    assert_eq!(pump(&mut s, &al_hub(), &c, 6), BotAction::DpadLeft);
    assert_eq!(pump(&mut s, &al_hub(), &c, 2), BotAction::DpadRight);
    assert_eq!(s.step(&al_hub(), &c), BotAction::Confirm.with_wait(1500));
}

#[test]
fn ai_ladder_check_match_stop_threshold() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_after_matches = 3;
    assert!(!s.check_match_stop(2, &c));
    assert!(s.check_match_stop(3, &c));
    assert!(s.should_stop());
}

// ---------- Stud：夹具 ----------

fn st_main_menu() -> Observation {
    let mut o = obs(vec![
        w("游戏主菜单", 0.24, 0.06),
        w2("比赛", 0.13, 0.80, 0.034, 0.04),
        w2("我的球队", 0.29, 0.80, 0.066, 0.04),
        w2("合约", 0.48, 0.80, 0.04, 0.04),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_top_focus_verified = true;
    o
}

fn st_main_focus(x: f32) -> Observation {
    let mut o = st_main_menu();
    o.probes.stud_top_focus_verified = false;
    o.probes.stud_main_focus_x = Some(x);
    o
}

fn assert_stud_main_entry(s: &mut StudScenario, c: &AppConfig, train: bool) {
    assert_eq!(s.step(&st_main_menu(), c), BotAction::DpadDown.with_wait(350));
    assert!(s.wants_fresh_ocr());
    let mut unknown = st_main_focus(0.147);
    unknown.probes.stud_main_focus_x = None;
    assert_eq!(s.step(&unknown, c), BotAction::Wait(350));
    assert_eq!(s.step(&st_main_focus(0.147), c), BotAction::DpadRight.with_wait(350));
    assert!(s.wants_fresh_ocr());
    if !train {
        assert_eq!(s.step(&st_main_focus(0.323), c), BotAction::DpadRight.with_wait(350));
        assert!(s.wants_fresh_ocr());
    }
    let mut stale = st_main_focus(if train { 0.323 } else { 0.5 });
    stale.evidence_stale = true;
    assert_eq!(s.step(&stale, c), BotAction::Wait(350));
    stale.evidence_stale = false;
    assert_eq!(s.step(&stale, c), BotAction::Confirm.with_wait(1800));
}

fn assert_stud_submenu_entry(s: &mut StudScenario, o: &Observation, c: &AppConfig) {
    assert_eq!(s.step(o, c), BotAction::DpadRight.with_wait(350));
    assert!(s.wants_fresh_ocr());
    let mut unknown = o.clone();
    unknown.probes.stud_submenu_focus_x = None;
    assert_eq!(s.step(&unknown, c), BotAction::Wait(350));
    let mut reached = o.clone();
    if o.contains_joined("合约") {
        // Same focus geometry as stud_03 and stud_04: three horizontal
        // moves, with the upper normal-player card reached after scrolling.
        for x in [0.5, 0.8] {
            reached.probes.stud_submenu_focus_x = Some(x);
            assert_eq!(s.step(&reached, c), BotAction::DpadRight.with_wait(350));
            assert!(s.wants_fresh_ocr());
        }
        reached.words = vec![
            w2("合约", 0.056, 0.066, 0.082, 0.093),
            w2("组合包", 0.08, 0.70, 0.08, 0.06),
            w2("可自定义物品", 0.38, 0.70, 0.14, 0.06),
            w2("普通球员", 0.67, 0.34, 0.11, 0.06),
            w2("普通主教练", 0.67, 0.77, 0.12, 0.05),
        ];
        reached.probes.stud_submenu_focus_y = Some(0.344);
    } else {
        reached.probes.stud_submenu_focus_x = Some(0.5);
    }
    assert_eq!(s.step(&reached, c), BotAction::Confirm.with_wait(1600));
}

fn st_contract_home() -> Observation {
    let mut o = obs(vec![
        w2("合约", 0.056, 0.066, 0.082, 0.093),
        w2("特殊球员名单", 0.07, 0.70, 0.15, 0.06),
        w2("组合包", 0.38, 0.70, 0.08, 0.06),
        w2("可自定义物品", 0.68, 0.70, 0.14, 0.06),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_submenu_focus_x = Some(0.2);
    o.probes.stud_submenu_focus_y = Some(0.522);
    o
}

fn st_contract_list() -> Observation {
    obs(vec![
        w("普通球员", 0.50, 0.10),
        w("排序", 0.80, 0.10),
        w("筛选", 0.90, 0.10),
        w("球员A", 0.30, 0.40),
        w("球员B", 0.30, 0.60),
    ])
}

fn st_sort_popup() -> Observation {
    let mut o = obs(vec![
        w("排序", 0.50, 0.10),
        w("价格", 0.50, 0.30),
        w("取消", 0.50, 0.90),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_sort_price_focused = true;
    o.probes.swap.sort_arrow_up = Some(true);
    o
}

fn st_sort_popup_down_arrow() -> Observation {
    let mut o = obs(vec![
        w("排序", 0.50, 0.10),
        w("价格", 0.50, 0.30),
        w("取消", 0.50, 0.90),
    ]);
    o.probes.swap.sort_arrow_up = Some(false);
    o.probes.stud_sort_price_focused = true;
    o.probes.has_pixels = true;
    o
}

fn st_contract_detail() -> Observation {
    let mut o = obs(vec![w("商品详情", 0.50, 0.10), w("签下", 0.50, 0.70),
        w2("SS", 0.312, 0.205, 0.035, 0.033)]);
    o.probes.has_pixels = true;
    o
}

fn st_payment() -> Observation {
    let mut o = obs(vec![
        w("付款确认", 0.50, 0.10),
        w("取消", 0.30, 0.70),
        w("确认", 0.60, 0.70),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_transaction_focus = Some(false);
    o
}

fn st_acquired() -> Observation {
    let mut o = obs(vec![
        w("获得", 0.50, 0.40),
        w("OK", 0.50, 0.60),
        w("在我的球队球员查看新球员", 0.50, 0.49),
    ]);
    o.probes.has_pixels = true;
    o
}

fn st_post_acquire() -> Observation {
    obs(vec![
        w("下一步", 0.50, 0.80),
        w("球员动作", 0.50, 0.10),
        w("切换显示", 0.50, 0.20),
    ])
}

fn st_myteam_home() -> Observation {
    let mut o = obs(vec![
        w2("我的球队", 0.057, 0.07, 0.14, 0.08),
        w2("比赛计划", 0.07, 0.70, 0.10, 0.06),
        w2("球员", 0.37, 0.61, 0.06, 0.06),
        w2("球衣", 0.67, 0.42, 0.06, 0.06),
        w2("自定义球场", 0.67, 0.78, 0.12, 0.06),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_submenu_focus_x = Some(0.2);
    o.probes.stud_submenu_focus_y = Some(0.522);
    o
}

fn st_squad_list() -> Observation {
    obs(vec![w("储备球员", 0.50, 0.10), w("数量9/900", 0.80, 0.10)])
}

fn st_action_menu() -> Observation {
    obs(vec![
        w("选择视图", 0.50, 0.10),
        w("筛选", 0.50, 0.30),
        w("取消", 0.50, 0.90),
    ])
}

fn st_filter() -> Observation {
    obs(vec![w("球员筛选", 0.50, 0.10), w("完成", 0.50, 0.90)])
}

fn st_position_filter() -> Observation {
    obs(vec![
        w("最佳位置", 0.50, 0.10),
        w("搜索将基于任一选定的筛选条件", 0.50, 0.30),
        w("完成", 0.50, 0.90),
    ])
}

fn st_training_filter() -> Observation {
    obs(vec![w("培育", 0.50, 0.10), w("未完成培育", 0.50, 0.40)])
}

fn st_rating_filter() -> Observation {
    obs(vec![w("球员评价", 0.50, 0.10)])
}

fn st_player_detail() -> Observation {
    obs(vec![w("球员动作", 0.50, 0.10), w("切换显示", 0.50, 0.20)])
}

fn st_player_actions() -> Observation {
    obs(vec![
        w("球员动作", 0.50, 0.10),
        w("技巧训练", 0.50, 0.30),
        w("取消", 0.50, 0.90),
    ])
}

fn st_skill_training() -> Observation {
    let mut o = obs(vec![
        w("技巧训练", 0.50, 0.10),
        w("附加技巧", 0.50, 0.30),
        w("技巧列表", 0.50, 0.50),
    ]);
    o.probes.stud_empty_skill_slot = true;
    o
}

fn st_skill_item() -> Observation {
    obs(vec![
        w("选择要使用的物品", 0.50, 0.10),
        w("技巧卡", 0.50, 0.40),
    ])
}

fn st_skill_confirm() -> Observation {
    let mut o = obs(vec![w("执行训练课", 0.50, 0.10), w("确认", 0.50, 0.70)]);
    o.probes.has_pixels = true;
    o.probes.stud_transaction_focus = Some(false);
    o
}

fn assert_stud_transaction(s: &mut StudScenario, mut prompt: Observation, c: &AppConfig) {
    assert_eq!(s.step(&prompt, c), BotAction::DpadUp.with_wait(500));
    // The same unchanged cancel focus is not permission to press A.
    assert_eq!(s.step(&prompt, c), BotAction::DpadUp.with_wait(500));
    prompt.probes.stud_transaction_focus = Some(true);
    assert_eq!(s.step(&prompt, c), BotAction::Confirm);
    // A submitted transaction must never be automatically sent again.
    assert_eq!(s.step(&prompt, c), BotAction::Wait(500));
}

fn st_skill_result() -> Observation {
    let mut o = obs(vec![
        w("OK", 0.50, 0.85),
        w("技巧列表", 0.50, 0.30),
        w2("守门员低弹道凌空球", 0.30, 0.55, 0.30, 0.05),
    ]);
    o.probes.has_pixels = true;
    o
}

#[test]
fn stud_classify_covers_buy_and_train_screens() {
    use v2_bot::scenarios::stud::StudScreen as S;
    assert_eq!(classify_stud(&st_main_menu()), S::MainMenu);
    assert_eq!(classify_stud(&st_contract_home()), S::ContractHome);
    assert_eq!(classify_stud(&st_contract_list()), S::ContractPlayerList);
    assert_eq!(classify_stud(&st_sort_popup()), S::SortPopup);
    assert_eq!(classify_stud(&st_contract_detail()), S::ContractDetail);
    assert_eq!(classify_stud(&st_payment()), S::PaymentConfirm);
    assert_eq!(classify_stud(&st_acquired()), S::AcquiredPopup);
    assert_eq!(classify_stud(&st_post_acquire()), S::PostAcquireDetail);
    assert_eq!(classify_stud(&st_myteam_home()), S::MyTeamHome);
    assert_eq!(classify_stud(&st_squad_list()), S::SquadList);
    assert_eq!(classify_stud(&st_action_menu()), S::ActionMenu);
    assert_eq!(classify_stud(&st_filter()), S::Filter);
    assert_eq!(classify_stud(&st_position_filter()), S::PositionFilter);
    assert!(is_training_filter(&st_training_filter()));
    assert_eq!(classify_stud(&st_training_filter()), S::TrainingFilter);
    assert!(is_rating_filter(&st_rating_filter()));
    assert_eq!(classify_stud(&st_rating_filter()), S::RatingFilter);
    assert_eq!(classify_stud(&st_player_detail()), S::TrainingPlayerDetail);
    assert_eq!(classify_stud(&st_player_actions()), S::PlayerActions);
    assert_eq!(classify_stud(&st_skill_training()), S::SkillTraining);
    assert_eq!(classify_stud(&st_skill_item()), S::SkillItemSelect);
    assert_eq!(classify_stud(&st_skill_confirm()), S::SkillConfirm);
    assert!(is_skill_result(&st_skill_result()));
    assert_eq!(classify_stud(&st_skill_result()), S::SkillResult);
}

#[test]
fn stud_read_visible_player_count() {
    assert_eq!(read_visible_player_count(&st_squad_list()), Some(9));
    assert_eq!(
        read_visible_player_count(&obs(vec![w("数量9900", 0.80, 0.10)])),
        Some(9)
    );
    assert_eq!(
        read_visible_player_count(&obs(vec![w("数量", 0.80, 0.10)])),
        None
    );
}

#[test]
fn stud_read_skill_result_name() {
    assert_eq!(
        read_skill_result_name(&st_skill_result()).as_deref(),
        Some("守门员低弹道凌空球")
    );
}

/// 熔断按墙钟计（B11）：90 秒无实质进展即中止（旧 tick 口径要 225 轮、
/// 且排空拍不计，比 C# 松 2~5 倍）。
#[test]
fn stud_fuse_no_progress_after_90s_aborts() {
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_eq!(s.step(&st_main_menu(), &c), BotAction::DpadDown.with_wait(350));
    s.fast_forward_clock(Duration::from_secs(91));
    assert_eq!(s.step(&st_main_menu(), &c), BotAction::Nothing);
    assert_eq!(s.aborted_reason(), Some("流程长时间无进展"));
    assert!(s.should_stop());
}

/// 熔断按墙钟计（B11）：流程总时长 1500 秒即中止，优先于无进展熔断。
#[test]
fn stud_fuse_total_duration_after_1500s_aborts() {
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_eq!(s.step(&st_main_menu(), &c), BotAction::DpadDown.with_wait(350));
    s.fast_forward_clock(Duration::from_secs(1501));
    assert_eq!(s.step(&st_main_menu(), &c), BotAction::Nothing);
    assert_eq!(s.aborted_reason(), Some("流程轮数超限"));
    assert!(s.should_stop());
}

#[test]
fn classify_menu_title_screen_matches_match_brain_on_watermark_frame() {
    // 疑似项 1：水印页（eFootball + 实况足球）旧 classify_menu 判标题页，
    // MatchBrain 判水印页——场景会按 X，MatchBrain 会等，两边打架。
    // 门槛对齐（纯 ASCII、1~5 词、含 footbal）后场景侧不再判标题页
    //（MenuScreen 无水印变体，场景侧为 Unknown，两边均不再按键）。
    use v2_bot::match_brain::{MatchBrain, PageKind};
    let frame = obs(vec![w("eFootball", 0.50, 0.50), w("实况足球", 0.50, 0.60)]);
    assert_ne!(classify_menu(&frame), MenuScreen::TitleScreen);
    assert_eq!(MatchBrain::new().classify(&frame), PageKind::Watermark);
}

/// 购买全链（默认配置：门将 0、非门将 1）：
///
/// 主菜单（合约槽位 2：下×4 左×6 右×2 A）→ 合约主页（普通球员槽位 1：
/// 左×9 等350ms 原地重读 右×1 A）→ 列表 X 开排序 → 排序弹窗（上×9 下×3）→ 确认 → B 关
/// → 选第 2 张（非门将：上×9 下×1 A）→ 详情 A → 付款（上 A）→ 获得 A
/// → 详情页 A → 回列表买完停机。
#[test]
fn stud_buy_full_chain_one_outfield() {
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_eq!(s.id(), "intlstudbuy");
    assert_stud_main_entry(&mut s, &c, false);
    // 合约主页首拍：阶段切换（BuyGoContract → BuyGoNormal），等 300ms。
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_contract_home(), &c);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_sort_popup(), &c, 12), BotAction::DpadDown);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Back);
    assert_eq!(
        pump(&mut s, &st_contract_list(), &c, 4),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_contract_detail(), &c), BotAction::Confirm);
    assert_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.remaining(), (0, 0));
}

/// 门将优先：先买第 1 张（门将，上×2 A），再买第 2 张（非门将，上×2 下×1 A）。
#[test]
fn stud_buy_goalkeeper_first_then_outfield() {
    let mut s = StudScenario::buy();
    let mut c = cfg();
    c.stud_training.buy_goalkeeper_count = 1;
    c.stud_training.buy_outfield_count = 1;
    assert_stud_main_entry(&mut s, &c, false);
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_contract_home(), &c);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_sort_popup(), &c, 12), BotAction::DpadDown);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Back);
    // 门将：第 1 张（上×2 A，共 3 键）。
    assert_eq!(
        pump(&mut s, &st_contract_list(), &c, 3),
        BotAction::Confirm
    );
    let mut gk_detail = st_contract_detail();
    gk_detail.words[2].text = "GK".into();
    assert_eq!(s.step(&gk_detail, &c), BotAction::Confirm);
    assert_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    assert_eq!(s.remaining(), (0, 1));
    // 回列表：还有 1 张非门将待买 → 等一拍再进选人。
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(600));
    assert_eq!(
        pump(&mut s, &st_contract_list(), &c, 4),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_contract_detail(), &c), BotAction::Confirm);
    assert_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.remaining(), (0, 0));
}

#[test]
fn stud_conflicting_sort_detections_use_directional_pixels() {
    let mut frame = st_sort_popup_down_arrow();
    frame.detects.push(det(7, 0.91, 0.50, 0.30));
    for pixel in [Some(false), Some(true), None] {
        frame.probes.swap.sort_arrow_up = pixel;
        assert_eq!(sort_arrow_up(&frame), pixel);
    }
}

/// 价格升序：排序箭头朝下时按 Y 翻向（最多 2 次），仍未生效则禁止确认。
#[test]
fn stud_buy_sort_arrow_down_flips_twice_then_stops() {
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_stud_main_entry(&mut s, &c, false);
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_contract_home(), &c);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_sort_popup(), &c, 12), BotAction::DpadDown);
    assert_eq!(sort_arrow_up(&st_sort_popup_down_arrow()), Some(false));
    assert_eq!(s.step(&st_sort_popup_down_arrow(), &c), BotAction::PressY);
    assert_eq!(s.step(&st_sort_popup_down_arrow(), &c), BotAction::PressY);
    assert!(!s.step(&st_sort_popup_down_arrow(), &c).is_confirm());
    assert!(s.should_stop());
}

/// 培训全链（技能卡 1 张、不训门将）：主菜单 → 我的球队 → 球员列表 →
/// X 开动作 → 下×2 选筛选 → Y 重设 → 最佳位置 12 类 → 培育未完成 →
/// 球员评价最后一档 → 完成 → 选第 1 名 → X 球员动作 → 技巧训练 →
/// 空槽确认 → 选物品 → 执行训练课 → 结果记录 → B/B 回列表 → 训完停机。
#[test]
fn stud_train_full_chain_one_skill_card() {
    let mut s = StudScenario::train();
    let mut c = cfg();
    c.stud_training.skill_card_count = 1;
    c.stud_training.train_goalkeepers = false;
    assert_eq!(s.id(), "intlstudtrain");
    // 我的球队槽位 1：下×4 左×6 右×1 A（12 键）。
    assert_stud_main_entry(&mut s, &c, true);
    // 我的球队主页首拍：阶段切换（TrainGoMyTeam → TrainGoPlayers），等 300ms。
    assert_eq!(s.step(&st_myteam_home(), &c), BotAction::Wait(300));
    // 球员槽位 1：左×9 等 350ms，重新读卡，右×1 再确认。
    assert_stud_submenu_entry(&mut s, &st_myteam_home(), &c);
    // 球员列表首拍：阶段切换（TrainGoPlayers → TrainOpenAction），等 300ms。
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::PressX);
    // 动作侧栏：下×2 + A 选「筛选」（3 键）。
    assert_eq!(pump(&mut s, &st_action_menu(), &c, 3), BotAction::Confirm);
    // Y 重设筛选，再进最佳位置。
    assert_eq!(s.step(&st_filter(), &c), BotAction::PressY);
    assert_eq!(s.step(&st_filter(), &c), BotAction::Wait(300));
    // 最佳位置子页入口：上×9 下×3 A（13 键）。
    assert_eq!(pump(&mut s, &st_filter(), &c, 13), BotAction::Confirm);
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Wait(300));
    // 归顶上×9，再逐项下+确认 12 类，最后 B。
    assert_eq!(
        pump(&mut s, &st_position_filter(), &c, 9),
        BotAction::DpadUp
    );
    assert_eq!(
        pump(&mut s, &st_position_filter(), &c, 24),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Back);
    // 培育子页入口：上×9 下×9 A（19 键）。
    assert_eq!(pump(&mut s, &st_filter(), &c, 19), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Wait(300));
    // 归顶上×9，帧含「未完成培育」即按 A。
    assert_eq!(
        pump(&mut s, &st_training_filter(), &c, 9),
        BotAction::DpadUp
    );
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Back);
    // 球员评价子页入口：上×9 下×10 A（20 键）。
    assert_eq!(pump(&mut s, &st_filter(), &c, 20), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Wait(300));
    // 归顶上×9，下×4 到最后一档，A 选定，B 返回。
    assert_eq!(pump(&mut s, &st_rating_filter(), &c, 9), BotAction::DpadUp);
    assert_eq!(
        pump(&mut s, &st_rating_filter(), &c, 4),
        BotAction::DpadDown
    );
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Back);
    // 完成筛选：下×20 + A（21 键）。
    assert_eq!(pump(&mut s, &st_filter(), &c, 21), BotAction::Confirm);
    // 应用后回列表：读出 9 名，训 1 张。
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(500));
    // 选第 1 名：焦点默认已在第 1 张，直接 A 确认。
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::PressX);
    // 球员动作：上×9 下×2 A（12 键）。
    assert_eq!(
        pump(&mut s, &st_player_actions(), &c, 12),
        BotAction::Confirm
    );
    // 空技能槽（YOLO 类别 6）→ A 进物品选择。
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Confirm);
    // 选物品：上 右 A（3 键）。
    assert_eq!(pump(&mut s, &st_skill_item(), &c, 3), BotAction::Confirm);
    // 执行训练课：上 A（2 键）。
    assert_stud_transaction(&mut s, st_skill_confirm(), &c);
    // 结果页：A 确认并记录技巧名。
    assert_eq!(s.step(&st_skill_result(), &c), BotAction::Confirm);
    assert_eq!(s.skill_results().get("守门员低弹道凌空球"), Some(&1));
    // B 回技巧页、B 回详情、B 回列表 → 训完停机。
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Back);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::Back);
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.trained_runs(), 1);
}

#[test]
fn stud_buy_and_train_transitions_from_buy_to_train_and_stops_on_empty_list() {
    let mut s = StudScenario::buy_and_train();
    let mut c = cfg();
    c.stud_training.buy_goalkeeper_count = 0;
    c.stud_training.buy_outfield_count = 1;
    c.stud_training.skill_card_count = 1;
    c.stud_training.train_goalkeepers = false;
    assert_eq!(s.id(), "intlstud");
    // 购买阶段：主菜单 → 合同 → 球员列表 → 排序价格升序 → 购买 1 名非门将。
    assert_stud_main_entry(&mut s, &c, false);
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_contract_home(), &c);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_sort_popup(), &c, 12), BotAction::DpadDown);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_sort_popup(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_contract_list(), &c, 4), BotAction::Confirm);
    assert_eq!(s.step(&st_contract_detail(), &c), BotAction::Confirm);
    assert_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    // 买完不直接停机，而是自动切入培训阶段并返回主菜单。
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(400));
    assert!(!s.should_stop());
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Back);
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Back);
    // 主菜单 → 我的球队 → 球员列表 → 空列表安全停机。
    assert_stud_main_entry(&mut s, &c, true);
    assert_eq!(s.step(&st_myteam_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_myteam_home(), &c);
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_action_menu(), &c, 3), BotAction::Confirm);
    assert_eq!(s.step(&st_filter(), &c), BotAction::PressY);
    assert_eq!(s.step(&st_filter(), &c), BotAction::Wait(300));
    // 筛选完成直接回到空球员列表（无可用球员卡），应安全停机。
    assert_eq!(pump(&mut s, &st_filter(), &c, 13), BotAction::Confirm);
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Wait(300));
    assert_eq!(pump(&mut s, &st_position_filter(), &c, 9), BotAction::DpadUp);
    assert_eq!(pump(&mut s, &st_position_filter(), &c, 24), BotAction::Confirm);
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 19), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Wait(300));
    assert_eq!(pump(&mut s, &st_training_filter(), &c, 9), BotAction::DpadUp);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 20), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Wait(300));
    assert_eq!(pump(&mut s, &st_rating_filter(), &c, 9), BotAction::DpadUp);
    assert_eq!(pump(&mut s, &st_rating_filter(), &c, 4), BotAction::DpadDown);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 21), BotAction::Confirm);
    let mut empty_list = st_squad_list();
    for word in &mut empty_list.words {
        if word.text.contains("数量") {
            word.text = "数量:0/900".into();
        }
    }
    assert_eq!(s.step(&empty_list, &c), BotAction::Nothing);
    assert!(s.should_stop());
}

// ---------- 实机帧离线对照 ----------

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("仓库根目录解析失败")
}

fn frame_observation(root: &Path, rel: &str) -> Observation {
    frame_observation_inner(root, rel, false)
}

fn frame_observation_with_probes(root: &Path, rel: &str) -> Observation {
    frame_observation_inner(root, rel, true)
}

fn frame_observation_inner(root: &Path, rel: &str, with_probes: bool) -> Observation {
    ensure_ort_dylib();
    let models = root.join("src/EfootballBot/models");
    let mut vision = v2_vision::Vision::from_models_dir(
        &models,
        // Comparison uses the same CPU backend on Linux and Windows CI;
        // it does not change what providers the application selects.
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .expect("模型加载失败");
    let path = root.join("tests/EfootballBot.Tests/TestData").join(rel);
    let (bgra, w, h) = v2_vision::load_image_bgra(&path).expect("图片读取失败");
    let img = v2_vision::Bgra {
        data: &bgra,
        w,
        h,
        stride: w * 4,
    };
    let words = vision.recognize(&img).expect("OCR 推理失败");
    let detects = vision.detect(&img, 0.45, 0.5).expect("YOLO 推理失败");
    let probes = if with_probes {
        let frame = v2_vision::Frame {
            bgra,
            w,
            h,
            stride: w * 4,
            dbg: rel.to_owned(),
        };
        v2_bot::probes::compute_screen_probes(&frame, &words)
    } else {
        v2_bot::probes::ScreenProbes::default()
    };
    Observation {
        words,
        detects,
        probes,
        mostly_black: false,
        width: w,
        height: h,
        ..Default::default()
    }
}

#[test]
fn real_frame_keymatch_dialog_marks_key_and_defers_to_match_brain() {
    // keymatch_dialog.png 的 v2 OCR 把「关键比赛」读成繁体「关键比賽」，
    // 简体谓词命中不了（见下方 teameffort 的同类问题）；keymatch_p2.png
    // 的 OCR 读简体正常，C# 的关键比赛弹窗断言用它对照。
    // B6：弹窗只置位 `next_match_is_key`，回 Nothing 交 MatchBrain（Up+A）。
    let root = repo_root();
    let frame = frame_observation(&root, "keymatch_p2.png");
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Nothing);
    assert!(s.next_match_is_key());
}

#[test]
fn real_frame_difficulty_words_alone_do_not_authorize_movement() {
    let root = repo_root();
    let frame = frame_observation(&root, "difficulty_2.png");
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Wait(500));
}

#[test]
fn real_frame_inmatch_user_idle() {
    let root = repo_root();
    let frame = frame_observation(&root, "inmatch_user_1.png");
    let mut s = MyLeagueScenario::new();
    let c = cfg();
    // 未开 OnlyKeyMatches：比赛中回 Nothing 交 MatchBrain（B1；它真在踢时自会 IdleTap）。
    assert_eq!(s.step(&frame, &c), BotAction::Nothing);
}

#[test]
fn real_frame_weekly_events_list_enters_first_slot() {
    let root = repo_root();
    let frame = frame_observation(&root, "weekly/weekly_events_list.png");
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::DpadDown);
}

#[test]
fn real_frame_weekly_event_home_flow() {
    // C# WeeklyRealFrameTests：weekly_event_home.png → EventHome。
    let root = repo_root();
    let frame = frame_observation(&root, "weekly/weekly_event_home.png");
    assert_eq!(
        classify_weekly(&frame),
        v2_bot::scenarios::weekly::WkScreen::EventHome
    );
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Wait(800));
    assert_eq!(s.step(&frame, &c), BotAction::Wait(600));
}

#[test]
fn real_frame_weekly_event_settings_back_when_ready() {
    // C# WeeklyRealFrameTests：weekly_event_settings.png → EventSettings。
    let root = repo_root();
    let frame = frame_observation(&root, "weekly/weekly_event_settings.png");
    assert_eq!(
        classify_weekly(&frame),
        v2_bot::scenarios::weekly::WkScreen::EventSettings
    );
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Wait(800));
    // 设置页三项就绪（默认 传奇/自动开/弹性关）→ B 回主页待开赛。
    assert_eq!(s.step(&frame, &c), BotAction::Back);
}

#[test]
fn real_frame_weekly_event_intro_does_not_back_out_on_close_text() {
    // Both intro buttons are present: stray close text must not send B.
    let root = repo_root();
    let frame = frame_observation(&root, "weekly/weekly_event_intro.png");
    assert_eq!(
        classify_weekly(&frame),
        v2_bot::scenarios::weekly::WkScreen::EventIntro
    );
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Confirm.with_wait(180));
}

#[test]
fn real_frame_weekly_match_history_and_advice_panel_classify() {
    // C# WeeklyRealFrameTests 的两帧回归断言：比赛历史页与建议面板
    // 不能被误判成 EventHome；Flow 阶段不处理这两页，只等（Wait(1500)）。
    let root = repo_root();
    let history = frame_observation(&root, "weekly/weekly_match_history.png");
    assert_eq!(
        classify_weekly(&history),
        v2_bot::scenarios::weekly::WkScreen::MatchHistory
    );
    let advice = frame_observation(&root, "weekly/weekly_advice_panel.png");
    assert_eq!(
        classify_weekly(&advice),
        v2_bot::scenarios::weekly::WkScreen::AdvicePanel
    );
}

#[test]
fn real_frame_weekly_team_effort_home_ocr_traditional_gap() {
    // G02 已修复：v2 OCR 把该帧的「前往比赛」读成繁体「前往比賽」，
    // 繁简归一后 classify 认出 TeamEffortHome（此前为 None，首拍等 500ms）。
    let root = repo_root();
    let frame = frame_observation(&root, "weekly/weekly_teameffort_home.png");
    assert_eq!(
        classify_weekly(&frame),
        v2_bot::scenarios::weekly::WkScreen::TeamEffortHome
    );
    let mut s = WeeklyScenario::new();
    let c = cfg();
    let a = s.step(&frame, &c);
    assert_ne!(a, BotAction::Wait(500));
}

#[test]
fn real_frame_stud_contract_home_starts_normal_nav() {
    // stud_05 帧的 OCR 只够认出合约主页（ContractHome），不是球员列表：
    // 首拍阶段切换等 300ms，次拍左×9 归位进「普通球员」。
    let root = repo_root();
    let frame = frame_observation_with_probes(&root, "stud/stud_05_contract_normal_list.png");
    assert_eq!(
        classify_stud(&frame),
        v2_bot::scenarios::stud::StudScreen::ContractHome
    );
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Wait(300));
    assert!(frame.probes.stud_submenu_focus_x.is_some_and(|x| (x - 0.5).abs() < 0.02));
    assert!(frame.probes.stud_submenu_focus_y.is_some_and(|y| (y - 0.344).abs() < 0.02));
    assert_eq!(s.step(&frame, &c), BotAction::Confirm.with_wait(1600));
}

#[test]
fn real_frame_stud_sort_popup_navigates_up() {
    // 先用合成夹具走到 BuySortNavigate，再喂真实排序帧：上×9 归位首键。
    // 该帧 YOLO 检出 sort_arrow_up（类别 7，0.77），价格升序已就绪。
    let root = repo_root();
    let sort = frame_observation_with_probes(&root, "stud/stud_07_sort.png");
    assert_eq!(
        classify_stud(&sort),
        v2_bot::scenarios::stud::StudScreen::SortPopup
    );
    assert_eq!(sort_arrow_up(&sort), Some(true));
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_stud_main_entry(&mut s, &c, false);
    assert_eq!(s.step(&st_contract_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_contract_home(), &c);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::PressX);
    assert_eq!(s.step(&sort, &c), BotAction::DpadUp);
}

#[test]
fn real_frame_sort_arrows_distinguish_up_and_down() {
    let root = repo_root();
    for (file, up) in [
        ("swap/sort_arrow_up.png", true),
        ("swap/sort_arrow_down.png", false),
    ] {
        let frame = frame_observation_with_probes(&root, file);
        assert!(frame.probes.has_pixels, "{file}: probes must have pixels");
        assert_eq!(sort_arrow_up(&frame), Some(up), "{file}: {:?}", frame.probes.swap.sort_arrow_diag);
    }
}

#[test]
fn real_frame_skill_slot_has_blue_plus_before_and_after_training() {
    let root = repo_root();
    for file in [
        "stud/stud_29_skill_training.png",
        "stud/stud_34_skill_training_after.png",
    ] {
        let path = root.join("tests/EfootballBot.Tests/TestData").join(file);
        let (bgra, w, h) = v2_vision::load_image_bgra(&path).expect("图片读取失败");
        let pixels = v2_vision::Frame { bgra, w, h, stride: w * 4, dbg: file.to_owned() };
        let obs = Observation {
            // No model boxes: exercise the existing five-slot pixel fallback,
            // with the plus moving from slot one to slot two in the real UI.
            probes: v2_bot::probes::compute_screen_probes(&pixels, &[]),
            width: w,
            height: h,
            ..Default::default()
        };
        assert!(v2_bot::scenarios::stud::has_empty_skill_slot(&obs), "{file}");
    }
}

#[test]
fn real_frame_replay_and_settlement_use_distinct_evidence() {
    use v2_bot::match_brain::{is_replay_cutscene, MatchBrain, PageKind};
    let root = repo_root();
    // Separate real examples, not a recording of one complete match.
    let replay = frame_observation(&root, "postmatch_popup_2.png");
    assert!(is_replay_cutscene(&replay), "{}", replay.joined_text());
    let settlement = frame_observation(&root, "fulltime_user_1.png");
    assert!(!is_replay_cutscene(&settlement), "{}", settlement.joined_text());
    assert_eq!(MatchBrain::new().classify(&settlement), PageKind::FullTime);
}

#[test]
fn real_frame_stud_skill_result_reads_name() {
    let root = repo_root();
    let frame = frame_observation(&root, "stud/stud_33_skill_result.png");
    assert!(
        is_skill_result(&frame),
        "应识别为技能结果页，实际: {}",
        frame.joined_text()
    );
    assert!(read_skill_result_name(&frame).is_some());
}

#[test]
fn real_frame_stud_main_menu_starts_contract_nav() {
    let root = repo_root();
    let frame = frame_observation_with_probes(&root, "stud/stud_01_main_menu.png");
    assert!(frame.probes.stud_main_focus_x.is_some_and(|x| (x - 0.5).abs() < 0.02),
        "real selected contract tile: {:?}", frame.words);
    let mut s = StudScenario::buy();
    let c = cfg();
    assert_eq!(s.step(&frame, &c), BotAction::Confirm.with_wait(1800));
}

// ---------- 周活动残留页：启动时停在该页必须 B 退回 ----------

/// 用户 2026-12-05 实机截图（周活动「对阵AI / 对阵玩家」页签的活动卡列表）：
/// 三张卡各印「巡回活动 / 结束倒数:4天16小时 / 继续」。
fn wk_events_page() -> Observation {
    obs(vec![
        w("对阵AI", 0.36, 0.12),
        w("对阵玩家", 0.62, 0.12),
        w("巡回活动", 0.10, 0.26),
        w("结束倒数:4天16小时", 0.08, 0.40),
        w("继续", 0.16, 0.80),
        w("奖励", 0.07, 0.62),
        w("返回", 0.06, 0.92),
    ])
}

#[test]
fn ai_ladder_backs_out_of_weekly_page() {
    // 用户实机：停在周活动页启动 AI 天梯，20 秒一步没动（日志只有
    // WaitAfter(Confirm, 2000)）。原因是被判 HasConfirm 后一直按 A。
    let mut s = AiLadderScenario::new();
    let a = s.step(&wk_events_page(), &cfg());
    assert!(a.is_back(), "周活动页应当按 B 退回，实际 {a:?}");
}

#[test]
fn my_league_backs_out_of_weekly_page() {
    let mut s = MyLeagueScenario::new();
    let a = s.step(&wk_events_page(), &cfg());
    assert!(a.is_back(), "周活动页应当按 B 退回，实际 {a:?}");
}

#[test]
fn weekly_page_evidence_tolerates_single_word() {
    // C# HasWeeklyEvidence：任一词单独成立即可（原来要求「页签 且 卡名」，
    // OCR 读残一字就漏判）。
    let one = obs(vec![w("结束倒数", 0.08, 0.40)]);
    assert!(is_weekly_residual(&one));
    let tab = obs(vec![w("对阵AI", 0.36, 0.12)]);
    assert!(is_weekly_residual(&tab));
    // 天梯的「对阵AI类别」页不能算周活动残留（该页含「类别」后缀）。
    let cat = obs(vec![w("对阵AI类别", 0.36, 0.50)]);
    assert!(!is_weekly_residual(&cat));
}

#[test]
fn weekly_only_excludes_shared_match_pages() {
    // 比赛历史 / 选球队 这些是所有模块共用的开赛流程页，不能当周活动残留。
    assert!(!is_weekly_only(WkScreen::MatchHistory));
    assert!(!is_weekly_only(WkScreen::TeamConfirm));
    assert!(!is_weekly_only(WkScreen::TeamSelect));
    assert!(is_weekly_only(WkScreen::EventsList));
    assert!(is_weekly_only(WkScreen::TeamEffortHome));
}


#[test]
fn league_home_with_points_entry_and_loan_challenge_never_backs_out() {
    use v2_bot::scenarios::{classify_menu, MenuScreen};
    let home = obs(vec![
        w("前往比赛", 0.26, 0.23),
        w("最近5场比赛", 0.8, 0.22),
        w("赛程表", 0.22, 0.40),
        w("兑换积分", 0.67, 0.50),
        w("使用租借球员赢得1场比赛", 0.55, 0.43),
        w("我的联赛积分", 0.61, 0.62),
    ]);
    assert_eq!(classify_menu(&home), MenuScreen::LeaguePage);
    let mut scenario = MyLeagueScenario::new();
    let config = AppConfig::default();
    for _ in 0..10 {
        let action = scenario.step(&home, &config);
        assert!(!action.is_back(), "{action:?}");
        assert!(!action.is_confirm(), "{action:?}");
    }
    let mut words = home.words.clone();
    words.push(w("赛季纪录", 0.39, 0.56));
    let mut focused = obs(words);
    focused.probes.has_pixels = true;
    focused.probes.league_go_match_focused = true;
    assert!(scenario.step(&focused, &config).is_confirm());
    let redeem = obs(vec![
        w("兑换积分", 0.3, 0.15),
        w("租借球员", 0.35, 0.44),
        w("我的联赛积分", 0.68, 0.22),
    ]);
    assert_eq!(classify_menu(&redeem), MenuScreen::PointsPage);
}

#[test]
fn my_league_does_not_confirm_unexpected_player_payment_dialog() {
    let payment = obs(vec![
        w("付款确认", 0.50, 0.30),
        w("确定", 0.50, 0.58),
        w("取消", 0.50, 0.71),
    ]);
    assert!(MyLeagueScenario::new().step(&payment, &AppConfig::default()).is_back());
}


#[test]
fn real_league_points_first_card_highlight_keeps_purchase_out_of_probe() {
    use v2_bot::probes::{compute_screen_probes, LeaguePointsFocus};
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
    ensure_ort_dylib();
    let root=repo_root();
    let (bgra,w,h)=load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/purchase_flow_5.png")).unwrap();
    let frame=Frame { bgra,w,h,stride:w*4,dbg:String::new() };
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let mut v = Vision::from_models_dir(root.join("src/EfootballBot/models"),Ep::Cpu, VisionOptions { tier,..Default::default() }).unwrap();
        let words=v.recognize(&frame.as_bgra()).unwrap();
        let focus=compute_screen_probes(&frame,&words).league_points_focus;
        assert_eq!(focus,Some(LeaguePointsFocus::Loan),"{tier:?}: {:?}", words.iter().map(|w|&w.text).collect::<Vec<_>>());
        let (bgra,w,h)=load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/purchase_flow_6.png")).unwrap();
        let list=Frame { bgra,w,h,stride:w*4,dbg:String::new() };
        let words=v.recognize(&list.as_bgra()).unwrap();
        let focus=compute_screen_probes(&list,&words).league_item_focus;
        assert_eq!(focus,Some(v2_bot::probes::LeagueItemFocus { row:1,in_use:false }),
            "{tier:?}: {:?}", words.iter().map(|w|&w.text).collect::<Vec<_>>());
    }
}


#[test]
fn season_end_with_split_button_advances_instead_of_waiting_on_match_hub() {
    let base = vec![
        w("比赛记录", 0.48, 0.19),
        w("最近5场比赛", 0.79, 0.19),
        w("赛程表", 0.08, 0.37),
        w("赛季结束", 0.16, 0.55),
        w("赛季纪录", 0.39, 0.56),
        w("我的联赛积分", 0.45, 0.43),
    ];
    for button in [
        vec![w2("下个赛季", 0.10, 0.23, 0.06, 0.038)],
        vec![
            w2("下", 0.10, 0.23, 0.012, 0.035),
            w2("个赛季", 0.114, 0.23, 0.046, 0.035),
        ],
    ] {
        let frame = obs([base.clone(), button].concat());
        assert_eq!(classify_menu(&frame), MenuScreen::LeaguePage);
        let mut season = MyLeagueScenario::new();
        let steps: Vec<_> = (0..11).map(|_| season.step(&frame, &cfg())).collect();
        assert!(steps.iter().all(|a| !a.is_confirm()), "{steps:?}");
        assert!(steps.iter().all(|action| !action.is_back()), "{steps:?}");

        // Same OCR, different pixels: only the bright fill should take the shortcut.
        let mut pixels = v2_vision::Frame {
            w: 1280,
            h: 720,
            stride: 5120,
            bgra: vec![56; 1280 * 720 * 4],
            dbg: String::new(),
        };
        let mut visual = frame;
        visual.probes = v2_bot::probes::compute_screen_probes(&pixels, &visual.words);
        assert!(!visual.probes.league_season_end_focused);
        for y in 145..205 {
            for x in 223..280 {
                let index = (y * 1280 + x) * 4;
                pixels.bgra[index..index + 3].fill(250);
            }
        }
        visual.probes = v2_bot::probes::compute_screen_probes(&pixels, &visual.words);
        assert!(visual.probes.league_season_end_focused);
        assert_eq!(season.step(&visual, &cfg()), BotAction::DpadLeft);
        assert_eq!(season.step(&visual, &cfg()), BotAction::Wait(100));
        assert!(season.wants_fresh_ocr());
        assert_eq!(season.step(&visual, &cfg()), BotAction::Confirm);
        let mut season = MyLeagueScenario::new();
        assert_eq!(season.step(&visual, &cfg()), BotAction::Confirm);
        assert!(!season.step(&visual, &cfg()).is_confirm(), "no immediate repeated A");
        visual.evidence_stale = true;
        assert!(!MyLeagueScenario::new().step(&visual, &cfg()).is_confirm());
    }

    let schedule_only = obs([base, vec![w("前往下个赛季", 0.16, 0.59)]].concat());
    let mut season = MyLeagueScenario::new();
    // An instruction in the schedule card does not establish the season-end button.
    // This assertion verifies priority (not the legacy loose LeaguePage fallback).
    assert_eq!(classify_menu(&schedule_only), MenuScreen::MatchHub);
    assert!(!season.step(&schedule_only, &cfg()).is_confirm());

    let hub = obs(vec![
        w("比赛", 0.06, 0.09),
        w("锦标赛", 0.07, 0.70),
        w("活动", 0.38, 0.70),
        w("我的联赛", 0.90, 0.70),
    ]);
    assert_eq!(classify_menu(&hub), MenuScreen::MatchHub);
}


#[test]
fn league_home_advances_only_when_the_go_card_is_visually_focused() {
    use v2_bot::match_brain::{MatchBrain, PageKind};
    use v2_core::config::OcrModelTier;
    ensure_ort_dylib();
    let root = repo_root();
    let fixtures = root.join("tests/EfootballBot.Tests/TestData");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = v2_vision::Vision::from_models_dir(
            root.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions { tier, ..Default::default() },
        ).expect("模型加载失败");
        for (name, screen, focused) in [
            ("user_focus_go.png", MenuScreen::LeaguePage, true),
            ("user_focus_points.png", MenuScreen::LeaguePage, false),
            ("matchhub_user_1.png", MenuScreen::MatchHub, false),
        ] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(name)).unwrap();
            let frame = v2_vision::Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
            let image = frame.as_bgra();
            let words = vision.recognize(&image).unwrap();
            let probes = v2_bot::probes::compute_screen_probes(&frame, &words);
            let detects = vision.detect(&image, 0.45, 0.5).unwrap();
            let mut observation = Observation { words, detects, probes, width: w, height: h, ..Default::default() };
            let expected_page = if screen == MenuScreen::LeaguePage { PageKind::LeaguePage } else { PageKind::MatchHub };
            assert_eq!(classify_menu(&observation), screen, "{tier:?} {name}");
            assert_eq!(MatchBrain::new().classify(&observation), expected_page, "{tier:?} {name}");
            assert_eq!(MyLeagueScenario::new().step(&observation, &cfg()).is_confirm(), focused, "{tier:?} {name}");
            if name == "user_focus_points.png" {
                let mut stuck = MyLeagueScenario::new();
                for step in 1..=50 {
                    assert!(!stuck.step(&observation, &cfg()).is_confirm(), "{tier:?} step {step}");
                }
            }
            if focused {
                // Simulate a missing label on the same real dashboard. Structural evidence
                // preserves the classification but is not sufficient for direct confirmation.
                observation.words.retain(|w| !w.text.contains("前往比赛"));
                observation.joined_normalized.take();
                observation.joined_normalized_lower.take();
                observation.probes = v2_bot::probes::compute_screen_probes(&frame, &observation.words);
                assert!(!observation.contains_joined("前往比赛"), "{tier:?} {name}");
                assert_eq!(classify_menu(&observation), MenuScreen::LeaguePage);
                assert_eq!(MatchBrain::new().classify(&observation), PageKind::LeaguePage);
                let mut missing = MyLeagueScenario::new();
                for _ in 0..2 {
                    assert_eq!(missing.step(&observation, &cfg()), BotAction::Wait(350));
                    assert!(missing.wants_fresh_ocr());
                }
                assert!(missing.step(&observation, &cfg()).is_back());
                assert!(!missing.wants_fresh_ocr());
            }
        }
    }
}
