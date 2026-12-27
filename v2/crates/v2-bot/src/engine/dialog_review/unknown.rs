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
    obs.probes.has_pixels && !obs.evidence_stale && !obs.mostly_black
        && obs.popup_buttons.is_empty()
        && !obs.probes.corner_loading_spinner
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
        let next = DialogReview::has_next_footer(obs);
        // Only extend navigation on the three shared tasks. A detector class
        // or an ambiguous caption (including "skip") is never sufficient.
        let shared = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let next = next || (shared && obs.probes.blue_advance_button
            && obs.words.iter().any(|w| (0.93..=1.).contains(&w.score)
                && crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim().to_ascii_lowercase().as_str(), "next" | "continue" | "繼續")));
        let full_time = crate::screen_predicates::is_full_time_header(obs);
        let tracking_full_time = full_time && self.dialog_review.unknown.is_some();
        if self.collection_guard || self.match_active || (!next && !tracking_full_time && self.match_brain.in_match_recently())
            || !obs.probes.has_pixels || !matches!(self.active_scenario_id()?, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud")
            || crate::match_brain::has_live_match_hud(obs) || (!next && !tracking_full_time && crate::match_brain::is_settlement_evidence(obs))
            || (!full_time && obs.probes.pitch_like) || obs.mostly_black
        { return None; }
        let safe = fresh && safe_navigation_frame(obs);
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
        let action = if !state.backed && state.confirms < 2 && age < Duration::from_secs(8)
            && next {
            state.confirms += 1;
            state.previous_press = state.last_press;
            self.dialog_review.pending_confirm = Some(ReservedConfirm::Unknown);
            BotAction::Confirm
        } else if !full_time && !state.backed && age >= Duration::from_secs(8) && back() {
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
