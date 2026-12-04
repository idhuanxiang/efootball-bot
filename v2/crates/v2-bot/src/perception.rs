//! 一帧的感知结果：M2 所有大脑（MatchBrain / PopupBrain / 各场景）的共同输入。
//!
//! 对应 C# 侧 `OcrResult` + YOLO 检测 + `Frame.mostly_black`：
//! - `words`：OCR 词块，坐标归一化到 0..1（与 `v2_vision::Word` 同语义）；
//! - `detects`：YOLO 检测，`c` 为类别 id（见 `v2_vision::YOLO_CLASSES`），
//!   坐标归一化到 0..1（与 `v2_vision::Detect` 同语义）；
//! - `mostly_black`：是否基本全黑（与 `v2_vision::Frame::mostly_black` 同口径）。

pub use v2_vision::{Detect, Word};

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

    /// 整串文本是否包含 `needle`（子串匹配，与 C# `ContainsJoined` 同语义）。
    ///
    /// G02：匹配底本与 needle 都走繁简归一（`ocr_norm::normalize_text`），
    /// 「關鍵比賽」等繁体误读帧也能命中；原始词文本与日志不受影响。
    #[must_use]
    pub fn contains_joined(&self, needle: &str) -> bool {
        let hay = crate::ocr_norm::normalize_text(&self.joined_text());
        let n = crate::ocr_norm::normalize_text(needle);
        if n.chars().any(|c| c.is_ascii_alphabetic()) {
            hay.to_lowercase().contains(&n.to_lowercase())
        } else {
            hay.contains(&n)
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
