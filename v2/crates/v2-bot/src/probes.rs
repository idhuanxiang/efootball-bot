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

/// `classify` / `decide` 的像素探针输入。
///
/// 由引擎在有帧像素时填；`has_pixels == false` 时全部字段为默认值，
/// 各大脑退回词路行为。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScreenProbes {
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
    /// 「跳过比赛」横幅绿勾核验通过（`SkipBannerHasCheck`）。
    pub skip_banner_green: bool,
    /// 黑底居中浅色面板（掉线重连版式兜底 `IsDialogPanelOnBlack`）。
    pub dialog_panel_on_black: bool,
    /// Current pixels show a second button beside the only recognized confirm label.
    pub unlabelled_popup_button: bool,
    /// Missing sibling in the extended footer band; consumed only by weekly fallback.
    pub weekly_footer_unlabelled_button: bool,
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
    /// 周活动列表页 4 张卡右上角绿勾（C# `WeeklyBrain.DetectGreenCheck`）。
    pub weekly_card_green_checks: [bool; 4],
    /// Match the selected tab fill and distinguish a white card action from tab focus.
    pub weekly_list_focus: WeeklyListFocus,
    /// Verified first/last card focus after accounting for horizontal scroll.
    pub weekly_list_card_edge: Option<usize>,
    /// 周活动主页右栏主要奖励绿勾（C# `WeeklyBrain.IsMainRewardDone` 像素备份）。
    pub weekly_main_reward_green_check: bool,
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
    /// One uniquely highlighted, semantically identified store row.
    pub league_item_focus: Option<LeagueItemFocus>,
    /// Focused EXP label and status independently verified by same-frame ROI.
    pub league_item_reread_row: Option<i32>,
    /// A same-frame white row whose multiplier is known but status is unreadable.
    /// Directional navigation only; never an authorization to confirm.
    pub league_item_directional_row: Option<i32>,
    /// 种马技巧训练页是否有空附加技巧槽（5 格蓝 `+` 像素兜底）。
    pub stud_empty_skill_slot: bool,
    /// Verified OCR header and geometry of the right-hand player-action menu.
    pub stud_player_actions_panel: bool,
    /// Right-hand player-action menu with a unique bright selected row.
    pub stud_player_actions_first_focused: bool,
    /// Center of the unique white row in the training filter panel.
    pub stud_filter_focus_y: Option<f32>,
    /// 种马培育筛选页是否已高亮选中「未完成培育」行。
    pub stud_training_uncompleted_selected: bool,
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

// ---------------------------------------------------------------------------
// 帧访问
// ---------------------------------------------------------------------------

struct BgraView<'a> {
    data: &'a [u8],
    w: usize,
    h: usize,
    stride: usize,
}

impl<'a> BgraView<'a> {
    fn from_frame(frame: &'a Frame) -> Option<Self> {
        let w = frame.w as usize;
        let h = frame.h as usize;
        let stride = if frame.stride > 0 {
            frame.stride as usize
        } else {
            w * 4
        };
        if w < 100 || h < 100 || stride < w * 4 {
            return None;
        }
        if frame.bgra.len() < (h - 1) * stride + w * 4 {
            return None;
        }
        Some(Self {
            data: &frame.bgra,
            w,
            h,
            stride,
        })
    }

    #[inline]
    fn px(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = y * self.stride + x * 4;
        (self.data[i], self.data[i + 1], self.data[i + 2]) // B, G, R
    }

    /// 归一化区域 → 像素范围（钳制到帧内）。
    fn rect(&self, x0: f64, x1: f64, y0: f64, y1: f64) -> (usize, usize, usize, usize) {
        let xa = ((self.w as f64 * x0).max(0.0) as usize).min(self.w);
        let xb = ((self.w as f64 * x1).max(0.0) as usize).min(self.w);
        let ya = ((self.h as f64 * y0).max(0.0) as usize).min(self.h);
        let yb = ((self.h as f64 * y1).max(0.0) as usize).min(self.h);
        (xa, xb, ya, yb)
    }
}

/// Confirm an adjacent rectangular button fill, independently of its OCR.
pub(crate) fn popup_has_unlabelled_button(frame: &Frame, anchor_x: f32, anchor_y: f32) -> bool {
    popup_has_unlabelled_in_band(frame, anchor_x, anchor_y, false)
}

pub(crate) fn weekly_footer_has_unlabelled_button(frame: &Frame, anchor_x: f32, anchor_y: f32) -> bool {
    popup_has_unlabelled_in_band(frame, anchor_x, anchor_y, true)
}

fn popup_has_unlabelled_in_band(frame: &Frame, anchor_x: f32, anchor_y: f32, footer: bool) -> bool {
    let Some(view) = BgraView::from_frame(frame) else { return false };
    let (x, y) = (f64::from(anchor_x), f64::from(anchor_y));
    let y_band = if footer { 0.88..=0.96 } else { 0.36..=0.83 };
    if !(0.16..=0.84).contains(&x) || !y_band.contains(&y) {
        return false;
    }

    // Require the recognized label inside one button band, then require a
    // separate, similarly sized band on the same column (or row). Sample
    // parallel lines to avoid treating isolated text or a focus glow as a button.
    for vertical in [true, false] {
        let (main, cross) = if vertical { (y, x) } else { (x, y) };
        let bands = popup_button_bands(&view, main, cross, vertical, footer);
        for anchor in bands.iter().filter(|b| (b.center() - main).abs() <= 0.018) {
            let anchor_cross = popup_button_bands(&view, cross, anchor.center(), !vertical, footer);
            for other in bands.iter().filter(|b| {
                let gap = (b.start - anchor.end).max(anchor.start - b.end);
                let ratio = b.size() / anchor.size();
                gap >= 0.008
                    && (b.center() - anchor.center()).abs() <= if vertical { 0.178 } else { 0.39 }
                    && (0.65..=1.55).contains(&ratio)
            }) {
                let other_cross = popup_button_bands(&view, cross, other.center(), !vertical, footer);
                if anchor_cross.iter().filter(|b| (b.center() - cross).abs() <= 0.035)
                    .any(|a| other_cross.iter().any(|b| {
                        (a.center() - b.center()).abs() <= 0.026
                            && (0.65..=1.55).contains(&(b.size() / a.size()))
                    }))
                {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy)]
struct ButtonBand {
    start: f64,
    end: f64,
}

impl ButtonBand {
    fn center(self) -> f64 { (self.start + self.end) * 0.5 }
    fn size(self) -> f64 { self.end - self.start }
}

fn popup_button_bands(v: &BgraView<'_>, main: f64, cross: f64, vertical: bool, footer: bool) -> Vec<ButtonBand> {
    let (step, reach, min, max, offset) = if vertical {
        (0.004, 0.235, 0.034, 0.102, 0.043)
    } else {
        (0.006, 0.47, 0.100, 0.400, 0.012)
    };
    let first = (main - reach).max(if vertical { 0.29 } else { 0.08 });
    let last = (main + reach).min(if vertical {
        if footer { 0.99 } else { 0.89 }
    } else { 0.92 });
    let mut strips = Vec::with_capacity(((last - first) / step) as usize + 1);
    let mut pos = first;
    while pos <= last {
        let colors = [-1.52, -1.0, 1.0, 1.52].map(|f| {
            let across = (cross + f * offset).clamp(0.0, 0.999);
            let (x, y) = if vertical { (across, pos) } else { (pos, across) };
            v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize)
        });
        strips.push(colors);
        pos += step;
    }
    let difference = |a: (u8, u8, u8), b: (u8, u8, u8)| {
        a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(a.2.abs_diff(b.2))
    };
    let edges: Vec<_> = (2..strips.len().saturating_sub(2)).filter(|&i| {
        (0..4).filter(|&j| difference(strips[i - 2][j], strips[i + 2][j]) >= 16).count() >= 3
    }).collect();
    let mut out: Vec<ButtonBand> = Vec::new();
    for &i in &edges {
        for &j in &edges {
            if j <= i { continue; }
            let size = (j - i) as f64 * step;
            if size < min { continue; }
            if size > max { break; }
            let a = strips[i - 2];
            let b = strips[j + 2];
            let inside = [strips[i + (j - i) / 4], strips[(i + j) / 2], strips[j - (j - i) / 4]];
            // Both sides should return to approximately the same background.
            // Check interior across a broad region, not a lone boundary line.
            let strong = (0..4).filter(|&lane| {
                difference(a[lane], b[lane]) <= 14
                    && inside.iter().all(|c| difference(a[lane], c[lane]) >= 17)
                    // Highlighted buttons may use a horizontal gradient.
                    && difference(inside[0][lane], inside[2][lane]) <= if vertical { 38 } else { 70 }
            }).count();
            if strong < 3 {
                continue;
            }
            let hit = ButtonBand { start: first + i as f64 * step, end: first + j as f64 * step };
            if !out.iter().any(|b| (b.center() - hit.center()).abs() < 0.014) {
                out.push(hit);
            }
        }
    }
    out
}

/// 当前帧相对基准分辨率的面积比（`RegionProbe.AreaFactor`）。
#[must_use]
pub fn area_factor(w: u32, h: u32) -> f64 {
    if w == 0 || h == 0 {
        return 1.0;
    }
    REF_WIDTH * REF_HEIGHT / (f64::from(w) * f64::from(h))
}

/// 把采样计数换算到 1280×720 基准（`RegionProbe.ToReference`）。
#[must_use]
pub fn to_reference(count: usize, w: u32, h: u32) -> i32 {
    if count == 0 {
        return 0;
    }
    (count as f64 * area_factor(w, h)).round() as i32
}

// ---------------------------------------------------------------------------
// 区域计数（`RegionProbe`，2px 步进）
// ---------------------------------------------------------------------------

/// 区域内绿色像素计数：G>100 且比 R、B 均高出 40 以上。
#[must_use]
pub fn count_green(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if g > 100 && i32::from(g) > i32::from(r) + 40 && i32::from(g) > i32::from(b) + 40 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内红色像素计数：R≥80 且比 G、B 均高出 45 以上。
#[must_use]
pub fn count_red(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if r >= 80 && i32::from(r) > i32::from(g) + 45 && i32::from(r) > i32::from(b) + 45 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内蓝色像素计数：B>110 且比 R、G 均高出 55 以上。
#[must_use]
pub fn count_blue(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b > 110 && i32::from(b) > i32::from(r) + 55 && i32::from(b) > i32::from(g) + 55 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内亮度中位数（3px 步进采样，`RegionProbe.MedianLuma`）。
#[must_use]
pub fn median_luma(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut lumas: Vec<i32> = Vec::new();
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            lumas.push((i32::from(b) + i32::from(g) + i32::from(r)) / 3);
            x += 3;
        }
        y += 3;
    }
    if lumas.is_empty() {
        return 0;
    }
    lumas.sort_unstable();
    lumas[lumas.len() / 2]
}

// ---------------------------------------------------------------------------
// 整帧探针（`ScreenProbe`，2px 步进）
// ---------------------------------------------------------------------------

/// 右上角内容占比：x0.80~1.00 / y0.06~0.18，任一通道 >40 即非黑。
fn corner_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.80, 1.0, 0.06, 0.18);
    let mut samples = 0u32;
    let mut lit = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if b > 40 || g > 40 || r > 40 {
                lit += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        lit as f32 / samples as f32
    }
}

/// Central light and grass fractions share the exact same pixel grid.
fn central_light_and_pitch_shares(v: &BgraView) -> (f32, f32) {
    let (xa, xb, ya, yb) = v.rect(0.15, 0.85, 0.15, 0.85);
    let mut samples = 0u32;
    let mut lit = 0u32;
    let mut green = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if b > 180 && g > 180 && r > 180 {
                lit += 1;
            }
            let (bf, gf, rf) = (f32::from(b), f32::from(g), f32::from(r));
            if gf > 60.0 && gf > rf * 1.25 && gf > bf * 1.25 {
                green += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        (0.0, 0.0)
    } else {
        (lit as f32 / samples as f32, green as f32 / samples as f32)
    }
}

/// 暗场兜底：下半屏（y 60%~95%，x 10%~90%）G≥R 且 G-B≥5 的占比。
fn dark_pitch_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.10, 0.90, 0.60, 0.95);
    let mut samples = 0u32;
    let mut greenish = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if g >= r && i32::from(g) - i32::from(b) >= 5 {
                greenish += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        greenish as f32 / samples as f32
    }
}

/// 右下蓝推进键占比：x0.72~1.00 / y0.85~0.965，B>120 且 B>R×1.6、>G×1.4。
fn blue_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.72, 1.0, 0.85, 0.965);
    let mut samples = 0u32;
    let mut blue = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            let (bf, gf, rf) = (f32::from(b), f32::from(g), f32::from(r));
            if bf > 120.0 && bf > rf * 1.6 && bf > gf * 1.4 {
                blue += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        blue as f32 / samples as f32
    }
}

fn pre_match_roster_layout(v: &BgraView<'_>, words: &[Word]) -> bool {
    let mut rows = 0_u64;
    for w in words {
        let (x, y) = (w.x + w.w * 0.5, w.y + w.h * 0.5);
        let number = w.text.trim();
        if (0.02..0.09).contains(&x) && (0.18..0.69).contains(&y)
            && !number.is_empty() && number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit())
        {
            rows |= 1 << (y * 48.0) as u32;
        }
    }
    if rows.count_ones() < 5 {
        return false;
    }
    footer_tile_votes(v, [0.09, 0.13, 0.17], true) >= 6
        && footer_tile_votes(v, [0.405, 0.50, 0.58], false) >= 6
        && footer_tile_votes(v, [0.82, 0.91, 0.95], true) >= 6
}

fn footer_tile_votes(v: &BgraView<'_>, xs: [f64; 3], blue: bool) -> usize {
    xs.into_iter().flat_map(|x| [0.915, 0.936, 0.951].map(|y| (x, y)))
        .filter(|&(x, y)| {
            let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
            if blue {
                b > 120 && f32::from(b) > f32::from(r) * 1.6 && f32::from(b) > f32::from(g) * 1.4
            } else {
                b.max(g).max(r) < 65
            }
        }).count()
}

fn pre_match_stadium_layout(v: &BgraView<'_>) -> bool {
    footer_tile_votes(v, [0.255, 0.36, 0.46], false) >= 6
        && footer_tile_votes(v, [0.52, 0.60, 0.70], false) >= 6
        && footer_tile_votes(v, [0.82, 0.91, 0.95], true) >= 6
}

/// 「跳过比赛」横幅绿勾核验（C# `SkipBannerHasCheck`）：
/// 固定窗（x0.930~0.990 / y0.015~0.095）基准换算绿计数 ≥30，或
/// 「跳过比赛」词框右端自适应窗 ≥15。计数阈值照搬 C#，
/// **未在真机帧上标定**。无像素输入时调用方不调本函数。
#[must_use]
pub fn skip_banner_has_check(frame: &Frame, words: &[Word]) -> bool {
    if to_reference(
        count_green(frame, 0.930, 0.990, 0.015, 0.095),
        frame.w,
        frame.h,
    ) >= 30
    {
        return true;
    }
    let check_word = |w: &Word| -> bool {
        let t = crate::ocr_norm::normalize_text(&w.text);
        if !t.contains("跳过比赛") {
            return false;
        }
        let x0 = (w.x + w.w).clamp(0.0, 1.0);
        let x1 = (w.x + w.w + 0.16).clamp(0.0, 1.0);
        let y0 = (w.y - 0.04).clamp(0.0, 1.0);
        let y1 = (w.y + w.h + 0.06).clamp(0.0, 1.0);
        if x1 - x0 < 0.03 || y1 - y0 < 0.03 {
            return false;
        }
        to_reference(
            count_green(
                frame,
                f64::from(x0),
                f64::from(x1),
                f64::from(y0),
                f64::from(y1),
            ),
            frame.w,
            frame.h,
        ) >= 15
    };
    for w in words {
        if check_word(w) {
            return true;
        }
    }
    let merged = crate::perception::merge_line_words(words);
    for w in &merged {
        if check_word(w) {
            return true;
        }
    }
    false
}

/// Cheap, wake-only look at a running match. This never authorizes input or
/// classifies a popup: a positive hint only asks OCR and YOLO for fresh evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MatchWakeCue {
    Replay,
    Dialog,
    Settlement,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MatchWakeProbe {
    pub ordinary_pitch: bool,
    pub cue: Option<MatchWakeCue>,
}

impl MatchWakeProbe {
    pub fn popup_hint(self) -> bool {
        self.cue.is_some()
    }
}

#[must_use]
pub(crate) fn probe_match_wake(frame: &Frame) -> MatchWakeProbe {
    let Some(v) = BgraView::from_frame(frame) else {
        return MatchWakeProbe::default();
    };
    let px = |x: usize, y: usize| v.px(v.w * x / 100, v.h * y / 100);
    let mut central_green = 0;
    let mut central_light = 0;
    let mut lower_greenish = 0;
    let mut central_total = 0;
    let mut lower_total = 0;
    // One coarse pass, bounded by a fixed grid at every resolution. Unlike the
    // full probes, it neither merges OCR lines nor scans scenario-specific ROIs.
    for y in (15..=95).step_by(5) {
        for x in (10..=90).step_by(5) {
            let (b, g, r) = px(x, y);
            if (15..=85).contains(&y) && (15..=85).contains(&x) {
                central_total += 1;
                central_green += usize::from(pitch_green((b, g, r)));
                central_light += usize::from(b > 180 && g > 180 && r > 180);
            }
            if y >= 60 {
                lower_total += 1;
                lower_greenish += usize::from(g >= 12 && g >= r && i32::from(g) - i32::from(b) >= 5);
            }
        }
    }
    let pitch_like = central_green * 10 >= central_total * 3
        || lower_greenish * 10 >= lower_total * 6;
    let mostly_light = central_light * 10 >= central_total * 6;
    let cue = if centered_panel_hint(&px) {
        // A dialog on top of a replay must never authorize a replay crop.
        Some(MatchWakeCue::Dialog)
    } else if replay_badge_hint(&px) {
        Some(MatchWakeCue::Replay)
    } else if !pitch_like && settlement_navigation_hint(&px) {
        Some(MatchWakeCue::Settlement)
    } else {
        None
    };
    MatchWakeProbe {
        ordinary_pitch: pitch_like && !mostly_light && cue.is_none(),
        cue,
    }
}

/// Full-time statistics layout: a bright left action tile above its dim
/// companion, and the dark scoreboard on the right. Wake only; the main
/// classifier still decides which page arrived and what (if anything) to press.
fn settlement_navigation_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    let bright_tile = [7, 20, 29, 38].into_iter()
        .flat_map(|y| [5, 9, 18, 21].map(|x| px(x, y)))
        .filter(|&(b, g, r)| b.min(g).min(r) >= 178)
        .count();
    let dark_canvas = [32, 46, 61, 77].into_iter()
        .flat_map(|y| [30, 45, 61, 78, 94].map(|x| px(x, y)))
        .filter(|&(b, g, r)| b.max(g).max(r) <= 100)
        .count();
    let lower_tile = [52, 64, 77].into_iter()
        .flat_map(|y| [6, 10, 18].map(|x| px(x, y)))
        .filter(|&(b, g, r)| (23..=100).contains(&b.max(g).max(r)))
        .count();
    bright_tile >= 13 && dark_canvas >= 16 && lower_tile >= 6
}

fn pitch_green((b, g, r): (u8, u8, u8)) -> bool {
    let g = u16::from(g);
    g > 60 && g * 4 > u16::from(r) * 5 && g * 4 > u16::from(b) * 5
}

/// Replay has a dark-blue title bar on the left and a rose outline on the
/// top-right control. Pair them to avoid waking on the ordinary scoreboard.
fn replay_badge_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    let title_hits = [9, 10, 11]
        .into_iter()
        .flat_map(|y| [8, 10, 13, 19, 21, 24].map(|x| px(x, y)))
        .filter(|&(b, g, r)| (25..=90).contains(&b) && g < 35 && r < 35 && b >= g + 15)
        .count();
    if title_hits < 12 {
        return false;
    }
    (5..=12)
        .flat_map(|y| (86..=97).map(move |x| px(x, y)))
        .filter(|&(b, g, r)| r > 165 && b > 55 && g < 75 && r > b.saturating_add(35))
        .take(2)
        .count()
        == 2
}

/// Central light or dark panel over a different background. A uniform band
/// across three rows triggers a re-read even if most of the frame is grass.
/// Dark grass itself is excluded; neither geometry nor color chooses a button.
fn centered_panel_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    fn dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u16 {
        u16::from(a.0.abs_diff(b.0)) + u16::from(a.1.abs_diff(b.1)) + u16::from(a.2.abs_diff(b.2))
    }
    let mut run = 0;
    for y in (23..=77).step_by(3) {
        let anchor = px(50, y);
        let center = [35, 40, 45, 55, 60, 65].map(|x| px(x, y));
        let [left_edge, left_inner, right_inner, right_edge] = [8, 15, 85, 92].map(|x| px(x, y));
        let (b, g, r) = anchor;
        let max = b.max(g).max(r);
        let min = b.min(g).min(r);
        let panel_tone = (min > 125 && max - min < 42)
            || (max < 120 && g <= b.saturating_add(12) && g <= r.saturating_add(12));
        let row = panel_tone
            && center.into_iter().filter(|&p| dist(p, anchor) <= 65).count() >= 5
            && dist(left_edge, anchor).max(dist(left_inner, anchor)) >= 90
            && dist(right_edge, anchor).max(dist(right_inner, anchor)) >= 90;
        run = if row { run + 1 } else { 0 };
        if run >= 3 {
            return true;
        }
    }
    false
}

/// Find the next-season label in the top-left card, including an OCR split.
pub(crate) fn league_season_end_button(words: &[Word]) -> Option<(f32, f32)> {
    league_home_button(words, "下个赛季")
}

pub(crate) fn league_home_button(words: &[Word], label: &str) -> Option<(f32, f32)> {
    crate::perception::find_local_label(words, label, |w| {
        let x = w.x + w.w * 0.5;
        let y = w.y + w.h * 0.5;
        (0.06..0.26).contains(&x) && (0.18..0.32).contains(&y)
    }).map(|hit| (hit.right, hit.center_y))
}

pub(crate) fn go_focused(frame: &Frame, words: &[Word]) -> bool {
    BgraView::from_frame(frame).is_some_and(|v| {
        league_home_button_focused(&v, league_home_button(words, "前往比赛"))
    })
}

fn league_home_button_focused(v: &BgraView<'_>, label: Option<(f32, f32)>) -> bool {
    let Some((text_right, y)) = label else {
        return false;
    };
    // Sample the flat fill to the right of the text, away from the white outline.
    if text_right > 0.181 {
        return false;
    }
    let mut white = 0;
    for dx in [0.021, 0.038, 0.055] {
        for dy in [-0.027, 0.0, 0.027] {
            let (b, g, r) = v.px(
                ((text_right + dx) as f64 * v.w as f64) as usize,
                ((y + dy) as f64 * v.h as f64) as usize,
            );
            let low = b.min(g).min(r);
            let high = b.max(g).max(r);
            white += usize::from(low >= 220 && high - low <= 24);
        }
    }
    white >= 8
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaguePurchaseFocus { Go, InfoIcon, Schedule, Points, Record, Info, Advice }

fn league_purchase_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeaguePurchaseFocus> {
    use LeaguePurchaseFocus::*;
    // Coordinates are relative to the game client. Every labeled actionable
    // tile needs its own local OCR match, not just the surrounding page text.
    let label = |names: &[&str], center_x: f32, center_y: f32| {
        names.iter().any(|name| crate::perception::find_local_label(words, name, |w| {
            (w.x + w.w * 0.5 - center_x).abs() < 0.11
                && (w.y + w.h * 0.5 - center_y).abs() < 0.042
        }).is_some())
    };
    let go = league_home_button(words, "前往比赛");
    let schedule_label = label(&["赛程表"], 0.10, 0.385);
    let points_label = label(&["兑换积分"], 0.43, 0.385);
    let record_label = label(&["赛季纪录", "赛季记录"], 0.43, 0.57);
    let fill = |x: f64, y: f64| {
        let mut count = 0;
        for dx in [-0.009, 0.0, 0.009] {
            for dy in [-0.016, 0.0, 0.016] {
                let (b, g, r) = v.px(((x + dx) * v.w as f64) as usize, ((y + dy) * v.h as f64) as usize);
                let lo = r.min(g).min(b);
                count += usize::from(lo >= 210 && r.max(g).max(b) - lo <= 30);
            }
        }
        count >= 8
    };
    // Confirming the already-highlighted exchange card is independent of OCR
    // reading its title: its wide white fill is well inside the card, while
    // the neighbouring record card below is still dark. The two OCR anchors
    // tie that geometry to this specific league layout. Keep the original
    // directional decisions for every other focus.
    if go.is_some() && schedule_label && (points_label || record_label)
        && fill(0.61, 0.380) && fill(0.61, 0.442)
        && !fill(0.61, 0.600)
    {
        return Some(Points);
    }
    if go.is_none() || !schedule_label || !points_label {
        return None;
    }
    // The schedule card keeps its artwork when selected. Match its two
    // upright outline edges, allowing a small horizontal viewport offset.
    let fw = v.w as f64;
    let fh = v.h as f64;
    let edge = |x: usize, min: u8| {
        [0.43, 0.48, 0.54, 0.59].into_iter().filter(|&y| {
            let (b, g, r) = v.px(x, (y * fh) as usize);
            let lo = r.min(g).min(b);
            lo >= min && r.max(g).max(b) - lo <= 28
        }).count() >= 3
    };
    let schedule = ((0.026 * fw) as usize..=(0.049 * fw) as usize).any(|left| {
        edge(left, 42) && {
            let start = (left + (0.297 * fw) as usize).max((0.329 * fw) as usize);
            let end = (left + (0.309 * fw) as usize).min((0.350 * fw) as usize);
            (start..=end).any(|right| edge(right, 70))
        }
    });
    let candidates = [
        (Go, league_home_button_focused(v, league_home_button(words, "前往比赛"))),
        (InfoIcon, fill(0.321, 0.279)),
        (Schedule, schedule),
        (Points, fill(0.54, 0.421)),
        (Record, record_label && fill(0.54, 0.621)),
        (Info, label(&["赛事信息"], 0.11, 0.755) && fill(0.18, 0.796)),
        (Advice, label(&["建议"], 0.41, 0.755) && fill(0.54, 0.796)),
    ];
    let mut found = candidates.into_iter().filter_map(|(focus, selected)| selected.then_some(focus));
    let unique = found.next()?;
    found.next().is_none().then_some(unique)
}

/// Recognize both tile labels and compare the white/gray card fills beneath
/// them. Sample relative to this frame's OCR geometry, never fixed pixels.
fn league_points_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeaguePointsFocus> {
    let cy = |w: &Word| f64::from(w.y + w.h * 0.5);
    let cx = |w: &Word| f64::from(w.x + w.w * 0.5);
    if !words.iter().any(|w| cy(w) < 0.27 && w.text.contains("我的联赛积分")) {
        return None;
    }
    let tile = |label: &str| {
        let mut hits = words.iter().filter(|w| (0.27..=0.64).contains(&cy(w))
            && (0.08..=0.84).contains(&cx(w))
            && w.text.chars().filter(|c| !c.is_whitespace()).eq(label.chars()));
        let only = hits.next();
        hits.next().is_none().then_some(only)
    };
    // Always require the actual item label. If only the rental caption
    // dropped out, sample the opposite card in the standard two-card layout.
    let items = tile("我的联赛物品")??;
    let loan = tile("租借球员")?;
    let (lx, ly) = match loan {
        Some(w) => (cx(w), cy(w)),
        None if (0.43..=0.55).contains(&cx(items)) && (0.33..=0.52).contains(&cy(items)) => {
            (cx(items) - 0.31, cy(items))
        }
        None => return None,
    };
    if (ly - cy(items)).abs() > 0.052 || !(0.17..=0.49).contains(&(cx(items) - lx)) {
        return None;
    }
    let fill = |x0: f64, y0: f64| {
        let mut white = 0;
        let mut gray = 0;
        for dy in [0.105, 0.147, 0.189] {
            for dx in [-0.034, 0.0, 0.034] {
                let (x, y) = (x0 + dx, y0 + dy);
                let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
                let hi = b.max(g).max(r);
                let lo = b.min(g).min(r);
                white += usize::from(lo >= 205 && hi - lo <= 32);
                gray += usize::from(lo >= 19 && hi <= 118 && hi - lo <= 32);
            }
        }
        (white >= 8, gray >= 8)
    };
    let cards = (fill(lx, ly), fill(cx(items), cy(items)));
    // With a missing rental caption, also require both card bodies to
    // extend to the right of the label. A white button alone is insufficient.
    if loan.is_none() && cards != (fill(lx + 0.075, ly), fill(cx(items) + 0.075, cy(items))) {
        return None;
    }
    match cards {
        ((true, false), (false, true)) => Some(LeaguePointsFocus::Loan),
        ((false, true), (true, false)) => Some(LeaguePointsFocus::Items),
        _ => None,
    }
}

// The shared normalizer strips the multiplication sign. Preserve it only
// inside item titles; never infer a multiplier from a bare digit or price.
fn item_label(text: &str) -> String {
    crate::ocr_norm::normalize_text(&text.replace('×', "x")).to_ascii_lowercase()
}

fn exp_row(text: &str) -> Option<i32> {
    let normalized = item_label(text);
    let label = normalized.strip_prefix("exp").unwrap_or(&normalized);
    // Grouped OCR sometimes joins the five-match subtitle before or after the title.
    let label = label.strip_prefix("有效场数5场")
        .or_else(|| label.strip_suffix("有效场数5场"))
        .unwrap_or(label);
    match label.strip_prefix("经验值")? {
        "2x" | "x2" | "2倍" => Some(4),
        "3x" | "x3" | "3倍" => Some(5),
        "4x" | "x4" | "4倍" => Some(6),
        _ => None,
    }
}

fn league_item_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeagueItemFocus> {
    let cy = |w: &Word| f64::from(w.y+w.h*0.5);
    if !words.iter().any(|w| cy(w)<0.25 && w.text.contains("我的联赛物品"))
        || words.iter().any(|w| w.text.contains("选择要使用的物品")
            || w.text.trim()=="使用物品" || w.text.contains("付款确认"))
    { return None; }
    let mut found = None;
    for line in crate::perception::grouped_lines(words) {
        let Some(anchor) = line.iter().copied().find(|w| {
            (0.18..=0.82).contains(&cy(w)) && (0.13..=0.48).contains(&w.x)
        }) else { continue; };
        let text: String = line.iter().filter(|w| w.x < 0.61)
            .map(|w| item_label(&w.text)).collect();
        // The green Exp. icon can be a separate OCR word on the same line.
        let variants = [
            ("状态普通",1), ("状态好",2), ("状态杰出",3),
            ("教练强化",13), ("教练加成",13),
        ];
        let Some(row) = exp_row(&text).or_else(|| variants.iter()
            .find(|(stem,_)| text.starts_with(stem)).map(|(_, row)| *row)) else { continue; };
        let mut whites = 0;
        for dx in [0.17,0.24,0.31] {
            for dy in [-0.018,0.012,0.035] {
                let (x,y)=(f64::from(anchor.x)+dx, cy(anchor)+dy);
                let (b,g,r)=v.px((x*v.w as f64) as usize,(y*v.h as f64) as usize);
                let lo=b.min(g).min(r);
                let hi=b.max(g).max(r);
                whites += usize::from(lo>=208 && hi-lo<=30);
            }
        }
        if whites >= 8 {
            if found.is_some() { return None; }
            let in_use = words.iter().any(|w| {
                (cy(w)-cy(anchor)).abs()<0.05 && w.text.contains("使用中")
            });
            found=Some(LeagueItemFocus{row,in_use});
        }
    }
    found
}

/// Read only the uniquely white store row when the full-frame OCR failed
/// to label the focus. Visibility of a multiplier elsewhere never confirms it.
pub(crate) fn recover_league_exp_focus(
    frame: &Frame,
    words: &[Word],
    mut read_line: impl FnMut(&v2_vision::Bgra<'_>, bool) -> Option<Word>,
) -> Option<(i32, Option<bool>)> {
    let v = BgraView::from_frame(frame)?;
    // Use the empty center of the row, not the variable artwork on the left.
    let sample = |y: usize| {
        let mut white = 0;
        for x in [0.42, 0.49, 0.56, 0.63, 0.70] {
            let (b, g, r) = v.px((x * v.w as f64) as usize, y);
            let lo = r.min(g).min(b);
            white += usize::from(lo >= 208 && r.max(g).max(b) - lo <= 30);
        }
        white >= 4
    };
    let start = (v.h as f64 * 0.14) as usize;
    let end = (v.h as f64 * 0.89) as usize;
    let mut bands = Vec::new();
    let mut y = start;
    while y < end {
        if !sample(y) {
            y += 1;
            continue;
        }
        let top = y;
        while y < end && sample(y) {
            y += 1;
        }
        let height = (y - top) as f64 / v.h as f64;
        if (0.105..=0.185).contains(&height) {
            bands.push((top, y));
        }
    }
    let &[(top, bottom)] = bands.as_slice() else { return None; };
    let height = (bottom - top) as f32;
    let h = v.h as f32;
    let title = crate::match_numbers::Region {
        x0: 0.215, x1: 0.395,
        y0: (top as f32 + height * 0.23) / h,
        y1: (top as f32 + height * 0.53) / h,
    };
    let mut row = None;
    for w in words.iter().filter(|word| {
        (title.x0..title.x1).contains(&(word.x + word.w * 0.5))
            && (title.y0..title.y1).contains(&(word.y + word.h * 0.5))
    }) {
        if let Some(value) = exp_row(&w.text) {
            if row.is_some_and(|previous| previous != value) { return None; }
            row = Some(value);
        }
    }
    let row = match row {
        Some(row) => row,
        None => {
            let (title, _, _) = title.crop(frame)?;
            let first = read_line(&title, false);
            let parsed = first.as_ref().and_then(|word| exp_row(&word.text));
            if parsed.is_none() || first.as_ref().is_some_and(|w| w.score > 0.0 && w.score < 0.90) {
                // A second opinion can guide scrolling, never authorize a purchase
                // from a label missing in the primary read.
                if let Some(review) = read_line(&title, true) {
                    let reviewed = exp_row(&review.text)?;
                    if parsed.is_some_and(|r| r != reviewed) { return None; }
                    if parsed.is_none() {
                        return (0.94..=1.0).contains(&review.score).then_some((reviewed, None));
                    }
                }
            }
            parsed?
        }
    };
    let status = crate::match_numbers::Region {
        x0: 0.735, x1: 0.84,
        y0: (top as f32 + height * 0.31) / h,
        y1: (top as f32 + height * 0.68) / h,
    };
    let is_price = |text: &str| {
        let text = crate::ocr_norm::normalize_text(text);
        text.chars().filter(|c| c.is_ascii_digit()).count() >= 3
            && text.chars().all(|c| c.is_ascii_digit() || matches!(c, 'M' | 'm'))
    };
    let mut active = false;
    let mut priced = false;
    for w in words.iter().filter(|word| {
        (0.70..0.86).contains(&(word.x + word.w * 0.5))
            && (status.y0..status.y1).contains(&(word.y + word.h * 0.5))
    }) {
        active |= w.text.contains("使用中");
        priced |= is_price(&w.text);
    }
    let in_use = if active {
        Some(true)
    } else if priced {
        Some(false)
    } else {
        status.crop(frame).and_then(|(crop, _, _)| read_line(&crop, false)).and_then(|word| {
            if word.text.contains("使用中") { Some(true) }
            else if is_price(&word.text) { Some(false) }
            else { None }
        })
    };
    Some((row, in_use))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeeklySettingsRow { Difficulty, Team, Auto, Flexible }

fn weekly_dropdown_focus(v: &BgraView<'_>, words: &[Word]) -> Option<usize> {
    if !words.iter().any(|w| w.x > 0.5 && w.y < 0.18 && w.text.contains("活动设置")) {
        return None;
    }
    let mut rows = 0u8;
    let mut focus = None;
    for word in words {
        let y = word.y + word.h * 0.5;
        // The collapsed value stays white at y=0.25 even while the list is open.
        if !(0.53..0.72).contains(&word.x) || !(0.285..0.66).contains(&y) { continue; }
        let text = crate::ocr_norm::normalize_text(&word.text);
        let Some(idx) = crate::scenarios::DIFFICULTIES.iter().position(|name| *name == text) else { continue };
        rows |= 1 << idx;
        let bright = [0.72, 0.79, 0.86].into_iter().all(|x| {
            let (b, g, r) = v.px((x * v.w as f32) as usize, (y * v.h as f32) as usize);
            b.min(g).min(r) >= 210
        });
        if bright && focus.replace(idx).is_some() { return None; }
    }
    if rows.count_ones() >= 2 { focus } else { None }
}

fn weekly_settings_focus(v: &BgraView<'_>, words: &[Word]) -> Option<WeeklySettingsRow> {
    use WeeklySettingsRow::*;
    let cx = |w: &Word| w.x + w.w * 0.5;
    let cy = |w: &Word| w.y + w.h * 0.5;
    if !words.iter().any(|w| cx(w) > 0.52 && cy(w) < 0.19 && w.text.contains("活动设置")) {
        return None;
    }
    let find = |label: &str| {
        let mut found = words.iter().filter(|w| {
            (0.52..=0.83).contains(&cx(w)) && (0.13..=0.78).contains(&cy(w))
                && {
                    let t = crate::ocr_norm::normalize_text(&w.text);
                    t == label || (label == "弹性自动控制" && t.starts_with("弹性") && t.ends_with("动控制"))
                }
        });
        let first = found.next()?;
        found.next().is_none().then_some(cy(first))
    };
    let auto = find("自动控制")?;
    let flexible = find("弹性自动控制")?;
    let pitch = flexible - auto;
    if !(0.065..=0.25).contains(&pitch) { return None; }
    let rows = [(Difficulty, find("赛事等级")), (Team, find("选择的球队")),
        (Auto, Some(auto)), (Flexible, Some(flexible))];
    let mut focused = None;
    let mut gray_rows = 0;
    for (row, y) in rows {
        let Some(y) = y else { continue };
        let fill_y = y + pitch * 0.34;
        let mut white = 0;
        let mut gray = 0;
        for dy in [-0.008, 0.0, 0.008] {
            for x in [0.67, 0.76, 0.85] {
                let (b, g, r) = v.px((x * v.w as f32) as usize, ((fill_y + dy) * v.h as f32) as usize);
                let (hi, lo) = (b.max(g).max(r), b.min(g).min(r));
                white += usize::from(lo >= 205 && hi - lo <= 32);
                gray += usize::from(lo >= 49 && hi <= 121 && hi - lo <= 25);
            }
        }
        if white >= 8 && focused.replace(row).is_some() { return None; }
        gray_rows += usize::from(gray >= 8);
    }
    if gray_rows >= 1 { focused } else { None }
}

/// 对一帧算出全部探针（引擎 `observe()` 每帧调用）。
///
/// 判定阈值（内容角 0.10、草地绿 0.30、暗场兜底 0.60、亮色页 0.60、
/// 蓝推进键 0.12）照搬 C# `ScreenProbe.cs`，**未在真机帧上标定**。
#[must_use]
pub fn compute_screen_probes(frame: &Frame, words: &[Word]) -> ScreenProbes {
    let Some(v) = BgraView::from_frame(frame) else {
        return ScreenProbes::default();
    };
    let corner = corner_share(&v);
    let (light, pitch) = central_light_and_pitch_shares(&v);
    let dark = dark_pitch_share(&v);
    let blue = blue_share(&v);
    let challenge_hint = words.iter().any(|w| {
        let text = crate::ocr_norm::normalize_text(&w.text);
        text.contains("挑战") || text.contains("战清单") || text.contains("比赛次数上限")
    });
    let (stud_player_actions_panel, stud_player_actions_first_focused) =
        stud_player_actions_probes(frame, words);
    let weekly_focus = weekly_list_focus(&v, frame);
    ScreenProbes {
        has_pixels: true,
        weekly_settings_focus: weekly_settings_focus(&v, words),
        weekly_dropdown_focus: weekly_dropdown_focus(&v, words),
        top_right_has_content: corner >= 0.10,
        pitch_like: pitch >= 0.30 || dark >= 0.60,
        mostly_light_page: light >= 0.60,
        blue_advance_button: blue >= 0.12,
        pre_match_roster_layout: blue >= 0.12 && pre_match_roster_layout(&v, words),
        pre_match_stadium_layout: blue >= 0.12 && pitch >= 0.12 && pre_match_stadium_layout(&v),
        skip_banner_green: skip_banner_has_check(frame, words),
        dialog_panel_on_black: is_dialog_panel_on_black(frame),
        unlabelled_popup_button: false,
        weekly_footer_unlabelled_button: false,
        corner_content_share: corner,
        light_share: light,
        pitch_share: pitch,
        dark_pitch_share: dark,
        blue_share: blue,
        swap: compute_swap_probes(frame, words),
        weekly_card_green_checks: weekly_card_green_checks(frame),
        weekly_list_focus: weekly_focus,
        weekly_list_card_edge: (weekly_focus == WeeklyListFocus::AiCard)
            .then(|| weekly_list_card_edge(&v, frame)).flatten(),
        weekly_main_reward_green_check: weekly_main_reward_green_check(frame),
        not_logged_in_focus: detect_not_logged_in_focus(frame),
        weekly_challenge_locks: weekly_challenge_locks(frame),
        weekly_challenge_checks: weekly_challenge_checks(frame),
        weekly_challenge_first_focused: challenge_hint && weekly_challenge_slot_focused(&v, false),
        weekly_challenge_second_focused: challenge_hint && weekly_challenge_slot_focused(&v, true),
        weekly_challenge_second_visible: challenge_hint && weekly_challenge_second_card_present(&v),
        weekly_intro_focus: detect_weekly_intro_focus(frame, words),
        weekly_plan_badge: detect_weekly_plan_badge(frame, words),
        weekly_sidebar_focus: detect_weekly_sidebar_focus(frame, words),
        weekly_difficulty_focus: detect_weekly_difficulty_focus(&v, words),
        weekly_difficulty_layout: weekly_difficulty_header(words, "赛事等级") && weekly_difficulty_grid(&v),
        league_difficulty: detect_league_difficulty(&v, words),
        league_season_end_focused: league_home_button_focused(&v, league_season_end_button(words)),
        league_go_match_focused: league_home_button_focused(
            &v, league_home_button(words, "前往比赛"),
        ),
        league_points_focus: league_points_focus(&v, words),
        league_purchase_focus: league_purchase_focus(&v, words),
        league_item_focus: league_item_focus(&v, words),
        league_item_reread_row: None,
        league_item_directional_row: None,
        stud_empty_skill_slot: stud_has_empty_skill_slot_pixels(frame),
        stud_player_actions_panel,
        stud_player_actions_first_focused,
        stud_filter_focus_y: stud_filter_focus_y(&v, words),
        stud_training_uncompleted_selected: stud_is_uncompleted_training_selected(frame, words),
    }
}

// ---------------------------------------------------------------------------
// 周活动完成态绿勾探针（C# `WeeklyBrain.DetectGreenCheck` / `IsMainRewardDone`）
// ---------------------------------------------------------------------------

/// 周活动列表卡右缘 x 坐标（槽位 0..4；C# `WeeklyBrain.CardRightEdges`）。
fn weekly_list_focus(v: &BgraView<'_>, frame: &Frame) -> WeeklyListFocus {
    use WeeklyListFocus::*;
    let (top, height) = client_vertical_bounds(frame);
    let get = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    let fill = |x| {
        let mut samples = [0; 6];
        for (i, (dx, y)) in [-0.045, 0.055].into_iter()
            .flat_map(|dx| [0.061, 0.088, 0.099].map(|y| (dx, y))).enumerate()
        {
            let (b, g, r) = get(x + dx, y);
            let lo = b.min(g).min(r);
            samples[i] = if b.max(g).max(r) - lo < 23 { lo } else { 0 };
        }
        samples.sort_unstable();
        samples[3]
    };
    let (left, right) = (fill(0.395), fill(0.602));
    let ai = if left >= 60 && left.saturating_sub(right) >= 20 {
        true
    } else if right >= 60 && right.saturating_sub(left) >= 20 {
        false
    } else {
        return Unknown;
    };
    if left.max(right) >= 205 {
        return if ai { AiTab } else { PlayersTab };
    }
    let white_card = [0.20, 0.50, 0.80].into_iter().filter(|x| {
        [-0.072, -0.048, 0.045, 0.072].into_iter()
            .flat_map(|dx| [0.790, 0.805, 0.818].map(|y| (dx, y)))
            .filter(|&(dx, y)| {
                let (b, g, r) = get(x + dx, y);
                b.min(g).min(r) >= 205
            }).count() >= 9
    }).count() == 1;
    match (ai, white_card) {
        (true, true) => AiCard,
        (false, true) => PlayersCard,
        _ => Unknown,
    }
}

fn weekly_list_card_edge(v: &BgraView<'_>, frame: &Frame) -> Option<usize> {
    let (top, height) = client_vertical_bounds(frame);
    let pixel = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    let bright_footer = |x: f64| {
        [-0.072, -0.048, 0.045, 0.072].into_iter()
            .flat_map(|dx| [0.790, 0.805, 0.818].map(|y| (dx, y)))
            .filter(|&(dx, y)| {
                let (b, g, r) = pixel(x + dx, y);
                b.min(g).min(r) >= 205
            }).count() >= 9
    };
    let artwork = |x: f64| {
        [0.28, 0.34, 0.40, 0.46, 0.52, 0.58, 0.64, 0.70].into_iter()
            .filter(|&y| {
                let (b, g, r) = pixel(x, y);
                r.max(g) >= 58 || b.min(r).min(g) >= 30
            }).count()
    };
    let (left, right) = (artwork(0.028), artwork(0.979));
    if left <= 1 && right >= 3 && bright_footer(0.20) {
        Some(0)
    } else if left >= 3 && right <= 1 && bright_footer(0.80) {
        Some(3)
    } else {
        None
    }
}

const WEEKLY_CARD_RIGHT_EDGES: [f64; 4] = [0.352, 0.643, 0.946, 1.24];

/// 周活动列表卡右上角绿色勾（该活动主要奖励已完成，不进入；阈值 50，换算到 1280×720 基准）。
#[must_use]
pub fn weekly_card_green_checks(frame: &Frame) -> [bool; 4] {
    let mut out = [false; 4];
    for (slot, right) in WEEKLY_CARD_RIGHT_EDGES.iter().enumerate() {
        let count = to_reference(
            count_green(frame, right - 0.065, right - 0.005, 0.150, 0.265),
            frame.w,
            frame.h,
        );
        out[slot] = count >= 50;
    }
    out
}

/// 周活动主页右栏「主要奖励已获得」绿勾像素备份（C# `WeeklyBrain.IsMainRewardDone`）。
#[must_use]
pub fn weekly_main_reward_green_check(frame: &Frame) -> bool {
    to_reference(
        count_green(frame, 0.920, 0.965, 0.635, 0.715),
        frame.w,
        frame.h,
    ) >= 50
}

/// 区域内灰色像素计数（2px 步进采样，C# `RegionProbe.CountGray`）。
#[must_use]
pub fn count_gray(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            let lum = (i32::from(b) + i32::from(g) + i32::from(r)) / 3;
            let mx = b.max(g).max(r);
            let mn = b.min(g).min(r);
            if mx - mn < 30 && (90..=220).contains(&lum) {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 未登录页焦点按钮探测（C# `MatchBrain.DetectNotLoggedInFocus`）。
#[must_use]
pub fn detect_not_logged_in_focus(frame: &Frame) -> LoginButtonFocus {
    let Some(v) = BgraView::from_frame(frame) else {
        return LoginButtonFocus::None;
    };
    let (xa, xb, ya, yb) = v.rect(0.52, 0.77, 0.47, 0.70);
    let span = (xb.saturating_sub(xa)).max(1);
    let mut best_start = 0usize;
    let mut best_len = 0usize;
    let mut run_start: Option<usize> = None;
    for y in ya..yb {
        let mut sum = 0i64;
        for x in xa..xb {
            let (b, g, r) = v.px(x, y);
            sum += i64::from(luma601(b, g, r));
        }
        if sum / span as i64 >= 140 {
            let s = *run_start.get_or_insert(y);
            let len = y - s + 1;
            if len > best_len {
                best_len = len;
                best_start = s;
            }
        } else {
            run_start = None;
        }
    }
    if best_len < yb.saturating_sub(ya) / 10 {
        return LoginButtonFocus::None;
    }
    let center_y = (best_start as f64 + best_len as f64 / 2.0) / v.h as f64;
    if center_y < 0.58 {
        LoginButtonFocus::Login
    } else {
        LoginButtonFocus::ExitGame
    }
}

const CHALLENGE_SLOT_RIGHTS: [f64; 2] = [0.352, 0.645];

// 首卡内部选两个远离标题、编号及底栏的大白底区域；右卡不得同时亮白。
fn weekly_challenge_slot_focused(v: &BgraView<'_>, right: bool) -> bool {
    let white = |x0: f64, x1: f64, y0: f64, y1: f64| {
        let mut count = 0;
        for row in 0..5 {
            for col in 0..5 {
                let x = x0 + (x1 - x0) * (f64::from(col) + 0.5) / 5.0;
                let y = y0 + (y1 - y0) * (f64::from(row) + 0.5) / 5.0;
                let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
                let lo = b.min(g).min(r);
                let hi = b.max(g).max(r);
                count += i32::from(lo >= 220 && hi - lo <= 22);
            }
        }
        count
    };
    let (x0, x1, other0, other1) = if right {
        (0.39, 0.61, 0.09, 0.31)
    } else {
        (0.09, 0.31, 0.39, 0.61)
    };
    white(x0, x1, 0.53, 0.66) >= 23
        && white(x0, x1, 0.69, 0.81) >= 23
        && white(other0, other1, 0.53, 0.81) <= 2
}

fn weekly_challenge_second_card_present(v: &BgraView<'_>) -> bool {
    // Sample inside the lower body, away from the number, title, lock and check.
    let mut dark = 0;
    let mut light = 0;
    for y in [0.57, 0.64, 0.71, 0.78] {
        for x in [0.41, 0.46, 0.52, 0.57, 0.61] {
            let (b, g, r) = v.px((v.w as f64 * x) as usize, (v.h as f64 * y) as usize);
            let lo = b.min(g).min(r);
            let hi = b.max(g).max(r);
            if hi - lo <= 20 {
                dark += i32::from((26..=105).contains(&lo));
                light += i32::from(lo >= 215);
            }
        }
    }
    dark >= 18 || light >= 18
}

/// 挑战清单左右卡位右下角灰锁图标（C# `WeeklyBrain.DetectChallengeLock`）。
#[must_use]
pub fn weekly_challenge_locks(frame: &Frame) -> [bool; 2] {
    let mut out = [false; 2];
    for (slot, right) in CHALLENGE_SLOT_RIGHTS.iter().enumerate() {
        out[slot] = to_reference(
            count_gray(frame, right - 0.055, right - 0.005, 0.760, 0.850),
            frame.w,
            frame.h,
        ) >= 25;
    }
    out
}

/// 挑战清单左右卡位右上角绿勾（C# `WeeklyBrain.DetectChallengeCheck`）。
#[must_use]
pub fn weekly_challenge_checks(frame: &Frame) -> [bool; 2] {
    let mut out = [false; 2];
    for (slot, right) in CHALLENGE_SLOT_RIGHTS.iter().enumerate() {
        out[slot] = to_reference(
            count_green(frame, right - 0.080, right - 0.005, 0.160, 0.280),
            frame.w,
            frame.h,
        ) >= 40;
    }
    out
}

/// 周活动介绍页「进入 / 详情」按钮聚焦（C# `WeeklyBrain.DetectFocusedIntroButton`）。
#[must_use]
pub fn detect_weekly_intro_focus(frame: &Frame, words: &[Word]) -> WeeklyIntroFocus {
    let find_btn = |kw: &str| -> Option<&Word> {
        words
            .iter()
            .filter(|w| {
                let cx = f64::from(w.x + w.w / 2.0);
                let cy = f64::from(w.y + w.h / 2.0);
                cy > 0.55 && cx < 0.55 && crate::ocr_norm::normalize_text(&w.text).contains(kw)
            })
            .max_by(|a, b| a.h.total_cmp(&b.h))
    };
    let (Some(enter), Some(detail)) = (find_btn("进入"), find_btn("详情")) else {
        return WeeklyIntroFocus::Unknown;
    };
    let band = |w: &Word| -> i32 {
        let pad_y = f64::from(w.h) * 0.5;
        let x0 = (f64::from(w.x) - 0.05).clamp(0.0, 1.0);
        let x1 = (f64::from(w.x + w.w) + 0.05).clamp(0.0, 1.0);
        let y0 = (f64::from(w.y) - pad_y).clamp(0.0, 1.0);
        let y1 = (f64::from(w.y + w.h) + pad_y).clamp(0.0, 1.0);
        median_luma(frame, x0, x1, y0, y1)
    };
    let l_enter = band(enter);
    let l_detail = band(detail);
    let enter_lit = l_enter >= 120;
    let detail_lit = l_detail >= 120;
    if enter_lit && !detail_lit {
        return WeeklyIntroFocus::Enter;
    }
    if detail_lit && !enter_lit {
        return WeeklyIntroFocus::Detail;
    }
    if (l_enter - l_detail).abs() >= 40 {
        return if l_enter > l_detail {
            WeeklyIntroFocus::Enter
        } else {
            WeeklyIntroFocus::Detail
        };
    }
    WeeklyIntroFocus::Unknown
}

/// 阵容挑战底栏「Y 比赛计划」红色叹号徽章（C# `WeeklyBrain.DetectPlanBadge`）。
#[must_use]
pub fn detect_weekly_plan_badge(frame: &Frame, words: &[Word]) -> bool {
    let has_plan_btn = words.iter().any(|w| {
        w.y + w.h / 2.0 > 0.85 && crate::ocr_norm::normalize_text(&w.text).contains("比赛计划")
    });
    if !has_plan_btn {
        return false;
    }
    to_reference(count_red(frame, 0.700, 0.800, 0.865, 0.965), frame.w, frame.h) >= 60
}

/// 比赛计划编辑页左列侧边栏聚焦项（C# `WeeklyBrain.DetectFocusedSidebarItem`）。
#[must_use]
pub fn detect_weekly_sidebar_focus(frame: &Frame, words: &[Word]) -> Option<u8> {
    const ITEMS: [&str; 4] = ["球队", "替补球员", "后备球员", "自动配置球员"];
    let mut best: Option<u8> = None;
    let mut best_luma = 0i32;
    let mut second_luma = 0i32;
    for (idx, item) in ITEMS.iter().enumerate() {
        let Some(word) = words
            .iter()
            .filter(|w| {
                w.x + w.w / 2.0 < 0.30
                    && crate::ocr_norm::normalize_text(&w.text).contains(item)
            })
            .max_by(|a, b| a.h.total_cmp(&b.h))
        else {
            continue;
        };
        let pad_y = (f64::from(word.h) * 0.6).max(0.010);
        let cy = f64::from(word.y + word.h / 2.0);
        let x0 = (f64::from(word.x) - 0.015).clamp(0.0, 1.0);
        let x1 = (f64::from(word.x + word.w) + 0.015).clamp(0.0, 1.0);
        let y0 = (cy - pad_y).clamp(0.0, 1.0);
        let y1 = (cy + pad_y).clamp(0.0, 1.0);
        let luma = median_luma(frame, x0, x1, y0, y1);
        if luma > best_luma {
            second_luma = best_luma;
            best_luma = luma;
            best = Some(idx as u8);
        } else if luma > second_luma {
            second_luma = luma;
        }
    }
    if best_luma < 120 || best_luma - second_luma < 40 {
        return None;
    }
    best
}

fn weekly_difficulty_header(words: &[Word], label: &str) -> bool {
    words.iter().any(|w| {
        w.y + w.h / 2.0 < 0.18
            && crate::ocr_norm::normalize_text(&w.text).contains(label)
    })
}

fn weekly_difficulty_grid(v: &BgraView<'_>) -> bool {
    // Classify by long, horizontally uniform bands with gaps between rows.
    // A large white confirmation panel cannot satisfy the single-row shape.
    let mut runs: Vec<(u8, i32)> = Vec::with_capacity(14);
    for k in 18..89 {
        let y = k as f64 / 100.0;
        let classify = |x: f64| {
            let (b, g, r) = v.px((v.w as f64 * x) as usize, (v.h as f64 * y) as usize);
            let lo = b.min(g).min(r);
            let diff = b.max(g).max(r) - lo;
            if lo >= 210 && diff <= 22 { 1 }
            else if (29..=105).contains(&lo) && diff <= 20 { 2 }
            else { 0 }
        };
        let mut colors = [0; 3];
        for x in [0.26, 0.30, 0.35, 0.39, 0.43] {
            colors[classify(x) as usize] += 1;
        }
        let tone = if colors[1] >= 4 { 1 } else if colors[2] >= 4 { 2 } else { 0 };
        match runs.last_mut() {
            Some((last, len)) if *last == tone => *len += 1,
            _ => runs.push((tone, 1)),
        }
    }
    runs.iter().filter(|&&(t, len)| t == 1 && (7..=13).contains(&len)).count() == 1
        && !runs.iter().any(|&(t, len)| t == 1 && len > 13)
        && runs.iter().filter(|&&(t, len)| t == 2 && (6..=13).contains(&len)).count() >= 2
}

pub(crate) fn recompute_weekly_difficulty_focus(frame: &Frame, words: &[Word]) -> Option<u8> {
    detect_weekly_difficulty_focus(&BgraView::from_frame(frame)?, words)
}

/// C# WeeklyBrain.DetectFocusedDifficulty：左列难度词附近的行带中，
/// 白底高亮的平均亮度 > 200 样本最多，标定下限为 400 个 2px 步进样本。
fn detect_weekly_difficulty_focus(v: &BgraView<'_>, words: &[Word]) -> Option<u8> {
    // 整页的分类一定需要页首标题；其他场景即使出现难度词，也不扫像素。
    if !weekly_difficulty_header(words, "选择赛事等级")
        && !(weekly_difficulty_header(words, "赛事等级") && weekly_difficulty_grid(v))
    {
        return None;
    }
    let mut rows = [None; crate::match_brain::DIFFICULTIES.len()];
    for word in words.iter().filter(|w| w.x + w.w / 2.0 < 0.25) {
        let text = crate::ocr_norm::normalize_text(&word.text);
        for (idx, difficulty) in crate::match_brain::DIFFICULTIES.iter().enumerate() {
            if rows[idx].is_none() && text.contains(difficulty) {
                rows[idx] = Some(word);
            }
        }
    }
    let mut best = None;
    let mut best_bright = 399;
    for (idx, word) in rows.into_iter().enumerate().filter_map(|(idx, w)| w.map(|w| (idx, w))) {
        let y = f64::from(word.y + word.h / 2.0);
        let (xa, xb, ya, yb) = v.rect(
            f64::from(word.x) - 0.28,
            f64::from(word.x + word.w) + 0.06,
            y - 0.035,
            y + 0.035,
        );
        let mut bright = 0;
        for y in (ya..yb).step_by(2) {
            for x in (xa..xb).step_by(2) {
                let (b, g, r) = v.px(x, y);
                if (u16::from(b) + u16::from(g) + u16::from(r)) / 3 > 200 {
                    bright += 1;
                }
            }
        }
        if bright > best_bright {
            best_bright = bright;
            best = Some(idx as u8);
        }
    }
    best
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeagueDifficultyFocus {
    Row(u8),
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeagueDifficultyProbe {
    pub rows: u8,
    pub checked: Option<u8>,
    pub focus: Option<LeagueDifficultyFocus>,
}

impl LeagueDifficultyProbe {
    pub fn shows_row(self, row: u8) -> bool {
        row < 7 && self.rows & (1 << row) != 0
    }
}

fn is_difficulty_blue((b, g, r): (u8, u8, u8)) -> bool {
    b > 125 && b.saturating_sub(r) > 43 && g.saturating_sub(r) > 12 && b > g
}

/// The centered list uses a two-edge blue outline on the focused row, a small
/// blue check left of the selected label, and a blue fill on a focused footer
/// button. A bare OCR label, a checkbox, or a single blue streak is not focus.
pub(crate) fn recompute_league_difficulty(frame: &Frame, words: &[Word]) -> LeagueDifficultyProbe {
    BgraView::from_frame(frame)
        .map(|view| detect_league_difficulty(&view, words))
        .unwrap_or_default()
}

fn detect_league_difficulty(v: &BgraView<'_>, words: &[Word]) -> LeagueDifficultyProbe {
    let text = |w: &Word| crate::ocr_norm::normalize_text(&w.text);
    let Some(_title) = words.iter().find(|w| {
        (0.25..0.52).contains(&(w.x + w.w / 2.0))
            && (0.06..0.25).contains(&(w.y + w.h / 2.0))
            && text(w).contains("选择赛事等级")
    }) else {
        return LeagueDifficultyProbe::default();
    };
    let mut result = LeagueDifficultyProbe::default();
    let mut focus = Vec::with_capacity(2);
    let mut checked = Vec::with_capacity(2);
    // Normalize each candidate once, then validate rank order independently of OCR order.
    let mut labels = [None; crate::match_brain::DIFFICULTIES.len()];
    for w in words {
        if !(0.245..0.37).contains(&(w.x + w.w / 2.0))
            || !(0.29..0.81).contains(&(w.y + w.h / 2.0))
        {
            continue;
        }
        let t = text(w);
        let rank = match t.as_str() {
            "普通" => Some(2),
            "顶级球员" => Some(4),
            "超级巨星" => Some(5),
            _ => crate::match_brain::DIFFICULTIES.iter().position(|&name| name == t),
        };
        if let Some(idx) = rank {
            if labels[idx].replace(w).is_some() {
                return LeagueDifficultyProbe::default();
            }
        }
    }
    let mut last_y = 0.0f32;
    for (idx, label) in labels.into_iter().enumerate() {
        let Some(w) = label else { continue };
        if w.y + w.h / 2.0 <= last_y + 0.025 {
            return LeagueDifficultyProbe::default();
        }
        last_y = w.y + w.h / 2.0;
        let y = f64::from(last_y);
        let x = f64::from(w.x);
        result.rows |= 1 << idx;

        let (xa, xb, ya, yb) = v.rect(x - 0.034, x - 0.005, y - 0.014, y + 0.014);
        let mut blue = 0;
        let mut samples = 0;
        for yy in (ya..yb).step_by(2) {
            for xx in (xa..xb).step_by(2) {
                blue += usize::from(is_difficulty_blue(v.px(xx, yy)));
                samples += 1;
            }
        }
        if blue >= 8 && blue * 100 >= samples * 7 {
            checked.push(idx as u8);
        }

        let (xa, xb, ya, yb) = v.rect(0.40, 0.64, y - 0.033, y + 0.033);
        let mut first = None;
        for yy in ya..yb {
            let count = (xa..xb).step_by(3).filter(|&xx| is_difficulty_blue(v.px(xx, yy))).count();
            if count < 8 || count * 10 < ((xb - xa).div_ceil(3)) * 7 { continue; }
            let first = *first.get_or_insert(yy);
            if (yy - first) as f64 >= 0.037 * v.h as f64 {
                focus.push(LeagueDifficultyFocus::Row(idx as u8));
                break;
            }
        }
    }
    if result.rows.count_ones() < 2 {
        return LeagueDifficultyProbe::default();
    }
    if let [only] = checked.as_slice() {
        result.checked = Some(*only);
    }
    for (label, lo, hi, kind) in [
        ("取消", 0.26, 0.43, LeagueDifficultyFocus::Cancel),
        ("确认", 0.57, 0.74, LeagueDifficultyFocus::Confirm),
    ] {
        let mut candidates = words.iter().filter(|w| {
            (lo..hi).contains(&(w.x + w.w / 2.0))
                && (0.86..0.99).contains(&(w.y + w.h / 2.0))
                && text(w) == label
        });
        let Some(w) = candidates.next() else { continue };
        if candidates.next().is_some() { continue; }
        let y = f64::from(w.y + w.h / 2.0);
        let x = f64::from(w.x + w.w / 2.0);
        let (xa, xb, ya, yb) = v.rect(x - 0.074, x + 0.074, y - 0.016, y + 0.016);
        let mut blue = 0;
        let mut samples = 0;
        for yy in (ya..yb).step_by(2) {
            for xx in (xa..xb).step_by(3) {
                blue += usize::from(is_difficulty_blue(v.px(xx, yy)));
                samples += 1;
            }
        }
        if blue >= 20 && blue * 100 >= samples * 48 { focus.push(kind); }
    }
    if let [only] = focus.as_slice() {
        result.focus = Some(*only);
    }
    result
}

/// The training filter has one wide white row or one shorter white Done button.
fn stud_filter_focus_y(v: &BgraView<'_>, words: &[Word]) -> Option<f32> {
    if v.w < 320 || v.h < 180 || !words.iter().any(|w| {
        (0.16..0.39).contains(&w.x) && w.y < 0.18
            && crate::ocr_norm::normalize_text(&w.text) == "筛选"
    }) { return None; }
    let white = |y| [0.38, 0.42, 0.58, 0.62].into_iter().all(|x| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, y);
        b.min(g).min(r) >= 225
    });
    let mut focus = None;
    let mut start = None;
    let lo = (v.h as f64 * 0.14) as usize;
    let hi = (v.h as f64 * 0.98) as usize;
    for y in lo..=hi {
        if y < hi && white(y) {
            start.get_or_insert(y);
        } else if let Some(first) = start.take() {
            let extent = (y - first) as f64 / v.h as f64;
            if (0.026..=0.106).contains(&extent) {
                if focus.is_some() { return None; }
                focus = Some((first + y) as f32 / (2.0 * v.h as f32));
            }
        }
    }
    focus
}

/// Stable sidebar layout: two OCR anchors plus nine neutral buttons.
fn stud_player_actions_probes(frame: &Frame, words: &[Word]) -> (bool, bool) {
    let (top, height) = client_vertical_bounds(frame);
    let relative_y = |word: &Word| ((f64::from(word.y + word.h * 0.5) * frame.h as f64) - top) / height;
    let has = |text: &str, lo, hi| words.iter().any(|w| {
        (0.53..0.73).contains(&w.x)
            && (lo..hi).contains(&relative_y(w))
            && crate::ocr_norm::normalize_text(&w.text) == text
    });
    if !has("球员动作", 0.05, 0.17)
        || !(has("等级训练", 0.17, 0.27) || has("能力点分配", 0.23, 0.33)
            || has("技巧训练", 0.30, 0.41))
    {
        return (false, false);
    }
    let Some(v) = BgraView::from_frame(frame) else { return (false, false); };
    if v.w < 320 || v.h < 180 { return (false, false); }
    let fill = |x: f64, y: f64| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, (top + y * height) as usize);
        (r.abs_diff(g) <= 9 && g.abs_diff(b) <= 12).then_some(r)
    };
    let panel = (35..=50).contains(&fill(0.985, 0.42).unwrap_or(0));
    let mut bright = None;
    let mut highlights = 0;
    for (row, y) in [0.217, 0.283, 0.351, 0.418, 0.484, 0.551, 0.619, 0.685, 0.750].into_iter().enumerate() {
        let samples = [0.70, 0.78, 0.89].map(|x| fill(x, y).unwrap_or(0));
        if samples.iter().all(|v| *v >= 220) {
            highlights += 1;
            bright = Some(row);
        } else if !samples.iter().all(|v| (60..=90).contains(v)) {
            return (false, false);
        }
    }
    (panel, panel && highlights == 1 && bright == Some(0))
}

/// 种马技巧训练页 5 个附加技巧槽是否有空槽（蓝色 `+` 像素兜底，C# `StudTrainingBrain.SkillSlotBlueCounts`）。
#[must_use]
pub fn stud_has_empty_skill_slot_pixels(frame: &Frame) -> bool {
    const CENTERS: [(f64, f64); 5] = [
        (0.574, 0.300),
        (0.790, 0.300),
        (0.574, 0.535),
        (0.790, 0.535),
        (0.574, 0.765),
    ];
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    if v.w < 200 || v.h < 120 {
        return false;
    }
    for (cx, cy) in CENTERS {
        let (xa, xb, ya, yb) = v.rect(cx - 0.056, cx + 0.056, cy - 0.065, cy + 0.065);
        let mut blue = 0usize;
        for y in ya..yb {
            for x in xa..xb {
                let (b, g, r) = v.px(x, y);
                if b > 170 && g > 110 && r < 125 && i32::from(b) - i32::from(r) > 80 {
                    blue += 1;
                }
            }
        }
        if blue >= 25 {
            return true;
        }
    }
    false
}

/// 种马培育筛选页是否高亮选中「未完成培育」行（C# `StudTrainingBrain.SelectedRightRowText`）。
#[must_use]
pub fn stud_is_uncompleted_training_selected(frame: &Frame, words: &[Word]) -> bool {
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    if v.w < 200 || v.h < 120 {
        return false;
    }
    for w in words {
        let cx = f64::from(w.x + w.w / 2.0);
        let cy = f64::from(w.y + w.h / 2.0);
        if cx <= 0.30 || cy <= 0.12 || cy >= 0.90 {
            continue;
        }
        if !crate::ocr_norm::normalize_text(&w.text).contains("未完成培育") {
            continue;
        }
        let y0 = (cy - f64::from(w.h).max(0.02) * 0.4).clamp(0.0, 1.0);
        let y1 = (cy + f64::from(w.h).max(0.02) * 0.4).clamp(0.0, 1.0);
        if median_luma(frame, 0.32, 0.90, y0, y1) > 170 {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 满级换人巡逻探针（G15②，C# `MaxLevelSwapBrain` 像素部分）
// ---------------------------------------------------------------------------

/// 能力点橙圈徽标阈值（C# `HasAbilityPointBadge`：橙圈 1103 像素、0 点
/// 0 像素，阈值 150；**未在真机帧上标定**）。
pub const ABILITY_BADGE_MIN_PIXELS: i32 = 150;
/// 亮卡高亮占比阈值（C# `FirstBrightCardIndex`：暗卡实测 1.5%、亮卡
/// 最低 2.7%，阈值 0.021；**未在真机帧上标定**）。
pub const BRIGHT_CARD_MIN_SHARE: f32 = 0.021;
/// 排序蓝勾阈值（C# `IsOverallRatingChecked`：亮蓝 ≥15 像素；
/// **未在真机帧上标定**）。
pub const OVERALL_RATING_MIN_PIXELS: i32 = 15;
/// 排序箭头最少亮像素（C# `IsSortArrowUp`：总亮像素 <40 读不出；
/// **未在真机帧上标定**）。
pub const SORT_ARROW_MIN_TOTAL: u32 = 40;
/// 后备卡列心（兜底，C# `BenchColumnsFixed`：实机 2026-10-25 截图
/// 1280×720 归一化）。
pub const BENCH_COLUMNS_FIXED: [f64; 5] = [0.174, 0.290, 0.405, 0.520, 0.635];
/// 后备卡行顶（C# `BenchRowTops`：名字行中心上移 0.085，两帧实测一致）。
pub const BENCH_ROW_TOPS: [f64; 4] = [0.228, 0.389, 0.550, 0.710];

/// BT.601 亮度（C# `CardHighlightPixels` / `Binarize` 同款权重）。
#[inline]
fn luma601(b: u8, g: u8, r: u8) -> i32 {
    (i32::from(b) * 114 + i32::from(g) * 587 + i32::from(r) * 299) / 1000
}

/// 能力点橙像素数（详情页数据栏能力点值区，x 0.55–0.66、y 0.395–0.475；
/// 橙色 r>180 / g 90~200 / b<100 / r−b>120；全扫，换算到基准分辨率）。
fn ability_badge_pixels(v: &BgraView) -> i32 {
    let (xa, xb, ya, yb) = v.rect(0.55, 0.66, 0.395, 0.475);
    let mut n = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if r > 180 && (90..200).contains(&g) && b < 100 && i32::from(r) - i32::from(b) > 120 {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    to_reference(n, v.w as u32, v.h as u32)
}

/// 卡格列心：第一行球员名字 OCR 词按 x 间隙聚类推导（C#
/// `BenchColumnCenters`：名字行 y 0.28–0.345、x 0.08–0.68，单字符
/// 碎片不算，同名多词间隙 <0.030 归一组；不足 3 组返回空，由调用方
/// 退回固定列）。
#[must_use]
pub fn bench_column_centers(words: &[Word]) -> Vec<f64> {
    let mut xs: Vec<f64> = words
        .iter()
        .filter(|w| {
            let cx = f64::from(w.x + w.w / 2.0);
            let cy = f64::from(w.y + w.h / 2.0);
            cy > 0.28
                && cy < 0.345
                && cx > 0.08
                && cx < 0.68
                && w.text.chars().filter(|c| !c.is_whitespace()).count() >= 2
        })
        .map(|w| f64::from(w.x + w.w / 2.0))
        .collect();
    xs.sort_by(f64::total_cmp);
    let mut groups: Vec<(f64, f64)> = Vec::new();
    for x in xs {
        if let Some(last) = groups.last_mut() {
            if x - last.1 < 0.030 {
                last.1 = x;
                continue;
            }
        }
        groups.push((x, x));
    }
    if groups.len() < 3 {
        return Vec::new();
    }
    groups.iter().map(|g| (g.0 + g.1) / 2.0).collect()
}

/// 一格卡的高亮像素占比（C# `CardHighlightPixels`：采样窗 x=cx±half、
/// y=卡顶+0.012 起 0.115 高，亮度 lum≥180；2px 步进、按占比判）。
fn card_highlight_share(v: &BgraView, row: usize, col: usize, columns: &[f64]) -> f32 {
    if row >= BENCH_ROW_TOPS.len() || col >= columns.len() {
        return 0.0;
    }
    let mut half = 0.045;
    if columns.len() >= 2 {
        let spacing = columns[1] - columns[0];
        if spacing > 0.0 {
            half = 0.045f64.min(spacing * 0.42);
        }
    }
    let (xa, xb, ya, yb) = v.rect(
        columns[col] - half,
        columns[col] + half,
        BENCH_ROW_TOPS[row] + 0.012,
        BENCH_ROW_TOPS[row] + 0.012 + 0.115,
    );
    let mut hi = 0u32;
    let mut samples = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if luma601(b, g, r) >= 180 {
                hi += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        hi as f32 / samples as f32
    }
}

/// 整帧平均亮度（C# `FrameMeanLuma`：每 4 像素采样；此处 8px 步进粗采样，
/// 均值稳定，<8 黑帧线判断不变）。
fn frame_mean_luma(v: &BgraView) -> f64 {
    let mut sum: i64 = 0;
    let mut n: i64 = 0;
    let mut y = 0;
    while y < v.h {
        let mut x = 0;
        while x < v.w {
            let (b, g, r) = v.px(x, y);
            sum += i64::from(luma601(b, g, r));
            n += 1;
            x += 8;
        }
        y += 8;
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / n as f64
    }
}

/// 第一张未压暗卡下标（C# `FirstBrightCardIndex`：行优先；-1 = 网格有效
/// 但全暗，等一帧重探；0 = 帧整体太黑）。
#[must_use]
pub fn first_bright_card(frame: &Frame, words: &[Word]) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let cols = bench_column_centers(words);
    let cols: &[f64] = if cols.len() == 5 {
        &cols
    } else {
        &BENCH_COLUMNS_FIXED
    };
    for row in 0..BENCH_ROW_TOPS.len() {
        for col in 0..cols.len() {
            if card_highlight_share(&v, row, col, cols) >= BRIGHT_CARD_MIN_SHARE {
                return (row * cols.len() + col) as i32;
            }
        }
    }
    if frame_mean_luma(&v) < 8.0 {
        0
    } else {
        -1
    }
}

/// 排序弹窗「整体评价」行是否已有蓝勾（C# `IsOverallRatingChecked`：
/// 行右端 x 0.93–0.985、行中心 ±0.028H，亮蓝 RGB(33,155,243)
/// b>170 / r<120 / g 90–215，≥15 像素；标签词拆读时退回含「整体」的词，
/// 限弹窗列 x<0.8）。
#[must_use]
pub fn overall_rating_checked(frame: &Frame, words: &[Word]) -> bool {
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    let head = words
        .iter()
        .find(|w| crate::ocr_norm::normalize_text(&w.text).contains("整体评价"))
        .or_else(|| {
            words.iter().find(|w| {
                crate::ocr_norm::normalize_text(&w.text).contains("整体")
                    && f64::from(w.x + w.w / 2.0) < 0.8
            })
        });
    let Some(head) = head else {
        return false;
    };
    let yc = f64::from(head.y + head.h / 2.0);
    let (xa, xb, ya, yb) = v.rect(0.93, 0.985, (yc - 0.028).max(0.0), (yc + 0.028).min(1.0));
    let mut blue = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b > 170 && r < 120 && g > 90 && g < 215 {
                blue += 1;
            }
            x += 1;
        }
        y += 1;
    }
    to_reference(blue, v.w as u32, v.h as u32) >= OVERALL_RATING_MIN_PIXELS
}

/// 排序箭头探针明细（C# `DiagSortArrow`：箭头区 x 0.92–0.98、y 0.04–0.20；
/// 亮像素 = 任一通道 ≥120；按行统计，行亮像素 ≥2 才计入包围盒；包围盒
/// 高 <12 行不算方向；返回包围盒上半/下半/总亮像素数）。
#[must_use]
pub fn diag_sort_arrow(frame: &Frame) -> (u32, u32, u32) {
    let Some(v) = BgraView::from_frame(frame) else {
        return (0, 0, 0);
    };
    let (xa, xb, ya, yb) = v.rect(0.92, 0.98, 0.04, 0.20);
    let rows = yb.saturating_sub(ya);
    let mut row_lit = vec![0u32; rows];
    let mut first_row: Option<usize> = None;
    let mut last_row: Option<usize> = None;
    for y in ya..yb {
        let mut lit = 0u32;
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b >= 120 || g >= 120 || r >= 120 {
                lit += 1;
            }
            x += 1;
        }
        row_lit[y - ya] = lit;
        if lit >= 2 {
            if first_row.is_none() {
                first_row = Some(y);
            }
            last_row = Some(y);
        }
    }
    let total: u32 = row_lit.iter().sum();
    let (Some(first), Some(last)) = (first_row, last_row) else {
        return (0, 0, total);
    };
    if last - first < 12 {
        return (0, 0, total);
    }
    let mid = (first + last) / 2;
    let mut top = 0u32;
    let mut bottom = 0u32;
    for y in first..=last {
        if y <= mid {
            top += row_lit[y - ya];
        } else {
            bottom += row_lit[y - ya];
        }
    }
    (top, bottom, top + bottom)
}

/// 排序箭头方向（C# `IsSortArrowUp`：总亮像素 <40 读不出；上半 ≥ 下半×1.5+3
/// 为 ↑，下半 ≥ 上半×1.5+3 为 ↓，其余读不出）。总亮像素按基准分辨率
/// 换算后再比阈值（C# 阈值在 1280×720 下标定）。
#[must_use]
pub fn sort_arrow_up(frame: &Frame) -> Option<bool> {
    let (top, bottom, total) = diag_sort_arrow(frame);
    arrow_up_from_diag(top, bottom, total, frame.w, frame.h)
}

/// 由箭头探针明细判方向（`sort_arrow_up` 与 `compute_swap_probes` 共用，
/// 避免同一帧算两次包围盒）。
fn arrow_up_from_diag(top: u32, bottom: u32, total: u32, w: u32, h: u32) -> Option<bool> {
    if to_reference(total as usize, w, h) < SORT_ARROW_MIN_TOTAL as i32 {
        return None;
    }
    if top >= bottom * 3 / 2 + 3 {
        Some(true)
    } else if bottom >= top * 3 / 2 + 3 {
        Some(false)
    } else {
        None
    }
}

/// 满级换人巡逻探针整组（每帧由 `compute_screen_probes` 算出；无像素
/// 输入时返回 `SwapProbes::empty()`）。
#[must_use]
pub fn compute_swap_probes(frame: &Frame, words: &[Word]) -> SwapProbes {
    let Some(v) = BgraView::from_frame(frame) else {
        return SwapProbes::empty();
    };
    let badge = ability_badge_pixels(&v);
    let (top, bottom, total) = diag_sort_arrow(frame);
    let arrow_up = arrow_up_from_diag(top, bottom, total, frame.w, frame.h);
    SwapProbes {
        has_ability_point_badge: badge >= ABILITY_BADGE_MIN_PIXELS,
        ability_badge_pixels: badge,
        first_bright_card: first_bright_card(frame, words),
        overall_rating_checked: overall_rating_checked(frame, words),
        sort_arrow_up: arrow_up,
        sort_arrow_diag: (top, bottom, total),
    }
}

// ---------------------------------------------------------------------------
// 弹窗按钮像素（`PopupBrain.BandLuma` / `AccentShare`）
// ---------------------------------------------------------------------------

/// 按钮底色中位亮度：文字左右各 5% 宽、上下各半个字高的亮带取中位数。
#[must_use]
pub fn band_luma(frame: &Frame, word: &Word) -> i32 {
    let pad_x = 0.05f64;
    let pad_y = f64::from(word.h) * 0.5;
    let x0 = f64::from(word.x) - pad_x;
    let x1 = f64::from(word.x) + f64::from(word.w) + pad_x;
    let y0 = f64::from(word.y) - pad_y;
    let y1 = f64::from(word.y) + f64::from(word.h) + pad_y;
    median_luma(
        frame,
        x0.clamp(0.0, 1.0),
        x1.clamp(0.0, 1.0),
        y0.clamp(0.0, 1.0),
        y1.clamp(0.0, 1.0),
    )
}

/// 按钮周围的青蓝填充占比：B≥150 且 B-R≥70、B-G≥40 的像素占比。
/// 焦点键青蓝填充（RGB 33,150,243），未聚焦纯白（255）。
#[must_use]
pub fn accent_share(frame: &Frame, word: &Word) -> f32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0.0;
    };
    let pad_x = 0.06f64;
    let pad_y = f64::from(word.h) * 0.6;
    let (xa, xb, ya, yb) = v.rect(
        (f64::from(word.x) - pad_x).clamp(0.0, 1.0),
        (f64::from(word.x) + f64::from(word.w) + pad_x).clamp(0.0, 1.0),
        (f64::from(word.y) - pad_y).clamp(0.0, 1.0),
        (f64::from(word.y) + f64::from(word.h) + pad_y).clamp(0.0, 1.0),
    );
    let mut hit = 0u32;
    let mut total = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            total += 1;
            if b >= 150 && i32::from(b) - i32::from(r) >= 70 && i32::from(b) - i32::from(g) >= 40 {
                hit += 1;
            }
            x += 1;
        }
        y += 1;
    }
    if total == 0 {
        0.0
    } else {
        hit as f32 / total as f32
    }
}

// ---------------------------------------------------------------------------
// 黑底居中面板（`PopupBrain.IsDialogPanelOnBlack`，掉线重连版式兜底）
// ---------------------------------------------------------------------------

/// 面板亮度阈值（实机弹窗面板 200~232 浅灰，聚焦键青蓝亮度 131；
/// C# 值，**未在真机帧上标定**）。
const PANEL_LUMA: i32 = 110;
/// 面板外「暗像素」的亮度上限（C# 值，**未在真机帧上标定**）。
const OUTSIDE_DARK_PIXEL: i32 = 12;
/// 面板外整屏暗像素最低占比（重连帧 0.999，活动页浮面板 0.614；
/// C# 值，**未在真机帧上标定**）。
const OUTSIDE_DARK_SHARE: f64 = 0.90;

/// 黑底 + 居中浅色面板：四边近黑 + 9×9 线收敛同一矩形 + 环外仍黑 +
/// 面板外整屏几乎全黑 + 面板内浅灰低饱和。五道闸缺一不可。
#[must_use]
pub fn is_dialog_panel_on_black(frame: &Frame) -> bool {
    if frame.w < 320 || frame.h < 240 {
        return false;
    }
    // 顶带从 0.055 起（避开 Windows 标题栏）；其余三边同 C#。
    if median_luma(frame, 0.05, 0.95, 0.055, 0.13) > 30 {
        return false;
    }
    if median_luma(frame, 0.05, 0.95, 0.90, 0.98) > 30 {
        return false;
    }
    if median_luma(frame, 0.02, 0.10, 0.30, 0.70) > 30 {
        return false;
    }
    if median_luma(frame, 0.90, 0.98, 0.30, 0.70) > 30 {
        return false;
    }
    let Some((px0, px1, py0, py1)) = panel_rect(frame) else {
        return false;
    };
    let pw = px1 - px0;
    let ph = py1 - py0;
    if pw < 0.25 || pw > 0.92 || ph < 0.15 || ph > 0.88 {
        return false;
    }
    if ((px0 + px1) / 2.0 - 0.5).abs() > 0.12 {
        return false;
    }
    let cy = (py0 + py1) / 2.0;
    if cy < 0.28 || cy > 0.72 {
        return false;
    }
    if ring_luma(frame, px0, px1, py0, py1) > 45 {
        return false;
    }
    if outside_dark_share(frame, px0, px1, py0, py1) < OUTSIDE_DARK_SHARE {
        return false;
    }
    let ix0 = px0 + 0.06;
    let ix1 = px1 - 0.06;
    let iy0 = py0 + 0.06;
    let iy1 = py1 - 0.06;
    if ix1 - ix0 < 0.05 || iy1 - iy0 < 0.03 {
        return false;
    }
    if median_luma(frame, ix0, ix1, iy0, iy1) < 150 {
        return false;
    }
    median_chroma(frame, ix0, ix1, iy0, iy1) <= 32
}

/// 某一扫描线上的亮段范围（亮度 ≥110 的最早/最末采样点，且该线 ≥35% 是亮的）。
fn bright_extent(frame: &Frame, horizontal: bool, at: f64) -> Option<(f64, f64)> {
    let v = BgraView::from_frame(frame)?;
    let n = if horizontal { v.w } else { v.h };
    let fixed_max = if horizontal { v.h } else { v.w };
    if fixed_max == 0 {
        return None;
    }
    let fixed_idx = ((if horizontal { v.h } else { v.w } as f64 * at) as usize).min(fixed_max - 1);
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    let mut hits = 0usize;
    let mut samples = 0usize;
    let mut i = 0usize;
    while i < n {
        samples += 1;
        let (b, g, r) = if horizontal {
            v.px(i, fixed_idx)
        } else {
            v.px(fixed_idx, i)
        };
        let luma = (i32::from(b) + i32::from(g) + i32::from(r)) / 3;
        if luma >= PANEL_LUMA {
            hits += 1;
            if first.is_none() {
                first = Some(i);
            }
            last = i;
        }
        i += 2;
    }
    let first = first?;
    if hits * 100 < samples * 35 {
        return None;
    }
    Some((first as f64 / n as f64, (last + 1) as f64 / n as f64))
}

fn median_f64(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// 面板矩形（归一化）：9 横线 + 9 竖线的亮段中位数收敛，≥60% 的线对得上。
fn panel_rect(frame: &Frame) -> Option<(f64, f64, f64, f64)> {
    let mut h_starts = Vec::new();
    let mut h_ends = Vec::new();
    let mut y = 0.30f64;
    while y <= 0.7001 {
        if let Some((a, b)) = bright_extent(frame, true, y) {
            h_starts.push(a);
            h_ends.push(b);
        }
        y += 0.05;
    }
    let mut v_starts = Vec::new();
    let mut v_ends = Vec::new();
    let mut x = 0.30f64;
    while x <= 0.7001 {
        if let Some((a, b)) = bright_extent(frame, false, x) {
            v_starts.push(a);
            v_ends.push(b);
        }
        x += 0.05;
    }
    if h_starts.len() < 5 || v_starts.len() < 5 {
        return None;
    }
    let hx0 = median_f64(h_starts.clone());
    let hx1 = median_f64(h_ends.clone());
    let vy0 = median_f64(v_starts.clone());
    let vy1 = median_f64(v_ends.clone());
    if hx1 - hx0 < 0.20 || vy1 - vy0 < 0.12 {
        return None;
    }
    let h_agree = h_starts
        .iter()
        .zip(h_ends.iter())
        .filter(|(s, e)| (*s - hx0).abs() <= 0.06 && (*e - hx1).abs() <= 0.06)
        .count();
    let v_agree = v_starts
        .iter()
        .zip(v_ends.iter())
        .filter(|(s, e)| (*s - vy0).abs() <= 0.06 && (*e - vy1).abs() <= 0.06)
        .count();
    if h_agree * 10 < h_starts.len() * 6 || v_agree * 10 < v_starts.len() * 6 {
        return None;
    }
    Some((hx0, hx1, vy0, vy1))
}

/// 面板外面那圈（左右上各 0.012~0.05 宽）中位亮度的最大值。
fn ring_luma(frame: &Frame, px0: f64, px1: f64, py0: f64, py1: f64) -> i32 {
    let mut worst = -1i32;
    let mut bands = 0u32;
    let band = |x0: f64, x1: f64, y0: f64, y1: f64, worst: &mut i32, bands: &mut u32| {
        if x1 - x0 < 0.008 || y1 - y0 < 0.008 {
            return;
        }
        if x0 < 0.0 || y0 < 0.0 || x1 > 1.0 || y1 > 1.0 {
            return;
        }
        *bands += 1;
        *worst = (*worst).max(median_luma(frame, x0, x1, y0, y1));
    };
    band(
        px0 - 0.05,
        px0 - 0.012,
        py0 + 0.04,
        py1 - 0.04,
        &mut worst,
        &mut bands,
    );
    band(
        px1 + 0.012,
        px1 + 0.05,
        py0 + 0.04,
        py1 - 0.04,
        &mut worst,
        &mut bands,
    );
    band(
        px0 + 0.04,
        px1 - 0.04,
        py0 - 0.05,
        py0 - 0.012,
        &mut worst,
        &mut bands,
    );
    band(
        px0 + 0.04,
        px1 - 0.04,
        py1 + 0.012,
        py1 + 0.05,
        &mut worst,
        &mut bands,
    );
    if bands < 2 {
        999
    } else {
        worst
    }
}

/// 面板矩形之外整屏的暗像素占比（4px 网格取样，跳过面板内部）。
fn outside_dark_share(frame: &Frame, px0: f64, px1: f64, py0: f64, py1: f64) -> f64 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0.0;
    };
    let ix0 = (px0 * v.w as f64) as usize;
    let ix1 = (px1 * v.w as f64) as usize;
    let iy0 = (py0 * v.h as f64) as usize;
    let iy1 = (py1 * v.h as f64) as usize;
    let mut dark = 0u32;
    let mut total = 0u32;
    let mut y = 0usize;
    while y < v.h {
        let mut x = 0usize;
        while x < v.w {
            if !(x >= ix0 && x < ix1 && y >= iy0 && y < iy1) {
                let (b, g, r) = v.px(x, y);
                total += 1;
                if (i32::from(b) + i32::from(g) + i32::from(r)) / 3 <= OUTSIDE_DARK_PIXEL {
                    dark += 1;
                }
            }
            x += 4;
        }
        y += 4;
    }
    if total == 0 {
        0.0
    } else {
        dark as f64 / total as f64
    }
}

/// 区域色度中位数（每像素 max-min 通道差）：浅灰弹窗 ≈0，金色徽章/彩色海报 ≫30。
fn median_chroma(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut vals: Vec<i32> = Vec::new();
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            let (b, g, r) = (i32::from(b), i32::from(g), i32::from(r));
            vals.push(b.max(g).max(r) - b.min(g).min(r));
            x += 3;
        }
        y += 3;
    }
    if vals.is_empty() {
        return 0;
    }
    vals.sort_unstable();
    vals[vals.len() / 2]
}

// ---------------------------------------------------------------------------
// 比赛页磁贴焦点（`HubTileLocator` 像素部分）
// ---------------------------------------------------------------------------

/// 磁贴行三格的横向区间（归一化；C# `HubTileLocator` 值，
/// **未在真机帧上标定**）。
pub const HUB_SLOTS: [(f64, f64); 3] = [(0.050, 0.340), (0.355, 0.645), (0.650, 0.950)];

/// 矩形内“非近黑”像素占比（%）：亮度（29B+150G+77R）>>8 > 60。
/// 2px 步进（C# 逐像素；2px 下阈值同口径，速度约 4 倍）。
#[must_use]
pub fn bright_percent(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    bright_percent_at_step(frame, x0, x1, y0, y1, 2)
}

fn bright_percent_at_step(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64, step: usize) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut n = 0u32;
    let mut total = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            let lum = (i32::from(b) * 29 + i32::from(g) * 150 + i32::from(r) * 77) >> 8;
            total += 1;
            if lum > 60 {
                n += 1;
            }
            x += step;
        }
        y += step;
    }
    if total == 0 {
        0
    } else {
        (100.0 * n as f64 / total as f64) as i32
    }
}

/// 卡片矩形边框环上的近白像素数（r/g/b 都高且彼此接近 = 白色亮边）。
#[must_use]
pub fn count_white_ring(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64, ring: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    if xb <= xa || yb <= ya {
        return 0;
    }
    let rx = ((v.w as f64 * ring) as usize).max(1);
    let ry = ((v.h as f64 * ring) as usize).max(1);
    let count_strip = |xs: usize, xe: usize, ys: usize, ye: usize, v: &BgraView| -> i32 {
        let mut c = 0i32;
        let mut y = ys;
        while y < ye {
            let mut x = xs;
            while x < xe {
                let (b, g, r) = v.px(x, y);
                let (b, g, r) = (i32::from(b), i32::from(g), i32::from(r));
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                if mx >= 215 && mx - mn <= 35 {
                    c += 1;
                }
                x += 1;
            }
            y += 1;
        }
        c
    };
    let top_end = (ya + ry).min(yb);
    let bot_start = (yb.saturating_sub(ry)).max(top_end);
    let mut count = 0i32;
    count += count_strip(xa, xb, ya, top_end, &v);
    count += count_strip(xa, xb, bot_start, yb, &v);
    if bot_start > top_end {
        let left_end = (xa + rx).min(xb);
        let right_start = (xb.saturating_sub(rx)).max(left_end);
        count += count_strip(xa, left_end, top_end, bot_start, &v);
        count += count_strip(right_start, xb, top_end, bot_start, &v);
    }
    count
}

/// 客户端纵向边界估计（WGC 整窗帧含 12~56px 标题栏时补偿）。
fn client_vertical_bounds(frame: &Frame) -> (f64, f64) {
    let expected_h = frame.w as f64 * 9.0 / 16.0;
    let extra = frame.h as f64 - expected_h;
    if extra > 12.0 && extra <= 56.0 {
        (extra, expected_h)
    } else {
        (0.0, frame.h as f64)
    }
}

/// 聚焦卡“更高”判据：磁贴行上方横带（y 0.14~0.19）亮占比。
/// 标定：聚焦格 12%~37%，其余格 0%；最佳 ≥8% 且比次佳高 ≥10pt 才认。
fn hub_protrusion_bands(frame: &Frame, step: usize) -> [i32; 3] {
    let (top_off, client_h) = client_vertical_bounds(frame);
    let y0 = (top_off + 0.14 * client_h) / frame.h as f64;
    let y1 = (top_off + 0.19 * client_h) / frame.h as f64;
    HUB_SLOTS.map(|(x0, x1)| bright_percent_at_step(frame, x0, x1, y0, y1, step))
}

fn hub_protrusion_candidate(bands: [i32; 3]) -> (usize, i32, i32) {
    let mut best = 0;
    for i in 1..bands.len() {
        if bands[i] > bands[best] {
            best = i;
        }
    }
    let second = bands.iter().enumerate()
        .filter_map(|(i, &value)| (i != best).then_some(value))
        .max().unwrap_or(0);
    (best, bands[best], bands[best] - second)
}

const HUB_PROTRUSION_MIN: i32 = 8;
const HUB_PROTRUSION_GAP: i32 = 10;
const HUB_PROTRUSION_RECHECK_MARGIN: i32 = 3;

/// 焦点白框判据：`FocusRingMin=100`，最佳分 ≥ 其余最大分 2 倍才认。
fn focus_slot_by_ring(frame: &Frame) -> (Option<usize>, String) {
    let (top_off, client_h) = client_vertical_bounds(frame);
    let y0 = (top_off + 0.22 * client_h) / frame.h as f64;
    let y1 = (top_off + 0.78 * client_h) / frame.h as f64;
    let mut scores = [0i32; 3];
    for (i, (x0, x1)) in HUB_SLOTS.iter().enumerate() {
        scores[i] = count_white_ring(frame, *x0, *x1, y0, y1, 0.005);
    }
    let mut best = 0usize;
    for i in 1..3 {
        if scores[i] > scores[best] {
            best = i;
        }
    }
    let rest_max = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != best)
        .map(|(_, s)| *s)
        .max()
        .unwrap_or(0);
    let diag = format!("ring[{},{},{}]", scores[0], scores[1], scores[2]);
    if scores[best] >= 100 && scores[best] >= rest_max * 2 {
        (Some(best), diag)
    } else {
        (None, diag)
    }
}

/// 当前焦点在第几格（0 起）；判不出返回 `None`。几何判据优先，白框兜底。
#[must_use]
pub fn find_focused_slot(frame: &Frame) -> Option<usize> {
    find_focused_slot_with_diag(frame).0
}

/// 同上，附诊断串（`protrusion[…]` / `ring[…]`）。
#[must_use]
pub fn find_focused_slot_with_diag(frame: &Frame) -> (Option<usize>, String) {
    let (slot, diag, _) = inspect_hub_focus(frame);
    (slot, diag)
}

fn hub_focus_conflicts(best: usize, peak: i32, gap: i32, ring: Option<usize>) -> bool {
    peak >= HUB_PROTRUSION_MIN && gap >= HUB_PROTRUSION_GAP - HUB_PROTRUSION_RECHECK_MARGIN
        && ring.is_some_and(|slot| slot != best)
}

/// The last flag is true only when a borderline shape was checked at full
/// resolution and the exact geometry and border still could not establish focus.
pub(crate) fn inspect_hub_focus(frame: &Frame) -> (Option<usize>, String, bool) {
    if frame.w < 100 || frame.h < 100 {
        return (None, "invalid".to_string(), false);
    }
    if frame.bgra.len() < frame.w as usize * frame.h as usize * 4 {
        return (None, "short-buf".to_string(), false);
    }
    let coarse = hub_protrusion_bands(frame, 2);
    let (_, peak, gap) = hub_protrusion_candidate(coarse);
    // Is the coarse result within three percentage points of the boundary?
    // This also catches barely rejected candidates, without rereading plain dark bands.
    let rechecked = peak >= HUB_PROTRUSION_MIN - HUB_PROTRUSION_RECHECK_MARGIN
        && (gap - HUB_PROTRUSION_GAP).abs() <= HUB_PROTRUSION_RECHECK_MARGIN;
    let bands = if rechecked { hub_protrusion_bands(frame, 1) } else { coarse };
    let (best, peak, gap) = hub_protrusion_candidate(bands);
    let diag = if rechecked {
        format!("protrusion_exact{bands:?}; coarse{coarse:?}")
    } else {
        format!("protrusion[{},{},{}]", bands[0], bands[1], bands[2])
    };
    if peak >= HUB_PROTRUSION_MIN && gap >= HUB_PROTRUSION_GAP {
        return (Some(best), diag, false);
    }
    let (slot, ring) = focus_slot_by_ring(frame);
    if rechecked {
        // A strong border on a different card can be part of the banner art.
        // Do not let it override a near-threshold geometric signal.
        if hub_focus_conflicts(best, peak, gap, slot) {
            return (None, format!("{diag}; {ring}; conflict"), true);
        }
        let retry = slot.is_none();
        (slot, format!("{diag}; {ring}"), retry)
    } else {
        (slot, ring, false)
    }
}

/// Weekly MatchHub only: a raised tile has long, straight, neutral edges
/// above and below its neighbors. Internal poster highlights are not edges.
pub(crate) fn weekly_hub_focus(
    frame: &Frame,
    legacy: (Option<usize>, bool),
) -> (Option<usize>, bool) {
    let Some(v) = BgraView::from_frame(frame) else { return legacy };
    if v.w < 100 || v.h < 100 {
        return legacy;
    }
    let (top, client_h) = client_vertical_bounds(frame);
    let outward = (client_h / 360.0).round().max(1.0) as usize;
    let row_at = |y: f64| ((top + y * client_h) as usize).min(v.h - 1);
    let has_edge = |x0: f64, x1: f64, y0: f64, y1: f64, upper: bool| {
        // Ignore the rounded corners; require at least 70% of the interior
        // span at one y, with a clear contrast to the *outside* of the tile.
        let start = ((x0 + 0.035) * v.w as f64) as usize;
        let end = ((x1 - 0.035) * v.w as f64) as usize;
        let samples = (end - start).div_ceil(2);
        (row_at(y0)..=row_at(y1)).any(|y| {
            let outside = if upper { y.saturating_sub(outward) } else { (y + outward).min(v.h - 1) };
            let hits = (start..end).step_by(2).filter(|&x| {
                let (b, g, r) = v.px(x, y);
                let lo = b.min(g).min(r);
                let hi = b.max(g).max(r);
                let (ob, og, or) = v.px(x, outside);
                lo >= 48 && hi - lo <= 20
                    && lo.saturating_sub(ob.max(og).max(or)) >= 24
            }).count();
            hits * 10 >= samples * 7
        })
    };
    let mut candidate = None;
    for (slot, (x0, x1)) in HUB_SLOTS.into_iter().enumerate() {
        if has_edge(x0, x1, 0.145, 0.187, true)
            && has_edge(x0, x1, 0.855, 0.897, false)
        {
            if candidate.is_some() {
                return (None, true);
            }
            candidate = Some(slot);
        }
    }
    if candidate.is_some() {
        return (candidate, false);
    }
    // If an imperfect frame has conflicting clues, the ring can be part of
    // a poster. Hold for a fresh frame rather than steering away from it.
    let bands = hub_protrusion_bands(frame, 1);
    let (best, peak, gap) = hub_protrusion_candidate(bands);
    if peak >= HUB_PROTRUSION_MIN - HUB_PROTRUSION_RECHECK_MARGIN
        && gap >= HUB_PROTRUSION_GAP - HUB_PROTRUSION_RECHECK_MARGIN
        && legacy.0.is_some_and(|slot| slot != best)
    {
        return (None, true);
    }
    legacy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fused_central_fractions_match_independent_reference_on_odd_padded_frames() {
        let colors = [
            (240u8, 240u8, 240u8), (180, 240, 240), (20, 60, 20),
            (80, 100, 80), (80, 101, 80), (81, 100, 20), (20, 100, 81),
        ];
        for (w, h) in [(131usize, 107usize), (1280, 721)] {
            let stride = w * 4 + 12;
            let mut frame = Frame {
                w: w as u32, h: h as u32, stride: stride as u32,
                bgra: vec![0; stride * h], dbg: String::new(),
            };
            for y in 0..h {
                for x in 0..w {
                    let (b, g, r) = colors[(3 * x + 5 * y) % colors.len()];
                    let i = y * stride + x * 4;
                    frame.bgra[i..i + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }

            let view = BgraView::from_frame(&frame).unwrap();
            let (x0, x1, y0, y1) = view.rect(0.15, 0.85, 0.15, 0.85);
            let (mut light, mut pitch, mut total) = (0u32, 0u32, 0u32);
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let i = y * stride + x * 4;
                    let (b, g, r) = (
                        u16::from(frame.bgra[i]), u16::from(frame.bgra[i + 1]),
                        u16::from(frame.bgra[i + 2]),
                    );
                    light += u32::from(b.min(g).min(r) > 180);
                    // 1.25 = 5/4 exactly for all 8-bit operands, including ties.
                    pitch += u32::from(g > 60 && g * 4 > b * 5 && g * 4 > r * 5);
                    total += 1;
                }
            }
            let actual = central_light_and_pitch_shares(&view);
            assert_eq!(actual.0.to_bits(), (light as f32 / total as f32).to_bits());
            assert_eq!(actual.1.to_bits(), (pitch as f32 / total as f32).to_bits());
        }
    }

    fn solid_frame(w: u32, h: u32, b: u8, g: u8, r: u8) -> Frame {
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = 255;
        }
        Frame {
            w,
            h,
            stride: w * 4,
            bgra,
            dbg: String::new(),
        }
    }

    // 单测辅助：8 参数是图元涂色最直接的写法，允许。
    #[allow(clippy::too_many_arguments)]
    fn paint_rect(frame: &mut Frame, x0: f64, x1: f64, y0: f64, y1: f64, b: u8, g: u8, r: u8) {
        let w = frame.w as usize;
        let h = frame.h as usize;
        let xa = (w as f64 * x0) as usize;
        let xb = (w as f64 * x1) as usize;
        let ya = (h as f64 * y0) as usize;
        let yb = (h as f64 * y1) as usize;
        for y in ya..yb.min(h) {
            for x in xa..xb.min(w) {
                let i = (y * w + x) * 4;
                frame.bgra[i] = b;
                frame.bgra[i + 1] = g;
                frame.bgra[i + 2] = r;
            }
        }
    }

    #[test]
    fn only_the_white_exchange_card_is_selected_even_without_its_ocr_label() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9 };
        let anchors = [word("前往比赛", 0.10, 0.23), word("赛程表", 0.08, 0.36),
            word("赛季纪录", 0.40, 0.555)];
        for (name, expected) in [
            ("user_focus_points.png", Some(LeaguePurchaseFocus::Points)),
            ("focus_state_4.png", Some(LeaguePurchaseFocus::Points)),
            ("user_focus_season.png", None),
            ("user_focus_schedule.png", None),
            ("user_focus_go.png", None),
        ] {
            let path = root.join("tests/EfootballBot.Tests/TestData").join(name);
            let (bgra, w, h) = v2_vision::load_image_bgra(&path).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let view = BgraView::from_frame(&frame).unwrap();
            assert_eq!(league_purchase_focus(&view, &anchors), expected, "{name}");
            assert_eq!(league_purchase_focus(&view, &anchors[..2]), None, "{name} without anchors");
        }
    }

    #[test]
    fn league_purchase_schedule_outline_tolerates_small_viewport_offsets() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let fixtures = repo.join("tests/EfootballBot.Tests/TestData");
        for (name, expected) in [
            ("user_focus_schedule.png", Some(LeaguePurchaseFocus::Schedule)),
            ("focus_state_3.png", Some(LeaguePurchaseFocus::Schedule)),
            ("user_focus_points.png", Some(LeaguePurchaseFocus::Points)),
            ("focus_state_4.png", Some(LeaguePurchaseFocus::Points)),
        ] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(name)).unwrap();
            let stride = w * 4;
            let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9 };
            for shift in [-8_isize, 0, 8] {
                let mut shifted = vec![0; bgra.len()];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let from_x = x as isize - shift;
                        if (0..w as isize).contains(&from_x) {
                            let (from, to) = (y * stride as usize + from_x as usize * 4, y * stride as usize + x * 4);
                            shifted[to..to + 4].copy_from_slice(&bgra[from..from + 4]);
                        }
                    }
                }
                let dx = shift as f32 / w as f32;
                let frame = Frame { bgra: shifted, w, h, stride, dbg: String::new() };
                let words = [
                    word("前往比赛", 0.10 + dx, 0.23),
                    word("赛程表", 0.08 + dx, 0.36),
                    word("兑换积分", 0.39 + dx, 0.37),
                ];
                assert_eq!(league_purchase_focus(&BgraView::from_frame(&frame).unwrap(), &words),
                    expected, "{name} offset {shift}");
            }
        }
    }

    #[test]
    fn league_points_highlight_is_relative_to_the_two_cards() {
        use LeaguePointsFocus::*;
        let w = |text: &str, x: f32, y: f32| Word {
            text: text.to_string(), x, y, w: 0.12, h: 0.04, score: 0.9
        };
        let words = [w("我的联赛积分",0.09,0.11),w("租借球员",0.09,0.42),
            w("我的联赛物品",0.40,0.42)];
        for (width,height) in [(1280,720),(640,360)] {
            let mut f=solid_frame(width,height,0,0,0);
            paint_rect(&mut f,0.07,0.35,0.27,0.88,250,250,250);
            paint_rect(&mut f,0.38,0.67,0.27,0.88,48,48,48);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),Some(Loan));
            paint_rect(&mut f,0.07,0.35,0.27,0.88,48,48,48);
            paint_rect(&mut f,0.38,0.67,0.27,0.88,250,250,250);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),Some(Items));
            let view = BgraView::from_frame(&f).unwrap();
            assert_eq!(league_points_focus(&view,&words[1..]),None);
            let partial = [words[0].clone(), w("我的联赛 物品",0.40,0.42)];
            assert_eq!(league_points_focus(&view, &partial),Some(Items));
            assert_eq!(league_points_focus(&view, &words[..2]), None);
            let duplicate = [words[0].clone(), words[1].clone(), words[1].clone(), words[2].clone()];
            assert_eq!(league_points_focus(&view, &duplicate), None);
            let mut narrow = solid_frame(width,height,48,48,48);
            paint_rect(&mut narrow,0.41,0.51,0.52,0.67,250,250,250);
            assert_eq!(league_points_focus(&BgraView::from_frame(&narrow).unwrap(), &partial), None);
            paint_rect(&mut f,0.07,0.35,0.27,0.88,245,245,245);
            assert_eq!(league_points_focus(&BgraView::from_frame(&f).unwrap(),&words),None);
        }
    }

    #[test]
    fn experience_dictionary_requires_one_explicit_multiplier() {
        for text in ["经验值×4", "经验值4×", "Exp.经验值：４Ｘ", "经验值4倍"] {
            assert_eq!(exp_row(text), Some(6), "{text}");
        }
        assert_eq!(exp_row("Exp.经验值3x有效场数5场"), Some(5));
        assert_eq!(exp_row("Exp.有效场数5场经验值4x"), Some(6));
        for text in ["经验值4x有效场数5场3x", "经验值4", "经验值4x3x", "经验值×40", "经验值", "9,000"] {
            assert_eq!(exp_row(text), None, "{text}");
        }
    }

    #[test]
    fn league_item_focus_distinguishes_label_from_highlight_and_checks_in_use() {
        let mut f=solid_frame(1280,720,0,0,0);
        let w=|text:&str,x:f32,y:f32|Word{text:text.into(),x,y,w:0.11,h:0.031,score:0.9};
        let mut words=vec![w("我的联赛物品",0.14,0.09),w("状态:普通+",0.22,0.26),
            w("Exp.",0.15,0.52),w("经验值:3X",0.22,0.52),
            w("Exp.",0.15,0.68),w("经验值:4x",0.22,0.68)];
        paint_rect(&mut f,0.12,0.87,0.49,0.62,254,254,254);
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),
            Some(LeagueItemFocus { row:5,in_use:false }));
        paint_rect(&mut f,0.12,0.87,0.49,0.62,48,48,48);
        paint_rect(&mut f,0.12,0.87,0.65,0.78,254,254,254);
        words.push(w("使用中",0.76,0.69));
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),
            Some(LeagueItemFocus { row:6,in_use:true }));
        paint_rect(&mut f,0.12,0.87,0.49,0.62,254,254,254);
        assert_eq!(league_item_focus(&BgraView::from_frame(&f).unwrap(),&words),None);
    }


    #[test]
    fn league_exp_reread_requires_a_unique_white_row_and_verified_state() {
        let mut frame = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut frame, 0.125, 0.875, 0.68, 0.84, 254, 254, 254);
        let check = |frame: &Frame, label: &str, state: &str| {
            let mut calls = 0;
            recover_league_exp_focus(frame, &[], |crop, review| {
                if review { return None; }
                calls += 1;
                assert!((22..55).contains(&crop.h));
                let text = if calls == 1 {
                    assert!((220..240).contains(&crop.w));
                    label
                } else {
                    assert!((130..145).contains(&crop.w));
                    state
                };
                Some(Word { text: text.into(), x: 0.0, y: 0.0, w: 1.0, h: 1.0, score: 0.0 })
            })
        };
        assert_eq!(check(&frame, "经验值：４ｘ", "9,000"), Some((6, Some(false))));
        assert_eq!(check(&frame, "经验值：2x", "3,000"), Some((4, Some(false))));
        assert_eq!(check(&frame, "经验值：4x", "使用中"), Some((6, Some(true))));
        assert_eq!(check(&frame, "经验值", "9,000"), None);
        assert_eq!(check(&frame, "经验值：4x", ""), Some((6, None)));
        let second_opinion = |first: &str, score| {
            recover_league_exp_focus(&frame, &[], |_, review| Some(Word {
                text: if review { "经验值4x" } else { first }.into(),
                x: 0., y: 0., w: 1., h: 1., score: if review { score } else { 0.82 },
            }))
        };
        assert_eq!(second_opinion("经验值3x", 0.99), None);
        assert_eq!(second_opinion("经验值", 0.90), None);
        assert_eq!(second_opinion("经验值", 0.99), Some((6, None)));
        paint_rect(&mut frame, 0.125, 0.875, 0.51, 0.67, 254, 254, 254);
        assert_eq!(check(&frame, "经验值：4x", "9,000"), None);
    }

    #[test]
    fn green_pitch_frame_is_pitch_like_and_dark_field_fallback() {
        // 亮草地：G 120, R 40, B 40。
        let f = solid_frame(640, 360, 40, 120, 40);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.pitch_like);
        assert!(p.pitch_share > 0.9);
        assert!(!p.mostly_light_page);
        // 暗场：RGB(18,21,11)——亮草判据全灭，暗场兜底认得出。
        let dark = solid_frame(640, 360, 11, 21, 18);
        let p2 = compute_screen_probes(&dark, &[]);
        assert!(p2.pitch_like);
        assert!(p2.dark_pitch_share > 0.9);
        // 深色菜单底：不认草地。
        let menu = solid_frame(640, 360, 20, 25, 30);
        let p3 = compute_screen_probes(&menu, &[]);
        assert!(!p3.pitch_like);
    }

    #[test]
    fn light_page_and_corner_and_blue_button() {
        let mut f = solid_frame(640, 360, 0, 0, 0);
        // 中央白底。
        paint_rect(&mut f, 0.2, 0.8, 0.2, 0.8, 240, 240, 240);
        // 右上角内容。
        paint_rect(&mut f, 0.85, 0.95, 0.08, 0.15, 100, 100, 100);
        // 右下蓝按钮 (B 200, G 100, R 30)。
        paint_rect(&mut f, 0.8, 0.95, 0.88, 0.95, 200, 100, 30);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.mostly_light_page, "light={}", p.light_share);
        assert!(p.top_right_has_content, "corner={}", p.corner_content_share);
        assert!(p.blue_advance_button, "blue={}", p.blue_share);
        // 全黑帧：三项全否。
        let black = solid_frame(640, 360, 0, 0, 0);
        let pb = compute_screen_probes(&black, &[]);
        assert!(!pb.top_right_has_content);
        assert!(!pb.mostly_light_page);
        assert!(!pb.blue_advance_button);
        assert!(!pb.dialog_panel_on_black);
    }

    #[test]
    fn dialog_panel_on_black_matches_synthetic_panel() {
        // 黑底 + 居中浅灰面板（x 0.25~0.75, y 0.25~0.75，亮度 220）。
        let mut f = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut f, 0.25, 0.75, 0.25, 0.75, 220, 220, 220);
        assert!(is_dialog_panel_on_black(&f));
        // 全亮页不是弹窗版式。
        let bright = solid_frame(640, 360, 220, 220, 220);
        assert!(!is_dialog_panel_on_black(&bright));
    }

    #[test]
    fn skip_banner_green_fixed_and_adaptive_windows() {
        // 固定窗绿勾：G 180, R 40, B 40。
        let mut f = solid_frame(640, 360, 40, 40, 40);
        paint_rect(&mut f, 0.94, 0.98, 0.03, 0.08, 40, 180, 40);
        assert!(skip_banner_has_check(&f, &[]));
        // 无绿：不通过。
        let plain = solid_frame(640, 360, 40, 120, 40);
        // 注意：整帧草绿时固定窗也绿——与 C# 一致（固定窗只看绿像素，
        // 词前提由调用方 skip_ready 保证）。
        assert!(skip_banner_has_check(&plain, &[]));
        let dark = solid_frame(640, 360, 10, 10, 10);
        assert!(!skip_banner_has_check(&dark, &[]));
    }

    #[test]
    fn region_counts_and_area_factor() {
        let mut f = solid_frame(640, 360, 40, 180, 40);
        // 640×360 相对 1280×720 面积比 4.0。
        assert!((area_factor(640, 360) - 4.0).abs() < 1e-9);
        assert_eq!(to_reference(10, 1280, 720), 10);
        assert_eq!(to_reference(10, 640, 360), 40);
        let g = count_green(&f, 0.0, 1.0, 0.0, 1.0);
        assert!(g > 0);
        assert_eq!(count_red(&f, 0.0, 1.0, 0.0, 1.0), 0);
        assert_eq!(median_luma(&f, 0.0, 1.0, 0.0, 1.0), 86);
        paint_rect(&mut f, 0.4, 0.6, 0.4, 0.6, 200, 30, 30);
        assert!(count_blue(&f, 0.4, 0.6, 0.4, 0.6) > 0);
    }

    #[test]
    fn band_luma_and_accent_share() {
        // 白底按钮词 vs 青蓝填充按钮词。
        let mut f = solid_frame(640, 360, 20, 20, 20);
        paint_rect(&mut f, 0.4, 0.6, 0.45, 0.55, 245, 245, 245);
        let w = Word {
            text: "确定".to_string(),
            x: 0.45,
            y: 0.47,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        };
        assert!(band_luma(&f, &w) > 200);
        assert!(accent_share(&f, &w) < 0.05);
        paint_rect(&mut f, 0.4, 0.6, 0.45, 0.55, 243, 150, 33);
        assert!(accent_share(&f, &w) > 0.5);
    }

    #[test]
    fn conflicting_border_cannot_override_the_recorded_weekly_geometry() {
        let (best, peak, gap) = hub_protrusion_candidate([0, 8, 0]);
        assert!(hub_focus_conflicts(best, peak, gap, Some(0)));
        assert!(!hub_focus_conflicts(best, peak, gap, Some(1)));
        assert!(!hub_focus_conflicts(0, 3, 3, Some(1)));
    }

    #[test]
    fn weekly_tab_and_card_focus_are_distinct_on_repository_frames() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData/weekly");
        for (file, expected) in [
            ("weekly_events_list.png", WeeklyListFocus::AiTab),
            ("weekly_events_list_1029.png", WeeklyListFocus::AiCard),
            ("weekly_events_list_vsplayers.png", WeeklyListFocus::PlayersCard),
            ("weekly_list_greencheck.png", WeeklyListFocus::AiCard),
        ] {
            let (bgra, w, h) = v2_vision::load_image_bgra(&root.join(file)).unwrap();
            let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            let v = BgraView::from_frame(&frame).unwrap();
            assert_eq!(weekly_list_focus(&v, &frame), expected, "{file}");
        }
    }

    #[test]
    fn focused_slot_protrusion() {
        // 第 2 格上方横带亮（聚焦卡凸出），其余格黑。
        let mut f = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut f, 0.40, 0.60, 0.15, 0.18, 200, 200, 200);
        assert_eq!(find_focused_slot(&f), Some(1));
        // 全黑：判不出。
        let black = solid_frame(640, 360, 0, 0, 0);
        assert_eq!(find_focused_slot(&black), None);
    }

    #[test]
    fn weekly_hub_dark_outline_beats_bright_poster_and_requires_both_edges() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        // Bright poster detail is not the raised outline.
        paint_rect(&mut frame, 0.05, 0.065, 0.23, 0.70, 250, 250, 250);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (Some(0), false));
        // Dark, continuous upper and lower outlines mark the middle tile.
        paint_rect(&mut frame, 0.37, 0.63, 0.166, 0.171, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (None, true));
        paint_rect(&mut frame, 0.37, 0.63, 0.875, 0.880, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (Some(1), false));
        paint_rect(&mut frame, 0.67, 0.93, 0.166, 0.171, 75, 75, 75);
        paint_rect(&mut frame, 0.67, 0.93, 0.875, 0.880, 75, 75, 75);
        assert_eq!(weekly_hub_focus(&frame, (Some(0), false)), (None, true));
    }

    #[test]
    fn hub_focus_rechecks_a_false_sampled_highlight() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        // A sparse pattern exactly on the 2px sample grid reads 11% sampled,
        // but measures below the C# threshold when all pixels are included.
        for y in (50..68).step_by(2) {
            for x in (416..438).step_by(2) {
                let offset = y * frame.stride as usize + x * 4;
                frame.bgra[offset..offset + 3].fill(200);
            }
        }
        assert_eq!(hub_protrusion_bands(&frame, 2), [0, 0, 11]);
        let (slot, diag, retry) = inspect_hub_focus(&frame);
        assert_eq!(slot, None);
        assert!(retry && diag.contains("protrusion_exact"), "{diag}");
    }

    #[test]
    fn hub_focus_keeps_a_clear_focus_without_exact_scan() {
        let mut frame = solid_frame(640, 360, 0, 0, 0);
        paint_rect(&mut frame, 0.40, 0.60, 0.15, 0.18, 200, 200, 200);
        let (slot, diag, retry) = inspect_hub_focus(&frame);
        assert_eq!(slot, Some(1));
        assert!(!retry && !diag.contains("exact"));
    }

    #[test]
    fn swap_ability_badge_orange_ring() {
        // 橙圈 (B 30, G 150, R 230) 铺满徽标窗 → 有徽标。
        let mut f = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut f, 0.55, 0.66, 0.395, 0.475, 30, 150, 230);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.swap.has_ability_point_badge);
        assert!(p.swap.ability_badge_pixels >= ABILITY_BADGE_MIN_PIXELS);
        // 只有 13×7 像素小橙块（91 < 150）→ 无徽标。
        let mut small = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut small, 0.58, 0.59, 0.42, 0.43, 30, 150, 230);
        let p2 = compute_screen_probes(&small, &[]);
        assert!(!p2.swap.has_ability_point_badge);
        // 白字 0（无橙圈）→ 无徽标。
        let plain = solid_frame(1280, 720, 20, 20, 20);
        assert!(
            !compute_screen_probes(&plain, &[])
                .swap
                .has_ability_point_badge
        );
    }

    #[test]
    fn swap_first_bright_card_index() {
        // 暗灰底（均值亮度 40 ≥ 8）：第 1 行第 2 张亮卡 → 下标 1。
        let mut f = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut f, 0.26, 0.32, 0.25, 0.34, 220, 220, 220);
        assert_eq!(first_bright_card(&f, &[]), 1);
        // 只亮第 3 行第 1 张 → 下标 10。
        let mut g = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut g, 0.14, 0.20, 0.57, 0.65, 220, 220, 220);
        assert_eq!(first_bright_card(&g, &[]), 10);
        // 全暗但帧不黑 → -1（等一帧重探）。
        let dark = solid_frame(1280, 720, 40, 40, 40);
        assert_eq!(first_bright_card(&dark, &[]), -1);
        // 全黑帧 → 0（探针不可用）。
        let black = solid_frame(1280, 720, 0, 0, 0);
        assert_eq!(first_bright_card(&black, &[]), 0);
    }

    #[test]
    fn swap_bench_columns_from_name_row() {
        // 名字行 5 个词 → 动态列心；第 3 列亮卡 → 下标 2。
        let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"];
        let centers = [0.15, 0.27, 0.39, 0.51, 0.63];
        let words: Vec<Word> = names
            .iter()
            .zip(centers)
            .map(|(t, cx)| Word {
                text: (*t).to_string(),
                x: (cx - 0.03) as f32,
                y: 0.295,
                w: 0.06,
                h: 0.03,
                score: 0.9,
            })
            .collect();
        let got = bench_column_centers(&words);
        assert_eq!(got.len(), 5);
        for (a, b) in got.iter().zip(centers) {
            assert!((a - b).abs() < 1e-6);
        }
        let mut f = solid_frame(1280, 720, 40, 40, 40);
        paint_rect(&mut f, 0.36, 0.42, 0.25, 0.34, 220, 220, 220);
        assert_eq!(first_bright_card(&f, &words), 2);
        // 名字词不足 3 组 → 空，调用方退回固定列。
        assert!(bench_column_centers(&words[..2]).is_empty());
    }

    #[test]
    fn swap_overall_rating_blue_check() {
        let head = Word {
            text: "整体评价".to_string(),
            x: 0.5,
            y: 0.30,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        };
        let words = vec![head];
        // 行右端亮蓝 (B 243, G 155, R 33) → 已勾。
        let mut f = solid_frame(1280, 720, 20, 20, 20);
        paint_rect(&mut f, 0.93, 0.985, 0.30, 0.33, 243, 155, 33);
        assert!(overall_rating_checked(&f, &words));
        // 无蓝勾 → 未勾。
        let plain = solid_frame(1280, 720, 20, 20, 20);
        assert!(!overall_rating_checked(&plain, &words));
        // 无标签词 → 读不出。
        assert!(!overall_rating_checked(&f, &[]));
    }

    #[test]
    fn swap_sort_arrow_direction() {
        // 上半宽亮带 + 下半窄亮带 → ↑。
        let mut up = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut up, 0.93, 0.97, 0.05, 0.10, 200, 200, 200);
        paint_rect(&mut up, 0.945, 0.955, 0.15, 0.18, 200, 200, 200);
        assert_eq!(sort_arrow_up(&up), Some(true));
        // 反过来 → ↓。
        let mut down = solid_frame(1280, 720, 0, 0, 0);
        paint_rect(&mut down, 0.945, 0.955, 0.05, 0.08, 200, 200, 200);
        paint_rect(&mut down, 0.93, 0.97, 0.14, 0.19, 200, 200, 200);
        assert_eq!(sort_arrow_up(&down), Some(false));
        // 空帧 → 读不出。
        let black = solid_frame(1280, 720, 0, 0, 0);
        assert_eq!(sort_arrow_up(&black), None);
        let p = compute_screen_probes(&up, &[]);
        assert_eq!(p.swap.sort_arrow_up, Some(true));
        assert!(p.swap.sort_arrow_diag.2 >= SORT_ARROW_MIN_TOTAL);
    }

    /// 200ms 心跳预算：全量探针（`compute_screen_probes` + 焦点格 + 弹窗
    /// 亮度/青蓝）在 1280×720 帧上的耗时上界。2px 步进全量约 40 万次
    /// 像素访问，release 下实测约 0.6ms；断言 50ms 上界，留 80 倍以上余量，
    /// 探针加入后 tick 仍保持约 200ms 节拍、动作不被饿死。
    #[test]
    fn probe_cost_stays_within_heartbeat_budget() {
        use std::time::Instant;
        let mut f = solid_frame(1280, 720, 30, 120, 40);
        paint_rect(&mut f, 0.80, 1.00, 0.06, 0.18, 200, 200, 200);
        paint_rect(&mut f, 0.72, 1.00, 0.85, 0.965, 60, 120, 220);
        let words = vec![Word {
            text: "下一步".to_string(),
            x: 0.80,
            y: 0.85,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }];
        // 预热一次（分配/缓存热身），再计时 5 次取最慢值。
        let _ = compute_screen_probes(&f, &words);
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..5 {
            let t = Instant::now();
            let p = compute_screen_probes(&f, &words);
            let _ = find_focused_slot(&f);
            let _ = band_luma(&f, &words[0]);
            let _ = accent_share(&f, &words[0]);
            assert!(p.pitch_like);
            worst = worst.max(t.elapsed());
        }
        eprintln!("probe worst of 5 runs: {worst:?} (budget 50ms)");
        assert!(
            worst < std::time::Duration::from_millis(50),
            "探针单帧耗时 {worst:?} 超过 50ms 预算"
        );
    }

    #[test]
    fn weekly_green_check_probes_detect_card_and_main_reward_badges() {
        let mut list_frame = solid_frame(1280, 720, 20, 20, 20);
        // 槽位 0 与槽位 2 右上角绘绿色徽章（G>100 且比 R/B 高 40+）。
        paint_rect(&mut list_frame, 0.300, 0.340, 0.170, 0.240, 40, 210, 40);
        paint_rect(&mut list_frame, 0.890, 0.930, 0.170, 0.240, 40, 210, 40);
        let checks = weekly_card_green_checks(&list_frame);
        assert_eq!(checks, [true, false, true, false]);

        let mut home_frame = solid_frame(1280, 720, 20, 20, 20);
        assert!(!weekly_main_reward_green_check(&home_frame));
        paint_rect(&mut home_frame, 0.925, 0.960, 0.640, 0.700, 40, 210, 40);
        assert!(weekly_main_reward_green_check(&home_frame));

        let p_list = compute_screen_probes(&list_frame, &[]);
        assert_eq!(p_list.weekly_card_green_checks, [true, false, true, false]);
        let p_home = compute_screen_probes(&home_frame, &[]);
        assert!(p_home.weekly_main_reward_green_check);
    }
}
