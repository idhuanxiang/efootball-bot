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

    // A changed menu without a matching OCR read is already ineligible for
    // input. Don't start YOLO solely to populate a discarded observation.
    pub(super) fn defer_menu_detection(&self, page: PageKind, changed: bool, pending: bool) -> bool {
        changed && !pending && !self.transition && matches!(page,
            PageKind::MainMenu
                | PageKind::MatchHub
                | PageKind::LeaguePage
                | PageKind::LeagueInfoPage
                | PageKind::PointsPage
                | PageKind::ItemList
                | PageKind::DifficultyPage
                | PageKind::MatchStartPage
                | PageKind::LeagueSquadPage
                | PageKind::MatchHistory
                | PageKind::CampaignGridPage)
    }

    pub(super) fn skip_detection(&self, ocr_due: bool, input_due: bool) -> bool {
        self.may_skip && !ocr_due && !input_due
    }
}

// Both detectors must describe the same layout and source pixels.
impl super::BotEngine {
    pub(super) fn evidence_is_stale(&self, frame_key: u64, detect_enabled: bool) -> bool {
        self.last_ocr_frame != Some(frame_key)
            || (detect_enabled && self.last_detect_frame != Some(frame_key))
    }

    pub(super) fn evidence_frame_key(frame: &super::Frame) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        (frame.w, frame.h, frame.stride).hash(&mut hash);
        frame.bgra.hash(&mut hash);
        hash.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probes::MatchWakeCue;

    #[test]
    fn release_replay_defer_only_unusable_menu_detections() {
        let p = FramePolicy::new(None, PageKind::LeaguePage, false, false);
        for page in [
            PageKind::MainMenu,
            PageKind::MatchHub,
            PageKind::LeaguePage,
            PageKind::LeagueInfoPage,
            PageKind::PointsPage,
            PageKind::ItemList,
            PageKind::DifficultyPage,
            PageKind::MatchStartPage,
            PageKind::LeagueSquadPage,
            PageKind::MatchHistory,
            PageKind::CampaignGridPage,
        ] {
            assert!(p.defer_menu_detection(page, true, false), "{page:?} should defer");
            assert!(!p.defer_menu_detection(page, true, true), "{page:?} must not defer while pending");
            assert!(!p.defer_menu_detection(page, false, false), "{page:?} must not defer unchanged");
        }
        for page in [PageKind::Unknown, PageKind::HasConfirm, PageKind::FullTime, PageKind::InMatch, PageKind::PurchaseDialog] {
            assert!(!p.defer_menu_detection(page, true, false));
        }
        let cue = MatchWakeProbe { ordinary_pitch: false, cue: Some(MatchWakeCue::Dialog) };
        assert!(!FramePolicy::new(Some(cue), PageKind::LeaguePage, false, false)
            .defer_menu_detection(PageKind::LeaguePage, true, false));
    }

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
