//! 满级换人巡逻的 OCR 读数部分：C# `MaxLevelSwapBrain` 的读数函数移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Scenarios/MyLeague/MaxLevelSwapBrain.cs`
//!（`ReadParts` / `ParseLevelPair` / `ParseSingleNumber` / `PlayerStatus`）。
//!
//! # 口径与边界
//!
//! - 满级 = 等级 x/x（当前 = 上限）**且**能力点未用完（`NeedsSwap`）；
//!   能力点已用完的满级球员直接换（C# 用户 2026-10-24 修正——
//!   本模块只提供读数与 `needs_swap` 判定，换人执行见下）；
//! - 读数取自球员详情页数据栏（「等级」「能力点」表头正下方的值列，
//!   OCR 读数，**不是**像素探针——C# 的逐人巡检本体也是 OCR 读数；
//!   站位页本身不印等级，须先按 A 进详情页）；
//! - 完整的 11 人巡逻控制器（沿 ↑←↑→→→→→↓← 巡检、能力点分配页、
//!   后备换入、排序弹窗）未在本批落地：巡逻导航须在站位页/详情页/
//!   球员动作弹窗/能力点页之间多步跳转，无 Windows 真机帧验证就
//!   盲发导航风险高（站位页按错 = 换错人）。本批只落地读数函数 +
//!   引擎侧比赛中满级提示检测（G15①）与站位页读数接线（见
//!   `MyLeagueScenario::handle_max_level_swap` 的 `swap_read_status`）；
//!   巡逻控制器待真机帧验证后补。

use crate::Observation;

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
        2 => {
            // 单数×自身兜底：如 "26" 可能是 26/26 的斜杠丢失。
            let v: u32 = digits.parse().ok()?;
            if v == 0 || v > 99 {
                return None;
            }
            Some((v, v))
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
        .min_by(|a, b| {
            word_cy(a)
                .partial_cmp(&word_cy(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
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
    cands.sort_by(|a, b| {
        word_cy(a)
            .partial_cmp(&word_cy(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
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
        assert_eq!(parse_level_pair("26"), Some((26, 26)));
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
}
