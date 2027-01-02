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
    dml: [GpuPressure; 2],
    tails: [TailPressure; 2],
}

// With 100 successful samples the nearest-rank P95 crosses the limit at
// six slow calls, P99 at two severe calls. Two bitsets avoid sorting per tick.
#[derive(Default)]
struct TailPressure {
    slow: u128,
    severe: u128,
    count: u8,
    last: Option<Instant>,
    confirmed: Option<Instant>,
}

impl TailPressure {
    const WINDOW: u128 = (1u128 << 100) - 1;

    fn record(&mut self, now: Instant, elapsed: Duration, limit: Duration) {
        if self.last.is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(12)) {
            *self = Self::default();
        }
        self.last = Some(now);
        self.count = (self.count + 1).min(100);
        self.slow = ((self.slow << 1) | u128::from(elapsed >= limit)) & Self::WINDOW;
        self.severe = ((self.severe << 1) | u128::from(elapsed >= limit * 2)) & Self::WINDOW;
        // Never trigger from an old spike on a new, fast sample. A clean
        // sequence releases pressure before the window ages out.
        if self.confirmed.is_some() && self.slow & 0xff == 0 {
            *self = Self::default();
        } else if elapsed >= limit && self.count == 100
            && self.slow.count_ones() >= 6 && self.severe.count_ones() >= 2
        {
            self.confirmed = Some(now);
        }
    }

    fn hot(&self, now: Instant) -> bool {
        self.confirmed.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(12))
    }
}

// Per engine, count two slow calls in three fresh samples. Once busy,
// one fast call is not enough to oscillate back to normal scheduling.
#[derive(Default)]
struct GpuPressure {
    // Mild but sustained queueing matters even if it stays below the hard
    // stall threshold. Never combine slow calls across YOLO and OCR.
    moderate_since: Option<Instant>,
    moderate_reads: u8,
    slow: [Option<Instant>; 2],
    cooling: bool,
}

impl GpuPressure {
    fn record(&mut self, now: Instant, elapsed: Duration, threshold: Duration) {
        // Retire an old burst after an idle interval. A new, sustained burst
        // must refresh pressure even if calls are interleaved with fast ones.
        if self.slow[0].is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(12)) {
            *self = Self::default();
        }
        if elapsed >= threshold.mul_f32(0.75) && elapsed < threshold {
            if self.moderate_since.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(4)) {
                self.moderate_since = Some(now);
                self.moderate_reads = 0;
            }
            self.moderate_reads = self.moderate_reads.saturating_add(1);
        } else {
            self.moderate_since = None;
            self.moderate_reads = 0;
        }
        if elapsed >= threshold || self.moderate_reads >= 4 {
            self.slow = [Some(now), self.slow[0]];
            self.cooling = false;
        } else if self.moderate_reads > 0 {
            self.cooling = false;
        } else if self.cooling {
            *self = Self::default();
        } else {
            self.cooling = true;
        }
    }

    fn hot(&self, now: Instant) -> bool {
        self.slow[1].is_some() && self.slow[0].is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(12))
    }
}

#[test]
fn sustained_dml_delay_is_bounded_and_separate_from_isolated_peaks() {
    let mut load = Load::default();
    let now = Instant::now();
    for n in 1..=5 {
        load.record_gpu(now, 0, Duration::from_millis(82), false);
        assert_eq!(load.sources(now), [false, n == 5, false]);
    }
    for _ in 0..2 { load.record_gpu(now, 0, Duration::from_millis(4), false); }
    for n in 0..6 { load.record_gpu(now + Duration::from_secs(n*5), 0, Duration::from_millis(80), false); }
    assert_eq!(load.pressure_level(now + Duration::from_secs(26)), 0);
}

#[test]
fn recent_confirmed_burst_survives_expiry_of_first_sample() {
    let mut p = GpuPressure::default();
    let start = Instant::now();
    let hot = Duration::from_millis(120);
    let threshold = Duration::from_millis(100);
    let at = |s| start + Duration::from_secs(s);
    p.record(start, hot, threshold);
    p.record(at(11), hot, threshold);
    assert!(p.hot(at(13)));
    p.record(at(14), Duration::ZERO, threshold);
    assert!(p.hot(at(14)));
    p.record(at(15), Duration::ZERO, threshold);
    assert!(!p.hot(at(15)));
    p.record(at(16), hot, threshold);
    p.record(at(29), hot, threshold);
    assert!(!p.hot(at(29)));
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

    #[cfg(test)]
    fn record_gpu(&mut self, now: Instant, index: usize, elapsed: Duration, small_ocr: bool) {
        self.record_gpu_sample(now, index, InferenceSample { elapsed, failed: false }, small_ocr);
    }

    pub(super) fn record_gpu_sample(&mut self, now: Instant, index: usize, sample: InferenceSample, small_ocr: bool) {
        // Errors are handled by Adaptive::observe. A fast failure is not a
        // cool inference, and a timeout is not a successful latency sample.
        if sample.failed {
            return;
        }
        // Full Small reads normally cost >100ms on some GPUs. Treat only
        // heavy tails as pressure in that tier; keep Tiny/YOLO sensitivity.
        let threshold = Duration::from_millis(if index == 1 && small_ocr { 400 } else { 100 });
        self.dml[index].record(now, sample.elapsed, threshold);
        self.tails[index].record(now, sample.elapsed, threshold);
    }

    // Both sessions are rebuilt together. Host CPU pressure is independent
    // of the replaced sessions and must survive their warm-up.
    pub(super) fn sessions_replaced(&mut self) {
        self.dml = Default::default();
        self.tails = Default::default();
    }

    pub(super) fn sources(&self, now: Instant) -> [bool; 3] {
        let busy = |i: usize| self.dml[i].hot(now) || self.tails[i].hot(now);
        [self.hot >= 2, busy(0), busy(1)]
    }

    pub(super) fn pressure_level(&self, now: Instant) -> u8 {
        self.sources(now).into_iter().map(u8::from).sum()
    }

    fn busy(&self, now: Instant) -> bool {
        self.pressure_level(now) > 0
    }
}

#[test]
fn dml_intermittent_stalls_need_two_cool_calls_to_release_pressure() {
    let mut load = Load::default();
    let now = Instant::now();
    for (ms, expected) in [(120, 0), (4, 0), (130, 1), (3, 1), (115, 1), (4, 1), (5, 0)] {
        load.record_gpu(now, 0, Duration::from_millis(ms), false);
        assert_eq!(load.pressure_level(now), expected);
    }
    load.record_gpu(now, 1, Duration::from_millis(110), false);
    load.record_gpu(now, 0, Duration::from_millis(110), false);
    assert_eq!(load.pressure_level(now), 0);
    let later = now + Duration::from_secs(12);
    load.record_gpu(later, 0, Duration::from_millis(110), false);
    assert_eq!(load.pressure_level(later), 0);
}

#[test]
fn small_full_reads_are_not_gpu_pressure_until_repeated_heavy_tails() {
    let mut load = Load::default();
    let now = Instant::now();
    for ms in [118, 190, 275, 118] {
        load.record_gpu(now, 1, Duration::from_millis(ms), true);
        assert_eq!(load.pressure_level(now), 0);
    }
    load.record_gpu(now, 1, Duration::from_millis(580), true);
    assert_eq!(load.pressure_level(now), 0);
    load.record_gpu(now, 1, Duration::from_millis(610), true);
    assert_eq!(load.pressure_level(now), 1);
    load.record_gpu(now, 1, Duration::from_millis(275), true);
    assert_eq!(load.pressure_level(now), 1);
    load.record_gpu(now, 1, Duration::from_millis(118), true);
    assert_eq!(load.pressure_level(now), 0);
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
    for i in [0, 1] { load.record_gpu(now, i, Duration::from_millis(120), false); }
    assert!(!load.busy(now));
    load.record_gpu(now, 1, Duration::from_millis(130), false);
    assert!(load.busy(now));
    assert_eq!(load.sources(now), [false, false, true]);
    assert_eq!(load.sources(now + Duration::from_secs(12)), [false; 3]);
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

    fn reason(&self, cpu: bool, now: Instant, limit: u64, ocr: bool) -> Option<String> {
        if !cpu && self.failures >= 3 {
            return Some(format!("连续 {} 次推理失败或超时", self.failures));
        }
        // A heavy OCR detector can repeatedly spend 400–600 ms while a fast
        // median masks the stalls. Wait for eight real calls and three severe
        // stalls, not a single cold-start spike. YOLO requires five severe stalls.
        if !cpu && !ocr && self.len >= 8 {
            // Detect clustered YOLO stalls without reacting to isolated warm-up spikes.
            let stalls = (0..8).filter(|i| self.ms[(self.len - 1 - i) % self.ms.len()] >= limit * 3).count();
            if stalls >= 5 {
                return Some(format!("近期 YOLO 8 次中 {stalls} 次 ≥{}ms", limit * 3));
            }
        }
        if !cpu && ocr && self.len >= 8 {
            let recent = (0..8).map(|i| self.ms[(self.len - 1 - i) % self.ms.len()]);
            let count = recent.filter(|&ms| ms >= limit * 2).count();
            if count >= 3 {
                return Some(format!("近期 OCR 8 次中 {count} 次 ≥{}ms", limit * 2));
            }
        }
        if self.len < self.ms.len() { return None; }
        let mut sorted = self.ms;
        sorted.sort_unstable();
        let (median, tail, peak) = (sorted[9], sorted[18], sorted[19]);
        let change = if cpu {
            // A recent severe CPU stall can hide above P95. Keep the single
            // GPU retry until a short stable run, without delaying GPU failures.
            tail < limit && self.retry.is_some_and(|t| now >= t)
                && (0..4).all(|i| self.ms[(self.len - 1 - i) % self.ms.len()] < limit * 2)
        } else {
            // Five severe stalls in twenty real calls can hide behind a fast median.
            // OCR additionally catches three dispersed heavy-tail stalls.
            median >= limit || sorted[15] >= limit * 3 || (ocr && sorted[17] >= limit * 2)
        };
        change.then(|| format!("P50={median}ms P95={tail}ms MAX={peak}ms"))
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

#[test]
fn external_cpu_fallback_syncs_state_and_arms_retry_once() {
    let mut a = Adaptive::default();
    let now = Instant::now();
    a.note_external_cpu_fallback(now, 0);
    assert!(a.cpu[0]);
    assert_eq!(a.windows[0].retry, Some(now + Duration::from_secs(120)));
    assert_eq!(a.windows[0].len, 0);
    a.windows[0].retried = true;
    a.windows[0].retry = None;
    a.note_external_cpu_fallback(now, 0);
    assert!(a.windows[0].retry.is_none());
}

impl Adaptive {
    // Keep chosen backends and retry budgets; discard pre-suspend timings.
    pub(super) fn invalidate_samples(&mut self) {
        for window in &mut self.windows { window.clear_samples(); }
    }

    /// Record a mid-session DirectML device-loss fallback performed inside Vision
    /// so Adaptive keeps tracking CPU state and can retry GPU after cooldown.
    pub(super) fn note_external_cpu_fallback(&mut self, now: Instant, idx: usize) {
        let Some(window) = self.windows.get_mut(idx) else { return };
        self.cpu[idx] = true;
        window.clear_samples();
        if !window.retried {
            window.retry = Some(now + Duration::from_secs(120));
        }
    }

    pub fn observe(
        &mut self, now: Instant, samples: [Option<InferenceSample>; 2],
        enabled: [bool; 2], idle: bool,
    ) -> Option<([bool; 2], String)> {
        let mut next = self.cpu;
        let mut reasons = String::new();
        for (i, w) in self.windows.iter_mut().enumerate() {
            if !enabled[i] {
                // A backend not under auto control cannot provide fresh
                // measurements for a later auto decision. Keep retry policy,
                // but discard its stale timings and pending switch.
                w.clear_samples();
                continue;
            }
            if w.disabled { continue; }
            w.record(now, samples[i]);
            // Never let a pending sample observed before the retry deadline
            // or during load pressure trigger a GPU retry at a later safe gap.
            // Clear only the pending decision, retaining the timing window.
            if self.cpu[i] && (self.constrained || w.retry.is_none_or(|at| now < at)) {
                w.pending = false;
                continue;
            }
            // Eligible measurements survive a busy frame until the first
            // safe gap; timers alone cannot trigger a fresh GPU retry.
            if !idle || !w.pending { continue; }
            w.pending = false;
            if let Some(reason) = w.reason(self.cpu[i], now, [120, 200][i], i == 1) {
                next[i] = !self.cpu[i];
                let name = ["YOLO", "OCR"][i];
                let target = if next[i] { "CPU" } else { "GPU" };
                reasons.push_str(&format!(" {name} {reason} → {target}"));
            }
        }
        (next != self.cpu).then_some((next, reasons))
    }

    // The old sessions stay active until the candidate has actually loaded.
    #[cfg(test)]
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
    fn failure_samples_cannot_change_load_and_reload_preserves_cpu_pressure() {
        let now = Instant::now();
        let mut load = Load::default();
        for n in 0..=2 {
            load.record_cpu_at(now, Some((n, n * 100)));
            load.record_gpu(now, 0, Duration::from_millis(140), false);
        }
        assert_eq!(load.sources(now), [true, true, false]);
        for _ in 0..3 {
            for (i, ms) in [1, 800].into_iter().enumerate() {
                load.record_gpu_sample(now, i, InferenceSample {
                    elapsed: Duration::from_millis(ms), failed: true,
                }, false);
            }
        }
        assert_eq!(load.sources(now), [true, true, false]);
        load.sessions_replaced();
        assert_eq!(load.sources(now), [true, false, false]);
        assert_eq!(load.tails[0].count, 0);
        load.record_gpu(now, 0, Duration::from_millis(140), false);
        assert_eq!(load.sources(now), [true, false, false]);
    }

    #[test]
    fn dml_tail_needs_both_percentiles_and_fresh_successful_samples() {
        let now = Instant::now();
        for (slow, severe, expected) in [(5, 2, false), (6, 1, false), (6, 2, true)] {
            let mut load = Load::default();
            for n in 0..100 {
                let ms = if n % 15 != 9 || (99 - n) / 15 >= slow { 8 }
                    else if (99 - n) / 15 < severe { 800 } else { 400 };
                let at = now + Duration::from_millis(100 * n);
                load.record_gpu(at, 1, Duration::from_millis(ms), true);
                assert_eq!(load.sources(at), [false, false, expected && n == 99]);
            }
            assert_eq!(load.sources(now + Duration::from_secs(22)), [false; 3]);
        }
        let mut load = Load::default();
        for n in 0..100 {
            load.record_gpu_sample(now, 0, InferenceSample {
                elapsed: Duration::from_millis(if n % 15 == 9 { 215 } else { 4 }),
                failed: n == 1,
            }, false);
        }
        assert_eq!(load.tails[0].count, 99);
        assert!(!load.busy(now));
        let later = now + Duration::from_secs(12);
        load.record_gpu(later, 0, Duration::from_millis(220), false);
        assert_eq!(load.tails[0].count, 1);
        assert!(!load.busy(later));
    }

    // Accelerated clock exercises retention and expiry, not real-time GPU throughput.
    #[test]
    fn simulated_day_releases_pressure_and_keeps_bounded_history() {
        use super::super::host_state::{DiagnosticTelemetry, InputTimelineEntry};
        let start = Instant::now();
        let mut load = Load::default();
        let mut diag = DiagnosticTelemetry::default();
        for n in 0..86_400u64 {
            let now = start + Duration::from_secs(n);
            let phase = n % 600;
            load.record_gpu(now, 0, Duration::from_millis(if phase < 6 { 180 } else { 5 }), false);
            load.record_gpu(now, 1, Duration::from_millis(45), true);
            if phase == 5 { assert!(load.sources(now)[1]); }
            if phase == 599 { assert!(!load.busy(now)); }
            if n % 5 == 0 {
                let name = if n % 1200 < 600 { "intl" } else { "intlweekly" };
                diag.record_input(InputTimelineEntry { frame: n, task: Some(name.into()), submitted: true, accepted: true,
                    page_before: "主菜单".into(), ..Default::default() });
                diag.observe_current_input("主菜单", n + 1, Some(name), 0);
                diag.observe_current_input("比赛页", n + 2, Some(name), 0);
            }
            if phase == 6 { diag.record_recovery("capture", true, "synthetic"); }
        }
        assert_eq!(diag.recovery_events.len(), 64);
        assert_eq!(diag.recovery_counts["capture"].succeeded,144);
        assert_eq!(diag.recent_inputs.len(), 64);
        assert!(diag.recent_inputs.iter().all(|e| e.delayed_frame == Some(e.frame + 2)));
    }

    #[test]
    fn background_load_replay_keeps_gpu_choices_and_recovers_after_cooldown() {
        let mut load = Load::default();
        let mut adaptive = Adaptive::default();
        let now = Instant::now();
        // Simulate sustained CPU contention plus dispersed DirectML stalls.
        // Small OCR remains in its expected band. No hardware or sleeps.
        for n in 0..=160 {
            let at = now + Duration::from_millis(n * 100);
            if n % 20 == 0 {
                let idle = if n <= 100 { n / 4 } else { 25 + (n - 100) * 4 };
                load.record_cpu_at(at, Some((idle, n * 5)));
            }
            let yolo = match n {
                9 | 27 | 45 | 63 => 110,
                81 | 99 => 230,
                _ => 8,
            };
            let samples = [yolo, 155].map(|ms| InferenceSample {
                elapsed: Duration::from_millis(ms), failed: false,
            });
            for (i, s) in samples.iter().enumerate() { load.record_gpu_sample(at, i, *s, true); }
            adaptive.constrained = load.busy(at);
            assert!(adaptive.observe(at, samples.map(Some), [true, false], true).is_none());
            assert_eq!(load.sources(at), [(40..140).contains(&n), (99..107).contains(&n), false]);
        }
        assert!(!adaptive.constrained);
        assert!(adaptive.switch_history().is_empty());
        assert_eq!(adaptive.cpu, [false; 2]);
    }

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
    fn yolo_clustered_stalls_need_a_safe_gap_and_do_not_switch_ocr() {
        let mut a = Adaptive::default();
        let now = Instant::now();
        for i in 0..8 {
            let sample = InferenceSample { elapsed: Duration::from_millis(if i < 5 { 400 } else { 4 }), failed: false };
            assert!(a.observe(now, [Some(sample), None], [true; 2], i < 7).is_none());
        }
        assert_eq!(a.observe(now, [None; 2], [true; 2], true).unwrap().0, [true, false]);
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
    fn recent_cpu_spike_delays_retry_but_never_blocks_gpu_failure_recovery() {
        let mut a = Adaptive::default();
        let now = Instant::now();
        a.finish(now, [true, false], true);
        let at = now + Duration::from_secs(121);
        let sample = |ms, failed| Some(InferenceSample { elapsed: Duration::from_millis(ms), failed });
        for _ in 0..19 {
            assert!(a.observe(at, [sample(10, false), None], [true; 2], true).is_none());
        }
        assert!(a.observe(at, [sample(500, false), None], [true; 2], true).is_none());
        for _ in 0..3 {
            assert!(a.observe(at, [sample(10, false), None], [true; 2], true).is_none());
        }
        let target = a.observe(at, [sample(10, false), None], [true; 2], true).unwrap().0;
        assert_eq!(target, [false; 2]);
        a.finish(at, target, true);
        for _ in 0..2 {
            assert!(a.observe(at, [sample(5, true), None], [true; 2], true).is_none());
        }
        assert_eq!(a.observe(at, [sample(5, true), None], [true; 2], true).unwrap().0, [true, false]);
    }

    #[test]
    fn small_i_gpu_sparse_heavy_tail_reverts_without_waiting_for_timeouts() {
        let now = Instant::now();
        for spikes in [1, 2, 3] {
            let mut a = Adaptive::default();
            let mut change = None;
            for n in 0..20 {
                let elapsed = if n % 7 == 0 && n / 7 < spikes { 580 } else { 118 };
                let sample = Some(InferenceSample {
                    elapsed: Duration::from_millis(elapsed), failed: false,
                });
                change = a.observe(now, [None, sample], [true; 2], true);
                if n < 19 { assert!(change.is_none()); }
            }
            assert_eq!(change.map(|c| c.0), (spikes == 3).then_some([false, true]));
        }
    }

    #[test]
    fn heavy_ocr_tail_recovers_at_next_safe_gap_but_manual_devices_are_preserved() {
        let now = Instant::now();
        for enabled in [[true; 2], [true, false]] {
            let mut a = Adaptive::default();
            for n in 0..8 {
                let sample = Some(InferenceSample {
                    elapsed: Duration::from_millis(if n % 3 == 0 { 480 } else { 110 }),
                    failed: false,
                });
                assert!(a.observe(now, [None, sample], enabled, false).is_none());
            }
            assert_eq!(a.observe(now, [None; 2], enabled, true).map(|c| c.0),
                enabled[1].then_some([false, true]));
        }
    }
    #[test]
    fn returning_to_auto_requires_fresh_measurements_for_each_engine() {
        let now = Instant::now();
        let failed = Some(InferenceSample { elapsed: Duration::from_secs(2), failed: true });
        let mut a = Adaptive::default();
        // While busy, a qualified switch remains pending.
        for _ in 0..3 {
            assert!(a.observe(now, [failed, failed], [true; 2], false).is_none());
        }
        // YOLO temporarily leaves automatic control; OCR remains eligible.
        let target = a.observe(now, [None; 2], [false, true], true).unwrap().0;
        assert_eq!(target, [false, true]);
        // Before applying the candidate, model the independent control returning.
        // The YOLO's old failures must not count when auto becomes eligible again.
        assert_eq!(a.windows[0].failures, 0);
        assert!(!a.windows[0].pending);
        for i in 0..3 {
            let next = a.observe(now, [failed, None], [true, false], true);
            assert_eq!(next.map(|entry| entry.0), (i == 2).then_some([true, false]));
        }
    }

    #[test]
    fn temporarily_disabled_engine_keeps_backend_and_retry_budget() {
        let now = Instant::now();
        let mut a = Adaptive::default();
        a.finish(now, [true, false], true);
        a.windows[0].retried = true;
        let deadline = a.windows[0].retry;
        a.observe(now, [None; 2], [false, true], true);
        assert!(a.cpu[0] && a.windows[0].retried);
        assert_eq!(a.windows[0].retry, deadline);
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
    fn busy_pressure_samples_cannot_trigger_retry_without_a_fresh_call() {
        let now = Instant::now();
        let mut a = Adaptive::default();
        a.finish(now, [true, false], true);
        a.constrained = true;
        let later = now + Duration::from_secs(121);
        let fast = Some(InferenceSample { elapsed: Duration::from_millis(8), failed: false });
        for _ in 0..20 {
            assert!(a.observe(later, [fast, None], [true; 2], false).is_none());
        }
        a.constrained = false;
        // A pending sample collected under pressure must not initiate a retry
        // on the first otherwise-safe gap. Wait for a new measured call.
        assert!(a.observe(later, [None; 2], [true; 2], true).is_none());
        assert_eq!(a.observe(later, [fast, None], [true; 2], true).unwrap().0, [false; 2]);
    }

    #[test]
    fn busy_cooldown_samples_cannot_trigger_retry_after_deadline() {
        let now = Instant::now();
        let mut a = Adaptive::default();
        a.finish(now, [true, false], true);
        let before = now + Duration::from_secs(119);
        let later = now + Duration::from_secs(121);
        let fast = Some(InferenceSample { elapsed: Duration::from_millis(8), failed: false });
        for _ in 0..20 {
            assert!(a.observe(before, [fast, None], [true; 2], false).is_none());
        }
        assert!(a.observe(later, [None; 2], [true; 2], true).is_none());
        assert!(a.observe(later, [fast, None], [true; 2], false).is_none());
        assert_eq!(a.observe(later, [None; 2], [true; 2], true).unwrap().0, [false; 2]);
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
