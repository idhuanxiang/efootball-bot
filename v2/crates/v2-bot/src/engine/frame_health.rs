//! Slow-frame policy and staged recovery. No input is emitted here.
use super::*;

#[derive(Default)]
pub(super) struct LatencyState {
    slow: u32,
    overdue: u32,
}

impl BotEngine {
    pub(super) fn review_frame_health(
        &mut self,
        obs: &mut Observation,
        mostly_black: bool,
        elapsed: Duration,
    ) {
        if !mostly_black {
            match evaluate_slow_frame_discard(
                elapsed,
                &mut self.latency.slow,
                &mut self.latency.overdue,
            ) {
                SlowFrameVerdict::Normal => {}
                SlowFrameVerdict::Discard => {
                    obs.evidence_stale = true;
                    self.last_ocr_at = None;
                    self.last_detect_frame = None;
                    self.wait_watch.force_read = true;
                    self.diag_logs.push(format!(
                        "[感知] 本帧耗时 {}ms，丢弃过期决策并重新取帧",
                        elapsed.as_millis()
                    ));
                }
                SlowFrameVerdict::ProceedAfterLimit => {
                    obs.slow_frame_degraded = true;
                    self.diag_logs.push(format!(
                        "[感知] 连续多帧耗时在 3~5 秒内（{}ms），允许低风险推进",
                        elapsed.as_millis()
                    ));
                }
                SlowFrameVerdict::DiscardOverdue => {
                    obs.evidence_stale = true;
                    self.last_ocr_at = None;
                    self.last_detect_frame = None;
                    self.wait_watch.force_read = true;
                    let note = if self.latency.overdue >= 3 {
                        "（持续超时，建议切换 Tiny 档或开启桌面流畅优先）"
                    } else {
                        ""
                    };
                    self.diag_logs.push(format!(
                        "[感知] 本帧耗时 {}ms 超过 5 秒上限，丢弃过期帧并重新捕获{note}",
                        elapsed.as_millis()
                    ));
                }
            }
        }
        let stale = obs.evidence_stale && !mostly_black && !self.steady_observation_skipped
            && !self.session.paused && !self.collection_guard && !self.cfg.dry_run;
        let stage = self.stale_watch.update(stale, Instant::now());
        if stage > 0 {
            let reason = match stage {
                1 => "强制重读当前帧",
                2 => {
                    self.static_ocr_pixels = None;
                    self.last_ocr_frame = None;
                    self.last_ocr_at = None;
                    "清除菜单缓存"
                }
                3 => "复核当前画面弱标签",
                4 => "等待新证据后再推进",
                5 => {
                    self.progress.reopen_pending = true;
                    "请求重建捕获"
                }
                _ => {
                    self.stop_for_fault("画面连续 20 秒与识别结果不一致，已停止并请求保存诊断".into());
                    "恢复超时"
                }
            };
            self.diag_logs.push(format!("[识别过期] {reason}"));
        }
    }
}

const MAX_CONSECUTIVE_SLOW_DISCARDS: u32 = 2;
const SLOW_FRAME_FLOOR: Duration = Duration::from_secs(3);
const SLOW_FRAME_CEILING: Duration = Duration::from_secs(5);

/// The initial OCR health check is not the final input admission gate:
/// fragment OCR and decision enrichment also consume the same frame budget.
pub(super) fn input_evidence_expired(origin: Instant, now: Instant) -> bool {
    now.checked_duration_since(origin).is_none_or(|age| age > SLOW_FRAME_CEILING)
}

#[test]
fn final_input_age_includes_fragment_review_and_capture_queue() {
    let start = Instant::now();
    let first = start + Duration::from_millis(2800);
    assert!(!input_evidence_expired(start, first));
    assert!(input_evidence_expired(start, first + Duration::from_millis(2500)));
    assert!(!input_evidence_expired(start, start + Duration::from_secs(5)));
    assert!(input_evidence_expired(start, start + Duration::from_millis(5001)));
    assert!(input_evidence_expired(first, start));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlowFrameVerdict {
    Normal,
    Discard,
    ProceedAfterLimit,
    DiscardOverdue,
}

fn evaluate_slow_frame_discard(
    elapsed: Duration,
    consecutive_slow: &mut u32,
    consecutive_overdue: &mut u32,
) -> SlowFrameVerdict {
    if elapsed < SLOW_FRAME_FLOOR {
        *consecutive_slow = 0;
        *consecutive_overdue = 0;
        SlowFrameVerdict::Normal
    } else if elapsed > SLOW_FRAME_CEILING {
        *consecutive_slow = 0;
        *consecutive_overdue = consecutive_overdue.saturating_add(1);
        SlowFrameVerdict::DiscardOverdue
    } else {
        *consecutive_overdue = 0;
        if *consecutive_slow < MAX_CONSECUTIVE_SLOW_DISCARDS {
            *consecutive_slow += 1;
            SlowFrameVerdict::Discard
        } else {
            *consecutive_slow = 0;
            SlowFrameVerdict::ProceedAfterLimit
        }
    }
}

#[cfg(test)]
mod slow_frame_tests {
    use super::{evaluate_slow_frame_discard, SlowFrameVerdict};
    use std::time::Duration;

    #[test]
    fn bounds_consecutive_slow_discards_and_always_discards_overdue_frames() {
        let mut slow_count = 0;
        let mut overdue_count = 0;
        let slow = Duration::from_millis(3500);
        let ceiling = Duration::from_secs(5);
        let overdue_30s = Duration::from_secs(30);
        let overdue_100s = Duration::from_secs(100);
        let fast = Duration::from_millis(400);

        // 3..=5s: 2 discards then 1 low-risk proceed.
        assert_eq!(
            evaluate_slow_frame_discard(slow, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::Discard
        );
        assert_eq!(
            evaluate_slow_frame_discard(ceiling, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::Discard
        );
        assert_eq!(
            evaluate_slow_frame_discard(slow, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::ProceedAfterLimit
        );
        assert_eq!(slow_count, 0);

        // >5s (e.g. 30s / 100s) is NEVER allowed to proceed, even after consecutive slow frames.
        assert_eq!(
            evaluate_slow_frame_discard(slow, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::Discard
        );
        assert_eq!(
            evaluate_slow_frame_discard(slow, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::Discard
        );
        assert_eq!(
            evaluate_slow_frame_discard(overdue_30s, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::DiscardOverdue
        );
        assert_eq!(overdue_count, 1);
        assert_eq!(
            evaluate_slow_frame_discard(overdue_100s, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::DiscardOverdue
        );
        assert_eq!(overdue_count, 2);

        // Fast frame resets both counters.
        assert_eq!(
            evaluate_slow_frame_discard(fast, &mut slow_count, &mut overdue_count),
            SlowFrameVerdict::Normal
        );
        assert_eq!((slow_count, overdue_count), (0, 0));
    }
}

#[test]
fn rebound_cannot_inherit_a_slow_frame_allowance() {
    let mut engine = BotEngine::new(AppConfig::default());
    let mut obs = Observation::default();
    for _ in 0..2 {
        engine.review_frame_health(&mut obs, false, Duration::from_secs(4));
        assert!(obs.evidence_stale);
    }
    engine.capture_rebound();
    let mut next = Observation::default();
    engine.review_frame_health(&mut next, false, Duration::from_secs(4));
    assert!(next.evidence_stale && !next.slow_frame_degraded);
}
