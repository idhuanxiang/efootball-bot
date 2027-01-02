use super::*;

pub(super) const STEADY_IN_MATCH_SKIP_WAIT_MS: u64 = 350;

impl BotEngine {
    // ---- 纯决策：派发 ----

    /// 一轮决策：按「弹窗（专属页除外）> 场景 > MatchBrain > IdleTap」派发。
    /// 纯函数（不碰手柄、不做 I/O），便于离线单测。
    /// 每轮先做比赛会话观察（B3）：终场记账不依赖派发走到哪一支。
    pub fn tick(&mut self, obs: &Observation) -> BotAction {
        self.tick_with_fragment_reread(obs, true, &mut |_| None)
    }

    pub(super) fn foreground_notice_ocr_due(&self, mostly_black: bool, now: Instant) -> bool {
        !self.session.paused && !mostly_black && self.popup.foreground_notice_pending()
            && self.last_ocr_attempt_at.is_none_or(|at|
                now.saturating_duration_since(at) >= Duration::from_millis(VERIFIED_POPUP_RECHECK_MS))
    }

    pub(super) fn match_popup_fast_context(&self) -> bool {
        !self.match_brain.login_recovery()
            && (self.match_active() || self.match_brain.in_settlement_chain()
                || self.match_brain.in_match_recently())
    }

    pub(super) fn watch_verified_popup_confirm(&mut self, action: BotAction) -> BotAction {
        if action.is_confirm() && action.wait_ms() == ORDINARY_CONFIRM_WAIT_MS {
            self.confirm_pacing = ConfirmPacing::VerifiedReplay;
            return action.with_wait(VERIFIED_POPUP_RECHECK_MS);
        }
        action
    }

    // Replay modal waits run after reconnect arbitration. The cutscene
    // wait uses the same evaluator before any scenario/session step.
    pub(super) fn wait_after_popup_confirm(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> Option<BotAction> {
        self.confirm_observation_wait(ConfirmPacing::VerifiedReplay, page, obs, fresh_ocr, Instant::now())
    }

    pub(super) fn confirm_observation_wait(
        &mut self, policy: ConfirmPacing, page: PageKind,
        obs: &Observation, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        let watch = self.confirm_watch.filter(|watch| watch.policy == policy)?;
        let remaining = watch.expires.saturating_duration_since(now);
        if remaining.is_zero() || self.remembered_match_destination(page, obs, fresh_ocr) {
            self.confirm_watch = None;
            return None;
        }
        // Reobserve a changing destination sooner, preserving the original input deadline.
        let interval = if obs.evidence_stale && !obs.mostly_black && !self.cfg.timing.compat_mode {
            policy.recheck_ms().min(CUTSCENE_RECHECK_MS)
        } else {
            policy.recheck_ms()
        };
        Some(BotAction::Wait(interval.min(remaining.as_millis() as u64 + 1)))
    }

    pub(super) fn confirmed_match_destination(page: PageKind, obs: &Observation, fresh_ocr: bool) -> bool {
        if !fresh_ocr || obs.evidence_stale || obs.mostly_black
            || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
        {
            return false;
        }
        let positive_destination = match page {
            PageKind::InMatch => obs.probes.pitch_like && crate::match_brain::has_live_match_hud(obs),
            PageKind::FullTime => crate::match_brain::is_settlement_evidence(obs),
            _ => false,
        };
        positive_destination && !crate::match_brain::is_replay_cutscene(obs)
            && !crate::match_brain::is_skip_overlay(obs)
    }

    pub(super) fn remembered_match_destination(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> bool {
        // The same capture key is required even when the text was already read
        // during the mandatory input gap. Changed/invalid pixels never inherit it.
        let exact_read = self.confirmed_after_release.is_some()
            && self.confirmed_after_release == self.last_ocr_frame;
        let confirmed = Self::confirmed_match_destination(page, obs, fresh_ocr || exact_read);
        self.confirmed_after_release = if confirmed { self.last_ocr_frame } else { None };
        confirmed
    }

    pub(super) fn input_gap_left(&self, now: Instant) -> Duration {
        self.next_input_at.map_or(Duration::ZERO, |ready| ready.saturating_duration_since(now))
    }

    pub(super) fn gap_observation_wait(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        let gap = self.input_gap_left(now);
        if gap.is_zero() {
            self.next_input_at = None;
            return None;
        }
        if self.confirm_watch.is_some() {
            let obs = frame_page.obs;
            self.remembered_match_destination(frame_page.get(&self.match_brain), obs, fresh_ocr);
        }
        Some(BotAction::Wait(CUTSCENE_RECHECK_MS.min(gap.as_millis() as u64 + 1)))
    }

    pub(super) fn can_watch_cutscene_confirm(
        &self, page: PageKind, obs: &Observation, action: &BotAction,
    ) -> bool {
        action.is_confirm() && action.wait_ms() == CUTSCENE_CONFIRM_WAIT_MS
            && matches!(page, PageKind::InMatch | PageKind::HasConfirm | PageKind::Unknown)
            && self.match_popup_fast_context()
            && !obs.evidence_stale && !obs.mostly_black
            && !obs.probes.unlabelled_popup_button && obs.popup_buttons.len() < 2
            && !crate::match_brain::is_game_settings_dialog(obs)
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_login_reward_overlay(obs)
            && (crate::match_brain::is_replay_cutscene(obs) || crate::match_brain::is_skip_overlay(obs))
    }

    /// In an already active match, a clear skip/continue needs only the current
    /// frame. An unclassified pitch transition may try A through the same
    /// existing post-release watch, never through a queued series of presses.
    pub(super) fn fast_match_transition_confirm(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> Option<BotAction> {
        use crate::match_brain::{
            has_live_match_hud, is_difficulty_choice, is_game_settings_dialog,
            is_login_reward_overlay, is_settlement_evidence,
            UNKNOWN_CUTSCENE_MAX_WORDS,
        };

        if !fresh_ocr
            || !self.match_active()
            || !self.match_brain.in_match_recently()
            || self.match_brain.in_settlement_chain()
            || self.match_brain.login_recovery()
            || !matches!(page, PageKind::InMatch | PageKind::Unknown | PageKind::HasConfirm)
            || obs.evidence_stale || obs.mostly_black
            || obs.probes.unlabelled_popup_button
            || has_live_match_hud(obs)
            || self.match_brain.replay_button_count(obs) >= 2
            || obs.popup_buttons.iter().any(|button| !button.is_confirm)
            || is_difficulty_choice(obs) || is_game_settings_dialog(obs)
            || is_login_reward_overlay(obs) || is_settlement_evidence(obs)
            || obs.contains_any(&[
                "跳过比赛", "取消", "退出", "放弃", "重新开始", "付款", "购买", "领取",
                "skip match", "cancel", "quit match", "restart match",
            ])
        {
            return None;
        }

        let replay_title = obs.contains_any(&["进球回放", "精彩回放", "比赛回放"]);
        let clear_prompt = obs.words.iter().chain(obs.merged_words().iter()).any(|word| {
            if word.y + word.h * 0.5 < 0.68 {
                return false;
            }
            let token = crate::ocr_norm::normalize_text(&word.text).to_ascii_lowercase();
            matches!(token.as_str(), "跳过" | "skip" | "按任意键")
                || ((replay_title || obs.probes.pitch_like) && matches!(
                    token.as_str(), "继续" | "继续比赛" | "点击继续" | "continue"
                ))
        }) || (replay_title && obs.popup_buttons.iter().any(|button| {
            matches!(button.label.as_str(), "继续" | "确认" | "确定" | "確定" | "ok" | "confirm")
        }));
        let unknown_pitch_transition = page == PageKind::Unknown
            && obs.probes.pitch_like && !obs.probes.mostly_light_page
            && !obs.probes.dialog_panel_on_black
            && self.match_brain.replay_button_count(obs) == 0
            && (1..=UNKNOWN_CUTSCENE_MAX_WORDS).contains(&obs.word_count());
        if !clear_prompt && !unknown_pitch_transition {
            return None;
        }

        self.title_grace.clear();
        self.confirm_pacing = ConfirmPacing::Cutscene;
        Some(BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS))
    }

    pub(super) fn cutscene_observation_wait(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        // Avoid classifying every tick just to discover no watch is armed.
        self.confirm_watch.filter(|watch| watch.policy == ConfirmPacing::Cutscene)?;
        self.confirm_observation_wait(
            ConfirmPacing::Cutscene, frame_page.get(&self.match_brain), frame_page.obs, fresh_ocr, now,
        )
    }

    pub(super) fn tick_with_fragment_reread(
        &mut self, obs: &Observation, fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        self.tick_frame(&self.frame_page(obs), fresh_ocr, reread)
    }

    pub(super) fn diagnostic_reason(&mut self, code: &'static str, detail: &'static str) {
        self.last_decision_reason = Some(crate::scenario::DecisionReason::new(code, None, detail));
    }

    pub(super) fn tick_frame(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        let action = self.decide_frame(frame_page, fresh_ocr, reread);
        if action.is_confirm() && !frame_page.obs.popup_buttons.is_empty() {
            self.pending_ui_refresh = true;
        }
        action
    }

    fn decide_frame(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        let obs = frame_page.obs;
        let previous_focus = self.match_entry.focus.take();
        self.match_entry.candidate = None;
        self.last_decision_reason = None;
        self.confirm_pacing = ConfirmPacing::Ordinary;
        self.foreground_notice_confirm_this_tick = false;
        if self.session.stopped {
            // G12：停止时每日统计 end_session 落盘（幂等：无会话时只刷盘）。
            self.diagnostic_reason("engine_stopped", "本轮决策前挂机已停止。");
            self.end_daily_session();
            return BotAction::Nothing;
        }
        if self.session.paused && !self.session.step_once {
            self.diagnostic_reason("engine_paused", "挂机已暂停。");
            return BotAction::Nothing;
        }
        // During this window the engine may observe, but must not move any
        // scenario/session state or retry A until the new destination is proven.
        let now = Instant::now();
        if self.queue_return.is_some() {
            if self.session.paused { self.session.step_once = false; }
            return self.review_queue_return(obs, frame_page.get(&self.match_brain), fresh_ocr, now);
        }
        if let Some(wait) = self.gap_observation_wait(frame_page, fresh_ocr, now)
            .or_else(|| self.cutscene_observation_wait(frame_page, fresh_ocr, now))
        {
            if self.session.paused { self.session.step_once = false; }
            self.diagnostic_reason("post_input_wait", "上一次按键后等待输入间隔或页面复核。");
            return wait;
        }
        // 不把旧词块/检测与新像素混用。等当前帧完成推理后，才让场景推进
        // 状态或消费队列（仅在 execute 丢弃按键会让状态机误认为已执行）。
        if obs.evidence_stale && !obs.mostly_black {
            self.diagnostic_reason("stale_evidence", "识别证据未与当前画面对应，等待新识别。");
            self.dialog_review.invalidate_frame();
            return BotAction::Wait(if self.steady_observation_skipped {
                STEADY_IN_MATCH_SKIP_WAIT_MS
            } else {
                100
            });
        }
        if self.session.paused {
            // 单步：消费掉请求，跑一轮决策，本轮结束后仍处于暂停。
            self.session.step_once = false;
        }

        // 黑帧门控：捕获全黑时不识别不按键（单帧黑只是过场闪黑）。
        if obs.mostly_black {
            self.last_page = PageKind::Black;
            self.last_screen_label = None;
            self.diagnostic_reason("black_frame", "捕获画面为黑帧，等待可用画面。");
            self.clear_black_transition_liveness();
            // An actual black transition belongs to the capture recovery
            // path; it doesn't consume any ambiguity retries.
            self.dialog_review.loading(now);
            self.black_streak = self.black_streak.saturating_add(1);
            // 契约 4 ParkedBlindWatch：连续 3 帧全黑且每次观察间隔 ≥1s
            // → 置恢复请求（宿主消费后恢复游戏窗口）；200ms 常态节拍下
            // 间隔 <1s，计数恒为 1，不会误触发。
            let now = Instant::now();
            let gap_ok = self
                .park
                .last_seen_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1));
            self.park.last_seen_at = Some(now);
            if gap_ok {
                self.park.blind_count += 1;
            } else {
                self.park.blind_count = 1;
            }
            if self.park.blind_count >= 3 {
                self.park.restore_requested = true;
                self.park.blind_count = 0;
            }
            return if self.black_streak >= BLACK_STREAK_SUSTAINED {
                BotAction::Wait(1000)
            } else {
                BotAction::Wait(350)
            };
        }
        self.black_streak = 0;
        self.park.blind_count = 0;
        self.park.last_seen_at = None;

        // G08：自家窗口遮挡游戏画面时整帧丢弃，本拍什么都不做。
        if looks_like_own_gui(obs) {
            self.diagnostic_reason("own_window_visible", "画面识别为本助手界面，未使用这帧执行操作。");
            return BotAction::Nothing;
        }

        // 比赛会话跟踪：开赛/终场/超时判定 + 场次记账（B3），与派发无关。
        // G01：分类走带探针的入口。
        let mut page = frame_page.get(&self.match_brain);
        if fresh_ocr && !obs.evidence_stale && !obs.mostly_black {
            use crate::page_lite::{classify_detailed, Page};
            let vote = classify_detailed(obs);
            let stable = self.page_stabilizer.observe(vote);
            // Only veto a weak pitch guess when the current menu agrees with
            // the stable vote. Never infer a menu action from historical evidence.
            if page == PageKind::InMatch && !self.match_active
                && !crate::match_brain::has_live_match_hud(obs)
                && stable == vote.vote.page && matches!(stable, Page::Hub | Page::Home)
            {
                frame_page.veto_weak_in_match();
                page = PageKind::Unknown;
            }
        }
        self.observe_popup_departure(obs, page, fresh_ocr);
        // The training inventory notice is stop-only. Resolve its explicit
        // evidence before the geometry-only reconnect watcher can wait or
        // confirm the wrong modal. This cannot send input or touch other tasks.
        if matches!(self.active_scenario_id(), Some("intlstudtrain" | "intlstud"))
            && !self.collection_guard
            && crate::scenarios::stud::training_inventory_exhausted(obs)
        {
            if let Some(i) = self.active {
                self.sync_observed_page(page, obs);
                let action = self.scenarios[i].step_on_frame(&frame_page.scenario, &self.cfg, reread);
                if self.scenarios[i].should_stop() && !self.scenarios[i].goal_completed() {
                    self.diagnostic_reason("stud_skill_cards_insufficient", "技能卡数量不足，已停止本次培训。");
                }
                return action;
            }
        }
        let stud_training_menu = matches!(self.active_scenario_id(), Some("intlstudtrain" | "intlstud"))
            && !self.collection_guard
            && matches!(page, PageKind::LeaguePage | PageKind::HasConfirm | PageKind::Unknown | PageKind::ItemList)
            && crate::scenarios::stud::owns_training_menu(obs);
        let stud_buy_menu = matches!(self.active_scenario_id(), Some("intlstudbuy" | "intlstud"))
            && !self.collection_guard
            && matches!(page, PageKind::LeaguePage | PageKind::Unknown | PageKind::ItemList)
            && crate::scenarios::stud::owns_buy_menu(obs);
        let stud_owned_menu = stud_training_menu || stud_buy_menu;
        if is_high_risk_degraded_blocked(page, obs) {
            self.sync_observed_page(page, obs);
            self.diagnostic_reason(
                "degraded_high_risk_guard",
                "推理降级期间遇到购买、消耗或删除确认，等待完整识别后再操作。",
            );
            return BotAction::Wait(150);
        }
        let replacement = !matches!(self.active_scenario_id(), Some("intlstudbuy" | "intlstudtrain" | "intlstud"))
            && PopupBrain::is_replace_dialog(obs);
        if replacement {
            self.sync_observed_page(page, obs);
            if !fresh_ocr || obs.evidence_stale || obs.mostly_black {
                return BotAction::Wait(150);
            }
            if !self.active.is_some_and(|i| self.scenarios[i].accepts_item_replacement(&self.cfg)) {
                self.match_brain.clear_sequence();
                self.popup.clear_regular_dialog();
                self.diagnostic_reason("unrequested_item_replace", "没有待购买物品，返回并保留当前效果。");
                return BotAction::Back.with_wait(1200);
            }
        }
        // Generic single-OK review can dismiss the rejection before the
        // purchase state machine sees it. Latch the skip first, without input.
        if fresh_ocr && !matches!(page, PageKind::InMatch | PageKind::MatchPause) && !self.collection_guard
            && self.active_scenario_id() == Some("intl")
        {
            if let Some(i) = self.active {
                if self.scenarios[i].note_item_purchase_unavailable(obs, &self.cfg) {
                    self.dialog_review.clear_league_debit();
                    self.match_brain.clear_sequence();
                }
            }
        }
        // Only a pending EXP purchase owns this review. The condition/coach
        // items can have the same price but must keep their own behavior.
        let league_debit_price = if self.active_scenario_id() == Some("intl") && !self.collection_guard {
            self.active.and_then(|i| self.scenarios[i].pending_exp_charge(&self.cfg))
        } else { None };
        let spend_prompt = matches!(page, PageKind::PurchaseDialog | PageKind::HasConfirm)
            && super::menu_labels::spend_prompt(&obs.words);
        let price = spend_prompt.then(|| super::menu_labels::dialog_price(&obs.words)).flatten();
        if league_debit_price.is_none() || (fresh_ocr
            && (replacement || (matches!(page, PageKind::LeaguePage | PageKind::PointsPage | PageKind::ItemList)
                && obs.popup_buttons.is_empty() && !obs.probes.dialog_panel_on_black
                && !obs.probes.unlabelled_popup_button)))
        {
            self.dialog_review.clear_league_debit();
        }
        let league_debit_owned = league_debit_price.is_some() && !replacement
            && ((matches!(page, PageKind::PurchaseDialog | PageKind::HasConfirm)
                && spend_prompt && (price == league_debit_price || price.is_none()))
                || (page == PageKind::PurchaseDialog && !spend_prompt)
                || (page == PageKind::HasConfirm && self.dialog_review.league_debit_active()
                    && obs.contains_joined("取消") && !spend_prompt));
        // A recognized workshop foreground belongs to off-route navigation,
        // not to the new league task's purchase UI. Its exit arbiter handles
        // visible B / cancel or waits for the previous receipt; do not send A.
        let studio_departure = self.stud_departure_intent(obs);
        if matches!(page, PageKind::PurchaseDialog | PageKind::HasConfirm) && spend_prompt
            && studio_departure.is_none() {
            if !fresh_ocr || obs.evidence_stale {
                self.sync_observed_page(page, obs);
                return BotAction::Wait(150);
            }
            let approved = page == PageKind::PurchaseDialog && self.active.is_some_and(|i| {
                price.is_some_and(|price| self.scenarios[i].accepts_item_charge(price, &self.cfg))
            });
            if !approved && !league_debit_owned {
                self.sync_observed_page(page, obs);
                self.match_brain.clear_sequence();
                self.popup.clear_regular_dialog();
                return BotAction::Back.with_wait(1200);
            }
        }
        if !matches!(page, PageKind::Unknown | PageKind::Black | PageKind::HasConfirm)
            && !obs.probes.dialog_panel_on_black
        {
            self.popup.clear_regular_dialog();
        }
        if page != self.last_page && self.last_page != PageKind::Unknown {
            self.wait_watch = Default::default();
        }
        self.sync_observed_page(page, obs);
        if fresh_ocr && !obs.evidence_stale {
            self.observed_page_seq = self.observed_page_seq.wrapping_add(1);
        }
        let league_match_conflict = page == PageKind::InMatch && self.active_scenario_id() == Some("intl")
            && crate::scenarios::my_league::is_weekly_residual(obs);
        // 冲突画面不能累积开赛帧数。已有比赛和明确的实时比分仍按原规则跟踪。
        // Ratings or a slow reward transition can outlast both match timers.
        // A pitch vote alone cannot start a second match during settlement.
        let settlement_pitch = page == PageKind::InMatch && self.active_scenario_id() == Some("intl")
            && !self.match_active && self.match_need_menu && self.match_brain.in_settlement_chain()
            && obs.probes.has_pixels && !crate::match_brain::has_live_match_hud(obs);
        let ambiguous_start = (league_match_conflict || settlement_pitch) && !self.match_active
            && !crate::match_brain::has_live_match_hud(obs);
        if page == PageKind::InMatch && obs.probes.pitch_like && !obs.probes.mostly_light_page && !ambiguous_start {
            self.steady_in_match_streak = self.steady_in_match_streak.saturating_add(1);
        } else {
            self.steady_in_match_streak = 0;
        }
        let prior_loop = self.last_loop_diag_at;
        // 冲突帧不给开赛或切页提供证据，但必须继续推进结算停机时限。
        let session_page = if ambiguous_start { PageKind::Unknown } else { page };
        self.record_page_history(session_page, fresh_ocr.then_some(&frame_page.scenario));
        let new_loop = self.last_loop_diag_at.is_some() && self.last_loop_diag_at != prior_loop;
        self.note_hard_case(obs, page, new_loop);
        self.match_brain.observe_page(if settlement_pitch { PageKind::Unknown } else { page }, obs);
        self.observe_match_session(session_page, obs);

        // G15①：比赛中满级提示（OCR 含“满级”+ 60s 节流 → maxed_count）。
        if session_page == PageKind::InMatch && obs.contains_joined("满级") {
            let now = Instant::now();
            if self
                .last_maxed_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(60))
            {
                self.maxed_count += 1;
                self.last_maxed_at = Some(now);
            }
        }

        if !self.session.stopped && !self.cfg.dry_run {
            match self.outage_watch.observe(page, obs, fresh_ocr, Instant::now()) {
                outage_watch::OutageStatus::Clear | outage_watch::OutageStatus::Watching => {}
                outage_watch::OutageStatus::Warn(msg) => {
                    self.diag_logs.push(msg);
                }
                outage_watch::OutageStatus::Stop(reason) => {
                    self.diag.last_fault_cause = Some(fault_diag::FaultCause::ServerOutage);
                    self.diagnostic_reason("outage_guard_stopped", "持续检测到服务器维护或连接异常，环境守卫已自动停止挂机。");
                    self.stop_for_fault(reason);
                    return BotAction::Nothing;
                }
            }
            if self.outage_watch.is_active() || stud_owned_menu {
                // Prevent the 45s static-screen INPUT_DEAD guard from preempting
                // OutageWatch's 5m/10m observation window or freezing stud navigation
                // screens misclassified as `LeaguePage`. StudScenario owns its own fuse.
                self.progress = progress::Progress::default();
                if self.outage_watch.is_active() {
                    self.diag.last_fault_cause = Some(fault_diag::FaultCause::ServerOutage);
                }
            } else {
                let status = self.progress.observe_frame(page, obs, Instant::now(), fresh_ocr);
                if !matches!(&status, progress::Status::Running) {
                    let cause = self.diagnose_current_fault(obs);
                    self.diag.last_fault_cause = Some(cause);
                    self.diag_logs.push(format!("[进度诊断] 初步判断：{} ({})", cause.label(), cause.code()));
                }
                match status {
                    progress::Status::Running => {
                        if !self.progress.stalled_active() {
                            self.diag.last_fault_cause = None;
                        }
                    }
                    progress::Status::Reopen(evidence) => {
                        self.diagnostic_reason("progress_review_reopen", "未观察到菜单推进，已请求复核捕获。");
                        self.diag_logs.push(format!("[进度告警] {evidence} 请求重建当前捕获会话，原因未确认"));
                        return BotAction::Nothing;
                    }
                    progress::Status::Warn(evidence) => {
                        let scenario = self.active.map(|i| self.scenarios[i].id()).unwrap_or("-");
                        self.diag_logs.push(format!("[进度告警] {evidence} 原因未确认（模块={scenario}）"));
                    }
                    progress::Status::Stop(evidence) => {
                        let (summary, detail) = self.progress_stop_detail(&evidence);
                        self.diagnostic_reason("progress_guard_stopped", summary);
                        self.input_not_responding = true;
                        self.mark_recoverable_navigation_stop(obs);
                        self.stop_for_fault(format!("{INPUT_DEAD_NOTE} 观测：{detail}"));
                        return BotAction::Nothing;
                    }
                }
            }
        }

        if !self.cfg.dry_run && !stud_owned_menu && self.progress.needs_confirmation() {
            self.diagnostic_reason("progress_confirmation_pending", "正在复核页面推进，暂不操作。");
            return BotAction::Nothing;
        }
        if !self.session.stopped && !self.session.paused && !self.cfg.dry_run && !self.collection_guard
            && fresh_ocr && self.progress.take_review(Instant::now()) && self.try_hub_return(page, obs)
        {
            self.diag_logs.push("[进度恢复] 已复核比赛入口和焦点，返回上级重新定位一次".into());
            return BotAction::Back.with_wait(1200);
        }
        if !self.cfg.dry_run && !stud_owned_menu && self.progress.hold_input() {
            self.diagnostic_reason("progress_holding_input", "进度保护暂缓按键，等待观测。");
            return BotAction::Nothing;
        }

        // G12：每日统计每拍 observe（5s gap 去重、会话基线与 C# 同口径；
        // 30s 刷盘由 `DailyStatsStore::observe` 内部到期触发）。
        if self.daily_stats.is_some() {
            let now = SystemTime::now();
            let session_start = *self.stats_session_start.get_or_insert(now);
            // O1：`id()` 本就是 `&'static str`，直接传，不再每拍 `to_string()`。
            let mode = self.active.map(|i| self.scenarios[i].id()).unwrap_or("");
            if let Some(store) = self.daily_stats.as_mut() {
                store.observe(
                    now,
                    Some(session_start),
                    self.matches_done.saturating_sub(self.stats_matches_baseline) as i32,
                    self.key_matches.saturating_sub(self.stats_key_matches_baseline) as i32,
                    self.maxed_count as i32,
                    mode,
                );
            }
        }

        if self.session.stopped {
            self.end_daily_session();
            return BotAction::Nothing;
        }

        // G16：标题画面宽限（引擎/共享层统一逻辑）：3 分钟内见过比赛流程
        // 才等（30s 档；赛后链 FullTime 2 分钟内 90s 档），无近期流程立即按 X。
        if page == PageKind::TitleScreen {
            let recent_flow = self.match_brain.in_match_recently()
                || self
                    .timestamps
                    .last_league_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(180));
            let post_match = self
                .timestamps
                .last_fulltime_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(120));
            if self.title_grace.should_wait(recent_flow, post_match) {
                return BotAction::Wait(2000);
            }
        }

        // Keep weak panel geometry and a right-hand btn_back from taking
        // ownership of an unresolved settlement. Explicit reconnect still wins.
        let shared = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let standings = self.active_scenario_id() == Some("intl")
            && crate::screen_predicates::standings_candidate(obs);
        let ratings = shared && crate::screen_predicates::focused_ratings_next(obs);
        // 掉线重连弹窗（系统级，盖在任何界面上）：引擎层统一拦截。
        // G14：版式兜底（`dialog_panel_on_black`）连成 2 轮才 Act。
        let (verdict, text_evidence) = self.reconnect_watch.observe_with_probes(obs, &obs.probes);
        if !text_evidence {
            if let Some(action) = self.review_login_recovery(obs, page, fresh_ocr) {
                self.reconnect_watch.reset();
                return action;
            }
        }
        if !text_evidence && (standings || ratings)
            && (!fresh_ocr || obs.evidence_stale || obs.probes.loading_veto(true)
                || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
                || obs.probes.weekly_footer_unlabelled_button || !obs.popup_buttons.is_empty()
                || crate::screen_predicates::competing_footer(obs)
                || (standings && !crate::screen_predicates::verified_league_postmatch_next(obs))
                || (ratings && !dialog_review::safe_navigation_frame_with_verified_footer(obs, true)))
        {
            self.reconnect_watch.reset();
            self.match_brain.clear_sequence();
            self.wait_watch.force_read = true;
            self.diagnostic_reason("settlement_control_review", "赛后按钮证据不完整，复核当前画面。");
            return self.review_unknown_menu(obs, false, now).unwrap_or(BotAction::Wait(350));
        }
        match verdict {
            ReconnectVerdict::Act | ReconnectVerdict::Pending
                if !text_evidence && ((league_debit_owned && spend_prompt) || obs.probes.unlabelled_popup_button
                    || obs.popup_buttons.iter().any(|b| dialog_review::ordinary(b)
                        && matches!(b.label.as_str(), "ok" | "确定" | "确认"))
                    || PopupBrain::is_current_known_notice(obs, self.active_scenario_id() == Some("intl"),
                        self.active_scenario_id() == Some("intlladder") && page == PageKind::HasConfirm)
                    || (matches!(self.active_scenario_id(), Some("intlstudbuy" | "intlstudtrain" | "intlstud"))
                        && PopupBrain::is_challenge_notice(obs) && !dialog_review::protected(obs))) =>
            {
                // Geometry alone must not steal a currently identified dialog.
                self.reconnect_watch.reset();
            }
            ReconnectVerdict::Act => {
                return self.popup.decide_reconnect(obs);
            }
            ReconnectVerdict::Pending => return BotAction::Wait(RECONNECT_PENDING_WAIT_MS),
            ReconnectVerdict::None => {},
        }

        if let Some(wait) = self.wait_after_popup_confirm(page, obs, fresh_ocr) {
            return wait;
        }

        // 多按钮回放框不能交给场景的排队操作或普通快跳；只认本帧
        // 已验证的按钮焦点。一般弹窗与画面设置仍用原有仲裁顺序。
        if self.match_brain.defer_replay_dialog(page, obs) {
            self.popup.reset();
            let action = PopupBrain::decide_verified_replay_dialog(obs);
            if self.match_popup_fast_context() {
                if action.is_confirm() {
                    return self.watch_verified_popup_confirm(action);
                }
                if action == BotAction::Wait(MULTI_BUTTON_WAIT_MS)
                    && self.replay_popup_fast_waits < MATCH_POPUP_FAST_RECHECKS
                {
                    self.replay_popup_fast_waits += 1;
                    return BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
                }
            }
            return action;
        }
        self.replay_popup_fast_waits = 0;

        // Page history, session/progress guards and textual reconnect all run
        // first. Do not let the former page leak into input tracking.
        if let Some(expected_price) = league_debit_price.filter(|_| league_debit_owned) {
            // Purchase dialogs are excluded from ordinary menu-loop recovery.
            self.loop_watch.clear_routes();
            self.match_brain.clear_sequence();
            self.popup.clear_regular_dialog();
            self.wait_watch.force_read = true;
            if !fresh_ocr || obs.evidence_stale { return BotAction::Wait(150); }
            let focus = if price == Some(expected_price) && page == PageKind::PurchaseDialog
                && obs.probes.has_pixels && !obs.probes.unlabelled_popup_button
            {
                obs.probes.league_debit_focus
            } else { None };
            let action = self.dialog_review.review_league_debit(expected_price, focus, now);
            if action.is_back() {
                self.diag_logs.push(format!(
                    "[我的联赛] 经验道具付款弹窗未核实焦点，超时返回：expected={expected_price} price={price:?} unlabelled={} debit_focus={:?}",
                    obs.probes.unlabelled_popup_button, obs.probes.league_debit_focus
                ));
            }
            if action == BotAction::Nothing {
                self.stop_for_fault("经验道具付款弹窗未能安全退出，已停止自动按键。".to_string());
            }
            self.diagnostic_reason("league_debit_focus_review",
                "经验道具付款确认：只在本帧核实目标积分按钮高亮后确认。");
            return action;
        }

        // A verified weekly pause without a skip command has a visible Back
        // footer. Do not give a pending popup or scenario queue a chance to A.
        if page == PageKind::MatchPause && frame_page.weekly_pause_without_skip {
            self.match_brain.clear_sequence();
            let unverified_middle_button = obs.detects.iter().any(|d| {
                d.c == crate::match_brain::CLASS_BTN_CONFIRM
                    && d.s >= self.cfg.yolo.classify_score as f32
                    && (0.32..=0.68).contains(&(d.x + d.w * 0.5))
                    && (0.28..=0.86).contains(&(d.y + d.h * 0.5))
            });
            return if unverified_middle_button {
                BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)
            } else {
                BotAction::Back.with_wait(2600)
            };
        }

        if stud_training_menu {
            if fresh_ocr && !obs.evidence_stale && !obs.mostly_black
                && !PopupBrain::is_challenge_notice(obs)
            {
                self.popup.clear_foreground_notice();
            }
            if let Some(i) = self.active {
                let action = self.scenarios[i].step_on_frame(&frame_page.scenario, &self.cfg, reread);
                self.diagnostic_reason("stud_training_menu", "专属菜单由技巧工坊训练流程处理。");
                return action;
            }
        }

        if let Some(i) = self.active {
            if let Some(action) = self.scenarios[i].priority_control(obs, &self.cfg) {
                self.match_brain.clear_sequence();
                let detail = self.scenarios[i].priority_control_detail();
                self.diagnostic_reason("ladder_promotion", detail);
                return action;
            }
        }

        let next_footer = matches!(page, PageKind::HasConfirm | PageKind::Unknown | PageKind::FullTime
            | PageKind::LeaguePage | PageKind::MatchHub | PageKind::MainMenu)
            && (dialog_review::DialogReview::has_next_footer(obs)
                || (self.active_scenario_id() == Some("intl")
                    && crate::screen_predicates::verified_league_postmatch_next(obs)));
        if fresh_ocr && page != PageKind::Unknown && !next_footer { self.dialog_review.clear_unknown(); }
        // 赛后统计/回放页的右下角「下一步」属于比赛收尾推进，不走未知页
        // 的普通菜单重试。这样同一张回放帧不会被当成普通未知页反复确认。
        if fresh_ocr
            && !self.collection_guard
            && page == PageKind::FullTime
            && next_footer
            && (crate::match_brain::is_replay_cutscene(obs)
                || obs.contains_any(&["比赛统计", "比赛回放", "精彩回放"]))
            && obs.popup_buttons.is_empty()
            && !popup_safety::fulltime_confirm_blocked(obs)
            && !dialog_review::protected(obs)
        {
            self.diagnostic_reason("post_match_replay_footer", "赛后回放或统计页检测到下一步底栏，按 A 推进。");
            return BotAction::Confirm.with_wait(800);
        }
        if let Some(action) = self.review_return_retry(obs, page, fresh_ocr, now) {
            return action;
        }
        // These exact foreground league receipts own the input even before
        // background menu/submenu classification catches up.
        if PopupBrain::is_challenge_notice(obs) || self.popup.challenge_notice_pending()
            || (self.active_scenario_id() == Some("intl") && PopupBrain::season_end_title(obs).is_some())
        {
            if let Some(action) = self.review_foreground_notice(obs, page, fresh_ocr) {
                return action;
            }
        }
        if let Some(action) = self.leave_wrong_submenu(obs, page, fresh_ocr, now) {
            self.diagnostic_reason("wrong_submenu", "非目标子菜单，返回后重新定位。");
            return action;
        }

        if let Some(action) = self.review_campaign(obs, page, fresh_ocr, now) {
            self.diagnostic_reason("campaign_reward_review", "由赛后活动奖励复核分支决定本轮动作。");
            return action;
        }

        if let Some(action) = self.review_foreground_notice(obs, page, fresh_ocr) {
            return action;
        }

        // A positive league results layout owns ordinary navigation before
        // generic start/confirm fallbacks, including during real loading.
        if self.active_scenario_id() == Some("intl")
            && crate::screen_predicates::verified_league_postmatch_next(obs)
        {
            let action = self.review_unknown_menu(obs, fresh_ocr, now)
                .unwrap_or(BotAction::Wait(350));
            self.diagnostic_reason("league_postmatch_footer", "赛后积分榜或比赛日结果页，核验底栏后推进。");
            return action;
        }

        // Known reward tracks have their own retry budget. Use the footer
        // fallback only when the page-specific route cannot identify the track.
        if next_footer && obs.popup_buttons.is_empty() && !crate::post_match::verified_campaign_progress(obs)
            && self.active.is_some_and(|i| !self.scenarios[i].suppress_popup_on_frame(&frame_page.scenario)
                || (matches!(self.scenarios[i].id(), "intl" | "intlladder") && self.scenarios[i].prepare_activity_reward()))
        {
            if let Some(action) = self.review_unknown_menu(obs, fresh_ocr, now) {
                self.diagnostic_reason("next_footer", "右下角有推进提示，按底栏导航。");
                return action;
            }
        }

        // Stud tasks retain their original control handling and navigation.
        // They do not participate in shared receipt recovery or weekly routing.
        let dialog = match self.active_scenario_id() {
            Some("intlstudbuy" | "intlstudtrain" | "intlstud") =>
                self.review_dialog_controls(frame_page, page, fresh_ocr, now),
            _ => self.review_dialog(frame_page, page, fresh_ocr, now),
        };
        if let Some(action) = dialog {
            let detail = if self.session.stopped {
                "弹窗未推进，已停止输入并请求保存诊断。"
            } else {
                self.dialog_review.decision_detail(&action, obs, fresh_ocr)
            };
            self.diagnostic_reason("dialog_review", detail);
            return action;
        }

        if let Some(action) = self.fast_match_transition_confirm(page, obs, fresh_ocr) {
            return action;
        }

        // Reuse the pre-scenario eligibility only until the scenario can
        // advance its state. The later popup branch recomputes its suppression.
        let pre_scenario_popup = matches!(page, PageKind::Unknown | PageKind::Black | PageKind::HasConfirm)
            && !self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame_page.scenario))
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_game_settings_dialog(obs);
        if pre_scenario_popup && obs.probes.unlabelled_popup_button
            && !PopupBrain::is_replace_dialog(obs)
        {
            // Only this frame has an unread option. Re-evaluate the next
            // frame normally, without remembering a lock or stopping.
            self.popup.clear_regular_dialog();
            self.diagnostic_reason("popup_option_unread", "有弹窗按钮未读到，等待重新识别。");
            return BotAction::Wait(if self.match_popup_fast_context() {
                VERIFIED_POPUP_RECHECK_MS
            } else {
                MULTI_BUTTON_WAIT_MS
            });
        }

        // YOLO 可能漏掉弹窗，仅凭明确的按钮组合接管。
        if pre_scenario_popup && !popup_safety::is_sensitive_generic_popup(obs) {
            let buttons = PopupBrain::button_candidates(obs);
            let single_ok = buttons.len() == 1 && buttons[0].label.eq_ignore_ascii_case("ok");
            let confirm_cancel = buttons.iter().any(|b| b.is_confirm)
                && buttons.iter().any(|b| b.label == "取消");
            if single_ok || confirm_cancel {
                let action = self.popup.decide_with_buttons(obs, &buttons);
                if action != BotAction::Nothing {
                    return action;
                }
            }
        }

        // Weekly's one-shot path never derives a new direction or A from
        // cached OCR. Fresh OCR still uses the ordinary fast capture path.
        if self.active_scenario_id() == Some("intlweekly") && !fresh_ocr
            && (page == PageKind::MatchHub
                || crate::scenarios::classify_menu(obs) == crate::scenarios::MenuScreen::MatchHub)
        {
            self.wait_watch.force_read = true;
            self.diagnostic_reason("weekly_entry_needs_current_ocr", "活动入口需要本帧 OCR，暂不使用缓存定位。");
            return BotAction::Wait(100);
        }

        // Never spend the first ambiguous hub frame on queued navigation.
        // On a persistently ambiguous layout, the next observation can still
        // use the existing bounded fallback instead of waiting indefinitely.
        let hub_focus_retry = obs.hub_focus_needs_retry && obs.focused_hub_slot.is_none()
            && (page == PageKind::MatchHub
                || crate::scenarios::classify_menu(obs) == crate::scenarios::MenuScreen::MatchHub);
        if hub_focus_retry && !std::mem::replace(&mut self.hub_focus_waited, true) {
            self.diagnostic_reason("hub_focus_unverified", "比赛页未确认高亮格，正在复核。");
            return BotAction::Wait(150);
        }
        if !hub_focus_retry {
            self.hub_focus_waited = false;
        }

        // Give reconnect and foreground notices priority over loop recovery.
        if let Some(action) = self.review_loop(page, obs, fresh_ocr, now) {
            self.diagnostic_reason("navigation_loop", if self.session.stopped {
                "复核后仍在重复同一路线，已停止输入。"
            } else { "检测到重复路线，正在重新识别入口和焦点。" });
            self.note_hard_case(obs, page, true);
            return action;
        }

        // ① 当前场景优先（C# `BotEngine.cs` + `MatchBrain.Decide.cs`：场景未接管且为
        // `HasConfirm`（排除难度选择页/画面设置弹窗/专属拦截）时再交给 `PopupBrain`）。
        if let Some(i) = self.active {
            // 开球过场可能早于比赛计数。冲突帧不交给残留页导航，否则会误发 B。
            if settlement_pitch {
                self.wait_watch.force_read = true;
                self.diagnostic_reason("league_settlement_transition", "联赛结算过渡，等待菜单或实时比分。");
                return BotAction::Wait(600);
            }
            if league_match_conflict {
                let wait = BotAction::Wait(150);
                self.review_short_wait(i, page, obs, &wait, now);
                if self.session.stopped {
                    return BotAction::Nothing;
                }
                self.wait_watch.force_read = true;
                self.diagnostic_reason("league_match_conflict", "比赛与活动页识别冲突，等待新画面复核。");
                return wait;
            }
            if let Some(action) = self.review_match_entry(frame_page, page, fresh_ocr, previous_focus, now) {
                return action;
            }
            let action = self.scenarios[i].step_on_frame(&frame_page.scenario, &self.cfg, reread);
            if self.match_entry.blocks_retry(&action) {
                self.wait_watch.force_read = true;
                self.diagnostic_reason("match_entry_relocate", "确认后的目标焦点尚未核实，禁止盲按确认或返回。");
                return BotAction::Wait(250);
            }
            if !action.is_confirm() {
                self.match_entry.candidate = None;
            }
            self.review_short_wait(i, page, obs, &action, now);
            let reason = self.scenarios[i].take_decision_reason();
            if self.session.stopped {
                self.diagnostic_reason("scenario_progress_stopped", "场景进度复核已停止挂机。");
                return BotAction::Nothing;
            }
            if action == BotAction::Nothing && self.scenarios[i].should_stop() {
                self.last_decision_reason = reason.or(Some(crate::scenario::DecisionReason::new(
                    "scenario_requested_stop", None, "当前场景已发出停止请求。",
                )));
                return BotAction::Nothing;
            }
            if action != BotAction::Nothing {
                self.last_decision_reason = reason.or(Some(crate::scenario::DecisionReason::new(
                    "scenario_decision", None, "由当前场景决定，未记录更细的条件。",
                )));
                // G16：非 X 动作清标题宽限计时。
                if !matches!(action.inner(), BotAction::PressX) {
                    self.title_grace.clear();
                }
                return action;
            }
        }

        // ② 弹窗大脑：仅在场景未接管且界面为 `HasConfirm`（排除难度选择/画面设置/场景屏蔽）时运行。
        let popup_excluded = matches!(
            page,
            PageKind::KeyMatchDialog | PageKind::MatchPause | PageKind::PurchaseDialog
        ) || self
            .active
            .is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame_page.scenario));
        if page == PageKind::HasConfirm
            && !popup_excluded
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_game_settings_dialog(obs)
        {
            if let popup_safety::PopupSafety::SensitiveBlocked(hit) =
                popup_safety::classify_generic_popup(obs)
            {
                if !fresh_ocr || obs.evidence_stale {
                    self.diag.last_popup_basis = Some(fault_diag::PopupDecisionInfo {
                        kind: "has_confirm_fallback",
                        basis: hit,
                        blocked_reason: Some(format!("帧未刷新，暂缓处理敏感词「{hit}」")),
                    });
                    return BotAction::Wait(150);
                }
                self.popup.clear_regular_dialog();
                self.diag.last_popup_basis = Some(fault_diag::PopupDecisionInfo {
                    kind: "has_confirm_fallback",
                    basis: hit,
                    blocked_reason: Some(format!("命中敏感词「{hit}」，拒绝自动确认并返回")),
                });
                self.diagnostic_reason(
                    "dangerous_popup_guard",
                    "通用弹窗命中敏感词（解约/出售/删除/重置/放弃/支付/使用金币/消耗/购买/兑换），拒绝确认并返回。",
                );
                return BotAction::Back.with_wait(1200);
            }
            let popup_action = self.popup.decide(obs);
            if popup_action != BotAction::Nothing {
                if !matches!(popup_action.inner(), BotAction::PressX) {
                    self.title_grace.clear();
                }
                self.diagnostic_reason("popup_decision", "由通用弹窗逻辑决定，未记录更细的条件。");
                return popup_action;
            }
        }

        if page == PageKind::Unknown {
            if let Some(action) = self.review_unknown_menu(obs, fresh_ocr, now) {
                self.diagnostic_reason("unknown_menu_review", "未知页仅按当前可见的推进或返回提示操作。");
                return action;
            }
        }

        // ③ 共享决策大脑：先按场景的跳过封锁同步 allow_match_skip（B4：
        // C# 每轮传 `allowMatchSkip: !_skipBlockedThisMatch`）。
        if let Some(i) = self.active {
            let blocked = self.scenarios[i].match_skip_blocked();
            self.match_brain.set_allow_match_skip(!blocked);
        }
        // observe_page above can change login/match context; get checks it.
        let current_page = frame_page.get(&self.match_brain);
        let stud_owned = self.active_scenario_id().is_some_and(|id| id.starts_with("intlstud"));
        let approved_league_purchase = current_page == PageKind::PurchaseDialog
            && super::menu_labels::spend_prompt(&obs.words)
            && self.active.is_some_and(|i| {
                super::menu_labels::dialog_price(&obs.words)
                    .is_some_and(|price| self.scenarios[i].accepts_item_charge(price, &self.cfg))
            });
        let sensitive_fallback = (!stud_owned
            && !approved_league_purchase
            && matches!(current_page, PageKind::HasConfirm | PageKind::PurchaseDialog | PageKind::Unknown)
            && !PopupBrain::is_replace_dialog(obs)
            && !PopupBrain::is_league_points_award(obs))
            .then(|| match popup_safety::classify_generic_popup(obs) {
                popup_safety::PopupSafety::SensitiveBlocked(hit) => Some(hit),
                _ => None,
            })
            .flatten();
        if let Some(hit) = sensitive_fallback {
            if matches!(current_page, PageKind::HasConfirm | PageKind::PurchaseDialog) {
                if !fresh_ocr || obs.evidence_stale {
                    return BotAction::Wait(150);
                }
                self.popup.clear_regular_dialog();
                self.match_brain.clear_sequence();
                self.diag.last_popup_basis = Some(fault_diag::PopupDecisionInfo {
                    kind: "match_brain_guard",
                    basis: hit,
                    blocked_reason: Some(format!("阻止兜底确认：命中敏感词「{hit}」")),
                });
                self.diagnostic_reason(
                    "dangerous_popup_guard",
                    "兜底流程命中敏感词，拒绝自动确认并返回。",
                );
                return BotAction::Back.with_wait(1200);
            }
        }
        let match_action = self.match_brain.decide_classified(obs, &obs.probes, current_page);
        if let Some(hit) = sensitive_fallback {
            if match_action.is_confirm() {
                if !fresh_ocr || obs.evidence_stale {
                    return BotAction::Wait(150);
                }
                self.popup.clear_regular_dialog();
                self.match_brain.clear_sequence();
                self.diag.last_popup_basis = Some(fault_diag::PopupDecisionInfo {
                    kind: "match_brain_guard",
                    basis: hit,
                    blocked_reason: Some(format!("阻止未知页兜底确认：命中敏感词「{hit}」")),
                });
                self.diagnostic_reason(
                    "dangerous_popup_guard",
                    "未知页兜底确认命中敏感词，拒绝确认并返回。",
                );
                return BotAction::Back.with_wait(1200);
            }
        }
        if match_action != BotAction::Nothing {
            // MatchBrain 在暂停菜单回了 Back = 本场确认无法跳过，记到场景上（B4）。
            // G03：Back 可能包在 `WaitAfter` 里，用 `is_back()` 递归判。
            if page == PageKind::MatchPause && match_action.is_back() {
                if let Some(i) = self.active {
                    self.scenarios[i].note_match_pause_back();
                }
            }
            // G16：非 X 动作清标题宽限计时。
            if !matches!(match_action.inner(), BotAction::PressX) {
                self.title_grace.clear();
            }
            if self.can_watch_cutscene_confirm(current_page, obs, &match_action) {
                self.confirm_pacing = ConfirmPacing::Cutscene;
            }
            self.diagnostic_reason("match_flow_decision", "由通用比赛流程决定，未记录更细的条件。");
            return match_action;
        }

        // ④ 比赛内无事 → 空闲轻点；其它 → 什么都不做。
        if page == PageKind::InMatch {
            self.diagnostic_reason("match_idle", "比赛内没有优先动作，使用原有空闲处理。");
            BotAction::IdleTap
        } else {
            self.diagnostic_reason("no_action", "无分支要求提交动作，未记录更细的条件。");
            BotAction::Nothing
        }
    }

    pub(super) fn note_hard_case(&mut self, obs: &Observation, page: PageKind, looping: bool) {
        if !self.cfg.learning.collect_suspicious || self.session.paused || self.cfg.dry_run
            || self.collection_guard || obs.mostly_black || page == PageKind::Black
        {
            self.hard_case.unknown_since = None;
            self.hard_case.pending = None;
            return;
        }
        let now = Instant::now();
        let unknown = if page == PageKind::Unknown {
            now.duration_since(*self.hard_case.unknown_since.get_or_insert(now)) >= Duration::from_secs(5)
        } else {
            self.hard_case.unknown_since = None;
            false
        };
        if obs.evidence_stale || self.hard_case.last_at.is_some_and(|at| {
            now.duration_since(at) < Duration::from_secs(self.cfg.learning.throttle_seconds.max(1) as u64)
        }) {
            return;
        }
        let reason = if looping {
            "navigation-loop"
        } else if unknown {
            "unknown-page"
        } else if matches!(page, PageKind::MatchHub | PageKind::ItemList | PageKind::LeaguePage)
            && !obs.words.is_empty()
            && obs.detects.iter().any(|d| {
                d.c == crate::match_brain::CLASS_MAIN_MENU
                    && d.s >= self.cfg.yolo.classify_score as f32
            })
        {
            "main-menu-disagreement"
        } else {
            return;
        };
        let boxes: Vec<_> = obs.detects.iter().take(12).map(|d| {
            format!("{}@{:.3}[{:.3},{:.3},{:.3},{:.3}]", d.c, d.s, d.x, d.y, d.w, d.h)
        }).collect();
        let history: Vec<_> = self.page_history.iter().rev().take(6).map(|visit| visit.page).collect();
        self.hard_case.pending = Some(format!("{reason} page={page:?} recent_first={history:?} xywh={boxes:?}"));
        self.hard_case.last_at = Some(now);
    }

    // Only annotate the diagnostic history. Never change classification, actions
    // or the independent input and stall guards based on these text anchors.
    fn loop_view(&self, page: PageKind, frame: &crate::scenario::ScenarioFrame<'_>) -> Option<LoopView> {
        let obs = frame.observation;
        if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black {
            return None;
        }
        match self.active_scenario_id()? {
            "intlweekly" if matches!(page, PageKind::LeaguePage | PageKind::HasConfirm) => {
                use crate::scenarios::weekly::WkScreen;
                return match frame.weekly_page() {
                    WkScreen::EventHome if obs.probes.has_pixels
                        && crate::scenarios::weekly::failed_challenge_home(obs)
                        && !obs.probes.loading_veto(true) => Some(LoopView::WeeklyFailed),
                    WkScreen::ChallengeList if obs.contains_joined("挑战清单")
                        && obs.contains_joined("返回") => Some(LoopView::WeeklyList),
                    WkScreen::EventHome if obs.contains_joined("前往比赛")
                        && obs.contains_joined("主要奖励") => Some(LoopView::WeeklyHome),
                    WkScreen::EventSettings if obs.contains_joined("活动设置") => Some(LoopView::WeeklySettings),
                    _ => None,
                };
            }
            "intl" if page == PageKind::LeaguePage => {}
            _ => return None,
        }
        let standings = obs.contains_joined("净胜球") && obs.contains_joined("场数")
            && obs.contains_joined("球队") && obs.contains_joined("排名");
        let home = obs.contains_joined("前往比赛") && crate::screen_predicates::looks_like_league_home(obs);
        match (standings, home) {
            (true, false) => Some(LoopView::Standings),
            (false, true) => Some(LoopView::Home),
            _ => None,
        }
    }

    /// 60 秒内连续三轮交替告警。每次经核实的向前推进最多多观察一轮。
    pub(super) fn record_page_history(&mut self, page: PageKind, fresh: Option<&crate::scenario::ScenarioFrame<'_>>) {
        // Only committed task outcomes separate two menu routes. Neither
        // repeated reads nor moving between cards can replenish a budget.
        if let Some(i) = self.active.filter(|&i| matches!(self.scenarios[i].id(), "intl" | "intlweekly" | "intlladder")) {
            let progress = (self.matches_done, self.scenarios[i].completed_menu_objectives());
            if self.loop_watch.advance(progress) {
                self.page_history.clear();
                self.last_loop_diag_at = None;
            }
        }
        // Starting play breaks a menu loop. A missing read alone does not.
        if page == PageKind::InMatch {
            self.page_history.clear();
            return;
        }
        if matches!(page, PageKind::Unknown | PageKind::Black) {
            return;
        }
        let now = Instant::now();
        let input = self.last_input_receipt().filter(|r| r.submitted && r.accepted)
            .map(|r| (r.session_id, r.sequence));
        if self.page_history.back().is_some_and(|v| v.page == page) {
            // 同次停留只补齐缺失的首次有效识别，不刷新计时或覆盖已有结论。
            if self.page_history.back().is_some_and(|v| v.view.is_none()) {
                let view = fresh.and_then(|frame| self.loop_view(page, frame));
                if let Some(last) = self.page_history.back_mut() {
                    last.view = view;
                    last.input = input;
                }
            }
            return;
        }
        if self.page_history.len() >= 10 {
            self.page_history.pop_front();
        }
        let view = fresh.and_then(|frame| self.loop_view(page, frame));
        self.page_history.push_back(PageVisit { page, at: now, view, input });
        if self.page_history.len() < 6 {
            return;
        }
        let n = self.page_history.len();
        let recent = |offset: usize| &self.page_history[n - 1 - offset];
        let p0 = recent(5).page;
        let p1 = recent(4).page;
        if p0 != p1
            && (0..4).all(|i| recent(i).page == recent(i + 2).page)
            && now.duration_since(recent(5).at) <= Duration::from_secs(60)
            && self
                .last_loop_diag_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            // Repeated text changes cannot reset history or any stall deadline.
            let fourth_pair = n >= 8 && recent(7).page == p0 && recent(6).page == p1;
            if matches!((p0, p1),
                (PageKind::LeaguePage, PageKind::HasConfirm) | (PageKind::HasConfirm, PageKind::LeaguePage))
            {
                // A reversal is not progress.
                let mut views = (0..6).filter_map(|i| recent(i).view);
                let fifth_pair = n >= 10 && recent(9).page == p0 && recent(8).page == p1;
                // The intervening confirmation can be the seventh visit. Only
                // bridge that one visit after a new submission on the list.
                if !fourth_pair && n >= 7 && recent(0).view.is_none()
                    && recent(1).view == Some(LoopView::WeeklyList)
                    && recent(1).input.zip(input).is_some_and(|((a, x), (b, y))| a == b && x < y)
                    && (2..7).find_map(|i| recent(i).view) == Some(LoopView::WeeklyFailed)
                {
                    return;
                }
                if !fifth_pair && fresh.is_some_and(|frame|
                    self.weekly_retry_progress(frame.observation, fourth_pair))
                {
                    return;
                }
                if fourth_pair && !fifth_pair && self.weekly_settings_progress() {
                    return;
                }
                if !fourth_pair && views.next().is_some_and(|latest| {
                    views.find(|&v| v != latest).is_some_and(|v| v.progressed_to(latest))
                }) {
                    return;
                }
            }
            self.last_loop_diag_at = Some(now);
            let scenario = self.active.map(|i| self.scenarios[i].id()).unwrap_or("-");
            self.diag_logs.push(format!(
                "[进度告警] 跨页循环：界面识别结果在 {} ↔ {} 之间多次交替；无法仅凭记录区分实际切页与识别波动（模块={scenario}）。原因未确认。",
                p0.describe(),
                p1.describe(),
            ));
        }
    }

    // A failed challenge may return directly to a reset home, or via the list.
    // Require new submissions and never reset the actual input-loop watchdog.
    fn weekly_retry_progress(&self, obs: &Observation, fourth_pair: bool) -> bool {
        use LoopView::{WeeklyFailed, WeeklyHome, WeeklyList};
        if self.active_scenario_id() != Some("intlweekly") || !obs.probes.has_pixels
            || obs.probes.loading_veto(true) || obs.probes.unlabelled_popup_button
            || !obs.popup_buttons.is_empty()
        {
            return false;
        }
        let mut history = self.page_history.iter().rev().take(8);
        let Some(last) = history.next() else { return false };
        let Some((session, seq)) = last.input else { return false };
        let before = |v: &PageVisit, n| v.input.is_none_or(|(id, s)| id == session && s < n);
        let mut views = history.filter(|v| v.view.is_some());
        let Some(prev) = views.next() else { return false };
        if !before(prev, seq) { return false; }
        match (prev.view, last.view) {
            (Some(WeeklyFailed), Some(WeeklyList)) => !fourth_pair,
            (_, Some(WeeklyHome)) if crate::scenarios::weekly::challenge_wins(obs)
                .is_some_and(|(wins, _)| wins == 0) => {
                if prev.view == Some(WeeklyFailed) { return !fourth_pair; }
                prev.view == Some(WeeklyList) && prev.input.is_some_and(|(_, n)|
                    views.next().is_some_and(|v| v.view == Some(WeeklyFailed) && before(v, n)))
            }
            _ => false,
        }
    }

    // Only a newly observed settings page after a submission qualifies.
    fn weekly_settings_progress(&self) -> bool {
        use LoopView::{WeeklyHome, WeeklyList, WeeklySettings};
        let mut recent = self.page_history.iter().rev().take(10);
        let Some(last) = recent.next() else { return false };
        if last.view != Some(WeeklySettings) { return false; }
        let Some((session, seq)) = last.input else { return false };
        let mut views = recent.take(7).filter(|v| v.view.is_some());
        let Some(home) = views.next() else { return false };
        home.view == Some(WeeklyHome)
            && home.input.is_none_or(|(id, before)| id == session && before < seq)
            && views.find(|v| v.view != Some(WeeklyHome)).is_some_and(|v| v.view == Some(WeeklyList))
    }
}

impl BotEngine {
    /// 将代理消费回执状态合入进度保护停止原因，避免「无法据此确认」盲猜。
    pub(super) fn progress_stop_detail(&self, evidence: &str) -> (&'static str, String) {
        const UNKNOWN_TAIL: &str = "无法据此确认游戏是否收到输入。";
        if self.diag.last_pad_submit_failed_at.is_some() {
            let detail = evidence.replace(UNKNOWN_TAIL, "手柄输入提交失败，请检查虚拟手柄驱动或重新连接。");
            return ("未核验到有效推进，且最近一次手柄输入提交失败。", detail);
        }
        match self.diag.last_proxy_read_advanced {
            Some(false) => {
                let detail = evidence.replace(
                    UNKNOWN_TAIL,
                    "代理回执停滞（游戏未读取代理输入），请在 Steam 属性中禁用 Steam 输入并重启游戏。",
                );
                ("代理回执停滞，游戏未读取手柄代理输入。", detail)
            }
            Some(true) => {
                let detail = evidence.replace(
                    UNKNOWN_TAIL,
                    "游戏已读取代理输入，但页面与焦点未推进（疑似焦点偏移、遮挡或游戏卡顿）。",
                );
                ("游戏已读取代理输入，但页面与焦点未推进。", detail)
            }
            None => {
                let detail = match self.diag.last_proxy_heartbeat_fresh {
                    Some(true) => evidence.replace(UNKNOWN_TAIL, "代理近期有心跳，但无法据此确认游戏是否收到输入。"),
                    Some(false) => evidence.replace(UNKNOWN_TAIL, "最近一次代理心跳检查异常；无法据此确认游戏是否收到输入。"),
                    None => evidence.to_string(),
                };
                ("未核验到有效推进，进度保护停止；未确认游戏是否收到输入。", detail)
            },
        }
    }

    /// Resolve pending input reviews against this frame before dispatching a decision.
    pub(super) fn reviewed_decision(
        &mut self,
        frame_page: &FramePage<'_>,
        fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        let obs = frame_page.obs;
        self.last_decision_reason = None;
        if self.queue_return.is_some() {
            // Do not let a previous scenario's focus verification send input during handoff.
            return self.tick_frame(frame_page, fresh_ocr, reread);
        }
        if self.page_transition.menu_settle.is_some() {
            let mode = self.active.map(|i| self.scenarios[i].id());
            let owned = self.page_transition.menu_settle.as_ref().and_then(|r| r.label())
                .is_some_and(|label| self.active.is_some_and(|i| {
                    let scenario = &self.scenarios[i];
                    scenario.pending_ui_transition() == Some(label)
                        && scenario.transition_reached_on_frame(&frame_page.scenario)
                }));
            let now = Instant::now();
            let timing = self.page_transition.menu_settle.as_ref().map(|r| r.timing_summary(now));
            let route = self.page_transition.menu_settle.as_ref().and_then(|r| r.route());
            let settle_fresh = fresh_ocr
                || (!obs.evidence_stale && obs.probes.has_pixels && !obs.words.is_empty());
            match input_review::MenuSettleReview::check(&mut self.page_transition.menu_settle,
                mode, frame_page.get(&self.match_brain), obs, settle_fresh, owned, now)
            {
                input_review::Outcome::Wait => {
                    if obs.mostly_black {
                        self.last_page = PageKind::Black;
                        self.last_screen_label = None;
                    } else {
                        self.sync_observed_page(frame_page.get(&self.match_brain), obs);
                    }
                    self.diagnostic_reason("menu_transition_review", "按键已松开，短间隔复核目标页面，不重复发送指令。");
                    let eligible = fresh_ocr && self.inference_pressure == 0 && !self.cfg.timing.compat_mode
                        && !obs.mostly_black && !obs.yolo_timed_out && obs.probes.has_pixels
                        && !obs.probes.dialog_panel_on_black && obs.popup_buttons.is_empty()
                        && !obs.probes.unlabelled_popup_button && !self.collection_guard;
                    let delay = self.page_transition.menu_settle.as_ref()
                        .map(|r| r.next_poll(now, self.costs.total(), eligible && !obs.evidence_stale, &self.page_transition.cadence)).unwrap_or(120);
                    return BotAction::Wait(delay);
                }
                input_review::Outcome::Proceed => {
                    if fresh_ocr && !obs.evidence_stale && obs.popup_buttons.is_empty() && self.inference_pressure == 0 {
                        if let Some((elapsed, _, _)) = timing {
                            self.page_transition.cadence.record(route, elapsed);
                        }
                    }
                    if let (Some(perf), Some((elapsed, _budget, saved))) = (self.session_performance.as_ref(), timing) {
                        perf.record_menu_settle(true, elapsed, saved);
                    }
                    if let Some((elapsed, budget, saved)) = timing {
                        self.diag_logs.push(format!("[输入复核] 新画面已核实目标页，提前结束切页等待（耗时 {elapsed}ms / 预算 {budget}ms，节省 {saved}ms）"));
                    } else {
                        self.diag_logs.push("[输入复核] 新画面已核实目标页，提前结束切页等待".into());
                    }
                }
                input_review::Outcome::Unexpected => {
                    self.page_transition.cadence.record(route, u64::MAX);
                    if let (Some(perf), Some((elapsed, _budget, _))) = (self.session_performance.as_ref(), timing) {
                        perf.record_menu_settle(false, elapsed, 0);
                    }
                    if let Some((_, budget, _)) = timing {
                        self.diag_logs.push(format!("[输入复核] 原等待预算结束（{budget}ms），尚未核实目标页，交原流程继续判断"));
                    } else {
                        self.diag_logs.push("[输入复核] 原等待预算结束，尚未核实目标页，交原流程继续判断".into());
                    }
                }
                input_review::Outcome::Unchanged => {},
            }
        }
        let reviewing_difficulty = self.page_transition.difficulty_review.is_some();
        let focus_outcome = if reviewing_difficulty {
            input_review::DifficultyReview::check(&mut self.page_transition.difficulty_review,
                frame_page.get(&self.match_brain), obs, fresh_ocr, Instant::now())
        } else if self.page_transition.focus_review.is_some() {
            input_review::FocusReview::check(&mut self.page_transition.focus_review,
                frame_page.get(&self.match_brain), obs, fresh_ocr, Instant::now())
        } else { input_review::Outcome::Proceed };
        match focus_outcome {
            _ if self.field_review.pending() && !self.session.paused => {
                if obs.mostly_black {
                    self.last_page = PageKind::Black;
                    self.last_screen_label = None;
                } else {
                    self.sync_observed_page(frame_page.get(&self.match_brain), obs);
                }
                if self.active_scenario_id() == Some("intlweekly")
                    && frame_page.scenario.weekly_page() == crate::scenarios::weekly::WkScreen::EventSettings
                {
                    self.last_decision_reason = Some(crate::scenario::DecisionReason::new(
                        "weekly_settings_level_review", Some("活动设置"), "已对档位做局部识别，等待下一次画面复核。",
                    ));
                } else {
                    self.diagnostic_reason("field_review_pending", "局部识别结果需要下一次画面复核。");
                }
                BotAction::Wait(120)
            },
            input_review::Outcome::Wait => {
                if obs.mostly_black {
                    self.last_page = PageKind::Black;
                    self.last_screen_label = None;
                } else {
                    self.sync_observed_page(frame_page.get(&self.match_brain), obs);
                }
                self.diagnostic_reason("input_observation_pending", "等待同次按键后的画面与焦点复核。");
                let now = Instant::now();
                BotAction::Wait(self.page_transition.difficulty_review.as_ref().map(|r| r.poll_ms(now))
                    .or_else(|| self.page_transition.focus_review.as_ref().map(|r| r.poll_ms(now)))
                    .unwrap_or(120))
            }
            input_review::Outcome::Proceed => self.tick_frame(frame_page, fresh_ocr, reread),
            other => {
                if !fresh_ocr || obs.evidence_stale {
                    if obs.mostly_black {
                        self.last_page = PageKind::Black;
                        self.last_screen_label = None;
                    } else {
                        self.sync_observed_page(frame_page.get(&self.match_brain), obs);
                    }
                    self.wait_watch.force_read = true;
                    self.diagnostic_reason("input_review_needs_current_ocr", "上一次按键后的焦点复核缺少当前识别。");
                    return BotAction::Wait(100);
                }
                self.diag_logs.push(match other {
                    _ if reviewing_difficulty => "[输入复核] 难度列表未到达预期行，按当前画面重新判断",
                    input_review::Outcome::Unchanged => "[输入复核] 比赛页连续两帧焦点未移动，按当前画面重新判断",
                    _ => "[输入复核] 比赛页焦点与预期不符，按当前画面重新判断",
                }.into());
                self.tick_frame(frame_page, fresh_ocr, reread)
            }
        }
    }
}

fn is_high_risk_degraded_blocked(page: PageKind, obs: &Observation) -> bool {
    if !(obs.yolo_timed_out || obs.slow_frame_degraded) {
        return false;
    }
    use crate::scenarios::stud::{classify_stud, StudScreen};
    page == PageKind::PurchaseDialog
        || super::menu_labels::spend_prompt(&obs.words)
        || matches!(
            classify_stud(obs),
            StudScreen::PaymentConfirm | StudScreen::SkillItemSelect | StudScreen::SkillConfirm
        )
        || obs.contains_any(&[
            "购买",
            "删除",
            "解约",
            "覆盖目前的物品",
            "要覆盖",
            "付款确认",
            "消耗我的联赛积分",
        ])
}

#[cfg(test)]
mod diagnostic_reason_tests {
    use super::*;

    #[test]
    fn feedback_decision_reason_follows_the_same_tick_and_owning_branch() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        assert!(engine.set_active("intlweekly"));
        let home = Observation {
            words: vec![
                crate::Word { text: "总活动积分".into(), x: 0.52, y: 0.18, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "前往比赛".into(), x: 0.15, y: 0.34, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&home), BotAction::Wait(800));
        assert_eq!(engine.last_decision_reason.unwrap().code, "weekly_home_unstable");
        let stale = Observation { evidence_stale: true, ..Default::default() };
        assert!(matches!(engine.tick(&stale), BotAction::Wait(_)));
        assert_eq!(engine.last_decision_reason.unwrap().code, "stale_evidence");
        let black = Observation { mostly_black: true, ..Default::default() };
        assert!(matches!(engine.tick(&black), BotAction::Wait(_)));
        assert_eq!(engine.last_decision_reason.unwrap().code, "black_frame");
    }

    #[test]
    fn degraded_inference_allows_low_risk_popup_but_blocks_purchase_and_delete() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let ordinary_popup = Observation {
            yolo_timed_out: true,
            words: vec![
                crate::Word { text: "提示".into(), x: 0.48, y: 0.25, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "OK".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.87,
                w: 0.12,
                h: 0.06,
                luma: 240,
                accent: 0.0,
            }],
            ..Default::default()
        };
        assert_eq!(engine.tick(&ordinary_popup), BotAction::Confirm.with_wait(700));
        engine.reset_session();

        let spend_popup = Observation {
            yolo_timed_out: true,
            words: vec![
                crate::Word { text: "使用物品".into(), x: 0.46, y: 0.30, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "消耗我的联赛积分".into(), x: 0.42, y: 0.45, w: 0.16, h: 0.04, score: 0.98 },
                crate::Word { text: "确定".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&spend_popup), BotAction::Wait(150));
        assert_eq!(engine.last_decision_reason.unwrap().code, "degraded_high_risk_guard");

        let delete_popup = Observation {
            slow_frame_degraded: true,
            words: vec![
                crate::Word { text: "确认删除该球员吗".into(), x: 0.45, y: 0.40, w: 0.20, h: 0.04, score: 0.98 },
                crate::Word { text: "确定".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&delete_popup), BotAction::Wait(150));
        assert_eq!(engine.last_decision_reason.unwrap().code, "degraded_high_risk_guard");
    }

    #[test]
    fn release_replay_structural_non_reconnect_modal_never_traps_forever() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "OK".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;
        let mut trapped = 0usize;
        for _ in 0..12 {
            let act = engine.tick(&obs);
            if act == BotAction::Wait(VERIFIED_POPUP_RECHECK_MS) {
                trapped += 1;
            }
        }
        assert!(trapped <= 6, "structural fallback must release non-reconnect modal, trapped={trapped}");
    }

    #[test]
    fn fulltime_replay_footer_requires_fresh_safe_ocr() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "全场".into(), x: 0.45, y: 0.12, w: 0.10, h: 0.05, score: 0.98 },
                crate::Word { text: "比赛统计".into(), x: 0.42, y: 0.25, w: 0.16, h: 0.05, score: 0.98 },
                crate::Word { text: "下一步".into(), x: 0.84, y: 0.88, w: 0.10, h: 0.05, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.blue_advance_button = true;

        let stale = engine.tick_with_fragment_reread(&obs, false, &mut |_| None);
        assert!(!stale.is_confirm(), "stale OCR must not confirm FullTime replay footer: {stale:?}");
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));

        engine.collection_guard = true;
        let _guarded = engine.tick_with_fragment_reread(&obs, true, &mut |_| None);
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));

        engine.collection_guard = false;
        let mut sensitive = obs.clone();
        let mut sw = sensitive.words.clone();
        sw.push(crate::Word { text: "取消".into(), x: 0.45, y: 0.60, w: 0.10, h: 0.05, score: 0.98 });
        sensitive.replace_words(sw);
        let sens = engine.tick_with_fragment_reread(&sensitive, true, &mut |_| None);
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));
        assert!(!sens.is_confirm(), "FullTime with cancel word must not confirm: {sens:?}");

        let mut loading = obs.clone();
        loading.probes.corner_loading_verified = true;
        let load_act = engine.tick_with_fragment_reread(&loading, true, &mut |_| None);
        assert!(!load_act.is_confirm(), "FullTime with verified loader must not confirm: {load_act:?}");

        // Clean FullTime replay footer still advances immediately on tick 1.
        assert!(engine.tick_with_fragment_reread(&obs, true, &mut |_| None).is_confirm());
    }

    #[test]
    fn release_replay_modal_escape_never_blind_confirms_on_pixel_frame() {
        struct RecordingPad {
            a_pressed: bool,
        }
        impl v2_input::PadSink for RecordingPad {
            fn publish(&mut self, state: &v2_input::PadState) {
                if (state.buttons & v2_input::buttons::A) != 0 {
                    self.a_pressed = true;
                }
            }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        struct OkSource;
        impl crate::engine::Capturer for OkSource {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<v2_vision::Frame>> { Ok(None) }
            fn input_target_valid(&self) -> bool { true }
            fn backend_name(&self) -> &'static str { "test" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }

        let mut engine = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "取消".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;

        let mut pad = RecordingPad { a_pressed: false };
        let mut src = OkSource;
        for step in 0..55 {
            let act = engine.tick(&obs);
            assert!(!act.is_confirm(), "step {step} emitted confirm: {act:?}");
            assert!(!matches!(act.inner(), BotAction::DpadUp), "step {step} emitted DpadUp: {act:?}");
            if !matches!(act.inner(), BotAction::Nothing | BotAction::Wait(_) | BotAction::IdleTap) {
                let _ = engine.execute_on_observation(
                    act.inner().clone(),
                    &obs,
                    crate::engine::FrameEvidence::from_observation(&obs, true, true, false),
                    0,
                    &mut src,
                    &mut pad,
                );
            }
        }
        assert!(!pad.a_pressed, "modal escape must never press A on dummy pad");
    }

    #[test]
    fn release_replay_reconnect_structural_flicker_budget_stays_bounded() {
        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "取消".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;
        let mut blank = Observation::default();
        blank.probes.has_pixels = true;
        blank.probes.dialog_panel_on_black = true;
        // A flicker frame with too many words drops structural matching for 1 tick.
        let mut ocr_flicker = obs.clone();
        let mut fw = ocr_flicker.words.clone();
        for i in 0..6 {
            fw.push(crate::Word { text: format!("字{i}"), x: 0.1, y: 0.1 + i as f32 * 0.05, w: 0.05, h: 0.03, score: 0.9 });
        }
        ocr_flicker.replace_words(fw);
        // Layout-only flicker drops dialog_panel_on_black for 1 tick.
        let mut panel_flicker = obs.clone();
        panel_flicker.probes.dialog_panel_on_black = false;
        // Combined flicker drops dialog_panel_on_black AND yields > 6 OCR words for 1 tick.
        let mut combined_flicker = ocr_flicker.clone();
        combined_flicker.probes.dialog_panel_on_black = false;

        for (mode, flicker) in [
            ("panel_only", &panel_flicker),
            ("ocr_only", &ocr_flicker),
            ("combined", &combined_flicker),
        ] {
            for period in [0usize, 8, 2] {
                let mut watch = crate::popup_brain::ReconnectWatch::new();
                let (mut act, mut pending) = (0usize, 0usize);
                for i in 0..48usize {
                    let is_flicker = period != 0 && (i + 1) % period == 0;
                    let frame = if is_flicker { flicker } else { &obs };
                    match watch.observe_with_probes(frame, &frame.probes).0 {
                        crate::popup_brain::ReconnectVerdict::Act => act += 1,
                        crate::popup_brain::ReconnectVerdict::Pending => pending += 1,
                        crate::popup_brain::ReconnectVerdict::None => {}
                    }
                }
                assert!(act <= 6, "mode={mode} period={period} exceeded structural Act cap: act={act}, pending={pending}");
                assert!(pending <= 6, "mode={mode} period={period} exceeded structural Pending cap: act={act}, pending={pending}");
                if mode == "combined" && period == 8 {
                    assert_eq!(act, 6, "mode=combined period=8 must stay at Act=6, got {act}");
                }
            }
        }
        // Exhaust budget, then confirm 1 or 2 combined non-modal frames do NOT reset it.
        let mut watch = crate::popup_brain::ReconnectWatch::new();
        for _ in 0..10 {
            let _ = watch.observe_with_probes(&obs, &obs.probes);
        }
        for _ in 0..2 {
            assert_eq!(
                watch.observe_with_probes(&combined_flicker, &combined_flicker.probes).0,
                crate::popup_brain::ReconnectVerdict::None
            );
        }
        assert_eq!(watch.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Pending);
        assert_eq!(watch.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::None);
        // Sustained clear departure (3 non-modal frames, plain OR combined) resets budget cleanly for a new modal.
        let mut clear = Observation::default();
        clear.probes.has_pixels = true;
        for departure in [&clear, &combined_flicker] {
            let mut w = crate::popup_brain::ReconnectWatch::new();
            for _ in 0..10 {
                let _ = w.observe_with_probes(&obs, &obs.probes);
            }
            for _ in 0..3 {
                assert_eq!(w.observe_with_probes(departure, &departure.probes).0, crate::popup_brain::ReconnectVerdict::None);
            }
            assert_eq!(w.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Pending);
            assert_eq!(w.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Act);
        }
        // Positive reconnect text immediately passes even after structural budget is exhausted.
        let mut reconn = Observation {
            words: vec![
                crate::Word { text: "重新连接".into(), x: 0.42, y: 0.40, w: 0.16, h: 0.04, score: 0.98 },
                crate::Word { text: "重试".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        reconn.probes.has_pixels = true;
        assert_eq!(
            watch.observe_with_probes(&reconn, &reconn.probes),
            (crate::popup_brain::ReconnectVerdict::Act, true)
        );
    }

    #[test]
    fn release_replay_fulltime_guards_all_three_modules_with_or_without_next_word() {
        use std::path::Path;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

        let make_engine = |id: &str| {
            let mut engine = BotEngine::new(AppConfig::default());
            for scenario in crate::scenarios::all_scenarios() {
                engine.register(scenario);
            }
            assert!(engine.set_active(id), "failed to activate {id}");
            engine
        };

        let make_frame = |with_next: bool| {
            let mut words = vec![
                crate::Word { text: "全场".into(), x: 0.45, y: 0.12, w: 0.10, h: 0.05, score: 0.98 },
                crate::Word { text: "比赛统计".into(), x: 0.42, y: 0.25, w: 0.16, h: 0.05, score: 0.98 },
            ];
            if with_next {
                words.push(crate::Word { text: "下一步".into(), x: 0.84, y: 0.88, w: 0.10, h: 0.05, score: 0.98 });
            }
            let mut obs = Observation { words, ..Default::default() };
            obs.probes.has_pixels = true;
            obs.probes.blue_advance_button = true;
            obs
        };

        let with_variant = |base: &Observation, variant: &str| {
            let mut obs = base.clone();
            match variant {
                "clean" => {}
                "loading" => obs.probes.corner_loading_verified = true,
                word => {
                    let mut words = obs.words.clone();
                    words.push(crate::Word { text: word.into(), x: 0.45, y: 0.60, w: 0.10, h: 0.05, score: 0.98 });
                    obs.replace_words(words);
                }
            }
            obs
        };

        for with_next in [true, false] {
            let base = make_frame(with_next);
            for scenario_id in ["intl", "intlweekly", "intlladder"] {
                let clean = with_variant(&base, "clean");
                let mut e = make_engine(scenario_id);
                let act = e.tick_with_fragment_reread(&clean, true, &mut |_| None);
                assert!(
                    act.is_confirm(),
                    "{scenario_id} with_next={with_next} clean FullTime must confirm, got {act:?}"
                );
                for variant in ["loading", "取消", "消耗", "购买"] {
                    let obs = with_variant(&base, variant);
                    let mut e = make_engine(scenario_id);
                    let act = e.tick_with_fragment_reread(&obs, true, &mut |_| None);
                    assert_eq!(
                        act,
                        BotAction::Wait(350),
                        "{scenario_id} with_next={with_next} variant={variant} must wait, got {act:?}"
                    );
                }
            }

            // Generic MatchBrain FullTime fallback without scenario ownership.
            let mut mb = crate::match_brain::MatchBrain::new();
            let clean = with_variant(&base, "clean");
            assert!(
                mb.decide_classified(&clean, &clean.probes, PageKind::FullTime).is_confirm(),
                "MatchBrain with_next={with_next} clean FullTime must confirm"
            );
            for variant in ["loading", "取消", "消耗"] {
                let obs = with_variant(&base, variant);
                let mut mb = crate::match_brain::MatchBrain::new();
                let act = mb.decide_classified(&obs, &obs.probes, PageKind::FullTime);
                assert_eq!(
                    act,
                    BotAction::Wait(350),
                    "MatchBrain with_next={with_next} variant={variant} must wait, got {act:?}"
                );
            }
        }

        // Real public FullTime fixture across all three modules, unmodified and with "下一步" dropped.
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (bgra, w, h) = load_image_bgra(&repo.join("tests/EfootballBot.Tests/TestData/fulltime_user_1.png")).unwrap();
        let frame = Frame { bgra, w, h, stride: w * 4, dbg: "fulltime_user_1.png".into() };
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"),
            Ep::Cpu,
            VisionOptions { tier: OcrModelTier::Tiny, ..Default::default() },
        ).unwrap();
        let real_obs = BotEngine::new(AppConfig::default()).observe(&frame, &mut vision).unwrap();
        let mut dropped_obs = real_obs.clone();
        let kept: Vec<_> = real_obs
            .words
            .iter()
            .filter(|word| !word.text.contains("下一步"))
            .cloned()
            .collect();
        dropped_obs.replace_words(kept);

        for scenario_id in ["intl", "intlweekly", "intlladder"] {
            let mut e_real = make_engine(scenario_id);
            let act_real = e_real.tick_with_fragment_reread(&real_obs, true, &mut |_| None);
            assert!(
                act_real.is_confirm(),
                "{scenario_id} unmodified fulltime_user_1.png must confirm, got {act_real:?}"
            );

            let mut e_drop = make_engine(scenario_id);
            let act_drop = e_drop.tick_with_fragment_reread(&dropped_obs, true, &mut |_| None);
            assert!(
                act_drop.is_confirm(),
                "{scenario_id} fulltime_user_1.png without 下一步 must confirm, got {act_drop:?}"
            );

            for variant in ["loading", "取消", "消耗"] {
                let blocked = with_variant(&dropped_obs, variant);
                let mut e_block = make_engine(scenario_id);
                let act_block = e_block.tick_with_fragment_reread(&blocked, true, &mut |_| None);
                assert!(
                    !act_block.is_confirm(),
                    "{scenario_id} fulltime_user_1.png without 下一步 + {variant} must not confirm, got {act_block:?}"
                );
            }
        }
    }
}
