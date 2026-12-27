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

fn campaign_fingerprint(kind: CampaignPage, obs: &Observation) -> u64 {
    let mut tokens: Vec<String> = obs
        .words
        .iter()
        .filter(|w| w.score.is_finite() && w.score >= 0.85)
        .filter(|w| {
            let cx = crate::scenarios::cx(w);
            let cy = crate::scenarios::cy(w);
            (0.16..=0.84).contains(&cx) && (0.14..=0.82).contains(&cy)
        })
        .filter_map(|w| {
            let norm: String = crate::ocr_norm::normalize_text(&w.text)
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(|c| c.to_lowercase())
                .collect();
            if norm.is_empty()
                || matches!(
                    norm.as_str(),
                    "ok" | "next" | "continue" | "确定" | "确认" | "下一步" | "继续" | "活动中心奖励"
                )
            {
                return None;
            }
            Some(norm)
        })
        .collect();
    tokens.sort();
    tokens.dedup();
    // FNV-1a 64-bit hash over kind + sorted foreground tokens.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&mut h, &[kind as u8]);
    for tok in tokens {
        feed(&mut h, tok.as_bytes());
        feed(&mut h, &[0xff]);
    }
    h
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
        if !fresh || obs.evidence_stale || obs.mostly_black {
            return (kind.is_some() || self.dialog_review.campaign_kind.is_some()).then_some(wait);
        }
        let Some(kind) = kind else {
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
        if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
        let fp = campaign_fingerprint(kind, obs);
        match self.dialog_review.campaign_gate.evaluate(fp, fresh, now) {
            super::confirm_gate::GateDecision::Wait(_) => return Some(wait),
            super::confirm_gate::GateDecision::Exhausted => {
                self.dialog_review.recoverable_stop = !obs.contains_any(&["购买", "消耗", "付款", "取消", "删除"]);
                return Some(self.stop_dialog(&format!("{}三次确认后仍未离开，已停止按键", kind.label())));
            }
            super::confirm_gate::GateDecision::Confirm => {}
        }
        let attempt = self.dialog_review.campaign_gate.attempts();
        self.dialog_review.current = None;
        self.dialog_review.campaign_kind = Some(kind);
        self.dialog_review.pending_confirm = Some(ReservedConfirm::Campaign);
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.diag_logs.push(format!("[赛后活动] {}已核验，按 A（第 {} 次）", kind.label(), attempt));
        Some(BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS))
    }
}
