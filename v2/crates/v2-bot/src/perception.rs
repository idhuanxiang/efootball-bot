//! 一帧的感知结果：M2 所有大脑（MatchBrain / PopupBrain / 各场景）的共同输入。
//!
//! 对应 C# 侧 `OcrResult` + YOLO 检测 + `Frame.mostly_black`：
//! - `words`：OCR 词块，坐标归一化到 0..1（与 `v2_vision::Word` 同语义）；
//! - `detects`：YOLO 检测，`c` 为类别 id（见 `v2_vision::YOLO_CLASSES`），
//!   坐标归一化到 0..1（与 `v2_vision::Detect` 同语义）；
//! - `mostly_black`：是否基本全黑（与 `v2_vision::Frame::mostly_black` 同口径）。

pub use v2_vision::{Detect, Word};

use std::sync::OnceLock;

use crate::popup_brain::PopupButton;
use crate::probes::ScreenProbes;

/// 一帧的感知结果。
#[derive(Debug, Clone, Default)]
pub struct Observation {
    /// OCR 词块（归一化坐标）。
    pub words: Vec<Word>,
    /// YOLO 检测（归一化坐标）。
    pub detects: Vec<Detect>,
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
    /// 弹窗按钮（含像素亮度/青蓝探针，G14：引擎 `observe()` 算出；
    /// 为空 = 无像素输入，`PopupBrain` 走词路保守路径）。
    pub popup_buttons: Vec<PopupButton>,
    /// 归一化后的整串文本（O1 优化缓存）：`contains_joined` 原来每次调用
    /// 都重排词、重拼串、重归一（全仓 218 处调用点，每拍几十次）；
    /// 现在每帧只算一次，`OnceLock` 让 `&self` 方法也能懒算。
    /// `pub` 是为了让 134 处已有的 `Observation { ..Default::default() }`
    /// 构造点不用改：**缓存字段，不要手动赋值**；`words` 构造后不再改动，
    /// 缓存不会过期。
    pub joined_normalized: OnceLock<String>,
    /// 同上，小写版（带 ASCII 字母的 needle 匹配用，避免每次 `to_lowercase`）。
    /// 同样是缓存字段，不要手动赋值。
    pub joined_normalized_lower: OnceLock<String>,
}

impl Observation {
    /// 所有 OCR 词按阅读顺序（先 y 后 x）拼成的整串文本。
    ///
    /// 对应 C# `OcrResult.JoinedText`：`ContainsJoined` 就是在这串上做子串匹配。
    #[must_use]
    pub fn joined_text(&self) -> String {
        let mut words: Vec<&Word> = self.words.iter().collect();
        words.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut out = String::new();
        for w in words {
            out.push_str(&w.text);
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

    /// 是否检出指定 YOLO 类别（`class_id` 见 `v2_vision::YOLO_CLASSES` 顺序）。
    #[must_use]
    pub fn has_detect(&self, class_id: i32) -> bool {
        self.detects.iter().any(|d| d.c == class_id)
    }

    /// 指定类别的最佳检测（置信度最高），没有返回 `None`。
    #[must_use]
    pub fn best_detect(&self, class_id: i32) -> Option<&Detect> {
        self.detects
            .iter()
            .filter(|d| d.c == class_id)
            .max_by(|a, b| a.s.partial_cmp(&b.s).unwrap_or(std::cmp::Ordering::Equal))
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
}
