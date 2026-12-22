use std::time::{Duration, Instant};
use v2_bot::engine::InferenceSample;

/// Sample at most once per two seconds. A transient spike or missing counters
/// cannot slow down navigation. DirectML pressure uses actual inference latency.
/// Uses hysteresis and a minimum recovery cooldown so load doesn't oscillate.
#[derive(Default)]
pub(super) struct Load {
    last: Option<Instant>,
    cpu: Option<(u64, u64)>,
    hot: u8,
    cool: u8,
    busy_since: Option<Instant>,
    dml: [u8; 2],
    observed: [Option<Instant>; 2],
}

const MIN_BUSY_HOLD: Duration = Duration::from_secs(6);

impl Load {
    #[cfg(windows)]
    pub(super) fn sample(&mut self, now: Instant) -> bool {
        if self.last.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(2)) {
            self.last = Some(now);
            use windows::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
            // SAFETY: the API writes three non-overlapping stack values synchronously.
            let ok = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_ok();
            self.record_cpu_at(now, ok.then(|| (ticks(idle), ticks(kernel) + ticks(user))));
        }
        self.busy(now)
    }

    #[cfg(test)]
    fn record_cpu(&mut self, values: Option<(u64, u64)>) {
        self.record_cpu_at(Instant::now(), values);
    }

    fn record_cpu_at(&mut self, now: Instant, values: Option<(u64, u64)>) {
        if values.is_none() {
            self.cpu = None;
            self.hot = 0;
            self.cool = 0;
            self.busy_since = None;
            return;
        }
        let high = self.cpu.zip(values).is_some_and(|((idle, total), (i, t))|
            i >= idle && t > total && (i - idle) <= (t - total) / 10);
        self.cpu = values;
        if high {
            self.hot = (self.hot + 1).min(2);
            self.cool = 0;
            if self.hot >= 2 && self.busy_since.is_none() {
                self.busy_since = Some(now);
            }
        } else if self.hot >= 2 {
            // Hysteresis: require sustained cool samples and minimum cooldown.
            self.cool = (self.cool + 1).min(2);
            let held = self.busy_since.is_none_or(|t| now.saturating_duration_since(t) >= MIN_BUSY_HOLD);
            if self.cool >= 2 && held {
                self.hot = 0;
                self.cool = 0;
                self.busy_since = None;
            }
        } else {
            self.hot = 0;
            self.cool = 0;
            self.busy_since = None;
        }
    }

    pub(super) fn record_gpu(&mut self, now: Instant, index: usize, elapsed: Duration) {
        let consecutive = self.observed[index].is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(12));
        self.observed[index] = Some(now);
        self.dml[index] = if elapsed < Duration::from_millis(100) { 0 }
            else if consecutive { (self.dml[index] + 1).min(2) } else { 1 };
    }

    pub(super) fn pressure_level(&self, now: Instant) -> u8 {
        let cpu_hot = u8::from(self.hot >= 2);
        let gpu_hot = (0..2).filter(|&i| self.dml[i] >= 2
            && self.observed[i].is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(12)))
            .count() as u8;
        (cpu_hot + gpu_hot).min(3)
    }

    fn busy(&self, now: Instant) -> bool {
        self.pressure_level(now) > 0
    }
}

#[test]
fn load_pressure_needs_two_samples_and_expires() {
    let mut load = Load::default();
    let now = Instant::now();
    load.record_cpu(Some((0, 0)));
    load.record_cpu(Some((8, 100)));
    assert!(!load.busy(now));
    load.record_cpu(Some((15, 200)));
    assert!(load.busy(now));
    load.record_cpu(None);
    for i in [0, 1] { load.record_gpu(now, i, Duration::from_millis(120)); }
    assert!(!load.busy(now));
    load.record_gpu(now, 1, Duration::from_millis(130));
    assert!(load.busy(now));
    assert!(!load.busy(now + Duration::from_secs(12)));
}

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

const MAX_SWITCH_HISTORY: usize = 16;

#[derive(Default)]
pub(super) struct Adaptive {
    windows: [Window; 2],
    pub(crate) constrained: bool,
    pub cpu: [bool; 2],
    switch_history: std::collections::VecDeque<String>,
}

#[test]
fn wake_discards_old_load_without_resetting_backend_or_retry_limits() {
    let mut a = Adaptive::default();
    a.cpu[0] = true;
    a.windows[0].retried = true;
    a.windows[0].pending = true;
    a.windows[1].failures = 3;
    a.invalidate_samples();
    assert!(a.cpu[0] && a.windows[0].retried);
    assert!(!a.windows[0].pending);
    assert_eq!(a.windows[1].failures, 0);
}

impl Adaptive {
    // Keep chosen backends and retry budgets; discard pre-suspend timings.
    pub(super) fn invalidate_samples(&mut self) {
        for window in &mut self.windows { window.clear_samples(); }
    }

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
            // Never probe GPU during pressure on either backend. Require another
            // measured sample after pressure clears; keep GPU -> CPU recovery enabled.
            if self.cpu[i] && (self.constrained || w.retry.is_none_or(|at| now < at)) { continue; }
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
        self.finish_with_reason(now, target, loaded, "");
    }

    pub fn finish_with_reason(&mut self, now: Instant, target: [bool; 2], loaded: bool, reason: &str) {
        let mut events: [Option<String>; 2] = [None, None];
        for (i, w) in self.windows.iter_mut().enumerate() {
            if loaded { w.clear_samples(); }
            if target[i] == self.cpu[i] { continue; }
            let engine = ["YOLO", "OCR"][i];
            if !loaded {
                w.disabled = true;
                events[i] = Some(format!("{engine} 切换失败已锁定（{reason}）"));
                continue;
            }
            let from = if self.cpu[i] { "CPU" } else { "GPU" };
            let to = if target[i] { "CPU" } else { "GPU" };
            events[i] = Some(format!("{engine} {from}→{to}{}", if reason.is_empty() { String::new() } else { format!("（{}）", reason.trim()) }));
            if target[i] {
                if !w.retried { w.retry = Some(now + Duration::from_secs(120)); }
            } else {
                w.retried = true;
                w.retry = None;
            }
            self.cpu[i] = target[i];
        }
        for event in events.into_iter().flatten() {
            self.push_history(event);
        }
    }

    fn push_history(&mut self, entry: String) {
        if self.switch_history.len() == MAX_SWITCH_HISTORY {
            self.switch_history.pop_front();
        }
        self.switch_history.push_back(entry);
    }

    #[allow(dead_code)]
    pub(super) fn switch_history(&self) -> Vec<String> {
        self.switch_history.iter().cloned().collect()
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

    #[test]
    fn load_hysteresis_requires_cool_samples_and_cooldown() {
        let mut load = Load::default();
        let t0 = Instant::now();
        load.record_cpu_at(t0, Some((0, 0)));
        load.record_cpu_at(t0 + Duration::from_secs(2), Some((8, 100)));
        assert!(!load.busy(t0 + Duration::from_secs(2)));
        load.record_cpu_at(t0 + Duration::from_secs(4), Some((15, 200)));
        assert!(load.busy(t0 + Duration::from_secs(4)));
        assert_eq!(load.pressure_level(t0 + Duration::from_secs(4)), 1);
        // One cool sample before cooldown expires must stay busy.
        load.record_cpu_at(t0 + Duration::from_secs(6), Some((100, 300)));
        assert!(load.busy(t0 + Duration::from_secs(6)));
        // Second cool sample still inside MIN_BUSY_HOLD (6s after t0+4s) stays busy.
        load.record_cpu_at(t0 + Duration::from_secs(8), Some((190, 400)));
        assert!(load.busy(t0 + Duration::from_secs(8)));
        // After cooldown elapses with sustained cool state, pressure clears.
        load.record_cpu_at(t0 + Duration::from_secs(11), Some((280, 500)));
        assert!(!load.busy(t0 + Duration::from_secs(11)));
    }

    #[test]
    fn pressure_blocks_gpu_retry_but_permits_failure_recovery() {
    let mut a = Adaptive::default();
    let now = Instant::now();
    a.finish(now, [true, false], true);
    a.constrained = true;
    let later = now + Duration::from_secs(121);
    let fast = Some(InferenceSample { elapsed: Duration::from_millis(8), failed: false });
    let fail = Some(InferenceSample { elapsed: Duration::from_secs(2), failed: true });
    for _ in 0..20 {
        assert!(a.observe(later, [fast,None], [true;2], true).is_none());
    }
    for _ in 0..2 {
        assert!(a.observe(later, [fast,fail], [true;2], true).is_none());
    }
    assert_eq!(a.observe(later, [fast,fail], [true;2], true).unwrap().0,[true,true]);
    a.constrained = false;
    assert!(a.observe(later,[None;2],[true;2],true).is_none());
    assert_eq!(a.observe(later,[fast,None],[true;2],true).unwrap().0,[false,false]);
}
