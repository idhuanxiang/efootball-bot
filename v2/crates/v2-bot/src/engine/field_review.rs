//! Require agreement across two captures only for uncertain menu crops.
//! The previous word is never copied into the next observation.
use super::{Observation, PageKind, Word};
use crate::ui_ocr::UiOcrRequest;
use std::time::{Duration, Instant};

const MIN_SCORE: f32 = 0.80;
const STRONG_SCORE: f32 = 0.94;
const MAX_AGE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct FieldReview(Option<Candidate>);

#[derive(PartialEq)]
enum Focus {
    Hub(Option<usize>, [Option<String>; 3]),
    Weekly(Option<u8>),
    League(crate::probes::LeagueDifficultyProbe),
    Go(bool),
    Other,
}

struct Candidate {
    request: UiOcrRequest,
    page: PageKind,
    focus: Focus,
    dimensions: (u32, u32),
    label: String,
    center: (f32, f32),
    seen: Instant,
}

impl FieldReview {
    pub(super) fn pending(&self) -> bool {
        self.0.is_some()
    }

    /// No more than one extra capture. If evidence conflicts, leave the field
    /// missing and let the scenario's bounded fallback run on the raw frame.
    pub(super) fn accept(
        &mut self,
        previous: Self,
        request: UiOcrRequest,
        page: PageKind,
        obs: &Observation,
        word: &Word,
        now: Instant,
    ) -> bool {
        if !(MIN_SCORE..=1.0).contains(&word.score)
            || obs.evidence_stale
            || obs.mostly_black
            || !obs.probes.has_pixels
            || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || !obs.popup_buttons.is_empty()
            || (matches!(request, UiOcrRequest::Hub(_)) && obs.hub_focus_needs_retry)
        {
            return false;
        }
        let focus = match request {
            UiOcrRequest::Hub(_) => Focus::Hub(
                obs.focused_hub_slot,
                std::array::from_fn(|i| crate::hub_tiles::title_at_slot(obs, i)),
            ),
            UiOcrRequest::Difficulty(_, true) => Focus::League(obs.probes.league_difficulty),
            UiOcrRequest::Difficulty(_, false) => Focus::Weekly(obs.probes.weekly_difficulty_focus),
            UiOcrRequest::LeagueGo => Focus::Go(obs.probes.league_go_match_focused),
            _ => Focus::Other,
        };
        let dimensions = (obs.width, obs.height);
        let center = (word.x + word.w * 0.5, word.y + word.h * 0.5);
        if let Some(first) = previous.0 {
            return first.request == request
                && first.page == page
                && first.focus == focus
                && first.dimensions == dimensions
                && first.label == word.text
                && now.saturating_duration_since(first.seen) <= MAX_AGE
                && (first.center.0 - center.0).abs() <= 0.025
                && (first.center.1 - center.1).abs() <= 0.015;
        }
        if word.score >= STRONG_SCORE {
            return true;
        }
        self.0 = Some(Candidate {
            request,
            page,
            focus,
            dimensions,
            label: word.text.clone(),
            center,
            seen: now,
        });
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> (Observation, Word) {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.width = 1280;
        obs.height = 720;
        obs.focused_hub_slot = Some(0);
        (
            obs,
            Word {
                text: "活动".into(),
                x: 0.5,
                y: 0.62,
                w: 0.1,
                h: 0.05,
                score: 0.86,
            },
        )
    }
    fn submit(r: &mut FieldReview, obs: &Observation, word: &Word, now: Instant) -> bool {
        let prev = std::mem::take(r);
        r.accept(
            prev,
            UiOcrRequest::Hub("活动"),
            PageKind::MatchHub,
            obs,
            word,
            now,
        )
    }

    #[test]
    fn strong_reads_are_immediate_and_uncertain_ones_need_two_frames() {
        let (obs, mut w) = sample();
        let now = Instant::now();
        let mut r = FieldReview::default();
        assert!(!submit(&mut r, &obs, &w, now));
        assert!(r.pending());
        w.x += 0.004;
        assert!(submit(&mut r, &obs, &w, now + Duration::from_millis(100)));
        assert!(!r.pending());
        w.score = 0.99;
        assert!(submit(&mut r, &obs, &w, now));
        for score in [0.0, 0.79, f32::NAN, f32::INFINITY] {
            w.score = score;
            assert!(!submit(&mut r, &obs, &w, now));
            assert!(!r.pending());
        }
    }

    #[test]
    fn scrolling_cards_invalidate_a_weak_read_even_when_focus_slot_is_fixed() {
        let (mut obs, w) = sample();
        let now = Instant::now();
        let mut r = FieldReview::default();
        obs.words.push(Word { x: 0.12, text: "锦标赛".into(), ..w.clone() });
        assert!(!submit(&mut r, &obs, &w, now));
        obs.words[0].text = "初出茅庐".into();
        assert!(!submit(&mut r, &obs, &w, now + Duration::from_millis(100)));
        assert!(!r.pending());
    }

    #[test]
    fn moved_difficulty_selection_invalidates_a_weak_read() {
        for centered in [true, false] {
            let (mut obs, mut w) = sample();
            w.text = "标准".into();
            let mut r = FieldReview::default();
            let req = UiOcrRequest::Difficulty("标准", centered);
            let t = Instant::now();
            assert!(!r.accept(Default::default(), req, PageKind::LeaguePage, &obs, &w, t));
            obs.probes.weekly_difficulty_focus = Some(2);
            obs.probes.league_difficulty.checked = Some(1);
            let previous = std::mem::take(&mut r);
            assert!(!r.accept(previous, req, PageKind::LeaguePage, &obs, &w, t));
            assert!(!r.pending());
        }
    }

    #[test]
    fn weak_field_never_survives_a_focus_page_text_or_geometry_conflict() {
        let now = Instant::now();
        for case in 0..9 {
            let (mut obs, mut w) = sample();
            let mut r = FieldReview::default();
            assert!(!submit(&mut r, &obs, &w, now));
            let mut at = now;
            match case {
                0 => obs.focused_hub_slot = Some(1),
                1 => w.text = "我的联赛".into(),
                2 => w.y += 0.05,
                3 => obs.width = 1024,
                4 => obs.evidence_stale = true,
                5 => obs.probes.dialog_panel_on_black = true,
                6 => obs.mostly_black = true,
                7 => at += Duration::from_secs(3),
                _ => {
                    let previous = std::mem::take(&mut r);
                    assert!(!r.accept(
                        previous,
                        UiOcrRequest::Hub("活动"),
                        PageKind::MainMenu,
                        &obs,
                        &w,
                        now
                    ));
                    continue;
                }
            }
            assert!(!submit(&mut r, &obs, &w, at));
            assert!(!r.pending());
        }
    }
}
