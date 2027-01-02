//! Capture quality and detection scheduling. Never carry boxes across transitions.
use super::*;

pub(super) const MAX_SOFT_YOLO_TIMEOUTS: u32 = 3;

pub(super) enum DetectionRead {
    Disabled,
    Skipped,
    TimedOut,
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

    pub(super) fn yolo_thresholds(&self) -> (f32, f32) {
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
        (score_thresh, iou_thresh)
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
        let (score_thresh, iou_thresh) = self.yolo_thresholds();
        let started = Instant::now();
        let result = vision.detect(&frame.as_bgra(), score_thresh, iou_thresh);
        self.costs.yolo = Some(started.elapsed());
        let read = self.handle_detection_result(frame_key, result)?;
        if matches!(read, DetectionRead::Fresh(_)) {
            if let (Some(perf), Some(model)) = (&self.session_performance, &vision.yolo) {
                perf.yolo_stages([model.last_prep_ms, model.last_infer_ms, model.last_post_ms]);
            }
        }
        Ok(read)
    }

    pub(super) fn handle_detection_result(
        &mut self,
        frame_key: u64,
        result: Result<Vec<Detect>, Box<dyn std::error::Error>>,
    ) -> Result<DetectionRead, EngineError> {
        self.pending_samples[0] = self.costs.yolo.map(|elapsed| InferenceSample {
            elapsed, failed: result.is_err(),
        });
        let mut detects = match result {
            Ok(detects) => {
                if let Some(perf) = &self.session_performance { perf.yolo_success(); }
                self.consecutive_yolo_timeouts = 0;
                detects
            }
            Err(e) => {
                self.last_detect_frame = None;
                self.last_detects.clear();
                let timeout = e.is::<v2_vision::YoloTimeoutError>();
                let escalated = self.consecutive_yolo_timeouts >= MAX_SOFT_YOLO_TIMEOUTS;
                if timeout {
                    if let Some(perf) = &self.session_performance { perf.yolo_timeout(escalated); }
                }
                if timeout && !escalated {
                    self.consecutive_yolo_timeouts += 1;
                    self.wait_watch.force_read = true;
                    self.diag_logs.push(format!("[感知] {e}"));
                    return Ok(DetectionRead::TimedOut);
                }
                return Err(EngineError::Inference(format!("YOLO 推理失败：{e}")));
            }
        };
        let raw = detects.len();
        detects.retain(valid_box);
        if let Some(perf) = &self.session_performance {
            perf.yolo_rejected(raw - detects.len());
        }
        self.last_detect_frame = Some(frame_key);
        self.last_detects.clone_from(&detects);
        Ok(DetectionRead::Fresh(detects))
    }
}

// Only normalized boxes from the nine shipped classes may influence a decision.
fn valid_box(d: &Detect) -> bool {
    crate::perception::valid_live_detect(d)
}

#[test]
fn yolo_timeout_error_downcasts_without_string_matching() {
    let err: Box<dyn std::error::Error> = Box::new(v2_vision::YoloTimeoutError {
        elapsed_ms: 2005,
        reducing_threads: true,
    });
    assert!(err.is::<v2_vision::YoloTimeoutError>());
    assert!(err.to_string().contains("2005ms"));
    let other: Box<dyn std::error::Error> = "YOLO 会话未返回任何输出".into();
    assert!(!other.is::<v2_vision::YoloTimeoutError>());
    assert_eq!(MAX_SOFT_YOLO_TIMEOUTS, 3);
}

#[test]
fn four_consecutive_yolo_timeouts_escalate_and_success_resets_budget() {
    let mut engine = BotEngine::new(AppConfig::default());
    let timeout = || -> Result<Vec<Detect>, Box<dyn std::error::Error>> {
        Err(Box::new(v2_vision::YoloTimeoutError {
            elapsed_ms: 2005,
            reducing_threads: false,
        }))
    };

    engine.last_detect_frame = Some(99);
    engine.last_detects.push(Detect { c: crate::match_brain::CLASS_MAIN_MENU, s: 0.8, x: 0.1, y: 0.1, w: 0.5, h: 0.5 });
    // Frame 100 has fresh OCR; first 3 YOLO timeouts return TimedOut without making OCR stale.
    engine.last_ocr_frame = Some(100);
    for _ in 0..3 {
        let read = engine.handle_detection_result(100, timeout()).unwrap();
        assert!(matches!(read, DetectionRead::TimedOut));
        assert!(engine.last_detect_frame.is_none() && engine.last_detects.is_empty());
        assert!(!engine.evidence_is_stale(100, false));
    }
    // If OCR is stale (missing/old frame), evidence_is_stale still reports true.
    assert!(engine.evidence_is_stale(101, false));

    // 4th consecutive timeout escalates to EngineError::Inference.
    engine.costs.yolo = Some(Duration::from_secs(2));
    let err = engine.handle_detection_result(100, timeout());
    assert!(matches!(err, Err(EngineError::Inference(_))));
    assert_eq!(engine.take_inference_samples(), [
        Some(InferenceSample { elapsed: Duration::from_secs(2), failed: true }), None,
    ]);
    assert_eq!(engine.take_inference_samples(), [None, None]);

    // A successful detection resets the soft timeout counter.
    let ok = engine.handle_detection_result(100, Ok(Vec::new())).unwrap();
    assert!(matches!(ok, DetectionRead::Fresh(_)));
    assert_eq!(engine.consecutive_yolo_timeouts, 0);
    let read_again = engine.handle_detection_result(101, timeout()).unwrap();
    assert!(matches!(read_again, DetectionRead::TimedOut));
}

#[test]
fn reject_invalid_detections_before_cache() {
    let d = Detect { c: 10, s: 0.9, x: 0.1, y: 0.1, w: 0.1, h: 0.1 };
    assert!(valid_box(&d));
    for bad in [Detect { c: 11, ..d }, Detect { x: 1.1, ..d }, Detect { s: f32::NAN, ..d },
                Detect { w: 0.0, ..d }, Detect { y: -1.0, ..d }] {
        assert!(!valid_box(&bad));
    }
}

#[test]
fn release_replay_yolo_recovery_needs_real_detection_after_reload() {
    let mut engine = BotEngine::new(AppConfig::default());
    let perf = std::sync::Arc::new(crate::session_perf::SessionPerformance::default());
    perf.capture(Duration::from_millis(2), true);
    engine.session_performance = Some(perf.clone());
    for i in 0..4 {
        let result = engine.handle_detection_result(22, Err(Box::new(v2_vision::YoloTimeoutError {
            elapsed_ms: 2000, reducing_threads: false,
        })));
        assert_eq!(result.is_err(), i == 3);
    }
    engine.vision_reloaded("cpu".to_owned());
    assert!(engine.evidence_is_stale(22, true));
    assert!(perf.render().unwrap().contains("YOLO 超时 4 次，其中上报引擎 1 次，连续超时后恢复检测 0 次"));
    for key in [23,24] { engine.handle_detection_result(key, Ok(vec![])).unwrap(); }
    assert!(perf.render().unwrap().contains("连续超时后恢复检测 1 次"));
}
