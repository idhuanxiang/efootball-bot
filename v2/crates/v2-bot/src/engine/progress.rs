//! Track unchanged menu observations without issuing controller actions.
use super::PageKind;
use crate::Observation;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Progress {
    text: String,
    page: Option<PageKind>,
    pub(super) since: Option<Instant>,
    pub(super) actions: u32,
    visual: Option<(u32, u32, u32, Option<usize>)>,
    changed: bool,
    pub(super) last_warning: Option<Instant>,
    refreshes: usize,
}

pub(super) enum Status {
    Running,
    Warn(String),
    Stop(String),
}

impl Progress {
    /// Bypass static OCR reuse twice per unchanged menu, never on a live match.
    pub(super) fn refresh_due(&mut self, now: Instant) -> bool {
        if !matches!(self.page, Some(PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage)) {
            return false;
        }
        let Some(&seconds) = [3, 10].get(self.refreshes) else { return false };
        if self.since.is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(seconds)) {
            self.refreshes += 1;
            return true;
        }
        false
    }

    pub(super) fn observe(&mut self, page: PageKind, obs: &Observation, now: Instant) -> Status {
        if page == PageKind::InMatch || obs.mostly_black || obs.evidence_stale {
            *self = Self::default();
            return Status::Running;
        }
        let text = obs.normalized_joined();
        let visual = (obs.probes.corner_content_share.to_bits(), obs.probes.light_share.to_bits(),
            obs.probes.blue_share.to_bits(), obs.focused_hub_slot);
        if self.page != Some(page) || self.text != text {
            self.page = Some(page);
            self.text.clear();
            self.text.push_str(text);
            self.since = Some(now);
            self.actions = 0;
            self.visual = Some(visual);
            self.changed = false;
            self.refreshes = 0;
            return Status::Running;
        }
        self.changed |= self.visual != Some(visual);
        if self.actions < 3 || text.chars().nth(11).is_none() {
            return Status::Running;
        }
        let elapsed = now.saturating_duration_since(self.since.unwrap_or(now));
        let evidence = || stall_observation(page, self.actions, elapsed, self.changed);
        if elapsed >= Duration::from_secs(45) {
            return Status::Stop(evidence());
        }
        if elapsed >= Duration::from_secs(20)
            && self.last_warning.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(30)) {
            self.last_warning = Some(now);
            return Status::Warn(evidence());
        }
        Status::Running
    }
}

pub(super) fn stall_observation(page: PageKind, actions: u32, elapsed: Duration, visual_changed: bool) -> String {
    let visual = if visual_changed {
        "观测到部分画面特征或焦点提示变化"
    } else {
        "采样的画面特征与焦点提示未观察到变化"
    };
    format!(
        "连续 {} 秒识别文字未变，期间记录 {actions} 次操作（界面={page:?}）；{visual}。无法据此确认游戏是否收到输入。",
        elapsed.as_secs()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_is_bounded_and_resets_on_a_new_menu() {
        let mut p = Progress::default();
        let now = Instant::now();
        let obs = Observation::default();
        p.observe(PageKind::MatchHub, &obs, now);
        let due = |p: &mut Progress, seconds| p.refresh_due(now + Duration::from_secs(seconds));
        assert!(!due(&mut p, 2));
        assert!(due(&mut p, 3));
        assert!(!due(&mut p, 4));
        assert!(due(&mut p, 10));
        assert!(!due(&mut p, 40));
        p.observe(PageKind::LeaguePage, &obs, now);
        assert!(due(&mut p, 3));
        for page in [PageKind::InMatch, PageKind::Black, PageKind::HasConfirm, PageKind::Unknown] {
            p.observe(page, &obs, now);
            assert!(!due(&mut p, 20));
        }
    }
}
