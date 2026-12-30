//! 场景级集成测试：五大场景各跑一轮完整对局的观测序列，覆盖
//! 启动 → 进行中 → 结算 → 回菜单/计数/切换。
//!
//! 与 `tests/scenarios.rs`（单测）不同：这里不断言单个分支，而是把
//! 一整轮对局的观测帧按真实顺序喂给场景，断言状态机在帧与帧之间
//! 正确推进（进比赛、计场次、回菜单、交接发生）。合成观测测试不连接手柄，截图回放使用 ORT。
//!
//! 运行：`cargo test --release -p v2-bot --test scenario_integration`

mod common;

use v2_bot::engine::BotEngine;
use v2_bot::scenarios::{
    all_scenarios, find_module, AiLadderScenario, MyLeagueScenario, StudScenario, WeeklyScenario,
};
use v2_bot::{BotAction, Detect, Observation, Scenario, Word};
use v2_core::AppConfig;

// ---------- 夹具（与 tests/scenarios.rs 同款模式） ----------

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

/// 用同一帧连续调 `n` 次引擎 tick，返回最后一次动作。
fn tick_pump(e: &mut BotEngine, o: &Observation, n: usize) -> BotAction {
    let mut a = BotAction::Nothing;
    for _ in 0..n {
        a = e.tick(o);
    }
    a
}

// ---------- 共用帧 ----------

fn ml_main_menu() -> Observation {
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

#[test]
fn match_modules_enter_from_main_menu_without_yolo_and_read_fresh_bottom_row() {
    let cfg = cfg();
    let menu = obs(vec![
        w("游戏主菜单", 0.08, 0.08),
        w("商店", 0.4, 0.08),
        w("学院", 0.6, 0.08),
        w("比赛", 0.10, 0.28),
    ]);
    let mut row = menu.words.clone();
    row.extend([
        w("我的球队", 0.1, 0.75),
        w("比赛", 0.34, 0.75),
        w("任务", 0.54, 0.75),
    ]);
    let ready = obs(row);
    let scenarios: [(Box<dyn Scenario>, Option<usize>); 3] = [
        (Box::new(MyLeagueScenario::new()), Some(2)),
        (Box::new(AiLadderScenario::new()), Some(1)),
        (Box::new(WeeklyScenario::new()), Some(0)),
    ];
    for (mut scenario, focus) in scenarios {
        for _ in 0..4 {
            assert_eq!(scenario.step(&menu, &cfg), BotAction::DpadDown, "{}", scenario.id());
        }
        assert!(scenario.wants_fresh_ocr(), "{}", scenario.id());
        // C 版在下移完成后读取底栏；左右归位过程的漏读不能改掉本次偏移。
        assert_eq!(scenario.step(&ready, &cfg), BotAction::DpadLeft, "{}", scenario.id());
        for _ in 1..6 {
            assert_eq!(scenario.step(&menu, &cfg), BotAction::DpadLeft, "{}", scenario.id());
        }
        assert_eq!(scenario.step(&menu, &cfg), BotAction::DpadRight, "{}", scenario.id());
        assert_eq!(scenario.step(&menu, &cfg), BotAction::Confirm.with_wait(3000), "{}", scenario.id());
        for _ in 0..2 {
            assert_eq!(scenario.step(&menu, &cfg), BotAction::Wait(500), "{}", scenario.id());
        }
        let mut hub = obs(vec![
            w("比赛", 0.08, 0.08),
            w("活动", 0.10, 0.65),
            w("eFootball联赛", 0.42, 0.65),
            w("我的联赛", 0.72, 0.65),
        ]);
        hub.focused_hub_slot = focus;
        assert_eq!(scenario.step(&hub, &cfg), BotAction::Wait(500), "{}", scenario.id());
        let enter = if scenario.id() == "intlweekly" { BotAction::Confirm } else { BotAction::Confirm.with_wait(1500) };
        assert_eq!(scenario.step(&hub, &cfg), enter, "{}", scenario.id());
    }
}

#[test]
fn login_rewards_and_controller_selection_never_reuse_main_menu_keys() {
    let cfg = cfg();
    let menu = ml_main_menu();
    let reward = obs(vec![
        w("游戏主菜单", 0.08, 0.08),
        w("商店", 0.4, 0.08),
        w("学院", 0.6, 0.08),
        w("登录奖励", 0.45, 0.3),
        w("10,000 GP", 0.45, 0.53),
    ]);
    let controller = obs(vec![
        w("主场", 0.25, 0.25),
        w("客场", 0.68, 0.25),
        w("添加控制器", 0.25, 0.48),
        w("指令配置", 0.50, 0.88),
    ]);
    let scenarios: [Box<dyn Scenario>; 3] = [
        Box::new(MyLeagueScenario::new()),
        Box::new(AiLadderScenario::new()),
        Box::new(WeeklyScenario::new()),
    ];
    for mut scenario in scenarios {
        assert_eq!(scenario.step(&menu, &cfg), BotAction::DpadDown);
        assert_eq!(scenario.step(&reward, &cfg), BotAction::Confirm.with_wait(2000));
        assert_eq!(scenario.step(&controller, &cfg), BotAction::Back.with_wait(1800));
        assert_eq!(scenario.step(&menu, &cfg), BotAction::DpadDown);
    }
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

fn ml_home_focused() -> Observation {
    let mut frame = obs(vec![
        w("前往比赛", 0.10, 0.23), w("赛程表", 0.08, 0.37),
        w("赛季纪录", 0.39, 0.56), w("比赛记录", 0.79, 0.19),
    ]);
    frame.probes.has_pixels = true;
    frame.probes.league_go_match_focused = true;
    frame
}

#[test]
fn league_reposition_requires_current_pixels_and_layout() {
    let c = cfg();
    for invalid in ["stale", "black", "pixels", "layout"] {
        let mut s = MyLeagueScenario::new();
        assert_eq!(pump(&mut s, &ml_league_home(), &c, 10), BotAction::DpadUp);
        assert!(s.wants_fresh_ocr());
        let mut frame = ml_home_focused();
        match invalid {
            "stale" => frame.evidence_stale = true,
            "black" => frame.mostly_black = true,
            "pixels" => frame.probes.has_pixels = false,
            _ => {
                frame = ml_league_home();
                frame.probes.has_pixels = true;
                frame.probes.league_go_match_focused = true;
            }
        }
        assert!(!s.step(&frame, &c).is_confirm(), "{invalid}");
    }
}

fn ml_difficulty() -> Observation {
    obs(vec![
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
fn ml_difficulty_verified() -> Observation {
    let mut frame = ml_difficulty();
    frame.probes.league_difficulty = v2_bot::probes::LeagueDifficultyProbe {
        rows: 127,
        checked: Some(0),
        focus: Some(v2_bot::probes::LeagueDifficultyFocus::Confirm),
    };
    frame
}

fn ml_match_start() -> Observation {
    obs(vec![w("球场", 0.50, 0.30), w("下一步", 0.50, 0.90)])
}

fn ml_inmatch() -> Observation {
    obs(vec![w("上半场", 0.10, 0.10), w("00:12", 0.20, 0.10)])
}

fn ml_fulltime() -> Observation {
    obs(vec![w("全场", 0.50, 0.10), w("下一步", 0.50, 0.90)])
}

/// 终场帧（引擎驱动用）：「下一步」落在 y=0.92，cy=0.94，
/// 在 PopupBrain 按钮带（cy ≤ 0.92）之外，引擎 tick 时不被弹窗脑抢走，
/// 终场记账与场景 Confirm 都能走到。
fn ft_clean() -> Observation {
    obs(vec![w("全场", 0.62, 0.074), w("下一步", 0.86, 0.92)])
}

fn ml_keymatch_dialog() -> Observation {
    obs(vec![
        w("关键比赛", 0.50, 0.40),
        w("OK", 0.50, 0.75),
        w("确认", 0.50, 0.70),
        w("取消", 0.30, 0.70),
    ])
}

fn post_match_map_obs() -> Observation {
    obs(vec![
        w("当前位置", 0.50, 0.50),
        w("下一步", 0.50, 0.80),
        w("总积分", 0.50, 0.40),
        w("3", 0.20, 0.30),
    ])
}

// ---------- MyLeague：完整对局 ----------

#[test]
fn my_league_full_match_two_rounds_then_stop_after_matches() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.stop_after_matches = 2;
    // 第 1 场：主菜单 → 联赛主页 → 难度页 → 开赛 → 比赛中 → 终场。
    assert_eq!(s.step(&ml_main_menu(), &c), BotAction::DpadDown);
    assert_eq!(pump(&mut s, &ml_main_menu(), &c, 10), BotAction::Confirm.with_wait(3000));
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::DpadLeft);
    assert_eq!(pump(&mut s, &ml_league_home(), &c, 9), BotAction::DpadUp);
    assert!(s.wants_fresh_ocr());
    assert_eq!(s.step(&ml_home_focused(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::Wait(500));
    assert_eq!(s.step(&ml_difficulty_verified(), &c), BotAction::Confirm.with_wait(1200));
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    s.on_match_ended(&c);
    assert!(!s.should_stop());
    // 第 2 场必须使用本场蓝勾与已高亮的确认键。
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::DpadLeft);
    assert_eq!(pump(&mut s, &ml_league_home(), &c, 9), BotAction::DpadUp);
    assert!(s.wants_fresh_ocr());
    assert_eq!(s.step(&ml_home_focused(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_difficulty_verified(), &c), BotAction::Confirm.with_wait(1200));
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    s.on_match_ended(&c);
    assert!(s.check_match_stop(2, 0, &c));
    assert!(s.should_stop());
}

#[test]
fn my_league_key_match_full_match_then_stop_after_key_matches() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.my_league.stop_after_key_matches = 1;
    // 关键比赛弹窗：只置位，不盲按 A（交给 MatchBrain 的 Up+A）。
    assert_eq!(s.step(&ml_keymatch_dialog(), &c), BotAction::Nothing);
    assert!(s.next_match_is_key());
    // 关键比赛尊重游戏内难度：难度页直接确认，不盲改选。
    assert_eq!(s.step(&ml_difficulty(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert!(s.next_match_is_key());
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    s.on_match_ended(&c);
    assert!(!s.next_match_is_key());
    assert!(s.check_match_stop(0, 1, &c));
    assert!(s.should_stop());
}

#[test]
fn my_league_post_match_map_intercepts_after_full_time() {
    let mut s = MyLeagueScenario::new();
    let mut c = cfg();
    c.post_match_activity.auto_advance_weekly_tasks = true;
    // 先打完一轮到终场。
    assert_eq!(s.step(&ml_main_menu(), &c), BotAction::DpadDown);
    assert_eq!(pump(&mut s, &ml_main_menu(), &c, 10), BotAction::Confirm.with_wait(3000));
    assert_eq!(s.step(&ml_league_home(), &c), BotAction::DpadLeft);
    assert_eq!(pump(&mut s, &ml_league_home(), &c, 9), BotAction::DpadUp);
    assert!(s.wants_fresh_ocr());
    assert_eq!(s.step(&ml_home_focused(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_difficulty_verified(), &c), BotAction::Confirm.with_wait(1200));
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    // 终场后落在赛后活动任务页：优先拦截，先按 Y 回当前位置，
    // 而不是直接回主页开赛。
    assert_eq!(
        s.step(&post_match_map_obs(), &c),
        BotAction::WaitAfter(Box::new(BotAction::PressY), 1500)
    );
}

// ---------- WeeklyEvent：完整对局 ----------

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

fn wk_settings() -> Observation {
    obs(vec![
        w("活动设置", 0.50, 0.10),
        w("赛事等级", 0.50, 0.30),
        w("传奇", 0.60, 0.36),
        w("自动控制", 0.50, 0.50),
        w("开", 0.60, 0.56),
        w("弹性自动控制", 0.50, 0.70),
        w("关", 0.60, 0.76),
    ])
}

fn wk_challenge_list() -> Observation {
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
fn weekly_intro_recovers_from_one_unread_button_without_sending_back() {
    use v2_bot::probes::WeeklyIntroFocus;

    let mut engine = BotEngine::new(cfg());
    engine.register(Box::new(WeeklyScenario::new()));
    assert!(engine.set_active("intlweekly"));
    assert_eq!(tick_pump(&mut engine, &wk_events_list(), 8), BotAction::Confirm);

    let mut incomplete = obs_d(
        vec![w("挑战活动", 0.06, 0.05), w("进入", 0.25, 0.74)],
        vec![det(2, 0.90, 0.25, 0.74)],
    );
    incomplete.probes.unlabelled_popup_button = true;
    assert!(matches!(engine.tick(&incomplete), BotAction::Wait(_)));

    let mut intro = wk_intro();
    intro.words.push(w("关闭", 0.85, 0.08));
    intro.probes.weekly_intro_focus = WeeklyIntroFocus::Enter;
    assert_eq!(engine.tick(&intro), BotAction::Confirm.with_wait(180));
    assert_eq!(engine.tick(&wk_challenge_list()), BotAction::Wait(800));
    let actions: Vec<_> = (0..7).map(|_| engine.tick(&wk_challenge_list())).collect();
    assert!(actions.iter().any(BotAction::is_confirm), "{actions:?}");
    assert!(!actions.iter().any(BotAction::is_back), "{actions:?}");
}

#[test]
fn weekly_full_match_two_rounds_then_stop_after_matches() {
    let mut s = WeeklyScenario::new();
    let mut c = cfg();
    c.weekly.stop_after_matches = 2;
    // 第 1 场：列表 → 介绍页 → 阵容挑战主页 → 开赛 → 比赛中 → 终场。
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::DpadDown);
    assert_eq!(pump(&mut s, &wk_events_list(), &c, 7), BotAction::Confirm);
    assert_eq!(s.step(&wk_intro(), &c), BotAction::Confirm.with_wait(180));
    assert_eq!(
        s.step(&wk_team_effort_home(false), &c),
        BotAction::Wait(600)
    );
    assert_eq!(
        s.step(&wk_team_effort_home(false), &c),
        BotAction::Wait(400)
    );
    assert_eq!(s.step(&wk_team_effort_home(false), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    // 赛后回活动主页：阶段仍是 LaunchReady（比赛帧 wk==None 时
    // `handle_launch_ready` 直接放行、从不切回 Flow），直接按 A 开第 2 场，
    // 不重新核验设置。
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Confirm);
    // 第 2 场。
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    assert!(s.check_match_stop(2, &c));
    assert!(s.should_stop());
}

#[test]
fn weekly_event_home_first_entry_checks_settings_then_launches() {
    // 半途续接：直接落在活动主页 → 复查主要奖励 → X 开设置 →
    // 三项全对 → B 回主页 → 开赛 → 比赛中 → 终场。
    let mut s = WeeklyScenario::new();
    let c = cfg();
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(600));
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::PressX);
    assert_eq!(s.step(&wk_settings(), &c), BotAction::Back);
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
}

#[test]
fn weekly_challenge_list_scan_enter_exhaust_retreat() {
    let mut s = WeeklyScenario::new();
    let c = cfg();
    // 列表页进挑战清单阶段。
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::Wait(800));
    // 逐卡进卡：卡 1（左卡，左×6 + A）、卡 2（右卡，左×6 + 右×1 + A）。
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::DpadLeft);
    assert_eq!(
        pump(&mut s, &wk_challenge_list(), &c, 6),
        BotAction::Confirm
    );
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(600));
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::DpadLeft);
    assert_eq!(
        pump(&mut s, &wk_challenge_list(), &c, 7),
        BotAction::Confirm
    );
    assert_eq!(s.step(&wk_event_home(), &c), BotAction::Wait(600));
    assert_eq!(s.step(&wk_challenge_list(), &c), BotAction::Wait(800));
    // 卡片绿勾确认完成，再向已知末卡右侧探查两次。
    let mut completed = wk_challenge_list();
    completed.probes.weekly_challenge_checks = [true, true];
    for _ in 0..2 {
        assert_eq!(s.step(&completed, &c), BotAction::DpadLeft);
        assert_eq!(pump(&mut s, &completed, &c, 8), BotAction::Wait(800));
    }
    assert_eq!(s.step(&completed, &c), BotAction::Back);
    // 回到活动列表：回 Flow 阶段，下一拍重新进卡选活动。
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&wk_events_list(), &c), BotAction::DpadDown);
}

// ---------- AiLadder：完整对局 ----------

fn al_hub() -> Observation {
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

fn al_category() -> Observation {
    obs(vec![
        w("对阵AI类别", 0.50, 0.10),
        w("联赛", 0.30, 0.50),
        w("杯赛", 0.60, 0.50),
    ])
}

fn al_division_home(division: &str) -> Observation {
    obs(vec![
        w("组别分布", 0.50, 0.10),
        w(division, 0.10, 0.10),
        w("前往比赛", 0.50, 0.40),
        w("赛程", 0.20, 0.60),
    ])
}

#[test]
fn ai_ladder_full_match_two_rounds_then_stop_after_matches() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_after_matches = 2;
    // 导航：比赛页扫格 → 类别选择 → 组别主页。
    assert_eq!(s.step(&al_hub(), &c), BotAction::Wait(500));
    assert_eq!(pump(&mut s, &al_hub(), &c, 6), BotAction::DpadLeft);
    assert_eq!(pump(&mut s, &al_hub(), &c, 2), BotAction::DpadRight);
    assert_eq!(s.step(&al_hub(), &c), BotAction::Confirm.with_wait(1500));
    assert_eq!(s.step(&al_category(), &c), BotAction::Wait(800));
    assert_eq!(s.step(&al_category(), &c), BotAction::DpadLeft);
    assert_eq!(s.step(&al_category(), &c), BotAction::DpadLeft);
    assert_eq!(s.step(&al_category(), &c), BotAction::Confirm);
    // 第 1 场：组别主页开赛 → 比赛中 → 终场。
    // 类别页按 A 后阶段已乐观切到 Home（`handle_category`），故首拍是
    // `handle_home` 的 Wait(800)，不是 Flow 阶段的 Wait(700)。
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Wait(800));
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Confirm);
    assert_eq!(s.last_division(), Some(8));
    assert_eq!(s.division(), "Division 8");
    assert_eq!(s.division_number(), 8);
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    // 第 2 场：回组别主页再开赛。
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Wait(700));
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    assert!(s.check_match_stop(2, &c));
    assert!(s.should_stop());
}

#[test]
fn ai_ladder_reaches_division_target_after_match_then_stops() {
    let mut s = AiLadderScenario::new();
    let mut c = cfg();
    c.ai_ladder.stop_at_division = 3;
    // 组别 8 开赛（未达目标，不停）。
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Wait(700));
    assert_eq!(s.step(&al_division_home("组别8"), &c), BotAction::Confirm);
    assert!(!s.should_stop());
    assert_eq!(s.step(&ml_match_start(), &c), BotAction::Confirm);
    assert_eq!(s.step(&ml_inmatch(), &c), BotAction::Nothing);
    assert_eq!(s.step(&ml_fulltime(), &c), BotAction::Confirm);
    // 赛后回到组别主页：已升到组别 3（≤ 目标 3）→ 停机。
    assert_eq!(s.step(&al_division_home("组别3"), &c), BotAction::Wait(700));
    assert_eq!(s.step(&al_division_home("组别3"), &c), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.last_division(), Some(3));
    assert_eq!(s.division(), "Division 3");
    assert_eq!(s.division_number(), 3);
}

/// O1：引擎的数值版组别与场景一致；旧链路宿主解析 `"Division 8"`
/// 展示串恒失败，`BotStatus.division` 恒为 0。
#[test]
fn engine_division_number_matches_scenario() {
    let mut engine = BotEngine::new(cfg());
    for s in all_scenarios() {
        engine.register(s);
    }
    assert_eq!(engine.division_number(), 0);
    assert!(engine.set_active("intlladder"));
    assert_eq!(engine.division_number(), 0);
    // 组别主页连泵：首拍 Flow 等待（`handle_flow`），随后 Home 侧解析组别；
    // 中间动作经引擎派发（PopupBrain/MatchBrain 可能介入）不硬钉，
    // 只断言有限拍内读出组别 8（旧链路这里恒为 0）。
    assert_eq!(
        engine.tick(&al_division_home("组别8")),
        BotAction::Wait(700)
    );
    let mut read = false;
    for _ in 0..5 {
        let _ = engine.tick(&al_division_home("组别8"));
        if engine.division_number() == 8 {
            read = true;
            break;
        }
    }
    assert!(read, "5 拍内应读出组别 8");
    assert_eq!(engine.division(), "Division 8");
}

// ---------- Stud：完整购买 / 培训 ----------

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

fn st_contract_detail() -> Observation {
    let mut o = obs(vec![w("商品详情", 0.50, 0.10), w("签下", 0.50, 0.70),
        w2("SS", 0.312, 0.205, 0.035, 0.033)]);
    o.probes.has_pixels = true;
    o
}

fn st_payment() -> Observation {
    let mut o = obs(vec![
        w("付款确认", 0.44, 0.33),
        w2("使用GP签下这名球员", 0.43, 0.44, 0.16, 0.02),
        w2("0", 0.50, 0.54, 0.02, 0.03),
        w2("取消", 0.48, 0.64, 0.04, 0.03),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_transaction_focus = Some(false);
    o
}

fn st_acquired() -> Observation {
    let mut o = obs(vec![
        w("获得球员", 0.42, 0.38),
        w("OK", 0.45, 0.60),
        w2("在我的球队球员查看新球员", 0.40, 0.49, 0.20, 0.03),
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
    let mut o = obs(vec![
        w("执行训练课", 0.43, 0.33),
        w2("将使用随机技巧代币", 0.30, 0.44, 0.24, 0.02),
        w2("×1", 0.50, 0.54, 0.02, 0.03),
        w2("取消", 0.48, 0.64, 0.04, 0.03),
    ]);
    o.probes.has_pixels = true;
    o.probes.stud_transaction_focus = Some(false);
    o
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

/// A synthetic integration observation reports the same-frame probe result;
/// actual public pixel fixtures separately verify how it is computed.
fn submit_stud_transaction(scene: &mut StudScenario, mut frame: Observation, c: &AppConfig) {
    assert_eq!(scene.step(&frame, c), BotAction::DpadUp.with_wait(500));
    assert_eq!(scene.step(&frame, c), BotAction::DpadUp.with_wait(500));
    frame.probes.stud_transaction_focus = None;
    assert_eq!(scene.step(&frame, c), BotAction::Wait(350));
    frame.probes.stud_transaction_focus = Some(true);
    assert_eq!(scene.step(&frame, c), BotAction::Confirm);
    // A remains blocked while the transaction is awaiting the actual result.
    assert_eq!(scene.step(&frame, c), BotAction::Wait(500));
}

#[test]
fn stud_entry_uses_the_fresh_c_bottom_row_for_buy_and_train() {
    let c = cfg();
    // Real menu label ordering and focus boxes are mirrored by this fixture:
    // top -> bottom match -> my team -> contract. Each movement needs fresh
    // evidence, not a fixed sequence or remembered destination.
    for (mut scene, training) in [(StudScenario::buy(), false), (StudScenario::train(), true)] {
        assert_stud_main_entry(&mut scene, &c, training);
    }
}

#[test]
fn stud_buy_two_outfield_full_run_then_stops() {
    let mut s = StudScenario::buy();
    let mut c = cfg();
    c.stud_training.buy_goalkeeper_count = 0;
    c.stud_training.buy_outfield_count = 2;
    assert_eq!(s.id(), "intlstudbuy");
    // 第 1 张：主菜单 → 合约主页 → 列表 → 排序 → 选第 2 张 → 详情 → 付款 → 获得 → 详情。
    assert_stud_main_entry(&mut s, &c, false);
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
    submit_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    assert_eq!(s.remaining(), (0, 1));
    // 第 2 张：回列表 → 再选第 2 张 → 同链买完 → 停机。
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Wait(600));
    assert_eq!(
        pump(&mut s, &st_contract_list(), &c, 4),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_contract_detail(), &c), BotAction::Confirm);
    submit_stud_transaction(&mut s, st_payment(), &c);
    assert_eq!(s.step(&st_acquired(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_post_acquire(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_contract_list(), &c), BotAction::Nothing);
    assert!(s.should_stop() && s.goal_completed());
    assert_eq!(s.remaining(), (0, 0));
}

#[test]
fn stud_train_two_skill_cards_full_run_then_stops() {
    let mut s = StudScenario::train();
    let mut c = cfg();
    c.stud_training.skill_card_count = 2;
    c.stud_training.train_goalkeepers = false;
    assert_eq!(s.id(), "intlstudtrain");
    // 主菜单 → 我的球队 → 球员列表 → X 开动作 → 筛选。
    assert_stud_main_entry(&mut s, &c, true);
    assert_eq!(s.step(&st_myteam_home(), &c), BotAction::Wait(300));
    assert_stud_submenu_entry(&mut s, &st_myteam_home(), &c);
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(300));
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::PressX);
    assert_eq!(pump(&mut s, &st_action_menu(), &c, 3), BotAction::Confirm);
    // Y 重设筛选 → 最佳位置 12 类 → 培育未完成 → 球员评价最后一档 → 完成。
    assert_eq!(s.step(&st_filter(), &c), BotAction::PressY);
    assert_eq!(s.step(&st_filter(), &c), BotAction::Wait(300));
    assert_eq!(pump(&mut s, &st_filter(), &c, 13), BotAction::Confirm);
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Wait(300));
    assert_eq!(
        pump(&mut s, &st_position_filter(), &c, 9),
        BotAction::DpadUp
    );
    assert_eq!(
        pump(&mut s, &st_position_filter(), &c, 24),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_position_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 19), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Wait(300));
    assert_eq!(
        pump(&mut s, &st_training_filter(), &c, 9),
        BotAction::DpadUp
    );
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_training_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 20), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Wait(300));
    assert_eq!(pump(&mut s, &st_rating_filter(), &c, 9), BotAction::DpadUp);
    assert_eq!(
        pump(&mut s, &st_rating_filter(), &c, 4),
        BotAction::DpadDown
    );
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_rating_filter(), &c), BotAction::Back);
    assert_eq!(pump(&mut s, &st_filter(), &c, 21), BotAction::Confirm);
    // 第 1 名球员：选人 → 技巧训练 → 选物品 → 执行 → 结果记录 → 回列表。
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(500));
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::PressX);
    assert_eq!(
        pump(&mut s, &st_player_actions(), &c, 12),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Confirm);
    assert_eq!(pump(&mut s, &st_skill_item(), &c, 3), BotAction::Confirm);
    submit_stud_transaction(&mut s, st_skill_confirm(), &c);
    assert_eq!(s.step(&st_skill_result(), &c), BotAction::Confirm);
    assert_eq!(s.skill_results().get("守门员低弹道凌空球"), Some(&1));
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Back);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::Back);
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Wait(800));
    // 第 2 名球员：同链再训一张（筛选只做一次），训完停机。
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Confirm);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::PressX);
    assert_eq!(
        pump(&mut s, &st_player_actions(), &c, 12),
        BotAction::Confirm
    );
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Confirm);
    assert_eq!(pump(&mut s, &st_skill_item(), &c, 3), BotAction::Confirm);
    submit_stud_transaction(&mut s, st_skill_confirm(), &c);
    assert_eq!(s.step(&st_skill_result(), &c), BotAction::Confirm);
    assert_eq!(s.skill_results().get("守门员低弹道凌空球"), Some(&2));
    assert_eq!(s.step(&st_skill_training(), &c), BotAction::Back);
    assert_eq!(s.step(&st_player_detail(), &c), BotAction::Back);
    assert_eq!(s.step(&st_squad_list(), &c), BotAction::Nothing);
    assert!(s.should_stop() && s.goal_completed());
    assert_eq!(s.trained_runs(), 2);
}

// ---------- 跨场景切换：周活动刷完 → 接力联赛 → 联赛打完一场 ----------

#[test]
fn weekly_handoff_switches_engine_to_league_and_league_finishes_match() {
    let mut cfg = cfg();
    cfg.weekly.after_complete_module = "intl".to_string();
    // 接力目标必须在注册表里且可接力。
    let intl = find_module("intl").expect("intl 应在注册表");
    assert!(intl.handoff_eligible);

    let mut engine = BotEngine::new(cfg.clone());
    for s in all_scenarios() {
        engine.register(s);
    }
    assert!(engine.set_active("intlweekly"));
    assert_eq!(engine.active_scenario_id(), Some("intlweekly"));

    // 周活动：4 个槽位逐个刷完（已完成 → 拉黑 → 回列表换下一个）。
    for slot in 0..4 {
        let n = 8 + slot as usize;
        assert_eq!(
            tick_pump(&mut engine, &wk_events_list(), n),
            BotAction::Confirm,
            "槽位 {slot} 进卡"
        );
        // 介绍页由周活动场景接管，不交给通用弹窗确认路径。
        assert_eq!(engine.tick(&wk_intro()), BotAction::Confirm.with_wait(180));
        assert_eq!(
            engine.tick(&wk_team_effort_home(true)),
            BotAction::Wait(600)
        );
        assert_eq!(engine.tick(&wk_team_effort_home(true)), BotAction::Back);
        assert_eq!(engine.tick(&wk_events_list()), BotAction::Wait(800));
    }
    // 4 槽全刷完：退列表 → 回主菜单 → 交出接力目标 intl。
    assert_eq!(engine.tick(&wk_events_list()), BotAction::Back);
    // 主菜单 tick：场景已置接力目标、本拍回 Nothing，但引擎随后落到
    // MatchBrain（主菜单导航回 DpadDown）；接力是否交出以
    // `poll_side_channels` 为准，不以本拍动作为准。
    let _ = engine.tick(&wk_main_menu());
    let out = engine.poll_side_channels();
    assert_eq!(out.handoff_switched.as_deref(), Some("intl"));
    assert_eq!(engine.active_scenario_id(), Some("intl"));
    assert!(!engine.is_stopped());
    assert!(!out.stop_requested);

    // 联赛（引擎已复位的新场景）：主菜单 → 联赛主页 → 难度页 → 开赛。
    assert_eq!(engine.tick(&ml_main_menu()), BotAction::DpadDown);
    assert_eq!(
        tick_pump(&mut engine, &ml_main_menu(), 10),
        BotAction::Confirm.with_wait(3000)
    );
    assert_eq!(engine.tick(&ml_league_home()), BotAction::DpadLeft);
    assert_eq!(
        tick_pump(&mut engine, &ml_league_home(), 9), BotAction::DpadUp
    );
    assert_eq!(
        engine.tick(&ml_home_focused()), BotAction::Confirm
    );
    assert_eq!(engine.tick(&ml_difficulty()), BotAction::Wait(500));
    assert_eq!(engine.tick(&ml_difficulty_verified()), BotAction::Confirm.with_wait(1200));
    // 开赛页由联赛场景接管；通用弹窗不得抢走这一拍。
    assert_eq!(engine.tick(&ml_match_start()), BotAction::Confirm);
    // 比赛中：引擎会话跟踪确认开赛。
    let _ = engine.tick(&ml_inmatch());
    assert!(engine.match_active());
    assert!(!engine.is_stopped());
    // 终场：会话关闭、记账 1 场、调场景 on_match_ended；引擎不停机。
    assert_eq!(engine.tick(&ft_clean()), BotAction::Confirm);
    assert!(!engine.match_active());
    assert_eq!(engine.matches_done(), 1);
    assert!(!engine.is_stopped());
}

#[path = "replay/hub_navigation.rs"]
mod hub_navigation_replay;
