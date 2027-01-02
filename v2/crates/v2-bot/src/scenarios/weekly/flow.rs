use super::*;

impl WeeklyScenario {
    pub(super) fn reset_hub_position(&mut self) {
        self.hub_moves = 0;
        self.hub_focus_wait_since = None;
    }

    pub(super) fn stop_unverified_hub_focus(&mut self, note: &str) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(note.into());
        self.logs.push(format!("[周活动] {note}"));
        BotAction::Nothing
    }

    pub(super) fn wait_for_hub_focus(&mut self) -> BotAction {
        let since = self.hub_focus_wait_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(4) {
            return self.stop_unverified_hub_focus("活动入口焦点未确认，已停止，未继续按键");
        }
        BotAction::Wait(180)
    }

    /// Flow 阶段（菜单导航）。
    /// 返回 `Some(action)` = 已接管本轮，`None` = 交通用流程。
    pub(super) fn handle_flow(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
        home_verified: bool,
    ) -> Option<BotAction> {
        let wk_handled: Option<BotAction> = match wk {
            WkScreen::EventsList => {
                self.hub_step = 0;
                self.clear_challenge_scan();
                Some(self.enter_next_event(obs, cfg))
            }
            WkScreen::None if is_intro_detail_panel(obs) => Some(self.close_intro_details()),
            WkScreen::EventIntro => {
                if self.done_slots.contains(&self.slot_index) {
                    self.blacklist_escape += 1;
                    if self.blacklist_escape > 3 {
                        self.slot_index += 1;
                        self.blacklist_escape = 0;
                        self.set_phase(WkPhase::Flow);
                        return Some(BotAction::Wait(800));
                    }
                    return Some(BotAction::Back);
                }
                self.hub_step = 0;
                self.blacklist_escape = 0;
                self.set_phase(WkPhase::IntroPopups);
                Some(self.press_intro_enter(obs))
            }
            WkScreen::EventHome | WkScreen::TeamEffortHome => {
                self.hub_step = 0;
                if !home_verified {
                    self.note_decision("weekly_home_unstable", "周活动主页",
                        "已识别活动主页，正在等待下一帧确认仍是同一种活动主页。");
                    return Some(BotAction::Wait(800));
                }
                self.set_phase(WkPhase::AtHome);
                self.note_decision("weekly_home_verified", "周活动主页",
                    "已连续识别活动主页，下一步复核活动状态。");
                Some(BotAction::Wait(600))
            }
            WkScreen::EventSettings => {
                self.hub_step = 0;
                self.set_phase(WkPhase::Settings);
                Some(BotAction::Wait(800))
            }
            WkScreen::ChallengeList => {
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup => Some(self.handle_popup(obs)),
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                Some(self.handle_popup(obs))
            }
            // 赛事等级整页在阶段分派前接管。
            WkScreen::EventDifficulty => None,
            WkScreen::MatchHistory | WkScreen::AdvicePanel => Some(BotAction::Back),
            WkScreen::TeamConfirm => Some(self.handle_popup(obs)),
            WkScreen::RegionSelect | WkScreen::TeamSelect => {
                self.set_phase(WkPhase::IntroPopups);
                Some(BotAction::Wait(400))
            }
            WkScreen::SquadLineupEdit | WkScreen::AutoConfigOptions => {
                self.set_phase(WkPhase::MatchPlanSetup);
                Some(BotAction::Wait(400))
            }
            // RewardTrack is handled before phase dispatch.
            WkScreen::RewardTrack | WkScreen::None => None,
        };
        if let Some(a) = wk_handled {
            return Some(a);
        }
        match ml {
            MenuScreen::MainMenu => {
                Some(self.seq.enter_match_from_main_menu(obs))
            }
            MenuScreen::MatchHub => {
                // Confirmation owns its own wait. Never start scanning other
                // cards when the verified Activities A didn't advance.
                if self.hub_step != 0 {
                    return Some(self.stop_unverified_hub_focus("活动入口按 A 后仍停在比赛页，已停止"));
                }
                if obs.evidence_stale || obs.mostly_black || obs.hub_focus_needs_retry
                    || obs.focused_hub_slot.is_none() || obs.probes.unlabelled_popup_button
                    || !obs.popup_buttons.is_empty()
                {
                    return Some(self.wait_for_hub_focus());
                }
                if self.streak == 0 && self.hub_focus_wait_since.is_none() {
                    return Some(BotAction::Wait(500));
                }
                // Prefer the current physical gap. For an off-screen card,
                // the existing C title order may guide one move and re-read.
                let Some(plan) = crate::hub_tiles::plan_c_one_shot_move(
                    obs, obs.focused_hub_slot, "活动",
                ) else {
                    return Some(self.wait_for_hub_focus());
                };
                if plan.target_visible && plan.delta == 0
                    && plan.focused_title == "活动"
                    && obs.focused_hub_slot.is_some_and(|slot|
                        crate::hub_tiles::has_unique_activity_hub_title(obs, slot))
                {
                    self.reset_hub_position();
                    self.hub_step = 1;
                    self.logs.push("[周活动] 比赛页：焦点在「活动」磁贴，按 A 后核验页面".into());
                    self.hub_submitted = Some(Instant::now());
                    return Some(BotAction::Confirm);
                }
                if plan.delta == 0 {
                    return Some(self.wait_for_hub_focus());
                }
                if self.hub_moves >= 4 {
                    return Some(self.stop_unverified_hub_focus("活动入口多次移焦后未确认，已停止，未继续按键"));
                }
                self.hub_focus_wait_since = None;
                self.hub_moves += 1;
                let action = if plan.delta > 0 { BotAction::DpadRight } else { BotAction::DpadLeft };
                Some(action.with_wait(350))
            }
            MenuScreen::HasConfirm => None,
            _ => None,
        }
    }

    /// IntroPopups 阶段。
    pub(super) fn handle_intro_popups(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        let wk_handled: Option<BotAction> = match wk {
            WkScreen::EventIntro => Some(self.press_intro_enter(obs)),
            WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup => Some(self.handle_popup(obs)),
            WkScreen::ChallengeList => {
                self.logs.push("[每周活动] 入场成功：已识别挑战清单".into());
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventHome | WkScreen::TeamEffortHome => {
                self.logs.push("[每周活动] 入场成功：已识别活动主页".into());
                self.reset_intro_entry();
                self.set_phase(WkPhase::AtHome);
                Some(BotAction::Wait(600))
            }
            WkScreen::EventsList => {
                if !std::mem::take(&mut self.slot_entry_return_verified) {
                    self.seq.clear();
                    self.slot_press_queued = false;
                    self.set_phase(WkPhase::Flow);
                    return Some(BotAction::Wait(220));
                }
                if self.entry_retry_slot == Some(self.slot_index) {
                    self.entry_list_returns = self.entry_list_returns.saturating_add(1);
                    if self.entry_list_returns >= 3 {
                        let note = format!("周活动槽位 {} 连续 3 次入场未推进，已停止，避免反复进入同一活动", self.slot_index);
                        self.logs.push(format!("[周活动] {note}"));
                        self.stop_requested = true;
                        self.stop_reason = Some(note);
                        return Some(BotAction::Nothing);
                    }
                    self.logs.push(format!(
                        "[每周活动] 入场后仍返回活动列表：第 {} 张卡，准备重试（{}/3）",
                        self.slot_index + 1, self.entry_list_returns,
                    ));
                }
                self.set_phase(WkPhase::Flow);
                Some(BotAction::Wait(800))
            }
            WkScreen::RegionSelect | WkScreen::TeamSelect => {
                // 选择页：各按一次 Y 随机后直接 A 下一步（无确认键、不来回随机）。
                if !self.pick_random_pressed {
                    self.pick_random_pressed = true;
                    self.pick_same_frames = 0;
                    return Some(BotAction::PressY);
                }
                self.pick_same_frames += 1;
                if self.pick_same_frames < 2 {
                    return Some(BotAction::Wait(1400));
                }
                if self.pick_next_attempts < 3 {
                    self.pick_next_attempts += 1;
                    return Some(BotAction::Confirm);
                }
                self.pick_escapes += 1;
                if self.pick_escapes > 3 {
                    self.stop_requested = true;
                    self.stop_reason =
                        Some("周活动选项目录连续 4 次没能选中，已停止挂机".to_string());
                    return Some(BotAction::Nothing);
                }
                self.pick_random_pressed = false;
                self.pick_next_attempts = 0;
                Some(BotAction::Back)
            }
            WkScreen::TeamConfirm => Some(self.handle_popup(obs)),
            WkScreen::None if is_intro_detail_panel(obs) => Some(self.close_intro_details()),
            _ => None,
        };
        if let Some(a) = wk_handled {
            return Some(a);
        }
        // 已开赛（开赛链/比赛中/赛后弹窗链）：交通用流程。
        if matches!(
            ml,
            MenuScreen::MatchStartPage | MenuScreen::InMatch | MenuScreen::FullTime
        ) {
            return None;
        }
        if obs.contains_any(&["下一步", "OK", "确认", "进入"]) {
            return Some(self.handle_popup(obs));
        }
        self.attempts += 1;
        if self.attempts > 10 {
            self.logs.push("[每周活动] 等待入场超时：仍未识别到下一页，按 B 返回列表核验".into());
            self.entry_log_state = None;
            // Keep the pending-entry phase so an observed return counts toward its retry budget.
            self.attempts = 0;
            return Some(BotAction::Back.with_wait(2200));
        }
        self.note_entry_state(EntryLogState::WaitingForPage, "尚未识别到下一页，继续观察");
        Some(BotAction::Wait(1500))
    }

    /// AtHome 阶段。
    pub(super) fn handle_at_home(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        match wk {
            WkScreen::TeamEffortHome => {
                if is_activity_completed(obs) {
                    return Some(self.retire_completed_event());
                }
                // 阵容挑战主页无积分/主要奖励栏：跳过活动设置核验直接开赛。
                self.set_phase(WkPhase::LaunchReady);
                Some(BotAction::Wait(400))
            }
            WkScreen::EventHome => {
                if is_main_reward_done(obs) {
                    return Some(self.review_reward(obs));
                }
                self.set_phase(WkPhase::Settings);
                self.note_decision("weekly_open_settings", "周活动主页", "准备打开活动设置复核难度和控制选项。");
                Some(BotAction::PressX)
            }
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                Some(self.handle_popup(obs))
            }
            WkScreen::ChallengeList => {
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventSettings => {
                self.set_phase(WkPhase::Settings);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventsList => {
                self.set_phase(WkPhase::Flow);
                Some(BotAction::Wait(800))
            }
            _ => None,
        }
    }


    /// LaunchReady 阶段：A 前往比赛（焦点归位档位递增）。
    pub(super) fn handle_launch_ready(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        match wk {
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                return Some(self.handle_popup(obs));
            }
            WkScreen::MatchHistory => {
                // A 落在比赛历史页：归位档位递增，B 退回主页再试。
                self.launch_nudge = (self.launch_nudge + 1).min(3);
                return Some(BotAction::Back);
            }
            WkScreen::AdvicePanel => {
                // A 落在建议上：归位第一档改用上×2。
                self.focus_miss_at_advice = true;
                self.launch_nudge = (self.launch_nudge + 1).min(3);
                return Some(BotAction::Back);
            }
            WkScreen::EventsList => {
                self.set_phase(WkPhase::Flow);
                return Some(BotAction::Wait(800));
            }
            WkScreen::TeamEffortHome | WkScreen::EventHome => {
                if wk == WkScreen::EventHome && is_main_reward_done(obs) {
                    return Some(self.review_reward(obs));
                }
                if wk == WkScreen::TeamEffortHome && is_activity_completed(obs)
                {
                    return Some(self.retire_completed_event());
                }
                if wk == WkScreen::TeamEffortHome && obs.probes.weekly_plan_badge {
                    self.plan_fix_attempts += 1;
                    if self.plan_fix_attempts > 3 {
                        self.stop_requested = true;
                        self.stop_reason =
                            Some("阵容挑战比赛计划连续 3 次自动修复失败，已停止挂机".to_string());
                        return Some(BotAction::Nothing);
                    }
                    self.set_phase(WkPhase::MatchPlanSetup);
                    self.plan_step = PlanStep::Waiting;
                    self.plan_attempts = 0;
                    return Some(BotAction::PressY);
                }
            }
            _ => return None,
        }
        // 已开赛（开赛链/比赛中/赛后弹窗链）：交通用流程，赛后回主页自动循环。
        if matches!(
            ml,
            MenuScreen::MatchStartPage | MenuScreen::InMatch | MenuScreen::FullTime
        ) {
            self.set_phase(WkPhase::Flow);
            self.launch_nudge = 0;
            return None;
        }
        self.attempts += 1;
        if self.attempts > 5 {
            self.set_phase(WkPhase::Flow);
            return Some(BotAction::Back);
        }
        // 开赛前的焦点归位档位：0=直接 A；1=上×1；2=左×2+上×2；3=左×4+上×6。
        // 建议面板实证后第一档改用上×2。
        if !Seq::current_menu(obs) {
            return Some(BotAction::Wait(350));
        }
        if self.launch_nudge == 0 && Self::launch_target(obs) {
            return Some(BotAction::Confirm);
        }
        let (left, up) = match self.launch_nudge {
            1 => (0, if self.focus_miss_at_advice { 2 } else { 1 }),
            2 => (2, 2),
            _ => (4, 6),
        };
        Some(self.seq.align_launch(left, up))
    }

    pub(super) fn launch_target(obs: &Observation) -> bool {
        obs.contains_joined("前往比赛") && (!obs.probes.has_pixels || obs.probes.league_go_match_focused)
    }


    /// Handoff 阶段：到中性页（主菜单/比赛页）后交出接力目标。
    /// C# `HandleHandoffAsync` 同款：确认框先 B 尝试取消，3 次后按 A（视为
    /// 确认退出）；其它页只管 B 退，8 次仍回不去也照样交班（目标模块自带 B 逃生）。
    /// 绝不在未知落点盲按 A——旧实现 3 次 Back 无果后直接 Confirm，落点页未知。
    pub(super) fn handle_handoff(&mut self, ml: MenuScreen, obs: &Observation) -> Option<BotAction> {
        if self.handoff_done {
            return Some(BotAction::Nothing);
        }
        if matches!(ml, MenuScreen::MainMenu | MenuScreen::MatchHub) {
            // 活动列表的词会干扰目标模块的界面判定，绝不在列表上直接交班。
            return None;
        }
        if ml == MenuScreen::HasConfirm {
            // 返回途中的确认框：先 B 尝试取消，3 次后按 A（视为确认退出）。
            self.attempts += 1;
            if self.attempts <= 3 {
                return Some(BotAction::Back);
            }
            return Some(self.handle_popup(obs));
        }
        if has_ok_button(obs) {
            // 盖在已知页上的单键弹窗：按弹窗规则推进（有取消先上移再 A）。
            return Some(self.handle_popup(obs));
        }
        self.attempts += 1;
        if self.attempts > 8 {
            // 退出受阻也照样交班：目标模块自带 B 逃生，绝不停在原地。
            self.handoff_force = true;
            return Some(BotAction::Nothing);
        }
        Some(BotAction::Back)
    }
}
