//! Calibration compares what business logic can consume, not only the labels.
//! Compare gates consumed by the live shared/scenario layers, not new action
//! thresholds. Restrict special YOLO cutoffs to the classes that use them.
use super::{Detect, Word};

// Full-frame words use these cutoffs. Stronger thresholds used only INSIDE
// full-frame OCR postprocessing are already reflected by the returned words;
// ROI-only thresholds do not apply to this full-frame calibration.
const OCR_GATES: &[f32] = &[0.55, 0.70, 0.85, 0.90];

fn score_band(score: f32, gates: &[f32]) -> Option<u8> {
    if !score.is_finite() || !(0.0..=1.0).contains(&score) {
        return None;
    }
    Some(gates.iter().filter(|&&gate| score >= gate).count() as u8)
}

fn geometry(bounds: [f32; 4]) -> Option<[i32; 4]> {
    // Keep previous geometry tolerance, but do not permit a NaN to be
    // converted to 0 by Rust's float-to-integer conversion.
    bounds.iter().all(|v| v.is_finite()).then(|| bounds.map(|v| (v * 32.).round() as i32))
}

pub(super) fn yolo_signature(detections: Vec<Detect>, classify: f32) -> Option<Vec<(i32, [i32; 4], u8)>> {
    if !classify.is_finite() { return None; }
    let mut out = detections.into_iter().map(|d| {
        // The actual configured detection cutoff is applied by detect().
        // Shared classification uses the configured score; scenario count
        // and page predicates additionally use 0.45. Skip and confirm only
        // need their dedicated 0.35 and 0.55 gates respectively.
        let common = score_band(d.s, &[classify, 0.45])?;
        let class_gate = match d.c {
            10 => d.s >= 0.35, // skip_prompt, official 11-class mapping
            2 => d.s >= 0.55, // btn_confirm
            _ => false,
        };
        Some((d.c, geometry([d.x, d.y, d.w, d.h])?, common * 2 + u8::from(class_gate)))
    }).collect::<Option<Vec<_>>>()?;
    out.sort_unstable();
    (!out.is_empty()).then_some(out)
}

pub(super) fn ocr_signature(words: Vec<Word>) -> Option<Vec<(String, [i32; 4], u8)>> {
    let mut out = words.into_iter().map(|w| {
        Some((w.text, geometry([w.x, w.y, w.w, w.h])?, score_band(w.score, OCR_GATES)?))
    }).collect::<Option<Vec<_>>>()?;
    out.sort_unstable();
    (!out.is_empty()).then_some(out)
}

#[test]
fn identical_yolo_boxes_on_opposite_sides_of_business_threshold_do_not_match() {
    let d = |c, s| Detect { c, s, x: 0.2, y: 0.8, w: 0.1, h: 0.05 };
    let sig = |c, score, classify| yolo_signature(vec![d(c, score)], classify);
    assert_ne!(sig(2, 0.449, 0.45), sig(2, 0.45, 0.45));
    assert_ne!(sig(2, 0.549, 0.45), sig(2, 0.55, 0.45));
    assert_ne!(sig(10, 0.349, 0.45), sig(10, 0.35, 0.45));
    assert_ne!(sig(0, 0.609, 0.61), sig(0, 0.61, 0.61));
    // Unrelated score thresholds must not disqualify a backend.
    assert_eq!(sig(0, 0.349, 0.45), sig(0, 0.35, 0.45));
    assert_eq!(sig(0, 0.549, 0.45), sig(0, 0.55, 0.45));
    assert_eq!(sig(2, 0.349, 0.45), sig(2, 0.35, 0.45));
    let a = yolo_signature(vec![d(2, 0.81), d(2, 0.63)], 0.45).unwrap();
    assert_eq!(a, yolo_signature(vec![d(2, 0.64), d(2, 0.82)], 0.45).unwrap());
    assert!(sig(2, f32::NAN, 0.45).is_none());
    assert!(sig(2, 0.9, f32::NAN).is_none());
    assert!(yolo_signature(vec![], 0.45).is_none());
}

#[test]
fn same_ocr_word_can_authorize_different_decisions_when_confidence_changes() {
    let w = |score| Word { text: "OK".into(), score, x: 0.45, y: 0.8, w: 0.1, h: 0.05 };
    for cut in OCR_GATES {
        assert_ne!(ocr_signature(vec![w(cut - 0.001)]), ocr_signature(vec![w(*cut)]));
    }
    assert_eq!(ocr_signature(vec![w(0.799)]), ocr_signature(vec![w(0.8)]));
    assert_eq!(ocr_signature(vec![w(0.919)]), ocr_signature(vec![w(0.92)]));
    assert_eq!(ocr_signature(vec![w(0.97)]), ocr_signature(vec![w(0.99)]));
    assert!(ocr_signature(vec![w(f32::INFINITY)]).is_none());
    let mut bad = w(0.97);
    bad.x = f32::NAN;
    assert!(ocr_signature(vec![bad]).is_none());
    assert!(ocr_signature(vec![]).is_none());
}
