//! A single validated menu snapshot. Reuse the hash only after exact equality
//! so the main loop doesn't hash and then compare a full BGRA buffer on every poll.
use super::Frame;
use crate::probes::ScreenProbes;

pub(super) struct Snapshot {
    layout: (u32, u32, u32),
    key: u64,
    pixels: Vec<u8>,
    pub(super) probes: ScreenProbes,
    repeats: u8,
}

impl Snapshot {
    pub(super) fn capture(
        frame: &Frame,
        key: u64,
        probes: ScreenProbes,
        previous: Option<Self>,
    ) -> Self {
        let mut pixels = previous.map(|s| s.pixels).unwrap_or_default();
        pixels.clear();
        pixels.reserve_exact(frame.bgra.len());
        pixels.extend_from_slice(&frame.bgra);
        Self {
            layout: (frame.w, frame.h, frame.stride),
            key,
            pixels,
            probes,
            repeats: 0,
        }
    }
    pub(super) fn exact_key(&mut self, frame: &Frame) -> Option<u64> {
        if self.layout != (frame.w, frame.h, frame.stride) || self.pixels != frame.bgra {
            return None;
        }
        self.repeats = self.repeats.saturating_add(1);
        Some(self.key)
    }
    pub(super) fn settled(&self) -> bool {
        self.repeats >= 2
    }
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
}
