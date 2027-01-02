use super::*;

pub(super) const UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT: u8 = 6;

#[derive(Default)]
pub(super) struct UnknownPage {
    pub(super) since: Option<Instant>,
    pub(super) refreshed: bool,
    pub(super) confirms: u8,
    pub(super) last_press: Option<Instant>,
    pub(super) previous_press: Option<Instant>,
    pub(super) backed: bool,
    pub(super) reopened: bool,
    pub(super) page_sig: Vec<String>,
    pub(super) page_transitions: u8,
}


fn unknown_page_signature(obs: &Observation) -> Vec<String> {
    let mut tokens: Vec<String> = obs
        .words
        .iter()
        .filter(|w| w.score.is_finite() && w.score >= 0.85)
        .filter(|w| (0.08..=0.84).contains(&crate::scenarios::cy(w)))
        .filter_map(|w| {
            let norm: String = crate::ocr_norm::normalize_text(&w.text)
                .chars()
                .filter(|c| c.is_alphabetic())
                .flat_map(|c| c.to_lowercase())
                .collect();
            (norm.chars().count() >= 2).then_some(norm)
        })
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

fn unknown_page_changed(prev: &[String], cur: &[String]) -> bool {
    if prev.is_empty() || cur.is_empty() {
        return false;
    }
    let mut i = 0;
    let mut j = 0;
    let mut shared = 0usize;
    while i < prev.len() && j < cur.len() {
        match prev[i].cmp(&cur[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    shared * 100 < prev.len().min(cur.len()) * 35
}

// Use the same veto for pressing, granting a fresh page budget and declaring
// a timeout recoverable. A blocked page must never inherit a previous OK.
pub(super) fn safe_navigation_frame(obs: &Observation) -> bool {
    safe_navigation_frame_with_verified_footer(obs, false)
}

pub(in crate::engine) fn safe_navigation_frame_with_verified_footer(obs: &Observation, verified_footer: bool) -> bool {
    obs.probes.has_pixels && !obs.evidence_stale && !obs.mostly_black
        && obs.popup_buttons.is_empty()
        // The post-match experience screen contains bright decorative pixels
        // in the left spinner ROI, while its blue A footer is already visible.
        && !obs.probes.loading_veto(verified_footer)
        && !obs.probes.unlabelled_popup_button
        && !obs.probes.weekly_footer_unlabelled_button
        && !obs.probes.dialog_panel_on_black
        && !protected(obs)
        && super::popup_safety::sensitive_reason(obs).is_none()
        && !obs.contains_any(&[
            "跳过", "跳過", "扣除", "签下", "签约", "抽取", "是否", "花费", "取消",
            "确认", "确定", "退出", "结束比赛",
        ])
        && !obs.words.iter().any(|w| {
            w.text.split(|c: char| !c.is_ascii_alphanumeric()).any(|token| {
                ["skip", "cancel", "confirm"].iter().any(|word| token.eq_ignore_ascii_case(word))
            })
        })
}

impl BotEngine {
    pub(in crate::engine) fn review_unknown_menu(&mut self, obs: &Observation, fresh: bool, now: Instant) -> Option<BotAction> {
        let league_postmatch_footer = self.active_scenario_id() == Some("intl")
            && crate::screen_predicates::verified_league_postmatch_next(obs);
        let next = DialogReview::has_next_footer(obs) || league_postmatch_footer;
        // Only extend navigation on the three shared tasks. A detector class
        // or an ambiguous caption (including "skip") is never sufficient.
        let shared = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let next = next || (shared && obs.probes.blue_advance_button
            && obs.words.iter().any(|w| (0.93..=1.).contains(&w.score)
                && crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim().to_ascii_lowercase().as_str(), "next" | "continue" | "繼續")));
        if self.collection_guard || self.match_active || (!next && self.match_brain.in_match_recently())
            || !obs.probes.has_pixels || !matches!(self.active_scenario_id()?, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud")
            || (crate::match_brain::has_live_match_hud(obs) && !league_postmatch_footer) || (!next && crate::match_brain::is_settlement_evidence(obs))
            || (obs.probes.pitch_like && !league_postmatch_footer) || obs.mostly_black
        { return None; }
        // The exact MyLeague experience results layout is independently verified.
        // An experience purchase/item page, competing modal, stale frame, or
        // an unverified menu still uses the existing safety checks.
        let league_exp_footer = self.active_scenario_id() == Some("intl")
            && next && obs.probes.blue_advance_button
            && obs.words.iter().any(|w| {
                (0.05..=0.30).contains(&crate::scenarios::cy(w))
                    && crate::scenarios::cx(w) < 0.38
                    && matches!(crate::ocr_norm::normalize_text(&w.text).as_str(), "经验值" | "經驗值")
            })
            && obs.words.iter().any(|w| {
                crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                    && matches!(w.text.trim(), "下一步" | "下一步A" | "下一步a")
            })
            && !obs.words.iter().any(|w| {
                crate::scenarios::cx(w) < 0.28 && crate::scenarios::cy(w) > 0.84
                    && matches!(w.text.trim(), "返回" | "B返回" | "Back" | "back")
            });
        // Preserve the existing bounded footer retry for a signed-player
        // detail when training starts there; bypass only a weak brightness cue.
        let stud_training_footer = self.active_scenario_id() == Some("intlstudtrain")
            && next && obs.probes.blue_advance_button
            && (crate::scenarios::stud::verified_post_acquire_footer(obs)
                || {
                    // At 640x360 Small reads all three footer controls with
                    // >0.99 confidence but drops small body headings. This
                    // exception is navigation only, never a purchase receipt.
                    let footer = |label: &str, lo: f32, hi: f32| {
                        obs.words.iter().any(|w| w.score >= 0.93
                            && crate::scenarios::cy(w) > 0.86
                            && (lo..hi).contains(&crate::scenarios::cx(w))
                            && crate::ocr_norm::normalize_text(&w.text) == label)
                    };
                    crate::scenarios::stud::classify_stud(obs) == crate::scenarios::stud::StudScreen::PostAcquireDetail
                        && footer("球员动作",0.22,0.50)
                        && footer("切换显示",0.50,0.77)
                        && footer("下一步",0.78,0.99)
                        && !obs.probes.back_only_footer
                        && !footer("返回",0.0,0.22)
                        && !footer("B返回",0.0,0.22)
                        && !footer("Back",0.0,0.22)
                });
        let verified_footer = league_exp_footer || league_postmatch_footer || stud_training_footer;
        // The matchday table is surrounded by grass, so a resized frame
        // may trigger the pixel-only pitch heuristic. Clear only this
        // contradicted cue for the shared safety checks; all loading,
        // stale, modal, sensitive, and observed match guards stay intact.
        let checked_obs = (league_postmatch_footer && obs.probes.pitch_like).then(|| {
            let mut checked=obs.clone();
            checked.probes.pitch_like=false;
            checked
        });
        let safe = fresh && safe_navigation_frame_with_verified_footer(
            checked_obs.as_ref().unwrap_or(obs), verified_footer);
        let state = self.dialog_review.unknown.get_or_insert_with(Default::default);
        if safe && next {
            let cur_sig = unknown_page_signature(obs);
            if !cur_sig.is_empty() {
                if state.page_sig.is_empty() {
                    state.page_sig = cur_sig;
                } else if state.confirms > 0
                    && state.page_transitions < UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT
                    && unknown_page_changed(&state.page_sig, &cur_sig)
                {
                    state.page_transitions += 1;
                    let transitions = state.page_transitions;
                    *state = UnknownPage {
                        since: Some(now),
                        page_sig: cur_sig,
                        page_transitions: transitions,
                        ..Default::default()
                    };
                    self.diag_logs.push(format!(
                        "[导航] 未知页底栏确认后已切换到新画面（第 {} 页），重置本页推进预算",
                        transitions + 1
                    ));
                }
            }
        }
        let age = now.saturating_duration_since(*state.since.get_or_insert(now));
        if age >= Duration::from_secs(30) {
            self.dialog_review.recoverable_stop = safe && next && state.confirms > 0;
            return Some(self.stop_dialog("未知页面持续 30 秒未推进，已请求保存诊断信息"));
        }
        if safe && age >= Duration::from_secs(20) && !state.reopened && !self.cfg.dry_run {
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
        if !safe || verifying { return Some(wait); }
        let back = || obs.words.iter().any(|w| {
            let x = crate::scenarios::cx(w);
            crate::scenarios::cy(w) > 0.84 && x < 0.28 && (matches!(w.text.trim(), "返回" | "B返回")
                || (shared && obs.probes.back_only_footer && (0.93..=1.).contains(&w.score)
                    && w.text.trim().eq_ignore_ascii_case("back")))
        });
        // A late first trustworthy verified footer may arrive after the normal
        // eight-second retry window. Grant one initial press, never a new epoch.
        let action = if !state.backed && state.confirms < 2
            && (age < Duration::from_secs(8) || (verified_footer && state.confirms == 0))
            && next {
            state.confirms += 1;
            state.previous_press = state.last_press;
            self.dialog_review.pending_confirm = Some(ReservedConfirm::Unknown);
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

}
