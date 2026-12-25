//! 自家窗口守卫：C# `OwnWindowGuard` 的 Rust 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/OwnWindowGuard.cs`。
//! 帧 OCR 命中 ≥2 条本软件 GUI 专有文案即判定为自家窗口、整帧丢弃。
//!
//! 文案表换成 v2 前端（Tauri + React，`v2/ui/src`）的实际导航/按钮文字，
//! 与 C# 的 WPF 文案不同：
//! - 左侧导航：挂机 / 设置 / 日志 / 网络 / 首页（导航名本身也可能出现在
//!   游戏词里，单条不算，必须 ≥2 条才判）；
//! - v2 专有文案：日志查看器 / 实时画面 / 运行设置 / 运行日志 /
//!   只打关键比赛 / 完成场次停止 / 关键比赛停止 / 挂机时静音游戏 /
//!   诊断与关于 / 局域网监控 / 开始挂机 / 停止挂机。
//!
//! ⚠️ 文案表必须随前端文案改动同步更新：前端改了导航/按钮文字，
//! 这里的表也要跟着改，否则遮挡场景会漏判（误判游戏页）或误判
//!（游戏页恰好印着同款词——≥2 条门槛是主要防线）。

use crate::Observation;

/// 只属于本软件自身界面的文案（游戏任何页面都不会出现；≥2 条才算）。
pub const OWN_GUI_MARKERS: &[&str] = &[
    "日志查看器",
    "实时画面",
    "运行设置",
    "运行日志",
    "只打关键比赛",
    "完成场次停止",
    "关键比赛停止",
    "挂机时静音游戏",
    "诊断与关于",
    "局域网监控",
    "开始挂机",
    "停止挂机",
    "我的联赛",
    "周活动",
    "AI天梯联赛",
    "种马购买",
    "种马培训",
    "技巧工坊",
    "胚子购买",
    "技巧买+训",
];

/// 命中 ≥2 条即判定为自家窗口（C# `LooksLikeOwnGui` 同款门槛）。
///
/// 注意：`我的联赛 / 周活动 / AI天梯联赛 / 种马购买 / 种马培训` 是
/// 模块显示名——游戏内“我的联赛”磁贴词本身也会命中其中一条，
/// 但单条不触发；只有与另一条 v2 专有文案同屏时才判自家窗口。
/// （C# 同款取舍： markers 全是软件 GUI 专有词，游戏页偶发单条命中
/// 不触发；v2 的模块名与游戏磁贴词重叠，故本表里它们只起“第二条”
/// 的作用。）
#[must_use]
pub fn looks_like_own_gui(obs: &Observation) -> bool {
    if obs.words.is_empty() {
        return false;
    }
    let mut hits = 0usize;
    for marker in OWN_GUI_MARKERS {
        if obs.contains_joined(marker) {
            hits += 1;
            if hits >= 2 {
                return true;
            }
        }
    }
    false
}

/// 本帧命中了几条 markers（日志与测试用）。
#[must_use]
pub fn own_gui_hit_count(obs: &Observation) -> usize {
    OWN_GUI_MARKERS
        .iter()
        .filter(|m| obs.contains_joined(m))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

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
    fn two_markers_trigger() {
        assert!(looks_like_own_gui(&obs(&["实时画面", "运行日志"])));
        assert!(looks_like_own_gui(&obs(&["只打关键比赛", "完成场次停止"])));
        assert_eq!(own_gui_hit_count(&obs(&["实时画面", "运行日志"])), 2);
    }

    #[test]
    fn single_marker_does_not_trigger() {
        // 游戏页磁贴词“我的联赛”单条出现不算自家窗口。
        assert!(!looks_like_own_gui(&obs(&["我的联赛", "前往比赛"])));
        assert!(!looks_like_own_gui(&obs(&["实时画面"])));
        assert!(!looks_like_own_gui(&obs(&[])));
    }

    #[test]
    fn module_name_plus_v2_marker_triggers() {
        // 模块名 + 一条 v2 专有文案同屏 = 软件界面。
        assert!(looks_like_own_gui(&obs(&["我的联赛", "开始挂机"])));
    }
}
