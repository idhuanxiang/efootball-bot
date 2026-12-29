use super::*;

impl BotEngine {
    /// 接入 PerfTrace 日志宿（任务 7）：宿主把引擎每 60s 的分段耗时经
    /// `push_log` 写进内存环 + 文件日志；未接线时仍走 `eprintln!`。
    pub fn set_perf_trace_sink(&mut self, sink: PerfTraceSink) {
        self.perf_trace_sink = Some(sink);
    }

    /// PerfTrace 节流门：首条放行，之后每 60s 放行一条（总耗时与分段共用）。
    pub(super) fn perf_trace_due(&self) -> bool {
        self.perf_last_log_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
    }

    /// 发一条 PerfTrace 行：有宿走宿主日志通道（任务 7），无宿走 `eprintln!`。
    pub(super) fn emit_perf_trace(&mut self, line: &str) {
        if let Some(sink) = self.perf_trace_sink.as_mut() {
            sink(line);
        } else {
            eprintln!("{line}");
        }
    }

    /// 运行日志独立于识别/派发，不重复做推理或分类。
    pub(super) fn log_runtime_observation(&mut self, _previous: PageKind, obs: &Observation, now: Instant) {
        if self.steady_observation_skipped || self.perf_trace_sink.is_none() {
            return;
        }
        if obs.mostly_black || looks_like_own_gui(obs) {
            self.runtime_stale_since = None;
            self.runtime_stale_reported = false;
            if obs.mostly_black {
                self.last_logged_screen = None;
            }
            return;
        }
        if obs.evidence_stale {
            let since = *self.runtime_stale_since.get_or_insert(now);
            if !self.runtime_stale_reported && now.saturating_duration_since(since) >= Duration::from_millis(1200) {
                self.runtime_stale_reported = true;
                self.emit_perf_trace("[感知] 持续等待同帧 OCR/YOLO，暂不发送按键");
            }
            return;
        }
        if let Some(since) = self.runtime_stale_since.take() {
            if std::mem::take(&mut self.runtime_stale_reported) {
                let ms = now.saturating_duration_since(since).as_millis();
                self.emit_perf_trace(&format!("[感知] 同帧识别已恢复（等待 {ms}ms）"));
            }
        }
        let page = self.last_page_label();
        if self.last_logged_screen != Some(page) {
            self.last_logged_screen = Some(page);
            self.emit_perf_trace(&format!(
                "界面：{page}（OCR {} 词 / YOLO {} 框）", obs.words.len(), obs.detects.len()
            ));
        }
        // 和 C 版用同一节流口径：无检测框 5 秒，有框 30 秒。
        let every = Duration::from_secs(if obs.detects.is_empty() { 5 } else { 30 });
        if self.runtime_ocr_log_at.is_none_or(|at| now.saturating_duration_since(at) >= every) {
            self.runtime_ocr_log_at = Some(now);
            let body = self.runtime_raw_ocr.join(" | ");
            self.emit_perf_trace(&format!("[OCR原文] {body}"));
        }
    }

    pub(super) fn inference_cost(cost: Option<Duration>, enabled: bool) -> String {
        match cost {
            Some(time) => format!("{}ms", time.as_millis()),
            None if enabled => "缓存".to_owned(),
            None => "停用".to_owned(),
        }
    }

    /// PerfTrace 总耗时行（纯格式，可单测）。
    pub(super) fn perf_trace_total_line(total_ms: u128, consecutive_errors: u32) -> String {
        format!("[PerfTrace] run_step 总耗时 {total_ms}ms（连续异常 {consecutive_errors} 次）")
    }

    /// 开赛日志行（纯格式，可单测）：C# `MatchPlay` 的 `[{module}] 比赛开始` 同款。
    pub(super) fn match_started_line(match_id: &str, started_count: i32, scenario: &str) -> String {
        format!(
            "[MatchSession] 比赛开始：{match_id}（本进程第 {started_count} 场，场景 {scenario}）"
        )
    }

    /// 超时收尾日志行（纯格式，可单测）：原因 + 本场见过比赛画面的跨度，
    /// 不计场次（C# `EndedTrusted=false` 同款）。
    pub(super) fn match_timeout_line(cause: MatchTimeoutCause, match_id: &str, seen_span_secs: u64) -> String {
        match cause {
            MatchTimeoutCause::DetectionLost => format!(
                "[MatchSession] 超时收尾（5分钟无比赛特征）：{match_id} 原因=检测丢失，曾持续见比赛画面约 {seen_span_secs}s 后丢失；不计场次"
            ),
            MatchTimeoutCause::Stuck => format!(
                "[MatchSession] 超时收尾（5分钟无比赛特征）：{match_id} 原因=疑似未开赛/卡住，见比赛画面仅约 {seen_span_secs}s；不计场次"
            ),
        }
    }

    /// PerfTrace 分段行（纯格式，可单测）：末尾带本次动作——执行段 1516ms
    /// 之谜（任务 5）就是 `Wait(1500)` 的合法等待，下次只看日志就能定性，
    /// 不用再翻代码算。
    pub(super) fn perf_trace_segments_line(
        cap_ms: u128,
        obs_ms: u128,
        tick_ms: u128,
        exec_ms: u128,
        action: &BotAction,
    ) -> String {
        format!(
            "[PerfTrace] 捕获 {cap_ms}ms / 感知 {obs_ms}ms / 决策 {tick_ms}ms / 执行 {exec_ms}ms / 动作 {action:?}"
        )
    }

    pub fn set_session_performance(&mut self, perf: Arc<crate::session_perf::SessionPerformance>) {
        self.session_performance = Some(perf);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_decision_json(
        &self,
        obs: &Observation,
        action: &BotAction,
        evidence: FrameEvidence,
        captured_at_ms: u64,
        delivery: Option<(bool, Option<bool>)>,
        requested_input: bool,
        feedback_observation: Option<(u64, &'static str)>,
        model: &'static str,
        stud_review: Option<(&'static str, [u8; 4])>,
        reviews: (u64, u64),
        review_start: (u64, u64),
    ) -> String {
        // Restrict OCR evidence to known game controls. Never dump names or free text.
        let markers = ["前往比赛", "比赛历史", "活动设置", "主要奖励", "进入", "详情",
            "使用物品", "取消", "经验值", "4x", "4×", "积分不足", "下一步", "确认", "返回"];
        let labels: Vec<_> = markers.iter().copied().filter(|s| {
            obs.words.iter().any(|w| w.text.contains(*s))
        }).collect();
        serde_json::json!({
            "frame": self.observation_sequence, "captured_at_ms": captured_at_ms,
            "page": self.last_page_label(), "page_kind": self.last_page.describe(),
            "action": format!("{action:?}"),
            "suppressed_action": self.last_suppressed_action.as_ref().map(|(act, reason)| {
                serde_json::json!({ "action": act, "reason": reason })
            }),
            "scenario": self.active_scenario_id(),
            "decision_reason": self.last_decision_reason,
            "visual_evidence": {
                "footer": obs.footer_caption,
                "focus_matches_ok": crate::visual_signals::focus_agrees(obs),
                "corner_loading_hint_or_verified": obs.probes.corner_loading_spinner,
                "corner_loading_verified": obs.probes.corner_loading_verified,
                "blue_advance_button": obs.probes.blue_advance_button,
                "dialog_panel_on_black": obs.probes.dialog_panel_on_black,
                "unlabelled_popup_button": obs.probes.unlabelled_popup_button,
                "weekly_card_badge_masks": crate::visual_signals::weekly(obs),
                "class_counts": obs.detects.iter().fold([0u16; 11], |mut counts, d| {
                    if let Some(n) = counts.get_mut(d.c as usize) { *n = n.saturating_add(1); }
                    counts
                }),
            },
            "proxy_read": delivery.filter(|_| self.last_feedback_press.is_some()).and_then(|(_, read)| read),
            "input_receipt": self.last_input_receipt(),
            "notice": self.popup.notice_status().map(|(title, count, limit, expired)| serde_json::json!({
                "title": title, "submitted": count, "limit": limit, "expired": expired,
                "waiting": if self.last_feedback_submitted { "" } else { self.popup.notice_wait() }
            })),
            "input_submission": if self.last_feedback_press.is_some() { "submitted_to_pad" }
                else if requested_input { "not_submitted" } else { "not_requested" },
            "observation": feedback_observation.map(|(prior, result)| serde_json::json!({
                "prior_decision_frame": prior, "result": result
            })),
            "focus": navigation_focus(self.last_page, obs), "evidence": evidence,
            "ocr_tier": model, "ocr_words": obs.words.len(), "menu_labels": labels,
            "stud_review": stud_review.map(|(expected, region)| {
                let controls: Vec<_> = obs.words.iter().filter(|w| {
                    let x = (w.x + w.w * 0.5) * 100.0;
                    let y = (w.y + w.h * 0.5) * 100.0;
                    (region[0] as f32..region[2] as f32).contains(&x)
                        && (region[1] as f32..region[3] as f32).contains(&y)
                        && (matches!(w.text.trim(), "取消" | "付款确认" | "执行训练课" | "OK" | "获得")
                            || (w.text.len() <= 12 && w.text.chars().all(|c| "GPgpOo0123456789₀∩)×x, ".contains(c))))
                }).take(6).map(|w| (&w.text, w.score)).collect();
                serde_json::json!({"expected": expected, "actual": self.last_page_label(),
                    "controls": controls, "region_pct": region, "skill_panel": obs.probes.stud_skill_panel,
                    "amount_review": obs.probes.stud_amount_review,
                    "progress": self.stud_progress().map(|p| serde_json::json!({
                        "status": p.status, "bought": p.bought, "trained": p.trained,
                        "player": p.player, "card": p.card, "delivery": p.delivery,
                        "close_attempts": p.close_attempts
                    }))})
            }),
            "stud_transaction_focus": obs.probes.stud_transaction_focus.map(|selected|
                if selected { "action" } else { "cancel" }),
            "league_points_focus": obs.probes.league_points_focus.map(|f| format!("{f:?}")),
            "item_reread_row": obs.probes.league_item_reread_row,
            "popup_buttons": obs.popup_buttons.len(),
            "popup_focus_unknown": obs.probes.unlabelled_popup_button,
            "menu_repairs": self.menu_repairs,
            "small_line_attempts": reviews.0.saturating_sub(review_start.0),
            "small_line_nonempty": reviews.1.saturating_sub(review_start.1),
            "ocr_ms": self.costs.ocr.map(|t| t.as_millis()),
            "yolo_ms": self.costs.yolo.map(|t| t.as_millis()),
            "boxes": obs.detects.iter().take(12).map(|d| [d.c as f32, d.s, d.x, d.y, d.w, d.h]).collect::<Vec<_>>(),
            "detections": obs.detects.len(), "stale": obs.evidence_stale,
            "pre_match": self.pre_match_status(),
        }).to_string()
    }
}
