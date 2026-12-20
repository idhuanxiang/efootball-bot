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
        if self.queue_return.is_some() {
            return SideChannelOutcome {
                logs: std::mem::take(&mut self.diag_logs),
                navigation: std::mem::take(&mut self.navigation_events),
                stop_requested: self.stopped,
                ..Default::default()
            };
        }
        let mut out = self.poll_scenario_channels();
        if self.stopped && self.task_completed && self.return_after_goal && !out.restart_requested
            && !self.match_active && !self.collection_guard && !self.cfg.dry_run
            && matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"))
        {
            self.queue_return = Some(queue_return::QueueReturn::default());
            self.stopped = false;
            out.stop_requested = false;
            self.wait_watch.force_read = true;
            out.logs.push("[任务接力] 任务达标，尝试回到主菜单".into());
        }
        out
    }

    fn poll_scenario_channels(&mut self) -> SideChannelOutcome {
        // G-教学：教学日志先读（无活跃场景时也排出，不随 early return 丢）。
        let mut out = SideChannelOutcome {
            logs: self.teaching.take_pending_logs(),
            navigation: std::mem::take(&mut self.navigation_events),
            ..Default::default()
        };
        out.logs.extend(std::mem::take(&mut self.diag_logs));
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
        let restart = self.scenarios[i].take_restart_request();
        if let Some(target) = handoff {
            if self.set_active(&target) {
                out.handoff_switched = Some(target);
                // 接力成功：停机信号属于旧场景，本轮丢弃；重启请求照常消费。
                if restart {
                    out.restart_requested = true;
                }
                return out;
            }
            out.handoff_unknown = Some(target);
        }
        if stop {
            self.stopped = true;
            self.task_completed |= self.scenarios[i].goal_completed()
                || self.scenarios[i].stop_reason().as_deref()
                == Some(crate::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON);
            out.stop_requested = true;
            self.stop_note = Some(
                self.scenarios[i]
                    .stop_reason()
                    .unwrap_or_else(|| if self.task_completed {
                        "已确认达成场景目标，自动停止挂机".to_string()
                    } else {
                        "场景请求停止，未提供具体原因；任务完成状态未确认".to_string()
                    }),
            );
            if restart {
                out.restart_requested = true;
            }
            return out;
        }
        if restart {
            self.restart_request_pending = true;
            out.restart_requested = true;
        }
        out
    }
}
