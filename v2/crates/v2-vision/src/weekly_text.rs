//! A bounded re-read of two weekly-event labels that can lose glyphs at base scale.
//! A candidate only selects a crop: it never supplies or substitutes the text.
use crate::{rust_ocr::RustOcr, Bgra, Word};

const REWARD_DONE: &str = "获得的主要奖励";
const AI_INTRO: &str = "这是一个对阵AI活动";

#[derive(PartialEq, Debug)]
enum Label {
    Reward,
    Intro,
}

#[derive(Debug)]
struct Retry {
    index: usize,
    bounds: [f32; 4],
    label: Label,
}

fn center(word: &Word) -> (f32, f32) {
    (word.x + word.w / 2.0, word.y + word.h / 2.0)
}

fn has_word(words: &[Word], text: &str, x: std::ops::Range<f32>, y: std::ops::Range<f32>) -> bool {
    words.iter().any(|w| {
        let (cx, cy) = center(w);
        w.text.trim() == text && x.contains(&cx) && y.contains(&cy)
    })
}

fn retry_candidate(words: &[Word]) -> Option<Retry> {
    let retry = words.iter().enumerate().find_map(|(index, word)| {
        let text = word.text.trim();
        let (_, y) = center(word);
        if text != REWARD_DONE
            && text.starts_with("获得的主要")
            && (0.63..0.73).contains(&word.x)
            && (0.55..0.64).contains(&y)
        {
            // The detector can split this short label and truncate its first box.
            // Include the entire label, but not the next reward row or icon.
            Some(Retry {
                index,
                bounds: [word.x - 0.005, y - 0.021, word.x + 0.104, y + 0.021],
                label: Label::Reward,
            })
        } else if (0.02..0.20).contains(&word.x)
            && (0.18..0.33).contains(&y)
            && word.w >= 0.20
            && matches!(
                text.strip_prefix("这是一个")
                    .and_then(|s| s.split_once("活动"))
                    .map(|p| p.0),
                Some("对难A" | "对难AI" | "对阵A")
            )
        {
            Some(Retry {
                index,
                bounds: [
                    word.x - 0.002,
                    word.y - 0.002,
                    word.x + word.w + 0.003,
                    word.y + word.h + 0.002,
                ],
                label: Label::Intro,
            })
        } else {
            None
        }
    })?;

    // Require the surrounding UI from this exact image. A phrase in normal body
    // text, a notification, the ladder page, or another module is not enough.
    let corroborated = match retry.label {
        Label::Reward => {
            has_word(words, "前往比赛", 0.02..0.34, 0.12..0.36)
                && has_word(words, "总活动积分", 0.33..0.70, 0.11..0.36)
                && !has_word(words, REWARD_DONE, 0.63..1.0, 0.55..0.64)
        }
        Label::Intro => {
            has_word(words, "进入", 0.06..0.48, 0.60..0.83)
                && has_word(words, "详情", 0.06..0.48, 0.78..0.94)
        }
    };
    corroborated.then_some(retry)
}

pub(super) fn reread(img: &Bgra<'_>, engine: &mut RustOcr, words: &mut Vec<Word>) {
    let Some(Retry {
        index,
        bounds,
        label,
    }) = retry_candidate(words)
    else {
        return;
    };
    let [x0, y0, x1, y1] = bounds;
    let pixels = [
        x0 * img.w as f32,
        y0 * img.h as f32,
        x1 * img.w as f32,
        y1 * img.h as f32,
    ];
    let Ok(Some(verified)) = engine.recognize_line(img, pixels) else {
        return;
    };
    if !verified.score.is_finite() || verified.score < 0.85 {
        return;
    }
    match label {
        Label::Reward if verified.text.trim() == REWARD_DONE => {
            words[index] = verified;
            // Discard OCR fragments belonging to this same short label. Leave the
            // underlying count, the reward icon, and other rows alone.
            for i in (0..words.len()).rev() {
                if i != index {
                    let (x, y) = center(&words[i]);
                    if (x0..x1).contains(&x) && (y0..y1).contains(&y) {
                        words.remove(i);
                    }
                }
            }
        }
        Label::Intro
            if verified.text.trim().starts_with(AI_INTRO)
                && verified.text.chars().count() >= words[index].text.chars().count() =>
        {
            words[index] = verified;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32, w: f32) -> Word {
        Word {
            text: text.into(),
            x,
            y,
            w,
            h: 0.03,
            score: 0.9,
        }
    }

    #[test]
    fn only_rereads_a_suspect_reward_on_the_weekly_home() {
        let mut words = vec![
            word("前往比赛", 0.10, 0.23, 0.05),
            word("总活动积分", 0.36, 0.18, 0.08),
            word("离获得主要奖励还差3,000点积分", 0.67, 0.58, 0.19),
        ];
        assert!(retry_candidate(&words).is_none());
        words[2].text = "获得的主要要奖".into();
        assert_eq!(retry_candidate(&words).unwrap().label, Label::Reward);
        assert!(retry_candidate(&words[1..]).is_none());
        words[2].text = REWARD_DONE.into();
        assert!(retry_candidate(&words).is_none());
    }

    #[test]
    fn only_rereads_the_intro_phrase_with_both_buttons() {
        let mut words = vec![
            word(
                "这是一个对难A活动，你可以根据自己的技术水平设置赛事等级。完成",
                0.05,
                0.24,
                0.40,
            ),
            word("进入", 0.24, 0.74, 0.04),
            word("详情", 0.24, 0.84, 0.04),
        ];
        assert!(retry_candidate(&words[..2]).is_none());
        assert_eq!(retry_candidate(&words).unwrap().label, Label::Intro);
        words[0].text = "这是一个对阵玩家活动，你可以根据自己的技术水平设置赛事等级".into();
        assert!(retry_candidate(&words).is_none());
    }
}
