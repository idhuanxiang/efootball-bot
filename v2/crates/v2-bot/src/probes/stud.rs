use super::*;
use super::bgra::*;

pub(super) fn gp_signing_intent(text: &str) -> bool {
    let text = text.to_ascii_uppercase();
    !text.contains("金币") && !text.contains("续约") && !text.contains("解约")
        && text.split_once("GP").is_some_and(|(_, rest)| rest.contains("签下"))
}

/// Recover a missing single digit only in the free GP player dialog. Check
/// the full amount row before cropping so a suffix of a price cannot be used.
pub(crate) fn recover_free_gp_focus(
    frame: &Frame,
    words: &[Word],
    mut read: impl FnMut(&v2_vision::Bgra<'_>) -> Option<Word>,
) -> Option<bool> {
    use crate::match_numbers::Region;
    let in_row = |w: &Word| {
        (0.35..=0.65).contains(&(w.x + w.w * 0.5)) && (0.51..0.60).contains(&(w.y + w.h * 0.5))
    };

    if !words.iter().any(|w| w.text.contains("付款"))
        || words.iter().any(|w| w.text.contains("无法执行") || w.text.contains("物品不足")
            || w.text.contains("执行训练课") || w.text.contains("金币")) {
        return None;
    }
    let mut seen_amount = false;
    for word in words.iter().filter(|w| in_row(w)) {
        // Full-frame OCR can insert a space between the GP icon and the digit.
        let mut token = word.text.to_ascii_lowercase();
        token.retain(|c| !c.is_whitespace());
        match token.as_str() {
            "g" | "gp" => {}
            // A noisy full-frame read can only request the isolated digit check
            // below. Never normalize these tokens to a payable zero.
            "0" | "g0" | "gp0" | "o" | "go" | "₀" | "g₀" | "gp₀" | "g∩" | ")0"
                if !seen_amount => {
                seen_amount = true;
            }
            _ => return None,
        }
    }
    let region = free_gp_digit_region(frame)?;
    let digit = read(&region.crop_digit(frame)?)?;
    if digit.text.trim() != "0" || !(0.85..=1.0).contains(&digit.score) {
        return None;
    }
    // Recheck the intent and Cancel on this same frame. Never convert
    // an ambiguous or non-zero price to zero with a text substitution.
    // Only the title, intent and Cancel bands participate in the final check.
    // Never copy the player profile or balance into the local review.
    let mut augmented: Vec<_> = words.iter().filter(|w| {
        (0.25..=0.75).contains(&(w.x + w.w * 0.5))
            && (0.29..=0.72).contains(&(w.y + w.h * 0.5)) && !in_row(w)
    }).cloned().collect();
    for (region, is_body) in [
        (Region { x0: 0.426, x1: 0.574, y0: 0.426, y1: 0.464 }, true),
        (Region { x0: 0.475, x1: 0.525, y0: 0.625, y1: 0.672 }, false),
    ] {
        let matches_field = |raw: &str| {
            let text = crate::ocr_norm::normalize_text(raw);
            if is_body { gp_signing_intent(&text) } else { text == "取消" }
        };
        if words.iter().any(|w| (region.x0..=region.x1).contains(&(w.x + w.w * 0.5))
            && (region.y0..=region.y1).contains(&(w.y + w.h * 0.5))
            && matches_field(&w.text)) {
            continue;
        }
        let line = read(&region.crop_line(frame)?)?;
        if !(0.90..=1.0).contains(&line.score) || !matches_field(&line.text) {
            return None;
        }
        augmented.push(Word { x: region.x0, y: region.y0, w: region.x1 - region.x0,
            h: region.y1 - region.y0, ..line });
    }
    augmented.push(Word {
        x: region.x0,
        y: region.y0,
        w: region.x1 - region.x0,
        h: region.y1 - region.y0,
        ..digit
    });
    // A clipped heading is only recoverable after the GP icon, one-digit
    // geometry and the isolated 0 have all been validated on this frame.
    transaction_focus(frame, &augmented, true)
}

/// Require the GP icon and exactly one centered glyph before allowing a
/// full-frame amount read to authorize a zero. Paid amounts can be truncated
/// by OCR even when the final zero is recognized confidently.
pub(super) fn free_gp_digit_region(frame: &Frame) -> Option<crate::match_numbers::Region> {
    use crate::match_numbers::Region;
    let v = BgraView::from_frame(frame)?;
    // The GP icon precedes one centred character. With a wider price the
    // icon shifts left. Reject extra ink on either side, even if OCR missed it.
    let (x0, x1, y0, y1) = v.rect(0.36, 0.64, 0.53, 0.565);
    let selected = v.px(x0, (y0 + y1) / 2).2 < 120;
    let mut icon = 0;
    let mut icon_span = (x1, x0);
    let mut extent = None::<(usize, usize)>;
    for x in x0..x1 {
        let mut hits = 0;
        for y in y0..y1 {
            let (b, g, r) = v.px(x, y);
            if b > 125 && r < 100 && g < 110 && b.saturating_sub(g) > 70 {
                icon_span.0 = icon_span.0.min(x);
                icon_span.1 = icon_span.1.max(x);
                icon += 1;
            } else if (selected && r > 180 && g > 180 && b > 180)
                || (!selected && r < 110 && g < 110 && b < 110)
            {
                hits += 1;
            }
        }
        if hits >= 2 {
            extent = Some((extent.map_or(x, |(left, _)| left), x));
        }
    }
    let (left, right) = extent?;
    let width = (right + 1 - left) as f32 / v.w as f32;
    // Client clipping may remove either edge. Anchor the single glyph
    // to the GP icon, retaining the full-row extra-ink veto above.
    let icon_mid = (icon_span.0 + icon_span.1 + 1) as f32 / (2.0 * v.w as f32);
    let offset = icon_mid - 0.495;
    if icon < v.w * v.h / 10000 || offset.abs() > 0.005
        || !(0.012..=0.023).contains(&((icon_span.1.saturating_sub(icon_span.0) + 1) as f32 / v.w as f32))
        || left as f32 / (v.w as f32) - offset < 0.506
        || right as f32 / (v.w as f32) - offset > 0.523
        || !(0.004..=0.010).contains(&width)
    {
        return None;
    }
    let x0 = left as f32 / v.w as f32 - 0.002;
    // Small frames need enough padding around the glyph for the line recognizer.
    let region = if v.w < 1100 {
        Region { x0, x1: x0 + 0.024, y0: 0.526, y1: 0.568 }
    } else {
        Region { x0, x1: x0 + 0.021, y0: 0.531, y1: 0.565 }
    };
    Some(region)
}

/// Numeric stud transaction controls are not ordinary text buttons. Require
/// the exact 0GP / random-x1 transaction intent and a unique current fill,
/// never infer confirmation from a previous directional press.
pub(super) fn stud_transaction_focus(frame: &Frame, words: &[Word]) -> Option<bool> {
    transaction_focus(frame, words, false)
}

pub(super) fn transaction_focus(frame: &Frame, words: &[Word], isolated_zero: bool) -> Option<bool> {
    let band = |w: &Word, x0: f32, x1: f32, y0: f32, y1: f32| {
        let x = w.x + w.w * 0.5;
        let y = w.y + w.h * 0.5;
        (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
    };
    let text = |y0, y1| words.iter().filter(|w| band(w, 0.25, 0.75, y0, y1))
        .map(|w| crate::ocr_norm::normalize_text(&w.text)).collect::<String>();
    // Avoid any extra per-frame string allocations outside these two dialogs.
    if !words.iter().any(|w| band(w, 0.25, 0.75, 0.29, 0.41)
        && (w.text.contains("付款") || w.text.contains("训练") || w.text.contains("訓練"))) {
        return None;
    }
    let heading = text(0.29, 0.41);
    if !heading.contains("付款") && !heading.contains("执行训练课") { return None; }
    let body = text(0.41, 0.49).to_ascii_uppercase();
    let payment = (heading.contains("付款确认") || (isolated_zero && heading.contains("付款")))
        && gp_signing_intent(&body);
    if isolated_zero && !payment { return None; }
    if payment && free_gp_digit_region(frame).is_none() { return None; }
    let training = heading.contains("执行训练课") && body.contains("随机技巧代币")
        && !body.contains("选择技巧代币");
    if payment == training || heading.contains("无法执行动作") || body.contains("物品不足") {
        return None;
    }
    // Exactly one numeric label in the amount-button band. Any ambiguous or
    // paid amount stays blocked, including selected-skill x100.
    let mut amounts = words.iter().filter(|w| band(w, 0.35, 0.65, 0.51, 0.60)
        && w.text.chars().any(|c| c.is_numeric()));
    let amount = amounts.next()?;
    if amounts.next().is_some() { return None; }
    let label = crate::ocr_norm::normalize_text(&amount.text).to_ascii_lowercase();
    // Preserve the multiplication symbol here: normalize_text strips it.
    // Tiny reads the public random-token pictogram as 王. Accept that exact
    // icon prefix only with explicit ×1/x1, not arbitrary text or digits.
    let raw_amount: String = amount.text.chars().filter(|c| !c.is_whitespace())
        .map(crate::ocr_norm::normalize_char).collect();
    if !(payment && matches!(raw_amount.to_ascii_lowercase().as_str(), "0" | "g0" | "gp0")
        || training && (matches!(label.as_str(), "1" | "x1")
            || matches!(raw_amount.to_ascii_lowercase().as_str(), "王×1" | "王x1"))) { return None; }
    let mut cancels = words.iter().filter(|w| band(w, 0.42, 0.58, 0.60, 0.72)
        && crate::ocr_norm::normalize_text(&w.text) == "取消");
    let cancel = cancels.next()?;
    if cancels.next().is_some() { return None; }
    let gap = (cancel.y + cancel.h * 0.5) - (amount.y + amount.h * 0.5);
    if !(0.045..=0.18).contains(&gap) { return None; }
    let a = accent_share(frame, amount);
    let b = accent_share(frame, cancel);
    let al = band_luma(frame, amount);
    let bl = band_luma(frame, cancel);
    match (a >= 0.35 && b < 0.175 && bl >= 200,
           b >= 0.35 && a < 0.175 && al >= 200) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

// A fully displayed skill card has green sides and one white button with
// dark, centered ink. Only the training scenario may act on this cue.
pub(super) fn skill_result_panel(frame: &Frame, v: &BgraView<'_>, words: &[Word]) -> bool {
    if !words.iter().any(|w| (0.43..0.57).contains(&(w.x + w.w * 0.5))
        && ((w.h >= 0.03 && (0.52..0.62).contains(&(w.y + w.h * 0.5)))
            || w.text.trim().eq_ignore_ascii_case("OK"))) {
        return false;
    }
    if ![0.22, 0.77].iter().all(|x| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, v.h * 55 / 100);
        g > 75 && g > r && g.saturating_sub(b) > 40
    }) || crate::probes::bright_percent(frame, 0.36, 0.64, 0.785, 0.825) < 85 {
        return false;
    }
    let (x0, x1, y0, y1) = v.rect(0.47, 0.53, 0.78, 0.835);
    let mut left = x1;
    let mut right = x0;
    for x in x0..x1 {
        if (y0..y1).any(|y| {
            let (b,g,r) = v.px(x,y);
            b.max(g).max(r) < 105
        }) {
            left = left.min(x);
            right = x;
        }
    }
    (0.011..0.032).contains(&(right.saturating_sub(left) as f32 / v.w as f32))
        && ((left + right) as f32 / v.w as f32 - 1.0).abs() < 0.023
}

// A hollow O beside the stem and two arms of a K. Use relative positions
// within the ink bounds so window scale and a small crop offset do not matter.
pub(super) fn skill_ok_shape(v: &BgraView<'_>) -> bool {
    let (x0, x1, y0, y1) = v.rect(0.47, 0.53, 0.78, 0.835);
    let dark = |x, y| {
        let (b,g,r) = v.px(x,y);
        b.max(g).max(r) < 135
    };
    let (mut l, mut r, mut t, mut b) = (x1, x0, y1, y0);
    for y in y0..y1 {
        for x in x0..x1 {
            if dark(x,y) {
                l = l.min(x); r = r.max(x);
                t = t.min(y); b = b.max(y);
            }
        }
    }
    if r <= l || b <= t || !(0.014..0.029).contains(&((b-t+1) as f32 / v.h as f32))
        || !(1.30..1.95).contains(&((r-l+1) as f32 / (b-t+1) as f32)) { return false; }
    let ink = |x: usize, y: usize| dark(l + ((r-l)*x+50)/100, t + ((b-t)*y+50)/100);
    [(20,7),(20,92),(5,50),(38,50),(60,10),(60,90),(70,50),(90,8),(91,90)]
        .into_iter().all(|(x,y)| ink(x,y))
        && [(20,40),(20,60),(49,50),(94,50)].into_iter().all(|(x,y)| !ink(x,y))
}

/// 对一帧算出全部探针（引擎 `observe()` 每帧调用）。
///
/// 判定阈值（内容角 0.10、草地绿 0.30、暗场兜底 0.60、亮色页 0.60、
/// 蓝推进键 0.12）照搬 C# `ScreenProbe.cs`，**未在真机帧上标定**。
#[must_use]
pub(super) fn stud_sort_price_focused(frame: &Frame, words: &[Word]) -> bool {
    let norm = |w: &Word| crate::ocr_norm::normalize_text(&w.text);
    if !words.iter().any(|w| (0.51..0.90).contains(&(w.x+w.w*0.5))
        && (0.04..0.18).contains(&(w.y+w.h*0.5)) && norm(w) == "排序") {
        return false;
    }
    let mut prices = words.iter().filter(|w| (0.52..0.72).contains(&(w.x+w.w*0.5))
        && (0.30..0.55).contains(&(w.y+w.h*0.5)) && norm(w) == "价格");
    let Some(price) = prices.next() else { return false; };
    if prices.next().is_some() { return false; }
    let y = price.y + price.h*0.5;
    crate::probes::bright_percent(frame, 0.64, 0.89, f64::from((y-0.015).max(0.0)), f64::from((y+0.015).min(1.0))) >= 85
}

