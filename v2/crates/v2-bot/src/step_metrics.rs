use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use v2_input::{PadSink, PadState};
use v2_vision::FrameCaptureSource;

use crate::match_brain::PageKind;

const WINDOW: usize = 128;
const MAX_GROUPS: usize = 24;
const STAGES: [&str; 9] = [
    "捕获", "OCR", "YOLO", "决策", "手柄提交", "执行", "画面帧龄", "整图OCR", "局部补读",
];
type Costs = [Option<Duration>; STAGES.len()];
type Group = (&'static str, &'static str, &'static str);

#[derive(Default)]
pub(crate) struct StepMetrics(BTreeMap<Group, VecDeque<Costs>>);

impl StepMetrics {
    pub(crate) fn record(&mut self, backend: &'static str, tier: &'static str, page: PageKind, costs: Costs) {
        let phase = match page {
            PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage => "定位",
            PageKind::InMatch => "比赛中",
            PageKind::FullTime => "结算",
            _ => "其他",
        };
        let key = (backend, tier, phase);
        if self.0.len() == MAX_GROUPS && !self.0.contains_key(&key) {
            return;
        }
        let window = self.0.entry(key).or_default();
        if window.len() == WINDOW {
            window.pop_front();
        }
        window.push_back(costs);
    }

    pub(crate) fn drain_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0)
            .into_iter()
            .map(|((backend, tier, phase), window)| {
                let mut line = format!("[性能分布] {backend} / {tier} / {phase}（最近 {} 拍）", window.len());
                for (index, stage) in STAGES.iter().enumerate() {
                    let mut values: Vec<_> = window.iter().filter_map(|costs| costs[index]).collect();
                    if !values.is_empty() {
                        values.sort_unstable();
                        let p50 = values[(values.len() - 1) / 2].as_secs_f64() * 1000.0;
                        let p95 = values[(values.len() * 95).div_ceil(100) - 1].as_secs_f64() * 1000.0;
                        line.push_str(&format!(" · {stage} n={} P50={p50:.2}ms P95={p95:.2}ms", values.len()));
                    }
                }
                line
            })
            .collect()
    }
}

/// Monotonic timings of the exact observation used by a decision.
/// No user text, pixels, paths, or network addresses are carried here.
#[derive(Clone, Copy)]
pub(crate) struct FrameTiming {
    pub(crate) seq: u64,
    pub(crate) captured: Option<Instant>,
    pub(crate) source: Option<FrameCaptureSource>,
    pub(crate) dequeued: Instant,
    pub(crate) inferred: Instant,
}

pub(crate) struct ActionTiming {
    pub(crate) origin: FrameTiming,
    pub(crate) pressed: Instant,
    pub(crate) released: Option<Instant>,
    pub(crate) scenario_transition: Option<&'static str>,
}

impl ActionTiming {
    pub(crate) fn is_post_input(&self, next: FrameTiming) -> bool {
        next.seq > self.origin.seq
            && next.source == Some(FrameCaptureSource::Native)
            && next.captured.is_some_and(|at| at >= self.released.unwrap_or(self.pressed))
    }

    /// A changed game screen is evidence of progress, not a controller receipt.
    pub(crate) fn render(&self, next: Option<FrameTiming>, reason: &str) -> String {
        fn ms(later: Instant, earlier: Option<Instant>) -> String {
            earlier.and_then(|t| later.checked_duration_since(t)).map_or_else(
                || "未测".to_owned(),
                |d| format!("{:.2}ms", d.as_secs_f64() * 1000.0),
            )
        }
        let source = match self.origin.source {
            Some(FrameCaptureSource::Native) => "原生帧时钟",
            Some(FrameCaptureSource::GdiCopyComplete) => "GDI复制完成",
            None => "无源时间戳",
        };
        let mut line = format!(
            "[决策] 时序 动作帧 #{} · {source} · 出帧→取到={} · 取到→识别={} · 识别→提交={} · 游戏消费=未测",
            self.origin.seq, ms(self.origin.dequeued, self.origin.captured),
            ms(self.origin.inferred, Some(self.origin.dequeued)),
            ms(self.pressed, Some(self.origin.inferred)),
        );
        if let Some(label) = self.scenario_transition {
            line.push_str(&format!(" · 路径={label}"));
        }
        if let Some(next) = next.filter(|&next| self.is_post_input(next)) {
            let at = next.captured.expect("verified source timestamp");
            if self.scenario_transition.is_some() {
                line.push_str(&format!(
                    " · 松键→首个已验证目标出帧={} · 目标出帧→取帧={} · 目标取帧→识别={}",
                    ms(at, self.released), ms(next.dequeued, Some(at)),
                    ms(next.inferred, Some(next.dequeued)),
                ));
            }
            line.push_str(&format!(
                " · 确认推进帧 #{} · 提交→推进出帧={} · 提交→识别到推进={}",
                next.seq, ms(at, Some(self.pressed)), ms(next.inferred, Some(self.pressed)),
            ));
        } else {
            line.push_str(&format!(" · 推进未证实（{reason}）"));
        }
        line
    }
}

pub(crate) struct MeasuredPad<'a> {
    pub(crate) sink: &'a mut dyn PadSink,
    pub(crate) submit: Duration,
    pub(crate) pressed_at: Option<Instant>,
    pub(crate) released_at: Option<Instant>,
    pub(crate) submitted: Option<(u64, Option<u64>)>,
}

impl PadSink for MeasuredPad<'_> {
    fn last_pad_sequence(&self) -> Option<u64> {
        self.sink.last_pad_sequence()
    }
    fn publish(&mut self, state: &PadState) {
        let start = Instant::now();
        let active = *state != PadState::neutral();
        let pressed_at_ms = active.then(crate::engine::now_ms);
        self.sink.publish(state);
        self.submit += start.elapsed();
        if active {
            self.pressed_at = Some(Instant::now());
            self.released_at = None;
            // Sample acceptance at the active publication boundary. A later
            // failed neutral release must not erase evidence that a press was sent.
            self.submitted = pressed_at_ms
                .filter(|_| self.sink.submission_evidence().is_none_or(|(accepted, _)| accepted))
                .map(|at| (at, self.sink.last_pad_sequence()));
        } else if self.pressed_at.is_some() && self.released_at.is_none() {
            self.released_at = Some(Instant::now());
        }
    }

    fn heartbeat(&mut self, now_ms: u64) {
        self.sink.heartbeat(now_ms);
    }

    fn panic_release(&mut self) {
        self.sink.panic_release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_press_receipt_survives_release_failure_but_not_rejected_press() {
        struct Sink { accepted: bool, allow_press: bool }
        impl PadSink for Sink {
            fn publish(&mut self, state: &PadState) {
                self.accepted = *state != PadState::neutral() && self.allow_press;
            }
            fn submission_evidence(&self) -> Option<(bool, Option<bool>)> {
                Some((self.accepted, None))
            }
            fn last_pad_sequence(&self) -> Option<u64> { Some(12) }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        let mut sink = Sink { accepted: false, allow_press: true };
        let mut measured = MeasuredPad {
            sink: &mut sink, submit: Duration::ZERO, pressed_at: None, released_at: None, submitted: None,
        };
        measured.publish(&PadState::neutral().with_button(1));
        let receipt = measured.submitted.expect("actual non-neutral submission");
        assert_eq!(receipt.1, Some(12));
        assert!(receipt.0 > 0);
        measured.publish(&PadState::neutral());
        assert_eq!(measured.submitted, Some(receipt));
        let mut rejected = Sink { accepted: false, allow_press: false };
        let mut measured = MeasuredPad {
            sink: &mut rejected, submit: Duration::ZERO, pressed_at: None, released_at: None, submitted: None,
        };
        measured.publish(&PadState::neutral().with_button(1));
        assert!(measured.submitted.is_none());
    }

    #[test]
    fn action_timing_requires_real_post_release_frame_and_never_claims_consumption() {
        let base = Instant::now();
        let add = |ms| base + Duration::from_millis(ms);
        let origin = FrameTiming { seq: 6, captured: Some(base), source: Some(FrameCaptureSource::Native), dequeued: add(5), inferred: add(30) };
        let action = ActionTiming { origin, pressed: add(32), released: Some(add(155)), scenario_transition: Some("每周活动介绍页 → 入场") };
        let old = FrameTiming { seq: 7, captured: Some(add(100)), source: Some(FrameCaptureSource::Native), dequeued: add(160), inferred: add(180) };
        assert!(!action.is_post_input(old));
        assert!(!action.is_post_input(FrameTiming { captured: None, ..old }));
        let valid = FrameTiming { captured: Some(add(160)), ..old };
        assert!(!action.is_post_input(FrameTiming { source: Some(FrameCaptureSource::GdiCopyComplete), ..valid }));
        assert!(action.is_post_input(valid));
        let line = action.render(Some(valid), "");
        assert!(line.contains("出帧→取到=5.00ms"));
        assert!(line.contains("提交→识别到推进=148.00ms"));
        assert!(line.contains("路径=每周活动介绍页 → 入场"));
        assert!(line.contains("松键→首个已验证目标出帧=5.00ms"));
        assert!(line.contains("目标出帧→取帧=0.00ms"));
        assert!(line.contains("目标取帧→识别=20.00ms"));
        assert!(line.contains("游戏消费=未测"));
        assert!(action.render(Some(old), "旧帧").contains("推进未证实"));
    }

    #[test]
    fn percentiles_exclude_skipped_inference_and_separate_groups() {
        let mut metrics = StepMetrics::default();
        for ms in 1..=20 {
            metrics.record("wgc", "Tiny", PageKind::MainMenu, [
                Some(Duration::from_millis(ms)), None, None, None, None, None,
                None, None, None,
            ]);
        }
        metrics.record("dxgi", "Small", PageKind::InMatch, [
            None, Some(Duration::from_millis(42)), None, None, None, None, None, None, None,
        ]);
        let lines = metrics.drain_lines();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("dxgi / Small / 比赛中"));
        assert!(lines[0].contains("OCR n=1 P50=42.00ms P95=42.00ms"));
        assert!(lines[1].contains("捕获 n=20 P50=10.00ms P95=19.00ms"));
        assert!(!lines[1].contains("OCR n="));
        assert!(metrics.drain_lines().is_empty());
    }
}
