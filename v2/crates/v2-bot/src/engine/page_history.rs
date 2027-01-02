use super::*;

impl BotEngine {
    pub(super) fn note_hard_case(&mut self, obs: &Observation, page: PageKind, looping: bool) {
        if !self.cfg.learning.collect_suspicious || self.session.paused || self.cfg.dry_run
            || self.collection_guard || obs.mostly_black || page == PageKind::Black
        {
            self.hard_case.unknown_since = None;
            self.hard_case.pending = None;
            return;
        }
        let now = Instant::now();
        let unknown = if page == PageKind::Unknown {
            now.duration_since(*self.hard_case.unknown_since.get_or_insert(now)) >= Duration::from_secs(5)
        } else {
            self.hard_case.unknown_since = None;
            false
        };
        if obs.evidence_stale || self.hard_case.last_at.is_some_and(|at| {
            now.duration_since(at) < Duration::from_secs(self.cfg.learning.throttle_seconds.max(1) as u64)
        }) {
            return;
        }
        let reason = if looping {
            "navigation-loop"
        } else if unknown {
            "unknown-page"
        } else if matches!(page, PageKind::MatchHub | PageKind::ItemList | PageKind::LeaguePage)
            && !obs.words.is_empty()
            && obs.detects.iter().any(|d| {
                d.c == crate::match_brain::CLASS_MAIN_MENU
                    && d.s >= self.cfg.yolo.classify_score as f32
            })
        {
            "main-menu-disagreement"
        } else {
            return;
        };
        let boxes: Vec<_> = obs.detects.iter().take(12).map(|d| {
            format!("{}@{:.3}[{:.3},{:.3},{:.3},{:.3}]", d.c, d.s, d.x, d.y, d.w, d.h)
        }).collect();
        let history: Vec<_> = self.page_history.iter().rev().take(6).map(|visit| visit.page).collect();
        self.hard_case.pending = Some(format!("{reason} page={page:?} recent_first={history:?} xywh={boxes:?}"));
        self.hard_case.last_at = Some(now);
    }

    // Only annotate the diagnostic history. Never change classification, actions
    // or the independent input and stall guards based on these text anchors.
    pub(super) fn loop_view(&self, page: PageKind, frame: &crate::scenario::ScenarioFrame<'_>) -> Option<LoopView> {
        let obs = frame.observation;
        if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black {
            return None;
        }
        match self.active_scenario_id()? {
            "intlweekly" if matches!(page, PageKind::LeaguePage | PageKind::HasConfirm) => {
                use crate::scenarios::weekly::WkScreen;
                return match frame.weekly_page() {
                    WkScreen::EventHome if obs.probes.has_pixels
                        && crate::scenarios::weekly::failed_challenge_home(obs)
                        && !obs.probes.loading_veto(true) => Some(LoopView::WeeklyFailed),
                    WkScreen::ChallengeList if obs.contains_joined("挑战清单")
                        && obs.contains_joined("返回") => Some(LoopView::WeeklyList),
                    WkScreen::EventHome if obs.contains_joined("前往比赛")
                        && obs.contains_joined("主要奖励") => Some(LoopView::WeeklyHome),
                    WkScreen::EventSettings if obs.contains_joined("活动设置") => Some(LoopView::WeeklySettings),
                    _ => None,
                };
            }
            "intl" if page == PageKind::LeaguePage => {}
            _ => return None,
        }
        let standings = obs.contains_joined("净胜球") && obs.contains_joined("场数")
            && obs.contains_joined("球队") && obs.contains_joined("排名");
        let home = obs.contains_joined("前往比赛") && crate::screen_predicates::looks_like_league_home(obs);
        match (standings, home) {
            (true, false) => Some(LoopView::Standings),
            (false, true) => Some(LoopView::Home),
            _ => None,
        }
    }

    /// 60 秒内连续三轮交替告警。每次经核实的向前推进最多多观察一轮。
    pub(super) fn record_page_history(&mut self, page: PageKind, fresh: Option<&crate::scenario::ScenarioFrame<'_>>) {
        // Only committed task outcomes separate two menu routes. Neither
        // repeated reads nor moving between cards can replenish a budget.
        if let Some(i) = self.active.filter(|&i| matches!(self.scenarios[i].id(), "intl" | "intlweekly" | "intlladder")) {
            let progress = (self.matches_done, self.scenarios[i].completed_menu_objectives());
            if self.loop_watch.advance(progress) {
                self.page_history.clear();
                self.last_loop_diag_at = None;
            }
        }
        // Starting play breaks a menu loop. A missing read alone does not.
        if page == PageKind::InMatch {
            self.page_history.clear();
            return;
        }
        if matches!(page, PageKind::Unknown | PageKind::Black) {
            return;
        }
        let now = Instant::now();
        let input = self.last_input_receipt().filter(|r| r.submitted && r.accepted)
            .map(|r| (r.session_id, r.sequence));
        if self.page_history.back().is_some_and(|v| v.page == page) {
            // 同次停留只补齐缺失的首次有效识别，不刷新计时或覆盖已有结论。
            if self.page_history.back().is_some_and(|v| v.view.is_none()) {
                let view = fresh.and_then(|frame| self.loop_view(page, frame));
                if let Some(last) = self.page_history.back_mut() {
                    last.view = view;
                    last.input = input;
                }
            }
            return;
        }
        if self.page_history.len() >= 10 {
            self.page_history.pop_front();
        }
        let view = fresh.and_then(|frame| self.loop_view(page, frame));
        self.page_history.push_back(PageVisit { page, at: now, view, input });
        if self.page_history.len() < 6 {
            return;
        }
        let n = self.page_history.len();
        let recent = |offset: usize| &self.page_history[n - 1 - offset];
        let p0 = recent(5).page;
        let p1 = recent(4).page;
        if p0 != p1
            && (0..4).all(|i| recent(i).page == recent(i + 2).page)
            && now.duration_since(recent(5).at) <= Duration::from_secs(60)
            && self
                .last_loop_diag_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            // Repeated text changes cannot reset history or any stall deadline.
            let fourth_pair = n >= 8 && recent(7).page == p0 && recent(6).page == p1;
            if matches!((p0, p1),
                (PageKind::LeaguePage, PageKind::HasConfirm) | (PageKind::HasConfirm, PageKind::LeaguePage))
            {
                // A reversal is not progress.
                let mut views = (0..6).filter_map(|i| recent(i).view);
                let fifth_pair = n >= 10 && recent(9).page == p0 && recent(8).page == p1;
                // The intervening confirmation can be the seventh visit. Only
                // bridge that one visit after a new submission on the list.
                if !fourth_pair && n >= 7 && recent(0).view.is_none()
                    && recent(1).view == Some(LoopView::WeeklyList)
                    && recent(1).input.zip(input).is_some_and(|((a, x), (b, y))| a == b && x < y)
                    && (2..7).find_map(|i| recent(i).view) == Some(LoopView::WeeklyFailed)
                {
                    return;
                }
                if !fifth_pair && fresh.is_some_and(|frame|
                    self.weekly_retry_progress(frame.observation, fourth_pair))
                {
                    return;
                }
                if fourth_pair && !fifth_pair && self.weekly_settings_progress() {
                    return;
                }
                if !fourth_pair && views.next().is_some_and(|latest| {
                    views.find(|&v| v != latest).is_some_and(|v| v.progressed_to(latest))
                }) {
                    return;
                }
            }
            self.last_loop_diag_at = Some(now);
            let scenario = self.active.map(|i| self.scenarios[i].id()).unwrap_or("-");
            self.diag_logs.push(format!(
                "[进度告警] 跨页循环：界面识别结果在 {} ↔ {} 之间多次交替；无法仅凭记录区分实际切页与识别波动（模块={scenario}）。原因未确认。",
                p0.describe(),
                p1.describe(),
            ));
        }
    }

    // A failed challenge may return directly to a reset home, or via the list.
    // Require new submissions and never reset the actual input-loop watchdog.
    pub(super) fn weekly_retry_progress(&self, obs: &Observation, fourth_pair: bool) -> bool {
        use LoopView::{WeeklyFailed, WeeklyHome, WeeklyList};
        if self.active_scenario_id() != Some("intlweekly") || !obs.probes.has_pixels
            || obs.probes.loading_veto(true) || obs.probes.unlabelled_popup_button
            || !obs.popup_buttons.is_empty()
        {
            return false;
        }
        let mut history = self.page_history.iter().rev().take(8);
        let Some(last) = history.next() else { return false };
        let Some((session, seq)) = last.input else { return false };
        let before = |v: &PageVisit, n| v.input.is_none_or(|(id, s)| id == session && s < n);
        let mut views = history.filter(|v| v.view.is_some());
        let Some(prev) = views.next() else { return false };
        if !before(prev, seq) { return false; }
        match (prev.view, last.view) {
            (Some(WeeklyFailed), Some(WeeklyList)) => !fourth_pair,
            (_, Some(WeeklyHome)) if crate::scenarios::weekly::challenge_wins(obs)
                .is_some_and(|(wins, _)| wins == 0) => {
                if prev.view == Some(WeeklyFailed) { return !fourth_pair; }
                prev.view == Some(WeeklyList) && prev.input.is_some_and(|(_, n)|
                    views.next().is_some_and(|v| v.view == Some(WeeklyFailed) && before(v, n)))
            }
            _ => false,
        }
    }

    // Only a newly observed settings page after a submission qualifies.
    pub(super) fn weekly_settings_progress(&self) -> bool {
        use LoopView::{WeeklyHome, WeeklyList, WeeklySettings};
        let mut recent = self.page_history.iter().rev().take(10);
        let Some(last) = recent.next() else { return false };
        if last.view != Some(WeeklySettings) { return false; }
        let Some((session, seq)) = last.input else { return false };
        let mut views = recent.take(7).filter(|v| v.view.is_some());
        let Some(home) = views.next() else { return false };
        home.view == Some(WeeklyHome)
            && home.input.is_none_or(|(id, before)| id == session && before < seq)
            && views.find(|v| v.view != Some(WeeklyHome)).is_some_and(|v| v.view == Some(WeeklyList))
    }
}
