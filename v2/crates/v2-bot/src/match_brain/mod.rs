//! MatchBrain：C# `MatchBrain`（Decide / Classify / Types + TrainingFrames）的 Rust 移植。
//!
//! 参考基线：main 分支 v1.2.3（`7528fe8`），含 668de24 的回放/过场快跳 fix。
//! 只读参考，不合并 main。
//!
//! # 移植口径
//!
//! - `decide()` 每 200ms 被引擎调一次；`screen_streak` 是“连续同页帧数”，首见为 0。
//! - 比赛上下文（`in_match_recently`）与掉线重登窗口用 `Instant` 按真实毫秒算
//!   （90s / 100s，与 C# `MatchShared::MatchContext` / `LoginRecovery` 同口径），
//!   不用 tick 计数近似；水印宽限仍按 C# 的轮数（`WATERMARK_WAIT_GRACE_STREAK`）。
//! - C# 的 `MatchAction{Kind, WaitMs}` 在 Rust 契约里只剩一个 `BotAction`：
//!   按 A 的分支返回 `BotAction::Confirm`（拍间等待由引擎的 200ms 节拍负责）；
//!   纯等待的分支原样返回 `BotAction::Wait(ms)`，毫秒数与 C# 一致。
//! - C# 里一个动作内做完的多步序列（上移+A、下→右→A、主菜单下×2→左×6→A、
//!   上→A→B 换招）在 Rust 里拆成内部动作队列，按 200ms 一拍依次发出；
//!   页面变了就丢弃队列。
//!
//! # 已知缺口（Observation 里没有的输入）
//!
//! - **像素**：`Observation` 只有 OCR 词 + YOLO 检测 + `mostly_black`，没有帧像素，
//!   所以 `ScreenProbe` 的四条像素探针（右下蓝推进键、草地绿、右上角内容、
//!   整幅亮色）与“跳过比赛”横幅的绿勾核验都跑不了：
//!   - `skip_ready` 只按词证据（“跳过比赛”+ 非挑战 toast），与 C# `frame == null`
//!     分支同义；绿草皮像素 alone 永远触发不了它（2026-12 fix 的核心安全边界）。
//!   - `classify()` 默认三项像素探针全为 false；引擎拿到像素后再走
//!     [`MatchBrain::classify_with_probes`] / [`MatchBrain::decide_with_probes`]。
//! - **PopupBrain**：还没落地。`HasConfirm` 里多按钮弹窗（btn_confirm ≥ 2）
//!   返回 `BotAction::Nothing` 交给 PopupBrain；取消类单按钮弹窗先按 C# 旧规则
//!   上移+A（`ConfirmRepositionRounds` 轮未变改直接 A），高光方向等 PopupBrain
//!   落地后再接。
//! - **标题画面宽限**（`MatchShared::TitleGrace`，30s/90s）：属于场景/引擎层，
//!   不在 MatchBrain 内；`TitleScreen` 在此直接返回 `PressX`，引擎层必须先过宽限。

use std::cell::OnceCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::{BotAction, Observation, Word};

/// 状态判定 / 点击目标的最低检测置信度（C# `MinScore`，默认 0.45）。
pub const MIN_SCORE: f32 = 0.45;
/// 同一界面连续该轮数后操作退避放慢（C# `StuckStreak`）。
pub const STUCK_STREAK: u32 = 8;
/// 导航类界面连续该轮数仍无进展时升级为周期性 B 逃生（C# `NavEscapeStreak`）。
pub const NAV_ESCAPE_STREAK: u32 = 20;
/// B 逃生连续失败这么多次后升级为“上 → A → B”换招（C# `BackFailEscalations`）。
pub const BACK_FAIL_ESCALATIONS: u32 = 3;
/// HasConfirm 弹窗连续该轮数仍无进展时周期性 B 逃生（C# `ConfirmEscapeStreak`）。
pub const CONFIRM_ESCAPE_STREAK: u32 = 30;
/// 无特征界面（非比赛上下文）连续该轮数后 B 逃生（C# `UnknownEscapeStreak`）。
pub const UNKNOWN_ESCAPE_STREAK: u32 = 6;
/// 高光挪格连续该轮数画面仍不变 → 改用直接 A（C# `ConfirmRepositionRounds`）。
pub const CONFIRM_REPOSITION_ROUNDS: u32 = 2;
/// 水印页最多只等这么多轮再不按键地干等（C# `WatermarkWaitGraceStreak`）。
pub const WATERMARK_WAIT_GRACE_STREAK: u32 = 20;
/// 认不出的界面连续该轮数后按一次 A 试探（C# `UnknownProbeAStreak`）。
pub const UNKNOWN_PROBE_A_STREAK: u32 = 3;
/// 标题页前几轮走“下→右→A”登录序列的轮数上限（C# `BootLoginNavRounds`）。
pub const BOOT_LOGIN_NAV_ROUNDS: u32 = 3;
/// 比赛上下文中的无特征逃生轮数（C# `UnknownEscapeStreakInMatch`）。
pub const UNKNOWN_ESCAPE_STREAK_IN_MATCH: u32 = 30;
/// 比赛上下文里“认不出但确实有字”的画面按过场快按 A 的词数上限
/// （C# `UnknownCutsceneMaxWords`，668de24 由 5 放宽到 12）。
pub const UNKNOWN_CUTSCENE_MAX_WORDS: usize = 12;
/// 比赛中超时逃生轮数（C# `InMatchEscapeStreak`，约 30 分钟）。
/// 轮数口径已由墙钟取代（见 `IN_MATCH_ESCAPE_DURATION`），仅作对照保留。
pub const IN_MATCH_ESCAPE_STREAK: u32 = 300;
/// 导航逃生按墙钟：C# `NavEscapeStreak` = 20 轮 × 每轮约 3~5s ≈ 60~100s，取中值。
pub const NAV_ESCAPE_DURATION: Duration = Duration::from_secs(75);
/// 比赛上下文无特征逃生按墙钟：C# `UnknownEscapeStreakInMatch` = 30 轮 ≈ 2 分钟。
pub const UNKNOWN_ESCAPE_IN_MATCH_DURATION: Duration = Duration::from_secs(120);
/// 比赛中超时逃生按墙钟：C# `InMatchEscapeStreak` = 300 轮 ≈ 30 分钟。
pub const IN_MATCH_ESCAPE_DURATION: Duration = Duration::from_secs(1800);
/// 两次 B 逃生之间的最小间隔（C# 每 5 轮一 B ≈ 15~25s；Rust 一拍约 0.4~0.7s，
/// 不节流会在阈值后每拍都按 B——比赛中 B 是铲球键）。
pub const ESCAPE_BACK_MIN_INTERVAL: Duration = Duration::from_secs(10);
/// 比赛上下文窗口：最近 90s 见过比赛画面或起始页（C# `MatchShared::MatchContext`）。
pub const MATCH_CONTEXT_WINDOW: Duration = Duration::from_secs(90);
/// 掉线重登窗口：最近 100s 见过标题页或未登录页（C# `MatchShared::LoginRecovery`）。
pub const LOGIN_RECOVERY_WINDOW: Duration = Duration::from_secs(100);

/// 难度选项（单一真源见 `crate::screen_predicates::DIFFICULTIES`）。
pub use crate::screen_predicates::DIFFICULTIES;

/// 底部推进键词表（C# `PushWords`）。
pub const PUSH_WORDS: [&str; 24] = [
    "下一步",
    "下一步骤",
    "点击继续",
    "继续比赛",
    "继续",
    "确认",
    "确定",
    "开始比赛",
    "开赛",
    "开始",
    "进入比赛",
    "进入",
    "前往比赛",
    "前往",
    "领取",
    "接受",
    "跳过",
    "NEXT",
    "START",
    "CONTINUE",
    "CONFIRM",
    "PLAY",
    "ENTER",
    "SKIP",
];

/// 比赛中覆盖层上的推进键（C# `InMatchPushWords`）。
pub(super) const IN_MATCH_PUSH_WORDS: [&str; 7] = [
    "下一步",
    "下一步骤",
    "继续比赛",
    "继续",
    "确认",
    "确定",
    "领取",
];

/// 水印 / 版本号片段（C# `InputLivenessProbe::WatermarkFragments`）。
pub(super) const WATERMARK_FRAGMENTS: [&str; 9] = [
    "实况足球",
    "efootball",
    "proevolutionsoccer",
    "pes",
    "konami",
    "football",
    "online",
    "手游",
    "版本",
];

/// YOLO 类别 id（`v2_vision::YOLO_CLASSES_11` 的下标；见 `yolo_class_ids_match` 测试）。
#[allow(dead_code)]
pub(super) const CLASS_PLAYER_CARD: i32 = 0;
pub(super) const CLASS_BTN_BACK: i32 = 1;
pub(super) const CLASS_BTN_CONFIRM: i32 = 2;
pub(super) const CLASS_MAIN_MENU: i32 = 3;
pub(super) const CLASS_ITEM_ROW: i32 = 4;
pub(super) const CLASS_POPUP_PANEL: i32 = 5;
#[allow(dead_code)]
pub(super) const CLASS_BUTTON_FOCUSED: i32 = 6;
#[allow(dead_code)]
pub(super) const CLASS_EVENT_CARD: i32 = 7;
#[allow(dead_code)]
pub(super) const CLASS_REWARD_CLAIMED: i32 = 8;
pub(super) const CLASS_LOADING_INDICATOR: i32 = 9;
pub(super) const CLASS_SKIP_PROMPT: i32 = 10;

/// 界面类型（C# `MatchScreen` + 两个 Rust 侧细分：`Watermark` / `Black`）。
///
/// C# 里水印页与黑屏都判 `Unknown`，由 `Decide` 的 Unknown 分支内部分流；
/// Rust 在 `classify` 里就把它们拆出来，让 `decide` 的分支更直观，判定顺序与
/// C# 完全一致（水印 / 黑屏只在其它规则都不命中、即本应判 `Unknown` 时才认）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageKind {
    /// 无特征界面（过场 / 加载等）。
    Unknown,
    /// 游戏主菜单。
    MainMenu,
    /// 比赛页。
    MatchHub,
    /// 物品列表页。
    ItemList,
    /// 存在确定 / 下一步按钮的页面（弹窗、比赛日结果等）。
    HasConfirm,
    /// 我的联赛内部页面。
    LeaguePage,
    /// 比赛进行中。绝不按 B——B 在比赛中是铲球键。
    InMatch,
    /// 全场结束。
    FullTime,
    /// 我的联赛积分页。
    PointsPage,
    /// 物品使用（购买）确认弹窗。
    PurchaseDialog,
    /// 选择赛事等级页（难度选择）。
    DifficultyPage,
    /// 我的联赛·首发站位页。
    LeagueSquadPage,
    /// 关键比赛弹窗。
    KeyMatchDialog,
    /// 比赛起始页。
    MatchStartPage,
    /// 游戏启动标题画面。
    TitleScreen,
    /// 「我的联赛」说明页（整幅白底文档）。
    LeagueInfoPage,
    /// 比赛内暂停菜单。
    MatchPause,
    /// eFootball 2027 启动标题页。
    BootSplash,
    /// 抽取界面。
    GachaPage,
    /// 付款确认弹窗。
    PaymentConfirmDialog,
    /// 未登录页。
    NotLoggedIn,
    /// 登录后公告白页。
    AnnouncementPage,
    /// 「比赛历史」页。
    MatchHistory,
    /// New Playing Style 活动奖励网格页。
    CampaignGridPage,
    /// 只有水印（游戏名 / 版本号）的加载页。
    Watermark,
    /// 0 词且基本全黑（捕获黑屏 / 驱动异常）。
    Black,
}

impl PageKind {
    /// 稳定页面类型码（供前端与诊断工具类型化消费，不依赖中文显示文案）。
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::MainMenu => "main_menu",
            Self::MatchHub => "match_hub",
            Self::ItemList => "item_list",
            Self::HasConfirm => "has_confirm",
            Self::LeaguePage => "league_page",
            Self::InMatch => "in_match",
            Self::FullTime => "full_time",
            Self::PointsPage => "points_page",
            Self::PurchaseDialog => "purchase_dialog",
            Self::DifficultyPage => "difficulty_page",
            Self::LeagueSquadPage => "league_squad",
            Self::KeyMatchDialog => "key_match_dialog",
            Self::MatchStartPage => "match_start",
            Self::TitleScreen => "title_screen",
            Self::LeagueInfoPage => "league_info",
            Self::MatchPause => "match_pause",
            Self::BootSplash => "boot_splash",
            Self::GachaPage => "gacha",
            Self::PaymentConfirmDialog => "payment_confirm",
            Self::NotLoggedIn => "not_logged_in",
            Self::AnnouncementPage => "announcement",
            Self::MatchHistory => "match_history",
            Self::CampaignGridPage => "campaign_grid",
            Self::Watermark => "watermark",
            Self::Black => "black",
        }
    }

    /// 界面中文名（C# `MatchScreenNames::Describe`）。
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Unknown => "识别中",
            Self::MainMenu => "主菜单",
            Self::MatchHub => "比赛页",
            Self::ItemList => "物品列表",
            Self::HasConfirm => "确认/下一步页",
            Self::LeaguePage => "联赛主页",
            Self::InMatch => "比赛中",
            Self::FullTime => "全场结束",
            Self::PointsPage => "积分页",
            Self::PurchaseDialog => "购买确认弹窗",
            Self::DifficultyPage => "难度选择页",
            Self::LeagueSquadPage => "首发站位页",
            Self::KeyMatchDialog => "关键比赛弹窗",
            Self::MatchStartPage => "开赛确认页",
            Self::TitleScreen => "启动标题页",
            Self::LeagueInfoPage => "联赛说明页",
            Self::MatchPause => "比赛暂停菜单",
            Self::BootSplash => "登录标题页",
            Self::GachaPage => "抽卡页",
            Self::PaymentConfirmDialog => "付款确认弹窗",
            Self::NotLoggedIn => "未登录页",
            Self::AnnouncementPage => "登录公告页",
            Self::MatchHistory => "比赛历史页",
            Self::CampaignGridPage => "活动奖励页",
            Self::Watermark => "水印加载页",
            Self::Black => "黑屏",
        }
    }
}

/// `classify` / `decide` 的像素探针输入（定义见 [`crate::probes::ScreenProbes`]，
/// 这里重导出以保持既有调用点不变）。
pub use crate::probes::ScreenProbes;

/// 共享决策大脑（C# `MatchBrain` 的 Rust 版，有状态：流程记忆 + 连续轮数 + 动作队列）。
#[derive(Debug)]
pub struct MatchBrain {
    /// 上一拍的界面。
    last_page: Option<PageKind>,
    /// 连续同界面帧数（首见为 0，对应 C# `screenStreak`）。
    screen_streak: u32,
    unknown_early_confirm_used: bool,
    /// 最近一次见到 `InMatch` 的时刻。
    last_in_match_at: Option<Instant>,
    /// 最近一次见到 `MatchStartPage` 的时刻。
    last_match_start_at: Option<Instant>,
    /// 最近一次见到 `BootSplash` 的时刻。
    last_boot_splash_at: Option<Instant>,
    /// 最近一次见到 `NotLoggedIn` 的时刻。
    last_not_logged_in_at: Option<Instant>,
    /// 是否允许“跳过比赛”全链路（C# `allowMatchSkip`，默认开）。
    allow_match_skip: bool,
    /// 待发出的多步动作序列（上移+A / 下→右→A / 下×2→左×6→A / 上→A→B）。
    queue: VecDeque<BotAction>,
    /// 队列所属的界面；页面变了就丢弃队列。
    queue_ctx: Option<PageKind>,
    /// Position-independent OCR identity for a popup-owned sequence.
    queue_dialog_text: Option<Vec<String>>,
    main_menu_lowered: bool,
    /// 当前同页 streak 的起始时刻（墙钟逃生用：B9）。
    streak_since: Option<Instant>,
    /// 上次 B 逃生的时刻（墙钟节流用：B9）。
    escape_back_at: Option<Instant>,
    /// 当前同页已按过几次 B 逃生（换招升级计数，页面变了清零）。
    escape_back_count: u32,
    /// 上一拍 OCR 内容签名（P1-2：同名界面但内容变了也要重置 streak）。
    last_visual_signature: Option<VisualSignature>,
    /// 是否正处在赛后结算链（P1-1：见过 FullTime 或结算证据页、尚未回到菜单）。
    /// 链上禁用 HasConfirm 的周期性 B 逃生（B 只退回上一页，A 又点回来 = 死循环）。
    in_settlement_chain: bool,
    /// 界面判定最低检测置信度（G38：`config.yolo.classify_score`，
    /// 默认 `MIN_SCORE` = 0.45；引擎在 `new` 与热更新时注入）。
    min_score: f32,
}

impl Default for MatchBrain {
    fn default() -> Self {
        Self::new()
    }
}

/// Complete context read by the page classifier outside the frame itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageClassifierContext {
    score_bits: u32,
    login_recovery: bool,
    recently_in_match: bool,
}

impl MatchBrain {
    /// 新建一个大脑（`allow_match_skip` 默认开）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_page: None,
            screen_streak: 0,
            unknown_early_confirm_used: false,
            last_in_match_at: None,
            last_match_start_at: None,
            last_boot_splash_at: None,
            last_not_logged_in_at: None,
            allow_match_skip: true,
            queue: VecDeque::new(),
            queue_ctx: None,
            queue_dialog_text: None,
            main_menu_lowered: false,
            streak_since: None,
            escape_back_at: None,
            escape_back_count: 0,
            last_visual_signature: None,
            in_settlement_chain: false,
            min_score: MIN_SCORE,
        }
    }

    /// 复位全部内部状态（流程记忆、连续轮数、动作队列）。
    /// `min_score`（G38 注入的配置值）保留，不随复位丢掉。
    pub fn reset(&mut self) {
        let min_score = self.min_score;
        *self = Self::new();
        self.min_score = min_score;
    }

    /// 注入界面判定最低置信度（G38：引擎读 `config.yolo.classify_score`）。
    pub fn set_min_score(&mut self, score: f32) {
        if score.is_finite() && score > 0.0 && score <= 1.0 {
            self.min_score = score;
        }
    }

/// 某 YOLO 类别的检出数（`score >= self.min_score`，G38）。
    fn count_scored(&self, obs: &Observation, class: i32) -> usize {
        obs.detects
            .iter()
            .filter(|d| d.c == class && d.s >= self.min_score)
            .count()
    }

    /// 开关“跳过比赛”全链路（C# `allowMatchSkip` 的安全阀，默认开）。
    pub fn set_allow_match_skip(&mut self, allow: bool) {
        self.allow_match_skip = allow;
    }

    /// 最近 90s 内是否见过比赛画面或起始页（C# `MatchShared::MatchContext`）。
    #[must_use]
    pub fn in_match_recently(&self) -> bool {
        let now = Instant::now();
        self.last_in_match_at
            .is_some_and(|t| now.duration_since(t) <= MATCH_CONTEXT_WINDOW)
            || self
                .last_match_start_at
                .is_some_and(|t| now.duration_since(t) <= MATCH_CONTEXT_WINDOW)
    }

    /// 刚确认完赛前页（球场/阵容/球衣）且尚未看到比赛中画面（≤60s）：
    /// 此时出现的无 HUD 3D 过场（下大巴/更衣室/通道）可在「跳过 A >」出现前直接按 A。
    #[must_use]
    pub(crate) fn in_pre_kickoff_window(&self) -> bool {
        let now = Instant::now();
        self.last_match_start_at.is_some_and(|start| {
            now.duration_since(start) <= Duration::from_secs(60)
                && self.last_in_match_at.is_none_or(|m| start >= m)
        })
    }

    /// 最近 100s 内是否见过标题页或未登录页（C# `MatchShared::LoginRecovery`）。
    #[must_use]
    pub fn login_recovery(&self) -> bool {
        let now = Instant::now();
        self.last_boot_splash_at
            .is_some_and(|t| now.duration_since(t) <= LOGIN_RECOVERY_WINDOW)
            || self
                .last_not_logged_in_at
                .is_some_and(|t| now.duration_since(t) <= LOGIN_RECOVERY_WINDOW)
    }

    /// 当前连续同界面帧数（首见为 0）。
    #[must_use]
    pub fn screen_streak(&self) -> u32 {
        self.screen_streak
    }

    /// 是否正处在赛后结算链（P1-1：见过 FullTime 或结算证据页、尚未回到菜单）。
    #[must_use]
    pub fn in_settlement_chain(&self) -> bool {
        self.in_settlement_chain
    }

/// 测试/诊断钩子：把当前同页 streak 的起始时刻与上次 B 逃生时刻往前拨
    /// `duration`（模拟墙钟流逝；真实运行不调）。streak 未建立时无动作。
    pub fn advance_streak_clock(&mut self, duration: Duration) {
        if let Some(since) = self.streak_since {
            self.streak_since = Some(since.checked_sub(duration).unwrap_or(since));
        }
        if let Some(last) = self.escape_back_at {
            self.escape_back_at = Some(last.checked_sub(duration).unwrap_or(last));
        }
    }

    /// 墙钟 B 逃生（B9）：当前同页已持续 `threshold` 且距上次 B 逃生
    /// ≥ `ESCAPE_BACK_MIN_INTERVAL` 时按一次 B；连续 B 逃生达到换招次数后
    /// 升级为“上 → A → B”（与 [`Self::periodic_back`] 同款升级规则）。
    /// 未到阈值 / 在节流内返回 `None`（调用方继续原有逻辑，不盲等）。
    fn timed_escape(&mut self, ctx: PageKind, threshold: Duration, has_pixels: bool) -> Option<BotAction> {
        let since = self.streak_since?;
        if since.elapsed() < threshold {
            return None;
        }
        if let Some(last) = self.escape_back_at {
            if last.elapsed() < ESCAPE_BACK_MIN_INTERVAL {
                return None;
            }
        }
        self.escape_back_at = Some(Instant::now());
        let k = self.escape_back_count;
        self.escape_back_count += 1;
        let escalate = !has_pixels
            && k >= BACK_FAIL_ESCALATIONS - 1
            && (k - (BACK_FAIL_ESCALATIONS - 1)).is_multiple_of(BACK_FAIL_ESCALATIONS);
        if escalate {
            // C# `GamepadBackAfterConfirm, 3000`（Up 250ms 间隔同 `PadUpConfirm` 口径）。
            Some(self.start_sequence(
                ctx,
                &[
                    BotAction::DpadUp.with_wait(250),
                    BotAction::Confirm,
                    BotAction::Back.with_wait(3000),
                ],
            ))
        } else {
            // C# `GamepadBack, 2400`。
            Some(BotAction::Back.with_wait(2400))
        }
    }
}

impl MatchBrain {
    /// 界面分类（C# `MatchBrain::Classify`，像素探针全按 false）。
    ///
    /// 分类顺序与 C# 一致（弹窗先于比赛、终场先于比赛、掉线链先于菜单）。
    /// 角区兜底（右上角有内容 → `InMatch`）用内部流程记忆门控：最近 90s 没见过
    /// 比赛才不开这条兜底，与 C# 引擎层传 `MatchContext` 同义。
    #[must_use]
    pub fn classify(&self, obs: &Observation) -> PageKind {
        self.classify_with_probes(obs, &ScreenProbes::default())
    }

    pub(crate) fn page_classifier_context(&self) -> PageClassifierContext {
        PageClassifierContext {
            score_bits: self.min_score.to_bits(),
            login_recovery: self.login_recovery(),
            recently_in_match: self.in_match_recently(),
        }
    }

    /// 界面分类（带像素探针输入）。
    #[must_use]
    pub fn classify_with_probes(&self, obs: &Observation, probes: &ScreenProbes) -> PageKind {
        self.classify_page(obs, probes, true)
    }

    #[cfg(test)]
    pub(crate) fn classify_without_same_frame_reuse(
        &self, obs: &Observation, probes: &ScreenProbes,
    ) -> PageKind {
        self.classify_page(obs, probes, false)
    }

    fn classify_page(
        &self, obs: &Observation, probes: &ScreenProbes, reuse_text: bool,
    ) -> PageKind {
        let lines = text_lines(obs);
        // The line strings already contain the same per-word normalization
        // and order as compact_joined. Only build this lookup for this call.
        let joined = OnceCell::<String>::new();
        let lower = OnceCell::<String>::new();
        let contains_text = |needle: &str| {
            if reuse_text {
                let text = joined.get_or_init(|| lines.iter().map(|line| line.text.as_str()).collect());
                contains_compact(text, needle, Some(&lower))
            } else {
                contains(obs, needle)
            }
        };
        let count = |class: i32| self.count_scored(obs, class);

        if is_login_reward_overlay(obs) {
            return PageKind::HasConfirm;
        }

        // 难度选择页标题置顶：覆盖在联赛主页上，不先判会被 LeaguePage 抢走。
        if lines.iter().any(|l| {
            !probes.dialog_panel_on_black
                && !probes.unlabelled_popup_button
                && !contains_text("付款确认")
                && !is_key_match_dialog(obs)
                && l.center_y < 0.15
                && l.text.contains("选择赛事等级")
        }) {
            return PageKind::DifficultyPage;
        }
        // A post-match points receipt may list “关键比赛：胜” in its details.
        // It is a single-confirm overlay, not the next key-match prompt.
        if crate::popup_brain::PopupBrain::is_league_points_award(obs) {
            return PageKind::HasConfirm;
        }
        // 关键比赛弹窗：必须先于 MatchHub 兜底。
        if is_key_match_dialog(obs) {
            return PageKind::KeyMatchDialog;
        }
        // 付款确认弹窗：必须先于 LeagueSquadPage / MatchStartPage / HasConfirm。
        if contains_text("付款确认") {
            return PageKind::PaymentConfirmDialog;
        }
        // 「要覆盖目前的物品吗？」或「使用物品 + 取消」购买确认弹窗。
        if crate::screen_predicates::is_purchase_dialog_text(obs) {
            return PageKind::PurchaseDialog;
        }
        // 我的联赛·首发站位页：先于 btn_confirm / LeaguePage 兜底。
        if crate::screen_predicates::is_league_squad_page_text(obs) {
            return PageKind::LeagueSquadPage;
        }
        if crate::screen_predicates::verified_league_postmatch_next(obs) {
            return PageKind::HasConfirm;
        }
        if crate::screen_predicates::verified_league_overview_back(obs) {
            return PageKind::LeagueInfoPage;
        }
        if match_start_from_text(obs, contains_text, |label| {
            lines.iter().any(|line| line.center_y > 0.80 && line.text.contains(label))
        }) {
            return PageKind::MatchStartPage;
        }
        // ---- 防掉线重登链 ----
        // 抽取界面。
        if contains_text("有限次数抽取") || (contains_text("查看全部") && contains_text("名球员"))
        {
            return PageKind::GachaPage;
        }
        // 登录后公告白页。
        if contains_text("官方网站问题") || contains_text("深表歉意") {
            return PageKind::AnnouncementPage;
        }
        // 未登录页：先于一切菜单判定。
        if contains_text("未登录") || contains_text("网络环境") {
            return PageKind::NotLoggedIn;
        }
        // New Playing Style 活动奖励网格页（标题在页首 y<0.35，不门控重登窗口）。
        if lines.iter().any(|l| {
            l.center_y < 0.35
                && strip_spaces(&l.text)
                    .to_lowercase()
                    .contains("playingstyle")
        }) && (contains_text("继续")
            || has_ok_button(obs)
            || contains_text("下一步")
            || contains_text("确定"))
        {
            return PageKind::CampaignGridPage;
        }
        // 掉线重登后的弹窗链：只认推进按钮词，必须 loginRecovery 门控，且不抢占已知菜单页。
        if self.login_recovery()
            && !has_main_menu_nav_bar(obs)
            && !has_weekly_evidence(obs)
            && !is_match_hub(obs)
            && (contains_text("继续")
                || has_ok_button(obs)
                || contains_text("下一步")
                || contains_text("确定"))
        {
            return PageKind::HasConfirm;
        }
        // eFootball 2027 标题页。
        if has_boot_splash_prompt(obs)
            || (self.login_recovery()
                && count(CLASS_MAIN_MENU) == 0
                && !has_main_menu_nav_bar(obs)
                && obs.word_count() <= 8
                && contains_text("footbal"))
        {
            return PageKind::BootSplash;
        }
        // 游戏启动设定窗（画面模式 / 分辨率）：默认光标在确认，按 A 保留设置继续。
        if contains_text("画面模式") || contains_text("分辨率") {
            return PageKind::HasConfirm;
        }
        // 标题画面：几乎只有 eFootball 标志 + X 提示（纯 ASCII，无中文）。
        if crate::screen_predicates::is_title_screen_text(obs) {
            return PageKind::TitleScreen;
        }
        let non_main_menu_guard = crate::screen_predicates::is_non_main_menu_guard(obs);
        if !non_main_menu_guard
            && count(CLASS_BTN_CONFIRM) == 0
            && obs.popup_buttons.is_empty()
            && !probes.dialog_panel_on_black
            && !probes.unlabelled_popup_button
            && count(CLASS_MAIN_MENU) >= 1
        {
            return PageKind::MainMenu;
        }
        let item_row_yolo_ok = crate::screen_predicates::is_item_row_yolo_ok(
            obs,
            count(CLASS_ITEM_ROW),
            count(CLASS_BTN_BACK),
            count(CLASS_BTN_CONFIRM),
        );
        if has_item_list_focus(obs) || has_league_item_list_layout(obs) || item_row_yolo_ok {
            return PageKind::ItemList;
        }
        // 全场结束：优先于一切比赛判定。
        if crate::screen_predicates::is_full_time_header(obs) {
            return PageKind::FullTime;
        }
        // 比赛暂停菜单：先于“比赛回放”→ HasConfirm 弹窗判定。
        if crate::screen_predicates::is_match_pause_text(obs) {
            return PageKind::MatchPause;
        }
        // 难度选择页兜底：标题漏读时用确认按钮 + 纵向难度名列表识别。
        if count(CLASS_BTN_CONFIRM) >= 1 && has_difficulty_list(obs) {
            return PageKind::DifficultyPage;
        }
        // 比赛历史页：先于通用 btn_confirm 兜底。
        if crate::screen_predicates::is_match_history_page(obs) {
            return PageKind::MatchHistory;
        }
        // 购买后的「使用物品 / OK」纯告知回执：绝不可落入 DivisionHome / LeaguePage / MatchHub 兜底。
        if crate::screen_predicates::is_post_purchase_item_receipt(obs) {
            return PageKind::HasConfirm;
        }
        // AI 排位提前晋级「跳过剩余比赛」确认弹窗：绝不可被背景「比赛场次」/「联赛」拉回 DivisionHome / MatchHub。
        if crate::screen_predicates::is_ladder_skip_modal(obs) {
            return PageKind::HasConfirm;
        }
        // Division history contains real scores. Never start a match from its scoreboard.
        if contains_text("当前积分") && contains_text("比赛场次")
            && (contains_text("组别分布") || obs.probes.ladder_skip_focus.is_some())
            && crate::scenarios::ai_ladder::parse_division(obs).is_some()
            && (obs.contains_joined("前往比赛") || obs.contains_joined("前往比賽"))
            && !crate::scenarios::ai_ladder::popup_on_top(obs)
        {
            return PageKind::LeaguePage;
        }
        // 确认按钮优先于比赛判定（剔除“跳过比赛✅”横幅右端的绿勾误检）。
        let mut confirm_btns = count(CLASS_BTN_CONFIRM);
        if contains_text("跳过比赛") {
            confirm_btns = confirm_btns.saturating_sub(banner_corner_confirms(obs, self.min_score));
        }
        if confirm_btns >= 1 {
            let popup_words = contains_text("取消")
                || contains_text("关闭")
                || contains_text("确定")
                || contains_text("确认")
                || contains_text("下一步")
                || contains_text("今天的进球")
                || contains_text("比赛回放");
            if !popup_words
                && probes.pitch_like
                && has_scoreboard(obs)
                && !is_difficulty_choice(obs)
                && !is_game_settings_dialog(obs)
            {
                return PageKind::InMatch;
            }
            return PageKind::HasConfirm;
        }
        // 赛中 / 赛后弹窗：先于比赛判定。
        if contains_text("今天的进球") || contains_text("比赛回放") {
            return PageKind::HasConfirm;
        }
        // 前景弹窗兜底：YOLO 漏检 btn_confirm 时，仍避免穿透到 InMatch / LeaguePage / MatchHub / MainMenu。
        if crate::screen_predicates::is_foreground_modal_fallback(obs) {
            return PageKind::HasConfirm;
        }
        // 我的联赛积分页。
        if lines
            .iter()
            .any(|l| l.center_y < 0.2 && l.text.contains("我的联赛积分"))
            && (contains_text("租借球员") || probes.league_points_focus.is_some())
        {
            return PageKind::PointsPage;
        }
        // 比赛主判据①：左上比分框。
        if has_scoreboard(obs) {
            return PageKind::InMatch;
        }
        // 「我的联赛」说明页（整幅白底文档）：先于一切 LeaguePage 判定。
        if probes.mostly_light_page && obs.word_count() >= 5 {
            return PageKind::LeagueInfoPage;
        }
        // 草地绿守卫：画面还是球场 → 一律按比赛中处理。
        if probes.pitch_like {
            return PageKind::InMatch;
        }
        // 联赛主页右上角的「最近5场比赛」不是比赛入口标题。
        if is_league_season_end(obs) || has_my_league_home_layout(obs) {
            return PageKind::LeaguePage;
        }
        // 比赛选择页。
        if is_match_hub(obs) {
            return PageKind::MatchHub;
        }
        // 我的联赛主页 OCR 兜底。
        if contains_text("前往比赛") || contains_text("下个赛季") {
            return PageKind::LeaguePage;
        }
        // 比赛页无 YOLO 训练特征时的兜底。
        let has_my_league = lines.iter().any(|l| {
            let s = strip_spaces(&l.text);
            s.contains("我的联赛")
                && !s.contains("我的联赛物品")
                && !s.contains("我的联赛积分")
                && !s.contains("我的联赛奖励")
                && !s.contains("我的联赛介绍")
                && !s.contains("我的联赛简介")
        });
        let has_exit = lines
            .iter()
            .any(|l| strip_spaces(&l.text).contains("退出游戏"));
        if has_my_league
            && !has_exit
            && !probes.dialog_panel_on_black
            && !probes.unlabelled_popup_button
            && !obs.contains_any(&["比赛历史", "赛季记录", "赛季纪录"])
        {
            return PageKind::MatchHub;
        }
        // 主菜单导航条 OCR 兜底。
        if has_main_menu_nav_bar(obs) {
            return PageKind::MainMenu;
        }
        // 联赛内部页兜底：显式排除其它模块页与主菜单「我的球队 / 横幅设置」等子页。
        let other_module_page = crate::screen_predicates::is_other_module_btn_back_excluded(obs)
            || (contains_text("我的球队") && !contains_text("前往比赛"));
        // 与 classify_menu 一致，返回框叠加纯性能浮层不能证明已进入联赛。
        if !other_module_page
            && !probes.dialog_panel_on_black
            && !probes.unlabelled_popup_button
            && obs.popup_buttons.is_empty()
            && count(CLASS_BTN_BACK) >= 1
            && obs.words.iter().any(|w| w.text.chars().any(|c| c >= '\u{2E80}'))
        {
            return PageKind::LeaguePage;
        }
        // 比赛辅助判据②：右上角有内容（须有比赛上下文门控）。
        if probes.top_right_has_content && self.in_match_recently() {
            return PageKind::InMatch;
        }
        // 其它规则都不命中：黑屏 / 水印页 / 无特征。
        if obs.word_count() == 0 && obs.mostly_black {
            return PageKind::Black;
        }
        if is_watermark_page(obs) {
            return PageKind::Watermark;
        }
        PageKind::Unknown
    }

    /// 训练素材主动收集（C# `MatchBrain::CollectTrainingFrame`，fork 侧 v8.1.1）。
    ///
    /// 只产出 tag + 说明，不读回、不改任何判定/动作。优先级：弹窗盖主菜单 >
    /// 真主菜单 > 周活动卡片 > 锦标赛卡片 > 比赛选择页 > 联赛主页；每帧至多一类。
    #[must_use]
    pub fn collect_training_frame(
        &self,
        obs: &Observation,
    ) -> Option<(&'static str, &'static str)> {
        let nav_bar = has_main_menu_nav_bar(obs);
        let has_confirm = count_class_scored(obs, CLASS_BTN_CONFIRM, self.min_score) >= 1;

        // ① 弹窗盖住真主菜单：导航条可见 + 确认按钮 / 弹窗标题词同屏。
        let popup_word = contains(obs, "覆盖目前的物品")
            || contains(obs, "关键比赛")
            || contains(obs, "确认")
            || contains(obs, "使用物品");
        if nav_bar && (has_confirm || popup_word) {
            return Some((
                "train_popup_over_menu",
                "弹窗盖主菜单：导航条 + 确认按钮/弹窗词同屏（补遮挡主菜单样本）",
            ));
        }
        // ② 真主菜单导航条（干净、无弹窗）。
        if nav_bar {
            return Some((
                "train_main_menu",
                "真主菜单导航条：游戏主菜单/商店/学院 三词同屏（补 main_menu 正样本）",
            ));
        }
        // ③ 周活动卡片页：复用 HasWeeklyEvidence（与联赛门控同一份词表）。
        if has_weekly_evidence(obs) {
            return Some((
                "train_weekly_cards",
                "周活动卡片页：胶囊/Team Effort/赛事等级词（补 main_menu 困难负样本）",
            ));
        }
        // ④ 锦标赛卡片页：标题 + 卡上“查看”/ Round N Ranking，无赛段词。
        let tournament_title = contains(obs, "锦标赛") || contains(obs, "Championship");
        let tournament_card =
            contains(obs, "查看") && (contains(obs, "Ranking") || contains(obs, "已结束"));
        if tournament_title && tournament_card {
            return Some((
                "train_tournament_cards",
                "锦标赛卡片页：锦标赛标题 + 查看/Ranking 卡片（补误判联赛页负样本）",
            ));
        }
        // ⑤ 比赛选择页（磁贴横排）。
        if is_match_hub(obs) {
            return Some((
                "train_match_hub",
                "比赛选择页：锦标赛/活动/我的联赛磁贴词同屏（补磁贴定位样本）",
            ));
        }
        // ⑥ 联赛主页“前往比赛”：放最后，避免抢走上面更特殊的页面。
        if has_confirm && (contains(obs, "前往比赛") || contains(obs, "下个赛季")) {
            return Some((
                "train_league_home",
                "联赛主页：前往比赛/下个赛季 + 确认按钮（补联赛流程正样本）",
            ));
        }
        None
    }
}

impl MatchBrain {
    /// 一个节拍的决策：分类 → 记流程记忆与连续轮数 → 按界面 + OCR + 轮数决策。
    pub fn decide(&mut self, obs: &Observation) -> BotAction {
        self.decide_with_probes(obs, &ScreenProbes::default())
    }

    /// 仅同步界面流程状态（`last_*_at`、`in_settlement_chain`），供引擎每拍无条件调用。
    /// 不递增 `screen_streak`（由 `decide_with_probes` 独占更新）。
    pub fn observe_page(&mut self, page: PageKind, obs: &Observation) {
        if let Some(before) = &self.queue_dialog_text {
            // Intervening pages can be handled by another arbiter without ever
            // reaching decide_classified. Invalidate popup input here too.
            if obs.evidence_stale || obs.mostly_black || self.queue_ctx != Some(page)
                || *before != Self::dialog_sequence_text(obs)
            {
                self.clear_sequence();
            }
        }
        if page != PageKind::MainMenu {
            self.main_menu_lowered = false;
        }
        let now = Instant::now();
        match page {
            PageKind::InMatch => self.last_in_match_at = Some(now),
            PageKind::MatchStartPage => self.last_match_start_at = Some(now),
            PageKind::BootSplash => self.last_boot_splash_at = Some(now),
            PageKind::NotLoggedIn => self.last_not_logged_in_at = Some(now),
            _ => {}
        }
        // P1-1 赛后结算链（C# `Decide` 的 `postMatchChain` 入参的 MatchBrain 内置版）：
        // 见过 FullTime 或结算证据页即进链；回到菜单/主界面即出链。
        // 链上 HasConfirm 禁周期性 B 逃生（见 decide_has_confirm），
        // 链上也不走过场快跳（见下面的 cutsceneWaiting）。
        let is_division_home = !is_settlement_evidence(obs)
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && obs.popup_buttons.is_empty()
            && !has_ok_button(obs)
            && !obs.contains_any(&[
                "取消", "确认", "确定", "跳过剩余比赛", "已升级至组别", "新的一轮开始了",
            ])
            && (obs.contains_joined("前往比赛") || obs.contains_joined("前往比賽"))
            && (obs.contains_joined("组别分布")
                || obs.contains_joined("比赛场次")
                || obs.contains_joined("当前积分"));
        let confirmed_live_in_match = page == PageKind::InMatch
            && (has_live_match_hud(obs) || has_scoreboard(obs));
        if page == PageKind::FullTime || is_settlement_evidence(obs) {
            self.in_settlement_chain = true;
        } else if is_division_home
            || confirmed_live_in_match
            || matches!(
                page,
                PageKind::MainMenu
                    | PageKind::MatchHub
                    | PageKind::LeaguePage
                    | PageKind::TitleScreen
                    | PageKind::BootSplash
                    | PageKind::MatchStartPage
                    | PageKind::DifficultyPage
            )
        {
            self.in_settlement_chain = false;
        }
    }

    /// Count the larger of the current OCR and detector button sets.
    pub(crate) fn replay_button_count(&self, obs: &Observation) -> usize {
        popup_button_count(obs, self.min_score).max(obs.popup_buttons.len())
    }

    /// 回放语境里至少两枚按钮：清掉已排队的按键，交给引擎的专用弹窗仲裁。
    pub(crate) fn defer_replay_dialog(&mut self, page: PageKind, obs: &Observation) -> bool {
        let intercepted = matches!(page, PageKind::HasConfirm | PageKind::InMatch | PageKind::Unknown)
            && self.in_match_recently()
            && (is_replay_cutscene(obs) || is_skip_overlay(obs))
            && self.replay_button_count(obs) >= 2;
        if intercepted {
            self.clear_sequence();
        }
        intercepted
    }

    /// 一个节拍的决策（带像素探针输入）。
    pub fn decide_with_probes(&mut self, obs: &Observation, probes: &ScreenProbes) -> BotAction {
        let page = self.classify_with_probes(obs, probes);
        self.decide_classified(obs, probes, page)
    }

    pub(crate) fn decide_classified(
        &mut self, obs: &Observation, probes: &ScreenProbes, page: PageKind,
    ) -> BotAction {
        if crate::screen_predicates::verified_league_postmatch_next(obs)
            && (obs.probes.corner_loading_verified || obs.evidence_stale)
        {
            return BotAction::Wait(350);
        }

        let now = Instant::now();
        self.observe_page(page, obs);
        // P1-2：同名界面但 OCR 内容变了（结算多页链 / 卡片翻页）也要重置 streak：
        // 只比 PageKind 会把整条结算链误算成同一页停留，一路累加到 B 逃生阈值。
        let signature = visual_signature(obs);
        if self.last_page == Some(page)
            && self.last_visual_signature.as_ref() == Some(&signature)
        {
            self.screen_streak += 1;
        } else {
            self.screen_streak = 0;
            self.unknown_early_confirm_used = false;
            self.last_page = Some(page);
            self.last_visual_signature = Some(signature);
            // 新一页：墙钟逃生的计时与 B 计数从头算。
            self.streak_since = Some(now);
            self.escape_back_at = None;
            self.escape_back_count = 0;
        }
        let streak = self.screen_streak;
        if self.defer_replay_dialog(page, obs) {
            return BotAction::Nothing;
        }

        if page == PageKind::KeyMatchDialog {
            self.clear_sequence();
            return crate::popup_brain::PopupBrain::decide_key_match_dialog(obs);
        }

        if page == PageKind::BootSplash && is_live_update_in_progress(obs) {
            self.clear_sequence();
            return BotAction::Wait(2500);
        }

        // Popup sequences have also been checked against the current dialog text.
        if let Some(ctx) = self.queue_ctx {
            if ctx == page {
                if let Some(action) = self.queue.pop_front() {
                    if self.queue.is_empty() {
                        self.clear_sequence();
                    }
                    return action;
                }
            }
            self.clear_sequence();
        }

        let text = DecisionText::new(obs);
        let in_match = self.in_match_recently();
        // 开赛前 3D 过场（下大巴 / 更衣室 / 通道）：确认过 MatchStartPage 后、
        // 正式开踢前，即便画面 0 词或只有英文环境字且「跳过 A >」尚未浮现，
        // 只要画面非黑屏、无弹窗/确认保护词，就直接 500ms 轻按 A 尝试跳过。
        let pre_kickoff_cutscene = self.in_pre_kickoff_window()
            && !self.in_settlement_chain
            && probes.has_pixels
            && !obs.mostly_black
            && !obs.evidence_stale
            && page == PageKind::Unknown
            && !probes.pitch_like
            && !has_live_match_hud(obs)
            && !probes.dialog_panel_on_black
            && !probes.unlabelled_popup_button
            && !probes.weekly_footer_unlabelled_button
            && obs.popup_buttons.is_empty()
            && !is_settlement_evidence(obs)
            && !is_watermark_page(obs)
            && !has_cancel_words(obs)
            && !has_ok_button(obs)
            && !is_difficulty_choice(obs)
            && !is_game_settings_dialog(obs)
            && !obs.contains_any(&[
                "付款", "购买", "兑换", "消耗", "使用物品", "删除", "覆盖", "放弃",
            ]);
        if pre_kickoff_cutscene {
            return BotAction::Confirm.with_wait(500);
        }
        // ★比赛中过场快跳（C# `Decide` 开头的 `cutsceneWaiting`，2026-12-05 新规则）：
        // 比赛上下文里、无推进词、非结算页、非水印页、（无草地绿 或 无比赛 HUD）
        // 的帧——进球庆祝 / 回放 / 中场过渡，哪怕 OCR 词数很多（比分板 + 球员姓名条
        // 动辄 20+ 词）也直接 600ms 按 A 跳过；旧的词数门（InMatch ≤8、Unknown ≤12）
        // 与 streak 门会让这类帧落到 IdleTap / Wait(4000) 干等，整段播完。
        // 安全护栏：0 词绝不按键；结算链上不走（结算页自有 A 推进节奏）；
        // 「跳过比赛」横幅在场时不抢跳过链路（交回 InMatch 分支按暂停）。
        // 像素输入是前提（`has_pixels`，C# 的 `frame is not null` 同义）：
        // 无像素时 `pitch_like` 恒 false，判据会退化成「无 HUD 就按」，太宽。
        if in_match
            && !self.in_settlement_chain
            && probes.has_pixels
            && matches!(
                page,
                PageKind::InMatch | PageKind::HasConfirm | PageKind::Unknown
            )
            && obs.word_count() > 0
            && !is_settlement_evidence(obs)
            && !is_watermark_page(obs)
            && !has_cancel_words(obs)
            && !is_difficulty_choice(obs)
            && !is_game_settings_dialog(obs)
            && obs.popup_buttons.is_empty()
            && !probes.unlabelled_popup_button
            && !probes.dialog_panel_on_black
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && crate::engine::popup_safety::has_sensitive_english(obs).is_none()
            && !text.contains("下一步")
            && !text.contains("继续")
            && !text.contains("确定")
            && !text.contains("确认")
            && !text.contains("跳过比赛")
            && (!probes.pitch_like || !has_live_match_hud(obs))
        {
            return BotAction::Confirm.with_wait(600);
        }

        // ★右下角「下一步」快通道（C# Decide 开头的 quickAdvance 块，2026-11-25 收紧版）：
        // 优先级：弹窗 > 设置/难度面板 > 右下角下一步。
        // “确定/确认/OK”只在不是弹窗时才当快通道，否则交回 HasConfirm 分支走弹窗阶梯。
        {
            let next_step_word = text.contains("下一步") || text.contains("继续");
            let popup_buttons = popup_button_count(obs, self.min_score);
            let popup_has_cancel = has_cancel_words(obs) || popup_buttons >= 2;
            let dialog_buttons = popup_buttons > 0;
            let settings_like = is_difficulty_choice(obs) || is_game_settings_dialog(obs);
            // 蓝推进键像素探针（G01）：OCR 漏读 12px 蓝底白字按钮时靠像素补刀。
            let quick_advance = next_step_word
                || (probes.blue_advance_button
                    && !dialog_buttons
                    && !settings_like
                    && !popup_has_cancel);
            let skip_ready = self.skip_ready(obs, page, probes);
            let screen_allows_quick = !skip_ready
                && (page == PageKind::InMatch
                    || (page == PageKind::HasConfirm
                        && (in_match || (!dialog_buttons && next_step_word)))
                    || (page == PageKind::Unknown && in_match && !is_watermark_page(obs)));
            if quick_advance
                && !popup_has_cancel
                && !settings_like
                && streak < CONFIRM_ESCAPE_STREAK
                && screen_allows_quick
            {
                // C# `PadConfirm, 200`（右下角下一步快通道）。
                return BotAction::Confirm.with_wait(200);
            }
        }

        match page {
            PageKind::MainMenu => self.decide_main_menu(obs, streak),
            PageKind::MatchHub => self.decide_match_hub(obs, streak),
            PageKind::ItemList => self.decide_item_list(streak, probes.has_pixels),
            PageKind::HasConfirm => self.decide_has_confirm(obs, &text, streak),
            PageKind::LeaguePage => self.decide_league_page(obs, &text, streak),
            PageKind::LeagueSquadPage => BotAction::Back.with_wait(2500),
            PageKind::FullTime => {
                if crate::engine::popup_safety::fulltime_confirm_blocked(obs) {
                    BotAction::Wait(350)
                } else {
                    BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 1200 })
                }
            }
            PageKind::KeyMatchDialog => unreachable!("handled before generic decisions"),
            PageKind::MatchStartPage => {
                BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 3000 })
            }
            // TitleScreen：引擎层先过 TitleGrace 宽限（G16），宽限过了才到这里按 X。
            PageKind::TitleScreen => {
                BotAction::PressX.with_wait(if streak >= STUCK_STREAK { 5000 } else { 3000 })
            }
            PageKind::LeagueInfoPage => {
                if streak < 1 {
                    BotAction::Wait(1200)
                } else {
                    BotAction::Back.with_wait(2500)
                }
            }
            PageKind::MatchHistory => {
                if streak < 1 {
                    BotAction::Wait(1200)
                } else {
                    BotAction::Back.with_wait(2500)
                }
            }
            PageKind::PurchaseDialog => self.decide_purchase_dialog(obs, streak),
            PageKind::PointsPage => self.decide_points_page(streak, probes.has_pixels),
            PageKind::InMatch => self.decide_in_match(obs, probes, streak),
            PageKind::MatchPause => self.decide_match_pause(obs, &text),
            PageKind::BootSplash => {
                if streak < BOOT_LOGIN_NAV_ROUNDS {
                    self.start_sequence(
                        PageKind::BootSplash,
                        &[
                            BotAction::DpadDown,
                            BotAction::DpadRight,
                            BotAction::Confirm.with_wait(if streak == 0 { 7500 } else { 4000 }),
                        ],
                    )
                } else {
                    BotAction::Confirm.with_wait(4500)
                }
            }
            PageKind::GachaPage => {
                BotAction::Back.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2600 })
            }
            // The shared fallback is here to dismiss an unclaimed payment
            // dialog, not to buy. Never assume its default focus is Cancel.
            // An explicitly active purchase scenario owns its confirmation.
            PageKind::PaymentConfirmDialog => BotAction::Back.with_wait(2600),
            PageKind::CampaignGridPage => self.decide_campaign_grid_page(obs, streak),
            PageKind::NotLoggedIn => {
                let wait_ms = if streak >= STUCK_STREAK { 5000 } else { 3500 };
                match probes.not_logged_in_focus {
                    crate::probes::LoginButtonFocus::Login => BotAction::Confirm.with_wait(wait_ms),
                    crate::probes::LoginButtonFocus::ExitGame => self.start_sequence(
                        PageKind::NotLoggedIn,
                        &[BotAction::DpadUp, BotAction::Confirm.with_wait(wait_ms)],
                    ),
                    crate::probes::LoginButtonFocus::None => self.start_sequence(
                        PageKind::NotLoggedIn,
                        &[
                            BotAction::DpadDown,
                            BotAction::DpadRight,
                            BotAction::Confirm.with_wait(wait_ms),
                        ],
                    ),
                }
            }
            PageKind::AnnouncementPage => {
                BotAction::Back.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2600 })
            }
            // C# Decide 没有 DifficultyPage 专支，落 default（Unknown 逻辑）；
            // 难度页本身由场景层先行拦截，这里只保留兜底。
            PageKind::Unknown | PageKind::DifficultyPage | PageKind::Watermark => {
                self.decide_unknown(obs, probes, page, streak)
            }
            // 0 词界面一律 Wait（不盲按 B）：黑屏 / 捕获退化时按键只会雪上加霜。
            PageKind::Black => BotAction::Wait(4000),
        }
    }

    /// C# 主菜单入口：下移后先用新的底部画面定格，再执行左右归位动作。
    fn decide_main_menu(&mut self, obs: &Observation, streak: u32) -> BotAction {
        if let Some(action) = self.timed_escape(PageKind::MainMenu, NAV_ESCAPE_DURATION, obs.probes.has_pixels) {
            self.main_menu_lowered = false;
            return action;
        }
        if !self.main_menu_lowered {
            self.main_menu_lowered = true;
            return self.start_sequence(PageKind::MainMenu, &[const { BotAction::DpadDown }; 4]);
        }
        self.main_menu_lowered = false;
        let offset = crate::hub_tiles::main_menu_match_offset(obs).unwrap_or(0);
        let mut actions = Vec::with_capacity(7 + offset);
        actions.extend(std::iter::repeat_n(BotAction::DpadLeft, 6));
        actions.extend(std::iter::repeat_n(BotAction::DpadRight, offset));
        actions.push(BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 3000 }));
        self.start_sequence(PageKind::MainMenu, &actions)
    }

    /// 比赛页：焦点在目标卡才按 A，否则右移；不盲按 A 试进当前卡。
    /// G37：有像素焦点格时以焦点视觉为准（`HubTileLocator::IsFocusedOnTarget`）；
    /// 焦点明确在别卡 → 右移；判不出才退回标题词判据（C# frame == null 降级路径）。
    fn decide_match_hub(&mut self, obs: &Observation, streak: u32) -> BotAction {
        if let Some(action) = self.timed_escape(PageKind::MatchHub, NAV_ESCAPE_DURATION, obs.probes.has_pixels) {
            return action;
        }
        let confirm_wait = if streak >= STUCK_STREAK { 5000 } else { 2500 };
        let right_wait = if streak >= STUCK_STREAK { 5000 } else { 1500 };
        if let Some(focused) =
            crate::hub_tiles::is_focused_on_target(obs, obs.focused_hub_slot, "我的联赛")
        {
            return if focused {
                BotAction::Confirm.with_wait(confirm_wait)
            } else {
                BotAction::DpadRight.with_wait(right_wait)
            };
        }
        let focused = text_lines(obs).iter().any(|l| l.text.contains("我的联赛"));
        if focused {
            BotAction::Confirm.with_wait(confirm_wait)
        } else {
            BotAction::DpadRight.with_wait(right_wait)
        }
    }

    /// 物品列表：A 选中当前焦点行；多轮无效 B 退出由购买状态机重导航。
    fn decide_item_list(&mut self, streak: u32, has_pixels: bool) -> BotAction {
        if let Some(action) = self.timed_escape(PageKind::ItemList, NAV_ESCAPE_DURATION, has_pixels) {
            return action;
        }
        BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2500 })
    }

    /// HasConfirm 分支（C# 同名分支同顺序）。
    ///
    /// 比赛内这条链只做一件事：0.6s 一拍连按 A，直到弹窗消失；绝不挪格、绝不 B。
    /// 多按钮弹窗（btn_confirm ≥ 2）返回 `Nothing`，交给 PopupBrain 处理。
    fn decide_has_confirm(&mut self, obs: &Observation, text: &DecisionText<'_>, streak: u32) -> BotAction {
        if is_login_reward_overlay(obs) {
            return BotAction::Confirm.with_wait(2000);
        }
        let in_match = self.in_match_recently();
        // 比赛内推进键：真的在比赛里（画面还有比赛 HUD/时钟）才走连点。
        if in_match
            && has_live_match_hud(obs)
            && is_in_match_advance(obs)
            && !is_difficulty_choice(obs)
            && !is_game_settings_dialog(obs)
        {
            return BotAction::Confirm.with_wait(600);
        }
        // 比赛内没有推进词、但左上时钟还在：被 btn_confirm 误判成弹窗的比赛画面。
        if in_match && has_live_match_hud(obs) {
            return BotAction::IdleTap;
        }
        // 别的模块页被误判成「确认弹窗」：周活动卡片页/锦标赛页底栏印「继续」，
        // YOLO 又把卡角绿勾检成确认键，于是判 HasConfirm。这些页面没有任何
        // 取消/关闭/确定/下一步 的弹窗语法，盲按 A 永远离不开（用户实机
        // 2026-12-05：停在周活动页，全程只有 WaitAfter(Confirm, 2000)，
        // 20 秒一步没动）。有其它模块证据时直接 B 退回。
        if has_other_module_evidence(obs)
            && !text.contains("取消")
            && !text.contains("关闭")
            && !text.contains("确定")
            && !text.contains("确认")
            && !text.contains("下一步")
        {
            return BotAction::Back.with_wait(2400);
        }
        // 过场 / 回放动画：连点 A 跳过（668de24：判据并入 IsReplayCutscene）。
        if in_match
            && streak < CONFIRM_ESCAPE_STREAK
            && !has_cancel_words(obs)
            && !text.contains("返回")
            && (text.contains("今天的进球")
                || text.contains("比赛回放")
                || is_replay_cutscene(obs)
                || is_skip_overlay(obs))
        {
            return BotAction::Confirm.with_wait(600);
        }
        // 弹窗久按无效，B 逃生。P1-1：赛后结算链上且当前帧确为结算页时禁用——B 只退回上一页，
        // 下一轮 A 又点回结算页，无限循环（C# `settlementChain` 同款；
        // 真卡死由场景层的画面静止看门狗报警，只报警不换招）。
        if !(self.in_settlement_chain && is_settlement_evidence(obs))
            && streak >= CONFIRM_ESCAPE_STREAK
            && (streak - CONFIRM_ESCAPE_STREAK).is_multiple_of(5)
        {
            return self.periodic_back(PageKind::HasConfirm, obs, streak, CONFIRM_ESCAPE_STREAK, 5);
        }
        // 弹窗按键规则（PopupBrain 未落地前的近似：取消类字眼一律先上移再 A；
        // 挪格多轮画面未变改直接 A。难度选择页 / 启动设定窗不挪格。）
        // C# 弹窗阶梯：慢档（streak ≥ StuckStreak）5000ms，常速 2000ms；
        // Up+Confirm 之间留 250ms 给游戏刷新焦点。
        let slow = streak >= STUCK_STREAK;
        let popup_wait = if slow {
            crate::popup_brain::ORDINARY_CONFIRM_RETRY_WAIT_MS
        } else {
            crate::popup_brain::ORDINARY_CONFIRM_WAIT_MS
        };
        if !is_difficulty_choice(obs) && !is_game_settings_dialog(obs) {
            if has_cancel_words(obs) {
                if obs.probes.has_pixels
                    && (obs.probes.unlabelled_popup_button
                        || crate::engine::popup_safety::sensitive_reason(obs).is_some()
                        || !matches!(obs.popup_buttons.as_slice(), [b] if b.is_confirm))
                {
                    return BotAction::Wait(popup_wait);
                }
                if streak >= CONFIRM_REPOSITION_ROUNDS {
                    return BotAction::Confirm.with_wait(popup_wait);
                }
                return self.start_dialog_sequence(
                    PageKind::HasConfirm,
                    obs,
                    &[
                        BotAction::DpadUp.with_wait(250),
                        BotAction::Confirm.with_wait(popup_wait),
                    ],
                );
            }
            return BotAction::Confirm.with_wait(popup_wait);
        }
        BotAction::Confirm.with_wait(popup_wait)
    }

    /// 联赛主页：有其它模块证据且无联赛上下文时不盲按 A。
    fn decide_league_page(&mut self, obs: &Observation, text: &DecisionText<'_>, streak: u32) -> BotAction {
        let league_context = text.contains("我的联赛")
            || text.contains("前往比赛")
            || text.contains("下个赛季")
            || text.contains("赛程表")
            || text.contains("比赛记录")
            || text.contains("排名")
            || text.contains("兑换积分")
            || text.contains("赛季纪")
            || text.contains("对阵AI类别")
            || text.contains("对阵玩家类别")
            || text.contains("AI类别")
            || text.contains("玩家类别")
            || text.contains("下一步")
            || text.contains("开始比赛")
            || text.contains("开赛")
            || text.contains("进入比赛");
        if !league_context && has_other_module_evidence(obs) {
            return if streak >= STUCK_STREAK {
                BotAction::Back.with_wait(3000)
            } else {
                BotAction::Wait(2500)
            };
        }
        if find_line(
            obs,
            &[
                "下一步",
                "开始比赛",
                "开赛",
                "继续",
                "前往比赛",
                "进入比赛",
                "下个赛季",
                "开始",
                "对阵AI类别",
                "对阵玩家类别",
                "AI类别",
                "玩家类别",
            ],
        )
        .is_some()
        {
            return BotAction::Confirm.with_wait(1500);
        }
        if find_bottom_push_word(obs, 0.80).is_some() {
            return BotAction::Confirm.with_wait(1500);
        }
        if streak >= STUCK_STREAK {
            BotAction::Back.with_wait(3000)
        } else {
            BotAction::Wait(2500)
        }
    }

    /// 购买弹窗：焦点默认在取消 → 上移一格点上方带数字的确认按钮。
    fn decide_purchase_dialog(&mut self, obs: &Observation, streak: u32) -> BotAction {
        if streak >= CONFIRM_ESCAPE_STREAK && (streak - CONFIRM_ESCAPE_STREAK).is_multiple_of(5) {
            return self.periodic_back(PageKind::PurchaseDialog, obs, streak, CONFIRM_ESCAPE_STREAK, 5);
        }
        self.start_dialog_sequence(
            PageKind::PurchaseDialog,
            obs,
            &[
                BotAction::DpadUp.with_wait(250),
                BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2500 }),
            ],
        )
    }

    /// 积分页：进入「我的联赛物品」；导航失效时 B 回退重导航。
    fn decide_points_page(&mut self, streak: u32, has_pixels: bool) -> BotAction {
        if let Some(action) = self.timed_escape(PageKind::PointsPage, NAV_ESCAPE_DURATION, has_pixels) {
            return action;
        }
        BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2500 })
    }

    /// 比赛中分支（C# 同名分支同顺序，668de24 补了标题词快跳，6ff2f69 补了无 HUD 快跳）。
    ///
    /// 只发 A 不发 B（B = 场内铲球）。无任何弹窗 / 跳过提示、但整块比赛 HUD
    /// 也没有（进球庆祝 / 中场过渡 / 开球前全景）= 过场，按 A 快跳；有 HUD
    /// 才是真在踢，回 `IdleTap` 保持挂机节奏，不乱按 A。
    fn decide_in_match(
        &mut self,
        obs: &Observation,
        probes: &ScreenProbes,
        _streak: u32,
    ) -> BotAction {
        // 比赛中超时兜底：远超一场比赛时长仍停留才 B 逃生（墙钟 30 分钟，
        // 且两次 B 之间至少隔 10s——旧轮数口径在 Rust 拍速下 1~2 分钟就 B，
        // 之后每拍都 B，B 在比赛中是铲球键）。
        if let Some(action) = self.timed_escape(PageKind::InMatch, IN_MATCH_ESCAPE_DURATION, obs.probes.has_pixels) {
            return action;
        }
        // 右上角「跳过比赛✅」横幅：按暂停键打开暂停菜单（对局获胜二次把关在 MatchPause）。
        if self.skip_ready(obs, PageKind::InMatch, probes) {
            return BotAction::Start.with_wait(3000);
        }
        // 过场动画（进球回放 / 庆祝 / 入场）：出现「跳过」提示就快节奏连按 A。
        if is_skip_overlay(obs) {
            return BotAction::Confirm.with_wait(300);
        }
        // 回放 / 过场「标题词」兜底（668de24 新增）：跳过提示被 OCR 漏读时靠标题字认。
        if is_replay_cutscene(obs) {
            return BotAction::Confirm.with_wait(350);
        }
        // 右下蓝推进键（G01）：OCR 没读到推进词时，像素蓝键是下一页的唯一证据。
        if probes.blue_advance_button {
            return BotAction::Confirm.with_wait(350);
        }
        // 比赛中覆盖层上的推进键：快一拍连点 A。
        if is_in_match_advance(obs) {
            return BotAction::Confirm.with_wait(400);
        }
        if find_bottom_push_word(obs, 0.78).is_some() {
            return BotAction::Confirm.with_wait(400);
        }
        // 「无时钟时刻」快跳（v1.2.4 6ff2f69，2026-12 用户回报）：进球庆祝、中场过渡、
        // 开球前的球场全景——满屏草地、左上比分框整块消失，也没有任何跳过提示或推进键
        // 可读。旧逻辑落到最后一行 IdleTap（1~4 秒随机点），提示一闪就过的过场基本照播完。
        // ★判据为什么用 HasLiveMatchHud 而不是「有没有时钟」：2026-11-25 有过一次事故——
        //   时钟被 OCR 读成全角冒号、整场被判「无时钟过场」，每秒连按 A 把球乱传，那版
        //   补丁因此整体撤掉。HasLiveMatchHud 比时钟宽一档（队名 + 数字排、冒号被吞、
        //   比分拆成两词都算），真在踢的帧几乎不可能整块读不到；它不成立 = 这一屏确实
        //   没有比赛 HUD，是过场而不是踢球。
        // ★三道护栏：① 0 词（黑屏 / 捕获退化）只等待，绝不按键；② 词数 ≤ 8 才认过场——
        //   中场数据页 / 赛后统计动辄二十词以上，仍走前面的标题词与本条之外的路径；
        //   ③ 只发 A，不碰 B（比赛中 B 是铲球键）。
        // C# 这条是 PadConfirm 600ms（G03：`WaitAfter` 落地后按 C# 毫秒填）。
        if !has_live_match_hud(obs) && obs.word_count() > 0 && obs.word_count() <= 8 {
            return BotAction::Confirm.with_wait(600);
        }
        // 没有任何弹窗 / 跳过提示、且比赛 HUD 还在 = 真在踢：按挂机节奏随机点。
        BotAction::IdleTap
    }

    /// 暂停菜单：跳过确认弹窗先于对局获胜判定；无“对局获胜”小字就 B 回比赛。
    fn decide_match_pause(&mut self, obs: &Observation, text: &DecisionText<'_>) -> BotAction {
        if text.contains("确认跳过") {
            return if self.allow_match_skip {
                self.start_dialog_sequence(
                    PageKind::MatchPause,
                    obs,
                    &[
                        BotAction::DpadUp.with_wait(250),
                        BotAction::Confirm.with_wait(2600),
                    ],
                )
            } else {
                BotAction::Back.with_wait(2600)
            };
        }
        if self.allow_match_skip && text.contains("对局获胜") {
            return BotAction::Confirm.with_wait(2600);
        }
        BotAction::Back.with_wait(2600)
    }

    /// 活动奖励网格页：底部「继续」即默认焦点，直接 A 推进。
    fn decide_campaign_grid_page(&mut self, obs: &Observation, streak: u32) -> BotAction {
        if streak >= CONFIRM_ESCAPE_STREAK && (streak - CONFIRM_ESCAPE_STREAK).is_multiple_of(5) {
            return self.periodic_back(
                PageKind::CampaignGridPage,
                obs,
                streak,
                CONFIRM_ESCAPE_STREAK,
                5,
            );
        }
        BotAction::Confirm.with_wait(if streak >= STUCK_STREAK { 5000 } else { 2200 })
    }

    /// 无特征界面分支（C# `Decide` 的 `default:`，668de24 重排后的四级 + 兜底）。
    ///
    /// 安全边界：0 词只等待（不盲按 B）；认出比赛中 HUD 时不算过场；
    /// 先连看 3 拍（`UNKNOWN_PROBE_A_STREAK`）再动手。
    fn decide_unknown(
        &mut self,
        obs: &Observation,
        probes: &ScreenProbes,
        page: PageKind,
        streak: u32,
    ) -> BotAction {
        let in_match = self.in_match_recently();
        // 比赛上下文中的弹窗：直接按 A 推进。
        if in_match && is_in_match_advance(obs) {
            return BotAction::Confirm.with_wait(500);
        }
        // 词表没命中但底栏确实印着推进键：同样连点，别等到 4s 逃生节奏。
        if in_match && find_bottom_push_word(obs, 0.78).is_some() {
            return BotAction::Confirm.with_wait(500);
        }
        // 水印页宽限：只等固定轮数就交回常规逃生（不能无限干等）。
        if page == PageKind::Watermark && streak <= WATERMARK_WAIT_GRACE_STREAK {
            return BotAction::Wait(if streak >= UNKNOWN_PROBE_A_STREAK {
                6000
            } else {
                3000
            });
        }
        let escape_at = if in_match {
            UNKNOWN_ESCAPE_STREAK_IN_MATCH
        } else {
            UNKNOWN_ESCAPE_STREAK
        };
        // 过场回放（带「跳过」提示的加载 / 回放帧）：快按 A 跳过。
        if in_match && is_skip_overlay(obs) {
            return BotAction::Confirm.with_wait(350);
        }
        // 回放 / 过场「标题词」证据：跳过提示被 OCR 漏读时靠标题字认，同样快按 A。
        if in_match && is_replay_cutscene(obs) {
            return BotAction::Confirm.with_wait(350);
        }
        // 右下蓝推进键（G01）：OCR 没读到推进词时，像素蓝键是下一页的唯一证据。
        if in_match && probes.blue_advance_button {
            return BotAction::Confirm.with_wait(350);
        }
        // 开赛过渡期：比赛上下文下画面认不出且词少（≤12 词，窗口到逃生阈值为止）。
        if in_match
            && streak < escape_at
            && obs.word_count() > 0
            && obs.word_count() <= UNKNOWN_CUTSCENE_MAX_WORDS
        {
            return BotAction::Confirm.with_wait(400);
        }
        // On captured unknown pages use current controls only. A repeated
        // frame must never escalate into a blind Up + Confirm sequence.
        if !in_match && page == PageKind::Unknown && probes.has_pixels {
            if obs.evidence_stale || obs.mostly_black || probes.pitch_like
                || probes.dialog_panel_on_black || probes.unlabelled_popup_button
                || probes.weekly_footer_unlabelled_button || !obs.popup_buttons.is_empty()
                || has_live_match_hud(obs) || is_settlement_evidence(obs)
                || is_difficulty_choice(obs) || is_game_settings_dialog(obs)
                || has_cancel_words(obs) || has_ok_button(obs)
                || obs.contains_any(&["付款", "购买", "兑换", "消耗", "使用物品", "使用的物品",
                    "删除", "覆盖", "放弃", "确认", "确定", "合约"])
            {
                return BotAction::Wait(650);
            }
            if streak >= escape_at {
                let back = obs.words.iter().any(|w| word_cx(w) < 0.28 && word_cy(w) > 0.84
                    && matches!(crate::ocr_norm::normalize_text(&w.text).as_str(), "返回" | "B返回" | "b返回"));
                return if back && matches!(streak - escape_at, 0 | 5) {
                    BotAction::Back.with_wait(1200)
                } else { BotAction::Wait(1200) };
            }
            if self.unknown_early_confirm_used { return BotAction::Wait(650); }
            if streak >= 1 && probes.blue_advance_button
                && obs.words.iter().any(|w| word_cx(w) >= 0.78 && word_cy(w) > 0.84
                    && matches!(crate::ocr_norm::normalize_text(&w.text).as_str(), "下一步" | "继续"))
            {
                self.unknown_early_confirm_used = true;
                return BotAction::Confirm.with_wait(350);
            }
            if streak >= UNKNOWN_PROBE_A_STREAK { return BotAction::Wait(650); }
        }
        // 认不出的普通界面（非比赛上下文）：等 3 轮还认不出，再按原逻辑试探。
        if !in_match
            && !(probes.has_pixels && matches!(page, PageKind::DifficultyPage))
            && streak >= UNKNOWN_PROBE_A_STREAK
            && streak < escape_at
            && obs.word_count() > 0
        {
            return BotAction::Confirm.with_wait(2000);
        }
        // 逃生：非比赛上下文仍按轮数（6 轮，C# `UnknownEscapeStreak`，
        // 每 5 轮才真正按一次 B，其余轮次只等）；比赛上下文按墙钟
        //（30 轮 + 120s 双重门，B9：旧轮数口径在 Rust 拍速下 10~20 秒就 B）。
        // 墙钟未到时不 Wait，直接落到下面的过场快按兜底。
        if in_match && streak >= escape_at && obs.word_count() > 0 {
            if let Some(action) = self.timed_escape(page, UNKNOWN_ESCAPE_IN_MATCH_DURATION, probes.has_pixels) {
                return action;
            }
        } else if streak >= escape_at && obs.word_count() > 0 {
            if !(streak - escape_at).is_multiple_of(5) {
                return BotAction::Wait(1200);
            }
            return self.periodic_back(page, obs, streak, escape_at, 2);
        }
        // 比赛上下文里认不出、但画面确实有字：当过场处理快按 A，
        // 绝不掉进 Wait(4000) 干等 4 秒（668de24 新增兜底）。
        if in_match
            && streak >= UNKNOWN_PROBE_A_STREAK
            && obs.word_count() > 0
            && !has_live_match_hud(obs)
        {
            return BotAction::Confirm.with_wait(600);
        }
        // 0 词界面一律 Wait（不盲按 B）。
        BotAction::Wait(4000)
    }

    /// 「跳过比赛」横幅是否就绪（C# `skipReady`，与 InMatch 分支跳过链路同源）。
    ///
    /// 必须同时满足：`InMatch` + 允许跳过 + 读到「跳过比赛」+ 非挑战目标 toast。
    /// 绿草皮像素 alone 绝不能触发：像素绿勾核验需要帧输入，`Observation`
    /// 里没有像素，这里只按词证据，与 C# `frame == null` 分支一致。
    fn skip_ready(&self, obs: &Observation, page: PageKind, probes: &ScreenProbes) -> bool {
        page == PageKind::InMatch
            && self.allow_match_skip
            && contains(obs, "跳过比赛")
            && !is_challenge_goal_toast(obs)
            // G01：有像素输入时叠加绿勾核验（C# `SkipBannerHasCheck`）；
            // 无像素时词证据已足够（C# `frame == null` 分支）。
            && (!probes.has_pixels || probes.skip_banner_green)
    }

    pub(crate) fn clear_sequence(&mut self) {
        self.queue.clear();
        self.queue_ctx = None;
        self.queue_dialog_text = None;
    }

    pub(crate) fn dialog_sequence_text(obs: &Observation) -> Vec<String> {
        let mut text: Vec<_> = obs.words.iter()
            .map(|word| crate::ocr_norm::normalize_text(&word.text))
            .filter(|word| !word.is_empty())
            .collect();
        text.sort_unstable();
        text.dedup();
        text
    }

    fn start_dialog_sequence(&mut self, ctx: PageKind, obs: &Observation, seq: &[BotAction]) -> BotAction {
        let action = self.start_sequence(ctx, seq);
        if self.queue_ctx.is_some() {
            let text = Self::dialog_sequence_text(obs);
            if text.is_empty() {
                self.clear_sequence();
            } else {
                self.queue_dialog_text = Some(text);
            }
        }
        action
    }

    /// 开始一个多步动作序列，返回第一拍，其余排进队列。
    /// 空序列是调用方 bug：正式守卫直接返回 `Nothing`（release 下
    /// `seq[1..]` 会 panic，`debug_assert!` 拦不住）。
    fn start_sequence(&mut self, ctx: PageKind, seq: &[BotAction]) -> BotAction {
        self.clear_sequence();
        if seq.is_empty() {
            return BotAction::Nothing;
        }
        let first = seq[0].clone();
        self.queue = seq[1..].iter().cloned().collect();
        self.queue_ctx = if self.queue.is_empty() {
            None
        } else {
            Some(ctx)
        };
        first
    }

    /// 周期性 B 逃生：每 `period` 轮按一次 B；连续失败 `BACK_FAIL_ESCALATIONS`
    /// 次后升级为“上 → A → B”换招（C# `PeriodicBackAction`）。
    fn periodic_back(
        &mut self,
        ctx: PageKind,
        obs: &Observation,
        streak: u32,
        threshold: u32,
        period: u32,
    ) -> BotAction {
        let k = (streak - threshold) / period.max(1);
        let escalate = !obs.probes.has_pixels
            && k >= BACK_FAIL_ESCALATIONS - 1
            && (k - (BACK_FAIL_ESCALATIONS - 1)).is_multiple_of(BACK_FAIL_ESCALATIONS);
        if escalate {
            // C# `GamepadBackAfterConfirm, 3000`（Up 250ms 间隔同 `PadUpConfirm` 口径）。
            let sequence = [
                BotAction::DpadUp.with_wait(250),
                BotAction::Confirm,
                BotAction::Back.with_wait(3000),
            ];
            if matches!(ctx, PageKind::HasConfirm | PageKind::PurchaseDialog) {
                self.start_dialog_sequence(ctx, obs, &sequence)
            } else {
                self.start_sequence(ctx, &sequence)
            }
        } else {
            // C# `GamepadBack, 2400`。
            BotAction::Back.with_wait(2400)
        }
    }
}


mod predicates;
pub use predicates::*;

#[cfg(test)]
mod tests;
