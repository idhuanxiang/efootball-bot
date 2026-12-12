//! Resume the current task only from freshly observed pixels.
use super::{BotEngine, ConfirmPacing, PageKind};

impl BotEngine {
    /// A timeout never authorizes a Back by itself. Require both independent
    /// classifiers, real tile geometry, an actionable focus and scenario consent.
    pub(super) fn try_hub_return(&mut self, page: PageKind, obs: &crate::Observation) -> bool {
        if page != PageKind::MatchHub
            || !obs.probes.has_pixels
            || obs.mostly_black
            || obs.evidence_stale
            || obs.probes.pitch_like
            || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || obs.hub_focus_needs_retry
            || !obs.popup_buttons.is_empty()
            || self.match_active
            || self.match_brain.in_settlement_chain()
            || self.confirm_watch.is_some()
            || crate::scenarios::has_ok_button(obs)
            || crate::scenarios::classify_menu(obs) != crate::scenarios::MenuScreen::MatchHub
            || crate::hub_tiles::visible_title_count(obs) < 2
            || !obs
                .focused_hub_slot
                .is_some_and(|i| crate::hub_tiles::title_at_slot(obs, i).is_some())
        {
            return false;
        }
        self.active
            .is_some_and(|i| self.scenarios[i].prepare_hub_return())
    }

    pub fn task_counts(&self) -> (u32, u32) {
        (
            self.matches_done.saturating_sub(self.matches_baseline),
            self.key_matches.saturating_sub(self.key_matches_baseline),
        )
    }

    /// Only for a newly initialized task. Daily statistics already include these matches.
    pub fn restore_completed_matches(&mut self, completed: u32, key: u32) -> bool {
        if self.active.is_none()
            || self.matches_done != 0
            || self.matches_started != 0
            || self.match_active
            || self.stopped
            || key > completed
            || !(1..=10000).contains(&completed)
        {
            return false;
        }
        self.matches_done = completed;
        self.key_matches = key;
        self.stats_matches_baseline = completed;
        self.stats_key_matches_baseline = key;
        true
    }

    /// Consume one request per stationary menu. A failed probe must not loop.
    pub fn take_capture_reopen_request(&mut self) -> bool {
        !self.paused
            && !self.stopped
            && !self.step_interrupted()
            && std::mem::take(&mut self.progress.reopen_pending)
    }

    /// Preserve scenario, counters and the stall deadline across backend changes.
    /// Never transfer old pixels or a pending confirmation to a new capture.
    pub fn capture_rebound(&mut self) {
        self.page_transition.focus_review = None;
        self.field_review = Default::default();
        self.page_transition.capture_not_before = None;
        self.last_ocr_at = None;
        self.last_ocr_frame = None;
        self.static_ocr_pixels = None;
        self.timing_frame = None;
        self.page_transition.trace = None;
        self.replay_popup_fast_waits = 0;
        self.confirm_pacing = ConfirmPacing::Ordinary;
        self.confirm_watch = None;
        self.confirmed_after_release = None;
        self.hub_focus_waited = false;
        self.last_ocr_attempt_at = None;
        self.last_match_wake_cue = None;
        self.last_match_wake_edge = None;
        self.last_words.clear();
        self.last_detect_frame = None;
        self.last_detects.clear();
        self.runtime_ocr_log_at = None;
        self.runtime_raw_ocr.clear();
        self.runtime_stale_since = None;
        self.runtime_stale_reported = false;
        self.last_page = PageKind::Unknown;
        self.page_transition.observation = None;
        self.steady_in_match_streak = 0;
        self.ocr_stale_failures = 0;
        self.pending_ui_refresh = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenarios::all_scenarios;
    use crate::{Observation, Word};
    use std::time::{Duration, Instant};
    use v2_core::AppConfig;

    fn hub() -> Observation {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(1);
        obs.words = [
            ("比赛", 0.1, 0.08),
            ("锦标赛", 0.12, 0.58),
            ("活动", 0.46, 0.58),
            ("我的联赛", 0.76, 0.38),
        ]
        .map(|(label, x, y)| Word {
            text: label.into(),
            x,
            y,
            w: 0.08,
            h: 0.035,
            score: 0.99,
        })
        .to_vec();
        obs
    }

    #[test]
    fn only_known_idle_match_flows_can_return_and_progress_has_a_single_budget() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in all_scenarios() {
            e.register(s);
        }
        let obs = hub();
        for scenario in ["intl", "intlweekly", "intlladder"] {
            assert!(e.set_active(scenario));
            assert!(e.try_hub_return(PageKind::MatchHub, &obs), "{scenario}");
        }
        for scenario in ["intlstudbuy", "intlstudtrain", "intlswaptest"] {
            assert!(e.set_active(scenario));
            assert!(!e.try_hub_return(PageKind::MatchHub, &obs));
        }
        let now = Instant::now();
        e.progress.observe(PageKind::MatchHub, &obs, now);
        for k in 0..3 {
            e.progress.note_press(now + Duration::from_secs(60 + k));
        }
        assert!(
            !e.progress.take_review(now + Duration::from_secs(63)),
            "do not count earlier idle time"
        );
        assert!(e.progress.take_review(now + Duration::from_secs(72)));
        assert!(!e.progress.take_review(now + Duration::from_secs(73)));
    }

    #[test]
    fn ambiguous_focus_black_frames_and_dialogs_never_authorize_back() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in all_scenarios() {
            e.register(s);
        }
        assert!(e.set_active("intl"));
        for page in [
            PageKind::PurchaseDialog,
            PageKind::InMatch,
            PageKind::MainMenu,
            PageKind::HasConfirm,
            PageKind::Unknown,
        ] {
            assert!(!e.try_hub_return(page, &hub()));
        }
        for case in 0..7 {
            let mut obs = hub();
            match case {
                0 => obs.evidence_stale = true,
                1 => obs.mostly_black = true,
                2 => obs.probes.dialog_panel_on_black = true,
                3 => obs.probes.unlabelled_popup_button = true,
                4 => obs.hub_focus_needs_retry = true,
                5 => obs.focused_hub_slot = None,
                _ => obs.words.truncate(2),
            }
            assert!(!e.try_hub_return(PageKind::MatchHub, &obs));
        }
    }
}
