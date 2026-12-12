//! Verify one horizontal move against a frame captured after key release.
//! An identical focus can be animation latency. Never synthesize a second key.
use super::{BotAction, Observation, PageKind};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Proceed,
    Wait,
    Unchanged,
    Unexpected,
}

#[derive(Clone, Copy)]
pub(super) struct FocusReview {
    before: usize,
    wanted: usize,
    released: Instant,
    waited: bool,
}

impl FocusReview {
    pub(super) fn begin(
        page: PageKind,
        obs: &Observation,
        action: &BotAction,
        released: Instant,
    ) -> Option<Self> {
        if page != PageKind::MatchHub || !usable(obs) || obs.hub_focus_needs_retry {
            return None;
        }
        let before = obs.focused_hub_slot?;
        // A direction at the edge can legitimately scroll the carousel in place.
        let wanted = match action.inner() {
            BotAction::DpadLeft if (1..=2).contains(&before) => before - 1,
            BotAction::DpadRight if before < 2 => before + 1,
            _ => return None,
        };
        Some(Self {
            before,
            wanted,
            released,
            waited: false,
        })
    }

    pub(super) fn check(
        pending: &mut Option<Self>,
        page: PageKind,
        obs: &Observation,
        now: Instant,
    ) -> Outcome {
        let Some(mut review) = pending.take() else {
            return Outcome::Proceed;
        };
        if now.saturating_duration_since(review.released) > Duration::from_secs(4)
            || !usable(obs)
            || page != PageKind::MatchHub
        {
            return Outcome::Proceed;
        }
        let focus = obs.focused_hub_slot.filter(|_| !obs.hub_focus_needs_retry);
        if focus == Some(review.wanted) {
            return Outcome::Proceed;
        }
        if !review.waited {
            review.waited = true;
            *pending = Some(review);
            return Outcome::Wait;
        }
        if focus == Some(review.before) {
            Outcome::Unchanged
        } else {
            Outcome::Unexpected
        }
    }
}

fn usable(obs: &Observation) -> bool {
    obs.probes.has_pixels
        && !obs.mostly_black
        && !obs.evidence_stale
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && !obs.probes.pitch_like
        && obs.popup_buttons.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use BotAction::*;
    use PageKind::MatchHub;

    #[test]
    fn a_still_hub_waits_once_but_a_verified_move_never_waits() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(1);
        let mut p = FocusReview::begin(MatchHub, &obs, &DpadRight.with_wait(800), now);
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, now),
            Outcome::Wait
        );
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, now),
            Outcome::Unchanged
        );
        assert!(p.is_none());
        p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
        obs.focused_hub_slot = Some(0);
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, now),
            Outcome::Proceed
        );
        assert!(p.is_none());
        assert!(FocusReview::begin(MatchHub, &obs, &DpadLeft, now).is_none());
        assert!(FocusReview::begin(MatchHub, &obs, &Confirm, now).is_none());
    }

    #[test]
    fn conflicting_focus_is_reported_and_popups_or_page_changes_cancel_the_watch() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(1);
        let mut p = FocusReview::begin(MatchHub, &obs, &DpadRight, now);
        let mut next = obs.clone();
        next.focused_hub_slot = Some(0);
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &next, now),
            Outcome::Wait
        );
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &next, now),
            Outcome::Unexpected
        );
        for page in [PageKind::HasConfirm, PageKind::InMatch, PageKind::Unknown] {
            p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
            assert_eq!(
                FocusReview::check(&mut p, page, &obs, now),
                Outcome::Proceed
            );
            assert!(p.is_none());
        }
        p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
        obs.probes.dialog_panel_on_black = true;
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, now),
            Outcome::Proceed
        );
        assert!(p.is_none());
    }
}
