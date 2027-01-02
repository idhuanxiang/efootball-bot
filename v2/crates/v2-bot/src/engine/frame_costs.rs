//! Per-observation costs. A skipped stage is distinct from a zero-duration sample.
use std::time::Duration;

#[derive(Default)]
pub(super) struct FrameCosts {
    pub(super) ocr: Option<Duration>,
    pub(super) full_ocr: Option<Duration>,
    pub(super) roi_ocr: Option<Duration>,
    pub(super) yolo: Option<Duration>,
    /// True when full-frame OCR and YOLO executed concurrently on the same frame.
    pub(super) overlapped: bool,
}

impl FrameCosts {
    pub(super) fn add_roi(&mut self, elapsed: Duration) {
        for cost in [&mut self.roi_ocr, &mut self.ocr] {
            *cost = Some(cost.unwrap_or_default().saturating_add(elapsed));
        }
    }

    pub(super) fn total(&self) -> Duration {
        if self.overlapped {
            self.full_ocr
                .unwrap_or_default()
                .max(self.yolo.unwrap_or_default())
                .saturating_add(self.roi_ocr.unwrap_or_default())
        } else {
            self.ocr
                .unwrap_or_default()
                .saturating_add(self.yolo.unwrap_or_default())
        }
    }
}

#[test]
fn overlapped_frame_costs_use_max_of_parallel_stages_plus_roi() {
    let mut ocr_longer = FrameCosts {
        ocr: Some(Duration::from_millis(30)),
        full_ocr: Some(Duration::from_millis(30)),
        yolo: Some(Duration::from_millis(10)),
        overlapped: true,
        ..Default::default()
    };
    ocr_longer.add_roi(Duration::from_millis(4));
    assert_eq!(ocr_longer.total().as_millis(), 34);

    let mut yolo_longer = FrameCosts {
        ocr: Some(Duration::from_millis(12)),
        full_ocr: Some(Duration::from_millis(12)),
        yolo: Some(Duration::from_millis(25)),
        overlapped: true,
        ..Default::default()
    };
    yolo_longer.add_roi(Duration::from_millis(3));
    assert_eq!(yolo_longer.total().as_millis(), 28);

    let seq = FrameCosts {
        ocr: Some(Duration::from_millis(30)),
        full_ocr: Some(Duration::from_millis(30)),
        yolo: Some(Duration::from_millis(10)),
        roi_ocr: Some(Duration::from_millis(4)),
        overlapped: false,
    };
    assert_eq!(seq.total().as_millis(), 40);
}

#[test]
fn repeated_roi_reads_are_counted_once_and_never_leak_to_next_frame() {
    let mut frame = FrameCosts {
        ocr: Some(Duration::from_millis(10)),
        full_ocr: Some(Duration::from_millis(10)),
        yolo: Some(Duration::from_millis(5)),
        ..Default::default()
    };
    frame.add_roi(Duration::from_millis(2));
    frame.add_roi(Duration::from_millis(3));
    assert_eq!(frame.total().as_millis(), 20);
    assert_eq!(frame.full_ocr.unwrap().as_millis(), 10);
    assert_eq!(frame.roi_ocr.unwrap().as_millis(), 5);
    frame = FrameCosts::default();
    assert!(frame.ocr.is_none() && frame.yolo.is_none());
}
