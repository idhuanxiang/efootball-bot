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
//! - 主菜单/合约/我的球队的磁贴槽位用 OCR 定位，读不出回退 C# 默认槽位；
//! - 流程总时长（1500s）、同屏停滞（90s）、无进展（90s）三档熔断按 C# 轮数
//!   折墙钟保留（B11：旧 tick 口径排空拍不计、比 C# 松 2~5 倍）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use v2_core::AppConfig;

use crate::home_guide::ReturnToHomeGuide;
use crate::post_match::PostMatchActivityController;
use crate::scenarios::{cx, cy, norm, word_contains, Seq};
use crate::{BotAction, Observation, Scenario};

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
fn verified_post_acquire_footer(obs: &Observation) -> bool {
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
        || obs.popup_buttons.iter().any(|b| b.is_confirm && (0.24..0.79).contains(&b.center_y))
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

/// Verified non-payment buy navigation menus (`ContractPlayerList`, `ContractHome`, `SortPopup`).
/// Never claims `PaymentConfirm`, `AcquiredPopup`, `PostAcquire`, or `ContractDetail`.
pub(crate) fn owns_buy_menu(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || obs.popup_buttons.iter().any(|b| b.is_confirm && (0.24..0.79).contains(&b.center_y))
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

/// One verified move (or A only when the intended control is highlighted).
fn filter_focus_action(obs: &Observation, label: &str) -> Option<BotAction> {
    if obs.evidence_stale || obs.mostly_black { return None; }
    let focus = obs.probes.stud_filter_focus_y?;
    let mut matches = obs.words.iter().filter(|w| {
        let wide_filter = (0.19..0.49).contains(&w.x) && (0.15..0.88).contains(&cy(w));
        let done_button = (0.34..0.66).contains(&(w.x + w.w * 0.5)) && cy(w) > 0.88;
        norm(&w.text) == label && if label == "完成" { done_button } else { wide_filter }
    });
    let y = cy(matches.next()?);
    if matches.next().is_some() { return None; }
    Some(if (y - focus).abs() <= 0.023 { BotAction::Confirm }
        else if y < focus { BotAction::DpadUp }
        else { BotAction::DpadDown })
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
    if obs.contains_joined("获得") && obs.contains_joined("OK") {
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

/// 训练结果弹窗（C# `IsSkillResult`）。
#[must_use]
pub fn is_skill_result(obs: &Observation) -> bool {
    obs.contains_joined("OK")
        && !obs.contains_joined("获得")
        && !obs.contains_any(&["无法执行动作", "物品不足", "发生错误", "连接失败"])
        && (obs.contains_joined("技巧列表")
            || obs.contains_joined("技巧训练")
            || obs.contains_joined("使"))
        && !obs.contains_joined("选择要使用的物品")
        && !obs.contains_joined("执行训练课")
        && !obs.contains_joined("付款确认")
}

fn verified_skill_receipt(obs: &Observation) -> bool {
    !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
        && is_skill_result(obs) && obs.contains_any(&["技巧训练", "技巧列表"])
        && read_skill_result_name(obs).is_some()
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

/// 读训练结果大字技巧名（C# `ReadSkillResultName` 的词级近似：
/// y 0.46~0.70 间最大最宽的词，排除 OK/技巧列表）。
#[must_use]
pub fn read_skill_result_name(obs: &Observation) -> Option<String> {
    obs.words
        .iter()
        .filter(|w| {
            cy(w) > 0.46
                && cy(w) < 0.70
                && w.h >= 0.030
                && !word_contains(w, "OK")
                && !word_contains(w, "技巧列表")
        })
        .max_by(|a, b| a.h.total_cmp(&b.h).then(a.w.total_cmp(&b.w)))
        .map(|w| norm(&w.text))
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
    sort_flips: i32,
    filter_reset: bool,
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
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<StudScreen>,
    /// 左归位结束后必须在同一子菜单重新读卡片。
    submenu_homing: Option<StudScreen>,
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
            sort_flips: 0,
            filter_reset: false,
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
            seq_screen: None,
            submenu_homing: None,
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
        if self.cfg_snapshot == Some(key) {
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
            self.submenu_homing = None;
            self.seq.clear();
            self.seq_screen = None;
            return BotAction::Wait(400);
        }
        self.phase = Phase::BuyDone;
        self.stop_requested = true;
        BotAction::Nothing
    }

    fn is_other_module_menu(obs: &Observation) -> bool {
        let has_back = obs.words.iter().any(|w| {
            w.text.trim() == "返回" && cx(w) < 0.25 && cy(w) > 0.84
        });
        has_back
            && !obs.probes.unlabelled_popup_button
            && !obs.contains_any(&["购买", "付款", "消耗", "删除", "解约", "取消", "确认"])
            && obs.contains_any(&[
                "前往比赛",
                "我的联赛",
                "每周活动",
                "巡回活动",
                "挑战活动",
                "联赛·对阵AI",
                "eFootball 联赛",
                "比赛计划",
            ])
    }

    /// 培训结束（C# `FinishTrainingAsync`）。
    fn finish_training(&mut self, outcome: TrainingEnd) -> BotAction {
        self.training_end = Some(outcome);
        self.phase = Phase::TrainStopped;
        self.stop_requested = true;
        BotAction::Nothing
    }

    fn wait(&self) -> BotAction {
        BotAction::Wait(900)
    }

    /// No queued A for a sensitive operation: each movement needs new pixels
    /// proving the exact intended transaction and current focus. Allow a slow
    /// game to render, then stop with an actionable error rather than guess.
    fn verify_transaction(&mut self, obs: &Observation, next: Phase) -> BotAction {
        if self.transaction_review_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(12) {
            return self.abort("未能确认技巧工坊付款或随机技能卡焦点，已停止以避免误操作");
        }
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            return BotAction::Wait(350);
        }
        match obs.probes.stud_transaction_focus {
            Some(true) => {
                self.phase = next;
                self.transaction_review_since = None;
                self.transaction_sent_at = Some(Instant::now());
                BotAction::Confirm
            }
            Some(false) => BotAction::DpadUp.with_wait(500),
            None => BotAction::Wait(350),
        }
    }

    fn await_transaction_receipt(&mut self) -> BotAction {
        if self.transaction_sent_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            self.abort("技巧工坊已提交操作但未确认结果，请核对球员或技能卡数量后再启动")
        } else {
            BotAction::Wait(500)
        }
    }

    // ---- 购买分支（每函数返回本轮动作；阶段切换由调用方在 step 里完成） ----

    fn buy_go_contract(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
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
            StudScreen::MainMenu => self.seq.enter_main_menu_tile(obs, "合约", 2, 1800),
            StudScreen::Unknown if Self::is_other_module_menu(obs) => {
                BotAction::Back.with_wait(1200)
            }
            _ => self.wait(),
        }
    }

    /// 复刻 C# 子菜单定位：只计入卡片区域内的独立卡片标题。
    fn submenu_card_offset(obs: &Observation, screen: StudScreen, target: &str) -> Option<usize> {
        let labels = match screen {
            StudScreen::ContractHome => ["特殊球员名单", "组合包", "可自定义物品", "普通球员"],
            StudScreen::MyTeamHome => ["比赛计划", "球员", "球衣", "自定义球场"],
            _ => return None,
        };
        let mut cards: Vec<(f32, &str)> = Vec::new();
        for word in &obs.words {
            let (x, y) = (cx(word), cy(word));
            if !(0.25..=0.92).contains(&y) || !x.is_finite() || x > 0.99 {
                continue;
            }
            let normalized = crate::ocr_norm::normalize_text(&word.text);
            let label = labels.iter().copied().find(|label| normalized == *label).or_else(|| {
                (screen == StudScreen::MyTeamHome && normalized == "球场").then_some("自定义球场")
            });
            if let Some(label) = label {
                if !cards.iter().any(|(px, _)| (*px - x).abs() < 0.04) {
                    cards.push((x, label));
                }
            }
        }
        cards.sort_by(|a, b| a.0.total_cmp(&b.0));
        let &(left_x, left_label) = cards.first()?;
        if left_x > 0.35 || !cards.iter().any(|(_, label)| *label != left_label) {
            return None;
        }
        cards.iter().position(|(_, label)| *label == target)
    }

    fn enter_submenu_tile(
        &mut self,
        screen: StudScreen,
        obs: &Observation,
        target: &str,
        fallback: usize,
    ) -> BotAction {
        if self.submenu_homing.take() == Some(screen) {
            let offset = Self::submenu_card_offset(obs, screen, target).unwrap_or(fallback);
            self.seq.push_n(BotAction::DpadRight, offset);
            self.seq.push(BotAction::Confirm.with_wait(1600));
        } else {
            self.submenu_homing = Some(screen);
            self.seq.push_n(BotAction::DpadLeft, 8);
            self.seq.push(BotAction::DpadLeft.with_wait(350));
        }
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    fn buy_go_normal(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuySortOpen;
                BotAction::Wait(300)
            }
            StudScreen::ContractHome => self.enter_submenu_tile(screen, obs, "普通球员", 3),
            StudScreen::MainMenu => {
                self.phase = Phase::BuyGoContract;
                BotAction::Wait(200)
            }
            _ => self.wait(),
        }
    }

    fn buy_sort_open(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SortPopup => {
                self.phase = Phase::BuySortNavigate;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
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
                self.phase = Phase::BuyPick;
                BotAction::Wait(300)
            }
            StudScreen::SortPopup => match sort_arrow_up(obs) {
                Some(false) if self.sort_flips < 2 => {
                    self.sort_flips += 1;
                    BotAction::PressY
                }
                _ => {
                    self.phase = Phase::BuySortClose;
                    BotAction::Confirm
                }
            },
            _ => self.wait(),
        }
    }

    fn buy_sort_close(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractPlayerList => {
                self.phase = Phase::BuyPick;
                BotAction::Wait(400)
            }
            StudScreen::SortPopup => {
                self.phase = Phase::BuyPick;
                BotAction::Back
            }
            _ => self.wait(),
        }
    }

    fn buy_pick(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SortPopup => {
                self.phase = Phase::BuySortConfirm;
                BotAction::Wait(300)
            }
            StudScreen::ContractHome => {
                self.phase = Phase::BuyGoNormal;
                BotAction::Wait(300)
            }
            StudScreen::ContractPlayerList => {
                if !self.prepare_next_purchase() {
                    return self.buy_finish();
                }
                // 归顶（2 次上足以确保回到首行，避免盲按 9 次触发静态菜单误判）→ 第 1 张（门将）/ 下 1 格第 2 张（非门将）→ A。
                self.seq.push_n(BotAction::DpadUp, 2);
                if !self.buying_gk {
                    self.seq.push(BotAction::DpadDown);
                }
                self.seq.push(BotAction::Confirm);
                self.acquired_counted = false;
                self.transaction_review_since = None;
                self.phase = Phase::BuyDetail;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    fn buy_detail(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::ContractDetail => {
                self.phase = Phase::BuyPayment;
                BotAction::Confirm
            }
            StudScreen::PaymentConfirm => {
                self.phase = Phase::BuyPayment;
                BotAction::Wait(300)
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
                self.phase = Phase::BuyDetail;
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
                if self.transaction_sent_at.is_some() {
                    // The distinctive signed-player next footer can confirm a
                    // missed receipt, but a partially read detail cannot.
                    if !verified_post_acquire_footer(obs) {
                        return self.await_transaction_receipt();
                    }
                    self.transaction_sent_at = None;
                    self.count_acquired_once();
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
            StudScreen::MainMenu => self.seq.enter_main_menu_tile(obs, "我的球队", 1, 1800),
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
            StudScreen::MyTeamHome => self.enter_submenu_tile(screen, obs, "球员", 1),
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

    fn train_filter_position(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PositionFilter => {
                self.phase = Phase::TrainPositionSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "最佳位置") {
                    return action;
                }
                // 筛选：上×9 归位 → 下×3（最佳位置）→ A。
                // 保持在 TrainFilterPosition 直到真正进入 PositionFilter，避免误分类/未进子页时被跳步。
                self.seq.push_n(BotAction::DpadUp, 9);
                self.seq.push_n(BotAction::DpadDown, 3);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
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
                self.phase = Phase::TrainTrainingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "培育") {
                    return action;
                }
                // 筛选：上×9 归位 → 下×9（培育）→ A。
                // 保持在 TrainFilterTraining 直到真正进入 TrainingFilter。
                self.seq.push_n(BotAction::DpadUp, 9);
                self.seq.push_n(BotAction::DpadDown, 9);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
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
                self.phase = Phase::TrainRatingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "球员评价") {
                    return action;
                }
                // 筛选：上×9 归位 → 下×10（球员评价）→ A。
                // 保持在 TrainFilterRating 直到真正进入 RatingFilter。
                self.seq.push_n(BotAction::DpadUp, 9);
                self.seq.push_n(BotAction::DpadDown, 10);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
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
                    let visible = read_visible_player_count(obs).unwrap_or(50);
                    self.train_remaining = visible.clamp(0, 50);
                    self.list_player_count = self.train_remaining;
                    self.list_count_exact = read_visible_player_count(obs).is_some();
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
                self.transaction_review_since = None;
                self.skill_result_recorded = false;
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
                if !verified_skill_receipt(obs) {
                    return self.await_transaction_receipt();
                }
                self.transaction_review_since = None;
                if self.transaction_sent_at.take().is_some() && !self.skill_result_recorded {
                    self.skill_result_recorded = true;
                    self.skill_completed = true;
                    let name =
                        read_skill_result_name(obs).unwrap_or_else(|| "未知技巧".to_string());
                    *self.skill_results.entry(name).or_insert(0) += 1;
                }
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
                    self.trained_runs += 1;
                    self.consecutive_skips = 0;
                    if self.train_remaining > 0 {
                        self.train_remaining -= 1;
                    }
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
                self.skill_completed = false;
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
        *self = Self::new_with_mode(training, chain);
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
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
        self.submenu_homing = None;
        self.clear_dialog_navigation();
        true
    }

    fn clear_dialog_navigation(&mut self) {
        self.seq.clear();
        self.seq_screen = None;
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        let screen = classify_stud(obs);
        self.transaction_sent_at.is_some() || self.transaction_review_since.is_some()
            || matches!(screen, StudScreen::AcquiredPopup | StudScreen::PaymentConfirm
                | StudScreen::SkillResult | StudScreen::SkillConfirm)
            || (!self.training && screen == StudScreen::PostAcquireDetail)
            || (self.training && owns_training_menu(obs))
    }

    fn wants_fresh_ocr(&self) -> bool {
        self.seq.is_empty() && (matches!(self.phase, Phase::BuyPayment | Phase::BuyAcquired
            | Phase::TrainSkillConfirm | Phase::TrainSkillResult) || self.submenu_homing.is_some() || (self.training
            && matches!(self.phase, Phase::TrainOpenAction | Phase::TrainOpenFilter
                | Phase::TrainFilterComplete | Phase::TrainApplied | Phase::TrainPickPlayer
                | Phase::TrainPlayerDetail | Phase::TrainPlayerActions)))
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.ensure_cfg(cfg);
        if self.transaction_sent_at.is_none() && self.transaction_review_since
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            self.clear_dialog_navigation();
            return self.abort("未能确认技巧工坊付款或随机技能卡焦点，已停止以避免误操作");
        }
        if (obs.evidence_stale || obs.mostly_black)
            && matches!(self.phase, Phase::BuyPayment | Phase::BuyAcquired
                | Phase::TrainSkillConfirm | Phase::TrainSkillResult) {
            return if self.transaction_sent_at.is_some() { self.await_transaction_receipt() }
                else { BotAction::Wait(350) };
        }
        let mut screen = if self.training { classify_training_stud(obs) } else { classify_stud(obs) };
        if self.training && !self.stop_requested && training_inventory_exhausted(obs) {
            // No input, no alternate token and no success count. Also works
            // when the user restarts while the shortage modal is still open.
            self.clear_dialog_navigation();
            return self.finish_training(TrainingEnd::InsufficientSkillCards);
        }
        if self.transaction_sent_at.is_some() {
            if self.stop_requested { return BotAction::Nothing; }
            return if self.training { self.train_skill_result(screen, obs) }
                else { self.buy_acquired(screen, obs) };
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
            let target = match self.phase {
                Phase::BuyGoContract => Some("合约"),
                Phase::TrainGoMyTeam => Some("我的球队"),
                _ => None,
            };
            if page == PageKind::MainMenu
                || (self.seq.main_menu_lowered() && target.is_some_and(|label|
                    crate::hub_tiles::main_menu_tile_offset(obs, label).is_some()))
            {
                screen = StudScreen::MainMenu;
            }
        }
        if self.submenu_homing.is_some_and(|home| home != screen) {
            self.submenu_homing = None;
            self.seq.clear();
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
        // G07：启动引导——停在别的模块页时 B 收敛回主菜单；本模块流程页
        // （合约/球员列表/筛选/培训页）命中即跳过，半途续接。
        // Stud 没有共享比赛页磁贴行，`is_match_hub` 恒 false（只收到主菜单）。
        if let Some(a) = self.guide.step(
            screen == StudScreen::MainMenu,
            screen != StudScreen::Unknown,
            // 其他模块残留页的词证据（联赛站位/物品页、周活动、天梯专有词）。
            obs.contains_joined("整体实力")
                || obs.contains_joined("我的联赛物品")
                || obs.contains_joined("活动列表")
                || obs.contains_joined("挑战清单")
                || obs.contains_joined("对阵AI")
                || obs.contains_joined("对阵玩家")
                || obs.contains_joined("天梯"),
            false,
            false,
        ) {
            return a;
        }
        // 熔断（B11）：按墙钟计——流程总时长 / 同屏停滞 / 无实质进展。
        // 旧实现按 tick 计，且排空拍不计、单拍墙钟远超 200ms，熔断比 C# 松 2~5 倍。
        let now = Instant::now();
        if self.started_at.is_none() {
            self.started_at = Some(now);
            self.screen_since = Some(now);
            self.last_progress_at = Some(now);
        }
        if let Some(started) = self.started_at {
            if now.duration_since(started) > MAX_ROUNDS_DURATION {
                return self.abort("流程轮数超限");
            }
        }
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
            Phase::BuySortOpen => self.buy_sort_open(screen),
            Phase::BuySortNavigate => self.buy_sort_navigate(screen),
            Phase::BuySortConfirm => self.buy_sort_confirm(screen, obs),
            Phase::BuySortClose => self.buy_sort_close(screen),
            Phase::BuyPick => self.buy_pick(screen),
            Phase::BuyDetail => self.buy_detail(screen),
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
                self.train_filter_reset(screen, cfg.stud_training.train_goalkeepers)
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
mod is_at_menu_tests {
    use super::StudScenario;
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

    fn detail_frame(purchase: bool) -> Observation {
        let mut o = obs(&["球员动作", "切换显示", "能力点", "卡牌类型"]);
        o.words[0].x = 0.28; o.words[0].y = 0.92; o.words[0].w = 0.07;
        o.words[1].x = 0.55; o.words[1].y = 0.92; o.words[1].w = 0.08;
        o.probes.has_pixels = true;
        if purchase {
            o.probes.blue_advance_button = true;
            let mut left = w("下-"); left.x = 0.87; left.y = 0.92; left.w = 0.02;
            let mut right = w("步"); right.x = 0.90; right.y = 0.92; right.w = 0.02;
            o.words.extend([left,right]);
        } else {
            let mut back = w("返回"); back.x = 0.07; back.y = 0.92; back.w = 0.04;
            o.words.push(back);
        }
        o
    }

    #[test]
    fn release_replay_stud_purchase_split_next_is_owned_and_advances_without_generic_footer() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let o = detail_frame(true);
        assert_eq!(super::classify_stud(&o), super::StudScreen::PostAcquireDetail);
        let mut s = StudScenario::buy();
        s.ensure_cfg(&cfg);
        let remaining = (s.gk_left, s.outfield_left);
        assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        assert_eq!((s.gk_left, s.outfield_left), remaining);
        s.phase = super::Phase::BuyPostAcquire;
        assert!(s.suppress_popup_brain(&o));
        let mut engine = crate::engine::BotEngine::new(cfg);
        engine.register(Box::new(s));
        assert_eq!(engine.active_scenario_id(), Some("intlstudbuy"));
        assert_eq!(*engine.tick(&o).inner(), BotAction::Confirm);
        let mut wrong = detail_frame(true);
        wrong.probes.blue_advance_button = false;
        assert_ne!(super::classify_stud(&wrong), super::StudScreen::PostAcquireDetail);
        let mut wrong = detail_frame(true);
        wrong.words.push(w("付款确认"));
        assert_eq!(super::classify_stud(&wrong), super::StudScreen::PaymentConfirm);
        let mut wrong = detail_frame(true);
        wrong.words[0].y = 0.2;
        assert_ne!(super::classify_stud(&wrong), super::StudScreen::PostAcquireDetail);
        assert_eq!(super::classify_stud(&detail_frame(false)), super::StudScreen::TrainingPlayerDetail);
    }

    // v4.1.4 field report: Tiny did not provide both small capacity-header
    // tokens on the owned-player list although card boxes were present. The
    // same layout and footer are present on the checked-in stud screenshots.
    fn training_list_without_capacity() -> Observation {
        let mut o = obs(&[]);
        o.probes.has_pixels = true;
        for (label, x, y) in [("球员", 0.081, 0.087), ("返回", 0.086, 0.925),
                              ("动作", 0.284, 0.925), ("切换显示", 0.552, 0.925),
                              ("等级1/49", 0.196, 0.285)] {
            let mut word = w(label);
            word.x = x; word.y = y; word.w = 0.055; word.h = 0.024;
            o.words.push(word);
        }
        o.detects.push(crate::Detect { c: 0, s: 0.974, x: 0.084, y: 0.213,
            w: 0.094, h: 0.111 });
        o.detects.push(crate::Detect { c: 0, s: 0.976, x: 0.517, y: 0.545,
            w: 0.093, h: 0.110 });
        o
    }

    #[test]
    fn release_replay_stud_training_missing_capacity_header_keeps_list_and_quota() {
        use crate::BotAction;
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_count = 10;
        cfg.stud_training.skill_card_all = false;
        let list = training_list_without_capacity();
        assert_eq!(super::classify_stud(&list), super::StudScreen::Unknown);
        assert_eq!(super::classify_training_stud(&list), super::StudScreen::SquadList);
        assert!(super::owns_training_menu(&list));
        assert_eq!(super::read_visible_player_count(&list), None);
        // Startup on owned list still goes through filters, not direct skill spend.
        let mut s = StudScenario::train();
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(300));
        assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
        assert_eq!(s.phase, super::Phase::TrainOpenFilter);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
        assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
        // An early detail after applying filters goes back once, then the
        // recognized list initializes its index and continues with X at detail.
        let mut s = StudScenario::train();
        s.ensure_cfg(&cfg);
        s.phase = super::Phase::TrainApplied;
        let detail = detail_frame(false);
        assert_eq!(s.step(&detail, &cfg), BotAction::Back);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
        assert_eq!(s.phase, super::Phase::TrainPickPlayer);
        assert_eq!(s.train_remaining, 10);
        assert_eq!(s.trained_runs, 0);
        assert_eq!(s.step(&detail, &cfg), BotAction::Wait(300));
        let mut engine = crate::engine::BotEngine::new(cfg);
        engine.register(Box::new(s));
        assert_eq!(*engine.tick(&detail).inner(), BotAction::PressX);
    }

    #[test]
    fn release_replay_stud_training_ignored_x_is_bounded() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let list = training_list_without_capacity();
        let mut s = StudScenario::train();
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(300));
        for _ in 0..2 {
            assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
            assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
        }
        assert_eq!(*s.step(&list, &cfg).inner(), BotAction::PressX);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
        assert_eq!(s.aborted_reason(), Some("球员列表动作菜单未打开"));
    }

    #[test]
    fn release_replay_stud_training_list_fallback_rejects_overlay_detail_or_incomplete_frame() {
        let mut list = training_list_without_capacity();
        list.evidence_stale = true;
        assert!(!super::verified_training_squad_list(&list));
        list.evidence_stale = false;
        list.mostly_black = true;
        assert!(!super::verified_training_squad_list(&list));
        list.mostly_black = false;
        list.probes.dialog_panel_on_black = true;
        assert!(!super::verified_training_squad_list(&list));
        assert!(!super::verified_training_squad_list(&detail_frame(false)));
        assert!(!super::verified_training_squad_list(&detail_frame(true)));
        let mut no_card = training_list_without_capacity();
        no_card.detects.clear();
        assert!(!super::verified_training_squad_list(&no_card));
        let mut overlay = training_list_without_capacity();
        let mut words = overlay.words.clone();
        words.push(w("选择视图"));
        words.push(w("取消"));
        overlay.replace_words(words);
        assert!(!super::verified_training_squad_list(&overlay));
        let mut buy = training_list_without_capacity();
        let mut words = buy.words.clone();
        words.push(w("普通球员"));
        buy.replace_words(words);
        assert!(!super::verified_training_squad_list(&buy));
    }

    #[test]
    fn release_replay_stud_training_detail_footer_alone_is_not_ready() {
        use crate::BotAction;
        let mut s = StudScenario::train();
        s.phase = super::Phase::TrainGoPlayers;
        let cfg = v2_core::AppConfig::default();
        let mut transition = detail_frame(false);
        let words = transition.words.iter().filter(|w| w.text != "能力点" && w.text != "卡牌类型").cloned().collect();
        transition.replace_words(words);
        assert_eq!(super::classify_stud(&transition), super::StudScreen::TrainingPlayerDetail);
        assert_eq!(super::classify_training_stud(&transition), super::StudScreen::Unknown);
        assert!(!super::owns_training_menu(&transition));
        assert!(matches!(s.step(&transition, &cfg), BotAction::Wait(_)));
    }

    #[test]
    #[ignore = "requires local screenshot and OCR model assets"]
    fn actual_training_list_missing_capacity_and_transition_both_tiers() {
        use crate::{BotAction, popup_brain::PopupBrain, probes::compute_screen_probes};
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Frame, Ep, Vision, VisionOptions,
            YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let model = root.join("src/EfootballBot/models");
        let samples = root.join("tests/EfootballBot.Tests/TestData/stud");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut v = Vision::from_models_dir(&model, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            let mut read = |path: &std::path::Path| {
                let (bgra,w,h)=load_image_bgra(path).unwrap();
                let frame=Frame{bgra,w,h,stride:w*4,dbg:String::new()};
                let words=v.recognize(&frame.as_bgra()).unwrap();
                let detects=v.detect(&frame.as_bgra(),YOLO_DEFAULT_SCORE_THRESH,YOLO_DEFAULT_IOU_THRESH).unwrap();
                let mut o=Observation{probes:compute_screen_probes(&frame,&words),
                    mostly_black:frame.mostly_black(),width:w,height:h,words,detects,..Default::default()};
                PopupBrain::observe_buttons(&mut o,&frame);
                o
            };
            let mut cfg = v2_core::AppConfig::default();
            cfg.stud_training.skill_card_count = 10;
            for name in ["stud_15_squad_list.png", "stud_25_squad_after_filter.png"] {
                let mut list=read(&samples.join(name));
                let words = list.words.iter().filter(|w| !(w.y < 0.18 && w.x > 0.5)).cloned().collect();
                list.replace_words(words);
                assert!(super::verified_training_squad_list(&list), "{tier:?} {name}");
                assert_eq!(super::classify_training_stud(&list), super::StudScreen::SquadList);
                assert!(super::owns_training_menu(&list));
                let mut s = StudScenario::train();
                s.ensure_cfg(&cfg);
                s.phase = super::Phase::TrainApplied;
                assert_eq!(s.step(&list, &cfg), BotAction::Wait(500));
                assert_eq!(s.train_remaining, 10);
            }
            if let Ok(path) = std::env::var("STUD_REPLAY_TRANSITION") {
                let transition = read(std::path::Path::new(&path));
                assert_ne!(super::classify_training_stud(&transition), super::StudScreen::TrainingPlayerDetail, "{tier:?}");
                assert!(!super::owns_training_menu(&transition), "{tier:?}");
            }
        }
    }

    #[test]
    fn release_replay_stud_training_filter_done_needs_current_focus_before_confirm() {
        use crate::BotAction;
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_count = 10;
        let mut filter = obs(&["筛选", "俱乐部球队", "完成"]);
        filter.probes.has_pixels = true;
        filter.words[2].x = 0.47;
        filter.words[2].y = 0.92;
        filter.words[2].w = 0.06;
        filter.words[2].h = 0.02;
        let mut s = StudScenario::train();
        s.ensure_cfg(&cfg);
        s.phase = super::Phase::TrainFilterComplete;
        assert_eq!(s.step(&filter, &cfg), BotAction::DpadDown);
        assert_eq!(s.phase, super::Phase::TrainFilterComplete);
        filter.probes.stud_filter_focus_y = Some(0.93);
        assert_eq!(*s.step(&filter, &cfg).inner(), BotAction::Confirm);
        assert_eq!(s.phase, super::Phase::TrainApplied);
        assert!(matches!(s.step(&training_list_without_capacity(), &cfg), BotAction::Wait(_)));
        assert_eq!(s.phase, super::Phase::TrainPickPlayer);
    }

    #[test]
    fn release_replay_stud_training_rejoins_filtered_list_and_dispatches_x_from_player_detail() {
        use crate::BotAction;
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_count = 1;
        let o = detail_frame(false);
        assert!(super::owns_training_menu(&o));
        let mut s = StudScenario::train();
        s.ensure_cfg(&cfg);
        assert_eq!(s.step(&o, &cfg), BotAction::Back);
        assert_eq!(s.trained_runs, 0);
        assert_eq!(s.step(&detail_frame(true), &cfg), BotAction::Confirm);
        assert_eq!(s.trained_runs, 0);
        s.phase = super::Phase::TrainApplied;
        assert_eq!(s.step(&o, &cfg), BotAction::Back);
        assert_eq!(s.phase, super::Phase::TrainApplied);
        let list = obs(&["储备球员", "数量"]);
        assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_)));
        assert_eq!(s.phase, super::Phase::TrainPickPlayer);
        assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
        assert_eq!(s.phase, super::Phase::TrainPlayerDetail);
        let mut engine = crate::engine::BotEngine::new(cfg);
        engine.register(Box::new(s));
        assert_eq!(engine.active_scenario_id(), Some("intlstudtrain"));
        assert_eq!(*engine.tick(&o).inner(), BotAction::PressX);
    }

    #[test]
    fn release_replay_stud_purchase_receipt_detail_list_chain_counts_once() {
        use crate::BotAction;
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.buy_goalkeeper_count = 0;
        cfg.stud_training.buy_outfield_count = 1;
        let mut s = StudScenario::buy();
        s.ensure_cfg(&cfg);
        s.buying_gk = false;
        s.phase = super::Phase::BuyAcquired;
        s.transaction_sent_at = Some(std::time::Instant::now());
        let mut receipt = obs(&["获得", "OK", "在我的球队球员查看新球员"]);
        receipt.probes.has_pixels = true;
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert_eq!(s.outfield_left, 0);
        s.step(&receipt, &cfg);
        s.step(&receipt, &cfg);
        assert_eq!(s.outfield_left, 0);
        let detail = detail_frame(true);
        if s.phase == super::Phase::BuyAcquired {
            s.step(&detail, &cfg);
        }
        assert_eq!(s.step(&detail, &cfg), BotAction::Confirm);
        let list = obs(&["普通球员", "排序", "筛选"]);
        s.step(&list, &cfg);
        assert!(s.should_stop());
        assert!(s.goal_completed());
    }

    fn stock_frame(right: &str) -> Observation {
        let mut o = obs(&["技巧训练", "附加技巧", "技巧列表"]);
        o.probes.has_pixels = true;
        let mut left = w("40"); left.x = 0.59; left.y = 0.055; left.w = 0.028;
        let mut random = w(right); random.x = 0.72; random.y = 0.055; random.w = 0.02;
        o.words.extend([left, random]);
        o
    }

    fn transaction_words(training: bool) -> Vec<Word> {
        let at = |text, x, y, w, h| Word { text: String::from(text), x, y, w, h, score: 0.96 };
        vec![
            at(if training { "执行训练课" } else { "付款确认" }, 0.43, 0.326, 0.14, 0.042),
            at(if training { "将使用随机技巧代币" } else { "使用GP签下这名球员" },
                0.39, 0.434, 0.24, 0.021),
            at(if training { "×1" } else { "0" }, 0.50, 0.537, 0.025, 0.027),
            at("取消", 0.485, 0.636, 0.035, 0.030),
        ]
    }

    #[test]
    fn release_replay_stud_public_transactions_require_intent_and_current_focus() {
        use crate::probes::compute_screen_probes;
        use v2_vision::{load_image_bgra, Frame};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData/stud");
        for (training, name) in [(false, "stud_09_payment.png"), (true, "stud_32_skill_confirm.png")] {
            let (bgra, w, h) = load_image_bgra(&root.join(name)).unwrap();
            let mut frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
            // OCR boxes are annotated to the actual public fixture. Its
            // native pixels prove the initial blue cancel state.
            let words = transaction_words(training);
            if !training {
                let mut incomplete = words.clone();
                let zero = incomplete.remove(2);
                let recover = |text: &str| crate::probes::recover_free_gp_focus(&frame, &incomplete,
                    |_| Some(Word { text: text.into(), ..zero.clone() }));
                assert_eq!(recover("0"), Some(false));
                // Exercise the complete free purchase with actual public pixels
                // for Cancel, then a synthetic focus-only change preserving the
                // GP icon and amount ink. No real consumption or game input.
                let mut selected = Frame { bgra: frame.bgra.clone(), w, h, stride: w*4, dbg: String::new() };
                for y in h*51/100..h*585/1000 {
                    for x in w*34/100..w*66/100 {
                        let i=((y*w+x)*4) as usize;
                        let px=&mut selected.bgra[i..i+4];
                        if px[0]>180 && px[1]>180 && px[2]>180 && px[0].abs_diff(px[2])<30 {
                            px.copy_from_slice(&[243,150,33,255]);
                        } else if px[0]<110 && px[1]<110 && px[2]<110 {
                            px.copy_from_slice(&[245,245,245,255]);
                        }
                    }
                }
                for y in h*61/100..h*69/100 {
                    for x in w*34/100..w*66/100 {
                        let i=((y*w+x)*4) as usize;
                        selected.bgra[i..i+4].copy_from_slice(&[245,245,245,255]);
                    }
                }
                let mut first=Observation { words: incomplete.clone(), probes: compute_screen_probes(&frame, &incomplete), ..Default::default() };
                first.probes.stud_transaction_focus = recover("0");
                let mut after=Observation { words: incomplete.clone(), probes: compute_screen_probes(&selected, &incomplete), ..Default::default() };
                after.probes.stud_transaction_focus = crate::probes::recover_free_gp_focus(&selected,&incomplete,
                    |_| Some(Word { text: "0".into(), ..zero.clone() }));
                assert_eq!(after.probes.stud_transaction_focus, Some(true));
                let mut cfg=v2_core::AppConfig::default();
                cfg.stud_training.buy_goalkeeper_count=0; cfg.stud_training.buy_outfield_count=1;
                let mut s=StudScenario::buy(); s.ensure_cfg(&cfg); s.buying_gk=false;
                s.phase=super::Phase::BuyPayment;
                let initial=s.remaining();
                assert_eq!(s.step(&first,&cfg),crate::BotAction::DpadUp.with_wait(500));
                assert_eq!(s.step(&first,&cfg),crate::BotAction::DpadUp.with_wait(500));
                after.evidence_stale=true;
                assert!(!s.step(&after,&cfg).is_confirm());
                after.evidence_stale=false;
                assert_eq!(s.step(&after,&cfg),crate::BotAction::Confirm);
                assert!(!s.step(&after,&cfg).is_confirm());
                assert_eq!(s.remaining(),initial);
                let mut receipt=obs(&["获得球员", "OK", "在我的球队球员查看新球员"]);
                receipt.probes.has_pixels=true;
                assert_eq!(s.step(&receipt,&cfg),crate::BotAction::Confirm);
                assert_eq!(s.outfield_left,0);
                let _=s.step(&receipt,&cfg);
                assert_eq!(s.outfield_left,0);
                let mut paid_pixels = Frame { bgra: frame.bgra.clone(), w, h, stride: w * 4, dbg: String::new() };
                for y in h*54/100..h*55/100 {
                    let offset = (y * w + w*53/100) as usize * 4;
                    paid_pixels.bgra[offset..offset+12].fill(0);
                }
                assert_eq!(crate::probes::recover_free_gp_focus(&paid_pixels, &incomplete,
                    |_| panic!("extra digit must not be cropped away")), None);
                for bad in ["O","Go","1","00","10","1,000","-0"] {
                    assert_eq!(recover(bad), None);
                }
                for bad in ["10", "1,000", "-0", "０１", "100GP"] {
                    let mut paid = words.clone();
                    paid[2].text = bad.into();
                    assert_eq!(compute_screen_probes(&frame, &paid).stud_transaction_focus, None);
                    assert_eq!(crate::probes::recover_free_gp_focus(&frame, &paid, |_| panic!("paid reread")), None);
                }
            }
            assert_eq!(compute_screen_probes(&frame, &words).stud_transaction_focus,
                Some(false), "{name}");
            let mut wrong = words.clone();
            wrong[1].text = if training { "将使用选择技巧代币" } else { "消耗我的联赛积分" }.into();
            assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
            wrong = words.clone();
            wrong[2].text = "100".into();
            assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
            wrong = words.clone();
            wrong.push(wrong[2].clone());
            assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
            assert_eq!(compute_screen_probes(&frame, &words[..3]).stud_transaction_focus, None);
            // Simulated post-direction focus on the same public layout. Change
            // only the two button fills; no claim of a second live screenshot.
            for (ya, yb, color) in [(0.51, 0.585, [243,150,33,255]),
                (0.61, 0.69, [245,245,245,255])] {
                for y in (ya * h as f32) as usize..(yb * h as f32) as usize {
                    for x in (w as usize * 34 / 100)..(w as usize * 66 / 100) {
                        let i = (y * w as usize + x) * 4;
                        frame.bgra[i..i+4].copy_from_slice(&color);
                    }
                }
            }
            assert_eq!(compute_screen_probes(&frame, &words).stud_transaction_focus, Some(true), "{name}");
            assert_eq!(compute_screen_probes(&frame, &wrong).stud_transaction_focus, None);
        }
    }

    #[test]
    fn release_replay_stud_transactions_do_not_retry_consume_or_count_ambiguous_results() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        for training in [false, true] {
            let mut s = if training { StudScenario::train() } else { StudScenario::buy() };
            s.ensure_cfg(&cfg);
            s.phase = if training { super::Phase::TrainSkillConfirm } else { super::Phase::BuyPayment };
            let mut o = Observation { words: transaction_words(training), ..Default::default() };
            o.probes.has_pixels = true;
            o.probes.stud_transaction_focus = Some(false);
            let before = (s.remaining(), s.trained_runs());
            assert_eq!(s.step(&o, &cfg), BotAction::DpadUp.with_wait(500));
            assert!(s.wants_fresh_ocr());
            assert!(s.seq.is_empty());
            assert_eq!(s.step(&o, &cfg), BotAction::DpadUp.with_wait(500));
            o.probes.stud_transaction_focus = None;
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(350));
            o.probes.stud_transaction_focus = Some(true);
            o.evidence_stale = true;
            assert!(!s.step(&o, &cfg).is_confirm());
            o.evidence_stale = false;
            assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(500));
            let wrong = if training { obs(&["技巧训练", "物品不足", "无法执行动作", "OK"]) }
                else { obs(&["获得奖励", "OK"]) };
            assert!(!s.step(&wrong, &cfg).is_confirm());
            assert_eq!((s.remaining(), s.trained_runs()), before);
            s.fast_forward_clock(std::time::Duration::from_secs(13));
            assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
            assert!(s.should_stop() && !s.goal_completed());
            assert_eq!((s.remaining(), s.trained_runs()), before);
        }
    }

    #[test]
    fn release_replay_stud_prior_receipts_and_oscillating_focus_do_not_count() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let mut s = StudScenario::buy();
        s.ensure_cfg(&cfg);
        s.phase = super::Phase::BuyAcquired;
        let before = s.remaining();
        let mut generic = obs(&["获得奖励", "OK"]);
        generic.probes.has_pixels = true;
        assert!(!s.step(&generic, &cfg).is_confirm());
        let mut prior = obs(&["获得球员", "OK", "在我的球队球员查看新球员"]);
        prior.probes.has_pixels = true;
        assert_eq!(s.step(&prior, &cfg), BotAction::Confirm);
        assert_eq!(s.remaining(), before);
        let mut s = StudScenario::buy();
        s.ensure_cfg(&cfg);
        s.phase = super::Phase::BuyPayment;
        let mut o = Observation { words: transaction_words(false), ..Default::default() };
        o.probes.has_pixels = true;
        assert_eq!(s.step(&o, &cfg), BotAction::Wait(350));
        assert!(s.suppress_popup_brain(&obs(&[])));
        assert!(!s.step(&obs(&[]), &cfg).is_confirm());
        s.fast_forward_clock(std::time::Duration::from_secs(13));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop() && !s.goal_completed());
    }

    #[test]
    fn release_replay_stud_skill_card_shortage_stops_without_input_or_completion() {
        use crate::BotAction;
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_count = 1;
        cfg.stud_training.skill_card_all = false;
        let mut zero = stock_frame("0");
        // Even queued input must be discarded before it can press A.
        let mut s = StudScenario::train();
        s.ensure_cfg(&cfg);
        s.phase = super::Phase::TrainSkillPage;
        s.seq.push(BotAction::Confirm);
        assert_eq!(super::random_skill_stock(&zero), Some(0));
        assert_eq!(s.step(&zero, &cfg), BotAction::Nothing);
        assert!(s.should_stop() && !s.goal_completed());
        assert_eq!(s.trained_runs(), 0);
        assert_eq!(s.train_remaining, 1);
        assert!(s.seq.is_empty());
        assert!(s.stop_reason().unwrap().contains("技能卡数量不足"));
        // A foreground error over the chooser is not a successful skill result.
        let mut shortage = obs(&["技巧训练", "选择要使用的物品", "无法执行动作", "物品不足。", "OK", "取消"]);
        shortage.probes.has_pixels = true;
        shortage.probes.dialog_panel_on_black = true;
        assert!(super::skill_card_shortage(&shortage));
        let mut scenario = StudScenario::train();
        scenario.phase = super::Phase::TrainSkillConfirm;
        let mut bot = crate::engine::BotEngine::new(cfg.clone());
        bot.register(Box::new(scenario));
        assert_eq!(*bot.tick(&shortage).inner(), BotAction::Nothing);
        let side = bot.poll_side_channels();
        assert!(side.stop_requested);
        // Positive and incomplete observations must not be mistaken for zero.
        assert_eq!(super::random_skill_stock(&stock_frame("20")), Some(20));
        assert_eq!(super::random_skill_stock(&stock_frame("?")), None);
        let mut missing = stock_frame("0");
        missing.words.remove(3);
        assert_eq!(super::random_skill_stock(&missing), None);
        let mut wrong = stock_frame("0");
        wrong.words[4].y = 0.5;
        assert_eq!(super::random_skill_stock(&wrong), None);
        zero.evidence_stale = true;
        assert_eq!(super::random_skill_stock(&zero), None);
        assert!(!super::skill_card_shortage(&obs(&["技巧训练", "选择要使用的物品", "OK"])));
        assert!(!super::skill_card_shortage(&obs(&["无法执行动作", "物品不足", "OK"])));
        let mut buy = StudScenario::buy();
        let _ = buy.step(&shortage, &cfg);
        assert!(!buy.should_stop());
    }

    // Local-only actual screenshot replay. Never check private files in.
    #[test]
    #[ignore = "requires local private frames and ONNX Runtime"]
    fn stud_private_real_detail_replay() {
        use crate::{BotAction, popup_brain::PopupBrain, probes::compute_screen_probes};
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Frame, Ep, Vision, VisionOptions,
            YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH};
        let models = std::env::var("STUD_REPLAY_MODELS").unwrap();
        let purchase = std::env::var("STUD_REPLAY_PURCHASE").unwrap();
        let training = std::env::var("STUD_REPLAY_TRAINING").unwrap();
        let filter = std::env::var("STUD_REPLAY_FILTER").unwrap();
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            assert!(vision.has_ocr() && vision.ocr_tier() == tier && vision.yolo.is_some());
            let mut read = |path: &str| {
                let (bgra,w,h)=load_image_bgra(std::path::Path::new(path)).unwrap();
                let frame=Frame{bgra,w,h,stride:w*4,dbg:String::new()};
                let words=vision.recognize(&frame.as_bgra()).unwrap();
                let detects=vision.detect(&frame.as_bgra(),YOLO_DEFAULT_SCORE_THRESH,YOLO_DEFAULT_IOU_THRESH).unwrap();
                let mut o=Observation{probes:compute_screen_probes(&frame,&words),
                    mostly_black:frame.mostly_black(),width:w,height:h,words,detects,..Default::default()};
                PopupBrain::observe_buttons(&mut o,&frame);
                o
            };
            let p=read(&purchase);
            assert_eq!(super::classify_stud(&p),super::StudScreen::PostAcquireDetail);
            let cfg=v2_core::AppConfig::default();
            let mut buy=StudScenario::buy(); buy.ensure_cfg(&cfg); buy.phase=super::Phase::BuyPostAcquire;
            let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(buy));
            assert_eq!(*bot.tick(&p).inner(),BotAction::Confirm);
            let t=read(&training);
            assert_eq!(super::classify_stud(&t),super::StudScreen::TrainingPlayerDetail);
            let mut train=StudScenario::train(); train.ensure_cfg(&cfg); train.phase=super::Phase::TrainPlayerDetail;
            let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
            assert_eq!(*bot.tick(&t).inner(),BotAction::PressX);
            let mut train=StudScenario::train(); train.ensure_cfg(&cfg); train.phase=super::Phase::TrainApplied;
            let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
            assert_eq!(*bot.tick(&t).inner(),BotAction::Back);
            let f=read(&filter);
            assert_eq!(super::classify_stud(&f),super::StudScreen::Filter);
            assert!(super::owns_training_menu(&f));
            if let Ok(path) = std::env::var("STUD_REPLAY_SHORTAGE") {
                let o=read(&path);
                assert!(super::skill_card_shortage(&o));
                let mut train=StudScenario::train(); train.ensure_cfg(&cfg);
                train.phase=super::Phase::TrainSkillItem;
                let mut bot=crate::engine::BotEngine::new(cfg.clone()); bot.register(Box::new(train));
                assert_eq!(*bot.tick(&o).inner(),BotAction::Nothing);
                assert!(bot.poll_side_channels().stop_requested);
            }
        }
    }

    #[test]
    fn player_actions_skips_homing_only_when_first_row_is_white() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        for first_focused in [false, true] {
            let mut s = StudScenario::train();
            s.phase = super::Phase::TrainPlayerActions;
            let mut frame = obs(&["球员动作", "技巧训练", "取消"]);
            frame.probes.stud_player_actions_first_focused = first_focused;
            if !first_focused {
                for _ in 0..9 {
                    assert_eq!(s.step(&frame, &cfg), BotAction::DpadUp);
                }
            }
            assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown);
            assert_eq!(s.step(&frame, &cfg), BotAction::DpadDown);
            assert_eq!(s.step(&frame, &cfg), BotAction::Confirm);
        }
    }

    #[test]
    fn owned_player_actions_keeps_directional_sequence_in_engine() {
        use crate::BotAction;
        let mut scenario = StudScenario::train();
        scenario.phase = super::Phase::TrainPlayerActions;
        let mut engine = crate::engine::BotEngine::new(v2_core::AppConfig::default());
        engine.register(Box::new(scenario));
        let mut frame = obs(&["球员动作", "等级训练", "误读标签"]);
        frame.words[0].x = 0.54;
        frame.words[1].x = 0.54;
        frame.words[1].y = 0.2;
        frame.probes.has_pixels = true;
        frame.probes.stud_player_actions_panel = true;
        frame.probes.stud_player_actions_first_focused = true;
        assert!(super::owns_training_menu(&frame));
        assert_eq!(engine.tick(&frame), BotAction::DpadDown);
        assert_eq!(engine.tick(&frame), BotAction::DpadDown);
        assert_eq!(engine.tick(&frame), BotAction::Confirm);
        frame.probes.dialog_panel_on_black = true;
        assert!(!super::owns_training_menu(&frame));
    }

    #[test]
    fn training_menu_does_not_take_a_stale_frame_or_overlaid_confirmation() {
        let mut frame = obs(&["筛选", "完成", "重设", "俱乐部球队"]);
        frame.words[1].y = 0.91;
        frame.probes.has_pixels = true;
        frame.probes.stud_filter_focus_y = Some(0.93);
        assert!(super::owns_training_menu(&frame));
        frame.evidence_stale = true;
        assert!(!super::owns_training_menu(&frame));
        frame.evidence_stale = false;
        let mut confirmation = frame.words.clone();
        confirmation.push(w("执行训练课"));
        frame.replace_words(confirmation);
        assert_eq!(super::classify_stud(&frame), super::StudScreen::SkillConfirm);
        assert!(!super::owns_training_menu(&frame));
    }

    #[test]
    #[ignore = "requires local OCR models and optional EFB_STUD_FREE_PAYMENT image"]
    fn actual_free_payment_focus_for_both_tiers() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut samples = vec![root.join("tests/EfootballBot.Tests/TestData/stud/stud_09_payment.png")];
        samples.extend(
            std::env::split_paths(&std::env::var_os("EFB_STUD_FREE_PAYMENT").unwrap_or_default())
                .filter(|p| !p.as_os_str().is_empty()),
        );
        let mut errors = 0;
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut cfg = v2_core::AppConfig::default();
            cfg.ocr_tier = tier;
            for sample in &samples {
                let (bgra, w, h) = load_image_bgra(sample).unwrap();
                let mut cases = Vec::new();
                if w == 2560 && h == 1440 {
                    for width in [1280usize, 1273] {
                        let mut scaled = Vec::new();
                        for y in 0..720 {
                            for x in 0..width {
                                let i = (y * 2560 + x) * 8;
                                for k in i..i + 4 {
                                    scaled.push(
                                        ((bgra[k] as u16
                                            + bgra[k + 4] as u16
                                            + bgra[k + 10240] as u16
                                            + bgra[k + 10244] as u16)
                                            / 4) as u8,
                                    );
                                }
                            }
                        }
                        cases.push((scaled, width as u32, 720));
                    }
                }
                cases.push((bgra, w, h));
                for (bgra, w, h) in cases {
                    let mut e = crate::engine::BotEngine::new(cfg.clone());
                    e.register(Box::new(StudScenario::buy()));
                    assert!(e.set_active("intlstudbuy"));
                    let mut vision = Vision::from_models_dir(
                        &root.join("src/EfootballBot/models"),
                        Ep::Cpu,
                        VisionOptions {
                            tier,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let frame = Frame {
                        bgra,
                        w,
                        h,
                        stride: w * 4,
                        dbg: String::new(),
                    };
                    let obs = e.observe(&frame, &mut vision).unwrap();
                    let focus = obs.probes.stud_transaction_focus;
                    let mut scenario = StudScenario::buy();
                    scenario.ensure_cfg(&cfg);
                    scenario.phase = super::Phase::BuyPayment;
                    assert_eq!(
                        scenario.step(&obs, &cfg),
                        crate::BotAction::DpadUp.with_wait(500)
                    );
                    // A background player card can cross the 0.25 cutoff on DirectML.
                    // Neither the card nor its confidence can authorize payment.
                    for score in [0.251221, 0.95] {
                        let mut noisy = obs.clone();
                        noisy.detects.push(crate::Detect { c: crate::match_brain::CLASS_PLAYER_CARD,
                            s: score, x: 0.044, y: 0.064, w: 0.122, h: 0.317 });
                        let mut buy = StudScenario::buy();
                        buy.ensure_cfg(&cfg);
                        buy.phase = super::Phase::BuyPayment;
                        assert_eq!(super::classify_stud(&noisy), super::StudScreen::PaymentConfirm);
                        assert_eq!(buy.step(&noisy,&cfg), crate::BotAction::DpadUp.with_wait(500));
                    }
                    let mut missing = obs.words.clone();
                    missing.retain(|w| {
                        !(0.51..0.60).contains(&(w.y + w.h * 0.5))
                            || !(0.35..0.65).contains(&(w.x + w.w * 0.5))
                    });
                    let recovered = crate::probes::recover_free_gp_focus(&frame, &missing, |crop| {
                        vision
                            .review_tiny_line(crop)
                            .or_else(|| vision.recognize_text_line(crop).unwrap())
                    });
                    println!("{tier:?} {w}x{h} focus={focus:?} missing-digit recovery={recovered:?}");
                    errors += usize::from(recovered != Some(false));
                    errors += usize::from(
                        focus != Some(false)
                            || super::classify_stud(&obs) != super::StudScreen::PaymentConfirm,
                    );
                }
            }
        }
        assert_eq!(errors, 0);
    }

    #[test]
    #[ignore = "requires local eFootball screenshot and OCR model assets"]
    fn actual_filter_frames_use_current_highlight_for_both_tiers() {
        use crate::BotAction;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let model = root.join("src/EfootballBot/models");
        let samples = root.join("tests/EfootballBot.Tests/TestData/stud");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut cfg = v2_core::AppConfig::default();
            cfg.ocr_tier = tier;
            let mut vision = Vision::from_models_dir(&model, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            for (sample, target, expected) in [
                ("stud_17_filter_top.png", "最佳位置", BotAction::DpadDown),
                ("stud_18_filter_scrolled.png", "最佳位置", BotAction::Confirm),
                ("stud_20_filter_after.png", "培育", BotAction::Confirm),
                ("stud_24_filter_done.png", "完成", BotAction::Confirm),
                ("stud_24_filter_done.png", "球员评价", BotAction::DpadUp),
            ] {
                let mut e = crate::engine::BotEngine::new(cfg.clone());
                e.register(Box::new(StudScenario::train()));
                let (bgra, w, h) = load_image_bgra(&samples.join(sample)).unwrap();
                let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
                let observed = e.observe(&frame, &mut vision).unwrap();
                let step = super::filter_focus_action(&observed, target);
                println!("{tier:?} {sample} {:?} {:?} {step:?} {:?}", super::classify_stud(&observed), observed.probes.stud_filter_focus_y, observed.words.iter().filter(|w|w.text.contains(target)||w.text.contains("筛选")).map(|w|(&w.text,w.x,w.y,w.w,w.h)).collect::<Vec<_>>());
                assert_eq!(step, Some(expected), "{tier:?} {sample}");
            }
        }
    }

    fn submenu(header: &str, rows: &[(&str, f32, f32)]) -> Observation {
        let mut frame = obs(&[header]);
        frame.words.extend(rows.iter().map(|(text, x, y)| {
            let mut word = w(text);
            word.x = *x;
            word.y = *y;
            word.w = 0.06;
            word
        }));
        frame
    }

    fn home_submenu(scenario: &mut StudScenario, frame: &Observation, cfg: &v2_core::AppConfig) {
        use crate::BotAction;
        for _ in 0..8 {
            assert_eq!(scenario.step(frame, cfg), BotAction::DpadLeft);
            assert!(!scenario.wants_fresh_ocr());
        }
        assert_eq!(scenario.step(frame, cfg), BotAction::DpadLeft.with_wait(350));
        assert!(scenario.wants_fresh_ocr());
    }

    #[test]
    fn buy_submenu_locates_normal_players_only_after_homing() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let mut scenario = StudScenario::buy();
        scenario.phase = super::Phase::BuyGoNormal;
        let initial = submenu("合约", &[("普通球员", 0.08, 0.6), ("特殊球员名单", 0.25, 0.6)]);
        let settled = submenu(
            "合约",
            &[("普通球员", 0.04, 0.08), ("特殊球员名单", 0.08, 0.6),
              ("特殊球员名单", 0.092, 0.65), ("组合包", 0.29, 0.6), ("普通球员", 0.50, 0.6)],
        );
        home_submenu(&mut scenario, &initial, &cfg);
        assert_eq!(scenario.step(&settled, &cfg), BotAction::DpadRight);
        assert!(!scenario.wants_fresh_ocr());
        assert_eq!(scenario.step(&initial, &cfg), BotAction::DpadRight);
        assert_eq!(scenario.step(&initial, &cfg), BotAction::Confirm.with_wait(1600));
    }

    #[test]
    fn train_submenu_uses_exact_player_label_and_stadium_alias() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let mut scenario = StudScenario::train();
        scenario.phase = super::Phase::TrainGoPlayers;
        let initial = submenu("我的球队", &[("比赛计划", 0.08, 0.6), ("球员", 0.27, 0.6)]);
        let settled = submenu(
            "我的球队",
            &[("储备球员", 0.03, 0.6), ("比赛计划", 0.08, 0.6),
              ("球场", 0.30, 0.6), ("球员", 0.50, 0.6)],
        );
        home_submenu(&mut scenario, &initial, &cfg);
        assert_eq!(scenario.step(&settled, &cfg), BotAction::DpadRight);
        assert_eq!(scenario.step(&initial, &cfg), BotAction::DpadRight);
        assert_eq!(scenario.step(&initial, &cfg), BotAction::Confirm.with_wait(1600));
    }

    #[test]
    fn submenu_weak_ocr_uses_c_defaults_and_page_exit_cancels_homing() {
        use crate::BotAction;
        let cfg = v2_core::AppConfig::default();
        let mut buy = StudScenario::buy();
        buy.phase = super::Phase::BuyGoNormal;
        let contract = submenu("合约", &[("特殊球员名单", 0.4, 0.6), ("普通球员", 0.62, 0.6)]);
        home_submenu(&mut buy, &contract, &cfg);
        for _ in 0..3 {
            assert_eq!(buy.step(&contract, &cfg), BotAction::DpadRight);
        }
        assert_eq!(buy.step(&contract, &cfg), BotAction::Confirm.with_wait(1600));

        let mut train = StudScenario::train();
        train.phase = super::Phase::TrainGoPlayers;
        let team = submenu("我的球队", &[("比赛计划", 0.1, 0.6)]);
        home_submenu(&mut train, &team, &cfg);
        assert!(!train.step(&obs(&[]), &cfg).is_confirm());
        assert!(!train.wants_fresh_ocr());
        home_submenu(&mut train, &team, &cfg);
        assert_eq!(train.step(&team, &cfg), BotAction::DpadRight);
        assert_eq!(train.step(&team, &cfg), BotAction::Confirm.with_wait(1600));
    }

    #[test]
    fn release_replay_p0_stud_points_are_not_a_player_acquisition() {
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.buy_goalkeeper_count = 0;
        cfg.stud_training.buy_outfield_count = 1;
        let mut scenario = StudScenario::buy();
        scenario.ensure_cfg(&cfg);
        scenario.phase = super::Phase::BuyAcquired;
        scenario.buying_gk = false;
        let mut points = obs(&["获得的活动积分", "OK"]);
        points.words[0].x = 0.43;
        points.words[0].y = 0.52;
        points.words[1].x = 0.45;
        points.words[1].y = 0.72;
        assert_eq!(super::classify_stud(&points), super::StudScreen::Unknown);
        assert!(!scenario.prepare_activity_reward());
        assert!(!scenario.step(&points, &cfg).is_confirm());
        assert_eq!(scenario.outfield_left, 1);
        assert_eq!(scenario.phase, super::Phase::BuyAcquired);
    }

    #[test]
    fn acquired_popup_consumes_the_last_purchase_in_engine_tick() {
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.buy_goalkeeper_count = 0;
        cfg.stud_training.buy_outfield_count = 1;
        let mut scenario = StudScenario::buy();
        scenario.phase = super::Phase::BuyAcquired;
        scenario.transaction_sent_at = Some(std::time::Instant::now());
        scenario.buying_gk = false;
        let mut engine = crate::engine::BotEngine::new(cfg);
        engine.register(Box::new(scenario));
        let mut popup = obs(&["获得", "OK", "在我的球队球员查看新球员"]);
        popup.probes.has_pixels = true;
        popup.words[1].x = 0.45;
        popup.words[1].y = 0.60;

        assert_eq!(engine.tick(&popup), crate::BotAction::Confirm);
        let list = obs(&["普通球员", "排序", "筛选"]);
        engine.tick(&list);
        engine.tick(&list);
        assert!(engine.poll_side_channels().stop_requested);
    }

    #[test]
    fn skill_result_consumes_the_last_training_card_in_engine_tick() {
        let mut cfg = v2_core::AppConfig::default();
        cfg.stud_training.skill_card_all = false;
        cfg.stud_training.skill_card_count = 1;
        let mut scenario = StudScenario::train();
        scenario.phase = super::Phase::TrainSkillResult;
        scenario.transaction_sent_at = Some(std::time::Instant::now());
        let mut engine = crate::engine::BotEngine::new(cfg);
        engine.register(Box::new(scenario));
        let mut popup = obs(&["技巧训练", "OK", "守门员低弹道凌空球"]);
        popup.probes.has_pixels = true;
        popup.words[2].y = 0.54;
        popup.words[1].x = 0.45;
        popup.words[1].y = 0.60;

        assert_eq!(engine.tick(&popup), crate::BotAction::Confirm);
        engine.tick(&obs(&["技巧训练", "附加技巧", "技巧列表"]));
        engine.tick(&obs(&["球员动作", "切换显示"]));
        engine.tick(&obs(&["储备球员", "数量"]));
        assert!(engine.poll_side_channels().stop_requested);
    }

    #[test]
    fn finite_training_quota_is_not_met_when_list_is_exhausted() {
        let mut s = StudScenario::train();
        s.train_remaining = 2;
        s.list_player_count = 1;
        s.list_count_exact = true;
        assert_eq!(s.train_skill_back_list(super::StudScreen::SquadList, &obs(&[])), crate::BotAction::Nothing);
        assert!(!s.goal_completed());
        assert!(s.stop_reason().unwrap().contains("完成 0 次"));
    }

    #[test]
    fn is_at_menu_on_league_home_words() {
        // P1-4：种马打的是我的联赛比赛，菜单即我的联赛主页（C# `isHome` 同款词路）。
        let s = StudScenario::train();
        assert!(s.is_at_menu(&obs(&["前往比赛"])));
        assert!(!s.is_at_menu(&obs(&["球员列表", "培训"])));
    }

    #[test]
    fn train_pick_player_zero_confirms_without_blind_dpad_up() {
        let mut s = StudScenario::train();
        s.phase = super::Phase::TrainPickPlayer;
        s.player_index = 0;
        let mut list = obs(&["储备球员", "数量"]);
        list.probes.has_pixels = true;
        let action = s.train_pick_player(super::StudScreen::SquadList, &list);
        assert!(action.is_confirm(), "expected direct Confirm at index 0, got {action:?}");
        assert!(s.seq.is_empty(), "should not queue blind DpadUp presses at index 0");
    }

    #[test]
    fn buy_and_train_chains_from_buy_to_train_and_backs_out_of_other_modules() {
        let mut s = StudScenario::buy_and_train();
        assert_eq!(s.id(), "intlstud");
        s.gk_left = 0;
        s.outfield_left = 0;
        s.phase = super::Phase::BuyAfterList;
        let action = s.buy_after_list(super::StudScreen::ContractPlayerList);
        assert!(matches!(action, crate::BotAction::Wait(_)));
        assert!(s.training);
        assert_eq!(s.phase, super::Phase::TrainGoMyTeam);
        assert!(!s.stop_requested);
        // From ContractPlayerList it backs out toward MainMenu.
        assert_eq!(s.train_go_my_team(super::StudScreen::ContractPlayerList, &obs(&[])), crate::BotAction::Back);

        // Started from another match module (e.g. LeaguePage with bottom-left 返回): backs out!
        let mut other = obs(&["前往比赛", "我的联赛", "返回"]);
        other.words[2].x = 0.05;
        other.words[2].y = 0.90;
        let back = s.train_go_my_team(super::StudScreen::Unknown, &other);
        assert!(back.is_back(), "expected Back from LeaguePage, got {back:?}");
    }

    #[test]
    fn completed_skill_keeps_first_card_while_skip_advances() {
        let mut s = StudScenario::train();
        s.train_remaining = 3;
        s.list_player_count = 4;
        s.list_count_exact = true;
        s.player_index = 0;
        s.skill_completed = true;
        let mut list = obs(&["储备球员", "数量:3/900"]);
        list.probes.has_pixels = true;
        assert!(matches!(
            s.train_skill_back_list(super::StudScreen::SquadList, &list),
            crate::BotAction::Wait(_)
        ));
        assert_eq!(s.player_index, 0, "trained card left the list; stay on card #1");
        assert_eq!(s.train_remaining, 2);
        assert_eq!(s.list_player_count, 3);
        let next = s.train_pick_player(super::StudScreen::SquadList, &list);
        assert!(next.is_confirm(), "next pick should confirm card #1 directly");
        assert!(s.seq.is_empty());

        // A skipped player stays in the list, so player_index advances.
        s.skill_completed = false;
        assert!(matches!(
            s.train_skill_back_list(super::StudScreen::SquadList, &list),
            crate::BotAction::Wait(_)
        ));
        assert_eq!(s.player_index, 1);
    }

    #[test]
    fn owns_buy_menu_accepts_list_and_rejects_payment_and_popups() {
        let mut list = obs(&["普通球员", "筛选", "排序", "返回"]);
        list.probes.has_pixels = true;
        assert!(super::owns_buy_menu(&list));

        let mut sort = obs(&["排序", "价格", "取消"]);
        sort.probes.has_pixels = true;
        assert!(super::owns_buy_menu(&sort));

        let mut stale = list.clone();
        stale.evidence_stale = true;
        assert!(!super::owns_buy_menu(&stale));

        let mut payment = obs(&["付款确认", "购买", "取消"]);
        payment.probes.has_pixels = true;
        assert!(!super::owns_buy_menu(&payment));

        let mut acquired = obs(&["获得", "OK"]);
        acquired.probes.has_pixels = true;
        assert!(!super::owns_buy_menu(&acquired));

        let mut with_popup = list.clone();
        with_popup.probes.unlabelled_popup_button = true;
        assert!(!super::owns_buy_menu(&with_popup));
    }

    #[test]
    fn describe_stud_screen_reports_stud_labels_and_ignores_other_modes() {
        let mut contract_list = obs(&["普通球员", "筛选", "排序", "返回"]);
        contract_list.probes.has_pixels = true;
        assert_eq!(
            super::describe_stud_screen("intlstudbuy", &contract_list),
            Some("技巧工坊·标准球员列表")
        );
        assert_eq!(
            super::describe_stud_screen("intlstud", &contract_list),
            Some("技巧工坊·标准球员列表")
        );
        assert_eq!(
            super::describe_stud_screen("intl", &contract_list),
            None
        );

        let mut stale = contract_list.clone();
        stale.evidence_stale = true;
        assert_eq!(super::describe_stud_screen("intlstudbuy", &stale), None);

        let mut squad_list = obs(&["球员", "储备球员", "数量:4/900", "返回", "动作", "切换显示"]);
        squad_list.probes.has_pixels = true;
        assert_eq!(
            super::describe_stud_screen("intlstudtrain", &squad_list),
            Some("技巧工坊·球员列表")
        );
    }

    #[test]
    fn sort_arrow_uses_pixel_probe_and_ignores_reassigned_yolo_classes() {
        let mut with_pixels = obs(&["排序"]);
        with_pixels.probes.has_pixels = true;
        with_pixels.probes.swap.sort_arrow_up = Some(false);
        with_pixels.detects.push(v2_vision::Detect {
            c: 7,
            s: 0.90,
            x: 0.92,
            y: 0.06,
            w: 0.04,
            h: 0.06,
        });
        assert_eq!(super::sort_arrow_up(&with_pixels), Some(false));

        let mut reassigned_only = obs(&["排序"]);
        reassigned_only.probes.has_pixels = false;
        reassigned_only.detects.push(v2_vision::Detect {
            c: 7,
            s: 0.90,
            x: 0.92,
            y: 0.06,
            w: 0.04,
            h: 0.06,
        });
        assert_eq!(super::sort_arrow_up(&reassigned_only), None);
    }
}
