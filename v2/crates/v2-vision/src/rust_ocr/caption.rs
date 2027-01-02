//! Local GoRustOcr caption decoding. Never rewrite full-frame words or cache entries.
use crate::Word;

/// Read a single small 下一步 label in a caller-provided button. The thin 一
/// can look like punctuation or disappear between two isolated glyphs.
/// This is text evidence only. The caller must independently verify layout and focus.
pub fn next_caption(words: &[Word], [left, top, right, bottom]: [f32; 4]) -> bool {
    let mut parts = Vec::new();
    for w in words {
        let x = w.x + w.w * 0.5;
        let y = w.y + w.h * 0.5;
        if !(left..=right).contains(&x) || !(top..=bottom).contains(&y) {
            continue;
        }
        if !(0.70..=1.0).contains(&w.score)
            || !(0.008..=0.075).contains(&w.h)
            || !(0.003..=0.12).contains(&w.w)
        {
            continue;
        }
        let text = w.text.trim();
        if text.chars().all(|c| c.is_ascii_digit()) || matches!(text, "A" | "a") {
            continue;
        }
        if parts.len() == 3 || text.len() > 12 {
            return false;
        }
        parts.push((w, y, text));
    }
    parts.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    for pair in parts.windows(2) {
        let (a, ay, _) = pair[0];
        let (b, by, _) = pair[1];
        let gap = b.x - a.x - a.w;
        if (ay - by).abs() > (a.h.min(b.h) * 0.48).clamp(0.009, 0.019)
            || !(-0.010..=0.025).contains(&gap)
        {
            return false;
        }
    }
    let label: String = parts.iter().map(|p| p.2).collect();
    matches!(label.trim_end_matches(['A', 'a']), "下一步" | "下-步" | "下－步" | "下—步" | "下步")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_caption_preserves_original_and_respects_geometry() {
        let word = |s: &str, x| Word {
            text: s.into(), x, y: 0.92, w: 0.019, h: 0.03, score: 0.714,
        };
        let roi = [0.78, 0.85, 0.98, 0.99];
        for left in ["下-", "下一", "下", "下－"] {
            let mut words = [word("步", 0.898), word(left, 0.875), word("2", 0.95)];
            assert!(next_caption(&words, roi));
            assert_eq!(words[1].text, left);
            words[0].x = 0.954;
            assert!(!next_caption(&words, roi));
            words[0].x = 0.898;
            words[0].y = 0.87;
            assert!(!next_caption(&words, roi));
        }
        for bad in ["返回", "取消", "支付", "下", "步", "下一", "下-"] {
            assert!(!next_caption(&[word(bad, 0.87)], roi));
        }
    }
}
