//! Capture quality and detection scheduling. Never carry boxes across transitions.
use super::*;

pub(super) const MAX_SOFT_YOLO_TIMEOUTS: u32 = 3;

pub(super) fn is_yolo_timeout_error(err: &str) -> bool {
    err.contains("YOLO 超时")
}

pub(super) enum DetectionRead {
    Disabled,
    Skipped,
    Cached(Vec<Detect>),
    Fresh(Vec<Detect>),
}

impl BotEngine {
    pub(super) fn black_transition(&mut self, frame: &Frame, vision: &Vision) -> ObservedFrame {
        // A loading screen cannot authorize input. Invalidate the OCR clock and both frame keys so
        // even a return to identical menu pixels needs new evidence.
        self.last_ocr_at = None;
        self.last_ocr_frame = None;
        self.last_detect_frame = None;
        self.last_words.clear();
        self.last_detects.clear();
        self.runtime_raw_ocr.clear();
        self.static_ocr_pixels = None;
        self.steady_in_match_streak = 0;
        self.pitch_pressure = 0;
        self.consecutive_yolo_timeouts = 0;
        if self.cfg.yolo.enabled && vision.yolo.is_some() {
            if let Some(perf) = &self.session_performance { perf.yolo_skip(true); }
        }
        ObservedFrame {
            observation: Observation {
                mostly_black: true, evidence_stale: true,
                width: frame.w, height: frame.h, ..Observation::default()
            },
            fresh_ocr: false,
            fresh_yolo: false,
        }
    }

    pub(super) fn observe_detections(
        &mut self, frame: &Frame, vision: &mut Vision, frame_key: u64,
        enabled: bool, skip_pitch: bool,
    ) -> Result<DetectionRead, EngineError> {
        if !enabled { return Ok(DetectionRead::Disabled); }
        if self.last_detect_frame == Some(frame_key) {
            if let Some(perf) = &self.session_performance { perf.yolo_hit(); }
            return Ok(DetectionRead::Cached(self.last_detects.clone()));
        }
        if skip_pitch {
            if let Some(perf) = &self.session_performance { perf.yolo_skip(false); }
            return Ok(DetectionRead::Skipped);
        }
        let score_thresh = if self.cfg.yolo.score_threshold > 0.0 {
            self.cfg.yolo.score_threshold as f32
        } else {
            YOLO_DEFAULT_SCORE_THRESH
        };
        let iou_thresh = if self.cfg.yolo.nms_iou > 0.0 {
            self.cfg.yolo.nms_iou as f32
        } else {
            YOLO_DEFAULT_IOU_THRESH
        };
        let started = Instant::now();
        let result = vision.detect(&frame.as_bgra(), score_thresh, iou_thresh);
        self.last_yolo_cost = Some(started.elapsed());
        let mut detects = match result {
            Ok(detects) => {
                self.consecutive_yolo_timeouts = 0;
                detects
            }
            Err(e) => {
                let msg = e.to_string();
                if is_yolo_timeout_error(&msg) && self.consecutive_yolo_timeouts < MAX_SOFT_YOLO_TIMEOUTS {
                    self.consecutive_yolo_timeouts += 1;
                    self.last_detect_frame = None;
                    self.last_detects.clear();
                    self.last_ocr_at = None;
                    self.wait_watch.force_read = true;
                    self.diag_logs.push(format!("[感知] {msg}"));
                    return Ok(DetectionRead::Skipped);
                }
                return Err(EngineError::Inference(format!("YOLO 推理失败：{msg}")));
            }
        };
        let raw = detects.len();
        detects.retain(valid_box);
        if let Some(perf) = &self.session_performance {
            perf.yolo_rejected(raw - detects.len());
        }
        if let (Some(perf), Some(model)) = (&self.session_performance, &vision.yolo) {
            perf.yolo_stages([model.last_prep_ms, model.last_infer_ms, model.last_post_ms]);
        }
        self.last_detect_frame = Some(frame_key);
        self.last_detects.clone_from(&detects);
        Ok(DetectionRead::Fresh(detects))
    }
}

// Only normalized boxes from the nine shipped classes may influence a decision.
fn valid_box(d: &Detect) -> bool {
    crate::perception::is_finite_detect(d) && (0..9).contains(&d.c)
        && (0.0..=1.0).contains(&d.s) && d.w > 0.0 && d.h > 0.0
        && d.x < 1.0 && d.y < 1.0 && d.x + d.w > 0.0 && d.y + d.h > 0.0
}

#[test]
fn yolo_timeout_classification_and_soft_budget() {
    assert!(is_yolo_timeout_error("YOLO 超时 2005ms，已丢弃本帧，下次改用 CPU 双线程"));
    assert!(is_yolo_timeout_error("YOLO 超时 2010ms，已丢弃本帧，等待新帧"));
    assert!(!is_yolo_timeout_error("YOLO 会话未返回任何输出"));
    assert_eq!(MAX_SOFT_YOLO_TIMEOUTS, 3);
}

#[test]
fn reject_invalid_detections_before_cache() {
    let d = Detect { c: 8, s: 0.9, x: 0.1, y: 0.1, w: 0.1, h: 0.1 };
    assert!(valid_box(&d));
    for bad in [Detect { c: 9, ..d }, Detect { x: 1.1, ..d }, Detect { s: f32::NAN, ..d },
                Detect { w: 0.0, ..d }, Detect { y: -1.0, ..d }] {
        assert!(!valid_box(&bad));
    }
}
