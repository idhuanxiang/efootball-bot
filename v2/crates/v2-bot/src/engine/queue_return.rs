//! Bounded handoff to the next queued task after a verified goal. The completed
//! scenario cannot consume inputs during this phase.
use super::*;
use super::dialog_review::{DialogReview, label_score, ordinary, protected, title};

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

pub(super) struct QueueReturn {
    start: Instant,
    last: Option<Instant>,
    presses: u8,
    target_seen: Option<PageKind>,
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
            presses: 0,
            target_seen: None,
            target: HandoffTarget::MainMenu,
            completed_task: None,
            next_task: None,
            last_back: None,
        }
    }
}

impl QueueReturn {
    pub(super) fn for_chain(completed_task: String, next_task: String) -> Self {
        let target = handoff_target_for(Some(&next_task));
        Self {
            start: Instant::now(),
            last: None,
            presses: 0,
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

    // During handoff the finished scenario cannot send inputs or count another match.
    pub(super) fn review_queue_return(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> BotAction {
        let gap = self.input_gap_left(now);
        let Some(state) = &mut self.queue_return else { return BotAction::Nothing };
        self.last_page = PageKind::Unknown;
        self.last_screen_label = None;
        let is_chain = state.next_task.is_some();
        let timeout = if is_chain { Duration::from_secs(35) } else { Duration::from_secs(12) };
        let max_presses = if is_chain { 14 } else { 5 };
        if now.duration_since(state.start) >= timeout {
            let target = state.target;
            let presses = state.presses;
            self.queue_return = None;
            self.session.stopped = true;
            self.session.failure_dump_requested = true;
            let labels: Vec<&str> = obs.popup_buttons.iter().map(|b| b.label.as_str()).collect();
            self.diag_logs.push(format!("[任务接力] 未核实交接入口，保留当前游戏并重新定位 · 目标={target:?} 最后页面={} 已按键={presses} 新识别={fresh} 过期={} 黑屏={} 按钮数={} 按钮={labels:?}",
                page.describe(), obs.evidence_stale, obs.mostly_black, obs.popup_buttons.len()));
            return BotAction::Nothing;
        }
        self.wait_watch.force_read = true;
        let wait = BotAction::Wait(300);
        if !fresh || obs.evidence_stale || !obs.probes.has_pixels || obs.mostly_black
            || !gap.is_zero() || self.match_active || obs.probes.pitch_like || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || state.last.is_some_and(|at| now.duration_since(at) < Duration::from_millis(950))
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
        let sensitive = obs.contains_any(&["取消", "扣除", "支付", "花费", "签约", "抽取"]);
        let guarded = protected(obs);
        if state.presses < max_presses && !sensitive && !guarded {
            if let Some(action) = self.review_foreground_notice(obs, page, fresh) {
                if let Some(state) = self.queue_return.as_mut() {
                    state.target_seen = None;
                    if action.is_confirm() {
                        state.presses += 1;
                        state.last = Some(now);
                        state.last_back = None;
                    }
                }
                return action;
            }
        }
        let Some(state) = &mut self.queue_return else { return wait };
        let at_target = match state.target {
            HandoffTarget::MainMenu => page == PageKind::MainMenu,
            HandoffTarget::MatchHubOrMainMenu => {
                page == PageKind::MainMenu
                    || (page == PageKind::MatchHub
                        && crate::hub_tiles::is_real_match_hub(obs, true))
            }
        };
        if at_target
            && obs.popup_buttons.is_empty()
            && !DialogReview::has_next_footer(obs)
            && !obs.contains_any(&["确认", "取消", "付款", "购买", "消耗", "删除"])
        {
            // Two different eligible pages in a transition are not a stable destination.
            if state.target_seen.replace(page) != Some(page) {
                return wait;
            }
            let next_task = state.next_task.clone();
            let completed_task = state.completed_task.clone();
            if let Some(next_id) = next_task {
                let hub_name = if page == PageKind::MatchHub { "比赛大厅" } else { "主菜单" };
                self.queue_return = None;
                if self.queue_chain.front().map(String::as_str) == Some(next_id.as_str()) {
                    self.queue_chain.pop_front();
                }
                if self.set_active(&next_id) {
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
                    return BotAction::Wait(400);
                }
                self.session.task_completed = false;
                self.return_after_goal = false;
                self.queue_chain.clear();
                self.stop_for_fault(format!("任务接力目标 {next_id} 未注册，已停止队列"));
                self.diag_logs.push(format!("[任务接力] 下一项 {next_id} 未注册，停止队列"));
                return BotAction::Nothing;
            }
            // Legacy `enable_queue_return()` path (no `next_task`): stop at verified MainMenu.
            self.queue_return = None;
            self.last_page = page;
            self.last_screen_label = None;
            self.session.stopped = true;
            self.diag_logs.push("[任务接力] 已核实主菜单，复用游戏窗口".into());
            return BotAction::Nothing;
        }
        state.target_seen = None;
        let has_back = obs.words.iter().any(|w|
            w.text.trim() == "返回" && w.score >= 0.85 && crate::scenarios::cx(w) < 0.25
                && crate::scenarios::cy(w) > 0.84);
        let non_modal_buttons = obs.popup_buttons.iter()
            .all(|b| matches!(b.label.as_str(), "继续" | "前往比赛" | "进入" | "比赛计划"));
        let stud_screen = crate::scenarios::stud::classify_training_stud(obs);
        let is_stud_back = matches!(
            stud_screen,
            crate::scenarios::stud::StudScreen::ContractHome
                | crate::scenarios::stud::StudScreen::ContractPlayerList
                | crate::scenarios::stud::StudScreen::MyTeamHome
                | crate::scenarios::stud::StudScreen::SquadList
                | crate::scenarios::stud::StudScreen::TrainingPlayerDetail
                | crate::scenarios::stud::StudScreen::PlayerActions
        );
        let is_stud_contract = matches!(
            stud_screen,
            crate::scenarios::stud::StudScreen::ContractHome
                | crate::scenarios::stud::StudScreen::ContractPlayerList
        );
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
        let safe_module_back = page != PageKind::MainMenu
            && has_back
            && non_modal_buttons
            && !DialogReview::has_next_footer(obs)
            && (is_hub_or_league || is_stud_back || is_weekly_back || is_ladder_back)
            && !obs.probes.pitch_like
            && !obs.contains_any(&[
                "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "使用物品", "使用的物品", "删除",
                "退出比赛", "换人", "重新开始", "使用GP", "重试",
                "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛", "放弃",
                "取消", "扣除", "花费", "签约", "抽取",
            ])
            && (is_stud_contract || !obs.contains_any(&["合约"]))
            && !obs.words.iter().any(|w| w.text.contains("兑换") && !w.text.contains("兑换积分"));
        if state.presses >= max_presses || (!safe_module_back && guarded) || sensitive {
            return wait;
        }
        let action = match obs.popup_buttons.as_slice() {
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
        state.last_back = (action == BotAction::Back).then_some(page);
        state.presses += 1;
        state.last = Some(now);
        self.diag_logs.push(format!("[任务接力] {} → {action:?}，等待页面变化", page.describe()));
        action
    }
}
