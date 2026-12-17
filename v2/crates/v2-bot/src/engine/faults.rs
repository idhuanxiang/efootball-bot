//! A timeout, a cached image or a rebuilt session does not prove inference recovered.
use super::{BotEngine, EngineError};

#[derive(Default)]
pub(super) struct StepFaults {
    pub(super) count: u32,
    inference: u32,
    reload_pending: bool,
    reload_failed: bool,
    pub(super) reloads: u32,
}

impl BotEngine {
    pub(super) fn step_failure(&mut self, error: &EngineError) -> u64 {
        let faults = &mut self.step_faults;
        faults.count = faults.count.saturating_add(1);
        if matches!(error, EngineError::Inference(_)) {
            faults.inference = faults.inference.saturating_add(1);
            if faults.inference == 3 || (faults.inference == 6 && faults.reload_failed && faults.reloads == 1) {
                faults.reload_pending = true;
            }
        }
        if faults.count >= 10 {
            faults.reload_pending = false;
            self.stopped = true;
            self.task_completed = false;
            self.failure_dump_requested = true;
            self.stop_note = Some(format!(
                "捕获或识别连续失败 {} 次，已停止并请求保存诊断。最后一次错误为 {error}",
                faults.count
            ));
            return 0;
        }
        1000u64 << (faults.count - 1).min(3)
    }

    /// Call from the host outside the actual model construction. Only a fresh
    /// successful observation clears the failure budget, even after a reload.
    pub fn take_vision_reload_request(&mut self) -> bool {
        let take = !self.stopped && !self.paused && !self.step_interrupted()
            && std::mem::take(&mut self.step_faults.reload_pending);
        if take {
            self.step_faults.reloads += 1;
            self.step_faults.reload_failed = false;
        }
        take
    }

    /// Construction failure permits one later retry, never a reset of the stop budget.
    pub fn vision_reload_failed(&mut self) {
        self.step_faults.reload_failed = self.step_faults.reloads == 1;
    }

    pub(super) fn observed_live_frame(&mut self, fresh_ocr: bool, mostly_black: bool) {
        if fresh_ocr && !mostly_black {
            self.step_faults = StepFaults::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2_core::config::AppConfig;
    #[test]
    fn failed_reload_gets_one_more_attempt_without_resetting_the_stop_deadline() {
        let mut e = BotEngine::new(AppConfig::default());
        for n in 1..=10 {
            e.step_failure(&EngineError::Inference("simulated".into()));
            let requested = e.take_vision_reload_request();
            assert_eq!(requested, matches!(n, 3 | 6));
            if requested { e.vision_reload_failed(); }
            assert_eq!(e.is_stopped(), n == 10);
        }
    }

    #[test]
    fn timeouts_and_black_frames_do_not_renew_the_retry_budget() {
        let mut e = BotEngine::new(AppConfig::default());
        for n in 1..=10 {
            let wait = e.step_failure(&EngineError::Inference("simulated".into()));
            assert_eq!(
                wait,
                [1000, 2000, 4000, 8000, 8000, 8000, 8000, 8000, 8000, 0][n - 1]
            );
            assert_eq!(e.take_vision_reload_request(), n == 3);
            assert!(!e.take_vision_reload_request());
            e.observed_live_frame(false, false);
            e.observed_live_frame(true, true);
            if n == 3 {
                e.capture_rebound();
            }
            assert_eq!(e.is_stopped(), n == 10);
        }
        assert!(!e.task_completed());
        assert!(e.take_failure_dump_request());
        assert!(!e.take_failure_dump_request());
        assert!(e.take_stop_note().unwrap().contains("simulated"));
    }

    #[test]
    fn capture_errors_do_not_reload_models_and_real_inference_resets_the_budget() {
        let mut e = BotEngine::new(AppConfig::default());
        for _ in 0..5 {
            e.step_failure(&EngineError::Io(std::io::Error::other("test")));
            assert!(!e.take_vision_reload_request());
        }
        e.observed_live_frame(true, false);
        assert_eq!(e.step_faults.count, 0);
        for _ in 0..3 {
            e.step_failure(&EngineError::Inference("test".into()));
        }
        e.set_paused(true);
        assert!(!e.take_vision_reload_request());
        e.set_paused(false);
        assert!(e.take_vision_reload_request());
        e.observed_live_frame(true, false);
        assert_eq!(e.step_failure(&EngineError::Inference("test".into())), 1000);
        assert!(!e.take_vision_reload_request());
    }
}
