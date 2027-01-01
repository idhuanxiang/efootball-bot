use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayedChallenge {
    Number(i32),
    Unnumbered { right: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChallengeProbe {
    Ready,
    Homed(u8),
    Awaiting { polls: u8, wrong: Option<(WkScreen, MenuScreen)> },
    Consumed,
    BackSent,
}


impl WeeklyScenario {
    pub(super) fn clear_challenge_scan(&mut self) {
        self.failed_return = None;
        self.challenge_tried.clear();
        self.challenge_replay = None;
        self.challenge_active = None;
        self.challenge_checked.clear();
        self.challenge_highest = 0;
        self.challenge_tail_probes = 0;
        self.challenge_pair_focus_moves = 0;
        self.challenge_pair_right_probes = 0;
        self.challenge_probe = ChallengeProbe::Ready;
        self.challenge_right_scan_waits = None;
        self.challenge_right_tried = false;
    }

    pub(super) fn challenge_probe_context(obs: &Observation) -> bool {
        !obs.evidence_stale
            && !obs.mostly_black
            && !obs.probes.dialog_panel_on_black
            && (obs.contains_joined("挑战清单") || challenge_list_visual_evidence(obs))
            && obs.contains_joined("返回")
            && !has_ocr_ok_button(obs)
    }

    pub(super) fn challenge_first_focus(obs: &Observation) -> bool {
        Self::challenge_probe_context(obs)
            && obs.probes.weekly_challenge_first_focused
            && !obs.probes.weekly_challenge_locks[0]
            && !obs.probes.weekly_challenge_checks[0]
    }

    pub(super) fn stop_challenge_probe(&mut self, reason: &str) -> BotAction {
        self.challenge_probe = ChallengeProbe::Consumed;
        self.stop_requested = true;
        self.stop_reason = Some(reason.into());
        BotAction::Nothing
    }

    pub(super) fn challenge_destination(wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        if wk == WkScreen::EventsList || ml == MenuScreen::MainMenu
            || (wk == WkScreen::EntryPopup && has_match_tab_row(obs))
        {
            return false;
        }
        is_challenge_card_home(obs) || matches!(wk,
            WkScreen::EventHome | WkScreen::EventSettings | WkScreen::EventDifficulty
            | WkScreen::RegionSelect | WkScreen::TeamSelect | WkScreen::TeamConfirm
            | WkScreen::TeamEffortHome | WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup | WkScreen::ChallengeUnlockPopup)
            || (wk == WkScreen::None && ml == MenuScreen::DifficultyPage)
    }

    // Hold the action until a fresh page establishes the result. A generic
    // HasConfirm/LeaguePage classification is not evidence of a wrong page.
    pub(super) fn verify_challenge_probe(
        &mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation,
    ) -> Option<BotAction> {
        if self.challenge_probe == ChallengeProbe::BackSent {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后进入了错误页面，已尝试按 B 返回，未核验返回结果，已停止周活动"));
        }
        let ChallengeProbe::Awaiting { polls, wrong: previous_wrong } = self.challenge_probe else {
            return None;
        };
        if obs.evidence_stale || obs.mostly_black {
            return Some(BotAction::Wait(300));
        }
        if wk == WkScreen::EventsList || ml == MenuScreen::MainMenu
            || (wk == WkScreen::EntryPopup && has_match_tab_row(obs))
        {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后已离开挑战流程，已停止周活动，未重进同一活动"));
        }
        // Prioritize positive evidence of the actual destination. In particular
        // a card home can look like the list to the generic classifier.
        if Self::challenge_destination(wk, ml, obs)
        {
            self.challenge_probe = ChallengeProbe::Consumed;
            // This path entered by visible focus only. Never retain an older card ID.
            self.challenge_active = None;
            self.challenge_attempts = 0;
            self.logs.push("[周活动] 挑战卡：试按 A 后已确认进入挑战流程".into());
            if wk != WkScreen::EventDifficulty && ml != MenuScreen::DifficultyPage {
                // Let the normal flow route settings, challenge home, or a
                // confirmed popup/selection page. Don't synthesize a card ID.
                self.set_phase(WkPhase::Flow);
            }
            return None;
        }
        let wrong = (matches!(wk, WkScreen::EventIntro | WkScreen::AdvicePanel | WkScreen::MatchHistory)
            || (wk == WkScreen::None
                && (is_intro_detail_panel(obs) || looks_like_league_home(obs) || is_tournament_page(obs)
                    || classify_ai_ladder(obs) != AlScreen::None
                    || matches!(ml, MenuScreen::PointsPage | MenuScreen::ItemList))))
            .then_some((wk, ml));
        if wrong.is_some() && wrong == previous_wrong {
            self.challenge_probe = ChallengeProbe::BackSent;
            self.logs.push(format!("[周活动] 挑战卡：试按 A 后确认进入错误页面（{wk:?}/{ml:?}），按 B 返回"));
            return Some(BotAction::Back.with_wait(1200));
        }
        if polls >= 8 {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后未确认进入，已停止周活动，未按 B 退回"));
        }
        self.challenge_probe = ChallengeProbe::Awaiting { polls: polls + 1, wrong };
        Some(BotAction::Wait(650))
    }

    /// A successful individual challenge only authorizes B to its parent.
    /// Never blacklist the entire activity merely because 01/02 is complete.
    pub(super) fn handle_completed_challenge_return(&mut self, wk: WkScreen, obs: &Observation) -> BotAction {
        if obs.evidence_stale || obs.mostly_black {
            return BotAction::Wait(300);
        }
        match wk {
            WkScreen::ChallengeList => {
                self.set_phase(WkPhase::ChallengeList);
                BotAction::Wait(200)
            }
            WkScreen::EventsList => {
                // A direct return is possible on a single-stage activity.
                // Let the actual outer green badge identify completion.
                self.clear_challenge_scan();
                self.set_phase(WkPhase::Flow);
                BotAction::Wait(800)
            }
            WkScreen::ChallengeUnlockPopup | WkScreen::EntryPopup => {
                self.handle_popup_with_page(obs, Some(wk))
            }
            WkScreen::EventHome if classify::verified_completed_challenge_home(obs) => {
                self.attempts += 1;
                if self.attempts == 2 {
                    BotAction::Back.with_wait(650)
                } else if self.attempts <= 3 {
                    BotAction::Wait(650)
                } else {
                    self.stop_challenge_probe("挑战详情返回后仍未进入上一级，已停止周活动")
                }
            }
            WkScreen::EventIntro if self.attempts < 2 => {
                self.attempts += 1;
                BotAction::Back.with_wait(650)
            }
            _ => {
                self.attempts += 1;
                if self.attempts > 8 {
                    self.stop_challenge_probe("挑战完成后未核实上一级页面，已停止周活动")
                } else {
                    BotAction::Wait(650)
                }
            }
        }
    }

    // The stylised numerals can disappear from Tiny OCR together. Require
    // the goal and the single-attempt label independently on both cards.
    fn two_single_attempt_cards(obs: &Observation) -> bool {
        [0.05..0.34, 0.35..0.66].iter().all(|range| {
            let row = |band: std::ops::Range<f32>, label: &str| obs.words.iter().any(|w|
                range.contains(&cx(w)) && band.contains(&cy(w)) && crate::ocr_norm::normalize_text(&w.text) == label);
            row(0.36..0.46, "以1胜为目标") && row(0.46..0.53, "比赛次数上限1")
        })
    }

    /// When 01 and 02 both visibly have a green check, a missed number must
    /// not turn either completed card into an unverified one. Probe right only
    /// at the focused end; never assume that a third hidden card is complete.
    pub(super) fn handle_completed_pair(&mut self, obs: &Observation) -> Option<BotAction> {
        let cards = scan_challenge_cards(obs);
        let verified = self.challenge_pending.is_none()
            && self.challenge_highest <= 2
            && obs.probes.has_pixels
            && Self::challenge_probe_context(obs)
            && obs.popup_buttons.is_empty() && !obs.probes.unlabelled_popup_button
            && obs.probes.weekly_challenge_checks == [true, true]
            && obs.probes.weekly_challenge_locks == [false, false]
            && obs.probes.weekly_challenge_second_visible
            && !obs.probes.weekly_challenge_third_visible
            && (obs.probes.weekly_challenge_first_focused ^ obs.probes.weekly_challenge_second_focused)
            && (!cards.is_empty() || Self::two_single_attempt_cards(obs))
            && cards.iter().all(|c| c.index == c.slot + 1 && c.checked);
        if !verified {
            self.challenge_pair_focus_moves = 0;
            self.challenge_pair_right_probes = 0;
            return None;
        }
        self.clear_dialog_navigation();
        if obs.probes.weekly_challenge_first_focused {
            if self.challenge_pair_focus_moves >= 3 {
                return Some(self.stop_challenge_probe("两张挑战卡有绿勾，但未核实末卡焦点，已停止周活动"));
            }
            self.challenge_pair_focus_moves += 1;
            self.challenge_pair_right_probes = 0;
            return Some(BotAction::DpadRight.with_wait(650));
        }
        if self.challenge_pair_right_probes < 2 {
            self.challenge_pair_right_probes += 1;
            return Some(BotAction::DpadRight.with_wait(650));
        }
        self.challenge_checked.extend([1, 2]);
        self.challenge_highest = 2;
        self.done_slots.insert(self.slot_index);
        self.logs.push("[周活动] 挑战清单 01、02 均有绿勾，右侧末尾已核实，按 B 返回活动列表".into());
        self.set_phase(WkPhase::ChallengeRetreat);
        Some(BotAction::Back)
    }

    /// Keep the original challenge across the single B. It may return to the
    /// reset home directly, or to a list where the selected card needs A.
    pub(super) fn review_failed_challenge(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        let failed = wk == WkScreen::EventHome && failed_challenge_home(obs);
        if self.failed_return.is_none() && !failed { return None; }
        if self.failed_return.is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(15)) {
            return Some(self.stop_challenge_probe("挑战失败返回后未核实原卡或可重新开赛的主页，已停止"));
        }
        let p = &obs.probes;
        if obs.evidence_stale || obs.mostly_black || !p.has_pixels || p.loading_veto(true)
            || p.dialog_panel_on_black || p.unlabelled_popup_button || !obs.popup_buttons.is_empty()
        {
            return Some(BotAction::Wait(300));
        }
        if let Some((id, _)) = self.failed_return {
            if wk == WkScreen::ChallengeList && Self::challenge_probe_context(obs) {
                let cards = scan_challenge_cards(obs);
                if cards.iter().any(|c| c.index == id && c.checked)
                    || (id == 2 && cards.is_empty() && p.weekly_challenge_checks[1])
                {
                    return Some(self.wait_for_played_card(PlayedChallenge::Number(id)));
                }
                return self.retry_played_card(obs, &cards);
            }
            if wk == WkScreen::EventHome && !failed && is_challenge_card_home(obs)
                && obs.contains_joined("前往比赛")
                && classify::challenge_wins(obs).is_some_and(|(wins, _)| wins == 0)
            {
                self.failed_return = None;
                self.challenge_pending = None;
                self.challenge_replay = None;
                self.challenge_attempts = 0;
                self.challenge_entry_waits = 0;
                self.challenge_entry_tries = 0;
                self.launch_nudge = 0;
                self.focus_miss_at_advice = false;
                self.set_phase(WkPhase::LaunchReady);
                self.note_decision("weekly_challenge_reset", "前往比赛", "胜场已重置，复核开赛焦点。");
                self.logs.push(format!("[周活动] 挑战 {id:02} 胜场已重置，将复核前往比赛"));
                return Some(BotAction::Wait(250));
            }
            self.note_decision("weekly_reset_wait", "原挑战卡", "等待挑战清单或胜场重置。");
            return Some(BotAction::Wait(350));
        }
        let Some(id) = classify::failed_number(obs) else {
            return Some(self.wait_failed_number());
        };
        if self.challenge_active.is_some_and(|active| active != id)
            || self.challenge_checked.contains(&id)
        {
            return Some(self.stop_challenge_probe("挑战失败编号与原卡或完成记录冲突，已停止"));
        }
        self.clear_dialog_navigation();
        self.difficulty_moves.clear();
        self.difficulty_active = false;
        self.challenge_probe = ChallengeProbe::Ready;
        self.challenge_active = Some(id);
        self.challenge_replay = Some(PlayedChallenge::Number(id));
        self.challenge_pending = None;
        self.challenge_attempts = 0;
        self.challenge_entry_waits = 0;
        self.challenge_entry_tries = 0;
        self.failed_return = Some((id, Instant::now()));
        self.set_phase(WkPhase::ChallengeList);
        self.logs.push(format!("[周活动] 未能完成挑战 {id:02}，按 B 返回，等待重进原卡"));
        self.note_decision("weekly_challenge_failed", "挑战失败详情", "前往比赛已停用，返回并复核原卡。");
        Some(BotAction::Back.with_wait(650))
    }

    fn wait_failed_number(&mut self) -> BotAction {
        if self.challenge_attempts >= 5 {
            return self.stop_challenge_probe("未能核实失败的挑战编号，已停止");
        }
        self.challenge_attempts += 1;
        BotAction::Wait(300)
    }

    // A visit is not a win. A numbered entry must match the original ID.
    // A visual-only entry must still have an identifiable, two-slot layout.
    fn retry_played_card(&mut self, obs: &Observation, cards: &[WkChallengeCard]) -> Option<BotAction> {
        let played = self.challenge_replay?;
        let p = &obs.probes;
        let slot = match played {
            PlayedChallenge::Number(id) => {
                if self.challenge_checked.contains(&id) || self.challenge_active != Some(id) {
                    self.challenge_replay = None;
                    return None;
                }
                if self.challenge_pending == Some(id) {
                    if self.challenge_entry_waits >= 5 {
                        return Some(self.stop_unconfirmed_challenge(id));
                    }
                    self.challenge_entry_waits += 1;
                    self.note_decision("weekly_card_submitted", "挑战清单", "已确认挑战卡，正在等待进入，暂不重复按键。");
                    return Some(BotAction::Wait(650));
                }
                // Large stylised 01/02 can both be missed by OCR. The failure
                // title supplies the ID only on the verified two-card layout.
                let failed_pair = id == 2 && self.failed_return.is_some()
                    && self.challenge_highest <= 2 && !p.weekly_challenge_third_visible
                    && p.weekly_challenge_checks == [true, false]
                    && cards.iter().all(|c| c.index == c.slot + 1)
                    && Self::two_single_attempt_cards(obs);
                cards.iter().find(|c| c.index == id).map(|c| c.slot as usize)
                    .or(failed_pair.then_some(1))
            }
            PlayedChallenge::Unnumbered { right } => {
                let anchored = !cards.is_empty() && cards.iter().all(|c| c.index == c.slot + 1)
                    && !p.weekly_challenge_third_visible && self.challenge_highest <= 2
                    && (!right || p.weekly_challenge_checks[0]);
                anchored.then_some(usize::from(right))
            }
        };
        let reliable = Self::challenge_probe_context(obs) && p.has_pixels
            && obs.popup_buttons.is_empty() && !p.unlabelled_popup_button
            && (p.weekly_challenge_first_focused ^ p.weekly_challenge_second_focused);
        let Some(slot) = slot.filter(|&i| reliable && !p.weekly_challenge_locks[i]
            && (i == 0 || p.weekly_challenge_second_visible)) else {
            return Some(self.wait_for_played_card(played));
        };
        if p.weekly_challenge_checks[slot] {
            self.challenge_replay = None;
            if let PlayedChallenge::Number(id) = played {
                self.challenge_checked.insert(id);
            }
            return None;
        }
        if self.challenge_attempts >= 5 {
            return Some(self.wait_for_played_card(played));
        }
        self.challenge_attempts += 1;
        if (slot == 0) != p.weekly_challenge_first_focused {
            let direction = if slot == 0 { BotAction::DpadLeft } else { BotAction::DpadRight };
            return Some(direction.with_wait(650));
        }
        match played {
            PlayedChallenge::Number(id) => {
                self.challenge_pending = Some(id);
                self.challenge_entry_waits = 0;
                self.challenge_entry_tries = 1;
                self.logs.push(format!("[周活动] 赛后挑战 {id:02} 未打勾，已核实焦点和解锁状态，重新进入"));
            }
            PlayedChallenge::Unnumbered { .. } => {
                self.challenge_replay = None;
                self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                self.logs.push("[周活动] 上场卡号未读全，赛后已核实原位置未完成、无锁且高亮，重新进入一次".into());
            }
        }
        self.note_decision("weekly_card_retry", "挑战清单", "上场挑战未完成，已核实原卡焦点，重新进入。");
        // Arm the adaptive page check on the single retry after a failed challenge.
        // A clean home releases it early. A lingering list never triggers a second A.
        Some(if self.failed_return.is_some() {
            BotAction::Confirm.with_wait(650)
        } else {
            BotAction::Confirm
        })
    }

    fn wait_for_played_card(&mut self, played: PlayedChallenge) -> BotAction {
        let target = match played {
            PlayedChallenge::Number(id) => format!("挑战 {id:02}"),
            PlayedChallenge::Unnumbered { right: true } => "右侧挑战卡".into(),
            PlayedChallenge::Unnumbered { right: false } => "左侧挑战卡".into(),
        };
        if self.challenge_attempts >= 5 {
            return self.stop_challenge_probe(&format!("赛后未能核实{target}的编号、解锁状态或焦点，已停止周活动"));
        }
        self.challenge_attempts += 1;
        self.logs.push(format!("[周活动] 赛后复核{target}（{}/5），暂不按键", self.challenge_attempts));
        self.note_decision("weekly_card_review", "挑战清单", "赛后正在复核原卡的编号、绿勾、锁定状态和焦点。");
        BotAction::Wait(350)
    }

    /// ChallengeList 阶段：逐卡进卡，确认右侧没有更多卡后再退出。
    pub(super) fn handle_challenge_list(&mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation) -> Option<BotAction> {
        if matches!(
            wk,
            WkScreen::EventHome
                | WkScreen::EventSettings
                | WkScreen::EntryPopup
                | WkScreen::TeamEffortHome
                | WkScreen::EventIntro
                | WkScreen::RegionSelect
                | WkScreen::TeamSelect
                | WkScreen::PlayerCardRestrictPopup
        ) {
            if let Some(index) = self.challenge_pending.take() {
                self.challenge_replay = None;
                self.challenge_tried.insert(index);
                self.challenge_active = Some(index);
            }
            self.challenge_entry_tries = 0;
            self.challenge_entry_waits = 0;
            self.challenge_attempts = 0;
        }
        match wk {
            WkScreen::EventHome => {
                self.set_phase(WkPhase::AtHome);
                return Some(BotAction::Wait(600));
            }
            WkScreen::EventSettings => {
                self.set_phase(WkPhase::Settings);
                return Some(BotAction::Wait(800));
            }
            WkScreen::EntryPopup
            | WkScreen::TeamEffortHome
            | WkScreen::EventIntro
            | WkScreen::RegionSelect
            | WkScreen::TeamSelect
            | WkScreen::PlayerCardRestrictPopup => {
                self.set_phase(WkPhase::Flow);
                return None;
            }
            WkScreen::EventsList => {
                self.challenge_pending = None;
                self.challenge_entry_tries = 0;
                self.challenge_entry_waits = 0;
                self.challenge_attempts = 0;
                self.clear_challenge_scan();
                self.set_phase(WkPhase::Flow);
                return Some(BotAction::Wait(800));
            }
            WkScreen::ChallengeUnlockPopup => {
                self.set_phase(WkPhase::ChallengeList);
                return Some(self.handle_popup(obs));
            }
            WkScreen::ChallengeList => {}
            _ => {
                // Use the parent classification for the recovered shared
                // game route; preserve prior behavior on weekly-classified pages.
                let menu = if wk == WkScreen::None { ml } else { classify_menu(obs) };
                if matches!(
                    menu,
                    MenuScreen::MatchStartPage | MenuScreen::InMatch | MenuScreen::FullTime
                ) {
                    if let Some(index) = self.challenge_pending.take() {
                        self.challenge_replay = None;
                        self.challenge_tried.insert(index);
                        self.challenge_active = Some(index);
                    }
                    self.challenge_attempts = 0;
                    self.set_phase(WkPhase::Flow);
                    return None;
                }
                self.challenge_attempts += 1;
                if self.challenge_attempts > 10 {
                    if let Some(index) = self.challenge_pending {
                        return Some(self.stop_unconfirmed_challenge(index));
                    }
                    self.set_phase(WkPhase::Flow);
                    return Some(BotAction::Wait(600));
                }
                return Some(BotAction::Wait(1200));
            }
        }
        if let Some(action) = self.handle_completed_pair(obs) {
            return Some(action);
        }
        let cards = scan_challenge_cards(obs);
        if let Some(action) = self.retry_played_card(obs, &cards) {
            return Some(action);
        }
        // If the completed left card is selected, try one reversible right
        // move to recover an unreadable second card. Never infer a card ID.
        let right_unread = !cards.iter().any(|card| card.slot == 1);
        if self.challenge_pending.is_none() && Self::challenge_probe_context(obs) {
            if let Some(waits) = self.challenge_right_scan_waits {
                if right_unread && obs.probes.weekly_challenge_second_focused
                    && !obs.probes.weekly_challenge_checks[1]
                    && !obs.probes.weekly_challenge_locks[1]
                {
                    self.challenge_right_scan_waits = None;
                    self.challenge_right_tried = true;
                    self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                    self.logs.push("[周活动] 挑战卡：右移后确认右卡高亮、无锁无勾，试按一次 A".into());
                    return Some(BotAction::Confirm);
                }
                if right_unread && waits < 3 {
                    self.challenge_right_scan_waits = Some(waits + 1);
                    return Some(BotAction::Wait(600));
                }
                self.challenge_right_scan_waits = None;
                self.challenge_right_tried = true;
            } else if !self.challenge_right_tried && right_unread
                && obs.probes.weekly_challenge_second_focused
                && obs.probes.weekly_challenge_checks[0]
                && !obs.probes.weekly_challenge_checks[1]
                && !obs.probes.weekly_challenge_locks[1]
            {
                self.challenge_right_tried = true;
                self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                self.logs.push("[周活动] 挑战卡：已完成左卡，右卡高亮、无锁无勾，试按一次 A".into());
                return Some(BotAction::Confirm);
            } else if !self.challenge_right_tried
                && obs.probes.weekly_challenge_first_focused
                && obs.probes.weekly_challenge_second_visible
                && obs.probes.weekly_challenge_checks[0]
                && !obs.probes.weekly_challenge_checks[1]
                && !obs.probes.weekly_challenge_locks[1]
                && cards.iter().find(|card| card.slot == 1)
                    .is_none_or(|card| !card.locked && !card.checked
                        && !self.challenge_tried.contains(&card.index))
            {
                self.challenge_right_scan_waits = Some(0);
                return Some(BotAction::DpadRight.with_wait(650));
            }
        }
        if let Some(last) = cards.last() {
            if last.index > self.challenge_highest {
                self.challenge_highest = last.index;
                self.challenge_tail_probes = 0;
            }
        }
        self.challenge_checked
            .extend(cards.iter().filter(|card| card.checked).map(|card| card.index));
        if let Some(index) = self.challenge_pending {
            if self.challenge_entry_waits < 2 {
                self.challenge_entry_waits += 1;
                return Some(BotAction::Wait(800));
            }
            if self.challenge_entry_tries >= 3 {
                return Some(self.stop_unconfirmed_challenge(index));
            }
            if !cards.iter().any(|card| card.index == index) {
                if self.challenge_entry_waits < 4 {
                    self.challenge_entry_waits += 1;
                    return Some(BotAction::Wait(800));
                }
                return Some(self.stop_unconfirmed_challenge(index));
            }
        }
        // A missing first card is not the tail of the list. Card 02 may
        // still be readable and locked, as in the reported Tiny frames.
        let missing_first = self.challenge_pending.is_none()
            && self.challenge_tried.is_empty()
            && self.challenge_checked.is_empty()
            && !cards.iter().any(|card| card.index == 1)
            && (Self::challenge_first_focus(obs)
                || matches!(self.challenge_probe, ChallengeProbe::Homed(_))
                || !cards.iter().any(|card| !card.locked && !card.checked));
        if missing_first || cards.is_empty() {
            if obs.evidence_stale || obs.mostly_black {
                return Some(BotAction::Wait(300));
            }
            // A clearly highlighted, unlocked first visible card gives us
            // enough evidence to start returning left. Waiting for 01 here
            // does not change that safe move. Uncertain layouts keep the wait.
            if self.challenge_attempts < 3
                && self.challenge_probe == ChallengeProbe::Ready
                && !Self::challenge_first_focus(obs)
            {
                self.challenge_attempts += 1;
                return Some(BotAction::Wait(800));
            }
            if missing_first {
                match self.challenge_probe {
                    ChallengeProbe::Ready if Self::challenge_probe_context(obs) => {
                        self.challenge_probe = ChallengeProbe::Homed(0);
                        self.logs.push("[周活动] 挑战卡：编号未读全，左移归位后重新核验首卡".into());
                        self.seq.push_n(BotAction::DpadLeft, 6);
                        self.seq.push(BotAction::Wait(650));
                        return self.seq.next();
                    }
                    ChallengeProbe::Homed(_) if Self::challenge_first_focus(obs) => {
                        self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                        self.logs.push("[周活动] 挑战卡：首卡白底高亮且无锁无勾，试按一次 A 并核验新页面".into());
                        return Some(BotAction::Confirm);
                    }
                    ChallengeProbe::Homed(polls) if polls < 2 => {
                        self.challenge_probe = ChallengeProbe::Homed(polls + 1);
                        return Some(BotAction::Wait(650));
                    }
                    _ => {}
                }
                return Some(self.stop_challenge_probe("挑战卡编号未读全，无法确认可进入的卡，已停止周活动，未退出重进"));
            }
        }
        let next = cards.iter().find(|card| {
            self.challenge_pending.map_or_else(
                || !card.locked && !card.checked && !self.challenge_tried.contains(&card.index),
                |index| card.index == index,
            )
        });
        let Some(card) = next else {
            if self.challenge_highest == 0 {
                return Some(self.stop_challenge_probe("挑战清单未取得可靠卡号，已停止周活动"));
            }
            if !cards.iter().any(|card| card.index == self.challenge_highest) {
                self.challenge_attempts += 1;
                if self.challenge_attempts <= 6 {
                    return Some(BotAction::Wait(800));
                }
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单卡号识别不稳定，无法确认是否已到末尾".into());
                return Some(BotAction::Nothing);
            }
            self.challenge_attempts = 0;
            if self.challenge_tail_probes < 2 {
                self.challenge_tail_probes += 1;
                self.seq.push_n(BotAction::DpadLeft, self.challenge_highest.max(6) as usize);
                // 从第一张移到已知末卡后，再向右探一格。
                self.seq.push_n(BotAction::DpadRight, self.challenge_highest as usize);
                self.seq.push(BotAction::Wait(800));
                return self.seq.next();
            }
            if !(1..=self.challenge_highest).all(|index| self.challenge_checked.contains(&index)) {
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单仍有锁定或未核实的卡片，已停止周活动".into());
                return Some(BotAction::Nothing);
            }
            if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
                || has_ocr_ok_button(obs)
            {
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单未取得可靠的新画面，无法确认完成".into());
                return Some(BotAction::Nothing);
            }
            if right_unread && (obs.probes.weekly_challenge_second_visible
                || obs.probes.weekly_challenge_second_focused
                || obs.probes.weekly_challenge_locks[1])
                && !obs.probes.weekly_challenge_checks[1]
            {
                self.stop_requested = true;
                self.stop_reason = Some("仍有可见挑战卡未核验，未标记活动完成".into());
                return Some(BotAction::Nothing);
            }
            self.done_slots.insert(self.slot_index);
            self.set_phase(WkPhase::ChallengeRetreat);
            return Some(BotAction::Back);
        };
        self.challenge_pending = Some(card.index);
        self.challenge_entry_tries += 1;
        self.challenge_entry_waits = 0;
        // 01 已读出且首卡唯一高亮时，首轮也无需再向左归位。
        self.challenge_tail_probes = 0;
        if card.index == 1 && card.slot == 0 && obs.probes.has_pixels
            && Self::challenge_first_focus(obs)
            && !obs.probes.weekly_challenge_second_focused
            && obs.popup_buttons.is_empty() && !obs.probes.unlabelled_popup_button
        {
            if matches!(self.challenge_probe, ChallengeProbe::Homed(_)) {
                self.challenge_probe = ChallengeProbe::Consumed;
            }
            return Some(BotAction::Confirm);
        }
        if card.slot == 1 && !card.locked && !card.checked
            && Self::challenge_probe_context(obs)
            && obs.probes.weekly_challenge_second_focused
        {
            return Some(BotAction::Confirm);
        }
        // 卡号是全清单编号，滚屏后也从首卡按编号定位。
        self.seq.push_n(BotAction::DpadLeft, self.challenge_highest.max(6) as usize);
        self.seq.push_n(BotAction::DpadRight, (card.index - 1) as usize);
        self.seq.push(BotAction::Confirm);
        self.seq.next()
    }

    pub(super) fn stop_unconfirmed_challenge(&mut self, index: i32) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(format!("未能确认已进入挑战卡 {index:02}，已停止周活动"));
        BotAction::Nothing
    }

    /// B was already requested on the list. Never navigate on blank transition frames.
    pub(super) fn handle_challenge_retreat(&mut self, wk: WkScreen, obs: &Observation) -> BotAction {
        let p = &obs.probes;
        let clear = !obs.evidence_stale && !obs.mostly_black && !p.loading_veto(true)
            && !p.dialog_panel_on_black && !p.unlabelled_popup_button
            && (obs.popup_buttons.is_empty() || (wk == WkScreen::EventsList && classify::list_controls_clear(obs)))
            && !has_ocr_ok_button(obs);
        if clear && wk == WkScreen::EventsList {
            self.clear_challenge_scan();
            self.challenge_attempts = 0;
            self.set_phase(WkPhase::Flow);
            let ready = p.has_pixels && p.weekly_list_focus == crate::probes::WeeklyListFocus::AiCard
                && has_match_tab_row(obs);
            return BotAction::Wait(if ready { 180 } else { 800 });
        }
        let elapsed = self.retreat_started.get_or_insert_with(Instant::now).elapsed();
        if elapsed >= Duration::from_secs(15) {
            return self.stop_challenge_probe("挑战清单返回后 15 秒未核实活动列表，已停止周活动");
        }
        if clear && p.has_pixels && self.attempts == 0 && elapsed >= Duration::from_secs(3)
            && ((wk == WkScreen::ChallengeList && Self::challenge_probe_context(obs))
                || (wk == WkScreen::EventSettings && obs.contains_joined("活动设置") && obs.contains_joined("返回"))
                || (wk == WkScreen::EventIntro && obs.contains_joined("返回") && obs.contains_joined("进入")))
        {
            self.attempts += 1;
            return BotAction::Back.with_wait(650);
        }
        self.note_decision("weekly_retreat_wait", "活动列表", "等待活动列表出现，暂不重复返回。");
        BotAction::Wait(300)
    }
}
