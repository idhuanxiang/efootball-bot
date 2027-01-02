use super::*;

impl WeeklyScenario {
    /// 进入当前槽位活动（C# `EnterNextEventAsync`）：
    /// 下×1（页签行→卡行）→ 饱和左移 → 略过已核验槽位 → 右×槽位 → A。
    pub(super) fn enter_next_event(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.plan_fix_attempts = 0;
        self.completed_retreats = 0;
        // v2.8 list behavior: skip a visibly checked card without opening it.
        // This does not change the separate reward check inside an activity.
        self.pixel_list_seen |= obs.probes.has_pixels;
        if self.pixel_list_seen && !obs.probes.has_pixels {
            return self.wait_for_tail();
        }
        while self.slot_index < 6 {
            let slot = self.slot_index;
            if self.done_slots.contains(&slot) {
                self.slot_index += 1;
            } else if !obs.evidence_stale && !obs.mostly_black
                && slot < 4
                && (!self.pixel_list_seen || (slot < 3 && obs.probes.weekly_list_card_edge == Some(0)))
                && obs.probes.weekly_card_green_checks[slot as usize]
            {
                self.done_slots.insert(slot);
                self.slot_index += 1;
                let (cards, badges) = crate::visual_signals::weekly(obs);
                let basis = if badges & (1 << slot) != 0 { " · 卡片与奖励标记均吻合" }
                    else if cards & (1 << slot) != 0 { " · 卡片位置吻合" } else { "" };
                self.logs.push(format!("[周活动] 活动列表：第 {} 张卡有绿勾，跳过{basis}", slot + 1));
            } else {
                break;
            }
        }
        if self.slot_index >= 3 && self.pixel_list_seen {
            if let Some(last) = self.final_card_submitted {
                if !(0..=last).all(|slot| self.done_slots.contains(&slot)) {
                    return self.stop_last_card("末张活动卡尚未核验完成，已停止，未接力");
                }
                return self.finish_from_last_card(obs, cfg);
            }
            if self.slot_index >= 6 {
                return self.stop_last_card("已核验六张活动卡，仍未确认列表末端，已停止");
            }
            return self.verify_tail_card(obs);
        }
        if self.slot_index >= 4 {
            return self.finish_all_events(cfg);
        }
        if self.entry_retry_slot != Some(self.slot_index) {
            self.entry_retry_slot = Some(self.slot_index);
            self.entry_list_returns = 0;
        }
        self.reset_intro_entry();
        self.logs.push(format!(
            "[每周活动] 活动列表：准备进入第 {} 张活动卡，等待入场页面",
            self.slot_index + 1
        ));
        // The Windows list guard has already verified the highlight is on a card.
        if !obs.probes.has_pixels {
            self.seq.push(BotAction::DpadDown);
        }
        // Activity artwork rotates weekly. Keep homing independent of card edges.
        self.seq.push_n(BotAction::DpadLeft, 6);
        if self.slot_index > 0 {
            self.seq
                .push_n(BotAction::DpadRight, self.slot_index as usize);
        }
        self.seq.push(BotAction::Confirm);
        self.slot_press_queued = true;
        self.set_phase(WkPhase::IntroPopups);
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    pub(super) fn stop_last_card(&mut self, reason: &str) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(reason.into());
        BotAction::Nothing
    }

    pub(super) fn wait_for_tail(&mut self) -> BotAction {
        self.final_card_waits += 1;
        if self.final_card_waits >= 12 {
            return self.stop_last_card("未核实活动卡焦点移动，已停止，未跳过当前活动");
        }
        BotAction::Wait(220)
    }

    // Only the verified AI card row can request a left move. A missing
    // position and a swallowed Right share one retry for the same target.
    pub(super) fn retry_tail_or_wait(&mut self, obs: &Observation) -> BotAction {
        self.tail.settling = None;
        if self.final_card_waits >= 11 && self.tail.from.is_some() && !self.tail.retried
            && obs.probes.weekly_list_focus == crate::probes::WeeklyListFocus::AiCard
            && !obs.evidence_stale && !obs.mostly_black && !obs.probes.loading_veto(true)
            && obs.probes.has_pixels && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button && classify::list_controls_clear(obs)
        {
            self.tail = TailScan { retried: true, left_moves: 1, ..Default::default() };
            self.final_card_waits = 0;
            self.logs.push(format!("[周活动] 未核实右移，返回首卡后重新定位第 {} 张活动卡一次", self.slot_index + 1));
            return BotAction::DpadLeft.with_wait(180);
        }
        self.wait_for_tail()
    }

    // The end marker means rightmost, not slot four. Start from the verified
    // first card and advance only after each Right has a settled visual receipt.
    pub(super) fn verify_tail_card(&mut self, obs: &Observation) -> BotAction {
        let Some(pos) = obs.probes.weekly_list_position else { return self.retry_tail_or_wait(obs) };
        let last = obs.probes.weekly_list_card_edge == Some(3);
        if let Some(from) = self.tail.from {
            let moved = pos.column == from.column + 1
                || (pos.column == from.column && pos.column > 0 && pos.distance(from) >= 14);
            if !moved {
                return self.retry_tail_or_wait(obs);
            }
            if !self.tail.settling.is_some_and(|(prev, edge)| {
                edge == last && prev.column == pos.column && prev.distance(pos) <= 5
            }) {
                let first_receipt = self.tail.settling.is_none();
                self.tail.settling = Some((pos, last));
                // A verified movement on the last observation deserves its
                // normal second frame; a fluctuating receipt cannot renew the budget.
                if first_receipt && self.final_card_waits == 11 {
                    // An intervening unknown focus clears settling, but must
                    // not renew the last sample allowance on each flicker.
                    self.final_card_waits += 1;
                    return BotAction::Wait(220);
                }
                if self.final_card_waits >= 11 { return self.retry_tail_or_wait(obs); }
                return self.wait_for_tail();
            }
            self.tail.index += 1;
            self.tail.settling = None;
            self.final_card_waits = 0;
        } else if obs.probes.weekly_list_card_edge != Some(0) || pos.column != 0 {
            if self.tail.left_moves >= 6 { return self.wait_for_tail(); }
            self.tail.left_moves += 1;
            return BotAction::DpadLeft.with_wait(180);
        }
        if self.tail.index < self.slot_index {
            if last {
                return self.stop_last_card("活动列表提前到达末端，未确认目标卡，已停止");
            }
            self.tail.from = Some(pos);
            return BotAction::DpadRight.with_wait(180);
        }
        self.tail = TailScan::default();
        self.reset_intro_entry();
        if self.entry_retry_slot != Some(self.slot_index) {
            self.entry_retry_slot = Some(self.slot_index);
            self.entry_list_returns = 0;
        }
        self.slot_submitted = Some(Instant::now());
        self.final_card_submitted = last.then_some(self.slot_index);
        self.set_phase(WkPhase::IntroPopups);
        self.logs.push(format!("[周活动] 已定位第 {} 张活动卡{}，进入详情核验",
            self.slot_index + 1, if last { "（末张）" } else { "" }));
        BotAction::Confirm
    }

    pub(super) fn finish_from_last_card(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        use crate::probes::WeeklyListFocus::AiCard;
        if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_list_focus != AiCard
        {
            self.final_card_waits += 1;
            if self.final_card_waits >= 12 {
                return self.stop_last_card("周活动已完成，但未核验到第一张卡焦点");
            }
            return BotAction::Wait(220);
        }
        if obs.probes.weekly_list_card_edge == Some(0) {
            return self.finish_all_events(cfg);
        }
        if self.final_card_return_moves >= 6 {
            return self.stop_last_card("周活动已完成，但未核验到第一张卡焦点");
        }
        self.final_card_return_moves += 1;
        BotAction::DpadLeft.with_wait(180)
    }



    pub(super) fn note_entry_state(&mut self, state: EntryLogState, message: &str) {
        if self.entry_log_state != Some(state) {
            self.logs.push(format!("[每周活动] 活动介绍页：{message}"));
            self.entry_log_state = Some(state);
        }
    }

    pub(super) fn reset_intro_entry(&mut self) {
        self.intro_moves = 0;
        self.intro_submissions = 0;
        self.intro_pending = None;
        self.intro_back_pending = None;
    }

    pub(super) fn stop_intro_entry(&mut self, reason: &str) -> BotAction {
        self.stop_requested = true;
        let note = format!("每周活动介绍页：{reason}，已停止，未继续按键");
        self.logs.push(format!("[每周活动] {note}"));
        self.stop_reason = Some(note);
        self.intro_pending = None;
        self.intro_back_pending = None;
        BotAction::Nothing
    }

    pub(super) fn press_intro_enter(&mut self, obs: &Observation) -> BotAction {
        use crate::probes::WeeklyIntroFocus;
        if obs.evidence_stale || obs.mostly_black {
            return BotAction::Wait(250);
        }
        let focus = obs.probes.weekly_intro_focus;
        if focus == WeeklyIntroFocus::Detail {
            if self.intro_moves >= 2 {
                return self.stop_intro_entry("焦点仍在「详情」");
            }
            self.intro_moves += 1;
            self.note_entry_state(EntryLogState::DetailsFocused, "焦点在「详情」，先上移，再看焦点");
            return BotAction::DpadUp;
        }
        if self.intro_submissions >= 2
            || (self.intro_submissions > 0 && focus != WeeklyIntroFocus::Enter)
        {
            return self.stop_intro_entry("按 A 后未识别到下一页");
        }
        self.intro_submissions += 1;
        self.intro_pending = Some((Instant::now(), false));
        if focus == WeeklyIntroFocus::Enter {
            self.note_entry_state(EntryLogState::EnterFocused, "已识别「进入」高亮，按 A 后观察下一页");
        } else {
            self.note_entry_state(EntryLogState::FocusUnclear, "介绍页已识别，焦点不明确，试按一次 A");
        }
        BotAction::Confirm.with_wait(INTRO_RECHECK_MS)
    }

    // Known destinations can proceed immediately. A weak/blank frame is not a
    // wrong destination. Keep the old settling budget before retrying.
    pub(super) fn verify_intro_entry(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if let Some(started) = self.intro_back_pending {
            if fresh && matches!(wk, WkScreen::EventIntro | WkScreen::EventsList) {
                self.intro_back_pending = None;
                return None;
            }
            if started.elapsed() >= Duration::from_secs(6) {
                return Some(self.stop_intro_entry("按 B 后未确认返回"));
            }
            return Some(BotAction::Wait(250));
        }
        let (started, detail_seen) = self.intro_pending?;
        let age = started.elapsed();
        // A verified informational OK is already the destination. Keep ambiguous
        // and two-choice prompts out of this shortcut, including stale frames.
        if fresh && wk == WkScreen::TeamConfirm
            && Self::ordinary_popup_choice(obs, true).0.is_confirm()
        {
            self.reset_intro_entry();
            return Some(self.handle_popup_with_page(obs, Some(wk)));
        }
        if fresh && is_intro_destination(wk) {
            self.reset_intro_entry();
            return None;
        }
        if fresh && wk == WkScreen::None && is_intro_detail_panel(obs) {
            if detail_seen && age >= Duration::from_millis(650) {
                self.intro_pending = None;
                self.intro_back_pending = Some(Instant::now());
                return Some(self.close_intro_details());
            }
            self.intro_pending = Some((started, true));
        } else {
            self.intro_pending = Some((started, false));
        }
        if fresh && age >= Duration::from_millis(2500)
            && matches!(wk, WkScreen::EventIntro | WkScreen::EventsList)
        {
            self.intro_pending = None;
            return None;
        }
        if age >= Duration::from_secs(8) {
            return Some(self.stop_intro_entry("按 A 后未确认到达下一页"));
        }
        Some(BotAction::Wait(250))
    }

    pub(super) fn close_intro_details(&mut self) -> BotAction {
        self.logs.push("[周活动] 确认是活动说明页，按 B 关闭并重新确认「进入」焦点".into());
        BotAction::Back.with_wait(2200)
    }

    /// 活动已完成 → 拉黑槽位并返回列表换下一个（C# `RetireCompletedEventAsync`）。
    pub(super) fn retire_completed_event(&mut self) -> BotAction {
        self.done_slots.insert(self.slot_index);
        if self.slot_index >= 3 {
            self.final_card_waits = 0;
        }
        self.logs.push(format!(
            "[周活动] 槽位 {} 主要奖励/活动已完成，B 返回活动列表换下一个",
            self.slot_index
        ));
        self.set_phase(WkPhase::Retreating);
        BotAction::Back
    }

}
