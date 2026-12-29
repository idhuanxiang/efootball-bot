//! Track unchanged menu observations without issuing controller actions.
use super::PageKind;
use crate::Observation;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Progress {
    text: String,
    pending_text: Option<String>,
    awaiting_read: bool,
    page: Option<PageKind>,
    pub(super) since: Option<Instant>,
    pub(super) actions: u32,
    visual: Option<(u32, u32, u32, Option<usize>)>,
    pub(super) changed: bool,
    motion_at: Option<Instant>,
    hold_input: bool,
    pub(super) last_warning: Option<Instant>,
    refreshes: usize,
    pub(super) reopen_pending: bool,
    reopened: bool,
    relocated: bool,
    first_press: Option<Instant>,
}

pub(super) enum Status {
    Running,
    Warn(String),
    Reopen(String),
    Stop(String),
}

impl Progress {
    /// A pending weak read belongs to one capture/model session. Keep the
    /// input hold, reread request and stall budget until fresh observations.
    pub(super) fn invalidate_read(&mut self) {
        self.pending_text = None;
    }

    pub(super) fn note_press(&mut self, at: Instant) {
        self.actions = self.actions.saturating_add(1);
        self.first_press.get_or_insert(at);
    }

    fn action_age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.first_press.or(self.since).unwrap_or(now))
    }

    fn still(&self, now: Instant) -> bool {
        self.motion_at
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(3))
    }

    pub(super) fn hold_input(&self) -> bool {
        self.hold_input
    }

    pub(super) fn needs_confirmation(&self) -> bool {
        self.awaiting_read
    }

    pub(super) fn review_due(&self, now: Instant) -> bool {
        if self.page != Some(PageKind::MatchHub)
            || self.relocated
            || self.actions < 3
            || !self.still(now)
        {
            return false;
        }
        let age = self.action_age(now);
        (Duration::from_secs(12)..Duration::from_secs(20)).contains(&age)
    }

    pub(super) fn take_review(&mut self, now: Instant) -> bool {
        if !self.review_due(now) {
            return false;
        }
        self.relocated = true;
        true
    }

    /// Bypass static OCR reuse twice per unchanged menu, never on a live match.
    pub(super) fn refresh_due(&mut self, now: Instant) -> bool {
        if !matches!(
            self.page,
            Some(PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage)
        ) {
            return false;
        }
        let Some(&seconds) = [3, 10].get(self.refreshes) else {
            return false;
        };
        if self
            .since
            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(seconds))
        {
            self.refreshes += 1;
            return true;
        }
        false
    }

    #[cfg(test)]
    pub(super) fn observe(&mut self, page: PageKind, obs: &Observation, now: Instant) -> Status {
        self.observe_frame(page, obs, now, true)
    }

    pub(super) fn observe_frame(&mut self, page: PageKind, obs: &Observation, now: Instant, fresh: bool) -> Status {
        if page == PageKind::InMatch || obs.mostly_black || obs.evidence_stale {
            *self = Self::default();
            return Status::Running;
        }
        let raw_text = obs.normalized_joined();
        let stable_text = if matches!(
            page,
            PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage
        ) {
            raw_text.to_owned()
        } else {
            stable_non_menu_text(obs)
        };
        let text = stable_text.as_str();
        let visual = (
            obs.probes.corner_content_share.to_bits(),
            obs.probes.light_share.to_bits(),
            obs.probes.blue_share.to_bits(),
            obs.focused_hub_slot,
        );
        let menu = matches!(
            page,
            PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage
        );
        // A moved selection is progress even if every label is unchanged. Compare
        // against the original text so a series of small changes cannot drift.
        let moved = page == PageKind::MatchHub && self.visual.is_some_and(|v| v.3 != visual.3);
        let jitter = obs.probes.has_pixels
            && self.visual == Some(visual)
            && self.text != text
            && (one_glyph_changed(&self.text, text)
                || (!menu && same_non_menu_anchors(&self.text, text)));
        // A single weak read on an unmoving menu must not erase the recovery
        // budget. Never substitute old OCR text into a decision.
        let uncertain = menu && self.page == Some(page) && self.actions >= 3
            && obs.probes.has_pixels && self.visual == Some(visual) && self.text != text
            && !moved && !jitter && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button && obs.popup_buttons.is_empty()
            && (text.is_empty() || obs.words.iter().any(|w| (0.0..f64::from(crate::ocr_norm::HIGH_CONFIDENCE_CUTOFF)).contains(&f64::from(w.score))))
            && self.text.chars().filter(|c| c.is_numeric()).eq(text.chars().filter(|c| c.is_numeric()));
        self.awaiting_read = uncertain && !(fresh && self.pending_text.as_deref() == Some(text));
        if !self.awaiting_read {
            self.pending_text = None;
        } else if fresh {
            self.pending_text = Some(text.to_owned());
        }
        if self.page != Some(page) || moved || (self.text != text && !jitter && !self.needs_confirmation()) {
            *self = Self::default();
            self.page = Some(page);
            self.text.push_str(text);
            self.since = Some(now);
            self.visual = Some(visual);
            return Status::Running;
        }
        if self.visual != Some(visual) {
            self.changed = true;
            self.motion_at = Some(now);
            self.visual = Some(visual);
        }
        let stationary = menu && obs.probes.has_pixels && self.still(now);
        // Once the same menu failed to respond to three inputs, wait for
        // new evidence. Only the single guarded Back may bypass this hold.
        self.hold_input =
            stationary && self.actions >= 3 && self.action_age(now) >= Duration::from_secs(3);
        if self.actions < 3 || (!stationary && text.chars().nth(11).is_none()) {
            return Status::Running;
        }
        let elapsed = self.action_age(now);
        let evidence = || {
            let msg = stall_observation(page, self.actions, elapsed, self.changed);
            if menu {
                msg.replace("识别文字未变", "菜单未见有效推进")
            } else {
                msg
            }
        };
        if elapsed >= Duration::from_secs(45) {
            return Status::Stop(evidence());
        }
        if stationary && !self.reopened && elapsed >= Duration::from_secs(20) {
            self.reopened = true;
            self.reopen_pending = true;
            self.last_warning = Some(now);
            return Status::Reopen(evidence());
        }
        if elapsed >= Duration::from_secs(20)
            && self
                .last_warning
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(30))
        {
            self.last_warning = Some(now);
            return Status::Warn(evidence());
        }
        Status::Running
    }

    pub(super) fn stalled_active(&self) -> bool {
        self.last_warning.is_some() || self.reopened
    }
}

fn one_glyph_changed(a: &str, b: &str) -> bool {
    // Treat a missing glyph as noise only with at least two remaining
    // characters. A changed score, countdown or cost is always new evidence.
    if a.chars().nth(1).is_none() || b.chars().nth(1).is_none() {
        return false;
    }
    let mut left = a.chars();
    let mut right = b.chars();
    loop {
        let (before_l, before_r) = (left.as_str(), right.as_str());
        let (x, y) = (left.next(), right.next());
        if x == y {
            if x.is_none() {
                return false;
            }
            continue;
        }
        return (x.is_some_and(|c| !c.is_numeric()) && left.as_str() == before_r)
            || (y.is_some_and(|c| !c.is_numeric()) && right.as_str() == before_l)
            || (x.is_some_and(|c| !c.is_numeric())
                && y.is_some_and(|c| !c.is_numeric())
                && left.as_str() == right.as_str());
    }
}

pub(super) fn stall_observation(
    page: PageKind,
    actions: u32,
    elapsed: Duration,
    visual_changed: bool,
) -> String {
    let visual = if visual_changed {
        "观测到部分画面特征或焦点提示变化"
    } else {
        "采样的画面特征与焦点提示未观察到变化"
    };
    format!(
        "连续 {} 秒识别文字未变，期间记录 {actions} 次操作（界面={}）；{visual}。无法据此确认游戏是否收到输入。",
        elapsed.as_secs(),
        page.describe(),
    )
}

/// Filter volatile performance overlay tokens (FPS, ms, GPU/CPU temps, etc.)
/// on non-menu pages so jitter does not reset the stagnation budget.
fn stable_non_menu_text(obs: &Observation) -> String {
    let mut parts = Vec::with_capacity(obs.words.len());
    for w in &obs.words {
        let norm = crate::ocr_norm::normalize_text(&w.text).to_ascii_lowercase();
        if norm.is_empty() || is_overlay_noise_token(&norm) {
            continue;
        }
        parts.push(norm);
    }
    parts.join("")
}

fn is_overlay_noise_token(lower: &str) -> bool {
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    if matches!(compact.as_str(), "fps" | "gpu" | "cpu" | "ram" | "vram" | "ocr" | "yolo" | "ms") {
        return true;
    }
    let has_digit = compact.chars().any(|c| c.is_ascii_digit());
    has_digit && (compact.contains("fps")
        || compact.contains("gpu")
        || compact.contains("cpu")
        || compact.contains("ram")
        || compact.contains("vram")
        || compact.contains("°c")
        || compact.ends_with("ms"))
}

fn same_non_menu_anchors(a: &str, b: &str) -> bool {
    const ANCHORS: &[&str] = &["全场", "比赛结束", "终场", "实力评分", "经验值", "活动奖励", "下一步", "ok", "确认", "确定", "返回"];
    let mut any_anchor = false;
    for anchor in ANCHORS {
        let in_a = a.contains(anchor);
        let in_b = b.contains(anchor);
        if in_a != in_b {
            return false;
        }
        any_anchor |= in_a;
    }
    if !any_anchor || a.is_empty() || b.is_empty() {
        return false;
    }
    // Genuine numeric updates (e.g. rating 1800 -> 1805, EXP 1200 -> 2100, 55% -> 58%)
    // must always reset the stagnation budget.
    if !a.chars().filter(|c| c.is_numeric()).eq(b.chars().filter(|c| c.is_numeric())) {
        return false;
    }
    let mut counts_b: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    for ch in b.chars() {
        *counts_b.entry(ch).or_insert(0) += 1;
    }
    let mut shared = 0usize;
    for ch in a.chars() {
        if let Some(cnt) = counts_b.get_mut(&ch) {
            if *cnt > 0 {
                *cnt -= 1;
                shared += 1;
            }
        }
    }
    let max_len = a.chars().count().max(b.chars().count()).max(1);
    shared * 100 >= max_len * 85
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn non_menu_overlay_noise_preserves_stagnation_budget_and_anchor_change_resets() {
        let make = |words: &[&str]| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            for &t in words {
                obs.words.push(crate::Word { text: t.into(), score: 0.95, x: 0.2, y: 0.2, w: 0.1, h: 0.04 });
            }
            obs
        };
        let mut p = Progress::default();
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);

        p.observe(PageKind::FullTime, &make(&["全场", "比赛结束", "比赛统计", "射门次数", "下一步", "60FPS", "16ms", "GPU 42°C"]), at(0));
        p.note_press(at(1));
        p.note_press(at(3));
        p.note_press(at(5));
        assert_eq!(p.actions, 3);

        // Fluctuating FPS/ms/temp overlay noise must NOT reset actions/since.
        assert!(matches!(
            p.observe(PageKind::FullTime, &make(&["全场", "比赛结束", "比赛统计", "射门次数", "下一步", "58FPS", "17ms", "GPU 45°C"]), at(22)),
            Status::Warn(_)
        ));
        assert_eq!(p.actions, 3);
        assert!(matches!(
            p.observe(PageKind::FullTime, &make(&["全场", "比赛结束", "比赛统计", "射门次数", "下一步", "55FPS", "18ms", "CPU 51%"]), at(47)),
            Status::Stop(_)
        ));

        // Genuine settlement step change resets cleanly.
        assert!(matches!(
            p.observe(PageKind::HasConfirm, &make(&["实力评分", "OK"]), at(48)),
            Status::Running
        ));
        assert_eq!(p.actions, 0);

        // Genuine numeric / percentage updates MUST reset stagnation budget.
        p.observe(PageKind::FullTime, &make(&["全场", "比赛统计", "控球率55%", "下一步", "实力评分1800"]), at(50));
        p.note_press(at(51));
        assert_eq!(p.actions, 1);
        p.observe(PageKind::FullTime, &make(&["全场", "比赛统计", "控球率58%", "下一步", "实力评分1805"]), at(52));
        assert_eq!(p.actions, 0);
    }

    #[test]
    fn ignore_one_missing_letter_but_never_a_changed_number() {
        assert!(one_glyph_changed("前往比赛", "前比赛"));
        assert!(one_glyph_changed("赛程", "赛程表"));
        assert!(one_glyph_changed("赛程表", "程表"));
        for (a, b) in [
            ("已完成3", "已完成4"),
            ("已完成3", "已完成"),
            ("赛程", "赛"),
            ("场次2", "场次S"),
            ("12场", "1场"),
            ("12", "12"),
            ("前往比赛", "其他比赛"),
        ] {
            assert!(!one_glyph_changed(a, b));
        }
    }

    #[test]
    fn weak_menu_change_needs_two_reads_and_cached_words_do_not_count() {
        let menu = |text: &str| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word { text: text.into(), score: 0.4, x: 0.1, y: 0.1, w: 0.1, h: 0.1 });
            obs
        };
        let mut p = Progress::default();
        let t = Instant::now();
        let page = PageKind::LeaguePage;
        p.observe(page, &menu("我的联赛"), t);
        p.actions = 3;
        let weak = menu("联塞");
        p.observe_frame(page, &weak, t, false);
        assert!(p.needs_confirmation());
        p.observe(page, &weak, t);
        assert!(p.needs_confirmation());
        p.observe_frame(page, &weak, t, false);
        assert!(p.needs_confirmation());
        assert_eq!(p.actions, 3);
        p.invalidate_read();
        assert!(p.needs_confirmation());
        p.observe(page, &weak, t);
        assert!(p.needs_confirmation(), "old session cannot confirm the first new read");
        assert_eq!(p.actions, 3);
        assert_eq!(p.since, Some(t));
        p.observe(page, &weak, t);
        assert!(!p.needs_confirmation());
        assert_eq!(p.actions, 0);
        p.actions = 3;
        p.observe(page, &menu("联赛4"), t);
        assert!(!p.needs_confirmation());
        assert_eq!(p.actions, 0);
    }

    #[test]
    fn menu_that_freezes_after_a_brief_animation_stops_repeating_input() {
        let mut p = Progress::default();
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        let t = Instant::now();
        p.observe(PageKind::MatchHub, &o, t);
        for _ in 0..3 {
            p.note_press(t);
        }
        o.probes.blue_share = 0.1;
        p.observe(PageKind::MatchHub, &o, t + Duration::from_secs(1));
        assert!(!p.hold_input());
        p.observe(PageKind::MatchHub, &o, t + Duration::from_secs(5));
        assert!(p.hold_input());
        assert!(matches!(
            p.observe(PageKind::MatchHub, &o, t + Duration::from_secs(21)),
            Status::Reopen(_)
        ));
        o.focused_hub_slot = Some(1);
        p.observe(PageKind::MatchHub, &o, t + Duration::from_secs(22));
        assert!(!p.hold_input());
    }

    #[test]
    fn stationary_menu_reopens_once_even_with_short_ocr_jitter() {
        let mut p = Progress::default();
        let now = Instant::now();
        let menu = |text: &str| {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.words = vec![crate::Word {
                text: text.into(),
                x: 0.1,
                y: 0.2,
                w: 0.2,
                h: 0.1,
                score: 0.95,
            }];
            o
        };
        let a = menu("赛程表");
        let b = menu("赛程衣");
        let time = |s| now + Duration::from_secs(s);
        p.observe(PageKind::LeaguePage, &a, now);
        p.actions = 3;
        assert!(matches!(
            p.observe(PageKind::LeaguePage, &b, time(19)),
            Status::Running
        ));
        assert!(matches!(
            p.observe(PageKind::LeaguePage, &a, time(20)),
            Status::Reopen(_)
        ));
        assert!(std::mem::take(&mut p.reopen_pending));
        assert!(matches!(
            p.observe(PageKind::LeaguePage, &b, time(35)),
            Status::Running
        ));
        assert!(!p.reopen_pending);
        assert!(matches!(
            p.observe(PageKind::LeaguePage, &a, time(45)),
            Status::Stop(_)
        ));
    }

    #[test]
    fn focus_progress_and_sensitive_screens_do_not_reopen_capture() {
        let mut p = Progress::default();
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        let now = Instant::now();
        for page in [
            PageKind::InMatch,
            PageKind::PurchaseDialog,
            PageKind::HasConfirm,
            PageKind::MatchHub,
        ] {
            p.observe(page, &o, now);
            p.actions = 4;
            if page == PageKind::MatchHub {
                o.focused_hub_slot = Some(2);
            }
            p.observe(page, &o, now + Duration::from_secs(30));
            assert!(!p.reopen_pending);
        }
        assert_eq!(p.actions, 0);
    }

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
        for page in [
            PageKind::InMatch,
            PageKind::Black,
            PageKind::HasConfirm,
            PageKind::Unknown,
        ] {
            p.observe(page, &obs, now);
            assert!(!due(&mut p, 20));
        }
    }
}
