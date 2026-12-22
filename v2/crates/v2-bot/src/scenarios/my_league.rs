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

/// 道具类别（与游戏内「我的联赛物品」页一一对应）。
/// 对应 C# `MyLeagueBrain.MlItemKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MlItemKind {
    /// 经验值加成。
    ExpBoost,
    /// 教练强化。
    CoachBoost,
    /// 状态加成。
    ConditionBoost,
}

/// 一个待购道具目标：类别 + 档位（`2x/3x/4x`；`普通+/好+/杰出`；教练强化无档位）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MlItemTarget {
    /// 类别。
    pub kind: MlItemKind,
    /// 档位（教练强化为空）。
    pub level: String,
}

/// 物品页固定行序（C# `MyLeagueBrain.ExpectedItemRow`，用户提供）：
///
/// 第 1~3 行 = 状态加成（普通+/好+/杰出），第 4~6 行 = 经验值加成
///（2x/3x/4x），第 13 行 = 主教练强化。
#[must_use]
pub fn expected_item_row(target: &MlItemTarget) -> i32 {
    match target.kind {
        MlItemKind::ConditionBoost => match target.level.as_str() {
            "好+" => 2,
            "杰出" => 3,
            _ => 1,
        },
        MlItemKind::ExpBoost => match target.level.as_str() {
            "3x" => 5,
            "4x" => 6,
            _ => 4,
        },
        MlItemKind::CoachBoost => 13,
    }
}

/// 目标按物品页行序升序排序（增量下移购买，不回顶）。
/// 对应 C# `MyLeagueBrain.SortByItemRow`。
#[must_use]
pub fn sort_by_item_row(mut targets: Vec<MlItemTarget>) -> Vec<MlItemTarget> {
    targets.sort_by_key(expected_item_row);
    targets
}

/// 档位里的数字位：`"4x"` → 4。
fn exp_digit(level: &str) -> Option<i32> {
    level
        .chars()
        .find(|c| c.is_ascii_digit())
        .and_then(|c| c.to_digit(10).map(|d| d as i32))
}

/// 状态档位等级：普通+ 1 / 好+ 2 / 杰出 3。
fn condition_rank(level: &str) -> i32 {
    match level {
        "杰出" => 3,
        "好+" => 2,
        _ => 1,
    }
}

/// 主页面板是否已拥有该道具（C# `MyLeagueBrain.IsOwned` 的词级近似：
/// C# 按 OCR 行判，Rust 侧只有词块，按同行邻近词判）。
/// - 经验值：同行「经验值」词带数字位 ≥ 需求档位；
/// - 教练：出现「教练」；
/// - 状态：「状态」行档位 ≥ 需求档位。
#[must_use]
pub fn is_owned(obs: &Observation, target: &MlItemTarget) -> bool {
    match target.kind {
        MlItemKind::ExpBoost => {
            let want = exp_digit(&target.level).unwrap_or(2);
            let has_multiplier = |s: &str| -> bool {
                let n = norm(s).to_ascii_lowercase();
                let chars: Vec<char> = n.chars().collect();
                for i in 0usize..chars.len() {
                    if let Some(d) = chars[i].to_digit(10).map(|v| v as i32) {
                        if d >= want {
                            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
                            let next = chars.get(i + 1).copied();
                            if matches!(prev, Some('x' | '×'))
                                || matches!(next, Some('x' | '×' | '倍'))
                            {
                                return true;
                            }
                        }
                    }
                }
                false
            };
            obs.words.iter().any(|w| {
                if !word_contains(w, "经验值") {
                    return false;
                }
                has_multiplier(&w.text)
                    || obs.words.iter().any(|w2| {
                        (cy(w2) - cy(w)).abs() < 0.05 && has_multiplier(&w2.text)
                    })
            })
        }
        MlItemKind::CoachBoost => obs.contains_joined("教练"),
        MlItemKind::ConditionBoost => {
            if !obs.contains_joined("状态") {
                return false;
            }
            let want = condition_rank(&target.level);
            ["普通+", "好+", "杰出"]
                .iter()
                .filter(|lv| obs.contains_joined(lv))
                .map(|lv| condition_rank(lv))
                .max()
                .is_some_and(|best| best >= want)
        }
    }
}

/// 联赛主页固定特征词（C# `MyLeagueBrain.LeagueHomeFixedWords`）。
pub const LEAGUE_HOME_FIXED_WORDS: [&str; 11] = [
    "前往比赛",
    "下个赛季",
    "排名",
    "比赛记录",
    "最近5场比赛",
    "兑换积分",
    "赛季纪录",
    "赛季记录",
    "赛事信息",
    "建议",
    "赛程表",
];

/// 主页专有强词（C# `MyLeagueBrain.LeagueHomeStrongWords`）。
pub const LEAGUE_HOME_STRONG_WORDS: [&str; 7] = [
    "比赛记录",
    "最近5场比赛",
    "兑换积分",
    "赛季纪录",
    "赛季记录",
    "赛事信息",
    "赛程表",
];

/// 「差不多就是我的联赛主页」：命中 ≥2 个固定特征词，且至少一个是主页专有强词。
/// 对应 C# `MyLeagueBrain.LooksLikeLeagueHome`。
#[must_use]
pub fn looks_like_league_home(obs: &Observation) -> bool {
    let hits = LEAGUE_HOME_FIXED_WORDS
        .iter()
        .filter(|w| obs.contains_joined(w))
        .count();
    hits >= 2
        && LEAGUE_HOME_STRONG_WORDS
            .iter()
            .any(|w| obs.contains_joined(w))
}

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
    if crate::scenarios::weekly::is_weekly_only(crate::scenarios::weekly::classify_weekly(obs)) {
        return true;
    }
    // 复用共享决策那份词表（C# `MatchBrain.HasWeeklyEvidence`）：
    // 「对阵AI」单独出现即算（排除「对阵AI类别」），「赛事等级 / Team Effort /
    // 巡回活动 / 结束倒数」同理各自成立。原来这里要求「页签词 且 活动卡词」同时
    // 命中，OCR 少读一个词就整条失效——用户实机停在活动页启动天梯，页签读到了、
    // 卡名读残一字，于是被当成“不是残留页”，一路按 A 不动。
    crate::match_brain::has_weekly_evidence(obs)
}

/// AI 天梯「组别主页」/类别页的 OCR 证据（判「别家残留页」用）。
///
/// 组别主页与我的联赛主页几乎同版式（都有「前往比赛/组别」），只有这组统计行
/// 是它独有的；而且页面上根本没有「天梯」二字，只按字面词会漏判。
#[must_use]
pub fn has_ai_ladder_evidence(obs: &Observation) -> bool {
    let home_words = obs.contains_joined("前往比赛")
        && (obs.contains_joined("组别分布")
            || obs.contains_joined("当前实力评分")
            || obs.contains_joined("比赛历史")
            || obs.contains_joined("升级不再提供奖励"));
    home_words
        || obs.contains_joined("对阵AI类别")
        || obs.contains_joined("对阵玩家类别")
        || obs.contains_joined("AI类别")
        || obs.contains_joined("玩家类别")
        || obs.contains_joined("组别分布")
        || obs.contains_joined("当前实力评分")
}

#[must_use]
pub fn is_normal_match_for_skip(next_match_is_key: bool, obs: &Observation) -> bool {
    !next_match_is_key && !obs.contains_joined("关键比赛") && !obs.contains_joined("重要比赛")
}

/// 难度页确认腿计划（C# `MyLeagueBrain.DifficultyLegPlan` 原样移植）。
/// 返回 `(先上移回顶, 下移格数, 右移格数)`；`None` = B 逃生轮（第 4/7 轮）或超限（>9 轮）。
#[must_use]
pub fn difficulty_leg_plan(round: i32) -> Option<(bool, usize, usize)> {
    if round == 4 || round == 7 {
        return None;
    }
    if round > 9 {
        return None;
    }
    if round == 1 {
        return Some((false, 0, 0));
    }
    Some((true, 10, if round % 2 == 0 { 2 } else { 1 }))
}

/// 识别关键比赛限制提示。低对比度说明中的「比赛」可能漏读。
#[must_use]
pub fn respect_game_difficulty(next_match_is_key: bool, obs: &Observation) -> bool {
    next_match_is_key || obs.contains_joined("关键比赛")
        || (obs.contains_joined("选择赛事等级") && obs.words.iter().any(|w| {
            let y = w.y + w.h * 0.5;
            (0.14..0.29).contains(&y) && w.x < 0.4
                && ((w.text.contains("即将") && w.text.contains("关键"))
                    || w.text.contains("选项已受到限制"))
        }))
}

/// 购买流程阶段（C# `MyLeagueScenario.PurchasePhase`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PurchasePhase {
    /// 未介入（未配置/已满足）。
    Idle,
    /// 先按当前高亮定位兑换积分，认不准才走旧路线。
    GoingPoints,
    /// 积分页进入我的联赛物品。
    GoingItems,
    /// 物品页选购。
    Buying,
    /// 购完返回主页（重新判断）。
    Returning,
}

#[derive(Default)]
struct HomePurchaseEntry {
    seen: u8,
    waits: u8,
    submitted: bool,
}

impl HomePurchaseEntry {
    fn blocked(obs: &Observation) -> bool {
        obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || obs.contains_any(&["取消", "付款确认", "积分不足", "下个赛季"])
            // The empty inventory hint is visible behind real dialogs too.
            // Check every occurrence, including labels split across OCR boxes.
            || obs.normalized_joined().match_indices("使用物品").any(|(pos, _)| {
                !obs.normalized_joined()[pos..].starts_with("使用物品来增强你的球队")
            })
    }

    fn step(&mut self, obs: &Observation) -> Option<BotAction> {
        use crate::probes::LeaguePurchaseFocus::*;
        if Self::blocked(obs) {
            return Some(BotAction::Wait(250));
        }
        if !obs.probes.has_pixels && self.seen == 0 && !self.submitted {
            return None;
        }
        let focus = if obs.probes.has_pixels && crate::match_brain::has_my_league_home_layout(obs) {
            obs.probes.league_purchase_focus
        } else {
            None
        };
        if let Some(focus) = focus.filter(|_| !self.submitted) {
            let bit = 1_u8 << (focus as u8);
            if self.seen & bit == 0 {
                self.seen |= bit;
                self.waits = 0;
                return Some(match focus {
                    Points => {
                        self.submitted = true;
                        BotAction::Confirm
                    }
                    Go => BotAction::DpadDown,
                    InfoIcon => BotAction::DpadLeft,
                    // Right can land on Points or Record depending on the UI.
                    // Neither is confirmed until its new highlight is read.
                    Schedule | Info => BotAction::DpadRight,
                    Record | Advice => BotAction::DpadUp,
                });
            }
        }
        self.waits = self.waits.saturating_add(1);
        if self.submitted || self.seen != 0 {
            (self.waits <= if self.submitted { 6 } else { 4 }).then_some(BotAction::Wait(250))
        } else {
            (self.waits <= 1).then_some(BotAction::Wait(250))
        }
    }
}

mod points_entry;
use points_entry::PointsEntry;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum ItemSkipReason {
    InUse,
    InsufficientPoints,
    PopupBlocked,
    FocusLost,
    MultiplierMissing,
    BoundaryOrNoMove,
}

impl ItemSkipReason {
    fn label(self) -> &'static str {
        match self {
            Self::InUse => "道具已在用",
            Self::InsufficientPoints => "积分不足",
            Self::PopupBlocked => "弹窗遮挡超时",
            Self::FocusLost => "焦点丢失",
            Self::MultiplierMissing => "倍率文字未核验",
            Self::BoundaryOrNoMove => "已到边界或按键无位移",
        }
    }
}

#[derive(Default)]
struct ItemAim {
    last_moved_from: Option<i32>,
    polls: u8,
    overshoot_corrections: u8,
    stationary_retry_used: bool,
    stationary_frames: u8,
    four_x_reacquire_until: Option<Instant>,
    skip_reason: Option<ItemSkipReason>,
}

#[derive(Debug, Eq, PartialEq)]
enum ItemStep { Up, Down, Confirm, Wait, Skip }

impl ItemAim {
    fn has_target_multiplier_text(obs: &Observation, want: i32) -> bool {
        let has_item_body_ocr = obs.words.iter().any(|w| {
            let cy = w.y + w.h * 0.5;
            (0.17..0.84).contains(&cy) && (0.19..0.85).contains(&w.x)
        });
        if !has_item_body_ocr {
            return true;
        }
        match want {
            4 => obs.contains_any(&["2x", "2X", "2×"]),
            5 => obs.contains_any(&["3x", "3X", "3×"]),
            6 => obs.contains_any(&["4x", "4X", "4×"]),
            _ => true,
        }
    }

    fn step(&mut self, obs: &Observation, want: i32) -> ItemStep {
        // Only consecutive fresh views of the same row justify a second tap.
        // Keep the overall wait budget independent of that evidence.
        let stationary = std::mem::take(&mut self.stationary_frames);
        if obs.evidence_stale || obs.mostly_black {
            return ItemStep::Wait;
        }
        if obs.contains_joined("积分不足")
            || obs.contains_joined("点数不足")
            || obs.contains_joined("余额不足")
            || obs.contains_joined("insufficient")
        {
            self.skip_reason = Some(ItemSkipReason::InsufficientPoints);
            return ItemStep::Skip;
        }
        if obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
        {
            if let Some(pick) = obs.probes.league_item_focus.filter(|p| p.row == want) {
                if pick.in_use {
                    self.skip_reason = Some(ItemSkipReason::InUse);
                    return ItemStep::Skip;
                }
                if (want == 6 && obs.probes.league_item_reread_row == Some(want))
                    || Self::has_target_multiplier_text(obs, want)
                {
                    return ItemStep::Confirm;
                }
            }
            let row = obs
                .probes
                .league_item_focus
                .map(|p| p.row)
                .or(obs.probes.league_item_directional_row);
            if let Some(row) = row.filter(|row| *row != want) {
                let closer = self
                    .last_moved_from
                    .is_none_or(|from| row.abs_diff(want) < from.abs_diff(want));
                let overshoot = self.overshoot_corrections < 1
                    && self
                        .last_moved_from
                        .is_some_and(|from| (from < want && row > want) || (from > want && row < want));
                // Do not give up on the target because one navigation tap
                // made no progress. Retry only after the normal fresh-frame
                // wait budget proves that the same non-target row still owns
                // focus. No retry on a lost focus, overlay, or overshoot.
                if self.last_moved_from == Some(row) {
                    self.stationary_frames = stationary.saturating_add(1);
                }
                if !self.stationary_retry_used && self.stationary_frames >= 5 {
                    self.stationary_retry_used = true;
                    self.polls = 0;
                    return if row < want { ItemStep::Down } else { ItemStep::Up };
                }
                if closer || overshoot {
                    if overshoot && !closer {
                        self.overshoot_corrections += 1;
                    }
                    self.last_moved_from = Some(row);
                    self.polls = 0;
                    return if row < want {
                        ItemStep::Down
                    } else {
                        ItemStep::Up
                    };
                }
            }
        }
        self.polls = self.polls.saturating_add(1);
        // The first frame after entering the list can also lack a readable
        // focus. Use the same bounded, input-free review as after scrolling.
        if self.polls > 4
            && want == 6
            && obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && obs.probes.league_item_focus.is_none()
            && obs.probes.league_item_directional_row.is_none()
        {
            let until = self.four_x_reacquire_until.get_or_insert_with(|| {
                Instant::now() + Duration::from_millis(2000)
            });
            if Instant::now() < *until {
                return ItemStep::Wait;
            }
        }
        if self.polls <= 4 {
            ItemStep::Wait
        } else {
            self.skip_reason = Some(
                if obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button {
                    ItemSkipReason::PopupBlocked
                } else if obs.probes.league_item_focus.is_some_and(|p| p.row == want) {
                    ItemSkipReason::MultiplierMissing
                } else if obs.probes.league_item_focus.is_none()
                    && obs.probes.league_item_directional_row.is_none()
                {
                    ItemSkipReason::FocusLost
                } else {
                    ItemSkipReason::BoundaryOrNoMove
                },
            );
            ItemStep::Skip
        }
    }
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

/// A flick is only an attempt after the unobstructed home panel settles.
#[derive(Default)]
struct PanelReview {
    pending_since: Option<Instant>,
    failures: u8,
    unreadable: u8,
    fallback_started: bool,
    skip_unreadable: bool,
    verified: bool,
}

impl PanelReview {
    fn interrupt(&mut self) {
        self.pending_since = None;
        self.unreadable = 0;
    }

    fn needs_frame(&self) -> bool {
        self.pending_since.is_some() || self.unreadable > 0
    }
}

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

    /// 按配置生成待购道具清单（C# `EnsureConfiguredItems`，按行序排序）。
    fn configured_items(cfg: &AppConfig) -> Vec<MlItemTarget> {
        let c = &cfg.my_league;
        let mut targets = Vec::new();
        if c.buy_exp_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::ExpBoost,
                level: c.exp_boost_level.clone(),
            });
        }
        if c.buy_coach_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::CoachBoost,
                level: String::new(),
            });
        }
        if c.buy_condition_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::ConditionBoost,
                level: c.condition_level.clone(),
            });
        }
        sort_by_item_row(targets)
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

    /// 主页面板核验（C# `EvaluatePanelAsync`；G17：调用前先由
    /// `handle_purchase` 做 `RsFlick(Left)` 收回面板）：
    /// 全部已拥有 → 满足，正常开赛；缺项 → 进 `GoingPoints`；
    /// 重验超 2 次仍缺 → 本场放弃核验（下场自动重试）。
    /// 返回 `Some(action)` = 本轮已处理。
    fn evaluate_panel(&mut self, obs: &Observation, targets: &[MlItemTarget]) -> Option<BotAction> {
        let missing: Vec<_> = targets.iter()
            .filter(|t| !self.unverified_items.contains(t) && !is_owned(obs, t)).collect();
        if missing.is_empty() {
            self.purchase_satisfied = true;
            self.phase = PurchasePhase::Idle;
            self.nav_attempts = 0;
            self.panel = PanelReview::default();
            self.panel_switch_attempts = 0;
            return Some(BotAction::Wait(300));
        }
        if self.verify_retries >= 2 {
            self.verify_retries += 1;
            self.purchase_satisfied = true;
            self.phase = PurchasePhase::Idle;
            self.nav_attempts = 0;
            return Some(BotAction::Wait(300));
        }
        self.verify_retries += 1;
        self.attempted_items.clear();
        self.phase = PurchasePhase::GoingPoints;
        self.home_purchase_entry = HomePurchaseEntry::default();
        self.nav_attempts = 0;
        Some(BotAction::Wait(1200))
    }

    fn review_exp_panel(&mut self, obs: &Observation, targets: &[MlItemTarget], exp: &MlItemTarget, now: Instant) -> BotAction {
        if obs.evidence_stale {
            return BotAction::Wait(200);
        }
        if !Seq::current_menu(obs) || HomePurchaseEntry::blocked(obs)
            || !obs.popup_buttons.is_empty() || has_ok_button(obs)
        {
            self.panel.interrupt();
            return BotAction::Wait(200);
        }
        let items = obs.contains_joined("使用的物品");
        let challenge = obs.contains_joined("挑战");
        if items && !challenge {
            self.panel.interrupt();
            self.panel.failures = 0;
            let observed = ["4x", "3x", "2x"].into_iter().find(|level| {
                is_owned(obs, &MlItemTarget { kind: MlItemKind::ExpBoost, level: (*level).into() })
            }).unwrap_or("未读到倍率");
            let action = self.evaluate_panel(obs, targets);
            self.panel.verified = is_owned(obs, exp);
            let outcome = if self.phase == PurchasePhase::GoingPoints {
                "进入积分页核对缺项"
            } else if self.panel.verified {
                "经验加成已满足"
            } else {
                "未能确认，本场不重复购买"
            };
            self.logs.push(format!("[我的联赛] 物品面板目标 {}，识别结果 {observed}，{outcome}", exp.level));
            return if self.purchase_satisfied { BotAction::RsFlickLeft } else { action.unwrap_or(BotAction::Wait(300)) };
        }

        if let Some(sent) = self.panel.pending_since {
            if now.saturating_duration_since(sent) < PANEL_SETTLE {
                return BotAction::Wait(180);
            }
            self.panel.pending_since = None;
            self.panel.failures += 1;
        }
        if challenge && !items && self.panel.failures < 2 {
            self.panel.unreadable = 0;
            self.panel.pending_since = Some(now);
            return BotAction::RsFlickRight;
        }
        self.panel.unreadable += 1;
        if self.panel.failures < 2 && self.panel.unreadable < 3 {
            return BotAction::Wait(220);
        }
        self.panel.interrupt();
        if self.panel.fallback_started || self.attempted_items.contains(exp) || self.unverified_items.contains(exp) {
            // The list already made a decision this match. Never submit a second purchase
            // solely because the home panel could not be read after returning.
            self.logs.push(format!("[我的联赛] {} 面板仍不可读，已尝试列表核对，本场不重复购买，继续比赛", exp.level));
            self.panel.skip_unreadable = true;
            return BotAction::RsFlickLeft;
        }
        if !crate::match_brain::has_my_league_home_layout(obs)
            && obs.probes.league_purchase_focus.is_none()
        {
            // Never start blind shop navigation on a partial screen.
            self.logs.push("[我的联赛] 未能核实主页布局，本场跳过道具核对，不执行购买".into());
            self.panel.skip_unreadable = true;
            return BotAction::Wait(300);
        }
        self.logs.push(format!("[我的联赛] 面板未核实 {}，转到物品列表检查使用状态", exp.level));
        self.panel.fallback_started = true;
        self.phase = PurchasePhase::GoingPoints;
        self.home_purchase_entry = HomePurchaseEntry::default();
        self.nav_attempts = 0;
        BotAction::Wait(300)
    }

    /// 道具购买状态机（C# `HandlePurchaseAsync` 移植；RsFlick 步骤见模块文档）。
    /// 返回 `Some(action)` = 已介入，`None` = 交正常流程。
    fn handle_purchase(
        &mut self,
        screen: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        let targets = Self::configured_items(cfg);
        if targets.is_empty() || self.purchase_satisfied {
            return None;
        }
        // 「积分不足」弹窗后本场跳过核验直接开赛，不再反复进店空转。
        if self.insufficient_points {
            return None;
        }
        // Resume an open shop only with a verified row. Never re-arm while returning.
        if screen == MenuScreen::ItemList
            && (self.phase == PurchasePhase::GoingItems
                || (matches!(self.phase, PurchasePhase::Idle | PurchasePhase::GoingPoints)
                    && self.mode_id == "intl"
                    && (crate::match_brain::has_item_list_focus(obs)
                        || crate::match_brain::has_league_item_list_layout(obs))))
        {
            self.phase = PurchasePhase::Buying;
            self.nav_attempts = 0;
            self.item_aim = ItemAim::default();
        }
        match self.phase {
            PurchasePhase::Idle => {
                if screen != MenuScreen::LeaguePage || !obs.contains_joined("前往比赛") {
                    return None;
                }
                if let Some(exp) = targets.iter().find(|t| t.kind == MlItemKind::ExpBoost && self.mode_id == "intl") {
                    if self.panel.skip_unreadable {
                        return None;
                    }
                    return Some(self.review_exp_panel(obs, &targets, exp, Instant::now()));
                }
                if obs.contains_joined("使用的物品") {
                    let res = self.evaluate_panel(obs, &targets);
                    if self.purchase_satisfied {
                        return Some(BotAction::RsFlickLeft);
                    }
                    return res;
                }
                // G17：面板是「挑战」时 `RsFlick(Right)` 切换面板（C# 两次）；
                // 两次都切不过去则 `RsFlick(Left)` 收回，下场回主页再试。
                if obs.contains_joined("挑战") {
                    if self.panel_switch_attempts < 2 {
                        self.panel_switch_attempts += 1;
                        return Some(BotAction::RsFlickRight);
                    }
                    self.purchase_satisfied = true; // Optional panel check exhausted for this match.
                    return Some(BotAction::RsFlickLeft);
                }
                // 面板读不出：不介入，正常开赛（下场回主页再试）。
                None
            }
            PurchasePhase::GoingPoints => {
                if screen == MenuScreen::PointsPage {
                    self.phase = PurchasePhase::GoingItems;
                    self.nav_attempts = 0;
                    self.points_entry = PointsEntry::new(cfg);
                    return self.points_entry.step(obs).or(Some(BotAction::Wait(300)));
                }
                if screen != MenuScreen::LeaguePage {
                    self.nav_attempts += 1;
                    if self.nav_attempts > 4 {
                        self.phase = PurchasePhase::Idle;
                        self.nav_attempts = 0;
                        return Some(BotAction::Back);
                    }
                    return None;
                }
                if self.nav_attempts == 0 || self.home_purchase_entry.submitted {
                    if let Some(action) = self.home_purchase_entry.step(obs) {
                        return Some(action);
                    }
                    if self.home_purchase_entry.submitted {
                        self.logs.push("[我的联赛] 已确认兑换积分高亮，但未核验进页；本轮不重复按 A".into());
                        self.phase = PurchasePhase::Idle;
                        self.purchase_satisfied = true;
                        return Some(BotAction::Wait(250));
                    }
                    self.logs.push("[我的联赛] 兑换积分焦点未核验，改走原导航路线".into());
                }
                if self.nav_attempts >= 4 {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return None;
                }
                self.nav_attempts += 1;
                // 盲归位序列：先回左上「前往比赛」（左×4+上×6），再 下×2 → 右 → 上×2 → A。
                self.seq.push_n(BotAction::DpadLeft, 4);
                self.seq.push_n(BotAction::DpadUp, 6);
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(BotAction::DpadRight);
                self.seq.push_n(BotAction::DpadUp, 2);
                self.seq.push(BotAction::Confirm);
                self.seq.next()
            }
            PurchasePhase::GoingItems => {
                if screen != MenuScreen::PointsPage {
                    self.nav_attempts += 1;
                    if self.nav_attempts > 3 {
                        self.phase = PurchasePhase::Idle;
                        self.nav_attempts = 0;
                        return None;
                    }
                    return None;
                }
                if let Some(action) = self.points_entry.step(obs) { return Some(action); }
                let reason = if self.points_entry.submitted { "确认后未见物品列表" }
                    else if self.points_entry.moved { "右移后未确认物品高亮" }
                    else { "未识别到积分页焦点" };
                self.logs.push(format!("[我的联赛] {reason}，跳过本场道具购买"));
                self.phase = PurchasePhase::Returning;
                self.purchase_satisfied = true;
                self.nav_attempts = 0;
                Some(BotAction::Back)
            }
            PurchasePhase::Buying => {
                if let Some(deadline) = self.item_dialog_deadline {
                    let is_dialog = screen == MenuScreen::PurchaseDialog
                        || (screen == MenuScreen::HasConfirm
                            && (obs.contains_joined("使用物品")
                                || obs.contains_joined("消耗我的联赛积分")));
                    if is_dialog && !obs.evidence_stale && !obs.mostly_black {
                        self.item_dialog_deadline = None;
                    } else if Instant::now() < deadline {
                        // The list can still be visible after A. Do not mark the item
                        // attempted or send B while the game's dialog is opening.
                        return Some(BotAction::Wait(100));
                    } else {
                        // Preserve the existing bounded recovery if the dialog
                        // never opens; do not submit A a second time.
                        self.item_dialog_deadline = None;
                    }
                }
                // 「积分不足」弹窗：本场关弹窗回主页后跳过核验直接开赛，
                // 不再反复进店空转。
                if matches!(screen, MenuScreen::PurchaseDialog | MenuScreen::HasConfirm)
                    && (obs.contains_joined("积分不足") || obs.contains_joined("insufficient"))
                {
                    self.insufficient_points = true;
                    self.phase = PurchasePhase::Idle;
                    self.pending_target = None;
                    return Some(BotAction::Back);
                }
                if screen == MenuScreen::PurchaseDialog || screen == MenuScreen::HasConfirm {
                    // 确认弹窗交给通用推进（按 A）。
                    return None;
                }
                if screen != MenuScreen::ItemList {
                    return None;
                }
                // 本轮不立即重复尝试同一项；回主页的原有面板核验判断实际拥有状态。
                if let Some(done) = self.pending_target.take() {
                    self.attempted_items.insert(done);
                }
                let next = targets.iter().find(|t| !self.attempted_items.contains(t)
                    && !self.unverified_items.contains(t)).cloned();
                let Some(target) = next else {
                    self.phase = PurchasePhase::Returning;
                    return Some(BotAction::Back);
                };
                // OCR「使用中」同行预检：该类同档已在用 → 跳过购买。
                let in_use_same_line = obs.words.iter().any(|uw| {
                    word_contains(uw, "使用中")
                        && obs.words.iter().any(|kw| {
                            (cy(kw) - cy(uw)).abs() < 0.04
                                && match target.kind {
                                    MlItemKind::ExpBoost => {
                                        word_contains(kw, "经验值")
                                            && (target.level.is_empty()
                                                || obs.words.iter().any(|tw| {
                                                    (cy(tw) - cy(uw)).abs() < 0.04
                                                        && norm(&tw.text)
                                                            .eq_ignore_ascii_case(&target.level)
                                                }))
                                    }
                                    MlItemKind::CoachBoost => word_contains(kw, "教练"),
                                    MlItemKind::ConditionBoost => word_contains(kw, "状态"),
                                }
                        })
                });
                if in_use_same_line {
                    self.attempted_items.insert(target);
                    self.item_aim = ItemAim::default();
                    return Some(BotAction::Wait(300));
                }
                let want_row = expected_item_row(&target);
                match self.item_aim.step(obs, want_row) {
                    ItemStep::Up => Some(BotAction::DpadUp),
                    ItemStep::Down => Some(BotAction::DpadDown),
                    ItemStep::Confirm => {
                        self.pending_target = Some(target);
                        self.item_dialog_deadline = Some(Instant::now() + Duration::from_secs(2));
                        self.item_aim = ItemAim::default();
                        Some(BotAction::Confirm)
                    }
                    ItemStep::Wait => {
                        // Review the first animation frame promptly, then back off
                        // on a stationary row. Keep the original four-poll budget.
                        let delay = match (self.item_aim.last_moved_from, self.item_aim.polls) {
                            (Some(_), 1) => 80,
                            (_, 3..) => 160,
                            _ => 120,
                        };
                        Some(BotAction::Wait(delay))
                    }
                    ItemStep::Skip => {
                        let reason = self.item_aim.skip_reason;
                        if reason == Some(ItemSkipReason::InsufficientPoints) {
                            self.insufficient_points = true;
                            self.logs.push("[我的联赛] 检测到积分不足，跳过物品购买".into());
                        } else if reason == Some(ItemSkipReason::InUse) {
                            self.logs.push("[我的联赛] 道具已在用，跳过本项".into());
                        } else {
                            self.logs.push(format!(
                                "[我的联赛] 未核验第 {want_row} 行（{}），最后移动起点 {:?}，本场不再重进查找该项",
                                reason.map_or("未知原因", ItemSkipReason::label),
                                self.item_aim.last_moved_from
                            ));
                            self.item_miss = true;
                            self.unverified_items.insert(target.clone());
                        }
                        self.attempted_items.insert(target);
                        self.item_aim = ItemAim::default();
                        Some(BotAction::Wait(250))
                    }
                }
            }
            PurchasePhase::Returning => {
                if screen == MenuScreen::LeaguePage && obs.contains_joined("前往比赛") {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return Some(BotAction::Wait(600));
                }
                self.nav_attempts += 1;
                if self.nav_attempts > 5 {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return None;
                }
                Some(BotAction::Back)
            }
        }
    }

    fn clear_safe_difficulty(&mut self) {
        self.difficulty_safe_attempts = 0;
        self.difficulty_last_probe = None;
        self.key_rows_pending = false;
        self.difficulty_same_reads = 0;
    }

    /// Resolve a restricted list by name. A tie goes to the easier level.
    fn key_target(rows: u8, wanted: u8) -> Option<u8> {
        (0u8..7).filter(|i| rows & (1 << i) != 0)
            .min_by_key(|i| i.abs_diff(wanted))
    }

    fn handle_key_difficulty(&mut self, obs: &Observation, cfg: &AppConfig, wanted: u8) -> BotAction {
        use crate::probes::LeagueDifficultyFocus::{Cancel, Confirm, Row};
        let menu = obs.probes.league_difficulty;
        let previous = self.difficulty_last_probe;
        self.difficulty_last_probe = Some(menu);
        self.difficulty_safe_attempts = self.difficulty_safe_attempts.saturating_add(1);
        if self.difficulty_safe_attempts > 24 {
            self.stop_requested = true;
            let visible = DIFFICULTIES.iter().enumerate()
                .filter_map(|(i, &name)| menu.shows_row(i as u8).then_some(name))
                .collect::<Vec<_>>().join("、");
            self.logs.push(format!("[我的联赛] 关键比赛目标={} 可见=[{visible}] 勾选={:?} 焦点={:?}",
                DIFFICULTIES[wanted as usize], menu.checked.and_then(|i| DIFFICULTIES.get(i as usize)), menu.focus));
            self.stop_reason = Some("关键比赛难度页未能核验焦点，已停止重复操作".into());
            return BotAction::Nothing;
        }
        let wait = BotAction::Wait(450);

        let Some(target) = Self::key_target(menu.rows, wanted) else { return wait };
        // A missing name must survive a second read of the same list.
        if !menu.shows_row(wanted) && !previous.is_some_and(|p| p.rows == menu.rows) {
            self.key_rows_pending = true;
            return wait;
        }
        if !std::mem::take(&mut self.key_rows_pending) && previous == Some(menu) {
            self.difficulty_same_reads = self.difficulty_same_reads.saturating_add(1);
        } else {
            self.difficulty_same_reads = 0;
        }
        // A delayed frame must not enqueue another direction or confirmation.
        if self.difficulty_same_reads % 3 != 0 {
            return wait;
        }
        let apply = menu.checked == Some(target);
        // Never confirm a row just because the tick or cursor was not read.
        let fallback = self.difficulty_same_reads >= 3 && menu.checked.is_none();
        match menu.focus {
            Some(Confirm) if apply || fallback => {
                self.logs.push(if fallback {
                    "[我的联赛] 关键比赛勾选不清，保留游戏选择".into()
                } else {
                    format!("[我的联赛] 关键比赛目标「{}」，已核验「{}」", DIFFICULTIES[wanted as usize], DIFFICULTIES[target as usize])
                });
                self.difficulty_launch_deadline = Some(Instant::now() + cfg.timing.verify_timeout());
                BotAction::Confirm.with_wait(1200)
            }
            Some(Cancel) if apply || fallback => BotAction::DpadRight.with_wait(350),
            Some(Confirm | Cancel) if menu.checked.is_some() => BotAction::DpadUp.with_wait(380),
            Some(Row(row)) if menu.shows_row(row) => {
                if apply || fallback {
                    // The footer follows the last visible row, even without Legend.
                    return BotAction::DpadDown.with_wait(480);
                }
                if row == target {
                    return BotAction::Confirm.with_wait(480);
                }
                // Re-read the actual cursor after every step. A rank can be absent.
                if row < target { BotAction::DpadDown.with_wait(480) }
                else { BotAction::DpadUp.with_wait(480) }
            }
            _ => wait,
        }
    }

    fn handle_difficulty(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        use crate::probes::LeagueDifficultyFocus::{Cancel, Confirm, Row};
        if obs.evidence_stale || obs.mostly_black { return BotAction::Wait(450); }
        if respect_game_difficulty(self.next_match_is_key, obs) {
            self.next_match_is_key = true;
            if let Some(rank) = DIFFICULTIES.iter().position(|&d| d == cfg.my_league.key_match_difficulty) {
                return self.handle_key_difficulty(obs, cfg, rank as u8);
            }
        } else {
            let wanted = cfg.my_league.difficulty.as_str();
            let Some(target) = DIFFICULTIES.iter().position(|&d| d == wanted).map(|i| i as u8) else {
                self.stop_requested = true;
                self.stop_reason = Some(format!("无法识别配置的比赛难度「{wanted}」，未确认开赛"));
                return BotAction::Wait(1200);
            };
            let menu = obs.probes.league_difficulty;
            let repeated = self.difficulty_last_probe == Some(menu);
            self.difficulty_last_probe = Some(menu);
            self.difficulty_same_reads = if repeated { self.difficulty_same_reads.saturating_add(1) } else { 0 };
            self.difficulty_safe_attempts = self.difficulty_safe_attempts.saturating_add(1);
            if self.difficulty_safe_attempts > 18 || self.difficulty_same_reads > 4 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("无法核验「{wanted}」难度或确认按钮，未继续开赛"));
                return BotAction::Wait(1200);
            }
            if !menu.shows_row(target) {
                // Missing target text is not a reason to stand still. Only a
                // confirmed visual focus on a known row can drive a single step.
                // The next observation must re-read focus before any confirm.
                if let Some(Row(from)) = menu.focus {
                    if from != target && menu.shows_row(from) && !repeated {
                        return if from < target {
                            BotAction::DpadDown.with_wait(420)
                        } else {
                            BotAction::DpadUp.with_wait(420)
                        };
                    }
                } else if matches!(menu.focus, Some(Confirm | Cancel)) && !repeated {
                    return BotAction::DpadUp.with_wait(380);
                }
                return BotAction::Wait(500);
            }
            if menu.checked == Some(target) {
                return match menu.focus {
                    Some(Confirm) if !repeated => {
                        self.logs.push(format!("[我的联赛] 已复核「{wanted}」已勾选且确认按钮高亮，开赛"));
                        self.difficulty_launch_deadline = Some(Instant::now() + cfg.timing.verify_timeout());
                        BotAction::Confirm.with_wait(1200)
                    }
                    Some(Cancel) => BotAction::DpadRight.with_wait(350),
                    Some(Row(row)) if row < 6 && (row..=6).all(|r| menu.shows_row(r)) => {
                        // Go directly to the last visible row, but again
                        // verify the footer before sending any confirmation.
                        self.seq.push_n(BotAction::DpadDown, usize::from(5 - row));
                        self.seq.push(BotAction::DpadDown.with_wait(350));
                        self.seq.next().unwrap_or(BotAction::Wait(500))
                    }
                    Some(Row(6)) if repeated => BotAction::DpadRight.with_wait(350),
                    Some(Row(_)) => BotAction::DpadDown.with_wait(350),
                    _ => BotAction::Wait(500),
                };
            }
            let Some(from) = (match menu.focus {
                Some(Row(row)) => Some(row),
                Some(Confirm | Cancel) => return BotAction::DpadUp.with_wait(380),
                None => None,
            }) else {
                return BotAction::Wait(500);
            };
            if from == target {
                if repeated {
                    return BotAction::Wait(500);
                }
                self.logs.push(format!("[我的联赛] 已定位「{wanted}」，应用该档并复核蓝勾"));
                return BotAction::Confirm.with_wait(480);
            }
            let direction = if from < target { BotAction::DpadDown } else { BotAction::DpadUp };
            let lo = from.min(target);
            let hi = from.max(target);
            let steps = if (lo..=hi).all(|row| menu.shows_row(row)) {
                usize::from(hi - lo)
            } else {
                1
            };
            self.logs.push(format!("[我的联赛] 定位「{wanted}」：最短方向键 ×{steps}，移动后复核"));
            self.seq.push_n(direction.clone(), steps.saturating_sub(1));
            self.seq.push(direction.with_wait(420));
            return self.seq.next().unwrap_or(BotAction::Wait(500));
        }

        // 关键赛保留旧确认步法，绝不按普通赛的目标选档。
        self.difficulty_confirm_round += 1;
        let round = self.difficulty_confirm_round;
        if round > 9 {
            self.stop_requested = true;
            self.stop_reason = Some(
                "难度选择页连续 9 轮没能确认，已停止挂机（请检查游戏语言/难度页是否改版）"
                    .to_string(),
            );
            return BotAction::Wait(3500);
        }
        match difficulty_leg_plan(round) {
            None => {
                // 第 4/7 轮：B 退出对话框回联赛主页重进。
                BotAction::Back
            }
            Some((up_first, downs, rights)) => {
                if up_first {
                    self.seq.push_n(BotAction::DpadUp, 9);
                }
                self.seq.push_n(BotAction::DpadDown, downs);
                self.seq.push_n(BotAction::DpadRight, rights);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
        }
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
            && (next_unknown == 2 || next_unknown % 4 == 0);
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
        // 画面读不到任何中文（加载黑屏 / 过场 / 游戏窗口没在渲染，只剩性能浮层
        // 「FPS 142 CPU 88C GPU 86℃」这种 ASCII）：任何分类都不可信，按 A 只会把
        // 游戏按到不可预期的地方。等一拍，等真实画面回来再决策。
        // 标题画面除外：它只有 ASCII 品牌词，等下去会挡住引擎层 TitleGrace。
        if cn_words == 0 && super::needs_nonblank_frame(screen, obs) {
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
            MenuScreen::FullTime => BotAction::Confirm,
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
mod weekly_residual_tests {
    use super::is_weekly_residual;
    use super::MyLeagueScenario;
    use crate::Scenario;
    use crate::{Observation, Word};

    fn w(text: &str) -> Word {
        Word {
            text: text.to_string(),
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.05,
            score: 0.9,
        }
    }

    fn obs(texts: &[&str]) -> Observation {
        Observation {
            words: texts.iter().map(|t| w(t)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn weekly_home_is_residual() {
        // 用户实机：周活动主页（顶部两个页签 + 活动卡名）被判成联赛页，
        // 必须认成别家残留页才会 B 退。
        assert!(is_weekly_residual(&obs(&[
            "对阵AI",
            "对阵玩家",
            "Team Effort",
            "阵容挑战",
        ])));
        assert!(is_weekly_residual(&obs(&["对阵AI", "巡回活动"])));
    }

    #[test]
    fn league_home_is_not_residual() {
        // 我的联赛主页：有「前往比赛/排名/赛程表/比赛记录」，绝不能被踢回主页。
        assert!(!is_weekly_residual(&obs(&[
            "前往比赛",
            "排名",
            "赛程表",
            "比赛记录",
            "最近5场比赛"
        ])));
        // 只有「前往比赛」的过渡页同理。
        assert!(!is_weekly_residual(&obs(&["前往比赛"])));
        assert!(!is_weekly_residual(&obs(&[])));
    }

    #[test]
    fn is_at_menu_on_league_home_words() {
        // P1-4：C# `isHome` = LeaguePage 且含“前往比赛”/“下个赛季”。
        let s = MyLeagueScenario::new();
        assert!(s.is_at_menu(&obs(&["前往比赛"])));
        assert!(s.is_at_menu(&obs(&["下个赛季"])));
        assert!(!s.is_at_menu(&obs(&["排名", "赛程表"])));
    }

    #[test]
    fn main_menu_carousel_banner_is_not_weekly_residual() {
        // 实机日志 bot-20261207-021933-9068.yml：主菜单轮播横幅含「结束倒数 /
        // Championship Club Event / 好友对战活动 / 排名活动（主题）」，绝不能误判成周活动。
        let frame1 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "FC Barcelona 26-27", "结束倒数：80天7小时"]);
        let frame2 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "Championship Club Event", "结束倒数:6天20小时"]);
        let frame3 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "好友对战活动", "排名活动（主题）"]);
        for f in [&frame1, &frame2, &frame3] {
            assert!(!crate::match_brain::has_weekly_evidence(f));
            assert_eq!(
                crate::scenarios::weekly::classify_weekly(f),
                crate::scenarios::weekly::WkScreen::None
            );
            assert!(!is_weekly_residual(f));
        }
    }

    #[test]
    fn my_team_page_with_back_btn_is_not_league_page() {
        let mut o = obs(&["我的球队", "WE ARE THE ARSENAL"]);
        o.detects.push(crate::Detect {
            c: 1,
            s: 0.9,
            x: 0.1,
            y: 0.9,
            w: 0.1,
            h: 0.05,
        });
        let brain = crate::match_brain::MatchBrain::new();
        assert_ne!(
            brain.classify(&o),
            crate::match_brain::PageKind::LeaguePage
        );
    }

    fn hub(focus: Option<usize>) -> Observation {
        Observation {
            words: vec![
                Word { text: "比赛".into(), x: 0.1, y: 0.08, ..w("比赛") },
                Word { text: "锦标赛".into(), x: 0.1, y: 0.5, ..w("锦标赛") },
                Word { text: "初出茅庐".into(), x: 0.4, y: 0.5, ..w("初出茅庐") },
                Word { text: "我的联赛".into(), x: 0.72, y: 0.35, ..w("我的联赛") },
            ],
            focused_hub_slot: focus,
            ..Default::default()
        }
    }

    #[test]
    fn match_hub_moves_by_offset_then_rechecks_and_never_queues_confirm() {
        use crate::BotAction;
        let mut s = MyLeagueScenario::new();
        s.streak = 1;
        let leftmost = hub(Some(0));
        let neighbor = hub(Some(1));
        assert_eq!(s.handle_match_hub(&leftmost), Some(BotAction::DpadRight.with_wait(super::HUB_SCROLL_SETTLE_MS)));
        assert!(s.seq.is_empty());
        assert!(!s.entered_from_hub);
        // First plan only got to the neighboring tile: plan again; do not confirm.
        assert_eq!(s.handle_match_hub(&neighbor), Some(BotAction::DpadRight.with_wait(super::HUB_SCROLL_SETTLE_MS)));
        assert!(!s.entered_from_hub);

        assert_eq!(s.handle_match_hub(&hub(Some(2))), Some(BotAction::Confirm.with_wait(super::HUB_CONFIRM_SETTLE_MS)));
        assert!(s.entered_from_hub);
        assert_eq!(s.hub_scroll_moves, 0);
    }

    #[test]
    fn match_hub_waits_for_focus_before_homing_and_scanning() {
        use crate::BotAction;
        let mut s = MyLeagueScenario::new();
        let hidden_focus = hub(None);
        assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::Wait(500)));
        s.streak = 1;
        for _ in 0..3 {
            assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::Wait(500)));
            assert!(s.seq.is_empty());
            assert_eq!(s.hub_scan_moves, 0);
        }
        assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::DpadLeft));
        for _ in 0..5 {
            assert_eq!(s.seq.next(), Some(BotAction::DpadLeft));
        }
        assert_eq!(s.seq.next(), Some(BotAction::DpadRight.with_wait(super::HUB_SCAN_SETTLE_MS)));
        for _ in 1..super::MAX_HUB_SCAN_STEPS {
            assert_eq!(s.handle_match_hub(&hub(Some(0))), Some(BotAction::DpadRight.with_wait(super::HUB_SCAN_SETTLE_MS)));
        }
        assert_eq!(s.handle_match_hub(&hub(Some(0))), Some(BotAction::Back.with_wait(2600)));
    }

    #[test]
    fn unknown_reread_runs_on_second_and_every_fourth_unknown_and_reclassifies() {
        let cfg = v2_core::AppConfig::default();
        let unknown = obs(&["a", "b"]);
        assert_eq!(super::classify_menu(&unknown), super::MenuScreen::Unknown);
        let mut s = MyLeagueScenario::new();
        let calls = std::cell::Cell::new(0);
        let mut no_improvement = |_: &Observation| -> Option<Observation> {
            calls.set(calls.get() + 1);
            None
        };
        for expected in [0, 1, 1, 2, 2, 2, 2, 3] {
            s.step_with_fragment_reread(&unknown, &cfg, &mut no_improvement);
            assert_eq!(calls.get(), expected);
        }
        let still_unknown = |_: &Observation| -> Option<Observation> { panic!("not due") };
        let stale = Observation { evidence_stale: true, ..unknown.clone() };
        let mut s = MyLeagueScenario::new();
        s.step(&unknown, &cfg);
        s.step_with_fragment_reread(&stale, &cfg, &mut still_unknown.clone());
        s.unknown_streak = 1;
        s.step_with_fragment_reread(&unknown, &cfg, &mut |_| {
            Some(obs(&["前往比赛", "比赛记录"]))
        });
        assert_eq!(s.unknown_streak, 0);
        assert!(s.take_pending_logs().iter().any(|log| log.contains("碎词重读后重分类")));
    }
}

#[cfg(test)]
mod league_difficulty_route_tests {
    use super::*;
    use crate::probes::{LeagueDifficultyFocus as Focus, LeagueDifficultyProbe};

    fn menu(focus: Option<Focus>, selected: Option<u8>, rows: u8) -> Observation {
        let mut obs = Observation::default();
        obs.probes.league_difficulty = LeagueDifficultyProbe { rows, checked: selected, focus };
        obs
    }

    fn clipped_stadium_footer() -> Observation {
        let word = |text: &str, x: f32, y: f32| crate::Word {
            text: text.into(), x, y, w: 0.05, h: 0.02, score: 0.9,
        };
        let mut obs = Observation::default();
        obs.words = vec![word("Club A", 0.28, 0.10), word("Club B", 0.28, 0.18),
            word("Estadio", 0.28, 0.24), word("设置", 0.28, 0.92), word("下-", 0.88, 0.92)];
        obs.probes.has_pixels = true;
        obs.probes.blue_advance_button = true;
        obs
    }

    #[test]
    fn league_roster_layout_only_fills_a_missing_ordinary_advance_label() {
        let mut obs = Observation {
            words: vec![crate::Word {
                text: "比赛计划".into(), x: 0.43, y: 0.91, w: 0.08, h: 0.025, score: 0.9,
            }],
            ..Default::default()
        };
        obs.probes.pre_match_roster_layout = true;
        assert!(league_roster_before_kickoff(&obs, MenuScreen::Unknown));
        let mut scenario = MyLeagueScenario::new();
        scenario.unknown_streak = 1;
        let mut rereads = 0;
        let result = scenario.step_with_fragment_reread(&obs, &AppConfig::default(), &mut |_| {
            rereads += 1;
            None
        });
        assert_eq!(result, BotAction::Confirm);
        assert_eq!(rereads, 0, "confirmed layout must not trigger another OCR pass");
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::PaymentConfirm));
        obs.probes.dialog_panel_on_black = true;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::HasConfirm));
        obs.probes.dialog_panel_on_black = false;
        obs.evidence_stale = true;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::HasConfirm));
        obs.evidence_stale = false;
        obs.probes.pre_match_roster_layout = false;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::Unknown));
    }

    #[test]
    fn difficulty_progress_accepts_the_next_screen_with_clipped_footer_ocr() {
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        let obs = clipped_stadium_footer();
        assert_eq!(classify_menu(&obs), MenuScreen::Unknown);
        assert_eq!(s.step(&obs, &AppConfig::default()), BotAction::Confirm);
        assert!(s.difficulty_launch_deadline.is_none());
        assert!(!s.stop_requested);
    }

    #[test]
    fn difficulty_progress_accepts_return_to_league_home() {
        // 慢机实机：难度确认后面板关闭、回到联赛主页（前往比赛在），
        // 即使墙钟窗口已过期也算核验通过，不停机。
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        let word = |text: &str, x: f32, y: f32| crate::Word {
            text: text.into(), x, y, w: 0.08, h: 0.02, score: 0.9,
        };
        let mut home = Observation::default();
        home.words = vec![
            word("任务", 0.10, 0.10), word("排名", 0.20, 0.10),
            word("比赛记录", 0.30, 0.10), word("最近5场比赛", 0.10, 0.30),
            word("前往比赛", 0.10, 0.24), word("积分", 0.30, 0.30),
            word("挑战", 0.50, 0.50),
        ];
        assert_eq!(classify_menu(&home), MenuScreen::LeaguePage);
        let _ = s.step(&home, &AppConfig::default());
        assert!(s.difficulty_launch_deadline.is_none());
        assert!(!s.stop_requested);
    }

    #[test]
    fn stadium_layout_recovers_when_tiny_only_reads_the_last_character() {
        let mut obs = clipped_stadium_footer();
        obs.replace_words(vec![crate::Word {
            text: "步".into(), x: 0.89, y: 0.92, w: 0.02, h: 0.025, score: 0.9,
        }]);
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::Unknown));
        obs.probes.pre_match_stadium_layout = true;
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        assert_eq!(s.step(&obs, &AppConfig::default()), BotAction::Confirm);
        assert!(!s.stop_requested);
        obs.replace_words(Vec::new());
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::Unknown));
    }

    #[test]
    fn difficulty_progress_does_not_accept_popup_stale_or_only_a_blue_button() {
        let obs = clipped_stadium_footer();
        assert!(league_stadium_after_difficulty(&obs, MenuScreen::HasConfirm));
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::DifficultyPage));
        for mut candidate in [obs.clone(), obs.clone(), obs.clone(), obs.clone()].into_iter()
            .enumerate().map(|(index, mut candidate)| {
                match index {
                    0 => candidate.probes.dialog_panel_on_black = true,
                    1 => candidate.evidence_stale = true,
                    2 => candidate.words.pop().map(|_| ()).unwrap(),
                    _ => candidate.probes.blue_advance_button = false,
                }
                candidate
            })
        {
            assert!(!league_stadium_after_difficulty(&candidate, MenuScreen::HasConfirm));
            candidate.probes.unlabelled_popup_button = true;
            assert!(!league_stadium_after_difficulty(&candidate, MenuScreen::HasConfirm));
        }
    }

    #[test]
    fn adjacent_target_needs_one_move_and_two_separate_proofs() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        assert_eq!(
            scenario.handle_difficulty(&menu(Some(Focus::Row(5)), Some(5), 127), &config),
            BotAction::DpadDown.with_wait(420),
        );
        assert!(scenario.seq.is_empty(), "no queued A after the move");
        let reached = menu(Some(Focus::Row(6)), Some(5), 127);
        assert_eq!(scenario.handle_difficulty(&reached, &config), BotAction::Confirm.with_wait(480));
        assert_eq!(scenario.handle_difficulty(&reached, &config), BotAction::Wait(500));
        assert_eq!(
            scenario.handle_difficulty(&menu(Some(Focus::Cancel), Some(6), 127), &config),
            BotAction::DpadRight.with_wait(350),
        );
        let ready = menu(Some(Focus::Confirm), Some(6), 127);
        assert_eq!(scenario.handle_difficulty(&ready, &config), BotAction::Confirm.with_wait(1200));
        assert_eq!(scenario.handle_difficulty(&ready, &config), BotAction::Wait(500));
    }

    #[test]
    fn verified_spacing_uses_row_distance_and_never_queues_a() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "职业".into();
        let obs = menu(Some(Focus::Row(1)), Some(1), 127);
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::DpadDown);
        assert_eq!(scenario.seq.next(), Some(BotAction::DpadDown.with_wait(420)));
        assert!(scenario.seq.is_empty());

        let obscured = menu(Some(Focus::Row(1)), Some(1), 127 & !(1 << 2));
        assert_eq!(scenario.handle_difficulty(&obscured, &config), BotAction::DpadDown.with_wait(420));
        assert!(scenario.seq.is_empty(), "missing middle row means one verified move only");
    }

    #[test]
    fn missing_target_and_stale_focus_never_confirm() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        let mut obs = menu(Some(Focus::Confirm), Some(6), 127);
        obs.evidence_stale = true;
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::Wait(450));
        let missing = menu(Some(Focus::Confirm), None, 63);
        assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::DpadUp.with_wait(380));
        for _ in 0..4 {
            assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::Wait(500));
        }
        assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::Wait(1200));
        assert!(scenario.stop_reason().unwrap().contains("未继续开赛"));
    }

    #[test]
    fn release_replay_key_difficulty_rechecks_missing_superstar_without_legend() {
        let mut cfg = AppConfig::default();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        let mut s = MyLeagueScenario::new();
        s.next_match_is_key = true;
        let partial = menu(Some(Focus::Row(4)), Some(3), 0b0011100);
        assert!(!s.handle_difficulty(&partial, &cfg).is_confirm());
        let corrected = menu(Some(Focus::Row(4)), Some(3), 0b0111100);
        assert_eq!(s.handle_difficulty(&corrected, &cfg).inner(), &BotAction::DpadDown);
        let selected = menu(Some(Focus::Row(5)), Some(5), 0b0111100);
        assert_eq!(s.handle_difficulty(&selected, &cfg).inner(), &BotAction::DpadDown);
        let confirm = menu(Some(Focus::Confirm), Some(5), 0b0111100);
        assert!(s.handle_difficulty(&confirm, &cfg).is_confirm());
    }

    #[test]
    fn release_replay_key_difficulty_uses_visible_names_and_checks_footer() {
        for rows in 1u8..128 {
            for wanted in 0u8..7 {
                let target = MyLeagueScenario::key_target(rows, wanted).unwrap();
                assert_ne!(rows & (1 << target), 0);
                for visible in (0u8..7).filter(|r| rows & (1 << r) != 0) {
                    assert!((target.abs_diff(wanted), target) <= (visible.abs_diff(wanted), visible));
                }
            }
        }
        let mut cfg = AppConfig::default();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        for rows in [0b1111100, 0b1110000, 0b1100100, 0b1111111] {
            let mut s = MyLeagueScenario::new();
            s.next_match_is_key = true;
            let mut run = |focus, checked| s.handle_difficulty(&menu(Some(focus), Some(checked), rows), &cfg);
            assert_eq!(run(Focus::Confirm, 6).inner(), &BotAction::DpadUp);
            assert_eq!(run(Focus::Row(6), 6).inner(), &BotAction::DpadUp);
            assert!(run(Focus::Row(5), 6).is_confirm());
            assert!(!run(Focus::Row(5), 6).is_confirm());
            assert_eq!(run(Focus::Row(5), 5).inner(), &BotAction::DpadDown);
            assert!(run(Focus::Confirm, 5).is_confirm());
        }
        let mut s = MyLeagueScenario::new();
        s.next_match_is_key = true;
        let sparse = menu(Some(Focus::Row(4)), Some(6), 0b1010100);
        assert!(!s.handle_difficulty(&sparse, &cfg).is_confirm());
        assert!(s.handle_difficulty(&sparse, &cfg).is_confirm());
        assert!(!s.handle_difficulty(&sparse, &cfg).is_confirm());
        s.clear_safe_difficulty();
        let mut obs = menu(Some(Focus::Confirm), Some(4), 0b1010100);
        obs.evidence_stale = true;
        assert!(!s.handle_difficulty(&obs, &cfg).is_confirm());
        obs.evidence_stale = false;
        assert!(!s.handle_difficulty(&obs, &cfg).is_confirm());
        assert!(s.handle_difficulty(&obs, &cfg).is_confirm());
    }

    #[test]
    fn key_match_does_not_choose_ordinary_target() {
        let mut scenario = MyLeagueScenario::new();
        scenario.next_match_is_key = true;
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        let obs = menu(Some(Focus::Confirm), Some(3), 127);
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::Confirm);
        assert!(scenario.seq.is_empty());
    }
}


#[cfg(test)]
mod points_entry_tests {
    use super::*;
    use crate::probes::LeaguePointsFocus::*;
    fn frame(focus: Option<crate::probes::LeaguePointsFocus>) -> Observation {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.league_points_focus = focus;
        obs
    }


    #[test]
    fn home_purchase_follows_current_highlight_on_real_frames() {
        use crate::probes::{compute_screen_probes, LeaguePurchaseFocus::*};
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        #[cfg(windows)]
        if std::env::var_os("ORT_DYLIB_PATH").is_none() {
            std::env::set_var("ORT_DYLIB_PATH", root.join("v2/vendor/onnxruntime.dll"));
        }
        let mut config = AppConfig::default();
        config.my_league.buy_exp_boost = true;
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu,
                VisionOptions { tier, ..Default::default() }).unwrap();
            let mut scenario = MyLeagueScenario::new();
            scenario.phase = PurchasePhase::GoingPoints;
            for (name, expected, action) in [
                ("i", InfoIcon, BotAction::DpadLeft),
                ("go", Go, BotAction::DpadDown),
                ("schedule", Schedule, BotAction::DpadRight),
                ("info", Info, BotAction::DpadRight),
                ("advice", Advice, BotAction::DpadUp),
                ("season", Record, BotAction::DpadUp),
                ("points", Points, BotAction::Confirm),
            ] {
                let f = root.join(format!("tests/EfootballBot.Tests/TestData/user_focus_{name}.png"));
                let (bgra, w, h) = load_image_bgra(&f).unwrap();
                let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
                let words = vision.recognize(&frame.as_bgra()).unwrap();
                let mut obs = Observation { probes: compute_screen_probes(&frame, &words), words, ..Default::default() };
                if name == "go" {
                    let mut fresh = MyLeagueScenario::new();
                    let mut missing = obs.clone();
                    missing.replace_words(obs.words.iter().filter(|w| !word_contains(w, "挑战")).cloned().collect());
                    let request = fresh.ui_ocr_request(&missing, &config).expect("missing panel heading");
                    assert_eq!(request, crate::ui_ocr::UiOcrRequest::LeaguePanel);
                    let hit = crate::ui_ocr::recover_with_vision(&frame, &missing, request, &mut vision);
                    assert_eq!(hit.map(|w| w.text).as_deref(), Some("挑战"), "{tier:?}");
                    assert_eq!(fresh.step(&obs, &config), BotAction::RsFlickRight, "{tier:?}");
                    assert_eq!(fresh.ui_ocr_request(&missing, &config), None);
                    fresh.panel.pending_since = Some(Instant::now() - PANEL_SETTLE);
                    assert_eq!(fresh.ui_ocr_request(&missing, &config), Some(request));
                }
                assert_eq!(obs.probes.league_purchase_focus, Some(expected), "{tier:?} {name}");
                obs.evidence_stale = true;
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
                obs.evidence_stale = false;
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(action), "{tier:?} {name}");
                assert!(scenario.seq.is_empty());
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
            }
            assert!(scenario.home_purchase_entry.submitted);
        }
    }

    #[test]
    fn exchange_highlight_missing_title_still_commits_one_a_before_any_fallback() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let path = root.join("tests/EfootballBot.Tests/TestData/user_focus_points.png");
        let (bgra, w, h) = v2_vision::load_image_bgra(&path).unwrap();
        let image = v2_vision::Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
        let box_word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9,
        };
        let words = vec![box_word("前往比赛",0.10,0.23), box_word("赛程表",0.08,0.36),
            box_word("赛季纪录",0.40,0.555), box_word("比赛记录",0.49,0.195)];
        let obs = Observation { probes: crate::probes::compute_screen_probes(&image, &words),
            words, ..Default::default() };
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingPoints;
        s.home_purchase_entry.seen = (1 << crate::probes::LeaguePurchaseFocus::Go as u8)
            | (1 << crate::probes::LeaguePurchaseFocus::Record as u8);
        s.home_purchase_entry.waits = 4;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &cfg), Some(BotAction::Confirm));
        assert!(s.seq.is_empty());
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &cfg), Some(BotAction::Wait(250)));
    }

    #[test]
    fn home_purchase_help_text_is_not_a_use_item_dialog() {
        let home = |extra: &str| {
            let mut obs = Observation::default();
            obs.words = ["前往比赛","比赛记录","赛程表","兑换积分","赛季纪录","使用的物品",
                "没有正在使用的物品","使用物品","来增强你的球队。",extra]
                .iter().map(|text| crate::Word {
                    text: text.to_string(), x:0.25, y:0.4, w:0.15, h:0.03, score:1.0
                }).collect();
            obs.probes.has_pixels = true;
            obs.probes.league_purchase_focus = Some(crate::probes::LeaguePurchaseFocus::Points);
            obs
        };
        let mut entry = HomePurchaseEntry::default();
        for extra in ["使用物品", "确定要使用物品吗", "取消", "付款确认", "积分不足", "下个赛季"] {
            assert_eq!(entry.step(&home(extra)), Some(BotAction::Wait(250)));
        }
        assert_eq!(entry.step(&home("")), Some(BotAction::Confirm));
        assert_eq!(entry.step(&home("")), Some(BotAction::Wait(250)));
    }

    #[test]
    fn home_purchase_unknown_focus_retains_the_old_navigation() {
        let mut config = AppConfig::default();
        config.my_league.buy_exp_boost = true;
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingPoints;
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::DpadLeft));
        assert!(!s.seq.is_empty());
        assert!(!s.home_purchase_entry.submitted);
    }

    #[test]
    fn points_entry_moves_right_once_and_never_confirms_rental() {
        let mut entry=PointsEntry::default();
        assert_eq!(entry.step(&frame(Some(Loan))),Some(BotAction::DpadRight));
        assert_eq!(entry.step(&frame(Some(Loan))),Some(BotAction::Wait(250)));
        assert_eq!(entry.step(&frame(Some(Items))),Some(BotAction::Confirm));
        assert_eq!(entry.step(&frame(Some(Items))),Some(BotAction::Wait(250)));
        for _ in 0..4 { assert_ne!(entry.step(&frame(Some(Items))),Some(BotAction::Confirm)); }
        assert_eq!(entry.step(&frame(Some(Items))),None);
    }

    #[test]
    fn points_quick_check_never_repeats_input_or_shortens_the_timeout() {
        let mut cfg = AppConfig::default();
        for (compat, stable, first) in [(false, false, 120), (true, false, 250), (false, true, 250)] {
            cfg.timing.compat_mode = compat;
            cfg.timing.menu_input_pace = if stable { v2_core::config::MenuInputPace::Stable }
                else { v2_core::config::MenuInputPace::Smooth };
            let mut entry = PointsEntry::new(&cfg);
            assert_eq!(entry.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
            assert_eq!(entry.step(&frame(Some(Loan))), Some(BotAction::Wait(first)));
            assert_eq!(entry.step(&frame(Some(Items))), Some(BotAction::Confirm));
            let mut total = 0;
            for poll in 0..4 {
                let Some(BotAction::Wait(ms)) = entry.step(&frame(Some(Items))) else {
                    panic!("entry repeated an input");
                };
                if poll == 0 { assert_eq!(ms, first); }
                total += ms;
            }
            assert_eq!(total, 1000);
            assert_eq!(entry.step(&frame(Some(Items))), None);
        }
    }

    #[test]
    fn points_entry_retries_once_only_on_fresh_unchanged_focus() {
        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..3 {
            assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        }
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..3 {
            assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        }
        assert_eq!(e.step(&frame(Some(Loan))), None);

        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        let mut stale = frame(Some(Loan));
        stale.evidence_stale = true;
        assert_eq!(e.step(&stale), Some(BotAction::Wait(220)));
        assert_eq!(e.step(&frame(None)), Some(BotAction::Wait(250)));
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        assert_eq!(e.step(&frame(Some(Items))), Some(BotAction::Confirm));
    }

    #[test]
    fn points_entry_proceeds_as_soon_as_the_new_page_is_known() {
        let mut s = MyLeagueScenario::new();
        let mut c = AppConfig::default();
        c.my_league.buy_exp_boost = true;
        s.phase = PurchasePhase::GoingPoints;
        s.home_purchase_entry.submitted = true;
        let obs = frame(Some(Items));
        assert_eq!(s.handle_purchase(MenuScreen::PointsPage, &obs, &c), Some(BotAction::Confirm));
        assert_eq!(s.phase, PurchasePhase::GoingItems);
    }

    #[test]
    fn release_replay_points_dropout_after_move_never_confirms_twice() {
        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..4 { assert!(matches!(e.step(&frame(None)), Some(BotAction::Wait(_)))); }
        assert_eq!(e.step(&frame(Some(Items))), Some(BotAction::Confirm));
        for _ in 0..6 { assert_ne!(e.step(&frame(Some(Items))), Some(BotAction::Confirm)); }
    }

    #[test]
    fn points_entry_already_selected_or_uncertain() {
        let mut ready=PointsEntry::default();
        assert_eq!(ready.step(&frame(Some(Items))),Some(BotAction::Confirm));
        let mut fallback=PointsEntry::default();
        for _ in 0..3 { assert_eq!(fallback.step(&frame(None)),Some(BotAction::Wait(250))); }
        assert_eq!(fallback.step(&frame(None)),None);
        let mut stale=PointsEntry::default();
        let mut old=frame(Some(Items)); old.evidence_stale=true;
        assert_eq!(stale.step(&old),Some(BotAction::Wait(220)));
    }

    #[test]
    fn scroll_past_two_and_three_without_leaving_or_repeating_the_shop() {
        use crate::probes::LeagueItemFocus;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.my_league.buy_condition_boost = false;
        cfg.my_league.buy_coach_boost = false;
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingItems;
        let mut frame = Observation::default();
        frame.words.push(crate::Word { text:"我的联赛物品".into(), x:0.14, y:0.1, w:0.2, h:0.05, score:1.0 });
        frame.probes.has_pixels = true;
        for row in 1..=6 {
            frame.probes.league_item_focus = Some(LeagueItemFocus { row, in_use:false });
            assert_eq!(s.step(&frame,&cfg), if row == 6 { BotAction::Confirm } else { BotAction::DpadDown });
            if row == 4 {
                assert!(matches!(s.step(&frame,&cfg), BotAction::Wait(_)));
                assert!(s.wants_fresh_ocr());
            }
        }
        let mut stalled = MyLeagueScenario::new();
        stalled.phase = PurchasePhase::GoingItems;
        frame.probes.league_item_focus = Some(LeagueItemFocus { row:4, in_use:false });
        assert_eq!(stalled.step(&frame,&cfg), BotAction::DpadDown);
        for ms in [80, 120, 160, 160] {
            assert_eq!(stalled.step(&frame,&cfg), BotAction::Wait(ms));
        }
        assert_eq!(stalled.step(&frame,&cfg), BotAction::DpadDown);
        for ms in [80, 120, 160, 160, 250] {
            assert_eq!(stalled.step(&frame,&cfg), BotAction::Wait(ms));
        }
        assert!(stalled.take_ocr_miss().is_some());
        assert!(stalled.take_ocr_miss().is_none());
        assert_eq!(stalled.step(&frame,&cfg), BotAction::Back);
        let targets = MyLeagueScenario::configured_items(&cfg);
        stalled.evaluate_panel(&Observation::default(), &targets);
        assert!(stalled.purchase_satisfied);
        stalled.on_match_ended(&cfg);
        assert!(stalled.unverified_items.is_empty());
    }

    #[test]
    fn release_replay_item_charge_then_optional_replacement() {
        let word = |text: &str, y| crate::Word {
            text: text.into(), x: 0.45, y, w: 0.1, h: 0.03, score: 0.99,
        };
        let mut debit = Observation::default();
        debit.replace_words(vec![word("使用物品", 0.33), word("消耗我的联赛积分以使用物品", 0.43),
            word("9,000", 0.53), word("取消", 0.63)]);
        let mut replace = Observation::default();
        replace.replace_words(vec![word("要覆盖目前的物品吗？", 0.33), word("覆盖", 0.53), word("取消", 0.63)]);
        check_charge_then_replace(AppConfig::default(), debit, replace);
    }

    fn check_charge_then_replace(mut cfg: AppConfig, debit: Observation, replace: Observation) {
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut idle = crate::engine::BotEngine::new(cfg.clone());
        idle.register(Box::new(MyLeagueScenario::new()));
        assert!(idle.tick(&debit).is_back());
        assert!(idle.tick(&replace).is_back());
        assert!(idle.tick(&replace).is_back());
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::Buying;
        scenario.pending_target = Some(MlItemTarget { kind: MlItemKind::ExpBoost, level: "4x".into() });
        assert!(scenario.accepts_item_charge(9000, &cfg));
        assert!(!scenario.accepts_item_charge(6000, &cfg));
        let mut buying = crate::engine::BotEngine::new(cfg);
        buying.register(Box::new(scenario));
        for frame in [debit, replace] {
            let first = buying.tick(&frame);
            let second = buying.tick(&frame);
            eprintln!("item dialog: {first:?} -> {second:?}");
            assert_eq!(first.inner(), &BotAction::DpadUp);
            assert!(second.is_confirm());
        }
    }

    #[test]
    #[ignore = "LEAGUE_PURCHASE_WINDOW and LEAGUE_REPLACE_WINDOW: 1280x759 window captures"]
    fn local_league_purchase_then_replace() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, ..Default::default() };
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu,
                VisionOptions { tier, ..Default::default() }).unwrap();
            let [debit, replace] = ["LEAGUE_PURCHASE_WINDOW", "LEAGUE_REPLACE_WINDOW"].map(|key| {
                let path = std::env::var_os(key).unwrap();
                let (pixels, w, h) = load_image_bgra(std::path::Path::new(&path)).unwrap();
                assert_eq!((w, h), (1280, 759));
                let stride = w * 4;
                let frame = Frame { w, h: 720, stride, dbg: String::new(),
                    bgra: pixels[38 * stride as usize..758 * stride as usize].to_vec() };
                crate::engine::BotEngine::new(cfg.clone()).observe(&frame, &mut vision).unwrap()
            });
            check_charge_then_replace(cfg, debit, replace);
        }
    }

    #[test]
    #[ignore = "private 4x and inbox fixtures; run offline"]
    fn local_popup_matrix() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        use crate::engine::BotEngine;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut failures = Vec::new();
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, ..Default::default() };
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            let mut debits = Vec::new();
            for name in ["LEAGUE_PURCHASE_WINDOW","LEAGUE_REPLACE_WINDOW","WEEKLY_INBOX","weekly/popup_inbox_ok_1109.png","weekly/campaign_popup.png","intlboot/inbox_popup.png","intlboot/boot_abandoned_popup.png","intlboot/login_bonus_popup.png","myleague_gp_reward_popup.png","postmatch_popup_1.png","postmatch_popup_2.png"] {
                let path = if name.ends_with(".png") { root.join("tests/EfootballBot.Tests/TestData").join(name) }
                    else { std::path::PathBuf::from(std::env::var_os(name).unwrap()) };
                let (pixels, sw, sh) = load_image_bgra(&path).unwrap();
                let (top, height) = if name.starts_with("LEAGUE_") { (38,720) } else { (0,sh) };
                for w in [1280,1600,1920,2240,2560] {
                    let h = w*9/16;
                    let mut bgra = Vec::with_capacity((w*h*4) as usize);
                    for y in 0..h {
                        for x in 0..w {
                            let i = (((top+y*height/h)*sw+x*sw/w)*4) as usize;
                            bgra.extend_from_slice(&pixels[i..i+4]);
                        }
                    }
                    let mut e = BotEngine::new(cfg.clone());
                    if name.starts_with("weekly") || name=="WEEKLY_INBOX" {
                        e.register(Box::new(crate::scenarios::WeeklyScenario::new()));
                    } else {
                        e.register(Box::new(MyLeagueScenario::new()));
                    }
                    let o=e.observe(&Frame{bgra,w,h,stride:w*4,dbg:String::new()}, &mut vision).unwrap();
                    let first = e.tick(&o);
                    let ok = match name {
                        "LEAGUE_PURCHASE_WINDOW" => {
                            debits.push(o);
                            first.is_back()
                        }
                        "LEAGUE_REPLACE_WINDOW" => {
                            check_charge_then_replace(cfg.clone(), debits.remove(0), o);
                            first.is_back()
                        }
                        "WEEKLY_INBOX" => first.is_confirm() && !e.tick(&o).is_confirm(),
                        "weekly/campaign_popup.png" => first.inner() == &crate::BotAction::DpadUp,
                        _ => first.is_confirm() || (matches!(first, crate::BotAction::Wait(_)) && e.tick(&o).is_confirm()),
                    };
                    eprintln!("MATRIX {tier:?} {name} {w} {first:?} ok={ok}");
                    if !ok { failures.push((name, tier, w)); }
                }
            }
        }
        assert!(failures.is_empty(),"{failures:?}");
    }

    #[test]
    fn condition_charge_must_match_the_selected_row() {
        for (level, price) in [("普通+", 1000), ("好+", 3000), ("杰出", 5000)] {
            let mut cfg = AppConfig::default();
            cfg.my_league.buy_condition_boost = true;
            cfg.my_league.condition_level = level.into();
            let mut scenario = MyLeagueScenario::new();
            scenario.phase = PurchasePhase::Buying;
            scenario.pending_target = Some(MlItemTarget {
                kind: MlItemKind::ConditionBoost,
                level: level.into(),
            });
            assert!(scenario.accepts_item_charge(price, &cfg));
            assert!(!scenario.accepts_item_charge(9000, &cfg));
            cfg.my_league.buy_condition_boost = false;
            assert!(!scenario.accepts_item_charge(price, &cfg));
        }
    }

    #[test]
    fn purchase_waits_through_old_list_frames_before_handing_off_dialog() {
        use crate::probes::LeagueItemFocus;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::GoingItems;
        let mut list = Observation::default();
        list.words.push(crate::Word {
            text: "我的联赛物品".into(), x: 0.14, y: 0.1, w: 0.2, h: 0.05, score: 1.0,
        });
        list.probes.has_pixels = true;
        list.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(scenario.step(&list, &cfg), BotAction::Confirm);
        assert!(scenario.suppress_popup_brain(&list));
        for _ in 0..2 {
            assert_eq!(scenario.step(&list, &cfg), BotAction::Wait(100));
        }
        assert!(matches!(scenario.step(&Observation::default(), &cfg), BotAction::Wait(_)));
        let mut dialog = Observation::default();
        dialog.evidence_stale = true;
        assert_eq!(
            scenario.handle_purchase(MenuScreen::PurchaseDialog, &dialog, &cfg),
            Some(BotAction::Wait(100))
        );
        dialog.evidence_stale = false;
        assert_eq!(scenario.handle_purchase(MenuScreen::PurchaseDialog, &dialog, &cfg), None);
        assert!(!scenario.suppress_popup_brain(&list));
        assert_eq!(scenario.step(&list, &cfg), BotAction::Back);
    }

    #[test]
    fn purchase_dialog_timeout_can_leave_without_resubmitting() {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::Buying;
        scenario.pending_target = MyLeagueScenario::configured_items(&cfg).pop();
        scenario.item_dialog_deadline = Some(Instant::now() - Duration::from_secs(1));
        assert_eq!(
            scenario.handle_purchase(MenuScreen::ItemList, &Observation::default(), &cfg),
            Some(BotAction::Back)
        );
        assert!(scenario.item_dialog_deadline.is_none());
    }

    #[test]
    fn item_aim_can_pass_unpriced_intermediate_but_cannot_confirm_unverified_target() {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.league_item_directional_row = Some(4);
        let mut aim = ItemAim::default();
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_directional_row = Some(5);
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);
        obs.probes.league_item_directional_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);
    }

    #[test]
    fn item_aim_moves_once_and_proves_the_actual_row_before_a() {
        use crate::probes::LeagueItemFocus;
        let row = |number, in_use| {
            let mut frame = Observation::default();
            frame.probes.has_pixels = true;
            frame.probes.league_item_focus = Some(LeagueItemFocus { row: number, in_use });
            frame
        };
        let mut aim=ItemAim::default();
        assert_eq!(aim.step(&row(1,false),6), ItemStep::Down);
        assert_eq!(aim.step(&row(1,false),6), ItemStep::Wait);
        assert_eq!(aim.step(&row(5,false),6), ItemStep::Down);
        assert_eq!(aim.step(&row(5,false),6), ItemStep::Wait);
        assert_eq!(aim.step(&row(6,false),6), ItemStep::Confirm);
        assert_eq!(ItemAim::default().step(&row(5,false),6), ItemStep::Down);
        for want in [4,5,6] {
            assert_eq!(ItemAim::default().step(&row(want,false),want), ItemStep::Confirm);
        }
        let mut aiming_up = ItemAim::default();
        assert_eq!(aiming_up.step(&row(6,false),4), ItemStep::Up);
        assert_eq!(aiming_up.step(&row(5,false),4), ItemStep::Up);
        assert_eq!(aiming_up.step(&row(5,false),4), ItemStep::Wait);
        assert_eq!(aiming_up.step(&row(4,false),4), ItemStep::Confirm);
        assert_eq!(ItemAim::default().step(&row(6,true),6), ItemStep::Skip);
        let mut uncertain=ItemAim::default();
        for _ in 0..4 { assert_eq!(uncertain.step(&Observation::default(),6),ItemStep::Wait); }
        assert_eq!(uncertain.step(&Observation::default(),6),ItemStep::Skip);
    }

    #[test]
    fn item_aim_retries_a_still_visible_row_once_and_does_not_reconfirm_purchase() {
        let row = |n| {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.league_item_directional_row = Some(n);
            o
        };
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::Buying;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut tap = |o: &Observation| s.handle_purchase(MenuScreen::ItemList, o, &cfg);
        assert_eq!(tap(&row(1)), Some(BotAction::DpadDown));
        for _ in 0..4 {
            assert!(matches!(tap(&row(1)), Some(BotAction::Wait(_))));
        }
        assert_eq!(tap(&row(1)), Some(BotAction::DpadDown));
        for n in 2..=5 {
            assert_eq!(tap(&row(n)), Some(BotAction::DpadDown));
        }
        let mut target = row(6);
        target.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(tap(&target), Some(BotAction::Confirm));
        assert!(matches!(tap(&target), Some(BotAction::Wait(_))));
        assert!(matches!(tap(&target), Some(BotAction::Wait(_))));

        let mut held = ItemAim::default();
        assert_eq!(held.step(&row(1), 6), ItemStep::Down);
        for _ in 0..4 { assert_eq!(held.step(&row(1), 6), ItemStep::Wait); }
        assert_eq!(held.step(&row(1), 6), ItemStep::Down);
        for _ in 0..4 { assert_eq!(held.step(&row(1), 6), ItemStep::Wait); }
        assert_eq!(held.step(&row(1), 6), ItemStep::Skip);
    }

    #[test]
    fn release_replay_item_aim_interrupted_scroll_does_not_retry_on_weak_evidence() {
        let mut row = Observation::default();
        row.probes.has_pixels = true;
        row.probes.league_item_directional_row = Some(5);
        for fault in 0..4 {
            let mut aim = ItemAim::default();
            assert_eq!(aim.step(&row, 6), ItemStep::Down);
            for _ in 0..3 { assert_eq!(aim.step(&row, 6), ItemStep::Wait); }
            let mut interrupted = row.clone();
            match fault {
                0 => interrupted.evidence_stale = true,
                1 => interrupted.mostly_black = true,
                2 => interrupted.probes.dialog_panel_on_black = true,
                _ => interrupted.probes.league_item_directional_row = None,
            }
            assert_eq!(aim.step(&interrupted, 6), ItemStep::Wait);
            assert!(matches!(aim.step(&row, 6), ItemStep::Wait | ItemStep::Skip));
            if fault < 2 {
                let mut target = row.clone();
                target.probes.league_item_directional_row = Some(6);
                target.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
                assert_eq!(aim.step(&target, 6), ItemStep::Confirm);
            }
        }
    }

    #[test]
    fn item_aim_recovers_from_overshoot_without_reentry() {
        use crate::probes::LeagueItemFocus;
        let row = |number| {
            let mut frame = Observation::default();
            frame.probes.has_pixels = true;
            frame.probes.league_item_focus = Some(LeagueItemFocus { row: number, in_use: false });
            frame
        };
        let mut aim = ItemAim::default();
        assert_eq!(aim.step(&row(4), 6), ItemStep::Down);
        assert_eq!(aim.step(&row(5), 6), ItemStep::Down);
        // 滚过头到第 7 行：触发一次有界回拉。
        assert_eq!(aim.step(&row(7), 6), ItemStep::Up);
        assert_eq!(aim.step(&row(6), 6), ItemStep::Confirm);

        // 二次滚过头后仍无更近位移：等待 4 拍后有界退出并归因 BoundaryOrNoMove。
        let mut bounded = ItemAim::default();
        assert_eq!(bounded.step(&row(5), 6), ItemStep::Down);
        assert_eq!(bounded.step(&row(7), 6), ItemStep::Up);
        for _ in 0..4 {
            assert_eq!(bounded.step(&row(5), 6), ItemStep::Wait);
        }
        assert_eq!(bounded.step(&row(5), 6), ItemStep::Skip);
        assert_eq!(bounded.skip_reason, Some(ItemSkipReason::BoundaryOrNoMove));
    }

    #[test]
    fn four_x_initial_focus_loss_can_recover_on_the_same_page() {
        use crate::probes::LeagueItemFocus;
        let mut aim = ItemAim::default();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        // Full-frame OCR only read a different row. It must not override a
        // verified local reread of the uniquely highlighted row.
        obs.words.push(v2_vision::Word {
            text: "经验值3x".into(), x: 0.25, y: 0.4, w: 0.15, h: 0.03, score: 0.9,
        });
        for _ in 0..5 {
            assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        }
        assert!(aim.four_x_reacquire_until.is_some());
        obs.probes.league_item_directional_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);

        let mut aim = ItemAim::default();
        obs.probes.league_item_directional_row = None;
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_reread_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: true });
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);
        assert_eq!(aim.skip_reason, Some(ItemSkipReason::InUse));
    }

    #[test]
    fn item_aim_four_x_reacquires_after_scroll_without_blind_input() {
        use crate::probes::LeagueItemFocus;
        let mut aim = ItemAim::default();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.words = vec![v2_vision::Word {
            text: "经验值:4x".into(), x: 0.25, y: 0.40, w: 0.15, h: 0.03, score: 0.9,
        }];
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 4, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);

        obs.probes.league_item_focus = None;
        for _ in 0..6 {
            assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        }
        assert!(aim.four_x_reacquire_until.is_some());

        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 5, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);

        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        obs.evidence_stale = true;
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.evidence_stale = false;
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);

        obs.probes.league_item_focus = None;
        aim.polls = 4;
        aim.four_x_reacquire_until = Some(Instant::now() - Duration::from_millis(1));
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);
        assert_eq!(aim.skip_reason, Some(ItemSkipReason::FocusLost));
    }

    #[test]
    fn item_aim_never_confirms_on_stale_popup_missing_multiplier_or_insufficient_points() {
        use crate::probes::LeagueItemFocus;
        let mut stale = Observation::default();
        stale.evidence_stale = true;
        stale.probes.has_pixels = true;
        stale.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        let mut aim = ItemAim::default();
        for _ in 0..6 {
            assert_eq!(aim.step(&stale, 6), ItemStep::Wait);
        }

        let mut popup = Observation::default();
        popup.probes.has_pixels = true;
        popup.probes.dialog_panel_on_black = true;
        popup.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        let mut pop_aim = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(pop_aim.step(&popup, 6), ItemStep::Wait);
        }
        assert_eq!(pop_aim.step(&popup, 6), ItemStep::Skip);
        assert_eq!(pop_aim.skip_reason, Some(ItemSkipReason::PopupBlocked));

        let mut missing_mult = Observation::default();
        missing_mult.probes.has_pixels = true;
        missing_mult.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        missing_mult.words = vec![
            v2_vision::Word { text: "3×".into(), x: 0.25, y: 0.40, w: 0.05, h: 0.03, score: 0.9 },
            v2_vision::Word { text: "1000".into(), x: 0.72, y: 0.55, w: 0.08, h: 0.03, score: 0.9 },
        ];
        let mut mult_aim = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(mult_aim.step(&missing_mult, 6), ItemStep::Wait);
        }
        assert_eq!(mult_aim.step(&missing_mult, 6), ItemStep::Skip);
        assert_eq!(mult_aim.skip_reason, Some(ItemSkipReason::MultiplierMissing));

        let mut insufficient = Observation::default();
        insufficient.probes.has_pixels = true;
        insufficient.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        insufficient.words = vec![
            v2_vision::Word { text: "积分不足".into(), x: 0.4, y: 0.5, w: 0.2, h: 0.04, score: 0.95 },
        ];
        let mut ins_aim = ItemAim::default();
        assert_eq!(ins_aim.step(&insufficient, 6), ItemStep::Skip);
        assert_eq!(ins_aim.skip_reason, Some(ItemSkipReason::InsufficientPoints));

        let mut lost = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(lost.step(&Observation::default(), 6), ItemStep::Wait);
        }
        assert_eq!(lost.step(&Observation::default(), 6), ItemStep::Skip);
        assert_eq!(lost.skip_reason, Some(ItemSkipReason::FocusLost));
    }

}

#[cfg(test)]
mod exp_panel_tests {
    use super::*;

    fn config() -> AppConfig {
        let mut c = AppConfig::default();
        c.my_league.buy_exp_boost = true;
        c.my_league.exp_boost_level = "4x".into();
        c.my_league.buy_coach_boost = false;
        c.my_league.buy_condition_boost = false;
        c
    }

    fn home(panel: &[&str]) -> Observation {
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        o.probes.league_go_match_focused = true;
        o.replace_words(["前往比赛", "赛程表", "兑换积分", "赛季纪录"].iter()
            .chain(panel).enumerate().map(|(i, label)| crate::Word {
                text: label.to_string(), x: if i < 4 { 0.11 } else { 0.68 },
                y: if i == 0 { 0.23 } else { 0.35 + i as f32 * 0.03 },
                w: 0.06, h: 0.025, score: 0.99,
            }).collect());
        o
    }

    #[test]
    fn release_replay_exp_panel_interrupt_does_not_clear_the_purchase_check() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let challenge = home(&["挑战"]);
        let check = |s: &mut MyLeagueScenario, o: &Observation| s.handle_purchase(MenuScreen::LeaguePage, o, &cfg);
        assert_eq!(check(&mut s, &challenge), Some(BotAction::RsFlickRight));
        s.clear_dialog_navigation();
        assert_eq!(check(&mut s, &challenge), Some(BotAction::RsFlickRight));
        assert!(matches!(check(&mut s, &challenge), Some(BotAction::Wait(_))));
        assert!(!s.purchase_satisfied && s.wants_fresh_ocr());
        assert_eq!(check(&mut s, &home(&["使用的物品", "经验值:4x"])), Some(BotAction::RsFlickLeft));
        assert!(s.purchase_satisfied);
        assert_eq!(check(&mut s, &challenge), None);
        assert_eq!(s.pre_match_status(&cfg), Some("已核实经验加成达到目标"));
        s.on_match_started();
        assert_eq!(s.pre_match_status(&cfg), None);
    }

    #[test]
    fn release_replay_exp_panel_missing_label_never_immediately_launches() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let o = home(&[]);
        assert!(matches!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(_))));
        assert!(!s.purchase_satisfied);
        assert!(s.wants_fresh_ocr());
        for _ in 0..2 {
            assert!(matches!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(_))));
        }
        assert!(s.phase == PurchasePhase::GoingPoints && s.pending_target.is_none());
    }

    #[test]
    fn release_replay_late_ok_during_panel_switch_requires_new_home_evidence() {
        let cfg = config();
        let mut s = MyLeagueScenario::new();
        let challenge = home(&["挑战"]);
        assert_eq!(s.step(&challenge, &cfg), BotAction::RsFlickRight);
        let mut overlay = home(&["使用的物品", "经验值:4x"]);
        overlay.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.91,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &overlay, &cfg), Some(BotAction::Wait(200)));
        assert!(!s.purchase_satisfied);
        assert_eq!(s.step(&challenge, &cfg), BotAction::RsFlickRight);
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &home(&["使用的物品","经验值:3x"]), &cfg),
            Some(BotAction::Wait(1200)));
        assert!(s.phase == PurchasePhase::GoingPoints);
    }

    #[test]
    fn exp_panel_bounded_fallback_and_match_reset() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let o = home(&["挑战"]);
        let check = |s: &mut MyLeagueScenario| s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg);
        for _ in 0..2 {
            assert_eq!(check(&mut s), Some(BotAction::RsFlickRight));
            assert!(matches!(check(&mut s), Some(BotAction::Wait(_))));
            s.panel.pending_since = Some(Instant::now() - Duration::from_secs(1));
        }
        assert!(matches!(check(&mut s), Some(BotAction::Wait(_))));
        assert!(s.phase == PurchasePhase::GoingPoints && !s.purchase_satisfied);
        s.phase = PurchasePhase::Returning;
        assert_eq!(check(&mut s), Some(BotAction::Wait(600)));
        assert_eq!(check(&mut s), Some(BotAction::RsFlickLeft));
        assert_eq!(check(&mut s), None);
        s.on_match_ended(&cfg);
        assert_eq!(check(&mut s), Some(BotAction::RsFlickRight));
    }

    #[test]
    fn exp_panel_lower_boost_needs_shop_but_stale_frames_cannot_authorize_it() {
        let cfg = config();
        for label in ["经验值:2x", "经验值:3x", "无"] {
            let mut s = MyLeagueScenario::new();
            let mut o = home(&["使用的物品", label]);
            o.evidence_stale = true;
            assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(200)));
            assert!(s.phase == PurchasePhase::Idle && !s.purchase_satisfied);
            o.evidence_stale = false;
            assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(1200)));
            assert!(s.phase == PurchasePhase::GoingPoints && s.pending_target.is_none());
        }
    }
}
