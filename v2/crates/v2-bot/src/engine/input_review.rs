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

#[derive(Clone)]
pub(super) struct FocusReview {
    before: usize,
    wanted: usize,
    released: Instant,
    waited: bool,
    weekly_entry: bool,
    refresh_requested: bool,
    settle: Option<(Instant, String)>,
}

pub(super) fn unique_title(obs: &Observation, slot: usize) -> Option<String> {
    let &(left, right) = crate::hub_tiles::HUB_SLOT_RANGES.get(slot)?;
    let mut titles = crate::hub_tiles::review_tiles(obs)
        .into_iter()
        .filter(|(x, _)| (left..right).contains(x))
        .map(|(_, t)| t);
    let first = titles.next()?;
    titles.all(|other| other == first).then_some(first)
}

// Hand control back to page classification. This never approves a button.
fn fresh_dialog(page: PageKind, obs: &Observation, fresh: bool) -> bool {
    fresh && page == PageKind::HasConfirm && obs.probes.has_pixels
        && !obs.evidence_stale && !obs.mostly_black && !obs.probes.pitch_like
        && !obs.popup_buttons.is_empty()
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
            weekly_entry: false,
            refresh_requested: false,
            settle: None,
        })
    }

    /// Replace only the extra post-tap sleep. Keep the configured hold and gap.
    pub(super) fn destination(
        page: PageKind,
        obs: &Observation,
        action: &BotAction,
    ) -> Option<String> {
        if !(250..=1800).contains(&action.wait_ms())
            || !obs.words.iter().any(|w| !w.text.is_empty())
        {
            return None;
        }
        let review = Self::begin(page, obs, action, Instant::now())?;
        let from = unique_title(obs, review.before)?;
        let target = unique_title(obs, review.wanted)?;
        (from != target).then_some(target)
    }

    pub(super) fn poll_ms(&self, now: Instant) -> u64 {
        let limit = if now.saturating_duration_since(self.released) < Duration::from_millis(240) {
            80
        } else { 120 };
        self.settle.as_ref().filter(|(until, _)| *until > now)
            .map_or(120, |(until, _)| until.duration_since(now).as_micros().div_ceil(1000).clamp(1, limit) as u64)
    }

    pub(super) fn needs_refresh(&self) -> bool { self.waited || self.refresh_requested }

    pub(super) fn for_weekly_entry(mut self, weekly_entry: bool) -> Self {
        self.weekly_entry = weekly_entry;
        self
    }

    pub(super) fn defer(&mut self, title: String, until: Instant) {
        self.settle = Some((until, title));
    }

    pub(super) fn check(
        pending: &mut Option<Self>,
        page: PageKind,
        obs: &Observation,
        fresh: bool,
        now: Instant,
    ) -> Outcome {
        let Some(mut review) = pending.take() else {
            return Outcome::Proceed;
        };
        if fresh_dialog(page, obs, fresh) { return Outcome::Proceed; }
        if review.weekly_entry && page == PageKind::MatchHub
            && now.saturating_duration_since(review.released) < Duration::from_secs(4)
            && (!fresh || !usable(obs) || obs.hub_focus_needs_retry || obs.focused_hub_slot.is_none())
        {
            // Request fresh OCR without counting this observation as the
            // first unchanged focus. Only two usable fresh frames can do that.
            review.refresh_requested = true;
            *pending = Some(review);
            return Outcome::Wait;
        }
        if !review.weekly_entry && !fresh && review.settle.is_some() && now.saturating_duration_since(review.released) < Duration::from_secs(4) {
            review.waited = true;
            *pending = Some(review);
            return Outcome::Wait;
        }
        if let Some((until, title)) = &review.settle {
            if now < *until {
                if page == PageKind::MatchHub
                    && usable(obs)
                    && !obs.hub_focus_needs_retry
                    && obs.focused_hub_slot == Some(review.wanted)
                    && unique_title(obs, review.wanted).as_ref() == Some(title)
                {
                    return Outcome::Proceed;
                }
                *pending = Some(review);
                return Outcome::Wait;
            }
        }
        if now.saturating_duration_since(review.released) > Duration::from_secs(4)
            || !usable(obs)
            || page != PageKind::MatchHub
        {
            return Outcome::Proceed;
        }
        let focus = obs.focused_hub_slot.filter(|_| !obs.hub_focus_needs_retry);
        // An animation can leave the right slot highlighted while the carousel
        // has already replaced its title. A timeout does not prove arrival.
        let matches_title = review.settle.as_ref().is_none_or(|(_, title)| {
            unique_title(obs, review.wanted).as_ref() == Some(title)
        });
        if focus == Some(review.wanted) && matches_title {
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

// Only replace the extra post-tap wait. Never advance on a cached row,
// a changed page, a popup or an unverified selection.
pub(super) struct DifficultyReview {
    pub(super) row: u8,
    pub(super) until: Instant,
}

impl DifficultyReview {
    // Never round a short remaining animation budget up to a full 120 ms poll.
    pub(super) fn poll_ms(&self, now: Instant) -> u64 {
        if now >= self.until { return 80; }
        self.until.saturating_duration_since(now).as_micros().div_ceil(1000).clamp(1, 120) as u64
    }

    pub(super) fn target(obs: &Observation, action: &BotAction) -> Option<u8> {
        use crate::probes::LeagueDifficultyFocus::Row;
        let menu = obs.probes.league_difficulty;
        let Row(from) = menu.focus? else { return None };
        if !usable(obs) || !menu.shows_row(from) || !(350..=420).contains(&action.wait_ms()) {
            return None;
        }
        match action.inner() {
            BotAction::DpadUp => from.checked_sub(1),
            BotAction::DpadDown => from.checked_add(1).filter(|&i| i < 7),
            _ => None,
        }
    }

    pub(super) fn check(pending: &mut Option<Self>, page: PageKind, obs: &Observation,
        fresh: bool, now: Instant) -> Outcome {
        use crate::probes::LeagueDifficultyFocus::Row;
        let Some(review) = pending.as_ref() else { return Outcome::Proceed };
        if fresh_dialog(page, obs, fresh) {
            *pending = None;
            return Outcome::Proceed;
        }
        let menu = obs.probes.league_difficulty;
        let ready = fresh && page == PageKind::DifficultyPage && usable(obs)
            && menu.shows_row(review.row) && menu.focus == Some(Row(review.row));
        if !ready {
            if now < review.until { return Outcome::Wait; }
            if page == PageKind::DifficultyPage && !obs.mostly_black && obs.popup_buttons.is_empty() {
                // One short grace period for delayed input. Never repeat the direction here.
                if now.duration_since(review.until) < Duration::from_millis(240) { return Outcome::Wait; }
                *pending = None;
                return Outcome::Unexpected;
            }
        }
        *pending = None;
        Outcome::Proceed
    }
}

#[test]
fn release_replay_delayed_difficulty_input_waits_for_target_but_has_a_deadline() {
    use crate::probes::LeagueDifficultyFocus::Row;
    let now = Instant::now();
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.probes.league_difficulty.rows = 6;
    obs.probes.league_difficulty.focus = Some(Row(1));
    let mut review = Some(DifficultyReview { row: 2, until: now });
    let page = PageKind::DifficultyPage;
    assert_eq!(DifficultyReview::check(&mut review, page, &obs, true, now), Outcome::Wait);
    assert_eq!(review.as_ref().unwrap().poll_ms(now), 80);
    obs.probes.league_difficulty.focus = Some(Row(2));
    assert_eq!(DifficultyReview::check(&mut review, page, &obs, false, now), Outcome::Wait);
    assert_eq!(DifficultyReview::check(&mut review, page, &obs, true, now), Outcome::Proceed);
    let mut review = Some(DifficultyReview { row: 1, until: now });
    assert_eq!(DifficultyReview::check(&mut review, page, &obs, true, now + Duration::from_millis(240)), Outcome::Unexpected);
    assert!(review.is_none());
}

#[test]
fn difficulty_review_requires_a_fresh_adjacent_visible_row_before_timeout() {
    use crate::probes::LeagueDifficultyFocus::Row;
    let now = Instant::now();
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.probes.league_difficulty.rows = 2;
    obs.probes.league_difficulty.focus = Some(Row(1));
    let row = DifficultyReview::target(&obs, &BotAction::DpadDown.with_wait(420)).unwrap();
    assert_eq!(row, 2);
    assert!(DifficultyReview::target(&obs, &BotAction::Confirm.with_wait(420)).is_none());
    let mut review = Some(DifficultyReview { row, until: now + Duration::from_millis(420) });
    assert_eq!(review.as_ref().unwrap().poll_ms(now), 120);
    assert_eq!(review.as_ref().unwrap().poll_ms(now + Duration::from_millis(400)), 20);
    let page = PageKind::DifficultyPage;
    for (focus, rows, fresh, popup) in [(1,6,true,false),(2,2,true,false),(2,6,false,false),(2,6,true,true)] {
        obs.probes.league_difficulty.focus = Some(Row(focus));
        obs.probes.league_difficulty.rows = rows;
        obs.probes.unlabelled_popup_button = popup;
        assert_eq!(DifficultyReview::check(&mut review, page, &obs, fresh, now), Outcome::Wait);
    }
    obs.probes.unlabelled_popup_button = false;
    assert_eq!(DifficultyReview::check(&mut review, page, &obs, true, now), Outcome::Proceed);
    assert!(review.is_none());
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
    fn release_replay_fresh_modal_interrupts_focus_wait_without_authorizing_input() {
        let now = Instant::now();
        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.focused_hub_slot = Some(1);
        let mut popup = hub.clone();
        popup.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.72,
            w: 0.06, h: 0.04, luma: 245, accent: 0.8,
        });
        for weekly in [false, true] {
            let mut p = FocusReview::begin(MatchHub, &hub, &DpadLeft, now)
                .map(|r| r.for_weekly_entry(weekly));
            p.as_mut().unwrap().defer("活动".into(), now + Duration::from_millis(900));
            assert_eq!(FocusReview::check(&mut p, PageKind::HasConfirm, &popup, false, now), Outcome::Wait);
            assert_eq!(FocusReview::check(&mut p, PageKind::HasConfirm, &popup, true, now), Outcome::Proceed);
            assert!(p.is_none());
        }
        let mut pending = Some(DifficultyReview { row: 3, until: now + Duration::from_millis(420) });
        assert_eq!(DifficultyReview::check(&mut pending, PageKind::HasConfirm, &popup, true, now), Outcome::Proceed);
        assert!(pending.is_none());
    }

    #[test]
    fn deferred_move_requires_fresh_evidence_and_polls_early() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(1);
        let mut p = FocusReview::begin(MatchHub, &obs, &DpadRight, now);
        let review = p.as_mut().unwrap();
        review.defer("活动".into(), now + Duration::from_millis(500));
        assert_eq!(review.poll_ms(now), 80);
        assert_eq!(review.poll_ms(now + Duration::from_millis(470)), 30);
        obs.focused_hub_slot = Some(2);
        assert_eq!(FocusReview::check(&mut p, MatchHub, &obs, false, now + Duration::from_millis(510)), Outcome::Wait);
        assert!(p.unwrap().needs_refresh());
    }

    #[test]
    fn weekly_move_does_not_count_cached_or_unknown_focus_as_a_fresh_miss() {
        let now = Instant::now();
        let at = |n| now + Duration::from_millis(n);
        let mut before = Observation::default();
        before.probes.has_pixels = true;
        before.focused_hub_slot = Some(0);
        let mut p = FocusReview::begin(MatchHub, &before, &DpadRight, now)
            .map(|r| r.for_weekly_entry(true));
        p.as_mut().unwrap().defer("活动".into(), at(350));
        let mut unknown = before.clone();
        unknown.focused_hub_slot = None;
        unknown.hub_focus_needs_retry = true;
        assert_eq!(FocusReview::check(&mut p, MatchHub, &unknown, false, at(120)), Outcome::Wait);
        assert!(p.as_ref().unwrap().needs_refresh());
        assert_eq!(FocusReview::check(&mut p, MatchHub, &unknown, true, at(390)), Outcome::Wait);
        assert_eq!(FocusReview::check(&mut p, MatchHub, &before, true, at(420)), Outcome::Wait);
        assert_eq!(FocusReview::check(&mut p, MatchHub, &before, true, at(550)), Outcome::Unchanged);
        assert!(p.is_none());
    }

    #[test]
    fn a_still_hub_waits_once_but_a_verified_move_never_waits() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(1);
        let mut p = FocusReview::begin(MatchHub, &obs, &DpadRight.with_wait(800), now);
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, true, now),
            Outcome::Wait
        );
        assert!(p.as_ref().unwrap().needs_refresh());
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, true, now),
            Outcome::Unchanged
        );
        assert!(p.is_none());
        p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
        obs.focused_hub_slot = Some(0);
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, true, now),
            Outcome::Proceed
        );
        assert!(p.is_none());
        assert!(FocusReview::begin(MatchHub, &obs, &DpadLeft, now).is_none());
        assert!(FocusReview::begin(MatchHub, &obs, &Confirm, now).is_none());
    }

    #[test]
    fn expired_delay_cannot_verify_a_missing_target_title() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(0);
        let mut watch = FocusReview::begin(MatchHub, &obs, &DpadRight, now);
        watch.as_mut().unwrap().defer("我的联赛".into(), now);
        obs.focused_hub_slot = Some(1);
        assert_eq!(FocusReview::check(&mut watch, MatchHub, &obs, true, now), Outcome::Wait);
        assert_eq!(FocusReview::check(&mut watch, MatchHub, &obs, true, now), Outcome::Unexpected);
        assert!(watch.is_none());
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
            FocusReview::check(&mut p, MatchHub, &next, true, now),
            Outcome::Wait
        );
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &next, true, now),
            Outcome::Unexpected
        );
        for page in [PageKind::HasConfirm, PageKind::InMatch, PageKind::Unknown] {
            p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
            assert_eq!(
                FocusReview::check(&mut p, page, &obs, true, now),
                Outcome::Proceed
            );
            assert!(p.is_none());
        }
        p = FocusReview::begin(MatchHub, &obs, &DpadLeft, now);
        obs.probes.dialog_panel_on_black = true;
        assert_eq!(
            FocusReview::check(&mut p, MatchHub, &obs, true, now),
            Outcome::Proceed
        );
        assert!(p.is_none());
    }
}
