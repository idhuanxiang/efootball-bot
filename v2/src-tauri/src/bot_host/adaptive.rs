use std::time::{Duration, Instant};
use v2_bot::engine::InferenceSample;

#[derive(Default)]
struct Window {
    ms: [u64; 20],
    len: usize,
    failures: u8,
    pending: bool,
    last: Option<Instant>,
    retry: Option<Instant>,
    retried: bool,
    disabled: bool,
}

impl Window {
    fn clear_samples(&mut self) {
        self.len = 0;
        self.failures = 0;
        self.last = None;
        self.pending = false;
    }

    fn record(&mut self, now: Instant, sample: Option<InferenceSample>) {
        if self.last.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_secs(30)) {
            self.clear_samples();
        }
        let Some(sample) = sample else { return };
        self.last = Some(now);
        self.pending = true;
        if sample.failed {
            self.failures = self.failures.saturating_add(1);
            // Fast errors must never count towards a stable CPU retry.
            self.len = 0;
        } else {
            self.failures = 0;
            self.ms[self.len % self.ms.len()] = sample.elapsed.as_millis() as u64;
            self.len += 1;
        }
    }

    fn reason(&self, cpu: bool, now: Instant, limit: u64) -> Option<String> {
        if !cpu && self.failures >= 3 {
            return Some(format!("连续 {} 次推理失败或超时", self.failures));
        }
        if self.len < self.ms.len() { return None; }
        let mut sorted = self.ms;
        sorted.sort_unstable();
        let (median, tail) = (sorted[9], sorted[18]);
        let change = if cpu {
            tail < limit && self.retry.is_some_and(|t| now >= t)
        } else {
            // Five severe stalls in twenty real calls can hide behind a fast median.
            median >= limit || sorted[15] >= limit * 3
        };
        change.then(|| format!("P50={median}ms P95={tail}ms"))
    }
}

#[derive(Default)]
pub(super) struct Adaptive {
    windows: [Window; 2],
    pub cpu: [bool; 2],
}

impl Adaptive {
    pub fn observe(
        &mut self, now: Instant, samples: [Option<InferenceSample>; 2],
        enabled: [bool; 2], idle: bool,
    ) -> Option<([bool; 2], String)> {
        let mut next = self.cpu;
        let mut reasons = String::new();
        for (i, w) in self.windows.iter_mut().enumerate() {
            if !enabled[i] || w.disabled { continue; }
            w.record(now, samples[i]);
            // Keep busy samples until the first safe gap. A timer alone
            // cannot trigger a GPU retry on a frozen or inactive capture.
            if !idle || !w.pending { continue; }
            w.pending = false;
            if self.cpu[i] && w.retry.is_none_or(|at| now < at) { continue; }
            if let Some(reason) = w.reason(self.cpu[i], now, [120, 200][i]) {
                next[i] = !self.cpu[i];
                let name = ["YOLO", "OCR"][i];
                let target = if next[i] { "CPU" } else { "GPU" };
                reasons.push_str(&format!(" {name} {reason} → {target}"));
            }
        }
        (next != self.cpu).then_some((next, reasons))
    }

    // The old sessions stay active until the candidate has actually loaded.
    pub fn finish(&mut self, now: Instant, target: [bool; 2], loaded: bool) {
        for (i, w) in self.windows.iter_mut().enumerate() {
            if loaded { w.clear_samples(); }
            if target[i] == self.cpu[i] { continue; }
            if !loaded {
                w.disabled = true;
                continue;
            }
            if target[i] {
                if !w.retried { w.retry = Some(now + Duration::from_secs(120)); }
            } else {
                w.retried = true;
                w.retry = None;
            }
            self.cpu[i] = target[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_needs_new_evidence_and_survives_busy_frames() {
        let mut a = Adaptive::default();
        let now = Instant::now();
        a.finish(now, [true, false], true);
        let fast = Some(InferenceSample { elapsed: Duration::from_millis(20), failed: false });
        for _ in 0..20 {
            assert!(a.observe(now + Duration::from_secs(119), [fast, None], [true; 2], true).is_none());
        }
        let later = now + Duration::from_secs(121);
        assert!(a.observe(later, [None; 2], [true; 2], true).is_none());
        assert!(a.observe(later, [fast, None], [true; 2], false).is_none());
        assert_eq!(a.observe(later, [None; 2], [true; 2], true).unwrap().0, [false; 2]);
    }

    #[test]
    fn isolated_spikes_manual_devices_and_one_retry() {
        let mut a = Adaptive::default();
        let now = Instant::now();
        let fast = Some(InferenceSample { elapsed: Duration::from_millis(10), failed: false });
        let slow = Some(InferenceSample { elapsed: Duration::from_millis(300), failed: false });
        for _ in 0..19 { assert!(a.observe(now, [fast, slow], [true,false], true).is_none()); }
        assert!(a.observe(now, [slow,slow], [true,false], true).is_none());
        for _ in 0..20 { assert!(a.observe(now, [slow,None], [true,true], false).is_none()); }
        let next = a.observe(now, [slow,None], [true,true], true).unwrap().0;
        a.finish(now, next, true);
        assert_eq!(a.cpu, [true,false]);
        for _ in 0..20 { assert!(a.observe(now, [fast,None], [true,true], true).is_none()); }
        // Samples from before a long idle period cannot justify a GPU retry.
        let later = now + Duration::from_secs(121);
        for _ in 0..19 {
            assert!(a.observe(later, [fast,None], [true,true], true).is_none());
        }
        let next = a.observe(later, [fast,None], [true,true], true).unwrap().0;
        a.finish(later, next, true);
        assert_eq!(a.cpu, [false,false]);
        for _ in 0..19 { a.observe(later, [slow,None], [true,true], true); }
        let next = a.observe(later, [slow,None], [true,true], true).unwrap().0;
        a.finish(later, next, true);
        for _ in 0..30 { assert!(a.observe(later + Duration::from_secs(180), [fast,None], [true,true], true).is_none()); }
    }

    #[test]
    fn failed_attempts_are_independent_and_only_switch_between_actions() {
        let now = Instant::now();
        let failed = Some(InferenceSample { elapsed: Duration::from_secs(2), failed: true });
        let mut a = Adaptive::default();
        for _ in 0..3 {
            assert!(a.observe(now, [failed, None], [true; 2], false).is_none());
        }
        let target = a.observe(now, [None; 2], [true; 2], true).unwrap().0;
        assert_eq!(target, [true, false]);
        a.finish(now, target, false);
        assert_eq!(a.cpu, [false; 2]);
        for _ in 0..2 {
            assert!(a.observe(now, [failed, failed], [true; 2], true).is_none());
        }
        assert_eq!(a.observe(now, [failed, failed], [true; 2], true).unwrap().0, [false, true]);
    }

    #[test]
    fn frequent_tail_stalls_trigger_only_the_affected_auto_engine() {
        let now = Instant::now();
        for spikes in [1, 4, 5] {
            let mut a = Adaptive::default();
            let mut change = None;
            for n in 0..20 {
                let cost = |ms| Some(InferenceSample {
                    elapsed: Duration::from_millis(ms), failed: false,
                });
                change = a.observe(now, [cost(if n < spikes { 400 } else { 5 }), cost(35)], [true; 2], true);
            }
            assert_eq!(change.map(|c| c.0), (spikes == 5).then_some([true, false]));
        }
    }

    #[test]
    fn separated_errors_and_manual_choices_never_force_a_switch() {
        let mut a = Adaptive::default();
        let error = Some(InferenceSample { elapsed: Duration::from_secs(2), failed: true });
        let ok = Some(InferenceSample { elapsed: Duration::from_millis(20), failed: false });
        let mut now = Instant::now();
        for sample in [error, error, ok, error, error] {
            assert!(a.observe(now, [sample, error], [true, false], true).is_none());
        }
        now += Duration::from_secs(31);
        assert!(a.observe(now, [error; 2], [true, false], true).is_none());
    }
}
