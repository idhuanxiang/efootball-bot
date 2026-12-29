//! 一帧的感知结果：M2 所有大脑（MatchBrain / PopupBrain / 各场景）的共同输入。
//!
//! 对应 C# 侧 `OcrResult` + YOLO 检测 + `Frame.mostly_black`：
//! - `words`：OCR 词块，坐标归一化到 0..1（与 `v2_vision::Word` 同语义）；
//! - `detects`：YOLO 检测，`c` 为类别 id（见 `v2_vision::YOLO_CLASSES_11`），
//!   坐标归一化到 0..1（与 `v2_vision::Detect` 同语义）；
//! - `mostly_black`：是否基本全黑（与 `v2_vision::Frame::mostly_black` 同口径）。

pub use v2_vision::{Detect, Word};

use std::sync::OnceLock;

use crate::contracts::PopupButton;
use crate::probes::ScreenProbes;

/// Exact label geometry, from one word or from adjacent words on the same UI row.
#[derive(Debug, PartialEq)]
pub(crate) struct LocalLabel {
    pub left: f32,
    pub right: f32,
    pub center_y: f32,
}

/// Match only the selected UI region. Try a single word first, then join exact
/// fragments across small gaps. This does not change the OCR text or its caches.
pub(crate) fn find_local_label(
    words: &[Word],
    label: &str,
    in_region: impl Fn(&Word) -> bool,
) -> Option<LocalLabel> {
    let cy = |w: &Word| w.y + w.h * 0.5;
    let span = |first: &Word, last: &Word| LocalLabel {
        left: first.x,
        right: last.x + last.w,
        center_y: (cy(first) + cy(last)) * 0.5,
    };
    let mut local = Vec::new();
    for word in words.iter().filter(|w| in_region(w)) {
        let text = crate::ocr_norm::normalize_text(&word.text);
        if text == label {
            return Some(span(word, word));
        }
        if !text.is_empty() {
            local.push((word, text));
        }
    }
    local.sort_unstable_by(|(a, _), (b, _)| a.x.total_cmp(&b.x));
    for (i, (first, start)) in local.iter().enumerate() {
        let Some(mut rest) = label.strip_prefix(start.as_str()) else { continue };
        let mut previous = *first;
        for (part, text) in &local[i + 1..] {
            let row_slop = (first.h.min(part.h) * 0.48).clamp(0.009, 0.019);
            if (cy(first) - cy(part)).abs() > row_slop {
                continue;
            }
            let gap = part.x - (previous.x + previous.w);
            if part.x <= previous.x || !(-0.010..=0.025).contains(&gap) {
                break;
            }
            let Some(tail) = rest.strip_prefix(text.as_str()) else { break };
            if tail.is_empty() {
                return Some(span(first, part));
            }
            rest = tail;
            previous = part;
        }
    }
    None
}

/// 词块按阅读顺序聚成排版行（C# `OcrResult.GetGroupedLines` 同口径）。
///
/// C# `BuildJoinedText` 拼接前先做行聚类，注释写明原因：「避免同一行某字 Y 微抖 1px
/// 就被全局 Y 排序打乱词序」。v2 原来 `joined_text`/`compact_joined` 用纯
/// `sort_by(y).then(x)` 全局排序，同行字 Y 微抖时会被邻行的字插进中间，
/// 「前往比赛」被拼成「前往比活赛动」导致 `ContainsJoined` 漏匹配。
/// 现与 `text_lines`、C# 共用这一份聚类：先按 (y,x) 排序，逐词并入
/// `|行平均中心y - 词中心y| < max(词高,行平均高)*0.7` 的首个组，再按行心 y 排序、
/// 行内按 x 排序。返回的每行已按阅读顺序，调用方只需拼接。
/// 视觉词块坐标与置信度均为有限值（防 NaN 混入排序或几何判定）。
#[must_use]
pub fn is_finite_word(w: &Word) -> bool {
    w.x.is_finite() && w.y.is_finite() && w.w.is_finite() && w.h.is_finite() && w.score.is_finite()
}

/// 视觉检测框坐标与置信度均为有限值。
#[must_use]
pub fn is_finite_detect(d: &Detect) -> bool {
    d.x.is_finite() && d.y.is_finite() && d.w.is_finite() && d.h.is_finite() && d.s.is_finite()
}

#[must_use]
/// Canonical live-decision contract: already-normalized detector boxes from
/// the official 11-class schema (0..11). Offline replay must use exactly the same filter.
pub fn valid_live_detect(d: &Detect) -> bool {
    is_finite_detect(d) && (0..11).contains(&d.c)
        && (0.0..=1.0).contains(&d.s) && d.w > 0.0 && d.h > 0.0
        && d.x < 1.0 && d.y < 1.0 && d.x + d.w > 0.0 && d.y + d.h > 0.0
}

#[must_use]
pub fn grouped_lines(words: &[Word]) -> Vec<Vec<&Word>> {
    let mut sorted: Vec<&Word> = words.iter().filter(|w| is_finite_word(w)).collect();
    sorted.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    // 每组：(词, 中心y之和, 高之和)。
    let mut groups: Vec<(Vec<&Word>, f32, f32)> = Vec::new();
    for w in sorted {
        let cy = w.y + w.h / 2.0;
        let mut hit: Option<usize> = None;
        for (i, g) in groups.iter().enumerate() {
            let n = g.0.len() as f32;
            let avg_y = g.1 / n;
            let avg_h = g.2 / n;
            if (avg_y - cy).abs() < w.h.max(avg_h) * 0.7 {
                hit = Some(i);
                break;
            }
        }
        match hit {
            Some(i) => {
                groups[i].0.push(w);
                groups[i].1 += cy;
                groups[i].2 += w.h;
            }
            None => groups.push((vec![w], cy, w.h)),
        }
    }
    let mut lines: Vec<(Vec<&Word>, f32)> = groups
        .into_iter()
        .map(|(mut ws, sum_cy, _)| {
            ws.sort_by(|a, b| a.x.total_cmp(&b.x));
            let avg_cy = sum_cy / ws.len() as f32;
            (ws, avg_cy)
        })
        .collect();
    lines.sort_by(|a, b| a.1.total_cmp(&b.1));
    lines.into_iter().map(|(ws, _)| ws).collect()
}

/// 同行按水平间距合并碎片词（`<= 2.5 * avg_char_width`；C# `OcrRecognizer.SplitByHorizontalGap` 同口径）。
#[must_use]
pub fn merge_line_words(words: &[Word]) -> Vec<Word> {
    let mut out = Vec::new();
    for line in grouped_lines(words) {
        let mut cur: Option<Word> = None;
        for w in line {
            match cur.take() {
                None => cur = Some(w.clone()),
                Some(mut prev) => {
                    let chars = prev.text.chars().count().max(1) as f32;
                    let char_w = (prev.w / chars).max(0.008);
                    let gap = w.x - (prev.x + prev.w);
                    if gap <= char_w * 2.5 {
                        let right = (prev.x + prev.w).max(w.x + w.w);
                        let top = prev.y.min(w.y);
                        let bottom = (prev.y + prev.h).max(w.y + w.h);
                        prev.text.push_str(&w.text);
                        prev.x = prev.x.min(w.x);
                        prev.y = top;
                        prev.w = (right - prev.x).max(0.0);
                        prev.h = (bottom - top).max(0.0);
                        prev.score = prev.score.min(w.score);
                        cur = Some(prev);
                    } else {
                        out.push(prev);
                        cur = Some(w.clone());
                    }
                }
            }
        }
        if let Some(last) = cur {
            out.push(last);
        }
    }
    out
}

/// 一帧的感知结果。
#[derive(Debug, Clone, Default)]
pub struct Observation {
    /// Same-frame footer evidence only. Never appended to page OCR or used as a command.
    pub footer_caption: Option<&'static str>,
    /// OCR 词块（归一化坐标）。
    pub words: Vec<Word>,
    /// YOLO 检测（归一化坐标）。
    pub detects: Vec<Detect>,
    /// OCR 或 YOLO 来自不同像素帧；保留给诊断，不能用于动作决策。
    pub evidence_stale: bool,
    /// 本帧 YOLO 单次超时并安全降级（允许结合当前帧 OCR 执行低风险推进，禁止高风险操作）。
    pub yolo_timed_out: bool,
    /// 连续慢帧（3~5s）达上限后允许的低风险推进标记，同样禁止高风险操作。
    pub slow_frame_degraded: bool,
    /// 是否基本全黑。
    pub mostly_black: bool,
    /// 帧宽（像素）。
    pub width: u32,
    /// 帧高（像素）。
    pub height: u32,
    /// 像素探针结果（G01：引擎 `observe()` 每帧从 BGRA 算出；
    /// `has_pixels == false` = 无像素输入，退回词路行为）。
    pub probes: ScreenProbes,
    /// 比赛页磁贴焦点格（G37：`probes::find_focused_slot`，`None` = 判不出）。
    pub focused_hub_slot: Option<usize>,
    /// Borderline hub geometry failed both the exact reread and the white-ring check.
    pub hub_focus_needs_retry: bool,
    /// 弹窗按钮（含像素亮度/青蓝探针，G14：引擎 `observe()` 算出；
    /// 为空 = 无像素输入，`PopupBrain` 走词路保守路径）。
    pub popup_buttons: Vec<PopupButton>,
    /// 归一化后的整串文本（O1 优化缓存）：`contains_joined` 原来每次调用
    /// 都重排词、重拼串、重归一（全仓 218 处调用点，每拍几十次）；
    /// 现在每帧只算一次，`OnceLock` 让 `&self` 方法也能懒算。
    /// `pub` 是为了让 134 处已有的 `Observation { ..Default::default() }`
    /// 构造点不用改：**缓存字段，不要手动赋值**；构造后须通过
    /// `replace_words` 替换 OCR，避免沿用旧缓存。
    pub joined_normalized: OnceLock<String>,
    /// 同上，小写版（带 ASCII 字母的 needle 匹配用，避免每次 `to_lowercase`）。
    /// 同样是缓存字段，不要手动赋值。
    pub joined_normalized_lower: OnceLock<String>,
}

impl Observation {
    /// Append a local reread without cloning the original word list twice.
    pub(crate) fn with_additional_words(&self, extra: impl IntoIterator<Item = Word>) -> Self {
        let mut enriched = self.clone();
        enriched.words.extend(extra.into_iter().filter(is_finite_word));
        enriched.joined_normalized.take();
        enriched.joined_normalized_lower.take();
        enriched
    }

    pub(crate) fn replace_words(&mut self, mut words: Vec<Word>) {
        words.retain(is_finite_word);
        self.words = words;
        self.joined_normalized.take();
        self.joined_normalized_lower.take();
    }

    /// 所有 OCR 词按阅读顺序（先聚类成行、行内按 x）拼成的整串文本。
    ///
    /// 对应 C# `OcrResult.JoinedText`（`BuildJoinedText` 先 `GetGroupedLines` 再拼）：
    /// `ContainsJoined` 就是在这串上做子串匹配。注意这里的行聚类与
    /// `match_brain::compact_joined` / `text_lines` 共用 `grouped_lines`，三处行切分一致。
    #[must_use]
    pub fn joined_text(&self) -> String {
        // C# `BuildJoinedText`：先按行聚类，行内按 x 拼；不要纯 y 全局排序，
        // 否则同行字 Y 微抖会被邻行字插队（见 `grouped_lines` 注释）。
        let mut out = String::new();
        for line in grouped_lines(&self.words) {
            for w in line {
                out.push_str(&w.text);
            }
        }
        out
    }

    /// 归一化后的整串文本（O1 缓存：每帧只算一次，供匹配与活性探针共用）。
    #[must_use]
    pub fn normalized_joined(&self) -> &str {
        self.joined_normalized
            .get_or_init(|| crate::ocr_norm::normalize_text(&self.joined_text()))
    }

    /// 整串文本是否包含 `needle`（子串匹配，与 C# `ContainsJoined` 同语义）。
    ///
    /// G02：匹配底本与 needle 都走繁简归一（`ocr_norm::normalize_text`），
    /// 「關鍵比賽」等繁体误读帧也能命中；原始词文本与日志不受影响。
    /// O1：底本走 `normalized_joined()` 缓存，不再每次调用重算。
    #[must_use]
    pub fn contains_joined(&self, needle: &str) -> bool {
        let n = crate::ocr_norm::normalize_text(needle);
        if n.chars().any(|c| c.is_ascii_alphabetic()) {
            let hay_lower = self
                .joined_normalized_lower
                .get_or_init(|| self.normalized_joined().to_lowercase());
            hay_lower.contains(&n.to_lowercase())
        } else {
            self.normalized_joined().contains(&n)
        }
    }

    /// 是否包含任意一个候选词（与 C# `ContainsAny` 同语义，归一后匹配）。
    #[must_use]
    pub fn contains_any(&self, needles: &[&str]) -> bool {
        needles.iter().any(|n| self.contains_joined(n))
    }

    /// OCR 词数。
    #[must_use]
    pub fn word_count(&self) -> usize {
        self.words.len()
    }

    /// 同行水平近邻合并词（C# `OcrResult.MergedWords` 同口径）。
    #[must_use]
    pub fn merged_words(&self) -> Vec<Word> {
        merge_line_words(&self.words)
    }

    /// 是否检出指定 YOLO 类别（`class_id` 见 `v2_vision::YOLO_CLASSES_11` 顺序）。
    #[must_use]
    pub fn has_detect(&self, class_id: i32) -> bool {
        self.detects.iter().any(|d| d.c == class_id)
    }

    /// 指定类别的最佳检测（置信度最高），没有返回 `None`。
    #[must_use]
    pub fn best_detect(&self, class_id: i32) -> Option<&Detect> {
        self.detects
            .iter()
            .filter(|d| d.c == class_id && is_finite_detect(d))
            .max_by(|a, b| a.s.total_cmp(&b.s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w: 0.1,
            h: 0.05,
            score: 0.9,
        }
    }

    #[test]
    fn local_label_joins_adjacent_fragments_but_rejects_other_rows_and_gaps() {
        let part = |text, x, y| Word { w: 0.015, h: 0.024, ..word(text, x, y) };
        let lookup = |words: &[Word]| find_local_label(words, "下一步", |w| w.x > 0.68 && w.y > 0.82);
        let good = vec![part("步", 0.849, 0.910), part("下", 0.812, 0.906), part("一", 0.832, 0.914)];
        assert!(lookup(&good).is_some());
        let mut wrong = good.clone();
        wrong[0].y -= 0.055;
        assert!(lookup(&wrong).is_none());
        let mut gap = good.clone();
        gap[0].x += 0.060;
        assert!(lookup(&gap).is_none());
        let mut extra = good.clone();
        extra.push(part("赛", 0.840, 0.911));
        assert!(lookup(&extra).is_none());
        let outside = vec![part("下一", 0.40, 0.905), part("步", 0.42, 0.905)];
        assert!(lookup(&outside).is_none());
        let joined = vec![part("下一步", 0.80, 0.90)];
        assert!(lookup(&joined).is_some());
    }

    #[test]
    fn joined_text_is_reading_order_and_contains_joined_matches() {
        let obs = Observation {
            words: vec![word("比赛回放", 0.5, 0.5), word("今天的进球", 0.1, 0.1)],
            ..Default::default()
        };
        assert_eq!(obs.joined_text(), "今天的进球比赛回放");
        assert!(obs.contains_joined("比赛回放"));
        assert!(obs.contains_any(&["集锦", "比赛回放"]));
        assert!(!obs.contains_joined("全场最佳"));
        assert_eq!(obs.word_count(), 2);
    }

    /// C# `BuildJoinedText` 行聚类的核心目的：同一行的字 Y 有抖动时，
    /// 行内按 x 还原词序，不能被全局 y 排序打乱。全局排序会把「前往比赛」
    /// 拼成「赛前往比活动」（「赛」的 y 恰好最小而被排到最前）。
    #[test]
    fn joined_text_groups_rows_when_y_jitters() {
        let obs = Observation {
            words: vec![
                word("前往", 0.10, 0.5000),
                word("比", 0.24, 0.5020),  // 同一行，y 微抖 +0.002
                word("赛", 0.30, 0.4980),  // 同一行，y 微抖 -0.002
                word("活动", 0.10, 0.5600), // 下一行，y 明显更大
            ],
            ..Default::default()
        };
        // 行聚类后应为「前往比赛」+「活动」，不是 y 排序的「赛前往比活动」。
        assert_eq!(obs.joined_text(), "前往比赛活动");
        assert!(obs.contains_joined("前往比赛"));
        assert!(obs.contains_joined("活动"));
    }

    /// O1 回归：重复匹配结果稳定（归一串每帧只算一次，缓存不改变语义）；
    /// 计时打印供人工核对（基线 1000 次约 4.2ms，缓存后应 <1ms）。
    #[test]
    fn contains_joined_repeated_calls_are_cached() {
        let mut words = Vec::new();
        for i in 0..20 {
            words.push(word(
                &format!("比赛回放测试词{i}"),
                i as f32 * 0.04,
                i as f32 * 0.04,
            ));
        }
        let obs = Observation {
            words,
            ..Default::default()
        };
        let t0 = std::time::Instant::now();
        let mut hits = 0;
        for _ in 0..500 {
            if obs.contains_joined("比赛") {
                hits += 1;
            }
            if obs.contains_any(&["回放", "不存在的词", "测试"]) {
                hits += 1;
            }
        }
        eprintln!(
            "[o1-bench] contains 1000 calls: {:?} hits={hits}",
            t0.elapsed()
        );
        assert_eq!(hits, 1000);
        // 归一缓存只算一次：同一帧上繁体 needle 也应命中同一缓存。
        assert!(obs.contains_joined("比賽回放"));
    }

    #[test]
    fn has_detect_and_best_detect_pick_highest_score() {
        let obs = Observation {
            detects: vec![
                Detect {
                    c: 2,
                    s: 0.6,
                    x: 0.1,
                    y: 0.1,
                    w: 0.1,
                    h: 0.1,
                },
                Detect {
                    c: 2,
                    s: 0.9,
                    x: 0.5,
                    y: 0.5,
                    w: 0.1,
                    h: 0.1,
                },
                Detect {
                    c: 1,
                    s: 0.8,
                    x: 0.2,
                    y: 0.2,
                    w: 0.1,
                    h: 0.1,
                },
            ],
            ..Default::default()
        };
        assert!(obs.has_detect(2));
        assert!(!obs.has_detect(4));
        assert_eq!(obs.best_detect(2).map(|d| d.s), Some(0.9));
        assert!(obs.best_detect(4).is_none());
    }

    #[test]
    fn nan_words_and_detects_are_filtered_without_panicking() {
        let mut obs = Observation::default();
        obs.replace_words(vec![
            word("正常", 0.2, 0.3),
            word("坏词", f32::NAN, 0.4),
        ]);
        assert_eq!(obs.words.len(), 1);
        assert_eq!(obs.words[0].text, "正常");

        obs.detects = vec![
            Detect { c: 1, s: f32::NAN, x: 0.1, y: 0.1, w: 0.1, h: 0.1 },
            Detect { c: 1, s: 0.7, x: 0.2, y: 0.2, w: 0.1, h: 0.1 },
        ];
        assert_eq!(obs.best_detect(1).map(|d| d.s), Some(0.7));
        let raw = [word("A", f32::NAN, 0.1), word("B", 0.3, 0.1)];
        let lines = grouped_lines(&raw);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 1);
    }
}
