use super::*;

impl StudScenario {
    pub(super) fn train_go_my_team(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::AcquiredPopup if verified_player_receipt(obs) => BotAction::Confirm,
            StudScreen::SkillResult if verified_skill_receipt(obs) => BotAction::Confirm,
            StudScreen::SkillConfirm | StudScreen::PaymentConfirm
                if !obs.evidence_stale && !obs.mostly_black && obs.probes.has_pixels
                    && obs.probes.stud_transaction_focus.is_some() && self.transaction_sent_at.is_none()
                => BotAction::Back.with_wait(800),
            StudScreen::SkillItemSelect => BotAction::Back,
            StudScreen::PostAcquireDetail => BotAction::Confirm,
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions
            | StudScreen::ContractHome | StudScreen::ContractPlayerList
            | StudScreen::SortPopup | StudScreen::ContractDetail
            | StudScreen::PositionFilter | StudScreen::TrainingFilter
            | StudScreen::RatingFilter | StudScreen::SkillTraining => BotAction::Back,
            StudScreen::MyTeamHome => {
                self.phase = Phase::TrainGoPlayers;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::MainMenu => self.step_main_menu(obs, "我的球队"),
            StudScreen::Unknown if Self::is_other_module_menu(obs) => {
                BotAction::Back.with_wait(1200)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_go_players(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => BotAction::Back,
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::MyTeamHome => {
                let action = Self::enter_submenu_tile(screen, obs, "球员");
                if matches!(action, BotAction::Wait(_)) {
                    self.review_reason = Some(if obs.probes.stud_submenu_focus_x.is_none() || obs.probes.stud_submenu_focus_y.is_none() {
                        "子菜单未核实当前卡片焦点边框"
                    } else {
                        "子菜单焦点卡片标题未命中目标列表"
                    });
                }
                action
            }
            StudScreen::MainMenu => {
                self.phase = Phase::TrainGoMyTeam;
                BotAction::Wait(200)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_open_action(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::ActionMenu => {
                self.phase = Phase::TrainOpenFilter;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainOpenFilter;
                if obs.probes.has_pixels { BotAction::PressX.with_wait(1000) } else { BotAction::PressX }
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_open_filter(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // The X tap may have been ignored. Re-enter via the list stage
            // instead of waiting 90 seconds or confirming the first player.
            StudScreen::SquadList => {
                if self.training_entry_retries >= 2 {
                    return self.abort("球员列表动作菜单未打开");
                }
                self.training_entry_retries += 1;
                self.phase = Phase::TrainOpenAction;
                BotAction::Wait(500)
            }
            StudScreen::Filter => {
                self.training_entry_retries = 0;
                self.phase = Phase::TrainFilterReset;
                BotAction::Wait(300)
            }
            StudScreen::ActionMenu => {
                self.training_entry_retries = 0;
                // 动作：下×2（筛选）→ A。
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm });
                self.phase = Phase::TrainFilterReset;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_filter_reset(&mut self, screen: StudScreen, train_goalkeepers: bool) -> BotAction {
        match screen {
            StudScreen::PositionFilter => {
                self.phase = Phase::TrainPositionSelect;
                BotAction::Wait(300)
            }
            StudScreen::TrainingFilter => {
                self.phase = Phase::TrainTrainingSelect;
                BotAction::Wait(300)
            }
            StudScreen::RatingFilter => {
                self.phase = Phase::TrainRatingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if !self.filter_reset {
                    self.filter_reset = true;
                    return BotAction::PressY;
                }
                self.phase = if train_goalkeepers {
                    Phase::TrainFilterTraining
                } else {
                    Phase::TrainFilterPosition
                };
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn step_filter_target(
        &mut self,
        obs: &Observation,
        label: &str,
        fallback_down: usize,
    ) -> BotAction {
        if let Some((action, steps)) = filter_focus_plan(obs, label) {
            self.filter_plan_misses = 0;
            if steps > 1 && matches!(action, BotAction::DpadUp | BotAction::DpadDown) {
                self.seq.push_n(action.clone(), steps);
                return self.seq.next().unwrap_or(action);
            }
            return action;
        }
        if obs.probes.has_pixels && self.filter_plan_misses < 4 {
            self.filter_plan_misses += 1;
            return BotAction::Wait(180);
        }
        self.filter_plan_misses = 0;
        self.seq.push_n(BotAction::DpadUp, 9);
        self.seq.push_n(BotAction::DpadDown, fallback_down);
        self.seq.push(BotAction::Confirm);
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    pub(super) fn train_filter_position(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PositionFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainPositionSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "最佳位置", 3),
            _ => self.wait(),
        }
    }

    pub(super) fn train_position_select(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.position_started = false;
                self.phase = Phase::TrainFilterTraining;
                BotAction::Wait(500)
            }
            StudScreen::PositionFilter => {
                if !self.position_started {
                    self.position_started = true;
                    self.position_index = 0;
                    // 归顶到 GK（不选 GK），随后逐项选择其余 12 类。
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if self.position_index < 12 {
                    self.seq.push(BotAction::DpadDown);
                    self.seq.push(BotAction::Confirm);
                    self.position_index += 1;
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                self.seq.push(BotAction::Back);
                self.position_started = false;
                self.phase = Phase::TrainFilterTraining;
                self.seq.next().unwrap_or(BotAction::Back)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_filter_training(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainTrainingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "培育", 9),
            _ => self.wait(),
        }
    }

    pub(super) fn train_training_select(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Wait(500)
            }
            StudScreen::TrainingFilter => {
                if obs.probes.stud_training_uncompleted_selected && !obs.evidence_stale {
                    self.phase = Phase::TrainTrainingConfirm;
                    return BotAction::Confirm;
                }
                if !self.training_seek_started {
                    self.training_seek_started = true;
                    self.training_seek_steps = 0;
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                let selected = if obs.probes.has_pixels {
                    obs.probes.stud_training_uncompleted_selected
                } else {
                    obs.contains_joined("未完成培育")
                };
                if selected {
                    self.phase = Phase::TrainTrainingConfirm;
                    return BotAction::Confirm;
                }
                if self.training_seek_steps >= 15 {
                    self.training_seek_started = false;
                    self.phase = Phase::TrainFilterRating;
                    return BotAction::Back;
                }
                self.training_seek_steps += 1;
                BotAction::DpadDown
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_training_confirm(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Wait(300)
            }
            StudScreen::TrainingFilter => {
                self.training_seek_started = false;
                self.phase = Phase::TrainFilterRating;
                BotAction::Back
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_filter_rating(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::RatingFilter => {
                self.filter_plan_misses = 0;
                self.phase = Phase::TrainRatingSelect;
                BotAction::Wait(300)
            }
            StudScreen::Filter => self.step_filter_target(obs, "球员评价", 10),
            _ => self.wait(),
        }
    }

    pub(super) fn train_rating_select(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::Filter => {
                self.rating_started = false;
                self.phase = Phase::TrainFilterComplete;
                BotAction::Wait(500)
            }
            StudScreen::RatingFilter => {
                if !self.rating_started {
                    self.rating_started = true;
                    self.rating_moved = false;
                    self.rating_selected = false;
                    // 归顶 → 下×4（最后一档，一颗星）。
                    self.seq.push_n(BotAction::DpadUp, 9);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if !self.rating_moved {
                    self.rating_moved = true;
                    self.seq.push_n(BotAction::DpadDown, 4);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                if !self.rating_selected {
                    self.rating_selected = true;
                    self.seq.push(BotAction::Confirm);
                    return self.seq.next().unwrap_or(BotAction::Nothing);
                }
                self.seq.push(BotAction::Back);
                self.rating_started = false;
                self.phase = Phase::TrainFilterComplete;
                self.seq.next().unwrap_or(BotAction::Back)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_filter_complete(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            // A premature confirm can open the first detail before the
            // filtered list was seen. Return and initialize its quota/index.
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => {
                self.phase = Phase::TrainApplied;
                BotAction::Back
            }
            StudScreen::SquadList => {
                self.phase = Phase::TrainApplied;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "完成") {
                    if action.is_confirm() {
                        self.phase = Phase::TrainApplied;
                        return if obs.probes.has_pixels { action.with_wait(1000) } else { action };
                    }
                    return action;
                }
                if obs.probes.has_pixels {
                    return if !obs.evidence_stale && !obs.mostly_black && has_filter_done_button(obs) {
                        BotAction::DpadDown
                    } else { BotAction::Wait(150) };
                }
                // 筛选完成：下移光标至「完成」→ A 应用。
                self.seq.push_n(BotAction::DpadDown, 20);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainApplied;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_applied(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail | StudScreen::PlayerActions => BotAction::Back,
            StudScreen::Filter => {
                if let Some(action) = filter_focus_action(obs, "完成") {
                    return if action.is_confirm() && obs.probes.has_pixels { action.with_wait(1000) } else { action };
                }
                if obs.probes.has_pixels {
                    return if !obs.evidence_stale && !obs.mostly_black && has_filter_done_button(obs) {
                        BotAction::DpadDown
                    } else { BotAction::Wait(150) };
                }
                // A 没点到「完成」：再下移饱和后按一次。
                self.seq.push_n(BotAction::DpadDown, 8);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            StudScreen::SquadList => {
                if self.train_remaining == 0 && !self.train_all {
                    return self.finish_training(TrainingEnd::QuotaMet);
                }
                if self.train_all {
                    let visible = read_visible_player_count(obs);
                    self.train_remaining = visible.unwrap_or(50).clamp(0, 50).min((50-self.trained_runs).max(0));
                    self.list_player_count = self.train_remaining;
                    self.list_count_exact = visible.is_some();
                    if self.train_remaining == 0 {
                        return self.finish_training(TrainingEnd::ListExhausted);
                    }
                } else {
                    if let Some(v) = read_visible_player_count(obs) {
                        self.list_player_count = v.max(0);
                        self.list_count_exact = true;
                    }
                    if self.list_count_exact && self.list_player_count == 0 {
                        return self.finish_training(TrainingEnd::ListExhausted);
                    }
                }
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(500)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_pick_player(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerDetail;
                BotAction::Wait(300)
            }
            StudScreen::Filter => {
                self.phase = Phase::TrainApplied;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                self.begin_card();
                self.skill_result_recorded = false;
                self.skill_overlay_rechecked = false;
                self.skill_slot_empty = false;
                self.skill_completed = false;
                self.slot_probe_tries = 0;
                if self.player_index > 0 {
                    let up = (self.player_index + 1).min(9) as usize;
                    self.seq.push_n(BotAction::DpadUp, up);
                    self.seq
                        .push_n(BotAction::DpadDown, self.player_index as usize);
                    self.seq.push(if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm });
                    self.phase = Phase::TrainPlayerDetail;
                    self.seq.next().unwrap_or(BotAction::Nothing)
                } else {
                    self.phase = Phase::TrainPlayerDetail;
                    if obs.probes.has_pixels { BotAction::Confirm.with_wait(1000) } else { BotAction::Confirm }
                }
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_player_detail(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::PlayerActions => {
                self.phase = Phase::TrainPlayerActions;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                // A 没进详情：回选人重试。
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(500)
            }
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerActions;
                if obs.probes.has_pixels { BotAction::PressX.with_wait(1000) } else { BotAction::PressX }
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_player_actions(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillPage;
                BotAction::Wait(300)
            }
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainPlayerDetail;
                BotAction::Wait(300)
            }
            StudScreen::PlayerActions => {
                // 球员动作：上×9 归位 → 下×2（技巧训练）→ A。
                if !obs.probes.stud_player_actions_first_focused {
                    self.seq.push_n(BotAction::DpadUp, 9);
                }
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainSkillPage;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_page(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::PlayerActions => {
                self.phase = Phase::TrainPlayerActions;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                if !self.skill_slot_empty {
                    self.skill_slot_empty = has_empty_skill_slot(obs);
                    if !self.skill_slot_empty {
                        self.slot_probe_tries += 1;
                        if self.slot_probe_tries <= 3 {
                            // 过场帧未渲染完，重探。
                            return BotAction::Wait(500);
                        }
                        // 5 个附加技巧槽都没有蓝色加号：B 退出，换下一名。
                        self.phase = Phase::TrainSkillBackDetail;
                        return BotAction::Back;
                    }
                }
                self.phase = Phase::TrainSkillItem;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_item(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SkillConfirm => {
                self.phase = Phase::TrainSkillConfirm;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillPage;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                // 选择物品：上 → 右（随机）→ A。
                self.seq.push(BotAction::DpadUp);
                self.seq.push(BotAction::DpadRight);
                self.seq.push(BotAction::Confirm);
                self.phase = Phase::TrainSkillConfirm;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_confirm(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::SkillResult => {
                self.phase = Phase::TrainSkillResult;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::SkillConfirm => {
                self.verify_transaction(obs, Phase::TrainSkillResult)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_result(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        if self.skill_result_recorded && matches!(screen, StudScreen::SkillConfirm | StudScreen::SkillItemSelect) {
            return self.abort("技巧已记录，返回途中再次出现消耗窗口，已停止以免重复训练");
        }
        if self.transaction_sent_at.is_some() && screen != StudScreen::SkillResult {
            return self.await_transaction_receipt();
        }
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            StudScreen::SkillConfirm => {
                self.phase = Phase::TrainSkillConfirm;
                BotAction::Wait(300)
            }
            StudScreen::SkillItemSelect => {
                self.phase = Phase::TrainSkillItem;
                BotAction::Wait(300)
            }
            StudScreen::SkillResult => {
                // Slot text can bleed through the opening result animation.
                // Re-read once before dismissing or recording this card.
                if self.transaction_sent_at.is_some() && !self.skill_overlay_rechecked
                    && obs.contains_joined("技巧槽") && (is_skill_result(obs) || expected_skill_ok(obs))
                {
                    self.skill_overlay_rechecked = true;
                    return BotAction::Wait(180);
                }
                if !(verified_skill_receipt(obs) || ((self.transaction_sent_at.is_some()
                    || self.skill_result_recorded) && expected_skill_ok(obs))) {
                    return self.await_transaction_receipt();
                }
                self.transaction_review_since = None;
                let identity = (read_skill_result_name(obs), random_skill_stock(obs));
                if self.skill_result_recorded {
                    if self.close_attempts >= 3 {
                        return self.abort("技巧已记录，三次确认后结果页仍未关闭，请手动关闭后核对进度");
                    }
                    let changed = self.result_identity.0.as_ref().zip(identity.0.as_ref()).is_some_and(|(a,b)| a != b)
                        || self.result_identity.1.zip(identity.1).is_some_and(|(a,b)| a != b);
                    if changed {
                        self.result_identity = identity;
                        return BotAction::Wait(180);
                    }
                } else if self.transaction_sent_at.take().is_some() {
                    self.result_identity = identity;
                    self.skill_result_recorded = true;
                    self.skill_completed = true;
                    if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
                    let name =
                        self.result_identity.0.clone().unwrap_or_else(|| "未知技巧".to_string());
                    *self.skill_results.entry(name).or_insert(0) += 1;
                    // Only format when a new receipt arrives, never per frame.
                    let mut skills: Vec<_> = self.skill_results.iter().collect();
                    skills.sort_unstable_by_key(|(name, _)| *name);
                    self.skill_summary = skills.into_iter().map(|(name, count)| format!("{name} ×{count}"))
                        .collect::<Vec<_>>().join(" · ");
                }
                if self.skill_result_recorded { self.close_attempts += 1; }
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Confirm
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_back_page(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackDetail;
                BotAction::Back
            }
            StudScreen::SkillResult => {
                self.phase = Phase::TrainSkillResult;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn train_skill_back_detail(&mut self, screen: StudScreen) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainSkillBackList;
                BotAction::Back
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            _ => self.wait(),
        }
    }

    pub(super) fn credit_training(&mut self) {
        self.skill_completed = false;
        self.trained_runs += 1;
        self.consecutive_skips = 0;
        if self.train_remaining > 0 {
            self.train_remaining -= 1;
        }
    }

    pub(super) fn train_skill_back_list(&mut self, screen: StudScreen, obs: &Observation) -> BotAction {
        match screen {
            StudScreen::TrainingPlayerDetail => {
                self.phase = Phase::TrainSkillBackDetail;
                BotAction::Wait(300)
            }
            StudScreen::SkillTraining => {
                self.phase = Phase::TrainSkillBackPage;
                BotAction::Wait(300)
            }
            StudScreen::SquadList => {
                let visible = read_visible_player_count(obs);
                if let Some(v) = visible {
                    self.list_player_count = v.max(0);
                    self.list_count_exact = true;
                }
                if self.skill_completed {
                    self.credit_training();
                    // Trained player leaves the filtered "未完成培育" list, so the
                    // next card shifts into the same slot (normally index 0).
                    if visible.is_none() && self.list_player_count > 0 {
                        self.list_player_count -= 1;
                    }
                } else {
                    // Skipped player stays in the list; advance past it.
                    self.player_index += 1;
                    self.consecutive_skips += 1;
                }
                if self.train_remaining <= 0 {
                    let outcome = if !self.train_all { TrainingEnd::QuotaMet }
                        else if self.list_count_exact { TrainingEnd::ListExhausted }
                        else { TrainingEnd::UnverifiedEnd };
                    return self.finish_training(outcome);
                }
                if self.list_count_exact && self.list_player_count == 0 {
                    return self.finish_training(TrainingEnd::ListExhausted);
                }
                if self.list_player_count > 0 && self.player_index >= self.list_player_count {
                    return self.finish_training(if self.list_count_exact { TrainingEnd::ListExhausted } else { TrainingEnd::UnverifiedEnd });
                }
                if !self.list_count_exact
                    && self.consecutive_skips >= MAX_CONSECUTIVE_SKIPS_WHEN_COUNT_UNKNOWN
                {
                    return self.finish_training(TrainingEnd::UnverifiedEnd);
                }
                self.phase = Phase::TrainPickPlayer;
                BotAction::Wait(800)
            }
            _ => self.wait(),
        }
    }
}
