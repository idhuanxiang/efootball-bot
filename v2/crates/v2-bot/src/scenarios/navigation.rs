use super::MenuScreen;
use crate::{BotAction, Observation};
use std::collections::VecDeque;

/// 待发动作队列：C# 一轮里连发的方向键序列在这里排队，
/// `step` 每节拍发一个（见模块文档）。
#[derive(Debug, Default)]
pub(crate) struct Seq {
    q: VecDeque<BotAction>,
    verify_launch: bool,
    main_menu_lowered: bool,
    main_menu_confirm_queued: bool,
    main_menu_wait_frames: u8,
}

impl Seq {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Movement never commits a launch. Recheck the destination on the next capture.
    pub(super) fn align_launch(&mut self, left: usize, up: usize) -> BotAction {
        debug_assert!(self.q.is_empty() && left + up > 0);
        self.push_n(BotAction::DpadLeft, left);
        self.push_n(BotAction::DpadUp, up);
        self.verify_launch = true;
        self.next().unwrap_or(BotAction::Nothing)
    }

    // A positive pixel hint can cancel remaining moves, never authorize a key.
    pub(super) fn reached_launch(&mut self, obs: &Observation) -> bool {
        if self.verify_launch && !self.q.is_empty() && obs.probes.has_pixels
            && Self::current_menu(obs)
            && (obs.probes.league_go_match_focused || obs.probes.league_season_end_focused) {
            self.q.clear();
            return true;
        }
        false
    }

    pub(super) fn wants_launch_ocr(&self) -> bool {
        self.verify_launch && self.q.is_empty()
    }

    pub(super) fn finish_launch(&mut self, obs: &Observation, target: impl FnOnce() -> bool) -> Option<BotAction> {
        if !self.wants_launch_ocr() {
            return None;
        }
        self.verify_launch = false;
        Some(if Self::current_menu(obs) && target() {
            BotAction::Confirm
        } else {
            BotAction::Wait(350)
        })
    }

    pub(super) fn current_menu(obs: &Observation) -> bool {
        !obs.evidence_stale && !obs.mostly_black && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button && !obs.probes.pitch_like
    }

    pub(crate) fn push(&mut self, a: BotAction) {
        self.q.push_back(a);
    }

    /// 同一个动作连发 `n` 次（对应 C# `DpadRepeat`）。
    pub(crate) fn push_n(&mut self, a: BotAction, n: usize) {
        for _ in 0..n {
            self.q.push_back(a.clone());
        }
    }

    /// 对应 C# EnterMatchFromMainMenuAsync：下×4，观察底部，再归左与定位。
    pub(crate) fn enter_match_from_main_menu(&mut self, obs: &Observation) -> BotAction {
        self.enter_main_menu_tile(obs, "比赛", 0, 3000)
    }

    /// C# EnterMainMenuTileAsync：下移完成后的新帧定位，之后固定本次偏移。
    pub(crate) fn enter_main_menu_tile(
        &mut self, obs: &Observation, target: &str, fallback: usize, settle_ms: u64,
    ) -> BotAction {
        if self.main_menu_lowered {
            self.main_menu_lowered = false;
            let offset = crate::hub_tiles::main_menu_tile_offset(obs, target).unwrap_or(fallback);
            self.push_n(BotAction::DpadLeft, 6);
            self.push_n(BotAction::DpadRight, offset);
            self.main_menu_confirm_queued = target == "比赛";
            self.push(BotAction::Confirm.with_wait(settle_ms));
        } else {
            self.main_menu_lowered = true;
            self.push_n(BotAction::DpadDown, 4);
        }
        self.next().unwrap_or(BotAction::Nothing)
    }

    pub(crate) fn reset_main_menu_on_exit(&mut self, screen: MenuScreen) {
        if !matches!(screen, MenuScreen::MainMenu | MenuScreen::Unknown) {
            self.clear_main_menu_position();
            self.main_menu_wait_frames = 0;
        }
    }

    pub(super) fn wants_main_menu_ocr(&self) -> bool {
        self.q.is_empty() && (self.main_menu_lowered || self.main_menu_wait_frames > 0)
    }

    pub(super) fn wait_for_match_hub(&mut self) -> Option<BotAction> {
        if self.main_menu_wait_frames == 0 {
            return None;
        }
        self.main_menu_wait_frames -= 1;
        Some(BotAction::Wait(500))
    }

    pub(crate) fn main_menu_lowered(&self) -> bool {
        self.main_menu_lowered
    }

    pub(crate) fn clear_main_menu_position(&mut self) {
        self.main_menu_lowered = false;
    }

    pub(crate) fn dismiss_startup_overlay(&mut self, obs: &Observation) -> Option<BotAction> {
        let action = if crate::match_brain::is_login_reward_overlay(obs) {
            BotAction::Confirm.with_wait(2000)
        } else if obs.contains_joined("添加控制器")
            && (obs.contains_joined("主场") || obs.contains_joined("客场"))
        {
            BotAction::Back.with_wait(1800)
        } else {
            return None;
        };
        self.clear();
        Some(action)
    }

    /// Await current-frame destination evidence after confirming a match-hub tile.
    /// An acknowledged destination or a settled hub releases the scenario to replan.
    pub(super) fn verify_hub_entry(
        obs: &Observation,
        rounds: &mut u8,
        at_hub: bool,
        destination: bool,
        wrong_page: bool,
    ) -> Option<BotAction> {
        if obs.evidence_stale {
            return Some(BotAction::Wait(500));
        }
        if at_hub && *rounds < 2 {
            *rounds += 1;
            return Some(BotAction::Wait(500));
        }
        if at_hub || (destination && !wrong_page) {
            *rounds = 0;
            return None;
        }
        Some(Self::unverified_hub_entry(obs, rounds, wrong_page))
    }

    /// 进卡后没有本模块证据时，等待新画面。识别到错页或超时就退出。
    pub(super) fn unverified_hub_entry(
        obs: &Observation,
        rounds: &mut u8,
        wrong_page: bool,
    ) -> BotAction {
        if obs.evidence_stale {
            return BotAction::Wait(500);
        }
        *rounds = if wrong_page { 8 } else { rounds.saturating_add(1) };
        let loading = obs.words.is_empty() && obs.detects.is_empty();
        let limit = if loading { 8 } else { 3 };
        if *rounds >= limit {
            BotAction::Back.with_wait(2200)
        } else {
            BotAction::Wait(1500)
        }
    }

    /// 下一个待发动作；队空返回 `None`。
    pub(crate) fn next(&mut self) -> Option<BotAction> {
        let action = self.q.pop_front()?;
        if self.main_menu_confirm_queued && action.is_confirm() {
            self.main_menu_confirm_queued = false;
            self.main_menu_wait_frames = 2;
        }
        Some(action)
    }

    /// 队列是否为空。
    pub(crate) fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    /// 清空队列（页面变了：排队的键不再属于当前界面，交回决策）。
    pub(crate) fn clear(&mut self) {
        self.q.clear();
        self.verify_launch = false;
        self.main_menu_lowered = false;
        self.main_menu_confirm_queued = false;
        self.main_menu_wait_frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_focus_cancels_moves_but_requires_another_frame() {
        let mut plan = Seq::new();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        assert_eq!(plan.align_launch(4, 6), BotAction::DpadLeft);
        assert!(!plan.reached_launch(&obs));
        obs.probes.league_go_match_focused = true;
        assert!(plan.reached_launch(&obs));
        assert!(plan.wants_launch_ocr());
        obs.evidence_stale = true;
        assert_eq!(plan.finish_launch(&obs, || true), Some(BotAction::Wait(350)));
        assert!(!plan.wants_launch_ocr());
        plan.align_launch(0, 1);
        plan.clear();
        assert_eq!(plan.finish_launch(&obs, || true), None);
    }
}
