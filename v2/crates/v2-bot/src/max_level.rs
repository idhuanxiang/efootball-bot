//! 满级换人巡逻的 OCR 读数与界面判定部分：C# `MaxLevelSwapBrain` 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Scenarios/MyLeague/MaxLevelSwapBrain.cs`
//!（`ReadParts` / `ParseLevelPair` / `ParseSingleNumber` / `PlayerStatus` /
//! `Classify` / `ParseLevelPairLoose` / `LevelCandidatesFromWords` /
//! `VoteLevel` / `LevelValueWords` / `IsCardTypeFilterSet` /
//! `IsGameErrorDialog` / `HasDialogConfirmWords` / `ReadOverallRating` /
//! `ReadBenchRemaining` / `ReadRemainingPoints`）。
//!
//! # 口径与边界
//!
//! - 满级 = 等级 x/x（当前 = 上限）**且**能力点未用完（`NeedsSwap`）；
//!   能力点已用完的满级球员直接换（C# 用户 2026-10-24 修正）；
//! - 巡逻本体不 OCR 任何等级数字判满级：球员动作弹窗首项白字
//!   「等级训练完成」= 满级、灰字「等级训练」= 未满级（C# 四路矩阵）；
//!   数字读数只作逐人日志的补充证据，读不出不阻塞巡检；
//! - 读数取自球员详情页数据栏（「等级」「能力点」表头正下方的值列，
//!   OCR 读数，**不是**像素探针；站位页本身不印等级，须先按 A 进详情页）；
//! - 裁切放大重读（C# `ReadPartsFromFrameAsync` 的 4 个裁切窗 + 能力点列
//!   裁切）**未移植**：场景层拿不到 Vision 裁切重 OCR 的入口，投票只用
//!   整帧词；真机上整帧读不出时按读不出处理（控制器走弹窗词路，不猜）；
//! - 像素探针（能力点橙圈 / 亮卡 / 蓝勾 / 排序箭头）见 `crate::probes::SwapProbes`，
//!   阈值照搬 C# 实机标定值，**未在真机帧上标定**。

use crate::Observation;

/// 满级换人涉及的界面（C# `SwapScreen`，OCR 固定词判定；可变内容
/// 一律不作判定点）。顺序有讲究：`Classify` 的判定顺序与 C# 一致
///（动作弹窗 > 分配页 > 卡片类型 > 排序 > 筛选 > 详情 > 站位 > 后备）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapScreen {
    /// 都不是（加载/过场/意外界面）。
    None,
    /// 比赛计划·首发站位页。
    Lineup,
    /// 球员详情数据页。
    Detail,
    /// 「球员动作」弹窗。
    ActionPopup,
    /// 能力点分配页。
    Alloc,
    /// 后备球员列表页。
    Bench,
    /// 「排序」弹窗。
    Sort,
    /// 「筛选」页。
    Filter,
    /// 「卡片类型」子页。
    CardType,
}

/// 我的联赛满级换人界面中文标签（用于日志、实时状态与导航 telemetry）。
pub(crate) fn describe_swap_screen(obs: &Observation) -> Option<&'static str> {
    if obs.evidence_stale || obs.mostly_black {
        return None;
    }
    Some(match classify_swap_screen(obs) {
        SwapScreen::None => return None,
        SwapScreen::Lineup => "我的联赛·换人阵容",
        SwapScreen::Detail => "我的联赛·球员详情",
        SwapScreen::ActionPopup => "我的联赛·球员动作",
        SwapScreen::Alloc => "我的联赛·能力点分配",
        SwapScreen::Bench => "我的联赛·储备球员列表",
        SwapScreen::Sort => "我的联赛·排序菜单",
        SwapScreen::Filter => "我的联赛·筛选页",
        SwapScreen::CardType => "我的联赛·卡片类型",
    })
}

/// 词归一文本（C# `OcrWord.NormText` = `OcrText.Norm`，与
/// `crate::ocr_norm::normalize_text` 同口径）。
fn norm_text(text: &str) -> String {
    crate::ocr_norm::normalize_text(text)
}

/// 首发站位页：侧栏「替补球员 / 自动配置球员」为该页独有；整体实力 +
/// 战术兜底——战术必须整词精确匹配（详情页左上角球员风格标签
/// 「基础战术」会让整串匹配误命中，实机 2026-10-25 教训）。
#[must_use]
pub fn is_lineup(obs: &Observation) -> bool {
    obs.contains_joined("替补球员")
        || obs.contains_joined("自动配置球员")
        || (obs.contains_joined("整体实力")
            && obs.words.iter().any(|w| {
                let n = norm_text(&w.text);
                n.contains("战术")
                    && (n == "战术" || (n.chars().count() <= 3 && n.ends_with("战术")))
            }))
}

/// 球员详情页：底部「X 球员动作」为主判据，「惯用脚」兜底。
#[must_use]
pub fn is_detail(obs: &Observation) -> bool {
    obs.contains_joined("球员动作") || obs.contains_joined("惯用脚")
}

/// 球员动作弹窗：详情页底部也有「球员动作」四字，弹窗必须叠加「取消」
/// 同屏才成立。
#[must_use]
pub fn is_action_popup(obs: &Observation) -> bool {
    obs.contains_joined("球员动作") && obs.contains_joined("取消")
}

/// 能力点分配页：底部「Y 推荐分配」为唯一词。
#[must_use]
pub fn is_alloc(obs: &Observation) -> bool {
    obs.contains_joined("推荐分配")
}

/// 后备球员卡格子页：左下「剩余球员数」唯一；兜底标题 + 排除侧栏词
///（首发站位页侧栏也印「后备球员」）。必须先于本页判站位页。
#[must_use]
pub fn is_bench(obs: &Observation) -> bool {
    obs.contains_joined("剩余球员数")
        || obs.contains_joined("剩余球员")
        || (obs.contains_joined("后备球员")
            && !obs.contains_joined("替补球员")
            && !obs.contains_joined("自动配置球员"))
}

/// 排序弹窗：列表项（「整体评价」，OCR 漏读时退回「当前等级」）+ 「取消」。
#[must_use]
pub fn is_sort(obs: &Observation) -> bool {
    (obs.contains_joined("整体评价") || obs.contains_joined("当前等级"))
        && obs.contains_joined("取消")
}

/// 卡片类型子页：末行「不可用的球员」为该页独有，先于筛选页判定。
#[must_use]
pub fn is_card_type(obs: &Observation) -> bool {
    obs.contains_joined("不可用的球员")
}

/// 筛选页：行首「俱乐部球队」为主判据；标题「筛选」+ 行尾「比赛风格」兜底。
#[must_use]
pub fn is_filter(obs: &Observation) -> bool {
    obs.contains_joined("俱乐部球队")
        || (obs.contains_joined("筛选") && obs.contains_joined("比赛风格"))
}

/// 界面分类（C# `Classify` 顺序：动作弹窗 > 分配页 > 卡片类型 >
/// 排序 > 筛选 > 详情 > 站位 > 后备；详情先于站位、站位先于后备）。
#[must_use]
pub fn classify_swap_screen(obs: &Observation) -> SwapScreen {
    if is_action_popup(obs) {
        SwapScreen::ActionPopup
    } else if is_alloc(obs) {
        SwapScreen::Alloc
    } else if is_card_type(obs) {
        SwapScreen::CardType
    } else if is_sort(obs) {
        SwapScreen::Sort
    } else if is_filter(obs) {
        SwapScreen::Filter
    } else if is_detail(obs) {
        SwapScreen::Detail
    } else if is_lineup(obs) {
        SwapScreen::Lineup
    } else if is_bench(obs) {
        SwapScreen::Bench
    } else {
        SwapScreen::None
    }
}

/// 游戏错误弹窗（「功能目前无法使用／不便之处」，B 按不掉只能 A 点 OK）。
/// 任何阶段出现都全局拦截。
#[must_use]
pub fn is_game_error_dialog(obs: &Observation) -> bool {
    obs.contains_joined("功能目前无法使用") || obs.contains_joined("不便之处")
}

/// 确认类弹窗盖在站位页/后备页上（底层页面词仍在，画面分类不变）：
/// 以「确定/确认/是否」为准（原页固定词里没有这三个词）。
#[must_use]
pub fn has_dialog_confirm_words(obs: &Observation) -> bool {
    obs.contains_joined("确定")
        || obs.contains_joined("确认")
        || obs.contains_joined("是否")
        || obs.contains_joined("OK")
        || obs
            .words
            .iter()
            .any(|w| crate::ocr_norm::normalize_text(&w.text) == "是")
}

/// 筛选页「卡片类型」行是否已设置（右侧值 ≠「无」；固定行带：
/// 筛选页第 5 行 y≈0.483，值列 x 0.46–0.82）。
#[must_use]
pub fn is_card_type_filter_set(obs: &Observation) -> bool {
    let joined: String = obs
        .words
        .iter()
        .filter(|w| {
            let cy = word_cy(w);
            let cx = word_cx(w);
            cy > 0.455 && cy < 0.512 && cx > 0.46 && cx < 0.82
        })
        .map(|w| norm_text(&w.text))
        .collect::<Vec<_>>()
        .concat();
    !joined.replace("无", "").is_empty()
}

/// 整体实力数值（站位页/后备球员页右上角，值在标签正下方偏右；
/// 3–4 位 ≥100）。诊断用，控制器换入成败不靠它判定。
#[must_use]
pub fn read_overall_rating(obs: &Observation) -> Option<u32> {
    let label = obs
        .words
        .iter()
        .find(|w| norm_text(&w.text).contains("整体实力"))?;
    let (lx, ly) = (word_cx(label), word_cy(label));
    obs.words
        .iter()
        .filter(|w| {
            norm_text(&w.text) != norm_text(&label.text)
                && word_cy(w) > ly - 0.02
                && word_cy(w) <= ly + 0.12
                && word_cx(w) >= lx - 0.05
                && word_cx(w) <= lx + 0.15
        })
        .filter_map(|w| {
            let d: String = w.text.chars().filter(|c| c.is_ascii_digit()).collect();
            if (3..=4).contains(&d.len()) {
                d.parse::<u32>().ok().filter(|v| *v >= 100)
            } else {
                None
            }
        })
        .next()
}

/// 后备球员页左下「剩余球员数：N」。诊断用。
#[must_use]
pub fn read_bench_remaining(obs: &Observation) -> Option<u32> {
    let label = obs.words.iter().find(|w| {
        let n = norm_text(&w.text);
        n.contains("剩余球员数") || n.contains("剩余球员")
    })?;
    let digits: String = label.text.chars().filter(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        if let Ok(v) = digits.parse::<u32>() {
            return Some(v);
        }
    }
    let (lx, ly) = (word_cx(label), word_cy(label));
    obs.words
        .iter()
        .filter(|w| {
            norm_text(&w.text) != norm_text(&label.text)
                && (word_cy(w) - ly).abs() <= 0.05
                && word_cx(w) > lx - 0.02
                && word_cx(w) <= lx + 0.15
        })
        .filter_map(|w| parse_single_number(&w.text))
        .next()
}

/// 能力点分配页剩余点数（左栏「能力点」表头正下方，取斜杠前段）。
#[must_use]
pub fn read_remaining_points(obs: &Observation) -> Option<u32> {
    let head = find_head(obs, "能力点", 0.16)?;
    let raw = join_below(obs, head, None);
    parse_single_number(&raw)
}

/// 球员详情数据（C# `PlayerStatus`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerStatus {
    /// 当前等级（x/x 的 x）。
    pub level: u32,
    /// 等级上限（x/x 的分母）。0 = 上限读不出（按“未满级”处理）。
    pub level_max: u32,
    /// 剩余能力点（详情页橙色数字）。
    pub points: u32,
}

impl PlayerStatus {
    /// 等级已练满且能力点还没用完（自动换人的目标球员）。
    #[must_use]
    pub fn needs_swap(&self) -> bool {
        self.level_max > 0 && self.level == self.level_max && self.points > 0
    }

    /// 已满级（无论能力点是否用完）。
    #[must_use]
    pub fn is_maxed(&self) -> bool {
        self.level_max > 0 && self.level == self.level_max
    }
}

fn word_cx(w: &crate::Word) -> f32 {
    w.x + w.w / 2.0
}

fn word_cy(w: &crate::Word) -> f32 {
    w.y + w.h / 2.0
}

/// 等级列文本 → (cur, max)。
///
/// OCR 可能拆成 "23" + "/26" 或丢斜杠拼成 "2326"——丢斜杠时按两位数
/// 等分 / 单数×自身兜底（等级上限常见 24~37）。
#[must_use]
pub fn parse_level_pair(text: &str) -> Option<(u32, u32)> {
    let t: String = text
        .to_uppercase()
        .replace('O', "0")
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '/')
        .collect();
    if t.contains('/') {
        let (a, b) = t.split_once('/')?;
        let cur: u32 = a.parse().ok()?;
        let max: u32 = b.parse().ok()?;
        if cur == 0 || max == 0 || cur > max || max > 99 {
            return None;
        }
        return Some((cur, max));
    }
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.len() {
        4 => {
            // "2326" → 23/26（两位数等分）。
            let cur: u32 = digits[..2].parse().ok()?;
            let max: u32 = digits[2..].parse().ok()?;
            if cur == 0 || max == 0 || cur > max || max > 99 {
                return None;
            }
            Some((cur, max))
        }
        _ => None,
    }
}

/// 能力点值（纯数字；O/0 归一；丢斜杠的 0/86 会读成 086 → 仍取整段）。
#[must_use]
pub fn parse_single_number(text: &str) -> Option<u32> {
    let t: String = text
        .to_uppercase()
        .replace('O', "0")
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    if t.is_empty() || t.len() > 3 {
        return None;
    }
    t.parse().ok()
}

/// 找表头词：含 `head`、中心 y 在 [head_y_min, 0.52]、取最靠上的一枚。
fn find_head<'a>(obs: &'a Observation, head: &str, head_y_min: f32) -> Option<&'a crate::Word> {
    obs.words
        .iter()
        .filter(|w| {
            let t: String = w.text.chars().filter(|c| !c.is_whitespace()).collect();
            t.contains(head) && word_cy(w) >= head_y_min && word_cy(w) <= 0.52
        })
        .min_by(|a, b| word_cy(a).total_cmp(&word_cy(b)))
}

/// 表头正下方的值文本：与表头横向就近（±0.10 横带内取最靠上的词，
/// 排除另一列的表头词；相邻列只差 ~0.05，必须就近归属。
fn join_below(obs: &Observation, head: &crate::Word, other_head: Option<&crate::Word>) -> String {
    let hx = word_cx(head);
    let hy = word_cy(head);
    let mut cands: Vec<&crate::Word> = obs
        .words
        .iter()
        .filter(|w| {
            let cy = word_cy(w);
            cy > hy && cy < hy + 0.12 && (word_cx(w) - hx).abs() <= 0.10
        })
        .collect();
    // 排除另一列的表头词本身。
    if let Some(other) = other_head {
        cands.retain(|w| !std::ptr::eq(*w, other));
    }
    cands.sort_by(|a, b| word_cy(a).total_cmp(&word_cy(b)));
    cands
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join("")
}

/// 读取数据栏：找「等级」「能力点」表头词，分要素读取等级 (cur,max) 与能力点。
/// 任一读不出返回 `None`（调用方按“未满级”处理，不猜）。
#[must_use]
pub fn read_player_status(obs: &Observation) -> Option<PlayerStatus> {
    read_player_status_from(obs, 0.28)
}

/// 同上，表头 y 下限可配（能力点分配页等变体用 0.16）。
#[must_use]
pub fn read_player_status_from(obs: &Observation, head_y_min: f32) -> Option<PlayerStatus> {
    let lv_head = find_head(obs, "等级", head_y_min)?;
    let pt_head = find_head(obs, "能力点", head_y_min)?;
    let lv_text = join_below(obs, lv_head, Some(pt_head));
    let pt_text = join_below(obs, pt_head, Some(lv_head));
    let (cur, max) = parse_level_pair(&lv_text)?;
    let points = parse_single_number(&pt_text)?;
    Some(PlayerStatus {
        level: cur,
        level_max: max,
        points,
    })
}

/// 等级列值区词（C# `LevelValueWords`：「等级」表头正下方 ±0.06 横带内；
/// 投票的直接帧候选必须限定在该区域——全页数字词会污染票仓）。
#[must_use]
pub fn level_value_words(obs: &Observation) -> Vec<&crate::Word> {
    let Some(head) = find_head(obs, "等级", 0.28) else {
        return Vec::new();
    };
    let (hx, hy) = (word_cx(head), word_cy(head));
    let mut words: Vec<&crate::Word> = obs
        .words
        .iter()
        .filter(|w| {
            !std::ptr::eq(*w, head)
                && word_cy(w) > hy + 0.005
                && word_cy(w) <= hy + 0.10
                && (word_cx(w) - hx).abs() <= 0.06
        })
        .collect();
    words.sort_by(|a, b| word_cx(a).total_cmp(&word_cx(b)));
    words
}

/// 词级等级候选（C# `LevelCandidatesFromWords`）：单字符 L/J/I/l/i 是
/// 细笔画「1」的经典误读，归一为 1；斜杠（或误读成的 ':'）后段 = 上限、
/// 纯数字 = 当前（等级不存在 0，cur 必须 >0）；无数字词不出候选。
#[must_use]
pub fn level_candidates_from_words(words: &[&crate::Word]) -> Vec<(Option<u32>, Option<u32>)> {
    fn digits_at_most(s: &str, max_len: usize) -> Option<u32> {
        let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        if d.is_empty() || d.len() > max_len {
            return None;
        }
        d.parse().ok()
    }
    let mut out = Vec::new();
    for w in words {
        let t = w.text.trim();
        if t.is_empty() {
            continue;
        }
        if t.chars().count() == 1 && "LJIli".contains(t.chars().next().unwrap_or(' ')) {
            out.push((Some(1), None));
            continue;
        }
        let sep = t.find(['/', ':']);
        match sep {
            Some(i) => {
                let before = digits_at_most(&t[..i], 2);
                let after = digits_at_most(&t[i + 1..], 2);
                if let Some(a) = after {
                    if a > 0 {
                        out.push((before.filter(|v| *v > 0), Some(a)));
                    } else if let Some(b) = before {
                        if b > 0 {
                            out.push((Some(b), None));
                        }
                    }
                } else if let Some(b) = before {
                    if b > 0 {
                        out.push((Some(b), None));
                    }
                }
            }
            None => {
                if let Some(d) = digits_at_most(t, 2) {
                    if d > 0 {
                        out.push((Some(d), None));
                    }
                }
            }
        }
    }
    out
}

/// 候选投票（C# `VoteLevel`）：当前等级取众数（平票取较小——细「1」
/// 会被读大成 5/7，取小安全）；上限取众数（平票取较大——偏小会伪造
/// 满级）。cur>max 视为读坏：上限作废（交给上层按「等级远低于上限」兜底）。
/// 众数（`vs` 已升序）：平票时 `prefer_smaller` 取较小、否则取较大。
fn mode_sorted(vs: &[u32], prefer_smaller: bool) -> u32 {
    debug_assert!(!vs.is_empty());
    let mut best = vs[0];
    let mut best_count = 0usize;
    let mut i = 0;
    while i < vs.len() {
        let v = vs[i];
        let count = vs[i..].iter().take_while(|x| **x == v).count();
        if count > best_count || (count == best_count && (!prefer_smaller && v > best)) {
            best = v;
            best_count = count;
        }
        i += count;
    }
    best
}

#[must_use]
pub fn vote_level(candidates: &[(Option<u32>, Option<u32>)]) -> Option<(u32, Option<u32>)> {
    let mut curs: Vec<u32> = candidates.iter().filter_map(|c| c.0).collect();
    let mut maxs: Vec<u32> = candidates.iter().filter_map(|c| c.1).collect();
    if curs.is_empty() {
        return None;
    }
    curs.sort_unstable();
    maxs.sort_unstable();
    let cur = mode_sorted(&curs, true);
    let mut max = if maxs.is_empty() {
        None
    } else {
        Some(mode_sorted(&maxs, false))
    };
    if let Some(m) = max {
        if cur > m {
            max = None;
        }
    }
    Some((cur, max))
}

/// C# `ParseLevelPair` 的严格版：斜杠形 `cur/max`（两边 1~3 位，
/// cur ≤ max，max 1~200）或斜杠丢失的 3/4 位数拆法（537 → 5/37、
/// 2729 → 27/29）。**没有**本模块 `parse_level_pair` 的「2 位数×自身」
/// 兜底（裸 "18" 在 C# 里不是 18/18，而是 cur=18、max 读不出）。
fn parse_level_pair_strict(text: &str) -> Option<(u32, u32)> {
    let t: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '/')
        .collect();
    if let Some((a, b)) = t.split_once('/') {
        let cur: u32 = a.parse().ok()?;
        let max: u32 = b.parse().ok()?;
        if cur <= 200 && (1..=200).contains(&max) && cur <= max {
            return Some((cur, max));
        }
        return None;
    }
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.len() {
        3 => {
            let a: u32 = digits[..1].parse().ok()?;
            let b: u32 = digits[1..].parse().ok()?;
            if a <= b && (1..=99).contains(&b) {
                Some((a, b))
            } else {
                None
            }
        }
        4 => {
            let a: u32 = digits[..2].parse().ok()?;
            let b: u32 = digits[2..].parse().ok()?;
            if a <= b && (1..=99).contains(&b) {
                Some((a, b))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 多来源等级解析兜底（C# `ParseLevelPairLoose`）：每个来源先按整串
/// （严格版）解析，全部失败再跨来源拼半截（斜杠后段 = 上限、无斜杠
/// 纯数字 = 当前）。
#[must_use]
pub fn parse_level_pair_loose(sources: &[Option<String>]) -> Option<(u32, Option<u32>)> {
    for text in sources.iter().flatten() {
        if let Some(p) = parse_level_pair_strict(text) {
            return Some((p.0, Some(p.1)));
        }
    }
    let mut cur: Option<u32> = None;
    let mut max: Option<u32> = None;
    for s in sources {
        let Some(text) = s else { continue };
        let slash = text.find('/');
        let before = slash.map_or(text.as_str(), |i| &text[..i]);
        let after = slash.map_or("", |i| &text[i + 1..]);
        if cur.is_none() {
            let bd: String = before.chars().filter(|c| c.is_ascii_digit()).collect();
            if !bd.is_empty() && bd.len() <= 2 {
                if let Ok(c) = bd.parse::<u32>() {
                    if c <= 99 {
                        cur = Some(c);
                    }
                }
            }
        }
        if max.is_none() && !after.is_empty() {
            let ad: String = after.chars().filter(|c| c.is_ascii_digit()).collect();
            if !ad.is_empty() && ad.len() <= 2 {
                if let Ok(m) = ad.parse::<u32>() {
                    if (1..=99).contains(&m) {
                        max = Some(m);
                    }
                }
            }
        }
    }
    match (cur, max) {
        (Some(c), Some(m)) if c <= m => Some((c, Some(m))),
        (Some(c), None) => Some((c, None)),
        _ => None,
    }
}

/// 整帧等级宽松读数（诊断/日志用）：先分要素直读，失败再走词级候选投票；
/// max 读不出但 cur ≤ 23（等级上限实证 24~37）→ 哨兵 LevelMax=0 按未满级
/// 放行；cur>23 且 max 读不出 → 保守返回 `None`（不猜）。
/// 裁切重读未移植（见模块头注释）。
#[must_use]
pub fn read_level_loose(obs: &Observation) -> Option<PlayerStatus> {
    let lv_head = find_head(obs, "等级", 0.28);
    let pt_head = find_head(obs, "能力点", 0.28);
    let points = pt_head.map(|h| parse_single_number(&join_below(obs, h, lv_head)))?;
    let points = points?;
    // 直读（严格版：裸数字不算满级对）。
    // 直读（严格版：裸数字不算满级对）与投票合并：直读值优先，
    // 缺失要素由投票补（C# `cur ??= voted?.Cur; max ??= voted?.Max`）。
    let lv_text = read_level_text(obs);
    let direct = parse_level_pair_loose(&[lv_text]);
    let words = level_value_words(obs);
    let candidates = level_candidates_from_words(&words);
    let voted = vote_level(&candidates);
    let cur = direct.map(|p| p.0).or_else(|| voted.map(|p| p.0));
    let max = direct.and_then(|p| p.1).or_else(|| voted.and_then(|p| p.1));
    let cur = cur?;
    if max.is_none() && cur > 23 {
        return None;
    }
    Some(PlayerStatus {
        level: cur,
        level_max: max.unwrap_or(0),
        points,
    })
}

/// 整帧「等级」表头正下方的值文本（C# `ReadLevelText`）。
#[must_use]
pub fn read_level_text(obs: &Observation) -> Option<String> {
    let lv_head = find_head(obs, "等级", 0.28)?;
    let pt_head = find_head(obs, "能力点", 0.28);
    let text = join_below(obs, lv_head, pt_head);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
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

    #[test]
    fn parse_level_pair_forms() {
        assert_eq!(parse_level_pair("23/26"), Some((23, 26)));
        assert_eq!(parse_level_pair("2326"), Some((23, 26)));
        assert_eq!(parse_level_pair("26"), None); // 独立两位数字不再误判成满级 26/26
        assert_eq!(parse_level_pair("23 / 26"), Some((23, 26)));
        assert_eq!(parse_level_pair("O/26"), None); // O→0，cur=0 非法
        assert_eq!(parse_level_pair("27/26"), None); // cur > max
        assert_eq!(parse_level_pair("abc"), None);
        assert_eq!(parse_level_pair("12345"), None);
    }

    #[test]
    fn parse_single_number_forms() {
        assert_eq!(parse_single_number("44"), Some(44));
        assert_eq!(parse_single_number("086"), Some(86));
        assert_eq!(parse_single_number("O"), Some(0));
        assert_eq!(parse_single_number("1234"), None);
    }

    #[test]
    fn needs_swap_rules() {
        assert!(PlayerStatus {
            level: 26,
            level_max: 26,
            points: 44
        }
        .needs_swap());
        assert!(!PlayerStatus {
            level: 26,
            level_max: 26,
            points: 0
        }
        .needs_swap());
        assert!(PlayerStatus {
            level: 26,
            level_max: 26,
            points: 0
        }
        .is_maxed());
        assert!(!PlayerStatus {
            level: 23,
            level_max: 26,
            points: 44
        }
        .needs_swap());
        assert!(!PlayerStatus {
            level: 23,
            level_max: 0,
            points: 44
        }
        .is_maxed());
    }

    #[test]
    fn read_player_status_from_detail_page() {
        // 详情页：等级列 x≈0.30、能力点列 x≈0.45，值在表头正下方。
        let o = obs(vec![
            w("等级", 0.30, 0.35),
            w("23/26", 0.30, 0.40),
            w("能力点", 0.45, 0.35),
            w("44", 0.45, 0.40),
        ]);
        assert_eq!(
            read_player_status(&o),
            Some(PlayerStatus {
                level: 23,
                level_max: 26,
                points: 44
            })
        );
        // 满级 + 能力点未用完。
        let maxed = obs(vec![
            w("等级", 0.30, 0.35),
            w("26/26", 0.30, 0.40),
            w("能力点", 0.45, 0.35),
            w("12", 0.45, 0.40),
        ]);
        assert!(read_player_status(&maxed).is_some_and(|s| s.needs_swap()));
        // 缺能力点列 → 读不出，不猜。
        let partial = obs(vec![w("等级", 0.30, 0.35), w("26/26", 0.30, 0.40)]);
        assert_eq!(read_player_status(&partial), None);
    }

    #[test]
    fn classify_swap_screen_order() {
        // 动作弹窗（球员动作 + 取消）优先于详情页。
        let popup = obs(vec![w("球员动作", 0.5, 0.5), w("取消", 0.5, 0.6)]);
        assert_eq!(classify_swap_screen(&popup), SwapScreen::ActionPopup);
        // 分配页。
        let alloc = obs(vec![w("推荐分配", 0.5, 0.9)]);
        assert_eq!(classify_swap_screen(&alloc), SwapScreen::Alloc);
        // 卡片类型先于筛选。
        let cardtype = obs(vec![w("不可用的球员", 0.5, 0.8), w("俱乐部球队", 0.3, 0.2)]);
        assert_eq!(classify_swap_screen(&cardtype), SwapScreen::CardType);
        // 排序（整体评价 + 取消）先于筛选。
        let sort = obs(vec![w("整体评价", 0.3, 0.3), w("取消", 0.5, 0.8)]);
        assert_eq!(classify_swap_screen(&sort), SwapScreen::Sort);
        // 筛选。
        let filter = obs(vec![w("俱乐部球队", 0.3, 0.2)]);
        assert_eq!(classify_swap_screen(&filter), SwapScreen::Filter);
        // 详情先于站位（详情页也有「整体实力」+ 战术标签）。
        let detail = obs(vec![
            w("球员动作", 0.5, 0.9),
            w("整体实力", 0.8, 0.2),
            w("基础战术", 0.1, 0.1),
        ]);
        assert_eq!(classify_swap_screen(&detail), SwapScreen::Detail);
        // 站位（侧栏词）先于后备（后备页标题词 + 剩余球员数同屏时仍判站位）。
        let lineup = obs(vec![
            w("替补球员", 0.1, 0.3),
            w("后备球员", 0.1, 0.5),
            w("剩余球员数", 0.2, 0.9),
        ]);
        assert_eq!(classify_swap_screen(&lineup), SwapScreen::Lineup);
        // 后备（无侧栏词）。
        let bench = obs(vec![w("后备球员", 0.5, 0.1), w("剩余球员数", 0.2, 0.9)]);
        assert_eq!(classify_swap_screen(&bench), SwapScreen::Bench);
        // 站位兜底：整体实力 + 整词「战术」。
        let lineup2 = obs(vec![w("整体实力", 0.8, 0.2), w("战术", 0.1, 0.3)]);
        assert_eq!(classify_swap_screen(&lineup2), SwapScreen::Lineup);
        // 「基础战术」不是整词战术 → 不判站位。
        let not_lineup = obs(vec![w("整体实力", 0.8, 0.2), w("基础战术", 0.1, 0.3)]);
        assert_eq!(classify_swap_screen(&not_lineup), SwapScreen::None);
        // 空帧。
        assert_eq!(classify_swap_screen(&obs(vec![])), SwapScreen::None);
    }

    #[test]
    fn dialog_words_and_card_type_filter() {
        let err = obs(vec![w("功能目前无法使用", 0.5, 0.5)]);
        assert!(is_game_error_dialog(&err));
        let confirm = obs(vec![w("确定", 0.5, 0.5)]);
        assert!(has_dialog_confirm_words(&confirm));
        // 卡片类型已设置：第 5 行值列有非「无」的值词。
        let set = obs(vec![w("精选", 0.6, 0.483)]);
        assert!(is_card_type_filter_set(&set));
        let unset = obs(vec![w("无", 0.6, 0.483)]);
        assert!(!is_card_type_filter_set(&unset));
        let empty = obs(vec![]);
        assert!(!is_card_type_filter_set(&empty));
    }

    #[test]
    fn level_candidates_and_vote() {
        // L/J/I 归一为 1；':' 当 '/'；纯数字 = 当前。
        let words = [
            w("L", 0.30, 0.40),
            w("26", 0.30, 0.40),
            w("1:26", 0.30, 0.40),
        ];
        let refs: Vec<&Word> = words.iter().collect();
        let cands = level_candidates_from_words(&refs);
        assert!(cands.contains(&(Some(1), None)));
        assert!(cands.contains(&(Some(26), None)));
        assert!(cands.contains(&(Some(1), Some(26))));
        // 投票：cur 众数平票取小，max 众数平票取大；cur>max 则 max 作废。
        assert_eq!(
            vote_level(&[
                (Some(1), Some(26)),
                (Some(5), Some(29)),
                (Some(1), Some(29))
            ]),
            Some((1, Some(29)))
        );
        // 众数本身占优时平票规则不生效（26 出现 2 次胜过 29 的 1 次）。
        assert_eq!(
            vote_level(&[
                (Some(1), Some(26)),
                (Some(5), Some(26)),
                (Some(1), Some(29))
            ]),
            Some((1, Some(26)))
        );
        assert_eq!(vote_level(&[(Some(27), Some(26))]), Some((27, None)));
        assert_eq!(vote_level(&[]), None);
    }

    #[test]
    fn parse_level_pair_loose_split_sources() {
        // 整串优先。
        assert_eq!(
            parse_level_pair_loose(&[Some("23/26".to_string())]),
            Some((23, Some(26)))
        );
        // 跨来源拼半截：整帧漏「1」、裁切漏「/32」。
        assert_eq!(
            parse_level_pair_loose(&[Some("/32".to_string()), Some("1".to_string())]),
            Some((1, Some(32)))
        );
        // 3 位数拆法。
        assert_eq!(
            parse_level_pair_loose(&[Some("537".to_string())]),
            Some((5, Some(37)))
        );
        assert_eq!(
            parse_level_pair_loose(&[None, Some("abc".to_string())]),
            None
        );
    }

    #[test]
    fn read_level_loose_sentinel() {
        // max 读不出但 cur ≤ 23 → 哨兵 0，按未满级放行。
        let low = obs(vec![
            w("等级", 0.30, 0.35),
            w("18", 0.30, 0.40),
            w("能力点", 0.45, 0.35),
            w("44", 0.45, 0.40),
        ]);
        assert_eq!(
            read_level_loose(&low),
            Some(PlayerStatus {
                level: 18,
                level_max: 0,
                points: 44
            })
        );
        // cur>23 且 max 读不出 → 保守 None。
        let high = obs(vec![
            w("等级", 0.30, 0.35),
            w("27", 0.30, 0.40),
            w("能力点", 0.45, 0.35),
            w("44", 0.45, 0.40),
        ]);
        assert_eq!(read_level_loose(&high), None);
    }

    #[test]
    fn read_rating_and_bench_remaining() {
        let o = obs(vec![
            w("整体实力", 0.855, 0.20),
            w("2403", 0.89, 0.26),
            w("剩余球员数828", 0.15, 0.90),
        ]);
        assert_eq!(read_overall_rating(&o), Some(2403));
        assert_eq!(read_bench_remaining(&o), Some(828));
        assert_eq!(read_remaining_points(&o), None);
    }
}
