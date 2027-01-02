//! Bounded handoff to the next queued task after a verified goal. The completed
//! scenario cannot consume inputs during this phase.
use super::*;
use super::dialog_review::{DialogReview, StudExit, verified_stud_exit, label_score, ordinary, protected, title};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HandoffTarget {
    /// `intl` / `intlweekly` / `intlladder` all live under `MatchHub`, so hand off
    /// as soon as a verified `MatchHub` or `MainMenu` is reached.
    MatchHubOrMainMenu,
    /// `intlstud*` (or legacy `enable_queue_return()` without `queue_chain`) requires `MainMenu`.
    MainMenu,
}

pub(super) fn handoff_target_for(next_task: Option<&str>) -> HandoffTarget {
    match next_task {
        Some("intl" | "intlweekly" | "intlladder") => HandoffTarget::MatchHubOrMainMenu,
        _ => HandoffTarget::MainMenu,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PendingHandoff {
    FirstTargetSeen,
    CommitChain {
        page: PageKind,
        completed_task: Option<String>,
        next_id: String,
    },
    CommitLegacy {
        page: PageKind,
    },
}

pub(super) struct QueueReturn {
    start: Instant,
    last: Option<Instant>,
    paused_at: Option<Instant>,
    presses: u8,
    pending_press: Option<(Option<Instant>, Option<PageKind>)>,
    pending_handoff: Option<PendingHandoff>,
    target_seen: Option<(PageKind, Instant)>,
    target: HandoffTarget,
    completed_task: Option<String>,
    next_task: Option<String>,
    last_back: Option<PageKind>,
}

impl Default for QueueReturn {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            last: None,
            paused_at: None,
            presses: 0,
            pending_press: None,
            pending_handoff: None,
            target_seen: None,
            target: HandoffTarget::MainMenu,
            completed_task: None,
            next_task: None,
            last_back: None,
        }
    }
}

impl QueueReturn {
    fn cooling_down(&self, now: Instant) -> bool {
        self.last.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(950))
    }

    pub(super) fn for_chain(completed_task: String, next_task: String) -> Self {
        let target = handoff_target_for(Some(&next_task));
        Self {
            start: Instant::now(),
            last: None,
            paused_at: None,
            presses: 0,
            pending_press: None,
            pending_handoff: None,
            target_seen: None,
            target,
            completed_task: Some(completed_task),
            next_task: Some(next_task),
            last_back: None,
        }
    }
}

impl BotEngine {
    pub(super) fn invalidate_handoff_frame(&mut self) {
        if let Some(state) = &mut self.queue_return {
            state.target_seen = None;
        }
    }

    pub(super) fn on_queue_return_pause_changed(&mut self, paused: bool, at: Instant) {
        let Some(state) = &mut self.queue_return else { return };
        if paused {
            state.paused_at.get_or_insert(at);
            state.target_seen = None;
        } else if let Some(start) = state.paused_at.take() {
            state.start += at.saturating_duration_since(start.max(state.start));
            if let Some(last) = &mut state.last {
                *last += at.saturating_duration_since(start.max(*last));
            }
            state.target_seen = None;
        }
    }

    pub(super) fn clear_pending_queue_return_press(&mut self) {
        if let Some(state) = &mut self.queue_return {
            state.pending_press = None;
        }
    }

    pub(super) fn has_pending_queue_return_press(&self) -> bool {
        self.queue_return
            .as_ref()
            .is_some_and(|state| state.pending_press.is_some())
    }

    pub(super) fn finish_queue_return_press(&mut self, submitted: bool) {
        let Some(state) = &mut self.queue_return else { return };
        let Some((prev_last, prev_last_back)) = state.pending_press.take() else { return };
        if !submitted {
            state.presses = state.presses.saturating_sub(1);
            state.last = prev_last;
            state.last_back = prev_last_back;
        }
    }

    pub(super) fn rollback_pending_queue_handoff(&mut self) {
        if let Some(state) = &mut self.queue_return {
            if state.pending_handoff.take().is_some() {
                state.target_seen = None;
            }
        }
    }

    /// Commit a deferred queue handoff only after window identity, frame age,
    /// and stop token checks pass. Returns `false` if an unregistered target faulted.
    pub(super) fn commit_pending_queue_handoff(&mut self) -> bool {
        let pending = self.queue_return.as_mut().and_then(|state| state.pending_handoff.take());
        match pending {
            Some(PendingHandoff::CommitChain { page, completed_task, next_id }) => {
                self.apply_queue_handoff_chain(page, completed_task, next_id)
            }
            Some(PendingHandoff::CommitLegacy { page }) => {
                self.apply_queue_handoff_legacy(page);
                true
            }
            Some(PendingHandoff::FirstTargetSeen) | None => true,
        }
    }

    fn apply_queue_handoff_chain(
        &mut self,
        page: PageKind,
        completed_task: Option<String>,
        next_id: String,
    ) -> bool {
        let hub_name = if page == PageKind::MatchHub { "比赛大厅" } else { "主菜单" };
        self.queue_return = None;
        if self.queue_chain.front().map(String::as_str) == Some(next_id.as_str()) {
            self.queue_chain.pop_front();
        }
        if self.set_active(&next_id) {
            self.clear_recoverable_navigation_stop();
            self.session.stopped = false;
            self.session.task_completed = false;
            self.session.stop_note = None;
            self.return_after_goal = !self.queue_chain.is_empty();
            self.last_page = page;
            self.last_screen_label = None;
            self.wait_watch.force_read = true;
            if let Some(done_id) = completed_task {
                self.pending_queue_handoff = Some((done_id, next_id.clone()));
            }
            self.diag_logs.push(format!("[任务接力] 已在{hub_name}核实入口，无缝衔接下一项：{next_id}"));
            true
        } else {
            self.clear_recoverable_navigation_stop();
            self.session.task_completed = false;
            self.return_after_goal = false;
            self.queue_chain.clear();
            self.stop_for_fault(format!("任务接力目标 {next_id} 未注册，已停止队列"));
            self.diag_logs.push(format!("[任务接力] 下一项 {next_id} 未注册，停止队列"));
            false
        }
    }

    fn apply_queue_handoff_legacy(&mut self, page: PageKind) {
        self.queue_return = None;
        self.last_page = page;
        self.last_screen_label = None;
        self.session.stopped = true;
        self.diag_logs.push("[任务接力] 已核实主菜单，复用游戏窗口".into());
    }

    pub fn enable_queue_return(&mut self) {
        self.return_after_goal = true;
    }

    pub fn set_queue_chain(&mut self, upcoming: Vec<String>) {
        self.queue_chain = upcoming.into();
        self.return_after_goal = !self.queue_chain.is_empty();
    }

    pub(super) fn has_queued_next(&self) -> bool {
        self.return_after_goal || !self.queue_chain.is_empty()
    }

    // 在实际取帧时判定，不能提前猜下一帧是否已过冷却。其他安全复核仍独立强制读取。
    pub(super) fn handoff_ocr_due(&self, now: Instant) -> bool {
        self.queue_return.as_ref().is_some_and(|state| !state.cooling_down(now))
    }

    // During handoff the finished scenario cannot send inputs or count another match.
    pub(super) fn review_queue_return(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> BotAction {
        let gap = self.input_gap_left(now);
        let Some(state) = &mut self.queue_return else { return BotAction::Nothing };
        state.pending_press = None;
        state.pending_handoff = None;
        self.last_page = PageKind::Unknown;
        self.last_screen_label = None;
        let is_chain = state.next_task.is_some();
        let timeout = if is_chain { Duration::from_secs(35) } else { Duration::from_secs(12) };
        let max_presses = if is_chain { 14 } else { 5 };
        // During a paused single-step, freeze timeout evaluation at `paused_at`.
        let effective_now = state.paused_at.map_or(now, |paused_at| paused_at.min(now));
        if effective_now.saturating_duration_since(state.start) >= timeout {
            let target = match state.target {
                HandoffTarget::MainMenu => "主菜单",
                HandoffTarget::MatchHubOrMainMenu => "比赛大厅或主菜单",
            };
            let presses = state.presses;
            self.queue_return = None;
            self.return_after_goal = false;
            self.queue_chain.clear();
            // Preserve `task_completed` for the outgoing task while clearing any
            // stale recoverable stop flag and marking the handoff faulted so
            // `poll_side_channels()` cannot re-arm QueueReturn or retry it.
            self.clear_recoverable_navigation_stop();
            self.session.faulted = true;
            self.session.stopped = true;
            self.session.failure_dump_requested = true;
            let last = if obs.mostly_black {
                "黑屏"
            } else if !obs.probes.has_pixels || obs.evidence_stale || !fresh {
                "未取得新识别结果"
            } else if obs.probes.loading_veto(true) {
                "加载中"
            } else {
                page.describe()
            };
            self.session.stop_note = Some(format!(
                "任务接力超时，{} 秒内未核实{target}（最后画面：{last}），已停止队列并保留当前游戏",
                timeout.as_secs()
            ));
            let labels: Vec<&str> = obs.popup_buttons.iter().map(|b| b.label.as_str()).collect();
            self.diag_logs.push(format!("[任务接力] 接力超时，已停止队列并保留当前游戏 · 目标={target} 最后页面={} 已按键={presses} 新识别={fresh} 过期={} 黑屏={} 按钮数={} 按钮={labels:?}",
                page.describe(), obs.evidence_stale, obs.mostly_black, obs.popup_buttons.len()));
            return BotAction::Nothing;
        }
        let wait = BotAction::Wait(300);
        if !fresh || obs.evidence_stale || !obs.probes.has_pixels || obs.mostly_black
            || !gap.is_zero() || self.match_active || obs.probes.pitch_like || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || obs.probes.loading_veto(true)
            || state.cooling_down(now)
        {
            state.target_seen = None;
            return wait;
        }
        // During handoff the outgoing scenario is inactive, but late receipts
        // still belong to it. Share its focus, freshness and spending guards.
        if self.session.paused || obs.yolo_timed_out {
            state.target_seen = None;
            return wait;
        }
        let sensitive = obs.contains_any(&["取消", "扣除", "支付", "花费", "签约", "抽取"])
            || crate::engine::popup_safety::navigation_spend_prompt(obs);
        let guarded = protected(obs);
        if state.presses < max_presses && !sensitive && !guarded {
            if let Some(action) = self.review_foreground_notice(obs, page, fresh) {
                if let Some(state) = self.queue_return.as_mut() {
                    state.target_seen = None;
                    if action.is_confirm() {
                        state.pending_press = Some((state.last, state.last_back));
                        state.presses += 1;
                        state.last = Some(now);
                        state.last_back = None;
                    }
                }
                return action;
            }
        }
        let Some(state) = &mut self.queue_return else { return wait };
        // Prioritize verified workshop subpages and semantic spending guards
        // before accepting a general `MainMenu`/`MatchHub` handoff target.
        let stud_exit = verified_stud_exit(obs);
        let league = state.completed_task.as_deref() == Some("intl");
        let settlement = (league && crate::screen_predicates::verified_league_postmatch_next(obs))
            || (matches!(state.completed_task.as_deref(), Some("intl" | "intlweekly" | "intlladder"))
                && crate::screen_predicates::focused_ratings_next(obs));
        if (settlement || (league && crate::screen_predicates::standings_candidate(obs)))
            && (!settlement || crate::screen_predicates::competing_footer(obs)
                || !dialog_review::safe_navigation_frame_with_verified_footer(obs, true))
        {
            state.target_seen = None;
            return wait;
        }
        let at_target = match state.target {
            HandoffTarget::MainMenu => page == PageKind::MainMenu,
            HandoffTarget::MatchHubOrMainMenu => {
                page == PageKind::MainMenu
                    || (page == PageKind::MatchHub
                        && crate::hub_tiles::is_real_match_hub(obs, true))
            }
        };
        if at_target && !settlement
            && stud_exit.is_none()
            && !sensitive
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && obs.popup_buttons.is_empty()
            && !DialogReview::has_next_footer(obs)
            && !obs.contains_any(&[
                "确认", "取消", "付款", "购买", "消耗", "删除",
                "使用GP", "使用金币", "执行训练课", "选择要使用的物品",
            ])
        {
            // Two different eligible pages in a transition are not a stable destination.
            if !state.target_seen.replace((page, now)).is_some_and(|(prior, at)| {
                prior == page && !frame_health::input_evidence_expired(at, now)
            }) {
                if self.defer_queue_handoff_commit {
                    state.pending_handoff = Some(PendingHandoff::FirstTargetSeen);
                }
                return wait;
            }
            let next_task = state.next_task.clone();
            let completed_task = state.completed_task.clone();
            if let Some(next_id) = next_task {
                if self.defer_queue_handoff_commit {
                    state.pending_handoff = Some(PendingHandoff::CommitChain {
                        page,
                        completed_task,
                        next_id,
                    });
                    return BotAction::Wait(400);
                }
                return if self.apply_queue_handoff_chain(page, completed_task, next_id) {
                    BotAction::Wait(400)
                } else {
                    BotAction::Nothing
                };
            }
            if self.defer_queue_handoff_commit {
                state.pending_handoff = Some(PendingHandoff::CommitLegacy { page });
                return BotAction::Nothing;
            }
            // Legacy `enable_queue_return()` path (no `next_task`): stop at verified MainMenu.
            self.apply_queue_handoff_legacy(page);
            return BotAction::Nothing;
        }
        state.target_seen = None;
        // The cold-start and queued handoff paths use the same verified
        // workshop departure contract. A live receipt cannot be skipped as a
        // generic navigation page. Existing foreground receipt review ran
        // above, preserving completed-task acknowledgement behavior.
        if let Some(intent) = stud_exit {
            if state.presses >= max_presses || obs.probes.loading_veto(true) {
                return wait;
            }
            if let StudExit::Back(_) = intent {
                if state.last_back == Some(page)
                    && state.last.is_some_and(|at|now.duration_since(at)<Duration::from_millis(1800)) {
                    return wait;
                }
                state.pending_press = Some((state.last, state.last_back));
                state.presses += 1;
                state.last=Some(now);
                state.last_back=Some(page);
                self.diag_logs.push("[任务接力] 已核实工坊返回控件，按 B 等待新画面".into());
                return BotAction::Back;
            }
            return wait;
        }

        let has_back = obs.words.iter().any(|w|
            w.text.trim() == "返回" && w.score >= 0.85 && crate::scenarios::cx(w) < 0.25
                && crate::scenarios::cy(w) > 0.84);
        let non_modal_buttons = obs.popup_buttons.iter()
            .all(|b| matches!(b.label.as_str(), "继续" | "前往比赛" | "进入" | "比赛计划"));
        let is_weekly_back = matches!(
            crate::scenarios::weekly::classify_weekly(obs),
            crate::scenarios::weekly::WkScreen::EventsList
                | crate::scenarios::weekly::WkScreen::EventHome
                | crate::scenarios::weekly::WkScreen::ChallengeList
                | crate::scenarios::weekly::WkScreen::TeamEffortHome
        );
        let is_ladder_back = matches!(
            crate::scenarios::ai_ladder::classify_ai_ladder(obs),
            crate::scenarios::ai_ladder::AlScreen::DivisionHome
                | crate::scenarios::ai_ladder::AlScreen::CategorySelect
        );
        let is_hub_or_league = page == PageKind::LeaguePage
            || (page == PageKind::MatchHub && state.target == HandoffTarget::MainMenu);
        // Workshop pages are handled exclusively by `verified_stud_exit(obs)` above.
        let safe_module_back = page != PageKind::MainMenu && !settlement
            && has_back
            && non_modal_buttons
            && !DialogReview::has_next_footer(obs)
            && (is_hub_or_league || is_weekly_back || is_ladder_back)
            && !obs.probes.pitch_like
            && !obs.contains_any(&[
                "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "使用物品", "使用的物品", "删除",
                "退出比赛", "换人", "重新开始", "使用GP", "重试",
                "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛", "放弃",
                "取消", "扣除", "花费", "签约", "抽取",
            ])
            && !obs.contains_any(&["合约"])
            && !obs.words.iter().any(|w| w.text.contains("兑换") && !w.text.contains("兑换积分"));
        if state.presses >= max_presses || (!safe_module_back && guarded) || sensitive {
            return wait;
        }
        let action = match obs.popup_buttons.as_slice() {
            [] if settlement => BotAction::Confirm,
            _ if matches!(page, PageKind::HasConfirm | PageKind::Unknown | PageKind::PointsPage)
                && (crate::post_match::verified_activity_center_reward(obs)
                    || crate::post_match::verified_campaign_progress(obs)) => BotAction::Confirm,
            [btn] if ordinary(btn) && matches!(btn.label.as_str(), "ok" | "确定" | "确认")
                && (0.40..=0.60).contains(&btn.center_x) && btn.luma >= 190
                && title(obs, btn).is_some() && label_score(obs, btn).is_some_and(|v| v >= 0.85)
                && matches!(page, PageKind::HasConfirm | PageKind::FullTime | PageKind::Unknown | PageKind::LeaguePage)
                => BotAction::Confirm,
            [] if matches!(page, PageKind::FullTime | PageKind::PointsPage | PageKind::HasConfirm | PageKind::Unknown)
                && DialogReview::has_next_footer(obs) => BotAction::Confirm,
            _ if safe_module_back => BotAction::Back,
            _ => return wait,
        };
        // Do not spend the handoff budget on a slow outgoing screen.
        // Different pages and successive reward notices keep the normal gap.
        if action == BotAction::Back && state.last_back == Some(page)
            && state.last.is_some_and(|at| now.duration_since(at) < Duration::from_millis(1800))
        {
            return wait;
        }
        state.pending_press = Some((state.last, state.last_back));
        state.last_back = (action == BotAction::Back).then_some(page);
        state.presses += 1;
        state.last = Some(now);
        self.diag_logs.push(format!("[任务接力] {} → {action:?}，等待页面变化", page.describe()));
        action
    }
}

#[cfg(test)]
mod loader_handoff_tests {
    use super::*;

    fn queued(completed: &str, next: &str) -> BotEngine {
        let mut e = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() {
            e.register(scenario);
        }
        assert!(e.set_active(completed));
        e.queue_return = Some(QueueReturn::for_chain(completed.into(), next.into()));
        e
    }

    fn word(text: &str, x: f32, y: f32) -> crate::Word {
        crate::Word { text: text.into(), x, y, w: 0.08, h: 0.04, score: 0.99 }
    }

    #[test]
    fn release_replay_verified_loader_blocks_queue_return_actions_without_spending_budget() {
        for (page, label, x, expected) in [
            (PageKind::LeaguePage, "返回", 0.08, BotAction::Back),
            (PageKind::FullTime, "下一步", 0.85, BotAction::Confirm),
        ] {
            let mut e = queued("intl", "intlstudtrain");
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.blue_advance_button = expected.is_confirm();
            o.replace_words(vec![word(label, x, 0.9)]);
            o.probes.corner_loading_verified = true;
            o.probes.corner_loading_spinner = true;
            let now = Instant::now();
            assert!(matches!(e.review_queue_return(&o, page, true, now), BotAction::Wait(_)));
            assert_eq!(e.queue_return.as_ref().unwrap().presses, 0);
            assert_eq!(e.active_scenario_id(), Some("intl"));
            // Weak corner hints must not override independently verified footer controls.
            o.probes.corner_loading_verified = false;
            assert_eq!(e.review_queue_return(&o, page, true, now + Duration::from_millis(350)), expected);
            assert_eq!(e.queue_return.as_ref().unwrap().presses, 1);
        }
    }

    #[test]
    fn release_replay_verified_loader_breaks_destination_confirmation_for_four_modules() {
        for next in ["intl", "intlweekly", "intlladder", "intlstudtrain"] {
            let completed = if next == "intl" { "intlstudtrain" } else { "intl" };
            let mut e = queued(completed, next);
            let mut main = Observation::default();
            main.probes.has_pixels = true;
            main.replace_words(vec![word("比赛", 0.15, 0.82), word("我的球队", 0.45, 0.82), word("合约", 0.65, 0.82)]);
            let now = Instant::now();
            assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, now), BotAction::Wait(_)));
            assert_eq!(e.queue_return.as_ref().unwrap().target_seen.map(|(page, _)| page), Some(PageKind::MainMenu));
            main.probes.corner_loading_verified = true;
            main.probes.corner_loading_spinner = true;
            assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, now + Duration::from_millis(350)), BotAction::Wait(_)));
            assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
            assert_eq!(e.active_scenario_id(), Some(completed));
            main.probes.corner_loading_verified = false;
            assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, now + Duration::from_millis(700)), BotAction::Wait(_)));
            assert_eq!(e.active_scenario_id(), Some(completed));
            assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, now + Duration::from_millis(1050)), BotAction::Wait(_)));
            assert_eq!(e.active_scenario_id(), Some(next));
            assert!(e.queue_return.is_none());
        }
    }

    #[test]
    fn release_replay_four_module_ordered_handoffs_reject_stale_or_sensitive_frames() {
        let ids = ["intl", "intlweekly", "intlladder", "intlstudtrain"];
        for completed in ids {
            for next in ids.into_iter().filter(|&id| id != completed) {
                let mut e = queued(completed, next);
                let now = Instant::now();
                let mut hub = Observation::default();
                hub.probes.has_pixels = true;
                hub.replace_words(vec![word("我的联赛", 0.25, 0.45), word("活动", 0.55, 0.45), word("返回", 0.08, 0.90)]);
                assert!(crate::hub_tiles::is_real_match_hub(&hub, true));
                let mut main = Observation::default();
                main.probes.has_pixels = true;
                main.replace_words(vec![word("比赛", 0.15, 0.82), word("我的球队", 0.45, 0.82), word("合约", 0.65, 0.82)]);
                // MatchHub cannot adopt a workshop task. Only normal Back is allowed.
                let (destination, frame, start) = if next == "intlstudtrain" {
                    assert_eq!(e.review_queue_return(&hub, PageKind::MatchHub, true, now), BotAction::Back);
                    assert_eq!(e.active_scenario_id(), Some(completed));
                    (PageKind::MainMenu, main, now + Duration::from_millis(1200))
                } else {
                    (PageKind::MatchHub, hub, now)
                };
                assert!(matches!(e.review_queue_return(&frame, destination, true, start), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen.map(|(page, _)| page), Some(destination));
                let mut sensitive = frame.clone();
                let mut words = frame.words.clone();
                words.push(word("取消", 0.52, 0.78));
                sensitive.replace_words(words);
                assert!(matches!(e.review_queue_return(&sensitive, destination, true, start + Duration::from_millis(350)), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
                assert_eq!(e.active_scenario_id(), Some(completed));
                assert!(matches!(e.review_queue_return(&frame, destination, true, start + Duration::from_millis(700)), BotAction::Wait(_)));
                let mut stale = frame.clone();
                stale.evidence_stale = true;
                assert!(matches!(e.review_queue_return(&stale, destination, true, start + Duration::from_millis(1050)), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
                assert_eq!(e.active_scenario_id(), Some(completed));
                assert!(matches!(e.review_queue_return(&frame, destination, false, start + Duration::from_millis(1400)), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
                assert!(matches!(e.review_queue_return(&frame, destination, true, start + Duration::from_millis(1750)), BotAction::Wait(_)));
                assert_eq!(e.active_scenario_id(), Some(completed));
                assert!(matches!(e.review_queue_return(&frame, destination, true, start + Duration::from_millis(2100)), BotAction::Wait(_)));
                assert_eq!(e.active_scenario_id(), Some(next));
                assert!(e.queue_return.is_none());
                let status = e.poll_side_channels();
                assert_eq!(status.handoff_switched.as_deref(), Some(next));
                assert_eq!(status.queue_task_completed.as_deref(), Some(completed));
            }
        }
    }

    #[test]
    fn release_replay_four_module_queue_handoff_real_frames() {
        use std::path::Path;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root = repo.join("tests/EfootballBot.Tests/TestData");
        let models = repo.join("src/EfootballBot/models");
        let observe = |rel: &str, cfg: &AppConfig, vision: &mut Vision| {
            let (bgra, w, h) = load_image_bgra(&root.join(rel)).unwrap();
            let f = Frame { bgra, w, h, stride: w * 4, dbg: rel.into() };
            let mut p = BotEngine::new(cfg.clone());
            p.observe(&f, vision).unwrap()
        };
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, dry_run: true, ..Default::default() };
            let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            let exit_chain = [
                ("stud/stud_31_item_select.png", PageKind::Unknown),
                ("stud/stud_29_skill_training.png", PageKind::Unknown),
                ("stud/stud_27_player_actions.png", PageKind::Unknown),
                ("stud/stud_26_player_detail.png", PageKind::Unknown),
                ("stud/stud_25_squad_after_filter.png", PageKind::Unknown),
                ("stud/stud_13_myteam_home.png", PageKind::Unknown),
            ];
            let observed_chain: Vec<_> = exit_chain.iter()
                .map(|(rel, page)| (rel, *page, observe(rel, &cfg, &mut vision)))
                .collect();
            let payment = observe("stud/stud_09_payment.png", &cfg, &mut vision);
            let main_menu = observe("stud/stud_12_main_menu_after.png", &cfg, &mut vision);
            let match_hub = observe("matchhub_user_1.png", &cfg, &mut vision);
            let league_home = observe("user_focus_go.png", &cfg, &mut vision);

            // Forward: workshop 6-layer real exit -> match modules, with mid-chain stale/ring/payment guards.
            for next in ["intl", "intlweekly", "intlladder"] {
                let mut e = queued("intlstudtrain", next);
                let mut t = Instant::now();
                for (name, page, obs) in &observed_chain {
                    let mut stale = obs.clone();
                    stale.evidence_stale = true;
                    assert!(matches!(e.review_queue_return(&stale, *page, true, t), BotAction::Wait(_)), "{tier:?} {next} stale {name}");
                    t += Duration::from_millis(350);
                    let mut ring = obs.clone();
                    ring.probes.corner_loading_spinner = true;
                    ring.probes.corner_loading_verified = true;
                    assert!(matches!(e.review_queue_return(&ring, *page, true, t), BotAction::Wait(_)), "{tier:?} {next} ring {name}");
                    t += Duration::from_millis(350);
                    let act = e.review_queue_return(obs, *page, true, t);
                    assert_eq!(act, BotAction::Back, "{tier:?} {next} exit {name}: {act:?}");
                    t += Duration::from_millis(1900);
                }
                // Live payment modal mid-handoff must never confirm or back out.
                let pay_act = e.review_queue_return(&payment, PageKind::PaymentConfirmDialog, true, t);
                assert!(!pay_act.is_confirm() && !pay_act.is_back(), "{tier:?} {next} payment: {pay_act:?}");
                t += Duration::from_millis(350);
                // Two fresh MainMenu frames switch cleanly to the next module.
                assert!(matches!(e.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen.map(|(page, _)| page), Some(PageKind::MainMenu));
                t += Duration::from_millis(350);
                let mut ring_menu = main_menu.clone();
                ring_menu.probes.corner_loading_spinner = true;
                ring_menu.probes.corner_loading_verified = true;
                assert!(matches!(e.review_queue_return(&ring_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
                assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
                t += Duration::from_millis(350);
                assert!(matches!(e.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
                t += Duration::from_millis(350);
                assert!(matches!(e.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
                assert_eq!(e.active_scenario_id(), Some(next), "{tier:?} switched to {next}");
            }

            // Reverse: league home -> match hub (must Back, not hand off) -> real main menu (2 frames) -> workshop.
            let mut e = queued("intl", "intlstudtrain");
            let mut t = Instant::now();
            assert_eq!(e.review_queue_return(&league_home, PageKind::LeaguePage, true, t), BotAction::Back);
            t += Duration::from_millis(1900);
            assert_eq!(e.review_queue_return(&match_hub, PageKind::MatchHub, true, t), BotAction::Back);
            assert_eq!(e.active_scenario_id(), Some("intl"));
            t += Duration::from_millis(1900);
            assert!(matches!(e.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
            t += Duration::from_millis(350);
            assert!(matches!(e.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
            assert_eq!(e.active_scenario_id(), Some("intlstudtrain"), "{tier:?} reverse switched to intlstudtrain");
        }
    }

    #[test]
    fn release_replay_queue_return_timeout_faults_and_never_reenters() {
        let mut e = queued("intl", "intlweekly");
        e.set_queue_chain(vec!["intlweekly".into()]);
        let mut safe_obs = Observation::default();
        safe_obs.probes.has_pixels = true;
        e.session.stopped = false;
        e.session.task_completed = true;
        e.mark_recoverable_navigation_stop(&safe_obs);
        e.queue_return.as_mut().unwrap().start = Instant::now() - Duration::from_secs(36);
        let obs = Observation::default();
        assert_eq!(
            e.review_queue_return(&obs, PageKind::Unknown, true, Instant::now()),
            BotAction::Nothing
        );
        assert!(e.session.stopped);
        assert!(e.session.faulted);
        assert!(e.session.task_completed, "outgoing task completion must be preserved on handoff timeout");
        assert!(!e.queue_navigation_stalled(), "handoff timeout must not be classified as recoverable stall");
        // Ensure the underlying recoverable flag itself was cleared, not merely masked by task_completed.
        e.session.task_completed = false;
        assert!(!e.queue_navigation_stalled(), "handoff timeout must clear stale recoverable_stop");
        e.session.task_completed = true;
        assert!(e.session.failure_dump_requested);
        assert!(e.queue_return.is_none());
        let out = e.poll_side_channels();
        assert!(out.stop_requested);
        assert!(e.queue_return.is_none(), "timeout must never re-arm QueueReturn");
        assert!(e.is_stopped());

        // Unregistered handoff target must also clear any stale recoverable_stop flag.
        let mut e2 = queued("intl", "unknown_task");
        e2.set_queue_chain(vec!["unknown_task".into()]);
        e2.mark_recoverable_navigation_stop(&safe_obs);
        assert!(!e2.apply_queue_handoff_chain(
            PageKind::MainMenu,
            Some("intl".into()),
            "unknown_task".into()
        ));
        assert!(e2.is_faulted());
        assert!(!e2.task_completed());
        assert!(!e2.queue_navigation_stalled(), "unregistered handoff target must clear stale recoverable_stop");
    }

    #[test]
    fn handoff_expired_target_requires_two_current_observations() {
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        for (from, to) in [("intl", "intlweekly"), ("intlweekly", "intlladder"),
            ("intlladder", "intlstudtrain"), ("intlstudbuy", "intl")] {
            let mut e = queued(from, to);
            let now = Instant::now();
            for secs in [0, 6] {
                e.review_queue_return(&main, PageKind::MainMenu, true, now + Duration::from_secs(secs));
                assert!(e.queue_return.is_some(), "expired evidence switched {from} to {to}");
            }
            e.review_queue_return(&main, PageKind::MainMenu, true, now + Duration::from_millis(6350));
            assert_eq!(e.active_scenario_id(), Some(to));
        }
    }

    #[test]
    fn handoff_fault_keeps_evidence_after_outgoing_goal() {
        let mut e = queued("intl", "intlweekly");
        e.session.task_completed = true;
        assert!(!e.needs_failure_evidence_on_stop());
        e.review_queue_return(&Observation::default(), PageKind::Unknown, true,
            Instant::now() + Duration::from_secs(36));
        assert!(e.is_faulted() && e.task_completed());
        assert!(e.needs_failure_evidence_on_stop());
        assert!(e.stop_note().unwrap().contains("35 秒内未核实比赛大厅或主菜单（最后画面：未取得新识别结果）"));
        let logs = e.poll_side_channels().logs;
        assert!(logs.iter().any(|s| s.starts_with("[任务接力] 接力超时")));
        assert!(!logs.iter().any(|s| s.contains("重新定位")));
    }

    #[test]
    fn queue_return_pause_shifts_deadline_and_clears_target_seen() {
        let mut e = queued("intl", "intlstudtrain");
        let now = Instant::now();
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, now), BotAction::Wait(_)));
        assert_eq!(e.queue_return.as_ref().unwrap().target_seen.map(|(page, _)| page), Some(PageKind::MainMenu));
        e.set_paused(true);
        // Simulate 40s pause elapsed by backdating start and paused_at.
        if let Some(state) = e.queue_return.as_mut() {
            state.start = now - Duration::from_secs(40);
            state.paused_at = Some(now - Duration::from_secs(40));
        }
        e.set_paused(false);
        assert_eq!(e.queue_return.as_ref().unwrap().target_seen, None);
        assert!(!e.is_stopped());
        let resume_at = Instant::now();
        // First fresh MainMenu frame after resume must only re-arm target_seen, not time out or switch.
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, resume_at), BotAction::Wait(_)));
        assert!(!e.is_stopped(), "paused time must not trigger QueueReturn timeout");
        assert_eq!(e.active_scenario_id(), Some("intl"));
        assert_eq!(e.queue_return.as_ref().unwrap().target_seen.map(|(page, _)| page), Some(PageKind::MainMenu));
    }

    #[test]
    fn queue_return_unsubmitted_press_rolls_back_budget() {
        let mut e = queued("intl", "intlweekly");
        let now = Instant::now();
        let mut league = Observation::default();
        league.probes.has_pixels = true;
        league.replace_words(vec![word("返回", 0.08, 0.90)]);
        assert_eq!(e.review_queue_return(&league, PageKind::LeaguePage, true, now), BotAction::Back);
        assert_eq!(e.queue_return.as_ref().unwrap().presses, 1);
        assert!(e.has_pending_queue_return_press());
        e.finish_queue_return_press(false);
        let state = e.queue_return.as_ref().unwrap();
        assert_eq!(state.presses, 0);
        assert!(state.last.is_none());
        assert!(state.last_back.is_none());
    }

    #[test]
    fn queue_return_single_step_after_long_pause_does_not_timeout() {
        let mut e = queued("intl", "intlstudtrain");
        e.set_paused(true);
        let paused_at = Instant::now() - Duration::from_secs(40);
        if let Some(state) = e.queue_return.as_mut() {
            state.start = paused_at - Duration::from_secs(5);
            state.paused_at = Some(paused_at);
        }
        e.request_step();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        let act = e.review_queue_return(&obs, PageKind::Unknown, true, Instant::now());
        assert!(matches!(act, BotAction::Wait(_)), "single step after long pause must not time out: {act:?}");
        assert!(!e.is_stopped());
        assert!(e.queue_return.is_some());
    }

    #[test]
    fn release_replay_queue_handoff_requires_valid_window_identity() {
        use std::path::Path;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

        struct SeqSource {
            frame: Frame,
            valid_seq: Vec<bool>,
            idx: Arc<AtomicUsize>,
            checks: Arc<AtomicUsize>,
        }
        impl Capturer for SeqSource {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
                Ok(Some(Frame {
                    bgra: self.frame.bgra.clone(),
                    w: self.frame.w,
                    h: self.frame.h,
                    stride: self.frame.stride,
                    dbg: self.frame.dbg.clone(),
                }))
            }
            fn input_target_valid(&self) -> bool {
                self.checks.fetch_add(1, Ordering::SeqCst);
                let i = self.idx.load(Ordering::SeqCst).min(self.valid_seq.len() - 1);
                self.valid_seq[i]
            }
            fn backend_name(&self) -> &'static str { "test" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        struct DummyPad;
        impl v2_input::PadSink for DummyPad {
            fn publish(&mut self, _: &v2_input::PadState) {}
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (bgra, w, h) = load_image_bgra(
            &repo.join("tests/EfootballBot.Tests/TestData/stud/stud_12_main_menu_after.png")
        ).unwrap();
        let frame = Frame { bgra, w, h, stride: w * 4, dbg: "main".into() };
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"), Ep::Cpu,
            VisionOptions { tier: OcrModelTier::Tiny, ..Default::default() },
        ).unwrap();

        // Case [true, false]: second frame loses window identity -> handoff must NOT commit.
        let mut e = queued("intl", "intlstudtrain");
        e.set_queue_chain(vec!["intlstudtrain".into()]);
        let idx = Arc::new(AtomicUsize::new(0));
        let checks = Arc::new(AtomicUsize::new(0));
        let mut src = SeqSource {
            frame: Frame { bgra: frame.bgra.clone(), w: frame.w, h: frame.h, stride: frame.stride, dbg: frame.dbg.clone() },
            valid_seq: vec![true, false],
            idx: Arc::clone(&idx),
            checks: Arc::clone(&checks),
        };
        let mut pad = DummyPad;
        let a1 = e.run_step(&mut src, &mut vision, &mut pad).unwrap();
        assert!(matches!(a1, BotAction::Wait(_)));
        idx.store(1, Ordering::SeqCst);
        let a2 = e.run_step(&mut src, &mut vision, &mut pad).unwrap();
        assert_eq!(a2, BotAction::Nothing);
        assert_eq!(e.active_scenario_id(), Some("intl"), "must not switch scenario on invalid window");
        assert!(e.queue_return.is_some());
        let out = e.poll_side_channels();
        assert_eq!(out.handoff_switched, None);
        assert_eq!(out.queue_task_completed, None);
        assert_eq!(checks.load(Ordering::SeqCst), 2);

        // Case [false, true, true]: invalid frame 1 rolls back target_seen, requiring 2 valid frames after.
        let mut e2 = queued("intl", "intlstudtrain");
        e2.set_queue_chain(vec!["intlstudtrain".into()]);
        let idx2 = Arc::new(AtomicUsize::new(0));
        let checks2 = Arc::new(AtomicUsize::new(0));
        let mut src2 = SeqSource { frame, valid_seq: vec![false, true, true], idx: Arc::clone(&idx2), checks: Arc::clone(&checks2) };
        let b1 = e2.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        assert_eq!(b1, BotAction::Nothing);
        assert_eq!(e2.queue_return.as_ref().unwrap().target_seen, None);
        idx2.store(1, Ordering::SeqCst);
        let b2 = e2.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        assert!(matches!(b2, BotAction::Wait(_)));
        assert_eq!(e2.active_scenario_id(), Some("intl"), "first valid frame after rejection must not switch");
        idx2.store(2, Ordering::SeqCst);
        let _b3 = e2.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        assert_eq!(e2.active_scenario_id(), Some("intlstudtrain"));
        let out2 = e2.poll_side_channels();
        assert_eq!(out2.handoff_switched.as_deref(), Some("intlstudtrain"));
        assert_eq!(out2.queue_task_completed.as_deref(), Some("intl"));

        // 同一主菜单在接力按键冷却内不必逐帧强制 OCR，冷却后仍须两次真实读取。
        let mut cool = queued("intl", "intlstudtrain");
        cool.cfg.timing.ocr_interval_ms = 5000;
        cool.queue_return.as_mut().unwrap().last = Some(Instant::now());
        cool.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        let initial = cool.last_ocr_at.unwrap();
        let mut reads = 0;
        for _ in 0..3 {
            cool.queue_return.as_mut().unwrap().last = Some(Instant::now());
            let before = cool.last_ocr_at;
            let action = cool.run_step(&mut src2, &mut vision, &mut pad).unwrap();
            assert!(matches!(action, BotAction::Wait(_)));
            reads += usize::from(before != cool.last_ocr_at);
        }
        assert_eq!(reads, 0, "redundant OCR during submission cooldown");
        assert_eq!(cool.last_ocr_at, Some(initial));
        cool.queue_return.as_mut().unwrap().last = Some(Instant::now() - Duration::from_secs(1));
        cool.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        assert_eq!(cool.active_scenario_id(), Some("intl"));
        let first = cool.last_ocr_at.unwrap();
        assert!(first > initial);
        cool.run_step(&mut src2, &mut vision, &mut pad).unwrap();
        assert_eq!(cool.active_scenario_id(), Some("intlstudtrain"));
    }

    #[test]
    fn release_replay_queue_handoff_rejects_contract_subpage_and_sensitive_main_menu() {
        use std::path::Path;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root = repo.join("tests/EfootballBot.Tests/TestData");
        let models = repo.join("src/EfootballBot/models");
        let observe = |rel: &str, cfg: &AppConfig, vision: &mut Vision| {
            let (bgra, w, h) = load_image_bgra(&root.join(rel)).unwrap();
            let f = Frame { bgra, w, h, stride: w * 4, dbg: rel.into() };
            let mut p = BotEngine::new(cfg.clone());
            p.observe(&f, vision).unwrap()
        };
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, dry_run: true, ..Default::default() };
            let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            let contract_sub = observe("stud/stud_05_contract_normal_list.png", &cfg, &mut vision);
            let main_menu = observe("stud/stud_12_main_menu_after.png", &cfg, &mut vision);

            let mut e = queued("intlstudbuy", "intl");
            let t = Instant::now();
            let act1 = e.review_queue_return(&contract_sub, PageKind::MainMenu, true, t);
            assert_eq!(act1, BotAction::Back, "{tier:?} contract subpage must Back, got {act1:?}");
            assert_eq!(e.active_scenario_id(), Some("intlstudbuy"));
            let act2 = e.review_queue_return(&contract_sub, PageKind::MainMenu, true, t + Duration::from_millis(1900));
            assert_eq!(act2, BotAction::Back, "{tier:?} contract subpage must not hand off on frame 2: {act2:?}");
            assert_eq!(e.active_scenario_id(), Some("intlstudbuy"));

            // Clean main menu still hands off cleanly in 2 frames.
            let mut clean = queued("intlstudbuy", "intl");
            assert!(matches!(clean.review_queue_return(&main_menu, PageKind::MainMenu, true, t), BotAction::Wait(_)));
            assert!(matches!(clean.review_queue_return(&main_menu, PageKind::MainMenu, true, t + Duration::from_millis(350)), BotAction::Wait(_)));
            assert_eq!(clean.active_scenario_id(), Some("intl"), "{tier:?} clean main menu hands off");

            // Sensitive text overlays on MainMenu must block handoff across both frames.
            for needle in ["支付", "花费", "签约", "抽取", "扣除", "使用GP", "执行训练课", "付款", "购买", "取消", "是否要消耗"] {
                let mut sens = main_menu.clone();
                let mut words = sens.words.clone();
                words.push(crate::Word { text: needle.into(), x: 0.44, y: 0.42, w: 0.12, h: 0.04, score: 0.99 });
                sens.replace_words(words);
                let mut se = queued("intl", "intlstudtrain");
                let _ = se.review_queue_return(&sens, PageKind::MainMenu, true, t);
                let _ = se.review_queue_return(&sens, PageKind::MainMenu, true, t + Duration::from_millis(350));
                assert_eq!(se.active_scenario_id(), Some("intl"), "{tier:?} sensitive '{needle}' must block handoff");
            }
        }
    }
}
