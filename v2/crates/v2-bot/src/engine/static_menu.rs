//! A single validated menu snapshot. Reuse the hash only after exact equality
//! so the main loop doesn't hash and then compare a full BGRA buffer on every poll.
use super::{Detect, Frame, Word};
use crate::probes::ScreenProbes;

pub(super) struct Snapshot {
    layout: (u32, u32, u32),
    key: u64,
    pixels: Vec<u8>,
    pub(super) probes: ScreenProbes,
    pub(super) hub_focus: Option<(Option<usize>, bool)>,
    repeats: u8,
    refresh_ms: u128,
    pressure: u8,
}

impl Snapshot {
    pub(super) fn capture(
        frame: &Frame,
        key: u64,
        probes: ScreenProbes,
        previous: Option<Self>,
    ) -> Self {
        let pressure = previous.as_ref()
            .filter(|s| s.layout == (frame.w, frame.h, frame.stride))
            .map_or(0, |s| s.pressure);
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
            probes,
            hub_focus: None,
            repeats: 0,
            refresh_ms: 220,
            pressure,
        }
    }
    pub(super) fn exact_key(&mut self, frame: &Frame) -> Option<u64> {
        if self.layout != (frame.w, frame.h, frame.stride) || self.pixels != frame.bgra {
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
