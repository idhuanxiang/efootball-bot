use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use v2_input::{PadSink, PadState};

use crate::match_brain::PageKind;

const WINDOW: usize = 128;
const MAX_GROUPS: usize = 24;
const STAGES: [&str; 6] = ["捕获", "OCR", "YOLO", "决策", "手柄提交", "执行"];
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

pub(crate) struct MeasuredPad<'a> {
    pub(crate) sink: &'a mut dyn PadSink,
    pub(crate) submit: Duration,
    pub(crate) pressed_at: Option<Instant>,
}

impl PadSink for MeasuredPad<'_> {
    fn publish(&mut self, state: &PadState) {
        let start = Instant::now();
        self.sink.publish(state);
        self.submit += start.elapsed();
        if *state != PadState::neutral() {
            self.pressed_at = Some(Instant::now());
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
    fn percentiles_exclude_skipped_inference_and_separate_groups() {
        let mut metrics = StepMetrics::default();
        for ms in 1..=20 {
            metrics.record("wgc", "Tiny", PageKind::MainMenu, [
                Some(Duration::from_millis(ms)), None, None, None, None, None,
            ]);
        }
        metrics.record("dxgi", "Small", PageKind::InMatch, [
            None, Some(Duration::from_millis(42)), None, None, None, None,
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
