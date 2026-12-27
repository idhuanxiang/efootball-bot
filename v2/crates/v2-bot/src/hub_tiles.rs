//! 比赛页磁贴定位（OCR 部分）：C# `HubTileLocator` 的 Rust 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Match/HubTileLocator.cs`。
//! 像素部分（焦点格判定）在 [`crate::probes`]（`find_focused_slot`）；
//! 本模块是纯 OCR 部分：磁贴标题收集、`PlanOneShotMove` /
//! `IsFocusedOnTarget` / `TitleAtSlot` / `VisibleTitleCount`。
//!
//! 背景：磁贴行会随服务器活动增减，任何写死“第 N 卡”的导航都会在
//! 活动轮换后按错；本模块从画面文字认出各磁贴标题并按 x 排序，
//! 读不全时返回 `None`，调用方退回原扫描，绝不瞎猜。

use crate::Observation;

const MAIN_MENU_LABELS: &[&str] = &["比赛", "我的球队", "合约", "任务", "每日小游戏"];

/// C# FindMainMenuMatchOffset：下移后用底部一行定位「比赛」，排除顶栏和横幅。
pub(crate) fn main_menu_match_offset(obs: &Observation) -> Option<usize> {
    main_menu_tile_offset(obs, "比赛")
}

/// C# FindMainMenuTileOffset 的通用版本（购买 / 培训使用同一个底栏规则）。
pub(crate) fn main_menu_tile_offset(obs: &Observation, target: &str) -> Option<usize> {
    let mut tiles = Vec::new();
    for word in &obs.words {
        if !(0.62..=0.92).contains(&word_cy(word)) {
            continue;
        }
        let label = crate::ocr_norm::normalize_text(&word.text);
        if MAIN_MENU_LABELS.contains(&label.as_str())
            && !tiles.iter().any(|(x, _): &(f32, String)| {
                (*x - word_cx(word)).abs() < 0.02
            })
        {
            tiles.push((word_cx(word), label));
        }
    }
    tiles.sort_by(|a, b| a.0.total_cmp(&b.0));
    let distinct: std::collections::HashSet<&str> =
        tiles.iter().map(|(_, title)| title.as_str()).collect();
    if distinct.len() < 3 || tiles.first().is_none_or(|(x, _)| *x > 0.28) {
        return None;
    }
    tiles.iter().position(|(_, label)| label == target)
}

/// 磁贴标题（大字印在卡片下半部；描述句不是整词，不参与）。
pub const HUB_TITLES: &[&str] = &["锦标赛", "活动", "初出茅庐", "我的联赛"];

/// 比赛页国际服板块从左到右的标准物理顺序（目标卡被滚出视野时用于估算跨屏位移）。
pub const CANONICAL_ORDER: &[&str] = &["锦标赛", "活动", "eFootball联赛", "初出茅庐", "我的联赛"];

/// 磁贴行三格的横向区间（与 [`crate::probes::HUB_SLOTS`] 同值）。
pub const HUB_SLOT_RANGES: [(f32, f32); 3] = [(0.050, 0.340), (0.355, 0.645), (0.650, 0.950)];

/// 一次到位磁贴移动计划：Delta > 0 右移，< 0 左移，0 直接按 A。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubTileMovePlan {
    /// 相对偏移格数（目标格 − 焦点格）。
    pub delta: i32,
    /// 目标卡是否在屏上可见。
    pub target_visible: bool,
    /// 焦点格的标题（读不出为空串）。
    pub focused_title: String,
    /// 诊断串（焦点判据来源）。
    pub diag: String,
}

fn word_cx(w: &crate::Word) -> f32 {
    w.x + w.w / 2.0
}

fn word_cy(w: &crate::Word) -> f32 {
    w.y + w.h / 2.0
}

/// 磁贴标题归一：「eFootball™联赛」被拆写时也归为「eFootball联赛」。
///
/// 容错：OCR 常把标题读残一个字（「我的联赛」→「我的联寨」/「我的联葶」，
/// 「锦标赛」→「锦标褰」），逐字精确比对会让整页磁贴都认不出来，进而
/// 一直停在“找不到入口”。这里按标题级关键词归并，但先用长度把描述句
/// 挡在外面——标题都很短，长句里出现「我的…联」不算。
pub(crate) fn normalize_title(raw: &str) -> Option<String> {
    let norm = crate::ocr_norm::normalize_text(raw);
    if norm.contains("自定义")
        || norm.contains("物品")
        || norm.contains("积分")
        || norm.contains("奖励")
        || norm.contains("简介")
        || norm.contains("介绍")
        || norm.contains("赛季")
        || norm.contains("历史")
    {
        return None;
    }
    if HUB_TITLES.contains(&norm.as_str()) {
        return Some(norm);
    }
    let lower = norm.to_lowercase();
    if lower.contains("efootball") && norm.contains("联赛") {
        return Some("eFootball联赛".to_string());
    }
    if norm.chars().count() > 8 {
        return None;
    }
    if norm.contains("初出") && (norm.contains('茅') || norm.contains('庐')) {
        return Some("初出茅庐".to_string());
    }
    if norm.contains("我的") && (norm.contains('联') || norm.contains('赛')) {
        return Some("我的联赛".to_string());
    }
    if norm.contains("锦标") || norm.contains("标赛") {
        return Some("锦标赛".to_string());
    }
    None
}

/// 磁贴行里能认出的标题（x 升序未排序；同一格的碎词/合并整行只留第一次命中）。
/// 常规收集：y 0.40~0.90。
#[must_use]
pub fn collect_tiles(obs: &Observation) -> Vec<(f32, String)> {
    collect_tiles_in(obs, 0.40, normalize_title, true)
}

/// 焦点检测专用标题收集：y 下限放宽到 0.30（聚焦卡滚入后标题大字在卡面中部 y≈0.37）。
#[must_use]
pub fn collect_tiles_for_focus(obs: &Observation) -> Vec<(f32, String)> {
    collect_tiles_in(obs, 0.30, normalize_title, true)
}

/// 输入复核需要保留同一位置的冲突读数，避免凭第一个标题提前放行。
pub(crate) fn review_tiles(obs: &Observation) -> Vec<(f32, String)> {
    collect_tiles_in(obs, 0.30, normalize_title, false)
}

fn collect_tiles_in(
    obs: &Observation,
    y_min: f32,
    normalize: fn(&str) -> Option<String>,
    deduplicate: bool,
) -> Vec<(f32, String)> {
    let mut tiles: Vec<(f32, String)> = Vec::new();
    for w in &obs.words {
        let cy = word_cy(w);
        if cy < y_min || cy > 0.90 || word_cx(w) > 0.99 {
            continue;
        }
        let norm: String = w.text.chars().filter(|c| !c.is_whitespace()).collect();
        let Some(title) = normalize(&norm) else {
            continue;
        };
        if deduplicate && tiles.iter().any(|(x, _)| (x - word_cx(w)).abs() < 0.02) {
            continue;
        }
        tiles.push((word_cx(w), title));
    }
    // Selected card titles also arrive as two or three OCR blocks. Only look
    // inside one physical card, and never replace a normal title in that slot.
    for (left, right) in HUB_SLOT_RANGES {
        let in_slot = |x| (left..right).contains(&x);
        if tiles.iter().any(|(x, _)| in_slot(*x)) {
            continue;
        }
        let mut candidates = ["我的联赛", "锦标赛"].into_iter().filter_map(|target| {
            crate::perception::find_local_label(&obs.words, target, |w| {
                w.x >= left && w.x + w.w < right && (y_min..=0.90).contains(&word_cy(w))
            }).map(|hit| ((hit.left + hit.right) * 0.5, target.to_owned()))
        });
        if let Some(hit) = candidates.next() {
            if candidates.next().is_none() {
                tiles.push(hit);
            }
        }
    }
    tiles
}

/// 某一格磁贴的标题（按该格横向区间取读数）；读不出返回 `None`。
#[must_use]
pub fn title_at_slot(obs: &Observation, slot: usize) -> Option<String> {
    if slot > 2 {
        return None;
    }
    let (x0, x1) = HUB_SLOT_RANGES[slot];
    let in_slot: Vec<(f32, String)> = collect_tiles_for_focus(obs)
        .into_iter()
        .filter(|(x, _)| *x >= x0 && *x < x1)
        .collect();
    in_slot.into_iter().next().map(|(_, t)| t)
}

/// 这一帧认出几枚磁贴标题。
#[must_use]
pub fn visible_title_count(obs: &Observation) -> usize {
    collect_tiles(obs).len()
}

/// 确认当前真的是多卡比赛页（至少读出 2 枚磁贴标题，或含「我的联赛」磁贴词）。
#[must_use]
pub fn is_real_match_hub(obs: &Observation, is_match_hub_screen: bool) -> bool {
    is_match_hub_screen
        && (visible_title_count(obs) >= 2
            || obs.words.iter().any(|w| {
                let norm: String = w.text.chars().filter(|c| !c.is_whitespace()).collect();
                normalize_title(&norm).as_deref() == Some("我的联赛")
            }))
}

// 周活动移植 C 的标题规则；其他场景保留 v2 原有宽松容错。
fn normalize_c_title(norm: &str) -> Option<String> {
    if norm.contains("自定义") || norm.contains("物品") || norm.contains("积分") {
        return None;
    }
    if HUB_TITLES.contains(&norm) {
        return Some(norm.to_owned());
    }
    if norm.to_ascii_lowercase().contains("efootball") && norm.contains("联赛") {
        return Some("eFootball联赛".to_owned());
    }
    if norm.contains("初出") && (norm.contains('茅') || norm.contains('庐')) {
        return Some("初出茅庐".to_owned());
    }
    None
}

/// C# HubTileLocator.FindTileOffset：至少识别到两个标题才取从左到右的序号。
/// 用在无可靠高亮时的周活动归左兜底，不等同于可见物理格。
pub(crate) fn find_tile_offset(obs: &Observation, target: &str) -> Option<usize> {
    let mut tiles = collect_tiles_in(obs, 0.40, normalize_c_title, true);
    if tiles.len() < 2 {
        return None;
    }
    tiles.sort_by(|a, b| a.0.total_cmp(&b.0));
    tiles.iter().position(|(_, title)| title == target)
}

/// 目标标题对应的可见物理格，不受其它标题漏读影响。
pub fn visible_tile_slot(obs: &Observation, target: &str) -> Option<usize> {
    let titles = collect_tiles_for_focus(obs);
    HUB_SLOT_RANGES.iter().position(|(x0, x1)| {
        titles.iter().any(|(x, t)| t == target && *x >= *x0 && *x < *x1)
    })
}

/// 一次到位磁贴移动规划：同帧结合可见磁贴格位与焦点所在格，算出相对偏移量。
///
/// `focused_slot` = 像素焦点格（`probes::find_focused_slot`，`None` = 判不出，
/// 返回 `None` 交回退扫描）。目标卡在屏上时直接返回格位差值；
/// 目标卡被滚出视野时按标准物理顺序估算方向步数。
#[must_use]
pub fn plan_one_shot_move(
    obs: &Observation,
    focused_slot: Option<usize>,
    target: &str,
    diag: &str,
) -> Option<HubTileMovePlan> {
    let focused = focused_slot?;
    let focused_title = title_at_slot(obs, focused).unwrap_or_default();
    if let Some(ts) = visible_tile_slot(obs, target) {
        return Some(HubTileMovePlan {
            delta: ts as i32 - focused as i32,
            target_visible: true,
            focused_title,
            diag: diag.to_string(),
        });
    }
    let cur = CANONICAL_ORDER.iter().position(|t| *t == focused_title)?;
    let dst = CANONICAL_ORDER.iter().position(|t| *t == target)?;
    Some(HubTileMovePlan {
        delta: dst as i32 - cur as i32,
        target_visible: false,
        focused_title,
        diag: diag.to_string(),
    })
}

/// C# HubTileLocator.PlanOneShotMove：可见时按物理格差，不可见时按标题顺序。
pub(crate) fn plan_c_one_shot_move(
    obs: &Observation,
    focused_slot: Option<usize>,
    target: &str,
) -> Option<HubTileMovePlan> {
    let focused = focused_slot?;
    let &(left, right) = HUB_SLOT_RANGES.get(focused)?;
    let titles = collect_tiles_in(obs, 0.30, normalize_c_title, true);
    let focused_title = titles.iter()
        .find(|(x, _)| *x >= left && *x < right)
        .map(|(_, title)| title.as_str())
        .unwrap_or("");
    let target_slot = HUB_SLOT_RANGES.iter().position(|(x0, x1)| {
        titles.iter().any(|(x, title)| title == target && *x >= *x0 && *x < *x1)
    });
    let (delta, target_visible) = if let Some(target_slot) = target_slot {
        (target_slot as i32 - focused as i32, true)
    } else {
        let from = CANONICAL_ORDER.iter().position(|title| *title == focused_title)?;
        let to = CANONICAL_ORDER.iter().position(|title| *title == target)?;
        (to as i32 - from as i32, false)
    };
    Some(HubTileMovePlan {
        delta,
        target_visible,
        focused_title: focused_title.to_owned(),
        diag: String::new(),
    })
}

/// Enter Activities only when every known title in the highlighted slot agrees.
pub(crate) fn has_unique_activity_hub_title(obs: &Observation, slot: usize) -> bool {
    let Some(&(left, right)) = HUB_SLOT_RANGES.get(slot) else { return false };
    let mut titles = collect_tiles_in(obs, 0.30, normalize_title, false)
        .into_iter().filter(|(x, _)| (left..right).contains(x));
    titles.next().is_some_and(|(_, title)| title == "活动")
        && titles.all(|(_, title)| title == "活动")
}

/// 焦点是否确实落在目标磁贴上（以焦点视觉为准，「标题可见≠光标选中」）。
/// true = 焦点确认在 target 卡（可安全按 A）；false = 焦点明确在别的卡；
/// `None` = 本帧判不出（焦点格未知或那格标题读不出），调用方保持导航不误判。
#[must_use]
pub fn is_focused_on_target(
    obs: &Observation,
    focused_slot: Option<usize>,
    target: &str,
) -> Option<bool> {
    let slot = focused_slot?;
    let title = title_at_slot(obs, slot)?;
    Some(title == target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn w(text: &str, cx: f32, cy: f32) -> Word {
        Word {
            text: text.to_string(),
            x: cx - 0.05,
            y: cy - 0.015,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }
    }

    fn obs(words: Vec<Word>) -> Observation {
        Observation {
            words,
            ..Default::default()
        }
    }

    fn hub_obs() -> Observation {
        obs(vec![
            w("锦标赛", 0.20, 0.60),
            w("活动", 0.50, 0.60),
            w("我的联赛", 0.80, 0.60),
        ])
    }

    #[test]
    fn split_hub_title_stays_in_its_own_card() {
        let fragment = |text, x| Word { x, w: 0.024, ..w(text, x, 0.72) };
        let same = obs(vec![fragment("我的", 0.701), fragment("聯", 0.729), fragment("賽", 0.755)]);
        assert_eq!(visible_tile_slot(&same, "我的联赛"), Some(2));
        assert_eq!(is_focused_on_target(&same, Some(2), "我的联赛"), Some(true));
        let other = obs(vec![fragment("我的", 0.610), fragment("联赛", 0.651)]);
        assert_eq!(visible_tile_slot(&other, "我的联赛"), None);
        let normal = obs(vec![w("活动", 0.73, 0.60), fragment("我的", 0.70), fragment("联赛", 0.73)]);
        assert_eq!(title_at_slot(&normal, 2).as_deref(), Some("活动"));
    }

    #[test]
    fn title_tolerates_one_ocr_slip() {
        // 实机 OCR 会把「我的联赛」读成「我的联寨」「我的联葶」这类，
        // 精确比对会整页认不出磁贴，容错后仍归到同一标题。
        let o = obs(vec![
            w("锦标褰", 0.20, 0.60),
            w("活动", 0.50, 0.60),
            w("我的联寨", 0.80, 0.60),
        ]);
        assert_eq!(visible_title_count(&o), 3);
        assert_eq!(title_at_slot(&o, 0).as_deref(), Some("锦标赛"));
        assert_eq!(title_at_slot(&o, 2).as_deref(), Some("我的联赛"));
        // 长描述句里出现「我的…联」不当作磁贴标题。
        let desc = obs(vec![w(
            "完成我的联赛每周任务可领取奖励",
            0.80,
            0.60,
        )]);
        assert_eq!(visible_title_count(&desc), 0);
    }

    #[test]
    fn c_main_menu_rejects_header_and_duplicate_labels() {
        let two_labels = obs(vec![
            w("比赛", 0.34, 0.76),
            w("我的球队", 0.10, 0.76),
            w("我的球队", 0.60, 0.76),
            w("任务", 0.80, 0.10),
        ]);
        assert_eq!(main_menu_match_offset(&two_labels), None);
        let third_label = obs(vec![
            w("比赛", 0.34, 0.76),
            w("我的球队", 0.10, 0.76),
            w("任务", 0.60, 0.76),
        ]);
        assert_eq!(main_menu_match_offset(&third_label), Some(1));
    }

    #[test]
    fn title_at_slot_and_visible_count() {
        let o = hub_obs();
        assert_eq!(visible_title_count(&o), 3);
        assert_eq!(title_at_slot(&o, 0).as_deref(), Some("锦标赛"));
        assert_eq!(title_at_slot(&o, 1).as_deref(), Some("活动"));
        assert_eq!(title_at_slot(&o, 2).as_deref(), Some("我的联赛"));
        assert_eq!(title_at_slot(&o, 3), None);
        // 只有一枚标题：不是真多卡比赛页。
        let single = obs(vec![w("锦标赛", 0.20, 0.60)]);
        assert_eq!(visible_title_count(&single), 1);
        assert!(!is_real_match_hub(&single, true));
        assert!(is_real_match_hub(&o, true));
    }

    #[test]
    fn plan_one_shot_move_visible_and_offscreen() {
        let o = hub_obs();
        // 焦点在第 0 格，目标“我的联赛”在第 2 格 → 右移 2。
        let plan = plan_one_shot_move(&o, Some(0), "我的联赛", "ring[0,0,150]").unwrap();
        assert_eq!(plan.delta, 2);
        assert!(plan.target_visible);
        assert_eq!(plan.focused_title, "锦标赛");
        // 焦点已在目标格 → 直接按 A。
        let plan2 = plan_one_shot_move(&o, Some(2), "我的联赛", "").unwrap();
        assert_eq!(plan2.delta, 0);
        // 焦点判不出 → 交回退扫描。
        assert_eq!(plan_one_shot_move(&o, None, "我的联赛", ""), None);
        // 目标被滚出视野：按标准物理顺序估算（焦点“活动”第 2 位 → “我的联赛”第 5 位，+3）。
        let partial = obs(vec![w("活动", 0.50, 0.60)]);
        let plan3 = plan_one_shot_move(&partial, Some(1), "我的联赛", "").unwrap();
        assert_eq!(plan3.delta, 3);
        assert!(!plan3.target_visible);

        // 新版布局：eFootball™联赛 | 初出茅庐 | 我的联赛（右格下方自定义锦标赛不误判为锦标赛）。
        let new_hub = obs(vec![
            w("eFootball™联赛", 0.20, 0.72),
            w("初出茅庐", 0.50, 0.72),
            w("我的联赛", 0.80, 0.42),
            w("自定义锦标赛", 0.80, 0.78),
        ]);
        let plan4 = plan_one_shot_move(&new_hub, Some(0), "我的联赛", "").unwrap();
        assert!(plan4.target_visible);
        assert_eq!(plan4.delta, 2);
        assert_eq!(plan4.focused_title, "eFootball联赛");
    }

    #[test]
    fn is_focused_on_target_tri_state() {
        let o = hub_obs();
        assert_eq!(is_focused_on_target(&o, Some(2), "我的联赛"), Some(true));
        assert_eq!(is_focused_on_target(&o, Some(0), "我的联赛"), Some(false));
        assert_eq!(is_focused_on_target(&o, None, "我的联赛"), None);
        // 焦点格标题读不出 → 不能确认也不能否认。
        let no_title = obs(vec![w("锦标赛", 0.20, 0.60)]);
        assert_eq!(is_focused_on_target(&no_title, Some(1), "我的联赛"), None);
    }
}
