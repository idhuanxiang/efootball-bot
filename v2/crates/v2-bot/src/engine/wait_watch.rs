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
    sustained_start: Option<Instant>,
    sustained_last: Option<Instant>,
    sustained_page: Option<PageKind>,
    pub(super) force_read: bool,
}

const SUSTAINED_WAIT_STOP_SECS: u64 = 90;

#[derive(Debug, PartialEq)]
enum Review {
    Refresh,
    Reopen,
    Skip,
    Stop,
}

impl WaitWatch {
    fn reset_short(&mut self) {
        self.start = None;
        self.last = None;
        self.page = None;
        self.stage = 0;
        self.reason = None;
        self.focus = None;
    }

    fn sample_sustained(&mut self, page: PageKind, action: &BotAction, now: Instant) -> bool {
        if !matches!(action, BotAction::Wait(1..)) {
            self.sustained_start = None;
            self.sustained_last = None;
            self.sustained_page = None;
            return false;
        }
        if self.sustained_page != Some(page)
            || self
                .sustained_last
                .is_some_and(|last| now.saturating_duration_since(last) > Duration::from_secs(10))
        {
            self.sustained_start = Some(now);
            self.sustained_page = Some(page);
        }
        self.sustained_last = Some(now);
        let age = now.saturating_duration_since(*self.sustained_start.get_or_insert(now));
        age >= Duration::from_secs(SUSTAINED_WAIT_STOP_SECS)
    }

    fn sample(&mut self, page: PageKind, action: &BotAction, now: Instant) -> Option<Review> {
        if !matches!(action, BotAction::Wait(1..=1000)) {
            self.reset_short();
            return None;
        }
        if self.page != Some(page)
            || self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) > Duration::from_secs(5))
        {
            self.reset_short();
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
        let stud_owned = matches!(
            self.active_scenario_id(),
            Some("intlstud" | "intlstudbuy" | "intlstudtrain")
        );
        let sustained_eligible = !self.cfg.dry_run
            && !self.collection_guard
            && !self.session.paused
            && !self.match_active
            && !obs.mostly_black
            && !obs.evidence_stale
            && obs.probes.has_pixels
            && !obs.probes.pitch_like
            && !self.outage_watch.is_active()
            && self.queue_return.is_none()
            && !stud_owned
            && (matches!(
                page,
                PageKind::MainMenu
                    | PageKind::MatchHub
                    | PageKind::LeaguePage
                    | PageKind::PointsPage
                    | PageKind::ItemList
                    | PageKind::Unknown
                    | PageKind::HasConfirm
                    | PageKind::DifficultyPage
            ) || (page == PageKind::InMatch && self.active_scenario_id() == Some("intl")
                && matches!(action, BotAction::Wait(_))
                && crate::scenarios::my_league::is_weekly_residual(obs)));
        if sustained_eligible {
            if self.wait_watch.sample_sustained(page, action, now) {
                let elapsed = now
                    .saturating_duration_since(self.wait_watch.sustained_start.unwrap_or(now))
                    .as_secs();
                self.mark_recoverable_navigation_stop(obs);
                self.stop_for_fault(format!(
                    "持续等待超时（{elapsed} 秒无按键推进），页面 {}，已停止。",
                    page.describe()
                ));
                self.diag_logs.push(format!(
                    "[导航保护] 持续等待超时 {elapsed} 秒，页面 {}，停止并请求保存诊断",
                    page.describe()
                ));
                self.wait_watch = WaitWatch::default();
                return;
            }
        } else {
            self.wait_watch.sustained_start = None;
            self.wait_watch.sustained_last = None;
            self.wait_watch.sustained_page = None;
        }
        if self.cfg.dry_run
            || self.collection_guard
            || self.session.paused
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
            self.wait_watch.reset_short();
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
            self.wait_watch.reset_short();
            return;
        }
        let reason = optional.or_else(|| self.scenarios[i].menu_wait_reason(obs));
        let Some(reason) = reason else {
            self.wait_watch.reset_short();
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
            // A changed reason/focus restarts only the short review ladder. The
            // independent sustained timer must survive alternating wait lengths.
            self.wait_watch.reset_short();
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
                self.mark_recoverable_navigation_stop(obs);
                self.stop_for_fault(format!("导航等待超时，已停止。{detail}"));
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

    #[test]
    fn sustained_mixed_long_waits_without_input_trigger_watchdog() {
        let mut w = WaitWatch::default();
        let now = Instant::now();
        let mut triggered = false;
        for step in 0..20 {
            let act = if step % 2 == 0 { BotAction::Wait(250) } else { BotAction::Wait(1200) };
            if w.sample_sustained(PageKind::LeaguePage, &act, now + Duration::from_secs(step * 5)) {
                triggered = true;
                break;
            }
        }
        assert!(triggered, "alternating Wait(250)/Wait(1200) for 95s without input must trigger watchdog");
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
