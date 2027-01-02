//! A single validated menu snapshot. Reuse the hash only after exact equality
//! so the main loop doesn't hash and then compare a full BGRA buffer on every poll.
use super::{Detect, Frame, Word};
use crate::probes::ScreenProbes;

pub(super) struct Snapshot {
    layout: (u32, u32, u32),
    key: u64,
    pixels: Vec<u8>,
    /// Verified top-band performance OSD exclusion rect:
    /// `[left_byte, top_row, right_byte, bottom_row]`.
    osd_rect: Option<[usize; 4]>,
    pub(super) probes: ScreenProbes,
    pub(super) hub_focus: Option<(Option<usize>, bool)>,
    repeats: u8,
    refresh_ms: u128,
    pressure: u8,
}

fn compute_osd_rect(
    frame: &Frame,
    osd_rect: Option<[f32; 4]>,
    kept_words: &[Word],
    detects: &[Detect],
) -> Option<[usize; 4]> {
    let [x0, y0, x1, y1] = osd_rect?;
    let (w, h, stride) = (frame.w as usize, frame.h as usize, frame.stride as usize);
    if w == 0 || h == 0 || stride < w * 4 || frame.bgra.len() < stride.saturating_mul(h) {
        return None;
    }
    if !(0.0..1.0).contains(&x0) || !(0.0..=1.0).contains(&x1) || x0 >= x1
        || !(0.0..0.12).contains(&y0) || !(0.0..=0.12).contains(&y1) || y0 >= y1
    {
        return None;
    }
    // Never mask the top-right skip_banner_has_check region.
    if x1 > 0.90 && y1 > 0.01 {
        return None;
    }
    let pad_x = (0.015 * w as f32).max(8.0);
    let pad_y = (0.010 * h as f32).max(4.0);
    let max_bottom = ((0.12 * h as f32).ceil() as usize).min(h);
    let left = ((x0 * w as f32 - pad_x).floor().max(0.0) as usize).min(w);
    let right = ((x1 * w as f32 + pad_x).ceil().min(w as f32) as usize).min(w);
    let top = ((y0 * h as f32 - pad_y).floor().max(0.0) as usize).min(max_bottom);
    let bottom = ((y1 * h as f32 + pad_y).ceil() as usize).min(max_bottom);
    let max_h = ((0.09 * h as f32).ceil() as usize).max(1);
    let max_w = ((0.45 * w as f32).ceil() as usize).max(1);
    if bottom <= top || right <= left || bottom - top > max_h || right - left > max_w {
        return None;
    }
    let margin = 4usize;
    let gl = left.saturating_sub(margin);
    let gt = top.saturating_sub(margin);
    let gr = right.saturating_add(margin).min(w);
    let gb = bottom.saturating_add(margin).min(h);
    let intersects = |rx0: f32, ry0: f32, rx1: f32, ry1: f32| {
        let bx0 = (rx0.clamp(0.0, 1.0) * w as f32).floor() as usize;
        let by0 = (ry0.clamp(0.0, 1.0) * h as f32).floor() as usize;
        let bx1 = (rx1.clamp(0.0, 1.0) * w as f32).ceil() as usize;
        let by1 = (ry1.clamp(0.0, 1.0) * h as f32).ceil() as usize;
        bx0 < gr && bx1 > gl && by0 < gb && by1 > gt
    };
    if kept_words.iter().any(|word| intersects(word.x, word.y, word.x + word.w, word.y + word.h))
        || detects.iter().any(|d| intersects(d.x, d.y, d.x + d.w, d.y + d.h))
    {
        return None;
    }
    Some([left * 4, top, right * 4, bottom])
}

impl Snapshot {
    #[cfg(test)]
    pub(super) fn capture(
        frame: &Frame,
        key: u64,
        probes: ScreenProbes,
        previous: Option<Self>,
    ) -> Self {
        Self::capture_with_osd(frame, key, probes, previous, None, &[], &[])
    }

    pub(super) fn capture_with_osd(
        frame: &Frame,
        key: u64,
        probes: ScreenProbes,
        previous: Option<Self>,
        osd_rect: Option<[f32; 4]>,
        kept_words: &[Word],
        detects: &[Detect],
    ) -> Self {
        let pressure = previous.as_ref()
            .filter(|s| s.layout == (frame.w, frame.h, frame.stride))
            .map_or(0, |s| s.pressure);
        let verified_osd = compute_osd_rect(frame, osd_rect, kept_words, detects);
        let mut pixels = previous.map(|s| s.pixels).unwrap_or_default();
        // Release an oversized snapshot after a large resolution drop.
        if pixels.capacity() > 8 * 1024 * 1024 && pixels.capacity() > frame.bgra.len().saturating_mul(3) {
            pixels = Vec::new();
        }
        pixels.clear();
        pixels.reserve_exact(frame.bgra.len());
        pixels.extend_from_slice(&frame.bgra);
        Self {
            layout: (frame.w, frame.h, frame.stride),
            key,
            pixels,
            osd_rect: verified_osd,
            probes,
            hub_focus: None,
            repeats: 0,
            refresh_ms: 220,
            pressure,
        }
    }
    pub(super) fn exact_key(&mut self, frame: &Frame) -> Option<u64> {
        if self.layout != (frame.w, frame.h, frame.stride) || self.pixels.len() != frame.bgra.len() {
            return None;
        }
        let matched = match self.osd_rect {
            None => self.pixels == frame.bgra,
            Some([left_b, top, right_b, bottom]) => {
                let (w, stride) = (frame.w as usize, frame.stride as usize);
                let row_bytes = w * 4;
                let top_end = top * stride;
                let bot_start = bottom * stride;
                self.pixels[..top_end] == frame.bgra[..top_end]
                    && (top..bottom).all(|row| {
                        let base = row * stride;
                        self.pixels[base..base + left_b] == frame.bgra[base..base + left_b]
                            && self.pixels[base + right_b..base + row_bytes]
                                == frame.bgra[base + right_b..base + row_bytes]
                    })
                    && self.pixels[bot_start..] == frame.bgra[bot_start..]
            }
        };
        if !matched {
            return None;
        }
        self.repeats = self.repeats.saturating_add(1);
        Some(self.key)
    }
    // A scheduling hint only. A negative result never validates a frame key,
    // an OCR result, or a control. Any repaint still needs new evidence.
    pub(super) fn ui_changed(&self, frame: &Frame, words: &[Word], detects: &[Detect]) -> bool {
        let (w, h, stride) = (frame.w as usize, frame.h as usize, frame.stride as usize);
        if self.layout != (frame.w, frame.h, frame.stride) || self.pixels.len() != frame.bgra.len()
            || w == 0 || h == 0 || stride < w * 4 || frame.bgra.len() < stride.saturating_mul(h)
        {
            return true;
        }
        let changed = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let left = (x0.clamp(0., 1.) * w as f32).floor() as usize * 4;
            let right = (x1.clamp(0., 1.) * w as f32).ceil() as usize * 4;
            let top = (y0.clamp(0., 1.) * h as f32).floor() as usize;
            let bottom = (y1.clamp(0., 1.) * h as f32).ceil() as usize;
            left >= right || top >= bottom || (top..bottom).any(|row| {
                let range = row * stride + left..row * stride + right;
                self.pixels[range.clone()] != frame.bgra[range]
            })
        };
        // Back/confirm, dialog panel, focused button, skip prompt. Only
        // boxes belonging to this snapshot are passed by the caller.
        detects.iter().filter(|d| matches!(d.c, 1 | 2 | 5 | 6 | 10))
            .any(|d| changed(d.x, d.y, d.x + d.w, d.y + d.h))
            || words.iter().any(|word| {
                let pad = word.h * 0.35;
                changed(word.x - pad, word.y - pad, word.x + word.w + pad, word.y + word.h + pad)
            })
            // A new central modal or footer may have no previous boxes.
            || changed(0.20, 0.28, 0.80, 0.78)
            || changed(0., 0.85, 1., 1.)
    }
    // A successful refresh of a byte-identical menu already owns the pixels.
    // Keep the newly computed probes, never the old interpretation.
    pub(super) fn refreshed(mut self, probes: ScreenProbes) -> Self {
        self.probes = probes;
        self.repeats = 0;
        self
    }
    pub(super) fn set_cost(&mut self, cost: std::time::Duration) {
        self.refresh_ms = (cost.as_millis() * 3).clamp(120, 220);
        // Measure actual inference latency instead of changing global CPU settings.
        self.pressure = match cost.as_millis() {
            80.. => self.pressure.saturating_add(1).min(3),
            0..=40 => self.pressure.saturating_sub(1),
            _ => self.pressure,
        };
    }
    pub(super) fn under_pressure(&self) -> bool {
        self.pressure >= 2
    }
    // Only speed up a post-input read after a stable, cheap menu.
    // A repaint alone must not raise the background polling rate.
    pub(super) fn navigation_ms(&self, requested: bool) -> u128 {
        if requested && self.settled() && self.pressure == 0 && self.refresh_ms == 120 {
            if self.repeats >= 4 { 75 } else { 90 }
        } else {
            self.refresh_ms()
        }
    }
    pub(super) fn refresh_ms(&self) -> u128 {
        if self.settled() { 120 } else { self.refresh_ms }
    }
    pub(super) fn settled(&self) -> bool {
        self.repeats >= 2
    }
}

#[test]
fn dynamic_menu_checks_labels_controls_and_modal_without_accepting_changed_frames() {
    let mut f = Frame { dbg: String::new(), w: 100, h: 100, stride: 408, bgra: vec![0; 40800] };
    let words = [Word { text: "进入".into(), x: 0.05, y: 0.10, w: 0.10, h: 0.05, score: 0.95 }];
    let buttons = [Detect { c: 6, s: 0.95, x: 0.85, y: 0.12, w: 0.10, h: 0.04 }];
    let mut snapshot = Snapshot::capture(&f, 1, Default::default(), None);
    f.bgra[0] = 1;
    assert!(!snapshot.ui_changed(&f, &words, &buttons));
    assert!(snapshot.exact_key(&f).is_none());
    for (x, y) in [(6, 12), (94, 15), (50, 45), (3, 99)] {
        let index = y * 408 + x * 4 + 2;
        f.bgra[index] = 1;
        assert!(snapshot.ui_changed(&f, &words, &buttons), "{x}, {y}");
        assert!(snapshot.exact_key(&f).is_none());
        f.bgra[index] = 0;
    }
    assert!(!snapshot.settled());
    f.stride = 400;
    assert!(snapshot.ui_changed(&f, &words, &buttons));
    f.stride = 408;
    f.bgra.pop();
    assert!(snapshot.ui_changed(&f, &words, &buttons));
}

#[test]
fn release_replay_heavy_repaints_preserve_post_input_priority() {
    let f = Frame { dbg: String::new(), w: 1, h: 1, stride: 4, bgra: vec![0;4] };
    let mut s = Snapshot::capture(&f, 42, ScreenProbes::default(), None);
    for _ in 0..2 {
        s.set_cost(std::time::Duration::from_millis(95));
        assert_eq!(s.exact_key(&f), Some(42));
    }
    // A passive repaint can itself be a new focus, even under load.
    assert_eq!(s.navigation_ms(false), 120);
    assert_eq!(s.navigation_ms(true), 120);
    let resized = Frame { dbg: String::new(), w: 2, h: 1, stride: 8, bgra: vec![0;8] };
    let next = Snapshot::capture(&resized, 43, Default::default(), Some(s));
    assert!(!next.under_pressure());
    assert!(!next.settled());
}

#[test]
fn top_band_osd_exclusion_allows_only_verified_osd_pixel_changes() {
    let w = 1280u32;
    let h = 720u32;
    let stride = w * 4;
    let base = vec![0u8; (stride * h) as usize];
    let frame = Frame { dbg: String::new(), w, h, stride, bgra: base };
    let osd_rect = Some([0.30, 0.005, 0.65, 0.04]);
    let kept = [Word { text: "前往比赛".into(), x: 0.10, y: 0.25, w: 0.15, h: 0.05, score: 0.99 }];
    let mut snap = Snapshot::capture_with_osd(&frame, 77, ScreenProbes::default(), None, osd_rect, &kept, &[]);
    assert!(snap.osd_rect.is_some());

    // Changing pixels strictly inside the verified top-band OSD rect keeps exact_key valid.
    let mut osd_tick = Frame { dbg: String::new(), w, h, stride, bgra: frame.bgra.clone() };
    let [left_b, top, right_b, bottom] = snap.osd_rect.unwrap();
    let inside = ((top + bottom) / 2) * stride as usize + left_b + 8;
    osd_tick.bgra[inside] = 255;
    osd_tick.bgra[inside + 1] = 128;
    assert_eq!(snap.exact_key(&osd_tick), Some(77));

    // Changing even one byte anywhere outside the rect invalidates exact_key.
    for (label, idx) in [
        ("left_same_row", top * stride as usize + left_b.saturating_sub(4)),
        ("right_same_row", top * stride as usize + right_b + 4),
        ("row_below", bottom * stride as usize + left_b + 4),
        ("center", (h as usize / 2) * stride as usize + (w as usize / 2) * 4),
        ("footer", (h as usize - 1) * stride as usize + 12),
    ] {
        let mut changed = Frame { dbg: String::new(), w, h, stride, bgra: frame.bgra.clone() };
        changed.bgra[idx] = 1;
        assert_eq!(snap.exact_key(&changed), None, "{label} must invalidate snapshot");
    }

    // Overlapping a kept word, overlapping a YOLO detect, or exceeding top band rejects exclusion.
    let overlap_word = [Word { text: "我的联赛".into(), x: 0.29, y: 0.02, w: 0.05, h: 0.03, score: 0.95 }];
    let s1 = Snapshot::capture_with_osd(&frame, 1, ScreenProbes::default(), None, osd_rect, &overlap_word, &[]);
    assert!(s1.osd_rect.is_none());
    let overlap_det = [Detect { c: 3, s: 0.9, x: 0.60, y: 0.01, w: 0.10, h: 0.04 }];
    let s2 = Snapshot::capture_with_osd(&frame, 1, ScreenProbes::default(), None, osd_rect, &[], &overlap_det);
    assert!(s2.osd_rect.is_none());
    let too_low = Some([0.30, 0.01, 0.65, 0.15]);
    let s3 = Snapshot::capture_with_osd(&frame, 1, ScreenProbes::default(), None, too_low, &[], &[]);
    assert!(s3.osd_rect.is_none());
}

#[test]
fn navigation_fast_path_needs_a_settled_low_cost_menu_and_input() {
    let f = Frame { dbg: String::new(), w: 2, h: 2, stride: 8, bgra: vec![5; 16] };
    let mut s = Snapshot::capture(&f, 1, Default::default(), None);
    s.set_cost(std::time::Duration::from_millis(35));
    assert_eq!(s.navigation_ms(true), 120);
    s.exact_key(&f);
    s.exact_key(&f);
    assert_eq!(s.navigation_ms(false), 120);
    assert_eq!(s.navigation_ms(true), 90);
    s.exact_key(&f);
    s.exact_key(&f);
    assert_eq!(s.navigation_ms(true), 75);
    assert_eq!(s.navigation_ms(false), 120);
    s.set_cost(std::time::Duration::from_millis(100));
    assert_eq!(s.navigation_ms(true), 120);
    s.set_cost(std::time::Duration::from_millis(100));
    assert_eq!(s.navigation_ms(true), 120);
    let s = s.refreshed(Default::default());
    assert_eq!(s.navigation_ms(true), 220);
}

#[test]
fn exact_layout_and_pixels_only_and_new_capture_resets_settling() {
    let mut f = Frame {
        dbg: String::new(),
        w: 4,
        h: 2,
        stride: 16,
        bgra: vec![5; 32],
    };
    let mut s = Snapshot::capture(&f, 42, Default::default(), None);
    assert_eq!(s.exact_key(&f), Some(42));
    assert!(!s.settled());
    assert_eq!(s.exact_key(&f), Some(42));
    assert!(s.settled());
    f.stride = 20;
    assert!(s.exact_key(&f).is_none());
    f.stride = 16;
    f.bgra[31] = 0;
    assert!(s.exact_key(&f).is_none());
    let mut s = Snapshot::capture(&f, 43, Default::default(), Some(s));
    assert!(!s.settled());
    assert_eq!(s.exact_key(&f), Some(43));
    assert_eq!(s.refresh_ms(), 220);
    for (ms, expected) in [(20, 120), (55, 165), (150, 220)] {
        s.set_cost(std::time::Duration::from_millis(ms));
        assert_eq!(s.refresh_ms(), expected);
    }
    assert_eq!(s.exact_key(&f), Some(43));
    assert_eq!(s.refresh_ms(), 120);
    assert!(!s.under_pressure());
    s.set_cost(std::time::Duration::from_millis(100));
    assert!(s.under_pressure());
    assert_eq!(s.refresh_ms(), 120);
    s.set_cost(std::time::Duration::from_millis(25));
    assert!(!s.under_pressure());
    let ptr = s.pixels.as_ptr();
    let mut s = s.refreshed(Default::default());
    assert_eq!(s.pixels.as_ptr(), ptr);
    assert!(!s.settled());
    assert_eq!(s.exact_key(&f), Some(43));
}
