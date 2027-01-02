use super::*;

impl WeeklyScenario {
    /// 单场周活动「选择赛事等级」整页导航，独立于活动设置下拉状态。
    pub(super) fn handle_event_difficulty(&mut self, obs: &Observation, wanted: &str, verify_timeout: Duration) -> BotAction {
        if obs.evidence_stale || obs.mostly_black {
            return BotAction::Wait(300);
        }
        if has_ocr_ok_button(obs) || obs.merged_words().iter().any(|w| {
            cy(w) < 0.85 && norm(&w.text).replace('0', "O").eq_ignore_ascii_case("OK")
        }) {
            self.difficulty_moves.clear();
            self.difficulty_modal_polls = 0;
            self.difficulty_modal_deadline = None;
            self.difficulty_modal_submitted = false;
            self.logs.push("[周活动] 选择赛事等级·说明弹窗 OK".to_string());
            return BotAction::Confirm.with_wait(2500);
        }
        if is_event_difficulty_confirm_popup(obs) {
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            let wait = if self.phase == WkPhase::ChallengeList { 800 } else { 2600 };
            let action = crate::popup_brain::PopupBrain::decide_verified_pair(obs, "进入", "取消", wait);
            if action.is_confirm() && !self.difficulty_modal_submitted {
                self.difficulty_modal_submitted = true;
                self.difficulty_modal_polls = 0;
                self.difficulty_modal_deadline = None;
                self.logs.push("[周活动] 难度最终确认弹窗：「进入」高亮，按 A".into());
                return action;
            }
            let deadline = *self.difficulty_modal_deadline
                .get_or_insert_with(|| Instant::now() + verify_timeout);
            let effective = if self.difficulty_modal_submitted {
                crate::scenarios::pre_match::effective_difficulty_deadline(deadline, self.difficulty_loading_anchor)
            } else {
                deadline
            };
            if Instant::now() >= effective {
                self.stop_requested = true;
                self.stop_reason = Some(if self.difficulty_modal_submitted {
                    "赛事等级最终确认后未离开弹窗，已停止，未重复按 A".into()
                } else {
                    "未能确认赛事等级弹窗的「进入」焦点，已停止，未按 A".into()
                });
                return BotAction::Nothing;
            }
            self.difficulty_modal_polls += 1;
            return if self.difficulty_modal_submitted || self.difficulty_modal_polls.is_multiple_of(2) {
                BotAction::Wait(450)
            } else {
                action
            };
        }
        self.difficulty_modal_polls = 0;
        self.difficulty_modal_deadline = None;
        self.difficulty_modal_submitted = false;

        let index = |difficulty| DIFFICULTIES.iter().position(|d| *d == difficulty);
        let Some(wanted_idx) = index(wanted) else {
            // 无效配置不触发「焦点兜底」，避免擅自开赛。
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            return BotAction::Wait(600);
        };
        let focus = obs.probes.weekly_difficulty_focus
            .and_then(|idx| DIFFICULTIES.get(usize::from(idx)).copied());
        let row = |difficulty| obs.words.iter().find(|w| cx(w) < 0.25 && word_contains(w, difficulty));
        let target = row(wanted);

        if focus == Some(wanted) && target.is_some() {
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            self.logs.push(format!("[周活动] 赛事等级已选「{wanted}」，A 确认"));
            self.difficulty_submit_retried = false;
            self.difficulty_submit_deadline = Some(Instant::now() + verify_timeout);
            return BotAction::Confirm.with_wait(if self.phase == WkPhase::ChallengeList { 800 } else { 2400 });
        }
        if let Some(a) = self.difficulty_moves.next() {
            return a;
        }
        self.difficulty_attempts += 1;
        if self.difficulty_attempts > 12 {
            self.difficulty_attempts = 0;
            self.stop_requested = true;
            self.stop_reason = Some(format!("未能核验目标赛事等级「{wanted}」，已停止，未确认其他档位"));
            return BotAction::Nothing;
        }

        if let (Some(target), Some(focused)) = (target, focus.and_then(row)) {
            let delta = cy(target) - cy(focused);
            // 两个难度名若被 OCR 合并到同一行，行距不可信，走下面按顺序单步重读。
            if delta.abs() >= 0.055 {
                let steps = (delta.abs() / 0.11).round_ties_even().clamp(1.0, 6.0) as usize;
                let (direction, label) = if delta > 0.0 {
                    (BotAction::DpadDown, "下")
                } else {
                    (BotAction::DpadUp, "上")
                };
                self.logs.push(format!("[周活动] 选择赛事等级：{} → {wanted}（{label}×{steps}）", focus.unwrap_or("未检出")));
                self.difficulty_moves.push_n(direction.clone(), steps - 1);
                self.difficulty_moves.push(direction.with_wait(1400));
                return self.difficulty_moves.next().unwrap_or(BotAction::Nothing);
            }
        }

        let direction_up = focus.and_then(index).map_or(
            self.difficulty_attempts > 6,
            |from| wanted_idx < from,
        );
        let (direction, label) = if direction_up {
            (BotAction::DpadUp, "上")
        } else {
            (BotAction::DpadDown, "下")
        };
        self.logs.push(format!("[周活动] 选择赛事等级：目标「{wanted}」，焦点「{}」，{label}×1 滚动查找", focus.unwrap_or("未检出")));
        direction.with_wait(1200)
    }

    /// Settings 阶段：逐项核验修正（每轮最多一个动作），全部就绪 B 返回。
    /// 开关行号由右侧设置布局确定，区分普通活动和挑战卡。
    pub(super) fn handle_settings(
        &mut self,
        wk: WkScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        if wk == WkScreen::EntryPopup {
            return Some(self.handle_popup(obs));
        }
        if wk != WkScreen::EventSettings {
            self.settings_switch_total_attempts = 0;
            return None;
        }
        if obs.probes.weekly_dropdown_focus.is_some() {
            self.set_phase(WkPhase::LevelDropdown);
            return self.handle_level_dropdown(obs, cfg);
        }
        let settings = parse_activity_settings(obs);
        let wanted_level = &cfg.weekly.event_level;
        let pending_switch = settings.auto_control == Some(false)
            || settings.flexible_auto_control == Some(true);
        let challenge_settings = self.challenge_active.is_some()
            || (settings.level.is_none() && obs.contains_joined("完成的条件"));
        let ordinary_switch = !challenge_settings
            && (pending_switch || settings.auto_control.is_none() || settings.flexible_auto_control.is_none())
            && (settings.level.as_ref() == Some(wanted_level) || settings.level.is_none());
        if ordinary_switch {
            use crate::probes::WeeklySettingsRow::*;
            let focus = obs.probes.weekly_settings_focus;
            if obs.evidence_stale || obs.mostly_black { return Some(BotAction::Wait(220)); }
            self.settings_switch_total_attempts = self.settings_switch_total_attempts.saturating_add(1);
            if self.settings_switch_total_attempts > 18 {
                self.stop_requested = true;
                self.stop_reason = Some("周活动设置：开关状态反复抖动超时，未继续开赛".into());
                return Some(BotAction::Nothing);
            }
            let evidence = (focus, settings.auto_control, settings.flexible_auto_control);
            if self.settings_switch_evidence != Some(evidence) {
                self.settings_switch_evidence = Some(evidence);
                self.attempts = 0;
            }
            self.attempts += 1;
            if self.attempts > 6 {
                self.stop_requested = true;
                self.stop_reason = Some("周活动设置：未核验开关焦点或开关值，未继续开赛".into());
                return Some(BotAction::Nothing);
            }
            if !pending_switch || settings.auto_control.is_none() {
                self.note_decision("weekly_settings_switch_unread", "活动设置", "控制开关状态未读全，等待复核。");
                return Some(BotAction::Wait(600));
            }
            let Some((auto, flexible)) = activity_settings_switch_rows(obs, false) else {
                self.note_decision("weekly_settings_layout_unverified", "活动设置", "未确认控制开关的行位置。");
                return Some(BotAction::Wait(600));
            };
            let Some(current) = focus.and_then(|row| match row {
                Difficulty => Some(0),
                Team if auto == 2 => Some(1),
                Team => None,
                Auto => Some(auto),
                Flexible => Some(flexible),
            }) else {
                self.note_decision("weekly_settings_switch_focus_unverified", "活动设置", "未确认当前高亮行，暂不切换控制开关。");
                return Some(BotAction::Wait(600));
            };
            let target = if settings.auto_control == Some(false) { auto } else { flexible };
            return Some(match current.cmp(&target) {
                std::cmp::Ordering::Less => BotAction::DpadDown.with_wait(300),
                std::cmp::Ordering::Greater => BotAction::DpadUp.with_wait(300),
                std::cmp::Ordering::Equal => BotAction::Confirm.with_wait(650),
            });
        }
        self.settings_switch_total_attempts = 0;
        let has_level_row = obs.contains_joined("赛事等级");
        if !challenge_settings && (has_level_row || settings.level.is_some())
            && settings.level.as_ref() != Some(wanted_level)
        {
            use crate::probes::WeeklySettingsRow::Difficulty;
            if obs.evidence_stale || obs.mostly_black {
                return Some(BotAction::Wait(220));
            }
            self.attempts += 1;
            if self.attempts > 6 || self.level_attempts >= 2 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("活动设置未能核验「{wanted_level}」或赛事等级焦点，未继续开赛"));
                return Some(BotAction::Nothing);
            }
            // The setting value and focus are independent evidence. Never
            // queue a blind top-reset or confirm an unknown focus.
            if settings.level.is_none() || !obs.probes.has_pixels
                || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
            {
                if settings.level.is_none() {
                    let detail = if obs.probes.weekly_settings_focus == Some(Difficulty) {
                        "已定位到赛事等级，但当前档位未读到。"
                    } else {
                        "当前赛事等级档位未读到。"
                    };
                    self.note_decision("weekly_settings_level_unread", "活动设置", detail);
                } else {
                    self.note_decision("weekly_settings_blocked", "活动设置", "像素证据不足或可能存在弹窗，未确认可操作的难度行。");
                }
                return Some(BotAction::Wait(600));
            }
            return Some(match obs.probes.weekly_settings_focus {
                Some(Difficulty) => {
                    self.level_attempts += 1;
                    self.set_phase(WkPhase::LevelDropdown);
                    self.note_decision("weekly_settings_open_difficulty", "活动设置",
                        "赛事等级行已高亮，当前档位与目标不符，准备按 A 打开下拉。");
                    BotAction::Confirm.with_wait(450)
                }
                Some(_) => {
                    self.note_decision("weekly_settings_move_to_difficulty", "活动设置", "焦点在其他设置行，准备向上移一格。");
                    BotAction::DpadUp.with_wait(400)
                }
                None => {
                    self.note_decision("weekly_settings_level_focus_unverified", "活动设置", "当前档位与目标不符，但高亮行未确认。");
                    BotAction::Wait(600)
                },
            });
        }
        self.attempts += 1;
        if self.attempts > 6 {
            self.set_phase(WkPhase::LaunchReady);
            return Some(BotAction::Back);
        }
        // 自动控制强制开，弹性自动控制强制关；先核对布局，再排原有按键。
        let auto_needs_change = settings.auto_control == Some(false);
        if auto_needs_change || settings.flexible_auto_control == Some(true) {
            if !challenge_settings { return Some(BotAction::Wait(600)); }
            let Some((auto_row, flexible_row)) = activity_settings_switch_rows(obs, self.challenge_active.is_some())
            else {
                return Some(BotAction::Wait(600));
            };
            let offset = if auto_needs_change { auto_row } else { flexible_row };
            self.seq.push_n(BotAction::DpadUp, 9);
            self.seq.push_n(BotAction::DpadDown, offset);
            self.seq.push(BotAction::Confirm);
            return self.seq.next();
        }
        // 有项读不出：保守等待，不盲按（挑战赛设置页没有「赛事等级」行，仅在页面含该词时才强检）。
        if (has_level_row && settings.level.is_none())
            || settings.auto_control.is_none()
            || settings.flexible_auto_control.is_none()
        {
            return Some(BotAction::Wait(600));
        }
        if settings.level.as_ref().is_some_and(|level| level != wanted_level) {
            self.stop_requested = true;
            self.stop_reason = Some(format!("活动设置未能选中「{wanted_level}」，未继续开赛"));
            return Some(BotAction::Nothing);
        }
        // 全部就绪：B 返回主页开赛。
        self.set_phase(WkPhase::LaunchReady);
        Some(BotAction::Back)
    }

    /// 下拉展开时保留已选档位，实际焦点可能在另一行。每帧只走一步。
    pub(super) fn handle_level_dropdown(&mut self, obs: &Observation, cfg: &AppConfig) -> Option<BotAction> {
        let wanted = &cfg.weekly.event_level;
        if obs.evidence_stale || obs.mostly_black { return Some(BotAction::Wait(220)); }
        let options = if obs.probes.has_pixels {
            self.attempts += 1;
            if self.attempts > 12 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("周活动设置：未能核验赛事等级下拉框或选中「{wanted}」"));
                return Some(BotAction::Nothing);
            }
            if classify_weekly(obs) != WkScreen::EventSettings || !obs.popup_buttons.is_empty()
                || obs.probes.unlabelled_popup_button
            {
                return Some(BotAction::Wait(300));
            }
            let Some(current) = obs.probes.weekly_dropdown_focus else {
                if obs.probes.weekly_settings_focus.is_some() && (self.dropdown_submitted || self.attempts >= 4) {
                    self.set_phase(WkPhase::Settings);
                }
                return Some(BotAction::Wait(300));
            };
            if self.dropdown_submitted { return Some(BotAction::Wait(300)); }
            let Some(target) = DIFFICULTIES.iter().position(|d| *d == wanted.as_str()) else {
                self.stop_requested = true;
                self.stop_reason = Some(format!("活动设置未识别目标档位「{wanted}」"));
                return Some(BotAction::Nothing);
            };
            return Some(match current.cmp(&target) {
                std::cmp::Ordering::Greater => BotAction::DpadUp.with_wait(300),
                std::cmp::Ordering::Less => BotAction::DpadDown.with_wait(300),
                std::cmp::Ordering::Equal => {
                    self.dropdown_submitted = true;
                    BotAction::Confirm.with_wait(450)
                }
            });
        } else {
            detect_difficulty_options(obs)
        };
        if options.is_empty() {
            self.set_phase(WkPhase::Settings);
            return Some(BotAction::Back);
        }
        // OCR may omit an earlier option. Its observed rank is not the physical row.
        if let Some(idx) = DIFFICULTIES.iter().position(|d| *d == wanted.as_str())
            .filter(|_| options.iter().any(|option| option == wanted))
        {
            self.seq.push_n(BotAction::DpadDown, idx);
            self.seq.push(BotAction::Confirm);
            self.set_phase(WkPhase::Settings);
            return self.seq.next();
        }
        self.set_phase(WkPhase::Settings);
        Some(BotAction::Back)
    }

}

#[cfg(test)]
mod flicker_tests {
    use super::*;

    #[test]
    fn handle_settings_stops_on_unbounded_switch_evidence_flicker() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let make_obs = |focus| {
            let mut obs = Observation::default();
            obs.probes.weekly_settings_focus = focus;
            obs
        };
        let mut stopped_at = None;
        for step in 1..=25 {
            let focus = if step % 2 == 0 {
                Some(crate::probes::WeeklySettingsRow::Auto)
            } else {
                Some(crate::probes::WeeklySettingsRow::Flexible)
            };
            if scenario.handle_settings(WkScreen::EventSettings, &make_obs(focus), &cfg) == Some(BotAction::Nothing) {
                stopped_at = Some(step);
                break;
            }
        }
        assert_eq!(stopped_at, Some(19));
        assert!(scenario.stop_requested);
        assert!(scenario.stop_reason.as_deref().is_some_and(|s| s.contains("抖动")));
    }
}
