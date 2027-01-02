//! A failed login can enter local controller selection. Track actual presses
//! across page changes, independent of the ordinary single-page stall timer.
use super::*;
use crate::probes::LoginButtonFocus;

#[derive(Default)]
pub(super) struct LoginRecovery {
    attempts: u8,
    moves: u8,
    returns: u8,
    awaiting_return: bool,
}

impl LoginRecovery {
    pub(super) fn submitted(&mut self, action: &BotAction) {
        match action.inner() {
            BotAction::Confirm => {
                self.attempts = self.attempts.saturating_add(1);
                self.moves = 0;
            }
            BotAction::Back => self.awaiting_return = true,
            BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadRight => {
                self.moves = self.moves.saturating_add(1);
            }
            _ => {}
        }
    }
}

impl BotEngine {
    pub(super) fn review_login_recovery(
        &mut self, obs: &Observation, page: PageKind, fresh: bool,
    ) -> Option<BotAction> {
        if self.match_active && page == PageKind::InMatch && fresh && !obs.evidence_stale
            && crate::match_brain::has_live_match_hud(obs)
        {
            self.login_recovery = LoginRecovery::default();
        }
        if self.collection_guard || self.match_active
            || !matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"))
        { return None; }
        let login = page == PageKind::NotLoggedIn;
        let controller = self.login_recovery.attempts > 0 && obs.contains_joined("添加控制器")
            && obs.contains_any(&["主场", "客场"]);
        let current = fresh && !obs.evidence_stale && obs.probes.has_pixels && !obs.mostly_black
            && !obs.yolo_timed_out && !obs.probes.loading_veto(true);
        if !login && !controller {
            if current && (self.login_recovery.attempts > 0 || self.login_recovery.moves > 0)
                && (crate::hub_tiles::is_real_match_hub(obs, page == PageKind::MatchHub)
                || (page == PageKind::MainMenu && obs.contains_any(&["合约", "我的球队"])
                    && !obs.contains_any(&["未登录", "退出游戏", "友谊赛"])))
            {
                self.login_recovery = LoginRecovery::default();
            }
            return None;
        }
        self.match_brain.clear_sequence();
        self.wait_watch.force_read = true;
        self.diagnostic_reason("login_recovery", "复核当前登录焦点或控制器返回入口。");
        if !current || login == controller || obs.probes.unlabelled_popup_button
            || obs.probes.dialog_panel_on_black || !obs.popup_buttons.is_empty()
            || dialog_review::protected(obs) || popup_safety::sensitive_reason(obs).is_some()
            || obs.contains_any(&["取消", "是否", "确认退出"])
            || outage_watch::OutageWatch::classify(page, obs).is_some()
        { return Some(BotAction::Wait(350)); }

        let state = &mut self.login_recovery;
        if controller {
            return Some(if !state.awaiting_return && obs.contains_joined("返回") {
                BotAction::Back.with_wait(1800)
            } else { BotAction::Wait(350) });
        }
        if state.awaiting_return {
            state.awaiting_return = false;
            state.returns += 1;
        }
        if state.returns >= 3 || state.attempts >= 6
            || (state.moves >= 6 && obs.probes.not_logged_in_focus != LoginButtonFocus::Login)
        {
            let reason = if state.returns >= 3 {
                "登录后连续三次从控制器选择返回未登录页，请检查登录状态。"
            } else {
                "多次尝试后仍未能核实登录进展，请检查游戏登录页面。"
            };
            self.stop_for_fault(reason.into());
            return Some(BotAction::Nothing);
        }
        // A direction key only requests a new observation. Never enqueue A.
        Some(match obs.probes.not_logged_in_focus {
            LoginButtonFocus::Login if obs.contains_any(&["未登录", "登录游戏"]) => {
                BotAction::Confirm.with_wait(3500)
            }
            LoginButtonFocus::Login => BotAction::Wait(350),
            LoginButtonFocus::ExitGame => BotAction::DpadUp,
            LoginButtonFocus::None if state.moves.is_multiple_of(2) => BotAction::DpadDown,
            LoginButtonFocus::None => BotAction::DpadRight,
        })
    }
}
