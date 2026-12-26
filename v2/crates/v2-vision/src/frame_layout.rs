//! Shared O(1) validation before OCR or YOLO work. Never infer on padding
//! synthesized from an incomplete capture. Cropped/padded rows are supported.
use super::Bgra;

pub(super) fn valid_bgra(img: &Bgra<'_>) -> bool {
    if img.w == 0 || img.h == 0 {
        return false;
    }
    let Some(row) = (img.w as usize).checked_mul(4) else { return false };
    let stride = img.stride as usize;
    stride >= row
        && ((img.h - 1) as usize).checked_mul(stride)
            .and_then(|prefix| prefix.checked_add(row))
            .is_some_and(|needed| needed <= img.data.len())
}

#[test]
fn valid_padded_subviews_do_not_require_trailing_padding() {
    let bytes = [0u8; 20];
    assert!(valid_bgra(&Bgra { data: &bytes, w: 2, h: 2, stride: 12 }));
    assert!(valid_bgra(&Bgra { data: &bytes[..16], w: 2, h: 2, stride: 8 }));
    assert!(valid_bgra(&Bgra { data: &bytes[..8], w: 2, h: 1, stride: 12 }));
}

#[test]
fn incomplete_or_overflowing_frames_are_never_perception_evidence() {
    let bytes = [0u8; 20];
    assert!(!valid_bgra(&Bgra { data: &bytes[..19], w: 2, h: 2, stride: 12 }));
    assert!(!valid_bgra(&Bgra { data: &bytes, w: 2, h: 2, stride: 7 }));
    for (w, h, stride) in [(0, 2, 0), (2, 0, 8), (u32::MAX, u32::MAX, u32::MAX)] {
        assert!(!valid_bgra(&Bgra { data: &bytes, w, h, stride }));
    }
}
