use super::*;
use crate::ocr_norm::normalize_text;
use crate::scenarios::{cx, cy};

const LOAN: &str = "有新的租借球员可供签下";

pub(super) struct Retry {
    heading: String,
    content: Vec<String>,
    eligible: bool,
    backs: u8,
    confirmed: Option<Instant>,
}

fn content(obs: &Observation) -> Vec<String> {
    obs.words
        .iter()
        .filter(|w| (0.20..=0.80).contains(&cx(w)) && (0.14..=0.90).contains(&cy(w)))
        .map(|w| normalize_text(&w.text))
        .collect()
}

fn heading(obs: &Observation) -> Option<String> {
    obs.words
        .iter()
        .filter(|w| {
            (0.32..=0.68).contains(&cx(w))
                && (0.14..=0.60).contains(&cy(w))
                && w.score >= 0.80
                && w.text.chars().count() >= 4
        })
        .max_by(|a, b| a.h.total_cmp(&b.h))
        .map(|w| normalize_text(&w.text))
}

fn single_ok(obs: &Observation) -> bool {
    matches!(obs.popup_buttons.as_slice(), [b] if b.is_confirm && b.label == "ok"
        && (0.44..=0.56).contains(&b.center_x) && (0.46..=0.90).contains(&b.center_y)
        && b.luma >= 120 && b.accent >= 0.35 && label_score(obs, b).is_some_and(|s| s >= 0.80))
        && !obs.probes.unlabelled_popup_button
        && !obs.probes.weekly_footer_unlabelled_button
        && !obs.probes.loading_veto(true)
        && !obs.probes.pitch_like
        && !obs.yolo_timed_out
        && !obs.slow_frame_degraded
        && !obs.evidence_stale
        && !obs.mostly_black
}

// Ignore only the verified informational lines. Any extra text is still reviewed.
fn safe_notice(obs: &Observation, loan: bool) -> bool {
    if !single_ok(obs) {
        return false;
    }
    let mut review = obs.clone();
    let mut words = obs.words.clone();
    if loan {
        if !(0.73..=0.80).contains(&obs.popup_buttons[0].center_y) {
            return false;
        }
        let Some(i) = words.iter().position(|w| {
            (0.46..=0.54).contains(&cx(w))
                && (0.53..=0.60).contains(&cy(w))
                && w.score >= 0.90
                && normalize_text(&w.text) == LOAN
        }) else {
            return false;
        };
        words.remove(i);
        // Tiny sometimes reads the closing bracket as 别.
        let Some(i) = words.iter().position(|w| {
            (0.45..=0.55).contains(&cx(w))
                && (0.63..=0.70).contains(&cy(w))
                && w.score >= 0.85
                && matches!(
                    normalize_text(&w.text).as_str(),
                    "通过转至兑换积分租借球员签下租借球员"
                        | "通过转至兑换积分租借球员别签下租借球员"
                )
        }) else {
            return false;
        };
        words.remove(i);
    } else {
        // A bracketed menu path in a read-only instruction can itself trip the 兑换 guard.
        for w in &mut words {
            if w.score >= 0.85 && w.text.starts_with("通过转至[兑换积分]查看") {
                w.text = w.text.replacen("[兑换积分]", "菜单", 1);
            }
        }
    }
    review.replace_words(words);
    !protected(&review)
        && !popup_safety::navigation_spend_prompt(&review)
        && popup_safety::classify_generic_popup(&review) == popup_safety::PopupSafety::Safe
        && !review
            .words
            .iter()
            .any(|w| cy(w) < 0.91 && w.text.contains("返回"))
        && !review.words.iter().any(|w| {
            (0.15..=0.90).contains(&cy(w))
                && (0.18..=0.82).contains(&cx(w))
                && w.text.to_ascii_uppercase().contains("GP")
        })
        && ![
            "签下",
            "签约",
            "取消",
            "是否",
            "扣除",
            "不可撤销",
            "抽取",
            "金币",
            "兑换",
            "确认",
        ]
        .iter()
        .any(|s| review.contains_joined(s))
}

impl BotEngine {
    fn retry_context(&self) -> bool {
        matches!(
            self.active_scenario_id(),
            Some("intl" | "intlweekly" | "intlladder")
        ) && !self.match_active()
            && !self.collection_guard
    }

    pub(in crate::engine) fn note_popup_press(
        &mut self,
        obs: &Observation,
        action: &BotAction,
        now: Instant,
    ) {
        if !self.retry_context() || self.last_page != PageKind::HasConfirm {
            return;
        }
        let confirm = action.is_confirm()
            && self
                .last_decision_reason
                .as_ref()
                .is_some_and(|r| matches!(r.code, "loan_notice_ok" | "popup_back_retry_ok"));
        if !confirm && !action.is_back() {
            return;
        }
        let key = heading(obs).unwrap_or_default();
        let retry = self.dialog_review.retry.get_or_insert_with(|| Retry {
            heading: key.clone(),
            content: content(obs),
            eligible: !key.is_empty(),
            backs: 0,
            confirmed: None,
        });
        if confirm {
            retry.confirmed = Some(now);
        } else {
            retry.backs = retry.backs.saturating_add(1);
            retry.eligible &=
                key == retry.heading && content(obs) == retry.content && safe_notice(obs, false);
        }
    }

    pub(in crate::engine) fn observe_popup_departure(
        &mut self,
        obs: &Observation,
        page: PageKind,
        fresh: bool,
    ) {
        if self.dialog_review.retry.is_none()
            || !fresh
            || obs.evidence_stale
            || obs.mostly_black
            || obs.probes.loading_veto(true)
            || obs.yolo_timed_out
        {
            return;
        }
        if !self.retry_context()
            || (!matches!(
                page,
                PageKind::HasConfirm | PageKind::Unknown | PageKind::Black
            ) && obs.popup_buttons.is_empty()
                && !obs.probes.unlabelled_popup_button)
        {
            self.dialog_review.retry = None;
        }
    }

    pub(in crate::engine) fn review_return_retry(
        &mut self,
        obs: &Observation,
        page: PageKind,
        fresh: bool,
        now: Instant,
    ) -> Option<BotAction> {
        if page != PageKind::HasConfirm || !self.retry_context() {
            return None;
        }
        let loan = self.active_scenario_id() == Some("intl") && obs.contains_joined(LOAN);
        if !loan && self.dialog_review.retry.is_none() {
            return None;
        }
        if !fresh || obs.evidence_stale || obs.mostly_black {
            return Some(BotAction::Wait(200));
        }
        let key = heading(obs);
        if let Some(retry) = &mut self.dialog_review.retry {
            if key.as_ref().is_some_and(|k| k != &retry.heading)
                && single_ok(obs)
                && !obs.contains_joined(&retry.heading)
            {
                self.dialog_review.retry = None;
            } else if let Some(sent) = retry.confirmed {
                if now.saturating_duration_since(sent) >= Duration::from_secs(6) {
                    return Some(self.stop_dialog("单按钮通知确认后仍未关闭，已停止重复操作。"));
                }
                return Some(BotAction::Wait(350));
            } else {
                retry.eligible &= key.as_ref() == Some(&retry.heading)
                    && content(obs) == retry.content
                    && safe_notice(obs, false);
                if retry.backs < 2 {
                    return None;
                }
                if !retry.eligible {
                    return Some(
                        self.stop_dialog("弹窗连续返回无效，无法确认是安全的单按钮通知，已停止。"),
                    );
                }
                return Some(self.confirm_notice_once(
                    "popup_back_retry_ok",
                    "同一通知两次返回无效，已复核唯一高亮 OK，尝试一次确认。",
                ));
            }
        }
        if loan && key.as_deref() == Some(LOAN) && safe_notice(obs, true) {
            return Some(self.confirm_notice_once(
                "loan_notice_ok",
                "我的联赛租借球员上新通知，仅关闭唯一高亮 OK。",
            ));
        }
        None
    }

    fn confirm_notice_once(&mut self, code: &'static str, detail: &'static str) -> BotAction {
        self.dialog_review.current = None;
        self.popup.clear_regular_dialog();
        self.match_brain.clear_sequence();
        self.foreground_notice_confirm_this_tick = true;
        self.wait_watch.force_read = true;
        self.diagnostic_reason(code, detail);
        BotAction::Confirm.with_wait(800)
    }
}
