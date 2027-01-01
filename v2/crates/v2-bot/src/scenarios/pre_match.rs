//! Contextual pre-match evidence shared by pending difficulty transitions.

use super::{cx, cy, norm, word_contains, MenuScreen};
use crate::{BotAction, Observation};
use std::time::{Duration, Instant};

/// Remember only a fresh, independently verified loader for the exact pending submission.
pub(super) fn remember_difficulty_loading(obs: &Observation, deadline: Option<Instant>, anchor: &mut Option<Instant>) {
    if *anchor != deadline {
        *anchor = None;
    }
    if deadline.is_some() && !obs.evidence_stale && obs.probes.has_pixels
        && obs.probes.corner_loading_verified
    {
        *anchor = deadline;
    }
}

/// The original deadline remains the anchor: a missing ring cannot renew the grace.
pub(super) fn effective_difficulty_deadline(deadline: Instant, anchor: Option<Instant>) -> Instant {
    if anchor == Some(deadline) { deadline + Duration::from_secs(15) } else { deadline }
}

/// A confirmed transition can outlive the ordinary OCR timeout. Keep the
/// original deadline as the anchor even when loading and black frames alternate.
pub(super) fn difficulty_transition_wait(obs: &Observation, deadline: Instant) -> Option<BotAction> {
    if !obs.evidence_stale && !obs.mostly_black && !obs.probes.corner_loading_verified {
        return None;
    }
    Some(if deadline.elapsed() < Duration::from_secs(15) {
        BotAction::Wait(300)
    } else {
        BotAction::Nothing
    })
}

/// Layout is a fallback for ordinary pre-match navigation, not a popup decision.
pub(super) fn can_use_pre_match_layout(obs: &Observation, screen: MenuScreen) -> bool {
    matches!(screen, MenuScreen::Unknown | MenuScreen::HasConfirm)
        && !obs.evidence_stale
        && !obs.mostly_black
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && !crate::match_brain::has_live_match_hud(obs)
        && !crate::match_brain::has_ok_button(obs)
        && !obs.contains_any(&["取消", "关闭", "付款"])
}

/// Only used immediately after a confirmed difficulty. The original league
/// label/grass fallback remains available to that scenario; new callers may
/// use only the independently verified three-column footer and aligned titles.
pub(super) fn stadium_after_difficulty(
    obs: &Observation, screen: MenuScreen, allow_legacy: bool,
) -> bool {
    can_use_pre_match_layout(obs, screen)
        && obs.probes.has_pixels
        && obs.probes.blue_advance_button
        && !obs.probes.corner_loading_verified
        && !crate::match_brain::is_game_settings_dialog(obs)
        && !obs.contains_any(&["选择赛事等级", "比赛回放", "比赛数据", "本场最佳"])
        && {
            let settings = obs.words.iter().any(|w| cy(w) > 0.84 && (0.23..=0.50).contains(&cx(w))
                && word_contains(w, "设置"));
            let partial_next = obs.words.iter().any(|w| cy(w) > 0.84 && cx(w) >= 0.78
                && (norm(&w.text).starts_with('下') || norm(&w.text) == "步"));
            // When both small labels disappear, require the three aligned
            // team/team/venue rows as well as the complete footer layout.
            let mut title_rows = [false; 3];
            for w in &obs.words {
                if !(0.20..0.33).contains(&w.x) || w.w < 0.065
                    || w.text.chars().filter(|c| c.is_alphabetic()).count() < 4
                {
                    continue;
                }
                for (i, (top, bottom)) in [(0.065, 0.123), (0.135, 0.194), (0.207, 0.260)].into_iter().enumerate() {
                    title_rows[i] |= (top..bottom).contains(&cy(w));
                }
            }
            // Different camera angles may leave less than 12% green. Keep the
            // original grass probe unchanged; recover only this pending
            // difficulty transition from independent team/venue and footer
            // structure. The blue button alone cannot authorize confirmation.
            let venue_footer = obs.words.iter().any(|w| cy(w) > 0.84
                && (0.51..=0.75).contains(&cx(w)) && word_contains(w, "球场"));
            let aligned_titles = title_rows[0] && title_rows[1]
                && (title_rows[2] || venue_footer);
            let low_pitch_preview = obs.probes.pre_match_stadium_footer_layout
                && aligned_titles && (settings || partial_next || venue_footer)
                && obs.popup_buttons.is_empty()
                && !crate::engine::popup_safety::navigation_spend_prompt(obs)
                && crate::engine::popup_safety::sensitive_reason(obs).is_none()
                && !obs.contains_any(&["购买", "消耗", "签约"]);
            low_pitch_preview || (allow_legacy && ((settings && partial_next)
                || (obs.probes.pre_match_stadium_layout
                    && (settings || partial_next || title_rows.into_iter().all(|seen| seen)))))
        }
}

#[cfg(test)]
#[test]
fn navigation_recovers_difficulty_grace_only_for_its_verified_loading() {
    let first = Instant::now() - Duration::from_secs(16);
    let second = first + Duration::from_secs(1);
    let mut anchor = None;
    let mut o = Observation::default();
    o.probes.has_pixels = true;
    o.probes.corner_loading_spinner = true;
    remember_difficulty_loading(&o, Some(first), &mut anchor);
    assert_eq!(effective_difficulty_deadline(first, anchor), first);
    o.probes.corner_loading_verified = true;
    o.evidence_stale = true;
    remember_difficulty_loading(&o, Some(first), &mut anchor);
    assert_eq!(anchor, None);
    o.evidence_stale = false;
    remember_difficulty_loading(&o, Some(first), &mut anchor);
    assert_eq!(effective_difficulty_deadline(first, anchor), first + Duration::from_secs(15));
    assert!(Instant::now() > effective_difficulty_deadline(first, anchor));
    o.probes.corner_loading_verified = false;
    remember_difficulty_loading(&o, Some(first), &mut anchor);
    assert_eq!(anchor, Some(first));
    remember_difficulty_loading(&o, Some(second), &mut anchor);
    assert_eq!(effective_difficulty_deadline(second, anchor), second);
    assert_eq!(anchor, None);
}
