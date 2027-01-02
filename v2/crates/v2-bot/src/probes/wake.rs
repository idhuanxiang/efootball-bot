use super::*;
use super::bgra::*;


/// Cheap, wake-only look at a running match. This never authorizes input or
/// classifies a popup: a positive hint only asks OCR and YOLO for fresh evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MatchWakeCue {
    Replay,
    Dialog,
    Settlement,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MatchWakeProbe {
    pub ordinary_pitch: bool,
    pub cue: Option<MatchWakeCue>,
}

impl MatchWakeProbe {
    pub fn popup_hint(self) -> bool {
        self.cue.is_some()
    }
}

#[must_use]
pub(crate) fn probe_match_wake(frame: &Frame) -> MatchWakeProbe {
    let Some(v) = BgraView::from_frame(frame) else {
        return MatchWakeProbe::default();
    };
    let px = |x: usize, y: usize| v.px(v.w * x / 100, v.h * y / 100);
    let mut central_green = 0;
    let mut central_light = 0;
    let mut lower_greenish = 0;
    let mut central_total = 0;
    let mut lower_total = 0;
    // One coarse pass, bounded by a fixed grid at every resolution. Unlike the
    // full probes, it neither merges OCR lines nor scans scenario-specific ROIs.
    for y in (15..=95).step_by(5) {
        for x in (10..=90).step_by(5) {
            let (b, g, r) = px(x, y);
            if (15..=85).contains(&y) && (15..=85).contains(&x) {
                central_total += 1;
                central_green += usize::from(pitch_green((b, g, r)));
                central_light += usize::from(b > 180 && g > 180 && r > 180);
            }
            if y >= 60 {
                lower_total += 1;
                lower_greenish += usize::from(g >= 12 && g >= r && i32::from(g) - i32::from(b) >= 5);
            }
        }
    }
    let pitch_like = central_green * 10 >= central_total * 3
        || lower_greenish * 10 >= lower_total * 6;
    let mostly_light = central_light * 10 >= central_total * 6;
    let cue = if centered_panel_hint(&px) {
        // A dialog on top of a replay must never authorize a replay crop.
        Some(MatchWakeCue::Dialog)
    } else if replay_badge_hint(&px) {
        Some(MatchWakeCue::Replay)
    } else if !pitch_like && settlement_navigation_hint(&px) {
        Some(MatchWakeCue::Settlement)
    } else {
        None
    };
    MatchWakeProbe {
        ordinary_pitch: pitch_like && !mostly_light && cue.is_none(),
        cue,
    }
}

/// Full-time statistics layout: a bright left action tile above its dim
/// companion, and the dark scoreboard on the right. Wake only; the main
/// classifier still decides which page arrived and what (if anything) to press.
pub(super) fn settlement_navigation_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    let bright_tile = [7, 20, 29, 38].into_iter()
        .flat_map(|y| [5, 9, 18, 21].map(|x| px(x, y)))
        .filter(|&(b, g, r)| b.min(g).min(r) >= 178)
        .count();
    let dark_canvas = [32, 46, 61, 77].into_iter()
        .flat_map(|y| [30, 45, 61, 78, 94].map(|x| px(x, y)))
        .filter(|&(b, g, r)| b.max(g).max(r) <= 100)
        .count();
    let lower_tile = [52, 64, 77].into_iter()
        .flat_map(|y| [6, 10, 18].map(|x| px(x, y)))
        .filter(|&(b, g, r)| (23..=100).contains(&b.max(g).max(r)))
        .count();
    bright_tile >= 13 && dark_canvas >= 16 && lower_tile >= 6
}

pub(super) fn pitch_green((b, g, r): (u8, u8, u8)) -> bool {
    let g = u16::from(g);
    g > 60 && g * 4 > u16::from(r) * 5 && g * 4 > u16::from(b) * 5
}

/// Replay has a dark-blue title bar on the left and a rose outline on the
/// top-right control. Pair them to avoid waking on the ordinary scoreboard.
pub(super) fn replay_badge_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    let title_hits = [9, 10, 11]
        .into_iter()
        .flat_map(|y| [8, 10, 13, 19, 21, 24].map(|x| px(x, y)))
        .filter(|&(b, g, r)| (25..=90).contains(&b) && g < 35 && r < 35 && b >= g + 15)
        .count();
    if title_hits < 12 {
        return false;
    }
    (5..=12)
        .flat_map(|y| (86..=97).map(move |x| px(x, y)))
        .filter(|&(b, g, r)| r > 165 && b > 55 && g < 75 && r > b.saturating_add(35))
        .take(2)
        .count()
        == 2
}

/// Central light or dark panel over a different background. A uniform band
/// across three rows triggers a re-read even if most of the frame is grass.
/// Dark grass itself is excluded; neither geometry nor color chooses a button.
pub(super) fn centered_panel_hint(px: &impl Fn(usize, usize) -> (u8, u8, u8)) -> bool {
    fn dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u16 {
        u16::from(a.0.abs_diff(b.0)) + u16::from(a.1.abs_diff(b.1)) + u16::from(a.2.abs_diff(b.2))
    }
    let mut run = 0;
    for y in (23..=77).step_by(3) {
        let anchor = px(50, y);
        let center = [35, 40, 45, 55, 60, 65].map(|x| px(x, y));
        let [left_edge, left_inner, right_inner, right_edge] = [8, 15, 85, 92].map(|x| px(x, y));
        let (b, g, r) = anchor;
        let max = b.max(g).max(r);
        let min = b.min(g).min(r);
        let panel_tone = (min > 125 && max - min < 42)
            || (max < 120 && g <= b.saturating_add(12) && g <= r.saturating_add(12));
        let row = panel_tone
            && center.into_iter().filter(|&p| dist(p, anchor) <= 65).count() >= 5
            && dist(left_edge, anchor).max(dist(left_inner, anchor)) >= 90
            && dist(right_edge, anchor).max(dist(right_inner, anchor)) >= 90;
        run = if row { run + 1 } else { 0 };
        if run >= 3 {
            return true;
        }
    }
    false
}
