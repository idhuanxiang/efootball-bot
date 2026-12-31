//! 种马球员购买 / 培训场景（`intlstudbuy` / `intlstudtrain`）。
//!
//! 对应 C# `Scenarios/Stud/StudTrainingScenario.cs`（薄壳）+
//! `StudFlowController.cs`（状态机）+ `StudTrainingBrain.cs`（判定），
//! 参考基线 main v1.2.3。两个场景共用一个状态机，`training` 开关区分：
//!
//! ```text
//! 购买：主菜单 → 合约 → 普通球员 → X 排序（价格·升序）→ 选第 1 张（门将）/
//!       第 2 张（非门将）→ 签下 → 付款确认上移 + A → 获得弹窗 A → 详情 A
//!       → 回列表重复，直到买够配置数量后停止。
//! 培训：主菜单 → 我的球队 → 球员 → X 动作 → 筛选（最佳位置除 GK 外 12 类、
//!       培育→未完成培育、球员评价→最后一档）→ 完成 → 逐名球员 → X 球员动作
//!       → 技巧训练 → 确认当前空槽为蓝色加号 → 随机道具 → 执行训练课
//!       → 记录结果大字 → B/B 回列表，循环到设定数量。
//! ```
//!
//! 移植口径与缺口：
//! - 界面分类用 [`classify_stud`]（`StudTrainingBrain.Classify` 的 OCR
//!   移植；子页高亮行、技能槽蓝像素、排序箭头像素探针未移植，
//!   其中排序箭头与技能空槽有 YOLO 分支可替：
//!   排序箭头用 `sort_arrow_up/down`（类别 7/8）检出，技能空槽用
//!   `skill_slot_empty`（类别 6）检出；读不出时按 C# 原样保守处理）；
//! - 培育子页「未完成培育」选中行读取（`SelectedRightRowText`，白底行
//!   亮度探针）未移植：本移植归顶后逐行下移，帧里出现「未完成培育」
//!   即按 A（固定步数假设，需实机验证，见 `TrainTrainingSelect` 注释）；
//! - 主菜单、合约和我的球队用当前帧的卡片焦点与标题定位，移焦后重新核对；
//! - 流程总时长（1500s）、同屏停滞（90s）、无进展（90s）三档熔断按 C# 轮数
//!   折墙钟保留（B11：旧 tick 口径排空拍不计、比 C# 松 2~5 倍）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use v2_core::AppConfig;

use crate::home_guide::ReturnToHomeGuide;
use crate::post_match::PostMatchActivityController;
use crate::scenarios::{cx, cy, norm, word_contains, Seq};
use crate::{BotAction, Observation, Scenario};
use crate::scenario::StudDelivery;
mod journal;
mod other_module_nav;
pub(crate) use other_module_nav::verified_weekly_events_back;
pub use journal::{reconcile_guard, discard_reconciled_guard, acknowledge_completed_guard, guard_summary, StudGuardSummary};
use journal::Pending;

/// 种马流程涉及的界面（C# `StudScreen`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudScreen {
    /// 认不出。
    Unknown,
    /// 游戏主菜单。
    MainMenu,
    /// 合约首页。
    ContractHome,
    /// 合约 → 普通球员列表。
    ContractPlayerList,
    /// 普通球员列表的「排序」弹窗。
    SortPopup,
    /// 普通球员商品详情。
    ContractDetail,
    /// 付款确认弹窗。
    PaymentConfirm,
    /// 获得球员弹窗。
    AcquiredPopup,
    /// 签下完成后的商品详情。
    PostAcquireDetail,
    /// 我的球队首页。
    MyTeamHome,
    /// 全部球员列表。
    SquadList,
    /// 全部球员的「动作」侧栏。
    ActionMenu,
    /// 筛选页。
    Filter,
    /// 最佳位置子页。
    PositionFilter,
    /// 培育子页。
    TrainingFilter,
    /// 球员评价子页。
    RatingFilter,
    /// 培训球员详情。
    TrainingPlayerDetail,
    /// 球员动作侧栏。
    PlayerActions,
    /// 技巧训练页。
    SkillTraining,
    /// 选择要使用的物品弹窗。
    SkillItemSelect,
    /// 执行训练课确认弹窗。
    SkillConfirm,
    /// 训练结果弹窗。
    SkillResult,
}

/// 筛选页底部「B 返回 / 完成」按钮（C# `HasFilterDoneButton`：
/// 词尾是「完成」且 y>0.85；「未完成培育」不算）。
fn has_filter_done_button(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cy(w) > 0.85 && norm(&w.text).ends_with("完成"))
}

/// Player details share two footer controls. A signed-player detail has a blue
/// right A control, whereas an owned player has a left B return. Tiny can split
/// "下一步" into "下-" and "步"; only accept this in the purchased-player layout.
pub(crate) fn verified_post_acquire_footer(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || !obs.probes.blue_advance_button || obs.probes.dialog_panel_on_black
        || obs.contains_joined("商品详情") || obs.contains_joined("付款确认")
        || obs.contains_joined("取消")
        || obs.popup_buttons.iter().any(|b| (0.24..0.83).contains(&b.center_y))
    { return false; }
    let footer = |label: &str, x0: f32, x1: f32| obs.words.iter().any(|w|
        cy(w) > 0.86 && (x0..x1).contains(&cx(w)) && norm(&w.text).contains(label));
    if !footer("球员动作", 0.22, 0.50) || !footer("切换显示", 0.50, 0.77)
        || footer("返回", 0.0, 0.22)
        || !obs.contains_joined("能力点") || !obs.contains_joined("卡牌类型")
    { return false; }
    let split_next = footer("下", 0.78, 0.99) && footer("步", 0.78, 0.99);
    let confirm_box = obs.detects.iter().any(|d| d.c == 2 && d.s >= 0.45
        && (0.78..0.99).contains(&(d.x + d.w * 0.5))
        && d.y + d.h * 0.5 > 0.86);
    split_next || confirm_box
}

/// The public acquisition fixture explicitly directs the player to the owned
/// squad. A generic "获得" notification with OK is not a signing receipt.
fn verified_player_receipt(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
        && obs.contains_joined("获得") && obs.contains_joined("OK")
        && obs.contains_joined("我的球队") && obs.contains_joined("查看新球员")
        && !obs.contains_joined("获得的活动积分")
}

/// Actual failure dialog on the skill-item chooser. Never confuse the
/// dimmed chooser behind this foreground notice with a successful result.
fn skill_card_shortage(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black
        && obs.contains_joined("技巧训练") && obs.contains_joined("选择要使用的物品")
        && obs.contains_joined("无法执行动作") && obs.contains_joined("物品不足")
        && obs.contains_joined("OK")
}

/// Two independent counters in the upper-right inventory strip. The right
/// counter belongs to random skill tokens. A missing or ambiguous read is
/// not zero; never substitute the more expensive left-hand item.
fn random_skill_stock(obs: &Observation) -> Option<u32> {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || !obs.contains_joined("技巧训练") { return None; }
    let counter = |x0: f32, x1: f32| {
        let mut values = obs.words.iter().filter(|w| {
            (0.035..0.15).contains(&cy(w)) && (x0..x1).contains(&cx(w))
                && w.score.is_finite() && w.score >= 0.70
        }).filter_map(|w| {
            let t = w.text.trim();
            (!t.is_empty() && t.chars().all(|c| c.is_ascii_digit()))
                .then(|| t.parse::<u32>().ok()).flatten()
        });
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    counter(0.58, 0.66)?;
    counter(0.72, 0.80)
}

/// A verified shortage is a stop-only decision, not a generic modal.
pub(crate) fn training_inventory_exhausted(obs: &Observation) -> bool {
    skill_card_shortage(obs)
        || (matches!(classify_stud(obs), StudScreen::SkillTraining | StudScreen::SkillItemSelect)
            && random_skill_stock(obs) == Some(0))
}

/// Owned-player list, including a filtered list whose small capacity header
/// was not read by Tiny. Require independent title, all three bottom controls
/// and actual card geometry; never infer the list from card detections alone.
fn verified_training_squad_list(obs: &Observation) -> bool {
    if !Seq::current_menu(obs) || !obs.probes.has_pixels
        || obs.contains_joined("选择视图") || obs.contains_joined("取消")
        || obs.contains_joined("普通球员") || obs.contains_joined("商品详情")
        || obs.contains_joined("技巧训练") || has_filter_done_button(obs)
        || obs.popup_buttons.iter().any(|b| (0.24..0.83).contains(&b.center_y))
    { return false; }
    let label = |text: &str, x0: f32, x1: f32, y0: f32, y1: f32| {
        obs.words.iter().any(|w| (x0..x1).contains(&cx(w)) && (y0..y1).contains(&cy(w))
            && norm(&w.text) == text)
    };
    let title = label("球员", 0.0, 0.20, 0.02, 0.18);
    let footer = label("返回", 0.0, 0.22, 0.86, 1.0)
        && label("动作", 0.22, 0.50, 0.86, 1.0)
        && label("切换显示", 0.50, 0.77, 0.86, 1.0);
    let card = obs.detects.iter().any(|d| d.c == 0 && d.s >= 0.45
        && ((0.06..0.22).contains(&d.x) || (0.49..0.63).contains(&d.x))
        && (0.16..0.86).contains(&d.y)
        && (0.05..0.16).contains(&d.w) && (0.05..0.18).contains(&d.h));
    title && footer && card
}

/// Training-specific recovery evidence. Keep the purchase classifier intact.
pub(crate) fn classify_training_stud(obs: &Observation) -> StudScreen {
    let screen = classify_stud(obs);
    if screen == StudScreen::Unknown && verified_training_squad_list(obs) {
        StudScreen::SquadList
    } else if screen == StudScreen::TrainingPlayerDetail && obs.probes.has_pixels
        && !(obs.contains_joined("能力点") || obs.contains_joined("卡牌类型")
            || obs.contains_joined("进攻技能") || obs.contains_joined("防守技能"))
    {
        // During the return animation the footer remains on screen after the
        // player body disappears. It is not evidence for a second B or X.
        StudScreen::Unknown
    } else {
        screen
    }
}

/// Verified training menus, separate from spend/confirmation/result dialogs.
pub(crate) fn owns_training_menu(obs: &Observation) -> bool {
    if training_inventory_exhausted(obs) { return true; }
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || obs.popup_buttons.iter().any(|b| b.is_confirm && b.label != "完成" && (0.24..=0.96).contains(&b.center_y))
    {
        return false;
    }
    match classify_training_stud(obs) {
        StudScreen::SquadList => verified_training_squad_list(obs)
            || (obs.probes.has_pixels && obs.contains_joined("储备球员") && obs.contains_joined("数量")),
        StudScreen::ActionMenu => obs.probes.has_pixels
            && obs.words.iter().any(|w| (0.51..0.77).contains(&cx(w))
                && (0.02..0.16).contains(&cy(w)) && norm(&w.text) == "动作")
            && obs.words.iter().any(|w| (0.53..0.78).contains(&cx(w))
                && (0.16..0.41).contains(&cy(w)) && norm(&w.text) == "选择视图"),
        StudScreen::PlayerActions => obs.probes.stud_player_actions_panel
            || (obs.words.iter().any(|w| {
                (0.53..0.72).contains(&w.x) && w.y < 0.22 && norm(&w.text) == "球员动作"
            }) && obs.words.iter().any(|w| {
                (0.53..0.72).contains(&w.x) && (0.24..0.52).contains(&w.y) && norm(&w.text) == "技巧训练"
            })),
        StudScreen::Filter => obs.probes.stud_filter_focus_y.is_some()
            || (obs.probes.has_pixels && has_filter_done_button(obs)
                && obs.contains_joined("筛选") && obs.contains_joined("俱乐部球队")),
        StudScreen::TrainingPlayerDetail => obs.probes.has_pixels
            && obs.words.iter().any(|w| cy(w) > 0.86 && cx(w) < 0.22 && norm(&w.text).contains("返回"))
            && obs.words.iter().any(|w| cy(w) > 0.86 && (0.22..0.50).contains(&cx(w))
                && norm(&w.text).contains("球员动作")),
        StudScreen::PositionFilter | StudScreen::TrainingFilter | StudScreen::RatingFilter
        | StudScreen::SkillTraining => obs.probes.has_pixels,
        _ => false,
    }
}

/// Only the large, primary position badge of this exact player detail is
/// authority for the category. Small card ratings, statistics and names
/// can contain other position-like strings.
pub(crate) fn contract_player_is_gk(obs: &Observation) -> Option<bool> {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || classify_stud(obs) != StudScreen::ContractDetail { return None; }
    let mut positions = obs.words.iter().filter_map(|w| {
        if !(0.30..0.37).contains(&cx(w)) || !(0.19..0.26).contains(&cy(w))
            || !w.score.is_finite() || w.score < 0.80 { return None; }
        match w.text.trim().to_ascii_uppercase().as_str() {
            "GK" => Some(true),
            "CF" | "SS" | "LWF" | "RWF" | "AMF" | "LMF" | "RMF" | "CMF"
            | "DMF" | "LB" | "RB" | "CB" => Some(false),
            _ => None,
        }
    });
    let first = positions.next()?;
    positions.next().is_none().then_some(first)
}

/// Check whether the standard-player list already starts with two verified
/// free (0 GP) target cards: Row 1 GK (`Gedeon Verlaine` or `GK` badge) and
/// Row 2 Outfield (`Raquel Lombardi` or non-GK position badge).
/// Any non-zero digit in the price column or position contradiction vetoes skipping.
pub(crate) fn contract_list_already_free_sorted(obs: &Observation) -> bool {
    const OUTFIELD_POSITIONS: [&str; 12] = [
        "CF", "SS", "LWF", "RWF", "AMF", "LMF", "RMF", "CMF", "DMF", "LB", "RB", "CB",
    ];
    if obs.evidence_stale
        || obs.mostly_black
        || !obs.probes.has_pixels
        || obs.probes.dialog_panel_on_black
        || obs.probes.corner_loading_verified
        || classify_stud(obs) != StudScreen::ContractPlayerList
    {
        return false;
    }
    let mut row1_zero = false;
    let mut row2_zero = false;
    let mut row1_gk = false;
    let mut row1_outfield = false;
    let mut row1_known_gk = false;
    let mut row2_outfield = false;
    let mut row2_gk = false;
    let mut row2_known_outfield = false;
    for w in &obs.words {
        let x = cx(w);
        let y = obs.probes.client_y(cy(w));
        let raw = w.text.trim();
        if (0.72..=0.86).contains(&x) && (0.20..=0.51).contains(&y) {
            if raw.chars().any(|c| matches!(c, '1'..='9')) {
                return false;
            }
            if !w.score.is_finite() || w.score < 0.80 {
                continue;
            }
            let cleaned = raw
                .trim_start_matches(['G', 'g', '©', 'Ⓒ', '(', ')', ' '])
                .trim();
            if cleaned == "0" {
                if (0.21..=0.33).contains(&y) {
                    row1_zero = true;
                } else if (0.37..=0.50).contains(&y) {
                    row2_zero = true;
                }
            }
            continue;
        }
        if !w.score.is_finite() || w.score < 0.75 {
            continue;
        }
        if (0.13..=0.22).contains(&x) && (0.20..=0.51).contains(&y) {
            let pos = raw
                .to_ascii_uppercase()
                .trim_start_matches(|c: char| c.is_ascii_digit() || c.is_whitespace())
                .trim()
                .to_string();
            let is_gk = pos == "GK";
            let is_outfield = OUTFIELD_POSITIONS.contains(&pos.as_str());
            if (0.20..=0.34).contains(&y) {
                row1_gk |= is_gk;
                row1_outfield |= is_outfield;
            } else if (0.36..=0.51).contains(&y) {
                row2_gk |= is_gk;
                row2_outfield |= is_outfield;
            }
        } else if (0.22..=0.55).contains(&x) {
            let lower = raw.to_ascii_lowercase();
            if (0.20..=0.33).contains(&y)
                && (lower.contains("gedeon") || lower.contains("verlaine"))
            {
                row1_known_gk = true;
            } else if (0.36..=0.50).contains(&y)
                && (lower.contains("raquel") || lower.contains("lombardi"))
            {
                row2_known_outfield = true;
            }
        }
    }
    row1_zero
        && (row1_gk || row1_known_gk)
        && !row1_outfield
        && row2_zero
        && (row2_outfield || row2_known_outfield)
        && !row2_gk
}

/// Verified non-payment buy navigation menus (`ContractPlayerList`, `ContractHome`, `SortPopup`).
/// Never claims `PaymentConfirm`, `AcquiredPopup`, `PostAcquire`, or `ContractDetail`.
pub(crate) fn owns_buy_menu(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || obs.popup_buttons.iter().any(|b| b.is_confirm && b.label != "完成" && (0.24..=0.96).contains(&b.center_y))
    {
        return false;
    }
    matches!(
        classify_stud(obs),
        StudScreen::ContractPlayerList | StudScreen::ContractHome | StudScreen::SortPopup
    )
}

/// Human-readable Chinese label for stud screens, so engine logs, live status,
/// and navigation telemetry report the actual stud page instead of falling back
/// to generic labels like `"联赛主页"` or `"联赛说明页"`.
pub(crate) fn describe_stud_screen(mode: &str, obs: &Observation) -> Option<&'static str> {
    if !matches!(mode, "intlstud" | "intlstudbuy" | "intlstudtrain") {
        return None;
    }
    if obs.evidence_stale || obs.mostly_black {
        return None;
    }
    let screen = if mode == "intlstudbuy" {
        classify_stud(obs)
    } else {
        classify_training_stud(obs)
    };
    Some(match screen {
        StudScreen::Unknown => return None,
        StudScreen::MainMenu => "技巧工坊·主菜单",
        StudScreen::ContractHome => "技巧工坊·合约首页",
        StudScreen::ContractPlayerList => "技巧工坊·标准球员列表",
        StudScreen::SortPopup => "技巧工坊·排序弹窗",
        StudScreen::ContractDetail => "技巧工坊·商品详情",
        StudScreen::PaymentConfirm => "技巧工坊·付款确认",
        StudScreen::AcquiredPopup => "技巧工坊·获得球员",
        StudScreen::PostAcquireDetail => "技巧工坊·签下详情",
        StudScreen::MyTeamHome => "技巧工坊·我的球队",
        StudScreen::SquadList => "技巧工坊·球员列表",
        StudScreen::ActionMenu => "技巧工坊·动作菜单",
        StudScreen::Filter => "技巧工坊·筛选页",
        StudScreen::PositionFilter => "技巧工坊·位置筛选",
        StudScreen::TrainingFilter => "技巧工坊·培育筛选",
        StudScreen::RatingFilter => "技巧工坊·评价筛选",
        StudScreen::TrainingPlayerDetail => "技巧工坊·球员详情",
        StudScreen::PlayerActions => "技巧工坊·球员动作",
        StudScreen::SkillTraining => "技巧工坊·技巧训练",
        StudScreen::SkillItemSelect => "技巧工坊·选择技能卡",
        StudScreen::SkillConfirm => "技巧工坊·训练确认",
        StudScreen::SkillResult => "技巧工坊·训练结果",
    })
}

/// Estimate vertical spacing between adjacent rows in the filter list.
fn filter_row_step(obs: &Observation) -> f32 {
    let mut ys: Vec<f32> = obs
        .words
        .iter()
        .filter(|w| (0.19..0.49).contains(&w.x) && (0.15..0.88).contains(&cy(w)))
        .map(cy)
        .collect();
    ys.sort_by(f32::total_cmp);
    let mut rows: Vec<f32> = Vec::new();
    for y in ys {
        if rows.last().is_none_or(|&prev| y - prev > 0.025) {
            rows.push(y);
        }
    }
    let mut gaps: Vec<f32> = rows
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|gap| (0.050..=0.085).contains(gap))
        .collect();
    if gaps.is_empty() {
        0.0667
    } else {
        gaps.sort_by(f32::total_cmp);
        gaps[gaps.len() / 2]
    }
}

const FILTER_ROWS: [&str; 11] = [
    "俱乐部球队",
    "类别",
    "国家/地区",
    "最佳位置",
    "卡牌类型",
    "加成类型",
    "实时更新评价",
    "球员技巧",
    "比赛风格",
    "培育",
    "球员评价",
];

fn filter_canonical_index(text: &str) -> Option<usize> {
    let n = norm(text);
    FILTER_ROWS.iter().position(|&row| row == n)
}

fn filter_focused_canonical_index(obs: &Observation, focus: f32) -> Option<usize> {
    let visible: Vec<(usize, f32)> = obs
        .words
        .iter()
        .filter_map(|w| {
            let y = cy(w);
            if !(0.19..0.49).contains(&w.x) || !(0.15..0.88).contains(&y) {
                return None;
            }
            Some((filter_canonical_index(&w.text)?, y))
        })
        .collect();

    // Priority 1: direct OCR match on the currently highlighted row.
    let mut direct: Option<usize> = None;
    for &(idx, y) in &visible {
        if (y - focus).abs() <= 0.023 {
            match direct {
                None => direct = Some(idx),
                Some(prev) if prev == idx => {}
                Some(_) => return None,
            }
        }
    }
    if direct.is_some() {
        return direct;
    }

    // Priority 2: consensus of >= 2 distinct visible canonical rows.
    let step = filter_row_step(obs);
    let mut sources: Vec<usize> = Vec::new();
    let mut consensus: Option<isize> = None;
    for &(idx, y) in &visible {
        let delta_f = (focus - y) / step;
        let delta = delta_f.round();
        if (delta_f - delta).abs() > 0.30 {
            continue;
        }
        let est = idx as isize + delta as isize;
        if !(0..FILTER_ROWS.len() as isize).contains(&est) {
            continue;
        }
        match consensus {
            None => consensus = Some(est),
            Some(prev) if prev == est => {}
            Some(_) => return None,
        }
        if !sources.contains(&idx) {
            sources.push(idx);
        }
    }
    if sources.len() >= 2 {
        consensus.map(|est| est as usize)
    } else {
        None
    }
}

/// Plan a verified move (direction + step count) or A only when highlighted.
/// Multi-step moves never enqueue Confirm; the next fresh OCR frame must verify
/// that the highlight landed on the target row before pressing A.
fn filter_focus_plan(obs: &Observation, label: &str) -> Option<(BotAction, usize)> {
    if obs.evidence_stale || obs.mostly_black { return None; }
    let focus = obs.probes.stud_filter_focus_y?;
    let mut matches = obs.words.iter().filter(|w| {
        let wide_filter = (0.19..0.49).contains(&w.x) && (0.15..0.88).contains(&cy(w));
        let done_button = (0.34..0.66).contains(&(w.x + w.w * 0.5)) && cy(w) > 0.88;
        norm(&w.text) == label && if label == "完成" { done_button } else { wide_filter }
    });
    if let Some(target_word) = matches.next() {
        if matches.next().is_some() { return None; }
        let y = cy(target_word);
        if (y - focus).abs() <= 0.023 {
            return Some((BotAction::Confirm, 1));
        }
        let dir = if y < focus { BotAction::DpadUp } else { BotAction::DpadDown };
        let steps = if label == "完成" || focus > 0.88 {
            1
        } else {
            let step = filter_row_step(obs);
            (((y - focus).abs() / step).round() as usize).clamp(1, 10)
        };
        return Some((dir, steps));
    }

    // Target row is scrolled off-screen or missed by OCR: infer the focused
    // row's canonical index from visible anchors and move in one batch.
    // Never press Confirm without direct OCR evidence of `label`.
    if label == "完成" || focus > 0.88 {
        return None;
    }
    let target_idx = filter_canonical_index(label)?;
    let cur_idx = filter_focused_canonical_index(obs, focus)?;
    if cur_idx == target_idx {
        return None;
    }
    let dir = if target_idx < cur_idx { BotAction::DpadUp } else { BotAction::DpadDown };
    let steps = target_idx.abs_diff(cur_idx).clamp(1, 10);
    Some((dir, steps))
}

/// One verified move (or A only when the intended control is highlighted).
fn filter_focus_action(obs: &Observation, label: &str) -> Option<BotAction> {
    filter_focus_plan(obs, label).map(|(action, _)| action)
}

/// 界面分类（C# `StudTrainingBrain.Classify` 原样移植，判定顺序一致）。
#[must_use]
pub fn classify_stud(obs: &Observation) -> StudScreen {
    // 盖层/弹窗优先，避免背景词把当前页判错。
    if obs.contains_joined("付款确认") {
        return StudScreen::PaymentConfirm;
    }
    // An activity-points receipt also says "获得" and "OK", but is not
    // a player acquisition. Never decrement a purchase quota for it.
    if obs.contains_joined("获得的活动积分") && obs.contains_joined("OK") {
        return StudScreen::Unknown;
    }
    if obs.contains_joined("获得")
        && obs.contains_joined("OK")
        && !obs.contains_any(&["奖励", "经验值", "使用物品", "活动积分", "收件箱"])
    {
        return StudScreen::AcquiredPopup;
    }
    if is_skill_result(obs) {
        return StudScreen::SkillResult;
    }
    if obs.contains_joined("选择要使用的物品") {
        return StudScreen::SkillItemSelect;
    }
    if obs.contains_joined("执行训练课") {
        return StudScreen::SkillConfirm;
    }
    if obs.contains_joined("技巧训练")
        && obs.contains_joined("附加技巧")
        && (obs.contains_joined("技巧列表") || obs.contains_joined("关闭"))
    {
        return StudScreen::SkillTraining;
    }
    if obs.probes.stud_player_actions_panel || (obs.contains_joined("球员动作")
        && obs.contains_joined("技巧训练")
        && obs.contains_joined("取消"))
    {
        return StudScreen::PlayerActions;
    }
    if verified_post_acquire_footer(obs) {
        return StudScreen::PostAcquireDetail;
    }
    if obs.contains_joined("球员动作")
        && obs.contains_joined("切换显示")
        && !obs.contains_joined("下一步")
        && !obs.contains_joined("商品详情")
        && !obs.contains_joined("技巧训练")
        && !obs.contains_joined("取消")
    {
        return StudScreen::TrainingPlayerDetail;
    }
    if obs.contains_joined("排序") && obs.contains_joined("价格") && obs.contains_joined("取消")
    {
        return StudScreen::SortPopup;
    }
    // 子页标题优先于背景行：球员评价子页背景也印着「最佳位置」。
    if is_training_filter(obs) {
        return StudScreen::TrainingFilter;
    }
    if !has_filter_done_button(obs) {
        if has_filter_subpage_header(obs, "球员评价") && !obs.contains_joined("价格") {
            return StudScreen::RatingFilter;
        }
        if has_filter_subpage_header(obs, "最佳位置")
            && obs.contains_joined("搜索将基于任一选定的筛选条件")
        {
            return StudScreen::PositionFilter;
        }
    }
    if is_rating_filter(obs) {
        return StudScreen::RatingFilter;
    }
    if obs.contains_joined("最佳位置") && obs.contains_joined("搜索将基于任一选定的筛选条件")
    {
        return StudScreen::PositionFilter;
    }
    if obs.contains_joined("选择视图") && obs.contains_joined("筛选") && obs.contains_joined("取消")
    {
        return StudScreen::ActionMenu;
    }
    if obs.contains_joined("下一步")
        && obs.contains_joined("球员动作")
        && obs.contains_joined("切换显示")
        && !obs.contains_joined("商品详情")
        && !obs.contains_any(&["取消", "购买", "消耗", "付款"])
    {
        return StudScreen::PostAcquireDetail;
    }
    if obs.contains_joined("商品详情") && obs.contains_joined("签下") {
        return StudScreen::ContractDetail;
    }
    if obs.contains_joined("储备球员") && obs.contains_joined("数量") {
        return StudScreen::SquadList;
    }
    if has_filter_done_button(obs)
        && (obs.contains_joined("球员筛选") || obs.contains_joined("俱乐部球队"))
    {
        return StudScreen::Filter;
    }
    if obs.contains_joined("普通球员") && obs.contains_joined("排序") && obs.contains_joined("筛选")
    {
        return StudScreen::ContractPlayerList;
    }
    if obs.probes.stud_submenu_focus_x.is_some() && obs.probes.stud_submenu_focus_y.is_some()
        && !obs.evidence_stale && !obs.mostly_black && !obs.probes.dialog_panel_on_black {
        let title = |label: &str| obs.words.iter().any(|w|
            cx(w) < 0.29 && (0.04..=0.17).contains(&obs.probes.client_y(cy(w)))
                && crate::ocr_norm::normalize_text(&w.text) == label);
        if title("合约") { return StudScreen::ContractHome; }
        if title("我的球队") { return StudScreen::MyTeamHome; }
    }
    if obs.contains_joined("我的球队") && obs.contains_joined("比赛计划") {
        return StudScreen::MyTeamHome;
    }
    if obs.contains_joined("合约")
        && (obs.contains_joined("特殊球员名单") || obs.contains_joined("可自定义物品"))
    {
        return StudScreen::ContractHome;
    }
    if obs.contains_joined("游戏主菜单")
        && obs.contains_joined("合约")
        && obs.contains_joined("我的球队")
    {
        return StudScreen::MainMenu;
    }
    StudScreen::Unknown
}

/// 培育子页（C# `IsTrainingFilter`）。
#[must_use]
pub fn is_training_filter(obs: &Observation) -> bool {
    !has_filter_done_button(obs)
        && obs.contains_joined("培育")
        && (obs.contains_joined("未完成培育") || obs.contains_joined("已完成培育"))
}

/// 球员评价子页（C# `IsRatingFilter`）。
#[must_use]
pub fn is_rating_filter(obs: &Observation) -> bool {
    obs.contains_joined("球员评价") && !has_filter_done_button(obs) && !obs.contains_joined("价格")
}

fn has_filter_subpage_header(obs: &Observation, title: &str) -> bool {
    obs.words.iter().any(|w| {
        cx(w) >= 0.34 && obs.probes.client_y(cy(w)) <= 0.28 && norm(&w.text) == title
    })
}

/// 训练结果弹窗（C# `IsSkillResult`）。
#[must_use]
pub fn is_skill_result(obs: &Observation) -> bool {
    obs.contains_joined("OK")
        && !obs.contains_joined("获得")
        && !obs.contains_any(&["无法执行动作", "物品不足", "发生错误", "连接失败", "使用物品", "经验值"])
        && (obs.contains_joined("技巧列表")
            || obs.contains_joined("技巧训练")
            || obs.contains_joined("习得")
            || obs.contains_joined("附加技巧")
            || (obs.contains_joined("使") && obs.contains_joined("能够")))
        && !obs.contains_joined("选择要使用的物品")
        && !obs.contains_joined("执行训练课")
        && !obs.contains_joined("付款确认")
}

// The result panel can hide both background labels after the fade-in.
fn skill_overlay_visible(obs: &Observation) -> bool {
    let centered = |w: &crate::Word| (0.43..=0.57).contains(&(w.x + w.w * 0.5));
    let in_band = |lo, hi, check: fn(&crate::Word) -> bool| {
        obs.words.iter().any(|w| centered(w) && (lo..=hi).contains(&cy(w)) && check(w))
    };
    in_band(0.52, 0.62, |w| w.h >= 0.03 && w.text.chars().count() >= 2)
        && in_band(0.64, 0.74, |w| w.text.contains("使") && w.text.contains("能够"))
        && in_band(0.76, 0.85, |w| w.text.trim().eq_ignore_ascii_case("OK"))
}

fn safe_skill_panel(obs: &Observation) -> bool {
    obs.probes.has_pixels && obs.probes.stud_skill_panel && !obs.evidence_stale && !obs.mostly_black
        && !obs.probes.unlabelled_popup_button
        && !obs.contains_any(&["取消", "付款", "购买", "支付", "覆盖", "解约", "执行训练课",
            "物品不足", "无法执行", "选择要使用", "发生错误", "连接失败", "奖励", "获得"])
        && obs.popup_buttons.len() <= 1
        && obs.popup_buttons.iter().all(|b| b.is_confirm && b.label.eq_ignore_ascii_case("ok"))
}

fn expected_skill_ok(obs: &Observation) -> bool {
    safe_skill_panel(obs)
        && (obs.probes.stud_skill_ok_shape
            || obs.words.iter().any(|w| (0.43..=0.57).contains(&cx(w)) && (0.76..=0.85).contains(&cy(w))
            && w.text.trim().eq_ignore_ascii_case("OK"))
            || (obs.words.iter().any(|w| (0.43..=0.57).contains(&cx(w)) && (0.52..0.62).contains(&cy(w))
                && w.h >= 0.03 && w.text.chars().count() >= 2)
                && obs.words.iter().any(|w| (0.43..=0.57).contains(&cx(w)) && (0.64..0.74).contains(&cy(w))
                    && w.text.chars().count() >= 6)))
}

// Only when the current transaction, green panel and title agree, and the
// normal pass has no usable receipt. Never overwrite another button label.
pub(crate) fn recover_skill_ok(
    obs: &Observation, read: impl FnOnce(crate::match_numbers::Region) -> Option<crate::Word>,
) -> Option<crate::Word> {
    if !safe_skill_panel(obs) || expected_skill_ok(obs) || verified_skill_receipt(obs)
        || !skill_title(obs).is_some_and(|w| (0.43..=0.57).contains(&cx(w))
            && (0.52..0.62).contains(&cy(w)) && w.text.chars().count() >= 2)
        || obs.words.iter().any(|w| (0.34..0.66).contains(&cx(w))
            && (0.76..=0.85).contains(&cy(w)) && !w.text.trim().is_empty())
    { return None; }
    let mut word = read(crate::match_numbers::Region { x0: 0.47, y0: 0.78, x1: 0.53, y1: 0.83 })?;
    if !(0.90..=1.0).contains(&word.score) || !word.text.trim().eq_ignore_ascii_case("OK") {
        return None;
    }
    word.text = "OK".to_owned();
    (word.x, word.y, word.w, word.h) = (0.48, 0.785, 0.04, 0.035);
    Some(word)
}

fn verified_skill_receipt(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
        && is_skill_result(obs)
        && !obs.probes.unlabelled_popup_button
        && obs.popup_buttons.len() <= 1
        && obs.popup_buttons.iter().all(|b| b.is_confirm && b.label.eq_ignore_ascii_case("ok"))
        && !obs.contains_any(&["取消", "购买", "支付", "覆盖", "解约"])
        && (obs.contains_any(&["技巧训练", "技巧列表"]) || skill_overlay_visible(obs))
        && skill_title(obs).is_some()
}

/// 排序箭头方向（11 类 YOLO 已移除 7/8 箭头类别，完全使用确定性像素探针）。
/// `Some(true)` = 朝上（升序），`Some(false)` = 朝下，`None` = 读不出。
#[must_use]
pub fn sort_arrow_up(obs: &Observation) -> Option<bool> {
    obs.probes.swap.sort_arrow_up
}

/// 技巧训练页是否有空槽（11 类 YOLO 已移除 6 空槽类别，完全使用已加固的 5 格像素探针）。
#[must_use]
pub fn has_empty_skill_slot(obs: &Observation) -> bool {
    obs.probes.stud_empty_skill_slot
}

/// 优先取结果卡标题，避免同高度的说明文字被统计为技巧名。
#[must_use]
pub fn read_skill_result_name(obs: &Observation) -> Option<String> {
    skill_title(obs).map(|w| norm(&w.text))
}

fn skill_title(obs: &Observation) -> Option<&crate::Word> {
    obs.words
        .iter()
        .filter(|w| {
            cy(w) > 0.46
                && cy(w) < 0.70
                && w.h >= 0.030
                && !word_contains(w, "OK")
                && !word_contains(w, "技巧列表")
        })
        .max_by(|a, b| {
            let title = |w: &crate::Word| (0.52..0.62).contains(&cy(w)) && (0.4..=0.6).contains(&cx(w));
            title(a).cmp(&title(b)).then(a.h.total_cmp(&b.h)).then(a.w.total_cmp(&b.w))
        })
}

/// 读筛选后列表可见人数（C# `ReadVisiblePlayerCount` 的词级移植：
/// 「数量」头词同行数字 `cur/max`，或末 3/4 位容量切片回退）。
#[must_use]
pub fn read_visible_player_count(obs: &Observation) -> Option<i32> {
    let head = obs
        .words
        .iter()
        .find(|w| word_contains(w, "数量"))
        .or_else(|| obs.words.iter().find(|w| word_contains(w, "储备球员")))?;
    let mut raw = norm(&head.text);
    if !raw.chars().any(|c| c.is_ascii_digit()) {
        if let Some(right) = obs.words.iter().find(|w| {
            (cy(w) - cy(head)).abs() < 0.03
                && cx(w) > cx(head)
                && norm(&w.text).chars().any(|c| c.is_ascii_digit())
        }) {
            raw = norm(&right.text);
        }
    }
    // `cur/max` 斜杠解析。
    if let Some((a, b)) = raw.split_once('/') {
        let cur: String = a.chars().filter(|c| c.is_ascii_digit()).collect();
        let cap: String = b.chars().filter(|c| c.is_ascii_digit()).collect();
        if let (Ok(cur), Ok(cap)) = (cur.parse::<i32>(), cap.parse::<i32>()) {
            if cap >= 10 {
                return Some(cur.clamp(0, cap.max(2000)));
            }
        }
    }
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 5 && digits.ends_with("1000") {
        return digits[..digits.len() - 4]
            .parse::<i32>()
            .ok()
            .map(|v| v.clamp(0, 2000));
    }
    if digits.len() >= 4 && digits.ends_with("900") {
        return digits[..digits.len() - 3]
            .parse::<i32>()
            .ok()
            .map(|v| v.clamp(0, 2000));
    }
    if digits.len() < 4 {
        return None;
    }
    digits[..digits.len() - 3]
        .parse::<i32>()
        .ok()
        .map(|v| v.clamp(0, 2000))
}

/// 流程阶段（C# `StudFlowController.Phase` 原样）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    BuyGoContract,
    BuyGoNormal,
    BuySortOpen,
    BuySortNavigate,
    BuySortConfirm,
    BuySortClose,
    BuyPick,
    BuyDetail,
    BuyPayment,
    BuyAcquired,
    BuyPostAcquire,
    BuyAfterList,
    BuyDone,
    TrainGoMyTeam,
    TrainGoPlayers,
    TrainOpenAction,
    TrainOpenFilter,
    TrainFilterReset,
    TrainFilterPosition,
    TrainPositionSelect,
    TrainFilterTraining,
    TrainTrainingSelect,
    TrainTrainingConfirm,
    TrainFilterRating,
    TrainRatingSelect,
    TrainFilterComplete,
    TrainApplied,
    TrainPickPlayer,
    TrainPlayerDetail,
    TrainPlayerActions,
    TrainSkillPage,
    TrainSkillItem,
    TrainSkillConfirm,
    TrainSkillResult,
    TrainSkillBackPage,
    TrainSkillBackDetail,
    TrainSkillBackList,
    TrainStopped,
}

/// 流程总时长上限（C# `MaxRounds = 1500` 轮 × 每轮约 1s ≈ 25 分钟；B11：
/// 旧实现按 `1500*5` tick 计，且排空拍不计、单拍墙钟远超 200ms，
/// 熔断比 C# 松 2~5 倍，现按墙钟计）。
pub const MAX_ROUNDS_DURATION: Duration = Duration::from_secs(1500);
/// 同屏停滞上限（C# `MaxStall = 45` 轮，每轮约 1~2s，取 90s 墙钟）。
pub const MAX_STALL_DURATION: Duration = Duration::from_secs(90);
/// 无实质进展上限（C# `MaxNoProgressRounds = 45` 轮，同上取 90s 墙钟）。
pub const MAX_NO_PROGRESS_DURATION: Duration = Duration::from_secs(90);
/// 列表人数未识别时连续跳过无空槽球员上限
///（C# `MaxConsecutiveSkipsWhenCountUnknown = 12`）。
pub const MAX_CONSECUTIVE_SKIPS_WHEN_COUNT_UNKNOWN: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrainingEnd { QuotaMet, ListExhausted, UnverifiedEnd, InsufficientSkillCards }

/// 种马场景（购买 `training=false` / 培训 `training=true` 共用一个状态机）。
pub struct StudScenario {
    /// 当前是否为培训模式（含 `intlstud` 买完切入培训阶段）。
    training: bool,
    /// `intlstud`：买完 0GP 种马后自动切到培训阶段。
    chain_to_train: bool,
    /// 赛后活动任务页状态机（G06：step 开头优先拦截）。
    pm: PostMatchActivityController,
    /// 启动引导（G07：停在别的模块页时 B 收敛回主菜单）。
    guide: ReturnToHomeGuide,
    seq: Seq,
    phase: Phase,
    gk_left: i32,
    outfield_left: i32,
    buying_gk: bool,
    acquired_counted: bool,
    /// One authorized submission awaits positive receipt; never re-submit on an unchanged modal.
    transaction_sent_at: Option<Instant>,
    transaction_review_since: Option<Instant>,
    focus_moves: u8,
    debit_requested: bool,
    debit_delivery: Option<StudDelivery>,
    blocked_presses: u8,
    close_attempts: u8,
    result_identity: (Option<String>, Option<u32>),
    paused_at: Option<Instant>,
    resume_review: bool,
    review_reason: Option<&'static str>,
    skill_summary: String,
    sort_flips: i32,
    sort_price_moves: u8,
    sort_close_frames: u8,
    sort_skipped: bool,
    force_sort: bool,
    wrong_candidates: u8,
    category_review_since: Option<Instant>,
    filter_reset: bool,
    filter_plan_misses: u8,
    training_entry_retries: u8,
    position_started: bool,
    position_index: i32,
    training_seek_started: bool,
    training_seek_steps: i32,
    rating_started: bool,
    rating_moved: bool,
    rating_selected: bool,
    train_remaining: i32,
    train_all: bool,
    training_end: Option<TrainingEnd>,
    trained_runs: i32,
    player_index: i32,
    list_player_count: i32,
    list_count_exact: bool,
    consecutive_skips: i32,
    skill_completed: bool,
    skill_result_recorded: bool,
    skill_overlay_rechecked: bool,
    skill_slot_empty: bool,
    slot_probe_tries: i32,
    skill_results: HashMap<String, i32>,
    /// 流程开始时刻（总时长熔断用，B11：按墙钟计）。
    started_at: Option<Instant>,
    /// 当前界面持续开始的时刻（同屏停滞熔断用）。
    screen_since: Option<Instant>,
    /// 上次有实质进展的时刻（无进展熔断用）。
    last_progress_at: Option<Instant>,
    last_progress_key: (i32, i32, i32, i32, i32, i32),
    last_screen: StudScreen,
    stop_requested: bool,
    aborted: Option<String>,
    cfg_snapshot: Option<(i32, i32, bool, i32, bool)>,
    start_config: Option<(i32, i32, bool, i32, bool)>,
    journal: Option<journal::Binding>,
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<StudScreen>,
    /// 主菜单从顶部页签下移后允许的有界单步下移复核次数（防中间横幅死等 90s）。
    main_menu_down_probes: u8,
    // Armed persists across OCR dropout and conflicting focus until proven navigation progress.
    main_menu_down_armed: bool,
    /// 下移后先等待一帧复核再决定是否继续单步下移（避开动画过渡帧）。
    main_menu_down_settled: bool,
    /// 单次主菜单访问内的横向恢复上限，焦点闪断不能补充次数。
    main_menu_scan_left: u8,
}

impl StudScenario {
    /// 种马购买场景（`intlstudbuy`）。
    #[must_use]
    pub fn buy() -> Self {
        Self::new_with_mode(false, false)
    }

    /// 种马培训场景（`intlstudtrain`）。
    #[must_use]
    pub fn train() -> Self {
        Self::new_with_mode(true, false)
    }

    /// 种马买完自动培训场景（`intlstud`）。
    #[must_use]
    pub fn buy_and_train() -> Self {
        Self::new_with_mode(false, true)
    }

    fn new_with_mode(training: bool, chain_to_train: bool) -> Self {
        Self {
            training,
            chain_to_train,
            pm: PostMatchActivityController::new(),
            guide: ReturnToHomeGuide::new(),
            seq: Seq::new(),
            phase: if training {
                Phase::TrainGoMyTeam
            } else {
                Phase::BuyGoContract
            },
            gk_left: 0,
            outfield_left: 0,
            buying_gk: false,
            acquired_counted: false,
            transaction_sent_at: None,
            transaction_review_since: None,
            focus_moves: 0,
            debit_requested: false,
            debit_delivery: None,
            blocked_presses: 0,
            close_attempts: 0,
            result_identity: (None, None),
            paused_at: None,
            resume_review: false,
            review_reason: None,
            skill_summary: String::new(),
            sort_flips: 0,
            sort_price_moves: 0,
            sort_close_frames: 0,
            sort_skipped: false,
            force_sort: false,
            wrong_candidates: 0,
            category_review_since: None,
            filter_reset: false,
            filter_plan_misses: 0,
            training_entry_retries: 0,
            position_started: false,
            position_index: 0,
            training_seek_started: false,
            training_seek_steps: 0,
            rating_started: false,
            rating_moved: false,
            rating_selected: false,
            train_remaining: 0,
            train_all: false,
            training_end: None,
            trained_runs: 0,
            player_index: 0,
            list_player_count: 0,
            list_count_exact: false,
            consecutive_skips: 0,
            skill_completed: false,
            skill_result_recorded: false,
            skill_overlay_rechecked: false,
            skill_slot_empty: false,
            slot_probe_tries: 0,
            skill_results: HashMap::new(),
            started_at: None,
            screen_since: None,
            last_progress_at: None,
            last_progress_key: (0, 0, 0, 0, 0, 0),
            last_screen: StudScreen::Unknown,
            stop_requested: false,
            aborted: None,
            cfg_snapshot: None,
            start_config: None,
            journal: None,
            seq_screen: None,
            main_menu_down_probes: 0,
            main_menu_down_armed: false,
            main_menu_down_settled: false,
            main_menu_scan_left: 6,
        }
    }

    /// 是否为培训模式（`false` = 购买）。
    #[must_use]
    pub fn is_training(&self) -> bool {
        self.training
    }

    /// 是否应停止挂机（买完/训完/熔断中止）。
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested
    }

    /// 熔断中止原因（`None` = 正常结束或进行中）。
    #[must_use]
    pub fn aborted_reason(&self) -> Option<&str> {
        self.aborted.as_deref()
    }

    /// 停机原因（人话）：熔断带原原因，买完/训完各给一句。
    #[must_use]
    pub fn stop_reason(&self) -> Option<String> {
        if let Some(reason) = self.aborted.as_deref() {
            return Some(format!("熔断中止：{reason}"));
        }
        match self.phase {
            Phase::BuyDone => Some("球员购买任务已完成，自动停止挂机".to_string()),
            Phase::TrainStopped => Some(match self.training_end {
                Some(TrainingEnd::QuotaMet) => format!("已完成 {} 次球员培训，达到设定数量", self.trained_runs),
                Some(TrainingEnd::ListExhausted) => format!("已检查可见筛选列表，完成 {} 次培训，未继续处理其他球员", self.trained_runs),
                Some(TrainingEnd::InsufficientSkillCards) => "技能卡数量不足，已停止本次培训".to_string(),
                _ => format!("未核验筛选列表末尾，完成 {} 次培训后已停止", self.trained_runs),
            }),
            _ => None,
        }
    }

    /// 已买入门将 / 非门将种马剩余数。
    #[must_use]
    pub fn remaining(&self) -> (i32, i32) {
        (self.gk_left, self.outfield_left)
    }

    /// 已完成技巧训练的球员数。
    #[must_use]
    pub fn trained_runs(&self) -> i32 {
        self.trained_runs
    }

    /// 各技巧名的获得次数统计。
    #[must_use]
    pub fn skill_results(&self) -> &HashMap<String, i32> {
        &self.skill_results
    }

    /// 从配置初始化计数（首次 `step` 时执行一次；运行中改配置不重算，
    /// 与 C# 构造时一次性读取一致）。
    fn ensure_cfg(&mut self, cfg: &AppConfig) {
        let key = (
            cfg.stud_training.buy_goalkeeper_count,
            cfg.stud_training.buy_outfield_count,
            cfg.stud_training.train_goalkeepers,
            cfg.stud_training.skill_card_count,
            cfg.stud_training.skill_card_all,
        );
        if self.cfg_snapshot.is_some() {
            return;
        }
        self.cfg_snapshot = Some(key);
        let c = &cfg.stud_training;
        self.gk_left = c.buy_goalkeeper_count.clamp(0, 999);
        self.outfield_left = c.buy_outfield_count.clamp(0, 999);
        self.train_all = c.skill_card_all;
        self.train_remaining = if self.train_all {
            0
        } else {
            c.skill_card_count.clamp(0, 999)
        };
    }

    fn initialize_guard(&mut self, cfg: &AppConfig) -> Result<(), String> {
        if self.start_config.is_some_and(|key| Some(key) != self.cfg_snapshot) {
            return Err("工坊配置在启动审核后发生变化，请重新核对后启动".into());
        }
        let Some(binding) = self.journal.as_mut() else { return Ok(()); };
        if cfg.dry_run {
            if binding.account.is_some() {
                return Err("真实工坊批次中途切换影子模式，请停止后重新启动".into());
            }
            binding.dry_seen = true;
            return Ok(());
        }
        if binding.dry_seen {
            return Err("影子工坊批次不能直接切换实际交易，请停止后重新启动".into());
        }
        if binding.account.is_some() {
            binding.verified_account()?;
            return Ok(());
        }
        let account = binding.verified_account()?;
        let previous = journal::load(&binding.dir, account)?;
        binding.account = Some(account);
        let Some(previous) = previous else { return Ok(()); };
        if previous.pending.is_some() {
            // A previous process' generic receipt has no reliable identity.
            // Human reconciliation is explicit and changes local counters only.
            return Err("上次工坊交易尚未核对，请在停止状态下核对该笔结果后使用工坊恢复入口；不会重复提交".into());
        }
        if previous.mode != self.id() || Some(previous.config) != self.cfg_snapshot {
            return Err("已有不同配置或模式的工坊批次，请明确结束旧批次后再启动".into());
        }
        self.gk_left = previous.gk_left;
        self.outfield_left = previous.outfield_left;
        self.train_remaining = previous.train_remaining;
        self.trained_runs = previous.trained;
        self.training = previous.training;
        self.phase = if self.training { Phase::TrainGoMyTeam } else { Phase::BuyGoContract };
        if previous.completed {
            // This completion is also evidence for an interrupted queue before
            // its next-task checkpoint. Never submit another debit.
            self.stop_requested = true;
            if self.training {
                self.phase = Phase::TrainStopped;
                self.training_end = Some(if self.train_all { TrainingEnd::ListExhausted } else { TrainingEnd::QuotaMet });
            } else {
                self.phase = Phase::BuyDone;
            }
        }
        Ok(())
    }

    fn persist_guard(&self, pending: Option<Pending>) -> Result<(), String> {
        self.persist_guard_state(pending, false)
    }

    fn persist_guard_state(&self, pending: Option<Pending>, completed: bool) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        // Offline replay and dry-run do not write real transaction records.
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        let config = self.cfg_snapshot.ok_or("工坊批次配置未绑定")?;
        let credited = i32::from(self.skill_completed);
        journal::save(&binding.dir, &journal::Record {
            version: 1, account, mode: self.id().into(), config, training: self.training,
            gk_left: self.gk_left, outfield_left: self.outfield_left,
            train_remaining: (self.train_remaining - credited).max(0),
            trained: self.trained_runs + credited, pending, completed,
        })
    }

    fn finish_guard(&self) -> Result<(), String> {
        // A completion marker outlives a process crash or queue checkpoint
        // failure. The host acknowledges only a verified completion.
        self.persist_terminal_guard(true)
    }

    fn persist_terminal_guard(&self, completed: bool) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        if journal::load(&binding.dir, account)?.is_some_and(|record| record.pending.is_some()) {
            return Err("工坊交易结果仍待核对，保留旧记录".into());
        }
        self.persist_guard_state(None, completed)
    }

    fn clear_reconciled_guard(&self) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        journal::discard_reconciled_guard(&binding.dir, account)
    }

    /// 测试/诊断钩子：把熔断计时（流程起点/同屏起点/上次进展）往前拨
    /// `duration`（模拟墙钟流逝；真实运行不调）。
    pub fn fast_forward_clock(&mut self, duration: Duration) {
        if let Some(t) = self.started_at {
            self.started_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.screen_since {
            self.screen_since = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.transaction_review_since {
            self.transaction_review_since = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.transaction_sent_at {
            self.transaction_sent_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.last_progress_at {
            self.last_progress_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
    }

    /// 熔断中止（C# `Abort`）：停止挂机并记录原因。
    fn abort(&mut self, reason: &str) -> BotAction {
        self.aborted = Some(reason.to_string());
        self.stop_requested = true;
        BotAction::Nothing
    }

    /// 下一单：门将优先，买完门将再买非门将（C# `PrepareNextPurchase`）。
    fn prepare_next_purchase(&mut self) -> bool {
        if self.gk_left > 0 {
            self.buying_gk = true;
            return true;
        }
        if self.outfield_left > 0 {
            self.buying_gk = false;
            return true;
        }
        false
    }

    /// 购买全部完成（C# `BuyFinishAsync`）；`intlstud` 模式下无缝切入培训流程。
    fn buy_finish(&mut self) -> BotAction {
        if self.chain_to_train {
            self.training = true;
            self.phase = Phase::TrainGoMyTeam;
            self.player_index = 0;
            self.training_entry_retries = 0;
            self.stop_requested = false;
            self.seq.clear();
            self.seq_screen = None;
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
            self.main_menu_scan_left = 6;
            if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
            return BotAction::Wait(400);
        }
        if let Err(e) = self.finish_guard() { return self.abort(&e); }
        self.phase = Phase::BuyDone;
        self.stop_requested = true;
        BotAction::Nothing
    }

    fn is_other_module_menu(obs: &Observation) -> bool {
        other_module_nav::verified_other_module_back(obs).is_some()
    }

    /// 培训结束（C# `FinishTrainingAsync`）。
    fn finish_training(&mut self, outcome: TrainingEnd) -> BotAction {
        if self.transaction_sent_at.is_none() {
            if outcome == TrainingEnd::InsufficientSkillCards {
                // Out of skill cards means the user has nothing left to run;
                // clear any reconciled ledger so the next launch starts fresh
                // while never discarding an unresolved pending debit.
                if let Err(e) = self.clear_reconciled_guard() { return self.abort(&e); }
            } else {
                // A finite quota with an exhausted list is a partial batch, not
                // completion. Keep confirmed counts across a subsequent restart.
                let completed = outcome == TrainingEnd::QuotaMet
                    || (self.train_all && outcome == TrainingEnd::ListExhausted);
                if let Err(e) = self.persist_terminal_guard(completed) { return self.abort(&e); }
            }
        }
        self.training_end = Some(outcome);
        self.phase = Phase::TrainStopped;
        self.stop_requested = true;
        BotAction::Nothing
    }

    fn invalidate_unsubmitted_selection(&mut self) {
        if self.skill_completed { self.credit_training(); }
        self.clear_dialog_navigation();
        self.main_menu_down_armed = false;
        self.main_menu_down_probes = 0;
        self.main_menu_down_settled = false;
        self.main_menu_scan_left = 6;
        self.seq.clear_main_menu_position();
        self.guide = ReturnToHomeGuide::new();
        self.pm = PostMatchActivityController::new();
        self.phase = if self.training { Phase::TrainGoMyTeam } else { Phase::BuyGoContract };
        self.transaction_review_since = None;
        self.category_review_since = None;
        self.focus_moves = 0;
        self.review_reason = None;
        self.wrong_candidates = 0;
        self.sort_skipped = false;
        self.force_sort = false;
        self.filter_reset = false;
        self.filter_plan_misses = 0;
        self.training_entry_retries = 0;
        self.position_started = false;
        self.position_index = 0;
        self.training_seek_started = false;
        self.training_seek_steps = 0;
        self.rating_started = false;
        self.rating_moved = false;
        self.rating_selected = false;
        self.player_index = 0;
        self.list_player_count = 0;
        self.list_count_exact = false;
        self.consecutive_skips = 0;
        self.skill_result_recorded = false;
        self.skill_overlay_rechecked = false;
        self.skill_slot_empty = false;
        self.slot_probe_tries = 0;
    }

    fn wait(&self) -> BotAction {
        BotAction::Wait(900)
    }

    fn begin_card(&mut self) {
        // A pending debit must be reconciled before we can ever pick another card.
        debug_assert!(self.transaction_sent_at.is_none());
        self.transaction_review_since = None;
        self.focus_moves = 0;
        self.debit_requested = false;
        self.debit_delivery = None;
        self.blocked_presses = 0;
        self.close_attempts = 0;
        self.result_identity = (None, None);
        self.review_reason = None;
    }

    fn review_problem(&self, obs: &Observation) -> &'static str {
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            "等待加载完成后的新画面"
        } else if !obs.contains_joined(if self.training { "执行训练课" } else { "付款确认" }) {
            "等待确认窗口加载"
        } else if obs.probes.stud_transaction_focus == Some(false) && self.focus_moves >= 3 {
            "上移三次后仍停在取消，等待焦点变化"
        } else if obs.probes.stud_transaction_focus == Some(false) {
            "焦点仍在取消"
        } else if !self.training && (obs.probes.stud_amount_review == Some("nonzero")
            || obs.words.iter().any(|w| (0.51..0.60).contains(&cy(w))
                && (0.35..=0.65).contains(&cx(w)) && w.text.chars().any(|c| matches!(c, '1'..='9')))) {
            "读到非零金额，已拦截付款"
        } else if !obs.contains_joined("取消") {
            "未读到取消按钮"
        } else if obs.probes.stud_amount_review != Some("0")
            && !obs.words.iter().any(|w| (0.51..0.60).contains(&cy(w))
            && (0.35..=0.65).contains(&(w.x + w.w * 0.5)) && w.text.chars().any(char::is_numeric)) {
            "未读到按钮上的金额或数量"
        } else {
            "交易文字、金额或按钮高亮未通过核验"
        }
    }

    fn abort_transaction_review(&mut self, obs: &Observation) -> BotAction {
        let reason = self.review_problem(obs);
        let target = if self.training { "随机技能卡 ×1" } else { "0 GP 付款" };
        self.abort(&format!("未能确认{target}（{reason}），已停止以避免误操作"))
    }

    /// No queued A for a sensitive operation: each movement needs new pixels
    /// proving the exact intended transaction and current focus. Allow a slow
    /// game to render, then stop with an actionable error rather than guess.
    fn verify_transaction(&mut self, obs: &Observation, next: Phase) -> BotAction {
        // Single-step while paused cannot attest the player's identity between
        // a manually controlled detail and a later payment/consumption modal.
        if self.paused_at.is_some() { return BotAction::Wait(350); }
        if self.transaction_review_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(12) {
            return self.abort_transaction_review(obs);
        }
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            return BotAction::Wait(350);
        }
        // Native execution must carry the independently read amount from
        // this same frame, not just the full-frame OCR candidate. Direct
        // scenario replay without a host journal may inject verified probes.
        if self.journal.is_some() && !self.training && obs.probes.stud_amount_review != Some("0") {
            return BotAction::Wait(350);
        }
        match obs.probes.stud_transaction_focus {
            Some(true) => {
                let pending = if self.training { Pending::Train }
                    else if self.buying_gk { Pending::BuyGk } else { Pending::BuyOutfield };
                if let Err(e) = self.persist_guard(Some(pending)) { return self.abort(&e); }
                self.phase = next;
                self.transaction_review_since = None;
                self.review_reason = None;
                // Lock the transaction before returning A. Only a proven pre-press
                // suppression can reopen it. Offline step() callers remain locked too.
                self.debit_requested = true;
                self.debit_delivery = None;
                self.transaction_sent_at = Some(Instant::now());
                BotAction::Confirm
            }
            Some(false) if self.focus_moves < 3 => {
                self.focus_moves += 1;
                self.review_reason = Some("已请求上移，等待焦点切换");
                BotAction::DpadUp.with_wait(500)
            }
            Some(false) => {
                self.review_reason = Some(self.review_problem(obs));
                BotAction::Wait(350)
            }
            None => BotAction::Wait(350),
        }
    }

    fn await_transaction_receipt(&mut self) -> BotAction {
        if self.transaction_sent_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            let target = if self.training { "随机技能卡" } else { "0 GP 签约" };
            let reason = self.review_reason.unwrap_or("没有收到可核实的回执");
            self.abort(&format!("{target}已请求提交但未确认结果（{reason}），请核对数量后再启动"))
        } else {
            BotAction::Wait(500)
        }
    }

    // ---- 购买分支（每函数返回本轮动作；阶段切换由调用方在 step 里完成） ----

    fn buy_go_contract(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // Never approve a player selected before this run. Back out and reselect.
            StudScreen::PaymentConfirm if !obs.evidence_stale && !obs.mostly_black
                && obs.probes.has_pixels && obs.probes.stud_transaction_focus.is_some()
                && self.transaction_sent_at.is_none() => BotAction::Back.with_wait(800),
            // Exit a verified prior receipt/detail on restart without counting it.
            StudScreen::AcquiredPopup if verified_player_receipt(obs) => BotAction::Confirm,
            StudScreen::PostAcquireDetail => BotAction::Confirm,
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions
            | StudScreen::SquadList | StudScreen::MyTeamHome
            | StudScreen::SortPopup | StudScreen::ContractDetail
            | StudScreen::ActionMenu | StudScreen::Filter
            | StudScreen::PositionFilter | StudScreen::TrainingFilter
            | StudScreen::RatingFilter | StudScreen::SkillTraining => BotAction::Back,
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::MainMenu => self.step_main_menu(obs, "合约"),
            StudScreen::Unknown if Self::is_other_module_menu(obs) => {
                BotAction::Back.with_wait(1200)
            }
            _ => self.wait(),
        }
    }

    fn verified_navigation_frame(obs: &Observation) -> bool {
        !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
            && !obs.probes.corner_loading_verified
            && !obs.popup_buttons.iter().any(|b| (0.24..0.83).contains(&b.center_y))
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !crate::engine::popup_safety::navigation_spend_prompt(obs)
            && !obs.contains_any(&[
                "付款确认", "付款", "支付", "购买", "是否购买", "消耗", "花费", "扣除",
                "签约", "解约", "出售", "删除", "放弃", "取消", "抽取",
                "执行训练课", "选择要使用的物品", "使用GP", "使用金币",
            ])
    }

    fn step_main_menu(&mut self, obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) {
            self.review_reason = Some("主菜单画面未就绪或存在遮挡，等待复核");
            return BotAction::Wait(350);
        }
        // A conflicting pair of outlines is not proof of progress.
        if obs.probes.stud_focus_conflict
            || (obs.probes.stud_top_focus_verified && obs.probes.stud_main_focus_x.is_some())
        {
            self.review_reason = Some("主菜单同时检测到顶部和底部焦点边框，等待重读");
            return BotAction::Wait(350);
        }
        if let Some(focus_x) = obs.probes.stud_main_focus_x.filter(|x| x.is_finite()) {
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
            let mut action = Self::stud_main_menu_action(obs, target);
            // Recover only from a verified bottom focus on an unreadable
            // card. Use the same visible left anchor as the match modes.
            // No queued input survives a change of page or a focus conflict.
            if matches!(action, BotAction::Wait(_)) && self.main_menu_scan_left > 0
                && crate::match_brain::has_main_menu_top_bar(obs)
                && crate::hub_tiles::main_menu_match_offset(obs) == Some(0)
                && crate::hub_tiles::main_menu_tile_offset(obs, target).is_none()
                && focus_x > 0.30
                && !obs.words.iter().any(|w| (cx(w) - focus_x).abs() < 0.075
                    && crate::probes::stud_main_label_rank(w, &obs.words, |y| obs.probes.client_y(y)).is_some())
            {
                self.main_menu_scan_left -= 1;
                action = BotAction::DpadLeft.with_wait(350);
            }
            self.review_reason = matches!(action, BotAction::Wait(_))
                .then_some("主菜单底部焦点标签未命中，等待重读");
            return action;
        }
        if obs.probes.stud_top_focus_verified && !self.main_menu_down_armed {
            self.main_menu_down_armed = true;
            self.main_menu_down_probes = 3;
            self.main_menu_down_settled = false;
            self.review_reason = None;
            return BotAction::DpadDown.with_wait(350);
        }
        if self.main_menu_down_probes > 0 {
            if !self.main_menu_down_settled {
                self.main_menu_down_settled = true;
                self.review_reason = Some("主菜单下移后暂未见底栏焦点，等待复核");
                return BotAction::Wait(350);
            }
            self.main_menu_down_probes -= 1;
            self.main_menu_down_settled = false;
            self.review_reason = Some("主菜单下移后暂未见底栏焦点，继续单步下移复核");
            return BotAction::DpadDown.with_wait(350);
        }
        self.review_reason = Some(if self.main_menu_down_armed {
            "主菜单下移复核次数已用完，等待真实焦点变化"
        } else {
            "主菜单未核实当前焦点边框，等待重读"
        });
        BotAction::Wait(350)
    }

    /// Main menu navigation is closed-loop: every move must be derived from
    /// the current outlined bottom card or a verified white top-tab pill.
    fn stud_main_menu_action(obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) { return BotAction::Wait(350); }
        if obs.probes.stud_top_focus_verified {
            return if obs.probes.stud_main_focus_x.is_none() {
                BotAction::DpadDown.with_wait(350)
            } else { BotAction::Wait(350) };
        }
        let Some(x) = obs.probes.stud_main_focus_x.filter(|x| x.is_finite()) else {
            return BotAction::Wait(350);
        };
        let labels = crate::probes::STUD_MAIN_LABELS;
        let Some(target_rank) = labels.iter().position(|label| *label == target) else {
            return BotAction::Wait(350);
        };
        // Prefer the visible target over canonical ordering. A title elsewhere
        // guides a direction only. A requires one title on the current focus.
        let mut focused = None;
        let mut visible = None;
        for w in &obs.words {
            let Some(rank) = crate::probes::stud_main_label_rank(w, &obs.words, |y| obs.probes.client_y(y))
                else { continue; };
            if rank == target_rank {
                if visible.is_some_and(|prev: f32| (cx(w) - prev).abs() > 0.025) { return BotAction::Wait(350); }
                visible = Some(cx(w));
            }
            if (cx(w) - x).abs() <= 0.065 {
                if focused.is_some_and(|prev| prev != rank) { return BotAction::Wait(350); }
                focused = Some(rank);
            }
        }
        if let Some(tx) = visible {
            if tx < x - 0.09 { return BotAction::DpadLeft.with_wait(350); }
            if tx > x + 0.09 { return BotAction::DpadRight.with_wait(350); }
            return if focused == Some(target_rank) { BotAction::Confirm.with_wait(1800) }
                else { BotAction::Wait(350) };
        }
        let Some(rank) = focused else { return BotAction::Wait(350); };
        match rank.cmp(&target_rank) {
            std::cmp::Ordering::Less => BotAction::DpadRight.with_wait(350),
            std::cmp::Ordering::Greater => BotAction::DpadLeft.with_wait(350),
            std::cmp::Ordering::Equal => BotAction::Wait(350),
        }
    }

    /// Recognize the actual focused card by both its X and Y rectangle.
    /// In particular, a Normal Manager directly under Normal Players must
    /// never send A merely because the X coordinates match.
    fn enter_submenu_tile(screen: StudScreen, obs: &Observation, target: &str) -> BotAction {
        if !Self::verified_navigation_frame(obs) { return BotAction::Wait(350); }
        let (Some(x), Some(y)) = (obs.probes.stud_submenu_focus_x.filter(|x| x.is_finite()),
            obs.probes.stud_submenu_focus_y.filter(|y| y.is_finite())) else { return BotAction::Wait(350); };
        let labels: &[(&str, usize)] = match screen {
            StudScreen::ContractHome => &[("特殊球员名单", 0), ("组合包", 1), ("可自定义物品", 2),
                ("普通球员", 3), ("普通主教练", 3)],
            StudScreen::MyTeamHome => &[("比赛计划", 0), ("球员", 1), ("球衣", 2), ("自定义球场", 2)],
            _ => return BotAction::Wait(350),
        };
        let Some((_, target_rank)) = labels.iter().find(|(label, _)| *label == target) else {
            return BotAction::Wait(350);
        };
        let half_height = if (y - 0.522).abs() < 0.04 { 0.35 } else { 0.16 };
        let focused: Vec<(&str, usize)> = obs.words.iter().filter_map(|word| {
            let (wx, wy) = (cx(word), obs.probes.client_y(cy(word)));
            if !(0.24..=0.87).contains(&wy) || (wx - x).abs() > 0.145
                || (wy - y).abs() > half_height { return None; }
            let normalized = crate::ocr_norm::normalize_text(&word.text);
            labels.iter().copied().find(|(label, _)| *label == normalized).or_else(||
                (screen == StudScreen::MyTeamHome && normalized == "球场").then_some(("自定义球场", 2)))
        }).collect();
        let Some(&(label, rank)) = focused.first() else {
            // If an unknown seasonal card or single-char OCR miss is currently
            // outlined, allow bounded directional stepping toward an unambiguous
            // visible target label. Never emit Confirm without a verified label
            // and matching Y rectangle on the focused card itself.
            let target_xs: Vec<f32> = obs.words.iter().filter_map(|word| {
                let (wx, wy) = (cx(word), obs.probes.client_y(cy(word)));
                if !(0.24..=0.87).contains(&wy) { return None; }
                (crate::ocr_norm::normalize_text(&word.text) == target).then_some(wx)
            }).collect();
            if let Some(&first_x) = target_xs.first() {
                if target_xs.iter().all(|&tx| (tx - first_x).abs() <= 0.15) {
                    if first_x - x > 0.16 {
                        return BotAction::DpadRight.with_wait(350);
                    }
                    if x - first_x > 0.16 {
                        return BotAction::DpadLeft.with_wait(350);
                    }
                }
            }
            return BotAction::Wait(350);
        };
        if focused.iter().any(|&other| other != (label, rank)) { return BotAction::Wait(350); }
        if label == target {
            // Confirm only the actual upper Normal Players half-card or
            // the actual full-height Players card; reject conflicting Y.
            let correct_y = if screen == StudScreen::ContractHome {
                (0.30..=0.39).contains(&y)
            } else { (0.48..=0.56).contains(&y) };
            return if correct_y { BotAction::Confirm.with_wait(1600) } else { BotAction::Wait(350) };
        }
        match rank.cmp(target_rank) {
            std::cmp::Ordering::Less => BotAction::DpadRight.with_wait(350),
            std::cmp::Ordering::Greater => BotAction::DpadLeft.with_wait(350),
            std::cmp::Ordering::Equal if label == "普通主教练" && (0.66..=0.74).contains(&y)
                => BotAction::DpadUp.with_wait(350),
            _ => BotAction::Wait(350),
        }
    }

    fn buy_go_normal(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::ContractHome => {
                let action = Self::enter_submenu_tile(screen, obs, "普通球员");
                if matches!(action, BotAction::Wait(_)) {
                    self.review_reason = Some(if obs.probes.stud_submenu_focus_x.is_none() || obs.probes.stud_submenu_focus_y.is_none() {
                        "子菜单未核实当前卡片焦点边框"
                    } else {
                        "子菜单焦点卡片标题未命中目标列表"
                    });
                }
                action
            }
            StudScreen::MainMenu => {
                self.phase = Phase::BuyGoContract;
                BotAction::Wait(200)
            }
            _ => self.wait(),
        }
    }

    fn buy_sort_open(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SortPopup => {
                self.sort_skipped = false;
                self.phase = Phase::BuySortNavigate;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                let check_skip = !self.force_sort;
                self.force_sort = true;
                if check_skip && contract_list_already_free_sorted(obs) {
                    self.sort_skipped = true;
                    self.phase = Phase::BuyPick;
                    return self.buy_pick(screen);
                }
                self.sort_skipped = false;
                self.phase = Phase::BuySortNavigate;
                BotAction::PressX
            }
            _ => self.wait(),
        }
    }

    fn buy_sort_navigate(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(700)
            }
            StudScreen::SortPopup => {
                self.sort_flips = 0;
                self.sort_price_moves = 0;
                self.seq.push_n(BotAction::DpadUp, 9);
                self.seq.push_n(BotAction::DpadDown, 3);
                self.phase = Phase::BuySortConfirm;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn buy_sort_confirm(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                // The sort dialog cannot be considered verified merely
                // because it disappeared (e.g. a dropped A or user B).
                self.force_sort = true;
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::SortPopup if !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels => {
                if !obs.probes.stud_sort_price_focused {
                    if self.sort_price_moves >= 4 {
                        return self.abort("无法核实价格排序行焦点，已停止避免选错球员");
                    }
                    self.sort_price_moves += 1;
                    return BotAction::DpadDown.with_wait(350);
                }
                match sort_arrow_up(obs) {
                    Some(false) if self.sort_flips < 2 => {
                        self.sort_flips += 1;
                        BotAction::PressY
                    }
                    Some(false) => self.abort("价格排序仍为降序，已停止避免选错球员"),
                    Some(true) => {
                        self.sort_close_frames = 0;
                        self.phase = Phase::BuySortClose;
                        BotAction::Confirm
                    }
                    None => BotAction::Wait(350),
                }
            }
            _ => self.wait(),
        }
    }

    fn buy_sort_close(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.sort_skipped = false;
                self.phase = Phase::BuyPick;
                if self.sort_close_frames == 0 {
                    BotAction::Wait(400)
                } else {
                    self.buy_pick(screen)
                }
            }
            // A was issued on the verified price row. An animated close may
            // leave the same popup visible after B. Never toggle it again or
            // send a second B which could land on the player list.
            StudScreen::SortPopup if self.sort_close_frames >= 9 => {
                self.abort("价格排序弹窗未关闭，已停止，避免重复排序或误选球员")
            }
            StudScreen::SortPopup => {
                self.sort_close_frames += 1;
                if self.sort_close_frames == 1 { BotAction::Back } else { BotAction::Wait(250) }
            }
            _ => self.wait(),
        }
    }

    fn buy_pick(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SortPopup => self.abort("选卡期间排序窗口重新打开，已停止，请核对排序"),
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                if !self.prepare_next_purchase() {
                    return self.buy_finish();
                }
                // 归顶（2 次上足以确保回到首行，避免盲按 9 次触发静态菜单误判）→ 第 1 张（门将）/ 下 1 格第 2 张（非门将）→ A。
                // A mismatched position only authorizes a retry of the same slot.
                self.seq.push_n(BotAction::DpadUp, 2);
                if !self.buying_gk { self.seq.push(BotAction::DpadDown); }
                self.seq.push(BotAction::Confirm);
                self.category_review_since = None;
                self.acquired_counted = false;
                self.begin_card();
                self.phase = Phase::BuyDetail;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn buy_detail(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractDetail => {
                if obs.probes.dialog_panel_on_black || obs.contains_joined("取消") {
                    return BotAction::Wait(180);
                }
                match contract_player_is_gk(obs) {
                    Some(actual_gk) if actual_gk == self.buying_gk => {
                        self.category_review_since = None;
                        self.phase = Phase::BuyPayment;
                        self.transaction_review_since.get_or_insert_with(Instant::now);
                        BotAction::Confirm
                    }
                    Some(_) => {
                        // If we skipped sorting on the fast path, fall back to
                        // an explicit price sort before retrying selection.
                        if self.sort_skipped {
                            self.sort_skipped = false;
                            self.force_sort = true;
                            self.phase = Phase::BuySortOpen;
                            self.category_review_since = None;
                            return BotAction::Back.with_wait(600);
                        }
                        // Equal-priced cards can reorder or a move can be missed.
                        // Back out before opening a payment dialog.
                        if self.wrong_candidates >= 4 {
                            return self.abort("连续候选球员实际位置与目标不符，请核对价格排序");
                        }
                        self.wrong_candidates += 1;
                        self.phase = Phase::BuyPick;
                        self.category_review_since = None;
                        BotAction::Back.with_wait(600)
                    }
                    None => {
                        if self.category_review_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(12) {
                            return self.abort("未能核实球员实际位置，已停止避免签错球员");
                        }
                        BotAction::Wait(350)
                    }
                }
            }
            StudScreen::PaymentConfirm => {
                // An unexpected payment dialog did not originate from a
                // verified category in this attempt. Never submit it.
                if !obs.evidence_stale && !obs.mostly_black && obs.probes.stud_transaction_focus.is_some() {
                    self.phase = Phase::BuyGoContract;
                    BotAction::Back.with_wait(600)
                } else { BotAction::Wait(350) }
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    fn buy_payment(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::ContractDetail => {
                // A fading detail page still contains the sign footer behind the dialog.
                if !obs.probes.dialog_panel_on_black && !obs.contains_joined("取消")
                    && self.transaction_review_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                    self.phase = Phase::BuyDetail;
                }
                BotAction::Wait(300)
            }
            StudScreen::PaymentConfirm => {
                self.verify_transaction(obs, Phase::BuyAcquired)
            }
            _ => self.wait(),
        }
    }

    fn buy_acquired(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PaymentConfirm => self.await_transaction_receipt(),
            // A frame showing the old list/detail after a debit does not prove
            // that signing failed. Never automatically start another purchase.
            StudScreen::ContractDetail | StudScreen::ContractPlayerList
                if self.transaction_sent_at.is_some() => self.await_transaction_receipt(),
            StudScreen::ContractDetail => {
                self.phase = Phase::BuyDetail;
                BotAction::Wait(300)
            }
            StudScreen::PostAcquireDetail => {
                if obs.probes.loading_veto(true) {
                    return self.await_transaction_receipt();
                }
                if self.transaction_sent_at.is_some() {
                    // The distinctive signed-player next footer can confirm a
                    // missed receipt, but a partially read detail cannot.
                    if !verified_post_acquire_footer(obs) {
                        return self.await_transaction_receipt();
                    }
                    self.transaction_sent_at = None;
                    self.count_acquired_once();
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                }
                self.phase = Phase::BuyPostAcquire;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                if !verified_player_receipt(obs) {
                    return self.await_transaction_receipt();
                }
                if self.transaction_sent_at.take().is_some() {
                    self.count_acquired_once();
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                }
                self.transaction_review_since = None;
                self.phase = Phase::BuyPostAcquire;
                BotAction::Confirm
            }
            _ if self.transaction_sent_at.is_some() => self.await_transaction_receipt(),
            _ => self.wait(),
        }
    }

    fn count_acquired_once(&mut self) {
        if !self.acquired_counted {
            self.acquired_counted = true;
            self.wrong_candidates = 0;
            if self.buying_gk { self.gk_left -= 1; } else { self.outfield_left -= 1; }
        }
    }

    fn buy_post_acquire(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyAfterList;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            StudScreen::PostAcquireDetail => {
                self.phase = Phase::BuyAfterList;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    fn buy_after_list(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                if !self.prepare_next_purchase() {
                    return self.buy_finish();
                }
                self.phase = Phase::BuyPick;
                BotAction::Wait(600)
            }
            StudScreen::PostAcquireDetail => {
                self.phase = Phase::BuyPostAcquire;
                BotAction::Wait(300)
            }
            StudScreen::AcquiredPopup => {
                self.phase = Phase::BuyAcquired;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    // ---- 培训分支 ----

    fn train_go_my_team(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::AcquiredPopup if verified_player_receipt(obs) => BotAction::Confirm,
            StudScreen::SkillResult if verified_skill_receipt(obs) => BotAction::Confirm,
            StudScreen::SkillConfirm | StudScreen::PaymentConfirm
                if !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
                    && obs.probes.stud_transaction_focus.is_some() && self.transaction_sent_at.is_none()
                => BotAction::Back.with_wait(800),
            StudScreen::SkillItemSelect => BotAction::Back,
            StudScreen::PostAcquireDetail => BotAction::Confirm,
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions
            | StudScreen::ContractHome | StudScreen::ContractPlayerList
            | StudScreen::SortPopup | StudScreen::ContractDetail
            | StudScreen::PositionFilter | StudScreen::TrainingFilter
            | StudScreen::RatingFilter | StudScreen::SkillTraining => BotAction::Back,
            StudScreen::MyTeamHome => {
                self.phase = Phase::TrainGoPlayers;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::MainMenu => self.step_main_menu(obs, "我的球队"),
            StudScreen::Unknown if Self::is_other_module_menu(obs) => {
                BotAction::Back.with_wait(1200)
            }
            _ => self.wait(),
        }
    }

    fn train_go_players(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => BotAction::Back,
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::MyTeamHome => {
                let action = Self::enter_submenu_tile(screen, obs, "球员");
                if matches!(action, BotAction::Wait(_)) {
                    self.review_reason = Some(if obs.probes.stud_submenu_focus_x.is_none() || obs.probes.stud_submenu_focus_y.is_none() {
                        "子菜单未核实当前卡片焦点边框"
                    } else {
                        "子菜单焦点卡片标题未命中目标列表"
                    });
                }
                action
            }
            StudScreen::MainMenu => {
                self.phase = Phase::TrainGoMyTeam;
                BotAction::Wait(200)
            }
            _ => self.wait(),
        }
    }

    fn train_open_action(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenFilter;
                if obs.probes.has_pixels { BotAction::PressX.with_wait(1000) } else { BotAction::PressX }
            }
            _ => self.wait(),
        }
    }

    fn train_open_filter(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // The X tap may have been ignored. Re-enter via the list stage
            // instead of waiting 90 seconds or confirming the first player.
            StudScreen::SquadList => {
                if self.training_entry_retries >= 2 {
                    return self.abort("球员列表动作菜单未打开");
                }
                self.training_entry_retries += 1;
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(500)
            }
            StudScreen::Filter => {
                self.training_entry_retries = 0;
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.training_entry_retries = 0;
                // 动作：下×2（筛选）→ A。
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm });
                self.phase = Phase::TrainFilterReset;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn train_filter_reset(&mut self, screen: StudScreen, train_goalkeepers: bool) -> BotAction {
        match screen {
            StudScreen::PositionFilter => {
                self.phase = Phase::TrainPositionSelect;
                BotAction::Wait(300)
            }
            StudScreen::TrainingFilter => {
                self.phase = Phase::TrainTrainingSelect;
                BotAction::Wait(300)
            }
            StudScreen::RatingFilter => {
                self.phase = Phase::TrainRatingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if !self.filter_reset {
                    self.filter_reset = true;
                    return BotAction::PressY;
                }
                self.phase = if train_goalkeepers {
                    Phase::TrainFilterTraining
                } else {
                    Phase::TrainFilterPosition
                };
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    fn step_filter_target(
        &mut self,
        obs: &Observation,
        label: &str,
        fallback_down: usize,
    ) -> BotAction {
        if let Some((action, steps)) = filter_focus_plan(obs, label) {
            self.filter_plan_misses = 0;
            if steps > 1 && matches!(action, BotAction::DpadUp | BotAction::DpadDown) {
                self.seq.push_n(action.clone(), steps);
                return self.seq.next().unwrap_or(action);
            }
            return action;
        }
        if obs.probes.has_pixels && self.filter_plan_misses < 4 {
            self.filter_plan_misses += 1;
            return BotAction::Wait(180);
        }
        self.filter_plan_misses = 0;
        self.seq.push_n(BotAction::DpadUp, 9);
        self.seq.push_n(BotAction::DpadDown, fallback_down);
        self.seq.push(BotAction::Confirm);
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    fn train_filter_position(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PositionFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainPositionSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "最佳位置", 3),
            _ => self.wait(),
        }
    }

    fn train_position_select(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.position_started = false;
                self.phase = Phase::TrainFilterTraining;
                BotAction::Wait(500)
            }
            StudScreen::PositionFilter => {
                if !self.position_started {
                    self.position_started = true;
                    self.position_index = 0;
                    // 归顶到 GK（不选 GK），随后逐项选择其余 12 类。
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if self.position_index < 12 {
                    self.seq.push(BotAction::DpadDown);
                    self.seq.push(BotAction::Confirm);
                    self.position_index += 1;
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                self.seq.push(BotAction::Back);
                self.position_started = false;
                self.phase = Phase::TrainFilterTraining;
                self.seq.next().unwrap_or(BotAction::Back)
            }
            _ => self.wait(),
        }
    }

    fn train_filter_training(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainTrainingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "培育", 9),
            _ => self.wait(),
        }
    }

    fn train_training_select(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Wait(500)
            }
            StudScreen::TrainingFilter => {
                if obs.probes.stud_training_uncompleted_selected && !obs.evidence_stale {
                    self.phase = Phase::TrainTrainingConfirm;
                    return BotAction::Confirm;
                }
                if !self.training_seek_started {
                    self.training_seek_started = true;
                    self.training_seek_steps = 0;
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                let selected = if obs.probes.has_pixels {
                    obs.probes.stud_training_uncompleted_selected
                } else {
                    obs.contains_joined("未完成培育")
                };
                if selected {
                    self.phase = Phase::TrainTrainingConfirm;
                    return BotAction::Confirm;
                }
                if self.training_seek_steps >= 15 {
                    self.training_seek_started = false;
                    self.phase = Phase::TrainFilterRating;
                    return BotAction::Back;
                }
                self.training_seek_steps += 1;
                BotAction::DpadDown
            }
            _ => self.wait(),
        }
    }

    fn train_training_confirm(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Wait(300)
            }
            StudScreen::TrainingFilter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Back
            }
            _ => self.wait(),
        }
    }

    fn train_filter_rating(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::RatingFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainRatingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "球员评价", 10),
            _ => self.wait(),
        }
    }

    fn train_rating_select(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.rating_started = false;
                self.phase = Phase::TrainFilterComplete;
                BotAction::Wait(500)
            }
            StudScreen::RatingFilter => {
                if !self.rating_started {
                    self.rating_started = true;
                    self.rating_moved = false;
                    self.rating_selected = false;
                    // 归顶 → 下×4（最后一档，一颗星）。
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if !self.rating_moved {
                    self.rating_moved = true;
                    self.seq.push_n(BotAction::DpadDown, 4);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if !self.rating_selected {
                    self.rating_selected = true;
                    self.seq.push(BotAction::Confirm);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                self.seq.push(BotAction::Back);
                self.rating_started = false;
                self.phase = Phase::TrainFilterComplete;
                self.seq.next().unwrap_or(BotAction::Back)
            }
            _ => self.wait(),
        }
    }

    fn train_filter_complete(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // A premature confirm can open the first detail before the
            // filtered list was seen. Return and initialize its quota/index.
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => {
                self.phase = Phase::TrainApplied;
                BotAction::Back
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainApplied;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "完成") {
                    if action.is_confirm() {
                        self.phase = Phase::TrainApplied;
                        return if obs.probes.has_pixels { action.with_wait(1000) } else { action };
                    }
                    return action;
                }
                if obs.probes.has_pixels {
                    return if !obs.evidence_stale && !obs.mostly_black && has_filter_done_button(obs) {
                        BotAction::DpadDown
                    } else { BotAction::Wait(150) };
                }
                // 筛选完成：下移光标至「完成」→ A 应用。
                self.seq.push_n(BotAction::DpadDown, 20);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainApplied;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn train_applied(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => BotAction::Back,
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "完成") {
                    return if action.is_confirm() && obs.probes.has_pixels { action.with_wait(1000) } else { action };
                }
                if obs.probes.has_pixels {
                    return if !obs.evidence_stale && !obs.mostly_black && has_filter_done_button(obs) {
                        BotAction::DpadDown
                    } else { BotAction::Wait(150) };
                }
                // A 没点到「完成」：再下移饱和后按一次。
                self.seq.push_n(BotAction::DpadDown, 8);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            StudScreen::SquadList => {
                if self.train_remaining == 0 && !self.train_all {
                    return self.finish_training(TrainingEnd::QuotaMet);
                }
                if self.train_all {
                    let visible = read_visible_player_count(obs);
                    self.train_remaining = visible.unwrap_or(50).clamp(0, 50).min((50-self.trained_runs).max(0));
                    self.list_player_count = self.train_remaining;
                    self.list_count_exact = visible.is_some();
                    if self.train_remaining == 0 {
                        return self.finish_training(TrainingEnd::ListExhausted);
                    }
                } else {
                    if let Some(v) = read_visible_player_count(obs) {
                        self.list_player_count = v.max(0);
                        self.list_count_exact = true;
                    }
                    if self.list_count_exact && self.list_player_count == 0 {
                        return self.finish_training(TrainingEnd::ListExhausted);
                    }
                }
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(500)
            }
            _ => self.wait(),
        }
    }

    fn train_pick_player(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerDetail;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainApplied;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.begin_card();
                self.skill_result_recorded = false;
                self.skill_overlay_rechecked = false;
                self.skill_slot_empty = false;
                self.skill_completed = false;
                self.slot_probe_tries = 0;
                if self.player_index > 0 {
                    let up = (self.player_index + 1).min(9) as usize;
                    self.seq.push_n(BotAction::DpadUp, up);
                    self.seq
                        .push_n(BotAction::DpadDown, self.player_index as usize);
                    self.seq.push(if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm });
                    self.phase = Phase::TrainPlayerDetail;
                    self.seq.next().unwrap_or(BotAction::Nothing)
                } else {
                    self.phase = Phase::TrainPlayerDetail;
                    if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm }
                }
            }
            _ => self.wait(),
        }
    }

    fn train_player_detail(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PlayerActions => {
                self.phase = Phase::TrainPlayerActions;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                // A 没进详情：回选人重试。
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(500)
            }
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerActions;
                if obs.probes.has_pixels { BotAction::PressX.with_wait(1000) } else { BotAction::PressX }
            }
            _ => self.wait(),
        }
    }

    fn train_player_actions(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillPage;
                BotAction::Wait(300)
            }
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerDetail;
                BotAction::Wait(300)
            }
            StudScreen::PlayerActions => {
                // 球员动作：上×9 归位 → 下×2（技巧训练）→ A。
                if !obs.probes.stud_player_actions_first_focused {
                    self.seq.push_n(BotAction::DpadUp, 9);
                }
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainSkillPage;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn train_skill_page(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::PlayerActions => {
                self.phase = Phase::TrainPlayerActions;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                if !self.skill_slot_empty {
                    self.skill_slot_empty = has_empty_skill_slot(obs);
                    if !self.skill_slot_empty {
                        self.slot_probe_tries += 1;
                        if self.slot_probe_tries <= 3 {
                            // 过场帧未渲染完，重探。
                            return BotAction::Wait(500);
                        }
                        // 5 个附加技巧槽都没有蓝色加号：B 退出，换下一名。
                        self.phase = Phase::TrainSkillBackDetail;
                        return BotAction::Back;
                    }
                }
                self.phase = Phase::TrainSkillItem;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    fn train_skill_item(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SkillConfirm => {
                self.phase = Phase::TrainSkillConfirm;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillPage;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                // 选择物品：上 → 右（随机）→ A。
                self.seq.push(BotAction::DpadUp);
                self.seq.push(BotAction::DpadRight);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainSkillConfirm;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn train_skill_confirm(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillResult => {
                self.phase = Phase::TrainSkillResult;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::SkillConfirm => {
                self.verify_transaction(obs, Phase::TrainSkillResult)
            }
            _ => self.wait(),
        }
    }

    fn train_skill_result(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        if self.skill_result_recorded && matches!(screen, StudScreen::SkillConfirm | StudScreen::SkillItemSelect) {
            return self.abort("技巧已记录，返回途中再次出现消耗窗口，已停止以免重复训练");
        }
        if self.transaction_sent_at.is_some() && screen != StudScreen::SkillResult {
            return self.await_transaction_receipt();
        }
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            StudScreen::SkillConfirm => {
                self.phase = Phase::TrainSkillConfirm;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::SkillResult => {
                // Slot text can bleed through the opening result animation.
                // Re-read once before dismissing or recording this card.
                if self.transaction_sent_at.is_some() && !self.skill_overlay_rechecked
                    && obs.contains_joined("技巧槽") && (is_skill_result(obs) || expected_skill_ok(obs))
                {
                    self.skill_overlay_rechecked = true;
                    return BotAction::Wait(180);
                }
                if !(verified_skill_receipt(obs) || ((self.transaction_sent_at.is_some()
                    || self.skill_result_recorded) && expected_skill_ok(obs))) {
                    return self.await_transaction_receipt();
                }
                self.transaction_review_since = None;
                let identity = (read_skill_result_name(obs), random_skill_stock(obs));
                if self.skill_result_recorded {
                    if self.close_attempts >= 3 {
                        return self.abort("技巧已记录，三次确认后结果页仍未关闭，请手动关闭后核对进度");
                    }
                    let changed = self.result_identity.0.as_ref().zip(identity.0.as_ref()).is_some_and(|(a,b)| a != b)
                        || self.result_identity.1.zip(identity.1).is_some_and(|(a,b)| a != b);
                    if changed {
                        self.result_identity = identity;
                        return BotAction::Wait(180);
                    }
                } else if self.transaction_sent_at.take().is_some() {
                    self.result_identity = identity;
                    self.skill_result_recorded = true;
                    self.skill_completed = true;
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                    let name =
                        self.result_identity.0.clone().unwrap_or_else(|| "未知技巧".to_string());
                    *self.skill_results.entry(name).or_insert(0) += 1;
                    // Only format when a new receipt arrives, never per frame.
                    let mut skills: Vec<_> = self.skill_results.iter().collect();
                    skills.sort_unstable_by_key(|(name, _)| *name);
                    self.skill_summary = skills.into_iter().map(|(name, count)| format!("{name} ×{count}"))
                        .collect::<Vec<_>>().join(" · ");
                }
                if self.skill_result_recorded { self.close_attempts += 1; }
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    fn train_skill_back_page(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackDetail;
                BotAction::Back
            }
            StudScreen::SkillResult => {
                self.phase = Phase::TrainSkillResult;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    fn train_skill_back_detail(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainSkillBackList;
                BotAction::Back
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    fn credit_training(&mut self) {
        self.skill_completed = false;
        self.trained_runs += 1;
        self.consecutive_skips = 0;
        if self.train_remaining > 0 {
            self.train_remaining -= 1;
        }
    }

    fn train_skill_back_list(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainSkillBackDetail;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                let visible = read_visible_player_count(obs);
                if let Some(v) = visible {
                    self.list_player_count = v.max(0);
                    self.list_count_exact = true;
                }
                if self.skill_completed {
                    self.credit_training();
                    // Trained player leaves the filtered "未完成培育" list, so the
                    // next card shifts into the same slot (normally index 0).
                    if visible.is_none() && self.list_player_count > 0 {
                        self.list_player_count -= 1;
                    }
                } else {
                    // Skipped player stays in the list; advance past it.
                    self.player_index += 1;
                    self.consecutive_skips += 1;
                }
                if self.train_remaining <= 0 {
                    let outcome = if !self.train_all { TrainingEnd::QuotaMet }
                        else if self.list_count_exact { TrainingEnd::ListExhausted }
                        else { TrainingEnd::UnverifiedEnd };
                    return self.finish_training(outcome);
                }
                if self.list_count_exact && self.list_player_count == 0 {
                    return self.finish_training(TrainingEnd::ListExhausted);
                }
                if self.list_player_count > 0 && self.player_index >= self.list_player_count {
                    return self.finish_training(if self.list_count_exact { TrainingEnd::ListExhausted } else { TrainingEnd::UnverifiedEnd });
                }
                if !self.list_count_exact
                    && self.consecutive_skips >= MAX_CONSECUTIVE_SKIPS_WHEN_COUNT_UNKNOWN
                {
                    return self.finish_training(TrainingEnd::UnverifiedEnd);
                }
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(800)
            }
            _ => self.wait(),
        }
    }
}

impl Default for StudScenario {
    fn default() -> Self {
        Self::buy()
    }
}

impl Scenario for StudScenario {
    fn menu_wait_reason(&self, obs: &Observation) -> Option<&'static str> {
        if !self.seq.is_empty() { return None; }
        let screen = if self.training { classify_training_stud(obs) } else { classify_stud(obs) };
        match (self.phase, screen) {
            (Phase::BuyGoContract | Phase::BuyGoNormal, StudScreen::MainMenu | StudScreen::ContractHome) => Some("合约入口定位"),
            (Phase::BuySortOpen | Phase::BuyPick, StudScreen::ContractPlayerList) => Some("合约列表定位"),
            (Phase::TrainGoMyTeam | Phase::TrainGoPlayers, StudScreen::MainMenu | StudScreen::MyTeamHome) => Some("培训入口定位"),
            (Phase::TrainOpenAction | Phase::TrainOpenFilter | Phase::TrainPickPlayer, StudScreen::SquadList) => Some("培训球员列表定位"),
            _ => None,
        }
    }

    fn id(&self) -> &'static str {
        if self.chain_to_train {
            "intlstud"
        } else if self.training {
            "intlstudtrain"
        } else {
            "intlstudbuy"
        }
    }

    /// 种马打的是我的联赛比赛，回到菜单即我的联赛主页（C# `isHome` 同款词路）。
    fn is_at_menu(&self, obs: &Observation) -> bool {
        obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季")
    }

    fn reset(&mut self) {
        let chain = self.chain_to_train;
        let training = if chain { false } else { self.training };
        let start_config = self.start_config;
        let mut journal = self.journal.take();
        if let Some(binding) = &mut journal { binding.account = None; binding.dry_seen = false; }
        *self = Self::new_with_mode(training, chain);
        self.start_config = start_config;
        self.journal = journal;
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
    }

    fn describe_screen(
        &self,
        page: crate::match_brain::PageKind,
        obs: &Observation,
    ) -> Option<&'static str> {
        use crate::match_brain::PageKind;
        let allow = matches!(
            page,
            PageKind::LeaguePage
                | PageKind::Unknown
                | PageKind::ItemList
                | PageKind::DifficultyPage
                | PageKind::PointsPage
                | PageKind::LeagueInfoPage
                | PageKind::LeagueSquadPage
                | PageKind::MainMenu
                | PageKind::HasConfirm
                | PageKind::PaymentConfirmDialog
        );
        allow.then(|| describe_stud_screen(self.id(), obs)).flatten()
    }

    fn goal_completed(&self) -> bool {
        self.aborted.is_none() && match self.phase {
            Phase::BuyDone => self.gk_left <= 0 && self.outfield_left <= 0,
            // The unknown-count consecutive-skip fallback is not confirmation.
            Phase::TrainStopped => self.training_end == Some(TrainingEnd::QuotaMet)
                || (self.train_all && self.training_end == Some(TrainingEnd::ListExhausted)),
            _ => false,
        }
    }

    // Non-sensitive activity receipts may interrupt only the initial
    // navigation into these otherwise independent purchase/training flows.
    fn prepare_activity_reward(&mut self) -> bool {
        if self.stop_requested || self.pm.is_active()
            || !matches!(self.phase, Phase::BuyGoContract | Phase::BuyGoNormal
                | Phase::TrainGoMyTeam | Phase::TrainGoPlayers)
        { return false; }
        self.clear_dialog_navigation();
        true
    }

    fn clear_dialog_navigation(&mut self) {
        self.seq.clear();
        self.seq_screen = None;
        // A notice/rebind or OCR dropout is not a new navigation episode.
        self.main_menu_down_settled = false;
    }

    fn on_pause_changed(&mut self, paused: bool, at: Instant) {
        if paused {
            self.paused_at.get_or_insert(at);
            self.clear_dialog_navigation();
            self.resume_review = true;
        } else if let Some(start) = self.paused_at.take() {
            for timer in [&mut self.transaction_review_since, &mut self.transaction_sent_at,
                &mut self.category_review_since, &mut self.started_at, &mut self.screen_since, &mut self.last_progress_at]
                .into_iter().flatten()
            {
                // A single step while paused may have armed a newer timer.
                *timer += at.saturating_duration_since(start.max(*timer));
            }
            self.resume_review = true;
        }
    }

    fn configure_stud_guard(&mut self, dir: std::path::PathBuf, account_reader: journal::AccountReader) {
        self.journal = Some(journal::Binding { dir, account_reader, account: None, dry_seen: false });
    }

    fn bind_stud_start_config(&mut self, key: (i32,i32,bool,i32,bool)) {
        self.start_config = Some(key);
    }

    fn stud_debit_requested(&self) -> bool { self.debit_requested }

    fn finish_stud_debit(&mut self, delivery: StudDelivery) {
        if !std::mem::take(&mut self.debit_requested) { return; }
        self.debit_delivery = Some(delivery);
        if delivery == StudDelivery::BlockedBeforePress {
            if let Err(e) = self.persist_guard(None) {
                self.abort(&e);
                return;
            }
            self.transaction_sent_at = None;
            self.phase = if self.training { Phase::TrainSkillConfirm } else { Phase::BuyPayment };
            self.blocked_presses += 1;
            self.transaction_review_since = Some(Instant::now());
            self.review_reason = Some("确认未发送，正在重新核对焦点");
            if self.blocked_presses >= 3 {
                self.abort("工坊确认连续三次在按下前被拦截，请检查输入状态后再启动");
            }
        } else {
            self.transaction_sent_at = Some(Instant::now());
            self.review_reason = Some("等待游戏显示结果");
        }
    }

    fn stud_review(&self) -> Option<(&'static str, [u8; 4])> {
        if self.transaction_sent_at.is_some() {
            return Some(if self.training { ("技巧结果", [32, 50, 68, 86]) }
                else { ("签约结果", [32, 28, 68, 74]) });
        }
        match self.phase {
            Phase::TrainSkillBackPage | Phase::TrainSkillResult if self.skill_result_recorded =>
                Some(("技巧结果关闭", [32, 50, 68, 86])),
            Phase::BuyPayment => Some(("0 GP 付款", [32, 30, 68, 72])),
            Phase::TrainSkillConfirm if self.seq.is_empty() => Some(("随机技巧代币 ×1", [32, 30, 68, 72])),
            _ => None,
        }
    }

    fn stud_progress(&self) -> Option<crate::scenario::StudProgress> {
        let (gk, outfield, _, _, _) = self.cfg_snapshot?;
        let target = if self.training && !self.chain_to_train { 0 }
            else { gk.clamp(0, 999) + outfield.clamp(0, 999) };
        let (expected, status) = if self.transaction_sent_at.is_some() {
            (if self.training { "技巧结果" } else { "签约结果" },
                self.review_reason.unwrap_or("已请求提交，等待结果"))
        } else if self.transaction_review_since.is_some()
            || matches!(self.phase, Phase::BuyPayment | Phase::TrainSkillConfirm) {
            (if self.training { "随机技巧代币 ×1" } else { "0 GP 付款" },
                self.review_reason.unwrap_or("等待确认窗口加载"))
        } else if self.training && self.skill_result_recorded
            && matches!(self.phase, Phase::TrainSkillBackPage | Phase::TrainSkillBackDetail
                | Phase::TrainSkillResult | Phase::TrainSkillBackList) {
            ("球员列表", "已核实技巧，正在返回")
        } else if self.training {
            ("技巧训练", "正在处理球员")
        } else if self.acquired_counted {
            ("普通球员列表", "已核实签约，正在返回")
        } else {
            ("球员详情", "正在选择球员")
        };
        let bought = (target - self.gk_left - self.outfield_left).max(0);
        let delivery = match self.debit_delivery {
            Some(StudDelivery::BlockedBeforePress) => "按下前已拦截",
            Some(StudDelivery::Unknown) => "提交结果未知",
            Some(StudDelivery::Submitted) => "已提交至手柄",
            Some(StudDelivery::ProxyRead) => "代理已回报读取",
            None if self.debit_requested => "已请求确认",
            None => "",
        };
        Some(crate::scenario::StudProgress {
            player: if self.training { self.trained_runs + self.player_index + i32::from(!self.stop_requested || self.skill_completed) }
                else { (bought + i32::from(!self.acquired_counted)).min(target) },
            card: if self.training { self.trained_runs + i32::from(!self.stop_requested || self.skill_completed) } else { 0 },
            delivery, close_attempts: self.close_attempts,
            bought,
            target, trained: self.trained_runs + i32::from(self.skill_completed),
            training: self.training, expected, status, skills: self.skill_summary.clone(),
        })
    }

    fn expects_skill_receipt(&self) -> bool {
        self.training && self.phase == Phase::TrainSkillResult && self.transaction_sent_at.is_some()
    }

    fn expects_free_payment(&self) -> bool {
        !self.training && self.phase == Phase::BuyPayment && self.transaction_sent_at.is_none()
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        let screen = classify_stud(obs);
        self.expects_free_payment() || self.transaction_sent_at.is_some() || self.transaction_review_since.is_some()
            || (self.training && self.skill_result_recorded
                && matches!(self.phase, Phase::TrainSkillBackPage | Phase::TrainSkillResult)
                && expected_skill_ok(obs))
            || matches!(screen, StudScreen::AcquiredPopup | StudScreen::PaymentConfirm
                | StudScreen::SkillResult | StudScreen::SkillConfirm)
            || (!self.training && matches!(screen, StudScreen::PostAcquireDetail | StudScreen::ContractDetail))
            || (self.training && owns_training_menu(obs))
    }

    fn wants_fresh_ocr(&self) -> bool {
        self.resume_review || self.seq.is_empty() && (matches!(self.phase, Phase::BuySortConfirm | Phase::BuySortClose | Phase::BuyPick
            | Phase::BuyDetail | Phase::BuyPayment | Phase::BuyAcquired
            | Phase::TrainSkillConfirm | Phase::TrainSkillResult | Phase::TrainSkillBackPage) || matches!(self.phase, Phase::BuyGoContract | Phase::BuyGoNormal | Phase::TrainGoMyTeam | Phase::TrainGoPlayers) || (self.training
            && matches!(self.phase, Phase::TrainOpenAction | Phase::TrainOpenFilter
                | Phase::TrainFilterReset | Phase::TrainFilterPosition
                | Phase::TrainFilterTraining | Phase::TrainFilterRating
                | Phase::TrainFilterComplete | Phase::TrainApplied | Phase::TrainPickPlayer
                | Phase::TrainPlayerDetail | Phase::TrainPlayerActions)))
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.ensure_cfg(cfg);
        self.debit_requested = false;
        if self.stop_requested { return BotAction::Nothing; }
        if let Err(e) = self.initialize_guard(cfg) { return self.abort(&e); }
        if self.resume_review {
            if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
                return BotAction::Wait(180);
            }
            self.resume_review = false;
            if self.transaction_sent_at.is_none() && self.paused_at.is_none() {
                // Manual controls may have changed the player/filter while
                // paused. The prior detail check cannot authorize this modal.
                // Start from verified selection; never carry queued keys over.
                self.invalidate_unsubmitted_selection();
            }
        }
        if self.stop_requested { return BotAction::Nothing; }
        if self.transaction_sent_at.is_some() {
            self.review_reason = Some(if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
                "已请求提交，等待新画面"
            } else if obs.contains_joined(if self.training { "执行训练课" } else { "付款确认" }) {
                "确认窗口尚未关闭，不重复提交"
            } else {
                "画面已变化，等待核实结果"
            });
        } else if matches!(self.phase, Phase::BuyPayment | Phase::TrainSkillConfirm)
            && (obs.evidence_stale || obs.mostly_black || obs.probes.stud_transaction_focus.is_none()) {
            self.review_reason = Some(self.review_problem(obs));
        }
        if self.transaction_sent_at.is_none() && self.transaction_review_since
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            self.clear_dialog_navigation();
            return self.abort_transaction_review(obs);
        }
        if (obs.evidence_stale || obs.mostly_black)
            && matches!(self.phase, Phase::BuyPayment | Phase::BuyAcquired
                | Phase::TrainSkillConfirm | Phase::TrainSkillResult | Phase::TrainSkillBackPage) {
            return if self.transaction_sent_at.is_some() { self.await_transaction_receipt() }
                else { BotAction::Wait(350) };
        }
        let mut screen = if self.training { classify_training_stud(obs) } else { classify_stud(obs) };
        if self.expects_free_payment() && obs.probes.stud_amount_review == Some("0")
            && obs.probes.stud_transaction_focus.is_some() && obs.contains_joined("付款") {
            screen = StudScreen::PaymentConfirm;
        }
        // Only a submitted training transaction can authorize an OCR-light receipt.
        if self.training && (self.transaction_sent_at.is_some() || self.skill_result_recorded)
            && matches!(self.phase, Phase::TrainSkillResult | Phase::TrainSkillBackPage)
            && expected_skill_ok(obs) {
            screen = StudScreen::SkillResult;
        }
        // The last token can disappear from the background before its result
        // animates in. Only an explicit failure may interrupt an outstanding debit.
        if self.training && (skill_card_shortage(obs)
            || (self.transaction_sent_at.is_none()
                && matches!(screen, StudScreen::SkillTraining | StudScreen::SkillItemSelect)
                && random_skill_stock(obs) == Some(0)))
        {
            self.clear_dialog_navigation();
            if self.skill_completed {
                self.credit_training();
                if !self.train_all && self.train_remaining == 0 {
                    return self.finish_training(TrainingEnd::QuotaMet);
                }
            }
            return self.finish_training(TrainingEnd::InsufficientSkillCards);
        }
        if self.transaction_sent_at.is_some() {
            return if self.training { self.train_skill_result(screen, obs) }
                else { self.buy_acquired(screen, obs) };
        }
        if self.journal.is_some() && !self.train_all && self.training
            && self.train_remaining == 0 && self.trained_runs > 0
            && self.phase == Phase::TrainGoMyTeam {
            return self.finish_training(TrainingEnd::QuotaMet);
        }
        if self.journal.is_some() && !self.training
            && self.gk_left == 0 && self.outfield_left == 0
            && self.phase == Phase::BuyGoContract {
            return self.buy_finish();
        }
        if screen == StudScreen::Unknown {
            use crate::match_brain::{MatchBrain, PageKind};
            let page = MatchBrain::new().classify(obs);
            if matches!(page, PageKind::BootSplash | PageKind::TitleScreen
                | PageKind::NotLoggedIn | PageKind::AnnouncementPage) {
                return BotAction::Nothing;
            }
            // C# 种马允许共享层确认主菜单；下移后顶部标题暂不可见时，
            // 只在这次入口导航中接受由 C# 底栏条件确认的目标行。
            if page == PageKind::MainMenu
                || (matches!(self.phase, Phase::BuyGoContract | Phase::TrainGoMyTeam)
                    && (obs.probes.stud_main_focus_x.is_some() || obs.probes.stud_top_focus_verified))
            {
                screen = StudScreen::MainMenu;
            }
        }
        if screen != StudScreen::MainMenu {
            self.seq.clear_main_menu_position();
        }
        // G06：赛后活动任务页优先拦截（与 C# `RunOnce` 开头同位置）。
        if let Some(a) = self
            .pm
            .step(obs, cfg.post_match_activity.auto_advance_weekly_tasks)
        {
            return a;
        }
        // 熔断（B11）：总时长放在启动引导之前，防止引导早返回绕过超时；
        // 同屏停留/无进展计时在引导退出后才懒初始化，避免返回引导耗时误触发 90s 熔断。
        let now = Instant::now();
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        if let Some(started) = self.started_at {
            if now.duration_since(started) > MAX_ROUNDS_DURATION {
                return self.abort("流程轮数超限");
            }
        }
        // G07：启动引导——只允许经 `other_module_nav::verified_other_module_back`
        // 核验过的安全退出页（新鲜帧、非加载、可见「返回」、无敏感弹窗）触发 B。
        if let Some(a) = self.guide.step(
            screen == StudScreen::MainMenu,
            screen != StudScreen::Unknown,
            Self::is_other_module_menu(obs),
            false,
            false,
        ) {
            return a;
        }
        if !matches!(screen, StudScreen::MainMenu | StudScreen::Unknown)
            && Self::verified_navigation_frame(obs)
        {
            self.main_menu_scan_left = 6;
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
        }
        self.screen_since.get_or_insert(now);
        self.last_progress_at.get_or_insert(now);
        let progress_key = (
            self.gk_left,
            self.outfield_left,
            self.trained_runs,
            self.player_index,
            self.position_index,
            self.training_seek_steps,
        );
        if progress_key != self.last_progress_key {
            self.last_progress_key = progress_key;
            self.last_progress_at = Some(now);
        } else if let Some(last) = self.last_progress_at {
            if now.duration_since(last) > MAX_NO_PROGRESS_DURATION {
                return self.abort("流程长时间无进展");
            }
        }
        if screen != self.last_screen {
            self.last_screen = screen;
            self.screen_since = Some(now);
        } else if let Some(since) = self.screen_since {
            if now.duration_since(since) > MAX_STALL_DURATION {
                return self.abort("在同一界面停留过久");
            }
        }
        // A genuine loader can temporarily overlay the signed-player detail.
        // Retain the wall-clock watchdog and never commit a purchase receipt
        // or advance the detail based on such a transition frame.
        if screen == StudScreen::PostAcquireDetail && obs.probes.loading_veto(true) {
            return BotAction::Wait(350);
        }
        // 待发动作队列先排空，但每拍核对分类（B8）：排队期间界面变了
        // （如已按 A 离开当前页），剩下的键不再属于当前界面，清掉交回决策。
        if !self.seq.is_empty() {
            if let Some(prev) = self.seq_screen {
                if prev != screen {
                    self.seq.clear();
                }
            }
            if self.seq.guard_page(obs, 0) {
                if let Some(a) = self.seq.next() {
                    return a;
                }
            }
        }
        self.seq_screen = Some(screen);
        if self.stop_requested {
            return BotAction::Nothing;
        }
        match self.phase {
            Phase::BuyGoContract => self.buy_go_contract(screen, obs),
            Phase::BuyGoNormal => self.buy_go_normal(screen, obs),
            Phase::BuySortOpen => self.buy_sort_open(screen, obs),
            Phase::BuySortNavigate => self.buy_sort_navigate(screen),
            Phase::BuySortConfirm => self.buy_sort_confirm(screen, obs),
            Phase::BuySortClose => self.buy_sort_close(screen),
            Phase::BuyPick => self.buy_pick(screen),
            Phase::BuyDetail => self.buy_detail(screen, obs),
            Phase::BuyPayment => self.buy_payment(screen, obs),
            Phase::BuyAcquired => self.buy_acquired(screen, obs),
            Phase::BuyPostAcquire => self.buy_post_acquire(screen),
            Phase::BuyAfterList => self.buy_after_list(screen),
            Phase::BuyDone => BotAction::Nothing,
            Phase::TrainGoMyTeam => self.train_go_my_team(screen, obs),
            Phase::TrainGoPlayers => self.train_go_players(screen, obs),
            Phase::TrainOpenAction => self.train_open_action(screen, obs),
            Phase::TrainOpenFilter => self.train_open_filter(screen, obs),
            Phase::TrainFilterReset => {
                self.train_filter_reset(screen, self.cfg_snapshot.is_some_and(|c| c.2))
            }
            Phase::TrainFilterPosition => self.train_filter_position(screen, obs),
            Phase::TrainPositionSelect => self.train_position_select(screen),
            Phase::TrainFilterTraining => self.train_filter_training(screen, obs),
            Phase::TrainTrainingSelect => self.train_training_select(screen, obs),
            Phase::TrainTrainingConfirm => self.train_training_confirm(screen),
            Phase::TrainFilterRating => self.train_filter_rating(screen, obs),
            Phase::TrainRatingSelect => self.train_rating_select(screen),
            Phase::TrainFilterComplete => self.train_filter_complete(screen, obs),
            Phase::TrainApplied => self.train_applied(screen, obs),
            Phase::TrainPickPlayer => self.train_pick_player(screen, obs),
            Phase::TrainPlayerDetail => self.train_player_detail(screen, obs),
            Phase::TrainPlayerActions => self.train_player_actions(screen, obs),
            Phase::TrainSkillPage => self.train_skill_page(screen, obs),
            Phase::TrainSkillItem => self.train_skill_item(screen),
            Phase::TrainSkillConfirm => self.train_skill_confirm(screen, obs),
            Phase::TrainSkillResult => self.train_skill_result(screen, obs),
            Phase::TrainSkillBackPage => self.train_skill_back_page(screen),
            Phase::TrainSkillBackDetail => self.train_skill_back_detail(screen),
            Phase::TrainSkillBackList => self.train_skill_back_list(screen, obs),
            Phase::TrainStopped => BotAction::Nothing,
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod is_at_menu_tests;
