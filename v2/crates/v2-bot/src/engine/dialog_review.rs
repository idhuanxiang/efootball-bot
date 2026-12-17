//! Verify ordinary foreground choices before a scenario can consume menu input.
//! Purchases, squad changes, match controls and scenario-owned dialogs stay local.
use super::*;
use crate::popup_brain::{PopupButton, FOCUSED_ACCENT_SHARE, FOCUSED_BUTTON_LUMA};

#[derive(Default)]
pub(super) struct DialogReview {
    current: Option<Notice>,
    track: Option<(Instant, u8)>,
}

struct Notice {
    label: String,
    title: Option<String>,
    center: (f32, f32),
    paired: bool,
    cancel: Option<PopupButton>,
    since: Instant,
    last_move: Option<Instant>,
    last_confirm: Option<Instant>,
    moves: u8,
    confirms: u8,
    conflict: Option<String>,
    refreshed: bool,
}

impl DialogReview {
    pub(super) fn needs_read(&self) -> bool {
        self.current.is_some() || self.track.is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
    }

    pub(super) fn invalidate_frame(&mut self) {
        if let Some(current) = &mut self.current {
            current.conflict = None;
        }
    }
}

fn protected(obs: &Observation) -> bool {
    obs.probes.pitch_like || obs.contains_any(&[
        "付款", "购买", "覆盖", "消耗", "兑换", "使用物品", "使用的物品", "删除",
        "退出比赛", "放弃", "换人", "合约", "重新开始", "使用GP", "重试",
    ]) || crate::match_brain::is_difficulty_choice(obs)
        || crate::match_brain::is_game_settings_dialog(obs)
        || crate::post_match::is_popup(obs) || crate::post_match::is_map(obs)
        || PopupBrain::is_replace_dialog(obs)
}

fn ordinary(b: &PopupButton) -> bool {
    b.is_confirm && matches!(b.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm" | "下一步")
        && (0.24..=0.76).contains(&b.center_x) && (0.38..=0.96).contains(&b.center_y)
}

fn title(obs: &Observation, button: &PopupButton) -> Option<String> {
    obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && (0.12..0.53).contains(&crate::scenarios::cy(w))
        && crate::scenarios::cy(w) + 0.05 < button.center_y && w.text.chars().count() >= 4)
        .max_by(|a, b| a.h.total_cmp(&b.h))
        .map(|w| crate::ocr_norm::normalize_text(&w.text))
}

impl BotEngine {
    // One crop per dialog. Old coordinates can locate a missing sibling but
    // only the current text and current pixel probes can authorize a move.
    pub(super) fn review_cancel(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
        let Some(prior) = self.dialog_review.current.as_mut() else { return };
        let [target] = obs.popup_buttons.as_slice() else { return };
        if prior.cancel.is_none() || !ordinary(target) || obs.evidence_stale || obs.mostly_black
            || prior.label != target.label || (prior.center.0 - target.center_x).abs() > 0.025
            || (prior.center.1 - target.center_y).abs() > 0.025 || protected(obs)
            || prior.title != title(obs, target) || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny
        { return; }
        let Some(c) = prior.cancel.take() else { return };
        let x = c.center_x - c.w * 0.5;
        let y = c.center_y - c.h * 0.5;
        if obs.words.iter().any(|w| (crate::scenarios::cx(w) - c.center_x).abs() < c.w * 0.5
            && (crate::scenarios::cy(w) - c.center_y).abs() < c.h * 0.5) { return; }
        let roi = crate::match_numbers::Region {
            x0: (x - 0.005).max(0.0), y0: (y - 0.005).max(0.0),
            x1: (x + c.w + 0.005).min(1.0), y1: (y + c.h + 0.005).min(1.0),
        };
        let Some(crop) = roi.crop_line(frame) else { return };
        let start = Instant::now();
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
                self.diag_logs.push("[弹窗复核] Small 已在当前画面补读取消键".into());
            }
        }
    }

    fn stop_dialog(&mut self, reason: &str) -> BotAction {
        self.failure_dump_requested = true;
        self.stopped = true;
        self.stop_note = Some(reason.to_owned());
        self.diag_logs.push(format!("[弹窗复核] {reason}"));
        BotAction::Nothing
    }

    pub(super) fn review_dialog(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        let obs = frame.obs;
        let active = self.active_scenario_id()?;
        if self.collection_guard || !matches!(active, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain") {
            return None;
        }
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if !matches!(page, PageKind::HasConfirm | PageKind::Unknown) {
            if fresh {
                self.dialog_review.current = None;
                if !matches!(page, PageKind::Black) { self.dialog_review.track = None; }
            }
            return None;
        }
        // Weekly also validates a pending receipt -> track transition itself.
        let shared = matches!(active, "intl" | "intlladder");
        if active != "intlweekly" && crate::post_match::verified_campaign_progress(obs) {
            if !fresh { return Some(wait); }
            if shared && !self.scenarios[self.active?].prepare_activity_reward() { return None; }
            self.dialog_review.current = None;
            self.match_brain.clear_sequence();
            self.popup.clear_regular_dialog();
            return Some(crate::post_match::advance_reward_track(
                &mut self.dialog_review.track, now, &mut self.diag_logs,
            ).unwrap_or_else(|reason| self.stop_dialog(reason)));
        }
        let receipt = shared && crate::post_match::verified_activity_center_reward(obs);
        if receipt {
            if !fresh { return Some(wait); }
            if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
            self.dialog_review.track = None;
        }
        if (!receipt && self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame.scenario)))
            || !obs.probes.has_pixels || protected(obs)
        {
            if fresh { self.dialog_review.current = None; }
            return None;
        }
        let buttons = &obs.popup_buttons;
        if let Some(prior) = &mut self.dialog_review.current {
            if fresh && buttons.is_empty() && !obs.words.is_empty() && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button {
                self.dialog_review.current = None;
                return None;
            }
            if now.saturating_duration_since(prior.since) >= Duration::from_secs(8) {
                return Some(self.stop_dialog("弹窗 8 秒内未确认推进，已停止继续按键"));
            }
            if !prior.refreshed && !self.cfg.dry_run && !self.match_active
                && now.saturating_duration_since(prior.since) >= Duration::from_secs(4)
            {
                prior.refreshed = true;
                self.progress.reopen_pending = true;
                self.wait_watch.force_read = true;
                self.diag_logs.push("[弹窗复核] 画面未推进，请求重建捕获并重新识别".into());
                return Some(wait);
            }
            if !fresh { return Some(wait); }
        }
        let (target, other) = match buttons.as_slice() {
            [only] if ordinary(only) => (only, None),
            [a, b] if ordinary(a) && b.label == "取消" => (a, Some(b)),
            [a, b] if ordinary(b) && a.label == "取消" => (b, Some(a)),
            _ => return self.dialog_review.current.is_some().then_some(wait),
        };
        if !fresh || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
            return Some(wait);
        }
        let heading = title(obs, target);
        if let Some(prior) = &mut self.dialog_review.current {
            // One missing option never converts a pair to a single confirmation.
            let changed = prior.label != target.label || prior.title != heading
                || (target.center_x - prior.center.0).abs() > 0.06
                || (target.center_y - prior.center.1).abs() > 0.06;
            if changed {
                let Some(new) = heading.as_ref().filter(|t| Some(*t) != prior.title.as_ref()) else {
                    return Some(wait);
                };
                if prior.paired && other.is_none() && (target.center_x - prior.center.0).abs() < 0.06
                    && (target.center_y - prior.center.1).abs() < 0.06 { return Some(wait); }
                if prior.conflict.as_ref() != Some(new) {
                    prior.conflict = Some(new.clone());
                    return Some(wait);
                }
                self.dialog_review.current = None;
            } else {
                prior.conflict = None;
                if prior.paired && other.is_none() { return Some(wait); }
            }
        }
        let prior = self.dialog_review.current.get_or_insert_with(|| Notice {
            label: target.label.clone(), title: heading, center: (target.center_x, target.center_y),
            paired: other.is_some(), cancel: other.cloned(), since: now, last_move: None, last_confirm: None,
            moves: 0, confirms: 0, conflict: None, refreshed: false,
        });
        if !prior.paired && other.is_some() { prior.cancel = other.cloned(); prior.paired = true; }
        if prior.last_confirm.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2))
            || prior.confirms >= 3 { return Some(wait); }
        let action = if let Some(other) = other {
            PopupBrain::decide_verified_pair(obs, &target.label, &other.label, 0)
        } else if target.luma >= FOCUSED_BUTTON_LUMA || target.accent >= FOCUSED_ACCENT_SHARE {
            BotAction::Confirm
        } else { wait.clone() };
        if action.is_confirm() {
            prior.confirms += 1;
            prior.last_confirm = Some(now);
            self.popup.clear_regular_dialog();
            self.match_brain.clear_sequence();
            self.diag_logs.push(format!("[弹窗复核] 确认项已高亮，按 A（第 {} 次）", prior.confirms));
            return Some(action.with_wait(VERIFIED_POPUP_RECHECK_MS));
        }
        if matches!(action.inner(), BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
            && prior.moves < 2 && prior.last_move.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(700))
        {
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
        assert!(engine.is_stopped() && engine.failure_dump_requested);
    }
}
