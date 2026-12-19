//! Track repeated short scenario waits independently of input counts and OCR jitter.
use super::{BotAction, BotEngine, Observation, PageKind};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct WaitWatch {
    start: Option<Instant>,
    last: Option<Instant>,
    page: Option<PageKind>,
    stage: usize,
    reason: Option<&'static str>,
    focus: Option<usize>,
    pub(super) force_read: bool,
}

#[derive(Debug, PartialEq)]
enum Review {
    Refresh,
    Reopen,
    Skip,
    Stop,
}

impl WaitWatch {
    fn sample(&mut self, page: PageKind, action: &BotAction, now: Instant) -> Option<Review> {
        if !matches!(action, BotAction::Wait(1..=1000)) {
            *self = Self::default();
            return None;
        }
        if self.page != Some(page)
            || self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) > Duration::from_secs(5))
        {
            *self = Self::default();
            self.page = Some(page);
        }
        self.last = Some(now);
        let age = now.saturating_duration_since(*self.start.get_or_insert(now));
        let deadline = *[5, 10, 20, 30, 45].get(self.stage)?;
        if age < Duration::from_secs(deadline) {
            return None;
        }
        self.stage += 1;
        Some(match deadline {
            5 | 10 => Review::Refresh,
            20 => Review::Reopen,
            30 => Review::Skip,
            _ => Review::Stop,
        })
    }
}

impl BotEngine {
    pub(super) fn review_short_wait(
        &mut self,
        i: usize,
        page: PageKind,
        obs: &Observation,
        action: &BotAction,
        now: Instant,
    ) {
        if self.cfg.dry_run
            || self.collection_guard
            || self.paused
            || self.match_active
            || obs.mostly_black
            || obs.evidence_stale
            || !obs.probes.has_pixels
            || obs.probes.pitch_like
            || !matches!(action, BotAction::Wait(1..=1000))
            || !matches!(
                page,
                PageKind::MainMenu
                    | PageKind::MatchHub
                    | PageKind::LeaguePage
                    | PageKind::PointsPage
                    | PageKind::ItemList
                    | PageKind::Unknown
            )
        {
            self.wait_watch = WaitWatch::default();
            return;
        }
        let optional = (page == PageKind::LeaguePage)
            .then(|| self.scenarios[i].navigation_wait_reason())
            .flatten();
        if optional.is_none()
            && (obs.probes.dialog_panel_on_black
                || obs.probes.unlabelled_popup_button
                || !obs.popup_buttons.is_empty()
                || obs.contains_any(&["付款确认", "执行训练课", "选择要使用的物品", "取消"]))
        {
            self.wait_watch = WaitWatch::default();
            return;
        }
        let reason = optional.or_else(|| self.scenarios[i].menu_wait_reason(obs));
        let Some(reason) = reason else {
            self.wait_watch = WaitWatch::default();
            return;
        };
        let focus = match page {
            PageKind::MatchHub => obs.focused_hub_slot,
            PageKind::ItemList => obs.probes.league_item_focus.map(|f| f.row as usize),
            PageKind::LeaguePage => obs.probes.league_purchase_focus.map(|f| f as usize),
            _ => None,
        };
        if self.wait_watch.reason != Some(reason)
            || self
                .wait_watch
                .focus
                .zip(focus)
                .is_some_and(|(a, b)| a != b)
        {
            self.wait_watch = WaitWatch::default();
        }
        let stage = self.wait_watch.sample(page, action, now);
        self.wait_watch.reason = Some(reason);
        self.wait_watch.focus = focus.or(self.wait_watch.focus);
        let Some(review) = stage else {
            return;
        };
        let elapsed = now
            .saturating_duration_since(self.wait_watch.start.unwrap_or(now))
            .as_secs();
        let detail = format!(
            "{}，连续等待 {elapsed} 秒，页面 {}",
            reason,
            page.describe()
        );
        let note = match review {
            Review::Refresh => {
                self.wait_watch.force_read = true;
                "重新识别当前画面"
            }
            Review::Reopen => {
                self.progress.reopen_pending = true;
                "请求重建捕获会话"
            }
            Review::Skip => {
                self.wait_watch.force_read = true;
                if optional.is_some() && self.scenarios[i].skip_optional_navigation(obs) {
                    self.wait_watch = WaitWatch::default();
                    "本场跳过可选任务，下一帧重新判断"
                } else {
                    "保留任务并重新核对画面"
                }
            }
            Review::Stop => {
                self.failure_dump_requested = true;
                self.stopped = true;
                self.stop_note = Some(format!("导航等待超时，已停止。{detail}"));
                "停止并请求保存诊断"
            }
        };
        self.diag_logs.push(format!("[导航保护] {detail}，{note}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_press_wait_has_bounded_recovery_and_no_repeated_reopen() {
        let mut w = WaitWatch::default();
        let now = Instant::now();
        let mut reviews = Vec::new();
        for n in 0..=60 {
            if let Some(r) = w.sample(
                PageKind::LeaguePage,
                &BotAction::Wait(250),
                now + Duration::from_secs(n),
            ) {
                reviews.push((n, r));
            }
        }
        assert_eq!(
            reviews,
            vec![
                (5, Review::Refresh),
                (10, Review::Refresh),
                (20, Review::Reopen),
                (30, Review::Skip),
                (45, Review::Stop)
            ]
        );
    }

    #[test]
    fn moves_page_changes_and_planned_waits_restart_the_clock() {
        let mut w = WaitWatch::default();
        let now = Instant::now();
        let mut tick = |n, page, a| w.sample(page, &a, now + Duration::from_secs(n));
        let home = PageKind::LeaguePage;
        for (n, p, a) in [
            (0, home, BotAction::Wait(250)),
            (4, home, BotAction::DpadLeft),
            (5, home, BotAction::Wait(250)),
            (8, home, BotAction::Wait(1200)),
            (10, home, BotAction::Wait(250)),
            (14, PageKind::ItemList, BotAction::Wait(250)),
            (17, home, BotAction::Wait(250)),
            (80, home, BotAction::Wait(250)),
        ] {
            assert_eq!(tick(n, p, a), None);
        }
    }
}

#[derive(Default)]
pub(super) struct StaleWatch {
    start: Option<Instant>,
    stage: usize,
}

impl StaleWatch {
    pub(super) fn overdue(&self, ms: u64) -> bool {
        self.start.is_some_and(|t| t.elapsed() >= Duration::from_millis(ms))
    }

    pub(super) fn update(&mut self, stale: bool, now: Instant) -> usize {
        if !stale {
            *self = Self::default();
            return 0;
        }
        let age = now.saturating_duration_since(*self.start.get_or_insert(now));
        let stage = [500, 1000, 3000, 5000, 10000, 20000]
            .iter().take_while(|&&ms| age >= Duration::from_millis(ms)).count();
        if stage <= self.stage { return 0; }
        self.stage = stage;
        stage
    }
}

#[test]
fn stale_windows_are_bounded_and_reset_on_live_or_intentionally_skipped_frames() {
    let mut watch = StaleWatch::default();
    let now = Instant::now();
    for (ms, expected) in [(0,0),(499,0),(500,1),(900,0),(1000,2),(3000,3),(5000,4),(10000,5),(11000,0),(20000,6)] {
        assert_eq!(watch.update(true, now + Duration::from_millis(ms)), expected);
    }
    assert_eq!(watch.update(false, now + Duration::from_secs(21)), 0);
    assert_eq!(watch.update(true, now + Duration::from_secs(22)), 0);
}
