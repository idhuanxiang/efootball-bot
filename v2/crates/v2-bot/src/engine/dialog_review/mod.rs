//! Verify ordinary foreground choices before a scenario can consume menu input.
//! Purchases, squad changes, match controls and scenario-owned dialogs stay local.
use super::*;
use crate::popup_brain::PopupButton;


mod campaign;
mod league_debit;
mod notice;
mod return_retry;
mod submenu;
mod stud_exit;
mod unknown;
pub(super) use unknown::safe_navigation_frame_with_verified_footer;
#[cfg(test)]
mod tests;

pub(super) use self::notice::compact_heading;
pub(super) use self::stud_exit::{verified_stud_exit, StudExit};
use self::campaign::CampaignPage;
use self::league_debit::LeagueDebitReview;
use self::notice::Notice;
use self::submenu::SubmenuRecovery;
use self::unknown::UnknownPage;

pub(super) enum ReservedConfirm {
    Dialog,
    Campaign,
    RewardTrack,
    Unknown,
    LeagueDebit,
}

pub(in crate::engine) struct DialogReview {
    retry: Option<return_retry::Retry>,
    pub(in crate::engine::dialog_review) recoverable_stop: bool,
    pub(in crate::engine::dialog_review) current: Option<Notice>,
    pub(in crate::engine::dialog_review) submenu: SubmenuRecovery,
    pub(in crate::engine::dialog_review) unknown: Option<UnknownPage>,
    pub(in crate::engine::dialog_review) track: crate::post_match::RewardTrackGate,
    pub(in crate::engine::dialog_review) campaign_kind: Option<CampaignPage>,
    campaign_evidence: campaign::CampaignEvidence,
    pub(in crate::engine::dialog_review) campaign_gate: super::confirm_gate::ConfirmGate,
    pub(in crate::engine::dialog_review) pending_confirm: Option<ReservedConfirm>,
    pub(in crate::engine::dialog_review) inbox_pending: Option<Instant>,
    pub(in crate::engine::dialog_review) league_debit: Option<LeagueDebitReview>,
}

impl Default for DialogReview {
    fn default() -> Self {
        Self {
            recoverable_stop: false,
            retry: None,
            current: None,
            submenu: SubmenuRecovery::default(),
            unknown: None,
            track: crate::post_match::RewardTrackGate::default(),
            campaign_kind: None,
            campaign_evidence: Default::default(),
            campaign_gate: super::confirm_gate::ConfirmGate::new(3, Duration::from_secs(2), true),
            pending_confirm: None,
            inbox_pending: None,
            league_debit: None,
        }
    }
}

impl DialogReview {
    // The feedback package records this alongside actual pad submission and
    // the next observed frame. Do not copy arbitrary recognized text into it.
    pub(in crate::engine) fn decision_detail(&self, action: &BotAction, obs: &Observation, fresh: bool) -> &'static str {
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

    pub(in crate::engine) fn clear_pending_confirm(&mut self) {
        self.pending_confirm = None;
    }

    pub(in crate::engine) fn has_pending_confirm(&self) -> bool {
        self.pending_confirm.is_some()
    }

    pub(in crate::engine) fn commit_confirmation(&mut self) {
        self.pending_confirm = None;
    }

    // A cancelled or rejected A press must not consume a receipt, campaign, or unknown-page retry.
    // Keep the original deadline and the previous successful press time.
    pub(in crate::engine) fn reject_confirmation(&mut self) {
        match self.pending_confirm.take() {
            Some(ReservedConfirm::Campaign) => {
                self.campaign_gate.reject_last();
                self.campaign_evidence.presses = self.campaign_evidence.presses.saturating_sub(1);
            }
            Some(ReservedConfirm::RewardTrack) => {
                self.track.reject_last();
            }
            Some(ReservedConfirm::Unknown) => {
                if let Some(u) = &mut self.unknown {
                    if u.last_press.is_some() {
                        u.confirms = u.confirms.saturating_sub(1);
                        u.last_press = u.previous_press.take();
                    }
                }
            }
            None => {}
            Some(ReservedConfirm::Dialog) => {
                if let Some(n) = &mut self.current {
                    if n.last_confirm.is_some() {
                        n.confirms = n.confirms.saturating_sub(1);
                        n.chain_confirms = n.chain_confirms.saturating_sub(1);
                        n.last_confirm = n.previous_confirm.take();
                    }
                }
            }
            Some(ReservedConfirm::LeagueDebit) => {
                if let Some(review) = &mut self.league_debit {
                    review.reject_submitted();
                }
            }
        }
    }

    pub(in crate::engine) fn clear_unknown(&mut self) { self.unknown = None; }

    pub(in crate::engine) fn has_next_footer(obs: &Observation) -> bool {
        obs.probes.blue_advance_button && obs.words.iter().any(|w| {
            crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim(), "下一步" | "下一步A" | "下一步a" | "继续" | "完成")
        })
    }

    pub(in crate::engine) fn clear_campaign(&mut self) {
        self.campaign_kind = None;
        self.campaign_evidence = Default::default();
        self.campaign_gate.clear();
    }

    pub(in crate::engine) fn needs_read(&self) -> bool {
        if self.retry.is_some() { return true; }
        self.league_debit.is_some() || self.inbox_pending.is_some() || self.submenu.needs_read() || self.current.is_some() || self.track.pending_within(Duration::from_secs(3))
            || (self.campaign_kind.is_some() && self.campaign_gate.last_press().is_some_and(|at| at.elapsed() < Duration::from_secs(3)))
    }

    pub(in crate::engine) fn loading(&mut self, now: Instant) {
        self.unknown = None;
        self.invalidate_frame();
        if let Some(n) = &mut self.current {
            n.blackout.get_or_insert(now);
        }
    }

    pub(in crate::engine) fn pause_reset(&mut self) {
        let mut submenu = std::mem::take(&mut self.submenu);
        submenu.departure = None;
        let league_debit = self.league_debit.take();
        *self = Self { submenu, league_debit, ..Default::default() };
    }

    pub(in crate::engine) fn invalidate_frame(&mut self) {
        self.submenu.departure = None;
        self.campaign_evidence.interrupt();
        if let Some(current) = &mut self.current {
            current.conflict = None;
            current.missing = false;
            current.weak_read = false;
            current.last_pixels = None;
        }
    }
}

/// Verified post-purchase league item-use receipt ("使用物品" + "下场开始..." / "获得..." + single centered OK).
/// Strictly rejects any debit prompt, cancel option, or sensitive wording.
pub(in crate::engine) fn is_league_item_use_receipt(obs: &Observation) -> bool {
    if !obs.probes.has_pixels
        || obs.evidence_stale
        || obs.mostly_black
        || obs.probes.unlabelled_popup_button
        || super::menu_labels::spend_prompt(&obs.words)
        || obs.contains_joined("取消")
        || obs.contains_joined("消耗")
        || super::popup_safety::sensitive_reason(obs).is_some()
        || super::popup_safety::has_sensitive_english(obs).is_some()
    {
        return false;
    }
    let has_header = obs.words.iter().any(|w| {
        (0.35..=0.65).contains(&crate::scenarios::cx(w))
            && (0.25..=0.46).contains(&crate::scenarios::cy(w))
            && w.text.trim() == "使用物品"
    });
    let has_body = obs.words.iter().any(|w| {
        let t = crate::ocr_norm::normalize_text(&w.text);
        t.contains("下场开始")
            || (t.contains("获得") && (t.contains("经验值") || t.contains("状态") || t.contains("教练")))
    });
    let has_ok = matches!(
        obs.popup_buttons.as_slice(),
        [ok] if ok.is_confirm
            && ok.label == "ok"
            && (0.40..=0.60).contains(&ok.center_x)
            && (0.50..=0.72).contains(&ok.center_y)
            && (ok.luma >= 120 || ok.accent >= 0.35)
    );
    has_header && has_body && has_ok
}

pub(in crate::engine) fn protected(obs: &Observation) -> bool {
    obs.probes.pitch_like || obs.contains_any(&[
        "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "兑换", "使用的物品", "删除",
        "退出比赛", "换人", "合约", "重新开始", "使用GP", "重试",
        "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛",
    ]) || (obs.contains_joined("使用物品") && !is_league_item_use_receipt(obs))
        || (obs.contains_joined("放弃") && !super::popup_safety::is_previous_match_abandoned_notice(obs))
        || super::popup_safety::has_sensitive_english(obs).is_some()
        || crate::match_brain::is_difficulty_choice(obs)
        || crate::match_brain::is_game_settings_dialog(obs)
        || crate::post_match::is_popup(obs) || crate::post_match::is_map(obs)
        || PopupBrain::is_replace_dialog(obs)
}

pub(in crate::engine) fn ordinary(b: &PopupButton) -> bool {
    b.is_confirm && matches!(b.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm" | "下一步" | "继续" | "完成" | "next")
        && (0.24..=0.76).contains(&b.center_x) && (0.38..=0.96).contains(&b.center_y)
}

pub(in crate::engine) fn label_score(obs: &Observation, button: &PopupButton) -> Option<f32> {
    obs.words.iter().find(|w| {
        (crate::scenarios::cx(w) - button.center_x).abs() < 0.012
            && (crate::scenarios::cy(w) - button.center_y).abs() < 0.012
    }).map(|w| w.score)
}

pub(in crate::engine) fn title(obs: &Observation, button: &PopupButton) -> Option<String> {
    obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && (0.12..0.53).contains(&crate::scenarios::cy(w))
        && crate::scenarios::cy(w) + 0.05 < button.center_y && w.text.chars().count() >= 4)
        .max_by(|a, b| a.h.total_cmp(&b.h))
        .map(|w| crate::ocr_norm::normalize_text(&w.text))
}

impl BotEngine {
    pub fn queue_navigation_stalled(&self) -> bool {
        self.session.stopped
            && !self.session.task_completed
            && !self.match_active()
            && self.dialog_review.recoverable_stop
    }

    pub(in crate::engine) fn clear_recoverable_navigation_stop(&mut self) {
        self.dialog_review.recoverable_stop = false;
    }

    /// Mark a stop as eligible for bounded queue navigation recovery only when
    /// fresh, non-sensitive, non-match evidence confirms a stuck menu screen.
    pub(in crate::engine) fn mark_recoverable_navigation_stop(&mut self, obs: &Observation) {
        self.dialog_review.recoverable_stop = !self.match_active()
            && !self.collection_guard
            && unknown::safe_navigation_frame(obs);
    }

    pub(in crate::engine) fn stop_dialog(&mut self, reason: &str) -> BotAction {
        if let Some(n) = &self.dialog_review.current {
            self.diag_logs.push(format!(
                "[弹窗诊断] 目标={} 双按钮={} 移焦={} 确认={} 累计确认={} 黑屏={}ms 已请求重建={} 最后状态={}",
                n.label, n.paired, n.moves, n.confirms, n.chain_confirms, n.loading.as_millis(), n.reopened,
                if n.conflict.is_some() { "弹窗变化待复核" } else if n.missing { "按钮消失待复核" }
                else if n.weak_read { "按钮文字置信度偏低" } else if n.confirms > 0 { "按键后未确认推进" }
                else { "等待焦点" }));
        } else if let Some(u) = &self.dialog_review.unknown {
            self.diag_logs.push(format!("[导航诊断] 未知页确认={} 切页={} 已返回={} 已刷新={} 已请求重建={}",
                u.confirms, u.page_transitions, u.backed, u.refreshed, u.reopened));
        }
        self.stop_for_fault(reason.to_owned());
        self.diag_logs.push(format!("[弹窗复核] {reason}"));
        BotAction::Nothing
    }
}
