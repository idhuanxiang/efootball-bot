//! 预览帧环形缓冲（G30）与陈旧帧检测（G09-①）。
//!
//! - worker 线程持有的捕获器外面包一层 [`TappingCapturer`]（Windows-only）：
//!   每 500ms 把缩到 ≤640 宽的快照写进共享缓冲（最新 1 帧），
//!   宿主侧 `preview_frame` / 诊断包从这里取图，与 bot 决策解耦——
//!   取帧失败、编码失败都不影响挂机。
//! - 预览和诊断首次读取时生成 PNG，其他读取者复用同一份编码。
//! - [`StaleTracker`] 是纯逻辑（跨平台可单测）：`LastFrameAt` 超 10s 无新帧即
//!   判定陈旧（与 C# `ObservationService.StaleFrameMs=10000` 同口径）；
//!   黑帧另计：连续得到黑帧 12s 时请求切换捕获后端，短暂过场不处理。
//!   熔断（C# `CaptureHost` 同款）：3 分钟内重建 ≥3 次，或连续 3 次重建失败 → 停机。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// 陈旧判定阈值：10s 无新帧（C# `StaleFrameMs`）。
pub const STALE_AFTER: Duration = Duration::from_secs(10);
/// 连续取得不可用黑帧的阈值，比短暂过场长；与无帧超时分别处理。
pub const BLACK_AFTER: Duration = Duration::from_secs(12);
/// 熔断窗口：3 分钟内重建达到该次数即停机（C# 熔断口径）。
pub const FUSE_WINDOW: Duration = Duration::from_secs(180);
/// 熔断：窗口内重建次数上限。
pub const FUSE_MAX_REBUILDS: usize = 3;
/// 熔断：连续重建失败次数上限。
pub const FUSE_MAX_FAILURES: u32 = 3;
/// 预览帧最长边（宽）上限：640（预览/诊断/采样共用，省编码与磁盘）。
pub const PREVIEW_MAX_WIDTH: u32 = 640;
/// 保存预览快照的最短间隔。
pub const ENCODE_MIN_INTERVAL: Duration = Duration::from_millis(500);

/// 最新一帧，按需编码并缓存 PNG。
#[derive(Debug)]
pub struct LatestFrame {
    rgb: Vec<u8>,
    png: std::sync::OnceLock<Option<Vec<u8>>>,
    pub width: u32,
    pub height: u32,
    /// 是否基本全黑（`Frame::mostly_black` 同口径，供停靠盲视判断用）。
    pub black: bool,
    pub at: SystemTime,
}

impl LatestFrame {
    pub fn new(rgb: Vec<u8>, width: u32, height: u32, black: bool, at: SystemTime) -> Self {
        Self {
            rgb,
            png: std::sync::OnceLock::new(),
            width,
            height,
            black,
            at,
        }
    }

    /// Resize the given capture, not the latest preview. Used for paired samples.
    pub fn from_capture(frame: &v2_vision::Frame, black: bool) -> Option<Self> {
        let (rgb, w, h) = downsample_rgb(
            &frame.bgra, frame.w, frame.h, frame.stride, PREVIEW_MAX_WIDTH,
        )?;
        Some(Self::new(rgb, w, h, black, SystemTime::now()))
    }

    pub fn png(&self) -> Option<&[u8]> {
        self.png
            .get_or_init(|| encode_rgb_png(&self.rgb, self.width, self.height))
            .as_deref()
    }
}

/// 共享帧环（最新 1 帧；`None` = 尚未收到任何帧）。
pub type FrameRing = Arc<Mutex<FrameBuffer>>;

const PREVIEW_CAPTURE_INTERVAL: Duration = Duration::from_millis(50);
const HEADLESS_CAPTURE_INTERVAL: Duration = Duration::from_millis(200);

fn session_capture_interval(preview_requested: bool) -> Duration {
    if preview_requested { PREVIEW_CAPTURE_INTERVAL } else { HEADLESS_CAPTURE_INTERVAL }
}

#[derive(Default)]
pub struct FrameBuffer {
    pub latest: Option<Arc<LatestFrame>>,
    history: std::collections::VecDeque<Arc<LatestFrame>>,
    pub history_enabled: bool,
    pub preview_requested: bool,
    pub performance: Option<Arc<v2_bot::session_perf::SessionPerformance>>,
    pub session_generation: u64,
}

impl FrameBuffer {
    pub fn begin_session(&mut self, generation: u64, history_enabled: bool) {
        self.session_generation = generation;
        self.performance = Some(Arc::default());
        self.history.clear();
        self.latest = None;
        self.history_enabled = history_enabled;
    }

    pub fn configure_history(&mut self, enabled: bool) {
        if enabled != self.history_enabled {
            self.history.clear();
            self.history_enabled = enabled;
        }
    }

    pub fn record(&mut self, frame: Arc<LatestFrame>) {
        if self.history_enabled {
            if self.history.len() == 8 {
                self.history.pop_front();
            }
            self.history.push_back(Arc::clone(&frame));
        }
        self.latest = Some(frame);
    }

    pub fn history(&self) -> Vec<Arc<LatestFrame>> {
        self.history.iter().cloned().collect()
    }
}

/// 新建空帧环。
#[must_use]
pub fn new_frame_ring() -> FrameRing {
    Arc::new(Mutex::new(FrameBuffer::default()))
}

/// 把一帧 BGRA 下采样到 `max_width` 宽并编码为 PNG（RGB 8-bit）。
/// 最近邻下采样：预览/诊断够用，且比双线性快一个量级。
/// 返回 `(png 字节, 宽, 高)`；编码失败返回空（调用方不得因此停机）。
pub fn encode_frame_png(
    bgra: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    max_width: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let (rgb, width, height) = downsample_rgb(bgra, w, h, stride, max_width)?;
    Some((encode_rgb_png(&rgb, width, height)?, width, height))
}

fn downsample_rgb(
    bgra: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    max_width: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if w == 0 || h == 0 || bgra.is_empty() || max_width == 0 {
        return None;
    }
    let scale = if w > max_width {
        f64::from(max_width) / f64::from(w)
    } else {
        1.0
    };
    let out_w = ((f64::from(w) * scale).round() as u32).max(1);
    let out_h = ((f64::from(h) * scale).round() as u32).max(1);
    let mut rgb = Vec::with_capacity((out_w * out_h * 3) as usize);
    let stride = stride as usize;
    for y in 0..out_h {
        let src_y = ((f64::from(y) / scale) as usize).min((h - 1) as usize);
        let row = src_y * stride;
        for x in 0..out_w {
            let src_x = ((f64::from(x) / scale) as usize).min((w - 1) as usize);
            let i = row + src_x * 4;
            if i + 2 >= bgra.len() {
                return None;
            }
            rgb.push(bgra[i + 2]);
            rgb.push(bgra[i + 1]);
            rgb.push(bgra[i]);
        }
    }
    Some((rgb, out_w, out_h))
}

fn encode_rgb_png(rgb: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(rgb).ok()?;
    }
    Some(out)
}

/// 陈旧帧跟踪器（纯逻辑）：记 `LastFrameAt`，判陈旧、记重建、判熔断。
/// 时间全部由调用方传入 `Instant`，便于单测推时间。
#[derive(Debug)]
pub struct StaleTracker {
    last_frame_at: Option<Instant>,
    black_since: Option<Instant>,
    rebuilds: Vec<Instant>,
    failures: u32,
}

/// 重建一次后的裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildOutcome {
    /// 可继续跑。
    Ok,
    /// 熔断：停机（附原因）。
    Fuse(&'static str),
}

impl StaleTracker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_frame_at: None,
            black_since: None,
            rebuilds: Vec::new(),
            failures: 0,
        }
    }

    /// 开始新一轮捕获（包括切换窗口后）：重置上一轮的黑帧证据。
    pub fn note_frame(&mut self, now: Instant) {
        self.last_frame_at = Some(now);
        self.black_since = None;
    }

    /// 同一帧既更新取帧活性，也更新画面质量；一张正常帧即清除黑帧证据。
    pub fn note_frame_quality(&mut self, now: Instant, black: bool) {
        if !black {
            // A real healthy frame ends a failed recovery episode.
            self.failures = 0;
            self.note_frame(now);
            return;
        }
        if self.is_stale(now) {
            // A long delivery gap is not evidence of continuously black frames.
            self.black_since = None;
        }
        self.black_since.get_or_insert(now);
        self.last_frame_at = Some(now);
    }

    /// 仅由实际收到的连续黑帧推进：单张黑帧后断流仍走无帧恢复。
    #[must_use]
    pub fn has_persistent_black(&self) -> bool {
        self.black_since.zip(self.last_frame_at).is_some_and(|(start, last)| {
            last.saturating_duration_since(start) >= BLACK_AFTER
        })
    }

    /// 是否陈旧：超过 10s 无新帧（从未收到帧时按“刚启动”不判陈旧，
    /// 调用方应在首次取帧成功后再开始计时——这里用 `None → false`）。
    #[must_use]
    pub fn is_stale(&self, now: Instant) -> bool {
        match self.last_frame_at {
            Some(t) => now.duration_since(t) >= STALE_AFTER,
            None => false,
        }
    }

    /// 记一次重建结果，返回是否熔断。
    /// - 成功：失败计数清零；3 分钟窗口内重建 ≥3 次 → 熔断；
    /// - 失败：同一次无可用帧期间连续失败 ≥3 次 → 熔断。
    pub fn note_rebuild(&mut self, ok: bool, now: Instant) -> RebuildOutcome {
        if ok {
            self.failures = 0;
            self.note_frame(now);
            self.rebuilds
                .retain(|t| now.duration_since(*t) < FUSE_WINDOW);
            self.rebuilds.push(now);
            if self.rebuilds.len() >= FUSE_MAX_REBUILDS {
                return RebuildOutcome::Fuse("捕获 3 分钟内重建已达 3 次，熔断停机");
            }
            RebuildOutcome::Ok
        } else {
            self.failures += 1;
            if self.failures >= FUSE_MAX_FAILURES {
                return RebuildOutcome::Fuse("捕获重建连续失败 3 次，熔断停机");
            }
            RebuildOutcome::Ok
        }
    }
}

impl Default for StaleTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// 捕获器包装（Windows-only）：把每帧抄一份进帧环，并更新陈旧跟踪器。
/// 决策路径（`run_step`）不受影响：取帧/编码失败都只记不抛。
#[cfg(target_os = "windows")]
pub struct TappingCapturer {
    inner: Box<dyn v2_vision::Capturer>,
    ring: FrameRing,
    stale: Arc<Mutex<StaleTracker>>,
    last_snapshot: Instant,
    polled: bool,
    fresh_frame_black: Option<bool>,
    diagnostic_source: bool,
    last_gdi_poll: Option<Instant>,
    synchronous_readbacks: Option<Arc<std::sync::atomic::AtomicU64>>,
}

#[cfg(target_os = "windows")]
impl TappingCapturer {
    #[must_use]
    pub fn new(inner: Box<dyn v2_vision::Capturer>, ring: FrameRing) -> Self {
        let mut stale = StaleTracker::new();
        stale.note_frame(Instant::now());
        Self::with_tracker(inner, ring, Arc::new(Mutex::new(stale)))
    }

    pub fn preview(inner: Box<dyn v2_vision::Capturer>, ring: FrameRing) -> Self {
        let mut stale = StaleTracker::new();
        stale.note_frame(Instant::now());
        Self::build(inner, ring, Arc::new(Mutex::new(stale)), false)
    }

    pub fn with_tracker(
        inner: Box<dyn v2_vision::Capturer>,
        ring: FrameRing,
        stale: Arc<Mutex<StaleTracker>>,
    ) -> Self {
        Self::build(inner, ring, stale, true)
    }

    fn build(
        mut inner: Box<dyn v2_vision::Capturer>, ring: FrameRing,
        stale: Arc<Mutex<StaleTracker>>, diagnostic_source: bool,
    ) -> Self {
        let synchronous_readbacks = if diagnostic_source {
            let counter = ring.lock().unwrap_or_else(|e| e.into_inner())
                .performance.as_ref().map(|p| Arc::clone(&p.native_readbacks));
            counter.filter(|count| !inner.set_readback_counter(Arc::clone(count)))
        } else { None };
        Self {
            inner,
            ring,
            stale,
            last_snapshot: Instant::now() - ENCODE_MIN_INTERVAL,
            polled: false,
            fresh_frame_black: None,
            diagnostic_source,
            last_gdi_poll: None,
            synchronous_readbacks,
        }
    }

    /// 陈旧跟踪器（worker 循环每拍读它判陈旧/记重建）。
    #[must_use]
    pub fn stale(&self) -> Arc<Mutex<StaleTracker>> {
        Arc::clone(&self.stale)
    }

    pub fn take_frame_black(&mut self) -> Option<bool> {
        self.fresh_frame_black.take()
    }

    /// No request during a scheduled break is not a lost capture frame.
    pub fn take_poll_attempt(&mut self) -> bool {
        std::mem::take(&mut self.polled)
    }

    /// 后端名（诊断用）。
    #[must_use]
    pub fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }
}

#[cfg(target_os = "windows")]
impl v2_vision::Capturer for TappingCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> std::io::Result<Option<v2_vision::Frame>> {
        self.polled = true;
        self.fresh_frame_black = None;
        if self.diagnostic_source {
            let preview = self.ring.lock().unwrap_or_else(|e| e.into_inner()).preview_requested;
            let interval = session_capture_interval(preview);
            self.inner.set_min_frame_interval(interval);
            // GDI is a synchronous pull backend, not a LatestCapture worker.
            if self.inner.backend_name() == "gdi" {
                if let Some(ready) = self.last_gdi_poll.map(|at| at + interval) {
                    let left = ready.saturating_duration_since(Instant::now());
                    if !left.is_zero() {
                        if left >= Duration::from_millis(u64::from(timeout_ms)) {
                            std::thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
                            return Ok(None);
                        }
                        std::thread::sleep(left);
                    }
                }
                self.last_gdi_poll = Some(Instant::now());
            }
        }
        let frame = self.inner.next_frame(timeout_ms)?;
        let now = Instant::now();
        if let Some(f) = frame.as_ref() {
            if let Some(count) = &self.synchronous_readbacks {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let black = f.mostly_black();
            self.fresh_frame_black = Some(black);
            if let Ok(mut stale) = self.stale.lock() {
                stale.note_frame_quality(now, black);
            }
            // 抓帧线程仅缩图。预览、采样或诊断需要时才编码。
            if now.duration_since(self.last_snapshot) >= ENCODE_MIN_INTERVAL {
                self.last_snapshot = now;
                if let Some((rgb, w, h)) =
                    downsample_rgb(&f.bgra, f.w, f.h, f.stride, PREVIEW_MAX_WIDTH)
                {
                    if let Ok(mut ring) = self.ring.lock() {
                        let frame = Arc::new(LatestFrame::new(rgb, w, h, black, SystemTime::now()));
                        if self.diagnostic_source {
                            ring.record(frame);
                        } else {
                            ring.latest = Some(frame);
                        }
                    }
                }
            }
        }
        Ok(frame)
    }

    fn next_frame_with_quality(
        &mut self,
        timeout_ms: u32,
    ) -> std::io::Result<Option<(v2_vision::Frame, bool)>> {
        Ok(self.next_frame(timeout_ms)?.map(|frame| {
            // next_frame clears the previous result and records this one.
            // Leave it available for the worker's black-frame recovery too.
            let black = self.fresh_frame_black.unwrap_or_else(|| frame.mostly_black());
            (frame, black)
        }))
    }

    fn last_capture_stamp(&self) -> Option<v2_vision::FrameCaptureStamp> {
        self.inner.last_capture_stamp()
    }

    fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }

    fn discard_frames_before(&mut self, cutoff: Instant) {
        self.inner.discard_frames_before(cutoff);
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.inner.recycle(buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_cadence_follows_preview_switch_across_session_start() {
        let mut frames = FrameBuffer::default();
        assert_eq!(session_capture_interval(frames.preview_requested), Duration::from_millis(200));
        frames.preview_requested = true;
        frames.begin_session(1, false);
        assert_eq!(session_capture_interval(frames.preview_requested), Duration::from_millis(50));
        frames.preview_requested = false;
        assert_eq!(session_capture_interval(frames.preview_requested), Duration::from_millis(200));
    }

    #[test]
    fn preview_snapshot_encodes_once_on_demand() {
        let frame = LatestFrame::new(vec![1, 2, 3], 1, 1, false, SystemTime::now());
        assert!(frame.png.get().is_none());
        let png = frame.png().unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(png.as_ptr(), frame.png().unwrap().as_ptr());
    }

    fn gradient_frame(w: u32, h: u32) -> (Vec<u8>, u32) {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                bgra.push((x % 256) as u8);
                bgra.push((y % 256) as u8);
                bgra.push(128);
                bgra.push(255);
            }
        }
        (bgra, w * 4)
    }

    #[test]
    fn encode_png_downsamples_and_stays_fast() {
        let (bgra, stride) = gradient_frame(1280, 720);
        let start = Instant::now();
        let (png, w, h) =
            encode_frame_png(&bgra, 1280, 720, stride, PREVIEW_MAX_WIDTH).expect("应能编码");
        let elapsed = start.elapsed();
        assert_eq!((w, h), (640, 360));
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "应为合法 PNG");
        assert!(
            (png.len() as u64) < 1280 * 720 * 4,
            "PNG 应比原始 BGRA 小得多，实际 {} 字节",
            png.len()
        );
        // 关键路径耗时上界：200ms 节拍里编码一帧不得超过 100ms（留一半预算给决策）。
        assert!(
            elapsed < Duration::from_millis(100),
            "1280×720 下采样编码耗时 {elapsed:?}，超过 100ms 上界"
        );
        eprintln!(
            "PNG 编码 1280×720→640×360：{} 字节，耗时 {elapsed:?}",
            png.len()
        );
    }

    #[test]
    fn encode_rejects_empty_frame() {
        assert!(encode_frame_png(&[], 0, 0, 0, PREVIEW_MAX_WIDTH).is_none());
    }

    #[test]
    fn short_black_transition_and_single_black_then_stall_are_not_persistent() {
        let mut t = StaleTracker::new();
        let start = Instant::now();
        t.note_frame_quality(start, true);
        t.note_frame_quality(start + Duration::from_secs(4), true);
        t.note_frame_quality(start + Duration::from_secs(8), false);
        t.note_frame_quality(start + Duration::from_secs(9), true);
        let stall = start + Duration::from_secs(20);
        assert!(t.is_stale(stall));
        assert!(!t.has_persistent_black());
        // A second black frame after a long gap starts a new interval.
        t.note_frame_quality(stall, true);
        assert!(!t.is_stale(stall));
        assert!(!t.has_persistent_black());
    }

    #[test]
    fn black_frames_keep_arriving_but_trigger_bounded_recovery() {
        let mut t = StaleTracker::new();
        let start = Instant::now();
        for attempt in 0..3 {
            let base = start + Duration::from_secs(20 * attempt);
            for secs in [0, 4, 8, 11] {
                let now = base + Duration::from_secs(secs);
                t.note_frame_quality(now, true);
                assert!(!t.has_persistent_black());
                assert!(!t.is_stale(now));
            }
            let now = base + BLACK_AFTER;
            t.note_frame_quality(now, true);
            assert!(!t.is_stale(now));
            assert!(t.has_persistent_black());
            let outcome = t.note_rebuild(true, now);
            assert!(!t.has_persistent_black(), "await new evidence after rebind");
            assert_eq!(matches!(outcome, RebuildOutcome::Fuse(_)), attempt == 2);
        }
    }

    #[test]
    fn failed_rebuild_keeps_black_evidence_until_a_usable_frame_arrives() {
        let mut t = StaleTracker::new();
        let start = Instant::now();
        for secs in [0, 4, 8, 12] {
            t.note_frame_quality(start + Duration::from_secs(secs), true);
        }
        assert_eq!(t.note_rebuild(false, start + BLACK_AFTER), RebuildOutcome::Ok);
        assert!(t.has_persistent_black());
        t.note_frame_quality(start + Duration::from_secs(13), false);
        assert!(!t.has_persistent_black());
    }

    #[test]
    fn stale_tracker_fires_after_10s_and_fuses() {
        let mut t = StaleTracker::new();
        let t0 = Instant::now();
        assert!(!t.is_stale(t0), "从未收到帧时不判陈旧");
        t.note_frame(t0);
        assert!(!t.is_stale(t0 + Duration::from_secs(9)));
        assert!(t.is_stale(t0 + Duration::from_secs(10)));
        // 3 分钟内重建 3 次 → 熔断。
        assert_eq!(t.note_rebuild(true, t0), RebuildOutcome::Ok);
        assert_eq!(
            t.note_rebuild(true, t0 + Duration::from_secs(60)),
            RebuildOutcome::Ok
        );
        assert_eq!(
            t.note_rebuild(true, t0 + Duration::from_secs(120)),
            RebuildOutcome::Fuse("捕获 3 分钟内重建已达 3 次，熔断停机")
        );
        // 连续失败 3 次 → 熔断。
        let mut t2 = StaleTracker::new();
        assert_eq!(t2.note_rebuild(false, t0), RebuildOutcome::Ok);
        assert_eq!(t2.note_rebuild(false, t0), RebuildOutcome::Ok);
        assert_eq!(
            t2.note_rebuild(false, t0),
            RebuildOutcome::Fuse("捕获重建连续失败 3 次，熔断停机")
        );
        // 成功一次清零失败计数；窗口外的旧重建不计入。
        let mut t3 = StaleTracker::new();
        assert_eq!(t3.note_rebuild(false, t0), RebuildOutcome::Ok);
        assert_eq!(t3.note_rebuild(true, t0), RebuildOutcome::Ok);
        assert_eq!(
            t3.note_rebuild(true, t0 + Duration::from_secs(200)),
            RebuildOutcome::Ok,
            "200s 后的重建应已出 3 分钟窗口"
        );
    }
}
