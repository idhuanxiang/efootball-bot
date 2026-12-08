//! v2-vision：efootball-bot v2 的视觉层（M1）。
//!
//! 不重复造轮子：YOLO26n / PP-OCR 推理、预处理、图片 IO 全部复用
//! `rust/vision-svc` 的 `[lib]` 目标（`vision-svc` crate，path 依赖）；
//! 本 crate 只做三件事：
//!
//! 1. **模型装配**（[`Vision`]）：按仓库 `src/EfootballBot/models/` 布局
//!    找 `yolo/yolo26n.onnx` + `classes.txt` 与 `v6/*.onnx` +
//!    `ppocrv6_small_dict.txt`，建 [`YoloEngine`] / [`OcrEngine`]。
//! 2. **捕获抽象**（[`Capturer`] trait）：`DxgiCapturer` / `WgcCapturer`
//!    统一成一个 trait，Windows-only；Linux 上 [`open_capturer`] 直接
//!    报错，测试走图片文件不走捕获。
//! 3. **推理后端选择**：默认 CPU；DirectML 只在 Windows 上启用
//!    （[`resolve_ep`] 在非 Windows 上把 `dml`/`gpu`/`auto` 也落到 CPU）。
//!
//! 阈值口径与 C# 侧一致：YOLO 默认 `score 0.25 / NMS IoU 0.45`
//!（`YoloDetector` 默认参数），OCR `det_limit 960`（vision-svc 默认）。
//!
//! 与 C# SimdPaddle 的一处已知差异由本层补齐（见 [`Vision::recognize`]）：
//! vision-svc 的 `OcrEngine` 把每行 rec 输入宽压到 320，宽高比大的长行
//!（如介绍页正文）会被压扁 3 倍，细笔画（`AI` 的 `I`）在 rec 下采样里
//! 消失；C# 侧能读出 `对阵AI`。本层按 C# `OcrTuning.LineReread` 的规则对
//! 碎词行做保守重读：整行包围盒裁切、宽 1024 重认，只在规范化文本变长时
//! 替换原文；默认关闭（与 C# `OcrPerf.LineReread = false` 一致），
//! 由 [`VisionOptions`] 开启。

use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

use ort::session::Session;
use ort::value::Tensor;
use v2_core::config::{OcrEngineKind, OcrModelTier, UnlimitedOcrConfig};
use vision_svc::ocr::{ctc_decode, load_dict, rec_preprocess, DetBox};

use crate::simd_paddle::{SimdError, SimdPaddle};
use crate::unlimited_ocr::{UnlimitedOcrClient, UnlimitedOcrError};

pub use vision_svc::infer::{
    ep_registration_available, Detect, Ep, ModelPaths, OcrEngine, YoloEngine,
};
pub use vision_svc::ocr::Word;
pub use vision_svc::preproc::Bgra;

/// Unlimited-OCR 外部 VLM 客户端（G34-③，C# `UnlimitedOcrBackend.cs`）。
pub mod unlimited_ocr;
mod simd_paddle;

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

/// YOLO26n 的 9 个类别，与 `models/yolo/classes.txt` 与
/// `training/dataset/data.yaml` 的顺序一致。
pub const YOLO_CLASSES: [&str; 9] = [
    "player_card",
    "btn_back",
    "btn_confirm",
    "coin_bar",
    "main_menu",
    "item_row",
    "skill_slot_empty",
    "sort_arrow_up",
    "sort_arrow_down",
];

/// YOLO 输入尺寸：模型元数据读不到/动态维时的回退值（与 C# `YoloDetector`
/// `ResolveInputSize` 的 640 回退一致；vision-svc 优先从会话元数据读）。
pub const YOLO_INPUT_SIZE: u32 = 640;
/// YOLO 默认置信度阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_SCORE_THRESH: f32 = 0.25;
/// YOLO 默认 NMS IoU 阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_IOU_THRESH: f32 = 0.45;
/// OCR det 长边上限（与 vision-svc `--det-limit` 默认值一致）。
pub const OCR_DEFAULT_DET_LIMIT: u32 = 960;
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
/// 无则由会话装配回落 CPU 并记日志（见 vision-svc `commit_session`），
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
/// PNG 走 vision-svc 的 [`vision_svc::imgio::load_png_bgra`]；JPEG 走
/// `jpeg-decoder`（TestData / val 集里有 `.jpg`）。不支持的格式返回
/// `Unsupported` 错误。
pub fn load_image_bgra(path: &Path) -> io::Result<(Vec<u8>, u32, u32)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => vision_svc::imgio::load_png_bgra(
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

/// 捕获后端统一接口：DXGI（整屏/窗口裁剪）与 WGC（窗口级）都实现它。
/// Windows-only：Linux 上没有实现，见 [`open_capturer`]。
pub trait Capturer {
    /// 取一帧；超时/无新帧返回 `Ok(None)`。
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>>;
    /// 后端名：`"dxgi"` 或 `"wgc"`。
    fn backend_name(&self) -> &'static str;
    /// 当导航已发键时，等待该动作之后采集的画面。
    fn discard_frames_before(&mut self, _cutoff: std::time::Instant) {}
    /// 归还一帧缓冲复用（与 vision-svc 的 `recycle` 同语义）。
    fn recycle(&mut self, buf: Vec<u8>);
}

/// 打开捕获器。`backend`: `"dxgi"` | `"wgc"` | `"gdi"` | 其它（= auto：
/// 先读偏好文件，未过期的 GDI 判定直连 GDI，否则 WGC → DXGI → GDI
/// 依次尝试），与 vision-svc 的 `Capturer::new` 同语义；`hwnd = 0`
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
/// - `ocr_engine` / `unlimited_ocr`（G34-②③）：请求的 OCR 引擎与
///   Unlimited-OCR 服务配置；选择规则见 [`resolve_static_ocr_backend`]，
///   UnlimitedOcr 另需构造期探活（见 [`Vision::from_models_dir`]）。
///   `UnlimitedOcrConfig` 不是 `Copy`，故本 struct 只 `Clone` 不 `Copy`。
/// - `tier`（P2-3）：PP-OCRv6 模型档位，`Small`（默认）走 `models/v6/`，
///   `Tiny` 走 `models/v6_tiny/`（三件套缺失时回退 Small，见
///   [`Vision::from_models_dir`]）；int8 阶梯只对 Small 生效
///   （C# 的 tiny 没有 int8 量化版）。
#[derive(Clone, Debug)]
pub struct VisionOptions {
    /// OCR 检测长边上限（像素）；0 = 960。
    pub det_limit: u32,
    /// 是否开启碎词行重读。
    pub line_reread: bool,
    /// 单帧最多重读行数。
    pub max_lines: usize,
    /// 是否优先加载 int8 量化 OCR 模型。
    pub prefer_int8: bool,
    /// 请求的 OCR 引擎（默认 SimdPaddle，与 `AppConfig.ocr_engine` 一致）。
    pub ocr_engine: OcrEngineKind,
    /// Unlimited-OCR 服务配置（仅 `ocr_engine == UnlimitedOcr` 时使用）。
    pub unlimited_ocr: UnlimitedOcrConfig,
    /// PP-OCRv6 模型档位（默认 Small，与 `AppConfig.ocr_tier` 一致）。
    pub tier: OcrModelTier,
    /// Absolute, verified app-bundled SimdPaddle helper; never discovered in
    /// model directories supplied by configuration.
    pub simd_paddle_worker: Option<PathBuf>,
}

impl Default for VisionOptions {
    fn default() -> Self {
        Self {
            det_limit: 0,
            line_reread: false,
            max_lines: REREAD_DEFAULT_MAX_LINES,
            prefer_int8: true,
            ocr_engine: OcrEngineKind::SimdPaddle,
            unlimited_ocr: UnlimitedOcrConfig::default(),
            tier: OcrModelTier::Small,
            simd_paddle_worker: None,
        }
    }
}

/// G34：OCR 引擎静态选择（纯函数，可单测；对应 C# `OcrRecognizer.cs`
/// 的回退链，不含动态探活）。
///
/// - `RapidV6` → 直跑 ORT PP-OCRv6；
/// - `SimdPaddle` → 静态预设 RapidV6；装配时如随包助手握手成功，使用与 C# 同款 SimdPaddle；
/// - `Sidecar` → v2 的 vision-svc 是库内调用、没有独立 OCR sidecar 进程，
///   回退 RapidV6 + note；
/// - `UnlimitedOcr` → 返回 `(UnlimitedOcr, None)`，调用方另做构造期探活：
///   探活成功即用，失败回退 RapidV6 + note（见 `from_models_dir`）。
///
/// `Windows`（已删除）与未知值先经 [`OcrEngineKind::effective`] 归一
///（Windows→SimdPaddle，Unknown→RapidV6，与 C# 读取处约定一致）。
#[must_use]
pub fn resolve_static_ocr_backend(
    requested: OcrEngineKind,
) -> (OcrEngineKind, Option<&'static str>) {
    match requested.effective() {
        OcrEngineKind::RapidV6 => (OcrEngineKind::RapidV6, None),
        OcrEngineKind::SimdPaddle => (
            OcrEngineKind::RapidV6,
            Some("缺少随包 SimdPaddle OCR 助手，回退 RapidV6"),
        ),
        OcrEngineKind::Sidecar => (
            OcrEngineKind::RapidV6,
            Some("vision-svc sidecar 未作为独立 OCR 引擎接入，回退 PP-OCRv6 Small（RapidV6）"),
        ),
        OcrEngineKind::UnlimitedOcr => (OcrEngineKind::UnlimitedOcr, None),
        OcrEngineKind::Windows | OcrEngineKind::Unknown(_) => {
            unreachable!("effective() 已归一 Windows/Unknown")
        }
    }
}

/// `OcrEngineKind` 的中文显示名（诊断行用；`Unknown(v)` 显示数值）。
#[must_use]
pub fn ocr_engine_name(kind: OcrEngineKind) -> String {
    match kind {
        OcrEngineKind::RapidV6 => "RapidV6".to_string(),
        OcrEngineKind::Windows => "Windows（已删除）".to_string(),
        OcrEngineKind::SimdPaddle => "SimdPaddle".to_string(),
        OcrEngineKind::UnlimitedOcr => "UnlimitedOcr".to_string(),
        OcrEngineKind::Sidecar => "Sidecar".to_string(),
        OcrEngineKind::Unknown(v) => format!("未知({v})"),
    }
}

/// int8 模型选型（纯函数，可单测）：`prefer_int8` 为真且
/// `models/v6/int8/PP-OCRv6_{det,rec}_small_int8.onnx` 存在时返回 int8 路径，
/// 否则返回 fp32 路径。返回 `(det, rec, det_int8, rec_int8)`。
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
///（vision-svc 的 `infer::env` 全进程单例）。
pub struct Vision {
    /// YOLO 引擎；模型文件缺失时为 `None`（只跑 OCR 的场景）。
    pub yolo: Option<YoloEngine>,
    /// OCR 引擎；模型文件缺失时为 `None`。
    pub ocr: Option<OcrEngine>,
    /// OCR 是否实际跑在 int8 量化模型上（det/rec 任一为 int8 即为真；
    /// 诊断与状态展示用，与 C# `RapidV6OcrBackend.Label` 的 int8 标注同义）。
    pub ocr_int8: bool,
    /// 请求的推理后端（[`from_models_dir`] 的 `ep` 参数原值）。
    pub requested_ep: Ep,
    /// 建会话实际生效的后端（引擎缺失时为 `None`；请求 DML/CUDA 但注册
    /// 失败回落时为 `Some(Ep::Cpu)`，见 vision-svc `commit_session`）。
    pub yolo_ep: Option<Ep>,
    /// 同 [`Vision::yolo_ep`]，对应 OCR 引擎。
    pub ocr_ep: Option<Ep>,
    /// 实际生效的 OCR det 长边上限（`options.det_limit == 0` 时为 960）。
    pub det_limit: u32,
    /// 实际生效的推理线程数（见 [`from_models_dir`] 的 `inference_threads`）。
    pub threads: usize,
    /// 长行重读的 rec 会话；建不出时为 `None`（重读关闭，只出 base 结果）。
    reread: Option<RereadRec>,
    /// The always-off default defers creation until the first useful on-demand crop.
    reread_models: Option<(String, String)>,
    /// 是否开启碎词行重读（见 [`VisionOptions::line_reread`]）。
    line_reread: bool,
    /// 单帧最多重读行数（见 [`VisionOptions::max_lines`]）。
    max_lines: usize,
    /// YOLO 类别名（读自 `classes.txt`；读不到时用 [`YOLO_CLASSES`]）。
    pub classes: Vec<String>,
    /// 模型目录（`src/EfootballBot/models`）。
    pub models_dir: PathBuf,
    /// G34：请求生效后的 OCR 引擎（`OcrEngineKind::effective` 归一后，
    /// 如配置写了已删除的 `Windows`，这里是 `SimdPaddle`）。
    pub requested_ocr_engine: OcrEngineKind,
    /// G34：实际跑 OCR 的引擎（回退后与请求可能不同，如 SimdPaddle→RapidV6）。
    pub ocr_engine: OcrEngineKind,
    /// 实际生效的 PP-OCRv6 模型档位（Tiny 缺失时已回退为 Small）。
    pub ocr_tier: OcrModelTier,
    /// G34：回退说明（`None` = 无回退，按请求引擎跑；供启动诊断行播报）。
    pub ocr_fallback_note: Option<String>,
    /// G34-③：Unlimited-OCR 客户端（仅探活成功时为 `Some`；每帧失败
    /// 时 `recognize` 回退 ORT 本帧，不永久丢弃客户端）。
    unlimited: Option<UnlimitedOcrClient>,
    /// C edition's actual SimdPaddle runtime over a private child-process pipe.
    simd: Option<SimdPaddle>,
    rapid_ocr_ep: Option<Ep>,
    rapid_ocr_int8: bool,
    /// P1-6：外部停机信号（与 `BotEngine::set_stop_flag` 同款句柄）：
    /// 置位后 `recognize` 里的 Unlimited-OCR 调用走可中断路径，
    /// 停机到达即放弃本帧，不等 VLM 超时；未设置时走原同步调用。
    stop_flag: Option<Arc<AtomicBool>>,
}

/// 长行重读：同一 rec 模型、同一 EP 的独立会话，只给被 base rec 压扁的
/// 长行做第二遍识别（见 [`Vision::recognize`]）。
struct RereadRec {
    session: Session,
    dict: Vec<String>,
}

impl RereadRec {
    /// 用更大的 rec 宽度重认一行（`b` 为原图像素坐标的词框）。
    /// 返回 `(文本, 置信度)`；行太窄或推理失败时返回 `Err`。
    fn recognize_line(
        &mut self,
        img: &Bgra<'_>,
        b: &DetBox,
    ) -> Result<(String, f32), Box<dyn Error>> {
        let (chw, rw) = rec_preprocess(img, b, 48, REREAD_MAX_W);
        if rw < 4 {
            return Err("重读行太窄".into());
        }
        let bw = rw.div_ceil(16) * 16;
        let mut data = vec![0f32; 3 * 48 * bw as usize];
        for c in 0..3 {
            for y in 0..48usize {
                let src_off = (c * 48 + y) * rw as usize;
                let dst_off = (c * 48 + y) * bw as usize;
                data[dst_off..dst_off + rw as usize]
                    .copy_from_slice(&chw[src_off..src_off + rw as usize]);
            }
        }
        let input = Tensor::<f32>::from_array(([1usize, 3usize, 48usize, bw as usize], data))?;
        let outputs = self.session.run(ort::inputs![input])?;
        if outputs.len() == 0 {
            return Err("rec 会话未返回任何输出".into());
        }
        let (shape, logits) = outputs[0].try_extract_tensor::<f32>()?;
        let dims: Vec<usize> = shape.iter().map(|d| *d as usize).collect();
        if dims.len() < 3 {
            return Err("rec 输出维度异常".into());
        }
        let (d1, d2) = (dims[dims.len() - 2], dims[dims.len() - 1]);
        let (steps, classes, t_major) = rec_layout(d1, d2, self.dict.len());
        Ok(ctc_decode(logits, steps, classes, &self.dict, t_major))
    }
}

/// 与 vision-svc `infer::rec_layout` 同规则：类别维 = 与词典规模接近的那一维。
/// PP-OCRv6 实测是 `[1, C, T]`，`[1, T, C]` 的导出也要兼容。
fn rec_layout(d1: usize, d2: usize, dict_n: usize) -> (usize, usize, bool) {
    let near = |d: usize| d >= dict_n.saturating_sub(4) && d <= dict_n + 8;
    if near(d2) {
        (d1, d2, true)
    } else if near(d1) {
        (d2, d1, false)
    } else {
        (d1, d2, true)
    }
}

/// 建长行重读的 rec 会话（与 vision-svc `commit_session` 同口径：
/// DML 建不出时回落 CPU）。任一步失败返回 `Err`，调用方降级为无重读。
fn build_reread_session(ep: Ep, threads: usize, path: &str) -> Result<Session, Box<dyn Error>> {
    let attempt = |ep: Ep| -> Result<Session, Box<dyn Error>> {
        let mut b = Session::builder(vision_svc::infer::env()?)?.with_intra_threads(threads)?;
        // 与 vision-svc `builder` 同口径加 `error_on_failure()`：ort 默认
        // 静默吞掉 EP 注册失败，不加它时下面的回落分支是死代码。
        if ep == Ep::Dml {
            b = b.with_execution_providers([ort::ep::DirectML::default()
                .build()
                .error_on_failure()])?;
        }
        if ep == Ep::Cuda {
            b =
                b.with_execution_providers([ort::ep::CUDA::default().build().error_on_failure()])?;
        }
        Ok(b.commit_from_file(path)?)
    };
    match attempt(ep) {
        Ok(s) => Ok(s),
        Err(e) if ep == Ep::Dml || ep == Ep::Cuda => {
            let name = if ep == Ep::Dml { "DirectML" } else { "CUDA" };
            eprintln!("[v2-vision] {name} 重读会话初始化失败（{e}），回落 CPU");
            attempt(Ep::Cpu)
        }
        Err(e) => Err(e),
    }
}

/// OCR 模型加载（int8 优先降级阶梯，与 C# `RapidV6OcrBackend` 同款）：
/// `(int8 det, int8 rec)` → `(fp32 det, int8 rec)` → `(fp32 det, fp32 rec)`，
/// 逐级尝试，全败才降级为无 OCR。C# 注：rec int8 是动态量化、精度无损，
/// 优先启用；det int8 是静态量化、对 DBNet 概率图敏感（实测大面积漏检），
/// 只在文件存在时试一级，失败即下一级。
/// 返回 `(引擎, 是否用了 int8)`；fp32 文件缺失时直接返回 `(None, false)`。
fn load_ocr_with_int8_ladder(
    paths: &ModelPaths,
    dir: &Path,
    det_limit: u32,
    threads: usize,
    ep: Ep,
    prefer_int8: bool,
    tier: OcrModelTier,
) -> (Option<OcrEngine>, bool) {
    if !Path::new(&paths.det).exists() || !Path::new(&paths.rec).exists() {
        return (None, false);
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
    for (det, rec, int8, grade) in attempts {
        let p = ModelPaths {
            det: det.clone(),
            rec: rec.clone(),
            dict: paths.dict.clone(),
            yolo: None,
            classes: None,
        };
        match OcrEngine::new(&p, det_limit, threads, ep) {
            Ok(engine) => {
                if int8 {
                    eprintln!("[v2-vision] OCR 已加载（{grade} int8 量化模型）");
                }
                return (Some(engine), int8);
            }
            Err(e) => {
                last_err = e.to_string();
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
    eprintln!("[v2-vision] OCR 全部模型组合均加载失败（{last_err}），OCR 降级为不可用");
    (None, false)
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
        let dir = dir.as_ref().to_path_buf();
        let mut paths = ModelPaths::from_dir(dir.to_str().ok_or("模型目录路径不是合法 UTF-8")?);
        // P2-3：档位 Tiny 且 `v6_tiny/` 三件套齐全时用 tiny 模型，否则回退 Small
        //（与 C# `OcrModelPaths.Resolve` 同款：`TinyAvailable` 才走 tiny；
        // 缺失只打日志，不启动失败；int8 阶梯只对 Small 生效）。
        let mut ocr_tier = options.tier;
        if ocr_tier == OcrModelTier::Tiny {
            let det = dir.join("v6_tiny").join("PP-OCRv6_det_tiny.onnx");
            let rec = dir.join("v6_tiny").join("PP-OCRv6_rec_tiny.onnx");
            let dict = dir.join("v6_tiny").join("ppocrv6_tiny_dict.txt");
            if det.exists() && rec.exists() && dict.exists() {
                paths.det = det.to_string_lossy().into_owned();
                paths.rec = rec.to_string_lossy().into_owned();
                paths.dict = dict.to_string_lossy().into_owned();
            } else {
                eprintln!("[v2-vision] Tiny 模型不完整，回退 PP-OCRv6 Small");
                ocr_tier = OcrModelTier::Small;
            }
        }
        let classes = paths
            .classes
            .as_deref()
            .and_then(|p| load_class_names(Path::new(p)).ok())
            .filter(|c| c.len() == YOLO_CLASSES.len())
            .unwrap_or_else(|| YOLO_CLASSES.iter().map(|s| (*s).to_string()).collect());
        let det_limit = if options.det_limit == 0 {
            OCR_DEFAULT_DET_LIMIT
        } else {
            options.det_limit
        };
        // YOLO 与 OCR 共用同一线程数（核数/2 夹 2~8）：旧版 OCR 硬编码 8，
        // 核少的机器上超配反拖慢（4 核共享 VM 实测：8 线程 OCR 中位 7.0s，
        // 2 线程 2.5s；见 examples/ocr_timing.rs）。注意微软预编译 ORT
        // 用 OpenMP 时 `with_intra_threads` 可能不起作用（见 ort 文档），
        // 线程数只是尽力而为，Windows 上的主杠杆仍是 EP（DML）。
        let threads = inference_threads();
        let yolo = match &paths.yolo {
            Some(model) => match YoloEngine::new(model, paths.classes.as_deref(), threads, ep) {
                Ok(engine) => Some(engine),
                Err(e) => {
                    eprintln!("[v2-vision] YOLO 模型加载失败（{e}），YOLO 降级为不可用");
                    None
                }
            },
            None => None,
        };
        let (ocr, ocr_int8) = load_ocr_with_int8_ladder(
            &paths,
            &dir,
            det_limit,
            threads,
            ep,
            options.prefer_int8,
            ocr_tier,
        );
        let reread = if options.line_reread {
            open_reread_session(ep, &paths.rec, &paths.dict)
        } else {
            None
        };
        let reread_models = (!options.line_reread).then_some((paths.rec, paths.dict));
        // 启动时一次诊断（只打一行，供真机核对实际生效的后端），见
        // [`Vision::ep_diagnostic`]：实际生效的后端取自各引擎建会话的
        // 真实结果（`commit_session` 回落即记 Cpu），DML/CUDA“可用”取自
        // 注册探针（`ep_registration_available`，缓存一次），不再用
        // `ort::ep::DirectML::is_available()`——它只查 ORT 编译进来的 EP
        // 名单（`GetAvailableProviders`），真机上曾报 `DirectML 可用=false`
        // 而同一份 dll 建出的 DML 会话实测更快（复验报告 §4）。同一份
        // 字符串由 bot_host 经 `push_log` 再写进文件日志与 UI 日志页。
        // G34：OCR 引擎选择——ORT PP-OCRv6 会话永远先建好（回退底座；
        // UnlimitedOcr 每帧失败也要有它接手）。静态选择见
        // `resolve_static_ocr_backend`；UnlimitedOcr 再做构造期探活。
        let requested_ocr_engine = options.ocr_engine.effective();
        let (mut running_engine, static_note) = resolve_static_ocr_backend(options.ocr_engine);
        let mut fallback_note: Option<String> = static_note.map(str::to_string);
        let mut unlimited = None;
        if running_engine == OcrEngineKind::UnlimitedOcr {
            let client = UnlimitedOcrClient::from_config(&options.unlimited_ocr);
            match client.probe() {
                Ok(()) => unlimited = Some(client),
                Err(e) => {
                    running_engine = OcrEngineKind::RapidV6;
                    fallback_note = Some(format!(
                        "Unlimited-OCR 服务不可达（{e}），回退 PP-OCRv6 Small（RapidV6）"
                    ));
                }
            }
        }
        let mut simd = None;
        if requested_ocr_engine == OcrEngineKind::SimdPaddle {
            if let Some(worker) = &options.simd_paddle_worker {
                match SimdPaddle::start(worker, &dir, ocr_tier, options.det_limit) {
                    Ok(client) => {
                        simd = Some(client);
                        running_engine = OcrEngineKind::SimdPaddle;
                        fallback_note = None;
                    }
                    Err(e) => fallback_note = Some(format!("SimdPaddle 启动失败（{e}），回退 RapidV6")),
                }
            }
        }
        if yolo.is_none() && ocr.is_none() && simd.is_none() && unlimited.is_none() {
            return Err(
                "YOLO 与 OCR 模型均未加载（模型文件缺失或损坏，或 ONNX Runtime 不可用）".into(),
            );
        }
        let yolo_ep = yolo.as_ref().map(|e| e.effective_ep);
        let rapid_ocr_ep = ocr.as_ref().map(|e| e.effective_ep);
        let ocr_ep = if simd.is_some() { Some(Ep::Cpu) } else { rapid_ocr_ep };
        let rapid_ocr_int8 = ocr_int8;
        let ocr_int8 = simd.is_none() && rapid_ocr_int8;
        let diagnostic = ep_diagnostic_line(ep, yolo_ep, ocr_ep, det_limit, threads, ocr_int8);
        eprintln!("{diagnostic}");
        let vision = Self {
            yolo,
            ocr,
            ocr_int8,
            requested_ep: ep,
            yolo_ep,
            ocr_ep,
            det_limit,
            threads,
            reread,
            reread_models,
            line_reread: options.line_reread,
            max_lines: options.max_lines,
            classes,
            models_dir: dir,
            requested_ocr_engine,
            ocr_engine: running_engine,
            ocr_tier,
            ocr_fallback_note: fallback_note,
            unlimited,
            simd,
            rapid_ocr_ep,
            rapid_ocr_int8,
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
    pub fn ep_diagnostic(&self) -> String {
        ep_diagnostic_line(
            self.requested_ep,
            self.yolo_ep,
            self.ocr_ep,
            self.det_limit,
            self.threads,
            self.ocr_int8,
        )
    }

    /// G34：OCR 引擎诊断行（与 [`Vision::from_models_dir`] 里打到 stdout
    /// 的是同一份字符串，单源头；bot_host 在装配成功后调它并 `push_log`，
    /// 与 `ep_diagnostic` 同款进文件日志与 UI 日志页）。
    #[must_use]
    pub fn ocr_engine_line(&self) -> String {
        format!(
            "[v2-vision] OCR 引擎：请求 {}，实际 {}，回退：{}",
            ocr_engine_name(self.requested_ocr_engine),
            ocr_engine_name(self.ocr_engine),
            self.ocr_fallback_note.as_deref().unwrap_or("无")
        )
    }

    /// G34：实际跑 OCR 的引擎（回退后与请求可能不同）。
    #[must_use]
    pub const fn ocr_engine(&self) -> OcrEngineKind {
        self.ocr_engine
    }

    /// 实际生效的 PP-OCRv6 模型档位（Tiny 缺失时会回退为 Small）。
    #[must_use]
    pub const fn ocr_tier(&self) -> OcrModelTier {
        self.ocr_tier
    }

    /// P1-6：装入外部停机信号（与 `BotEngine::set_stop_flag` 同款句柄，
    /// 调用方应在 `from_models_dir` 之后、挂机开始之前调一次，把宿主的
    /// 同一个 `Arc<AtomicBool>` 传进来）。置位后 `recognize` 里的
    /// Unlimited-OCR 调用走可中断路径，停机到达即放弃本帧。
    pub fn set_stop_flag(&mut self, flag: Arc<AtomicBool>) {
        self.stop_flag = Some(flag);
    }

    /// G34：回退说明（`None` = 无回退）。
    #[must_use]
    pub fn ocr_fallback_note(&self) -> Option<&str> {
        self.ocr_fallback_note.as_deref()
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
        let Some(yolo) = self.yolo.as_mut() else {
            return Err("YOLO 模型未加载（models/yolo/yolo26n.onnx 缺失）".into());
        };
        yolo.detect(img, score_thresh, iou_thresh)
    }

    /// 全帧 OCR，返回归一化坐标的词块（与 C# `OcrWord` 同语义）。
    ///
    /// 另含碎词行重读（与 C# `OcrTuning.LineReread` 同规则，默认关闭）：
    /// base 引擎把每行 rec 输入宽压到 320，宽高比大的行会被压扁丢细笔画
    ///（实测 `对阵AI` 读成 `对阵A`，宽 1024 重认即恢复）。只对碎词行
    ///（行内平均规范化词长 ≤ 1 且词数 ≥ 2）整行裁切重认，单帧最多
    /// `max_lines` 行；只在规范化文本变长时替换原文（只做加法），
    /// 重读会话不可用时直接返回 base 结果。
    ///
    /// P1-6：Unlimited-OCR 单帧可能阻塞到超时；装了停机信号（见
    /// [`Self::set_stop_flag`]）时走可中断调用，停机到达即放弃本帧并
    /// 直接返回 `Err`（不回退 ORT——停机优先）；未装信号时走原同步调用。
    pub fn recognize(&mut self, img: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn Error>> {
        if let Some(simd) = self.simd.as_ref() {
            match simd.recognize(img, self.stop_flag.as_deref()) {
                Ok(mut words) => {
                    self.reread_long_lines(img, &mut words);
                    return Ok(words);
                }
                Err(SimdError::Stopped) => {
                    self.simd = None; // Kill any inflight request; stop takes precedence over fallback.
                    return Err("SimdPaddle OCR 识别被停机信号中断".into());
                }
                Err(e) => {
                    self.simd = None;
                    self.ocr_engine = OcrEngineKind::RapidV6;
                    self.ocr_ep = self.rapid_ocr_ep;
                    self.ocr_int8 = self.rapid_ocr_int8;
                    self.ocr_fallback_note = Some(format!("SimdPaddle 运行失败（{e}），回退 RapidV6"));
                    eprintln!("{}", self.ocr_engine_line());
                }
            }
        }
        // G34-③：UnlimitedOcr 探活成功时先走 VLM；本帧失败（服务抖动、
        // 超时）只回退本帧到 ORT，不永久丢弃客户端（下帧再试）。
        if let Some(client) = self.unlimited.as_ref() {
            let result = match self.stop_flag.as_ref() {
                Some(flag) => client.recognize_stop_aware(img, flag),
                None => client.recognize(img),
            };
            match result {
                Ok(mut words) => {
                    self.reread_long_lines(img, &mut words);
                    return Ok(words);
                }
                Err(UnlimitedOcrError::Stopped) => {
                    return Err("Unlimited-OCR 识别被停机信号中断".into());
                }
                Err(e) => {
                    eprintln!("[v2-vision] Unlimited-OCR 本帧识别失败（{e}），回退 PP-OCRv6 Small");
                }
            }
        }
        let Some(ocr) = self.ocr.as_mut() else {
            return Err("OCR 模型未加载（models/v6/*.onnx 缺失）".into());
        };
        let mut words = ocr.recognize(img)?;
        self.reread_long_lines(img, &mut words);
        Ok(words)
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
        if self.reread.is_none() {
            let (rec, dict) = self.reread_models.take()?;
            self.reread = open_reread_session(self.requested_ep, &rec, &dict);
        }
        let mut merged = words.to_vec();
        self.reread_lines(img, &mut merged, ranges).then_some(merged)
    }

    fn reread_long_lines(&mut self, img: &Bgra<'_>, words: &mut Vec<Word>) {
        if self.line_reread {
            let ranges = fragment_lines(words, self.max_lines);
            self.reread_lines(img, words, ranges);
        }
    }

    fn reread_lines(
        &mut self, img: &Bgra<'_>, words: &mut Vec<Word>,
        ranges: Vec<std::ops::Range<usize>>,
    ) -> bool {
        let Some(rr) = self.reread.as_mut() else {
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
            let b = DetBox {
                x0: (x0 - pad).max(0.0) * img.w as f32,
                y0: (y0 - pad).max(0.0) * img.h as f32,
                x1: (x1 + pad).min(1.0) * img.w as f32,
                y1: (y1 + pad).min(1.0) * img.h as f32,
            };
            // 单行重读失败绝不能影响整帧结果：保留原碎片继续。
            let Ok((text, score)) = rr.recognize_line(img, &b) else {
                continue;
            };
            // 只接受「读出了更多字」的重读：规范化文本变长才是碎词合并的证据。
            if text.trim().is_empty() || norm_text_len(&text) <= old_len {
                continue;
            }
            let merged = Word {
                text,
                x: b.x0 / img.w as f32,
                y: b.y0 / img.h as f32,
                w: (b.x1 - b.x0) / img.w as f32,
                h: (b.y1 - b.y0) / img.h as f32,
                score,
            };
            words.splice(range, [merged]);
            changed = true;
        }
        changed
    }
}

fn open_reread_session(ep: Ep, rec: &str, dict: &str) -> Option<RereadRec> {
    let opened = load_dict(dict).map_err(Box::<dyn Error>::from).and_then(|dict| {
        build_reread_session(ep, 2, rec).map(|session| RereadRec { session, dict })
    });
    match opened {
        Ok(rr) => Some(rr),
        Err(e) => {
            eprintln!("[v2-vision] 长行重读会话建不出（{e}），重读关闭");
            None
        }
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
/// 行聚类复用 `OcrEngine::recognize` 的分档规则（中心 y 容差 0.6 倍行高）。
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

/// YOLO 与 OCR 共用的推理线程数：物理核数/2，夹到 2~8（核少的机器不超配）。
fn inference_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(YOLO_CLASSES.len(), 9);
        assert_eq!(YOLO_CLASSES[0], "player_card");
        assert_eq!(YOLO_CLASSES[4], "main_menu");
        assert_eq!(YOLO_CLASSES[8], "sort_arrow_down");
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
        // P2-3：默认档位 Small（与 C# v1.2.9 默认一致），不改默认引擎。
        assert_eq!(VisionOptions::default().tier, OcrModelTier::Small);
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
    fn resolve_static_ocr_backend_falls_back_without_native_runtime() {
        // RapidV6 直跑；SimdPaddle/Sidecar 诚实回退 + note；UnlimitedOcr
        // 待探活（本函数不管动态结果）；Windows/未知值先归一。
        assert_eq!(
            resolve_static_ocr_backend(OcrEngineKind::RapidV6),
            (OcrEngineKind::RapidV6, None)
        );
        let (engine, note) = resolve_static_ocr_backend(OcrEngineKind::SimdPaddle);
        assert_eq!(engine, OcrEngineKind::RapidV6);
        assert!(note.expect("SimdPaddle 应有回退说明").contains("回退"));
        let (engine, note) = resolve_static_ocr_backend(OcrEngineKind::Sidecar);
        assert_eq!(engine, OcrEngineKind::RapidV6);
        assert!(note.expect("Sidecar 应有回退说明").contains("回退"));
        assert_eq!(
            resolve_static_ocr_backend(OcrEngineKind::UnlimitedOcr),
            (OcrEngineKind::UnlimitedOcr, None)
        );
        let (engine, _) = resolve_static_ocr_backend(OcrEngineKind::Windows);
        assert_eq!(engine, OcrEngineKind::RapidV6);
        let (engine, _) = resolve_static_ocr_backend(OcrEngineKind::Unknown(99));
        assert_eq!(engine, OcrEngineKind::RapidV6);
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
