//! Verify ordinary foreground choices before a scenario can consume menu input.
//! Purchases, squad changes, match controls and scenario-owned dialogs stay local.
use super::*;
use crate::popup_brain::PopupButton;

#[derive(Default)]
pub(super) struct DialogReview {
    recoverable_stop: bool,
    current: Option<Notice>,
    submenu: Option<(&'static str, Instant, u8)>,
    unknown: Option<UnknownPage>,
    track: Option<(Instant, u8)>,
    campaign: Option<(CampaignPage, Instant, u8)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CampaignPage {
    Reward,
    Track,
}

impl CampaignPage {
    fn label(self) -> &'static str {
        match self {
            Self::Reward => "活动中心奖励",
            Self::Track => "奖励进度页",
        }
    }
}

#[derive(Default)]
struct UnknownPage {
    since: Option<Instant>,
    refreshed: bool,
    confirms: u8,
    last_press: Option<Instant>,
    backed: bool,
    reopened: bool,
}

// A stable line inside the dialog distinguishes consecutive receipts with
// identical headings. Ignore counters, low confidence and background labels.
fn receipt_body(obs: &Observation, button: &PopupButton) -> Option<String> {
    if button.label != "ok" || obs.popup_buttons.len() != 1 || button.luma < 190
        || !label_score(obs, button).is_some_and(|s| s.is_finite() && s >= 0.85) {
        return None;
    }
    let mut lines = obs.words.iter().filter(|w| {
        w.score.is_finite() && w.score >= 0.90 && (0.36..=0.64).contains(&crate::scenarios::cx(w))
            && crate::scenarios::cy(w) >= 0.54 && crate::scenarios::cy(w) + 0.045 < button.center_y
    }).filter_map(|w| {
        let text: String = crate::ocr_norm::normalize_text(&w.text).chars()
            .filter(|c| c.is_alphabetic()).take(48).collect();
        (text.chars().count() >= 4).then_some(text)
    });
    let line = lines.next()?;
    lines.next().is_none().then_some(line)
}

struct Notice {
    body: Option<String>,
    label: String,
    title: Option<String>,
    center: (f32, f32),
    paired: bool,
    cancel: Option<PopupButton>,
    cancel_review_at: Option<Instant>,
    since: Instant,
    blackout: Option<Instant>,
    loading: Duration,
    missing: bool,
    weak_read: bool,
    last_move: Option<Instant>,
    last_confirm: Option<Instant>,
    moves: u8,
    confirms: u8,
    chain_confirms: u8,
    conflict: Option<String>,
    refreshed: bool,
    reopened: bool,
    last_pixels: Option<u64>,
    still_since: Instant,
}

impl DialogReview {
    // The feedback package records this alongside actual pad submission and
    // the next observed frame. Do not copy arbitrary recognized text into it.
    pub(super) fn decision_detail(&self, action: &BotAction, obs: &Observation, fresh: bool) -> &'static str {
        if action.is_confirm() { return "已核验确认项，等待按键后的新画面。"; }
        if matches!(action.inner(), BotAction::DpadLeft | BotAction::DpadRight
            | BotAction::DpadUp | BotAction::DpadDown) {
            return "焦点在其他选项，先移动，下一帧再核验确认项。";
        }
        if !fresh || obs.evidence_stale || obs.mostly_black { return "等待弹窗的新画面，未沿用旧焦点。"; }
        if obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
            return "仍有未识别选项，暂不确认，等待重新识别。";
        }
        if let Some(n) = &self.current {
            if n.conflict.is_some() { return "弹窗内容已变化，等待第二次识别确认。"; }
            if n.paired && obs.popup_buttons.len() < 2 { return "双按钮弹窗缺少选项，等待复核。"; }
            if n.weak_read { return "按钮识别置信度偏低，等待下一帧复核。"; }
            if n.confirms >= 3 { return "已达到同一弹窗的确认次数上限，等待画面变化。"; }
            if n.last_confirm.is_some() { return "已尝试确认，等待弹窗消失或出现新提示。"; }
            if n.last_move.is_some() { return "已尝试移动焦点，尚未确认目标高亮。"; }
        }
        "等待确认按钮或焦点清晰可见。"
    }

    pub(super) fn clear_unknown(&mut self) { self.unknown = None; }

    pub(super) fn has_next_footer(obs: &Observation) -> bool {
        obs.probes.blue_advance_button && obs.words.iter().any(|w| {
            crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim(), "下一步" | "下一步A" | "下一步a" | "继续" | "完成")
        })
    }

    pub(super) fn needs_read(&self) -> bool {
        self.submenu.is_some_and(|(_, at, _)| at.elapsed() < Duration::from_secs(3)) || self.current.is_some() || self.track.is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
            || self.campaign.is_some_and(|(_, at, _)| at.elapsed() < Duration::from_secs(3))
    }

    pub(super) fn loading(&mut self, now: Instant) {
        self.unknown = None;
        self.invalidate_frame();
        if let Some(n) = &mut self.current {
            n.blackout.get_or_insert(now);
        }
    }

    pub(super) fn invalidate_frame(&mut self) {
        if let Some(current) = &mut self.current {
            current.conflict = None;
            current.missing = false;
            current.weak_read = false;
            current.last_pixels = None;
        }
    }
}

pub(super) fn protected(obs: &Observation) -> bool {
    obs.probes.pitch_like || obs.contains_any(&[
        "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "兑换", "使用物品", "使用的物品", "删除",
        "退出比赛", "换人", "合约", "重新开始", "使用GP", "重试",
        "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛",
    ]) || (obs.contains_joined("放弃") && !super::popup_safety::is_previous_match_abandoned_notice(obs))
        || crate::match_brain::is_difficulty_choice(obs)
        || crate::match_brain::is_game_settings_dialog(obs)
        || crate::post_match::is_popup(obs) || crate::post_match::is_map(obs)
        || PopupBrain::is_replace_dialog(obs)
}

pub(super) fn ordinary(b: &PopupButton) -> bool {
    b.is_confirm && matches!(b.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm" | "下一步" | "继续" | "完成" | "next")
        && (0.24..=0.76).contains(&b.center_x) && (0.38..=0.96).contains(&b.center_y)
}

pub(super) fn label_score(obs: &Observation, button: &PopupButton) -> Option<f32> {
    obs.words.iter().find(|w| {
        (crate::scenarios::cx(w) - button.center_x).abs() < 0.012
            && (crate::scenarios::cy(w) - button.center_y).abs() < 0.012
    }).map(|w| w.score)
}

pub(super) fn title(obs: &Observation, button: &PopupButton) -> Option<String> {
    obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && (0.12..0.53).contains(&crate::scenarios::cy(w))
        && crate::scenarios::cy(w) + 0.05 < button.center_y && w.text.chars().count() >= 4)
        .max_by(|a, b| a.h.total_cmp(&b.h))
        .map(|w| crate::ocr_norm::normalize_text(&w.text))
}

impl BotEngine {
    // A task may intentionally enter its own submenu. Only leave unrelated
    // top-level card grids, never a player detail, transaction or match.
    pub(super) fn leave_wrong_submenu(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> Option<BotAction> {
        let id = self.active_scenario_id()?;
        if self.collection_guard || self.match_active || !obs.probes.has_pixels || DialogReview::has_next_footer(obs)
            || !matches!(id, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain")
            || matches!(page, PageKind::InMatch | PageKind::MatchPause | PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog)
            || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
            || !obs.popup_buttons.is_empty() || obs.contains_any(&["付款", "购买", "取消", "消耗", "确认", "删除"])
        { return None; }
        let has = |label: &str, top: bool| obs.words.iter().any(|w| {
            let (x, y) = (crate::scenarios::cx(w), crate::scenarios::cy(w));
            x < 0.27 && (if top { y < 0.19 } else { y > 0.86 }) && w.text.trim() == label
        });
        let menu = if has("我的球队", true) && obs.contains_any(&["比赛计划", "自定义球场", "球衣"]) {
            if id == "intlstudtrain" { return None; }
            "我的球队"
        } else if has("合约", true) && obs.contains_any(&["特殊球员名单", "组合包", "可自定义物品"]) {
            if id == "intlstudbuy" { return None; }
            "合约"
        } else if has("任务", true) && obs.contains_joined("查看") && obs.contains_any(&["活动中心", "登录奖励", "目标"]) {
            "任务"
        } else {
            if fresh && page == PageKind::MainMenu { self.dialog_review.submenu = None; }
            return None;
        };
        let wait = BotAction::Wait(250);
        if !has("返回", false) { return None; }
        if !fresh || obs.evidence_stale {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        let count = match self.dialog_review.submenu {
            Some((prev, last, count)) if prev == menu => {
                if now.saturating_duration_since(last) < Duration::from_secs(2) { return Some(wait); }
                if count >= 3 {
                    self.dialog_review.recoverable_stop = !obs.mostly_black && !protected(obs);
                    return Some(self.stop_dialog("子菜单连续返回后仍未离开，已停止按键"));
                }
                count
            }
            _ => 0,
        };
        self.dialog_review.submenu = Some((menu, now, count + 1));
        self.dialog_review.current = None;
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.scenarios[self.active?].clear_dialog_navigation();
        self.diag_logs.push(format!("[导航] 误入{menu}，按 B 返回后重新定位（第 {} 次）", count + 1));
        Some(BotAction::Back.with_wait(450))
    }

    // Called only after the active scenario and foreground dialogs decline a frame.
    pub(super) fn review_unknown_menu(&mut self, obs: &Observation, fresh: bool, now: Instant) -> Option<BotAction> {
        let next = DialogReview::has_next_footer(obs);
        if self.collection_guard || self.match_active || (!next && self.match_brain.in_match_recently())
            || !obs.probes.has_pixels || !matches!(self.active_scenario_id()?, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain")
            || crate::match_brain::has_live_match_hud(obs) || (!next && crate::match_brain::is_settlement_evidence(obs))
            || obs.probes.pitch_like || obs.mostly_black
        { return None; }
        let state = self.dialog_review.unknown.get_or_insert_with(Default::default);
        let age = now.saturating_duration_since(*state.since.get_or_insert(now));
        if age >= Duration::from_secs(30) {
            self.dialog_review.recoverable_stop = fresh && !obs.evidence_stale && next
                && state.confirms > 0 && !protected(obs) && obs.popup_buttons.is_empty()
                && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
                && !obs.probes.weekly_footer_unlabelled_button && !obs.contains_any(&["取消", "退出", "确认", "确定"]);
            return Some(self.stop_dialog("未知页面持续 30 秒未推进，已请求保存诊断信息"));
        }
        if age >= Duration::from_secs(20) && !state.reopened && !self.cfg.dry_run {
            state.reopened = true;
            self.progress.reopen_pending = true;
            self.diag_logs.push("[导航] 未知页面持续 20 秒，请求重建捕获".into());
        }
        if age >= Duration::from_secs(1) && !state.refreshed {
            state.refreshed = true;
            self.wait_watch.force_read = true;
        }
        // Wake early while waiting for a verified footer transition. Keep
        // the two-second input cooldown even when recognition runs faster.
        let verifying = state.last_press.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2));
        let wait = BotAction::Wait(if verifying { VERIFIED_POPUP_RECHECK_MS } else { 350 });
        if !fresh || obs.evidence_stale || protected(obs) || !obs.popup_buttons.is_empty()
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || obs.probes.dialog_panel_on_black || obs.contains_any(&["取消", "确认", "确定", "退出", "结束比赛"])
            || verifying
        { return Some(wait); }
        let back = || obs.words.iter().any(|w| {
            let x = crate::scenarios::cx(w);
            crate::scenarios::cy(w) > 0.84 && x < 0.28 && matches!(w.text.trim(), "返回" | "B返回")
        });
        let action = if !state.backed && state.confirms < 2 && age < Duration::from_secs(8)
            && next {
            state.confirms += 1;
            BotAction::Confirm
        } else if !state.backed && age >= Duration::from_secs(8) && back() {
            state.backed = true;
            BotAction::Back
        } else { return Some(wait); };
        state.last_press = Some(now);
        self.dialog_review.current = None;
        self.match_brain.clear_sequence();
        self.scenarios[self.active?].clear_dialog_navigation();
        self.diag_logs.push(format!("[导航] 未知页底栏命中 {action:?}，等待画面变化"));
        Some(action.with_wait(if next && !state.backed { VERIFIED_POPUP_RECHECK_MS } else { 350 }))
    }

    // One crop per dialog. Old coordinates can locate a missing sibling but
    // only the current text and current pixel probes can authorize a move.
    pub(super) fn review_cancel(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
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

    /// Supervisor may restart the game only after a verified navigation stall.
    pub fn queue_navigation_stalled(&self) -> bool {
        self.session.stopped && !self.match_active() && self.dialog_review.recoverable_stop
    }

    /// Mark a stop as eligible for bounded queue navigation recovery only when
    /// fresh, non-sensitive, non-match evidence confirms a stuck menu screen.
    pub(super) fn mark_recoverable_navigation_stop(&mut self, obs: &Observation) {
        self.dialog_review.recoverable_stop = !self.match_active()
            && !self.collection_guard
            && obs.probes.has_pixels
            && !obs.mostly_black
            && !obs.evidence_stale
            && !obs.probes.pitch_like
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && !obs.probes.weekly_footer_unlabelled_button
            && obs.popup_buttons.is_empty()
            && !protected(obs)
            && !obs.contains_any(&[
                "购买", "消耗", "付款", "支付", "取消", "删除", "退出", "确认", "确定",
            ]);
    }

    pub(super) fn stop_dialog(&mut self, reason: &str) -> BotAction {
        if let Some(n) = &self.dialog_review.current {
            self.diag_logs.push(format!(
                "[弹窗诊断] 目标={} 双按钮={} 移焦={} 确认={} 累计确认={} 黑屏={}ms 已请求重建={} 最后状态={}",
                n.label, n.paired, n.moves, n.confirms, n.chain_confirms, n.loading.as_millis(), n.reopened,
                if n.conflict.is_some() { "弹窗变化待复核" } else if n.missing { "按钮消失待复核" }
                else if n.weak_read { "按钮文字置信度偏低" } else if n.confirms > 0 { "按键后未确认推进" }
                else { "等待焦点" }));
        } else if let Some(u) = &self.dialog_review.unknown {
            self.diag_logs.push(format!("[导航诊断] 未知页确认={} 已返回={} 已刷新={} 已请求重建={}",
                u.confirms, u.backed, u.refreshed, u.reopened));
        }
        self.stop_for_fault(reason.to_owned());
        self.diag_logs.push(format!("[弹窗复核] {reason}"));
        BotAction::Nothing
    }

    /// The two shared post-match campaign pages have one owner and one retry
    /// budget. A verified switch from OK to Next starts a new budget; missing
    /// OCR, stale evidence or a loading frame do not.
    pub(super) fn review_campaign(
        &mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard || !matches!(self.active_scenario_id(), Some("intl" | "intlladder")) {
            self.dialog_review.campaign = None;
            return None;
        }
        if matches!(page, PageKind::DifficultyPage | PageKind::PurchaseDialog
            | PageKind::PaymentConfirmDialog | PageKind::MatchPause)
        {
            if fresh && !obs.evidence_stale && !obs.mostly_black {
                self.dialog_review.campaign = None;
            }
            return None;
        }
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        let kind = if crate::post_match::verified_activity_center_reward(obs) {
            Some(CampaignPage::Reward)
        } else if crate::post_match::verified_campaign_progress(obs) {
            Some(CampaignPage::Track)
        } else {
            None
        };
        if !fresh || obs.evidence_stale || obs.mostly_black {
            return (kind.is_some() || self.dialog_review.campaign.is_some()).then_some(wait);
        }
        let Some(kind) = kind else {
            // Don't mistake dimmed background text for the next page if the
            // activity reward heading or reward footer is still visible.
            let previous = self.dialog_review.campaign;
            let still_campaign = previous.is_some_and(|(previous, _, _)| match previous {
                CampaignPage::Reward => obs.contains_joined("活动中心奖励"),
                CampaignPage::Track => obs.contains_joined("奖励")
                    && crate::perception::find_local_label(&obs.words, "下一步", |w| {
                        (0.80..=0.98).contains(&crate::scenarios::cx(w))
                            && (0.87..=0.99).contains(&crate::scenarios::cy(w))
                    }).is_some(),
            });
            if still_campaign && obs.popup_buttons.iter().any(ordinary)
                && !obs.contains_joined("活动中心奖励")
            {
                self.dialog_review.campaign = None;
                return None;
            }
            if still_campaign {
                let (kind, last, _) = previous.expect("pending campaign page");
                if now.saturating_duration_since(last) >= Duration::from_secs(8) {
                    return Some(self.stop_dialog(&format!("{}未能重新核验，已停止继续按键", kind.label())));
                }
                return Some(wait);
            }
            if !matches!(page, PageKind::Unknown | PageKind::HasConfirm | PageKind::Black | PageKind::Watermark) {
                self.dialog_review.campaign = None;
            }
            return None;
        };
        if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
        let count = match self.dialog_review.campaign {
            Some((previous, at, n)) if previous == kind => {
                if now.saturating_duration_since(at) < Duration::from_secs(2) { return Some(wait); }
                if n >= 3 {
                    self.dialog_review.recoverable_stop = !obs.contains_any(&["购买", "消耗", "付款", "取消", "删除"]);
                    return Some(self.stop_dialog(&format!("{}三次确认后仍未离开，已停止按键", kind.label())));
                }
                n
            }
            _ => 0,
        };
        self.dialog_review.current = None;
        self.dialog_review.campaign = Some((kind, now, count + 1));
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.diag_logs.push(format!("[赛后活动] {}已核验，按 A（第 {} 次）", kind.label(), count + 1));
        Some(BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS))
    }

    pub(super) fn review_foreground_notice(
        &mut self, obs: &Observation, page: PageKind, fresh: bool,
    ) -> Option<BotAction> {
        let active = self.active_scenario_id()?;
        if !matches!(active, "intl" | "intlladder") || self.collection_guard { return None; }
        let action = self.popup.arbitrate_foreground_notice(
            obs, fresh, active == "intl", active == "intlladder" && page == PageKind::HasConfirm,
        )?;
        let (title, attempts, limit, expired) = self.popup.notice_status()?;
        if fresh && !obs.evidence_stale && !obs.mostly_black {
            self.dialog_review.current = None;
            self.popup.clear_regular_dialog();
            if expired {
                self.diagnostic_reason("foreground_notice_timeout", "前景通知持续未消失，停止输入并保存诊断。");
                return Some(self.stop_dialog(&format!("{title}：12 秒内未能关闭，已尝试确认 {attempts} 次")));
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
            "已识别唯一高亮 OK，等待通知关闭。"
        } else if attempts >= limit {
            "通知确认次数已达上限，等待通知消失。"
        } else if !fresh || obs.evidence_stale || obs.mostly_black {
            "等待通知的新画面，未沿用旧按钮。"
        } else {
            "等待重新核验通知标题和唯一高亮 OK。"
        };
        self.last_decision_reason = Some(crate::scenario::DecisionReason::new(
            "foreground_notice_review", Some(title), detail,
        ));
        Some(action)
    }

    pub(super) fn review_dialog(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        use crate::scenarios::weekly::WkScreen;
        let active = self.active_scenario_id()?;
        if !matches!(active, "intl" | "intlweekly" | "intlladder") { return None; }
        // Card captions and the intro's Enter / Details belong to navigation,
        // even when OCR only found one highlighted caption.
        if matches!(frame.scenario.weekly_page(), WkScreen::EventsList | WkScreen::EventIntro)
            || (active == "intlweekly" && crate::scenarios::weekly::is_intro_detail_panel(frame.obs))
        {
            self.dialog_review.current = None;
            return None;
        }
        self.review_dialog_controls(frame, page, fresh, now)
    }

    pub(super) fn review_dialog_controls(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard { return None; }
        let obs = frame.obs;
        let active = self.active_scenario_id()?;
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        // A dimmed menu can outrank HasConfirm. Only a centered, titled
        // foreground control may preempt it. Scenario-owned dialogs still win.
        let centered = obs.popup_buttons.iter().any(|button| ordinary(button)
            && (0.46..=0.96).contains(&button.center_y)
            && (obs.popup_buttons.len() > 1 || (0.38..=0.62).contains(&button.center_x))
            && title(obs, button).is_some());
        let overlay = centered && matches!(page, PageKind::MainMenu | PageKind::MatchHub
            | PageKind::LeaguePage | PageKind::PointsPage | PageKind::FullTime);
        if !overlay && !matches!(page, PageKind::HasConfirm | PageKind::Unknown) {
            if fresh {
                self.dialog_review.current = None;
                if !matches!(page, PageKind::Black) { self.dialog_review.track = None; }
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
            return Some(crate::post_match::advance_reward_track(
                &mut self.dialog_review.track, now, &mut self.diag_logs,
            ).unwrap_or_else(|reason| self.stop_dialog(reason)));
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
        let suppressed = !league_receipt && self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame.scenario));
        // A late result dialog can still expose weekly/ladder words underneath.
        // Reuse the task's yield check so purchases and swaps keep ownership.
        let shared = matches!(active, "intl" | "intlweekly" | "intlladder");
        let late_result = centered && matches!(active, "intl" | "intlladder")
            && !obs.contains_joined("收件箱"); // Inbox receipts have their own subtype and validation.
        if !obs.probes.has_pixels || protected(obs)
            || (suppressed && !(late_result && self.scenarios[self.active?].prepare_activity_reward()))
        {
            if fresh { self.dialog_review.current = None; }
            return None;
        }
        let buttons = &obs.popup_buttons;
        if let Some(prior) = &mut self.dialog_review.current {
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
            if !fresh || buttons.is_empty() || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
                prior.conflict = None;
                prior.weak_read = false;
                return Some(wait);
            }
        }
        if league_receipt && (!fresh || obs.contains_joined("取消")
            || !crate::scenarios::weekly::verified_footer_notice(obs)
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
        let heading = title(obs, target);
        let body = receipt_body(obs, target);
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
            let new_body = prior.last_confirm.is_some() && !prior.paired && prior.title == heading
                && heading.is_some() && prior.body.as_ref().zip(body.as_ref()).is_some_and(|(a,b)| a != b);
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
            body, label: target.label.clone(), title: heading, center: (target.center_x, target.center_y),
            paired: buttons.len() > 1, cancel: other.cloned(), cancel_review_at: None, since: now, last_move: None, last_confirm: None,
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
            prior.last_confirm = Some(now);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn campaign_samples() -> (Observation, Observation) {
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.98,
        };
        let mut reward = Observation { words: vec![
            word("活动中心奖励", 0.40, 0.21, 0.20, 0.05),
            word("奖励已发送至收件箱。", 0.41, 0.32, 0.18, 0.025),
            word("OK", 0.48, 0.914, 0.04, 0.032),
        ], ..Default::default() };
        reward.probes.has_pixels = true;
        reward.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
            w: 0.04, h: 0.032, luma: 240, accent: 0.0,
        });
        let mut track = Observation { words: vec![
            word("奖励", 0.76, 0.06, 0.08, 0.03),
            word("下一步", 0.87, 0.91, 0.06, 0.035),
        ], ..Default::default() };
        track.probes.has_pixels = true;
        (reward, track)
    }

    #[test]
    fn release_replay_queue_returns_only_on_fresh_safe_frames() {
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.enable_queue_return();
        e.session.stopped = true;
        let _ = e.poll_side_channels();
        assert!(e.session.stopped && e.queue_return.is_none());
        e.reset_session();
        e.enable_queue_return();
        e.note_match_done(false);
        assert!(e.task_completed());
        let _ = e.poll_side_channels();
        assert!(!e.session.stopped && e.queue_return.is_some());
        let at = Instant::now();
        let mut o = campaign_samples().0;
        o.words[0].text = "比赛结果通知".into();
        o.words.truncate(1);
        o.words.push(crate::Word { text:"OK".into(), x:0.48,y:0.914,w:0.04,h:0.032,score:0.99 });
        let run = |e: &mut BotEngine, o: &Observation, page, fresh, ms| {
            e.review_queue_return(o, page, fresh, at + Duration::from_millis(ms))
        };
        assert!(!run(&mut e,&o,PageKind::HasConfirm,false,0).is_confirm());
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,100).is_confirm());
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,200).is_confirm());
        o.words[0].text = "第二项奖励".into();
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,1200).is_confirm());
        o.replace_words(vec![crate::Word{text:"确认购买".into(),x:0.4,y:0.2,w:0.2,h:0.04,score:0.99},o.words[1].clone()]);
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,2400).is_confirm());
        o.popup_buttons.clear();
        o.replace_words(vec![crate::Word{text:"返回".into(),x:0.08,y:0.9,w:0.1,h:0.04,score:0.99}]);
        assert_eq!(run(&mut e,&o,PageKind::LeaguePage,true,2700),BotAction::Back);
        let (reward, track) = campaign_samples();
        assert!(run(&mut e,&reward,PageKind::HasConfirm,true,3900).is_confirm());
        assert!(run(&mut e,&track,PageKind::Unknown,true,5100).is_confirm());
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6300);
        assert!(!e.session.stopped);
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6700);
        assert!(e.session.stopped && e.last_page == PageKind::MainMenu);
        e.reset_session();
        assert!(e.queue_return.is_none() && !e.return_after_goal);
        e.queue_return = Some(queue_return::QueueReturn::default());
        let _ = run(&mut e,&o,PageKind::Unknown,false,15000);
        assert!(e.session.stopped && e.last_page == PageKind::Unknown);
        assert!(e.take_failure_dump_request());
        assert!(!e.take_failure_dump_request());
    }

    #[test]
    fn release_replay_late_dialog_over_foreign_menu_preempts_back() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.1, h: 0.04, score: 0.99,
        };
        for id in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { engine.register(s); }
            assert!(engine.set_active(id));
            let mut screen = Observation::default();
            screen.probes.has_pixels = true;
            screen.replace_words(vec![word("前往比赛", 0.08, 0.22), word("我的联赛", 0.08, 0.1)]);
            engine.tick(&screen);
            for (idx, (name, label)) in [("比赛结束通知", "OK"), ("任务完成通知", "确定"), ("奖励领取成功", "继续")].into_iter().enumerate() {
                screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word(name, 0.45, 0.34), word(label, 0.45, 0.65)]);
                screen.popup_buttons = PopupBrain::find_buttons(&screen);
                assert!(crate::scenarios::my_league::is_weekly_residual(&screen));
                let first = engine.tick(&screen);
                let action = if idx > 0 && matches!(first, BotAction::Wait(_)) { engine.tick(&screen) } else { first };
                assert!(action.is_confirm(), "{id} {name} {action:?}");
                assert!(!engine.tick(&screen).is_confirm());
            }
            screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word("下一步", 0.85, 0.91)]);
            screen.popup_buttons.clear();
            screen.probes.blue_advance_button = true;
            let action = engine.tick(&screen);
            assert!(action.is_confirm(), "{id} {action:?}");
            assert!(!engine.tick(&screen).is_confirm());
        }
    }

    #[test]
    fn release_replay_unknown_footer_retries_then_relocates_and_stops() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        let (_, mut o) = campaign_samples();
        o.words.remove(0);
        o.probes.blue_advance_button = true;
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, secs| {
            e.review_unknown_menu(obs, true, start + Duration::from_secs(secs)).unwrap()
        };
        let first = run(&mut e, &o, 0);
        assert!(first.is_confirm());
        assert_eq!(first.wait_ms(), VERIFIED_POPUP_RECHECK_MS);
        assert_eq!(run(&mut e, &o, 1), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        assert!(run(&mut e, &o, 3).is_confirm());
        assert!(!run(&mut e, &o, 6).is_confirm());
        o.words.push(crate::Word { text: "返回".into(), x: 0.05, y: 0.93, w: 0.08, h: 0.03, score: 0.98 });
        assert!(run(&mut e, &o, 8).is_back());
        assert!(matches!(run(&mut e, &o, 12), BotAction::Wait(_)));
        assert!(matches!(run(&mut e, &o, 20), BotAction::Wait(_)));
        assert!(e.take_capture_reopen_request());
        assert!(matches!(run(&mut e, &o, 24), BotAction::Wait(_)));
        assert!(!e.take_capture_reopen_request());
        assert_eq!(run(&mut e, &o, 30), BotAction::Nothing);
        assert!(e.queue_navigation_stalled());
        assert!(e.is_stopped() && e.session.failure_dump_requested);
    }

    #[test]
    fn shared_campaign_has_a_fresh_three_press_budget_per_verified_page() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs, page, fresh, ms| {
                e.review_campaign(obs, page, fresh, now + Duration::from_millis(ms))
            };
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 0).unwrap().is_confirm());
            assert!(!run(&mut e, &reward, PageKind::HasConfirm, true, 1999).unwrap().is_confirm());
            let mut ambiguous = reward.clone();
            ambiguous.probes.unlabelled_popup_button = true;
            assert!(!run(&mut e, &ambiguous, PageKind::HasConfirm, true, 2000).unwrap().is_confirm());
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 2100).unwrap().is_confirm());
            assert!(!run(&mut e, &track, PageKind::CampaignGridPage, false, 2300).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign.unwrap().2, 2);
            assert!(run(&mut e, &track, PageKind::CampaignGridPage, true, 2400).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign.unwrap().2, 1);
            assert!(run(&mut e, &track, PageKind::HasConfirm, true, 4400).unwrap().is_confirm());
            assert!(run(&mut e, &track, PageKind::Unknown, true, 6400).unwrap().is_confirm());
            assert_eq!(run(&mut e, &track, PageKind::HasConfirm, true, 8400), Some(BotAction::Nothing));
            assert!(e.is_stopped());
            assert!(e.take_failure_dump_request());
        }
    }

    #[test]
    fn shared_campaign_is_routed_through_engine_without_grabbing_other_pages() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            assert!(e.tick(&reward).is_confirm(), "{mode}");
            assert!(!e.tick(&reward).is_confirm(), "{mode}");
            assert!(e.tick(&track).is_confirm(), "{mode}");
            assert!(!e.tick(&track).is_confirm(), "{mode}");
            let mut results = track.clone();
            results.replace_words(track.words.iter().filter(|w| w.text == "下一步").cloned().collect());
            assert!(e.review_campaign(&results, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(e.review_campaign(&track, PageKind::DifficultyPage, true, Instant::now()).is_none());
            assert!(e.dialog_review.campaign.is_none());
        }
    }

    #[test]
    fn release_replay_stud_tasks_skip_shared_dialog_and_receipt_recovery() {
        for id in ["intlstudbuy", "intlstudtrain"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(id));
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.replace_words(vec![crate::Word {
                text: "实力评分保持不变".into(), x: 0.4, y: 0.44, w: 0.2, h: 0.03, score: 1.0,
            }]);
            o.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.75,
                w: 0.05, h: 0.03, luma: 141, accent: 0.94,
            });
            let frame = FramePage::for_scenario(&o, Some(id));
            assert!(e.review_foreground_notice(&o, PageKind::HasConfirm, true).is_none());
            assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(!e.popup.foreground_notice_pending() && !e.dialog_review.needs_read());
        }
    }

    #[test]
    fn release_replay_weekly_card_and_intro_keep_navigation_ownership() {
        use crate::probes::{WeeklyIntroFocus, WeeklyListFocus};
        use crate::scenarios::weekly::WkScreen;
        let word = |s: &str, x, y| crate::Word {
            text: s.into(), x, y, w: 0.05, h: 0.035, score: 0.99,
        };
        for focus in [WeeklyListFocus::AiCard, WeeklyListFocus::PlayersCard] {
            for count in [1, 3] {
                let mut obs = Observation::default();
                obs.probes.has_pixels = true;
                obs.probes.weekly_list_focus = focus;
                let mut words = vec![word("对阵AI", 0.37, 0.06), word("对阵玩家", 0.57, 0.06),
                    word("挑战活动", 0.42, 0.24), word("返回", 0.08, 0.92)];
                for x in [0.47, 0.17, 0.77].into_iter().take(count) {
                    words.push(word("继续", x, 0.78));
                }
                obs.replace_words(words);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                assert!(!obs.popup_buttons.is_empty());
                obs.popup_buttons[0].luma = 255;
                obs.popup_buttons[0].accent = 0.9;
                let mut e = BotEngine::new(AppConfig::default());
                for s in crate::scenarios::all_scenarios() { e.register(s); }
                assert!(e.set_active("intlweekly"));
                let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
                assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                if focus == WeeklyListFocus::PlayersCard { assert!(!e.tick(&obs).is_confirm()); }
                obs.replace_words(vec![word("进入", 0.23, 0.68), word("详情", 0.23, 0.80)]);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                obs.probes.weekly_list_focus = WeeklyListFocus::Unknown;
                for f in [WeeklyIntroFocus::Detail, WeeklyIntroFocus::Enter] {
                    obs.probes.weekly_intro_focus = f;
                    let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                    assert_eq!(frame.scenario.weekly_page(), WkScreen::EventIntro);
                    assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                }
            }
        }
    }

    #[test]
    fn weekly_card_continue_is_not_a_dialog_in_league_or_ai_ladder() {
        use crate::probes::WeeklyListFocus;
        use crate::scenarios::weekly::WkScreen;

        let mut list = Observation::default();
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true, true, true, false];
        let word = |label: &str, x, y| crate::Word {
            text: label.into(), x, y, w: 0.045, h: 0.029, score: 1.0,
        };
        list.replace_words(vec![
            word("对阵AI", 0.37, 0.06),
            word("对阵玩家", 0.57, 0.06),
            word("巡回活动", 0.46, 0.26),
            word("继续", 0.472, 0.781),
            word("返回", 0.10, 0.90),
        ]);
        list.popup_buttons.push(PopupButton {
            label: "继续".into(), is_confirm: true, center_x: 0.494, center_y: 0.796,
            w: 0.045, h: 0.029, luma: 41, accent: 0.02,
        });
        for mode in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active(mode));
            let frame = FramePage::for_scenario(&list, Some(mode));
            assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
            for page in [PageKind::Unknown, PageKind::HasConfirm] {
                assert!(engine.review_dialog(&frame, page, true, Instant::now()).is_none(), "{mode}");
            }
            assert!(!engine.tick(&list).is_confirm(), "{mode}");
        }
    }

    #[test]
    fn league_reward_receipt_preempts_weekly_residual_but_not_unsafe_choices() {
        for mode in ["intl", "intlweekly", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let word = |text: &str, x, y, w, h| crate::Word {
                text: text.into(), x, y, w, h, score: 0.97,
            };
            let mut obs = Observation { words: vec![
                word("我的联赛奖励", 0.41, 0.21, 0.17, 0.05),
                word("奖励已发送至收件箱。", 0.42, 0.32, 0.16, 0.025),
                word("巡回活动", 0.10, 0.45, 0.10, 0.03),
                word("OK", 0.48, 0.914, 0.04, 0.032),
            ], ..Default::default() };
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
                w: 0.04, h: 0.032, luma: 240, accent: 0.0,
            });
            assert!(crate::scenarios::my_league::is_weekly_residual(&obs));
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs: &Observation, fresh, ms| {
                e.review_dialog(&FramePage::for_scenario(obs, Some(mode)),
                    PageKind::HasConfirm, fresh, now + Duration::from_millis(ms))
            };
            let mut extra = obs.clone();
            extra.probes.weekly_footer_unlabelled_button = true;
            assert_eq!(run(&mut e, &extra, true, 0), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            extra = obs.clone();
            extra.popup_buttons[0].luma = 50;
            assert_eq!(run(&mut e, &extra, true, 30), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert_eq!(run(&mut e, &obs, false, 60), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert!(run(&mut e, &obs, true, 220).unwrap().is_confirm());
            assert!(!run(&mut e, &obs, true, 440).unwrap().is_confirm());
            let mut words = obs.words.clone();
            words[0].text = "其他奖励".into();
            obs.replace_words(words);
            if mode == "intl" { assert_eq!(run(&mut e, &obs, true, 660), None); }
        }
    }

    #[test]
    fn release_replay_distinct_body_needs_two_reads_and_ignores_counters() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = campaign_samples().0;
        obs.words[0].text = "活动通知".into();
        obs.words[1].y = 0.57;
        for (ms, body, expected) in [(0,"完成挑战任务1",true),(220,"完成挑战任务2",false),
            (440,"完成挑战任务2",false),(660,"已领取活动奖励",false),(880,"已领取活动奖励",true)] {
            let mut words = obs.words.clone();
            words[1].text = body.into();
            obs.replace_words(words);
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.is_some_and(|a| a.is_confirm()), expected, "at {ms}");
        }
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
    }

    #[test]
    fn release_replay_late_title_does_not_reset_ok_cooldown() {
        let mut e = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (440, false), (2000, true), (8100, false)] {
            if ms == 220 { obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 }); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert!(e.queue_navigation_stalled());
    }

    #[test]
    fn release_replay_missing_heading_keeps_original_retry_budget() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (2000, true), (2220, false)] {
            if ms == 220 { obs.words.pop(); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
    }

    #[test]
    fn release_replay_two_untitled_receipts_require_distinct_verified_buttons() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut run = |y: f32, ms| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: y - 0.015, w: 0.06, h: 0.03, score: 0.95 });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: y,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(run(0.65, 0).is_confirm());
        assert!(!run(0.65, 220).is_confirm());
        assert!(!run(0.91, 440).is_confirm());
        assert!(run(0.91, 660).is_confirm());
        assert!(!run(0.91, 880).is_confirm());
        for i in 0..7 {
            let y = if i % 2 == 0 { 0.65 } else { 0.91 };
            assert!(!run(y, 1100 + i * 440).is_confirm());
            assert_eq!(run(y, 1320 + i * 440).is_confirm(), i < 6);
        }
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_ordinary_popup_survives_ocr_dropout_and_slow_black_transition() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.70 });
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let run = |engine: &mut BotEngine, o: &Observation, ms| {
            let frame = FramePage::for_scenario(o, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(!run(&mut engine, &obs, 0).is_confirm());
        assert!(run(&mut engine, &obs, 220).is_confirm());
        let mut missed = obs.clone();
        missed.popup_buttons.clear();
        assert!(!run(&mut engine, &missed, 440).is_confirm());
        assert!(!run(&mut engine, &obs, 660).is_confirm());
        engine.dialog_review.loading(now + Duration::from_secs(1));
        engine.dialog_review.loading(now + Duration::from_secs(6));
        assert!(!run(&mut engine, &obs, 13000).is_confirm());
        assert!(!engine.is_stopped());
        assert!(!run(&mut engine, &obs, 13220).is_confirm());
        assert!(run(&mut engine, &obs, 13440).is_confirm());
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
        assert_eq!(run(&mut engine, &obs, 20000), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_dialog_refresh_distinguishes_frozen_and_animated_frames() {
        for changed in [true, false] {
            let mut engine = BotEngine::new(AppConfig::default());
            engine.cfg.dry_run = false;
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active("intl"));
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let now = Instant::now();
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.last_ocr_frame = Some(1);
            assert!(engine.review_dialog(&frame, PageKind::HasConfirm, true, now).unwrap().is_confirm());
            if changed { engine.last_ocr_frame = Some(2); }
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(4));
            assert!(matches!(action, Some(BotAction::Wait(_))));
            assert_eq!(engine.take_capture_reopen_request(), !changed);
            if changed {
                for sec in [6, 7] {
                    engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(sec));
                    assert_eq!(engine.take_capture_reopen_request(), sec == 6);
                }
            }
            assert!(engine.wait_watch.force_read);
        }
    }

    #[test]
    fn release_replay_unread_sibling_on_first_frame_has_a_deadline() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.unlabelled_popup_button = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.8,
        });
        let now = Instant::now();
        let run = |e: &mut BotEngine, o: &Observation, ms, fresh| {
            e.review_dialog(&FramePage::for_scenario(o, Some("intl")), PageKind::HasConfirm,
                fresh, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(matches!(run(&mut engine, &obs, 0, false), BotAction::Wait(_)));
        assert!(engine.dialog_review.current.is_none());
        assert!(engine.dialog_review.decision_detail(&BotAction::Wait(220), &obs, true).contains("未识别选项"));
        assert!(matches!(run(&mut engine, &obs, 200, true), BotAction::Wait(_)));
        assert!(matches!(run(&mut engine, &obs, 4300, true), BotAction::Wait(_)));
        assert!(engine.take_capture_reopen_request());
        assert!(matches!(run(&mut engine, &obs, 6000, true), BotAction::Wait(_)));
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, &obs, 8300, true), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        let mut recovered = BotEngine::new(AppConfig::default());
        recovered.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        assert!(!run(&mut recovered, &obs, 0, true).is_confirm());
        obs.probes.unlabelled_popup_button = false;
        assert!(run(&mut recovered, &obs, 250, true).is_confirm());
    }

    #[test]
    fn ordinary_popup_reopens_once_then_stops_without_blind_input() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.cfg.dry_run = false;
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let frame = FramePage::for_scenario(&obs, Some("intl"));
        let run = |engine: &mut BotEngine, secs| {
            engine.review_dialog(&frame, PageKind::HasConfirm, secs == 0, now + Duration::from_secs(secs)).unwrap()
        };
        assert!(run(&mut engine, 0).is_confirm());
        assert!(!run(&mut engine, 4).is_confirm());
        assert!(engine.take_capture_reopen_request());
        assert!(!run(&mut engine, 6).is_confirm());
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, 8), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        assert!(!engine.queue_navigation_stalled());
    }
}
