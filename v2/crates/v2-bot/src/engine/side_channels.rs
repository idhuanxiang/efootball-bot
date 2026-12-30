use super::*;

impl BotEngine {
    // ---- M2 遗留边信道（M3 接线）----

    /// 每轮 `run_step` 后由宿主调一次：读当前场景的边信道钩子并应用。
    ///
    /// 顺序：接力优先（B2：`take_handoff` 有值且目标存在 → `set_active` 切场景，
    /// 本轮不触发停机——周活动刷完同时置接力与停机时，接力必须先生效；
    /// 找不到 id 则只报 `handoff_unknown`，不崩，再落到停机处理）；
    /// 停机（`should_stop` 为真 → `stopped = true`）；重启请求只消费，
    /// **不回调** `on_restarted(false)`（B5：真重启尚未接入，假失败回调会烧掉
    /// OnlyKeyMatches 的熔断额度；回调只在真实重启尝试失败时才应发生，
    /// 由接线真重启的宿主发）。
    /// 不改 `tick` / `run_step` 的既有派发顺序。
    #[must_use]
    pub fn poll_side_channels(&mut self) -> SideChannelOutcome {
        // A scenario goal or handoff queued before an engine fault cannot override it.
        if self.session.faulted || self.queue_return.is_some() {
            return SideChannelOutcome {
                logs: std::mem::take(&mut self.diag_logs),
                navigation: std::mem::take(&mut self.navigation_events),
                stop_requested: self.session.stopped,
                ..Default::default()
            };
        }
        if let Some((completed, next)) = self.pending_queue_handoff.take() {
            let logs = std::mem::take(&mut self.diag_logs);
            return SideChannelOutcome {
                logs,
                navigation: std::mem::take(&mut self.navigation_events),
                handoff_switched: Some(next),
                queue_task_completed: Some(completed),
                ..Default::default()
            };
        }
        let mut out = self.poll_scenario_channels();
        if self.session.stopped && self.session.task_completed && self.has_queued_next() && !out.restart_requested
            && !self.match_active && !self.collection_guard && !self.cfg.dry_run
            && matches!(
                self.active_scenario_id(),
                Some("intl" | "intlweekly" | "intlladder" | "intlstud" | "intlstudbuy" | "intlstudtrain")
            )
        {
            let qr = if let (Some(done_id), Some(next_id)) = (
                self.active_scenario_id().map(str::to_owned),
                self.queue_chain.front().cloned(),
            ) {
                let dest = match queue_return::handoff_target_for(Some(&next_id)) {
                    queue_return::HandoffTarget::MatchHubOrMainMenu => "比赛大厅/主菜单",
                    queue_return::HandoffTarget::MainMenu => "主菜单",
                };
                out.logs.push(format!("[任务接力] 当前任务达标，无缝衔接下一项（{next_id}），定位{dest}"));
                queue_return::QueueReturn::for_chain(done_id, next_id)
            } else {
                out.logs.push("[任务接力] 任务达标，尝试回到主菜单".into());
                queue_return::QueueReturn::default()
            };
            self.clear_recoverable_navigation_stop();
            self.queue_return = Some(qr);
            self.session.stopped = false;
            out.stop_requested = false;
            self.wait_watch.force_read = true;
        }
        out
    }

    fn poll_scenario_channels(&mut self) -> SideChannelOutcome {
        let mut out = SideChannelOutcome {
            logs: std::mem::take(&mut self.diag_logs),
            navigation: std::mem::take(&mut self.navigation_events),
            ..Default::default()
        };
        let Some(i) = self.active else {
            return out;
        };
        // 信号一次性读出来（take_* 会消费），再应用，避免借用冲突。
        // 日志与满级增量先读：接力/停机分支会提前 return，晚读就丢了。
        out.logs.extend(self.scenarios[i].take_pending_logs());
        let maxed_delta = self.scenarios[i].take_maxed_delta();
        self.maxed_count = self.maxed_count.saturating_add(maxed_delta);
        let stop = self.scenarios[i].should_stop();
        let handoff = self.scenarios[i].take_handoff();
        // The poll may itself be delayed after a valid decision. Such evidence
        // cannot be carried into a later tick or a finish-current request.
        if self.restart_evidence_at.is_some_and(|at| frame_health::input_evidence_expired(at, Instant::now()))
            || self.finish_current_requested || self.step_interrupted() || self.session.paused
        {
            self.cancel_pending_restart_request();
        }
        let raw_restart = self.scenarios[i].take_restart_request();
        let restart = raw_restart || (!self.restart_request_pending && self.restart_evidence_at.is_some());
        if let Some(target) = handoff {
            if self.set_active(&target) {
                out.handoff_switched = Some(target);
                // A request from the old scenario must never restart the new one.
                // set_active already cancels validated requests via clear_liveness.
                if raw_restart { self.scenarios[i].on_restart_cancelled(); }
                self.restart_evidence_at = None;
                return out;
            }
            out.handoff_unknown = Some(target);
        }
        if stop {
            self.session.stopped = true;
            self.session.task_completed |= self.scenarios[i].goal_completed();
            out.stop_requested = true;
            self.session.stop_note = Some(
                self.scenarios[i]
                    .stop_reason()
                    .unwrap_or_else(|| if self.session.task_completed {
                        "已确认达成场景目标，自动停止挂机".to_string()
                    } else {
                        "场景请求停止，未提供具体原因；任务完成状态未确认".to_string()
                    }),
            );
            if restart { self.scenarios[i].on_restart_cancelled(); }
            self.restart_evidence_at = None;
            return out;
        }
        if restart {
            self.restart_request_pending = true;
            out.restart_requested = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Scenario;
    use v2_core::AppConfig;

    struct PendingChannels {
        stop: bool,
        goal: bool,
        handoff: Option<String>,
        restart: bool,
        logs: Vec<String>,
        maxed: u32,
    }

    impl Scenario for PendingChannels {
        fn id(&self) -> &'static str { "intl" }
        fn reset(&mut self) {}
        fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction { BotAction::Nothing }
        fn should_stop(&self) -> bool { self.stop }
        fn goal_completed(&self) -> bool { self.goal }
        fn take_handoff(&mut self) -> Option<String> { self.handoff.take() }
        fn take_restart_request(&mut self) -> bool { std::mem::take(&mut self.restart) }
        fn take_pending_logs(&mut self) -> Vec<String> { std::mem::take(&mut self.logs) }
        fn take_maxed_delta(&mut self) -> u32 { std::mem::take(&mut self.maxed) }
    }

    #[test]
    fn fault_blocks_pending_goal_handoff_restart_and_reset_starts_clean() {
        let mut e = BotEngine::new(AppConfig::default());
        e.register(Box::new(PendingChannels {
            stop: true,
            goal: true,
            handoff: Some("intlweekly".into()),
            restart: true,
            logs: vec!["stale-goal-log".into()],
            maxed: 2,
        }));
        assert!(e.set_active("intl"));
        e.diag_logs.push("fault-diag".into());
        e.stop_for_fault("simulated fault".into());

        let out = e.poll_side_channels();
        assert!(out.stop_requested);
        assert!(!e.task_completed());
        assert_eq!(out.handoff_switched, None);
        assert!(!out.restart_requested);
        assert_eq!(out.logs, vec!["fault-diag"]);
        assert_eq!(e.maxed_count(), 0);
        assert!(e.take_failure_dump_request());

        // Resetting clears the fault state so a fresh run is isolated.
        e.reset_session();
        assert!(!e.is_stopped());
        assert!(!e.session.faulted);
        assert!(!e.task_completed());
        assert!(!e.take_failure_dump_request());
        assert_eq!(e.take_stop_note(), None);
        assert_eq!(e.matches_done_count(), 0);
    }

    #[test]
    fn recoverable_navigation_stop_requires_fresh_non_sensitive_evidence() {
        let mut e = BotEngine::new(AppConfig::default());
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;

        // Fresh, non-sensitive, no popup, not in match -> eligible.
        e.mark_recoverable_navigation_stop(&obs);
        e.stop_for_fault("loop stop".into());
        assert!(e.queue_navigation_stalled());

        // Sensitive / purchase text blocks recovery.
        for word in ["购买", "消耗", "付款", "支付", "取消", "删除", "退出", "确认", "确定"] {
            let mut sensitive = obs.clone();
            sensitive.replace_words(vec![crate::Word {
                text: word.into(),
                x: 0.5,
                y: 0.5,
                w: 0.1,
                h: 0.04,
                score: 0.99,
            }]);
            e.mark_recoverable_navigation_stop(&sensitive);
            assert!(!e.queue_navigation_stalled(), "word {word} must block recovery");
        }

        // Black / stale / missing pixels block recovery.
        let mut black = obs.clone();
        black.mostly_black = true;
        e.mark_recoverable_navigation_stop(&black);
        assert!(!e.queue_navigation_stalled());

        let mut stale = obs.clone();
        stale.evidence_stale = true;
        e.mark_recoverable_navigation_stop(&stale);
        assert!(!e.queue_navigation_stalled());

        let mut no_pixels = obs.clone();
        no_pixels.probes.has_pixels = false;
        e.mark_recoverable_navigation_stop(&no_pixels);
        assert!(!e.queue_navigation_stalled());

        // Reset clears recoverable flag.
        e.mark_recoverable_navigation_stop(&obs);
        assert!(e.queue_navigation_stalled());
        e.reset_session();
        assert!(!e.queue_navigation_stalled());
    }
}
