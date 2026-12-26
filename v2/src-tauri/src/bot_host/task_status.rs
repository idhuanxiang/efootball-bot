//! Status snapshots never acquire the engine lock from a UI polling request.
use super::*;

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct TaskStatus {
    pub pre_match: Option<&'static str>,
    /// Current pressure sources (system CPU, DirectML YOLO, DirectML OCR).
    /// No sample during collection or while paused.
    pub pressure_sources: Option<[bool; 3]>,
    /// Peak successful inference call in milliseconds, ordered YOLO, OCR.
    pub inference_peak_ms: [u64; 2],
    pub completed: u32,
    pub key_completed: u32,
    pub target: u32,
    pub key_target: u32,
    pub capture_attempts: u32,
    pub capture_reason: Option<&'static str>,
    pub recovery: Option<(&'static str, u32)>,
    pub initial_completed: u32,
    pub started_ms: Option<u64>,
    pub last_completed_ms: Option<u64>,
    pub paused_ms: u64,
    #[serde(skip)]
    pause_started_ms: Option<u64>,
    #[serde(skip)]
    scenario: Option<&'static str>,
}

#[cfg(any(windows, test))]
pub(super) struct TaskSample {
    pre_match: Option<&'static str>,
    inference_ms: [u64; 2],
    scenario: Option<&'static str>,
    counts: (u32, u32),
    limits: (i32, i32),
    recovery: Option<(&'static str, u32)>,
}

#[cfg(windows)]
impl TaskSample {
    pub(super) fn read(engine: &BotEngine, inference_ms: [u64; 2]) -> Self {
        let module = engine.active_scenario_id().and_then(find_module);
        Self {
            pre_match: engine.pre_match_status(), inference_ms,
            scenario: module.map(|m| m.id),
            counts: engine.task_counts(),
            limits: module.and_then(|m| m.resume_limits(engine.config())).unwrap_or_default(),
            recovery: engine.recovery_status(),
        }
    }
}

#[cfg(any(windows, test))]
impl TaskStatus {
    /// A queue snapshot must carry the task identity from the same engine
    /// sample. It may be consumed after one or more handoff events are drained.
    pub(super) fn counts_for(&self, scenario: Option<&str>) -> Option<(u32, u32)> {
        (scenario.is_some() && self.scenario == scenario)
            .then_some((self.completed, self.key_completed))
    }

    pub(super) fn begin_capture(&mut self) {
        self.capture_attempts = self.capture_attempts.saturating_add(1);
    }

    pub(super) fn finish_capture(&mut self) {
        self.capture_attempts = 0;
        self.capture_reason = None;
    }

    pub(super) fn update(&mut self, sample: TaskSample, paused: bool) {
        let now_ms = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as u64);
        if self.started_ms.is_none() || self.scenario != sample.scenario {
            self.inference_peak_ms = [0; 2];
            self.scenario = sample.scenario;
            self.initial_completed = sample.counts.0;
            self.started_ms = now_ms;
            self.last_completed_ms = None;
            self.paused_ms = 0;
            self.pause_started_ms = if paused { now_ms } else { None };
        } else {
            if paused && self.pause_started_ms.is_none() {
                self.pause_started_ms = now_ms;
            } else if !paused {
                if let Some(start) = self.pause_started_ms.take() {
                    if let Some(now) = now_ms {
                        self.paused_ms = self.paused_ms.saturating_add(now.saturating_sub(start));
                    }
                }
            }
            if sample.counts.0 > self.completed {
                self.last_completed_ms = now_ms;
            }
        }
        (self.completed, self.key_completed) = sample.counts;
        self.target = sample.limits.0.max(0) as u32;
        self.key_target = sample.limits.1.max(0) as u32;
        self.pre_match = sample.pre_match;
        for (peak, ms) in self.inference_peak_ms.iter_mut().zip(sample.inference_ms) {
            *peak = (*peak).max(ms);
        }
        self.recovery = sample.recovery;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_counts_are_bound_to_the_sampled_task_across_handoff() {
        let mut status = TaskStatus::default();
        assert_eq!(status.counts_for(None), None);
        assert_eq!(status.counts_for(Some("intl")), None);
        let sample = |scenario: &'static str, counts| TaskSample {
            pre_match: None, inference_ms: [0; 2], scenario: Some(scenario),
            counts, limits: (10, 0), recovery: None,
        };
        status.update(sample("intlweekly", (5, 0)), false);
        let old = status;
        status.update(sample("intl", (1, 0)), false);
        // A poll can see both completion of the old task and progress of the new task.
        assert_eq!(status.counts_for(Some("intlweekly")), None);
        assert_eq!(status.counts_for(Some("intl")), Some((1, 0)));
        assert_eq!(old.counts_for(Some("intl")), None);
        assert_eq!(old.counts_for(Some("intlweekly")), Some((5, 0)));
        assert_eq!(status.counts_for(None), None);
    }

    #[test]
    fn handoff_does_not_bill_resumed_matches_or_keep_old_review() {
        let mut task = TaskStatus::default();
        let sample = |done| TaskSample {
            pre_match: Some("检查"), inference_ms: [23, 40],
            scenario: Some("intl"), counts: (done, 2), limits: (12, 4),
            recovery: Some(("menu_review", 3)),
        };
        task.update(sample(7), false);
        assert!(task.last_completed_ms.is_none());
        task.begin_capture();
        task.capture_reason = Some("等待游戏窗口");
        task.begin_capture();
        task.update(sample(8), true);
        assert!(task.last_completed_ms.is_some());
        assert_eq!((task.initial_completed, task.completed, task.capture_attempts), (7, 8, 2));
        assert_eq!(task.inference_peak_ms, [23, 40]);
        task.finish_capture();
        task.update(TaskSample {
            pre_match: None, inference_ms: [0; 2],
            scenario: Some("intlweekly"), counts: (0, 0), limits: (-1, 0), recovery: None,
        }, false);
        assert!(task.last_completed_ms.is_none());
        assert_eq!(task.pre_match, None);
        assert_eq!(task.inference_peak_ms, [0, 0]);
        assert_eq!(task.paused_ms, 0);
        assert_eq!((task.initial_completed, task.target, task.key_target), (0, 0, 0));
        assert_eq!((task.capture_attempts, task.recovery), (0, None));
        assert!(task.capture_reason.is_none());
    }
}
