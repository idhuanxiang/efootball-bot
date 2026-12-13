//! Require an actual six-input pattern and a fresh return to its origin.
//! Page classification oscillations alone remain diagnostic only.
use super::{BotAction, BotEngine, Observation, PageKind};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Position {
    page: PageKind,
    tile: Option<(usize, String)>,
}

fn position(page: PageKind, obs: &Observation) -> Option<Position> {
    if !obs.probes.has_pixels
        || obs.evidence_stale
        || obs.mostly_black
        || obs.probes.pitch_like
        || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || !obs.popup_buttons.is_empty()
        || obs.contains_any(&[
            "付款确认",
            "积分不足",
            "执行训练课",
            "选择要使用的物品",
            "取消",
        ])
    {
        return None;
    }
    let tile = match page {
        PageKind::MatchHub if !obs.hub_focus_needs_retry => {
            let slot = obs.focused_hub_slot?;
            Some((slot, super::input_review::unique_title(obs, slot)?))
        }
        PageKind::MainMenu | PageKind::LeaguePage | PageKind::PointsPage => None,
        _ => return None,
    };
    Some(Position { page, tile })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    Enter,
    Back,
    Left,
    Right,
}

#[derive(Default)]
pub(super) struct LoopWatch {
    moves: VecDeque<(Position, Key, Instant)>,
    previous: Option<(Position, Position, Instant)>,
}

impl LoopWatch {
    pub(super) fn pressed(
        &mut self,
        page: PageKind,
        obs: &Observation,
        action: &BotAction,
        now: Instant,
    ) {
        let key = match action.inner() {
            BotAction::Confirm => Some(Key::Enter),
            BotAction::Back => Some(Key::Back),
            BotAction::DpadLeft if page == PageKind::MatchHub => Some(Key::Left),
            BotAction::DpadRight if page == PageKind::MatchHub => Some(Key::Right),
            _ => None,
        };
        if let (Some(k), Some(p)) = (key, position(page, obs)) {
            if self.moves.len() == 6 {
                self.moves.pop_front();
            }
            self.moves.push_back((p, k, now));
        } else {
            self.moves.clear();
        }
    }

    pub(super) fn needs_review(&self) -> bool {
        let m = &self.moves;
        m.len() == 6
            && m[0].0 != m[1].0
            && (2..6).all(|i| m[i].0 == m[i % 2].0 && m[i].1 == m[i % 2].1)
    }

    fn check(&mut self, page: PageKind, obs: &Observation, now: Instant) -> Option<bool> {
        if !self.needs_review() {
            return None;
        }
        let m = &self.moves;
        if now.saturating_duration_since(m[0].2) > Duration::from_secs(60) {
            self.moves.clear();
            return None;
        }
        let a = &m[0].0;
        let b = &m[1].0;
        use Key::*;
        let alternating = match (&m[0].1, &m[1].1) {
            (Enter, Back) | (Back, Enter) => a.page != b.page,
            (Left, Right) | (Right, Left) => {
                a.page == PageKind::MatchHub && b.page == PageKind::MatchHub
            }
            _ => false,
        };
        if !alternating || position(page, obs).as_ref() != Some(a) {
            return None;
        }
        let repeated = self.previous.as_ref().is_some_and(|(x, y, t)| {
            ((a == x && b == y) || (a == y && b == x))
                && now.saturating_duration_since(*t) <= Duration::from_secs(90)
        });
        self.previous = Some((a.clone(), b.clone(), now));
        self.moves.clear();
        Some(repeated)
    }
}

impl BotEngine {
    pub(super) fn review_loop(
        &mut self,
        page: PageKind,
        obs: &Observation,
        fresh: bool,
        now: Instant,
    ) -> Option<BotAction> {
        if self.match_active
            || self.paused
            || self.cfg.dry_run
            || self.collection_guard
            || matches!(
                page,
                PageKind::InMatch
                    | PageKind::FullTime
                    | PageKind::MatchStartPage
                    | PageKind::PurchaseDialog
                    | PageKind::PaymentConfirmDialog
            )
        {
            self.loop_watch = LoopWatch::default();
            return None;
        }
        if !fresh {
            return None;
        }
        let repeated = self.loop_watch.check(page, obs, now)?;
        let pair = self.loop_watch.previous.as_ref()?;
        let detail = format!("连续三次往返 {:?} ↔ {:?}", pair.0, pair.1);
        if repeated {
            self.failure_dump_requested = true;
            self.stopped = true;
            self.stop_note = Some(format!("导航复核后再次循环，已停止。{detail}"));
            return Some(BotAction::Nothing);
        }
        self.wait_watch.force_read = true;
        // Never abandon an in-flight purchase. Only the active scenario can
        // verify that this is its optional, unsubmitted home navigation.
        let skipped = page == PageKind::LeaguePage
            && (pair.0.page == PageKind::PointsPage || pair.1.page == PageKind::PointsPage)
            && self.active.is_some_and(|i| {
                self.scenarios[i].navigation_wait_reason().is_some()
                    && self.scenarios[i].skip_optional_navigation(obs)
            });
        if skipped {
            self.wait_watch = Default::default();
            self.wait_watch.force_read = true;
            self.diag_logs.push(format!("[导航保护] {detail}，本场跳过未提交的可选任务"));
            return Some(BotAction::Wait(120));
        }
        let reset = page == PageKind::MatchHub
            && self
                .active
                .is_some_and(|i| self.scenarios[i].prepare_hub_return());
        self.diag_logs.push(format!(
            "[导航保护] {detail}，重新识别画面，已清理比赛入口导航={reset}"
        ));
        Some(BotAction::Wait(120))
    }
}
