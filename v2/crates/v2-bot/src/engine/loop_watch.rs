//! Require repeated input and a fresh return to the original position.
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
    completed: (u32, usize),
    moves: VecDeque<(Position, Key, Instant)>,
    previous: Option<(Vec<(Position, Key)>, Instant)>,
}

impl LoopWatch {
    pub(super) fn advance(&mut self, completed: (u32, usize)) -> bool {
        if completed.0 <= self.completed.0 && completed.1 <= self.completed.1 {
            return false;
        }
        self.completed.0 = self.completed.0.max(completed.0);
        self.completed.1 = self.completed.1.max(completed.1);
        self.clear_routes();
        true
    }

    pub(super) fn clear_routes(&mut self) {
        self.moves.clear();
        self.previous = None;
    }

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
            if self.moves.len() == 12 {
                self.moves.pop_front();
            }
            self.moves.push_back((p, k, now));
        } else {
            self.moves.clear();
        }
    }

    fn period(&self) -> Option<usize> {
        let m = &self.moves;
        for width in [1, 2, 3, 4] {
            let Some(start) = m.len().checked_sub(width * 3) else { continue };
            let at = |i: usize| &m[start + i];
            if !(width..width * 3).all(|i| at(i).0 == at(i % width).0 && at(i).1 == at(i % width).1) {
                continue;
            }
            use Key::*;
            if width == 1 {
                // Only the positively identified entry card has a stable
                // slot and title. Repeated A elsewhere may be a notice chain.
                if at(0).1 == Enter && at(0).0.tile.is_some() { return Some(1); }
                continue;
            }
            if width == 2 {
                match (&at(0).1, &at(1).1) {
                    (Enter, Back) | (Back, Enter) if at(0).0.page != at(1).0.page => return Some(2),
                    (Left, Right) | (Right, Left) if at(0).0 != at(1).0 => return Some(2),
                    _ => continue,
                }
            }
            // A three-tile shuttle A→B→C→B→A visits B twice. Verify
            // both direction and exact adjacent slots, including wrap-around
            // in the recorded sequence. Never infer a cycle from page names.
            if width == 4 && (0..width).all(|i| {
                let Some((a, _)) = &at(i).0.tile else { return false; };
                let Some((b, _)) = &at((i + 1) % width).0.tile else { return false; };
                match at(i).1 {
                    Left => b.checked_add(1) == Some(*a),
                    Right => a.checked_add(1) == Some(*b),
                    _ => false,
                }
            }) && (0..width).any(|i| at(i).0 == at(i + 2).0 && at(i).1 != at(i + 2).1) {
                return Some(width);
            }
            // Never treat scrolling through three cards or a forward-only route as a loop.
            if (0..width).all(|i| (0..i).all(|j| at(i).0 != at(j).0))
                && (0..width).any(|i| at(i).1 == Back) && (0..width).any(|i| at(i).1 == Enter)
            { return Some(width); }
        }
        None
    }

    pub(super) fn needs_review(&self) -> bool { self.period().is_some() }

    fn check(&mut self, page: PageKind, obs: &Observation, now: Instant) -> Option<bool> {
        let width = self.period()?;
        let start = self.moves.len() - 3 * width;
        if now.saturating_duration_since(self.moves[start].2) > Duration::from_secs(60) {
            self.moves.clear();
            return None;
        }
        if position(page, obs)? != self.moves[start].0 { return None; }
        let route: Vec<_> = self.moves.iter().skip(start).take(width)
            .map(|(p, k, _)| (p.clone(), k.clone())).collect();
        let repeated = self.previous.as_ref().is_some_and(|(prev, t)| {
            prev.len() == width && now.saturating_duration_since(*t) <= Duration::from_secs(90)
                && (0..width).any(|offset| (0..width).all(|i| route[i] == prev[(offset + i) % width]))
        });
        self.previous = Some((route, now));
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
            || self.session.paused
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
            self.loop_watch.clear_routes();
            return None;
        }
        if !fresh {
            return None;
        }
        let repeated = self.loop_watch.check(page, obs, now)?;
        let (route, _) = self.loop_watch.previous.as_ref()?;
        let steps = route.iter().map(|(p, k)| {
            let button = match k { Key::Enter => "A", Key::Back => "B", Key::Left => "左", Key::Right => "右" };
            let slot = p.tile.as_ref().map_or_else(String::new, |t| format!("第{}项", t.0 + 1));
            format!("{}{slot} 按{button}", p.page.describe())
        })
            .collect::<Vec<_>>().join(" → ");
        let detail = if route.len() == 1 {
            format!("连续三次确认后仍在同一入口 {steps}")
        } else { format!("连续三次往返 {steps}") };
        if repeated {
            self.mark_recoverable_navigation_stop(obs);
            self.diag_logs.push(format!("[导航保护] 复核后再次循环，已停止。{detail}"));
            self.stop_for_fault(format!("导航复核后再次循环，已停止。{detail}"));
            return Some(BotAction::Nothing);
        }
        self.wait_watch.force_read = true;
        // Never abandon an in-flight purchase. Only the active scenario can
        // verify that this is its optional, unsubmitted home navigation.
        let skipped = page == PageKind::LeaguePage
            && route.len() == 2 && route.iter().any(|(p, _)| p.page == PageKind::PointsPage)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_replay_stuck_entry_and_four_page_loop() {
        use PageKind::*;
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.focused_hub_slot = Some(0);
        obs.replace_words(vec![crate::Word { text:"我的联赛".into(),x:0.10,y:0.50,w:0.12,h:0.04,score:0.98 }]);
        let mut watch = LoopWatch::default();
        for _ in 0..3 { watch.pressed(MatchHub, &obs, &BotAction::Confirm, now); }
        assert!(watch.needs_review());
        obs.focused_hub_slot = Some(1);
        assert_eq!(watch.check(MatchHub, &obs, now), None);
        obs.focused_hub_slot = Some(0);
        assert_eq!(watch.check(MatchHub, &obs, now), Some(false));
        for _ in 0..3 {
            for (p, a) in [(MainMenu,BotAction::Confirm),(MatchHub,BotAction::Confirm),
                (LeaguePage,BotAction::Confirm),(PointsPage,BotAction::Back)] {
                watch.pressed(p, &obs, &a, now);
            }
        }
        assert_eq!(watch.check(MainMenu, &obs, now), Some(false));
        for _ in 0..3 { watch.pressed(MainMenu, &obs, &BotAction::Confirm, now); }
        assert!(!watch.needs_review());
    }

    #[test]
    fn release_replay_three_page_cycle_requires_inputs_fresh_return_and_same_route_to_stop() {
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        let mut watch = LoopWatch::default();
        use PageKind::*;
        let route = [(MainMenu, BotAction::Confirm), (LeaguePage, BotAction::Confirm), (PointsPage, BotAction::Back)];
        for i in [0, 1] {
            for (page, action) in route.iter().cycle().skip(i).take(9) {
                watch.pressed(*page, &obs, action, now);
            }
            assert!(watch.needs_review());
            obs.evidence_stale = true;
            assert_eq!(watch.check(route[i].0, &obs, now), None);
            obs.evidence_stale = false;
            assert_eq!(watch.check(route[i + 1].0, &obs, now), None);
            assert_eq!(watch.check(route[i].0, &obs, now), Some(i == 1));
        }
        for (page, _) in route.iter().cycle().take(9) {
            watch.pressed(*page, &obs, &BotAction::Confirm, now);
        }
        assert!(!watch.needs_review());
    }
}

#[test]
fn release_replay_480_three_tile_shuttle_requires_real_reversals() {
    use Key::{Left, Right};
    let mut watch = LoopWatch::default();
    let now = Instant::now();
    for _ in 0..3 {
        for (slot, key) in [(1,Right),(2,Right),(3,Left),(2,Left)] {
            watch.moves.push_back((Position {page:PageKind::MatchHub, tile:Some((slot,format!("入口{slot}")))}, key, now));
        }
    }
    assert_eq!(watch.period(), Some(4));
    for _ in 0..4 {
        watch.moves.rotate_left(1);
        assert_eq!(watch.period(), Some(4));
    }
    for step in &mut watch.moves { step.1 = Right; }
    assert!(!watch.needs_review());
}
