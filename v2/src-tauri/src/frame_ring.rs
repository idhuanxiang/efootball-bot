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

/// 解除停靠时已等过一次加载期，只给窗口重绘留出短暂的验证时间。
pub fn black_timeout(compat_mode: bool, verifying_unpark: bool) -> Duration {
    if verifying_unpark {
        Duration::from_secs(4)
    } else if compat_mode {
        BLACK_AFTER * 2
    } else {
        BLACK_AFTER
    }
}

/// 熔断窗口：3 分钟内重建达到该次数即停机（C# 熔断口径）。
pub const FUSE_WINDOW: Duration = Duration::from_secs(180);
/// 熔断：窗口内重建次数上限。
pub const FUSE_MAX_REBUILDS: usize = 3;
/// 熔断：连续重建失败次数上限。
pub const FUSE_MAX_FAILURES: u32 = 3;
/// 预览帧最长边上限：640（实时预览用，省编码与磁盘）。
pub const PREVIEW_MAX_WIDTH: u32 = 640;

/// 关键故障与动作前后反馈帧的高清最长边上限：1280（仅限 WGC 窗口帧，懒编码 PNG）。
pub const FEEDBACK_HD_MAX_WIDTH: u32 = 1280;

/// 手动采样与全流程采集原图最长边上限：2560（保留 720p/1080p/2K 原始分辨率）。
pub const SAMPLE_MAX_WIDTH: u32 = 2560;
/// 保存预览快照的最短间隔。
pub const ENCODE_MIN_INTERVAL: Duration = Duration::from_millis(500);

// A still menu can have identical pixels for minutes. Only a native presentation
// clock proves a duplicate or out-of-order frame. GDI records copy completion.
pub(crate) fn fresh_capture(
    frame: &v2_vision::Frame,
    stamp: Option<v2_vision::FrameCaptureStamp>,
    previous_native: Option<Instant>,
    now: Instant,
) -> bool {
    if frame.w == 0 || frame.h == 0
        || frame.w.checked_mul(4).is_none_or(|row| row > frame.stride)
        || (frame.stride as usize).checked_mul(frame.h as usize)
            .is_none_or(|size| size > frame.bgra.len())
    { return false; }
    let Some(stamp) = stamp.filter(|s| s.source == v2_vision::FrameCaptureSource::Native) else {
        return true;
    };
    // The conversion from the presentation clock to Instant has sub-ms jitter.
    now.checked_duration_since(stamp.at).is_some_and(|age| age < STALE_AFTER)
        && previous_native.is_none_or(|last| stamp.at.saturating_duration_since(last) >= Duration::from_millis(1))
}

/// 最新一帧，按需编码并缓存 PNG。
#[derive(Debug, Clone)]
pub struct LatestFrame {
    pixels: Arc<PreviewPixels>,
    native_control: Option<Arc<NativeControl>>,
    pub decision: std::sync::OnceLock<String>,
    pub width: u32,
    pub height: u32,
    pub black: bool,
    pub at: SystemTime,
    // Only the worker's game-window WGC source can set this.
    pub(crate) feedback_window_only: bool,
    pub(crate) feedback_role: Option<&'static str>,
}

#[derive(Debug)]
struct NativeControl {
    rgb: Vec<u8>,
    width: u32,
    height: u32,
}

#[derive(Debug)]
struct PreviewPixels {
    rgb: Vec<u8>,
    png: std::sync::OnceLock<Option<Vec<u8>>>,
}

impl LatestFrame {
    pub fn new(rgb: Vec<u8>, width: u32, height: u32, black: bool, at: SystemTime) -> Self {
        Self {
            decision: Default::default(),
            native_control: None,
            pixels: Arc::new(PreviewPixels { rgb, png: Default::default() }),
            width,
            height,
            black,
            at,
            feedback_window_only: false,
            feedback_role: None,
        }
    }

    /// Resize the given capture, not the latest preview. Used for paired samples.
    pub fn from_capture(frame: &v2_vision::Frame, black: bool) -> Option<Self> {
        let (rgb, w, h) = downsample_rgb(
            &frame.bgra, frame.w, frame.h, frame.stride, PREVIEW_MAX_WIDTH,
        )?;
        Some(Self::new(rgb, w, h, black, SystemTime::now()))
    }

    /// Preserve native capture resolution (up to `SAMPLE_MAX_WIDTH`) for training
    /// samples, manual snapshots, and OCR regression captures.
    pub fn from_capture_full(frame: &v2_vision::Frame, black: bool) -> Option<Self> {
        let (rgb, w, h) = downsample_rgb(
            &frame.bgra, frame.w, frame.h, frame.stride, SAMPLE_MAX_WIDTH,
        )?;
        Some(Self::new(rgb, w, h, black, SystemTime::now()))
    }

    // Only the window source can contribute action or fault details.
    fn feedback_detail(frame: &v2_vision::Frame, window: bool, critical: bool, black: bool) -> Option<Self> {
        if !window || !critical || black || frame.w.max(frame.h) <= PREVIEW_MAX_WIDTH {
            return None;
        }
        let (rgb, w, h) = downsample_rgb(&frame.bgra, frame.w, frame.h, frame.stride, FEEDBACK_HD_MAX_WIDTH)?;
        let mut result = Self::new(rgb, w, h, false, SystemTime::now());
        result.feedback_window_only = true;
        Some(result)
    }

    #[cfg(test)]
    pub(crate) fn feedback_test_window(&self) -> Self {
        Self {
            native_control: None,
            pixels: Arc::clone(&self.pixels), decision: self.decision.clone(), width: self.width,
            height: self.height, black: self.black, at: self.at, feedback_window_only: true,
            feedback_role: self.feedback_role,
        }
    }

    // Retain bounded, raw pixels only from a game-window capture. Compression
    // happens only on an opt-in feedback export, never on the input path.
    pub(crate) fn with_control(mut self, frame: &v2_vision::Frame, pct: [u8; 4]) -> Self {
        let [l, t, r, b] = pct;
        if !self.feedback_window_only || self.black || l >= r || t >= b || r > 100 || b > 100
            || frame.w > 8192 || frame.h > 8192 || frame.stride < frame.w * 4
            || frame.stride as u64 * frame.h as u64 > frame.bgra.len() as u64 {
            return self;
        }
        let x = frame.w * u32::from(l) / 100;
        let y = frame.h * u32::from(t) / 100;
        let width = frame.w * u32::from(r) / 100 - x;
        let height = frame.h * u32::from(b) / 100 - y;
        if width == 0 || height == 0 || width * height > 1_500_000 { return self; }
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for row in y..y + height {
            let start = row as usize * frame.stride as usize + x as usize * 4;
            for px in frame.bgra[start..start + width as usize * 4].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        self.native_control = Some(Arc::new(NativeControl { rgb, width, height }));
        self
    }

    pub(crate) fn control_png(&self) -> Option<Vec<u8>> {
        let crop = self.native_control.as_ref()?;
        encode_rgb_png(&crop.rgb, crop.width, crop.height)
    }

    pub fn png(&self) -> Option<&[u8]> {
        self.pixels.png
            .get_or_init(|| encode_rgb_png(&self.pixels.rgb, self.width, self.height))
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
    feedback: FeedbackFrames,
    previous_failure: Option<PreviousFailure>,
}

#[derive(Default)]
struct FeedbackFrames {
    fault: Option<Arc<LatestFrame>>,
    unchanged: Option<[Arc<LatestFrame>; 2]>,
    progress: Option<Arc<LatestFrame>>,
    pending: Option<(u64, Arc<LatestFrame>)>,
    before: Option<Arc<LatestFrame>>,
    after: Option<Arc<LatestFrame>>,
    latest: Option<Arc<LatestFrame>>,
    decisions: std::collections::VecDeque<String>,
    terminal_frame: Option<Arc<LatestFrame>>,
    terminal_decision: Option<String>,
}

/// One bounded in-memory record from the previous abnormal/protected stop.
/// The old generation never participates in active navigation, preview or replay.
#[derive(Clone)]
pub(crate) struct PreviousFailure {
    pub generation: u64,
    pub scenario: Option<String>,
    pub stop_reason: Option<String>,
    pub last_error: Option<String>,
    pub saved_at: SystemTime,
    pub frame: Option<Arc<LatestFrame>>,
    pub frame_is_terminal: bool,
    pub terminal_decision: Option<String>,
    pub recent_decisions: Vec<String>,
}

#[derive(Default)]
pub(crate) struct FeedbackSnapshot {
    pub preview: Option<Arc<LatestFrame>>,
    pub history: Vec<Arc<LatestFrame>>,
    pub decisions: Vec<String>,
    pub generation: u64,
    pub previous_failure: Option<PreviousFailure>,
}

const PREVIOUS_FAILURE_TTL: Duration = Duration::from_secs(3600);
const PREVIOUS_FAILURE_DECISIONS: usize = 6;

impl FrameBuffer {
    pub fn begin_session(&mut self, generation: u64, history_enabled: bool) {
        self.session_generation = generation;
        self.performance = Some(Arc::default());
        self.history.clear();
        self.feedback = Default::default();
        if self.previous_failure().is_none() { self.previous_failure = None; }
        self.latest = None;
        self.history_enabled = history_enabled;
    }

    /// Call before resetting host/session state. Normal stops do not replace
    /// an earlier failure. Stale generations cannot claim another worker's frame.
    pub(crate) fn archive_previous_failure(&mut self, generation: u64,
        scenario: Option<&str>, stop_reason: Option<&str>, last_error: Option<&str>,
    ) {
        if self.session_generation != generation || scenario.is_none() {
            return;
        }
        // The caller checked actual failure semantics, not the wording of the
        // stop message. A host outage may have no terminal frame or decision.
        let terminal = self.feedback.terminal_frame.clone();
        let frame_is_terminal = terminal.is_some();
        let frame = terminal.or_else(|| self.feedback.latest.clone());
        // Reopening can be refused before any capture or input. A follow-up
        // rejection of the same pending parking recovery must not overwrite
        // the original window fault with a zero-frame session. Keep the old
        // timestamp (the TTL is not extended) and never reuse its pixels in
        // current navigation; other new failures still replace it.
        let blocked_recovery = [stop_reason, last_error].into_iter().flatten().any(|s|
            s.contains("[窗口恢复] 启动拦截") || s.contains("存在尚未核实的停靠恢复记录"));
        if frame.is_none() && self.feedback.decisions.is_empty() && blocked_recovery
            && self.previous_failure().is_some_and(|old| {
                (old.frame.is_some() || !old.recent_decisions.is_empty())
                    && [old.stop_reason.as_deref(),old.last_error.as_deref()].into_iter().flatten().any(|s|
                        s.contains("停靠") || s.contains("窗口恢复") || s.contains("恢复画面"))
            })
        {
            return;
        }
        self.previous_failure = Some(PreviousFailure {
            generation,
            scenario: scenario.map(str::to_owned),
            stop_reason: stop_reason.map(str::to_owned),
            last_error: last_error.map(str::to_owned),
            saved_at: SystemTime::now(),
            frame,
            frame_is_terminal,
            terminal_decision: self.feedback.terminal_decision.clone(),
            recent_decisions: self.feedback.decisions.iter().rev()
                .take(PREVIOUS_FAILURE_DECISIONS).rev().cloned().collect(),
        });
    }

    pub(crate) fn previous_failure(&self) -> Option<PreviousFailure> {
        self.previous_failure.as_ref()
            .filter(|failure| failure.generation != self.session_generation
                && failure.saved_at.elapsed().is_ok_and(|age| age <= PREVIOUS_FAILURE_TTL))
            .cloned()
    }

    pub fn configure_history(&mut self, enabled: bool) {
        if enabled != self.history_enabled {
            self.history.clear();
            self.history_enabled = enabled;
        }
    }

    pub fn record(&mut self, frame: Arc<LatestFrame>) {
        let _ = self.record_recycling(frame);
    }

    fn record_recycling(&mut self, mut frame: Arc<LatestFrame>) -> Vec<u8> {
        let mut spare = None;
        // Reuse only immutable pixels. Each capture keeps its own time and quality.
        if self.history_enabled || self.preview_requested {
            if let (Some(previous), Some(next)) = (&self.latest, Arc::get_mut(&mut frame)) {
                // A blinking focus ring alternates between two frames. Check at
                // most one extra buffer and always require full pixel equality.
                let same = |p: &LatestFrame| (next.width, next.height) == (p.width, p.height)
                    && next.pixels.rgb == p.pixels.rgb;
                let identical = if same(previous) { Some(previous) } else {
                    self.history.iter().rev().nth(1)
                        .filter(|older| !Arc::ptr_eq(&older.pixels, &previous.pixels) && same(older))
                };
                if let Some(prior) = identical {
                    spare = Some(std::mem::replace(&mut next.pixels, Arc::clone(&prior.pixels)));
                }
            }
        }
        let evicted = if self.history_enabled {
            let old = if self.history.len() == 8 { self.history.pop_front() } else { None };
            self.history.push_back(Arc::clone(&frame));
            self.latest = Some(frame);
            old
        } else {
            self.latest.replace(frame)
        };
        // Both the frame and its pixels can be shared with a PNG reader,
        // feedback or history. Recycle only after the last owner releases them.
        spare.or_else(|| evicted.and_then(|f| Arc::try_unwrap(f).ok()).map(|f| f.pixels))
            .and_then(|p| Arc::try_unwrap(p).ok()).map(|p| p.rgb).unwrap_or_default()
    }

    fn feedback_roles(&self, hint: v2_vision::FeedbackFrameHint, sampled: bool) -> [bool; 4] {
        [
            hint.visible_progress,
            hint.input_submitted,
            hint.observed_input.is_some_and(|sequence| {
                self.feedback.pending.as_ref().is_some_and(|(frame, _)| *frame == sequence)
            }),
            sampled || self.feedback.latest.is_none() || hint.inference_fault || hint.notice_fault
                || hint.terminal_fault || hint.native_region_pct.is_some(),
        ]
    }

    fn retain_feedback(&mut self, hint: v2_vision::FeedbackFrameHint, sampled: bool, image: &LatestFrame, decision: &str) {
        if !image.feedback_window_only || image.black { return; }
        let [progress, before, after, latest] = self.feedback_roles(hint, sampled);
        // Paired screenshots may have different decisions but identical HD
        // pixels. Share only on exact equality inside this session.
        let pixels = if after {
            self.feedback.pending.as_ref().map(|(_, p)| p)
                .filter(|p| p.width == image.width && p.height == image.height
                    && p.pixels.rgb == image.pixels.rgb)
                .map_or_else(|| Arc::clone(&image.pixels), |p| Arc::clone(&p.pixels))
        } else { Arc::clone(&image.pixels) };
        let frame = |role| {
            let decision_cell = std::sync::OnceLock::new();
            let _ = decision_cell.set(decision.to_owned());
            Arc::new(LatestFrame {
                native_control: image.native_control.clone(),
                pixels: Arc::clone(&pixels), decision: decision_cell,
                width: image.width, height: image.height, black: image.black, at: image.at,
                feedback_window_only: true, feedback_role: Some(role),
            })
        };
        if hint.terminal_fault { self.feedback.terminal_frame = Some(frame("terminal_fault")); }
        if hint.notice_fault { self.feedback.fault = Some(frame("notice_fault")); }
        else if hint.inference_fault { self.feedback.fault = Some(frame("inference_fault")); }
        if progress { self.feedback.progress = Some(frame("last_progress")); }
        // Commit a pair only when the observation refers to our exact earlier
        // decision. A new submission in this same frame belongs to the next pair.
        if after {
            self.feedback.before = self.feedback.pending.take().map(|(_, frame)| frame);
            self.feedback.after = Some(frame("after_input"));
            // Pin a matched pair across later successful actions. Pixel buffers stay shared.
            if hint.unchanged_focus {
                if let Some(before) = &self.feedback.before {
                    let mut prior = (**before).clone();
                    prior.feedback_role = Some("unchanged_before");
                    self.feedback.unchanged = Some([Arc::new(prior), frame("unchanged_after")]);
                }
            }
        }
        if before { self.feedback.pending = Some((hint.frame, frame("before_input"))); }
        if latest { self.feedback.latest = Some(frame("last_decision")); }
    }

    fn record_terminal_feedback(&mut self, hint: v2_vision::FeedbackFrameHint, text: &str) {
        if hint.terminal_fault {
            // A black or unavailable terminal image must not inherit the
            // earlier terminal frame. Store the text regardless of capture source.
            self.feedback.terminal_decision = Some(text.to_owned());
            self.feedback.terminal_frame = None;
        }
    }

    fn record_feedback_decision(&mut self, text: &str) {
        if self.feedback.decisions.len() == 24 {
            self.feedback.decisions.pop_front();
        }
        self.feedback.decisions.push_back(text.to_owned());
    }

    pub(crate) fn feedback_frames(&self) -> (Option<Arc<LatestFrame>>, Vec<Arc<LatestFrame>>, Vec<String>) {
        let preview = self.latest.as_ref().filter(|f| f.feedback_window_only).cloned();
        let frames = [
            self.feedback.progress.as_ref(), self.feedback.before.as_ref(),
            self.feedback.after.as_ref(), self.feedback.pending.as_ref().map(|(_, f)| f),
            self.feedback.latest.as_ref(), self.feedback.fault.as_ref(), self.feedback.terminal_frame.as_ref(),
        ];
        let mut retained = frames.into_iter().flatten().cloned().collect::<Vec<_>>();
        if let Some(pair) = &self.feedback.unchanged { retained.extend(pair.iter().cloned()); }
        retained.sort_by_key(|frame| frame.at);
        (preview, retained, self.feedback.decisions.iter().cloned().collect())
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

/// 把一帧 BGRA 下采样到最长边不超过 `max_edge` 并编码为 PNG（RGB 8-bit）。
/// 最近邻下采样：预览/诊断够用，且比双线性快一个量级。
/// 返回 `(png 字节, 宽, 高)`；编码失败返回空（调用方不得因此停机）。
pub fn encode_frame_png(
    bgra: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    max_edge: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    let (rgb, width, height) = downsample_rgb(bgra, w, h, stride, max_edge)?;
    Some((encode_rgb_png(&rgb, width, height)?, width, height))
}

fn downsample_rgb(
    bgra: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    max_edge: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    downsample_rgb_into(bgra, w, h, stride, max_edge, Vec::new())
}

fn downsample_rgb_into(
    bgra: &[u8], w: u32, h: u32, stride: u32, max_edge: u32, mut rgb: Vec<u8>,
) -> Option<(Vec<u8>, u32, u32)> {
    if w == 0 || h == 0 || bgra.is_empty() || max_edge == 0 {
        return None;
    }
    let row_bytes = w.checked_mul(4)? as usize;
    let pitch = stride as usize;
    if pitch < row_bytes || ((h - 1) as usize).checked_mul(pitch)?.checked_add(row_bytes)? > bgra.len() {
        return None;
    }
    // A portrait/temporarily distorted window must not bypass the pixel budget.
    let longest = w.max(h);
    let scale = if longest > max_edge {
        f64::from(max_edge) / f64::from(longest)
    } else {
        1.0
    };
    let out_w = ((f64::from(w) * scale).round() as u32).max(1);
    let out_h = ((f64::from(h) * scale).round() as u32).max(1);
    let size = (out_w as usize).checked_mul(out_h as usize)?.checked_mul(3)?;
    if rgb.capacity() < size || rgb.capacity() > size.saturating_mul(2) {
        rgb = Vec::with_capacity(size);
    } else {
        rgb.clear();
    }
    if (out_w, out_h) == (w, h) {
        for y in 0..h as usize {
            for pixel in bgra[y * pitch..y * pitch + row_bytes].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
        return Some((rgb, w, h));
    }
    let stride = stride as usize;
    // Exact integer steps also cover 1080p and 4K without a column lookup allocation.
    if longest == w && matches!(w / out_w, 2 | 3 | 4 | 6) && w.is_multiple_of(out_w) {
        let step = (w / out_w) as usize;
        rgb.resize(out_w as usize * out_h as usize * 3, 0);
        for (y, dest) in rgb.chunks_exact_mut(out_w as usize * 3).enumerate() {
            let row = (y * step).min(h as usize - 1) * stride;
            for (src, dst) in bgra[row..row + row_bytes]
                .chunks_exact(4 * step)
                .zip(dest.as_chunks_mut::<3>().0)
            {
                dst.copy_from_slice(&[src[2], src[1], src[0]]);
            }
        }
        return Some((rgb, out_w, out_h));
    }
    let src_xs: Vec<usize> = (0..out_w)
        .map(|x| ((f64::from(x) / scale) as usize).min((w - 1) as usize))
        .collect();
    for y in 0..out_h {
        let src_y = ((f64::from(y) / scale) as usize).min((h - 1) as usize);
        let row = src_y * stride;
        for &src_x in &src_xs {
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
        enc.set_compression(png::Compression::Fast);
        enc.set_filter(png::FilterType::NoFilter);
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
    slow_transition_at: Option<Instant>,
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
            slow_transition_at: None,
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
            // Learn only from a completed load with continuous delivery.
            // Silence, rebinds and a single late frame are not load samples.
            if !self.is_stale(now) && self.has_persistent_black(Duration::from_secs(8)) {
                self.slow_transition_at = Some(now);
            }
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

    /// Only a recent slow load extends the normal 12s budget. Keep the
    /// decision fixed for this episode even if the hint expires mid-load.
    pub fn recovery_budget(&self, compat: bool, verifying: bool) -> Duration {
        let slow = self.slow_transition_at.zip(self.black_since)
            .is_some_and(|(last, start)| start.saturating_duration_since(last) < Duration::from_secs(300));
        black_timeout(compat || slow, verifying)
    }

    /// 仅由实际收到的连续黑帧推进：单张黑帧后断流仍走无帧恢复。
    #[must_use]
    pub fn has_persistent_black(&self, timeout: Duration) -> bool {
        self.black_since.zip(self.last_frame_at).is_some_and(|(start, last)| {
            last.saturating_duration_since(start) >= timeout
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
    preview_rgb: Vec<u8>,
    pending_preview: std::sync::Weak<LatestFrame>,
    session_generation: u64,
    polled: bool,
    fresh_frame_black: Option<bool>,
    last_native: Option<Instant>,
    diagnostic_source: bool,
    last_gdi_poll: Option<Instant>,
    synchronous_readbacks: Option<Arc<std::sync::atomic::AtomicU64>>,
    input_target: Option<(isize, u32)>,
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
        let session_generation = ring.lock().unwrap_or_else(|e| e.into_inner()).session_generation;
        // A replacement may already have returned a frame to validate_session.
        // Never compare timestamps across sessions or re-use its validation frame.
        let last_native = inner.last_capture_stamp()
            .filter(|s| s.source == v2_vision::FrameCaptureSource::Native).map(|s| s.at);
        Self {
            inner,
            ring,
            stale,
            last_snapshot: Instant::now() - ENCODE_MIN_INTERVAL,
            preview_rgb: Vec::new(),
            pending_preview: Default::default(),
            session_generation,
            polled: false,
            fresh_frame_black: None,
            last_native,
            diagnostic_source,
            last_gdi_poll: None,
            synchronous_readbacks,
            input_target: None,
        }
    }

    /// Bind identity at open, not at the first frame (which could arrive
    /// after a reused HWND is already associated with a different process).
    pub(crate) fn bind_input_target(&mut self, hwnd: isize, pid: u32) {
        self.input_target = Some((hwnd, pid));
    }

    fn target_matches(&self) -> bool {
        self.input_target.is_none_or(|(hwnd, pid)| {
            hwnd != 0 && pid != 0 && crate::window720::window_pid(hwnd) == pid
                && self.ring.lock().unwrap_or_else(|e| e.into_inner()).session_generation
                    == self.session_generation
        })
    }

    /// 陈旧跟踪器（worker 循环每拍读它判陈旧/记重建）。
    #[must_use]
    pub fn stale(&self) -> Arc<Mutex<StaleTracker>> {
        Arc::clone(&self.stale)
    }

    pub fn frame_black(&self) -> Option<bool> {
        self.fresh_frame_black
    }

    /// No request during a scheduled break is not a lost capture frame.
    pub fn take_poll_attempt(&mut self) -> (bool, Option<bool>) {
        (std::mem::take(&mut self.polled), self.fresh_frame_black.take())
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
        self.pending_preview = Default::default();
        self.polled = true;
        self.fresh_frame_black = None;
        if !self.target_matches() {
            return Ok(None);
        }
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
        let Some(f) = self.inner.next_frame(timeout_ms)? else { return Ok(None); };
        if !self.target_matches() {
            self.inner.recycle(f.bgra);
            return Ok(None);
        }
        let now = Instant::now();
        {
            if let Some(count) = &self.synchronous_readbacks {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let stamp = self.inner.last_capture_stamp();
            if !fresh_capture(&f, stamp, self.last_native, now) {
                self.inner.recycle(f.bgra);
                return Ok(None);
            }
            if let Some(stamp) = stamp.filter(|s| s.source == v2_vision::FrameCaptureSource::Native) {
                self.last_native = Some(stamp.at);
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
                    downsample_rgb_into(&f.bgra, f.w, f.h, f.stride, PREVIEW_MAX_WIDTH,
                        std::mem::take(&mut self.preview_rgb))
                {
                    if let Ok(mut ring) = self.ring.lock() {
                        if ring.session_generation != self.session_generation { return Ok(Some(f)); }
                        let mut frame = LatestFrame::new(rgb, w, h, black, SystemTime::now());
                        frame.feedback_window_only = self.inner.backend_name() == "wgc";
                        let frame = Arc::new(frame);
                        if self.diagnostic_source {
                            self.preview_rgb = ring.record_recycling(frame);
                            if let Some(latest) = &ring.latest {
                                self.pending_preview = Arc::downgrade(latest);
                            }
                        } else {
                            ring.latest = Some(frame);
                        }
                    }
                }
            }
        }
        Ok(Some(f))
    }

    fn annotate_preview(&self, build: &dyn Fn() -> String) {
        if let Some(frame) = self.pending_preview.upgrade() {
            frame.decision.get_or_init(build);
        }
    }

    fn retain_feedback(&self, frame: &v2_vision::Frame, hint: v2_vision::FeedbackFrameHint,
        build: &dyn Fn() -> String,
    ) {
        if !self.diagnostic_source { return; }
        let sampled = self.pending_preview.upgrade();
        let window_only = self.inner.backend_name() == "wgc";
        let recent = sampled.is_some();
        let keep_image = self.ring.lock().ok().and_then(|ring| {
            (ring.session_generation == self.session_generation).then(|| {
                let roles = ring.feedback_roles(hint, recent);
                let detail = roles[1] || roles[2] || hint.inference_fault || hint.notice_fault
                    || hint.terminal_fault || hint.native_region_pct.is_some();
                (window_only && !hint.black && roles.into_iter().any(|role| role), detail)
            })
        });
        let Some((keep_image, critical)) = keep_image else { return; };
        // Capture outages can leave only a black or non-window frame.
        // Preserve the decision text even when retaining pixels is forbidden.
        if !keep_image && !recent && !hint.input_submitted && hint.observed_input.is_none()
            && !hint.inference_fault && !hint.notice_fault && !hint.terminal_fault && !hint.visible_progress { return; }
        let text = build();
        // Reuse sampled pixels from this exact capture; otherwise shrink only
        // critical frames, without any additional capture or PNG encoding.
        let image = keep_image.then(|| LatestFrame::feedback_detail(frame, window_only, critical, hint.black)
            .map(|image| Arc::new(match hint.native_region_pct {
                Some(region) => image.with_control(frame, region),
                None => image,
            })).or_else(|| sampled.as_ref().cloned()).or_else(|| {
            let mut image = LatestFrame::from_capture(frame, false)?;
            image.feedback_window_only = true;
            Some(Arc::new(image))
        })).flatten();
        if let Ok(mut ring) = self.ring.lock() {
            if ring.session_generation == self.session_generation {
                ring.record_feedback_decision(&text);
                ring.record_terminal_feedback(hint, &text);
                if let Some(image) = image {
                    ring.retain_feedback(hint, recent, &image, &text);
                }
            }
        }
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
        self.fresh_frame_black.and_then(|_| self.inner.last_capture_stamp())
    }

    fn input_evidence_at(&self) -> Option<Instant> {
        self.fresh_frame_black.and_then(|_| self.inner.input_evidence_at())
    }

    fn input_target_valid(&self) -> bool { self.target_matches() }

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
    fn feedback_pair_reuses_only_identical_pixels_not_decisions() {
        use v2_vision::FeedbackFrameHint as H;
        let mut ring = FrameBuffer::default();
        ring.begin_session(9,false);
        for value in [1,2] {
            let mut make = |v, hint, label| {
                let mut frame = LatestFrame::new(vec![v;3],1,1,false,SystemTime::now());
                frame.feedback_window_only = true;
                ring.retain_feedback(hint,false,&frame,label);
            };
            make(1,H{frame:10,input_submitted:true,..H::default()},"before");
            make(value,H{frame:11,observed_input:Some(10),..H::default()},"after");
            let a = ring.feedback.before.as_ref().unwrap();
            let b = ring.feedback.after.as_ref().unwrap();
            assert_eq!(Arc::ptr_eq(&a.pixels,&b.pixels),value==1);
            assert_ne!(a.decision.get(),b.decision.get());
        }
        let mut blocked = LatestFrame::new(vec![7;3],1,1,false,SystemTime::now());
        let hint = H {frame:12, notice_fault:true,..H::default()};
        ring.retain_feedback(hint,false,&blocked,"not_allowed");
        assert!(ring.feedback.fault.is_none());
        blocked.feedback_window_only = true;
        ring.retain_feedback(hint,false,&blocked,"blocked");
        assert_eq!(ring.feedback.fault.as_ref().unwrap().feedback_role, Some("notice_fault"));
        ring.begin_session(10,false);
        assert!(ring.feedback.fault.is_none());
        assert!(ring.feedback.before.is_none() && ring.feedback.after.is_none());
    }

    #[test]
    fn feedback_keeps_exact_navigation_pairs_and_newest_evidence_per_session() {
        use v2_vision::FeedbackFrameHint as H;
        let mut buffer = FrameBuffer::default();
        buffer.begin_session(17, false);
        let time = SystemTime::now();
        let frame = |value, ms| {
            let mut image = LatestFrame::new(vec![value; 3], 1, 1, false, time + Duration::from_millis(ms));
            image.feedback_window_only = true;
            image
        };
        let input = H {frame: 1, input_submitted: true, ..H::default()};
        buffer.retain_feedback(input, false, &frame(1, 1), "decision-1");
        buffer.retain_feedback(H {frame: 2, observed_input: Some(99), ..H::default()},
            false, &frame(2, 2), "unmatched");
        assert!(buffer.feedback.after.is_none());
        buffer.retain_feedback(H {
            frame: 3, input_submitted: true, observed_input: Some(1), visible_progress: true, ..H::default()
        }, true, &frame(3, 3), "decision-3");
        buffer.retain_feedback(H {frame: 4, ..H::default()}, true, &frame(4, 4), "decision-4");
        let (preview, frames, _) = buffer.feedback_frames();
        assert!(preview.is_none());
        assert_eq!(frames.len(), 5);
        assert_eq!(buffer.feedback.before.as_ref().unwrap().decision.get().unwrap(), "decision-1");
        assert_eq!(buffer.feedback.after.as_ref().unwrap().decision.get().unwrap(), "decision-3");
        assert_eq!(buffer.feedback.latest.as_ref().unwrap().decision.get().unwrap(), "decision-4");
        assert_eq!(buffer.feedback.pending.as_ref().unwrap().0, 3);
        buffer.retain_feedback(H {frame: 5, observed_input: Some(3), unchanged_focus: true,
            input_submitted: true, ..H::default()}, true, &frame(5, 5), "decision-5");
        buffer.retain_feedback(H {frame: 6, observed_input: Some(5), visible_progress: true,
            ..H::default()}, true, &frame(6, 6), "decision-6");
        let pair = buffer.feedback.unchanged.as_ref().unwrap();
        assert_eq!(pair[0].decision.get().unwrap(), "decision-3");
        assert_eq!(pair[1].decision.get().unwrap(), "decision-5");
        buffer.retain_feedback(H { frame: 7, inference_fault: true, ..H::default() },
            false, &frame(7, 7), "fault-7");
        buffer.retain_feedback(H { frame: 8, ..H::default() }, true, &frame(8, 8), "normal-8");
        assert!(buffer.feedback_frames().1.iter().any(|f| f.feedback_role == Some("inference_fault")
            && f.decision.get().unwrap() == "fault-7"));
        for i in 0..30 { buffer.record_feedback_decision(&i.to_string()); }
        assert_eq!(buffer.feedback_frames().2.len(), 24);
        buffer.begin_session(18, true);
        assert!(buffer.feedback_frames().1.is_empty());
        assert!(buffer.feedback_frames().2.is_empty());
    }

    #[test]
    fn zero_frame_recovery_rejections_do_not_evict_original_window_evidence() {
        let mut buffer=FrameBuffer::default();
        buffer.begin_session(1,false);
        buffer.record_feedback_decision("first-window-fault");
        buffer.archive_previous_failure(1,Some("intl"),Some("停靠恢复未核实"),None);
        for generation in 2..=5 {
            buffer.begin_session(generation,false);
            buffer.archive_previous_failure(generation,Some("intl"),Some("[窗口恢复] 启动拦截：记录清理失败"),None);
            assert_eq!(buffer.previous_failure().unwrap().generation,1);
            assert_eq!(buffer.previous_failure().unwrap().recent_decisions,vec!["first-window-fault"]);
        }
        buffer.begin_session(6,false);
        buffer.archive_previous_failure(6,Some("intl"),Some("other genuine failure"),None);
        buffer.begin_session(7,false);
        assert_eq!(buffer.previous_failure().unwrap().generation,6);
    }

    #[test]
    fn previous_failure_is_bounded_and_separate_from_next_session() {
        use v2_vision::FeedbackFrameHint as H;
        let mut buffer = FrameBuffer::default();
        buffer.begin_session(17, false);
        let mut image = LatestFrame::new(vec![1; 3], 1, 1, false, SystemTime::now());
        image.feedback_window_only = true;
        for n in 0..30 { buffer.record_feedback_decision(&format!("prior-{n}")); }
        let hint = H { frame: 42, terminal_fault: true, ..H::default() };
        buffer.record_terminal_feedback(hint, "terminal-42");
        buffer.record_feedback_decision("terminal-42");
        buffer.retain_feedback(hint, false, &image, "terminal-42");
        buffer.archive_previous_failure(17, Some("intlstud"), Some("payment verification failed"), None);
        assert!(buffer.previous_failure().is_none(), "current failure is not a prior session");
        buffer.begin_session(18, false);
        buffer.record_feedback_decision("next");
        let old = buffer.previous_failure().unwrap();
        assert_eq!(old.generation, 17);
        assert_eq!(old.scenario.as_deref(), Some("intlstud"));
        assert!(old.frame_is_terminal);
        assert_eq!(old.frame.unwrap().decision.get().map(String::as_str), Some("terminal-42"));
        assert_eq!(old.terminal_decision.as_deref(), Some("terminal-42"));
        assert_eq!(old.recent_decisions.len(), PREVIOUS_FAILURE_DECISIONS);
        assert_eq!(buffer.feedback_frames().2, vec!["next"]);
        assert!(buffer.feedback_frames().1.is_empty());
        buffer.archive_previous_failure(17, Some("wrong-generation"), None, None);
        assert_eq!(buffer.previous_failure().unwrap().generation, 17);
        // Normal sessions never archive anything and cannot evict the failure.
        buffer.begin_session(19, false);
        assert_eq!(buffer.previous_failure().unwrap().generation, 17);
        buffer.previous_failure.as_mut().unwrap().saved_at = SystemTime::now() - PREVIOUS_FAILURE_TTL - Duration::from_secs(1);
        assert!(buffer.previous_failure().is_none());
        buffer.begin_session(20, false);
        assert!(buffer.previous_failure.is_none());
    }

    #[test]
    fn black_terminal_retains_text_but_does_not_relabel_old_picture_as_terminal() {
        use v2_vision::FeedbackFrameHint as H;
        let mut buffer = FrameBuffer::default();
        buffer.begin_session(7, false);
        let mut image = LatestFrame::new(vec![1; 3], 1, 1, false, SystemTime::now());
        image.feedback_window_only = true;
        buffer.retain_feedback(H { frame: 1, ..H::default() }, true, &image, "old");
        let stop = H { frame: 2, terminal_fault: true, black: true, ..H::default() };
        buffer.record_terminal_feedback(stop, "black-stop");
        buffer.record_feedback_decision("black-stop");
        buffer.archive_previous_failure(7, Some("intlstud"), Some("capture unavailable"), None);
        buffer.begin_session(8, true);
        let old = buffer.previous_failure().unwrap();
        assert_eq!(old.terminal_decision.as_deref(), Some("black-stop"));
        assert!(!old.frame_is_terminal);
        assert_eq!(old.frame.unwrap().decision.get().map(String::as_str), Some("old"));
    }

    #[test]
    fn feedback_rejects_unverified_preview_and_non_window_evidence() {
        let mut buffer = FrameBuffer::default();
        buffer.begin_session(1, false);
        let unsafe_preview = Arc::new(LatestFrame::new(vec![5; 3], 1, 1, false, SystemTime::now()));
        buffer.record(Arc::clone(&unsafe_preview));
        buffer.retain_feedback(v2_vision::FeedbackFrameHint {
            frame: 1, input_submitted: true, ..Default::default()
        }, true, &unsafe_preview, "untrusted");
        let (preview, frames, _) = buffer.feedback_frames();
        assert!(preview.is_none());
        assert!(frames.is_empty());
        assert!(buffer.latest.is_some()); // the unrelated display preview is unchanged.
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn frozen_native_stream_does_not_refresh_health_or_replay_a_decision() {
        use v2_vision::{Capturer, Frame, FrameCaptureSource::*, FrameCaptureStamp};
        struct Fixture {
            stamps: std::vec::IntoIter<Option<FrameCaptureStamp>>,
            current: Option<FrameCaptureStamp>,
            recycled: Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Capturer for Fixture {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
                self.current = self.stamps.next().unwrap();
                Ok(Some(Frame { bgra: vec![127; 64], w: 4, h: 4, stride: 16, dbg: String::new() }))
            }
            fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> { self.current }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {
                self.recycled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let now = Instant::now();
        let native = |at| Some(FrameCaptureStamp { at, source: Native });
        let a = now - Duration::from_millis(120);
        let gdi = Some(FrameCaptureStamp { at: a, source: GdiCopyComplete });
        let recycled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fixture = |stamps: Vec<_>| Box::new(Fixture {
            stamps: stamps.into_iter(), current: None, recycled: Arc::clone(&recycled),
        });
        let ring = new_frame_ring();
        let mut tap = TappingCapturer::new(fixture(vec![
            native(now - STALE_AFTER), native(now + Duration::from_secs(60)), native(a),
            native(a), native(a - Duration::from_millis(1)),
            native(a + Duration::from_micros(5)), native(now), None, gdi, gdi,
        ]), Arc::clone(&ring));
        assert!(tap.next_frame(0).unwrap().is_none());
        assert!(tap.next_frame(0).unwrap().is_none());
        assert!(tap.next_frame(0).unwrap().is_some());
        let tracker = tap.stale();
        let last = tracker.lock().unwrap().last_frame_at;
        for _ in 0..3 {
            assert!(tap.next_frame(0).unwrap().is_none());
            assert_eq!(tap.last_capture_stamp(), None);
            assert_eq!(tap.take_poll_attempt(), (true, None));
            assert_eq!(tracker.lock().unwrap().last_frame_at, last);
            tap.annotate_preview(&|| panic!("stale capture must not annotate"));
        }
        assert!(tracker.lock().unwrap().is_stale(last.unwrap() + STALE_AFTER));
        assert_eq!(recycled.load(std::sync::atomic::Ordering::Relaxed), 5);
        for _ in 0..4 { assert!(tap.next_frame(0).unwrap().is_some()); }
        let mut rebound = TappingCapturer::with_tracker(fixture(vec![native(a)]), ring, tracker);
        assert!(rebound.next_frame(0).unwrap().is_some());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn capture_lost_during_native_poll_never_returns_old_pixels() {
        use v2_vision::{Capturer, Frame};
        use windows::{core::w, Win32::{Foundation::HWND, UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        }}};
        struct Fixture { window: HWND }
        impl Capturer for Fixture {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
                unsafe { DestroyWindow(self.window).unwrap(); }
                Ok(Some(Frame { bgra: vec![127; 64], w: 4, h: 4, stride: 16, dbg: String::new() }))
            }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("capture fixture"), WS_POPUP,
                20, 30, 200, 120, None, None, None, None).unwrap()
        };
        let raw = hwnd.0 as isize;
        let pid = crate::window720::window_pid(raw);
        assert_ne!(pid, 0);
        let ring = new_frame_ring();
        let mut tap = TappingCapturer::new(Box::new(Fixture { window: hwnd }), Arc::clone(&ring));
        tap.bind_input_target(raw, pid.wrapping_add(1));
        assert!(!tap.input_target_valid());
        assert!(tap.next_frame(0).unwrap().is_none(), "wrong PID must not invoke the fixture");
        tap.bind_input_target(raw, pid);
        assert!(tap.input_target_valid());
        assert!(tap.next_frame(0).unwrap().is_none(), "destroyed window must not return its stale frame");
        assert!(!tap.input_target_valid());
        assert!(ring.lock().unwrap().latest.is_none());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn decision_metadata_never_follows_a_later_poll_or_session() {
        use v2_vision::{Capturer, Frame};
        struct Input;
        impl Capturer for Input {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
                Ok(Some(Frame { bgra: vec![127; 64 * 64 * 4], w: 64, h: 64, stride: 256, dbg: String::new() }))
            }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        let ring = new_frame_ring();
        let mut tap = TappingCapturer::new(Box::new(Input), Arc::clone(&ring));
        tap.next_frame(0).unwrap().unwrap();
        let first = ring.lock().unwrap().latest.clone().unwrap();
        tap.annotate_preview(&|| "first".into());
        assert_eq!(first.decision.get().unwrap(), "first");
        tap.last_snapshot = Instant::now();
        let unsampled = tap.next_frame(0).unwrap().unwrap();
        tap.annotate_preview(&|| panic!("not a snapshot"));
        tap.retain_feedback(&unsampled, v2_vision::FeedbackFrameHint {
            inference_fault: true, ..Default::default()
        }, &|| "unsampled fault".into());
        let (_, images, decisions) = ring.lock().unwrap().feedback_frames();
        assert!(images.is_empty());
        assert!(decisions.iter().any(|d| d.contains("unsampled fault")));
        ring.lock().unwrap().begin_session(2, true);
        tap.last_snapshot = Instant::now() - ENCODE_MIN_INTERVAL;
        tap.next_frame(0).unwrap().unwrap();
        tap.annotate_preview(&|| panic!("obsolete generation must not annotate"));
        assert!(ring.lock().unwrap().latest.is_none());
        let mut tap = TappingCapturer::new(Box::new(Input), Arc::clone(&ring));
        tap.next_frame(0).unwrap().unwrap();
        tap.annotate_preview(&|| "second".into());
        assert_eq!(ring.lock().unwrap().latest.as_ref().unwrap().decision.get().unwrap(), "second");
        assert_eq!(first.decision.get().unwrap(), "first");
    }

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
    fn static_history_shares_pixels_but_not_timestamps_or_sessions() {
        let mut ring = FrameBuffer::default();
        ring.begin_session(1, true);
        let capture = |v, sec| Arc::new(LatestFrame::new(vec![v; 3], 1, 1, false,
            SystemTime::UNIX_EPOCH + Duration::from_secs(sec)));
        for i in 0..10 { ring.record(capture(1, i)); }
        let history = ring.history();
        assert_eq!(history.len(), 8);
        assert_ne!(history[0].at, history[7].at);
        assert!(history.iter().all(|f| Arc::ptr_eq(&history[0].pixels, &f.pixels)));
        ring.record(capture(2, 10));
        assert_ne!(history[7].png(), ring.latest.as_ref().unwrap().png());
        ring.record(capture(1, 11));
        assert!(Arc::ptr_eq(&history[7].pixels, &ring.latest.as_ref().unwrap().pixels));
        assert_ne!(history[7].at, ring.latest.as_ref().unwrap().at);
        ring.begin_session(2, true);
        ring.record(capture(1, 11));
        assert_eq!(ring.history().len(), 1);
        assert!(!Arc::ptr_eq(&history[0].pixels, &ring.history()[0].pixels));
    }

    #[test]
    fn preview_reuses_only_unique_storage_and_releases_oversize_buffers() {
        let mut ring = FrameBuffer::default();
        let frame = |v| Arc::new(LatestFrame::new(vec![v; 12], 2, 2, false, SystemTime::now()));
        let initial = frame(1);
        let held = Arc::clone(&initial);
        let png = held.png().unwrap().to_vec();
        assert!(ring.record_recycling(initial).is_empty());
        assert!(ring.record_recycling(frame(2)).is_empty());
        let old = ring.latest.as_ref().unwrap().pixels.rgb.as_ptr();
        let spare = ring.record_recycling(frame(3));
        assert_eq!(spare.as_ptr(), old);
        let (filled, _, _) = downsample_rgb_into(&[42; 16], 2, 2, 8, 640, spare).unwrap();
        assert_eq!(filled.as_ptr(), old);
        assert_eq!(filled, vec![42; 12]);
        assert_eq!(held.png().unwrap(), png);
        let (small, _, _) = downsample_rgb_into(&[9; 4], 1, 1, 4, 640, filled).unwrap();
        assert!(small.capacity() <= 6);
        assert_eq!(small, vec![9; 3]);
        ring.configure_history(true);
        let repeated = frame(3);
        let dropped = repeated.pixels.rgb.as_ptr();
        let dedup_spare = ring.record_recycling(repeated);
        assert_eq!(dedup_spare.as_ptr(), dropped);
        let snapshot = ring.history();
        for value in 4..=12 { ring.record(frame(value)); }
        assert_eq!(ring.history().len(), 8);
        assert_eq!(snapshot[0].pixels.rgb, vec![3; 12]);
    }

    #[test]
    fn preview_snapshot_encodes_once_on_demand() {
        let frame = LatestFrame::new(vec![1, 2, 3], 1, 1, false, SystemTime::now());
        assert!(frame.pixels.png.get().is_none());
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
    fn power_of_two_preview_preserves_sampling_and_padding() {
        for step in [2u32, 4] {
            let w = step * 5;
            let pitch = w * 4 + 8;
            let bytes: Vec<u8> = (0..pitch*7).map(|i| i as u8).collect();
            let (rgb, width, height) = downsample_rgb(&bytes, w, 7, pitch, 5).unwrap();
            assert_eq!((width,height), (5, 8/step));
            let mut expected = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    let i = (step * (y*pitch + x*4)) as usize;
                    expected.extend_from_slice(&[bytes[i+2],bytes[i+1],bytes[i]]);
                }
            }
            assert_eq!(rgb, expected);
        }
    }

    #[test]
    fn integer_steps_preserve_all_preview_pixels_and_stride_padding() {
        for step in [3,6] {
            let w = 640 * step;
            let h = 360 * step;
            let stride = w * 4 + 16;
            let bytes: Vec<_> = (0..stride*h).map(|i| (i%251) as u8).collect();
            let (rgb,cols,rows) = downsample_rgb(&bytes,w,h,stride,640).unwrap();
            assert_eq!((cols,rows), (640,360));
            for y in 0..rows {
                for x in 0..cols {
                    let p = ((y*stride + x*4)*step) as usize;
                    let q = ((y*cols+x)*3) as usize;
                    assert_eq!(rgb[q..q+3],[bytes[p+2], bytes[p+1], bytes[p]]);
                }
            }
        }
    }

    #[test]
    fn tall_and_single_column_frames_respect_preview_pixel_budget() {
        for (width, height, limit) in [(3u32, 30u32, 10u32), (1, 20, 5), (4, 8, 4)] {
            let pitch = width * 4 + 8;
            let mut bytes = vec![0; (pitch * height) as usize];
            for y in 0..height {
                for x in 0..width {
                    let at = (pitch * y + 4 * x) as usize;
                    bytes[at..at + 4].copy_from_slice(&[x as u8, y as u8, 128, 255]);
                }
            }
            let (rgb, w, h) = downsample_rgb(&bytes, width, height, pitch, limit).unwrap();
            assert_eq!(h, limit);
            assert!(w <= limit && rgb.len() <= (limit * limit * 3) as usize);
            assert_eq!(rgb.len(), (w * h * 3) as usize);
            let factor = f64::from(height) / f64::from(limit);
            let expected_last = [(128u8), ((h - 1) as f64 * factor) as u8,
                (((w - 1) as f64 * factor) as u8).min((width - 1) as u8)];
            assert_eq!(&rgb[rgb.len() - 3..], &expected_last);
        }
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
    fn from_capture_full_preserves_native_720p_and_1080p_resolution() {
        let (bgra, stride) = gradient_frame(1280, 720);
        let frame = v2_vision::Frame {
            bgra,
            w: 1280,
            h: 720,
            stride,
            dbg: String::new(),
        };
        for args in [(false,true,false), (true,false,false), (true,true,true)] {
            assert!(LatestFrame::feedback_detail(&frame,args.0,args.1,args.2).is_none());
        }
        let detail = LatestFrame::feedback_detail(&frame,true,true,false).unwrap();
        assert!(detail.feedback_window_only);
        assert_eq!((detail.width,detail.height),(1280,720));
        let full = LatestFrame::from_capture_full(&frame, false).expect("full 720p");
        assert_eq!((full.width, full.height), (1280, 720));
        let png = full.png().expect("valid png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

        let preview = LatestFrame::from_capture(&frame, false).expect("preview 640");
        assert_eq!((preview.width, preview.height), (640, 360));

        let (bgra_1080, stride_1080) = gradient_frame(1920, 1080);
        let frame_1080 = v2_vision::Frame {
            bgra: bgra_1080,
            w: 1920,
            h: 1080,
            stride: stride_1080,
            dbg: String::new(),
        };
        let full_1080 = LatestFrame::from_capture_full(&frame_1080, false).expect("full 1080p");
        assert_eq!((full_1080.width, full_1080.height), (1920, 1080));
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
        assert!(!t.has_persistent_black(BLACK_AFTER));
        // A second black frame after a long gap starts a new interval.
        t.note_frame_quality(stall, true);
        assert!(!t.is_stale(stall));
        assert!(!t.has_persistent_black(BLACK_AFTER));
    }

    #[test]
    fn slow_load_hint_expires_without_extending_stream_loss_or_redraw() {
        let mut t = StaleTracker::new();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for s in [0, 4, 8] { t.note_frame_quality(at(s), true); }
        assert_eq!(t.recovery_budget(false, false), BLACK_AFTER);
        t.note_frame_quality(at(9), false);
        for s in [308, 314, 320, 326, 332] {
            t.note_frame_quality(at(s), true);
            let budget = t.recovery_budget(false, false);
            assert_eq!(budget.as_secs(), 24);
            assert_eq!(t.has_persistent_black(budget), s == 332);
            assert_eq!(t.recovery_budget(false, true).as_secs(), 4);
        }
        assert!(t.is_stale(at(342)));
        t.note_frame_quality(at(343), false);
        t.note_frame_quality(at(344), true);
        assert_eq!(t.recovery_budget(false, false), BLACK_AFTER);
        assert_eq!(t.recovery_budget(true, false).as_secs(), 24);
    }

    #[test]
    fn slow_loading_respects_elapsed_time_and_resets_on_a_healthy_frame() {
        let mut t = StaleTracker::new();
        let start = Instant::now();
        let slow = black_timeout(true, false);
        for sec in [0, 2, 4, 10, 12, 18, 23] {
            t.note_frame_quality(start + Duration::from_secs(sec), true);
            assert_eq!(t.has_persistent_black(BLACK_AFTER), sec >= 12);
            assert!(!t.has_persistent_black(slow));
        }
        t.note_frame_quality(start + slow, true);
        assert!(t.has_persistent_black(slow));
        t.note_frame_quality(start + slow + Duration::from_secs(1), false);
        assert!(!t.has_persistent_black(BLACK_AFTER));
    }

    #[test]
    fn healthy_frame_at_deadline_cancels_black_recovery_and_unpark_has_its_own_budget() {
        for compat in [false, true] {
            let timeout = black_timeout(compat, false);
            assert_eq!(timeout.as_secs(), if compat { 24 } else { 12 });
            let start = Instant::now();
            let mut t = StaleTracker::new();
            for sec in 0..timeout.as_secs() {
                t.note_frame_quality(start + Duration::from_secs(sec), true);
                assert!(!t.has_persistent_black(timeout));
            }
            let deadline = start + timeout;
            t.note_frame_quality(deadline, false);
            assert!(!t.has_persistent_black(timeout));
            let verify = black_timeout(compat, true);
            assert_eq!(verify.as_secs(), 4);
            t.note_frame_quality(deadline + Duration::from_secs(1), true);
            t.note_frame_quality(deadline + Duration::from_secs(4), true);
            assert!(!t.has_persistent_black(verify));
            t.note_frame_quality(deadline + Duration::from_secs(5), true);
            assert!(t.has_persistent_black(verify));
        }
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
                assert!(!t.has_persistent_black(BLACK_AFTER));
                assert!(!t.is_stale(now));
            }
            let now = base + BLACK_AFTER;
            t.note_frame_quality(now, true);
            assert!(!t.is_stale(now));
            assert!(t.has_persistent_black(BLACK_AFTER));
            let outcome = t.note_rebuild(true, now);
            assert!(!t.has_persistent_black(BLACK_AFTER), "await new evidence after rebind");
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
        assert!(t.has_persistent_black(BLACK_AFTER));
        t.note_frame_quality(start + Duration::from_secs(13), false);
        assert!(!t.has_persistent_black(BLACK_AFTER));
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
