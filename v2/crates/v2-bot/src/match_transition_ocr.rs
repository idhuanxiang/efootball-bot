//! One narrow same-frame replay title reread, never for generic dialogs.
use v2_vision::{Bgra, Frame};

use crate::{
    match_brain::{
        has_live_match_hud, is_in_match_advance, is_replay_cutscene, is_skip_overlay, PageKind,
    },
    match_numbers::Region,
    ocr_norm::normalize_text,
    Observation, Word,
};

const TITLE: Region = Region {
    x0: 0.070,
    y0: 0.075,
    x1: 0.253,
    y1: 0.125,
};

pub(crate) fn recover_replay_title(
    frame: &Frame,
    obs: &Observation,
    page: PageKind,
    recognize: impl FnOnce(&Bgra<'_>) -> Option<Vec<Word>>,
) -> Option<Word> {
    // Caller already saw both replay badges and no central modal. Reuse no old
    // evidence, do not override a live HUD or any visible competing controls.
    if obs.words.is_empty()
        || obs.evidence_stale
        || obs.mostly_black
        || obs.probes.dialog_panel_on_black
        || !matches!(page, PageKind::InMatch | PageKind::Unknown)
        || has_live_match_hud(obs)
        || is_replay_cutscene(obs)
        || is_skip_overlay(obs)
        || is_in_match_advance(obs)
        || obs.detects.iter().any(|d| matches!(d.c, 1 | 2))
        || [
            "确定",
            "确认",
            "下一步",
            "继续",
            "跳过比赛",
            "重新开始",
            "放弃",
            "取消",
            "关闭",
            "返回",
            "离开",
            "退出",
            "稍后",
        ]
        .iter()
        .any(|text| obs.contains_joined(text))
    {
        return None;
    }
    let (crop, x, y) = TITLE.crop(frame)?;
    let mut candidates = recognize(&crop)?.into_iter().filter_map(|mut w| {
        if ![w.x, w.y, w.w, w.h].iter().all(|v| (0.0..=1.0).contains(v))
            || !w.score.is_finite()
            || w.w <= 0.0
            || w.h <= 0.0
            || w.x + w.w > 1.001
            || w.y + w.h > 1.001
        {
            return None;
        }
        let text = normalize_text(&w.text);
        if !matches!(
            text.as_str(),
            "今天的进球" | "比赛回放" | "进球回放" | "精彩回放" | "全场最佳"
        ) {
            return None;
        }
        w.x = (x as f32 + w.x * crop.w as f32) / frame.w as f32;
        w.y = (y as f32 + w.y * crop.h as f32) / frame.h as f32;
        w.w *= crop.w as f32 / frame.w as f32;
        w.h *= crop.h as f32 / frame.h as f32;
        w.text = text;
        Some(w)
    });
    let only = candidates.next()?;
    candidates.next().is_none().then_some(only)
}
