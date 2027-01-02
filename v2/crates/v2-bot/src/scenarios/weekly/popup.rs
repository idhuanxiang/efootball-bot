use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct WeeklyPopupId {
    pub(super) screen: WkScreen,
    pub(super) setup_notice: bool,
    pub(super) activity_points_award: bool,
    pub(super) next_opponent: bool,
    pub(super) loan_players: bool,
    pub(super) footer_notice: bool,
}

impl WeeklyPopupId {
    pub(super) fn classify(screen: WkScreen, obs: &Observation) -> Self {
        let entry = screen == WkScreen::EntryPopup;
        Self {
            screen,
            setup_notice: entry && obs.contains_joined("专用比赛计划"),
            activity_points_award: entry && is_verified_activity_points_award(obs),
            next_opponent: entry && verified_next_opponent(obs),
            loan_players: entry && verified_loan_players(obs),
            footer_notice: entry && verified_footer_notice(obs),
        }
    }

    pub(super) fn is_known(self) -> bool {
        matches!(self.screen, WkScreen::EntryPopup | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup | WkScreen::MatchPlanInvalidPopup | WkScreen::TeamConfirm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PopupRetryStage {
    FirstA,
    SecondA,
    AfterMove { corrected: bool },
    ThirdA,
    Returned,
}

#[derive(Clone, Copy)]
pub(super) struct WeeklyPopupSubmission {
    pub(super) id: WeeklyPopupId,
    pub(super) title: Option<u64>,
    pub(super) home_notice: bool,
    pub(super) next_notice: Option<u64>,
    pub(super) receipt_last_a_at: Option<Instant>,
    pub(super) receipt_retries: u8,
    // Text/button identity, last A, and whether focus was moved since that A.
    pub(super) footer_retry: Option<(u64, Instant, bool)>,
    pub(super) escape_candidate: Option<(u64, bool, Instant)>,
    pub(super) escape_used: bool,
    pub(super) requires_multiple: bool,
    pub(super) since: Instant,
    pub(super) stage: PopupRetryStage,
}

pub(super) struct PopupFocusWait {
    pub(super) since: Instant,
    pub(super) requires_multiple: bool,
    pub(super) moves: u8,
    pub(super) last_move: Option<Instant>,
}


impl WeeklyScenario {
    pub(super) fn ordinary_popup_choice(obs: &Observation, require_pair: bool) -> (BotAction, bool) {
        use crate::popup_brain::{PopupBrain, VERIFIED_POPUP_RECHECK_MS};
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if obs.evidence_stale || obs.mostly_black {
            return (wait, require_pair);
        }
        let inferred;
        let buttons = if obs.popup_buttons.is_empty() {
            inferred = PopupBrain::find_buttons(obs);
            inferred.as_slice()
        } else {
            obs.popup_buttons.as_slice()
        };
        // The selection notice shares its explanatory line with the two-button
        // team confirmation. Only its own title and single centered OK disambiguate it.
        let team_notice = matches!(buttons, [b] if b.is_confirm && b.label == "ok"
            && (0.40..=0.60).contains(&b.center_x) && (0.54..=0.72).contains(&b.center_y))
            && (obs.contains_joined("更改选择的球队") || (obs.contains_joined("活动期间") && obs.contains_joined("选择的球队")))
            && obs.words.iter().any(|w| w.text.trim() == "选择活动球队"
                && (0.35..=0.65).contains(&cx(w)) && (0.32..=0.49).contains(&cy(w)))
            && !obs.contains_any(&["要使用", "取消", "购买", "付款", "消耗", "覆盖", "删除"]);
        let requires_multiple = ((require_pair || is_team_confirm_popup(obs)) && !team_notice)
            || obs.probes.unlabelled_popup_button || buttons.len() > 1
            || buttons.iter().any(|b| !b.is_confirm);
        let action = PopupBrain::ordinary_choice(obs, buttons, requires_multiple);
        (action, requires_multiple)
    }

    pub(super) fn popup_title_fingerprint(obs: &Observation) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        // Only use stable central title text above the buttons. Changing
        // highlight or a missing button word cannot identify a new popup.
        let mut words: Vec<_> = obs.words.iter()
            .filter(|w| (0.22..=0.49).contains(&cy(w)) && (0.32..=0.68).contains(&cx(w)))
            .map(|w| crate::ocr_norm::normalize_text(&w.text))
            .filter(|word| word.chars().count() >= 4)
            .collect();
        words.sort_unstable();
        words.dedup();
        if words.is_empty() { return None; }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        words.hash(&mut hasher);
        Some(hasher.finish())
    }

    // The inbox overlay is translucent. HUD counters, club names and reward
    // icons underneath it can change every frame without a new dialog.
    pub(super) fn focused_inbox_receipt(obs: &Observation) -> bool {
        let [ok] = obs.popup_buttons.as_slice() else { return false };
        if ok.label != "ok" || !ok.is_confirm || !verified_footer_notice(obs)
            || obs.contains_joined("取消")
            || crate::engine::popup_safety::sensitive_reason(obs).is_some()
        {
            return false;
        }
        let centered = |word: &crate::Word| (0.40..=0.60).contains(&cx(word));
        obs.words.iter().any(|word| centered(word) && (0.16..=0.27).contains(&cy(word))
            && crate::ocr_norm::normalize_text(&word.text) == "活动奖励")
            && obs.words.iter().any(|word| centered(word) && (0.28..=0.42).contains(&cy(word))
                && crate::ocr_norm::normalize_text(&word.text) == "奖励已发送至收件箱")
    }

    // Only the inbox receipt has a known optional central ×1. Keep every
    // other label and quantity significant, including multi-button dialogs.
    pub(super) fn footer_notice_text(obs: &Observation) -> String {
        if Self::focused_inbox_receipt(obs) {
            return "活动奖励奖励已发送至收件箱OK".into();
        }
        // Compare the modal, not the performance overlay or background cards.
        // Only the stability key is cropped. Safety still sees the complete frame.
        let text = if matches!(obs.popup_buttons.as_slice(), [b] if b.is_confirm)
            && verified_footer_notice(obs) && !obs.contains_joined("取消")
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
        {
            let mut body = String::new();
            for word in crate::perception::grouped_lines(&obs.words).into_iter().flatten() {
                if cy(word) >= 0.14 && (0.18..=0.82).contains(&cx(word)) {
                    body.push_str(&word.text);
                }
            }
            crate::ocr_norm::normalize_text(&body)
        } else {
            obs.normalized_joined().to_owned()
        };
        if text == "活动中心奖励奖励已发送至收件箱1OK"
            && matches!(obs.popup_buttons.as_slice(), [ok] if ok.label == "ok")
            && obs.words.iter().any(|w| w.text.trim() == "×1"
                && (0.42..=0.58).contains(&cx(w)) && (0.48..=0.68).contains(&cy(w)))
        {
            return "活动中心奖励奖励已发送至收件箱OK".into();
        }
        text
    }

    pub(super) fn footer_notice_key(obs: &Observation) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        Self::footer_notice_text(obs).hash(&mut hasher);
        for button in &obs.popup_buttons {
            button.label.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(super) fn popup_direction(action: &BotAction) -> bool {
        matches!(action.inner(), BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
    }

    pub(super) fn handle_popup(&mut self, obs: &Observation) -> BotAction {
        self.handle_popup_with_page(obs, None)
    }

    pub(super) fn handle_popup_with_page(&mut self, obs: &Observation, raw_page: Option<WkScreen>) -> BotAction {
        use crate::popup_brain::VERIFIED_POPUP_RECHECK_MS;
        if crate::engine::popup_safety::sensitive_reason(obs).is_some() {
            self.popup_focus_wait = None;
            return BotAction::Nothing;
        }
        if self.popup_focus_wait.as_ref().is_some_and(|state| state.since.elapsed() >= Duration::from_secs(8)) {
            self.popup_focus_wait = None;
            self.stop_requested = true;
            let note = "每周活动：弹窗焦点未确认，已停止，未继续按键";
            self.stop_reason = Some(note.into());
            self.logs.push(note.into());
            return BotAction::Nothing;
        }
        let (action, requires_multiple) = Self::ordinary_popup_choice(obs,
            self.popup_focus_wait.as_ref().is_some_and(|state| state.requires_multiple));
        if action.is_confirm() {
            self.popup_focus_wait = None;
            let id = WeeklyPopupId::classify(raw_page.unwrap_or_else(|| classify_weekly(obs)), obs);
            self.popup_submitted = Some(WeeklyPopupSubmission {
                id,
                title: Self::popup_title_fingerprint(obs),
                home_notice: false,
                next_notice: None,
                receipt_last_a_at: None,
                receipt_retries: 0,
                escape_candidate: None,
                escape_used: false,
                footer_retry: id.footer_notice.then(|| (Self::footer_notice_key(obs), Instant::now(), false)),
                requires_multiple,
                since: Instant::now(),
                stage: PopupRetryStage::FirstA,
            });
        } else if !obs.evidence_stale && !obs.mostly_black {
            let state = self.popup_focus_wait.get_or_insert_with(|| PopupFocusWait {
                since: Instant::now(), requires_multiple: false, moves: 0, last_move: None,
            });
            state.requires_multiple |= requires_multiple;
            if Self::popup_direction(&action) {
                if state.moves >= 2 || state.last_move.is_some_and(|at| at.elapsed() < Duration::from_millis(700)) {
                    return BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
                }
                state.moves += 1;
                state.last_move = Some(Instant::now());
            }
        }
        action
    }

    pub(super) fn verify_slot_entry(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        let started = self.slot_submitted?;
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if fresh && (wk == WkScreen::EventIntro || is_intro_destination(wk) || verified_footer_notice(obs)) {
            self.slot_submitted = None;
            return None;
        }
        if fresh && wk == WkScreen::EventsList && started.elapsed() >= Duration::from_millis(2800) {
            if self.final_card_submitted.is_some() {
                self.slot_submitted = None;
                return Some(self.stop_last_card("最后一张活动卡按 A 后未进入详情，未重复进入"));
            }
            // Count returns only after an A was sent and its wait elapsed.
            self.slot_entry_return_verified = true;
            self.slot_submitted = None;
            return None;
        }
        if started.elapsed() >= Duration::from_secs(8) {
            self.slot_submitted = None;
            self.stop_requested = true;
            self.stop_reason = Some("每周活动：进卡后没有确认到下一页，未重按 A/B".into());
            return Some(BotAction::Nothing);
        }
        Some(BotAction::Wait(crate::popup_brain::VERIFIED_POPUP_RECHECK_MS))
    }

    pub(super) fn popup_destination(previous: WeeklyPopupId, wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        if wk == WkScreen::RewardTrack { return true; }
        let now = WeeklyPopupId::classify(wk, obs);
        let consistent_change = now.is_known()
            && if wk == WkScreen::EntryPopup {
                // The generic class may just mean the current modal lost its title.
                // Only a distinct, positively verified subtype proves a transition.
                (now.setup_notice && !previous.setup_notice)
                    || (now.activity_points_award && !previous.activity_points_award)
                    || (now.next_opponent && !previous.next_opponent)
                    || (now.loan_players && !previous.loan_players)
                    || (now.footer_notice && !previous.footer_notice)
            } else {
                now.screen != previous.screen
            };
        let main_page = matches!(wk, WkScreen::EventsList | WkScreen::EventIntro | WkScreen::ChallengeList
            | WkScreen::EventHome | WkScreen::EventSettings | WkScreen::EventDifficulty
            | WkScreen::RegionSelect | WkScreen::TeamSelect | WkScreen::TeamEffortHome
            | WkScreen::SquadLineupEdit | WkScreen::AutoConfigOptions)
            || matches!(ml, MenuScreen::MainMenu | MenuScreen::MatchHub | MenuScreen::MatchStartPage
                | MenuScreen::InMatch | MenuScreen::FullTime);
        let still_overlay = obs.probes.unlabelled_popup_button || obs.probes.dialog_panel_on_black
            || obs.popup_buttons.iter().any(|b| b.is_confirm
                && (0.32..=0.68).contains(&b.center_x) && (0.32..=0.96).contains(&b.center_y));
        consistent_change || (main_page && (!still_overlay || is_event_difficulty_confirm_popup(obs)))
    }

    pub(super) fn pending_popup_destination(previous: WeeklyPopupSubmission, wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        if previous.id.next_opponent && next_opponent_title(obs) { return false; }
        if previous.id.loan_players && loan_players_title(obs) { return false; }
        // A dimmed home is not a destination if the receipt title or a
        // centered confirm control is still visible, even with missing OCR.
        if previous.id.activity_points_award && wk == WkScreen::EventHome
            && (activity_points_receipt_title(obs).is_some()
                || obs.detects.iter().any(|d| d.c == 2 && d.s >= 0.45
                    && (0.35..=0.65).contains(&(d.x + d.w / 2.0))
                    && (0.64..=0.86).contains(&(d.y + d.h / 2.0))))
        {
            return false;
        }
        Self::popup_destination(previous.id, wk, ml, obs)
    }

    // The pending popup owns input, so the shared unknown-page recovery is
    // suspended here. Only probe a different, stable page with a visible hint.
    pub(super) fn unknown_exit(obs: &Observation, previous: WeeklyPopupSubmission) -> Option<bool> {
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
            || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
            || obs.probes.weekly_footer_unlabelled_button || previous.requires_multiple
            || obs.contains_any(&["购买", "付款", "消耗", "兑换", "取消", "删除", "放弃", "退出",
                "换人", "使用物品", "使用的物品", "覆盖", "结束比赛", "重新开始", "活动设置",
                "前往比赛", "比赛计划", "获得的活动积分", "前进步数", "赛事等级"])
            || crate::post_match::is_popup(obs)
        {
            return None;
        }
        if let [button] = obs.popup_buttons.as_slice() {
            let title = Self::popup_title_fingerprint(obs)?;
            return (button.is_confirm && matches!(button.label.as_str(), "ok" | "确认" | "确定" | "confirm")
                && (0.35..=0.65).contains(&button.center_x) && (0.52..=0.94).contains(&button.center_y)
                && (button.luma >= crate::popup_brain::FOCUSED_BUTTON_LUMA
                    || button.accent >= crate::popup_brain::FOCUSED_ACCENT_SHARE)
                && previous.title.is_some_and(|old| old != title)
                && !previous.id.activity_points_award && !previous.id.footer_notice).then_some(true);
        }
        if !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
            || obs.words.len() < 2 || obs.contains_any(&["确认", "确定", "OK"])
        {
            return None;
        }
        let hint = |label, left, right| crate::perception::find_local_label(&obs.words, label, |w| {
            (left..=right).contains(&cx(w)) && (0.87..=0.99).contains(&cy(w))
        }).is_some();
        if hint("下一步", 0.78, 0.98) || hint("继续", 0.78, 0.98) {
            return obs.probes.blue_advance_button.then_some(true);
        }
        (hint("返回", 0.02, 0.25) && !obs.probes.blue_advance_button
            && !obs.contains_any(&["下一步", "继续", "选择", "进入"])).then_some(false)
    }

    pub(super) fn verify_popup_submission(
        &mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation,
    ) -> Option<BotAction> {
        use crate::popup_brain::VERIFIED_POPUP_RECHECK_MS;
        let mut previous = self.popup_submitted?;
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if fresh && Self::pending_popup_destination(previous, wk, ml, obs) {
            self.popup_submitted = None;
            return None;
        }
        // Two different notices can use the same class and button coordinates.
        // A single changed OCR result is not a transition. A second matching
        // fresh read hands control to the new prompt, including its own focus.
        let next = if fresh && wk == WkScreen::EntryPopup && !is_verified_activity_points_award(obs)
            && (verified_footer_notice(obs) || verified_home_notice(obs))
            && (!previous.requires_multiple || obs.popup_buttons.len() > 1)
        {
            Self::popup_title_fingerprint(obs).filter(|key| previous.title.is_some_and(|old| old != *key))
        } else { None };
        if next.is_some() && previous.next_notice == next {
            self.popup_submitted = None;
            self.footer_stall = None;
            self.seq.clear();
            self.seq_screen = None;
            self.logs.push("[周活动] 新提示已出现，按当前按钮继续".into());
            let action = self.handle_popup_with_page(obs, Some(wk));
            if let Some(current) = &mut self.popup_submitted { current.home_notice = verified_home_notice(obs); }
            return Some(action);
        }
        previous.next_notice = next;
        self.popup_submitted = Some(previous);
        let age = previous.since.elapsed();
        if age >= Duration::from_secs(8) {
            self.popup_submitted = None;
            self.stop_requested = true;
            self.stop_reason = Some("每周活动：弹窗未核验到下一页，已停止继续按键".into());
            return Some(BotAction::Nothing);
        }
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if next.is_some() { return Some(wait); }
        // Only repeat A on the same verified notice, never direction or B.
        if previous.id.next_opponent || previous.id.loan_players {
            if fresh && ((previous.id.next_opponent && verified_next_opponent(obs))
                || (previous.id.loan_players && verified_loan_players(obs))) && previous.receipt_retries < 2
                && previous.receipt_last_a_at.unwrap_or(previous.since).elapsed() >= Duration::from_secs(2)
            {
                previous.receipt_retries += 1;
                previous.receipt_last_a_at = Some(Instant::now());
                self.popup_submitted = Some(previous);
                return Some(BotAction::Confirm);
            }
            return Some(wait);
        }
        // The points receipt owns its own retries before generic recovery.
        // Keep the original deadline, and never send a direction or B here.
        if previous.id.activity_points_award {
            const MAX_RETRIES: u8 = 3;
            const RETRY_INTERVAL: Duration = Duration::from_secs(2);
            if previous.receipt_retries >= MAX_RETRIES || !fresh
                || wk != WkScreen::EntryPopup || !is_verified_activity_points_award(obs)
            {
                return Some(wait);
            }
            let now = Instant::now();
            if now.saturating_duration_since(previous.receipt_last_a_at.unwrap_or(previous.since)) < RETRY_INTERVAL {
                return Some(wait);
            }
            previous.receipt_retries += 1;
            previous.receipt_last_a_at = Some(now);
            self.logs.push(format!("[周活动] 活动积分弹窗未关闭，核验标题和唯一高亮 OK 后补按 A（{}/{}）",
                previous.receipt_retries, MAX_RETRIES));
            self.popup_submitted = Some(previous);
            return Some(BotAction::Confirm);
        }
        if previous.home_notice {
            if fresh && wk == WkScreen::EntryPopup && verified_home_notice(obs)
                && previous.title.is_some() && previous.title == Self::popup_title_fingerprint(obs)
                && previous.receipt_retries < 2
                && previous.receipt_last_a_at.unwrap_or(previous.since).elapsed() >= Duration::from_secs(2)
            {
                previous.receipt_retries += 1;
                previous.receipt_last_a_at = Some(Instant::now());
                self.popup_submitted = Some(previous);
                self.logs.push("[周活动] 主页提示仍在，复核唯一确认按钮 后补按 A".into());
                return Some(BotAction::Confirm);
            }
            return Some(wait);
        }
        if previous.escape_used { return Some(wait); }
        let candidate = if wk == WkScreen::None && matches!(ml, MenuScreen::Unknown | MenuScreen::HasConfirm)
            && (Duration::from_secs(2)..Duration::from_secs(6)).contains(&age)
        {
            Self::unknown_exit(obs, previous)
        } else { None };
        if let Some(confirm) = candidate {
            let key = Self::footer_notice_key(obs);
            if let Some((_, _, since)) = previous.escape_candidate
                .filter(|(old, old_confirm, _)| *old == key && *old_confirm == confirm)
            {
                if since.elapsed() >= Duration::from_millis(650) {
                    self.popup_submitted = Some(WeeklyPopupSubmission { escape_used: true, ..previous });
                    let action = if confirm { BotAction::Confirm } else { BotAction::Back };
                    self.logs.push(format!("[周活动] 弹窗后页面未知，复核按钮后尝试一次 {action:?}"));
                    return Some(action.with_wait(650));
                }
            } else {
                self.popup_submitted = Some(WeeklyPopupSubmission {
                    escape_candidate: Some((key, confirm, Instant::now())), ..previous
                });
            }
            return Some(wait);
        }
        if previous.escape_candidate.is_some() {
            previous.escape_candidate = None;
            self.popup_submitted = Some(previous);
        }
        if previous.id.footer_notice {
            let Some((key, last_a, moved)) = previous.footer_retry else { return Some(wait); };
            if !fresh || !verified_footer_notice(obs) || wk != WkScreen::EntryPopup
                || last_a.elapsed() < Duration::from_secs(2) || key != Self::footer_notice_key(obs)
            {
                return Some(wait);
            }
            let stage = match previous.stage {
                PopupRetryStage::FirstA => PopupRetryStage::SecondA,
                PopupRetryStage::SecondA => PopupRetryStage::ThirdA,
                _ => return Some(wait),
            };
            let (action, _) = Self::ordinary_popup_choice(obs, previous.requires_multiple);
            if !moved && Self::popup_direction(&action) {
                self.popup_submitted = Some(WeeklyPopupSubmission {
                    footer_retry: Some((key, last_a, true)), ..previous
                });
                return Some(action);
            }
            if !action.is_confirm() { return Some(wait); }
            self.popup_submitted = Some(WeeklyPopupSubmission {
                stage, footer_retry: Some((key, Instant::now(), false)), ..previous
            });
            self.logs.push("[周活动] 同一确认弹窗仍未关闭，复核确认项后补按 A（间隔至少 2 秒）".into());
            return Some(BotAction::Confirm);
        }
        let settle = if matches!(previous.stage, PopupRetryStage::AfterMove { .. }) { 250 } else { 700 };
        if !fresh || age < Duration::from_millis(settle) || !previous.id.is_known()
            || previous.title.is_none() || previous.title != Self::popup_title_fingerprint(obs)
            || previous.id != WeeklyPopupId::classify(wk, obs)
        {
            return Some(wait);
        }
        let (choice, _) = Self::ordinary_popup_choice(obs, previous.requires_multiple);
        let confirm = choice.is_confirm();
        // A single OK has no directional focus to repair. Allow one delayed
        // retry while the same notice remains, then use the normal timeout.
        if previous.id.screen == WkScreen::TeamConfirm
            && !previous.requires_multiple
            && obs.contains_joined("选择活动球队")
            && (!matches!(previous.stage, PopupRetryStage::FirstA)
                || age < Duration::from_secs(2)
                || !confirm)
        {
            return Some(wait);
        }
        let direction = Self::popup_direction(&choice);
        let (stage, action) = match previous.stage {
            PopupRetryStage::FirstA if confirm => (PopupRetryStage::SecondA, choice),
            PopupRetryStage::FirstA | PopupRetryStage::SecondA if direction => {
                (PopupRetryStage::AfterMove { corrected: false }, choice)
            }
            PopupRetryStage::SecondA if confirm => {
                // A harmless directional probe on this verified popup, never
                // queue A on the old focus. Correct only once if it moves.
                (PopupRetryStage::AfterMove { corrected: false }, BotAction::DpadUp)
            }
            PopupRetryStage::AfterMove { .. } if confirm => (PopupRetryStage::ThirdA, choice),
            PopupRetryStage::AfterMove { corrected: false } if direction => {
                (PopupRetryStage::AfterMove { corrected: true }, choice)
            }
            PopupRetryStage::ThirdA if confirm || direction => (PopupRetryStage::Returned, BotAction::Back),
            _ => return Some(wait),
        };
        self.popup_submitted = Some(WeeklyPopupSubmission { stage, since: Instant::now(), ..previous });
        self.logs.push(format!("[周活动] 同一弹窗未推进，执行有限恢复动作：{action:?}"));
        Some(action)
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    use crate::popup_brain::PopupButton;

    #[test]
    fn weekly_handle_popup_yields_on_sensitive_dialog() {
        for word in ["使用金币", "解约"] {
            let mut scenario = WeeklyScenario::new();
            let mut obs = Observation::default();
            obs.words.push(crate::Word { text: word.into(), x: 0.45, y: 0.35, w: 0.12, h: 0.04, score: 0.99 });
            obs.words.push(crate::Word { text: "OK".into(), x: 0.48, y: 0.62, w: 0.05, h: 0.04, score: 0.99 });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.64,
                w: 0.12,
                h: 0.06,
                luma: 220,
                accent: 0.8,
            });
            assert_eq!(scenario.handle_popup_with_page(&obs, Some(WkScreen::EntryPopup)), BotAction::Nothing, "word={word}");
            assert!(scenario.popup_submitted.is_none(), "must not record submission for {word}");
        }
    }
}
