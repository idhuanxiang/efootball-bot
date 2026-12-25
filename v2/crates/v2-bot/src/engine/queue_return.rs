//! Bounded return to the main menu after a verified goal. The completed
//! scenario cannot consume inputs during this phase.
use super::*;
use super::dialog_review::{DialogReview, label_score, ordinary, protected, title};

pub(super) struct QueueReturn {
    start: Instant,
    last: Option<Instant>,
    presses: u8,
    home_seen: bool,
}

impl Default for QueueReturn {
    fn default() -> Self {
        Self { start: Instant::now(), last: None, presses: 0, home_seen: false }
    }
}

impl BotEngine {
    pub fn enable_queue_return(&mut self) {
        self.return_after_goal = true;
    }

    // During handoff the finished scenario cannot send inputs or count another match.
    pub(super) fn review_queue_return(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> BotAction {
        let gap = self.input_gap_left(now);
        let Some(state) = &mut self.queue_return else { return BotAction::Nothing };
        self.last_page = PageKind::Unknown;
        self.last_screen_label = None;
        if now.duration_since(state.start) >= Duration::from_secs(12) {
            self.session.stopped = true;
            self.session.failure_dump_requested = true;
            self.diag_logs.push(format!("[任务接力] 未核实主菜单，改用重启定位 · 最后页面={page:?} 已按键={} 新识别={fresh} 过期={} 黑屏={} 按钮数={}",
                state.presses, obs.evidence_stale, obs.mostly_black, obs.popup_buttons.len()));
            return BotAction::Nothing;
        }
        self.wait_watch.force_read = true;
        let wait = BotAction::Wait(300);
        if !fresh || obs.evidence_stale || !obs.probes.has_pixels || obs.mostly_black
            || !gap.is_zero() || self.match_active || obs.probes.pitch_like || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || state.last.is_some_and(|at| now.duration_since(at) < Duration::from_millis(950))
        {
            state.home_seen = false;
            return wait;
        }
        if page == PageKind::MainMenu && obs.popup_buttons.is_empty() && !DialogReview::has_next_footer(obs)
            && !obs.contains_any(&["确认", "取消", "付款", "购买", "消耗", "删除"])
        {
            if !state.home_seen {
                state.home_seen = true;
                return wait;
            }
            self.last_page = page;
            self.last_screen_label = None;
            self.session.stopped = true;
            self.diag_logs.push("[任务接力] 已核实主菜单，复用游戏窗口".into());
            return BotAction::Nothing;
        }
        state.home_seen = false;
        let league_home_safe_back = page == PageKind::LeaguePage
            && obs.popup_buttons.is_empty()
            && !DialogReview::has_next_footer(obs)
            && !obs.contains_any(&[
                "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "使用物品", "使用的物品", "删除",
                "退出比赛", "换人", "合约", "重新开始", "使用GP", "重试",
                "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛", "放弃",
            ])
            && !obs.words.iter().any(|w| w.text.contains("兑换") && !w.text.contains("兑换积分"))
            && !obs.probes.pitch_like;
        if state.presses >= 5 || (!league_home_safe_back && protected(obs)) || obs.contains_any(&["取消", "扣除", "支付", "花费", "签约", "抽取"]) {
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
            [] if matches!(page, PageKind::FullTime | PageKind::PointsPage | PageKind::HasConfirm)
                && DialogReview::has_next_footer(obs) => BotAction::Confirm,
            [] if matches!(page, PageKind::MatchHub | PageKind::LeaguePage)
                && !DialogReview::has_next_footer(obs) && obs.words.iter().any(|w|
                    w.text.trim() == "返回" && w.score >= 0.85 && crate::scenarios::cx(w) < 0.25
                    && crate::scenarios::cy(w) > 0.84) => BotAction::Back,
            [] if matches!(
                crate::scenarios::stud::classify_training_stud(obs),
                crate::scenarios::stud::StudScreen::ContractHome
                    | crate::scenarios::stud::StudScreen::ContractPlayerList
                    | crate::scenarios::stud::StudScreen::MyTeamHome
                    | crate::scenarios::stud::StudScreen::SquadList
                    | crate::scenarios::stud::StudScreen::TrainingPlayerDetail
                    | crate::scenarios::stud::StudScreen::PlayerActions
            ) && obs.words.iter().any(|w|
                w.text.trim() == "返回" && w.score >= 0.85 && crate::scenarios::cx(w) < 0.25
                && crate::scenarios::cy(w) > 0.84) => BotAction::Back,
            [] if page != PageKind::MainMenu && !DialogReview::has_next_footer(obs) && (
                matches!(
                    crate::scenarios::weekly::classify_weekly(obs),
                    crate::scenarios::weekly::WkScreen::EventsList
                        | crate::scenarios::weekly::WkScreen::EventHome
                        | crate::scenarios::weekly::WkScreen::ChallengeList
                        | crate::scenarios::weekly::WkScreen::TeamEffortHome
                ) || matches!(
                    crate::scenarios::ai_ladder::classify_ai_ladder(obs),
                    crate::scenarios::ai_ladder::AlScreen::DivisionHome
                        | crate::scenarios::ai_ladder::AlScreen::CategorySelect
                )
            ) && obs.words.iter().any(|w|
                w.text.trim() == "返回" && w.score >= 0.85 && crate::scenarios::cx(w) < 0.25
                && crate::scenarios::cy(w) > 0.84) => BotAction::Back,
            _ => return wait,
        };
        state.presses += 1;
        state.last = Some(now);
        self.diag_logs.push(format!("[任务接力] {page:?} → {action:?}，等待页面变化"));
        action
    }
}
