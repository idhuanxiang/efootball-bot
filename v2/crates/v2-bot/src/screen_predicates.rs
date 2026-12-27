//! 共享的页面分类谓词与常量（单一真源）。
//!
//! 同时服务 `match_brain::classify_page` 与 `scenarios::classify_menu`，避免两处
//! 各自维护弹窗/排除/难度词表而发生漂移。

use crate::Observation;

/// 7 档难度名（顺序从易到难）。
pub const DIFFICULTIES: [&str; 7] = [
    "新手",
    "业余",
    "标准",
    "职业",
    "顶尖球员",
    "超级球星",
    "传奇",
];

pub(crate) const NON_MAIN_MENU_GUARD: &[&str] = &[
    "特殊球员名单",
    "组合包",
    "公告",
    "收件箱",
    "登录奖励",
    "重新连接",
    "画面模式",
    "分辨率",
];

pub(crate) const ITEM_ROW_YOLO_EXCLUDED: &[&str] = &[
    "取消",
    "积分不足",
    "无法使用",
    "付款确认",
    "使用物品",
    "要覆盖",
    "选择要使用的物品",
    "物品已过期",
    "活动奖励",
];

pub(crate) const EXPLICIT_MODAL_TITLES: &[&str] = &[
    "物品已过期",
    "挑战失败",
    "挑战已完成",
    "已升级至组别",
    "新的一轮开始了",
    "积分不足",
    "活动奖励",
    "奖励已发送至收件箱",
    "活动中心奖励",
    "获取机会交易",
    "前进步数",
];

pub(crate) const OTHER_MODULE_BTN_BACK_EXCLUDED: &[&str] = &[
    "对阵AI",
    "对阵玩家",
    "特殊球员名单",
    "组合包",
    "锦标赛",
    "对阵AI类别",
    "对阵玩家类别",
    "普通球员",
    "储备球员",
    "球员筛选",
    "技巧训练",
    "当前位置",
    "横幅设置",
    "比赛历史",
];

#[inline]
pub(crate) fn is_non_main_menu_guard(obs: &Observation) -> bool {
    obs.contains_any(NON_MAIN_MENU_GUARD)
}

#[inline]
pub(crate) fn is_item_row_yolo_ok(
    obs: &Observation,
    item_rows: usize,
    back_btns: usize,
    confirm_btns: usize,
) -> bool {
    item_rows >= 2
        && back_btns >= 1
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && obs.popup_buttons.is_empty()
        && confirm_btns == 0
        && !obs.contains_any(ITEM_ROW_YOLO_EXCLUDED)
}

#[inline]
pub(crate) fn is_post_purchase_item_receipt(obs: &Observation) -> bool {
    obs.contains_joined("使用物品")
        && !obs.contains_joined("取消")
        && !obs.contains_joined("消耗")
        && obs
            .popup_buttons
            .iter()
            .any(|b| b.is_confirm && b.label == "ok")
}

#[inline]
pub(crate) fn is_ladder_skip_modal(obs: &Observation) -> bool {
    obs.contains_joined("跳过剩余比赛") || obs.contains_joined("结束本轮前往下一轮")
}

#[inline]
pub(crate) fn is_purchase_dialog_text(obs: &Observation) -> bool {
    obs.contains_joined("覆盖目前的物品")
        || obs.contains_joined("要覆盖")
        || (obs.contains_joined("取消")
            && !obs.contains_joined("选择要使用的物品")
            && (obs.contains_joined("使用物品") || obs.contains_joined("消耗我的联赛积分")))
}

#[inline]
pub(crate) fn is_foreground_modal_fallback(obs: &Observation) -> bool {
    let has_explicit_modal_title = obs.contains_any(EXPLICIT_MODAL_TITLES);
    let has_modal_popup_button = !obs.popup_buttons.is_empty()
        && !obs.contains_joined("实力评分保持不变")
        && obs
            .popup_buttons
            .iter()
            .any(|b| matches!(b.label.as_str(), "ok" | "确定" | "确认" | "取消" | "关闭" | "跳过"));
    !crate::match_brain::has_scoreboard(obs)
        && (obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || has_explicit_modal_title
            || has_modal_popup_button)
}

#[inline]
pub(crate) fn is_other_module_btn_back_excluded(obs: &Observation) -> bool {
    obs.contains_any(OTHER_MODULE_BTN_BACK_EXCLUDED)
        || crate::match_brain::has_weekly_evidence(obs)
}
