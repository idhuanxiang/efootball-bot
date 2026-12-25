//! Bounded, numeric-only feedback. No images, input content, or log traffic.
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, OnceLock};
use std::time::{Duration, Instant};

// Single engine writer. Snapshots may race one update, but never block input.
// Encode zero duration as one so unused slots are distinguishable.
struct Window {
    cursor: AtomicU64,
    slots: [AtomicU64; 256],
}

impl Default for Window {
    fn default() -> Self {
        Self { cursor: AtomicU64::new(0), slots: [const { AtomicU64::new(0) }; 256] }
    }
}

impl Window {
    fn record(&self, t: Duration) {
        let i = self.cursor.fetch_add(1, Relaxed) as usize % self.slots.len();
        self.slots[i].store((t.as_micros() as u64).saturating_add(1), Relaxed);
    }

    fn summary(&self) -> String {
        let mut values: Vec<_> = self.slots.iter()
            .filter_map(|slot| slot.load(Relaxed).checked_sub(1)).collect();
        let n = values.len();
        if n == 0 { return "未采到".into(); }
        values.sort_unstable();
        let at = |p: usize| values[(p * n).div_ceil(100) - 1] as f64 / 1000.0;
        format!("最近 {n} 次 P50/P95/P99：{:.2}/{:.2}/{:.2} ms", at(50), at(95), at(99))
    }

    fn mean_and_p95_ms(&self) -> Option<(f64, f64)> {
        let mut values: Vec<_> = self.slots.iter()
            .filter_map(|slot| slot.load(Relaxed).checked_sub(1)).collect();
        let n = values.len();
        if n == 0 { return None; }
        values.sort_unstable();
        let sum: u128 = values.iter().map(|&v| u128::from(v)).sum();
        let mean = (sum as f64 / n as f64) / 1000.0;
        let p95 = values[(95 * n).div_ceil(100) - 1] as f64 / 1000.0;
        Some((mean, p95))
    }
}

#[derive(Default)]
struct Latency {
    recent: Window,
    samples: AtomicU64,
    total_us: AtomicU64,
    max_us: AtomicU64,
    over_250ms: AtomicU64,
}

impl Latency {
    fn add(&self, duration: Duration) {
        self.recent.record(duration);
        let us = duration.as_micros() as u64;
        self.total_us.fetch_add(us, Relaxed);
        self.max_us.fetch_max(us, Relaxed);
        if duration > Duration::from_millis(250) {
            self.over_250ms.fetch_add(1, Relaxed);
        }
        self.samples.fetch_add(1, Relaxed);
    }

    fn describe(&self) -> String {
        let count = self.samples.load(Relaxed);
        if count == 0 {
            return "未采到".into();
        }
        format!("{count} 次，均值 {:.2} ms，峰值 {:.2} ms，超过 250 ms 共 {} 次，{}",
            self.total_us.load(Relaxed) as f64 / count as f64 / 1000.0,
            self.max_us.load(Relaxed) as f64 / 1000.0, self.over_250ms.load(Relaxed), self.recent.summary())
    }
}

pub struct SessionPerformance {
    native_to_pad: Latency,
    dequeue_to_pad: Latency,
    pub native_readbacks: Arc<AtomicU64>,
    capture_window: Window,
    ocr_window: Window,
    ocr_stages: [Window; 5],
    ocr_cache_hits: AtomicU64,
    ocr_cache_misses: AtomicU64,
    ocr_cache_invalidations: AtomicU64,
    cache_previous: std::sync::Mutex<[u64; 3]>,
    recovery_stage: std::sync::atomic::AtomicU8,
    recovery_read: AtomicU64,
    recovery_progress: AtomicU64,
    recovery_attempts: AtomicU64,
    recovery_verified: AtomicU64,
    switch_events: std::sync::Mutex<std::collections::VecDeque<String>>,
    yolo_window: Window,
    yolo_stages: [Window; 3],
    yolo_rejected: AtomicU64,
    yolo_timeouts: AtomicU64,
    yolo_escalated: AtomicU64,
    yolo_resumed: AtomicU64,
    yolo_pending: std::sync::atomic::AtomicBool,
    yolo_deferred: AtomicU64,
    yolo_hits: AtomicU64,
    yolo_pitch: AtomicU64,
    yolo_black: AtomicU64,
    started_at: Instant,
    provider: OnceLock<String>,
    latest_provider: std::sync::Mutex<Option<String>>,
    elapsed_ms: AtomicU64,
    requests: AtomicU64,
    delivered: AtomicU64,
    observed: AtomicU64,
    capture_max_us: AtomicU64,
    ocr_max_us: AtomicU64,
    yolo_max_us: AtomicU64,
    ocr_runs: AtomicU64,
    ocr_total_us: AtomicU64,
    ocr_early_sum_us: AtomicU64,
    ocr_early_count: AtomicU64,
    yolo_runs: AtomicU64,
    steady_skips: AtomicU64,
    menu_settle_early: AtomicU64,
    menu_settle_timeout: AtomicU64,
    menu_settle_saved_ms: AtomicU64,
    menu_settle_elapsed: Window,
}

impl Default for SessionPerformance {
    fn default() -> Self {
        Self {
            capture_window: Window::default(), ocr_window: Window::default(), yolo_window: Window::default(),
            ocr_stages: Default::default(),
            ocr_cache_hits: AtomicU64::new(0),
            ocr_cache_misses: AtomicU64::new(0),
            ocr_cache_invalidations: AtomicU64::new(0),
            cache_previous: Default::default(),
            recovery_stage: Default::default(),
            recovery_read: AtomicU64::new(0),
            recovery_progress: AtomicU64::new(0),
            recovery_attempts: AtomicU64::new(0),
            recovery_verified: AtomicU64::new(0),
            switch_events: Default::default(),
            native_to_pad: Latency::default(),
            dequeue_to_pad: Latency::default(),
            native_readbacks: Arc::default(), started_at: Instant::now(), provider: OnceLock::new(), latest_provider: Default::default(),
            elapsed_ms: AtomicU64::new(0), requests: AtomicU64::new(0),
            delivered: AtomicU64::new(0), observed: AtomicU64::new(0),
            capture_max_us: AtomicU64::new(0), ocr_max_us: AtomicU64::new(0),
            yolo_max_us: AtomicU64::new(0), ocr_runs: AtomicU64::new(0),
            ocr_total_us: AtomicU64::new(0),
            ocr_early_sum_us: AtomicU64::new(0),
            ocr_early_count: AtomicU64::new(0),
            yolo_runs: AtomicU64::new(0),
            menu_settle_early: AtomicU64::new(0),
            menu_settle_timeout: AtomicU64::new(0),
            menu_settle_saved_ms: AtomicU64::new(0),
            menu_settle_elapsed: Window::default(),
            yolo_stages: Default::default(),
            yolo_rejected: AtomicU64::new(0),
            yolo_timeouts: AtomicU64::new(0),
            yolo_escalated: AtomicU64::new(0),
            yolo_resumed: AtomicU64::new(0),
            yolo_pending: Default::default(),
            yolo_deferred: AtomicU64::new(0),
            yolo_hits: AtomicU64::new(0),
            yolo_pitch: AtomicU64::new(0),
            yolo_black: AtomicU64::new(0),
            steady_skips: AtomicU64::new(0),
        }
    }
}

impl SessionPerformance {
    pub(crate) fn update_provider(&self, info: String) {
        *self.latest_provider.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
    }

    pub(crate) fn set_provider_once(&self, info: impl FnOnce() -> String) {
        self.provider.get_or_init(info);
    }

    pub(crate) fn capture(&self, took: Duration, delivered: bool) {
        self.capture_window.record(took);
        self.requests.fetch_add(1, Relaxed);
        if delivered { self.delivered.fetch_add(1, Relaxed); }
        self.elapsed_ms.fetch_max(self.started_at.elapsed().as_millis() as u64, Relaxed);
        self.capture_max_us.fetch_max(took.as_micros() as u64, Relaxed);
    }

    pub(crate) fn evaluated(&self, ocr: Option<Duration>, yolo: Option<Duration>) {
        self.observed.fetch_add(1, Relaxed);
        if let Some(t) = ocr {
            let us = t.as_micros() as u64;
            self.ocr_window.record(t);
            self.ocr_runs.fetch_add(1, Relaxed);
            self.ocr_total_us.fetch_add(us, Relaxed);
            if self.ocr_early_count.load(Relaxed) < 32 {
                self.ocr_early_count.fetch_add(1, Relaxed);
                self.ocr_early_sum_us.fetch_add(us, Relaxed);
            }
            self.ocr_max_us.fetch_max(us, Relaxed);
        }
        if let Some(t) = yolo {
            self.yolo_window.record(t);
            self.yolo_runs.fetch_add(1, Relaxed);
            self.yolo_max_us.fetch_max(t.as_micros() as u64, Relaxed);
        }
    }

    pub(crate) fn yolo_stages(&self, millis: [f64; 3]) {
        for (window, ms) in self.yolo_stages.iter().zip(millis) {
            window.record(Duration::from_secs_f64(ms / 1000.0));
        }
    }

    pub fn ocr_stages(&self, durations: [Duration; 5]) {
        for (window, d) in self.ocr_stages.iter().zip(durations) {
            window.record(d);
        }
    }

    pub fn ocr_cache(&self, hits: u64, misses: u64, invalidations: u64) {
        let mut last = self.cache_previous.lock().unwrap_or_else(|e| e.into_inner());
        for ((total, old), now) in [&self.ocr_cache_hits, &self.ocr_cache_misses, &self.ocr_cache_invalidations]
            .into_iter().zip(last.iter_mut()).zip([hits, misses, invalidations]) {
            total.fetch_add(now.checked_sub(*old).unwrap_or(now), Relaxed);
            *old = now;
        }
    }

    // Only the engine worker writes stages. A new replacement supersedes an
    // unfinished check. Cached/black/stale frames cannot complete either step.
    pub(crate) fn recovery_pending(&self) -> bool { self.recovery_stage.load(Relaxed) != 0 }

    pub(crate) fn recovery_frame(&self, fresh: bool, progressed: bool) {
        if !fresh { return; }
        if self.recovery_stage.load(Relaxed) == 1 {
            self.recovery_read.fetch_add(1, Relaxed);
            self.recovery_stage.store(2, Relaxed);
        }
        if progressed && self.recovery_stage.load(Relaxed) == 2 {
            self.recovery_progress.fetch_add(1, Relaxed);
            self.recovery_stage.store(0, Relaxed);
        }
    }

    pub fn record_recovery(&self, loaded: bool) {
        self.recovery_attempts.fetch_add(1, Relaxed);
        if loaded {
            *self.cache_previous.lock().unwrap_or_else(|e| e.into_inner()) = [0; 3];
            self.recovery_stage.store(1, Relaxed);
            self.recovery_verified.fetch_add(1, Relaxed);
        }
    }

    pub fn record_switch_event(&self, event: String) {
        let mut ring = self.switch_events.lock().unwrap_or_else(|e| e.into_inner());
        if ring.len() == 16 {
            ring.pop_front();
        }
        ring.push_back(event);
    }

    pub fn record_menu_settle(&self, early: bool, elapsed_ms: u64, saved_ms: u64) {
        if early {
            self.menu_settle_early.fetch_add(1, Relaxed);
            self.menu_settle_saved_ms.fetch_add(saved_ms, Relaxed);
        } else {
            self.menu_settle_timeout.fetch_add(1, Relaxed);
        }
        self.menu_settle_elapsed.record(Duration::from_millis(elapsed_ms));
    }

    pub(crate) fn yolo_timeout(&self, escalated: bool) {
        self.yolo_pending.store(true, Relaxed);
        self.yolo_timeouts.fetch_add(1, Relaxed);
        if escalated { self.yolo_escalated.fetch_add(1, Relaxed); }
    }

    // A reload or a cache hit alone does not constitute recovery.
    pub(crate) fn yolo_success(&self) {
        if self.yolo_pending.load(Relaxed) {
            self.yolo_pending.store(false, Relaxed);
            self.yolo_resumed.fetch_add(1, Relaxed);
        }
    }

    pub(crate) fn yolo_rejected(&self, count: usize) {
        if count != 0 { self.yolo_rejected.fetch_add(count as u64, Relaxed); }
    }

    pub(crate) fn defer_yolo(&self) {
        self.yolo_deferred.fetch_add(1, Relaxed);
    }

    pub(crate) fn yolo_hit(&self) {
        self.yolo_hits.fetch_add(1, Relaxed);
    }

    pub(crate) fn yolo_skip(&self, black: bool) {
        let counter = if black { &self.yolo_black } else { &self.yolo_pitch };
        counter.fetch_add(1, Relaxed);
    }

    pub(crate) fn record_steady_skip(&self) {
        self.steady_skips.fetch_add(1, Relaxed);
    }

    pub(crate) fn pad_submission(&self, origin: crate::step_metrics::FrameTiming, pressed: Instant) {
        let Some(elapsed) = pressed.checked_duration_since(origin.dequeued) else { return };
        self.dequeue_to_pad.add(elapsed);
        if origin.source == Some(v2_vision::FrameCaptureSource::Native) {
            if let Some(start) = origin.captured.filter(|t| *t <= origin.dequeued) {
                self.native_to_pad.add(pressed.duration_since(start));
            }
        }
    }

    pub fn render(&self) -> Option<String> {
        let requests = self.requests.load(Relaxed);
        if requests == 0 { return None; }
        let peak = |runs: u64, us: &AtomicU64| {
            if runs == 0 { "未采到".into() } else { format!("{:.2} ms", us.load(Relaxed) as f64 / 1000.0) }
        };
        let ocr_runs = self.ocr_runs.load(Relaxed);
        let yolo_runs = self.yolo_runs.load(Relaxed);
        let steady_skips = self.steady_skips.load(Relaxed);
        let elapsed_ms = self.elapsed_ms.load(Relaxed);
        let readbacks = self.native_readbacks.load(Relaxed);
        let fps = if elapsed_ms > 0 {
            readbacks as f64 / (elapsed_ms as f64 / 1000.0)
        } else {
            0.0
        };
        let detector = format!(
            "检测调度：同帧复用 {} 次，草地跳过 {} 次（含稳态），黑屏跳过 {} 次，等待同帧 OCR 延后 {} 次\n无效检测框：{} 个\n检测预处理 {}\n检测推理 {}\n检测后处理 {}\nYOLO 超时 {} 次，其中上报引擎 {} 次，连续超时后恢复检测 {} 次",
            self.yolo_hits.load(Relaxed), self.yolo_pitch.load(Relaxed), self.yolo_black.load(Relaxed),
            self.yolo_deferred.load(Relaxed), self.yolo_rejected.load(Relaxed),
            self.yolo_stages[0].summary(), self.yolo_stages[1].summary(), self.yolo_stages[2].summary(),
            self.yolo_timeouts.load(Relaxed), self.yolo_escalated.load(Relaxed), self.yolo_resumed.load(Relaxed),
        );
        let trend_line = {
            let early_n = self.ocr_early_count.load(Relaxed);
            match (early_n > 0, ocr_runs > 0, self.ocr_window.mean_and_p95_ms()) {
                (true, true, Some((recent_mean, recent_p95))) => {
                    let early_mean = (self.ocr_early_sum_us.load(Relaxed) as f64 / early_n as f64) / 1000.0;
                    let total_mean = (self.ocr_total_us.load(Relaxed) as f64 / ocr_runs as f64) / 1000.0;
                    format!(
                        "长测趋势：初期均值 {early_mean:.2} ms（前 {early_n} 次） vs 最近均值 {recent_mean:.2} ms / P95 {recent_p95:.2} ms（全程均值 {total_mean:.2} ms）"
                    )
                }
                _ => "长测趋势：OCR 样本不足".to_string(),
            }
        };
        let ocr_stage_summary = format!(
            "OCR 阶段预处理 {}\nOCR 阶段检测 {}\nOCR 阶段框提取 {}\nOCR 阶段识别 {}\nOCR 阶段重读 {}",
            self.ocr_stages[0].summary(),
            self.ocr_stages[1].summary(),
            self.ocr_stages[2].summary(),
            self.ocr_stages[3].summary(),
            self.ocr_stages[4].summary(),
        );
        let cache_hits = self.ocr_cache_hits.load(Relaxed);
        let cache_misses = self.ocr_cache_misses.load(Relaxed);
        let cache_inv = self.ocr_cache_invalidations.load(Relaxed);
        let cache_total = cache_hits.saturating_add(cache_misses);
        let cache_line = if cache_total > 0 {
            format!(
                "OCR 缓存：命中 {cache_hits} / 未命中 {cache_misses}（命中率 {:.1}%），失效 {cache_inv} 次",
                cache_hits as f64 * 100.0 / cache_total as f64
            )
        } else {
            "OCR 缓存：无菜单缓存采样".to_string()
        };
        let rec_attempts = self.recovery_attempts.load(Relaxed);
        let rec_verified = self.recovery_verified.load(Relaxed);
        let recovery_line = format!(
            "恢复统计：重载尝试 {rec_attempts} 次，加载成功 {rec_verified} 次，有效新帧 {} 次，按键后页面或焦点推进 {} 次（含主动切换，未推进不等于失败）",
            self.recovery_read.load(Relaxed), self.recovery_progress.load(Relaxed)
        );
        let switch_line = {
            let ring = self.switch_events.lock().unwrap_or_else(|e| e.into_inner());
            if ring.is_empty() {
                "设备切换/重建记录：无".to_string()
            } else {
                format!(
                    "设备切换/重建记录（最近 {} 条）：{}",
                    ring.len(),
                    ring.iter().cloned().collect::<Vec<_>>().join(" | ")
                )
            }
        };
        let settle_early = self.menu_settle_early.load(Relaxed);
        let settle_timeout = self.menu_settle_timeout.load(Relaxed);
        let settle_line = if settle_early + settle_timeout > 0 {
            format!(
                "\n动态切页：提前放行 {settle_early} 次 / 超时 {settle_timeout} 次，累计节省 {} ms，耗时 {}",
                self.menu_settle_saved_ms.load(Relaxed),
                self.menu_settle_elapsed.summary()
            )
        } else {
            String::new()
        };
        Some(format!(
            "{}\n会话起点到最后一次取帧：{:.2} 秒\n取帧请求：{}\n已完成捕获：{}（包含未交给识别的原生读回；同步后端按返回帧计，平均 {:.2} fps）\n取到的帧：{}\n完成识别流程的帧：{}（稳态跳过推理：{} 帧）\n取帧等待峰值：{}\nOCR 峰值：{}（{} 帧有识别计时）\nYOLO 峰值：{}（{} 帧有检测计时）\n{trend_line}\n{cache_line}\n{ocr_stage_summary}\n取帧等待 {}\nOCR {}\nYOLO {}\n{detector}{settle_line}\n{recovery_line}\n{switch_line}\n原生帧到手柄提交：{}\n取帧返回到手柄提交：{}\n按每次动作最后一次非中立提交计，不代表游戏已响应。\n不含显卡利用率、全系统负载或鼠标输入延迟。\n",
            self.latest_provider.lock().unwrap_or_else(|e| e.into_inner()).as_deref().or_else(|| self.provider.get().map(String::as_str)).unwrap_or("推理后端：未采到"),
            elapsed_ms as f64 / 1000.0, requests,
            readbacks, fps, self.delivered.load(Relaxed),
            self.observed.load(Relaxed), steady_skips, peak(requests, &self.capture_max_us),
            peak(ocr_runs, &self.ocr_max_us), ocr_runs, peak(yolo_runs, &self.yolo_max_us), yolo_runs,
            self.capture_window.summary(), self.ocr_window.summary(), self.yolo_window.summary(),
            self.native_to_pad.describe(), self.dequeue_to_pad.describe(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rolling_latency_preserves_zero_and_evicts_the_oldest_sample() {
        let w = Window::default();
        assert_eq!(w.summary(), "未采到");
        w.record(Duration::ZERO);
        assert!(w.summary().contains("0.00/0.00/0.00"));
        for i in 1..=256 { w.record(Duration::from_millis(i)); }
        assert!(w.summary().contains("128.00/244.00/254.00"));
    }

    #[test]
    fn native_latency_excludes_gdi_missing_and_reversed_clocks() {
        use v2_vision::FrameCaptureSource::{Native, GdiCopyComplete};
        let p = SessionPerformance::default();
        let base = Instant::now();
        let at = |ms| base + Duration::from_millis(ms);
        let mut f = crate::step_metrics::FrameTiming {
            seq: 1, captured: Some(base), source: Some(Native), dequeued: at(10), inferred: at(40),
        };
        p.capture(Duration::ZERO, true);
        p.pad_submission(f, at(260));
        p.pad_submission(f, base);
        f.source = Some(GdiCopyComplete);
        p.pad_submission(f, at(60));
        f.captured = None;
        f.source = None;
        p.pad_submission(f, at(50));
        assert_eq!(p.native_to_pad.samples.load(Relaxed), 1);
        assert_eq!(p.dequeue_to_pad.samples.load(Relaxed), 3);
        assert_eq!(p.dequeue_to_pad.over_250ms.load(Relaxed), 0);
        assert!(p.render().unwrap().contains("峰值 260.00 ms，超过 250 ms 共 1 次"));
    }

    #[test]
    fn reload_preserves_totals_and_needs_fresh_progress() {
        let p = SessionPerformance::default();
        p.ocr_cache(2, 1, 0);
        p.ocr_cache(2, 1, 0);
        p.record_recovery(false);
        p.ocr_cache(3, 1, 0);
        p.record_recovery(true);
        p.ocr_cache(4, 2, 1);
        assert_eq!(p.ocr_cache_hits.load(Relaxed), 7);
        assert_eq!(p.ocr_cache_misses.load(Relaxed), 3);
        p.recovery_frame(false, true);
        assert_eq!(p.recovery_read.load(Relaxed), 0);
        p.recovery_frame(true, false);
        assert_eq!(p.recovery_progress.load(Relaxed), 0);
        p.recovery_frame(true, true);
        p.recovery_frame(true, true);
        assert_eq!(p.recovery_read.load(Relaxed), 1);
        assert_eq!(p.recovery_progress.load(Relaxed), 1);
    }

    #[test]
    fn bounded_ocr_stages_cache_recovery_and_switch_ring() {
        let p = SessionPerformance::default();
        p.capture(Duration::from_millis(2), true);
        p.ocr_stages([
            Duration::from_millis(1),
            Duration::from_millis(9),
            Duration::from_millis(1),
            Duration::from_millis(12),
            Duration::from_millis(0),
        ]);
        p.ocr_cache(3, 1, 2);
        p.record_recovery(false);
        p.record_recovery(true);
        for i in 0..20 {
            p.record_switch_event(format!("ev{i}"));
        }
        let text = p.render().unwrap();
        assert!(text.contains("命中率 75.0%"));
        assert!(text.contains("失效 2 次"));
        assert!(text.contains("重载尝试 2 次，加载成功 1 次"));
        assert!(text.contains("最近 16 条"));
        assert!(!text.contains("ev0"));
        assert!(text.contains("ev19"));
    }

    #[test]
    fn yolo_report_separates_hits_skips_and_actual_stage_samples() {
        let p = SessionPerformance::default();
        p.capture(Duration::from_millis(3), true);
        p.yolo_rejected(3);
        p.yolo_hit();
        p.defer_yolo();
        p.yolo_skip(false);
        p.yolo_skip(true);
        p.yolo_skip(true);
        p.yolo_stages([0.5, 11.0, 0.1]);
        let text = p.render().unwrap();
        assert!(text.contains("无效检测框：3 个"));
        assert!(text.contains("等待同帧 OCR 延后 1 次"));
        assert!(text.contains("同帧复用 1 次，草地跳过 1 次（含稳态），黑屏跳过 2 次"));
        assert!(text.contains("检测推理 最近 1 次 P50/P95/P99：11.00/11.00/11.00 ms"));
    }

    #[test]
    fn report_distinguishes_readbacks_delivery_and_inference_and_keeps_peak() {
        let p = SessionPerformance::default();
        assert!(p.render().is_none());
        p.native_readbacks.store(3, Relaxed);
        p.capture(Duration::from_millis(11), true);
        p.capture(Duration::from_millis(30), false);
        p.evaluated(Some(Duration::from_millis(7)), None);
        let txt = p.render().unwrap();
        for phrase in ["已完成捕获：3", "取到的帧：1", "完成识别流程的帧：1", "30.00 ms", "7.00 ms", "YOLO 峰值：未采到"] {
            assert!(txt.contains(phrase), "{phrase}");
        }
    }

    #[test]
    fn long_soak_trend_compares_early_and_recent_ocr_latency() {
        let perf = SessionPerformance::default();
        perf.capture(Duration::from_millis(5), true);
        for _ in 0..32 {
            perf.evaluated(Some(Duration::from_millis(20)), None);
        }
        for _ in 0..256 {
            perf.evaluated(Some(Duration::from_millis(40)), None);
        }
        let rendered = perf.render().expect("performance summary should render");
        assert!(rendered.contains("长测趋势：初期均值 20.00 ms（前 32 次） vs 最近均值 40.00 ms / P95 40.00 ms"));
    }

    #[test]
    fn menu_settle_metrics_appear_in_performance_report() {
        let perf = SessionPerformance::default();
        perf.capture(Duration::from_millis(5), true);
        perf.record_menu_settle(true, 320, 1180);
        perf.record_menu_settle(true, 480, 1020);
        perf.record_menu_settle(false, 2500, 0);
        let rendered = perf.render().expect("performance summary should render");
        assert!(rendered.contains("动态切页：提前放行 2 次 / 超时 1 次，累计节省 2200 ms"));
    }
}
