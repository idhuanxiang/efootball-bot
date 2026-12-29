use super::*;

// A card caption, model box or button colour alone never authorizes a key.
pub(in crate::engine) fn compact_heading(obs: &Observation) -> Option<&crate::Word> {
    let [ok] = obs.popup_buttons.as_slice() else { return None; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确定" | "确认")
        || !(0.44..=0.56).contains(&ok.center_x) || !(0.50..=0.90).contains(&ok.center_y)
        || ok.luma < 120 || !(0.35..=1.).contains(&ok.accent)
        || !obs.probes.has_pixels || obs.probes.pitch_like || obs.probes.loading_veto(false)
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || obs.probes.blue_advance_button || obs.mostly_black || obs.evidence_stale
        || !label_score(obs, ok).is_some_and(|s| (0.90..=1.).contains(&s))
        || obs.contains_any(&["取消", "下单", "扣除", "签下", "签约", "抽取", "花费", "放弃", "是否", "不可撤销"])
        || protected(obs) || !matches!(super::popup_safety::classify_generic_popup(obs),
            super::popup_safety::PopupSafety::Safe)
    { return None; }
    obs.words.iter().filter(|w| {
        let y = crate::scenarios::cy(w);
        (0.90..=1.).contains(&w.score) && (0.40..=0.60).contains(&crate::scenarios::cx(w))
            && (0.16..0.53).contains(&y) && y + 0.08 < ok.center_y
            && (2..=3).contains(&w.text.chars().count()) && w.h >= 0.032
            && w.text.chars().all(char::is_alphabetic)
    }).max_by(|a, b| a.h.total_cmp(&b.h))
}

// A stable line inside the dialog distinguishes consecutive receipts with
// identical headings. Ignore counters, low confidence and background labels.
fn receipt_body(obs: &Observation, button: &PopupButton) -> Option<String> {
    if button.label != "ok" || obs.popup_buttons.len() != 1 || (button.luma < 190 && !(button.luma >= 120 && button.accent >= 0.35))
        || !label_score(obs, button).is_some_and(|s| s.is_finite() && s >= 0.85) {
        return None;
    }
    let heading = receipt_heading(obs, button)?;
    let title_y = obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && crate::ocr_norm::normalize_text(&w.text) == heading)
        .map(crate::scenarios::cy).min_by(f32::total_cmp)?;
    crate::popup_brain::receipt_text(obs, title_y, button.center_y)
}

pub(super) struct Notice {
    pub(super) body: Option<String>,
    pub(super) label: String,
    pub(super) compact: bool,
    pub(super) title: Option<String>,
    pub(super) center: (f32, f32),
    pub(super) paired: bool,
    pub(super) cancel: Option<PopupButton>,
    pub(super) cancel_review_at: Option<Instant>,
    pub(super) since: Instant,
    pub(super) blackout: Option<Instant>,
    pub(super) loading: Duration,
    pub(super) missing: bool,
    pub(super) weak_read: bool,
    pub(super) last_move: Option<Instant>,
    pub(super) last_confirm: Option<Instant>,
    pub(super) previous_confirm: Option<Instant>,
    pub(super) moves: u8,
    pub(super) confirms: u8,
    pub(super) chain_confirms: u8,
    pub(super) conflict: Option<String>,
    pub(super) refreshed: bool,
    pub(super) reopened: bool,
    pub(super) last_pixels: Option<u64>,
    pub(super) still_since: Instant,
}

fn receipt_heading(obs: &Observation, button: &PopupButton) -> Option<String> {
    title(obs, button).or_else(|| compact_heading(obs).map(|w| crate::ocr_norm::normalize_text(&w.text)))
}

// The background of this purple full-screen receipt can still contain a
// complete activity/league menu. Do not let those words own the input.
// Reuse the weekly footer contract (single current highlighted control,
// independent geometry, sibling detection and sensitive-word protection).
pub(super) fn shared_inbox_heading(obs: &Observation) -> bool {
    let at = |word: &crate::Word, low: f32, high: f32| {
        (0.40..=0.60).contains(&crate::scenarios::cx(word))
            && (low..=high).contains(&crate::scenarios::cy(word))
            && word.score.is_finite() && word.score >= 0.70
    };
    crate::perception::find_local_label(&obs.words, "活动奖励", |w| at(w, 0.16, 0.27)).is_some()
        && crate::perception::find_local_label(&obs.words, "奖励已发送至收件箱", |w| at(w, 0.28, 0.42)).is_some()
}

// Preserve all semantic safety vetoes except the one positively located,
// exactly named dim background navigation label. A phrase containing an
// added operation, split/mixed words, or an unverified pixel cannot use it.
fn shared_inbox_safe(obs: &Observation) -> bool {
    if obs.contains_joined("取消") || crate::engine::popup_safety::sensitive_reason(obs).is_some() {
        return false;
    }
    if !protected(obs) { return true; }
    if !obs.probes.activity_inbox_overlay || !obs.probes.activity_inbox_dim_points {
        return false;
    }
    let words: Vec<_> = obs.words.iter().filter(|w| {
        !(crate::ocr_norm::normalize_text(&w.text) == "兑换积分"
            && (0.36..=0.50).contains(&crate::scenarios::cx(w))
            && (0.35..=0.42).contains(&crate::scenarios::cy(w)))
    }).cloned().collect();
    if words.len() == obs.words.len() { return false; }
    let mut local = obs.clone();
    local.replace_words(words);
    !protected(&local) && crate::engine::popup_safety::sensitive_reason(&local).is_none()
}

pub(super) fn verified_shared_inbox_receipt(obs: &Observation) -> bool {
    if !shared_inbox_heading(obs) || obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.pitch_like || obs.probes.loading_veto(true) || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button || !shared_inbox_safe(obs)
    { return false; }
    let [ok] = obs.popup_buttons.as_slice() else { return false; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm")
        || !(0.43..=0.57).contains(&ok.center_x) || !(0.88..=0.96).contains(&ok.center_y)
        || (ok.luma < crate::popup_brain::FOCUSED_BUTTON_LUMA
            && ok.accent < crate::popup_brain::FOCUSED_ACCENT_SHARE)
    { return false; }
    // The older generic footer verifier rejects extra side text and a busy
    // whole frame. Only this exact visual overlay may relax those two
    // generic layout restrictions, never the independent sibling/safety guards.
    crate::screen_predicates::verified_footer_notice(obs) || obs.probes.activity_inbox_overlay
}

// Older My League receipt has a center modal with a blue OK, not a
// full-screen footer. Its title/body are arranged in the opposite order.
pub(super) fn verified_league_inbox_panel(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.loading_veto(true)
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || protected(obs) || obs.contains_joined("取消")
        || crate::engine::popup_safety::sensitive_reason(obs).is_some()
    { return false; }
    let [ok] = obs.popup_buttons.as_slice() else { return false; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm")
        || !(0.43..=0.57).contains(&ok.center_x) || !(0.72..=0.85).contains(&ok.center_y)
        || (ok.luma < crate::popup_brain::FOCUSED_BUTTON_LUMA
            && ok.accent < crate::popup_brain::FOCUSED_ACCENT_SHARE)
    { return false; }
    let centered = |w: &crate::Word, low: f32, high: f32| {
        (0.36..=0.64).contains(&crate::scenarios::cx(w))
            && (low..=high).contains(&crate::scenarios::cy(w))
            && w.score.is_finite() && w.score >= 0.70
    };
    crate::perception::find_local_label(&obs.words, "物品已送到收件箱", |w| centered(w, 0.49, 0.62))
        .is_some_and(|t| t.right-t.left >= 0.12)
        && crate::perception::find_local_label(&obs.words, "我的联赛奖励", |w| centered(w, 0.62, 0.73)).is_some()
        && !obs.words.iter().any(|w| {
            let (x,y)=(crate::scenarios::cx(w),crate::scenarios::cy(w));
            (0.12..=0.88).contains(&x) && (y-ok.center_y).abs() <= 0.045
                && (x-ok.center_x).abs() >= 0.06
        })
}

impl BotEngine {
    pub(in crate::engine) fn review_league_inbox_ok(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
        if !verified_league_inbox_panel(obs)
            || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny
        { return; }
        let ok = &obs.popup_buttons[0];
        let Some((index, word)) = obs.words.iter().enumerate().find(|(_,w)| {
            (crate::scenarios::cx(w)-ok.center_x).abs()<0.012
                && (crate::scenarios::cy(w)-ok.center_y).abs()<0.012
                && w.text.trim().eq_ignore_ascii_case("OK")
                && (0.55..0.85).contains(&w.score)
        }) else { return; };
        if word.w <= 0.0 || word.h <= 0.0 { return; }
        let px = (word.w * 0.18).clamp(0.002,0.006);
        let py = (word.h * 0.15).clamp(0.002,0.006);
        let region = crate::match_numbers::Region {
            x0: (word.x-px).max(0.0), y0: (word.y-py).max(0.0),
            x1: (word.x+word.w+px).min(1.0), y1: (word.y+word.h+py).min(1.0),
        };
        let Some(crop) = region.crop_line(frame) else { return; };
        let start=Instant::now();
        let reread=vision.review_tiny_line(&crop);
        self.add_roi_ocr_cost(start.elapsed());
        let Some(confirmed)=reread.filter(|w|w.score.is_finite() && w.score>=0.90 && w.text.trim().eq_ignore_ascii_case("OK")) else { return; };
        let mut words=obs.words.clone();
        words[index].score=confirmed.score;
        let reviewed=Self::enrich_fragment_ocr(obs,frame,words);
        if verified_league_inbox_panel(&reviewed) {
            *obs=reviewed;
        }
    }

    pub(in crate::engine) fn review_cancel(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
        let allow_retry = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let Some(prior) = self.dialog_review.current.as_mut() else { return };
        let [target] = obs.popup_buttons.as_slice() else { return };
        if prior.cancel.is_none() || !ordinary(target) || obs.evidence_stale || obs.mostly_black
            || prior.label != target.label || (prior.center.0 - target.center_x).abs() > 0.025
            || (prior.center.1 - target.center_y).abs() > 0.025 || protected(obs)
            || prior.title != title(obs, target) || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny
        { return; }
        if prior.cancel_review_at.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        let Some(c) = prior.cancel.clone() else { return };
        // Follow a small translation of the visible sibling during a transition.
        let x = c.center_x + (target.center_x - prior.center.0) - c.w * 0.5;
        let y = c.center_y + (target.center_y - prior.center.1) - c.h * 0.5;
        if x < 0.0 || y < 0.0 || x + c.w > 1.0 || y + c.h > 1.0 { return; }
        if obs.words.iter().any(|w| (crate::scenarios::cx(w) - (x + c.w * 0.5)).abs() < c.w * 0.5
            && (crate::scenarios::cy(w) - (y + c.h * 0.5)).abs() < c.h * 0.5) { return; }
        let px = (c.w * 0.12).clamp(0.003, 0.009);
        let py = (c.h * 0.16).clamp(0.003, 0.009);
        let roi = crate::match_numbers::Region {
            x0: (x - px).max(0.0), y0: (y - py).max(0.0),
            x1: (x + c.w + px).min(1.0), y1: (y + c.h + py).min(1.0),
        };
        let Some(crop) = roi.crop_line(frame) else { return };
        let start = Instant::now();
        // A clipped crop is not an OCR attempt. One retry may use a later
        // frame, never the previous label as proof of the current focus.
        if !allow_retry || prior.cancel_review_at.is_some() {
            prior.cancel = None;
        } else {
            prior.cancel_review_at = Some(start);
        }
        let result = vision.review_tiny_line(&crop);
        self.add_roi_ocr_cost(start.elapsed());
        if let Some(mut word) = result.filter(|w| w.score >= 0.9 && w.text.trim() == "取消") {
            (word.x, word.y, word.w, word.h) = (x, y, c.w, c.h);
            let mut words = obs.words.clone();
            words.push(word);
            let reviewed = Self::enrich_fragment_ocr(obs, frame, words);
            if reviewed.popup_buttons.len() == 2 && !reviewed.probes.unlabelled_popup_button
                && reviewed.popup_buttons.iter().any(|b| b.label == "取消")
                && reviewed.popup_buttons.iter().any(|b| b.label == target.label)
            {
                *obs = reviewed;
                if let Some(n) = &mut self.dialog_review.current { n.cancel = None; }
                self.diag_logs.push("[弹窗复核] Small 已在当前画面补读取消键".into());
            }
        }
    }

    pub(in crate::engine) fn review_foreground_notice(
        &mut self, obs: &Observation, page: PageKind, fresh: bool,
    ) -> Option<BotAction> {
        let active = self.active_scenario_id()?;
        if self.collection_guard { return None; }
        let action = if matches!(active, "intlstudbuy" | "intlstudtrain" | "intlstud") {
            if !matches!(page, PageKind::LeaguePage | PageKind::HasConfirm | PageKind::Unknown
                | PageKind::MatchHub | PageKind::MainMenu)
                || (!PopupBrain::is_challenge_notice(obs) && !self.popup.challenge_notice_pending())
                || protected(obs) || self.scenarios[self.active?].suppress_popup_brain(obs)
                || !self.scenarios[self.active?].prepare_activity_reward()
            {
                if fresh && !obs.evidence_stale && !obs.mostly_black && !PopupBrain::is_challenge_notice(obs) {
                    self.popup.clear_foreground_notice();
                }
                return None;
            }
            self.popup.arbitrate_challenge_notice(obs, fresh)?
        } else {
            if !matches!(active, "intl" | "intlladder") { return None; }
            self.popup.arbitrate_foreground_notice(
                obs, fresh, active == "intl", active == "intlladder" && page == PageKind::HasConfirm,
            )?
        };
        let (title, attempts, limit, expired) = self.popup.notice_status()?;
        if fresh && !obs.evidence_stale && !obs.mostly_black {
            self.dialog_review.current = None;
            self.popup.clear_regular_dialog();
            if expired {
                self.diagnostic_reason("foreground_notice_timeout", "前景通知持续未消失，停止输入并保存诊断。");
                let reason = self.popup.notice_wait();
                return Some(self.stop_dialog(&format!("{title}：12 秒内未能关闭，已尝试确认 {attempts} 次 · {reason}")));
            }
            if self.popup.take_notice_refresh() {
                self.wait_watch.force_read = true;
                self.diag_logs.push(format!("[弹窗复核] {title} 仍在，强制重新识别"));
            }
        }
        if action.is_confirm() {
            self.diag_logs.push(format!("[弹窗复核] {title}：高亮 OK，尝试确认 {attempts}/{limit}"));
        }
        self.foreground_notice_confirm_this_tick = action.is_confirm();
        let detail = if action.is_confirm() {
            "已识别唯一高亮 OK，准备确认。"
        } else if attempts >= limit {
            "通知确认次数已达上限，等待通知消失。"
        } else if !fresh || obs.evidence_stale || obs.mostly_black {
            "等待通知的新画面，未沿用旧按钮。"
        } else {
            self.popup.notice_wait()
        };
        self.last_decision_reason = Some(crate::scenario::DecisionReason::new(
            "foreground_notice_review", Some(title), detail,
        ));
        Some(action)
    }

    pub(in crate::engine) fn review_dialog(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        use crate::scenarios::weekly::WkScreen;
        let fresh = fresh && !frame.obs.evidence_stale && !frame.obs.mostly_black;
        if fresh && !shared_inbox_heading(frame.obs) {
            self.dialog_review.inbox_pending = None;
        }
        let active = self.active_scenario_id()?;
        if !matches!(active, "intl" | "intlweekly" | "intlladder") { return None; }
        // Card captions and the intro's Enter / Details belong to navigation,
        // even when OCR only found one highlighted caption.
        let shared_receipt = (matches!(active, "intl" | "intlladder" | "intlweekly")
            && shared_inbox_heading(frame.obs)
            && (active != "intlweekly" || !crate::screen_predicates::verified_footer_notice(frame.obs)))
            || verified_league_inbox_panel(frame.obs);
        if !shared_receipt && (matches!(frame.scenario.weekly_page(), WkScreen::EventsList | WkScreen::EventIntro)
            || (active == "intlweekly" && crate::scenarios::weekly::is_intro_detail_panel(frame.obs)))
        {
            if fresh { self.dialog_review.current = None; }
            return None;
        }
        // The focused Continue can appear before the login grid finishes
        // loading. Corner decoration alone must not block an actionable page.
        // Bound the wait to 8s so a persistent corner artifact cannot spin forever.
        if frame.obs.probes.corner_loading_verified
            && crate::screen_predicates::has_reward_grid_footer(frame.obs)
        {
            let since = *self.dialog_review.inbox_pending.get_or_insert(now);
            self.wait_watch.force_read = true;
            if now.saturating_duration_since(since) >= Duration::from_secs(8) {
                return Some(self.stop_dialog("登录奖励页加载圈持续超过 8 秒，已停止按键"));
            }
            return Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        }
        self.review_dialog_controls(frame, page, fresh, now)
    }

    pub(in crate::engine) fn review_dialog_controls(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard { return None; }
        let obs = frame.obs;
        let fresh = fresh && !obs.evidence_stale && !obs.mostly_black;
        let active = self.scenarios[self.active?].id();
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        // A dimmed menu can outrank HasConfirm. Only a centered, titled
        // foreground control may preempt it. Scenario-owned dialogs still win.
        let compact = matches!(active, "intl" | "intlweekly" | "intlladder")
            && !self.match_active && !crate::match_brain::has_live_match_hud(obs) && compact_heading(obs).is_some();
        let centered = !obs.probes.loading_veto(true) && (compact || obs.popup_buttons.iter().any(|button| ordinary(button)
            && (0.46..=0.96).contains(&button.center_y)
            && (obs.popup_buttons.len() > 1 || (0.38..=0.62).contains(&button.center_x))
            && title(obs, button).is_some()));
        let safe_receipt_page = !matches!(page, PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog
                | PageKind::DifficultyPage | PageKind::KeyMatchDialog | PageKind::MatchPause)
            && !crate::match_brain::has_live_match_hud(obs);
        let panel_receipt = verified_league_inbox_panel(obs) && safe_receipt_page;
        let shared_activity = matches!(active, "intl" | "intlladder" | "intlweekly")
            && (active != "intlweekly" || !crate::screen_predicates::verified_footer_notice(obs))
            && safe_receipt_page && shared_inbox_heading(obs);
        let activity_receipt = shared_activity && verified_shared_inbox_receipt(obs);
        if shared_activity && !activity_receipt
            && !obs.contains_joined("取消") && crate::engine::popup_safety::sensitive_reason(obs).is_none()
        {
            let since = *self.dialog_review.inbox_pending.get_or_insert(now);
            self.wait_watch.force_read = true;
            if now.saturating_duration_since(since) >= Duration::from_secs(8) {
                return Some(self.stop_dialog("活动奖励标题已识别，但未能核实唯一确认控件，已停止按键"));
            }
            return Some(wait);
        }
        if fresh { self.dialog_review.inbox_pending = None; }
        let shared_receipt = activity_receipt || (matches!(active, "intl" | "intlweekly" | "intlladder") && panel_receipt);
        let stud_mode = matches!(active, "intlstudbuy" | "intlstudtrain" | "intlstud");
        let stud_points = stud_mode
            && crate::scenarios::weekly::is_verified_activity_points_award(obs)
            && !protected(obs) && !obs.contains_joined("取消")
            && !obs.probes.weekly_footer_unlabelled_button
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !matches!(page, PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog
                | PageKind::DifficultyPage | PageKind::KeyMatchDialog | PageKind::MatchPause)
            && !crate::match_brain::has_live_match_hud(obs);
        let stud_receipt = stud_mode && (stud_points || panel_receipt);
        if stud_receipt {
            if !fresh { self.wait_watch.force_read = true; return Some(wait); }
            // The active stud task alone knows whether it is awaiting a real
            // purchase/training result. Never use an unrelated receipt there.
            if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
        }
        // With the same foreground control still present, a missing short
        // heading is neither a return to the hub nor a second confirmation.
        // Keep the original timeout even if OCR alternates indefinitely.
        let interrupted_compact = !centered && !stud_mode && safe_receipt_page
            && self.dialog_review.current.as_ref().is_some_and(|n| n.compact && !n.paired
                && matches!(obs.popup_buttons.as_slice(), [b] if b.label == n.label
                    && (b.center_x - n.center.0).abs() < 0.04
                    && (b.center_y - n.center.1).abs() < 0.04));
        let overlay = shared_receipt || stud_receipt || ((centered || interrupted_compact) && matches!(page, PageKind::MainMenu | PageKind::MatchHub
            | PageKind::LeaguePage | PageKind::PointsPage | PageKind::FullTime));
        if !overlay && !matches!(page, PageKind::HasConfirm | PageKind::Unknown) {
            if fresh {
                self.dialog_review.current = None;
                if !matches!(page, PageKind::Black) { self.dialog_review.track.clear(); }
            }
            return None;
        }
        // Weekly also validates a pending receipt -> track transition itself.
        if !matches!(active, "intlweekly" | "intl" | "intlladder")
            && crate::post_match::verified_campaign_progress(obs)
        {
            if !fresh { return Some(wait); }
            self.dialog_review.current = None;
            self.match_brain.clear_sequence();
            self.popup.clear_regular_dialog();
            return Some(match self.dialog_review.track.advance(obs, now, &mut self.diag_logs) {
                Ok(action) => {
                    if action.is_confirm() {
                        self.dialog_review.pending_confirm = Some(ReservedConfirm::RewardTrack);
                    }
                    action
                }
                Err(reason) => self.stop_dialog(reason),
            });
        }
        // This league-owned receipt must beat residual-page recovery even if
        // OCR also sees dimmed event cues behind it.
        let league_receipt = matches!(active, "intl" | "intlweekly" | "intlladder")
            && crate::perception::find_local_label(&obs.words, "我的联赛奖励", |w| {
                (0.35..=0.65).contains(&crate::scenarios::cx(w))
                    && (0.16..=0.38).contains(&crate::scenarios::cy(w))
            }).is_some()
            && obs.words.iter().any(|w| {
                (0.35..=0.65).contains(&crate::scenarios::cx(w))
                    && (0.25..=0.49).contains(&crate::scenarios::cy(w))
                    && crate::ocr_norm::normalize_text(&w.text).contains("已发送至收件")
            });
        let suppressed = !league_receipt && !(active == "intlweekly" && (panel_receipt || activity_receipt))
            && self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame.scenario));
        // A late result dialog can still expose weekly/ladder words underneath.
        // Reuse the task's yield check so purchases and swaps keep ownership.
        let shared = matches!(active, "intl" | "intlweekly" | "intlladder");
        let late_result = centered && matches!(active, "intl" | "intlladder")
            && !obs.contains_joined("收件箱");
        if shared_receipt && !fresh {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        if !obs.probes.has_pixels || (protected(obs) && !activity_receipt)
            || (shared && !shared_receipt && super::popup_safety::sensitive_reason(obs).is_some())
            || (suppressed && !((shared_receipt || late_result) && self.scenarios[self.active?].prepare_activity_reward()))
        {
            if fresh { self.dialog_review.current = None; }
            return None;
        }
        let buttons = &obs.popup_buttons;
        if let Some(prior) = &mut self.dialog_review.current {
            if prior.blackout.is_some() && !fresh { return Some(wait); }
            if let Some(start) = prior.blackout.take() {
                prior.loading = (prior.loading + now.saturating_duration_since(start)).min(Duration::from_secs(30));
                self.diag_logs.push(format!("[弹窗复核] 加载结束，累计扣除黑屏 {}ms，重新核验焦点", prior.loading.as_millis()));
                return Some(wait);
            }
            let elapsed = now.saturating_duration_since(prior.since).saturating_sub(prior.loading);
            if fresh && buttons.is_empty() && !obs.words.is_empty() && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button {
                if !prior.missing {
                    prior.missing = true;
                    prior.conflict = None;
                    prior.weak_read = false;
                    return Some(wait);
                }
                self.dialog_review.current = None;
                return None;
            }
            if elapsed >= Duration::from_secs(8) {
                self.dialog_review.recoverable_stop = fresh && !obs.evidence_stale && !obs.mostly_black
                    && !prior.paired && prior.confirms > 0 && !obs.contains_joined("取消")
                    && !obs.probes.unlabelled_popup_button && !obs.probes.weekly_footer_unlabelled_button
                    && matches!(buttons.as_slice(), [only] if ordinary(only) && only.label == "ok"
                        && label_score(obs, only).is_some_and(|s| s.is_finite() && s >= 0.85));
                return Some(self.stop_dialog("弹窗 8 秒内未确认推进，已停止继续按键"));
            }
            if fresh && prior.last_pixels != self.last_ocr_frame {
                prior.last_pixels = self.last_ocr_frame;
                prior.still_since = now;
            }
            // An animated overlay at the first refresh can freeze afterwards.
            let late_freeze = prior.refreshed && !prior.reopened && fresh
                && prior.last_pixels.is_some() && elapsed >= Duration::from_secs(6)
                && now.saturating_duration_since(prior.still_since) >= Duration::from_secs(2);
            if (!prior.refreshed || late_freeze) && !self.cfg.dry_run && !self.match_active
                && elapsed >= Duration::from_secs(4)
            {
                prior.refreshed = true;
                self.wait_watch.force_read = true;
                // Animated overlays can persist for seconds on slow machines.
                // Reopen only for missing evidence or a stationary capture.
                if fresh && prior.last_pixels.is_some()
                    && now.saturating_duration_since(prior.still_since) < Duration::from_secs(2)
                {
                    self.diag_logs.push("[弹窗复核] 画面仍变化，保留捕获并重新识别".into());
                } else {
                    self.progress.reopen_pending = true;
                    prior.reopened = true;
                    self.diag_logs.push("[弹窗复核] 画面静止或缺少新识别，请求重建捕获".into());
                }
                return Some(wait);
            }
            prior.missing = false;
            if interrupted_compact || !fresh || buttons.is_empty() || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
                prior.conflict = None;
                prior.weak_read = false;
                return Some(wait);
            }
        }
        if league_receipt && (!fresh || obs.contains_joined("取消")
            || !crate::screen_predicates::verified_footer_notice(obs)
            || !matches!(buttons.as_slice(), [ok] if ok.label == "ok" && ok.is_confirm))
        {
            return Some(wait);
        }
        let (target, other) = match buttons.as_slice() {
            [only] if ordinary(only) => (only, None),
            [_, _, ..] if buttons.iter().any(ordinary)
                && buttons.iter().filter(|b| b.is_confirm).all(ordinary) => {
                let target = buttons.iter().find(|b| b.is_confirm)?;
                (target, buttons.iter().find(|b| !b.is_confirm))
            }
            _ => {
                if !matches!(buttons.as_slice(), [b] if !b.is_confirm) {
                    self.dialog_review.current = None;
                    return None;
                }
                self.dialog_review.invalidate_frame();
                return self.dialog_review.current.is_some().then_some(wait);
            }
        };
        let incomplete = obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || (other.is_none() && obs.contains_joined("取消"));
        // A first incomplete reading previously returned before starting the
        // recovery clock. Never treat a cached frame as a new dialog.
        if !fresh || obs.evidence_stale || obs.mostly_black
            || (incomplete && (self.dialog_review.current.is_some() || !shared))
        {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        let heading = if stud_points { Some("获得的活动积分".to_owned()) }
            else if panel_receipt { Some("我的联赛奖励".to_owned()) }
            else if activity_receipt { Some("活动奖励".to_owned()) }
            else if compact { receipt_heading(obs, target) }
            else { title(obs, target) };
        // The exact foreground receipt body is fixed; changing dimmed
        // background lines are not new copies of the same OK.
        let body = if activity_receipt { None } else { receipt_body(obs, target) };
        let mut chain_confirms = 0;
        if let Some(prior) = &mut self.dialog_review.current {
            // One missing option never converts a pair to a single confirmation.
            // Losing only the heading is not a new receipt. Leave the original
            // timeout and retry budget intact for a strongly read single OK.
            let missing_heading = heading.is_none() && prior.title.is_some()
                && !prior.paired && prior.last_confirm.is_some() && buttons.len() == 1
                && target.label == "ok" && label_score(obs, target)
                    .is_some_and(|s| s.is_finite() && s >= 0.85);
            // A late heading on the same OK is not a new receipt.
            if prior.title.is_none() && heading.is_some() && !prior.paired && buttons.len() == 1
                && target.label == "ok" && prior.label == target.label
                && (target.center_x - prior.center.0).abs() <= 0.06
                && (target.center_y - prior.center.1).abs() <= 0.06 {
                prior.title = heading.clone();
            }
            // A delayed OCR line fills the original receipt. It cannot by
            // itself shorten the cooldown or spend another confirmation.
            if prior.body.is_none() && heading.is_some() && prior.title == heading
                && !prior.paired && buttons.len() == 1 && prior.label == target.label
                && (target.center_x - prior.center.0).abs() <= 0.06
                && (target.center_y - prior.center.1).abs() <= 0.06
            {
                prior.body = body.clone();
            }
            let new_body = prior.last_confirm.is_some() && !prior.paired && prior.title == heading
                && heading.is_some() && prior.body.as_ref().zip(body.as_ref()).is_some_and(|(a,b)| crate::popup_brain::distinct_receipt(a,b));
            let changed = new_body || prior.label != target.label || (prior.title != heading && !missing_heading)
                || (target.center_x - prior.center.0).abs() > 0.06
                || (target.center_y - prior.center.1).abs() > 0.06;
            if changed {
                prior.weak_read = false;
                // Consecutive receipts can share a title or lose it during the
                // transition. Require a different button location AND two
                // matching reads before starting a new single-button budget.
                let moved_ok = prior.last_confirm.is_some() && !prior.paired
                    && buttons.len() == 1 && target.label == "ok"
                    && (target.center_y - prior.center.1).abs() > 0.12
                    && label_score(obs, target).is_some_and(|s| s.is_finite() && s >= 0.85);
                let new = if let Some(title) = heading.as_ref().filter(|t| Some(*t) != prior.title.as_ref()) {
                    title.clone()
                } else if new_body {
                    format!("body:{:?}", body)
                } else if moved_ok {
                    format!("ok@{:.0}", target.center_y * 20.0)
                } else {
                    prior.conflict = None;
                    return Some(wait);
                };
                if prior.paired && buttons.len() == 1 && prior.last_confirm.is_none() { return Some(wait); }
                if prior.conflict.as_ref() != Some(&new) {
                    prior.conflict = Some(new);
                    self.wait_watch.force_read = true;
                    return Some(wait);
                }
                chain_confirms = prior.chain_confirms;
                self.dialog_review.current = None;
            } else {
                prior.conflict = None;
                if prior.paired && buttons.len() < 2 { return Some(wait); }
            }
        }
        let prior = self.dialog_review.current.get_or_insert_with(|| Notice {
            body, compact, label: target.label.clone(), title: heading, center: (target.center_x, target.center_y),
            paired: buttons.len() > 1, cancel: other.cloned(), cancel_review_at: None, since: now, last_move: None, last_confirm: None, previous_confirm: None,
            blackout: None, loading: Duration::ZERO, missing: false, weak_read: false,
            last_pixels: self.last_ocr_frame, still_since: now, reopened: false,
            moves: 0, confirms: 0, chain_confirms, conflict: None, refreshed: false,
        });
        if incomplete {
            self.wait_watch.force_read = true;
            self.diag_logs.push(format!("[弹窗复核] 首帧选项不完整，等待新画面，已读按钮数={}", buttons.len()));
            return Some(wait);
        }
        if !prior.paired && buttons.len() > 1 { prior.cancel = other.cloned(); prior.paired = true; }
        let score = label_score(obs, target);
        if score.is_some_and(|s| !s.is_finite() || s < 0.55) {
            prior.weak_read = false;
            return Some(wait);
        }
        if score.is_some_and(|s| s < 0.85) && !prior.weak_read {
            prior.weak_read = true;
            return Some(wait);
        }
        prior.weak_read = false;
        if prior.last_confirm.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2))
            || prior.confirms >= 3 { return Some(wait); }
        let action = PopupBrain::ordinary_choice(obs, buttons, prior.paired);
        if action.is_confirm() {
            self.scenarios[self.active?].clear_dialog_navigation();
            // Changing titles or alternating button positions cannot reset the chain.
            if prior.chain_confirms >= 8 {
                return Some(self.stop_dialog("连续确认 8 次仍未离开弹窗，已停止并保留诊断"));
            }
            prior.chain_confirms += 1;
            prior.confirms += 1;
            prior.previous_confirm = prior.last_confirm;
            prior.last_confirm = Some(now);
            self.dialog_review.pending_confirm = Some(ReservedConfirm::Dialog);
            self.popup.clear_regular_dialog();
            self.match_brain.clear_sequence();
            let confidence = score.map_or_else(|| "未知".into(), |s| format!("{:.0}%", s * 100.0));
            self.diag_logs.push(format!("[弹窗复核] 确认项已高亮，按 A（第 {} 次） 目标={} 置信度={confidence} 位置=({:.3},{:.3}) 亮度={} 高亮占比={:.2}",
                prior.confirms, target.label, target.center_x, target.center_y, target.luma, target.accent));
            return Some(action.with_wait(VERIFIED_POPUP_RECHECK_MS));
        }
        if matches!(action.inner(), BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
            && prior.moves < 2 && prior.last_move.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(700))
        {
            self.scenarios[self.active?].clear_dialog_navigation();
            self.match_brain.clear_sequence();
            prior.moves += 1;
            prior.last_move = Some(now);
            self.diag_logs.push(format!("[弹窗复核] 移动焦点 {action:?}，等待新画面"));
            return Some(action);
        }
        Some(wait)
    }
}
