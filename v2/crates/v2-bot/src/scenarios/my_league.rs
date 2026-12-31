//! 我的联赛场景（`intl`）。
//!
//! 对应 C# `Scenarios/MyLeague/MyLeagueScenario.cs` + `MyLeagueBrain.cs`
//!（参考基线 main v1.2.3）。状态机：
//!
//! ```text
//! 主菜单 → 比赛页（磁贴定位「我的联赛」）→ 联赛主页
//!   → [道具核验/购买] → [满级换人巡检] → 前往比赛 → 难度页 → 开赛
//!   → 比赛中（OnlyKeyMatches 跳过判定）→ 终场/结算 → 回主页循环
//! ```
//!
//! 移植口径与缺口：
//! - 界面分类用共享的 [`crate::scenarios::classify_menu`]（OCR+YOLO 子集；
//!   像素探针——焦点白框、蓝勾、磁贴亮度、角区/草地——不在 `Observation`
//!   里，故磁贴焦点改用 OCR 槽位定位、难度蓝勾恒按「未检出」走盲改选）；
//! - 经验道具核验等待切页后的新画面，无法确认时由物品列表核对目标行；
//! - 比赛内挂机节奏与场次记账只走引擎：本场景在比赛中只返回
//!   `IdleTap`，停止场次由引擎调 [`MyLeagueScenario::check_match_stop`]
//!   判定；
//! - 满级换人巡检本体（G15②）：`crate::swap_controller::SwapController`
//!   逐拍移植 C# `MaxLevelSwapController`（11 人巡检、能力点分配、后备换入、
//!   排序/筛选只做一次、卡住逃生、700 轮保险丝）；像素探针与界面判定见
//!   `crate::probes::SwapProbes` / `crate::max_level::classify_swap_screen`。
//!   巡检激活期间引擎级弹窗大脑让路（`suppress_popup_brain`），逐人日志
//!   经 `Scenario::take_pending_logs` 交给宿主；满级计数经
//!   `take_maxed_delta` 交给引擎 `maxed_count`。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use v2_core::AppConfig;

use crate::home_guide::ReturnToHomeGuide;
use crate::post_match::PostMatchActivityController;
use crate::scenarios::ai_ladder::{classify_ai_ladder, AlScreen};
use crate::scenarios::{
    classify_menu, cx, cy, has_ok_button, norm, word_contains,
    MenuScreen, Seq, DIFFICULTIES,
};
use crate::swap_controller::SwapController;
use crate::{BotAction, Observation, Scenario};

/// Layout is a fallback for ordinary pre-match navigation, not a popup decision.
fn can_use_pre_match_layout(obs: &Observation, screen: MenuScreen) -> bool {
    matches!(screen, MenuScreen::Unknown | MenuScreen::HasConfirm)
        && !obs.evidence_stale
        && !obs.mostly_black
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && !crate::match_brain::has_live_match_hud(obs)
        && !crate::match_brain::has_ok_button(obs)
        && !obs.contains_any(&["取消", "关闭", "付款"])
}

/// Only used in the transition immediately after a confirmed difficulty.
fn league_stadium_after_difficulty(obs: &Observation, screen: MenuScreen) -> bool {
    can_use_pre_match_layout(obs, screen)
        && obs.probes.has_pixels
        && obs.probes.blue_advance_button
        && !crate::match_brain::is_game_settings_dialog(obs)
        && !obs.contains_any(&["选择赛事等级", "比赛回放", "比赛数据", "本场最佳"])
        && {
            let settings = obs.words.iter().any(|w| cy(w) > 0.84 && (0.23..=0.50).contains(&cx(w))
                && word_contains(w, "设置"));
            let partial_next = obs.words.iter().any(|w| cy(w) > 0.84 && cx(w) >= 0.78
                && (norm(&w.text).starts_with('下') || norm(&w.text) == "步"));
            // When both small labels disappear, require the three aligned
            // team/team/venue rows as well as the complete footer layout.
            let mut title_rows = [false; 3];
            for w in &obs.words {
                if !(0.20..0.33).contains(&w.x) || w.w < 0.065
                    || w.text.chars().filter(|c| c.is_alphabetic()).count() < 4
                {
                    continue;
                }
                for (i, (top, bottom)) in [(0.065, 0.123), (0.135, 0.194), (0.207, 0.260)].into_iter().enumerate() {
                    title_rows[i] |= (top..bottom).contains(&cy(w));
                }
            }
            (settings && partial_next)
                || (obs.probes.pre_match_stadium_layout
                    && (settings || partial_next || title_rows.into_iter().all(|seen| seen)))
        }
}

/// Backup for the pre-match starting XI, not the separate formation editor.
fn league_roster_before_kickoff(obs: &Observation, screen: MenuScreen) -> bool {
    obs.probes.pre_match_roster_layout
        && can_use_pre_match_layout(obs, screen)
        && !obs.contains_any(&["整体实力", "赛程表", "活动设置", "购买"])
        && obs.words.iter().any(|w| {
            (cx(w) < 0.28 && (0.10..0.24).contains(&cy(w)) && word_contains(w, "首发阵容"))
                || ((0.36..0.65).contains(&cx(w)) && cy(w) > 0.85 && word_contains(w, "比赛计划"))
        })
}

mod difficulty;
mod items;
mod points_entry;
use points_entry::PointsEntry;

pub use difficulty::{difficulty_leg_plan, respect_game_difficulty};
pub use items::{expected_item_row, is_owned, sort_by_item_row, MlItemKind, MlItemTarget};
use items::{HomePurchaseEntry, ItemAim, PanelReview, PurchasePhase};
#[cfg(test)]
use items::{ItemSkipReason, ItemStep};

pub use crate::screen_predicates::{has_ai_ladder_evidence, looks_like_league_home};

/// 本场是否「可以确定是普通比赛」（纯函数，可单测，C# `IsNormalMatchForSkip` 原样移植）。
///
/// 代价不对称——把关键比赛误弃（丢额外积分/经验、可能影响赛程奖励）
/// 远比多打一场普通比赛严重，所以任何一项关键比赛证据都否决跳过：
/// ① 上一场关键比赛弹窗/主页预告置位的 `next_match_is_key`；
/// ② 当前帧 OCR 出现「关键比赛」/「重要比赛」。
/// 当前画面是不是周活动（活动板块）的页面——只用于识别「别家残留页」。
///
/// 两个判据取并集：周活动自己的分类认得出，或出现只有活动页才有的两组词
/// （顶部「对阵AI/对阵玩家」页签 + 活动卡名）。真正的主菜单与我的联赛主页
/// 都不会同时出现这两组词，所以不会把自家页面错踢回主页。
///
/// 为什么必须单独判：共享分类里「前往比赛」既属于我的联赛主页，也属于周活动
/// 主页与天梯类别页。用户实机在周活动页切到我的联赛时，画面被判成
/// `LeaguePage`——引导把它当「本模块页」直接放行，于是永远不去 B 退回。
#[must_use]
pub fn is_weekly_residual(obs: &Observation) -> bool {
    if crate::match_brain::has_main_menu_top_bar(obs) {
        return false;
    }
    // 周活动自己的分类命中也算，但只认「周活动独有」那些页——比赛历史页、
    // 选球队/选地区、球队确认、阵容编辑这些是所有模块共用的开赛流程页，
    // 当成残留页按 B 会把本模块自己的开赛流程打断（见 `is_weekly_only`）。
    // 同时排除无周活动页签的通用难度页与纯页脚通知弹窗。
    let wk = crate::scenarios::weekly::classify_weekly(obs);
    if crate::scenarios::weekly::is_weekly_only(wk) {
        let my_league_difficulty = wk == crate::scenarios::weekly::WkScreen::EventDifficulty
            && !obs.probes.weekly_difficulty_layout
            && !obs.contains_any(&["对阵AI", "对阵玩家"]);
        let generic_footer_notice = wk == crate::scenarios::weekly::WkScreen::EntryPopup
            && !obs.contains_any(&["对阵AI", "对阵玩家", "专用比赛计划", "活动积分", "主要奖励", "挑战清单"]);
        if !my_league_difficulty && !generic_footer_notice {
            return true;
        }
    }
    // 复用共享决策那份词表（C# `MatchBrain.HasWeeklyEvidence`）：
    // 「对阵AI」单独出现即算（排除「对阵AI类别」），「赛事等级 / Team Effort /
    // 巡回活动 / 结束倒数」同理各自成立。原来这里要求「页签词 且 活动卡词」同时
    // 命中，OCR 少读一个词就整条失效——用户实机停在活动页启动天梯，页签读到了、
    // 卡名读残一字，于是被当成“不是残留页”，一路按 A 不动。
    crate::match_brain::has_weekly_evidence(obs)
}

#[must_use]
pub fn is_normal_match_for_skip(next_match_is_key: bool, obs: &Observation) -> bool {
    !next_match_is_key && !obs.contains_joined("关键比赛") && !obs.contains_joined("重要比赛")
}


/// 我的联赛场景。
pub struct MyLeagueScenario {
    /// 场景 id（`"intl"`；`swap_test()` 造的是 `"intlswaptest"`，G36）。
    mode_id: &'static str,
    seq: Seq,
    phase: PurchasePhase,
    nav_attempts: i32,
    points_entry: PointsEntry,
    home_purchase_entry: HomePurchaseEntry,
    attempted_items: HashSet<MlItemTarget>,
    unverified_items: HashSet<MlItemTarget>,
    /// Per-item one-shot plan; final A still requires current row evidence.
    item_aim: ItemAim,
    item_miss: bool,
    /// 本轮尝试定位的目标；仅返回列表不能证明购买成功。
    pending_target: Option<MlItemTarget>,
    item_dialog_deadline: Option<Instant>,
    purchase_satisfied: bool,
    insufficient_points: bool,
    verify_retries: i32,
    hub_scan_moves: i32,
    hub_scroll_moves: u32,
    hub_focus_waits: u32,
    hub_force_right: bool,
    hub_wrong_entries: i32,
    entered_from_hub: bool,
    entry_verify_rounds: u8,
    entry_loading_rounds: i32,
    entry_dialog_advances: i32,
    wrong_card_backs: i32,
    next_match_is_key: bool,
    key_match_announced: bool,
    go_match_attempts: i32,
    home_label_misses: u8,
    difficulty_confirm_round: i32,
    difficulty_safe_attempts: u8,
    /// 难度确认后核验下一页的墙钟截止：快机核验成功即提前退出，
    /// 慢机（30 帧老电脑）页面转换慢，给足等待而不是按次数判死。
    difficulty_launch_deadline: Option<Instant>,
    difficulty_last_probe: Option<crate::probes::LeagueDifficultyProbe>,
    difficulty_same_reads: u8,
    key_rows_pending: bool,
    swap_queued: bool,
    /// 赛后活动任务页状态机（G06：三场景 step 开头优先拦截）。
    pm: PostMatchActivityController,
    /// 启动引导（G07：停在别的模块页时 B 收敛回主菜单/比赛页）。
    guide: ReturnToHomeGuide,
    panel: PanelReview,
    /// 未开启经验加成时沿用原有的可选道具切换次数。
    panel_switch_attempts: u32,
    /// 本轮巡检检出过满级球员（控制器 `maxed_count() > 0` 时置位）。
    swap_maxed_seen: bool,
    matches_since_swap: i32,
    swap_active: bool,
    swap_test_only: bool,
    swap_seen: bool,
    /// 满级换人 11 人巡逻控制器（G15②；`swap_active` 为真时独占流程）。
    swap_controller: SwapController,
    skip_count: i32,
    skip_fail_streak: i32,
    skip_requested_for_this_match: bool,
    skip_blocked_this_match: bool,
    skip_disabled_logged: bool,
    skip_countdown_logged: bool,
    restart_requested: bool,
    in_match_since: Option<Instant>,
    last_screen: MenuScreen,
    streak: i32,
    stop_requested: bool,
    /// 请求停机时记下的原因（人话，引擎停机瞬间取走写日志/前端）。
    stop_reason: Option<String>,
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<MenuScreen>,
    /// 测试钩子：覆盖跳过倒计时（C# 下限 60s，单测用 0 立即触发）。
    skip_delay_override_secs: Option<u64>,
    /// 连续认不出界面的轮数（C# `_unknownStreak`）：到阈值时把 OCR 原文打进日志，
    /// 否则「识别不出来」只能靠猜。
    unknown_streak: u32,
    /// 上次输出「认不出界面」诊断的时刻（C# `_lastUnknownDumpAt`，120s 节流）。
    unknown_logged_at: Option<Instant>,
    /// 场景自定义日志行（经 `Scenario::take_pending_logs` 交给宿主入环）。
    logs: Vec<String>,
    /// 上一次写进日志的界面（「界面变化」诊断日志用）。
    logged_screen: Option<MenuScreen>,
    /// 上次界面日志的时间（同界面每 15s 补一条，长时间挂机也能看出卡在哪）。
    screen_log_at: Instant,
    /// 最近一次见到赛前页（`MatchStartPage`）的时刻，用于放行开赛前无文字过场跳过。
    last_match_start_at: Option<Instant>,
}

/// 本次运行最多跳过几场普通比赛后自动停用该功能（C# `MaxSkipRetriesPerRun = 30`）。
pub const MAX_SKIP_RETRIES_PER_RUN: i32 = 30;

/// 比赛页最多右移几格再放弃（C# `MaxHubScanSteps = 6`）。
pub const MAX_HUB_SCAN_STEPS: i32 = 6;
const MAX_HUB_FOCUS_WAITS: u32 = 3;
const MAX_HUB_SCROLL_MOVES: u32 = 8;
const HUB_SCROLL_SETTLE_MS: u64 = 450;
const HUB_SCAN_SETTLE_MS: u64 = 750;
const HUB_CONFIRM_SETTLE_MS: u64 = 1500;

/// 连续进错卡上限（C# `HubWrongEntryLimit = 6`）。
pub const HUB_WRONG_ENTRY_LIMIT: i32 = 6;

const PANEL_SETTLE: Duration = Duration::from_millis(700);


impl MyLeagueScenario {
    /// 新建（正常挂机模式）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            mode_id: "intl",
            seq: Seq::new(),
            phase: PurchasePhase::Idle,
            nav_attempts: 0,
            points_entry: PointsEntry::default(),
            home_purchase_entry: HomePurchaseEntry::default(),
            attempted_items: HashSet::new(),
            unverified_items: HashSet::new(),
            item_aim: ItemAim::default(),
            item_miss: false,
            pending_target: None,
            item_dialog_deadline: None,
            purchase_satisfied: false,
            insufficient_points: false,
            verify_retries: 0,
            hub_scan_moves: 0,
            hub_scroll_moves: 0,
            hub_focus_waits: 0,
            hub_force_right: false,
            hub_wrong_entries: 0,
            entered_from_hub: false,
            entry_verify_rounds: 0,
            entry_loading_rounds: 0,
            entry_dialog_advances: 0,
            wrong_card_backs: 0,
            next_match_is_key: false,
            key_match_announced: false,
            go_match_attempts: 0,
            home_label_misses: 0,
            difficulty_confirm_round: 0,
            difficulty_safe_attempts: 0,
            difficulty_launch_deadline: None,
            difficulty_last_probe: None,
            difficulty_same_reads: 0,
            key_rows_pending: false,
            swap_queued: false,
            pm: PostMatchActivityController::new(),
            guide: ReturnToHomeGuide::new(),
            panel: PanelReview::default(),
            panel_switch_attempts: 0,
            swap_maxed_seen: false,
            matches_since_swap: 0,
            swap_active: false,
            swap_test_only: false,
            swap_seen: false,
            swap_controller: SwapController::new(),
            skip_count: 0,
            skip_fail_streak: 0,
            skip_requested_for_this_match: false,
            skip_blocked_this_match: false,
            skip_disabled_logged: false,
            skip_countdown_logged: false,
            restart_requested: false,
            in_match_since: None,
            last_screen: MenuScreen::Unknown,
            streak: 0,
            stop_requested: false,
            stop_reason: None,
            seq_screen: None,
            skip_delay_override_secs: None,
            unknown_streak: 0,
            unknown_logged_at: None,
            logs: Vec::new(),
            logged_screen: None,
            screen_log_at: Instant::now(),
            last_match_start_at: None,
        }
    }

    /// 换人测试模式：启动即排队一次巡检，巡检结束自动停止
    ///（C# `swapTestOnly`，对应 `intlswaptest` 的工厂参数）。
    #[must_use]
    pub fn swap_test() -> Self {
        let mut s = Self::new();
        s.mode_id = "intlswaptest";
        s.swap_test_only = true;
        s.swap_queued = true;
        s
    }

    /// 是否应停止挂机（引擎每轮后读）。
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested || (self.swap_test_only && self.swap_seen && !self.swap_active)
    }

    /// 停机原因（人话）。`None` = 没有需要解释的原因。
    #[must_use]
    pub fn stop_reason(&self) -> Option<String> {
        self.stop_reason.clone()
    }

    /// 是否已请求重启游戏（跳过普通比赛）。引擎读到后执行重启。
    #[must_use]
    pub fn restart_requested(&self) -> bool {
        self.restart_requested
    }

    /// 取走重启请求（消费一次）。
    pub fn take_restart_request(&mut self) -> bool {
        let r = self.restart_requested;
        self.restart_requested = false;
        r
    }

    /// 本次运行已跳过普通比赛场次。
    #[must_use]
    pub fn skip_count(&self) -> i32 {
        self.skip_count
    }

    /// 下一场是否为关键比赛（预告弹窗/主页预告已置位）。
    #[must_use]
    pub fn next_match_is_key(&self) -> bool {
        self.next_match_is_key
    }

    /// 本轮巡检是否检出过满级球员。
    #[must_use]
    pub fn swap_maxed_seen(&self) -> bool {
        self.swap_maxed_seen
    }

    /// 测试钩子：把跳过倒计时写死为指定秒数（`Some(0)` 立即触发）。
    pub fn set_skip_delay_override_secs(&mut self, secs: Option<u64>) {
        self.skip_delay_override_secs = secs;
    }

    /// 测试钩子：把「进入比赛」时刻拨到 `secs_ago` 秒前。
    pub fn force_in_match_since_secs_ago(&mut self, secs_ago: u64) {
        self.in_match_since = Some(Instant::now() - Duration::from_secs(secs_ago));
    }

    /// 暂停菜单是否已确认本场无法跳过（引擎按此值同步 MatchBrain 的
    /// `allow_match_skip`，见 `Scenario::match_skip_blocked`）。
    #[must_use]
    pub fn skip_blocked_this_match(&self) -> bool {
        self.skip_blocked_this_match
    }

    /// 引擎回调：比赛刚开赛（会话跟踪器确认后调一次）。
    /// C# `MatchPlay.Tick.Started` 同款：清本场跳过封锁；跳过倒计时起点
    /// 改由引擎会话的开赛时刻定（疑似项 3：单帧 OCR 抖动不再启动倒计时）。
    pub fn on_match_started(&mut self) {
        self.skip_blocked_this_match = false;
        self.in_match_since = Some(Instant::now());
    }

    /// 引擎钩子：每场比赛结束时调一次（场次记账在引擎，本方法只推进
    /// 换人巡检间隔计数与购买状态复位）。
    /// 对应 C# `RunOnceAsync` 里 `tick.Ended && tick.EndedTrusted` 的分支。
    pub fn on_match_ended(&mut self, cfg: &AppConfig) {
        self.attempted_items.clear();
        self.unverified_items.clear();
        self.item_miss = false;
        self.verify_retries = 0;
        self.purchase_satisfied = false;
        self.insufficient_points = false;
        self.phase = PurchasePhase::Idle;
        self.nav_attempts = 0;
        self.go_match_attempts = 0;
        self.home_label_misses = 0;
        self.seq.clear();
        self.next_match_is_key = false;
        self.pending_target = None;
        self.item_dialog_deadline = None;
        self.item_aim = ItemAim::default();
        self.panel = PanelReview::default();
        self.panel_switch_attempts = 0;
        self.skip_blocked_this_match = false;
        self.in_match_since = None;
        self.clear_safe_difficulty();
        if cfg.my_league.auto_swap_max_level {
            self.matches_since_swap += 1;
            if self.matches_since_swap >= cfg.my_league.auto_swap_every_matches.max(1) {
                self.swap_queued = true;
            }
        }
    }

    /// 场次停止判定（纯判定，记账在引擎）：总场次 / 关键比赛任一达标
    /// 即请求停止。引擎在每场结束后调一次。
    /// 对应 C# `StopAfterMatches` / `StopAfterKeyMatches` 分支。
    pub fn check_match_stop(
        &mut self,
        matches_done: i32,
        key_matches_done: i32,
        cfg: &AppConfig,
    ) -> bool {
        if cfg.my_league.stop_after_matches > 0 && matches_done >= cfg.my_league.stop_after_matches
        {
            self.stop_requested = true;
            self.stop_reason = Some(format!(
                "已完成 {matches_done} 场，达到设定的 {} 场上限，自动停止挂机",
                cfg.my_league.stop_after_matches
            ));
        }
        if cfg.my_league.stop_after_key_matches > 0
            && key_matches_done >= cfg.my_league.stop_after_key_matches
        {
            self.stop_requested = true;
            self.stop_reason = Some(format!(
                "已完成 {key_matches_done} 场关键比赛，达到设定的 {} 场上限，自动停止挂机",
                cfg.my_league.stop_after_key_matches
            ));
        }
        self.stop_requested
    }

    /// 重启游戏成功后由引擎回调（C# `OnGameRestarted` 原样移植）：
    /// 成功 → 跳过计数 +1，清旧会话状态；失败 → 连续失败计数 +1，
    /// 本场保持「已请求」不再重复杀同一场（≥3 次停用跳过功能）。
    pub fn on_restarted(&mut self, success: bool) {
        if !success {
            self.skip_fail_streak += 1;
            self.skip_requested_for_this_match = true;
            return;
        }
        self.panel = PanelReview::default();
        self.panel_switch_attempts = 0;
        self.skip_fail_streak = 0;
        self.skip_count += 1;
        self.skip_requested_for_this_match = false;
        self.skip_blocked_this_match = false;
        self.skip_countdown_logged = false;
        self.in_match_since = None;
        self.clear_safe_difficulty();
        self.last_screen = MenuScreen::Unknown;
        self.streak = 0;
        self.entered_from_hub = false;
        self.entry_verify_rounds = 0;
        self.entry_loading_rounds = 0;
        self.entry_dialog_advances = 0;
        self.go_match_attempts = 0;
        self.home_label_misses = 0;
        self.seq.clear();
        self.next_match_is_key = false;
        self.key_match_announced = false;
        self.attempted_items.clear();
        self.unverified_items.clear();
        self.verify_retries = 0;
        self.purchase_satisfied = false;
        self.insufficient_points = false;
        self.phase = PurchasePhase::Idle;
        self.nav_attempts = 0;
    }


    /// 只打关键比赛：普通比赛杀进程跳过（C# `HandleSkipNormalMatch` 原样移植）。
    /// 返回 `Some(action)` = 本轮已处理。
    fn handle_skip_normal_match(
        &mut self,
        screen: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        if !cfg.my_league.only_key_matches {
            return None;
        }
        // 场次结束 / 回到菜单 / 离开比赛流程：复位本场的一次性状态。
        if screen != MenuScreen::InMatch {
            if matches!(
                screen,
                MenuScreen::LeaguePage
                    | MenuScreen::MatchHub
                    | MenuScreen::MainMenu
                    | MenuScreen::DifficultyPage
                    | MenuScreen::MatchStartPage
            ) {
                self.skip_requested_for_this_match = false;
                self.skip_countdown_logged = false;
            }
            return None;
        }
        // 本场在暂停菜单已确认无法跳过，避免继续 Start↔B 循环。
        if self.skip_blocked_this_match {
            return None;
        }
        // 熔断检查必须在「已请求」提前返回之前。
        if self.skip_fail_streak >= 3 {
            if !self.skip_disabled_logged {
                self.skip_disabled_logged = true;
            }
            return None;
        }
        if self.skip_requested_for_this_match {
            return None;
        }
        if !is_normal_match_for_skip(self.next_match_is_key, obs) {
            return None;
        }
        // 时钟必须真的走起来：配置值强制下限 60 秒（与关场判定对齐，
        // <60s 的 InMatch 在 C# 仓库被明确视为误判）。
        let delay_secs = self
            .skip_delay_override_secs
            .unwrap_or_else(|| cfg.my_league.skip_normal_match_delay_seconds.clamp(60, 300) as u64);
        let started = self.in_match_since?;
        if started.elapsed() < Duration::from_secs(delay_secs) {
            if !self.skip_countdown_logged {
                self.skip_countdown_logged = true;
            }
            return None;
        }
        if self.skip_count >= MAX_SKIP_RETRIES_PER_RUN {
            if !self.skip_disabled_logged {
                self.skip_disabled_logged = true;
            }
            return None;
        }
        self.skip_requested_for_this_match = true;
        self.skip_countdown_logged = false;
        self.restart_requested = true;
        Some(BotAction::Wait(1500))
    }

    /// 满级换人巡检入口（G15②，C# `HandleMaxLevelSwapAsync` 的排队/进入/
    /// 中止部分 + `SwapController` 驱动）。返回 `Some(action)` = 已接管本轮。
    fn handle_max_level_swap(
        &mut self,
        screen: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        if self.swap_test_only && self.swap_seen && !self.swap_active {
            self.stop_requested = true;
            if self.stop_reason.is_none() {
                self.stop_reason =
                    Some("满级换人路径自检已中断，停止挂机（仅验证路径）".to_string());
            }
            return Some(BotAction::Nothing);
        }
        if self.swap_active {
            // 巡检进行中却闯进开赛链：立刻中止，交还正常开赛。
            // 若当前仍在换人专属页面（Lineup/Detail/ActionPopup/Bench 等），底栏 YOLO
            // 检出 btn_confirm (dcy >= 0.85) 会触发 MenuScreen::HasConfirm，不应中止巡检。
            let in_swap_screen =
                crate::max_level::classify_swap_screen(obs) != crate::max_level::SwapScreen::None;
            let swap_owned_confirm = screen == MenuScreen::HasConfirm
                && (obs.contains_joined("错误") || has_ok_button(obs) || in_swap_screen);
            if !swap_owned_confirm
                && matches!(
                    screen,
                    MenuScreen::DifficultyPage
                        | MenuScreen::MatchStartPage
                        | MenuScreen::InMatch
                        | MenuScreen::FullTime
                        | MenuScreen::HasConfirm
                        | MenuScreen::KeyMatchDialog
                )
            {
                self.swap_active = false;
                self.swap_controller.reset();
                return None;
            }
            // 巡逻控制器独占本轮；返回 None = 巡检结束，交还正常流程。
            let action = self.swap_controller.step(obs);
            if self.swap_controller.maxed_count() > 0 {
                self.swap_maxed_seen = true;
            }
            if action.is_none() {
                self.swap_active = false;
                self.swap_seen = true;
                if self.swap_test_only {
                    self.stop_requested = true;
                    self.stop_reason = Some(if self.swap_controller.completed() {
                    "满级换人路径自检已跑完一轮，停止挂机（仅验证路径）"
                } else {
                    "满级换人路径自检未确认完成，已停止挂机（仅验证路径）"
                }.into());
                    return Some(BotAction::Nothing);
                }
            }
            return action;
        }
        if !cfg.my_league.auto_swap_max_level && !self.swap_queued && !self.swap_test_only {
            return None;
        }
        if !self.swap_queued {
            return None;
        }
        // 用户手动停在首发站位页时直接开跑，不绕道主页重按 Y。
        if screen == MenuScreen::LeagueSquadPage {
            self.swap_queued = false;
            self.matches_since_swap = 0;
            self.swap_seen = true;
            self.swap_active = true;
            self.swap_controller.start_on_plan();
            return Some(BotAction::Wait(900));
        }
        if screen != MenuScreen::LeaguePage || !obs.contains_joined("前往比赛") {
            return None;
        }
        self.swap_queued = false;
        self.matches_since_swap = 0;
        self.swap_seen = true;
        self.swap_active = true;
        self.swap_controller.start_from_home();
        // 主页底栏 Y 打开比赛计划（首发站位页）。
        Some(BotAction::PressY)
    }

    fn reset_hub_navigation(&mut self) {
        self.hub_scan_moves = 0;
        self.hub_scroll_moves = 0;
        self.hub_focus_waits = 0;
    }

    /// 比赛页每移动一格后重新观察，焦点不清时退回有限扫描。
    fn handle_match_hub(&mut self, obs: &Observation) -> Option<BotAction> {
        if self.hub_force_right {
            self.hub_force_right = false;
            self.hub_scan_moves = self.hub_scan_moves.max(1) + 1;
            return Some(BotAction::DpadRight.with_wait(HUB_SCAN_SETTLE_MS));
        }
        if self.hub_wrong_entries >= HUB_WRONG_ENTRY_LIMIT {
            self.hub_wrong_entries = 0;
            self.reset_hub_navigation();
            return Some(BotAction::Back.with_wait(2600));
        }
        if self.hub_scan_moves == 0 && self.streak == 0 {
            return Some(BotAction::Wait(500));
        }
        // Only this frame's focus can authorize confirmation. Never append A to a
        // movement batch: the carousel may be reordered or a press may be missed.
        let plan = crate::hub_tiles::plan_c_one_shot_move(obs, obs.focused_hub_slot, "我的联赛");
        if plan.as_ref().is_some_and(|p| p.target_visible && p.delta == 0) {
            self.reset_hub_navigation();
            self.entered_from_hub = true;
            self.entry_verify_rounds = 0;
            self.entry_loading_rounds = 0;
            self.entry_dialog_advances = 0;
            return Some(BotAction::Confirm.with_wait(HUB_CONFIRM_SETTLE_MS));
        }
        if self.hub_scroll_moves < MAX_HUB_SCROLL_MOVES {
            if let Some(plan) = plan.filter(|p| p.delta != 0 && (self.hub_scan_moves == 0 || (p.target_visible && p.delta < 0))) {
                self.hub_scroll_moves += 1;
                self.hub_focus_waits = 0;
                let direction = if plan.delta < 0 { BotAction::DpadLeft } else { BotAction::DpadRight };
                return Some(direction.with_wait(HUB_SCROLL_SETTLE_MS));
            }
        }
        if obs.focused_hub_slot.is_none() && self.hub_focus_waits < MAX_HUB_FOCUS_WAITS {
            self.hub_focus_waits += 1;
            return Some(BotAction::Wait(500));
        }
        if self.hub_scan_moves < MAX_HUB_SCAN_STEPS {
            if self.hub_scan_moves == 0 {
                self.seq.push_n(BotAction::DpadLeft, 6);
            }
            self.hub_scan_moves += 1;
            self.hub_focus_waits = 0;
            self.seq.push(BotAction::DpadRight.with_wait(HUB_SCAN_SETTLE_MS));
            return self.seq.next();
        }
        self.reset_hub_navigation();
        Some(BotAction::Back.with_wait(2600))
    }

    /// 「认不出的界面」诊断（C# `_unknownStreak` / `_lastUnknownDumpAt` 同口径）。
    ///
    /// 用户报「我的联赛识别不出来」时，日志里只有一句「等了一拍」，看不到这帧到底
    /// 读到了什么——OCR 认错一个字还是整页没读出来，处置完全不同。连续 2 轮
    /// 认不出且画面有字，就把 OCR 原文按行拼进去（C# `OcrDigest`：320 字上限），
    /// 每 120 秒最多一条，不刷屏。
    fn track_unknown(&mut self, screen: MenuScreen, obs: &Observation) {
        if screen != MenuScreen::Unknown {
            self.unknown_streak = 0;
            return;
        }
        self.unknown_streak = self.unknown_streak.saturating_add(1);
        if self.unknown_streak < 2 || obs.words.is_empty() {
            return;
        }
        let due = self
            .unknown_logged_at
            .is_none_or(|t: Instant| t.elapsed() >= std::time::Duration::from_secs(120));
        if !due {
            return;
        }
        self.unknown_logged_at = Some(Instant::now());
        // 按画面位置（先 y 后 x）拼，读日志时能还原"这一帧从上到下写了什么"。
        let mut words: Vec<&crate::Word> = obs.words.iter().collect();
        words.sort_by(|a, b| {
            let ay = a.y + a.h / 2.0;
            let by = b.y + b.h / 2.0;
            ay.total_cmp(&by).then_with(|| {
                let ax = a.x + a.w / 2.0;
                let bx = b.x + b.w / 2.0;
                ax.total_cmp(&bx)
            })
        });
        let parts: Vec<String> = words
            .iter()
            .map(|w| w.text.replace(' ', ""))
            .filter(|t| !t.is_empty())
            .collect();
        let mut digest = parts.join(" | ");
        if digest.chars().count() > 320 {
            digest = digest.chars().take(320).collect();
        }
        self.logs.push(format!(
            "[我的联赛] 认不出的界面（连续 {} 轮，OCR {} 词）：{}",
            self.unknown_streak,
            obs.words.len(),
            digest
        ));
    }

    /// 进卡守卫：刚从比赛页按 A 进「我的联赛」，核验是否真进了本模块
    ///（C# `_enteredFromHub` 分支移植）。返回 `Some(action)` = 已接管本轮。
    fn handle_entered_from_hub(
        &mut self,
        screen: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        // 其它模块特征：周活动 Brain / AI 天梯 / 锦标赛页 / 活动特征词。
        if obs.evidence_stale {
            return Some(BotAction::Wait(500));
        }
        let other_brain = is_weekly_residual(obs) || classify_ai_ladder(obs) != AlScreen::None;
        let event_feature = obs.contains_joined("赛事等级")
            || obs.contains_joined("Team Effort")
            || (obs.contains_joined("对阵AI") && !obs.contains_joined("对阵AI类别"));
        let tournament_page = obs.contains_joined("自定义锦标赛")
            || obs.contains_joined("参加锦标赛")
            || obs.contains_joined("淘汰赛")
            || obs.contains_joined("小组赛");
        let no_other_module = !other_brain && !event_feature && !tournament_page;
        let main_button = obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季");
        let is_my_league_home = looks_like_league_home(obs)
            || (no_other_module && main_button && screen == MenuScreen::LeaguePage);
        let is_league_flow = matches!(
            screen,
            MenuScreen::LeagueInfoPage
                | MenuScreen::LeagueSquadPage
                | MenuScreen::PointsPage
                | MenuScreen::ItemList
                | MenuScreen::MatchStartPage
                | MenuScreen::InMatch
                | MenuScreen::DifficultyPage
                | MenuScreen::FullTime
                | MenuScreen::MainMenu
        );
        let is_real_hub = crate::hub_tiles::is_real_match_hub(obs, screen == MenuScreen::MatchHub);
        if is_real_hub || is_my_league_home || (is_league_flow && no_other_module) {
            if is_real_hub && self.wrong_card_backs > 0 {
                self.entry_verify_rounds = 2;
            }
            if let Some(action) = Seq::verify_hub_entry(
                obs, &mut self.entry_verify_rounds, is_real_hub, true, false,
            ) {
                return Some(action);
            }
            self.entered_from_hub = false;
            self.wrong_card_backs = 0;
            self.entry_verify_rounds = 0;
            self.entry_loading_rounds = 0;
            self.entry_dialog_advances = 0;
            if is_my_league_home {
                self.hub_wrong_entries = 0;
            }
            return None;
        }
        if tournament_page || other_brain || event_feature {
            self.logs.push(format!("[我的联赛] 比赛页进错板块（{screen:?}），退回重定位"));
            self.wrong_card_backs += 1;
            self.entry_verify_rounds = 0;
            self.entry_loading_rounds = 0;
            self.entry_dialog_advances = 0;
            self.hub_force_right = true;
            if self.wrong_card_backs == 1 {
                self.hub_wrong_entries += 1;
            }
            return Some(Seq::unverified_hub_entry(obs, &mut self.entry_verify_rounds, true));
        }
        if matches!(
            screen,
            MenuScreen::HasConfirm | MenuScreen::PurchaseDialog | MenuScreen::KeyMatchDialog
        ) && self.entry_dialog_advances < 3
            && ["取消", "确定", "确认", "OK", "下一步", "继续", "领取", "覆盖"]
                .iter()
                .any(|word| obs.contains_joined(word))
        {
            // 进卡后弹窗链（奖励/关键比赛预告）：放行推进，最多 3 次。
            self.entry_dialog_advances += 1;
            return None;
        }
        let is_loading_frame = matches!(screen, MenuScreen::Unknown | MenuScreen::TitleScreen)
            && obs.word_count() == 0
            && obs.detects.is_empty();
        if is_loading_frame && self.entry_loading_rounds < 7 {
            self.entry_loading_rounds += 1;
            return Some(BotAction::Wait(1500));
        }
        self.entry_verify_rounds = self.entry_verify_rounds.saturating_add(1);
        if self.entry_verify_rounds < 3 {
            return Some(BotAction::Wait(1500));
        }
        self.logs.push(format!("[我的联赛] 进卡后仍无法确认联赛主页（{screen:?}），按 B 退回重定位"));
        self.entry_loading_rounds = 0;
        self.entry_dialog_advances = 3;
        self.hub_force_right = true;
        if self.entry_verify_rounds == 3 {
            self.hub_wrong_entries += 1;
        }
        Some(BotAction::Back.with_wait(2200))
    }

    fn home_target_focused(obs: &Observation) -> bool {
        obs.probes.has_pixels && Seq::current_menu(obs)
            && ((obs.probes.league_season_end_focused && crate::match_brain::is_league_season_end(obs))
                || (obs.probes.league_go_match_focused && crate::match_brain::has_my_league_home_layout(obs)))
    }

    /// 联赛主页「前往比赛」：归位后用新帧核实焦点，不预排确认键。
    /// 第 3 次先收面板（G17：C# `RsFlick(Left)`，右摇杆向左拨动收回面板）；
    /// 第 6/9/… 次 B 退出重进自愈。
    fn go_match(&mut self) -> BotAction {
        self.go_match_attempts += 1;
        if self.go_match_attempts == 3 {
            return BotAction::RsFlickLeft;
        }
        if self.go_match_attempts >= 6 && (self.go_match_attempts - 6) % 3 == 0 {
            return BotAction::Back;
        }
        self.seq.align_launch(4, 6)
    }
}

impl Default for MyLeagueScenario {
    fn default() -> Self {
        Self::new()
    }
}

impl Scenario for MyLeagueScenario {
    fn menu_wait_reason(&self, obs: &Observation) -> Option<&'static str> {
        if self.mode_id != "intl" || self.swap_active || self.pm.is_active()
            || self.pending_target.is_some() || !self.seq.is_empty() { return None; }
        match (self.phase, classify_menu(obs)) {
            (PurchasePhase::Idle, MenuScreen::MainMenu | MenuScreen::MatchHub | MenuScreen::LeaguePage) => Some("联赛入口定位"),
            (PurchasePhase::GoingItems, MenuScreen::PointsPage) => Some("联赛积分页定位"),
            (PurchasePhase::Buying, MenuScreen::ItemList) => Some("联赛物品行定位"),
            _ => None,
        }
    }

    fn recheck_match_entry(&mut self, hub: bool) -> bool {
        if hub { return self.prepare_hub_return(); }
        if self.phase != PurchasePhase::Idle || self.swap_active || self.pm.is_active()
            || self.difficulty_launch_deadline.is_some() { return false; }
        self.go_match_attempts = 0;
        self.seq.clear();
        true
    }

    fn prepare_hub_return(&mut self) -> bool {
        if self.phase != PurchasePhase::Idle || self.swap_active || self.pm.is_active()
            || self.mode_id == "intlswaptest" || self.difficulty_launch_deadline.is_some() {
            return false;
        }
        self.entered_from_hub = false;
        self.entry_verify_rounds = 0;
        self.hub_force_right = false;
        self.reset_hub_navigation();
        self.seq.clear();
        true
    }

    fn navigation_wait_reason(&self) -> Option<&'static str> {
        (self.mode_id == "intl" && self.phase == PurchasePhase::GoingPoints
            && !self.swap_active && !self.pm.is_active() && self.seq.is_empty()
            && !self.purchase_satisfied).then_some("我的联赛等待兑换积分入口")
    }

    fn skip_optional_navigation(&mut self, obs: &Observation) -> bool {
        if self.navigation_wait_reason().is_none() || !obs.probes.has_pixels
            || HomePurchaseEntry::blocked(obs) || !obs.popup_buttons.is_empty()
            || self.home_purchase_entry.submitted || self.pending_target.is_some()
            || classify_menu(obs) != MenuScreen::LeaguePage
            || !crate::match_brain::has_my_league_home_layout(obs)
            || !obs.contains_joined("前往比赛")
        {
            return false;
        }
        self.phase = PurchasePhase::Idle;
        self.home_purchase_entry = HomePurchaseEntry::default();
        self.nav_attempts = 0;
        self.purchase_satisfied = true;
        true
    }

    fn take_ocr_miss(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.item_miss).then_some("联赛物品高亮行连续复核失败")
    }

    fn describe_screen(
        &self,
        page: crate::match_brain::PageKind,
        obs: &Observation,
    ) -> Option<&'static str> {
        use crate::match_brain::PageKind;
        if self.mode_id != "intl" {
            return None;
        }
        let allow_non_stud = matches!(
            page,
            PageKind::LeaguePage
                | PageKind::Unknown
                | PageKind::ItemList
                | PageKind::DifficultyPage
                | PageKind::PointsPage
                | PageKind::LeagueInfoPage
                | PageKind::LeagueSquadPage
        );
        allow_non_stud.then(|| crate::max_level::describe_swap_screen(obs)).flatten()
    }

    fn pre_match_status(&self, cfg: &AppConfig) -> Option<&'static str> {
        if self.mode_id != "intl" || self.in_match_since.is_some() { return None; }
        if self.difficulty_launch_deadline.is_some() { return Some("已提交难度，等待游戏切页"); }
        if self.difficulty_last_probe.is_some() { return Some("正在核对比赛难度和确认焦点"); }
        if !cfg.my_league.buy_exp_boost { return None; }
        Some(match self.phase {
            _ if self.insufficient_points => "积分不足，本场跳过购买",
            PurchasePhase::GoingPoints | PurchasePhase::GoingItems => "正在前往物品列表核对加成",
            PurchasePhase::Buying if self.pending_target.is_some() => "核对物品确认窗口",
            PurchasePhase::Buying => "核对道具倍率和使用状态",
            PurchasePhase::Returning => "正在返回联赛主页复核",
            PurchasePhase::Idle if self.panel.verified => "已核实经验加成达到目标",
            PurchasePhase::Idle if self.purchase_satisfied || self.panel.skip_unreadable =>
                "经验加成未核实，本场不再尝试购买",
            PurchasePhase::Idle if self.panel.needs_frame() => "等待新画面复核经验加成",
            PurchasePhase::Idle => "等待联赛主页核对经验加成",
        })
    }

    fn wants_league_exp_reread(&self, cfg: &AppConfig) -> bool {
        self.pending_target.is_none()
            && !self.purchase_satisfied
            && !self.insufficient_points
            && cfg.my_league.buy_exp_boost
            && matches!(self.phase, PurchasePhase::Idle | PurchasePhase::GoingItems | PurchasePhase::Buying)
    }

    fn ui_ocr_request(&self, obs: &Observation, cfg: &AppConfig) -> Option<crate::ui_ocr::UiOcrRequest> {
        use crate::ui_ocr::UiOcrRequest;
        if self.mode_id == "intlswaptest" || super::has_ocr_ok_button(obs) {
            return None;
        }
        match classify_menu(obs) {
            MenuScreen::LeaguePage if self.seq.is_empty() && self.phase == PurchasePhase::Idle
                && !self.swap_active && !self.pm.is_active() => UiOcrRequest::league_go(obs).or_else(|| {
                    (self.mode_id == "intl" && cfg.my_league.buy_exp_boost
                        && !self.purchase_satisfied && !self.insufficient_points && !self.panel.skip_unreadable
                        // A partial heading during the flick animation is not useful for ROI review.
                        && self.panel.pending_since.is_none_or(|sent| sent.elapsed() >= PANEL_SETTLE)
                        && obs.probes.has_pixels && Seq::current_menu(obs)
                        && crate::match_brain::has_my_league_home_layout(obs)
                        && obs.contains_joined("前往比赛") && !obs.contains_joined("使用的物品")
                        && !obs.contains_joined("挑战")).then_some(UiOcrRequest::LeaguePanel)
                }),
            MenuScreen::DifficultyPage => {
                let wanted = if respect_game_difficulty(self.next_match_is_key, obs) {
                    // A stable restricted list does not need another crop for every move.
                    let menu = obs.probes.league_difficulty;
                    if !self.key_rows_pending && menu.rows.count_ones() >= 2
                        && menu.focus.is_some() && menu.checked.is_some()
                        && self.difficulty_last_probe.is_some_and(|p| p.rows == menu.rows)
                    {
                        return None;
                    }
                    &cfg.my_league.key_match_difficulty
                } else { &cfg.my_league.difficulty };
                UiOcrRequest::difficulty(obs, wanted, true)
            }
            MenuScreen::MatchHub => UiOcrRequest::hub(obs, "我的联赛"),
            _ => None,
        }
    }

    fn id(&self) -> &'static str {
        self.mode_id
    }

    /// 是否在我的联赛主页（C# `isHome` 同款：`LeaguePage` 且含
    /// “前往比赛”/“下个赛季”；引擎已先认 `LeaguePage`，这里只补词证据）。
    fn is_at_menu(&self, obs: &Observation) -> bool {
        obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季")
    }

    fn prepare_activity_reward(&mut self) -> bool {
        if self.mode_id != "intl" || self.phase != PurchasePhase::Idle || self.swap_active { return false; }
        self.seq.clear();
        self.seq_screen = None;
        true
    }

    fn reset(&mut self) {
        let swap_test_only = self.swap_test_only;
        let mode_id = self.mode_id;
        *self = Self::new();
        self.mode_id = mode_id;
        self.swap_test_only = swap_test_only;
        if swap_test_only {
            self.swap_queued = true;
        }
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
    }

    fn take_restart_request(&mut self) -> bool {
        Self::take_restart_request(self)
    }

    fn on_restart_cancelled(&mut self) {
        self.restart_requested = false;
        self.skip_requested_for_this_match = false;
        self.skip_countdown_logged = false;
    }

    fn on_restarted(&mut self, success: bool) {
        Self::on_restarted(self, success);
    }

    fn check_match_stop(
        &mut self,
        matches_done: i32,
        key_matches_done: i32,
        cfg: &AppConfig,
    ) -> bool {
        Self::check_match_stop(self, matches_done, key_matches_done, cfg)
    }

    fn on_match_started(&mut self) {
        Self::on_match_started(self);
    }

    fn on_match_ended(&mut self, cfg: &AppConfig) {
        Self::on_match_ended(self, cfg);
    }

    fn note_match_pause_back(&mut self) {
        self.skip_blocked_this_match = true;
    }

    fn match_skip_blocked(&self) -> bool {
        self.skip_blocked_this_match
    }

    // G15②：巡逻控制器攒下的逐人日志行（消费一次，引擎读走交宿主）。
    fn take_pending_logs(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.logs);
        out.extend(self.swap_controller.take_pending_logs());
        out
    }

    // G15②：巡逻检出的新增满级球员数（消费一次，引擎加到 maxed_count）。
    fn take_maxed_delta(&mut self) -> u32 {
        self.swap_controller.take_maxed_delta()
    }

    // 引擎级弹窗大脑让路：①巡检激活期间的多步专属页（球员动作/排序/筛选
    // 弹窗），PopupBrain 会在同屏抢按；②当前帧是周活动/天梯这类**别的模块
    // 残留页**——那页的「继续/进入」落在弹窗按钮带内，PopupBrain 当成单键
    // 确认一路静默按 A，本场景的启动引导（B 退回）就永远轮不到。
    fn wants_fresh_ocr(&self) -> bool {
        (self.phase == PurchasePhase::Idle && self.panel.needs_frame())
            || self.seq.wants_launch_ocr() || self.home_label_misses > 0
            || self.seq.wants_main_menu_ocr() || self.difficulty_launch_deadline.is_some()
            || (self.phase == PurchasePhase::GoingItems && self.points_entry.moved
                && !self.points_entry.submitted)
            || self.item_dialog_deadline.is_some()
            || (self.phase == PurchasePhase::Buying && (self.item_aim.last_moved_from.is_some()
                || self.item_aim.polls > 0))
    }

    fn accepts_item_replacement(&self, cfg: &AppConfig) -> bool {
        self.phase == PurchasePhase::Buying && !self.insufficient_points && !self.purchase_satisfied
            && self.pending_target.as_ref().is_some_and(|target| Self::configured_items(cfg).contains(target))
    }

    fn note_item_purchase_unavailable(&mut self, obs: &Observation, cfg: &AppConfig) -> bool {
        // Store-specific terminal notice. The ordinary verified single-OK
        // handler still owns input; record the rejection before it dismisses it.
        if self.mode_id != "intl" || obs.evidence_stale || obs.mostly_black
            || Self::configured_items(cfg).is_empty()
            || !obs.contains_joined("我的联赛物品")
            || !obs.words.iter().chain(&obs.merged_words()).any(|w|
                (0.30..=0.70).contains(&cx(w)) && (0.31..=0.48).contains(&cy(w))
                    && word_contains(w, "无法使用"))
            || obs.probes.unlabelled_popup_button
        {
            return false;
        }
        let buttons = crate::popup_brain::PopupBrain::button_candidates(obs);
        if !matches!(buttons.as_ref(), [ok] if ok.is_confirm && ok.label.eq_ignore_ascii_case("ok")
            && (0.35..=0.65).contains(&ok.center_x) && (0.50..=0.75).contains(&ok.center_y)) {
            return false;
        }
        let insufficient = obs.contains_joined("积分不足");
        if !self.purchase_satisfied {
            self.logs.push(if insufficient {
                "[我的联赛] 我的联赛积分不足，跳过本场道具购买，返回主页继续比赛".into()
            } else {
                "[我的联赛] 道具无法使用，跳过本场道具购买，返回主页继续比赛".into()
            });
        }
        self.purchase_satisfied = true;
        self.insufficient_points |= insufficient;
        self.phase = PurchasePhase::Idle;
        self.pending_target = None;
        self.item_dialog_deadline = None;
        self.nav_attempts = 0;
        self.item_aim = ItemAim::default();
        self.clear_dialog_navigation();
        true
    }

    fn pending_exp_charge(&self, cfg: &AppConfig) -> Option<u32> {
        if self.mode_id != "intl" || !self.accepts_item_replacement(cfg) { return None; }
        let target = self.pending_target.as_ref()?;
        if target.kind != MlItemKind::ExpBoost { return None; }
        match expected_item_row(target) {
            4 => Some(3000),
            5 => Some(6000),
            6 => Some(9000),
            _ => None,
        }
    }

    fn accepts_item_charge(&self, price: u32, cfg: &AppConfig) -> bool {
        let Some(target) = &self.pending_target else { return false; };
        if !self.accepts_item_replacement(cfg) { return false; }
        match expected_item_row(target) {
            1 => price == 1_000,
            2 => price == 3_000,
            3 => price == 5_000,
            4 => price == 3_000,
            5 => price == 6_000,
            6 => price == 9_000,
            _ => true,
        }
    }

    fn discard_frame_review(&mut self) {
        self.panel.interrupt();
    }

    fn permits_unrelated_submenu_exit(&self) -> bool {
        self.mode_id == "intl" && self.phase == PurchasePhase::Idle
            && self.pending_target.is_none() && self.item_dialog_deadline.is_none()
            && !self.swap_active && !self.swap_test_only
            && !self.pm.is_active() && self.difficulty_launch_deadline.is_none()
            && !self.entered_from_hub
    }

    fn clear_dialog_navigation(&mut self) {
        self.panel.interrupt();
        self.seq.clear();
        self.seq_screen = None;
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        self.difficulty_launch_deadline.is_some()
            || self.item_dialog_deadline.is_some_and(|deadline| Instant::now() < deadline)
            || self.swap_active || is_weekly_residual(obs) || has_ai_ladder_evidence(obs)
            || (self.entered_from_hub && !crate::match_brain::has_ok_button(obs))
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.step_with_fragment_reread(obs, cfg, &mut |_| None)
    }

    fn step_with_fragment_reread(
        &mut self, base: &Observation, cfg: &AppConfig,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        // Only the explicit player-buying scenario can accept a payment dialog.
        // Do not let any earlier league navigation queue supply a stray confirm.
        if base.contains_joined("付款确认") {
            self.seq.clear();
            return if base.evidence_stale || base.mostly_black {
                BotAction::Wait(200)
            } else {
                BotAction::Back.with_wait(2600)
            };
        }
        if let Some(action) = self.seq.dismiss_startup_overlay(base) {
            self.reset_hub_navigation();
            if self.entered_from_hub && action.is_back() {
                self.hub_force_right = true;
                self.entry_verify_rounds = 3;
                self.logs.push("[我的联赛] 进卡后到了控制器选择页，按 B 退回重定位".into());
            }
            return action;
        }
        // Route only previously uncertain ordinary navigation through the
        // optional vote. Normal OCR, training and purchase paths are unchanged.
        let allow_page_refinement = self.mode_id == "intl"
            && self.phase == PurchasePhase::Idle
            && !self.swap_active && !self.swap_test_only && !self.pm.is_active()
            && self.difficulty_launch_deadline.is_none()
            && !self.entered_from_hub
            && (self.seq.wants_main_menu_ocr() || self.last_screen == MenuScreen::MainMenu
                || self.last_screen == MenuScreen::MatchHub)
            && !cfg.my_league.buy_exp_boost && !cfg.my_league.buy_coach_boost
            && !cfg.my_league.buy_condition_boost;
        let classify = |obs: &Observation| {
            let screen = classify_menu(obs);
            if screen == MenuScreen::MainMenu && is_weekly_residual(obs) {
                MenuScreen::Unknown
            } else {
                screen
            }
        };
        let after_difficulty = self.difficulty_launch_deadline.is_some();
        let ordinary_navigation = self.mode_id == "intl"
            && self.phase == PurchasePhase::Idle
            && !self.swap_active && !self.swap_test_only && !self.pm.is_active()
            && !self.entered_from_hub;
        let layout_matches = |obs: &Observation, screen| {
            (after_difficulty && league_stadium_after_difficulty(obs, screen))
                || (ordinary_navigation && league_roster_before_kickoff(obs, screen)
                    && !is_weekly_residual(obs))
        };
        let mut screen = classify(base);
        let from_layout = layout_matches(base, screen);
        if from_layout {
            screen = MenuScreen::MatchStartPage;
        }
        let next_unknown = self.unknown_streak.saturating_add(1);
        let should_reread = screen == MenuScreen::Unknown
            && !base.evidence_stale
            && !base.mostly_black
            && base.words.len() >= 2
            && (next_unknown == 2 || next_unknown.is_multiple_of(4));
        let enriched = if should_reread { reread(base) } else { None };
        let obs = enriched.as_ref().unwrap_or(base);
        if enriched.is_some() {
            screen = classify(obs);
            if layout_matches(obs, screen) {
                screen = MenuScreen::MatchStartPage;
            }
            if screen != MenuScreen::Unknown {
                self.logs.push(format!("[我的联赛] 碎词重读后重分类：{screen:?}"));
            }
        }
        if from_layout {
            self.logs.push("[我的联赛] 按当前布局核验开赛页".into());
        }
        let weekly_here = is_weekly_residual(obs);
        if allow_page_refinement && !weekly_here {
            let preferred = crate::page_lite::refine_my_league_navigation(obs, screen);
            if preferred != screen && !has_ai_ladder_evidence(obs)
                && classify_ai_ladder(obs) == AlScreen::None
            {
                screen = preferred;
            }
        }
        if screen == MenuScreen::Unknown && weekly_here && classify_menu(obs) == MenuScreen::MainMenu {
            self.logs.push(
                "[我的联赛] 界面纠正：周活动页被误判成主菜单 → 按未知页 B 退回".to_string(),
            );
        }
        if screen != MenuScreen::LeaguePage || !crate::match_brain::has_my_league_home_layout(obs)
            || crate::probes::league_home_button(&obs.words, "前往比赛").is_some()
        {
            self.home_label_misses = 0;
        }
        if screen != MenuScreen::LeaguePage {
            self.panel.interrupt();
        }
        self.seq.reset_main_menu_on_exit(screen);
        if let Some(action) = self.seq.wait_for_match_hub() {
            return action;
        }
        if screen != MenuScreen::MatchHub {
            self.reset_hub_navigation();
        }
        self.track_unknown(screen, obs);
        // 诊断日志放在最前：原来在引导之前，一旦赛后活动页/弹窗接管就一条都看不到，
        // 日志里只剩“动作：…”完全无法判断它把画面认成了什么。界面变化或每 3s
        // 记一条（一轮约 2~3s，等于每轮一条），带整帧 OCR 前 12 个词。
        let cn_words = obs
            .words
            .iter()
            .filter(|w| w.text.chars().any(|c| c >= '\u{2E80}'))
            .count();
        if self.logged_screen != Some(screen)
            || self.screen_log_at.elapsed() >= Duration::from_secs(3)
        {
            self.logged_screen = Some(screen);
            self.screen_log_at = Instant::now();
            let mut words: Vec<&str> = obs.words.iter().map(|w| w.text.as_str()).collect();
            words.truncate(12);
            self.logs.push(format!(
                "[我的联赛] 界面={screen:?} · 词{cn_words}={}",
                words.join("|")
            ));
        }
        if let Some(deadline) = self.difficulty_launch_deadline {
            if obs.evidence_stale || obs.mostly_black {
                return BotAction::Wait(300);
            }
            // 难度面板确认后回到联赛主页（「前往比赛」在）也是正常落点：
            // 慢机上帧帧都是干净主页，不认它就会把正常流程判死。
            // 核验通过后落回正常导航，由主页逻辑按「前往比赛」。
            let back_home = screen == MenuScreen::LeaguePage
                && crate::probes::league_home_button(&obs.words, "前往比赛").is_some();
            if matches!(screen, MenuScreen::LeagueSquadPage | MenuScreen::MatchStartPage
                | MenuScreen::InMatch | MenuScreen::KeyMatchDialog)
                || (screen == MenuScreen::HasConfirm && crate::match_brain::has_ok_button(obs))
                || back_home
            {
                self.difficulty_launch_deadline = None;
            } else if Instant::now() >= deadline {
                self.difficulty_launch_deadline = None;
                self.stop_requested = true;
                self.stop_reason = Some("联赛难度确认后未核验到下一页，已停止，未重复按 A".into());
                return BotAction::Nothing;
            } else {
                return BotAction::Wait(650);
            }
        }
        if self.entered_from_hub {
            if let Some(action) = self.handle_entered_from_hub(screen, obs) {
                return action;
            }
        }
        if screen == MenuScreen::MatchStartPage {
            self.last_match_start_at = Some(Instant::now());
        } else if matches!(
            screen,
            MenuScreen::InMatch
                | MenuScreen::FullTime
                | MenuScreen::LeaguePage
                | MenuScreen::MainMenu
                | MenuScreen::MatchHub
        ) {
            self.last_match_start_at = None;
        }
        // 画面读不到任何中文（加载黑屏 / 过场 / 游戏窗口没在渲染，只剩性能浮层
        // 「FPS 142 CPU 88C GPU 86℃」这种 ASCII）：任何分类都不可信，按 A 只会把
        // 游戏按到不可预期的地方。等一拍，等真实画面回来再决策。
        // 标题画面除外：它只有 ASCII 品牌词，等下去会挡住引擎层 TitleGrace。
        if cn_words == 0 && super::needs_nonblank_frame(screen, obs) {
            let has_skip_detect = obs.detects.iter().any(|d| {
                d.c == crate::match_brain::CLASS_SKIP_PROMPT
                    && d.s >= 0.35
                    && d.x >= 0.72
                    && d.y >= 0.82
            });
            let pre_kickoff_cutscene = screen == MenuScreen::Unknown
                && self
                    .last_match_start_at
                    .is_some_and(|t| t.elapsed() <= Duration::from_secs(60))
                && obs.probes.has_pixels
                && !obs.mostly_black
                && !obs.evidence_stale
                && !obs.probes.dialog_panel_on_black
                && !obs.probes.unlabelled_popup_button
                && !obs.probes.loading_veto(false)
                && obs.popup_buttons.is_empty();
            if pre_kickoff_cutscene {
                self.logs.push(format!(
                    "[我的联赛] 赛前过场放行快跳（motion_mad={:.1} motion={} skip_detect={has_skip_detect}）",
                    obs.probes.cutscene_motion_mad,
                    obs.probes.pre_match_cutscene_motion
                ));
                return BotAction::Nothing;
            }
            return BotAction::Wait(600);
        }
        // C# treats the verified key-match modal as its own page. Do not
        // let background mode words or old navigation keys cancel it.
        if screen == MenuScreen::KeyMatchDialog {
            self.guide.reset();
            self.seq.clear();
            self.seq_screen = Some(screen);
            self.next_match_is_key = true;
            self.go_match_attempts = 0;
            return BotAction::Nothing;
        }
        // G06：赛后活动任务页优先拦截（与 C# `RunOnce` 开头同位置）。
        if let Some(a) = self
            .pm
            .step(obs, cfg.post_match_activity.auto_advance_weekly_tasks)
        {
            self.logs.push(format!(
                "[我的联赛] 赛后活动任务地图接管（pm={:?}，可用开关={}）",
                crate::post_match::classify(obs),
                cfg.post_match_activity.auto_advance_weekly_tasks
            ));
            return a;
        }
        // G07：启动引导——停在别的模块页时 B 收敛回主菜单/比赛页；
        // 共用比赛流程界面（开赛/难度/关键弹窗/比赛中/终场/站位）立即放行。
        let shared_flow = matches!(
            screen,
            MenuScreen::MatchStartPage
                | MenuScreen::InMatch
                | MenuScreen::FullTime
                | MenuScreen::DifficultyPage
                | MenuScreen::HasConfirm
                | MenuScreen::KeyMatchDialog
                | MenuScreen::LeagueSquadPage
        );
        // 本模块页：LeaguePage 必须读到联赛主页专有词才算数——周活动主页、
        // 天梯「对阵AI类别」页同样含「前往比赛」，只按分类认会把它们当自家
        // 页面而跳过引导（C# `MyLeagueScenario` 的 leagueHomeWords 同款）。
        // 半途启动落在真正的联赛主页仍能直接续接（有「比赛记录/赛程表」等）。
        let league_home_words = obs.contains_joined("比赛记录")
            || obs.contains_joined("最近5场比赛")
            || (obs.contains_joined("排名") && obs.contains_joined("赛程表"));
        let own_page = match screen {
            MenuScreen::LeaguePage => league_home_words,
            MenuScreen::LeagueSquadPage
            | MenuScreen::LeagueInfoPage
            | MenuScreen::ItemList
            | MenuScreen::PointsPage
            | MenuScreen::DifficultyPage => true,
            _ => false,
        };
        // AI 天梯「组别主页」专有词：该页与我的联赛主页几乎一样（都有组别/
        // 前往比赛），只有这组统计行是它独有的；且「天梯」两个字页面上并没有，
        // 只靠字面词会漏判（C# 2026-11-29 实机：站在该页启动我的联赛，共享决策
        // 把「前往比赛」当本模块主按钮按下，开了天梯的比赛）。
        let ai_ladder_home_words = has_ai_ladder_evidence(obs);
        // 「强证据」：只有别的模块才有的页面特征（活动页分类/活动卡、天梯分类/
        // 统计行）。它们比「通用确认弹窗」可靠得多——周活动主页带确认按钮，会被
        // 共享分类判成 HasConfirm，而 v2 的引导把共用比赛流程放在最前直接放行，
        // 于是照 HasConfirm 按 A（用户实机日志：首轮动作 WaitAfter(Confirm, 2000)，
        // 一次 B 都没按）。真正的赛前/赛中弹窗不会同屏出现这组活动/天梯特征词，
        // 所以强证据命中时应当压过「确认弹窗」放行，先 B 退回。
        if crate::match_brain::opponent_preview_layout(obs) {
            self.guide.reset();
            if !crate::match_brain::opponent_preview_ready(obs) {
                return BotAction::Wait(220);
            }
        }
        let other_strong =
            weekly_here || ai_ladder_home_words || classify_ai_ladder(obs) != AlScreen::None;
        // 其他模块残留页的证据：强证据 + 一些零散词（活动列表/种马/天梯）。
        let other_module = other_strong
            || obs.contains_joined("活动列表")
            || obs.contains_joined("挑战清单")
            || obs.contains_joined("种马")
            || obs.contains_joined("天梯");
        let attempts_before = self.guide.escape_attempts();
        if let Some(a) = self.guide.step(
            screen == MenuScreen::MainMenu,
            own_page,
            other_module,
            crate::hub_tiles::is_real_match_hub(obs, screen == MenuScreen::MatchHub),
            // 强证据命中时不吃「共用流程放行」：否则周活动页被判 HasConfirm 就
            // 直接按 A，永远轮不到 B 退回。
            shared_flow && !other_strong,
        ) {
            if self.guide.escape_attempts() != attempts_before {
                self.logs.push(format!(
                    "[我的联赛] 检测到其他模块残留页，按 B 返回上级菜单（{}/6）· 界面={screen:?} own={own_page} other={other_module} weekly={weekly_here}",
                    self.guide.escape_attempts()
                ));
            }
            return a;
        }
        // 待发动作队列先排空，但每拍核对分类（B8）：排队期间界面变了
        // （如已按 A 离开当前页），剩下的键不再属于当前界面，清掉交回决策。
        if !self.seq.is_empty() {
            if let Some(prev) = self.seq_screen {
                // 主菜单轮播/动画单帧 OCR 漏读闪成 Unknown 时不截断下×2→左×6→A 导航序列。
                if prev != screen && !(prev == MenuScreen::MainMenu && screen == MenuScreen::Unknown) {
                    self.seq.clear();
                }
            }
            if !self.seq.guard_page(obs, 0) {
                self.seq_screen = Some(screen);
            } else {
                if self.seq.reached_launch(obs) {
                    return BotAction::Wait(100);
                }
                if let Some(a) = self.seq.next() {
                    if self.phase == PurchasePhase::GoingPoints && self.nav_attempts > 0
                        && screen == MenuScreen::LeaguePage && self.seq.is_empty()
                        && a.is_confirm()
                    {
                        // The old route also submitted the entry. Reuse the same
                    // transition handling as a direct press; don't start over
                    // on the last still-visible home frame.
                    self.home_purchase_entry.submitted = true;
                    self.home_purchase_entry.waits = 0;
                }
                return a;
            }
            }
        }
        if let Some(action) = self.seq.finish_launch(obs, || {
            screen == MenuScreen::LeaguePage && Self::home_target_focused(obs)
        }) {
            if !action.is_confirm() {
                self.logs.push("[我的联赛] 归位后未核实左上卡片焦点，取消确认并重新定位".into());
            }
            return action;
        }
        self.seq_screen = Some(screen);
        if screen == self.last_screen {
            self.streak += 1;
        } else {
            self.streak = 0;
            self.last_screen = screen;
        }
        // 比赛上下文计时（OnlyKeyMatches 跳过倒计时起点）不再由本函数按首帧
        // InMatch 分类置位：单帧 OCR 抖动即启动 60 秒倒计时是误判源。
        // 起点改由引擎会话跟踪的开赛回调 `on_match_started` 定
        //（C# `MatchSessionTracker.StartedAt` 同款，须先见菜单 + 90s 冷却门控）；
        // 终场由 `on_match_ended` 清。单测用 `force_in_match_since_secs_ago` 拨表。
        // 关键比赛预告：弹窗置位；主页出现「关键比赛」字样置位（离开复位）。
        if screen == MenuScreen::KeyMatchDialog {
            self.next_match_is_key = true;
        }
        let key_hint = screen == MenuScreen::LeaguePage && obs.contains_joined("关键比赛");
        if key_hint && !self.key_match_announced {
            self.key_match_announced = true;
            self.next_match_is_key = true;
        } else if !key_hint {
            self.key_match_announced = false;
        }
        // 主页无响应自愈计数：真正推进（开赛/比赛中/关键弹窗/回菜单/比赛页）时复位。
        if matches!(
            screen,
            MenuScreen::MatchStartPage
                | MenuScreen::InMatch
                | MenuScreen::KeyMatchDialog
                | MenuScreen::MainMenu
                | MenuScreen::MatchHub
        ) {
            self.go_match_attempts = 0;
        }
        // 只打关键比赛：普通比赛杀进程跳过。
        if let Some(a) = self.handle_skip_normal_match(screen, obs, cfg) {
            return a;
        }
        // 满级自动换人（先于购买状态机，巡检期间独占流程）。
        if let Some(a) = self.handle_max_level_swap(screen, obs, cfg) {
            return a;
        }
        // 比赛页磁贴导航。
        if screen == MenuScreen::MatchHub && self.streak < crate::match_brain::NAV_ESCAPE_STREAK as i32 {
            if let Some(a) = self.handle_match_hub(obs) {
                return a;
            }
        }
        // 难度选择页。
        if screen == MenuScreen::DifficultyPage {
            return self.handle_difficulty(obs, cfg);
        }
        // 离开难度页：确认腿轮数与改选次数清零。
        self.difficulty_confirm_round = 0;
        self.clear_safe_difficulty();
        // 道具购买状态机（只在联赛主页/积分页/物品页介入）。
        if let Some(a) = self.handle_purchase(screen, obs, cfg) {
            return a;
        }
        // 通用流程。
        match screen {
            MenuScreen::MainMenu => {
                self.seq.enter_match_from_main_menu(obs)
            }
            MenuScreen::LeaguePage => {
                // A footer prompt is not evidence that the home card is selected.
                if obs.probes.has_pixels && crate::match_brain::has_my_league_home_layout(obs)
                    && crate::probes::league_home_button(&obs.words, "前往比赛").is_none()
                {
                    if !Seq::current_menu(obs) {
                        return BotAction::Wait(350);
                    }
                    self.home_label_misses += 1;
                    if self.home_label_misses >= 3 {
                        self.home_label_misses = 0;
                        self.logs.push("[我的联赛] 连续三帧未核实前往比赛按钮，返回上级重新定位".into());
                        return BotAction::Back.with_wait(2200);
                    }
                    return BotAction::Wait(350);
                }
                if self.go_match_attempts == 0 && Self::home_target_focused(obs) {
                    // One direct attempt; if the page does not advance, use the existing recovery.
                    self.go_match_attempts += 1;
                    BotAction::Confirm
                } else if obs.contains_any(&["前往比赛", "下个赛季"]) || crate::match_brain::is_league_season_end(obs) {
                    self.go_match()
                } else {
                    // 交回 MatchBrain::decide_league_page（合法子页可推进，异常页到阈值 B 自愈），不死等。
                    BotAction::Nothing
                }
            }
            MenuScreen::KeyMatchDialog | MenuScreen::PurchaseDialog => {
                // 关键比赛弹窗（Up+A 是唯一关法）与购买确认弹窗（焦点默认在取消，
                // 须 Up+A）都交给 MatchBrain 的专属处理；本场景盲按 A 会落在取消上。
                BotAction::Nothing
            }
            MenuScreen::HasConfirm => BotAction::Nothing,
            MenuScreen::MatchStartPage => BotAction::Confirm,
            MenuScreen::FullTime => {
                if crate::engine::popup_safety::fulltime_confirm_blocked(obs) {
                    BotAction::Wait(350)
                } else {
                    BotAction::Confirm
                }
            }
            // B1：比赛中不回 IdleTap——IdleTap 是死动作（只发中性状态），
            // 且会抢占 MatchBrain 的跳过/回放快按/无 HUD 快按/推进键决策。
            // 回 Nothing 把决策权交给 MatchBrain；它真在踢时自会回 IdleTap。
            MenuScreen::InMatch => BotAction::Nothing,
            // B4：暂停菜单不无条件按 B——MatchBrain 对 MatchPause 的决策本身
            // 就是 Back 时，引擎才置位 `skip_blocked_this_match`（见 trait
            // `note_match_pause_back`）；可跳时 MatchBrain 回 Confirm（对局获胜）
            // 或 Up+Confirm（确认跳过）。
            MenuScreen::MatchPause => BotAction::Nothing,
            MenuScreen::LeagueInfoPage | MenuScreen::LeagueSquadPage => BotAction::Back,
            MenuScreen::ItemList | MenuScreen::PointsPage => BotAction::Back,
            // G16：标题画面宽限改走引擎/共享层统一逻辑（`TitleGrace`，
            // 3 分钟流程记忆 + 30s/90s 两档）；本场景只交还 Nothing。
            MenuScreen::TitleScreen => BotAction::Nothing,
            MenuScreen::PaymentConfirm => BotAction::Back.with_wait(2600),
            // DifficultyPage 在上面已提前返回，这里不可达。
            MenuScreen::DifficultyPage => BotAction::Wait(1500),
            // 认不出的界面**不接管**：返回 Nothing 让引擎落到共享决策
            //（`MatchBrain::decide_unknown`：3 轮按 A 试探、6 轮按 B，
            // 比赛上下文按墙钟）。旧版这里 Wait(1500) 会把那条逃生短路，
            // 画面一错就永远干等——用户实机「识别到错误页面不会自己退出」。
            MenuScreen::Unknown => BotAction::Nothing,
            // MatchHub 正常由 `handle_match_hub` 接管，这里只是兜底（保持原节奏）。
            MenuScreen::MatchHub => BotAction::Wait(1500),
        }
    }
}


#[cfg(test)]
#[path = "my_league/tests_weekly_residual.rs"]
mod weekly_residual_tests;

#[cfg(test)]
#[path = "my_league/tests_difficulty_route.rs"]
mod league_difficulty_route_tests;

#[cfg(test)]
#[path = "my_league/tests_points_entry.rs"]
mod points_entry_tests;

#[cfg(test)]
#[path = "my_league/tests_exp_panel.rs"]
mod exp_panel_tests;
