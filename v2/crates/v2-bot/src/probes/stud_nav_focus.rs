//! Workshop-only menu focus probe. No legacy navigation probe is changed.
//!
//! The bright outline must be supported by its four long edges and by OCR
//! page context. Coordinates are normalized and represent the actual focused
//! rectangle, not a guessed menu item or remembered controller position.

use super::bgra::{client_vertical_bounds, BgraView};
use crate::screen_predicates::{cx, cy, norm};
use crate::Word;
use v2_vision::Frame;

#[derive(Clone, Copy)]
struct Shape {
    top: f32,
    bottom: f32,
    half_width: f32,
    edge_span: f32,
}

const MAIN: Shape = Shape { top: 0.592, bottom: 0.808, half_width: 0.086, edge_span: 0.048 };
// The home row with 社区 has six visible tiles. The focused border is
// 89px wide at 640, while its vertical extent is unchanged.
const COMPACT_MAIN: Shape = Shape { half_width: 0.0695, edge_span: 0.039, ..MAIN };
const SUBMENU: [Shape; 3] = [
    Shape { top: 0.168, bottom: 0.876, half_width: 0.147, edge_span: 0.125 },
    // The contract menu stacks Normal Players above Normal Managers.
    Shape { top: 0.176, bottom: 0.512, half_width: 0.147, edge_span: 0.125 },
    Shape { top: 0.531, bottom: 0.868, half_width: 0.147, edge_span: 0.125 },
];

#[derive(Clone, Copy)]
struct Candidate {
    x: f32,
    y: f32,
    score: f32,
}

fn frac(n: usize, x: f32) -> usize {
    (n as f32 * x).round().clamp(0.0, n.saturating_sub(1) as f32) as usize
}

fn y_px(top_off: f32, client_h: f32, h: usize, y: f32) -> usize {
    (top_off + client_h * y).round().clamp(0.0, h.saturating_sub(1) as f32) as usize
}

fn client_cy(w: &Word, top_off: f32, client_h: f32, h: usize) -> f32 {
    if client_h <= 0.0 { return cy(w); }
    (cy(w) * h as f32 - top_off) / client_h
}

fn neutral_edge(v: &BgraView<'_>, x: usize, y: usize, ox: usize, oy: usize) -> bool {
    let (b, g, r) = v.px(x, y);
    let lo = b.min(g).min(r);
    let hi = b.max(g).max(r);
    if lo < 46 || hi - lo > 45 {
        return false;
    }
    let (ob, og, or) = v.px(ox, oy);
    // An anti-aliased 1px focus line may be only 53/255 at 640x360.
    // Require a clear contrast against the exterior, rather than an
    // absolute white threshold that would miss these true outlines.
    lo.saturating_sub(ob.max(og).max(or)) >= 23
}

fn horizontal(v: &BgraView<'_>, top_off: f32, client_h: f32, x: f32, y: f32, span: f32, upper: bool) -> f32 {
    let xa = frac(v.w, x - span);
    let xb = frac(v.w, x + span);
    let ya = y_px(top_off, client_h, v.h, y - 0.006);
    let yb = y_px(top_off, client_h, v.h, y + 0.006);
    let step = (client_h * 0.004).round().max(2.0) as usize;
    let count = (xa..=xb).filter(|&xx| (ya..=yb).any(|yy| {
        let oy = if upper { yy.saturating_sub(step) } else { (yy + step).min(v.h - 1) };
        neutral_edge(v, xx, yy, xx, oy)
    })).count();
    count as f32 / (xb - xa + 1) as f32
}

fn vertical(v: &BgraView<'_>, top_off: f32, client_h: f32, x: f32, shape: Shape, left: bool) -> f32 {
    let xa = frac(v.w, x - 0.003);
    let xb = frac(v.w, x + 0.003);
    let trim = (shape.bottom - shape.top) * 0.25;
    let ya = y_px(top_off, client_h, v.h, shape.top + trim);
    let yb = y_px(top_off, client_h, v.h, shape.bottom - trim);
    let step = (v.w as f32 * 0.003).round().max(2.0) as usize;
    let count = (ya..=yb).filter(|&yy| (xa..=xb).any(|xx| {
        let ox = if left { xx.saturating_sub(step) } else { (xx + step).min(v.w - 1) };
        neutral_edge(v, xx, yy, ox, yy)
    })).count();
    count as f32 / (yb - ya + 1) as f32
}

fn find(v: &BgraView<'_>, top_off: f32, client_h: f32, shapes: &[Shape]) -> Result<Option<Candidate>, ()> {
    let mut candidates = Vec::new();
    for &shape in shapes {
        // Sweep possible card centres; don't map a label to a fixed slot.
        // Require all four actual edges, permitting a few pixels of
        // positional variation from scaling and animation.
        let mut x = shape.half_width + 0.004;
        while x <= 1.0 - shape.half_width - 0.004 {
            let left = vertical(v, top_off, client_h, x - shape.half_width, shape, true);
            if left >= 0.65 {
                let right = vertical(v, top_off, client_h, x + shape.half_width, shape, false);
                if right >= 0.65 {
                    let top = horizontal(v, top_off, client_h, x, shape.top, shape.edge_span, true);
                    let bottom = horizontal(v, top_off, client_h, x, shape.bottom, shape.edge_span, false);
                    if top >= 0.55 && bottom >= 0.55 {
                        candidates.push(Candidate {
                            x,
                            y: (shape.top + shape.bottom) / 2.0,
                            score: (left + right + top + bottom) / 4.0,
                        });
                    }
                }
            }
            x += 0.002;
        }
    }
    let Some(best) = candidates.iter().copied().max_by(|a, b| a.score.total_cmp(&b.score)) else {
        return Ok(None);
    };
    // If multiple cards (or top/bottom variants of one column) appear
    // focused, the frame is ambiguous; never send a confirmation on it.
    if candidates.iter().any(|c| (c.x - best.x).abs() > 0.025 || (c.y - best.y).abs() > 0.03) {
        return Err(());
    }
    Ok(Some(best))
}

pub(crate) const MAIN_LABELS: [&str; 6] = ["比赛", "我的球队", "合约", "任务", "每日小游戏", "社区"];

/// Interpret short, misread captions only on the enlarged compact tile.
/// Both right-hand anchors must agree on the slot and on the text drop.
/// This is local to workshop navigation, never a transaction OCR alias.
pub(crate) fn main_label_rank(w: &Word, words: &[Word], client_y: impl Fn(f32) -> f32) -> Option<usize> {
    let y = client_y(cy(w));
    if !(0.79..=0.86).contains(&y) { return None; }
    let text = crate::ocr_norm::normalize_text(&w.text);
    if let Some(rank) = MAIN_LABELS.iter().position(|label| *label == text) {
        return Some(rank);
    }
    let rank = match text.as_str() {
        "台约" | "合s" | "合S" => 2,
        "我的家队" | "我的求队" => 1,
        _ => return None,
    };
    let x = cx(w);
    if !(0.22..0.47).contains(&x) { return None; }
    let anchor = |index: usize| {
        let expected = x + (index - rank) as f32 * (94.0 / 640.0);
        words.iter().find_map(|peer| {
            let dy = y - client_y(cy(peer));
            ((cx(peer) - expected).abs() < 0.012 && (0.008..=0.030).contains(&dy)
                && norm(&peer.text) == MAIN_LABELS[index]).then_some(dy)
        })
    };
    ((anchor(3)? - anchor(4)?).abs() <= 0.006).then_some(rank)
}

/// A thin outline can disappear on a resampled WGC frame. The selected
/// tile is also enlarged (212x148 vs 184x128 at 720p) and its caption
/// drops below its neighbours. Require both cues on the current frame.
fn enlarged_tile(v: &BgraView<'_>, top: f32, height: f32, words: &[Word]) -> Option<f32> {
    let mut labels = Vec::new();
    for w in words {
        let y = client_cy(w, top, height, v.h);
        if main_label_rank(w, words, |cy| (cy * v.h as f32 - top) / height).is_some() {
            labels.push((cx(w), y));
        }
    }
    let mut found = None;
    for &(x, y) in &labels {
        if !(0.10..=0.90).contains(&x) { continue; }
        let mut peers = labels.iter().filter(|(px, _)| (px - x).abs() > 0.12);
        let (_, baseline) = *peers.next()?;
        if !(0.008..=0.032).contains(&(y - baseline))
            || peers.any(|&(_, other)| (other - baseline).abs() > 0.008) {
            continue;
        }
        let mid = 0.70 + (baseline - 0.814).clamp(-0.015, 0.015);
        let filled = |xx: f32, yy: f32| {
            let (b, g, r) = v.px(frac(v.w, xx), y_px(top, height, v.h, yy));
            let hi = b.max(g).max(r);
            hi >= 85 && hi - b.min(g).min(r) >= 55
        };
        // Probe outside the ordinary tile but inside the enlarged tile.
        // Both horizontal and vertical pairs must independently agree.
        // Use the observed label spacing to distinguish compact and wide
        // layouts even when OCR misses the last tile.
        let compact = labels.iter().any(|&(px, _)| (0.135..=0.157).contains(&(px - x).abs()));
        let (inside, outside) = if compact { (0.063, 0.074) } else { (0.077, 0.09) };
        let sides = [0.0, -0.005, 0.005].iter().any(|offset| {
            let mid = mid + offset;
            [-1.0, 1.0].iter().all(|&sign| {
                let hits = (-3..=3).filter(|i| {
                    let d = *i as f32 * 0.009;
                    filled(x + sign * inside, mid + d) && filled(x + d, mid + sign * 0.095)
                        && !filled(x + sign * outside, mid + d)
                        && !filled(x + d, mid + sign * 0.114)
                }).count();
                hits >= 5
            })
        });
        if sides {
            if found.is_some() { return None; }
            found = Some(x);
        }
    }
    found
}

fn main_context(words: &[Word], top_off: f32, client_h: f32, h: usize) -> bool {
    // Two distinct bottom tile labels in the same row are required, including
    // at least one of the three core entrances. Header OCR alone is not focus.
    let hits = MAIN_LABELS.map(|label| words.iter().any(|w| {
        (0.79..=0.86).contains(&client_cy(w, top_off, client_h, h)) && norm(&w.text) == label
    }));
    hits.iter().filter(|&&hit| hit).count() >= 2 && hits[..3].iter().any(|&hit| hit)
}

fn submenu_context(words: &[Word], top_off: f32, client_h: f32, h: usize) -> bool {
    let title = words.iter().any(|w| cx(w) < 0.29 && (0.04..=0.17).contains(&client_cy(w, top_off, client_h, h))
        && ["合约", "我的球队"].contains(&norm(&w.text).as_str()));
    title && words.iter().any(|w| {
        (0.24..=0.86).contains(&client_cy(w, top_off, client_h, h))
            && ["特殊球员名单", "组合包", "可自定义物品", "普通球员", "普通主教练",
                "比赛计划", "球员", "球衣", "自定义球场"].iter()
                .any(|label| norm(&w.text) == *label)
    })
}

fn top_focus(v: &BgraView<'_>, top_off: f32, client_h: f32, words: &[Word]) -> bool {
    // Unfocused active tab is grey. Only a genuinely white pill behind a
    // top-row word establishes top focus; scattered white text cannot pass.
    words.iter().any(|w| {
        let x = cx(w);
        let y = client_cy(w, top_off, client_h, v.h);
        if !(0.22..=0.78).contains(&x) || !(0.04..=0.12).contains(&y)
            || !["游戏主菜单", "商店", "学院", "额外选项"].contains(&norm(&w.text).as_str()) {
            return false;
        }
        [0.058, 0.096].iter().all(|&row| {
            let yy = y_px(top_off, client_h, v.h, row);
            let xa = frac(v.w, x - 0.053);
            let xb = frac(v.w, x + 0.053);
            let bright = (xa..=xb).filter(|&xx| {
                let (b, g, r) = v.px(xx, yy);
                let lo = b.min(g).min(r);
                lo >= 220 && b.max(g).max(r) - lo <= 20
            }).count();
            (bright as f32 / (xb - xa + 1) as f32) >= 0.8
        })
    })
}

/// Returns (bottom-main-focus-x, workshop-submenu-focus-x,
/// verified-top-tab-focus, workshop-submenu-focus-y, dual-focus-conflict).
/// The Y coordinate distinguishes vertically stacked cards sharing X.
/// None is intentional when focus is unverified or the screenshot is in flight.
pub(super) fn stud_nav_focus(frame: &Frame, words: &[Word]) -> (Option<f32>, Option<f32>, bool, Option<f32>, bool) {
    let Some(v) = BgraView::from_frame(frame) else { return (None, None, false, None, false) };
    let (top_off, client_h) = client_vertical_bounds(frame);
    let (top_off, client_h) = (top_off as f32, client_h as f32);
    if main_context(words, top_off, client_h, v.h) {
        // As on MatchHub, compare the enlarged tile with the outline on the
        // same capture. A bright edge on a different card is not a tie-breaker.
        let enlarged = enlarged_tile(&v, top_off, client_h, words);
        let Ok(outline) = find(&v, top_off, client_h, &[MAIN, COMPACT_MAIN]) else {
            return (None, None, false, None, true);
        };
        if let (Some(x), Some(card)) = (enlarged, outline) {
            if (x - card.x).abs() > 0.025 { return (None, None, false, None, true); }
        }
        let bottom = enlarged.or_else(|| outline.map(|card| card.x));
        let top = top_focus(&v, top_off, client_h, words);
        if bottom.is_some() && top {
            return (None, None, false, None, true);
        }
        return (bottom, None, top, None, false);
    }
    if submenu_context(words, top_off, client_h, v.h) {
        let card = find(&v, top_off, client_h, &SUBMENU).ok().flatten();
        return (None, card.map(|c| c.x), false, card.map(|c| c.y), false);
    }
    (None, None, false, None, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word { text: text.to_owned(), x: x - 0.02, y: y - 0.012, w: 0.04, h: 0.024, score: 0.95 }
    }
    fn words_main() -> Vec<Word> {
        vec![word("游戏主菜单", 0.28, 0.08), word("比赛", 0.147, 0.82),
             word("我的球队", 0.323, 0.82), word("合约", 0.50, 0.82), word("任务", 0.676, 0.82)]
    }
    fn words_sub(title: &str, item: &str) -> Vec<Word> {
        vec![word(title, 0.10, 0.11), word(item, 0.36, 0.65)]
    }
    fn image(file: &str) -> Frame {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData/stud").join(file);
        let (bgra, w, h) = v2_vision::load_image_bgra(&path).unwrap();
        Frame { bgra, w, h, stride: w * 4, dbg: file.to_owned() }
    }
    fn half(f: &Frame) -> Frame {
        let (w, h) = (f.w / 2, f.h / 2);
        let mut bgra = vec![0; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    let i = (2 * y * f.stride + 2 * x * 4 + c) as usize;
                    let sum = u16::from(f.bgra[i]) + u16::from(f.bgra[i + 4])
                        + u16::from(f.bgra[i + f.stride as usize])
                        + u16::from(f.bgra[i + f.stride as usize + 4]);
                    bgra[(y * w * 4 + x * 4 + c) as usize] = (sum / 4) as u8;
                }
            }
        }
        Frame { bgra, w, h, stride: w * 4, dbg: f.dbg.clone() }
    }
    fn close(value: Option<f32>, expected: f32) -> bool {
        value.is_some_and(|v| (v - expected).abs() < 0.02)
    }

    #[test]
    fn actual_main_focus_is_distinct_from_top_tab() {
        for (name, expected, top) in [
            ("stud_01_main_menu.png", Some(0.5), false),
            ("stud_02_main_menu_myteam.png", None, true),
            ("stud_12_main_menu_after.png", Some(0.323), false),
        ] {
            let frame = image(name);
            for f in [&frame, &half(&frame)] {
                let (main, sub, tab, sub_y, conflict) = stud_nav_focus(f, &words_main());
                assert!(expected.map_or(main.is_none(), |x| close(main, x)), "{name} {} {main:?}", f.w);
                assert_eq!((sub, tab, sub_y, conflict), (None, top, None, false), "{name} {}", f.w);
            }
        }
    }

    #[test]
    fn compact_main_row_follows_the_focused_tile_at_both_sizes() {
        // The six visible cards on the compact home screen are spaced 94px
        // apart at 640x360. Only the focused card has an 89x78 outline.
        for scale in [1u32, 2] {
            let (w, h) = (640 * scale, 360 * scale);
            for (slot, label) in ["比赛", "我的球队", "合约", "任务", "每日小游戏", "社区"].iter().enumerate() {
                let mut f = Frame { bgra: vec![0; (w*h*4) as usize], w, h, stride: 4*w, dbg: String::new() };
                let center = 84 + slot as u32 * 94;
                let mut words = vec![word("游戏主菜单", 0.28, 0.08)];
                for (i, text) in ["比赛", "我的球队", "合约", "任务", "每日小游戏", "社区"].iter().enumerate() {
                    let caption = if slot == 0 && i == 2 { "t9" } else { text };
                    words.push(word(caption, (84 + i*94) as f32 / 640., if i == slot { 0.831 } else { 0.813 }));
                }
                for y in 213*scale..292*scale {
                    for x in (center-45)*scale..(center+45)*scale {
                        let i = ((y*w+x)*4) as usize;
                        if [213,291].contains(&(y/scale)) || [center-45,center+44].contains(&(x/scale)) {
                            f.bgra[i..i+3].fill(180);
                        }
                    }
                }
                let expected = center as f32 / 640.;
                assert!(close(stud_nav_focus(&f,&words).0, expected), "{label} {w} outline");
                f.bgra.fill(0);
                for y in 215*scale..289*scale {
                    for x in (center-42)*scale..(center+42)*scale {
                        let i = ((y*w+x)*4) as usize;
                        f.bgra[i..i+3].copy_from_slice(&[185,180,0]);
                    }
                }
                assert!(close(stud_nav_focus(&f,&words).0, expected), "{label} {w} weak rim");
                words[slot+1].y = words[1 + (slot+1)%6].y;
                assert_eq!(stud_nav_focus(&f,&words).0, None, "caption did not drop");
            }
        }
    }

    #[test]
    fn workshop_fix_bottom_focus_survives_wgc_clip_and_thin_outline() {
        for (name, expected) in [("stud_01_main_menu.png", 0.5), ("stud_12_main_menu_after.png", 0.323)] {
            let frame = image(name);
            let mut cropped = Frame { bgra: Vec::new(), w: 1273, h: 720, stride: 1273 * 4, dbg: String::new() };
            for row in frame.bgra.chunks_exact(frame.stride as usize) {
                cropped.bgra.extend_from_slice(&row[7 * 4..]);
            }
            let mut words = words_main();
            for word in &mut words {
                word.x = (word.x * 1280.0 - 7.0) / 1273.0;
                if (cx(word) - expected).abs() < 0.04 { word.y += 0.013; }
            }
            assert!(close(stud_nav_focus(&cropped, &words).0, expected));
            // On the focused card dim only the narrow neutral rim. Its enlarged
            // coloured footprint and lowered text remain visible.
            for y in 420..585 {
                for x in 0..1273 {
                    let k = (y * 1273 + x) * 4;
                    let px = &mut cropped.bgra[k..k+3];
                    if px.iter().max().unwrap() - px.iter().min().unwrap() <= 45 {
                        px.fill(21);
                    }
                }
            }
            assert!(close(stud_nav_focus(&cropped, &words).0, expected), "{name}");
            for w in &mut words { w.y = 0.80; }
            assert!(stud_nav_focus(&cropped, &words).0.is_none());
        }
    }

    #[test]
    fn actual_workshop_card_focus_reports_x_and_y() {
        for (name, title, item, x, y) in [
            ("stud_03_contract_home.png", "合约", "特殊球员名单", 0.2, 0.522),
            ("stud_04_contract_normal.png", "合约", "普通球员", 0.8, 0.344),
            ("stud_05_contract_normal_list.png", "合约", "普通球员", 0.5, 0.344),
            ("stud_13_myteam_home.png", "我的球队", "比赛计划", 0.2, 0.522),
            ("stud_14_myteam_players.png", "我的球队", "球员", 0.5, 0.522),
        ] {
            let frame = image(name);
            for f in [&frame, &half(&frame)] {
                let (main, sub, tab, sub_y, conflict) = stud_nav_focus(f, &words_sub(title, item));
                assert!(close(sub, x) && close(sub_y, y), "{name} {} {sub:?} {sub_y:?}", f.w);
                assert_eq!((main, tab, conflict), (None, false, false));
            }
        }
    }

    #[test]
    fn stacked_cards_are_distinguished_and_two_outlines_are_ambiguous() {
        fn draw(frame: &mut Frame, shape: Shape) {
            let (w, h) = (frame.w as usize, frame.h as usize);
            let (l, r) = (frac(w, 0.8 - shape.half_width), frac(w, 0.8 + shape.half_width));
            let (t, b) = (frac(h, shape.top), frac(h, shape.bottom));
            for y in t..=b {
                for x in l..=r {
                    if x == l || x == r || y == t || y == b {
                        let i = y * frame.stride as usize + x * 4;
                        frame.bgra[i..i+3].fill(180);
                    }
                }
            }
        }
        let mut frame = Frame { bgra: vec![0; 640 * 360 * 4], w: 640, h: 360, stride: 640 * 4, dbg: String::new() };
        let words = words_sub("合约", "普通主教练");
        draw(&mut frame, SUBMENU[2]);
        let (_, x, _, y, conflict) = stud_nav_focus(&frame, &words);
        assert!(close(x, 0.8) && close(y, 0.6995) && !conflict);
        draw(&mut frame, SUBMENU[1]);
        assert_eq!(stud_nav_focus(&frame, &words), (None, None, false, None, false));
    }

    #[test]
    fn no_focus_without_page_context_or_card_outline() {
        let frame = image("stud_03_contract_home.png");
        assert_eq!(stud_nav_focus(&frame, &[]), (None, None, false, None, false));
        let black = Frame { bgra: vec![0; 640 * 360 * 4], w: 640, h: 360, stride: 640 * 4, dbg: String::new() };
        assert_eq!(stud_nav_focus(&black, &words_main()), (None, None, false, None, false));
        assert_eq!(stud_nav_focus(&black, &words_sub("合约", "普通球员")), (None, None, false, None, false));
    }

    #[test]
    fn windowed_titlebar_frame_preserves_main_top_and_submenu_focus() {
        let pad_titlebar = |f: &Frame, bar: u32| -> Frame {
            let h = f.h + bar;
            let mut bgra = vec![20u8; (f.w * h * 4) as usize];
            bgra[(bar * f.stride) as usize..].copy_from_slice(&f.bgra);
            Frame { bgra, w: f.w, h, stride: f.stride, dbg: format!("{}+bar{bar}", f.dbg) }
        };
        let shift_words = |words: Vec<Word>, bar: f32, client_h: f32| -> Vec<Word> {
            let total_h = client_h + bar;
            words.into_iter().map(|mut w| {
                w.y = (bar + w.y * client_h) / total_h;
                w.h = w.h * client_h / total_h;
                w
            }).collect()
        };
        let bar = 39u32;
        for (name, expected, top) in [
            ("stud_01_main_menu.png", Some(0.5), false),
            ("stud_02_main_menu_myteam.png", None, true),
        ] {
            let raw = image(name);
            let padded = pad_titlebar(&raw, bar);
            let words = shift_words(words_main(), bar as f32, raw.h as f32);
            let (main, sub, tab, sub_y, conflict) = stud_nav_focus(&padded, &words);
            assert!(expected.map_or(main.is_none(), |x| close(main, x)), "{name} {main:?}");
            assert_eq!((sub, tab, sub_y, conflict), (None, top, None, false), "{name}");
        }
        let raw = image("stud_04_contract_normal.png");
        let padded = pad_titlebar(&raw, bar);
        let words = shift_words(words_sub("合约", "普通球员"), bar as f32, raw.h as f32);
        let (main, sub, tab, sub_y, conflict) = stud_nav_focus(&padded, &words);
        assert!(close(sub, 0.8) && close(sub_y, 0.344), "{sub:?} {sub_y:?}");
        assert_eq!((main, tab, conflict), (None, false, false));
    }
}
