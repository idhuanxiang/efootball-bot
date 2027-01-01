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
    if !fresh || !obs.probes.has_pixels || obs.evidence_stale || obs.mostly_black {
        return false;
    }
    if super::dialog_review::compact_heading(obs).is_some() { return true; }
    if page == PageKind::HasConfirm && !obs.probes.pitch_like && !obs.popup_buttons.is_empty() {
        return true;
    }
    // Only interrupt the old wait. Scenario-specific focus and spending rules
    // still decide whether this receipt can be dismissed.
    if matches!(obs.popup_buttons.as_slice(), [b] if b.label == "ok" && b.is_confirm)
        && !obs.probes.pitch_like && !obs.probes.unlabelled_popup_button
        && !obs.probes.weekly_footer_unlabelled_button
        && crate::popup_brain::PopupBrain::is_current_known_notice(obs, true, true)
    {
        return true;
    }
    // A late reward can overlay the hub before the page classifier changes.
    // Release the old wait, leaving authorization to the scenario.
    if !obs.popup_buttons.is_empty() && crate::screen_predicates::verified_footer_notice(obs) {
        return true;
    }
    super::outage_watch::OutageWatch::classify(page, obs).is_some()
        || crate::popup_brain::PopupBrain::is_reconnect_dialog(obs)
        || obs.contains_any(&["重新登录", "技能训练道具不足"])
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
    fn late_footer_cancels_hub_wait_only_with_fresh_evidence() {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.replace_words(vec![
            crate::Word { text:"本场获得的奖励".into(), x:0.36,y:0.24,w:0.28,h:0.06,score:0.99 },
            crate::Word { text:"OK".into(), x:0.48,y:0.91,w:0.04,h:0.04,score:0.99 },
        ]);
        obs.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&obs);
        obs.popup_buttons[0].luma = 255;
        assert!(fresh_dialog(MatchHub, &obs, true));
        assert!(!fresh_dialog(MatchHub, &obs, false));
        obs.probes.weekly_footer_unlabelled_button = true;
        assert!(!fresh_dialog(MatchHub, &obs, true));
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


// Menu-only adaptive post-tap settling. The old sleep is the maximum budget,
// not permission to send another input. A verified destination releases it
// early; unknown/same-page frames retain the old budget and original recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuIdentity {
    Main, Hub, LeagueHome, LeaguePoints, LeagueItems, LeagueInfo, LeagueSquad,
    Weekly(crate::scenarios::weekly::WkScreen),
    Ladder(crate::scenarios::ai_ladder::AlScreen),
    Stud(crate::scenarios::stud::StudScreen),
    Swap(crate::max_level::SwapScreen),
}

fn menu_identity(mode: &str, page: PageKind, obs: &Observation) -> Option<MenuIdentity> {
    use crate::scenarios::{ai_ladder::{classify_ai_ladder, AlScreen}, stud::{classify_stud, classify_training_stud, StudScreen}, weekly::{classify_weekly, WkScreen}};
    use MenuIdentity::*;
    if !usable(obs) || obs.words.is_empty() { return None; }
    if page == PageKind::MainMenu && crate::match_brain::has_main_menu_top_bar(obs) { return Some(Main); }
    if page == PageKind::MatchHub && crate::hub_tiles::is_real_match_hub(obs, true) { return Some(Hub); }
    match mode {
        "intlweekly" => match classify_weekly(obs) {
            wk @ (WkScreen::EventsList | WkScreen::EventIntro | WkScreen::ChallengeList | WkScreen::EventHome
                | WkScreen::EventSettings | WkScreen::EventDifficulty | WkScreen::RegionSelect | WkScreen::TeamSelect
                | WkScreen::TeamEffortHome | WkScreen::MatchHistory | WkScreen::AdvicePanel) => Some(Weekly(wk)),
            _ => None,
        },
        "intlladder" => match classify_ai_ladder(obs) {
            al @ (AlScreen::CategorySelect | AlScreen::DivisionHome) => Some(Ladder(al)),
            _ => None,
        },
        "intlstudtrain" | "intlstud" => match classify_training_stud(obs) {
            st @ (StudScreen::ContractHome | StudScreen::ContractPlayerList
                | StudScreen::MyTeamHome | StudScreen::SquadList | StudScreen::ActionMenu
                | StudScreen::Filter | StudScreen::PositionFilter | StudScreen::TrainingFilter
                | StudScreen::RatingFilter | StudScreen::TrainingPlayerDetail
                | StudScreen::PlayerActions | StudScreen::SkillTraining) => Some(Stud(st)),
            _ if page == PageKind::LeaguePage && crate::match_brain::has_my_league_home_layout(obs) => Some(LeagueHome),
            _ if matches!(classify_weekly(obs), WkScreen::EventsList) => Some(Weekly(WkScreen::EventsList)),
            _ => match classify_ai_ladder(obs) {
                al @ (AlScreen::CategorySelect | AlScreen::DivisionHome) => Some(Ladder(al)),
                _ => None,
            },
        },
        "intlstudbuy" => match classify_stud(obs) {
            st @ (StudScreen::ContractHome | StudScreen::ContractPlayerList | StudScreen::MyTeamHome
                | StudScreen::SquadList | StudScreen::Filter | StudScreen::PositionFilter | StudScreen::TrainingFilter
                | StudScreen::RatingFilter | StudScreen::TrainingPlayerDetail | StudScreen::SkillTraining) => Some(Stud(st)),
            _ if page == PageKind::LeaguePage && crate::match_brain::has_my_league_home_layout(obs) => Some(LeagueHome),
            _ if matches!(classify_weekly(obs), WkScreen::EventsList) => Some(Weekly(WkScreen::EventsList)),
            _ => match classify_ai_ladder(obs) {
                al @ (AlScreen::CategorySelect | AlScreen::DivisionHome) => Some(Ladder(al)),
                _ => None,
            },
        },
        "intl" => match page {
            PageKind::LeaguePage
                if crate::match_brain::has_my_league_home_layout(obs)
                    || (crate::match_brain::is_league_season_end(obs) && obs.contains_joined("前往比赛"))
                => Some(LeagueHome),
            PageKind::PointsPage if obs.contains_joined("我的联赛积分") && obs.contains_joined("我的联赛物品") => Some(LeaguePoints),
            PageKind::ItemList if crate::match_brain::has_league_item_list_layout(obs) => Some(LeagueItems),
            PageKind::LeagueInfoPage => Some(LeagueInfo),
            PageKind::LeagueSquadPage if crate::max_level::is_lineup(obs) => Some(Swap(crate::max_level::SwapScreen::Lineup)),
            PageKind::LeagueSquadPage => Some(LeagueSquad),
            _ => match crate::max_level::classify_swap_screen(obs) {
                st @ (crate::max_level::SwapScreen::Lineup | crate::max_level::SwapScreen::Detail
                    | crate::max_level::SwapScreen::Bench | crate::max_level::SwapScreen::Filter
                    | crate::max_level::SwapScreen::CardType) => Some(Swap(st)),
                _ => None,
            },
        },
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuKey { Confirm, Back, X, Y }

// Route-local history only affects when to observe, never which key to send.
type Route = (&'static str, MenuIdentity, MenuKey);
#[derive(Default)]
pub(super) struct MenuCadence {
    samples: [Option<(Route, u64)>; 8],
    cursor: usize,
}

impl MenuCadence {
    pub(super) fn record(&mut self, route: Option<Route>, elapsed: u64) {
        if let Some(route) = route {
            self.samples[self.cursor] = Some((route, elapsed));
            self.cursor = (self.cursor + 1) % self.samples.len();
        }
    }

    fn fast(&self, route: Route) -> bool {
        let mut count = 0;
        for (key, ms) in self.samples.iter().flatten() {
            if *key == route {
                if *ms > 410 || *ms < 100 { return false; }
                count += 1;
            }
        }
        count >= 3
    }
}

pub(super) struct MenuSettleReview {
    mode: &'static str,
    from: Option<MenuIdentity>,
    key: MenuKey,
    label: Option<&'static str>,
    started: Instant,
    budget_ms: u64,
    pub(super) until: Instant,
}

impl MenuSettleReview {
    pub(super) fn begin(mode: Option<&'static str>, page: PageKind, obs: &Observation,
        action: &BotAction, label: Option<&'static str>, capture_settle: bool, now: Instant) -> Option<Self> {
        let mode = mode?;
        let budget = action.wait_ms().max(if capture_settle { 1000 } else { 0 });
        if !(600..=4500).contains(&budget) || !obs.probes.has_pixels
            || obs.evidence_stale || obs.mostly_black || obs.probes.pitch_like
            || matches!(page, PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog | PageKind::GachaPage
                | PageKind::InMatch | PageKind::MatchPause | PageKind::FullTime | PageKind::MatchStartPage
                | PageKind::KeyMatchDialog | PageKind::TitleScreen | PageKind::BootSplash | PageKind::NotLoggedIn)
        { return None; }
        let key = match action.inner() {
            BotAction::Confirm => MenuKey::Confirm,
            BotAction::Back => MenuKey::Back,
            BotAction::PressX => MenuKey::X,
            BotAction::PressY => MenuKey::Y,
            _ => return None,
        };
        let from = menu_identity(mode, page, obs);
        // Only an explicit scenario-owned transition can supersede a generic
        // modal; all other prompts and financial/skill consumption keep their
        // existing timing and confirmation ownership.
        if from.is_none() && label.is_none() { return None; }
        Some(Self {
            mode,
            from,
            key,
            label,
            started: now,
            budget_ms: budget,
            until: now + Duration::from_millis(budget),
        })
    }

    pub(super) fn arm(&mut self, started: Instant, until: Instant) {
        self.started = started;
        self.until = until;
        self.budget_ms = until.saturating_duration_since(started).as_millis() as u64;
    }

    // Polling only schedules a new observation. Never shorten the input gap,
    // alter the transition deadline or accelerate a purchase/training action.
    pub(super) fn adaptive_poll_ms(&self, now: Instant, cost: Duration, eligible: bool) -> u64 {
        let normal = self.poll_ms(now);
        if !eligible || cost.is_zero() || cost > Duration::from_millis(55)
            || !matches!(self.mode, "intl" | "intlweekly" | "intlladder")
            || !(matches!(self.from, Some(MenuIdentity::Main | MenuIdentity::Hub))
                || (matches!(self.key, MenuKey::Back) && matches!(self.from,
                    Some(MenuIdentity::LeagueHome | MenuIdentity::LeagueInfo | MenuIdentity::LeagueSquad
                        | MenuIdentity::LeaguePoints | MenuIdentity::LeagueItems
                        | MenuIdentity::Weekly(crate::scenarios::weekly::WkScreen::EventsList
                            | crate::scenarios::weekly::WkScreen::MatchHistory
                            | crate::scenarios::weekly::WkScreen::AdvicePanel)
                        | MenuIdentity::Ladder(crate::scenarios::ai_ladder::AlScreen::CategorySelect)))))
            || self.label.is_some() || now.saturating_duration_since(self.started) >= Duration::from_millis(600)
        { return normal; }
        normal.min(if cost <= Duration::from_millis(30) { 75 } else { 95 })
    }

    pub(super) fn route(&self) -> Option<Route> {
        if self.label.is_some() || !matches!(self.mode, "intl" | "intlweekly" | "intlladder") {
            return None;
        }
        match self.from? {
            from @ (MenuIdentity::Main | MenuIdentity::Hub) => Some((self.mode, from, self.key)),
            _ => None,
        }
    }

    pub(super) fn next_poll(&self, now: Instant, cost: Duration, eligible: bool, history: &MenuCadence) -> u64 {
        let normal = self.adaptive_poll_ms(now, cost, eligible);
        if normal == 75 && now.saturating_duration_since(self.started) < Duration::from_millis(410)
            && self.route().is_some_and(|r| history.fast(r))
        { 55 } else { normal }
    }

    pub(super) fn timing_summary(&self, now: Instant) -> (u64, u64, u64) {
        let elapsed = now.saturating_duration_since(self.started).as_millis() as u64;
        let saved = self.budget_ms.saturating_sub(elapsed);
        (elapsed, self.budget_ms, saved)
    }

    fn expected(&self, to: MenuIdentity) -> bool {
        use crate::scenarios::{ai_ladder::AlScreen as A, stud::StudScreen as S, weekly::WkScreen as W};
        use MenuIdentity::*;
        let Some(from) = self.from else { return false };
        if from == to { return false; }
        match (self.key, from, to) {
            (MenuKey::Confirm, Main, Hub) => matches!(self.mode,"intl"|"intlweekly"|"intlladder"),
            (MenuKey::Confirm, Main, Stud(S::ContractHome)) => matches!(self.mode, "intlstudbuy" | "intlstud"),
            (MenuKey::Confirm, Main, Stud(S::MyTeamHome)) => matches!(self.mode, "intlstudtrain" | "intlstud"),
            (MenuKey::Confirm, Hub, LeagueHome) => self.mode == "intl",
            (MenuKey::Confirm, Hub, Weekly(W::EventsList)) => self.mode == "intlweekly",
            (MenuKey::Confirm, Hub, Ladder(A::CategorySelect | A::DivisionHome)) => self.mode == "intlladder",
            (MenuKey::Confirm, Ladder(A::CategorySelect), Ladder(A::DivisionHome)) => true,
            (MenuKey::Confirm, Stud(S::ContractHome), Stud(S::ContractPlayerList)) => true,
            (MenuKey::Confirm, Stud(S::MyTeamHome), Stud(S::SquadList)) => true,
            (MenuKey::X, Stud(S::SquadList), Stud(S::ActionMenu))
            | (MenuKey::Confirm, Stud(S::ActionMenu), Stud(S::Filter))
            | (MenuKey::Confirm, Stud(S::Filter), Stud(S::SquadList))
            | (MenuKey::Confirm, Stud(S::Filter), Stud(S::PositionFilter | S::TrainingFilter | S::RatingFilter))
            | (MenuKey::Confirm, Stud(S::SquadList), Stud(S::TrainingPlayerDetail))
            | (MenuKey::X, Stud(S::TrainingPlayerDetail), Stud(S::PlayerActions))
            | (MenuKey::Confirm, Stud(S::PlayerActions), Stud(S::SkillTraining)) => matches!(self.mode, "intlstudtrain" | "intlstud"),
            (MenuKey::Confirm, LeagueHome, LeaguePoints) | (MenuKey::Confirm, LeaguePoints, LeagueItems) => true,
            (MenuKey::Back, Hub, Main) => true,
            (MenuKey::Back, LeagueItems, LeaguePoints) | (MenuKey::Back, LeaguePoints | LeagueInfo | LeagueSquad, LeagueHome) => true,
            (MenuKey::Back, LeagueHome, Hub) => true,
            (MenuKey::Back, Ladder(A::DivisionHome), Ladder(A::CategorySelect)) | (MenuKey::Back, Ladder(A::CategorySelect), Hub) => true,
            (MenuKey::Back, Weekly(W::EventHome | W::TeamEffortHome | W::EventIntro | W::ChallengeList), Weekly(W::EventsList)) => true,
            (MenuKey::Back, Weekly(W::EventSettings | W::MatchHistory | W::AdvicePanel), Weekly(W::EventHome | W::TeamEffortHome)) => true,
            (MenuKey::Back, Weekly(W::EventsList), Hub) => true,
            // Failed challenges return to the list. The scenario still owns
            // the original card number, lock and green-check verification.
            (MenuKey::Back, Weekly(W::EventHome), Weekly(W::ChallengeList))
            | (MenuKey::Confirm, Weekly(W::ChallengeList), Weekly(W::EventHome)) => self.mode == "intlweekly",
            (MenuKey::Back, Stud(S::ContractPlayerList), Stud(S::ContractHome)) | (MenuKey::Back, Stud(S::SquadList), Stud(S::MyTeamHome)) => true,
            (MenuKey::Back, Stud(S::ContractHome | S::MyTeamHome), Main) => true,
            (MenuKey::Back, Stud(S::ActionMenu), Stud(S::SquadList)) => true,
            (MenuKey::Back, Stud(S::SkillTraining | S::PlayerActions), Stud(S::TrainingPlayerDetail)) => true,
            (MenuKey::Back, Stud(S::PositionFilter | S::TrainingFilter | S::RatingFilter), Stud(S::Filter)) => true,
            (MenuKey::Back, Stud(S::Filter | S::TrainingPlayerDetail), Stud(S::SquadList)) => true,
            (MenuKey::Y, LeagueHome, Swap(crate::max_level::SwapScreen::Lineup)) => true,
            (MenuKey::X, Swap(crate::max_level::SwapScreen::Lineup), Swap(crate::max_level::SwapScreen::Detail)) => true,
            (MenuKey::Back, Swap(crate::max_level::SwapScreen::Detail | crate::max_level::SwapScreen::Bench), Swap(crate::max_level::SwapScreen::Lineup)) => true,
            (MenuKey::Back, Swap(crate::max_level::SwapScreen::Lineup), LeagueHome) => true,
            (MenuKey::Back, Swap(crate::max_level::SwapScreen::CardType), Swap(crate::max_level::SwapScreen::Filter)) => true,
            (MenuKey::Back, Swap(crate::max_level::SwapScreen::Filter), Swap(crate::max_level::SwapScreen::Bench)) => true,
            // A visible, scenario-owned selection still has to be validated
            // by the original state machine before any further input.
            _ => false,
        }
    }

    pub(super) fn label(&self) -> Option<&'static str> { self.label }

    /// 纯读判断：当前 `menu_settle` 过渡帧是否必然继续 `Wait`（非弹窗、未到期、且尚未识别到目标页）。
    /// 供 `observation.rs` 延后中间动画帧上的无效 YOLO 检测；不会改变任何释放或按键决策。
    pub(super) fn can_defer_yolo(
        &self,
        mode: Option<&str>,
        page: PageKind,
        lite: &Observation,
        fresh_ocr: bool,
        frame_changed: bool,
        now: Instant,
    ) -> bool {
        if self.label.is_some() || mode != Some(self.mode) || now >= self.until {
            return false;
        }
        // Once pixels settle identically across frames, run YOLO promptly so
        // YOLO-dependent popups or destinations never stall until the deadline.
        if !frame_changed {
            return false;
        }
        let probes = &lite.probes;
        if !probes.has_pixels
            || probes.dialog_panel_on_black
            || probes.unlabelled_popup_button
            || probes.activity_inbox_overlay
            || probes.weekly_footer_unlabelled_button
            || probes.loading_veto(false)
        {
            return false;
        }
        if !fresh_ocr {
            return true;
        }
        if page == PageKind::HasConfirm {
            return false;
        }
        if lite.words.iter().any(|w| {
            let text = w.text.trim();
            text.eq_ignore_ascii_case("ok") || text.eq_ignore_ascii_case("0k") || matches!(text, "确定" | "确认" | "取消")
        }) {
            return false;
        }
        !menu_identity(self.mode, page, lite).is_some_and(|to| self.expected(to))
    }

    pub(super) fn check(pending: &mut Option<Self>, mode: Option<&str>, page: PageKind,
        obs: &Observation, fresh: bool, owned_reached: bool, now: Instant) -> Outcome {
        let Some(review) = pending.as_ref() else { return Outcome::Proceed };
        if mode != Some(review.mode) {
            *pending = None;
            return Outcome::Unchanged;
        }
        if review.mode == "intlweekly" && obs.probes.loading_veto(true)
            && matches!(review.from, Some(MenuIdentity::Weekly(crate::scenarios::weekly::WkScreen::EventHome
                | crate::scenarios::weekly::WkScreen::ChallengeList)))
        {
            if now < review.until { return Outcome::Wait; }
            *pending = None;
            return Outcome::Unexpected;
        }
        if fresh_dialog(page, obs, fresh) {
            *pending = None;
            return Outcome::Proceed;
        }
        if fresh && obs.probes.has_pixels && !obs.evidence_stale && !obs.mostly_black && !obs.probes.unlabelled_popup_button
            && ((review.label.is_some() && owned_reached) || menu_identity(review.mode, page, obs).is_some_and(|to| review.expected(to)))
        {
            *pending = None;
            return Outcome::Proceed;
        }
        if now >= review.until {
            *pending = None;
            return Outcome::Unexpected;
        }
        Outcome::Wait
    }

    pub(super) fn poll_ms(&self, now: Instant) -> u64 {
        let limit = if now.saturating_duration_since(self.started) < Duration::from_millis(600) {
            120
        } else {
            220
        };
        self.until.saturating_duration_since(now).as_micros().div_ceil(1000).clamp(1, limit) as u64
    }
}


#[test]
fn release_replay_adaptive_menu_wait_targets_all_modes_and_never_guesses() {
    use crate::scenarios::{ai_ladder::AlScreen as A, stud::StudScreen as S, weekly::WkScreen as W};
    use MenuIdentity::*;
    let now = Instant::now();
    for (mode, from, key, to) in [
        ("intl", Main, MenuKey::Confirm, Hub),
        ("intl", Hub, MenuKey::Confirm, LeagueHome),
        ("intl", LeagueItems, MenuKey::Back, LeaguePoints),
        ("intlweekly", Hub, MenuKey::Confirm, Weekly(W::EventsList)),
        ("intlweekly", Weekly(W::EventSettings), MenuKey::Back, Weekly(W::EventHome)),
        ("intlladder", Hub, MenuKey::Confirm, Ladder(A::CategorySelect)),
        ("intlladder", Ladder(A::CategorySelect), MenuKey::Confirm, Ladder(A::DivisionHome)),
        ("intlstudbuy", Stud(S::ContractHome), MenuKey::Confirm, Stud(S::ContractPlayerList)),
        ("intlstudtrain", Stud(S::MyTeamHome), MenuKey::Confirm, Stud(S::SquadList)),
        ("intlstudtrain", Stud(S::SquadList), MenuKey::X, Stud(S::ActionMenu)),
        ("intlstudtrain", Stud(S::ActionMenu), MenuKey::Confirm, Stud(S::Filter)),
        ("intlstudtrain", Stud(S::Filter), MenuKey::Confirm, Stud(S::SquadList)),
        ("intlstudtrain", Stud(S::SquadList), MenuKey::Confirm, Stud(S::TrainingPlayerDetail)),
        ("intlstudtrain", Stud(S::TrainingPlayerDetail), MenuKey::X, Stud(S::PlayerActions)),
        ("intl", LeagueHome, MenuKey::Y, Swap(crate::max_level::SwapScreen::Lineup)),
    ] {
        let r = MenuSettleReview { mode, from: Some(from), key, label: None, started: now, budget_ms: 3000, until: now + Duration::from_secs(3) };
        assert!(r.expected(to), "{mode} {from:?} -> {to:?}");
        assert!(!r.expected(from));
        assert!(!r.expected(Stud(S::PaymentConfirm)));
    }
    let mut obs = Observation::default();
    obs.probes.has_pixels = true;
    obs.words = vec![crate::Word { text:"对阵AI类别".into(), x:0.1,y:0.3,w:0.2,h:0.05,score:0.98 }];
    let make = || Some(MenuSettleReview { mode:"intlladder", from:Some(Hub), key:MenuKey::Confirm,
        label:None, started:now, budget_ms:3000, until:now + Duration::from_secs(3) });
    let mut r = make();
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Unknown, &obs, false, false, now), Outcome::Wait);
    obs.evidence_stale = true;
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Unknown, &obs, true, false, now), Outcome::Wait);
    obs.evidence_stale = false;
    obs.probes.unlabelled_popup_button = true;
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Unknown, &obs, true, false, now), Outcome::Wait);
    obs.probes.unlabelled_popup_button = false;
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Unknown, &obs, true, false, now), Outcome::Proceed);
    assert!(r.is_none());
    let mut r = make();
    let mut black = obs.clone(); black.mostly_black = true;
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Black, &black, true, false, now), Outcome::Wait);
    assert_eq!(MenuSettleReview::check(&mut r, Some("intlladder"), PageKind::Black, &black, true, false, now + Duration::from_secs(3)), Outcome::Unexpected);
    assert!(r.is_none());
    assert!(MenuSettleReview::begin(Some("intl"),PageKind::PurchaseDialog,&obs,&BotAction::Confirm.with_wait(2500),None,true,now).is_none());
    assert!(MenuSettleReview::begin(Some("intlstudbuy"),PageKind::PaymentConfirmDialog,&obs,&BotAction::Confirm.with_wait(2500),None,true,now).is_none());
}

#[test]
fn menu_settle_popup_interrupt_backoff_stud_edges_and_timing() {
    use crate::scenarios::stud::StudScreen as S;
    use MenuIdentity::*;
    let now = Instant::now();
    // 1. Fresh popup interrupts MenuSettleReview immediately; cached popup does not.
    let mut popup = Observation::default();
    popup.probes.has_pixels = true;
    popup.popup_buttons.push(crate::popup_brain::PopupButton {
        label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.72,
        w: 0.06, h: 0.04, luma: 245, accent: 0.8,
    });
    let mut r = Some(MenuSettleReview {
        mode: "intl", from: Some(Hub), key: MenuKey::Confirm, label: None,
        started: now, budget_ms: 2500, until: now + Duration::from_millis(2500),
    });
    let defer = |lite: &Observation| r.as_ref().unwrap().can_defer_yolo(
        Some("intl"), PageKind::Unknown, lite, false, true, now);
    let mut lite = Observation::default();
    lite.probes.has_pixels = true;
    assert!(defer(&lite));
    lite.probes.weekly_footer_unlabelled_button = true;
    assert!(!defer(&lite));
    lite.probes.weekly_footer_unlabelled_button = false;
    lite.probes.corner_loading_spinner = true;
    assert!(!defer(&lite));
    assert_eq!(MenuSettleReview::check(&mut r, Some("intl"), PageKind::HasConfirm, &popup, false, false, now), Outcome::Wait);
    assert_eq!(MenuSettleReview::check(&mut r, Some("intl"), PageKind::HasConfirm, &popup, true, false, now), Outcome::Proceed);
    assert!(r.is_none());

    // 2. Two-stage poll backoff: 120ms within first 600ms, 220ms after 600ms.
    let review = MenuSettleReview {
        mode: "intl", from: Some(Hub), key: MenuKey::Confirm, label: None,
        started: now, budget_ms: 2500, until: now + Duration::from_millis(2500),
    };
    assert_eq!(review.poll_ms(now + Duration::from_millis(200)), 120);
    for (ms, eligible, expected) in [(0,true,120), (27,true,75), (51,true,95), (56,true,120), (20,false,120)] {
        assert_eq!(review.adaptive_poll_ms(now, Duration::from_millis(ms), eligible), expected);
    }
    assert_eq!(review.adaptive_poll_ms(now + Duration::from_millis(700), Duration::from_millis(10), true), 220);
    let mut back = MenuSettleReview {
        mode: "intl", from: Some(LeagueHome), key: MenuKey::Back, label: None,
        started: now, budget_ms: 1200, until: now + Duration::from_millis(1200),
    };
    assert_eq!(back.adaptive_poll_ms(now, Duration::from_millis(20), true), 75);
    assert_eq!(back.adaptive_poll_ms(now, Duration::from_millis(20), false), 120);
    back.mode = "intlweekly";
    back.from = Some(Weekly(crate::scenarios::weekly::WkScreen::MatchHistory));
    assert_eq!(back.adaptive_poll_ms(now, Duration::from_millis(35), true), 95);
    assert_eq!(back.adaptive_poll_ms(now, Duration::from_millis(60), true), 120);
    back.key = MenuKey::Confirm;
    assert_eq!(back.adaptive_poll_ms(now, Duration::from_millis(20), true), 120);
    let mut notice = popup.clone();
    notice.replace_words(vec![crate::Word {text:"挑战已完成".into(), x:0.4,y:0.5,w:0.2,h:0.03,score:0.99}]);
    assert!(fresh_dialog(PageKind::LeaguePage, &notice, true));
    assert!(!fresh_dialog(PageKind::LeaguePage, &notice, false));
    notice.evidence_stale = true;
    assert!(!fresh_dialog(PageKind::LeaguePage, &notice, true));
    assert_eq!(review.poll_ms(now + Duration::from_millis(700)), 220);
    assert_eq!(review.timing_summary(now + Duration::from_millis(450)), (450, 2500, 2050));

    // 3. New stud & cross-module transitions.
    for (mode, from, key, to) in [
        ("intlstud", Stud(S::PlayerActions), MenuKey::Confirm, Stud(S::SkillTraining)),
        ("intlstud", Stud(S::SkillTraining), MenuKey::Back, Stud(S::TrainingPlayerDetail)),
        ("intlstud", Stud(S::ActionMenu), MenuKey::Back, Stud(S::SquadList)),
        ("intlstud", Stud(S::Filter), MenuKey::Confirm, Stud(S::RatingFilter)),
        ("intlstud", LeagueHome, MenuKey::Back, Hub),
    ] {
        let edge = MenuSettleReview {
            mode, from: Some(from), key, label: None,
            started: now, budget_ms: 1000, until: now + Duration::from_secs(1),
        };
        assert!(edge.expected(to), "{mode} {from:?} -> {to:?}");
    }

    // 4. Budget floor relaxed to 600ms.
    let mut hub = Observation::default();
    hub.probes.has_pixels = true;
    hub.words = vec![crate::Word { text: "我的联赛".into(), x: 0.2, y: 0.4, w: 0.15, h: 0.05, score: 0.99 }];
    let short = MenuSettleReview::begin(
        Some("intl"), PageKind::MainMenu, &hub, &BotAction::Confirm.with_wait(600),
        Some("enter_hub"), false, now,
    );
    assert!(short.is_some());
    let mut short = short.unwrap();
    short.arm(now + Duration::from_millis(50), now + Duration::from_millis(650));
    assert_eq!(short.timing_summary(now + Duration::from_millis(250)), (200, 600, 400));
}

#[test]
fn release_replay_480_cadence_is_route_local_and_backs_off() {
    let mut history = MenuCadence::default();
    let now = Instant::now();
    let mut r = MenuSettleReview { mode:"intl", from:Some(MenuIdentity::Hub), key: MenuKey::Confirm,
        started:now, until:now + Duration::from_secs(1), budget_ms:1000, label:None };
    let cost = Duration::from_millis(18);
    for _ in 0..3 {
        assert_eq!(r.next_poll(now, cost, true, &history), 75);
        history.record(r.route(), 285);
    }
    assert_eq!(r.next_poll(now, cost, true, &history), 55);
    assert_eq!(r.next_poll(now, cost, false, &history), 120);
    assert_eq!(r.next_poll(now, Duration::from_millis(60), true, &history), 120);
    assert_eq!(r.next_poll(now + Duration::from_millis(978),cost,true,&history),22);
    r.key = MenuKey::Back;
    assert_eq!(r.next_poll(now, cost, true, &history), 75);
    r.key = MenuKey::Confirm;
    history.record(r.route(), 1000);
    assert_eq!(r.next_poll(now, cost, true, &history), 75);
    r.mode = "intlstudbuy";
    assert!(r.route().is_none());
    assert_eq!(r.next_poll(now,cost,true,&history),120);
}

#[test]
fn v516_challenge_return_ends_sleep_only_on_a_clean_new_page() {
    use crate::scenarios::weekly::WkScreen as W;
    let now = Instant::now();
    let mut pending = Some(MenuSettleReview {
        mode: "intlweekly", from: Some(MenuIdentity::Weekly(W::EventHome)), key: MenuKey::Back,
        label: None, started: now, budget_ms: 650, until: now + Duration::from_millis(650),
    });
    let mut list = Observation::default();
    list.probes.has_pixels = true;
    list.replace_words(["挑战清单", "01", "02", "以1胜为目标", "比赛次数上限", "返回"].iter()
        .map(|text| crate::Word { text: text.to_string(), x: 0.1, y: 0.1, w: 0.1, h: 0.03, score: 0.99 }).collect());
    let check = |r: &mut Option<MenuSettleReview>, frame: &Observation, fresh| {
        MenuSettleReview::check(r, Some("intlweekly"), PageKind::Unknown, frame, fresh, false,
            now + Duration::from_millis(150))
    };
    assert_eq!(check(&mut pending, &list, false), Outcome::Wait);
    list.probes.corner_loading_verified = true;
    assert_eq!(check(&mut pending, &list, true), Outcome::Wait);
    list.probes.corner_loading_verified = false;
    assert_eq!(check(&mut pending, &list, true), Outcome::Proceed);
}
