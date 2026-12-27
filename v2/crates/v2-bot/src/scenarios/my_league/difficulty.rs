use super::*;

/// 难度页确认腿计划（C# `MyLeagueBrain.DifficultyLegPlan` 原样移植）。
/// 返回 `(先上移回顶, 下移格数, 右移格数)`；`None` = B 逃生轮（第 4/7 轮）或超限（>9 轮）。
#[must_use]
pub fn difficulty_leg_plan(round: i32) -> Option<(bool, usize, usize)> {
    if round == 4 || round == 7 {
        return None;
    }
    if round > 9 {
        return None;
    }
    if round == 1 {
        return Some((false, 0, 0));
    }
    Some((true, 10, if round % 2 == 0 { 2 } else { 1 }))
}

/// 识别关键比赛限制提示。低对比度说明中的「比赛」可能漏读。
#[must_use]
pub fn respect_game_difficulty(next_match_is_key: bool, obs: &Observation) -> bool {
    next_match_is_key || obs.contains_joined("关键比赛")
        || (obs.contains_joined("选择赛事等级") && obs.words.iter().any(|w| {
            let y = w.y + w.h * 0.5;
            (0.14..0.29).contains(&y) && w.x < 0.4
                && ((w.text.contains("即将") && w.text.contains("关键"))
                    || w.text.contains("选项已受到限制"))
        }))
}


impl MyLeagueScenario {
    pub(super) fn clear_safe_difficulty(&mut self) {
        self.difficulty_safe_attempts = 0;
        self.difficulty_last_probe = None;
        self.key_rows_pending = false;
        self.difficulty_same_reads = 0;
    }

    /// Resolve a restricted list by name. A tie goes to the easier level.
    pub(super) fn key_target(rows: u8, wanted: u8) -> Option<u8> {
        (0u8..7).filter(|i| rows & (1 << i) != 0)
            .min_by_key(|i| i.abs_diff(wanted))
    }

    pub(super) fn handle_key_difficulty(&mut self, obs: &Observation, cfg: &AppConfig, wanted: u8) -> BotAction {
        use crate::probes::LeagueDifficultyFocus::{Cancel, Confirm, Row};
        let menu = obs.probes.league_difficulty;
        let previous = self.difficulty_last_probe;
        self.difficulty_last_probe = Some(menu);
        self.difficulty_safe_attempts = self.difficulty_safe_attempts.saturating_add(1);
        if self.difficulty_safe_attempts > 24 {
            self.stop_requested = true;
            let visible = DIFFICULTIES.iter().enumerate()
                .filter_map(|(i, &name)| menu.shows_row(i as u8).then_some(name))
                .collect::<Vec<_>>().join("、");
            self.logs.push(format!("[我的联赛] 关键比赛目标={} 可见=[{visible}] 勾选={:?} 焦点={:?}",
                DIFFICULTIES[wanted as usize], menu.checked.and_then(|i| DIFFICULTIES.get(i as usize)), menu.focus));
            self.stop_reason = Some("关键比赛难度页未能核验焦点，已停止重复操作".into());
            return BotAction::Nothing;
        }
        let wait = BotAction::Wait(450);

        let Some(target) = Self::key_target(menu.rows, wanted) else { return wait };
        // A missing name must survive a second read of the same list.
        if !menu.shows_row(wanted) && !previous.is_some_and(|p| p.rows == menu.rows) {
            self.key_rows_pending = true;
            return wait;
        }
        if !std::mem::take(&mut self.key_rows_pending) && previous == Some(menu) {
            self.difficulty_same_reads = self.difficulty_same_reads.saturating_add(1);
        } else {
            self.difficulty_same_reads = 0;
        }
        // A delayed frame must not enqueue another direction or confirmation.
        if !self.difficulty_same_reads.is_multiple_of(3) {
            return wait;
        }
        let apply = menu.checked == Some(target);
        // Never confirm a row just because the tick or cursor was not read.
        let fallback = self.difficulty_same_reads >= 3 && menu.checked.is_none();
        match menu.focus {
            Some(Confirm) if apply || fallback => {
                self.logs.push(if fallback {
                    "[我的联赛] 关键比赛勾选不清，保留游戏选择".into()
                } else {
                    format!("[我的联赛] 关键比赛目标「{}」，已核验「{}」", DIFFICULTIES[wanted as usize], DIFFICULTIES[target as usize])
                });
                self.difficulty_launch_deadline = Some(Instant::now() + cfg.timing.verify_timeout());
                BotAction::Confirm.with_wait(1200)
            }
            Some(Cancel) if apply || fallback => BotAction::DpadRight.with_wait(350),
            Some(Confirm | Cancel) if menu.checked.is_some() => BotAction::DpadUp.with_wait(380),
            Some(Row(row)) if menu.shows_row(row) => {
                if apply || fallback {
                    // The footer follows the last visible row, even without Legend.
                    return BotAction::DpadDown.with_wait(480);
                }
                if row == target {
                    return BotAction::Confirm.with_wait(480);
                }
                // Re-read the actual cursor after every step. A rank can be absent.
                if row < target { BotAction::DpadDown.with_wait(480) }
                else { BotAction::DpadUp.with_wait(480) }
            }
            _ => wait,
        }
    }

    pub(super) fn handle_difficulty(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        use crate::probes::LeagueDifficultyFocus::{Cancel, Confirm, Row};
        if obs.evidence_stale || obs.mostly_black { return BotAction::Wait(450); }
        if respect_game_difficulty(self.next_match_is_key, obs) {
            self.next_match_is_key = true;
            let key_wanted = cfg.my_league.key_match_difficulty.trim();
            if let Some(rank) = DIFFICULTIES.iter().position(|&d| d == key_wanted) {
                return self.handle_key_difficulty(obs, cfg, rank as u8);
            } else if !key_wanted.is_empty() {
                self.stop_requested = true;
                self.stop_reason = Some(format!(
                    "无法识别配置的关键比赛难度「{key_wanted}」，未确认开赛"
                ));
                return BotAction::Wait(1200);
            }
        } else {
            let wanted = cfg.my_league.difficulty.as_str();
            let Some(target) = DIFFICULTIES.iter().position(|&d| d == wanted).map(|i| i as u8) else {
                self.stop_requested = true;
                self.stop_reason = Some(format!("无法识别配置的比赛难度「{wanted}」，未确认开赛"));
                return BotAction::Wait(1200);
            };
            let menu = obs.probes.league_difficulty;
            let repeated = self.difficulty_last_probe == Some(menu);
            self.difficulty_last_probe = Some(menu);
            self.difficulty_same_reads = if repeated { self.difficulty_same_reads.saturating_add(1) } else { 0 };
            self.difficulty_safe_attempts = self.difficulty_safe_attempts.saturating_add(1);
            if self.difficulty_safe_attempts > 18 || self.difficulty_same_reads > 4 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("无法核验「{wanted}」难度或确认按钮，未继续开赛"));
                return BotAction::Wait(1200);
            }
            if !menu.shows_row(target) {
                // Missing target text is not a reason to stand still. Only a
                // confirmed visual focus on a known row can drive a single step.
                // The next observation must re-read focus before any confirm.
                if let Some(Row(from)) = menu.focus {
                    if from != target && menu.shows_row(from) && !repeated {
                        return if from < target {
                            BotAction::DpadDown.with_wait(420)
                        } else {
                            BotAction::DpadUp.with_wait(420)
                        };
                    }
                } else if matches!(menu.focus, Some(Confirm | Cancel)) && !repeated {
                    return BotAction::DpadUp.with_wait(380);
                }
                return BotAction::Wait(500);
            }
            if menu.checked == Some(target) {
                return match menu.focus {
                    Some(Confirm) if !repeated => {
                        self.logs.push(format!("[我的联赛] 已复核「{wanted}」已勾选且确认按钮高亮，开赛"));
                        self.difficulty_launch_deadline = Some(Instant::now() + cfg.timing.verify_timeout());
                        BotAction::Confirm.with_wait(1200)
                    }
                    Some(Cancel) => BotAction::DpadRight.with_wait(350),
                    Some(Row(row)) if row < 6 && (row..=6).all(|r| menu.shows_row(r)) => {
                        // Go directly to the last visible row, but again
                        // verify the footer before sending any confirmation.
                        self.seq.push_n(BotAction::DpadDown, usize::from(5 - row));
                        self.seq.push(BotAction::DpadDown.with_wait(350));
                        self.seq.next().unwrap_or(BotAction::Wait(500))
                    }
                    Some(Row(6)) if repeated => BotAction::DpadRight.with_wait(350),
                    Some(Row(_)) => BotAction::DpadDown.with_wait(350),
                    _ => BotAction::Wait(500),
                };
            }
            let Some(from) = (match menu.focus {
                Some(Row(row)) => Some(row),
                Some(Confirm | Cancel) => return BotAction::DpadUp.with_wait(380),
                None => None,
            }) else {
                return BotAction::Wait(500);
            };
            if from == target {
                if repeated {
                    return BotAction::Wait(500);
                }
                self.logs.push(format!("[我的联赛] 已定位「{wanted}」，应用该档并复核蓝勾"));
                return BotAction::Confirm.with_wait(480);
            }
            let direction = if from < target { BotAction::DpadDown } else { BotAction::DpadUp };
            let lo = from.min(target);
            let hi = from.max(target);
            let steps = if (lo..=hi).all(|row| menu.shows_row(row)) {
                usize::from(hi - lo)
            } else {
                1
            };
            self.logs.push(format!("[我的联赛] 定位「{wanted}」：最短方向键 ×{steps}，移动后复核"));
            self.seq.push_n(direction.clone(), steps.saturating_sub(1));
            self.seq.push(direction.with_wait(420));
            return self.seq.next().unwrap_or(BotAction::Wait(500));
        }

        // 关键赛保留旧确认步法，绝不按普通赛的目标选档。
        self.difficulty_confirm_round += 1;
        let round = self.difficulty_confirm_round;
        if round > 9 {
            self.stop_requested = true;
            self.stop_reason = Some(
                "难度选择页连续 9 轮没能确认，已停止挂机（请检查游戏语言/难度页是否改版）"
                    .to_string(),
            );
            return BotAction::Wait(3500);
        }
        match difficulty_leg_plan(round) {
            None => {
                // 第 4/7 轮：B 退出对话框回联赛主页重进。
                BotAction::Back
            }
            Some((up_first, downs, rights)) => {
                if up_first {
                    self.seq.push_n(BotAction::DpadUp, 9);
                }
                self.seq.push_n(BotAction::DpadDown, downs);
                self.seq.push_n(BotAction::DpadRight, rights);
                self.seq.push(BotAction::Confirm);
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
        }
    }

}
