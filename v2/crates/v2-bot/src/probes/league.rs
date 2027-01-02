use super::*;
use super::bgra::*;
use super::weekly::*;

// ---------------------------------------------------------------------------
// 整帧探针（`ScreenProbe`，2px 步进）
// ---------------------------------------------------------------------------

/// 右上角内容占比：x0.80~1.00 / y0.06~0.18，任一通道 >40 即非黑。
pub(super) fn corner_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.80, 1.0, 0.06, 0.18);
    let mut samples = 0u32;
    let mut lit = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if b > 40 || g > 40 || r > 40 {
                lit += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        lit as f32 / samples as f32
    }
}

/// Central light and grass fractions share the exact same pixel grid.
pub(super) fn central_light_and_pitch_shares(v: &BgraView) -> (f32, f32) {
    let (xa, xb, ya, yb) = v.rect(0.15, 0.85, 0.15, 0.85);
    let mut samples = 0u32;
    let mut lit = 0u32;
    let mut green = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if b > 180 && g > 180 && r > 180 {
                lit += 1;
            }
            let (bf, gf, rf) = (f32::from(b), f32::from(g), f32::from(r));
            if gf > 60.0 && gf > rf * 1.25 && gf > bf * 1.25 {
                green += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        (0.0, 0.0)
    } else {
        (lit as f32 / samples as f32, green as f32 / samples as f32)
    }
}

/// 暗场兜底：下半屏（y 60%~95%，x 10%~90%）G≥R 且 G-B≥5 的占比。
pub(super) fn dark_pitch_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.10, 0.90, 0.60, 0.95);
    let mut samples = 0u32;
    let mut greenish = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if g >= r && i32::from(g) - i32::from(b) >= 5 {
                greenish += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        greenish as f32 / samples as f32
    }
}

/// 右下蓝推进键占比：x0.72~1.00 / y0.85~0.965，B>120 且 B>R×1.6、>G×1.4。
pub(super) fn blue_share(v: &BgraView) -> f32 {
    let (xa, xb, ya, yb) = v.rect(0.72, 1.0, 0.85, 0.965);
    let mut samples = 0u32;
    let mut blue = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            let (bf, gf, rf) = (f32::from(b), f32::from(g), f32::from(r));
            if bf > 120.0 && bf > rf * 1.6 && bf > gf * 1.4 {
                blue += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        blue as f32 / samples as f32
    }
}

pub(super) fn pre_match_roster_layout(v: &BgraView<'_>, words: &[Word]) -> bool {
    let mut rows = 0_u64;
    for w in words {
        let (x, y) = (w.x + w.w * 0.5, w.y + w.h * 0.5);
        let number = w.text.trim();
        if (0.02..0.09).contains(&x) && (0.18..0.69).contains(&y)
            && !number.is_empty() && number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit())
        {
            rows |= 1 << (y * 48.0) as u32;
        }
    }
    if rows.count_ones() < 5 {
        return false;
    }
    footer_tile_votes(v, [0.09, 0.13, 0.17], true) >= 6
        && footer_tile_votes(v, [0.405, 0.50, 0.58], false) >= 6
        && footer_tile_votes(v, [0.82, 0.91, 0.95], true) >= 6
}

pub(super) fn footer_tile_votes(v: &BgraView<'_>, xs: [f64; 3], blue: bool) -> usize {
    xs.into_iter().flat_map(|x| [0.915, 0.936, 0.951].map(|y| (x, y)))
        .filter(|&(x, y)| {
            let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
            if blue {
                b > 120 && f32::from(b) > f32::from(r) * 1.6 && f32::from(b) > f32::from(g) * 1.4
            } else {
                b.max(g).max(r) < 65
            }
        }).count()
}

pub(super) fn pre_match_stadium_layout(v: &BgraView<'_>) -> bool {
    footer_tile_votes(v, [0.255, 0.36, 0.46], false) >= 6
        && footer_tile_votes(v, [0.52, 0.60, 0.70], false) >= 6
        && footer_tile_votes(v, [0.82, 0.91, 0.95], true) >= 6
}

/// 「跳过比赛」横幅绿勾核验（C# `SkipBannerHasCheck`）：
/// 固定窗（x0.930~0.990 / y0.015~0.095）基准换算绿计数 ≥30，或
/// 「跳过比赛」词框右端自适应窗 ≥15。计数阈值照搬 C#，
/// **未在真机帧上标定**。无像素输入时调用方不调本函数。
#[must_use]
pub fn skip_banner_has_check(frame: &Frame, words: &[Word]) -> bool {
    if to_reference(
        count_green(frame, 0.930, 0.990, 0.015, 0.095),
        frame.w,
        frame.h,
    ) >= 30
    {
        return true;
    }
    let check_word = |w: &Word| -> bool {
        let t = crate::ocr_norm::normalize_text(&w.text);
        if !t.contains("跳过比赛") {
            return false;
        }
        let x0 = (w.x + w.w).clamp(0.0, 1.0);
        let x1 = (w.x + w.w + 0.16).clamp(0.0, 1.0);
        let y0 = (w.y - 0.04).clamp(0.0, 1.0);
        let y1 = (w.y + w.h + 0.06).clamp(0.0, 1.0);
        if x1 - x0 < 0.03 || y1 - y0 < 0.03 {
            return false;
        }
        to_reference(
            count_green(
                frame,
                f64::from(x0),
                f64::from(x1),
                f64::from(y0),
                f64::from(y1),
            ),
            frame.w,
            frame.h,
        ) >= 15
    };
    for w in words {
        if check_word(w) {
            return true;
        }
    }
    let merged = crate::perception::merge_line_words(words);
    for w in &merged {
        if check_word(w) {
            return true;
        }
    }
    false
}
use super::stud::*;

/// Find the next-season label in the top-left card, including an OCR split.
pub(crate) fn league_season_end_button(words: &[Word]) -> Option<(f32, f32)> {
    league_home_button(words, "下个赛季")
}

pub(crate) fn league_home_button(words: &[Word], label: &str) -> Option<(f32, f32)> {
    crate::perception::find_local_label(words, label, |w| {
        let x = w.x + w.w * 0.5;
        let y = w.y + w.h * 0.5;
        (0.06..0.26).contains(&x) && (0.18..0.32).contains(&y)
    }).map(|hit| (hit.right, hit.center_y))
}

pub(crate) fn go_focused(frame: &Frame, words: &[Word]) -> bool {
    BgraView::from_frame(frame).is_some_and(|v| {
        league_home_button_focused(&v, league_home_button(words, "前往比赛"))
    })
}

pub(super) fn league_home_button_focused(v: &BgraView<'_>, label: Option<(f32, f32)>) -> bool {
    let Some((text_right, y)) = label else {
        return false;
    };
    // Sample the flat fill to the right of the text, away from the white outline.
    if text_right > 0.181 {
        return false;
    }
    let mut white = 0;
    for dx in [0.021, 0.038, 0.055] {
        for dy in [-0.027, 0.0, 0.027] {
            let (b, g, r) = v.px(
                ((text_right + dx) as f64 * v.w as f64) as usize,
                ((y + dy) as f64 * v.h as f64) as usize,
            );
            let low = b.min(g).min(r);
            let high = b.max(g).max(r);
            white += usize::from(low >= 220 && high - low <= 24);
        }
    }
    white >= 8
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaguePurchaseFocus { Go, InfoIcon, Schedule, Points, Record, Info, Advice }

pub(super) fn league_purchase_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeaguePurchaseFocus> {
    use LeaguePurchaseFocus::*;
    // Coordinates are relative to the game client. Every labeled actionable
    // tile needs its own local OCR match, not just the surrounding page text.
    let label = |names: &[&str], center_x: f32, center_y: f32| {
        names.iter().any(|name| crate::perception::find_local_label(words, name, |w| {
            (w.x + w.w * 0.5 - center_x).abs() < 0.11
                && (w.y + w.h * 0.5 - center_y).abs() < 0.042
        }).is_some())
    };
    let go = league_home_button(words, "前往比赛");
    let schedule_label = label(&["赛程表"], 0.10, 0.385);
    let points_label = label(&["兑换积分"], 0.43, 0.385);
    let record_label = label(&["赛季纪录", "赛季记录"], 0.43, 0.57);
    let fill = |x: f64, y: f64| {
        let mut count = 0;
        for dx in [-0.009, 0.0, 0.009] {
            for dy in [-0.016, 0.0, 0.016] {
                let (b, g, r) = v.px(((x + dx) * v.w as f64) as usize, ((y + dy) * v.h as f64) as usize);
                let lo = r.min(g).min(b);
                count += usize::from(lo >= 210 && r.max(g).max(b) - lo <= 30);
            }
        }
        count >= 8
    };
    // Confirming the already-highlighted exchange card is independent of OCR
    // reading its title: its wide white fill is well inside the card, while
    // the neighbouring record card below is still dark. The two OCR anchors
    // tie that geometry to this specific league layout. Keep the original
    // directional decisions for every other focus.
    if go.is_some() && schedule_label && (points_label || record_label)
        && fill(0.61, 0.380) && fill(0.61, 0.442)
        && !fill(0.61, 0.600)
    {
        return Some(Points);
    }
    if go.is_none() || !schedule_label || !points_label {
        return None;
    }
    // The schedule card keeps its artwork when selected. Match its two
    // upright outline edges, allowing a small horizontal viewport offset.
    let fw = v.w as f64;
    let fh = v.h as f64;
    let edge = |x: usize, min: u8| {
        [0.43, 0.48, 0.54, 0.59].into_iter().filter(|&y| {
            let (b, g, r) = v.px(x, (y * fh) as usize);
            let lo = r.min(g).min(b);
            lo >= min && r.max(g).max(b) - lo <= 28
        }).count() >= 3
    };
    let schedule = ((0.026 * fw) as usize..=(0.049 * fw) as usize).any(|left| {
        edge(left, 42) && {
            let start = (left + (0.297 * fw) as usize).max((0.329 * fw) as usize);
            let end = (left + (0.309 * fw) as usize).min((0.350 * fw) as usize);
            (start..=end).any(|right| edge(right, 70))
        }
    });
    let candidates = [
        (Go, league_home_button_focused(v, league_home_button(words, "前往比赛"))),
        (InfoIcon, fill(0.321, 0.279)),
        (Schedule, schedule),
        (Points, fill(0.54, 0.421)),
        (Record, record_label && fill(0.54, 0.621)),
        (Info, label(&["赛事信息"], 0.11, 0.755) && fill(0.18, 0.796)),
        (Advice, label(&["建议"], 0.41, 0.755) && fill(0.54, 0.796)),
    ];
    let mut found = candidates.into_iter().filter_map(|(focus, selected)| selected.then_some(focus));
    match (found.next(), found.next()) {
        (Some(unique), None) => Some(unique),
        // Only absence of evidence permits this local fallback. Competing
        // original candidates must remain ambiguous.
        (None, None) if league_info_icon_fallback(v) => Some(InfoIcon),
        _ => None,
    }
}

/// Bounded local recheck for the tiny i tile: two white interior strips
/// bracketing its cyan glyph, at a consistent horizontal offset. Neither a
/// bright patch nor the cyan glyph by itself can establish focus.
pub(super) fn league_info_icon_fallback(v: &BgraView<'_>) -> bool {
    let white = |x: f64, y: f64| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
        let lo = b.min(g).min(r);
        lo >= 210 && b.max(g).max(r) - lo <= 30
    };
    [-0.0125, -0.00625, 0.0, 0.00625, 0.0125].into_iter().any(|dx| {
        let cx = 0.300 + dx;
        if ![0.207, 0.285].into_iter().all(|y| {
            [-0.022, -0.011, 0.0, 0.011, 0.022].into_iter().all(|x| white(cx + x, y))
        }) {
            return false;
        }
        let mut cyan = 0;
        for x in [-0.020, -0.015, -0.010, 0.0, 0.010, 0.015, 0.020] {
            for y in [0.225, 0.240, 0.255, 0.270] {
                let (b, g, r) = v.px(((cx + x) * v.w as f64) as usize, (y * v.h as f64) as usize);
                cyan += usize::from(b >= 140 && g >= 95 && b.saturating_sub(r) >= 70);
            }
        }
        cyan >= 5
    })
}

/// Recognize both tile labels and compare the white/gray card fills beneath
/// them. Sample relative to this frame's OCR geometry, never fixed pixels.
pub(super) fn league_points_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeaguePointsFocus> {
    let cy = |w: &Word| f64::from(w.y + w.h * 0.5);
    let cx = |w: &Word| f64::from(w.x + w.w * 0.5);
    if !words.iter().any(|w| cy(w) < 0.27 && w.text.contains("我的联赛积分")) {
        return None;
    }
    let tile = |label: &str| {
        let mut hits = words.iter().filter(|w| (0.27..=0.64).contains(&cy(w))
            && (0.08..=0.84).contains(&cx(w))
            && w.text.chars().filter(|c| !c.is_whitespace()).eq(label.chars()));
        let only = hits.next();
        hits.next().is_none().then_some(only)
    };
    // Always require the actual item label. If only the rental caption
    // dropped out, sample the opposite card in the standard two-card layout.
    let items = tile("我的联赛物品")??;
    let loan = tile("租借球员")?;
    let (lx, ly) = match loan {
        Some(w) => (cx(w), cy(w)),
        None if (0.43..=0.55).contains(&cx(items)) && (0.33..=0.52).contains(&cy(items)) => {
            (cx(items) - 0.31, cy(items))
        }
        None => return None,
    };
    if (ly - cy(items)).abs() > 0.052 || !(0.17..=0.49).contains(&(cx(items) - lx)) {
        return None;
    }
    let fill = |x0: f64, y0: f64| {
        let mut white = 0;
        let mut gray = 0;
        for dy in [0.105, 0.147, 0.189] {
            for dx in [-0.034, 0.0, 0.034] {
                let (x, y) = (x0 + dx, y0 + dy);
                let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
                let hi = b.max(g).max(r);
                let lo = b.min(g).min(r);
                white += usize::from(lo >= 205 && hi - lo <= 32);
                gray += usize::from(lo >= 19 && hi <= 118 && hi - lo <= 32);
            }
        }
        (white >= 8, gray >= 8)
    };
    let cards = (fill(lx, ly), fill(cx(items), cy(items)));
    // With a missing rental caption, also require both card bodies to
    // extend to the right of the label. A white button alone is insufficient.
    if loan.is_none() && cards != (fill(lx + 0.075, ly), fill(cx(items) + 0.075, cy(items))) {
        return None;
    }
    match cards {
        ((true, false), (false, true)) => Some(LeaguePointsFocus::Loan),
        ((false, true), (true, false)) => Some(LeaguePointsFocus::Items),
        _ => None,
    }
}

// The shared normalizer strips the multiplication sign. Preserve it only
// inside item titles; never infer a multiplier from a bare digit or price.
pub(super) fn item_label(text: &str) -> String {
    crate::ocr_norm::normalize_text(&text.replace('×', "x")).to_ascii_lowercase()
}

pub(super) fn exp_row(text: &str) -> Option<i32> {
    let normalized = item_label(text);
    let label = normalized.strip_prefix("exp").unwrap_or(&normalized);
    // Grouped OCR sometimes joins the five-match subtitle before or after the title.
    let label = label.strip_prefix("有效场数5场")
        .or_else(|| label.strip_suffix("有效场数5场"))
        .unwrap_or(label);
    match label.strip_prefix("经验值")? {
        "2x" | "x2" | "2倍" => Some(4),
        "3x" | "x3" | "3倍" => Some(5),
        "4x" | "x4" | "4倍" => Some(6),
        _ => None,
    }
}

pub(super) fn league_item_focus(v: &BgraView<'_>, words: &[Word]) -> Option<LeagueItemFocus> {
    let cy = |w: &Word| f64::from(w.y+w.h*0.5);
    if !words.iter().any(|w| cy(w)<0.25 && w.text.contains("我的联赛物品"))
        || words.iter().any(|w| w.text.contains("选择要使用的物品")
            || w.text.trim()=="使用物品" || w.text.contains("付款确认"))
    { return None; }
    let mut found = None;
    for line in crate::perception::grouped_lines(words) {
        let Some(anchor) = line.iter().copied().find(|w| {
            (0.18..=0.82).contains(&cy(w)) && (0.13..=0.48).contains(&w.x)
        }) else { continue; };
        let text: String = line.iter().filter(|w| w.x < 0.61)
            .map(|w| item_label(&w.text)).collect();
        // The green Exp. icon can be a separate OCR word on the same line.
        let variants = [
            ("状态普通",1), ("状态好",2), ("状态杰出",3),
            ("教练强化",13), ("教练加成",13),
        ];
        let Some(row) = exp_row(&text).or_else(|| variants.iter()
            .find(|(stem,_)| text.starts_with(stem)).map(|(_, row)| *row)) else { continue; };
        let mut whites = 0;
        for dx in [0.17,0.24,0.31] {
            for dy in [-0.018,0.012,0.035] {
                let (x,y)=(f64::from(anchor.x)+dx, cy(anchor)+dy);
                let (b,g,r)=v.px((x*v.w as f64) as usize,(y*v.h as f64) as usize);
                let lo=b.min(g).min(r);
                let hi=b.max(g).max(r);
                whites += usize::from(lo>=208 && hi-lo<=30);
            }
        }
        if whites >= 8 {
            if found.is_some() { return None; }
            let in_use = words.iter().any(|w| {
                (cy(w)-cy(anchor)).abs()<0.05 && w.text.contains("使用中")
            });
            found=Some(LeagueItemFocus{row,in_use});
        }
    }
    found
}

/// Read only the uniquely white store row when the full-frame OCR failed
/// to label the focus. Visibility of a multiplier elsewhere never confirms it.
pub(crate) fn recover_league_exp_focus(
    frame: &Frame,
    words: &[Word],
    mut read_line: impl FnMut(&v2_vision::Bgra<'_>, bool) -> Option<Word>,
) -> Option<(i32, Option<bool>)> {
    let v = BgraView::from_frame(frame)?;
    // Use the empty center of the row, not the variable artwork on the left.
    let sample = |y: usize| {
        let mut white = 0;
        for x in [0.42, 0.49, 0.56, 0.63, 0.70] {
            let (b, g, r) = v.px((x * v.w as f64) as usize, y);
            let lo = r.min(g).min(b);
            white += usize::from(lo >= 208 && r.max(g).max(b) - lo <= 30);
        }
        white >= 4
    };
    let start = (v.h as f64 * 0.14) as usize;
    let end = (v.h as f64 * 0.89) as usize;
    let mut bands = Vec::new();
    let mut y = start;
    while y < end {
        if !sample(y) {
            y += 1;
            continue;
        }
        let top = y;
        while y < end && sample(y) {
            y += 1;
        }
        let height = (y - top) as f64 / v.h as f64;
        if (0.105..=0.185).contains(&height) {
            bands.push((top, y));
        }
    }
    let &[(top, bottom)] = bands.as_slice() else { return None; };
    let height = (bottom - top) as f32;
    let h = v.h as f32;
    let title = crate::match_numbers::Region {
        x0: 0.215, x1: 0.395,
        y0: (top as f32 + height * 0.23) / h,
        y1: (top as f32 + height * 0.53) / h,
    };
    // Status rows precede the experience multipliers. A missed label at row 3
    // must not stop the entire experience search. Only exact status titles in
    // the uniquely highlighted band qualify, and only for direction movement.
    let navigation_row = |text: &str| {
        exp_row(text).or_else(|| match item_label(text).as_str() {
            "状态普通+" | "状态普通" => Some(1),
            "状态好+" | "状态好" => Some(2),
            "状态杰出" => Some(3),
            _ => None,
        })
    };
    let mut row = None;
    for w in words.iter().filter(|word| {
        (title.x0..title.x1).contains(&(word.x + word.w * 0.5))
            && (title.y0..title.y1).contains(&(word.y + word.h * 0.5))
    }) {
        if let Some(value) = navigation_row(&w.text) {
            if row.is_some_and(|previous| previous != value) { return None; }
            row = Some(value);
        }
    }
    let row = match row {
        Some(row) => row,
        None => {
            let (title, _, _) = title.crop(frame)?;
            let first = read_line(&title, false);
            let parsed = first.as_ref().and_then(|word| navigation_row(&word.text));
            if parsed.is_none() || first.as_ref().is_some_and(|w| w.score > 0.0 && w.score < 0.90) {
                // A second opinion can guide scrolling, never authorize a purchase
                // from a label missing in the primary read.
                if let Some(review) = read_line(&title, true) {
                    let reviewed = navigation_row(&review.text)?;
                    if parsed.is_some_and(|r| r != reviewed) { return None; }
                    if parsed.is_none() {
                        return (0.94..=1.0).contains(&review.score).then_some((reviewed, None));
                    }
                }
            }
            parsed?
        }
    };
    if (1..=3).contains(&row) { return Some((row, None)); }
    let status = crate::match_numbers::Region {
        x0: 0.735, x1: 0.84,
        y0: (top as f32 + height * 0.31) / h,
        y1: (top as f32 + height * 0.68) / h,
    };
    let is_price = |text: &str| {
        let text = crate::ocr_norm::normalize_text(text);
        text.chars().filter(|c| c.is_ascii_digit()).count() >= 3
            && text.chars().all(|c| c.is_ascii_digit() || matches!(c, 'M' | 'm'))
    };
    let mut active = false;
    let mut priced = false;
    for w in words.iter().filter(|word| {
        (0.70..0.86).contains(&(word.x + word.w * 0.5))
            && (status.y0..status.y1).contains(&(word.y + word.h * 0.5))
    }) {
        active |= w.text.contains("使用中");
        priced |= is_price(&w.text);
    }
    let in_use = if active {
        Some(true)
    } else if priced {
        Some(false)
    } else {
        status.crop(frame).and_then(|(crop, _, _)| read_line(&crop, false)).and_then(|word| {
            if word.text.contains("使用中") { Some(true) }
            else if is_price(&word.text) { Some(false) }
            else { None }
        })
    };
    Some((row, in_use))
}

pub(super) fn back_only_footer(v: &BgraView<'_>) -> bool {
    let blue = |start: usize| {
        let mut count = 0;
        for y in [921, 934, 946] {
            for x in 0..10 {
                let (b, g, r) = v.px(v.w * (start + 8 * x) / 1000, v.h * y / 1000);
                if b > 110 && b.saturating_sub(g.max(r)) > 55 { count += 1; }
            }
        }
        count
    };
    blue(125) >= 22 && blue(800) <= 3
}

// Only evaluate this inexpensive fixed layout for the exact receipt caption.
// It separates a bright foreground control from dim menu text: never infer a
// reward from a purple background or a white rectangle alone.
pub(super) fn activity_inbox_overlay(v: &BgraView<'_>, words: &[Word]) -> (bool, bool) {
    let at=|w: &Word, lo, hi| {
        (0.40..=0.60).contains(&(w.x+w.w*0.5)) && (lo..=hi).contains(&(w.y+w.h*0.5))
            && w.score.is_finite() && w.score>=0.70
    };
    if crate::perception::find_local_label(words,"活动奖励",|w|at(w,0.16,0.27)).is_none()
        || crate::perception::find_local_label(words,"奖励已发送至收件箱",|w|at(w,0.28,0.42)).is_none()
    { return (false,false); }

    let px=|x:f64,y:f64|v.px((x.clamp(0.0,0.999)*v.w as f64) as usize,(y.clamp(0.0,0.999)*v.h as f64) as usize);
    let white=|(b,g,r):(u8,u8,u8)| b.min(g).min(r)>=222 && b.max(g).max(r)-b.min(g).min(r)<=24;
    let dim=|(b,g,r):(u8,u8,u8)| b.max(g).max(r)<192;
    let purple=|(b,g,r):(u8,u8,u8)| b.saturating_sub(g)>=16 && r.saturating_sub(g)>=10 && b>=r;
    let mut button=0;
    for x in [0.37,0.41,0.59,0.63] {for y in [0.91,0.93,0.95] {
        button+=usize::from(white(px(x,y)));
    }}
    let mut sides=0;
    for x in [0.10,0.16,0.23,0.77,0.84,0.90] {for y in [0.91,0.93,0.95] {
        sides+=usize::from(dim(px(x,y)));
    }}
    let mut veil=0;
    for x in [0.18,0.30,0.70,0.82] {for y in [0.08,0.30,0.80] {
        veil+=usize::from(purple(px(x,y)));
    }}
    let white_text=|x0:f64,x1:f64,y0:f64,y1:f64| {
        let mut hits=0;
        for i in 0..32 { for j in 0..16 {
            hits+=usize::from(white(px(x0+(x1-x0)*(i as f64+0.5)/32.0,y0+(y1-y0)*(j as f64+0.5)/16.0)));
        }}
        hits>=16 // white text strokes in both independent OCR caption regions
    };
    let overlay=button>=11 && sides>=16 && veil>=7
        && white_text(0.43,0.57,0.20,0.26) && white_text(0.44,0.56,0.30,0.35);
    if !overlay {return (false,false);}
    let dim_points=words.iter().any(|w| {
        let (x,y)=(w.x+w.w*0.5,w.y+w.h*0.5);
        if crate::ocr_norm::normalize_text(&w.text)!="兑换积分"
            || !(0.36..=0.50).contains(&x) || !(0.35..=0.42).contains(&y)
        {return false;}
        let mut count=0;
        for i in 0..16 {for j in 0..8 {
            let sx=f64::from(w.x+w.w*(i as f32+0.5)/16.0);
            let sy=f64::from(w.y+w.h*(j as f32+0.5)/8.0);
            count+=usize::from(dim(px(sx,sy)));
        }}
        count>=116
    });
    (overlay,dim_points)
}

/// Keep the historical brightness check as a weak cue, and separately
/// verify the hollow white ring. A real 72×72 reference-pixel ring can exceed
/// the old 900-pixel ceiling, while ordinary text/decorations can meet it.
/// Neither cue authorizes input. Verified page routes may ignore only the weak cue.
pub(super) fn corner_loading_evidence(frame: &Frame, blue_advance: bool, back_only: bool) -> (bool, bool) {
    let Some(v) = BgraView::from_frame(frame) else { return (false, false); };
    let white_pixel = |x: usize, y: usize| {
        let (b,g,r) = v.px(x,y);
        let lo=b.min(g).min(r); let hi=b.max(g).max(r);
        lo >= 170 && hi-lo <= 35
    };
    let check_corner = |x0: f64, x1: f64| -> (bool, bool) {
        let (y0,y1)=(0.84,0.96);
        if median_luma(frame,x0,x1,y0,y1)>=45 { return (false,false); }
        let (xa,xb,ya,yb)=v.rect(x0,x1,y0,y1);
        let mut bright=0usize; let mut white=0usize;
        let (mut l,mut r,mut t,mut b)=(xb,xa,yb,ya);
        for y in ya..yb { for x in xa..xb {
            let (bb,g,rr)=v.px(x,y);
            let hi=bb.max(g).max(rr); let lo=bb.min(g).min(rr);
            bright+=usize::from(hi>=170);
            if lo>=170 && hi-lo<=35 { white+=1; l=l.min(x);r=r.max(x);t=t.min(y);b=b.max(y); }
        }}
        let hint=(15..=900).contains(&to_reference(bright,v.w as u32,v.h as u32));
        if white==0 || r<=l || b<=t || to_reference(white,v.w as u32,v.h as u32)<180 {return (hint,false);}
        let w=r-l+1; let h=b-t+1;
        let rw=w as f32*1280.0/v.w as f32; let rh=h as f32*720.0/v.h as f32;
        let density=white as f32/(w*h) as f32;
        if !(40.0..=92.0).contains(&rw) || !(40.0..=92.0).contains(&rh)
            || !(0.65..=1.55).contains(&(rw/rh)) || !(0.10..=0.45).contains(&density) {return (hint,false);}
        // A hollow ring has a near-empty center and distributed arc pixels.
        // Inspect only a plausible compact white bounding box, not the frame.
        let cx=(l+r) as f32*0.5; let cy=(t+b) as f32*0.5;
        let rx=w as f32*0.5; let ry=h as f32*0.5;
        let (mut arc,mut center,mut sectors)=(0usize,0usize,0u16);
        for y in t..=b { for x in l..=r {
            if !white_pixel(x,y) {continue;}
            let nx=(x as f32-cx)/rx;let ny=(y as f32-cy)/ry;let radius2=nx*nx+ny*ny;
            arc+=usize::from((0.2704..=1.5625).contains(&radius2));
            center+=usize::from(radius2<0.1764);
            let s=((ny.atan2(nx)*8.0/std::f32::consts::PI) as i32).rem_euclid(16);
            sectors|=1u16<<s;
        }}
        let verified=arc*100>=86*white && center*1000<=35*white && sectors.count_ones()>=8;
        (hint,verified)
    };
    let left=check_corner(0.02,0.12);let right=check_corner(0.88,0.98);
    ((!back_only && left.0)||(!blue_advance && right.0),left.1||right.1)
}

#[must_use]
pub fn corner_loading_spinner(frame: &Frame, blue_advance: bool, back_only: bool) -> bool {
    let (hint,verified)=corner_loading_evidence(frame,blue_advance,back_only);
    hint||verified
}

// Geometry/rebind verification is not authorization to press a button.
// Weak bright pixels are often normal decorations on a complete game canvas.
// Only the structurally verified ring may veto geometry or extend its wait;
// the engine retains the original weak cue and independent-page safety gate.
#[must_use]
pub fn verified_corner_loading_ring(frame: &Frame) -> bool {
    corner_loading_evidence(frame, false, false).1
}

// Keep the payment meaning even if OCR drops filler words or punctuation.
pub fn compute_screen_probes(frame: &Frame, words: &[Word]) -> ScreenProbes {
    let Some(v) = BgraView::from_frame(frame) else {
        return ScreenProbes::default();
    };
    let corner = corner_share(&v);
    let (light, pitch) = central_light_and_pitch_shares(&v);
    let dark = dark_pitch_share(&v);
    let blue = blue_share(&v);
    let challenge_hint = words.iter().any(|w| {
        let text = crate::ocr_norm::normalize_text(&w.text);
        text.contains("挑战") || text.contains("战清单") || text.contains("比赛次数上限")
    });
    let (top_off, client_h) = super::bgra::client_vertical_bounds(frame);
    let client_y_offset = (top_off / frame.h as f64) as f32;
    let client_y_scale = (client_h / frame.h as f64) as f32;
    let (stud_main_focus_x, stud_submenu_focus_x, stud_top_focus_verified, stud_submenu_focus_y, stud_focus_conflict) =
        super::stud_nav_focus::stud_nav_focus(frame, words);
    let stud_skill_panel = skill_result_panel(frame, &v, words);
    let (stud_player_actions_panel, stud_player_actions_first_focused) =
        stud_player_actions_probes(frame, words);
    let weekly_focus = weekly_list_focus(&v, frame);
    let (activity_inbox_overlay,activity_inbox_dim_points)=activity_inbox_overlay(&v,words);
    let blue_advance = blue >= 0.12;
    let stadium_footer_layout = blue_advance && pre_match_stadium_layout(&v);
    let back_only = back_only_footer(&v);
    let (loading_hint,loading_verified)=corner_loading_evidence(frame,blue_advance,back_only);
    let weekly_list_position = (weekly_focus == WeeklyListFocus::AiCard)
        .then(|| weekly_list_position(&v, frame)).flatten();
    let weekly_list_neighbor_art = weekly_list_position
        .and_then(|p| weekly_list_neighbor_art(&v, frame, p.column));
    ScreenProbes {
        has_pixels: true,
        ladder_skip_focus: ladder_skip_focus(frame, words),
        weekly_settings_focus: weekly_settings_focus(&v, words),
        weekly_dropdown_focus: weekly_dropdown_focus(&v, words),
        top_right_has_content: corner >= 0.10,
        pitch_like: pitch >= 0.30 || dark >= 0.60,
        mostly_light_page: light >= 0.60,
        blue_advance_button: blue_advance,
        pre_match_roster_layout: blue_advance && pre_match_roster_layout(&v, words),
        pre_match_stadium_layout: pitch >= 0.12 && stadium_footer_layout,
        pre_match_stadium_footer_layout: stadium_footer_layout,
        skip_banner_green: skip_banner_has_check(frame, words),
        dialog_panel_on_black: is_dialog_panel_on_black(frame),
        unlabelled_popup_button: false,
        weekly_footer_unlabelled_button: false,
        activity_inbox_overlay,
        activity_inbox_dim_points,
        back_only_footer: back_only,
        corner_loading_spinner: loading_hint||loading_verified,
        corner_loading_verified: loading_verified,
        cutscene_motion_mad: 0.0,
        pre_match_cutscene_motion: false,
        corner_content_share: corner,
        light_share: light,
        pitch_share: pitch,
        dark_pitch_share: dark,
        blue_share: blue,
        swap: compute_swap_probes(frame, words),
        weekly_card_green_checks: weekly_card_green_checks(frame),
        weekly_list_focus: weekly_focus,
        weekly_list_position,
        weekly_list_neighbor_art,
        weekly_list_card_edge: (weekly_focus == WeeklyListFocus::AiCard)
            .then(|| weekly_list_card_edge(&v, frame)).flatten(),
        weekly_main_reward_green_check: weekly_main_reward_green_check(frame),
        weekly_completed_challenge_checks: challenge_hint && weekly_completed_challenge_checks(frame),
        not_logged_in_focus: detect_not_logged_in_focus(frame),
        weekly_challenge_locks: weekly_challenge_locks(frame),
        weekly_challenge_checks: weekly_challenge_checks(frame),
        weekly_challenge_first_focused: challenge_hint && weekly_challenge_slot_focused(&v, false),
        weekly_challenge_second_focused: challenge_hint && weekly_challenge_slot_focused(&v, true),
        weekly_challenge_second_visible: challenge_hint && weekly_challenge_second_card_present(&v),
        weekly_challenge_third_visible: challenge_hint && weekly_challenge_third_card_present(&v),
        weekly_intro_focus: detect_weekly_intro_focus(frame, words),
        weekly_plan_badge: detect_weekly_plan_badge(frame, words),
        weekly_sidebar_focus: detect_weekly_sidebar_focus(frame, words),
        stud_skill_panel,
        stud_skill_ok_shape: stud_skill_panel && skill_ok_shape(&v),
        weekly_difficulty_focus: detect_weekly_difficulty_focus(&v, words),
        weekly_difficulty_layout: weekly_difficulty_header(words, "赛事等级") && weekly_difficulty_grid(&v),
        league_difficulty: detect_league_difficulty(&v, words),
        league_season_end_focused: league_home_button_focused(&v, league_season_end_button(words)),
        league_go_match_focused: league_home_button_focused(
            &v, league_home_button(words, "前往比赛"),
        ),
        league_points_focus: league_points_focus(&v, words),
        league_purchase_focus: league_purchase_focus(&v, words),
        league_debit_focus: crate::engine::menu_labels::league_debit_focus(frame, words),
        league_item_focus: league_item_focus(&v, words),
        league_item_reread_row: None,
        league_item_directional_row: None,
        stud_empty_skill_slot: stud_has_empty_skill_slot_pixels(frame),
        stud_transaction_focus: stud_transaction_focus(frame, words),
        stud_amount_review: None,
        stud_sort_price_focused: stud_sort_price_focused(frame, words),
        stud_player_actions_panel,
        stud_player_actions_first_focused,
        stud_filter_focus_y: stud_filter_focus_y(&v, words),
        stud_main_focus_x,
        stud_submenu_focus_x,
        stud_submenu_focus_y,
        stud_top_focus_verified,
        stud_focus_conflict,
        client_y_offset,
        client_y_scale,
        stud_training_uncompleted_selected: stud_is_uncompleted_training_selected(frame, words),
    }
}


/// Anchor the sampling band to the label so window chrome does not shift it.
fn ladder_skip_focus(frame: &Frame, words: &[Word]) -> Option<LadderSkipFocus> {
    use LadderSkipFocus::*;
    let skip = |w: &&Word| w.text.trim() == "跳过";
    let center = |w: &Word| (w.x + w.w * 0.5, w.y + w.h * 0.5);
    let dialog = |w: &&Word| {
        let (x,y) = center(w);
        (0.45..0.55).contains(&x) && (0.49..0.59).contains(&y) && skip(w)
    };
    if let Some(top) = words.iter().find(dialog) {
        let bottom = words.iter().find(|w| {
            let (x,y) = center(w);
            (0.45..0.55).contains(&x) && (0.60..0.72).contains(&y) && w.text.trim() == "取消"
        })?;
        return match (accent_share(frame, top), accent_share(frame, bottom)) {
            (a,b) if a > 0.40 && b < 0.10 => Some(Approve),
            (a,b) if b > 0.40 && a < 0.10 => Some(Cancel),
            _ => None,
        };
    }
    let label = words.iter().find(|w| {
        let (x,y) = center(w);
        (0.39..0.48).contains(&x) && (0.19..0.31).contains(&y) && skip(w)
    })?;
    let y = f64::from(center(label).1);
    let white = |x| median_luma(frame, x, x + 0.012, y - 0.022, y + 0.022) >= 210;
    match (white(0.205), white(0.278), white(0.475)) {
        (true,false,false) => Some(Match),
        (false,true,false) => Some(Info),
        (false,false,true) => Some(Skip),
        _ => None,
    }
}
