use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CampaignPage {
    Reward,
    Track,
}

impl CampaignPage {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Reward => "活动中心奖励",
            Self::Track => "奖励进度页",
        }
    }
}

// The reward track can repaint every frame. Only the foreground item text
// on verified reward panels distinguishes otherwise identical receipts.
#[derive(Default)]
pub(super) struct CampaignEvidence {
    body: Option<String>,
    candidate: Option<String>,
    pub(super) presses: u8,
}

impl CampaignEvidence {
    pub(super) fn interrupt(&mut self) {
        self.candidate = None;
    }

    fn update(&mut self, body: Option<String>, cooling: bool) -> bool {
        let candidate = self.candidate.take();
        let Some(body) = body else { return false };
        let Some(previous) = &self.body else {
            // Late OCR supplies a baseline without creating another attempt.
            self.body = Some(body);
            return false;
        };
        if !crate::popup_brain::distinct_receipt(previous, &body) {
            return false;
        }
        if cooling && candidate.as_ref() != Some(&body) {
            self.candidate = Some(body);
            return false;
        }
        self.body = Some(body);
        true
    }
}

impl BotEngine {
    pub(in crate::engine) fn review_campaign(
        &mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard || !matches!(self.active_scenario_id(), Some("intl" | "intlladder")) {
            self.dialog_review.clear_campaign();
            return None;
        }
        if matches!(page, PageKind::DifficultyPage | PageKind::PurchaseDialog
            | PageKind::PaymentConfirmDialog | PageKind::MatchPause)
        {
            self.dialog_review.campaign_evidence.interrupt();
            if fresh && !obs.evidence_stale && !obs.mostly_black {
                self.dialog_review.clear_campaign();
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
        // A verified My League results table is independent destination
        // evidence, even when it remains HasConfirm and a weak corner hint
        // survives the preceding campaign. Hand it to the bounded footer
        // reviewer (which still vetoes stale frames, real loaders and modals).
        // Do not grant a new campaign budget on ambiguous or stale evidence.
        if kind.is_none()
            && self.active_scenario_id() == Some("intl")
            && crate::screen_predicates::verified_league_postmatch_next(obs)
        {
            self.dialog_review.campaign_evidence.interrupt();
            if fresh && super::unknown::safe_navigation_frame_with_verified_footer(obs, true) {
                self.dialog_review.clear_campaign();
            }
            return None;
        }
        // A verified receipt/track already has independent foreground and
        // button evidence. Weak corner decoration must not freeze it; a real
        // loading ring or unverified transition still interrupts the review.
        if !fresh || obs.evidence_stale || obs.mostly_black || obs.probes.loading_veto(kind.is_some()) {
            self.dialog_review.campaign_evidence.interrupt();
            return (kind.is_some() || self.dialog_review.campaign_kind.is_some()).then_some(wait);
        }
        let Some(kind) = kind else {
            self.dialog_review.campaign_evidence.interrupt();
            // Don't mistake dimmed background text for the next page if the
            // activity reward heading or reward footer is still visible.
            let previous = self.dialog_review.campaign_kind;
            let still_campaign = previous.is_some_and(|previous| match previous {
                CampaignPage::Reward => obs.contains_joined("活动中心奖励"),
                CampaignPage::Track => obs.contains_joined("奖励")
                    && crate::perception::find_local_label(&obs.words, "下一步", |w| {
                        (0.80..=0.98).contains(&crate::scenarios::cx(w))
                            && (0.87..=0.99).contains(&crate::scenarios::cy(w))
                    }).is_some(),
            });
            if still_campaign && previous == Some(CampaignPage::Reward)
                && obs.words.len() > 12
                && matches!(obs.popup_buttons.as_slice(), [ok] if ordinary(ok) && ok.label == "ok")
            {
                self.dialog_review.clear_campaign();
                return None;
            }
            if still_campaign && obs.popup_buttons.iter().any(ordinary)
                && !obs.contains_joined("活动中心奖励")
            {
                self.dialog_review.clear_campaign();
                return None;
            }
            if still_campaign {
                let kind = previous.expect("pending campaign page");
                if self.dialog_review.campaign_gate.last_press()
                    .is_some_and(|last| now.saturating_duration_since(last) >= Duration::from_secs(8))
                {
                    return Some(self.stop_dialog(&format!("{}未能重新核验，已停止继续按键", kind.label())));
                }
                return Some(wait);
            }
            if !matches!(page, PageKind::Unknown | PageKind::HasConfirm | PageKind::Black | PageKind::Watermark) {
                self.dialog_review.clear_campaign();
            }
            return None;
        };
        if !self.scenarios[self.active?].prepare_activity_reward() {
            self.dialog_review.campaign_evidence.interrupt();
            return None;
        }
        let body = if kind == CampaignPage::Reward {
            crate::popup_brain::receipt_text(obs, 0.365, 0.88)
        } else {
            None
        };
        let review = &mut self.dialog_review;
        if review.campaign_kind != Some(kind) {
            review.campaign_evidence.body = body;
            review.campaign_evidence.interrupt();
        } else {
            let cooling = review.campaign_gate.last_press()
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2));
            if review.campaign_evidence.update(body, cooling) {
                review.campaign_gate.clear();
            }
        }
        match review.campaign_gate.evaluate(kind as u64, fresh, now) {
            super::confirm_gate::GateDecision::Wait(_) => return Some(wait),
            super::confirm_gate::GateDecision::Exhausted => {
                self.dialog_review.recoverable_stop = !obs.contains_any(&["购买", "消耗", "付款", "取消", "删除"]);
                return Some(self.stop_dialog(&format!("{}三次确认后仍未离开，已停止按键", kind.label())));
            }
            super::confirm_gate::GateDecision::Confirm => {}
        }
        // Give the last submitted A the normal transition time. Only a
        // prospective ninth press can exhaust the chain, not its next frame.
        if review.campaign_evidence.presses >= 8 {
            review.campaign_gate.reject_last();
            return Some(self.stop_dialog("连续确认 8 次仍未离开奖励流程，已停止并保留诊断"));
        }
        review.campaign_evidence.presses += 1;
        let attempt = review.campaign_gate.attempts();
        self.dialog_review.current = None;
        self.dialog_review.campaign_kind = Some(kind);
        self.dialog_review.pending_confirm = Some(ReservedConfirm::Campaign);
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.diag_logs.push(format!("[赛后活动] {}已核验，按 A（第 {} 次）", kind.label(), attempt));
        Some(BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS))
    }
}
