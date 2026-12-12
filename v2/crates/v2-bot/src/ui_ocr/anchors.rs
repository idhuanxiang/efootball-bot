//! Narrow a known missing menu label using this frame only. Never extrapolate
//! beyond the first or last visible difficulty row or synthesize the label.
use super::{
    cy, difficulty_row, normalize_text, Observation, Region, UiOcrRequest, Word, DIFFICULTIES,
};

pub(super) fn line(obs: &Observation, request: UiOcrRequest) -> Option<(Region, &'static str)> {
    if request == UiOcrRequest::LeagueGo {
        return Some((
            Region {
                x0: 0.090,
                y0: 0.219,
                x1: 0.164,
                y1: 0.268,
            },
            "前往比赛",
        ));
    }
    let UiOcrRequest::Difficulty(target, centered) = request else {
        return None;
    };
    let rank = DIFFICULTIES.iter().position(|s| *s == target)?;
    let neighbour = |label: &str| {
        let mut found = obs
            .words
            .iter()
            .filter(|w| difficulty_row(w, centered) && normalize_text(&w.text) == label);
        let w = found.next()?;
        (found.next().is_none()
            && (0.90..=1.0).contains(&w.score)
            && (0.018..=0.06).contains(&w.h)
            && (0.015..=0.11).contains(&w.w))
        .then_some(w)
    };
    let upper = neighbour(DIFFICULTIES[rank.checked_sub(1)?])?;
    let lower = neighbour(DIFFICULTIES.get(rank + 1)?)?;
    let pitch = (cy(lower) - cy(upper)) * 0.5;
    let spacing = if centered {
        0.054..=0.08
    } else {
        0.088..=0.131
    };
    if !spacing.contains(&pitch) || (upper.x - lower.x).abs() > 0.014 {
        return None;
    }
    let y = cy(upper) + pitch;
    let x = (upper.x + lower.x) * 0.5;
    let half_height = ((upper.h + lower.h) * 0.30).min(pitch * 0.42);
    let width = if target.chars().count() == 2 {
        0.04
    } else {
        0.069
    };
    // Avoid a differently identified label in the interpolated row.
    if obs.words.iter().any(|w| {
        difficulty_row(w, centered)
            && (cy(w) - y).abs() < pitch * 0.4
            && (0.90..=1.0).contains(&w.score)
            && !w.text.trim().is_empty()
    }) {
        return None;
    }
    Some((
        Region {
            x0: x - 0.005,
            x1: x + width,
            y0: y - half_height,
            y1: y + half_height,
        },
        target,
    ))
}

/// Second model only for a weak or missing line. A confident contradictory
/// read vetoes the broader fallback. Scores must be finite probabilities.
pub(super) fn choose(
    first: Option<Word>,
    target: &str,
    review: impl FnOnce() -> Option<Word>,
) -> (Option<Word>, bool) {
    let valid = |w: &Word| (0.0..=1.0).contains(&w.score) && !w.text.trim().is_empty();
    let first = first.filter(valid);
    let is_target = |w: &Word| normalize_text(&w.text) == target;
    let conflicts = |w: &Word| {
        !is_target(w)
            && (w.score >= 0.85
                || (w.score >= 0.8 && DIFFICULTIES.contains(&normalize_text(&w.text).as_str())))
    };
    if first.as_ref().is_some_and(conflicts) {
        return (None, true);
    }
    if first
        .as_ref()
        .is_some_and(|w| w.score >= 0.94 && is_target(w))
    {
        return (first, false);
    }
    if let Some(other) = review().filter(valid) {
        if conflicts(&other) {
            return (None, true);
        }
        if is_target(&other) && other.score >= 0.85 {
            if let Some(w) = first
                .as_ref()
                .filter(|w| is_target(w) && w.score > other.score)
            {
                return (Some(w.clone()), false);
            }
            return (Some(other), false);
        }
        if !is_target(&other) && other.score >= 0.8 {
            return (None, true);
        }
    }
    (first.filter(|w| is_target(w) && w.score >= 0.85), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(text: &str, y: f32, score: f32) -> Word {
        Word {
            text: text.into(),
            x: 0.256,
            y,
            w: 0.034,
            h: 0.04,
            score,
        }
    }
    #[test]
    fn needs_unique_ordered_neighbours_and_clear_row() {
        let mut obs = Observation {
            words: vec![word("业余", 0.38, 0.99), word("职业", 0.514, 0.99)],
            ..Default::default()
        };
        let req = UiOcrRequest::Difficulty("标准", true);
        let (r, _) = line(&obs, req).unwrap();
        assert!(r.y0 > 0.42 && r.y1 < 0.51 && r.x1 - r.x0 < 0.05);
        obs.words.push(word("其他", 0.447, 0.98));
        assert!(line(&obs, req).is_none());
        obs.words.pop();
        obs.words.push(obs.words[0].clone());
        assert!(line(&obs, req).is_none());
        obs.words.pop();
        obs.words[0].score = 0.6;
        assert!(line(&obs, req).is_none());
        obs.words[0].score = 0.99;
        obs.words[1].y = 0.32;
        assert!(line(&obs, req).is_none());
        assert!(line(&obs, UiOcrRequest::Difficulty("新手", true)).is_none());
        assert!(line(&obs, UiOcrRequest::Difficulty("传奇", true)).is_none());
    }
    #[test]
    fn strong_reads_skip_review_conflicts_block_fallback() {
        let w = |t: &str, s: f32| Some(word(t, 0.43, s));
        assert!(choose(w("标准", 0.98), "标准", || panic!()).0.is_some());
        assert!(choose(w("职业", 0.97), "标准", || panic!()).1);
        assert!(choose(w("开启新赛季", 0.89), "前往比赛", || panic!()).1);
        assert!(choose(w("标准", 0.9), "标准", || w("职业", 0.87)).1);
        assert!(choose(None, "标准", || w("标准", 0.99)).0.is_some());
        assert!(choose(w("标准", f32::NAN), "标准", || None).0.is_none());
        assert!(choose(w("标准", 0.92), "标准", || None).0.is_some());
        assert!(choose(w("标准", 0.78), "标准", || None).0.is_none());
    }
}
