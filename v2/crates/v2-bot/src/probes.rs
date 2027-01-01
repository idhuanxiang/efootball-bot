//! 像素探针：C# `ScreenProbe` / `RegionProbe` / `PopupBrain` 像素部分 /
//! `HubTileLocator` 像素部分 / `MaxLevelSwapBrain` 像素部分（G15②）的
//! Rust 移植（纯函数，可离线单测）。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Match/ScreenProbe.cs`、
//! `src/EfootballBot/Core/Vision/RegionProbe.cs`、
//! `src/EfootballBot/Core/Bot/Match/PopupBrain.cs`（`BandLuma` /
//! `AccentShare` / `IsDialogPanelOnBlack`）、
//! `src/EfootballBot/Core/Bot/Match/HubTileLocator.cs`、
//! `src/EfootballBot/Core/Bot/Match/MatchBrain.Decide.cs:552`
//!（`SkipBannerHasCheck`）、
//! `src/EfootballBot/Core/Bot/Scenarios/MyLeague/MaxLevelSwapBrain.cs`
//!（`SwapProbes`：能力点橙圈 / 亮卡 / 蓝勾 / 排序箭头；阈值照搬 C#
//! 实机标定值，**未在真机帧上标定**）。
//!
//! # 口径
//!
//! - 全部探针在 `engine.observe()` 里对每帧 BGRA 全量跑一次（I6：
//!   不照搬 C# 逐像素 CPU 扫描的 3/4px 步进，统一 2px 步进——
//!   1280×720 帧每探针约 1~11 万次采样，全量约 40 万次像素访问，
//!   Rust 下单帧 < 5ms，可忽略；不用 rayon，不新增依赖）；
//! - 区域计数全部换算到 1280×720 基准（`RegionProbe.AreaFactor` /
//!   `ToReference`），阈值与 C# 标定值一致，720p 下换算系数恰为 1.0；
//! - `ScreenProbes.has_pixels == false` = 无像素输入（纯函数单测 /
//!   无帧降级），各大脑退回词路行为，与 C# `frame == null` 分支一致。
//!
//! # 标定状态
//!
//! 本文件全部阈值照搬 C# 原版值，不许编数字，**未在真机帧上标定**，
//! 等真机复验：右上角内容角 ≥10%、中央亮色 ≥60%、草地绿 ≥30%、
//! 暗场兜底 ≥60%、右下蓝推进键 ≥12%（`compute_screen_probes`）；
//! 跳过横幅绿勾 ≥30 / ≥15（`skip_banner_has_check`）；
//! 黑底面板 `PANEL_LUMA` 110 / 暗像素 ≤12 / 屏外暗占比 ≥0.90
//!（`is_dialog_panel_on_black`）；磁贴三格区间 `HUB_SLOTS`；
//! 换人探针阈值见 `SwapProbes` 常量处的同款标注。

use v2_vision::{Frame, Word};

/// 1280×720 基准分辨率（C# `RegionProbe.RefWidth/RefHeight`）。
pub const REF_WIDTH: f64 = 1280.0;
pub const REF_HEIGHT: f64 = 720.0;

/// 满级换人巡逻的像素探针（G15②，C# `MaxLevelSwapBrain` 像素部分）。
///
/// 对照基线：`src/EfootballBot/Core/Bot/Scenarios/MyLeague/MaxLevelSwapBrain.cs`
///（`HasAbilityPointBadge` / `FirstBrightCardIndex` / `CardHighlightPixels` /
/// `BenchColumnCenters` / `IsOverallRatingChecked` / `IsSortArrowUp` /
/// `DiagSortArrow` / `FrameMeanLuma`）。
///
/// # 标定状态
///
/// 全部阈值照搬 C# 实机标定值（2026-10-24/25 用户截图），**未在真机帧上
/// 标定**：C# 逐像素全扫，本模块为省单帧耗时——能力点徽标/蓝勾/箭头三窗
/// 小（合计约 2 万像素）仍全扫；后备卡格 20 格用 2px 步进、按占比判
/// （0.021，与 C# 同口径）；整帧均值亮度用 8px 步进粗采样（均值稳定，
/// 与 C# 每 4 像素采样等价判断 <8 黑帧线）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwapProbes {
    /// 详情页能力点橙圈徽标（`HasAbilityPointBadge`，≥150 橙像素，
    /// 换算到 1280×720 基准）。
    pub has_ability_point_badge: bool,
    /// 能力点橙像素数（换算到 1280×720 基准，诊断用）。
    pub ability_badge_pixels: i32,
    /// 第一张未压暗后备卡下标（行优先，0 起；-1 = 网格有效但全暗，
    /// 等一帧重探；0 = 帧整体太黑，探针不可用）。
    pub first_bright_card: i32,
    /// 排序弹窗「整体评价」行已有蓝勾（`IsOverallRatingChecked`）。
    pub overall_rating_checked: bool,
    /// 排序箭头方向（`IsSortArrowUp`）：`Some(true)` = 升序↑、
    /// `Some(false)` = 降序↓、`None` = 读不出（调用方按升序继续并告警）。
    pub sort_arrow_up: Option<bool>,
    /// 箭头探针明细（`DiagSortArrow`）：包围盒上半/下半/总亮像素数。
    pub sort_arrow_diag: (u32, u32, u32),
}

impl SwapProbes {
    /// 无像素输入时的默认值（`has_pixels == false` 时整组为此值）。
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            has_ability_point_badge: false,
            ability_badge_pixels: 0,
            first_bright_card: 0,
            overall_rating_checked: false,
            sort_arrow_up: None,
            sort_arrow_diag: (0, 0, 0),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WeeklyListFocus {
    #[default]
    Unknown,
    AiTab,
    AiCard,
    PlayersTab,
    PlayersCard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LadderSkipFocus { Match, Info, Skip, Cancel, Approve }

/// `classify` / `decide` 的像素探针输入。
///
/// 由引擎在有帧像素时填；`has_pixels == false` 时全部字段为默认值，
/// 各大脑退回词路行为。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScreenProbes {
    pub ladder_skip_focus: Option<LadderSkipFocus>,
    /// Unique bright selection on the weekly activity settings side panel.
    pub weekly_settings_focus: Option<WeeklySettingsRow>,
    /// Highlighted option in the expanded right-hand list, excluding the value above it.
    pub weekly_dropdown_focus: Option<usize>,
    /// 是否有真实像素输入（false = 纯函数单测 / 无帧降级）。
    pub has_pixels: bool,
    /// 右上角（AI 徽标区）有画面内容（`CornerHasContent`，≥10% 非黑）。
    pub top_right_has_content: bool,
    /// 画面还是球场（`LooksLikePitch`，草地绿 ≥30% 或暗场兜底）。
    pub pitch_like: bool,
    /// 中央区域大面积亮色（`IsMostlyLightPage`，亮色 ≥60%）。
    pub mostly_light_page: bool,
    /// 右下蓝推进键（`HasBlueAdvanceButton`，蓝像素 ≥12%）。
    pub blue_advance_button: bool,
    /// Pre-match roster: dense left-column shirt numbers plus blue/dark/blue footer.
    pub pre_match_roster_layout: bool,
    /// Stadium overview: grass, two dark footer tiles and one blue right tile.
    pub pre_match_stadium_layout: bool,
    /// The three stadium footer tiles independently of the grass share.
    /// Only the verified after-difficulty path may use this weaker evidence.
    pub pre_match_stadium_footer_layout: bool,
    /// 「跳过比赛」横幅绿勾核验通过（`SkipBannerHasCheck`）。
    pub skip_banner_green: bool,
    /// 黑底居中浅色面板（掉线重连版式兜底 `IsDialogPanelOnBlack`）。
    pub dialog_panel_on_black: bool,
    /// Current pixels show a second button beside the only recognized confirm label.
    pub unlabelled_popup_button: bool,
    /// Missing sibling in the extended footer band; consumed only by weekly fallback.
    pub weekly_footer_unlabelled_button: bool,
    /// Exact activity receipt: current pixels show the white central footer,
    /// bright foreground text over a purple veil, and dim surrounding footer.
    pub activity_inbox_overlay: bool,
    /// Exact league points-entry background label is at its known position
    /// and its own pixels are dim beneath the verified inbox overlay.
    pub activity_inbox_dim_points: bool,
    /// Blue back control on the left, no matching forward control on the right.
    pub back_only_footer: bool,
    /// Legacy weak corner brightness hint OR a verified loading ring. Keep
    /// conservative navigation guards for unclassified pages.
    pub corner_loading_spinner: bool,
    /// White, hollow, near-circular loading ring in a dark bottom corner.
    /// A weak hint alone must not override a positively verified safe page.
    pub corner_loading_verified: bool,
    /// Central 4x4 luma-grid mean absolute difference from the previous frame (`0.0..=255.0`).
    pub cutscene_motion_mad: f32,
    /// Non-light, non-dialog frame showing meaningful motion relative to the prior frame.
    pub pre_match_cutscene_motion: bool,
    /// 右上角非黑占比（0..1）。
    pub corner_content_share: f32,
    /// 中央亮色占比（0..1）。
    pub light_share: f32,
    /// 草地绿占比（0..1）。
    pub pitch_share: f32,
    /// 暗场下半屏偏绿占比（0..1）。
    pub dark_pitch_share: f32,
    /// 右下蓝像素占比（0..1）。
    pub blue_share: f32,
    /// 满级换人巡逻探针（G15②；无像素输入时为 `SwapProbes::empty()`）。
    pub swap: SwapProbes,
    /// 周活动列表可见卡右上角绿勾，按屏幕位置排列。
    pub weekly_card_green_checks: [bool; 4],
    /// Match the selected tab fill and distinguish a white card action from tab focus.
    pub weekly_list_focus: WeeklyListFocus,
    /// Verified first/last card focus after accounting for horizontal scroll.
    pub weekly_list_card_edge: Option<usize>,
    /// Focused physical column and its artwork, independent of event names.
    pub weekly_list_position: Option<WeeklyListPosition>,
    /// 周活动主页右栏主要奖励绿勾（C# `WeeklyBrain.IsMainRewardDone` 像素备份）。
    pub weekly_main_reward_green_check: bool,
    /// Completed non-points challenge: title and main-reward green badges.
    pub weekly_completed_challenge_checks: bool,
    /// 未登录页焦点按钮（C# `MatchBrain.DetectNotLoggedInFocus`）。
    pub not_logged_in_focus: LoginButtonFocus,
    /// 挑战清单左右卡位灰锁探针（C# `WeeklyBrain.DetectChallengeLock`）。
    pub weekly_challenge_locks: [bool; 2],
    /// 挑战清单左右卡位绿勾探针（C# `WeeklyBrain.DetectChallengeCheck`）。
    pub weekly_challenge_checks: [bool; 2],
    /// 挑战清单首卡白底焦点（仅供缺卡号的周活动分支使用）。
    pub weekly_challenge_first_focused: bool,
    /// 周活动介绍页「进入 / 详情」按钮聚焦（C# `WeeklyBrain.DetectFocusedIntroButton`）。
    pub weekly_intro_focus: WeeklyIntroFocus,
    /// 阵容挑战底栏「Y 比赛计划」红色叹号徽章（C# `WeeklyBrain.DetectPlanBadge`）。
    pub weekly_plan_badge: bool,
    /// 比赛计划编辑页左列侧边栏聚焦项（0=球队, 1=替补球员, 2=后备球员, 3=自动配置球员）。
    pub weekly_sidebar_focus: Option<u8>,
    /// 周活动「选择赛事等级」白底高亮行（按共享难度顺序编号）。
    pub weekly_difficulty_focus: Option<u8>,
    /// 左列整页难度列表已由白色行及多条等宽暗行确认，不代表知道当前档位。
    pub weekly_difficulty_layout: bool,
    /// 白底焦点落在右卡，与左卡互斥。
    pub weekly_challenge_second_focused: bool,
    /// 右边确实有一张暗底或白底卡，而不是空白背景。
    pub weekly_challenge_second_visible: bool,
    /// Positive evidence of another challenge card to the right of the first two.
    pub weekly_challenge_third_visible: bool,
    /// 我的联赛居中难度弹窗的行焦点与已勾选项。二者不能混用。
    pub league_difficulty: LeagueDifficultyProbe,
    /// White fill on the labeled next-season card.
    pub league_season_end_focused: bool,
    /// White fill on the labeled go-to-match card.
    pub league_go_match_focused: bool,
    /// Both visually distinct league points tiles were verified on this frame.
    pub league_points_focus: Option<LeaguePointsFocus>,
    /// Unique focus in the league-home purchase route.
    pub league_purchase_focus: Option<LeaguePurchaseFocus>,
    /// Verified current focus of a 3000/6000/9000-point league debit prompt: true = pay, false = cancel.
    pub league_debit_focus: Option<bool>,
    /// One uniquely highlighted, semantically identified store row.
    pub league_item_focus: Option<LeagueItemFocus>,
    /// Focused EXP label and status independently verified by same-frame ROI.
    pub league_item_reread_row: Option<i32>,
    /// A same-frame white row whose multiplier is known but status is unreadable.
    /// Directional navigation only; never an authorization to confirm.
    pub league_item_directional_row: Option<i32>,
    /// 种马技巧训练页是否有空附加技巧槽（5 格蓝 `+` 像素兜底）。
    pub stud_empty_skill_slot: bool,
    /// Green skill overlay and the white, centered OK control are both visible.
    pub stud_skill_panel: bool,
    /// Independent of recognized text. Only meaningful inside a verified green card.
    pub stud_skill_ok_shape: bool,
    /// Unique current focus of a verified 0GP purchase or random x1 skill confirmation.
    /// true = intended transaction, false = cancel, None = insufficient evidence.
    pub stud_transaction_focus: Option<bool>,
    /// Independent same-frame local amount read; native purchase requires exact zero plus verified focus.
    pub stud_amount_review: Option<&'static str>,
    /// Current bright price row in the ordinary-player sort dialog.
    pub stud_sort_price_focused: bool,
    /// Verified OCR header and geometry of the right-hand player-action menu.
    pub stud_player_actions_panel: bool,
    /// Right-hand player-action menu with a unique bright selected row.
    pub stud_player_actions_first_focused: bool,
    /// Center of the unique white row in the training filter panel.
    pub stud_filter_focus_y: Option<f32>,
    /// Workshop navigation: verified bottom tile centre, not a guessed slot.
    pub stud_main_focus_x: Option<f32>,
    /// Workshop navigation: actual outlined card centre (including stacked rows).
    pub stud_submenu_focus_x: Option<f32>,
    pub stud_submenu_focus_y: Option<f32>,
    pub stud_top_focus_verified: bool,
    /// True when both top-tab pill and bottom-tile outline appear simultaneously.
    pub stud_focus_conflict: bool,
    /// Vertical client-area mapping for windowed WGC frames containing a title bar.
    pub client_y_offset: f32,
    pub client_y_scale: f32,
    /// 种马培育筛选页是否已高亮选中「未完成培育」行。
    pub stud_training_uncompleted_selected: bool,
}

impl ScreenProbes {
    /// Convert full-frame normalized Y to client-area normalized Y when a title bar was detected.
    #[must_use]
    pub(crate) fn client_y(&self, frame_y: f32) -> f32 {
        if self.client_y_scale > 0.0 && self.client_y_scale < 0.999 {
            (frame_y - self.client_y_offset) / self.client_y_scale
        } else {
            frame_y
        }
    }

    /// A verified loader is a veto even over readable background text.
    /// A weak corner hint is only a veto without independent evidence.
    /// This predicate never grants permission to issue a key.
    #[must_use]
    pub(crate) fn loading_veto(&self, independent_evidence: bool) -> bool {
        self.corner_loading_verified || (self.corner_loading_spinner && !independent_evidence)
    }
}

/// 未登录页焦点按钮（C# `LoginButtonFocus`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoginButtonFocus {
    /// 读不出或无像素输入。
    #[default]
    None,
    /// 焦点在「登录」。
    Login,
    /// 焦点在「退出游戏」。
    ExitGame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaguePointsFocus { Loan, Items }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeagueItemFocus {
    // Absolute order in the store, not screen row after scrolling.
    pub row: i32,
    pub in_use: bool,
}


/// 周活动介绍页聚焦按钮（C# `WkIntroFocus`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WeeklyIntroFocus {
    /// 读不出或无像素输入。
    #[default]
    Unknown,
    /// 焦点在「进入」。
    Enter,
    /// 焦点在「详情」。
    Detail,
}

/// 弹窗按钮的像素探针（`PopupBrain.PopupButton` 的 luma/accent 部分）。
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonProbe {
    /// 规范化后的标签（词芯）。
    pub label: String,
    /// 是否推进键。
    pub is_confirm: bool,
    /// 中心 x（归一化）。
    pub center_x: f32,
    /// 中心 y（归一化）。
    pub center_y: f32,
    /// 字高（归一化）。
    pub h: f32,
    /// 按钮底色中位亮度（`BandLuma`）。
    pub luma: i32,
    /// 青蓝填充占比（`AccentShare`）。
    pub accent: f32,
}


mod bgra;
mod league;
mod stud_nav_focus;
pub(crate) use stud_nav_focus::{main_label_rank as stud_main_label_rank, MAIN_LABELS as STUD_MAIN_LABELS};
mod weekly;
pub use weekly::WeeklyListPosition;
mod swap;

pub use bgra::{area_factor, to_reference, count_green, count_red, count_blue, median_luma, band_luma, accent_share, is_dialog_panel_on_black, HUB_SLOTS, bright_percent, count_white_ring, find_focused_slot, find_focused_slot_with_diag, frame_luma_grid, frame_motion_mad};
pub(crate) use bgra::{popup_has_unlabelled_button, weekly_footer_has_unlabelled_button, inspect_hub_focus, weekly_hub_focus};
pub use league::{skip_banner_has_check, LeaguePurchaseFocus, WeeklySettingsRow, corner_loading_spinner, verified_corner_loading_ring, compute_screen_probes};
pub(crate) use league::{MatchWakeCue, MatchWakeProbe, probe_match_wake, league_season_end_button, league_home_button, go_focused, recover_free_gp_focus, recover_league_exp_focus};
pub use weekly::{weekly_card_green_checks, weekly_main_reward_green_check, count_gray, detect_not_logged_in_focus, weekly_challenge_locks, weekly_challenge_checks, detect_weekly_intro_focus, detect_weekly_plan_badge, detect_weekly_sidebar_focus, LeagueDifficultyFocus, LeagueDifficultyProbe, stud_has_empty_skill_slot_pixels, stud_is_uncompleted_training_selected};
pub(crate) use weekly::{recompute_weekly_difficulty_focus, recompute_league_difficulty};
pub use swap::{ABILITY_BADGE_MIN_PIXELS, BRIGHT_CARD_MIN_SHARE, OVERALL_RATING_MIN_PIXELS, SORT_ARROW_MIN_TOTAL, BENCH_COLUMNS_FIXED, BENCH_ROW_TOPS, bench_column_centers, first_bright_card, overall_rating_checked, diag_sort_arrow, sort_arrow_up, compute_swap_probes};

#[cfg(test)]
mod tests;
