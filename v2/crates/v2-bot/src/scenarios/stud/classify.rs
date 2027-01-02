use super::*;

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
pub(super) fn has_filter_done_button(obs: &Observation) -> bool {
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
pub(super) fn verified_player_receipt(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
        && obs.contains_joined("获得") && obs.contains_joined("OK")
        && obs.contains_joined("我的球队") && obs.contains_joined("查看新球员")
        && !obs.contains_joined("获得的活动积分")
}

/// Actual failure dialog on the skill-item chooser. Never confuse the
/// dimmed chooser behind this foreground notice with a successful result.
pub(super) fn skill_card_shortage(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black
        && obs.contains_joined("技巧训练") && obs.contains_joined("选择要使用的物品")
        && obs.contains_joined("无法执行动作") && obs.contains_joined("物品不足")
        && obs.contains_joined("OK")
}

/// Two independent counters in the upper-right inventory strip. The right
/// counter belongs to random skill tokens. A missing or ambiguous read is
/// not zero; never substitute the more expensive left-hand item.
pub(super) fn random_skill_stock(obs: &Observation) -> Option<u32> {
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
pub(super) fn verified_training_squad_list(obs: &Observation) -> bool {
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
pub(super) fn filter_row_step(obs: &Observation) -> f32 {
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

pub(super) const FILTER_ROWS: [&str; 11] = [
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

pub(super) fn filter_canonical_index(text: &str) -> Option<usize> {
    let n = norm(text);
    FILTER_ROWS.iter().position(|&row| row == n)
}

pub(super) fn filter_focused_canonical_index(obs: &Observation, focus: f32) -> Option<usize> {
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
pub(super) fn filter_focus_plan(obs: &Observation, label: &str) -> Option<(BotAction, usize)> {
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
pub(super) fn filter_focus_action(obs: &Observation, label: &str) -> Option<BotAction> {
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

pub(super) fn has_filter_subpage_header(obs: &Observation, title: &str) -> bool {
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
pub(super) fn skill_overlay_visible(obs: &Observation) -> bool {
    let centered = |w: &crate::Word| (0.43..=0.57).contains(&(w.x + w.w * 0.5));
    let in_band = |lo, hi, check: fn(&crate::Word) -> bool| {
        obs.words.iter().any(|w| centered(w) && (lo..=hi).contains(&cy(w)) && check(w))
    };
    in_band(0.52, 0.62, |w| w.h >= 0.03 && w.text.chars().count() >= 2)
        && in_band(0.64, 0.74, |w| w.text.contains("使") && w.text.contains("能够"))
        && in_band(0.76, 0.85, |w| w.text.trim().eq_ignore_ascii_case("OK"))
}

pub(super) fn safe_skill_panel(obs: &Observation) -> bool {
    obs.probes.has_pixels && obs.probes.stud_skill_panel && !obs.evidence_stale && !obs.mostly_black
        && !obs.probes.unlabelled_popup_button
        && !obs.contains_any(&["取消", "付款", "购买", "支付", "覆盖", "解约", "执行训练课",
            "物品不足", "无法执行", "选择要使用", "发生错误", "连接失败", "奖励", "获得"])
        && obs.popup_buttons.len() <= 1
        && obs.popup_buttons.iter().all(|b| b.is_confirm && b.label.eq_ignore_ascii_case("ok"))
}

pub(super) fn expected_skill_ok(obs: &Observation) -> bool {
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

pub(super) fn verified_skill_receipt(obs: &Observation) -> bool {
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

pub(super) fn skill_title(obs: &Observation) -> Option<&crate::Word> {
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

