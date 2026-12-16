//! Capture quality and detection scheduling. Never carry boxes across transitions.
use super::*;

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
        let mut detects = result.map_err(|e| EngineError::Inference(format!("YOLO 推理失败：{e}")))?;
        detects.retain(crate::perception::is_finite_detect);
        if let (Some(perf), Some(model)) = (&self.session_performance, &vision.yolo) {
            perf.yolo_stages([model.last_prep_ms, model.last_infer_ms, model.last_post_ms]);
        }
        self.last_detect_frame = Some(frame_key);
        self.last_detects = detects.clone();
        Ok(DetectionRead::Fresh(detects))
    }
}
