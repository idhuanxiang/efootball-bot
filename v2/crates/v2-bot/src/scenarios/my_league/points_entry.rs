use super::{AppConfig, BotAction, Observation};

/// Locate both cards on one frame. No blind re-anchoring, and at most
/// one confirmed entry request per visit.
#[derive(Default)]
pub(super) struct PointsEntry {
    pub(super) moved: bool,
    retried_right: bool,
    stationary_reads: u8,
    extra_read: bool,
    quick_check: bool,
    pub(super) submitted: bool,
    polls: u8,
}

impl PointsEntry {
    pub(super) fn new(cfg: &AppConfig) -> Self {
        Self {
            quick_check: !cfg.timing.compat_mode
                && cfg.timing.menu_input_pace == v2_core::config::MenuInputPace::Smooth,
            ..Default::default()
        }
    }

    // After a verified move, sample early once. Return that time to the
    // last poll so an unchanged page keeps the same total timeout.
    fn poll_ms(&self, limit: u8) -> u64 {
        if !self.quick_check || !(self.moved || self.submitted) { return 250; }
        match self.polls {
            1 => 120,
            n if n == limit => 380,
            _ => 250,
        }
    }

    pub(super) fn step(&mut self, obs: &Observation) -> Option<BotAction> {
        use crate::probes::LeaguePointsFocus;
        if obs.evidence_stale || obs.mostly_black {
            self.stationary_reads = 0;
            return Some(BotAction::Wait(220));
        }
        let focus = if obs.probes.has_pixels && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
        { obs.probes.league_points_focus } else { None };
        if !self.submitted {
            match focus {
                Some(LeaguePointsFocus::Items) => {
                    self.submitted = true;
                    self.polls = 0;
                    return Some(BotAction::Confirm);
                }
                Some(LeaguePointsFocus::Loan) if !self.moved => {
                    self.moved = true;
                    self.polls = 0;
                    return Some(BotAction::DpadRight);
                }
                Some(LeaguePointsFocus::Loan) if !self.retried_right => {
                    self.stationary_reads = self.stationary_reads.saturating_add(1);
                    if self.stationary_reads >= 2 && self.polls >= 3 {
                        self.retried_right = true;
                        self.polls = 0;
                        return Some(BotAction::DpadRight);
                    }
                }
                _ => self.stationary_reads = 0,
            }
        }
        self.polls = self.polls.saturating_add(1);
        let limit = if self.submitted { 4 } else { 3 };
        // A brief OCR dropout after moving is not proof of a missed input.
        // Allow one observation without another press or a second entry.
        if self.moved && !self.submitted && focus.is_none()
            && self.polls > limit && !self.extra_read
        {
            self.extra_read = true;
            return Some(BotAction::Wait(220));
        }
        (self.polls <= limit).then_some(BotAction::Wait(self.poll_ms(limit)))
    }
}
