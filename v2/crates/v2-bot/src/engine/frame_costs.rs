//! Per-observation costs. A skipped stage is distinct from a zero-duration sample.
use std::time::Duration;

#[derive(Default)]
pub(super) struct FrameCosts {
    pub(super) ocr: Option<Duration>,
    pub(super) full_ocr: Option<Duration>,
    pub(super) roi_ocr: Option<Duration>,
    pub(super) yolo: Option<Duration>,
}

impl FrameCosts {
    pub(super) fn add_roi(&mut self, elapsed: Duration) {
        for cost in [&mut self.roi_ocr, &mut self.ocr] {
            *cost = Some(cost.unwrap_or_default().saturating_add(elapsed));
        }
    }

    pub(super) fn total(&self) -> Duration {
        self.ocr.unwrap_or_default().saturating_add(self.yolo.unwrap_or_default())
    }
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
