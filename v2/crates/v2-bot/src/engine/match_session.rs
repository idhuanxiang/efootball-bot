use super::*;

impl BotEngine {
    pub const FINISH_CURRENT_SETTLED: &'static str = "本场已结算，已按请求停止挂机";

    // ---- 比赛会话跟踪（B3，C# `MatchSessionTracker` 最小移植）----

    /// 当前是否在比赛中（会话跟踪器口径，测试与诊断用）。
    #[must_use]
    pub fn match_active(&self) -> bool {
        self.match_active
    }

    /// Stop at the verified end of the match already in progress.
    pub fn request_finish_current_match(&mut self) -> bool {
        if self.finish_current_requested { return true; }
        if self.session.stopped || self.cfg.dry_run || self.collection_guard
            || !(self.match_active || self.waiting_post_match_exit())
        {
            return false;
        }
        self.finish_current_requested = true;
        self.finish_current_settling_at = (!self.match_active).then(Instant::now);
        true
    }

    /// Accept a worker-queued request only for the observed match. If it closed
    /// during the preceding tick, settle that match instead of starting another.
    pub fn request_finish_current_match_for(&mut self, id: &str) -> bool {
        if self.current_match_id.as_deref() == Some(id) {
            return self.request_finish_current_match();
        }
        if self.match_active || self.current_match_id.is_some() || self.cfg.dry_run
            || self.collection_guard
        {
            return false;
        }
        let Some((closed, trusted)) = &self.last_closed_match else { return false; };
        if closed != id || (self.session.stopped && !self.session.task_completed
            && !self.finish_current_stopped) {
            return false;
        }
        let trusted = *trusted;
        self.finish_current_requested = true;
        if !trusted {
            self.stop_at_match_boundary("比赛画面长时间未确认，已停止但未计为完成");
        } else if self.waiting_post_match_exit() && !self.finish_current_stopped {
            // The configured match limit may already have ended the task in the
            // same tick. Honor the user request and preserve settlement instead.
            self.session.stopped = false;
            self.session.task_completed = false;
            self.session.stop_note = None;
            self.finish_current_settling_at.get_or_insert(Instant::now());
        } else {
            self.stop_at_match_boundary(Self::FINISH_CURRENT_SETTLED);
        }
        true
    }

    pub fn finish_current_match_stopped(&self) -> bool {
        self.finish_current_stopped
    }

    fn stop_at_match_boundary(&mut self, note: &str) {
        self.finish_current_stopped = true;
        self.session.stopped = true;
        self.session.task_completed = false;
        self.session.stop_note = Some(note.into());
    }

    /// MatchBrain 当前连续同界面帧数（测试与诊断用）。
    #[must_use]
    pub fn match_brain_screen_streak(&self) -> u32 {
        self.match_brain.screen_streak()
    }

    /// 测试/诊断钩子：把当前比赛会话的开始与最后见比赛画面的时刻拨到
    /// `secs_ago` 秒前（模拟一场已打了一段时间的比赛；无会话时新建一个）。
    pub fn force_match_started_secs_ago(&mut self, secs_ago: u64) {
        let at = Instant::now()
            .checked_sub(Duration::from_secs(secs_ago))
            .unwrap_or_else(Instant::now);
        self.match_active = true;
        self.match_started_at = Some(at);
        self.match_last_in_match_at = Some(at);
    }

    /// 清掉比赛会话的全部状态（复位/切场景时调）。
    /// G-match_id：进行中的对局 id 随会话丢弃（未关场，无记录）；
    /// 已关场待取走的 `finished_match` 不清（宿主每拍取走，窗口 <1 拍，
    /// 切场景同拍关场也不丢）。
    pub(super) fn reset_match_session(&mut self) {
        self.match_active = false;
        self.match_started_at = None;
        self.match_last_in_match_at = None;
        self.match_saw_key = false;
        self.match_need_menu = false;
        self.match_need_menu_since = None;
        self.pending_match_stop = false;
        self.finish_current_requested = false;
        self.finish_current_settling_at = None;
        self.finish_current_stopped = false;
        self.pending_match_stop_since = None;
        self.match_last_end_at = None;
        self.current_match_id = None;
        self.last_closed_match = None;
        self.match_started_at_wall = None;
        self.match_last_timeout_cause = None;
    }

    /// 当前对局 id（无对局为 `None`；宿主每拍写回 `BotStatus` 与日志默认）。
    #[must_use]
    pub fn current_match_id(&self) -> Option<&str> {
        self.current_match_id.as_deref()
    }

    /// 取走刚可信关场的对局记录（宿主归档 + 最近对局；无记录为 `None`）。
    pub fn take_finished_match(&mut self) -> Option<FinishedMatch> {
        self.finished_match.take()
    }

    /// 每轮观察一次当前界面，维护比赛会话（C# `MatchSessionTracker.Observe`
    /// 的语义，见各分支注释）：首次 InMatch = 开赛，但受「须先见菜单」门
    /// （关场后 5 分钟内没回菜单不开新场）与 90s 重开冷却约束——结算链里的
    /// 比赛帧不会反复计数；开赛时记 `matches_started` + 一行开赛日志
    /// （P2-9，C# `MatchPlay` 的 `[{module}] 比赛开始` 同款；微信动态推送
    /// 本身仍未移植，由通知侧按 `matches_started` 接线）；FullTime（权威）/
    /// 回到菜单（可信，需本场已打 ≥60s 防进球 CG 误判）= 一场结束：记账 +
    /// 调当前场景的 `on_match_ended`；连续 5 分钟无比赛特征 = 超时收尾：
    /// 只关会话、**不计场次**、不调 `on_match_ended`（C# `EndedTrusted=false`
    /// 同款），但记下收尾原因 `MatchTimeoutCause`（P2-8：卡住/未开赛 vs
    /// 检测丢失）。
    ///
    /// “回到菜单”的 LeaguePage 分支只认当前场景 `is_at_menu` 的认领
    /// （P1-4，C# `MarkAtMenu` 同款：AI 天梯只在组别主页/分类选择页调）；
    /// 场景不认领时 LeaguePage 帧不清门、不关场。MatchHub/MainMenu 是
    /// 无歧义的菜单页，仍由引擎直接认。
    pub(super) fn observe_match_session(&mut self, page: PageKind, obs: &Observation) {
        let now = Instant::now();
        // G16：TitleGrace 的流程记忆时刻（FullTime → 90s 档；LeaguePage → 3 分钟记忆）。
        if page == PageKind::FullTime {
            self.timestamps.last_fulltime_at = Some(now);
        }
        if page == PageKind::LeaguePage {
            self.timestamps.last_league_at = Some(now);
        }
        if page == PageKind::KeyMatchDialog
            || obs.contains_joined("关键比赛")
            || obs.contains_joined("重要比赛")
        {
            self.match_saw_key = true;
        }
        // P1-4：LeaguePage 是否算“回到菜单”，只由当前场景的 `is_at_menu`
        // 认领（C# `MarkAtMenu` 同款）。旧的“含前往比赛/下个赛季即主页”
        // 词路已撤掉：对方阵容页同样印着“前往比赛”，词路分不清主页与阵容页。
        let scenario_at_menu = self
            .active
            .is_some_and(|i| self.scenarios[i].is_at_menu(obs));
        let at_menu = matches!(page, PageKind::MatchHub | PageKind::MainMenu)
            || (page == PageKind::LeaguePage && scenario_at_menu);
        if at_menu {
            self.match_need_menu = false;
        }
        let clean_menu = at_menu && !obs.evidence_stale && !obs.mostly_black
            && !obs.probes.unlabelled_popup_button && !obs.probes.dialog_panel_on_black
            && !obs.popup_buttons.iter().any(|b| (0.32..=0.68).contains(&b.center_x)
                && (0.32..=0.96).contains(&b.center_y));
        if let Some(since) = self.finish_current_settling_at {
            if clean_menu {
                self.stop_at_match_boundary(Self::FINISH_CURRENT_SETTLED);
                return;
            }
            if (!obs.evidence_stale && !obs.mostly_black && page == PageKind::MatchStartPage)
                || now.duration_since(since) >= MATCH_STOP_SETTLEMENT_MAX_WAIT
            {
                self.stop_at_match_boundary("本场已结束，未核验结算返回；已停止且不再开赛");
                return;
            }
        }
        if self.pending_match_stop && !self.finish_current_requested
            && (!self.waiting_post_match_exit()
                || (!obs.evidence_stale && !obs.mostly_black && page == PageKind::MatchStartPage)
                || self
                    .pending_match_stop_since
                    .is_some_and(|t| now.duration_since(t) >= MATCH_STOP_SETTLEMENT_MAX_WAIT))
        {
            self.apply_match_stop_check();
            if self.session.stopped {
                return;
            }
        }
        if page == PageKind::InMatch {
            if !self.match_active {
                // Startup videos and moving card backgrounds can look like a pitch.
                // Keep page handling independent of opening a counted match.
                if obs.probes.has_pixels && !crate::match_brain::has_live_match_hud(obs)
                    && (obs.evidence_stale || !self.match_brain.in_settlement_chain()
                        && self.steady_in_match_streak < STEADY_IN_MATCH_MIN_STREAK)
                {
                    return;
                }
                if self.match_need_menu {
                    if let Some(since) = self.match_need_menu_since {
                        if now.duration_since(since) < MATCH_MENU_GATE_MAX_WAIT {
                            return;
                        }
                    }
                }
                if let Some(last_end) = self.match_last_end_at {
                    if now.duration_since(last_end) < MATCH_RESTART_COOLDOWN {
                        return;
                    }
                }
                // The in-match path can finish this tick before menu navigation runs.
                // Retire the previous entry exactly when we accept a new match.
                if matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder")) {
                    self.match_entry = Default::default();
                }
                self.match_active = true;
                self.match_started_at = Some(now);
                // G-match_id：确认开赛即生成对局 id（贯穿本场日志/统计/
                // 最近对局，关场归档）。
                self.match_seq += 1;
                self.current_match_id = Some(format_match_id(SystemTime::now(), self.match_seq));
                self.last_closed_match = None;
                self.match_started_at_wall = Some(SystemTime::now());
                // P2-9：开赛事件——计数恰好 +1（通知侧按它认开赛），并记一行
                // 开赛日志（C# `MatchPlay` 的 `[{module}] 比赛开始` 同款）。
                self.matches_started += 1;
                let line = Self::match_started_line(
                    self.current_match_id.as_deref().unwrap_or(""),
                    self.matches_started,
                    self.active.map(|i| self.scenarios[i].id()).unwrap_or(""),
                );
                self.diag_logs.push(line);
                if let Some(i) = self.active {
                    self.scenarios[i].on_match_started();
                }
            }
            self.match_last_in_match_at = Some(now);
            return;
        }
        if !self.match_active {
            return;
        }
        let match_over = page == PageKind::FullTime;
        let mut back_to_menus = at_menu;
        let timed_out = self
            .match_last_in_match_at
            .is_some_and(|t| now.duration_since(t) >= MATCH_NO_FEATURE_TIMEOUT);
        if back_to_menus && !timed_out {
            if let Some(started) = self.match_started_at {
                if now.duration_since(started) < MATCH_MENU_CLOSE_MIN_DURATION {
                    back_to_menus = false;
                }
            }
        }
        if !(match_over || back_to_menus || timed_out) {
            return;
        }
        let trusted = match_over || back_to_menus;
        let was_key = self.match_saw_key;
        // G-match_id：关场前先快照开赛信息（超时关场也清 id，但不产生记录）。
        let closing_id = self.current_match_id.clone();
        self.last_closed_match = closing_id.clone().map(|id| (id, trusted));
        let closing_started_wall = self.match_started_at_wall;
        let closing_started = self.match_started_at;
        self.match_active = false;
        self.match_need_menu = !back_to_menus;
        self.match_need_menu_since = self.match_need_menu.then_some(now);
        self.match_last_end_at = Some(now);
        self.match_started_at = None;
        self.match_saw_key = false;
        self.current_match_id = None;
        self.match_started_at_wall = None;
        if !trusted {
            // P2-8：超时收尾分原因——本场“见过比赛画面的跨度”≥60s 且之后
            // 5 分钟全无 = 检测丢失；跨度 <60s = 开赛后整个窗口再没见过
            // 比赛画面，疑似单帧误判开场/卡住。只记原因与日志，不计场次
            // （C# `EndedTrusted=false` 同款）。
            let seen_span_secs = match (closing_started, self.match_last_in_match_at) {
                (Some(started), Some(last)) => last
                    .checked_duration_since(started)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                _ => 0,
            };
            let cause = if seen_span_secs >= MATCH_MENU_CLOSE_MIN_DURATION.as_secs() {
                MatchTimeoutCause::DetectionLost
            } else {
                MatchTimeoutCause::Stuck
            };
            self.match_last_timeout_cause = Some(cause);
            if self.finish_current_requested {
                self.stop_at_match_boundary("比赛画面长时间未确认，已停止且未记为结算完成");
            }
            let line = Self::match_timeout_line(
                cause,
                closing_id.as_deref().unwrap_or(""),
                seen_span_secs,
            );
            self.diag_logs.push(line);
            return;
        }
        if let (Some(id), Some(started_wall), Some(started)) =
            (closing_id, closing_started_wall, closing_started)
        {
            self.finished_match = Some(FinishedMatch {
                match_id: id,
                scenario: self
                    .active
                    .map(|i| self.scenarios[i].id().to_string())
                    .unwrap_or_default(),
                started_at: started_wall,
                ended_at: SystemTime::now(),
                duration_secs: now.duration_since(started).as_secs(),
                key_match: was_key,
            });
        }
        self.note_match_done(was_key);
        if self.finish_current_requested {
            if clean_menu {
                self.stop_at_match_boundary(Self::FINISH_CURRENT_SETTLED);
            } else {
                self.finish_current_settling_at.get_or_insert(now);
            }
        }
        if let Some(i) = self.active {
            let cfg = self.cfg.clone();
            self.scenarios[i].on_match_ended(&cfg);
        }
    }
}
