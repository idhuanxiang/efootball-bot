//! PopupBrain + BotEngine 的离线测试（合成 Observation 夹具，不碰真机/手柄/捕获）。
//!
//! 对照 C# 单测（基线 main v1.2.3）：
//! - `PopupBrainTests`（30 个 `[Fact]`）：单键确认、双键高光挪格、
//!   单枚非推进键不盲按、替换弹窗、无按钮返回 None；
//! - `GpRewardPopupRealFrameTests`（1 个）、`PostMatchPopupRealFrameTests`（1 个）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use v2_bot::engine::{BotEngine, EngineError};
use v2_bot::popup_brain::{PopupBrain, ReconnectVerdict, ReconnectWatch, MULTI_BUTTON_WAIT_MS};
use v2_bot::scenarios::MyLeagueScenario;
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::AppConfig;
use v2_input::pad::buttons;
use v2_input::{PadReader, PadWriter};
use v2_vision::{load_image_bgra, Frame, Vision};

// ---- 夹具 ----

/// 造一个 OCR 词块：中心在 (cx, cy)，字高 0.04（按钮字高带内）。
fn word(text: &str, cx: f32, cy: f32) -> Word {
    Word {
        text: text.to_string(),
        x: cx - 0.025,
        y: cy - 0.02,
        w: 0.05,
        h: 0.04,
        score: 0.9,
    }
}

/// 造一个正文词块：字高 0.02（低于按钮字高下限，不会被当成按钮）。
fn body_word(text: &str, cx: f32, cy: f32) -> Word {
    Word {
        text: text.to_string(),
        x: cx - 0.05,
        y: cy - 0.01,
        w: 0.1,
        h: 0.02,
        score: 0.9,
    }
}

fn obs(words: Vec<Word>) -> Observation {
    Observation {
        words,
        ..Default::default()
    }
}

/// 单确认弹窗：2026-11-09 夜间事故帧的样子（「物品已送到收件箱 / OK」）。
fn single_ok_obs() -> Observation {
    obs(vec![
        body_word("物品已送到收件箱", 0.50, 0.55),
        word("OK", 0.50, 0.79),
    ])
}

/// 双按钮弹窗：确认在上、取消在下。
fn two_button_obs() -> Observation {
    obs(vec![word("确认", 0.50, 0.54), word("取消", 0.50, 0.72)])
}

/// 只读出「取消」的弹窗（疑似双按钮漏读推进词）。
fn cancel_only_obs() -> Observation {
    obs(vec![
        body_word("是否要购买此道具？", 0.50, 0.40),
        word("取消", 0.50, 0.72),
    ])
}

/// 替换物品确认弹窗：标题含「覆盖」+「取消」按钮。
fn replace_obs() -> Observation {
    obs(vec![
        body_word("要覆盖目前的物品吗？", 0.50, 0.40),
        word("覆盖", 0.50, 0.54),
        word("取消", 0.50, 0.72),
    ])
}

/// 掉线重连弹窗：标题「要重新连接吗？」+ 上取消 / 下重试。
fn reconnect_obs() -> Observation {
    obs(vec![
        body_word("要重新连接吗？", 0.50, 0.40),
        body_word("和实况足球进行通讯时发生未知错误。", 0.50, 0.50),
        word("取消", 0.50, 0.54),
        word("重试", 0.50, 0.72),
    ])
}

/// 比赛内画面：左上比分框时钟 + 队名缩写（真在踢，无任何回放/推进证据）。
/// 旧夹具只有一个「跳过比赛」词，那是桩 MatchBrain 的启发式认法；
/// 真实 C# Classify 里单凭横幅词认不出 InMatch（无比分框/草地/角区证据）。
fn in_match_obs() -> Observation {
    obs(vec![
        body_word("12:34", 0.15, 0.08),
        body_word("RMA", 0.08, 0.08),
        body_word("BAR", 0.30, 0.08),
    ])
}

/// 什么都没有的普通帧。
fn plain_obs() -> Observation {
    obs(vec![body_word("我的联赛", 0.30, 0.20)])
}

/// 测试用场景：每轮固定返回 `action`（`Nothing` 表示「本场景无事」）。
struct StubScenario {
    id: &'static str,
    action: BotAction,
    steps: usize,
}

impl StubScenario {
    fn new(id: &'static str, action: BotAction) -> Self {
        Self {
            id,
            action,
            steps: 0,
        }
    }
}

impl Scenario for StubScenario {
    fn id(&self) -> &'static str {
        self.id
    }

    fn reset(&mut self) {
        self.steps = 0;
    }

    fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
        self.steps += 1;
        self.action.clone()
    }
}

fn engine() -> BotEngine {
    BotEngine::new(AppConfig::default())
}

// ---- PopupBrain：单确认 / 多按钮 / 单枚非推进键 ----

#[test]
fn single_confirm_popup_confirms() {
    // 对照 C# PopupBrainTests.SingleButton_PressesConfirm。
    let mut brain = PopupBrain::new();
    let buttons = PopupBrain::find_buttons(&single_ok_obs());
    assert_eq!(buttons.len(), 1);
    assert!(buttons[0].is_confirm);
    assert_eq!(
        brain.decide(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
}

#[test]
fn single_cancel_only_never_confirms() {
    // 对照 C# PopupBrainTests.SingleNonConfirmButton_ReturnsNoneInsteadOfBlindConfirm。
    let mut brain = PopupBrain::new();
    let buttons = PopupBrain::find_buttons(&cancel_only_obs());
    assert_eq!(buttons.len(), 1);
    assert!(!buttons[0].is_confirm);
    assert_eq!(brain.decide(&cancel_only_obs()), BotAction::Nothing);
}

#[test]
fn multi_button_cancel_popup_never_confirms_and_escapes_on_streak() {
    // 多按钮含取消类词：绝不盲快跳。先等 3 轮，第 4 轮试一次上移，
    // 同弹窗仍在则第 5 轮按 A（B7：此前要等满 30 轮才 B，60 秒+ 才有动作）；
    // 无效则继续等，到 streak 30（第 31 轮）B 逃生，之后每 5 轮一次 B。
    let mut brain = PopupBrain::new();
    let o = two_button_obs();
    for round in 1..=3 {
        assert_eq!(
            brain.decide(&o),
            BotAction::Wait(MULTI_BUTTON_WAIT_MS),
            "第 {round} 轮应等待，不按键"
        );
    }
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250),
        "第 4 轮应试一次上移"
    );
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000),
        "第 5 轮同弹窗仍在，按 A"
    );
    for round in 6..=30 {
        assert_eq!(
            brain.decide(&o),
            BotAction::Wait(MULTI_BUTTON_WAIT_MS),
            "第 {round} 轮应等待，不按键"
        );
    }
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400),
        "第 31 轮应 B 逃生"
    );
    for _ in 0..4 {
        assert_eq!(brain.decide(&o), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    }
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2400),
        "第 36 轮应再次 B 逃生"
    );
    assert_eq!(brain.multi_streak(), 35);
}

#[test]
fn generic_two_button_dialog_must_observe_confirm_focus_after_move() {
    let mut brain = PopupBrain::new();
    let mut popup = two_button_obs();
    popup.popup_buttons = PopupBrain::find_buttons(&popup);
    popup.popup_buttons[0].luma = 70;
    popup.popup_buttons[1].luma = 240;
    let up = BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250);
    assert_eq!(brain.decide(&popup), up);
    assert_eq!(brain.decide(&popup), up); // Move did not register.
    assert_eq!(brain.decide(&popup), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    popup.popup_buttons[0].luma = 200;
    popup.popup_buttons[1].luma = 200;
    assert_eq!(brain.decide(&popup), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    popup.popup_buttons[0].luma = 240;
    popup.popup_buttons[1].luma = 70;
    assert_eq!(brain.decide(&popup), BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000));
}

#[test]
fn main_menu_clears_queued_text_only_popup_confirmation() {
    let mut engine = engine();
    let popup = two_button_obs();
    for _ in 0..3 {
        assert_eq!(engine.tick(&popup), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    }
    assert_eq!(engine.tick(&popup), BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250));
    let menu = Observation {
        detects: vec![v2_bot::Detect {
            c: 4, s: 0.9, x: 0.5, y: 0.5, w: 0.05, h: 0.05,
        }],
        ..Observation::default()
    };
    let _ = engine.tick(&menu);
    assert_eq!(engine.last_page_kind(), v2_bot::match_brain::PageKind::MainMenu);
    assert_eq!(engine.tick(&popup), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
}

#[test]
fn multi_button_popup_streak_resets_when_popup_goes_away() {
    let mut brain = PopupBrain::new();
    let o = two_button_obs();
    assert_eq!(brain.decide(&o), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    assert_eq!(brain.decide(&o), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    assert_eq!(brain.multi_streak(), 2);
    // 弹窗消失一轮 → 计数清零；再出现从 1 重新数。
    assert_eq!(brain.decide(&plain_obs()), BotAction::Nothing);
    assert_eq!(brain.multi_streak(), 0);
    assert_eq!(brain.decide(&o), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    assert_eq!(brain.multi_streak(), 1);
}

#[test]
fn all_confirm_buttons_confirm_directly() {
    // 多按钮但全是推进键（无取消类词）：没有按错的风险，直接 A。
    let mut brain = PopupBrain::new();
    let o = obs(vec![word("下一步", 0.50, 0.54), word("继续", 0.50, 0.72)]);
    assert_eq!(
        brain.decide(&o),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
}

#[test]
fn no_button_returns_nothing() {
    // 对照 C# PopupBrainTests.NoButton_ReturnsNone。
    let mut brain = PopupBrain::new();
    assert!(PopupBrain::find_buttons(&plain_obs()).is_empty());
    assert_eq!(brain.decide(&plain_obs()), BotAction::Nothing);
}

#[test]
fn replace_dialog_moves_up_then_confirms() {
    // 对照 C# PopupBrain 替换弹窗分支：上 ×1 再 A（两拍拆成连续两轮）。
    let mut brain = PopupBrain::new();
    let o = replace_obs();
    assert!(PopupBrain::is_replace_dialog(&o));
    assert_eq!(brain.decide(&o), BotAction::DpadUp);
    assert_eq!(brain.decide(&o), BotAction::Confirm);
}

#[test]
fn replace_dialog_needs_cancel_word() {
    // 只有「覆盖」说明文字、没有「取消」按钮时不是替换弹窗（防误判收紧闸）。
    let mut brain = PopupBrain::new();
    let o = obs(vec![body_word("覆盖范围：全部球员", 0.50, 0.40)]);
    assert!(!PopupBrain::is_replace_dialog(&o));
    assert_eq!(brain.decide(&o), BotAction::Nothing);
}

// ---- 掉线重连 ----

#[test]
fn reconnect_watch_text_evidence_acts_immediately() {
    let mut watch = ReconnectWatch::new();
    let (verdict, text) = watch.observe(&reconnect_obs());
    assert_eq!(verdict, ReconnectVerdict::Act);
    assert!(text);
    // 别的弹窗的字（「请选择参赛模式」）不认作掉线弹窗。
    let other = obs(vec![
        body_word("请选择参赛模式", 0.50, 0.40),
        word("单场比赛", 0.50, 0.54),
        word("取消", 0.50, 0.72),
    ]);
    let (verdict, _) = watch.observe(&other);
    assert_eq!(verdict, ReconnectVerdict::None);
    // 满屏字却没读出标题 + 重试：不是盖黑整屏的系统弹窗。
    let busy = obs(vec![
        body_word("活动期间", 0.30, 0.20),
        body_word("奖励", 0.40, 0.30),
        body_word("任务", 0.50, 0.40),
        body_word("排名", 0.60, 0.50),
        body_word("球员", 0.30, 0.60),
        body_word("商店", 0.40, 0.70),
        body_word("设置", 0.50, 0.80),
    ]);
    let (verdict, _) = watch.observe(&busy);
    assert_eq!(verdict, ReconnectVerdict::None);
}

fn with_popup_focus(mut obs: Observation, active: &str) -> Observation {
    obs.popup_buttons = PopupBrain::find_buttons(&obs);
    assert_eq!(obs.popup_buttons.len(), 2);
    for button in &mut obs.popup_buttons {
        let focused = button.label == active;
        button.luma = if focused { 145 } else { 240 };
        button.accent = if focused { 0.9 } else { 0.0 };
    }
    obs
}

#[test]
fn reconnect_only_confirms_when_retry_focus_is_verified() {
    let mut brain = PopupBrain::new();
    let unverified = reconnect_obs();
    let cancelled = with_popup_focus(reconnect_obs(), "取消");
    let retry = with_popup_focus(reconnect_obs(), "重试");
    assert!(PopupBrain::is_reconnect_dialog(&unverified));
    assert_eq!(brain.decide_reconnect(&unverified), BotAction::Wait(220));
    for _ in 0..3 {
        assert_eq!(brain.decide_reconnect(&cancelled), BotAction::DpadDown.with_wait(250));
    }
    let mut stale = retry.clone();
    stale.evidence_stale = true;
    assert_eq!(brain.decide_reconnect(&stale), BotAction::Wait(220));
    assert!(brain.decide_reconnect(&retry).is_confirm());
}

// ---- 引擎派发顺序 ----

#[test]
fn dispatch_popup_beats_scenario() {
    // 弹窗（单确认 OK）优先于场景：场景想按 DpadDown，引擎仍返回 Confirm。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::DpadDown)));
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
}

#[test]
fn dispatch_scenario_beats_match_brain_and_idle_tap() {
    // 无弹窗时当前场景先行：场景返回 PressX，引擎不再落到 MatchBrain/IdleTap。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::PressX)));
    assert_eq!(e.tick(&in_match_obs()), BotAction::PressX);
}

#[test]
fn dispatch_match_brain_falls_through_to_idle_tap_in_match() {
    // 场景无事（Nothing）+ 比赛内 → MatchBrain 返回 IdleTap（挂机节奏）。
    // 真实 MatchBrain 已合入：比赛内无事不是 Nothing，而是 IdleTap。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Nothing)));
    assert_eq!(e.tick(&in_match_obs()), BotAction::IdleTap);
    // 非比赛内：单个「我的联赛」词判 MatchHub 且焦点词命中 → MatchBrain 按 A。
    assert_eq!(
        e.tick(&plain_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2500)
    );
}

#[test]
fn dispatch_no_scenario_no_popup_in_match_is_idle_tap() {
    let mut e = engine();
    assert_eq!(e.tick(&in_match_obs()), BotAction::IdleTap);
    // 单个「我的联赛」词判 MatchHub 且焦点词命中 → MatchBrain 按 A。
    assert_eq!(
        e.tick(&plain_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2500)
    );
}

#[test]
fn dispatch_multi_button_popup_blocks_scenario() {
    // 多按钮取消类弹窗：引擎返回 Wait，不让场景的盲按落到取消键上。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Confirm)));
    assert_eq!(
        e.tick(&two_button_obs()),
        BotAction::Wait(MULTI_BUTTON_WAIT_MS)
    );
}

#[test]
fn dispatch_reconnect_beats_everything() {
    // 掉线重连弹窗优先于弹窗/场景：第一轮下移，第二轮 A。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Confirm)));
    assert_eq!(e.tick(&reconnect_obs()), BotAction::Wait(220));
    assert_eq!(e.tick(&with_popup_focus(reconnect_obs(), "取消")), BotAction::DpadDown.with_wait(250));
    assert!(e.tick(&with_popup_focus(reconnect_obs(), "重试")).is_confirm());
}

/// Key match modal with foreground controls and misleading background words.
fn key_match_dialog_obs() -> Observation {
    obs(vec![
        body_word("即将进行的是关键比赛", 0.50, 0.40),
        body_word("当前实力评分", 0.75, 0.25),
        body_word("前往比赛", 0.14, 0.22),
        body_word("比赛记录", 0.38, 0.22),
        word("0K", 0.50, 0.60),
        word("取消", 0.50, 0.70),
    ])
}

fn ladder_rating_notice_obs() -> Observation {
    obs(vec![
        // Real wording from the rating guard. Coordinates reconstructed;
        // do not claim this is a replay of the user's screenshot.
        body_word("当前实力评分", 0.71, 0.24),
        body_word("前往比赛", 0.15, 0.24),
        body_word("实力评分", 0.45, 0.44),
        body_word("保持不变", 0.55, 0.445),
        word("0K", 0.50, 0.69),
    ])
}

#[test]
fn ladder_rating_notice_foreground_owns_input_until_fresh_destination() {
    let mut e = engine();
    e.register(Box::new(MyLeagueScenario::new()));
    let notice = ladder_rating_notice_obs();
    assert_eq!(e.tick(&notice), BotAction::Wait(220));

    let mut unfocused = notice.clone();
    unfocused.popup_buttons = PopupBrain::find_buttons(&unfocused);
    assert_eq!(unfocused.popup_buttons.len(), 1);
    unfocused.popup_buttons[0].luma = 242;
    assert_eq!(e.tick(&unfocused), BotAction::Wait(220));

    let mut focused = unfocused.clone();
    focused.popup_buttons[0].accent = 0.9;
    let mut has_unread_sibling = focused.clone();
    has_unread_sibling.probes.unlabelled_popup_button = true;
    assert_eq!(e.tick(&has_unread_sibling), BotAction::Wait(220));
    let mut stale = focused.clone();
    stale.evidence_stale = true;
    assert!(!e.tick(&stale).is_confirm());
    assert_eq!(e.tick(&focused), BotAction::Confirm.with_wait(2000));
    for _ in 0..3 {
        assert_eq!(e.tick(&focused), BotAction::Wait(220));
    }

    // A temporary OCR miss exposes the exact AI background that would
    // otherwise cause the My League guide to press B. One miss isn't enough.
    let ladder = obs(vec![
        body_word("前往比赛", 0.15, 0.24),
        body_word("当前实力评分", 0.71, 0.24),
    ]);
    assert_eq!(e.tick(&ladder), BotAction::Wait(220));
    assert_eq!(e.tick(&focused), BotAction::Wait(220));

    let league = obs(vec![
        body_word("前往比赛", 0.14, 0.22),
        body_word("比赛记录", 0.38, 0.22),
        body_word("赛程表", 0.67, 0.24),
    ]);
    assert_eq!(e.tick(&league), BotAction::Wait(220));
    let resumed = e.tick(&league);
    assert_ne!(resumed, BotAction::Wait(220));
    assert!(!resumed.is_back());
}

#[test]
fn league_points_award_uses_one_fresh_bright_ok_not_key_match_navigation() {
    let mut e = engine();
    e.register(Box::new(MyLeagueScenario::new()));
    let mut reward = obs(vec![
        body_word("前往比赛", 0.15, 0.24),
        body_word("赛程表", 0.14, 0.36),
        body_word("收到我的联赛积分", 0.50, 0.46),
        body_word("详情", 0.50, 0.58),
        body_word("关键比赛:胜", 0.35, 0.64),
        word("OK", 0.50, 0.80),
    ]);
    reward.popup_buttons = PopupBrain::find_buttons(&reward);
    assert_eq!(reward.popup_buttons.len(), 1);
    reward.popup_buttons[0].luma = 160;
    assert_eq!(e.tick(&reward), BotAction::Wait(220));
    reward.popup_buttons[0].luma = 255;
    reward.probes.unlabelled_popup_button = true;
    assert_eq!(e.tick(&reward), BotAction::Wait(220));
    reward.probes.unlabelled_popup_button = false;
    let mut stale = reward.clone();
    stale.evidence_stale = true;
    assert!(!e.tick(&stale).is_confirm());
    assert_eq!(e.tick(&reward), BotAction::Confirm.with_wait(2000));
    assert_eq!(e.tick(&reward), BotAction::Wait(220));
    let destination = obs(vec![
        body_word("前往比赛", 0.15, 0.24),
        body_word("赛程表", 0.14, 0.36),
    ]);
    assert_eq!(e.tick(&destination), BotAction::Wait(220));
    assert_ne!(e.tick(&destination), BotAction::Wait(220));
}

#[test]
fn ladder_background_without_the_notice_still_uses_the_existing_guide() {
    let mut e = engine();
    e.register(Box::new(MyLeagueScenario::new()));
    let mut unrelated = obs(vec![
        body_word("前往比赛", 0.15, 0.24),
        body_word("当前实力评分", 0.71, 0.24),
        body_word("赛后奖励", 0.50, 0.44),
        word("OK", 0.50, 0.69),
    ]);
    unrelated.popup_buttons = PopupBrain::find_buttons(&unrelated);
    assert_eq!(unrelated.popup_buttons.len(), 1);
    unrelated.popup_buttons[0].accent = 0.9;
    unrelated.popup_buttons[0].luma = 145;
    assert!(e.tick(&unrelated).is_back());
}

/// 购买确认弹窗：标题 + 取消（焦点默认在取消）。
fn purchase_dialog_obs() -> Observation {
    obs(vec![
        body_word("使用物品", 0.50, 0.40),
        word("取消", 0.50, 0.72),
    ])
}

/// 比赛暂停菜单：跳过比赛 + 比赛回放（无「确认跳过」/「对局获胜」→ Back）。
fn match_pause_obs() -> Observation {
    obs(vec![
        body_word("跳过比赛", 0.50, 0.30),
        body_word("比赛回放", 0.50, 0.50),
    ])
}

/// 记录 `note_match_pause_back` 是否被引擎调过的桩场景。
struct PauseBackStub {
    noted: Arc<Mutex<bool>>,
}

impl Scenario for PauseBackStub {
    fn id(&self) -> &'static str {
        "pause-stub"
    }

    fn reset(&mut self) {}

    fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
        BotAction::Nothing
    }

    fn note_match_pause_back(&mut self) {
        *self.noted.lock().unwrap() = true;
    }
}

#[test]
fn key_match_never_lets_league_background_cancel_the_modal() {
    let mut e = engine();
    e.register(Box::new(MyLeagueScenario::new()));
    let cancel = with_popup_focus(key_match_dialog_obs(), "取消");
    let confirm = with_popup_focus(key_match_dialog_obs(), "ok");
    for _ in 0..3 {
        assert_eq!(e.tick(&cancel), BotAction::DpadUp.with_wait(250));
    }
    let mut missing_ok = key_match_dialog_obs();
    missing_ok.words.retain(|w| w.text != "0K");
    assert_eq!(e.tick(&missing_ok), BotAction::Wait(220));
    let mut unknown_focus = confirm.clone();
    for b in &mut unknown_focus.popup_buttons { b.accent = 0.0; b.luma = 235; }
    // Bright white alone is not proof on this light panel.
    assert_eq!(e.tick(&unknown_focus), BotAction::Wait(220));
    assert_eq!(e.tick(&confirm), BotAction::Confirm.with_wait(2500));
}

#[test]
fn dispatch_purchase_dialog_goes_to_match_brain_not_popup() {
    // B6：购买确认弹窗同款——焦点默认在取消，MatchBrain 先上移再 A。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Nothing)));
    assert_eq!(
        e.tick(&purchase_dialog_obs()),
        BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250)
    );
}

#[test]
fn dispatch_match_pause_back_marks_skip_blocked() {
    // B4：MyLeague 在暂停菜单回 Nothing，MatchBrain 回 Back，
    // 引擎把本场跳过封锁记到场景上（桩场景验证 trait 钩子确实被调）。
    let mut e = engine();
    e.register(Box::new(MyLeagueScenario::new()));
    assert_eq!(
        e.tick(&match_pause_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2600)
    );
    let noted = Arc::new(Mutex::new(false));
    let mut e2 = engine();
    e2.register(Box::new(PauseBackStub {
        noted: Arc::clone(&noted),
    }));
    assert_eq!(
        e2.tick(&match_pause_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Back), 2600)
    );
    assert!(*noted.lock().unwrap());
}

#[test]
fn execute_idle_tap_presses_a_once_then_throttles() {
    // B1：首次 IdleTap 真按一次 A（hold 130ms + gap 220ms ≈ 350ms）；
    // 紧接着再调，未到随机间隔（默认 1000~4000ms）立即返回不按键。
    // G18 抖动会让 hold/gap 在 130/220 上下浮动（对数正态 σ=0.32），
    // 时序断言须关掉拟人节奏才确定；抖动本身由 `human_pacer` 单测覆盖。
    let mut buf = [0u8; 104];
    let mut pad = PadWriter::new(&mut buf).expect("104 字节缓冲");
    pad.init(1);
    let mut c = AppConfig::default();
    c.timing.human_pacing_enabled = false;
    let mut e = engine();
    e.apply_hot_config(&c);
    let start = std::time::Instant::now();
    e.execute(BotAction::IdleTap, &mut pad);
    assert!(
        start.elapsed().as_millis() >= 350,
        "首次 IdleTap 应按一次 A（hold+gap）"
    );
    let start = std::time::Instant::now();
    e.execute(BotAction::IdleTap, &mut pad);
    assert!(
        start.elapsed().as_millis() < 100,
        "节流期内 IdleTap 应立即返回"
    );
    let reader = PadReader::new(&buf).expect("读侧接管");
    assert_eq!(reader.read_snapshot().unwrap().state().buttons, 0);
}

#[test]
fn execute_wait_is_interrupted_by_stop_flag() {
    // 跨 agent 接口：stop_flag 置位时，长等待（Wait 5000）应立即中断返回，
    // 且先发中性状态、不留半按。
    let flag = Arc::new(AtomicBool::new(false));
    let mut buf = [0u8; 104];
    let mut pad = PadWriter::new(&mut buf).expect("104 字节缓冲");
    pad.init(1);
    let mut e = engine();
    e.set_stop_flag(Arc::clone(&flag));
    flag.store(true, Ordering::SeqCst);
    let start = std::time::Instant::now();
    e.execute(BotAction::Wait(5000), &mut pad);
    assert!(
        start.elapsed().as_millis() < 500,
        "stop_flag 置位应立即中断等待"
    );
    let reader = PadReader::new(&buf).expect("读侧接管");
    assert_eq!(reader.read_snapshot().unwrap().state().buttons, 0);
}

#[test]
fn reset_session_clears_match_brain_streak() {
    // B10：reset_session 复位 MatchBrain（同页 streak 清零）。
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Nothing)));
    for _ in 0..5 {
        let _ = e.tick(&plain_obs());
    }
    assert_eq!(e.match_brain_screen_streak(), 4);
    e.reset_session();
    assert_eq!(e.match_brain_screen_streak(), 0);
}

// ---- 黑帧门控 ----

#[test]
fn black_frames_never_decide() {
    let mut e = engine();
    let mut o = single_ok_obs();
    o.mostly_black = true;
    assert_eq!(e.tick(&o), BotAction::Wait(350));
    assert_eq!(e.tick(&o), BotAction::Wait(350));
    assert_eq!(e.tick(&o), BotAction::Wait(1000));
    assert_eq!(e.black_frame_streak(), 3);
    // 恢复正常帧：streak 清零，决策恢复。
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
    assert_eq!(e.black_frame_streak(), 0);
}

// ---- 热键暂停 / 恢复 / 停止 ----

#[test]
fn hotkey_pause_resume_stop_state_machine() {
    use v2_input::MainPressOutcome;
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Nothing)));

    // 运行中按主热键（Ctrl+T）→ 暂停：tick 什么都不做。
    assert_eq!(e.on_main_hotkey(), MainPressOutcome::Pause);
    assert!(e.is_paused());
    assert_eq!(e.tick(&single_ok_obs()), BotAction::Nothing);

    // 恢复热键 → 恢复运行。
    assert!(e.on_resume_hotkey());
    assert!(!e.is_paused());
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );

    // 运行中按恢复热键无动作。
    assert!(!e.on_resume_hotkey());

    // 暂停中再按主热键 → 彻底停止（tick 恒为 Nothing，直到 reset_session）。
    assert_eq!(e.on_main_hotkey(), MainPressOutcome::Pause);
    assert_eq!(e.on_main_hotkey(), MainPressOutcome::Stop);
    assert!(e.is_stopped());
    assert_eq!(e.tick(&single_ok_obs()), BotAction::Nothing);

    // 复位后恢复运行。
    e.reset_session();
    assert!(!e.is_stopped());
    assert!(!e.is_paused());
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
}

#[test]
fn paused_step_once_runs_one_tick_then_pauses_again() {
    let mut e = engine();
    e.set_paused(true);
    assert_eq!(e.tick(&single_ok_obs()), BotAction::Nothing);
    e.request_step();
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
    assert!(e.is_paused(), "单步后应回到暂停");
    assert_eq!(e.tick(&single_ok_obs()), BotAction::Nothing);
    // 未暂停时 request_step 无效。
    e.set_paused(false);
    e.request_step();
    assert_eq!(
        e.tick(&single_ok_obs()),
        BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
    );
}

// ---- 执行：动作 → 手柄状态 ----

#[test]
fn action_to_pad_state_mapping() {
    use v2_bot::engine::BotEngine as E;
    assert_eq!(
        E::action_to_pad_state(BotAction::Confirm).buttons,
        buttons::A
    );
    assert_eq!(E::action_to_pad_state(BotAction::Back).buttons, buttons::B);
    assert_eq!(
        E::action_to_pad_state(BotAction::DpadUp).buttons,
        buttons::DPAD_UP
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::DpadDown).buttons,
        buttons::DPAD_DOWN
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::DpadLeft).buttons,
        buttons::DPAD_LEFT
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::DpadRight).buttons,
        buttons::DPAD_RIGHT
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::PressX).buttons,
        buttons::X
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::PressY).buttons,
        buttons::Y
    );
    assert_eq!(
        E::action_to_pad_state(BotAction::Start).buttons,
        buttons::START
    );
    // Wait / IdleTap / Nothing 不按键。
    assert_eq!(E::action_to_pad_state(BotAction::Wait(2000)).buttons, 0);
    assert_eq!(E::action_to_pad_state(BotAction::IdleTap).buttons, 0);
    assert_eq!(E::action_to_pad_state(BotAction::Nothing).buttons, 0);
}

#[test]
fn execute_publishes_press_then_releases() {
    // 执行 Confirm 后共享内存里应回到中性状态（按完即松，无残留半按），
    // 且按压耗时 ≥ tap_hold_ms（默认 130ms）。
    // G18 抖动会让 hold 在 130ms 上下浮动，时序断言须关掉拟人节奏才确定。
    let mut buf = [0u8; 104];
    let elapsed_ms = {
        let mut pad = PadWriter::new(&mut buf).expect("104 字节缓冲");
        pad.init(1);
        let mut c = AppConfig::default();
        c.timing.human_pacing_enabled = false;
        let mut e = engine();
        e.apply_hot_config(&c);
        let start = std::time::Instant::now();
        e.execute(BotAction::Confirm, &mut pad);
        start.elapsed().as_millis()
    };
    assert!(elapsed_ms >= 130, "应至少按住 tap_hold_ms");
    let reader = PadReader::new(&buf).expect("读侧接管");
    let snap = reader.read_snapshot().expect("应有快照");
    assert_eq!(snap.state().buttons, 0, "执行完应回到中性状态");
    assert!(snap.header_valid());
}

#[test]
fn execute_with_human_pacing_jitters_but_still_presses() {
    // G18：拟人节奏开启时，单次 Confirm 的 hold+gap 在 350ms 中值上下浮动
    // （对数正态 σ=0.32，下限 40+40=80ms），按完仍回中性状态、无残留半按。
    let mut buf = [0u8; 104];
    let elapsed_ms = {
        let mut pad = PadWriter::new(&mut buf).expect("104 字节缓冲");
        pad.init(1);
        let mut e = engine();
        let start = std::time::Instant::now();
        e.execute(BotAction::Confirm, &mut pad);
        start.elapsed().as_millis()
    };
    assert!(elapsed_ms >= 80, "抖动下限 40+40=80ms，实测 {elapsed_ms}ms");
    assert!(elapsed_ms < 2000, "抖动+犹豫上限，实测 {elapsed_ms}ms");
    let reader = PadReader::new(&buf).expect("读侧接管");
    let snap = reader.read_snapshot().expect("应有快照");
    assert_eq!(snap.state().buttons, 0, "执行完应回到中性状态");
}

#[test]
fn execute_wait_sleeps_without_pressing() {
    let mut buf = [0u8; 104];
    let elapsed_ms = {
        let mut pad = PadWriter::new(&mut buf).expect("104 字节缓冲");
        pad.init(1);
        let mut e = engine();
        let start = std::time::Instant::now();
        e.execute(BotAction::Wait(50), &mut pad);
        start.elapsed().as_millis()
    };
    assert!(elapsed_ms >= 50);
    let reader = PadReader::new(&buf).expect("读侧接管");
    assert_eq!(reader.read_snapshot().unwrap().state().buttons, 0);
}

// ---- 记账只在引擎里 ----

#[test]
fn match_bookkeeping_lives_only_in_engine() {
    let mut e = engine();
    e.register(Box::new(StubScenario::new("stub", BotAction::Confirm)));
    // 场景跑了几轮，计数纹丝不动（场景没有改计数的接口）。
    for _ in 0..3 {
        assert_eq!(
            e.tick(&single_ok_obs()),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 2000)
        );
    }
    assert_eq!(e.matches_done(), 0);
    assert_eq!(e.key_matches(), 0);
    assert_eq!(e.skipped_matches(), 0);
    // 只有引擎的记账入口能改计数。
    e.note_match_done(false);
    e.note_match_done(true);
    e.note_match_skipped();
    assert_eq!(e.matches_done(), 2);
    assert_eq!(e.key_matches(), 1);
    assert_eq!(e.skipped_matches(), 1);
}

#[test]
fn scenario_switch_resets_and_selects_by_id() {
    let mut e = engine();
    e.register(Box::new(StubScenario::new("a", BotAction::PressX)));
    e.register(Box::new(StubScenario::new("b", BotAction::PressY)));
    assert_eq!(e.active_scenario_id(), Some("a"));
    assert_eq!(e.tick(&plain_obs()), BotAction::PressX);
    assert!(e.set_active("b"));
    assert_eq!(e.active_scenario_id(), Some("b"));
    assert_eq!(e.tick(&plain_obs()), BotAction::PressY);
    assert!(!e.set_active("no-such-scenario"));
    assert_eq!(e.active_scenario_id(), Some("b"));
}

// ---- Linux 捕获不可用：明确报错 ----
// 这是 Linux 专属断言：Windows 上 `open_capturer(0)` 会真的打开整屏 DXGI，
// 不加这个门在 Windows 跑全量必红（真机验证时踩到）。
#[cfg(not(target_os = "windows"))]
#[test]
fn open_capturer_on_linux_reports_capture_unavailable() {
    let e = engine();
    match e.open_capturer(0) {
        Err(EngineError::CaptureUnavailable(msg)) => {
            // 默认配置是 WGC，但 hwnd=0 时引擎走 "auto"（无句柄即 DXGI 整屏兜底），
            // 所以报错里出现的是 auto——f2829e2 合入后这里曾只认 wgc/dxgi，
            // 一直是红的（HEAD 上复现过）。后端名只要三者其一即算报明了。
            assert!(
                msg.contains("auto") || msg.contains("wgc") || msg.contains("dxgi"),
                "错误信息应报明后端名，实际：{msg}"
            );
        }
        Err(other) => panic!("Linux 上应返回 CaptureUnavailable，实际：{other}"),
        Ok(_) => panic!("Linux 上应返回 CaptureUnavailable，实际却打开了捕获器"),
    }
}

#[test]
fn load_vision_with_missing_models_dir_reports_vision_missing() {
    // 并行任务改了 `Vision::from_models_dir` 的降级口径（C8：YOLO 与 OCR
    // 皆无时返回 `Err`，不再装出一个双空 Vision）；缺模型目录现为
    // `VisionMissing`，由宿主在启动时处理。
    match BotEngine::load_vision(std::path::Path::new("/tmp/no-such-models-dir"), "cpu") {
        Err(EngineError::VisionMissing(_)) => {}
        Ok(v) => panic!(
            "缺模型目录应报错，实际装配成功：yolo={:?} ocr={:?}",
            v.yolo.is_some(),
            v.has_ocr()
        ),
        Err(other) => panic!("缺模型目录应返回 VisionMissing，实际：{other}"),
    }
}

#[test]
fn load_vision_with_corrupt_model_reports_vision_missing() {
    // 损坏的 onnx 文件：会话建不出，应返回 VisionMissing。
    let dir = std::env::temp_dir().join("v2-bot-corrupt-models");
    let yolo_dir = dir.join("yolo");
    std::fs::create_dir_all(&yolo_dir).expect("建临时目录");
    std::fs::write(yolo_dir.join("yolo26n.onnx"), b"not an onnx model").expect("写损坏模型");
    match BotEngine::load_vision(&dir, "cpu") {
        Err(EngineError::VisionMissing(_)) => {}
        Err(other) => panic!("损坏模型应返回 VisionMissing，实际：{other}"),
        Ok(_) => panic!("损坏模型应返回 VisionMissing，实际却装配成功"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 真实推理冒烟（ignored：需模型 + ORT dylib，手动跑）----

/// 离线真实推理：用仓库模型 + 一张实机帧跑 OCR/YOLO，验证
/// `BotEngine::observe` 的装配链路（`cargo test --release -p v2-bot
/// -- --ignored`，并设置 `ORT_DYLIB_PATH=$HOME/.cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so`）。
#[test]
#[ignore]
fn offline_real_frame_smoke() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = manifest.join("../../..");
    let models = repo.join("src/EfootballBot/models");
    assert!(models.join("yolo/yolo26n.onnx").exists(), "模型缺失");
    let frame_path = repo.join("tests/EfootballBot.Tests/TestData/difficulty_1.png");
    assert!(frame_path.exists(), "实机帧缺失");
    let (bgra, w, h) = load_image_bgra(&frame_path).expect("读图");
    let frame = Frame {
        w,
        h,
        stride: w * 4,
        bgra,
        dbg: String::new(),
    };
    let mut vision = Vision::from_models_dir(
        &models,
        v2_vision::Ep::Cpu,
        v2_vision::VisionOptions::default(),
    )
    .expect("装配 Vision");
    let mut e = engine();
    let obs = e.observe(&frame, &mut vision).expect("observe");
    assert!(!obs.words.is_empty(), "OCR 应读出词块");
    assert_eq!((obs.width, obs.height), (w, h));
    assert!(!obs.mostly_black);
    // 同一帧立即再 observe：OCR 间隔内复用上次结果，不应重复推理报错。
    let obs2 = e.observe(&frame, &mut vision).expect("observe again");
    assert_eq!(obs2.words.len(), obs.words.len());
}

#[test]
fn real_popup_frames_use_current_focus_for_both_ocr_tiers() {
    use std::path::Path;
    use v2_core::config::OcrModelTier;
    use v2_vision::{Ep, VisionOptions};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &root.join("src/EfootballBot/models"),
            Ep::Cpu,
            VisionOptions { tier, ..Default::default() },
        ).unwrap();
        for (file, expected) in [
            ("keymatch_dialog.png", BotAction::DpadUp.with_wait(250)),
            ("keymatch_p2.png", BotAction::Confirm.with_wait(2500)),
            ("keymatch_p3.png", BotAction::DpadUp.with_wait(250)),
            ("cnmatch/cn_reconnect_popup_20261120.png", BotAction::DpadDown.with_wait(250)),
        ] {
            let (bgra, w, h) = load_image_bgra(
                &root.join("tests/EfootballBot.Tests/TestData").join(file),
            ).expect(file);
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let mut e = engine();
            e.register(Box::new(MyLeagueScenario::new()));
            let obs = e.observe(&frame, &mut vision).expect(file);
            assert_eq!(e.tick(&obs), expected, "{tier:?} {file}: {:?}", obs.popup_buttons);
        }
    }
}
