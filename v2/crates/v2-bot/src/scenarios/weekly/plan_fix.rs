use super::*;

impl WeeklyScenario {
    /// 比赛计划失效修复：放弃，回到开赛准备（C# `AbandonPlanFixAsync`）。
    pub(super) fn abandon_plan_fix(&mut self) -> BotAction {
        self.plan_step = PlanStep::Waiting;
        self.set_phase(WkPhase::LaunchReady);
        BotAction::Back
    }

    /// 比赛计划修复总调度（C# `HandleMatchPlanFixAsync` + `PlanStep` 分派）。
    pub(super) fn handle_match_plan_fix(&mut self, wk: WkScreen, obs: &Observation) -> BotAction {
        // 弹窗优先清掉。
        if matches!(
            wk,
            WkScreen::EntryPopup | WkScreen::ChallengeUnlockPopup | WkScreen::MatchPlanInvalidPopup
        ) {
            self.plan_attempts += 1;
            if self.plan_attempts > 8 {
                return self.abandon_plan_fix();
            }
            return self.handle_popup(obs);
        }
        match self.plan_step {
            PlanStep::Waiting => {
                if wk == WkScreen::SquadLineupEdit {
                    self.plan_step = PlanStep::Lineup;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::AutoConfigOptions {
                    self.plan_step = PlanStep::Options;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::TeamEffortHome {
                    // 底栏 Y 打开比赛计划（C# BeginMatchPlanFixAsync）。
                    self.plan_step = PlanStep::Open;
                    self.plan_attempts = 0;
                    return BotAction::PressY;
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 8 {
                    return self.abandon_plan_fix();
                }
                BotAction::Wait(1200)
            }
            PlanStep::Open => {
                // Y 已按：等比赛计划页/弹窗出现。
                self.plan_attempts += 1;
                if self.plan_attempts > 4 {
                    return self.abandon_plan_fix();
                }
                self.plan_step = PlanStep::Waiting;
                BotAction::Wait(2000)
            }
            PlanStep::Lineup => {
                if wk == WkScreen::AutoConfigOptions {
                    self.plan_step = PlanStep::Options;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::TeamEffortHome {
                    self.plan_step = PlanStep::Waiting;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk != WkScreen::SquadLineupEdit {
                    self.plan_attempts += 1;
                    if self.plan_attempts > 8 {
                        return self.abandon_plan_fix();
                    }
                    return BotAction::Wait(1000);
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 16 {
                    return self.abandon_plan_fix();
                }
                match obs.probes.weekly_sidebar_focus {
                    Some(3) => {
                        self.seq.push(BotAction::Confirm);
                    }
                    Some(idx) if idx < 3 => {
                        self.seq.push_n(BotAction::DpadDown, (3 - idx) as usize);
                        self.seq.push(BotAction::Confirm);
                    }
                    _ => {
                        // 侧边栏焦点读不出：固定归位——
                        // 左×6 到侧边栏 → 上×5 回顶 → 下×4 到「自动配置球员」→ A。
                        self.seq.push_n(BotAction::DpadLeft, 6);
                        self.seq.push_n(BotAction::DpadUp, 5);
                        self.seq.push_n(BotAction::DpadDown, 4);
                        self.seq.push(BotAction::Confirm);
                    }
                }
                self.plan_step = PlanStep::Options;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            PlanStep::Options => {
                if wk != WkScreen::AutoConfigOptions {
                    // 选项弹窗已关 → 退出修复。
                    self.plan_step = PlanStep::Exiting;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                self.options_tries += 1;
                if self.options_tries > 5 {
                    return self.abandon_plan_fix();
                }
                // 「重视能力值」选项：下移一格选中后 A（首次），之后直接 A。
                // 保持在 PlanStep::Options，等下一帧确认弹窗已关闭再切 Exiting，避免 Exiting 误按 B 取消。
                if self.options_tries == 1 {
                    self.seq.push(BotAction::DpadDown);
                    self.seq.push(BotAction::Confirm);
                } else {
                    self.seq.push(BotAction::Confirm);
                }
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            PlanStep::Exiting => {
                if wk == WkScreen::TeamEffortHome {
                    self.plan_step = PlanStep::Waiting;
                    self.set_phase(WkPhase::LaunchReady);
                    return BotAction::Wait(900);
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 4 {
                    return self.abandon_plan_fix();
                }
                BotAction::Back
            }
        }
    }

}
