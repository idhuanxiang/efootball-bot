//! Same-frame, local OCR reread of isolated match numbers. The full observation
//! selects the region; a crop never identifies a page or replaces its text.
use v2_vision::{Bgra, Frame};

use crate::{
    match_brain::{has_scoreboard, is_clock_standalone, PageKind},
    perception::merge_line_words,
    Observation, Word,
};

#[derive(Clone, Copy)]
pub(crate) struct Region {
    pub(crate) x0: f32,
    pub(crate) y0: f32,
    pub(crate) x1: f32,
    pub(crate) y1: f32,
}

const LIVE_HUD: Region = Region {
    x0: 0.223,
    y0: 0.052,
    x1: 0.297,
    y1: 0.124,
};
const SUMMARY_HUD: Region = Region {
    x0: 0.545,
    y0: 0.035,
    x1: 0.71,
    y1: 0.235,
};

const LIVE_HUD_WIDE: Region = Region {
    x0: 0.218,
    y0: 0.055,
    x1: 0.308,
    y1: 0.182,
};

impl Region {
    fn banner_offset(self, y: f32) -> Self {
        Self {
            y0: self.y0 + y,
            y1: self.y1 + y,
            ..self
        }
    }

    fn yellow_share(self, frame: &Frame) -> f32 {
        let Some((image, _, _)) = self.crop(frame) else {
            return 0.0;
        };
        let mut total = 0;
        let mut yellow = 0;
        for y in (0..image.h as usize).step_by(3) {
            for x in (0..image.w as usize).step_by(3) {
                let i = y * image.stride as usize + x * 4;
                let [b, g, r] = [image.data[i], image.data[i + 1], image.data[i + 2]];
                total += 1;
                yellow += usize::from(r >= 165 && g >= 155 && b < 100);
            }
        }
        yellow as f32 / total.max(1) as f32
    }
}

impl Region {
    fn contains(self, word: &Word) -> bool {
        let x = word.x + word.w / 2.0;
        let y = word.y + word.h / 2.0;
        (self.x0..self.x1).contains(&x) && (self.y0..self.y1).contains(&y)
    }

    pub(crate) fn crop(self, frame: &Frame) -> Option<(Bgra<'_>, u32, u32)> {
        let x0 = (self.x0 * frame.w as f32).floor() as u32;
        let x1 = (self.x1 * frame.w as f32).ceil() as u32;
        let y0 = (self.y0 * frame.h as f32).floor() as u32;
        let y1 = (self.y1 * frame.h as f32).ceil() as u32;
        let w = x1.checked_sub(x0)?;
        let h = y1.checked_sub(y0)?;
        if w < 32
            || h < 20
            || x1 > frame.w
            || y1 > frame.h
            || frame.stride < frame.w.checked_mul(4)?
        {
            return None;
        }
        let stride = frame.stride as usize;
        let start = (y0 as usize)
            .checked_mul(stride)?
            .checked_add(x0 as usize * 4)?;
        let end = ((y1 - 1) as usize)
            .checked_mul(stride)?
            .checked_add(x1 as usize * 4)?;
        let data = frame.bgra.get(start..end)?;
        Some((
            Bgra {
                data,
                w,
                h,
                stride: frame.stride,
            },
            x0,
            y0,
        ))
    }
}

fn is_score(text: &str) -> bool {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let Some((left, right)) = text.split_once(['-', '–', '−', '－', '—']) else {
        return false;
    };
    [left, right]
        .iter()
        .all(|s| (1..=2).contains(&s.len()) && s.bytes().all(|n| n.is_ascii_digit()))
}

fn is_single_score(text: &str) -> bool {
    let text = text.trim();
    (1..=2).contains(&text.len()) && text.bytes().all(|c| c.is_ascii_digit())
}

fn compact_score_regions(frame: &Frame) -> Option<[Region; 2]> {
    let left = Region {
        x0: 0.426,
        y0: 0.145,
        x1: 0.478,
        y1: 0.222,
    };
    let right = Region {
        x0: 0.516,
        y0: 0.145,
        x1: 0.565,
        y1: 0.222,
    };
    let stripe = Region {
        x0: 0.465,
        y0: 0.226,
        x1: 0.535,
        y1: 0.258,
    };
    [0.0, 0.041].into_iter().find_map(|offset| {
        let pair = [left.banner_offset(offset), right.banner_offset(offset)];
        (stripe.banner_offset(offset).yellow_share(frame) > 0.72
            && pair.iter().all(|r| r.yellow_share(frame) > 0.28))
        .then_some(pair)
    })
}

// Only invoked when rereading an already identified match clock region.
fn clock_with_letter_zero(text: &str) -> Option<String> {
    match text.trim().as_bytes() {
        [b'O', b':', a @ b'0'..=b'5', b @ b'0'..=b'9'] =>
            Some(format!("0:{}{}", char::from(*a), char::from(*b))),
        _ => None,
    }
}

fn is_clock_candidate(text: &str) -> bool {
    is_clock_standalone(text) || clock_with_letter_zero(text).is_some()
}

fn recover_in_region(
    frame: &Frame,
    region: Region,
    want_clock: bool,
    want_score: bool,
    single_score: bool,
    recognize: &mut impl FnMut(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Vec<Word> {
    let Some((crop, x, y)) = region.crop(frame) else {
        return Vec::new();
    };
    let Some(words) = recognize(&crop) else {
        return Vec::new();
    };
    let merged = merge_line_words(&words);
    let mut recovered = Vec::with_capacity(2);
    let mut add_unique = |predicate: fn(&str) -> bool, fix_clock: bool| {
        // Prefer intact tokens: grouping can join a short clock above a large score.
        let mut raw = words.iter().filter(|w| predicate(&w.text));
        let word = if let Some(word) = raw.next() {
            if raw.next().is_some() {
                return;
            }
            word
        } else {
            let mut matches = merged.iter().filter(|w| predicate(&w.text));
            let Some(word) = matches.next() else { return };
            if matches.next().is_some() {
                return;
            }
            word
        };
        if ![word.x, word.y, word.w, word.h]
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            || !word.score.is_finite()
            || word.w <= 0.0
            || word.h <= 0.0
        {
            return;
        }
        let mut mapped = word.clone();
        if fix_clock {
            if let Some(corrected) = clock_with_letter_zero(&mapped.text) {
                mapped.text = corrected;
            }
        }
        mapped.x = (x as f32 + word.x * crop.w as f32) / frame.w as f32;
        mapped.y = (y as f32 + word.y * crop.h as f32) / frame.h as f32;
        mapped.w = word.w.min(1.0 - word.x) * crop.w as f32 / frame.w as f32;
        mapped.h = word.h.min(1.0 - word.y) * crop.h as f32 / frame.h as f32;
        if region.contains(&mapped) {
            recovered.push(mapped);
        }
    };
    if want_clock {
        add_unique(is_clock_candidate, true);
    }
    if want_score {
        add_unique(if single_score {
            is_single_score
        } else {
            is_score
        }, false);
    }
    recovered
}

/// Only reread missing values after the full observation has identified the page.
pub(crate) fn recover(
    frame: &Frame,
    obs: &Observation,
    page: PageKind,
    mut recognize: impl FnMut(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Vec<Word> {
    if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black {
        return Vec::new();
    }
    if page == PageKind::InMatch && obs.probes.pitch_like && !has_scoreboard(obs) {
        let first = recover_in_region(frame, LIVE_HUD, true, false, false, &mut recognize);
        if first.is_empty() && LIVE_HUD_WIDE.yellow_share(frame) > 0.10 {
            return recover_in_region(frame, LIVE_HUD_WIDE, true, false, false, &mut recognize);
        }
        return first;
    }
    if !matches!(page, PageKind::MatchPause | PageKind::FullTime) {
        return Vec::new();
    }
    let merged = obs.merged_words();
    let in_summary = |test: fn(&str) -> bool| {
        obs.words
            .iter()
            .chain(&merged)
            .any(|w| SUMMARY_HUD.contains(w) && test(&w.text))
    };
    let want_score = !in_summary(is_score);
    let want_clock = page == PageKind::MatchPause && !in_summary(is_clock_standalone);
    if !want_clock && !want_score {
        return Vec::new();
    }
    // The Colab fixtures also contain the in-stadium final banner: two
    // separate numbers around a logo. Never take a single side as a score.
    if page == PageKind::FullTime {
        if let Some([left, right]) = compact_score_regions(frame) {
            let read = |region: Region, read: &mut _| {
                let mut existing = obs
                    .words
                    .iter()
                    .filter(|w| region.contains(w) && is_single_score(&w.text));
                if let Some(word) = existing.next() {
                    return existing.next().is_none().then(|| word.clone());
                }
                recover_in_region(frame, region, false, true, true, read).pop()
            };
            let Some(l) = read(left, &mut recognize) else {
                return Vec::new();
            };
            let Some(r) = read(right, &mut recognize) else {
                return Vec::new();
            };
            let x = l.x.min(r.x);
            let y = l.y.min(r.y);
            return vec![Word {
                text: format!("{}-{}", l.text.trim(), r.text.trim()),
                x,
                y,
                w: (l.x + l.w).max(r.x + r.w) - x,
                h: (l.y + l.h).max(r.y + r.h) - y,
                score: l.score.min(r.score),
            }];
        }
    }
    recover_in_region(
        frame,
        SUMMARY_HUD,
        want_clock,
        want_score,
        false,
        &mut recognize,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame {
            w: 1280,
            h: 720,
            stride: 1280 * 4 + 16,
            bgra: vec![128; (1280 * 4 + 16) * 720],
            dbg: String::new(),
        }
    }

    fn word(text: &str, x: f32) -> Word {
        Word {
            text: text.into(),
            x,
            y: 0.4,
            w: 0.12,
            h: 0.14,
            score: 0.9,
        }
    }

    #[test]
    fn remaps_a_valid_clock_to_the_current_frames_scoreboard() {
        let mut obs = Observation::default();
        obs.probes.pitch_like = true;
        let found = recover(&frame(), &obs, PageKind::InMatch, |crop| {
            assert!(crop.w < 400 && crop.h < 90 && crop.stride > crop.w * 4);
            Some(vec![word("0:31", 0.6)])
        });
        assert_eq!(found.len(), 1);
        assert!(has_scoreboard(&Observation {
            words: found,
            ..obs
        }));
    }

    #[test]
    fn repairs_letter_o_only_in_an_unambiguous_clock_crop() {
        let mut obs = Observation::default();
        obs.probes.pitch_like = true;
        let f = frame();
        let read = |page, text| recover(&f, &obs, page, |_| Some(vec![word(text, 0.6)]));
        assert_eq!(read(PageKind::InMatch, "O:31")[0].text, "0:31");
        assert!(read(PageKind::InMatch, "O:61").is_empty());
        assert!(read(PageKind::InMatch, "TEAM O:31").is_empty());
        assert!(read(PageKind::InMatch, "OO:31").is_empty());
        assert!(read(PageKind::FullTime, "O:31").is_empty());
        assert!(read(PageKind::MatchHub, "O:31").is_empty());
        assert!(recover(&f, &obs, PageKind::InMatch, |_| {
            Some(vec![word("O:31", 0.2), word("1:31", 0.6)])
        }).is_empty());
    }

    #[test]
    fn crop_does_not_run_on_stale_or_unrelated_pages() {
        let mut obs = Observation {
            evidence_stale: true,
            ..Default::default()
        };
        assert!(recover(&frame(), &obs, PageKind::FullTime, |_| unreachable!()).is_empty());
        obs.evidence_stale = false;
        assert!(recover(&frame(), &obs, PageKind::MatchHub, |_| unreachable!()).is_empty());
        obs.probes.dialog_panel_on_black = true;
        assert!(recover(&frame(), &obs, PageKind::FullTime, |_| unreachable!()).is_empty());
    }

    #[test]
    fn accepts_one_numeric_score_and_rejects_noise_and_ambiguity() {
        let obs = Observation::default();
        let f = frame();
        assert!(recover(&f, &obs, PageKind::FullTime, |_| Some(vec![word(
            "season 2026-27",
            0.2
        )]))
        .is_empty());
        assert!(recover(&f, &obs, PageKind::FullTime, |_| Some(vec![
            word("2-2", 0.2),
            word("0-3", 0.6)
        ]))
        .is_empty());
        assert!(recover(&f, &obs, PageKind::FullTime, |_| None).is_empty());
        let words = recover(&f, &obs, PageKind::FullTime, |_| {
            Some(vec![word("2−2", 0.4)])
        });
        assert_eq!(words[0].text, "2−2");
        assert!(words[0].x > 0.60 && words[0].x < 0.68);
        let obs = Observation { words, ..obs };
        assert!(recover(&f, &obs, PageKind::FullTime, |_| unreachable!()).is_empty());
    }

    #[test]
    fn compact_banner_requires_both_digits_and_handles_window_chrome() {
        for offset in [0.0, 0.041] {
            let mut f = frame();
            let mut paint = |r: Region| {
                let x0 = (r.x0 * f.w as f32).floor() as usize;
                let x1 = (r.x1 * f.w as f32).ceil() as usize;
                let y0 = ((r.y0 + offset) * f.h as f32).floor() as usize;
                let y1 = ((r.y1 + offset) * f.h as f32).ceil() as usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let off = y * f.stride as usize + x * 4;
                        f.bgra[off..off + 4].copy_from_slice(&[40, 228, 255, 255]);
                    }
                }
            };
            paint(Region {
                x0: 0.426,
                y0: 0.145,
                x1: 0.478,
                y1: 0.222,
            });
            paint(Region {
                x0: 0.516,
                y0: 0.145,
                x1: 0.565,
                y1: 0.222,
            });
            paint(Region {
                x0: 0.465,
                y0: 0.226,
                x1: 0.535,
                y1: 0.258,
            });
            let obs = Observation::default();
            let mut call = 0;
            let words = recover(&f, &obs, PageKind::FullTime, |_| {
                call += 1;
                Some(vec![word(if call == 1 { "0" } else { "4" }, 0.4)])
            });
            assert_eq!(call, 2);
            assert_eq!(
                words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
                ["0-4"]
            );
            assert!(recover(&f, &obs, PageKind::FullTime, |_| Some(vec![word(
                "4th", 0.4
            )]))
            .is_empty());
        }
    }

    #[test]
    fn real_match_numbers_with_both_local_model_tiers() {
        use std::path::Path;
        use v2_core::config::{OcrEngineKind, OcrModelTier};
        use v2_vision::{Ep, Vision, VisionOptions};

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let models = repo.join("src/EfootballBot/models");
        let fixtures = repo.join("tests/EfootballBot.Tests/TestData");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(
                &models,
                Ep::Cpu,
                VisionOptions {
                    tier,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(vision.ocr_engine(), OcrEngineKind::RustOcr);
            assert_eq!(vision.ocr_tier(), tier);
            for (path, page, expected) in [
                ("inmatch_user_1.png", PageKind::InMatch, &["0:31"][..]),
                ("fulltime_user_1.png", PageKind::FullTime, &["2-2"][..]),
                (
                    "cnmatch/cn_pause_menu.png",
                    PageKind::MatchPause,
                    &["0-3", "29:04"][..],
                ),
            ] {
                let (bgra, w, h) = v2_vision::load_image_bgra(&fixtures.join(path)).unwrap();
                let f = Frame {
                    bgra,
                    w,
                    h,
                    stride: w * 4,
                    dbg: String::new(),
                };
                let mut obs = Observation::default();
                obs.probes.pitch_like = page == PageKind::InMatch;
                let found = recover(&f, &obs, page, |crop| vision.recognize(crop).ok());
                for &number in expected {
                    assert!(
                        found.iter().any(|w| w.text.trim() == number),
                        "{tier:?} {path}: {found:?}"
                    );
                }
            }
        }
    }
}
