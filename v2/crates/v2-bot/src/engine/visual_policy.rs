//! A single per-frame decision about whether the pitch may stay idle.
//! The full classifiers and focus checks still own every actionable frame.
use super::{PageKind, STEADY_IN_MATCH_OCR_INTERVAL_MS};
use crate::probes::MatchWakeProbe;

pub(super) struct FramePolicy {
    pub(super) steady: bool,
    pub(super) transition: bool,
    may_skip: bool,
}

impl FramePolicy {
    pub(super) fn new(
        probe: Option<MatchWakeProbe>, page: PageKind, settled: bool, review: bool,
    ) -> Self {
        let live = page == PageKind::InMatch;
        let transition = probe.is_some_and(|p| p.popup_hint() || (live && !p.ordinary_pitch));
        let may_skip = live && !review && !transition && probe.is_some_and(|p| p.ordinary_pitch);
        Self { steady: settled && may_skip, transition, may_skip }
    }

    pub(super) fn interval(&self, configured: u128, pressure: u8) -> u128 {
        if !self.steady { return configured; }
        let extra = match pressure { 0 | 1 => 0, 2 => 1000, _ => 2000 };
        configured.max(STEADY_IN_MATCH_OCR_INTERVAL_MS + extra)
    }

    pub(super) fn skip_detection(&self, ocr_due: bool, input_due: bool) -> bool {
        self.may_skip && !ocr_due && !input_due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probes::MatchWakeCue;

    #[test]
    fn release_replay_priority_and_pressure_never_delay_review() {
        let pitch = MatchWakeProbe { ordinary_pitch: true, cue: None };
        let policy = FramePolicy::new(Some(pitch), PageKind::InMatch, true, false);
        for (pressure, ms) in [(0, 4000), (1, 4000), (2, 5000), (3, 6000), (255, 6000)] {
            assert_eq!(policy.interval(200, pressure), ms);
            assert_eq!(policy.interval(8000, pressure), 8000);
        }
        assert!(policy.skip_detection(false, false));
        assert!(!policy.skip_detection(true, false));
        assert!(!policy.skip_detection(false, true));
        for cue in [MatchWakeCue::Replay, MatchWakeCue::Dialog, MatchWakeCue::Settlement] {
            let contradictory = MatchWakeProbe { cue: Some(cue), ..pitch };
            for (probe, page, review) in [
                (Some(contradictory), PageKind::InMatch, false),
                (Some(pitch), PageKind::InMatch, true),
                (Some(pitch), PageKind::HasConfirm, false),
                (None, PageKind::InMatch, false),
            ] {
                let policy = FramePolicy::new(probe, page, true, review);
                assert!(!policy.steady && !policy.skip_detection(false, false));
                assert_eq!(policy.interval(200, 3), 200);
            }
        }
    }
}
