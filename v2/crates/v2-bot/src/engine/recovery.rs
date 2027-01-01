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

    /// Read-only view. Never consume a pending request from the status path.
    pub fn recovery_status(&self) -> Option<(&'static str, u32)> {
        if self.session.stopped || self.session.paused { return None; }
        if self.step_faults.reloads > 0 { return Some(("vision_reload", self.step_faults.reloads)); }
        if self.step_faults.count > 0 {
            return Some(("step_retry", self.step_faults.count));
        }
        if self.progress.needs_confirmation() || self.progress.hold_input() {
            return Some(("menu_review", self.progress.actions));
        }
        None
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
            || self.session.stopped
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
        !self.session.paused
            && !self.session.stopped
            && !self.step_interrupted()
            && std::mem::take(&mut self.progress.reopen_pending)
    }

    /// Preserve scenario, counters and the stall deadline across backend changes.
    /// Never transfer old pixels or a pending confirmation to a new capture.
    pub fn capture_rebound(&mut self) {
        self.cancel_pending_restart_request();
        self.input_receipts.begin_session();
        // A new capture stream has no comparable motion or page history.
        // Keep task counters, input budgets and the original handoff deadline.
        self.match_entry.discard_frame();
        self.last_luma_grid = None;
        self.page_stabilizer.reset();
        self.invalidate_handoff_frame();
        self.latency = Default::default();
        self.costs = Default::default();
        self.progress.invalidate_read();
        self.dialog_review.invalidate_frame();
        if let Some(i) = self.active { self.scenarios[i].discard_frame_review(); }
        self.page_transition.focus_review = None;
        self.page_transition.difficulty_review = None;
        self.page_transition.menu_settle = None;
        self.pitch_pressure = 0;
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
        self.last_screen_label = None;
        self.last_logged_screen = None;
        self.page_transition.observation = None;
        self.page_transition.observation_receipt_seq = None;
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
    fn release_replay_fault_budgets_across_registered_scenarios() {
        use super::super::EngineError;
        for scenario in all_scenarios() {
            let id = scenario.id().to_owned();
            let mut e = BotEngine::new(AppConfig::default());
            e.register(scenario);
            assert!(e.set_active(&id));
            for err in [
                EngineError::CaptureUnavailable("offline".into()),
                EngineError::Io(std::io::Error::other("lost window")),
                EngineError::VisionMissing("missing".into()),
                EngineError::Inference("timeout".into()),
            ] {
                e.reset_session();
                for _ in 0..3 { e.step_failure(&err); }
                e.set_paused(true);
                assert!(!e.take_vision_reload_request());
                e.set_paused(false);
                let reload = matches!(err, EngineError::Inference(_));
                assert_eq!(e.take_vision_reload_request(), reload);
                if reload { e.vision_reloaded("offline".into()); }
                e.observed_live_frame(false, false);
                e.observed_live_frame(true, true);
                assert_eq!(e.step_faults.count, 3);
                e.observed_live_frame(true, false);
                assert!(e.recovery_status().is_none());
                for n in 1..=10 {
                    e.step_failure(&err);
                    e.capture_rebound();
                    assert_eq!(e.is_stopped(), n == 10, "{id}: {err}");
                }
                assert!(e.poll_side_channels().stop_requested);
                assert!(!e.task_completed());
                assert!(e.take_failure_dump_request());
                assert!(!e.take_failure_dump_request());
                assert!(!e.take_vision_reload_request());
                e.reset_session();
                assert!(!e.is_stopped() && e.stop_note().is_none());
            }
        }
    }

    #[test]
    fn release_replay_rebind_rejects_old_evidence_in_every_scenario() {
        use super::super::{input_review::DifficultyReview, EngineError};
        let scenarios = all_scenarios();
        assert!(!scenarios.is_empty());
        for scenario in scenarios {
            let id = scenario.id().to_owned();
            let mut e = BotEngine::new(AppConfig::default());
            e.register(scenario);
            e.last_words = hub().words;
            e.last_ocr_at = Some(Instant::now());
            e.last_page = PageKind::DifficultyPage;
            e.pitch_pressure = 3;
            e.page_transition.difficulty_review = Some(DifficultyReview {
                row: 2, until: Instant::now() + Duration::from_millis(420),
            });
            for _ in 0..3 {
                e.step_failure(&EngineError::Inference("simulated".into()));
            }
            assert_eq!(e.recovery_status(), Some(("step_retry", 3)));
            assert!(e.take_vision_reload_request(), "{id}");
            assert!(!e.take_vision_reload_request(), "{id}");
            e.capture_rebound();
            assert_eq!(e.active_scenario_id(), Some(id.as_str()));
            assert!(e.last_words.is_empty() && e.last_ocr_at.is_none(), "{id}");
            assert!(e.page_transition.difficulty_review.is_none(), "{id}");
            assert_eq!(e.pitch_pressure, 0);
            assert!(e.pending_ui_refresh && e.last_page == PageKind::Unknown, "{id}");
            e.observed_live_frame(true, true);
            e.observed_live_frame(false, false);
            assert_eq!(e.step_faults.count, 3, "{id}");
            e.observed_live_frame(true, false);
            assert_eq!(e.step_faults.count, 0, "{id}");
            assert_eq!(e.recovery_status(), None);
        }
    }

    #[test]
    fn moving_to_named_card_uses_fresh_evidence_before_the_deadline() {
        use crate::BotAction::*;
        use super::super::input_review::{FocusReview, Outcome};
        let page = PageKind::MatchHub;
        let mut o = hub();
        let now = Instant::now();
        let action = DpadRight.with_wait(1200);
        let target = FocusReview::destination(page, &o, &action).unwrap();
        assert!(FocusReview::destination(page, &o, &Confirm.with_wait(1200)).is_none());
        assert!(FocusReview::destination(PageKind::ItemList, &o, &action).is_none());
        let mut pending = FocusReview::begin(page, &o, &action, now);
        pending.as_mut().unwrap().defer(target, now + Duration::from_millis(1200));
        let mut timeout = pending.clone();
        assert_eq!(FocusReview::check(&mut pending, page, &o, true, now), Outcome::Wait);
        o.focused_hub_slot = Some(2);
        assert!(FocusReview::destination(page, &o, &action).is_none());
        o.evidence_stale = true;
        assert_eq!(FocusReview::check(&mut pending, page, &o, true, now), Outcome::Wait);
        o.evidence_stale = false;
        let mut ambiguous = o.clone();
        let mut conflicting = o.words[3].clone();
        conflicting.text = "锦标赛".into();
        ambiguous.words.push(conflicting);
        assert_eq!(FocusReview::check(&mut pending, page, &ambiguous, true, now), Outcome::Wait);
        let mut wrong = o.clone();
        wrong.words[3].text = "活动".into();
        assert_eq!(FocusReview::check(&mut pending, page, &wrong, true, now), Outcome::Wait);
        assert_eq!(FocusReview::check(&mut pending, page, &o, true, now+Duration::from_millis(180)), Outcome::Proceed);
        assert!(pending.is_none());
        assert_eq!(FocusReview::check(&mut timeout, PageKind::Unknown, &o, true, now+Duration::from_millis(1200)), Outcome::Proceed);
    }

    #[test]
    fn hub_settle_publishes_one_tap_and_waits_for_proof_without_repeating_input() {
        use super::super::{Capturer, Frame, FrameEvidence, PadSink, PadState, input_review::{FocusReview, Outcome}};
        use crate::BotAction;
        struct Source;
        impl Capturer for Source {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "mock" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        #[derive(Default)]
        struct Pad(Vec<PadState>);
        impl PadSink for Pad {
            fn publish(&mut self, state: &PadState) { self.0.push(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        let mut cfg = AppConfig {
            dry_run: false,
            ..Default::default()
        };
        cfg.timing.tap_gap_ms = 10;
        cfg.timing.dpad_hold_ms = 10;
        let mut e = BotEngine::new(cfg);
        let mut pad = Pad::default();
        let mut o = hub();
        let page = PageKind::MatchHub;
        e.last_page = page;
        let evidence = FrameEvidence::from_observation(&o, true, true, true);
        let action = BotAction::DpadRight.with_wait(1200);
        let start = Instant::now();
        e.execute_on_observation(action, &o, evidence, 0, &mut Source, &mut pad);
        let now = Instant::now();
        println!("mock hub tap before review: {:?}, original settle 1200 ms", now-start);
        assert_eq!(pad.0, vec![BotEngine::action_to_pad_state(BotAction::DpadRight), PadState::neutral()]);
        let pending = &mut e.page_transition.focus_review;
        for ms in [0, 120, 240] {
            assert_eq!(FocusReview::check(pending,page,&o, true, now+Duration::from_millis(ms)),Outcome::Wait);
        }
        o.focused_hub_slot=Some(2);
        assert_eq!(FocusReview::check(pending,page,&o, true, now+Duration::from_millis(360)), Outcome::Proceed);
        assert!(pending.is_none());
    }

    #[test]
    fn horizontal_loop_needs_real_moves_and_is_cleared_on_pause() {
        use crate::BotAction::*;
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        let mut o = hub();
        let page = PageKind::MatchHub;
        let now = Instant::now();
        for _ in 0..8 { assert_eq!(e.review_loop(page,&o,true,now), None); }
        for _ in 0..3 {
            e.loop_watch.pressed(page,&o,&DpadRight,now);
            o.focused_hub_slot=Some(2);
            e.loop_watch.pressed(page,&o,&DpadLeft,now);
            o.focused_hub_slot=Some(1);
        }
        assert!(e.loop_watch.needs_review());
        assert_eq!(e.review_loop(page,&o,true,now),Some(Wait(120)));
        assert!(e.wait_watch.force_read);
        e.set_paused(true);
        e.set_paused(false);
        assert!(!e.loop_watch.needs_review());
        assert!(!e.wait_watch.force_read);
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
