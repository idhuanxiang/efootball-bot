//! Additional R21c evidence. No signal in this module authorizes a key.
use crate::{match_brain::*, match_numbers::Region, Detect, Observation, Word};

fn usable(o: &Observation) -> bool {
    !o.evidence_stale && !o.mostly_black && !o.yolo_timed_out && !o.slow_frame_degraded
}

fn footer(d: &Detect) -> bool {
    matches!(d.c, CLASS_BTN_CONFIRM | CLASS_SKIP_PROMPT)
        && d.s >= 0.35
        && (0.72..=0.88).contains(&d.x)
        && (0.82..=0.96).contains(&d.y)
        && (0.09..=0.26).contains(&d.w)
        && (0.035..=0.12).contains(&d.h)
}

/// 运行时与采样共用的高置信度按钮文字。调用方负责限定按钮区域。
pub fn footer_caption(w: &Word) -> Option<&'static str> {
    if !(0.90..=1.0).contains(&w.score) {
        return None;
    }
    match crate::ocr_norm::normalize_text(&w.text)
        .to_ascii_lowercase()
        .as_str()
    {
        "跳过" | "跳過" | "skip" => Some("跳过"),
        "下一步" | "继续" | "next" | "continue" => Some("下一步"),
        "确认" | "确定" | "ok" | "confirm" => Some("确认"),
        _ => None,
    }
}

pub(crate) fn read_footer(
    o: &Observation,
    read: impl FnOnce(Region) -> Option<Word>,
) -> Option<&'static str> {
    if !usable(o)
        || !o.probes.has_pixels
        || !o.probes.blue_advance_button
        || !o.popup_buttons.is_empty()
        || o.probes.dialog_panel_on_black
        || o.probes.unlabelled_popup_button
        // Reading a caption is evidence collection, not input authorization.
        // Weak decoration must not prevent a local read on an isolated blue
        // control. A verified loader or competing modal still blocks it.
        || o.probes.loading_veto(true)
        || o.detects
            .iter()
            .any(|d| matches!(d.c, CLASS_POPUP_PANEL | CLASS_LOADING_INDICATOR) && d.s >= 0.45)
    {
        return None;
    }
    let mut candidates = o.detects.iter().filter(|d| footer(d));
    let d = candidates.next()?;
    // Count one physical button even if the decoder supplies both classes.
    if candidates.any(|a| (a.x - d.x).abs() > 0.02 || (a.y - d.y).abs() > 0.02) {
        return None;
    }
    let mut words = o
        .words
        .iter()
        .filter(|w| {
            let (x, y) = (w.x + w.w / 2., w.y + w.h / 2.);
            (d.x..=d.x + d.w).contains(&x) && (d.y..=d.y + d.h).contains(&y)
        })
        .filter_map(footer_caption);
    if let Some(first) = words.next() {
        return words.all(|s| s == first).then_some(first);
    }
    // Crop the caption to the left of the A glyph in the native image.
    let crop = Region {
        x0: d.x + d.w * 0.12,
        x1: d.x + d.w * 0.74,
        y0: d.y + d.h * 0.18,
        y1: d.y + d.h * 0.82,
    };
    read(crop).as_ref().and_then(footer_caption)
}

pub(crate) fn focus_agrees(o: &Observation) -> bool {
    if !usable(o) || !o.probes.has_pixels {
        return false;
    }
    let [ok] = o.popup_buttons.as_slice() else {
        return false;
    };
    if !ok.is_confirm || ok.label != "ok" {
        return false;
    }
    let mut focus = o
        .detects
        .iter()
        .filter(|d| d.c == CLASS_BUTTON_FOCUSED && d.s >= 0.75);
    focus.next().is_some_and(|d| {
        (d.x + d.w / 2. - ok.center_x).abs() < 0.045
            && (d.y + d.h / 2. - ok.center_y).abs() < 0.03
            && (0.18..0.5).contains(&d.w)
            && (0.04..0.15).contains(&d.h)
    }) && focus.next().is_none()
}

// The fourth card is offscreen until the list scrolls. Never infer completion
// from a box alone or from a badge that belongs to a neighbouring card.
pub(crate) fn weekly(o: &Observation) -> (u8, u8) {
    let (mut cards, mut badges) = (0, 0);
    if usable(o)
        && o.probes.has_pixels
        && o.popup_buttons.is_empty()
        && !o.probes.dialog_panel_on_black
    {
        for d in o.detects.iter().filter(|d| d.s >= 0.60) {
            for (i, right) in [0.352, 0.643, 0.946].into_iter().enumerate() {
                if d.c == CLASS_EVENT_CARD
                    && (d.x + d.w - right).abs() < 0.045
                    && (0.20..0.34).contains(&d.w)
                    && (0.50..0.78).contains(&d.h)
                    && (0.12..0.26).contains(&d.y)
                {
                    cards |= 1 << i;
                }
                if d.c == CLASS_REWARD_CLAIMED
                    && o.probes.weekly_card_green_checks[i]
                    && (d.x + d.w / 2. - right).abs() < 0.06
                    && (0.15..0.265).contains(&(d.y + d.h / 2.))
                    && d.w < 0.09
                    && d.h < 0.14
                {
                    badges |= 1 << i;
                }
            }
        }
    }
    (cards, badges & cards)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn button(c: i32) -> Detect {
        Detect {
            c,
            s: 0.9,
            x: 0.78,
            y: 0.90,
            w: 0.19,
            h: 0.07,
        }
    }
    fn word(text: &str) -> Word {
        Word {
            text: text.into(),
            score: 0.99,
            x: 0.86,
            y: 0.92,
            w: 0.04,
            h: 0.03,
        }
    }

    #[test]
    fn release_replay_470_caption_overrides_class_and_never_authorizes_input() {
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        o.probes.blue_advance_button = true;
        for c in [CLASS_BTN_CONFIRM, CLASS_SKIP_PROMPT] {
            o.detects = vec![button(c)];
            for text in ["跳过", "下一步", "确认"] {
                o.replace_words(vec![word(text)]);
                assert_eq!(read_footer(&o, |_| panic!()), Some(text));
            }
            o.replace_words(vec![word("跳过"), word("确认")]);
            assert_eq!(read_footer(&o, |_| panic!()), None);
            o.replace_words(vec![]);
            assert_eq!(read_footer(&o, |_| Some(word("Skip"))), Some("跳过"));
            assert_eq!(read_footer(&o, |_| Some(word("购买"))), None);
            o.probes.corner_loading_spinner = true;
            assert_eq!(read_footer(&o, |_| Some(word("下一步"))), Some("下一步"));
            o.probes.corner_loading_verified = true;
            assert_eq!(read_footer(&o, |_| panic!()), None);
            o.probes.corner_loading_verified = false;
            o.probes.corner_loading_spinner = false;
            o.evidence_stale = true;
            assert_eq!(read_footer(&o, |_| panic!()), None);
            o.evidence_stale = false;
        }
    }

    #[test]
    fn only_one_aligned_focused_ok_can_support_a_notice() {
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        o.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "ok".into(),
            is_confirm: true,
            center_x: 0.5,
            center_y: 0.7,
            w: 0.06,
            h: 0.04,
            luma: 80,
            accent: 0.0,
        });
        o.detects.push(Detect {
            c: CLASS_BUTTON_FOCUSED,
            x: 0.35,
            y: 0.66,
            w: 0.3,
            h: 0.08,
            ..button(6)
        });
        assert!(focus_agrees(&o));
        o.popup_buttons[0].label = "取消".into();
        assert!(!focus_agrees(&o));
        o.popup_buttons[0].label = "ok".into();
        o.detects.push(button(CLASS_BUTTON_FOCUSED));
        assert!(!focus_agrees(&o));
    }

    #[test]
    fn badges_require_current_card_and_green_pixels() {
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        o.detects = vec![
            Detect {
                c: CLASS_EVENT_CARD,
                x: 0.06,
                y: 0.18,
                w: 0.28,
                h: 0.65,
                ..button(7)
            },
            Detect {
                c: CLASS_REWARD_CLAIMED,
                x: 0.31,
                y: 0.16,
                w: 0.03,
                h: 0.06,
                ..button(8)
            },
        ];
        assert_eq!(weekly(&o), (1, 0));
        o.probes.weekly_card_green_checks[0] = true;
        assert_eq!(weekly(&o), (1, 1));
        o.detects[1].x = 0.61;
        assert_eq!(weekly(&o), (1, 0));
        o.mostly_black = true;
        assert_eq!(weekly(&o), (0, 0));
    }
}
