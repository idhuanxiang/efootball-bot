//! Same-frame, local OCR reread of a missing match clock. The full observation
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
        self.crop_checked(frame, 32, 20)
    }

    // Single-line recognition accepts a smaller source than text detection.
    // Keep the original minimums for scoreboard and other detector crops.
    pub(crate) fn crop_line(self, frame: &Frame) -> Option<Bgra<'_>> {
        self.crop_checked(frame, 24, 14).map(|(img, _, _)| img)
    }

    // Only for a single glyph whose pixel extent has already been verified.
    pub(crate) fn crop_digit(self, frame: &Frame) -> Option<Bgra<'_>> {
        self.crop_checked(frame, 12, 10).map(|(img, _, _)| img)
    }

    fn crop_checked(self, frame: &Frame, min_w: u32, min_h: u32) -> Option<(Bgra<'_>, u32, u32)> {
        let x0 = (self.x0 * frame.w as f32).floor() as u32;
        let x1 = (self.x1 * frame.w as f32).ceil() as u32;
        let y0 = (self.y0 * frame.h as f32).floor() as u32;
        let y1 = (self.y1 * frame.h as f32).ceil() as u32;
        let w = x1.checked_sub(x0)?;
        let h = y1.checked_sub(y0)?;
        if w < min_w
            || h < min_h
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

fn recover_in_region(
    frame: &Frame,
    region: Region,
    recognize: &mut impl FnMut(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Vec<Word> {
    let Some((crop, x, y)) = region.crop(frame) else {
        return Vec::new();
    };
    let Some(words) = recognize(&crop) else {
        return Vec::new();
    };
    let merged = merge_line_words(&words);
    // Prefer an intact clock: grouping can join it with adjacent text.
    let unique = |words: &[Word]| {
        let mut matching = words.iter().filter(|w| is_clock_standalone(&w.text));
        let first = matching.next().cloned();
        (first, matching.next().is_some())
    };
    let word = match unique(&words) {
        (Some(word), false) => word,
        (_, true) => return Vec::new(),
        (None, false) => match unique(&merged) {
            (Some(word), false) => word,
            _ => return Vec::new(),
        },
    };
    if ![word.x, word.y, word.w, word.h]
        .iter()
        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        || !word.score.is_finite()
        || word.w <= 0.0
        || word.h <= 0.0
    {
        return Vec::new();
    }
    let mut mapped = word;
    mapped.w = mapped.w.min(1.0 - mapped.x) * crop.w as f32 / frame.w as f32;
    mapped.h = mapped.h.min(1.0 - mapped.y) * crop.h as f32 / frame.h as f32;
    mapped.x = (x as f32 + mapped.x * crop.w as f32) / frame.w as f32;
    mapped.y = (y as f32 + mapped.y * crop.h as f32) / frame.h as f32;
    if region.contains(&mapped) { vec![mapped] } else { Vec::new() }
}

/// Only reread the clock after the full observation has identified the page.
/// Scores already visible in full-frame OCR are left alone. A missing
/// score never schedules extra inference on the controller/settlement path.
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
        let first = recover_in_region(frame, LIVE_HUD, &mut recognize);
        if first.is_empty() && LIVE_HUD_WIDE.yellow_share(frame) > 0.10 {
            return recover_in_region(frame, LIVE_HUD_WIDE, &mut recognize);
        }
        return first;
    }
    if page != PageKind::MatchPause {
        return Vec::new();
    }
    if obs.words.iter().chain(&obs.merged_words())
        .any(|w| SUMMARY_HUD.contains(w) && is_clock_standalone(&w.text))
    {
        return Vec::new();
    }
    recover_in_region(frame, SUMMARY_HUD, &mut recognize)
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
    fn full_time_never_crops_and_missing_score_does_not_block_settlement() {
        use crate::{engine::BotEngine, BotAction};
        use v2_core::AppConfig;

        let mut obs = Observation::default();
        for (text, x, y) in [("全场", 0.62, 0.074), ("下一步", 0.86, 0.92)] {
            obs.words.push(Word { y, h: 0.04, ..word(text, x) });
        }
        assert!(recover(&frame(), &obs, PageKind::FullTime, |_| {
            panic!("do not invoke OCR for missing full-time numbers")
        }).is_empty());
        let mut engine = BotEngine::new(AppConfig::default());
        engine.force_match_started_secs_ago(300);
        assert!(engine.tick(&obs).is_confirm());
        assert!(!engine.match_active());
        assert_eq!(engine.matches_done(), 1);
        assert!(!engine.is_stopped());
        let _next = engine.tick(&obs);
        assert_eq!(engine.matches_done(), 1);
        assert_ne!(_next, BotAction::Back);
    }

    #[test]
    fn pause_reread_only_recovers_clock_and_does_not_retry_for_missing_score() {
        let f = frame();
        let obs = Observation::default();
        let recovered = recover(&f, &obs, PageKind::MatchPause, |_| {
            Some(vec![word("27:30", 0.35), word("0-3", 0.65)])
        });
        assert_eq!(recovered.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["27:30"]);
        let obs = Observation { words: recovered, ..obs };
        assert!(recover(&f, &obs, PageKind::MatchPause, |_| {
            panic!("clock is already available; no score-only OCR")
        }).is_empty());
    }

    #[test]
    fn real_match_clocks_with_both_local_model_tiers() {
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
                (
                    "cnmatch/cn_pause_menu.png",
                    PageKind::MatchPause,
                    &["29:04"][..],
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
