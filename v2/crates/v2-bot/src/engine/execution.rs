use super::*;

const STABLE_MENU_EXTRA_GAP_MS: u64 = 100;

impl BotEngine {
    // ---- 执行：BotAction → PadState ----

    /// 纯映射：动作 → 手柄状态（测试用；`Wait` / `Nothing` 不按键，
    /// 返回中性状态；`IdleTap` 在 [`BotEngine::execute`] 里按节流另行处理，
    /// 这里同样映射为中性——映射本身不决定按不按 A）。
    #[must_use]
    pub fn action_to_pad_state(action: BotAction) -> PadState {
        // G03：`WaitAfter` 映射内层按键；G17：RsFlick 是右摇杆拨动（无按键）。
        match action {
            BotAction::WaitAfter(inner, _) => Self::action_to_pad_state(*inner),
            BotAction::RsFlickLeft => PadState {
                thumb_rx: i16::MIN,
                ..PadState::neutral()
            },
            BotAction::RsFlickRight => PadState {
                thumb_rx: i16::MAX,
                ..PadState::neutral()
            },
            // 教学复现：RT 是扳机不是按键，单独映射（与 RsFlick 同款外层分支）。
            BotAction::PressRt => PadState {
                right_trigger: u8::MAX,
                ..PadState::neutral()
            },
            _ => {
                let button = match action {
                    BotAction::Confirm => buttons::A,
                    BotAction::Back => buttons::B,
                    BotAction::DpadUp => buttons::DPAD_UP,
                    BotAction::DpadDown => buttons::DPAD_DOWN,
                    BotAction::DpadLeft => buttons::DPAD_LEFT,
                    BotAction::DpadRight => buttons::DPAD_RIGHT,
                    BotAction::PressX => buttons::X,
                    BotAction::PressY => buttons::Y,
                    BotAction::Start => buttons::START,
                    BotAction::PressLb => buttons::LEFT_SHOULDER,
                    BotAction::PressRb => buttons::RIGHT_SHOULDER,
                    BotAction::PressRt => {
                        unreachable!("已在上方分支处理")
                    }
                    BotAction::Wait(_) | BotAction::IdleTap | BotAction::Nothing => 0,
                    BotAction::WaitAfter(_, _)
                    | BotAction::RsFlickLeft
                    | BotAction::RsFlickRight => {
                        unreachable!("已在上方分支处理")
                    }
                };
                PadState::neutral().with_button(button)
            }
        }
    }

    /// 本动作的按住时长（G03 + G18）：方向键走 `dpad_hold_ms`（默认 140ms，
    /// C# `DpadRepeat` 口径），其余按键走 `tap_hold_ms`；拟人节奏开启时
    /// 叠加对数正态抖动（上限 `human_jitter_ms`，默认 200ms）。
    pub(super) fn press_hold_ms(&mut self, action: &BotAction) -> u64 {
        let base = match action.inner() {
            BotAction::DpadUp
            | BotAction::DpadDown
            | BotAction::DpadLeft
            | BotAction::DpadRight => self.cfg.timing.dpad_hold_ms.max(0) as u64,
            BotAction::RsFlickLeft | BotAction::RsFlickRight => 160,
            _ => self.cfg.timing.tap_hold_ms.max(0) as u64,
        };
        self.jitter_ms(base)
    }

    /// 按键间隔（G18）：拟人节奏开启时叠加抖动，关闭时固定间隔。
    /// RsFlick 的间隔固定 200ms（C# `FlickRightStickAsync` 口径）。
    pub(super) fn press_gap_ms(&mut self, action: &BotAction) -> u64 {
        let base = match action.inner() {
            BotAction::RsFlickLeft | BotAction::RsFlickRight => 200,
            _ => self.cfg.timing.tap_gap_ms.max(0) as u64,
        };
        let existing_gap = self.jitter_ms(base);
        existing_gap + self.menu_input_extra_gap_ms(action)
    }

    fn menu_input_extra_gap_ms(&self, action: &BotAction) -> u64 {
        use v2_core::config::MenuInputPace;
        if self.cfg.timing.menu_input_pace != MenuInputPace::Stable
            || self.collection_guard
            || self.match_active()
            || self.match_popup_fast_context()
            || matches!(action.inner(), BotAction::IdleTap | BotAction::Wait(_) | BotAction::Nothing)
        {
            return 0;
        }
        match self.last_page {
            PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage
            | PageKind::PointsPage | PageKind::ItemList | PageKind::PurchaseDialog
            | PageKind::DifficultyPage | PageKind::LeagueSquadPage | PageKind::KeyMatchDialog
            | PageKind::LeagueInfoPage | PageKind::MatchStartPage | PageKind::HasConfirm
            | PageKind::MatchHistory | PageKind::CampaignGridPage => STABLE_MENU_EXTRA_GAP_MS,
            _ => 0,
        }
    }

    /// G18：一次抖动采样。`human_pacing_enabled=false` 时返回原值（固定间隔）；
    /// 开启时按 `HumanPacer` 对数正态采样（上限 `human_jitter_ms`）。
    pub(super) fn jitter_ms(&mut self, base: u64) -> u64 {
        if !self.cfg.timing.human_pacing_enabled {
            return base;
        }
        let cap = self.cfg.timing.human_jitter_ms.max(0) as u64;
        self.pacer.sample(base as i64, 40, cap.max(base) as i64)
    }

    pub(super) fn idle_tap_due(&self) -> bool {
        let effective = self.idle_tap_next_interval_ms.min(self.idle_tap_bounds_ms().1);
        self.last_idle_tap_at
            .is_none_or(|t| t.elapsed().as_millis() >= u128::from(effective))
    }

    pub(super) fn press_and_release(
        &mut self, action: &BotAction, pad: &mut dyn PadSink,
    ) -> Option<(Instant, Duration)> {
        if self.step_interrupted() || !self.input_gap_left(Instant::now()).is_zero() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            return None;
        }
        self.progress.note_press(Instant::now());
        pad.publish(&Self::action_to_pad_state(action.clone()));
        pad.heartbeat(pad_tick_ms());
        let hold = self.press_hold_ms(action);
        let interrupted = self.sleep_interruptible(hold);
        pad.publish(&PadState::neutral());
        let released_at = Instant::now();
        // Still retain the minimum gap if a pause interrupts a held key.
        let gap = Duration::from_millis(self.press_gap_ms(action));
        if interrupted {
            pad.heartbeat(pad_tick_ms());
        }
        Some((released_at, gap))
    }

    /// 执行一个动作：按键类先发布按压态（并刷一次心跳），按
    /// `tap_hold_ms` 后松手，再等 `tap_gap_ms`；`Wait(ms)` 先发一次中性状态
    /// 并刷一次心跳再等；`IdleTap` 按挂机节奏节流按 A（B1：未到随机间隔
    /// `idle_tap_min_ms`~`idle_tap_max_ms` 只发中性状态 + 心跳，不按键，
    /// 保持 200ms 循环响应性与快速停机）；`Nothing` 只发一次中性状态
    /// 防残留半按（B12：停机路径 `tick` 返 `Nothing` 时同样走这里）。
    /// 长等待都可被 [`BotEngine::set_stop_flag`] 的信号中断，中断时先发
    /// 中性状态再返回，不留半按。
    pub fn execute(&mut self, action: BotAction, pad: &mut dyn PadSink) {
        if self.step_interrupted() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            return;
        }
        // G19：DryRun 拦截全部手柄输出并记日志，同时跳过活性探针计数。
        if self.cfg.dry_run {
            eprintln!("[DryRun] 本应按 {action:?}");
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            return;
        }
        // G10①：按键计入活性探针（同屏文字不变期间的按键数；
        // `WaitAfter` 由内层按键计一次，不重复计）。
        match action {
            BotAction::Wait(ms) => {
                pad.publish(&PadState::neutral());
                pad.heartbeat(pad_tick_ms());
                self.sleep_interruptible_with_heartbeat(ms, pad);
            }
            BotAction::IdleTap => {
                if !self.input_gap_left(Instant::now()).is_zero() || !self.idle_tap_due() {
                    pad.publish(&PadState::neutral());
                    pad.heartbeat(pad_tick_ms());
                    return;
                }
                self.progress.note_press(Instant::now());
                pad.publish(&Self::action_to_pad_state(BotAction::Confirm));
                pad.heartbeat(pad_tick_ms());
                let hold = self.jitter_ms(self.cfg.timing.tap_hold_ms.max(0) as u64);
                let interrupted = self.sleep_interruptible(hold);
                pad.publish(&PadState::neutral());
                if interrupted {
                    pad.heartbeat(pad_tick_ms());
                    return;
                }
                let gap = self.jitter_ms(self.cfg.timing.tap_gap_ms.max(0) as u64);
                self.sleep_interruptible_with_heartbeat(gap, pad);
                pad.heartbeat(pad_tick_ms());
                self.last_idle_tap_at = Some(Instant::now());
                self.idle_tap_next_interval_ms = self.next_idle_tap_interval_ms();
            }
            BotAction::Nothing => {
                pad.publish(&PadState::neutral());
                pad.heartbeat(pad_tick_ms());
            }
            // G03：按键 + 等待（等待可被 stop_flag 中断，切 ≤50ms 片并在中性期每 ≤200ms 续心跳）。
            BotAction::WaitAfter(inner, wait_ms) => {
                let inner_action = (*inner).clone();
                self.execute(inner_action, pad);
                self.sleep_interruptible_with_heartbeat(wait_ms, pad);
            }
            _ => {
                if let Some((_, gap)) = self.press_and_release(&action, pad) {
                    self.sleep_interruptible_with_heartbeat(gap.as_millis() as u64, pad);
                }
            }
        }
    }

    /// 200ms 节拍心跳：刷新共享内存里的心跳时间戳（调用方每轮都应调，
    /// 即使本轮无按键——代理侧按心跳判写者存活）。
    pub fn heartbeat(&mut self, pad: &mut dyn PadSink) {
        let _ = self;
        pad.heartbeat(pad_tick_ms());
    }

    /// Bind a decision to the current observation before publishing gamepad input.
    pub(super) fn execute_on_observation(
        &mut self,
        action: BotAction,
        obs: &Observation,
        evidence: FrameEvidence,
        captured_at_ms: u64,
        source: &mut dyn Capturer,
        pad: &mut dyn PadSink,
    ) -> (BotAction, Duration) {
        self.last_feedback_submitted = false;
        self.last_feedback_press = None;
        self.last_suppressed_action = None;
        let timing = self.timing_frame.take();
        let league_debit_input = self.last_decision_reason.as_ref()
            .is_some_and(|reason| reason.code == "league_debit_focus_review");
        let foreground_notice_confirm = std::mem::take(&mut self.foreground_notice_confirm_this_tick)
            && action.is_confirm() && evidence.ocr == EvidenceOrigin::CurrentFrame;
        let reserved_dialog_confirm = self.dialog_review.has_pending_confirm()
            && action.is_confirm() && evidence.ocr == EvidenceOrigin::CurrentFrame;
        // Re-check at the hardware boundary as well as at scenario decision.
        if !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_))
            && !self.input_gap_left(Instant::now()).is_zero()
        {
            self.last_suppressed_action = Some((format!("{action:?}"), "input_gap_suppressed"));
            self.diagnostic_reason("input_gap_suppressed", "按键最小间隔未到，本次操作已暂缓。");
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            return (BotAction::Nothing, Duration::ZERO);
        }
        // A back action from a mis-entered page has the same freshness requirement
        // as a direction or confirmation on the hub.
        let expected = if foreground_notice_confirm || obs.evidence_stale || obs.mostly_black {
            None
        } else {
            transition_expectation(self.last_page, &action)
        };
        let ladder_promotion_confirm = self.last_decision_reason.as_ref()
            .is_some_and(|reason| reason.code == "ladder_promotion")
            && action.is_confirm() && evidence.ocr == EvidenceOrigin::CurrentFrame;
        let hub_confirm_without_focus = self.last_page == PageKind::MatchHub
            && action.is_confirm() && !evidence.visual_focus
            && !foreground_notice_confirm && !ladder_promotion_confirm && !reserved_dialog_confirm;
        let mut measured = MeasuredPad {
            sink: pad,
            submit: Duration::ZERO,
            pressed_at: None,
            released_at: None,
            submitted: None,
        };
        let action = if hub_confirm_without_focus {
            self.last_suppressed_action = Some((format!("{action:?}"), "hub_confirm_without_focus"));
            self.diagnostic_reason("hub_confirm_without_focus", "比赛页未核验到高亮焦点，本次确认已拦截。");
            BotAction::Nothing
        } else if (obs.evidence_stale || obs.mostly_black)
            && !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_))
        {
            self.last_suppressed_action = Some((format!("{action:?}"), "stale_or_black_suppressed"));
            self.diagnostic_reason("stale_or_black_suppressed", "画面过期或黑屏，本次操作已拦截。");
            BotAction::Nothing
        } else {
            action
        };
        let scenario_transition = self.active.filter(|_| action.is_confirm())
            .and_then(|i| self.scenarios[i].pending_ui_transition());
        let policy = std::mem::take(&mut self.confirm_pacing);
        let is_deferred = policy.deferred(&action) && !self.cfg.dry_run;
        let destination = if !self.cfg.dry_run && !self.collection_guard && !self.match_active
            && evidence.ocr == EvidenceOrigin::CurrentFrame && expected.is_some()
        {
            input_review::FocusReview::destination(self.last_page, obs, &action)
        } else { None };
        let difficulty = if !self.cfg.dry_run && !self.collection_guard && !self.match_active
            && self.active_scenario_id() == Some("intl") && evidence.ocr == EvidenceOrigin::CurrentFrame
            && expected.is_some() && self.last_page == PageKind::DifficultyPage
        {
            input_review::DifficultyReview::target(obs, &action)
        } else { None };
        let capture_settle = wait_for_page_capture(self.last_page, &action, scenario_transition.is_some());
        let mut menu_review = if !is_deferred && destination.is_none() && difficulty.is_none()
            && !self.cfg.dry_run && !self.collection_guard && !self.match_active && !league_debit_input
            && evidence.ocr == EvidenceOrigin::CurrentFrame
        {
            input_review::MenuSettleReview::begin(self.active.map(|i| self.scenarios[i].id()), self.last_page, obs,
                &action, scenario_transition, capture_settle, Instant::now())
        } else { None };
        let adaptive_menu = menu_review.is_some();
        let mut timing_release = None;
        let action = if is_deferred {
            if let Some((released_at, gap)) = self.press_and_release(&BotAction::Confirm, &mut measured) {
                let ready = released_at + gap;
                self.next_input_at = Some(ready);
                timing_release = Some(released_at);
                self.confirmed_after_release = None;
                source.discard_frames_before(released_at);
                if !self.step_interrupted() {
                    self.confirm_watch = measured.pressed_at.and_then(|pressed| policy.begin(pressed, ready));
                }
            }
            BotAction::Confirm
        } else {
            let tap = if destination.is_some() || difficulty.is_some() || adaptive_menu { action.inner().clone() } else { action.clone() };
            self.execute(tap, &mut measured);
            action
        };
        if let (Some(mut review), Some(released)) = (menu_review.take(), measured.released_at) {
            if !self.step_interrupted() {
                let until = (Instant::now() + Duration::from_millis(action.wait_ms()))
                    .max(if capture_settle { released + PAGE_CAPTURE_SETTLE } else { released });
                review.arm(released, until);
                self.page_transition.menu_settle = Some(review);
                // Do not accept a pre-release capture or wait the old full second.
                let ready = released + Duration::from_millis(200);
                source.discard_frames_before(ready);
                self.page_transition.capture_not_before = Some(ready);
            }
        }
        if let Some(pressed) = measured.pressed_at {
            if measured.submitted.is_some() && !self.cfg.dry_run && evidence.ocr == EvidenceOrigin::CurrentFrame {
                if self.decision_code() == Some("login_recovery") {
                    self.login_recovery.submitted(&action);
                }
                self.note_popup_press(obs, &action, pressed);
            }
            if action.is_confirm() && evidence.ocr == EvidenceOrigin::CurrentFrame
                && !foreground_notice_confirm && !ladder_promotion_confirm && !reserved_dialog_confirm
            {
                self.match_entry.submitted(pressed);
            }
            self.loop_watch.pressed(self.last_page, obs, &action, pressed);
            self.note_submenu_navigation_press(obs, &action, pressed);
            self.wait_watch.force_read |= self.loop_watch.needs_review();
        }
        if let Some(released_at) = measured.released_at.filter(|_| scenario_transition.is_some() || league_debit_input) {
            source.discard_frames_before(released_at);
        }
        if let (Some(pressed_at), Some(expected)) = (measured.pressed_at, expected) {
            if scenario_transition.is_none() || measured.released_at.is_none() {
                // The key-down frame may still show the previous focus.
                source.discard_frames_before(measured.released_at.unwrap_or(pressed_at));
            }
            if let Some(row) = difficulty.filter(|_| measured.released_at.is_some()) {
                self.page_transition.difficulty_review = Some(input_review::DifficultyReview {
                    row, until: Instant::now() + Duration::from_millis(action.wait_ms()),
                });
            }
            let weekly_entry = self.active_scenario_id() == Some("intlweekly");
            self.page_transition.focus_review = measured.released_at.and_then(|released| {
                input_review::FocusReview::begin(self.last_page, obs, &action, released)
                    .map(|review| review.for_weekly_entry(weekly_entry))
            });
            if let (Some(review), Some(title)) = (&mut self.page_transition.focus_review, destination) {
                review.defer(title, Instant::now() + Duration::from_millis(action.wait_ms()));
            }
            let event = NavigationEvent {
                frame: self.observation_sequence,
                captured_at_ms,
                scenario: self.active_scenario_id().unwrap_or_default().to_string(),
                from: self.last_page_label(),
                expected,
                action: format!("{:?}", action.inner()),
                dequeue_to_pad_ms: timing.and_then(|t| pressed_at.checked_duration_since(t.dequeued))
                    .map(|d| d.as_millis() as u64),
                focus_before: super::navigation_focus(self.last_page, obs),
                unchanged_at_ms: None,
                observed_frame: None,
                observed_at_ms: None,
                observed: None,
                focus_after: None,
                ocr_words: 0,
                fresh_ocr: false,
                ignored_frames: 0,
                evidence_before: evidence,
                evidence_after: None,
            };
            self.navigation_events.push(event.clone());
            self.page_transition.observation = Some(event);
        }
        if !adaptive_menu && !foreground_notice_confirm && (!is_deferred || scenario_transition.is_some())
            && wait_for_page_capture(self.last_page, &action, scenario_transition.is_some())
        {
            if let Some(released) = measured.released_at {
                self.page_transition.settle_after(released);
            }
        }
        let submission = timing.zip(measured.pressed_at);
        if !self.cfg.dry_run {
            if let (Some(perf), Some((origin, pressed))) = (&self.session_performance, submission) {
                perf.pad_submission(origin, pressed);
            }
        }
        if let Some((origin, pressed)) = submission.filter(|_| self.perf_trace_sink.is_some()) {
            if let Some(previous) = self.page_transition.trace.take() {
                self.emit_perf_trace(&previous.render(None, "已有下一次输入"));
            }
            // Only trace confirmed match destinations where validation is known.
            // Other UI changes are observations, not evidence a key was consumed.
            if (is_deferred && timing_release.is_some())
                || scenario_transition.is_some()
                || (self.last_page == PageKind::MatchStartPage && action.is_confirm())
            {
                self.page_transition.trace = Some(ActionTiming {
                    origin, pressed, released: timing_release.or(measured.released_at), scenario_transition,
                });
            }
        }
        if measured.pressed_at.is_some() && !matches!(action.inner(), BotAction::IdleTap) {
            self.pending_ui_refresh = true;
        }
        let action = if self.step_interrupted() && measured.pressed_at.is_none() {
            if !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_)) {
                self.last_suppressed_action = Some((format!("{action:?}"), "step_interrupted"));
                self.diagnostic_reason("step_interrupted", "收到暂停或停止信号，取消本次按键提交。");
            }
            BotAction::Nothing
        } else {
            action
        };
        self.last_feedback_submitted = measured.pressed_at.is_some()
            && !self.cfg.dry_run && !matches!(action.inner(), BotAction::IdleTap);
        self.last_feedback_press = if self.last_feedback_submitted { measured.submitted } else { None };
        (action, measured.submit)
    }
}
