//! V2 vision pipeline. Rust OCR runs in-process using the shared ONNX Runtime.
//! The existing vision library supplies capture, image I/O, and YOLO.

use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

use v2_core::config::{OcrEngineKind, OcrModelTier};

pub use vision_core::infer::{
    dml_adapters, ep_registration_available, Detect, DmlAdapter, Ep, ModelPaths, YoloEngine, YoloTimeoutError,
};
pub use vision_core::ocr::Word;
pub use vision_core::preproc::Bgra;

pub mod inference_selection;
mod inference_evidence;
mod frame_layout;
mod rust_ocr;
pub use rust_ocr::{OcrCacheStats, OcrTimings};
mod weekly_text;

/// 捕获后端偏好记录（`capture-backend.json`，C# `CaptureBackendMemory` 的 v2 版）。
/// 纯文件 IO，与平台无关，故不在 `#[cfg(windows)]` 之内。
pub mod backend_memory;
pub use backend_memory::{BackendMemoryEntry, CaptureBackendKind};
#[cfg(any(windows, test))]
mod capture_worker;
#[cfg(windows)]
mod latest_capture;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub use capture::{DxgiCapturer, GdiCapturer, WgcCapturer};
#[cfg(windows)]
pub use vision_core::capture_wgc::wgc_is_supported;

/// YOLO26n 的类别表（兼容 9 类、11 类与 16 类契约）。
pub use vision_core::infer::{YOLO_CLASSES, YOLO_CLASSES_11, YOLO_CLASSES_16};
/// 正式 11 类 YOLO 类别数唯一数据源。
pub const YOLO_CLASS_COUNT_11: usize = YOLO_CLASSES_11.len();

fn compatible_yolo_classes(labels: &[String]) -> bool {
    labels == YOLO_CLASSES_11 || labels == YOLO_CLASSES
}

// The business layer consumes only the live vocabulary, including on rollback.
fn legacy_live_id(id: i32) -> Option<i32> {
    let name = YOLO_CLASSES.get(id as usize)?;
    YOLO_CLASSES_11.iter().position(|label| label == name).map(|n| n as i32)
}

#[test]
fn legacy_classes_never_alias_new_controls() {
    assert_eq!((0..9).map(legacy_live_id).collect::<Vec<_>>(),
        [Some(0), Some(1), Some(2), None, Some(3), Some(4), None, None, None]);
}

/// 官方模型的标准边长。推理时校验模型实际声明的固定宽高。
pub const YOLO_INPUT_SIZE: u32 = 640;
/// YOLO 默认置信度阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_SCORE_THRESH: f32 = 0.25;
/// YOLO 默认 NMS IoU 阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_IOU_THRESH: f32 = 0.45;
/// OCR 检测长边上限。
pub const OCR_DEFAULT_DET_LIMIT: u32 = 832;
const TINY_DEFAULT_DET_LIMIT: u32 = 800;
/// 长行重读的 rec 宽度上限（实测 508px 宽、25px 高的行需 975）。
pub const REREAD_MAX_W: u32 = 1024;
/// 长行重读的单帧行数上限默认值（与 C# `OcrTuning.LineRereadMaxLines` 一致）。
pub const REREAD_DEFAULT_MAX_LINES: usize = 12;

/// 默认推理后端：CPU（所有平台）。
#[must_use]
pub fn default_ep() -> Ep {
    Ep::Cpu
}

/// 按名字解析推理后端。`dml` / `directml` / `auto` / `gpu` 只在 Windows
/// 上启用 DirectML；其它平台上一律回落 CPU（DirectML 需要 Windows 的
/// `onnxruntime.dll`，Linux 上不存在）。
/// `cuda` 在所有平台都认（CUDA 是跨平台 EP）：有 CUDA EP 时用，
/// 无则由会话装配回落 CPU 并记日志（见 vision-core `commit_session`），
/// 不再像以前那样静默落到 CPU。
#[must_use]
pub fn resolve_ep(name: &str) -> Ep {
    match name {
        "cuda" => Ep::Cuda,
        "dml" | "directml" | "auto" | "gpu" => {
            #[cfg(windows)]
            {
                Ep::Dml
            }
            #[cfg(not(windows))]
            {
                Ep::Cpu
            }
        }
        _ => Ep::Cpu,
    }
}

/// 从 `classes.txt` 读类别名（每行一个，空行跳过）。
pub fn load_class_names(path: &Path) -> io::Result<Vec<String>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// 读图片文件为 BGRA8（紧密排列，`stride = w * 4`）。
///
/// PNG 走 vision-core 的 [`vision_core::imgio::load_png_bgra`]；JPEG 走
/// `jpeg-decoder`（TestData / val 集里有 `.jpg`）。不支持的格式返回
/// `Unsupported` 错误。
pub fn load_image_bgra(path: &Path) -> io::Result<(Vec<u8>, u32, u32)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => vision_core::imgio::load_png_bgra(
            path.to_str()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "路径不是合法 UTF-8"))?,
        ),
        "jpg" | "jpeg" => load_jpeg_bgra(path),
        other => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("不支持的图片格式: .{other}（仅支持 png / jpg）"),
        )),
    }
}

/// Decode the exact already-read PNG bytes for local review/verification.
pub fn decode_png_bytes_bgra(bytes: &[u8]) -> io::Result<(Vec<u8>, u32, u32)> {
    vision_core::imgio::decode_png_bgra(bytes)
}

fn load_jpeg_bgra(path: &Path) -> io::Result<(Vec<u8>, u32, u32)> {
    let file = std::fs::File::open(path)?;
    let mut dec = jpeg_decoder::Decoder::new(file);
    let pixels = dec.decode().map_err(io::Error::other)?;
    let info = dec
        .info()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "JPEG 解码后读不到图片信息"))?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            for i in 0..(w * h) as usize {
                bgra[i * 4] = pixels[i * 3 + 2];
                bgra[i * 4 + 1] = pixels[i * 3 + 1];
                bgra[i * 4 + 2] = pixels[i * 3];
                bgra[i * 4 + 3] = 255;
            }
        }
        jpeg_decoder::PixelFormat::L8 => {
            for i in 0..(w * h) as usize {
                let v = pixels[i];
                bgra[i * 4] = v;
                bgra[i * 4 + 1] = v;
                bgra[i * 4 + 2] = v;
                bgra[i * 4 + 3] = 255;
            }
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("不支持的 JPEG 像素格式: {other:?}"),
            ));
        }
    }
    Ok((bgra, w, h))
}

/// 两个左上角 `(x, y, w, h)` 框的 IoU（坐标归一化到 0..1，与
/// [`Detect`] 同语义）。对照 val 集标签时用。
#[must_use]
pub fn box_iou(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    let (ax0, ay0, aw, ah) = a;
    let (bx0, by0, bw, bh) = b;
    let ix0 = ax0.max(bx0);
    let iy0 = ay0.max(by0);
    let ix1 = (ax0 + aw).min(bx0 + bw);
    let iy1 = (ay0 + ah).min(by0 + bh);
    if ix1 <= ix0 || iy1 <= iy0 {
        return 0.0;
    }
    let inter = (ix1 - ix0) * (iy1 - iy0);
    let union = aw * ah + bw * bh - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// 一帧 BGRA（紧密排列，`stride = w * 4`），捕获与图片文件共用的帧类型。
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub bgra: Vec<u8>,
    /// 诊断信息（捕获后端填；图片文件为空串）。
    pub dbg: String,
}

impl Frame {
    /// 以 [`Bgra`] 视图借出，供 [`YoloEngine::detect`] /
    /// [`OcrEngine::recognize`] 直接用。
    #[must_use]
    pub fn as_bgra(&self) -> Bgra<'_> {
        Bgra {
            data: &self.bgra,
            w: self.w,
            h: self.h,
            stride: self.stride,
        }
    }

    /// 采样判断是否基本全黑（质数步长 97，≥99% 像素 b,g,r < 8；与 C# `BotEngine.IsMostlyBlack` 同口径）。
    #[must_use]
    pub fn mostly_black(&self) -> bool {
        let step = 4 * 97;
        let mut dark: u64 = 0;
        let mut total: u64 = 0;
        let mut i = 0usize;
        while i + 3 < self.bgra.len() {
            if self.bgra[i] < 8 && self.bgra[i + 1] < 8 && self.bgra[i + 2] < 8 {
                dark += 1;
            }
            total += 1;
            i += step;
        }
        total == 0 || dark * 100 >= total * 99
    }
}

/// When the returned pixels were acquired, not when the caller dequeued them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCaptureStamp {
    pub at: std::time::Instant,
    pub source: FrameCaptureSource,
}

/// Different capture backends cannot all report compositor presentation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameCaptureSource {
    /// WGC system-relative time or DXGI present time, converted to Instant.
    Native,
    /// Local time after GDI copied the returned pixels, not presentation time.
    GdiCopyComplete,
}

/// 捕获后端统一接口：DXGI（整屏/窗口裁剪）与 WGC（窗口级）都实现它。
/// Windows-only：Linux 上没有实现，见 [`open_capturer`]。
/// Metadata only: the host may keep the exact input capture for a feedback package.
#[derive(Clone, Copy, Debug, Default)]
pub struct FeedbackFrameHint {
    pub frame: u64,
    pub input_submitted: bool,
    pub observed_input: Option<u64>,
    pub visible_progress: bool,
    pub inference_fault: bool,
    /// A foreground notice reached its timeout or an input was suppressed.
    pub notice_fault: bool,
    pub unchanged_focus: bool,
    pub black: bool,
}

pub trait Capturer {
    /// May retain a bounded, in-memory thumbnail of this exact capture.
    fn retain_feedback(
        &self, _frame: &Frame, _hint: FeedbackFrameHint, _build: &dyn Fn() -> String,
    ) {}
    /// Optional metadata for the preview saved by this very capture call.
    /// The default never evaluates the builder or allocates a trace.
    fn annotate_preview(&self, _build: &dyn Fn() -> String) {}

    /// 取一帧；超时/无新帧返回 `Ok(None)`。
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>>;
    /// Capture and check the same frame. A decorator that already inspected
    /// the returned pixels can supply its result without a second scan.
    fn next_frame_with_quality(&mut self, timeout_ms: u32) -> io::Result<Option<(Frame, bool)>> {
        Ok(self.next_frame(timeout_ms)?.map(|frame| {
            let black = frame.mostly_black();
            (frame, black)
        }))
    }
    /// Stamp of the frame returned by the latest successful poll. A poll with
    /// no frame or with an error must clear it; unknown metadata is not estimated.
    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        None
    }
    /// Convenience accessor for age diagnostics, not a proof of input consumption.
    fn last_frame_captured_at(&self) -> Option<std::time::Instant> {
        self.last_capture_stamp().map(|stamp| stamp.at)
    }
    /// 后端名：`"dxgi"` 或 `"wgc"`。
    fn backend_name(&self) -> &'static str;
    /// 当导航已发键时，等待该动作之后采集的画面。
    fn discard_frames_before(&mut self, _cutoff: std::time::Instant) {}
    fn set_min_frame_interval(&mut self, _interval: std::time::Duration) {}
    fn set_readback_counter(&mut self, _counter: std::sync::Arc<std::sync::atomic::AtomicU64>) -> bool { false }
    /// 归还一帧缓冲复用（与 vision-core 的 `recycle` 同语义）。
    fn recycle(&mut self, buf: Vec<u8>);
}

/// 打开捕获器。`backend`: `"dxgi"` | `"wgc"` | `"gdi"` | 其它（= auto：
/// 先读偏好文件，未过期的 GDI 判定直连 GDI，否则 WGC → DXGI → GDI
/// 依次尝试），与 vision-core 的 `Capturer::new` 同语义；`hwnd = 0`
/// 表示整块主屏（仅 DXGI；GDI 需要窗口句柄）。
/// 偏好文件位置用默认数据目录（exe 旁 `data\`，`EFOOTBALL_BOT_DATA_DIR`
/// 可覆盖）；宿主侧应调 [`open_capturer_with_data_dir`] 传真实数据目录。
///
/// Linux 上返回 `Unsupported` 错误：DXGI/WGC/GDI 是 Windows API，测试与
/// 离线推理走图片文件（[`load_image_bgra`]）不走捕获。
pub fn open_capturer(backend: &str, hwnd: isize) -> io::Result<Box<dyn Capturer>> {
    #[cfg(windows)]
    {
        capture::create_capturer(backend, hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = (backend, hwnd);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "屏幕捕获（DXGI/WGC/GDI）仅支持 Windows；Linux 上请用图片文件离线推理",
        ))
    }
}

/// 同 [`open_capturer`]，偏好文件（`capture-backend.json`）读写落在这个
/// `data_dir` 下（宿主侧传 `BotHost::data_dir()`；见 G09-③）。
/// Linux 上同样返回 `Unsupported` 错误。
pub fn open_capturer_with_data_dir(
    backend: &str,
    hwnd: isize,
    data_dir: PathBuf,
) -> io::Result<Box<dyn Capturer>> {
    #[cfg(windows)]
    {
        capture::create_capturer_with_data_dir(backend, hwnd, data_dir)
    }
    #[cfg(not(windows))]
    {
        let _ = (backend, hwnd, data_dir);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "屏幕捕获（DXGI/WGC/GDI）仅支持 Windows；Linux 上请用图片文件离线推理",
        ))
    }
}

/// `Vision::from_models_dir` 的选项（与 C# `OcrPerfConfig` / `OcrTuning` 对应）。
/// 调用方（`BotEngine::load_vision`）应从 `AppConfig.ocr_perf` 传入：
/// - `det_limit`：`config.ocr_perf.det_limit_side_length`（i32 转 u32），
///   0 = 默认 960（`OcrPerf.DetLimitSideLength` 为 0 时 Sdcb 默认 960）；
/// - `line_reread`：`config.ocr_perf.line_reread`，默认 false
///   （`OcrPerf.LineReread` 默认关闭）；
/// - `max_lines`：单帧最多重读行数，C# `OcrTuning.LineRereadMaxLines` 默认 12，
///   `OcrPerfConfig` 里没有对应字段，调用方传 12 即可。
/// - `prefer_int8`：优先加载 `models/v6/int8/` 下的 int8 量化模型
///   （C# `RapidV6OcrBackend(preferInt8 = true)` 同款；CPU 约 2–4x，
///   缺失/损坏自动回退 fp32，绝不因量化模型问题启动失败）。
#[derive(Clone, Debug, PartialEq)]
pub struct VisionOptions {
    /// OCR 检测长边上限（像素）；0 由模型档位决定。
    pub det_limit: u32,
    /// 是否开启碎词行重读。
    pub line_reread: bool,
    /// 单帧最多重读行数。
    pub max_lines: usize,
    /// 是否优先加载 int8 量化 OCR 模型。
    pub prefer_int8: bool,
    /// PP-OCRv6 模型档位（默认 Tiny，与 `AppConfig.ocr_tier` 一致）。
    pub tier: OcrModelTier,
    /// 桌面流畅优先（低占用模式）：限制 CPU 推理线程上限并关闭 ONNX 忙等自旋。
    pub low_cpu_impact: bool,
    pub yolo_device: Option<i32>,
    pub ocr_ep: Ep,
    pub ocr_device: Option<i32>,

}

impl Default for VisionOptions {
    fn default() -> Self {
        Self {
            det_limit: 0,
            line_reread: false,
            max_lines: REREAD_DEFAULT_MAX_LINES,
            prefer_int8: true,
            tier: OcrModelTier::Tiny,
            low_cpu_impact: false,
            yolo_device: None,
            ocr_ep: Ep::Cpu,
            ocr_device: None,
        }
    }
}

/// 与 C# `RapidV6OcrBackend` 的文件布局一致（只认 `v6/int8/` 下两个文件）。
/// `tier` 为 `Tiny` 时走 `models/v6_tiny/` 的 tiny 模型（C# `OcrModelPaths.Resolve`
/// 同款；tiny 没有 int8 量化版，`prefer_int8` 对 Tiny 无效，两个 int8 标志恒 false）。
#[must_use]
pub fn select_ocr_model_paths(
    dir: &Path,
    tier: OcrModelTier,
    prefer_int8: bool,
) -> (PathBuf, PathBuf, bool, bool) {
    if tier == OcrModelTier::Tiny {
        let tiny_dir = dir.join("v6_tiny");
        return (
            tiny_dir.join("PP-OCRv6_det_tiny.onnx"),
            tiny_dir.join("PP-OCRv6_rec_tiny.onnx"),
            false,
            false,
        );
    }
    let fp32_det = dir.join("v6").join("PP-OCRv6_det_small.onnx");
    let fp32_rec = dir.join("v6").join("PP-OCRv6_rec_small.onnx");
    let int8_dir = dir.join("v6").join("int8");
    let int8_det = int8_dir.join("PP-OCRv6_det_small_int8.onnx");
    let int8_rec = int8_dir.join("PP-OCRv6_rec_small_int8.onnx");
    let use_det = prefer_int8 && int8_det.exists();
    let use_rec = prefer_int8 && int8_rec.exists();
    (
        if use_det { int8_det } else { fp32_det },
        if use_rec { int8_rec } else { fp32_rec },
        use_det,
        use_rec,
    )
}

/// 推理后端诊断行的纯格式化（可单测；[`Vision::ep_diagnostic`] 的单源头）。
/// `yolo_ep` / `ocr_ep` 是各引擎建会话实际生效的后端（引擎缺失时 `None`，
/// 显示为 `无`）；`DirectML/CUDA 可用` 是 [`ep_registration_available`]
/// 的缓存注册探针结果，不是 `ort::ep::DirectML::is_available()`（后者只
/// 查编译名单，真机上曾误报 false，见 [`ep_registration_available`] 的文档）。
#[must_use]
pub fn ep_diagnostic_line(
    requested: Ep,
    yolo_ep: Option<Ep>,
    ocr_ep: Option<Ep>,
    det_limit: u32,
    threads: usize,
    int8: bool,
) -> String {
    let show = |e: Option<Ep>| e.map(|e| e.name()).unwrap_or("无");
    format!(
        "[v2-vision] 推理后端：请求 {}，实际生效 YOLO={} OCR={}，DirectML 可用={}（建会话实测），CUDA 可用={}（建会话实测），OCR det_limit={} 线程={} int8={}",
        requested.name(),
        show(yolo_ep),
        show(ocr_ep),
        ep_registration_available(Ep::Dml),
        ep_registration_available(Ep::Cuda),
        det_limit,
        threads,
        int8
    )
}

/// 装配好的视觉管线：YOLO26n + PP-OCR，共享一个 ort 环境
///（vision-core 的 `infer::env` 全进程单例）。
pub struct Vision {
    /// YOLO 引擎；模型文件缺失时为 `None`（只跑 OCR 的场景）。
    pub yolo: Option<YoloEngine>,
    /// OCR 引擎；模型文件缺失时为 `None`。
    ocr: Option<rust_ocr::RustOcr>,
    /// OCR 是否实际跑在 int8 量化模型上（det/rec 任一为 int8 即为真；
    /// 诊断与状态展示用，与 C# `RapidV6OcrBackend.Label` 的 int8 标注同义）。
    pub ocr_int8: bool,
    /// 请求的推理后端（[`from_models_dir`] 的 `ep` 参数原值）。
    pub requested_ep: Ep,
    pub requested_ocr_ep: Ep,
    pub ocr_fallback_reason: Option<String>,
    pub ocr_adapter_name: Option<String>,
    /// 建会话实际生效的后端（引擎缺失时为 `None`；请求 DML/CUDA 但注册
    /// 失败回落时为 `Some(Ep::Cpu)`，见 vision-core `commit_session`）。
    pub yolo_ep: Option<Ep>,
    /// 同 [`Vision::yolo_ep`]，对应 OCR 引擎。
    pub ocr_ep: Option<Ep>,
    /// 实际生效的 OCR 检测长边上限。
    pub det_limit: u32,
    /// 实际生效的推理线程数（见 [`from_models_dir`] 的 `inference_threads`）。
    pub threads: usize,
    /// 是否开启碎词行重读（见 [`VisionOptions::line_reread`]）。
    line_reread: bool,
    /// 单帧最多重读行数（见 [`VisionOptions::max_lines`]）。
    max_lines: usize,
    /// 业务类别名。已提供的类别文件必须与 [`YOLO_CLASSES`] 一致。
    pub classes: Vec<String>,
    /// 模型目录（`src/EfootballBot/models`）。
    pub models_dir: PathBuf,
    /// 实际生效的 PP-OCRv6 模型档位（Tiny 缺失时已回退为 Small）。
    pub ocr_tier: OcrModelTier,
    /// 停机时跳过 OCR 和长行重读。
    stop_flag: Option<Arc<AtomicBool>>,
}

/// OCR 模型加载（int8 优先降级阶梯，与 C# `RapidV6OcrBackend` 同款）：
/// `(int8 det, int8 rec)` → `(fp32 det, int8 rec)` → `(fp32 det, fp32 rec)`，
/// 逐级尝试，全败才降级为无 OCR。C# 注：rec int8 是动态量化、精度无损，
/// 优先启用；det int8 是静态量化、对 DBNet 概率图敏感（实测大面积漏检），
/// 只在文件存在时试一级，失败即下一级。
/// 返回 `(引擎, 是否用了 int8)`；fp32 文件缺失时直接返回 `(None, false)`。
#[allow(clippy::too_many_arguments)]
fn load_ocr_with_int8_ladder(
    paths: &ModelPaths,
    dir: &Path,
    det_limit: u32,
    threads: usize,
    prefer_int8: bool,
    tier: OcrModelTier,
    intra_op_spinning: bool,
    ep: Ep,
    device: Option<i32>,
) -> (Option<rust_ocr::RustOcr>, bool, Ep, Option<String>) {
    if !Path::new(&paths.det).exists() || !Path::new(&paths.rec).exists() {
        return (None, false, Ep::Cpu, None);
    }
    let (int8_det, int8_rec, det_int8, rec_int8) =
        select_ocr_model_paths(dir, tier, prefer_int8);
    let fp32_det = paths.det.clone();
    let fp32_rec = paths.rec.clone();
    let mut attempts: Vec<(String, String, bool, &'static str)> = vec![
        (
            int8_det.to_string_lossy().into_owned(),
            int8_rec.to_string_lossy().into_owned(),
            det_int8 || rec_int8,
            if det_int8 && rec_int8 {
                "det+rec"
            } else if det_int8 {
                "det"
            } else {
                "rec"
            },
        ),
        (
            fp32_det.clone(),
            int8_rec.to_string_lossy().into_owned(),
            rec_int8,
            "rec",
        ),
        (fp32_det, fp32_rec, false, ""),
    ];
    attempts.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    let mut last_err = String::new();
    let mut fallback = None;
    let backends = if ep == Ep::Cpu { vec![Ep::Cpu] } else { vec![ep, Ep::Cpu] };
    for backend in backends {
    for (det, rec, int8, grade) in &attempts {
        let result = vision_core::infer::env().and_then(|env| {
            rust_ocr::RustOcr::new(
                env,
                Path::new(&det),
                Path::new(&rec),
                Path::new(&paths.dict),
                det_limit,
                threads,
                tier == OcrModelTier::Tiny,
                intra_op_spinning,
                backend,
                device,
            )
        });
        match result {
            Ok(engine) => {
                if *int8 {
                    eprintln!("[v2-vision] OCR 已加载（{grade} int8 量化模型）");
                }
                return (Some(engine), *int8, backend, fallback);
            }
            Err(e) => {
                last_err = vision_core::infer::diagnostic_error(e.as_ref(), &[Path::new(det), Path::new(rec), Path::new(&paths.dict)]);
                eprintln!(
                    "[v2-vision] OCR 模型加载失败（det={} rec={}），降级重试：{last_err}",
                    Path::new(&det)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    Path::new(&rec)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
        }
    }
    eprintln!("[v2-vision] OCR {tier:?} 的模型组合均加载失败（{last_err}）");
    if backend != Ep::Cpu { fallback = Some(last_err.clone()); }
    }
    (None, false, Ep::Cpu, fallback)
}

// Runtime tier policy: successful Tiny never pays for a Small check or session.
fn load_ocr_tier<T>(
    requested: OcrModelTier,
    small_installed: impl FnOnce() -> bool,
    mut initialize: impl FnMut(OcrModelTier) -> Option<T>,
) -> (OcrModelTier, Option<T>) {
    if let Some(engine) = initialize(requested) {
        return (requested, Some(engine));
    }
    if requested == OcrModelTier::Tiny && small_installed() {
        if let Some(engine) = initialize(OcrModelTier::Small) {
            return (OcrModelTier::Small, Some(engine));
        }
    }
    (requested, None)
}

// Tiny can split the replay heading into two overlapping boxes. Only join
// literal, high-confidence neighbours on the same line in the title area.
fn join_replay_heading(words: &mut Vec<Word>) {
    let Some(i) = words.windows(2).position(|pair| {
        let (a, b) = (&pair[0], &pair[1]);
        a.text.trim() == "比赛" && b.text.trim() == "回放"
            && a.score >= 0.95 && b.score >= 0.95
            && a.x < b.x && b.x + b.w <= 0.4 && a.y.max(b.y) <= 0.16
            && (a.h - b.h).abs() <= a.h * 0.25
            && (a.y - b.y).abs() <= a.h * 0.2
            && (b.x - (a.x + a.w)).abs() <= a.w.min(b.w) * 0.25
    }) else { return };
    let b = words.remove(i + 1);
    let a = &mut words[i];
    let bottom = (a.y + a.h).max(b.y + b.h);
    a.text = "比赛回放".into();
    a.w = b.x + b.w - a.x;
    a.y = a.y.min(b.y);
    a.h = bottom - a.y;
    a.score = a.score.min(b.score);
}

impl Vision {
    /// 从模型目录装配。`ep` 见 [`resolve_ep`]；线程数 YOLO 与 OCR 共用
    /// [`inference_threads`]（物理核数/2 夹到 2~8，核少的机器不超配）。
    /// `options` 见 [`VisionOptions`]（调用方从 `AppConfig.ocr_perf` 传入）。
    ///
    /// 降级规则（C8）：单个模型文件缺失 → 对应引擎为 `None`；文件存在但
    /// ONNX 损坏/不兼容 → 该引擎记错、降级为 `None` 并打日志，好的引擎
    /// 不受影响；仅当 YOLO 与 OCR 皆无时才返回 `Err`（ORT 本身不可用时
    /// 两个引擎都建不出，同样走这条路返回 `Err`）。
    /// OCR 另走 int8 优先阶梯（见 [`load_ocr_with_int8_ladder`]）：
    /// `models/v6/int8/` 下有量化模型时优先加载，失败逐级回退 fp32。
    pub fn from_models_dir(
        dir: impl AsRef<Path>,
        ep: Ep,
        options: VisionOptions,
    ) -> Result<Self, Box<dyn Error>> {
        let threads = if options.low_cpu_impact {
            inference_threads().min(4)
        } else {
            inference_threads()
        };
        Self::from_models_dir_with_threads(dir, ep, options, threads)
    }

    /// Explicit CPU budget for controlled offline comparisons.
    pub fn from_models_dir_with_threads(
        dir: impl AsRef<Path>, ep: Ep, options: VisionOptions, threads: usize,
    ) -> Result<Self, Box<dyn Error>> {
        if !(1..=8).contains(&threads) { return Err("expected 1..8 threads".into()); }
        let dir = dir.as_ref().to_path_buf();
        let paths = ModelPaths::from_dir(dir.to_str().ok_or("模型目录路径不是合法 UTF-8")?);
        let det_limit_for = |tier| {
            if options.det_limit > 0 {
                options.det_limit.max(320)
            } else if tier == OcrModelTier::Tiny {
                TINY_DEFAULT_DET_LIMIT
            } else {
                OCR_DEFAULT_DET_LIMIT
            }
        };
        // YOLO 与 OCR 共用同一线程数（核数/2 夹 2~8）：旧版 OCR 硬编码 8，
        // 核少的机器上超配反拖慢（4 核共享 VM 实测：8 线程 OCR 中位 7.0s，
        // 2 线程 2.5s；见 examples/ocr_timing.rs）。注意微软预编译 ORT
        // 用 OpenMP 时 `with_intra_threads` 可能不起作用（见 ort 文档），
        // 线程数只是尽力而为，Windows 上的主杠杆仍是 EP（DML）。
        let yolo = match &paths.yolo {
            Some(model) => match YoloEngine::new_on_adapter(model, paths.classes.as_deref(), threads, ep, options.yolo_device) {
                Ok(engine) if compatible_yolo_classes(&engine.classes) => Some(engine.without_output_diagnostics()),
                Ok(_) => {
                    eprintln!("[v2-vision] YOLO classes.txt 顺序不匹配（须为正式十一类或九类），仅使用 OCR");
                    None
                }
                Err(e) => {
                    eprintln!("[v2-vision] YOLO 模型加载失败（{e}），YOLO 降级为不可用");
                    None
                }
            },
            None => None,
        };
        let (ocr_tier, loaded) = load_ocr_tier(
            options.tier,
            || [&paths.det, &paths.rec, &paths.dict].iter().all(|p| Path::new(p.as_str()).is_file()),
            |tier| {
                let tiny;
                let selected = if tier == OcrModelTier::Tiny {
                    let (det, rec, _, _) = select_ocr_model_paths(&dir, tier, false);
                    let dict = dir.join("v6_tiny").join("ppocrv6_tiny_dict.txt");
                    if !det.is_file() || !rec.is_file() || !dict.is_file() {
                        eprintln!("[v2-vision] Tiny 模型不完整");
                        return None;
                    }
                    tiny = ModelPaths {
                        det: det.to_string_lossy().into_owned(),
                        rec: rec.to_string_lossy().into_owned(),
                        dict: dict.to_string_lossy().into_owned(),
                        yolo: None,
                        classes: None,
                    };
                    &tiny
                } else {
                    &paths
                };
                let (engine, int8, actual, fallback) = load_ocr_with_int8_ladder(
                    selected, &dir, det_limit_for(tier), threads, options.prefer_int8, tier,
                    !options.low_cpu_impact, options.ocr_ep, options.ocr_device,
                );
                engine.map(|engine| (engine, int8, actual, fallback))
            },
        );
        if ocr_tier != options.tier {
            eprintln!("[v2-vision] Tiny 未能启动，已启用本地 PP-OCRv6 Small");
        }
        let (ocr, ocr_int8, ocr_actual, ocr_fallback_reason) = loaded.map_or((None, false, Ep::Cpu, None), |(engine, int8, actual, fallback)| (Some(engine), int8, actual, fallback));
        let det_limit = det_limit_for(ocr_tier);
        if yolo.is_none() && ocr.is_none() {
            return Err("YOLO 与 OCR 模型均未加载（模型缺失、损坏或推理库不可用）".into());
        }
        let yolo_ep = yolo.as_ref().map(|engine| engine.effective_ep);
        let ocr_ep = ocr.as_ref().map(|_| ocr_actual);
        let ocr_adapter_name = if ocr_ep == Some(Ep::Dml) {
            options.ocr_device.and_then(|id| vision_core::infer::dml_adapters().into_iter().find(|a| a.index == id)).map(|a| a.name)
        } else { None };
        let mut diagnostic = ep_diagnostic_line(ep, yolo_ep, ocr_ep, det_limit, threads, ocr_int8);
        if options.low_cpu_impact {
            diagnostic.push_str(" smooth=true");
        }
        eprintln!("{diagnostic}");
        let classes: Vec<String> = YOLO_CLASSES_11.map(str::to_owned).into();
        let vision = Self {
            yolo,
            ocr,
            ocr_int8,
            requested_ep: ep,
            requested_ocr_ep: options.ocr_ep,
            ocr_fallback_reason,
            ocr_adapter_name,
            yolo_ep,
            ocr_ep,
            det_limit,
            threads,
            line_reread: options.line_reread,
            max_lines: options.max_lines,
            classes,
            models_dir: dir,
            ocr_tier,
            stop_flag: None,
        };
        eprintln!("{}", vision.ocr_engine_line());
        Ok(vision)
    }

    /// 启动推理后端诊断行（与 [`Vision::from_models_dir`] 里打到 stdout
    /// 的是同一份字符串，单源头，不会两边口径漂移）。
    ///
    /// 内容：请求的后端、YOLO/OCR 各自建会话实际生效的后端、DML/CUDA
    /// 注册探针结果（缓存一次，不每帧建会话）、det_limit/线程数/int8。
    /// bot_host 在 Vision 装配成功后调它并 `push_log`，使这一行同时进
    /// 文件日志与 UI 日志页（旧版只进 stdout，真机不挂调试器看不到）。
    #[must_use]
    pub fn device_summary(&self) -> String {
        let show = |ep: Option<Ep>, name: Option<&str>| match ep {
            Some(Ep::Dml) => format!("DirectML / {}", name.unwrap_or("系统自动选择")),
            Some(Ep::Cuda) => "CUDA".into(),
            Some(Ep::Cpu) => "CPU".into(),
            None => "未加载".into(),
        };
        format!("YOLO {} · OCR {}", show(self.yolo_ep, self.yolo.as_ref().and_then(|e| e.adapter_name.as_deref())),
            show(self.ocr_ep, self.ocr_adapter_name.as_deref()) + if self.ocr_ep == Some(Ep::Dml) { " 检测 + CPU 识别" } else { "" })
    }

    pub fn ep_diagnostic(&self) -> String {
        let mut line = ep_diagnostic_line(
            self.requested_ep,
            self.yolo_ep,
            self.ocr_ep,
            self.det_limit,
            self.threads,
            self.ocr_int8,
        );
        if let Some(yolo) = &self.yolo {
            if let Some(name) = &yolo.adapter_name { line.push_str(&format!(" YOLO GPU={name}")); }
            if let Some(reason) = &yolo.fallback_reason { line.push_str(&format!(" YOLO fallback={reason}")); }
        }
        if let Some(name) = &self.ocr_adapter_name { line.push_str(&format!(" OCR GPU={name}")); }
        if let Some(reason) = &self.ocr_fallback_reason { line.push_str(&format!(" OCR fallback={reason}")); }
        line
    }

    #[must_use]
    pub const fn inference_threads_active(&self) -> usize {
        self.threads
    }

    #[must_use]
    pub const fn effective_backend_label(&self) -> &'static str {
        match self.yolo_ep {
            Some(Ep::Dml) => "DirectML",
            Some(Ep::Cuda) => "CUDA",
            _ => "CPU",
        }
    }

    #[must_use]
    pub fn fell_back_to_cpu(&self) -> bool {
        (self.requested_ep != Ep::Cpu && self.yolo_ep == Some(Ep::Cpu))
            || (self.requested_ocr_ep != Ep::Cpu && self.ocr_ep == Some(Ep::Cpu))
    }

    /// 是否已成功加载 OCR 引擎。
    #[must_use]
    pub const fn has_ocr(&self) -> bool {
        self.ocr.is_some()
    }

    pub fn ocr_engine_line(&self) -> String {
        let state = self.ocr_ep.map_or_else(|| "GoRustOcr（未加载）".to_owned(), |ep| format!("GoRustOcr（进程内 {}）", ep.name()));
        format!("[v2-vision] OCR 引擎：{state}")
    }

    pub const fn ocr_engine(&self) -> OcrEngineKind {
        OcrEngineKind::RustOcr
    }

    /// 实际使用的 PP-OCRv6 模型档位。
    #[must_use]
    pub const fn ocr_tier(&self) -> OcrModelTier {
        self.ocr_tier
    }

    /// P1-6：装入外部停机信号（与 `BotEngine::set_stop_flag` 同款句柄，
    /// 调用方应在 `from_models_dir` 之后、挂机开始之前调一次，把宿主的
    /// 同一个 Arc<AtomicBool> 传进来）。
    pub fn set_stop_flag(&mut self, flag: Arc<AtomicBool>) {
        self.stop_flag = Some(flag);
    }

    /// YOLO 类别 id 对应的名字；越界返回 `"<unk>"`。
    #[must_use]
    pub fn class_name(&self, id: i32) -> &str {
        self.classes
            .get(id as usize)
            .map(String::as_str)
            .unwrap_or("<unk>")
    }

    /// YOLO 检测（阈值默认 [`YOLO_DEFAULT_SCORE_THRESH`] /
    /// [`YOLO_DEFAULT_IOU_THRESH`]）。
    pub fn detect(
        &mut self,
        img: &Bgra<'_>,
        score_thresh: f32,
        iou_thresh: f32,
    ) -> Result<Vec<Detect>, Box<dyn Error>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("YOLO 已停止".into());
        }
        // The lower-layer preprocessor can fill an invalid input with padding.
        // Do not run inference on that synthetic image or publish detections.
        if !frame_layout::valid_bgra(img) {
            return Err("Invalid BGRA frame for YOLO".into());
        }
        let Some(yolo) = self.yolo.as_mut() else {
            return Err("YOLO 模型未加载（models/yolo/yolo26n.onnx 缺失）".into());
        };
        let mut boxes = yolo.detect(img, score_thresh, iou_thresh)?;
        if yolo.classes.len() == YOLO_CLASSES.len() {
            boxes.retain_mut(|d| {
                let Some(id) = legacy_live_id(d.c) else { return false; };
                d.c = id;
                true
            });
        }
        Ok(boxes)
    }

    /// 全帧 OCR，返回归一化坐标的词块。
    pub fn recognize(&mut self, img: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn Error>> {
        self.recognize_frame(img, false)
    }

    /// Only ordinary menus may reuse identical crops; forced reads always bypass reuse.
    pub fn recognize_frame(&mut self, img: &Bgra<'_>, incremental: bool) -> Result<Vec<Word>, Box<dyn Error>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("OCR 已停止".into());
        }
        let engine = self.ocr.as_mut().ok_or("Rust OCR 模型未加载")?;
        let mode = if incremental { rust_ocr::ReadMode::Menu } else { rust_ocr::ReadMode::Full };
        let mut words = engine.recognize(img, mode)?;
        let reread = std::time::Instant::now();
        if self.ocr_tier == OcrModelTier::Tiny {
            join_replay_heading(&mut words);
        }
        self.reread_long_lines(img, &mut words, incremental);
        if !self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            if let Some(engine) = self.ocr.as_mut() {
                let small = (self.ocr_tier == OcrModelTier::Tiny).then_some(self.models_dir.as_path());
                weekly_text::reread(img, engine, &mut words, small, incremental);
            }
        }
        if let Some(engine) = self.ocr.as_mut() {
            engine.timings.reread = reread.elapsed();
        }
        Ok(words)
    }

    pub fn small_line_reviews(&self) -> (u64, u64) {
        self.ocr.as_ref().map_or((0, 0), |engine| engine.review_counts)
    }

    pub fn ocr_timings(&self) -> Option<OcrTimings> {
        self.ocr.as_ref().map(|engine| engine.timings)
    }

    pub fn ocr_cache_stats(&self) -> Option<OcrCacheStats> {
        self.ocr.as_ref().map(|engine| engine.cache_stats)
    }

    /// A single missing menu card, never used to classify a page.
    pub fn recognize_card(&mut self, img: &Bgra<'_>) -> Option<Vec<Word>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return None;
        }
        self.ocr.as_mut()?.recognize(img, rust_ocr::ReadMode::Card).ok()
    }

    /// A known field has less artwork. Allow smaller glyphs and preserve long lines.
    /// The caller must validate the expected label and its position on this frame.
    pub fn recognize_field(&mut self, img: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn Error>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("OCR 已停止".into());
        }
        self.ocr.as_mut().ok_or("Rust OCR 模型未加载")?.recognize(img, rust_ocr::ReadMode::Field)
    }

    /// Second opinion only for a weak line on an already identified menu.
    pub fn review_tiny_line(&mut self, img: &Bgra<'_>) -> Option<Word> {
        if self.ocr_tier != OcrModelTier::Tiny
            || self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return None;
        }
        self.ocr.as_mut()?.review_line(&self.models_dir, img)
    }

    /// A single short numeric field. Never apply digit restrictions to full images.
    pub fn recognize_number(&mut self, img: &Bgra<'_>) -> Result<Option<Word>, Box<dyn Error>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("OCR 已停止".into());
        }
        self.ocr.as_mut().ok_or("Rust OCR 模型未加载")?.recognize_number(img)
    }

    /// Recognize one known text line without rerunning text detection.
    /// Callers must establish the page and crop bounds from the same frame.
    pub fn recognize_text_line(&mut self, img: &Bgra<'_>) -> Result<Option<Word>, Box<dyn Error>> {
        if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err("OCR 已停止".into());
        }
        let engine = self.ocr.as_mut().ok_or("Rust OCR 模型未加载")?;
        engine.recognize_line(img, [0.0, 0.0, img.w as f32, img.h as f32])
    }

    /// Retry up to four fragmented lines even when the global per-frame option is off.
    /// The on-demand pass leaves the base result intact unless it reads more characters.
    pub fn reread_fragments(&mut self, img: &Bgra<'_>, words: &[Word]) -> Option<Vec<Word>> {
        let ranges = fragment_lines(words, 4);
        if ranges.is_empty() || img.w == 0 || img.h == 0
            || self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return None;
        }
        let mut merged = words.to_vec();
        self.reread_lines(img, &mut merged, ranges, false).then_some(merged)
    }

    fn reread_long_lines(&mut self, img: &Bgra<'_>, words: &mut Vec<Word>, incremental: bool) {
        if self.line_reread {
            let ranges = fragment_lines(words, self.max_lines);
            self.reread_lines(img, words, ranges, incremental);
        }
    }

    fn reread_lines(
        &mut self, img: &Bgra<'_>, words: &mut Vec<Word>,
        ranges: Vec<std::ops::Range<usize>>, incremental: bool,
    ) -> bool {
        let Some(engine) = self.ocr.as_mut() else {
            return false;
        };
        let mut changed = false;
        // 从后往前替换：splice 会改变后续下标，倒序处理使已算好的行区间保持有效。
        for range in ranges.into_iter().rev() {
            if self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break;
            }
            let line = &words[range.clone()];
            let old_len: usize = line.iter().map(|w| norm_text_len(&w.text)).sum();
            // 整行包围盒，按行高外扩 0.35（C# LineRereadPadRatio），防描边笔画被切掉。
            let x0 = line.iter().map(|w| w.x).fold(f32::INFINITY, f32::min);
            let y0 = line.iter().map(|w| w.y).fold(f32::INFINITY, f32::min);
            let x1 = line
                .iter()
                .map(|w| w.x + w.w)
                .fold(f32::NEG_INFINITY, f32::max);
            let y1 = line
                .iter()
                .map(|w| w.y + w.h)
                .fold(f32::NEG_INFINITY, f32::max);
            let h = (y1 - y0).max(0.0);
            let pad = h * 0.35;
            let bounds = [
                (x0 - pad).max(0.0) * img.w as f32,
                (y0 - pad).max(0.0) * img.h as f32,
                (x1 + pad).min(1.0) * img.w as f32,
                (y1 + pad).min(1.0) * img.h as f32,
            ];
            // 保留原碎片，只有复核多读出字符才替换。
            let Ok(Some(merged)) = engine.postprocess_line(img, bounds, incremental) else {
                continue;
            };
            if norm_text_len(&merged.text) <= old_len {
                continue;
            }
            words.splice(range, [merged]);
            changed = true;
        }
        changed
    }
}

/// C# `OcrText.Norm` 长度的轻量近似：去空白、去标点/符号后剩余字符数。
/// 长度比较不受繁简映射与词组替换影响（它们不改变字符数），故这里不做映射。
fn norm_text_len(s: &str) -> usize {
    s.chars()
        .filter(|c| !c.is_whitespace() && !is_ignorable_punct(*c))
        .count()
}

fn is_ignorable_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '。' | '、'
                | '，'
                | '：'
                | '；'
                | '！'
                | '？'
                | '「'
                | '」'
                | '『'
                | '』'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '〈'
                | '〉'
                | '…'
                | '—'
                | '·'
                | '～'
        )
}

/// 从已按行排好序的词里挑出“碎词行”（C# `LineReread.ApplyAsync` 的挑行规则）：
/// 词数 ≥ 2（`LineRereadMinWords`）、行内平均规范化词长 ≤ 1
///（`LineRereadRequireFragments`）；最多取 `max_lines` 行。
/// 行聚类复用主 OCR 的分档规则（中心 y 容差 0.6 倍行高）。
/// 返回行在 `words` 里的下标区间（按出现顺序）。
fn fragment_lines(words: &[Word], max_lines: usize) -> Vec<std::ops::Range<usize>> {
    let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
    let mut start = 0usize;
    while start < words.len() {
        let anchor_y = words[start].y + words[start].h * 0.5;
        let mut band_h = words[start].h;
        let mut end = start + 1;
        while end < words.len() {
            let cy = words[end].y + words[end].h * 0.5;
            let tol = band_h.max(words[end].h) * 0.6;
            if (cy - anchor_y).abs() > tol {
                break;
            }
            band_h = band_h.max(words[end].h);
            end += 1;
        }
        let line = &words[start..end];
        if line.len() >= 2 {
            let avg = line.iter().map(|w| norm_text_len(&w.text)).sum::<usize>() as f64
                / line.len() as f64;
            if avg <= 1.0 {
                if lines.len() >= max_lines {
                    break;
                }
                lines.push(start..end);
            }
        }
        start = end;
    }
    lines
}

/// Preserve the existing budget, but respect a smaller process affinity mask.
/// This never changes affinity or the explicit offline benchmark override.
fn inference_threads() -> usize {
    let available = std::thread::available_parallelism().ok().map(|n| n.get());
    #[cfg(windows)]
    let mask = {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
        let (mut process, mut system) = (0usize, 0usize);
        // SAFETY: the pseudo-handle belongs to this process and both outputs
        // point to distinct writable DWORD_PTRs for the duration of the call.
        let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) };
        if ok != 0 { process } else { 0 }
    };
    #[cfg(not(windows))]
    let mask = 0;
    inference_budget(available, mask)
}

fn inference_budget(available: Option<usize>, mask: usize) -> usize {
    let budget = available.map_or(4, |n| (n / 2).clamp(2, 8));
    // A zero mask can also mean multiple processor groups, not zero CPUs.
    if mask == 0 { budget } else { budget.min(mask.count_ones() as usize) }
}

#[test]
fn affinity_caps_only_the_automatic_budget() {
    assert_eq!(inference_budget(Some(24), 0b1010_0101), 4);
    assert_eq!(inference_budget(Some(24), 0), 8);
    assert_eq!(inference_budget(Some(24), usize::MAX), 8);
    assert_eq!(inference_budget(Some(8), 0xff), 4);
    assert_eq!(inference_budget(None, 0), 4);
    assert_eq!(inference_budget(None, 0x10), 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_heading_requires_adjacent_aligned_confident_fragments() {
        let a = Word { text: "比赛".into(), x: 0.14, y: 0.08, w: 0.025, h: 0.025, score: 0.99 };
        let b = Word { text: "回放".into(), x: 0.163, y: 0.081, score: 0.97, ..a.clone() };
        let mut words = vec![a.clone(), b.clone()];
        join_replay_heading(&mut words);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].text, "比赛回放");
        assert_eq!(words[0].score, 0.97);
        assert!((words[0].w - 0.048).abs() < 1e-6);
        for other in [
            Word { x: 0.24, ..b.clone() },
            Word { y: 0.12, ..b.clone() },
            Word { score: 0.7, ..b.clone() },
            Word { text: "回访".into(), ..b.clone() },
        ] {
            let mut words = vec![a.clone(), other];
            join_replay_heading(&mut words);
            assert_eq!(words.len(), 2);
        }
    }

    #[test]
    fn ep_diagnostic_line_reports_effective_eps_and_missing_engines() {
        let line = ep_diagnostic_line(Ep::Dml, Some(Ep::Cpu), Some(Ep::Dml), 960, 8, false);
        assert!(line.contains("请求 dml"), "{line}");
        assert!(line.contains("实际生效 YOLO=cpu OCR=dml"), "{line}");
        assert!(
            line.contains("OCR det_limit=960 线程=8 int8=false"),
            "{line}"
        );
        // 引擎缺失时显示“无”，不把请求值冒充成实际生效值。
        let line = ep_diagnostic_line(Ep::Cpu, None, None, 960, 2, true);
        assert!(line.contains("实际生效 YOLO=无 OCR=无"), "{line}");
        assert!(line.contains("请求 cpu"), "{line}");
    }

    #[test]
    fn yolo_classes_match_classes_txt_order() {
        let shipped = include_str!("../../../../src/EfootballBot/models/yolo/classes.txt");
        assert_eq!(shipped.lines().collect::<Vec<_>>(), YOLO_CLASSES_11);
        let mut swapped = YOLO_CLASSES_11.map(str::to_owned);
        swapped.swap(6, 7);
        assert!(!compatible_yolo_classes(&swapped));
        assert!(!compatible_yolo_classes(&swapped[..6]));
        assert!(!compatible_yolo_classes(&YOLO_CLASSES_11.map(str::to_owned)[..10]));
        assert!(compatible_yolo_classes(&YOLO_CLASSES_11.map(str::to_owned)));
        assert!(compatible_yolo_classes(&YOLO_CLASSES.map(str::to_owned)));
        assert!(!compatible_yolo_classes(&YOLO_CLASSES_16.map(str::to_owned)), "candidate classes must never enter live bot decisions");
        assert_eq!(YOLO_CLASSES_11.len(), 11);
        assert_eq!(YOLO_CLASSES_11[0], "player_card");
        assert_eq!(YOLO_CLASSES_11[3], "main_menu");
        assert_eq!(YOLO_CLASSES_11[10], "skip_prompt");
    }

    #[test]
    fn box_iou_identical_is_one_and_disjoint_is_zero() {
        assert!((box_iou((0.1, 0.1, 0.2, 0.2), (0.1, 0.1, 0.2, 0.2)) - 1.0).abs() < 1e-6);
        assert_eq!(box_iou((0.0, 0.0, 0.1, 0.1), (0.9, 0.9, 0.1, 0.1)), 0.0);
        // 半重叠：交 0.1*0.2=0.02，并 0.04+0.04-0.02=0.06 → 1/3
        assert!((box_iou((0.0, 0.0, 0.2, 0.2), (0.1, 0.0, 0.2, 0.2)) - 1.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn resolve_ep_is_cpu_by_default_and_dml_is_windows_only() {
        assert_eq!(default_ep(), Ep::Cpu);
        assert_eq!(resolve_ep("cpu"), Ep::Cpu);
        assert_eq!(resolve_ep("bogus"), Ep::Cpu);
        // cuda 在所有平台都认（有 CUDA EP 时用，无则回落 CPU 并记日志，不静默）。
        assert_eq!(resolve_ep("cuda"), Ep::Cuda);
        assert_eq!(Ep::from_name("cuda"), Ep::Cuda);
        #[cfg(not(windows))]
        assert_eq!(resolve_ep("dml"), Ep::Cpu);
        #[cfg(not(windows))]
        assert_eq!(resolve_ep("auto"), Ep::Cpu);
        #[cfg(windows)]
        assert_eq!(resolve_ep("dml"), Ep::Dml);
    }

    #[test]
    fn ocr_tier_fallback_only_loads_an_installed_small_after_tiny_failure() {
        use OcrModelTier::{Small, Tiny};
        let (tier, got) = load_ocr_tier(Tiny, || panic!("successful Tiny cannot check Small"), |t| Some(t));
        assert_eq!((tier, got), (Tiny, Some(Tiny)));

        let mut attempts = Vec::new();
        let (tier, got) = load_ocr_tier(Tiny, || true, |t| {
            attempts.push(t);
            (t == Small).then_some(t)
        });
        assert_eq!(attempts, [Tiny, Small]);
        assert_eq!((tier, got), (Small, Some(Small)));

        assert_eq!(load_ocr_tier::<()>(Tiny, || false, |t| {
            assert_eq!(t, Tiny);
            None
        }), (Tiny, None));
        assert_eq!(load_ocr_tier::<()>(Tiny, || true, |_| None), (Tiny, None));
        assert_eq!(load_ocr_tier::<()>(Small, || panic!("Small never falls back"), |t| {
            assert_eq!(t, Small);
            None
        }), (Small, None));
    }

    #[test]
    fn select_ocr_model_paths_prefers_int8_when_present() {
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-int8-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let v6 = dir.join("v6");
        let int8 = v6.join("int8");
        std::fs::create_dir_all(&int8).unwrap();
        std::fs::write(v6.join("PP-OCRv6_det_small.onnx"), b"fp32").unwrap();
        std::fs::write(v6.join("PP-OCRv6_rec_small.onnx"), b"fp32").unwrap();
        // 只有 rec 有 int8：det 走 fp32，rec 走 int8。
        std::fs::write(int8.join("PP-OCRv6_rec_small_int8.onnx"), b"int8").unwrap();
        let (det, rec, det_int8, rec_int8) =
            select_ocr_model_paths(&dir, OcrModelTier::Small, true);
        assert!(!det_int8 && rec_int8);
        assert!(det.ends_with("PP-OCRv6_det_small.onnx"));
        assert!(rec.ends_with("PP-OCRv6_rec_small_int8.onnx"));
        // prefer_int8=false 时全部走 fp32。
        let (_, _, det_int8, rec_int8) = select_ocr_model_paths(&dir, OcrModelTier::Small, false);
        assert!(!det_int8 && !rec_int8);
        // int8 文件缺失时回退 fp32。
        std::fs::remove_file(int8.join("PP-OCRv6_rec_small_int8.onnx")).unwrap();
        let (_, _, det_int8, rec_int8) = select_ocr_model_paths(&dir, OcrModelTier::Small, true);
        assert!(!det_int8 && !rec_int8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn select_ocr_model_paths_tier_tiny_uses_v6_tiny_and_small_uses_v6() {
        // P2-3：档位决定模型目录——Tiny 走 v6_tiny/，Small 走 v6/。
        let dir = PathBuf::from("/tmp/v2-vision-tier-test");
        let (det, rec, det_int8, rec_int8) =
            select_ocr_model_paths(&dir, OcrModelTier::Tiny, true);
        assert_eq!(det, dir.join("v6_tiny").join("PP-OCRv6_det_tiny.onnx"));
        assert_eq!(rec, dir.join("v6_tiny").join("PP-OCRv6_rec_tiny.onnx"));
        // tiny 没有 int8 量化版：prefer_int8=true 也恒为 false。
        assert!(!det_int8 && !rec_int8);
        let (det, rec, _, _) = select_ocr_model_paths(&dir, OcrModelTier::Tiny, false);
        assert_eq!(det, dir.join("v6_tiny").join("PP-OCRv6_det_tiny.onnx"));
        assert_eq!(rec, dir.join("v6_tiny").join("PP-OCRv6_rec_tiny.onnx"));
        let (det, rec, _, _) = select_ocr_model_paths(&dir, OcrModelTier::Small, true);
        assert_eq!(det, dir.join("v6").join("PP-OCRv6_det_small.onnx"));
        assert_eq!(rec, dir.join("v6").join("PP-OCRv6_rec_small.onnx"));
    }

    #[test]
    fn vision_options_default_tier_is_small() {
        // 默认档位 Tiny，与 AppConfig.ocr_tier 一致。
        assert_eq!(VisionOptions::default().tier, OcrModelTier::Tiny);
    }

    #[test]
    fn open_capturer_is_unsupported_on_linux() {
        #[cfg(not(windows))]
        {
            let err = open_capturer("auto", 0)
                .err()
                .expect("Linux 上 open_capturer 应返回 Unsupported 错误");
            assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        }
    }

    #[test]
    fn load_image_rejects_unknown_extension() {
        let err = load_image_bgra(Path::new("x.bmp")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }

    fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w,
            h,
            score: 0.9,
        }
    }

    #[test]
    fn norm_text_len_strips_spaces_and_punctuation() {
        assert_eq!(norm_text_len("对阵 AI"), 4);
        assert_eq!(norm_text_len("比 赛："), 2);
        assert_eq!(norm_text_len("，、。"), 0);
    }

    #[test]
    fn fragment_lines_only_picks_fragment_rows() {
        // 第 1 行：3 个单字词 → 碎词行；第 2 行：2 个双字词 → 平均词长 2，不治；
        // 第 3 行：只有 1 个词 → 不治。
        let words = vec![
            word("前", 0.1, 0.10, 0.05, 0.05),
            word("往", 0.16, 0.10, 0.05, 0.05),
            word("比", 0.22, 0.10, 0.05, 0.05),
            word("对阵", 0.1, 0.20, 0.10, 0.05),
            word("AI", 0.21, 0.20, 0.08, 0.05),
            word("设置", 0.1, 0.30, 0.10, 0.05),
        ];
        let lines = fragment_lines(&words, 12);
        assert_eq!(lines, vec![0..3]);
    }

    #[test]
    fn fragment_lines_respects_max_lines() {
        let mut words = Vec::new();
        for row in 0..3 {
            let y = 0.1 + row as f32 * 0.1;
            words.push(word("前", 0.1, y, 0.05, 0.05));
            words.push(word("往", 0.16, y, 0.05, 0.05));
        }
        assert_eq!(fragment_lines(&words, 2).len(), 2);
        assert_eq!(fragment_lines(&words, 0).len(), 0);
    }

    #[test]
    fn from_models_dir_errors_when_both_engines_missing() {
        // 模型目录为空：YOLO 与 OCR 皆无 → Err（旧行为是 Ok 空 Vision）。
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let err = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default())
            .err()
            .expect("空模型目录应返回 Err");
        assert!(err.to_string().contains("均未加载"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_models_dir_degrades_corrupt_yolo_but_keeps_ocr_missing() {
        // 损坏的 YOLO 文件 + 缺失 OCR：YOLO 降级为 None，OCR 也无 → 仍返回 Err，
        // 但不能 panic（损坏文件不得拖垮装配流程本身）。
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-corrupt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("yolo")).unwrap();
        std::fs::write(dir.join("yolo/yolo26n.onnx"), b"not an onnx model").unwrap();
        let res = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default());
        assert!(
            res.is_err(),
            "YOLO 损坏且 OCR 缺失时应返回 Err（不是 panic）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
