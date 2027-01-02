//! Session transitions. A fault can never authorize goal-completion actions.
use super::*;

#[derive(Default)]
pub(super) struct SessionState {
    pub(super) paused: bool,
    pub(super) stopped: bool,
    pub(super) step_once: bool,
    pub(super) task_completed: bool,
    pub(super) failure_dump_requested: bool,
    pub(super) stop_note: Option<String>,
    pub(super) faulted: bool,
}

impl BotEngine {
    pub(super) fn stop_for_fault(&mut self, message: String) {
        self.input_receipts.begin_session();
        self.page_transition.observation = None;
        self.page_transition.observation_receipt_seq = None;
        self.session.faulted = true;
        self.session.stopped = true;
        self.session.task_completed = false;
        self.session.failure_dump_requested = true;
        self.session.stop_note = Some(message);
    }

    // ---- 热键 / 暂停（Ctrl+T 语义走 v2_input::HotkeyState）----

    fn notify_pause(&mut self, paused: bool) {
        let at = Instant::now();
        self.on_queue_return_pause_changed(paused, at);
        if let Some(i) = self.active {
            self.scenarios[i].on_pause_changed(paused, at);
        }
    }

    pub(super) fn clear_liveness(&mut self) {
        self.cancel_pending_restart_request();
        if self.session.paused { self.dialog_review.pause_reset(); }
        self.invalidate_handoff_frame();
        self.input_receipts.begin_session();
        self.page_transition.observation = None;
        self.page_transition.observation_receipt_seq = None;
        self.clear_black_transition_liveness();
        self.last_luma_grid = None;
        self.page_stabilizer.reset();
        self.outage_watch.reset();
        self.match_entry = Default::default();
        self.loop_watch = Default::default();
    }

    /// Transient black frames interrupt per-page input/focus reviews without
    /// erasing long-horizon server-outage or cross-page loop detectors.
    pub(super) fn clear_black_transition_liveness(&mut self) {
        self.page_transition.focus_review = None;
        self.page_transition.difficulty_review = None;
        self.page_transition.menu_settle = None;
        self.field_review = field_review::FieldReview::default();
        self.progress = progress::Progress::default();
        self.stale_watch = Default::default();
        self.wait_watch = Default::default();
    }

    /// 主热键（默认 Ctrl+T）按下：运行中 → 暂停；暂停中 → 彻底停止。
    /// 调用方须先做「同一主键未松开不重复触发」的去抖（见 `HotkeyState` 文档）。
    pub fn on_main_hotkey(&mut self) -> MainPressOutcome {
        match self.hotkey.on_main_press() {
            MainPressOutcome::Pause => {
                self.notify_pause(true);
                self.session.paused = true;
                self.clear_liveness();
                MainPressOutcome::Pause
            }
            MainPressOutcome::Stop => {
                self.session.stopped = true;
                MainPressOutcome::Stop
            }
        }
    }

    /// 恢复热键按下：仅暂停中有效，成功恢复返回 `true`。
    pub fn on_resume_hotkey(&mut self) -> bool {
        if self.hotkey.on_resume_press() {
            self.notify_pause(false);
            self.session.paused = false;
            self.clear_liveness();
            true
        } else {
            false
        }
    }

    /// 直接置暂停/恢复（GUI 按钮等非热键入口用）。
    pub fn set_paused(&mut self, on: bool) {
        if self.session.paused != on { self.notify_pause(on); }
        self.session.paused = on;
        // N17/C20：同步热键状态机，否则 GUI 恢复后下一次 Ctrl+T 会直接 Stop 而非 Pause。
        self.hotkey.sync_paused(on);
        self.clear_liveness();
        if on {
            self.session.step_once = false;
        }
    }

    /// Freshness and sanitized evidence for the latest engine observation.
    pub fn live_decision(&self) -> (bool, Option<&'static str>, Option<&'static str>, u64) {
        let reason = self.last_decision_reason.as_ref();
        (self.last_live_observation, reason.and_then(|r| r.page), reason.map(|r| r.detail), self.observation_sequence)
    }

    pub fn decision_code(&self) -> Option<&'static str> {
        self.last_decision_reason.as_ref().map(|r| r.code)
    }

    pub fn note_pad_delivery(&mut self, submitted: bool, proxy_read_advanced: Option<bool>) {
        if !submitted {
            self.diag.last_pad_submit_failed_at = Some(Instant::now());
        } else {
            self.diag.last_pad_submit_failed_at = None;
        }
        // This call represents a real non-neutral submission. A receipt for
        // an earlier input must not be inherited by a newer unverified input.
        self.diag.last_proxy_read_advanced = proxy_read_advanced;
    }

    /// Proxy heartbeat proves liveness, not that the latest key was consumed.
    /// A watchdog poll cannot overwrite the actual per-input receipt or error.
    pub fn note_proxy_heartbeat(&mut self, fresh: bool) {
        self.diag.last_proxy_heartbeat_fresh = Some(fresh);
    }

    #[must_use]
    pub fn last_fault_cause(&self) -> Option<fault_diag::FaultCause> {
        self.diag.last_fault_cause
    }

    #[must_use]
    pub fn last_popup_basis(&self) -> Option<&fault_diag::PopupDecisionInfo> {
        self.diag.last_popup_basis.as_ref()
    }

    /// 按当前运行状态计算 6 类导航/输入故障根因（懒计算，不拖慢正常导航）。
    #[must_use]
    pub fn diagnose_current_fault(&self, obs: &Observation) -> fault_diag::FaultCause {
        let submit_failed = self
            .diag
            .last_pad_submit_failed_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        let post_input_frame_seen = self.confirmed_after_release.is_some();
        fault_diag::classify_fault(fault_diag::FaultInputs {
            loading_or_black: obs.mostly_black || self.black_streak > 0,
            evidence_stale: obs.evidence_stale,
            in_motion: false,
            submit_failed,
            actions_sent: self.progress.actions,
            post_input_frame_seen,
            proxy_read_advanced: self.diag.last_proxy_read_advanced,
            visual_changed: self.progress.changed,
            loop_detected: self.last_loop_diag_at.is_some_and(|t| t.elapsed() < Duration::from_secs(15)),
            page_misclassified: self
                .last_decision_reason
                .as_ref()
                .is_some_and(|r| r.code == "page_misclassified" || r.code == "unknown_menu_review"),
        })
    }

    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.session.paused
    }

    /// 热更新配置（契约 1，白名单逐段换）。
    pub fn apply_hot_config(&mut self, cfg: &AppConfig) -> HotApplyReport {
        let mut report = HotApplyReport::default();
        self.static_ocr_pixels = None;
        self.cfg.timing = cfg.timing.clone();
        report.applied.push("timing".to_string());
        self.cfg.dry_run = cfg.dry_run;
        report.applied.push("dry_run".to_string());
        self.cfg.audio = cfg.audio.clone();
        report.applied.push("audio".to_string());
        // Runtime parking enable/disable is handled by the worker at the
        // next safe frame boundary. The parking method/interval stay fixed
        // for an existing session to avoid changing its window journal.
        if self.cfg.background_parking.enabled != cfg.background_parking.enabled {
            self.cfg.background_parking.enabled = cfg.background_parking.enabled;
            report.applied.push("background_parking.enabled".to_string());
        }
        if self.cfg.background_parking.transparent_click_through != cfg.background_parking.transparent_click_through
            || self.cfg.background_parking.watchdog_interval_ms != cfg.background_parking.watchdog_interval_ms
        {
            report.needs_restart.push("background_parking.mode_or_interval".to_string());
        }
        self.scheduler.apply_config(cfg.schedule.clone());
        self.cfg.schedule = cfg.schedule.clone();
        report.applied.push("schedule".to_string());
        if self.cfg.notify != cfg.notify {
            report.needs_restart.push("notify".to_string());
        }
        self.cfg.post_match_activity = cfg.post_match_activity.clone();
        report.applied.push("post_match_activity".to_string());
        self.cfg.my_league = cfg.my_league.clone();
        report.applied.push("my_league".to_string());
        self.cfg.ai_ladder = cfg.ai_ladder.clone();
        report.applied.push("ai_ladder".to_string());
        self.cfg.weekly = cfg.weekly.clone();
        report.applied.push("weekly".to_string());
        self.cfg.learning.collect_suspicious = cfg.learning.collect_suspicious;
        self.cfg.learning.diagnostic_replay = cfg.learning.diagnostic_replay;
        self.cfg.learning.throttle_seconds = cfg.learning.throttle_seconds;
        report.applied.push("learning".to_string());
        self.match_brain
            .set_min_score(cfg.yolo.classify_score as f32);
        if self.cfg.yolo.enabled != cfg.yolo.enabled
            || self.cfg.yolo.score_threshold != cfg.yolo.score_threshold
            || self.cfg.yolo.nms_iou != cfg.yolo.nms_iou
        {
            self.last_detect_frame = None;
            self.last_detects.clear();
        }
        self.cfg.yolo = cfg.yolo.clone();
        report.applied.push("yolo.classify_score".to_string());
        if self.cfg.capture_mode != cfg.capture_mode {
            report.needs_restart.push("capture_mode".to_string());
        }
        if self.cfg.pad.backend != cfg.pad.backend {
            report.needs_restart.push("pad_backend".to_string());
        }
        if self.cfg.ocr_tier != cfg.ocr_tier {
            report.needs_restart.push("ocr_tier".to_string());
        }
        if self.cfg.vision_runtime != cfg.vision_runtime {
            report.needs_restart.push("vision_runtime".to_string());
        }
        if self.cfg.ocr_perf != cfg.ocr_perf {
            report.needs_restart.push("ocr_perf".to_string());
        }
        if self.cfg.hotkey != cfg.hotkey {
            report.needs_restart.push("hotkey".to_string());
        }
        report
    }

    /// 是否已彻底停止（主热键在暂停中再按一次）。
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.session.stopped
    }

    /// 引擎累计完成场次（供离线影子对照核验重复计数）。
    #[must_use]
    pub fn matches_done_count(&self) -> u32 {
        self.matches_done
    }

    /// 单步执行一拍（仅暂停状态有效）：下一轮 `tick` 跑一次决策后自动回到暂停。
    pub fn step_pending(&self) -> bool {
        self.session.paused && self.session.step_once
    }

    pub fn request_step(&mut self) {
        if self.session.paused {
            self.session.step_once = true;
        }
    }

    /// A queued one-shot belongs to the active scenario only. Scenario
    /// handoff revokes it even if the host already delivered the request.
    pub fn cancel_step(&mut self) {
        self.session.step_once = false;
    }

    /// 复位运行状态（停止后重新开始用）：清停止/暂停/单步/黑帧 streak 与
    /// 各大脑内部状态（B10：同时复位 MatchBrain 与 PopupBrain）及比赛会话
    /// 与 IdleTap 节流状态；场次计数不清零（会话统计由调用方在新建引擎时起算）。
    /// 外部停机信号（`set_stop_flag`）不清除——那是宿主的句柄，不是会话状态。
    pub fn reset_session(&mut self) {
        self.end_daily_session();
        self.capture_rebound();
        self.pending_ui_refresh = false;
        self.navigation_events.clear();
        self.finished_match = None;
        self.stats_matches_baseline = self.matches_done;
        self.stats_key_matches_baseline = self.key_matches;
        self.hotkey = HotkeyState::new();
        self.session = Default::default();
        self.queue_return = None;
        self.return_after_goal = false;
        self.queue_chain.clear();
        self.pending_queue_handoff = None;
        self.black_streak = 0;
        self.popup.reset();
        self.dialog_review = Default::default();
        self.match_brain.reset();
        self.reconnect_watch.reset();
        self.reset_match_session();
        self.last_idle_tap_at = None;
        self.idle_tap_next_interval_ms = 0;
        self.title_grace.reset();
        self.progress = progress::Progress::default();
        self.outage_watch.reset();
        self.stale_watch = Default::default();
        self.wait_watch = Default::default();
        self.match_entry = Default::default();
        self.login_recovery = Default::default();
        self.loop_watch = Default::default();
        self.steady_in_match_streak = 0;
        self.diag_logs.clear();
        self.page_history.clear();
        self.last_loop_diag_at = None;
        self.diag = DiagState::default();
        self.input_not_responding = false;
        self.step_faults = faults::StepFaults::default();
        self.consecutive_yolo_timeouts = 0;
        self.latency = Default::default();
        self.ocr_stale_failures = 0;
        self.hard_case = HardCaseWatch::default();
        self.park = ParkWatch::default();
        self.restart_request_pending = false;
        self.restart_evidence_at = None;
        self.maxed_count = 0;
        self.last_maxed_at = None;
        self.stats_session_start = None;
        self.timestamps = MatchTimestamps::default();
        self.pad_rebuild = PadRebuildTracker::new();
        // G05：新会话的场次基线 = 当前累计（`reset_session` 不清场次计数）。
        self.matches_baseline = self.matches_done;
        self.key_matches_baseline = self.key_matches;
    }
}
