//! Verify ordinary foreground choices before a scenario can consume menu input.
//! Purchases, squad changes, match controls and scenario-owned dialogs stay local.
use super::*;
use crate::popup_brain::{PopupButton, FOCUSED_ACCENT_SHARE, FOCUSED_BUTTON_LUMA};

#[derive(Default)]
pub(super) struct DialogReview {
    current: Option<Notice>,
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

struct Notice {
    label: String,
    title: Option<String>,
    center: (f32, f32),
    paired: bool,
    cancel: Option<PopupButton>,
    since: Instant,
    blackout: Option<Instant>,
    loading: Duration,
    missing: bool,
    weak_read: bool,
    last_move: Option<Instant>,
    last_confirm: Option<Instant>,
    moves: u8,
    confirms: u8,
    conflict: Option<String>,
    refreshed: bool,
    reopened: bool,
    last_pixels: Option<u64>,
    still_since: Instant,
}

impl DialogReview {
    pub(super) fn needs_read(&self) -> bool {
        self.current.is_some() || self.track.is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
            || self.campaign.is_some_and(|(_, at, _)| at.elapsed() < Duration::from_secs(3))
    }

    pub(super) fn loading(&mut self, now: Instant) {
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

fn label_score(obs: &Observation, button: &PopupButton) -> Option<f32> {
    obs.words.iter().find(|w| {
        (crate::scenarios::cx(w) - button.center_x).abs() < 0.012
            && (crate::scenarios::cy(w) - button.center_y).abs() < 0.012
    }).map(|w| w.score)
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
        if let Some(n) = &self.dialog_review.current {
            self.diag_logs.push(format!(
                "[弹窗诊断] 目标={} 双按钮={} 移焦={} 确认={} 黑屏={}ms 已请求重建={} 等待焦点或页面变化",
                n.label, n.paired, n.moves, n.confirms, n.loading.as_millis(), n.reopened));
        }
        self.failure_dump_requested = true;
        self.stopped = true;
        self.stop_note = Some(reason.to_owned());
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
        if (!league_receipt && self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame.scenario)))
            || !obs.probes.has_pixels || protected(obs)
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
                return Some(self.stop_dialog("弹窗 8 秒内未确认推进，已停止继续按键"));
            }
            if fresh && prior.last_pixels != self.last_ocr_frame {
                prior.last_pixels = self.last_ocr_frame;
                prior.still_since = now;
            }
            if !prior.refreshed && !self.cfg.dry_run && !self.match_active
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
            [a, b] if ordinary(a) && b.label == "取消" => (a, Some(b)),
            [a, b] if ordinary(b) && a.label == "取消" => (b, Some(a)),
            _ => {
                self.dialog_review.invalidate_frame();
                return self.dialog_review.current.is_some().then_some(wait);
            }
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
                prior.weak_read = false;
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
            blackout: None, loading: Duration::ZERO, missing: false, weak_read: false,
            last_pixels: self.last_ocr_frame, still_since: now, reopened: false,
            moves: 0, confirms: 0, conflict: None, refreshed: false,
        });
        if !prior.paired && other.is_some() { prior.cancel = other.cloned(); prior.paired = true; }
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
            let confidence = score.map_or_else(|| "未知".into(), |s| format!("{:.0}%", s * 100.0));
            self.diag_logs.push(format!("[弹窗复核] 确认项已高亮，按 A（第 {} 次） 目标={} 置信度={confidence} 位置=({:.3},{:.3}) 亮度={} 高亮占比={:.2}",
                prior.confirms, target.label, target.center_x, target.center_y, target.luma, target.accent));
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
        assert!(engine.is_stopped() && engine.failure_dump_requested);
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
            assert!(engine.wait_watch.force_read);
        }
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
        assert!(engine.is_stopped() && engine.failure_dump_requested);
    }
}
