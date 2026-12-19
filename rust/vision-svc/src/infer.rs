//! ONNX 推理：PP-OCR（det + rec）与 YOLO26n 检测，全部走 ort（ONNX Runtime C API）。
//!
//! 线程模型：引擎只在捕获线程之外的单线程里跑（主循环收到 ocr/detect 才调用），
//! 避免多线程同时进同一个 Session（ORT 的 Session 本身可并发，但这边没必要）。

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use ort::session::RunOptions;

// One timer per session. Each run owns its cancellation token, so a late
// timeout cannot terminate a subsequent frame.
struct RunTimer(mpsc::SyncSender<Option<(Instant, Arc<RunOptions>)>>);

impl RunTimer {
    fn new() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Option<(Instant, Arc<RunOptions>)>>(2);
        std::thread::Builder::new().name("yolo-deadline".into()).spawn(move || {
            let mut active: Option<(Instant, Arc<RunOptions>)> = None;
            loop {
                active = match active.take() {
                    None => match rx.recv() {
                        Ok(next) => next,
                        Err(_) => break,
                    },
                    Some((deadline, token)) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        Ok(next) => next,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let _ = token.terminate();
                            None
                        }
                    },
                };
            }
        })?;
        Ok(Self(tx))
    }
}

use ort::session::Session;
use ort::value::{Tensor, TensorRef};

use crate::ocr::{ctc_decode, db_postprocess, det_preprocess, load_dict, rec_preprocess, DetBox, Word};
use crate::preproc::{Bgra, YoloPreprocess};

/// 一个检测框（坐标归一化到 0..1，与 C# YoloDetection 同语义）。
#[derive(Debug, Clone)]
pub struct Detect {
    pub c: i32,
    pub s: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Typed timeout error returned when a single YOLO run exceeds its deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YoloTimeoutError {
    pub elapsed_ms: u128,
    pub reducing_threads: bool,
}

impl std::fmt::Display for YoloTimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let next = if self.reducing_threads { "下次改用 CPU 双线程" } else { "等待新帧" };
        write!(f, "YOLO 超时 {}ms，已丢弃本帧，{next}", self.elapsed_ms)
    }
}

impl std::error::Error for YoloTimeoutError {}

/// YOLO26n 目标检测（end-to-end NMS-free 与常规预测头两种输出都吃）。
pub struct YoloEngine {
    session: Session,
    timer: RunTimer,
    timeout: Duration,
    cpu_fallback: Option<String>,
    reduce_threads: bool,
    /// 建会话实际生效的后端（请求 DML/CUDA 但注册失败回落时为 `Ep::Cpu`，
    /// 见 [`commit_session`]；诊断行用它，不用 `is_available()` 猜）。
    pub effective_ep: Ep,
    pub adapter_name: Option<String>,
    pub fallback_reason: Option<String>,
    #[allow(dead_code)]
    pub classes: Vec<String>,
    input_w: u32,
    input_h: u32,
    preprocess: YoloPreprocess,
    chw: Vec<f32>,
    pub last_ms: f64,
    /// 三阶段耗时（毫秒）：预处理 / 推理 / 后处理（解析 + NMS）
    pub last_prep_ms: f64,
    pub last_infer_ms: f64,
    pub last_post_ms: f64,
    collect_output_diagnostics: bool,
    pub last_dims: Vec<usize>,
    pub last_max_score: f32,
}

impl YoloEngine {
    pub fn new(model: &str, classes_txt: Option<&str>, threads: usize, ep: Ep) -> Result<YoloEngine, Box<dyn std::error::Error>> {
        Self::new_on_adapter(model, classes_txt, threads, ep, None)
    }

    pub fn new_on_adapter(model: &str, classes_txt: Option<&str>, threads: usize, ep: Ep, device: Option<i32>) -> Result<Self, Box<dyn std::error::Error>> {
        let (session, effective_ep, fallback_reason) = open_session(ep, threads, std::path::Path::new(model), device, false)?;
        let adapter_name = (effective_ep == Ep::Dml).then(|| device.and_then(|id| dml_adapters().into_iter().find(|a| a.index == id)).map(|a| a.name)).flatten();
        let classes = match classes_txt.and_then(|p| std::fs::read_to_string(p).ok()) {
            Some(t) => t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
            None => Vec::new(),
        };
        let (input_w, input_h) = resolve_input_size(&session);
        Ok(YoloEngine {
            session,
            timer: RunTimer::new()?,
            timeout: Duration::from_secs(2),
            cpu_fallback: (effective_ep == Ep::Cpu && threads > 2).then(|| model.to_owned()),
            reduce_threads: false,
            effective_ep,
            adapter_name,
            fallback_reason,
            classes,
            input_w,
            input_h,
            preprocess: YoloPreprocess::default(),
            chw: Vec::new(),
            last_ms: 0.0,
            last_prep_ms: 0.0,
            last_infer_ms: 0.0,
            last_post_ms: 0.0,
            collect_output_diagnostics: true,
            last_dims: Vec::new(),
            last_max_score: 0.0,
        })
    }

    /// The V2 hot path reads timing and detections, not sidecar tensor diagnostics.
    pub fn without_output_diagnostics(mut self) -> Self {
        self.collect_output_diagnostics = false;
        self
    }

pub fn detect(&mut self, img: &Bgra<'_>, score_thresh: f32, iou_thresh: f32) -> Result<Vec<Detect>, Box<dyn std::error::Error>> {
        if self.reduce_threads {
            if let Some(model) = &self.cpu_fallback {
                self.session = commit_session(Ep::Cpu, 2, model)?.0;
                self.cpu_fallback = None;
            }
            self.reduce_threads = false;
        }
        let t0 = Instant::now();
        let (iw, ih) = (self.input_w, self.input_h);
        let t_prep = Instant::now();
        let mut chw = std::mem::take(&mut self.chw);
        let (scale, ox, oy, nw, nh) = self.preprocess.run(img, iw, ih, 114, &mut chw);
        self.last_prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;

        let t_infer = Instant::now();
        // 借用张量输入：chw 就地复用，不再把 4.9MB Vec 交给 ORT 所有权
        let input = TensorRef::<f32>::from_array_view(
            ([1usize, 3, ih as usize, iw as usize], &chw[..]),
        )?;
        let token = Arc::new(RunOptions::new()?);
        let deadline = t_infer + self.timeout;
        self.timer.0.send(Some((deadline, token.clone()))).map_err(|_| "YOLO 计时线程已退出")?;
        let result = self.session.run_with_options(ort::inputs![input], &token);
        let expired = Instant::now() >= deadline;
        self.timer.0.send(None).map_err(|_| "YOLO 计时线程已退出")?;
        if expired {
            drop(result);
            self.chw = chw;
            self.reduce_threads = self.cpu_fallback.is_some();
            return Err(Box::new(YoloTimeoutError {
                elapsed_ms: t_infer.elapsed().as_millis(),
                reducing_threads: self.reduce_threads,
            }));
        }
        let outputs = result?;
        if outputs.len() == 0 {
            return Err("YOLO 会话未返回任何输出".into());
        }
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        // The decoder only accepts rank 3; all other ranks still produce zero detections.
        let dims: [usize; 3];
        let decoder_dims: &[usize] = match &shape[..] {
            [a, b, c] => {
                dims = [*a as usize, *b as usize, *c as usize];
                &dims
            }
            _ => &[],
        };
        self.last_infer_ms = t_infer.elapsed().as_secs_f64() * 1000.0;
        let t_post = Instant::now();

        if self.collect_output_diagnostics {
            self.last_dims.clear();
            self.last_dims.extend(shape.iter().map(|d| *d as usize));
            self.last_max_score = data.iter().copied().filter(|v| v.is_finite()).fold(f32::NEG_INFINITY, f32::max);
        }
        // 两种布局：[1, N, 4+nc] / [1, 4+nc, N] / 端到端 [1, N, 6]
        let dets = decode_yolo_head(
            decoder_dims,
            data,
            score_thresh,
            iou_thresh,
            scale,
            ox,
            oy,
            iw,
            ih,
            img,
            self.classes.len(),
        );
        let _ = (nw, nh);
        self.chw = chw;
        self.last_post_ms = t_post.elapsed().as_secs_f64() * 1000.0;
        self.last_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(dets)
    }
}

/// 与 C# `YoloDetector.ParseOutput` 逐条对齐：
/// - batch 维必须恰为 1（`d0 != 1` 零检出），维度不是 3 也零检出；
/// - 端到端 `[1, N, 6]` / `[1, 6, N]`：`rows_first = d1 == 6 && d2 >= d1`
///  （`[1, 6, 6]` 按此规则走 `[1, 6, N]`，不是 `[1, N, 6]`）；
/// - 常规预测头：类别数按 `classes.txt` 长度钳制（`min(num_classes, attrs - 4)`），
///   `num_classes == 0`（缺失 `classes.txt`）时零检出；
/// - 数据不足一行时直接零检出，不越界读。
#[allow(clippy::too_many_arguments)]
fn decode_yolo_head(
    dims: &[usize],
    data: &[f32],
    score_thresh: f32,
    iou_thresh: f32,
    scale: f32,
    ox: u32,
    oy: u32,
    _iw: u32,
    _ih: u32,
    img: &Bgra<'_>,
    num_classes: usize,
) -> Vec<Detect> {
    let mut dets = Vec::new();
    if dims.len() != 3 || dims[0] != 1 || data.is_empty() {
        return dets;
    }
    let (d1, d2) = (dims[1], dims[2]);
    if d1 == 6 || d2 == 6 {
        let rows_first = d1 == 6 && d2 >= d1;
        let n = if rows_first { d2 } else { d1 };
        if data.len() < n * 6 {
            return dets;
        }
        for i in 0..n {
            let (x0, y0, x1, y1, s, cls) = if rows_first {
                (
                    data[i],
                    data[d2 + i],
                    data[2 * d2 + i],
                    data[3 * d2 + i],
                    data[4 * d2 + i],
                    data[5 * d2 + i] as i32,
                )
            } else {
                let base = i * 6;
                (
                    data[base],
                    data[base + 1],
                    data[base + 2],
                    data[base + 3],
                    data[base + 4],
                    data[base + 5] as i32,
                )
            };
            if !(s >= score_thresh) {
                continue;
            }
            dets.push(map_box_xyxy(
                x0, y0, x1, y1, s, cls, scale, ox, oy,
            ));
        }
    } else {
        // 常规预测头：默认 [1, 4+nc, N]；若 d2 <= 512 && d1 > d2 则是转置 [1, N, 4+nc]
        let (rows, cols, transposed) = if d2 <= 512 && d1 > d2 { (d2, d1, true) } else { (d1, d2, false) };
        if data.len() < rows * cols {
            return dets;
        }
        let at = |r: usize, c: usize| -> f32 {
            if transposed { data[c * rows + r] } else { data[r * cols + c] }
        };
        let nc = rows.saturating_sub(4).min(num_classes);
        // Most grid cells are background. Check contiguous class planes in
        // groups before decoding coordinates. Preserve ties and candidate order.
        let mut c = 0;
        while c < cols {
            if !transposed && score_thresh > 0.0 && c % 16 == 0 && cols - c >= 16
                && (0..nc).all(|k| {
                    let base = (4 + k) * cols + c;
                    !data[base..base + 16].iter().fold(false, |hit, &s| hit | (s >= score_thresh))
                })
            {
                c += 16;
                continue;
            }
            let current = c;
            c += 1;
            let c = current;
            let mut best = 0usize;
            let mut best_s = 0f32;
            for k in 0..nc {
                let s = at(4 + k, c);
                if s > best_s { best_s = s; best = k; }
            }
            if !(best_s >= score_thresh) {
                continue;
            }
            dets.push(map_box(at(0, c), at(1, c), at(2, c), at(3, c), best_s, best as i32, scale, ox, oy));
        }
    }
    // C# 的 NMS 使用原帧坐标（允许框延伸到帧外），最后才归一化并钳制。
    nms(dets, iou_thresh)
        .into_iter()
        .map(|d| Detect {
            x: (d.x / img.w as f32).clamp(0.0, 1.0),
            y: (d.y / img.h as f32).clamp(0.0, 1.0),
            w: (d.w / img.w as f32).clamp(0.0, 1.0),
            h: (d.h / img.h as f32).clamp(0.0, 1.0),
            ..d
        })
        .collect()
}

/// 从已建好的会话读输入张量形状（NCHW：`dims[2]=H dims[3]=W`），动态维或
/// 读不到时回退 640（与 C# `YoloDetector.ResolveInputSize` 同款）。
fn resolve_input_size(session: &Session) -> (u32, u32) {
    if let Some(input) = session.inputs().first() {
        if let ort::value::ValueType::Tensor { shape, .. } = input.dtype() {
            if shape.len() >= 4 && shape[2] > 0 && shape[3] > 0 {
                return (shape[3] as u32, shape[2] as u32);
            }
        }
    }
    (640, 640)
}

#[allow(clippy::too_many_arguments)]
fn map_box_xyxy(x0: f32, y0: f32, x1: f32, y1: f32, score: f32, cls: i32, scale: f32, ox: u32, oy: u32) -> Detect {
    let w = (x1 - x0).max(0.0);
    let h = (y1 - y0).max(0.0);
    map_box(x0 + w * 0.5, y0 + h * 0.5, w, h, score, cls, scale, ox, oy)
}

#[allow(clippy::too_many_arguments)]
fn map_box(cx: f32, cy: f32, w: f32, h: f32, score: f32, cls: i32, scale: f32, ox: u32, oy: u32) -> Detect {
    // 原帧像素坐标：保留帧外坐标供 NMS 使用。
    let x0 = (cx - w * 0.5 - ox as f32) / scale;
    let y0 = (cy - h * 0.5 - oy as f32) / scale;
    let x1 = (cx + w * 0.5 - ox as f32) / scale;
    let y1 = (cy + h * 0.5 - oy as f32) / scale;
    Detect {
        c: cls,
        s: score,
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

fn nms(mut dets: Vec<Detect>, iou_thresh: f32) -> Vec<Detect> {
    dets.sort_by(|a, b| b.s.total_cmp(&a.s));
    let mut out: Vec<Detect> = Vec::new();
    for d in dets {
        let mut keep = true;
        // 与 C# `YoloDetector.NonMaxSuppression` 一致：IoU 超阈值即压，不分
        // 类别——重叠的不同类框只留分数高的一个。
        for k in &out {
            let ix0 = k.x.max(d.x);
            let iy0 = k.y.max(d.y);
            let ix1 = (k.x + k.w).min(d.x + d.w);
            let iy1 = (k.y + k.h).min(d.y + d.h);
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let inter = (ix1 - ix0) * (iy1 - iy0);
            let uni = k.w * k.h + d.w * d.h - inter;
            if uni > 0.0 && inter / uni > iou_thresh {
                keep = false;
                break;
            }
        }
        if keep {
            out.push(d);
        }
    }
    out
}

/// 由 rec 输出最后两维判断 `(steps, classes, t_major)`：类别维 = 与词典规模接近的那一维。
/// PP-OCR rec 类别数 = 词典 + blank（不同导出可能是 dict+1 或 dict+2），旧实现要求
/// 精确等于 dict+2，一旦不符就按 [1,T,C] 解读；而 PP-OCRv6 实测是 [1,C,T]——
/// 维度顺序读反会把整行解成乱码。这里按「哪一维接近词典大小」判断，兼容两种类别数。
fn rec_layout(d1: usize, d2: usize, dict_n: usize) -> (usize, usize, bool) {
    let near = |d: usize| d >= dict_n.saturating_sub(4) && d <= dict_n + 8;
    if near(d2) {
        (d1, d2, true) // [1, T, C]
    } else if near(d1) {
        (d2, d1, false) // [1, C, T]（PP-OCRv6 实测）
    } else {
        (d1, d2, true) // 兜底：沿用历史行为
    }
}

pub struct ModelPaths {
    pub det: String,
    pub rec: String,
    pub dict: String,
    pub yolo: Option<String>,
    pub classes: Option<String>,
}

impl ModelPaths {
    /// 从 models 目录推导：{dir}/v6/PP-OCRv6_det_small.onnx 等（与本仓库 models 布局一致）。
    pub fn from_dir(dir: &str) -> ModelPaths {
        let base = std::path::Path::new(dir);
        ModelPaths {
            det: base.join("v6").join("PP-OCRv6_det_small.onnx").to_string_lossy().into_owned(),
            rec: base.join("v6").join("PP-OCRv6_rec_small.onnx").to_string_lossy().into_owned(),
            dict: base.join("v6").join("ppocrv6_small_dict.txt").to_string_lossy().into_owned(),
            yolo: {
                let p = base.join("yolo").join("yolo26n.onnx");
                if p.exists() { Some(p.to_string_lossy().into_owned()) } else { None }
            },
            classes: {
                let p = base.join("yolo").join("classes.txt");
                if p.exists() { Some(p.to_string_lossy().into_owned()) } else { None }
            },
        }
    }
}

static ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
    std::sync::OnceLock::new();

/// ort 全进程只允许一个 Environment：OCR 与 YOLO 共用。
///
/// 初始化失败（如缺 `libonnxruntime.so` / `onnxruntime.dll`）返回 `Err`，不 panic：
/// 调用方（`YoloEngine::new` / `OcrEngine::new` / `build_reread_session`）按
/// “引擎不可用”降级或向上传错，宿主进程不因此崩溃。初始化结果只尝试一次
///（`OnceLock`：失败后每次调用都返回同一份错误，不重复加载动态库）。
pub fn env() -> Result<&'static ort::environment::Environment, Box<dyn std::error::Error>> {
    match ENV.get_or_init(|| {
        ort::init()
            .with_name("vision-svc")
            .build()
            .map_err(|e| e.to_string())
    }) {
        Ok(env) => Ok(env),
        Err(e) => Err(format!("初始化 ONNX Runtime 环境失败: {e}").into()),
    }
}

/// 推理后端：cpu / dml（DirectML，需带 DML 的 onnxruntime.dll）
/// / cuda（CUDA EP，需带 CUDA 的 onnxruntime + NVIDIA 驱动；不可用时回落 CPU）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ep {
    Cpu,
    Dml,
    Cuda,
}

impl Ep {
    pub fn from_name(s: &str) -> Ep {
        match s {
            // auto/gpu：先试 DirectML，初始化失败由 commit_session 回落 CPU
            "dml" | "directml" | "auto" | "gpu" => Ep::Dml,
            // 显式 cuda：有 CUDA EP 时用，无则由 commit_session 回落 CPU 并记日志（不静默）。
            "cuda" => Ep::Cuda,
            _ => Ep::Cpu,
        }
    }
    #[allow(dead_code)]
    pub fn name(&self) -> &'static str {
        match self {
            Ep::Cpu => "cpu",
            Ep::Dml => "dml",
            Ep::Cuda => "cuda",
        }
    }
}


#[derive(Clone, Debug, serde::Serialize)]
pub struct DmlAdapter {
    pub index: i32,
    pub name: String,
    pub kind: &'static str,
}

#[cfg(windows)]
pub fn dml_adapters() -> Vec<DmlAdapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let Ok(factory): windows::core::Result<IDXGIFactory1> = (unsafe { CreateDXGIFactory1() }) else { return Vec::new() };
    (0..32u32).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok().map(|a| (index, a)))
        .filter_map(|(index, a)| {
            let d = unsafe { a.GetDesc1() }.ok()?;
            let end = d.Description.iter().position(|x| *x == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..end]);
            let n = name.to_ascii_lowercase();
            let kind = if d.Flags & 2 != 0 { "software" }
                else if ["virtual", "gameviewer", "remote", "indirect", "mirror"].iter().any(|v| n.contains(v)) { "virtual" }
                else if d.DedicatedVideoMemory >= 1024 * 1024 * 1024 { "dedicated" }
                else { "shared" };
            Some(DmlAdapter { index: index as i32, name, kind })
        }).collect()
}

#[cfg(not(windows))]
pub fn dml_adapters() -> Vec<DmlAdapter> { Vec::new() }

fn io_stage(stage: &str, error: impl std::fmt::Display) -> Box<dyn std::error::Error> {
    format!("{stage}: {error}").into()
}

pub fn provider_builder(ep: Ep, threads: usize, device: Option<i32>, spin: bool)
    -> Result<ort::session::builder::SessionBuilder, Box<dyn std::error::Error>>
{
    let env = env().map_err(|e| io_stage("runtime", e))?;
    let b = Session::builder(env).map_err(|e| io_stage("session options", e))?
        .with_intra_threads(threads.max(1)).map_err(|e| io_stage("threads", e))?;
    let b = match ep {
        Ep::Cpu => b.with_intra_op_spinning(spin).map_err(|e| io_stage("CPU options", e))?,
        Ep::Dml => {
            let mut dml = ort::ep::DirectML::default();
            if let Some(device) = device { dml = dml.with_device_id(device); }
            b.with_parallel_execution(false).map_err(|e| io_stage("DML sequential", e))?
                .with_memory_pattern(false).map_err(|e| io_stage("DML memory", e))?
                .with_execution_providers([dml.build().error_on_failure()])
                .map_err(|e| io_stage("DML registration", e))?
        }
        Ep::Cuda => b.with_execution_providers([ort::ep::CUDA::default().build().error_on_failure()])
            .map_err(|e| io_stage("CUDA registration", e))?,
    };
    Ok(b)
}

// Retest registration on demand; never cache a transient adapter failure.
pub fn ep_registration_available(ep: Ep) -> bool {
    ep == Ep::Cpu || provider_builder(ep, 1, None, false).is_ok()
}

pub fn open_session_exact(ep: Ep, threads: usize, path: &std::path::Path, device: Option<i32>, spin: bool)
    -> Result<Session, Box<dyn std::error::Error>>
{
    provider_builder(ep, threads, device, spin)?.commit_from_file(path)
        .map_err(|e| io_stage("model session", e))
}

pub fn diagnostic_error(err: &dyn std::error::Error, paths: &[&std::path::Path]) -> String {
    let mut message = err.to_string();
    for p in paths {
        let full = p.to_string_lossy();
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        message = message.replace(full.as_ref(), name.as_ref());
        message = message.replace(&full.replace('\\', "/"), name.as_ref());
    }
    message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(480).collect()
}

fn open_session(ep: Ep, threads: usize, path: &std::path::Path, device: Option<i32>, spin: bool)
    -> Result<(Session, Ep, Option<String>), Box<dyn std::error::Error>>
{
    match open_session_exact(ep, threads, path, device, spin) {
        Ok(session) => Ok((session, ep, None)),
        Err(e) if ep != Ep::Cpu => {
            let reason = diagnostic_error(e.as_ref(), &[path]);
            Ok((open_session_exact(Ep::Cpu, threads, path, None, spin)?, Ep::Cpu, Some(reason)))
        }
        Err(e) => Err(e),
    }
}

fn commit_session(ep: Ep, threads: usize, path: &str) -> Result<(Session, Ep), Box<dyn std::error::Error>> {
    let (session, actual, reason) = open_session(ep, threads, std::path::Path::new(path), None, false)?;
    if let Some(reason) = reason { eprintln!("[vision] {} fallback to CPU: {}", ep.name(), reason); }
    Ok((session, actual))
}

pub struct OcrEngine {
    det: Session,
    rec: Session,
    /// 建会话实际生效的后端（det/rec 任一回落即记 `Ep::Cpu`，保守口径；
    /// rec 是热点，诊断行以它为准的近似就是整条 OCR 的实际后端）。
    pub effective_ep: Ep,
    dict: Vec<String>,
    det_limit: u32,
    pub last_det_ms: f64,
    pub last_rec_ms: f64,
    /// 三阶段耗时（毫秒）：预处理 / 推理 / 后处理，供 C# 做每帧耗时分解
    pub last_prep_ms: f64,
    pub last_infer_ms: f64,
    pub last_post_ms: f64,
    pub last_boxes: usize,
    pub last_classes: usize,
    pub last_dims: Vec<usize>,
}

impl OcrEngine {
    pub fn new(paths: &ModelPaths, det_limit: u32, threads: usize, ep: Ep) -> Result<OcrEngine, Box<dyn std::error::Error>> {
        let (det, det_ep) = commit_session(ep, threads, &paths.det)?;
        let (rec, rec_ep) = commit_session(ep, threads, &paths.rec)?;
        let effective_ep = if det_ep == rec_ep { det_ep } else { Ep::Cpu };
        let dict = load_dict(&paths.dict)?;
        Ok(OcrEngine {
            det,
            rec,
            effective_ep,
            dict,
            det_limit: det_limit.max(320),
            last_det_ms: 0.0,
            last_rec_ms: 0.0,
            last_prep_ms: 0.0,
            last_infer_ms: 0.0,
            last_post_ms: 0.0,
            last_boxes: 0,
            last_classes: 0,
            last_dims: Vec::new(),
        })
    }

    pub fn dict_len(&self) -> usize {
        self.dict.len()
    }

    /// 全帧/区域 OCR。返回归一化坐标的词块。
    pub fn recognize(&mut self, img: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn std::error::Error>> {
        // 三阶段累计（秒）：预处理 = det/rec 的前处理与分桶拷贝；推理 = ORT run + 取张量；
        // 后处理 = DB 后处理 + CTC 解码 + 行聚类排序。
        let mut prep_s = 0f64;
        let mut infer_s = 0f64;
        let mut post_s = 0f64;
        // ---- det ----
        let t_det = Instant::now();
        let t_prep = Instant::now();
        let (chw, iw, ih, rw, rh) = det_preprocess(img, self.det_limit);
        prep_s += t_prep.elapsed().as_secs_f64();
        let t_infer = Instant::now();
        let input = Tensor::<f32>::from_array(([1usize, 3, ih as usize, iw as usize], chw))?;
        let outputs = self.det.run(ort::inputs![input])?;
        if outputs.len() == 0 {
            return Err("det 会话未返回任何输出".into());
        }
        let (shape, prob) = outputs[0].try_extract_tensor::<f32>()?;
        let dims: Vec<usize> = shape.iter().map(|d| *d as usize).collect();
        infer_s += t_infer.elapsed().as_secs_f64();
        // det 输出不是 4 维张量时概率图尺寸未知：直接返回空结果，不用输入
        // 尺寸猜（猜错会在 db_postprocess 里越界）。
        if dims.len() < 4 {
            self.last_det_ms = t_det.elapsed().as_secs_f64() * 1000.0;
            self.last_boxes = 0;
            self.last_rec_ms = 0.0;
            self.last_prep_ms = prep_s * 1000.0;
            self.last_infer_ms = infer_s * 1000.0;
            self.last_post_ms = post_s * 1000.0;
            return Ok(Vec::new());
        }
        let (ph, pw) = (dims[dims.len() - 2], dims[dims.len() - 1]);

        // 坐标还原按实际缩放后的有效内容区 (rw, rh) 计算，不把右侧/底部 32 对齐补零区算进去
        let scale_x = (img.w as f32 / rw.max(1) as f32) * (iw.max(1) as f32 / pw.max(1) as f32);
        let scale_y = (img.h as f32 / rh.max(1) as f32) * (ih.max(1) as f32 / ph.max(1) as f32);
        let boxes: Vec<DetBox> = {
            let t_post = Instant::now();
            let b = db_postprocess(prob, pw, ph, scale_x, scale_y, 0.3, 3, 1.7);
            post_s += t_post.elapsed().as_secs_f64();
            b
        };
        self.last_det_ms = t_det.elapsed().as_secs_f64() * 1000.0;
        self.last_boxes = boxes.len();

        // ---- rec（按宽度分桶批量推理：PP-OCR rec 是热点，逐框跑会白等）----
        let t_rec = Instant::now();
        let mut words: Vec<(DetBox, Word)> = Vec::with_capacity(boxes.len());

        // 1) 每个框先算好目标宽度并按 16 对齐分桶
        struct Item {
            b: DetBox,
            chw: Vec<f32>,
            rw: u32,
            bucket: u32,
        }
        let mut items: Vec<Item> = Vec::with_capacity(boxes.len());
        for b in &boxes {
            let t = Instant::now();
            let (chw, rw) = rec_preprocess(img, b, 48, 960);
            prep_s += t.elapsed().as_secs_f64();
            if rw < 4 {
                continue;
            }
            let bucket = ((rw + 15) / 16) * 16;
            items.push(Item { b: *b, chw, rw, bucket });
        }
        items.sort_by_key(|i| i.bucket);

        let mut k = 0usize;
        while k < items.len() {
            let bucket = items[k].bucket;
            let mut end = k;
            while end < items.len() && items[end].bucket == bucket {
                end += 1;
            }
            // 同一桶内按 8 个一批
            let mut s = k;
            while s < end {
                let n = (end - s).min(8);
                let bw = bucket as usize;
                let t_pad = Instant::now();
                let mut data = vec![0f32; n * 3 * 48 * bw];
                for i in 0..n {
                    let it = &items[s + i];
                    let src = &it.chw;
                    let w = it.rw as usize;
                    for c in 0..3 {
                        for y in 0..48usize {
                            let src_off = (c * 48 + y) * w;
                            let dst_off = ((i * 3 + c) * 48 + y) * bw;
                            data[dst_off..dst_off + w].copy_from_slice(&src[src_off..src_off + w]);
                        }
                    }
                }
                prep_s += t_pad.elapsed().as_secs_f64();
                let t_run = Instant::now();
                let input = Tensor::<f32>::from_array(([n, 3usize, 48usize, bw], data))?;
                let outputs = match self.rec.run(ort::inputs![input]) {
                    Ok(o) => o,
                    Err(e) => {
                        eprintln!("[vision-svc] OCR rec batch failed (n={n}, bw={bw}): {e}");
                        s += n;
                        continue;
                    }
                };
                if outputs.len() == 0 {
                    s += n;
                    continue;
                }
                let (shape, logits) = match outputs[0].try_extract_tensor::<f32>() {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("[vision-svc] OCR rec extract tensor failed (n={n}, bw={bw}): {e}");
                        s += n;
                        continue;
                    }
                };
                let dims: Vec<usize> = shape.iter().map(|d| *d as usize).collect();
                infer_s += t_run.elapsed().as_secs_f64();
                if dims.len() < 3 {
                    s += n;
                    continue;
                }
                let (d1, d2) = (dims[dims.len() - 2], dims[dims.len() - 1]);
                let (steps, classes, t_major) = rec_layout(d1, d2, self.dict.len());
                self.last_classes = classes;
                self.last_dims = dims.clone();
                let per_sample = steps * classes;
                let t_decode = Instant::now();
                for i in 0..n {
                    let off = i * per_sample;
                    if off + per_sample > logits.len() {
                        continue;
                    }
                    let slice = &logits[off..off + per_sample];
                    let (text, score) = ctc_decode(slice, steps, classes, &self.dict, t_major);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let it = &items[s + i];
                    words.push((
                        it.b,
                        Word {
                            text,
                            x: it.b.x0 / img.w as f32,
                            y: it.b.y0 / img.h as f32,
                            w: it.b.w() / img.w as f32,
                            h: it.b.h() / img.h as f32,
                            score,
                        },
                    ));
                }
                post_s += t_decode.elapsed().as_secs_f64();
                s += n;
            }
            k = end;
        }

        self.last_rec_ms = t_rec.elapsed().as_secs_f64() * 1000.0;
        let t_sort = Instant::now();
        // 分桶批量推理会打乱顺序：按严格全序先按行聚类，再行内按 x 排序
        words.sort_by(|a, b| a.0.center().1.total_cmp(&b.0.center().1));
        let mut start = 0usize;
        while start < words.len() {
            let anchor_y = words[start].0.center().1;
            let mut band_h = words[start].0.h();
            let mut end = start + 1;
            while end < words.len() {
                let cy = words[end].0.center().1;
                let tol = band_h.max(words[end].0.h()) * 0.6;
                if (cy - anchor_y).abs() > tol {
                    break;
                }
                band_h = band_h.max(words[end].0.h());
                end += 1;
            }
            words[start..end].sort_by(|a, b| a.0.center().0.total_cmp(&b.0.center().0));
            start = end;
        }
        post_s += t_sort.elapsed().as_secs_f64();
        self.last_prep_ms = prep_s * 1000.0;
        self.last_infer_ms = infer_s * 1000.0;
        self.last_post_ms = post_s * 1000.0;
        Ok(words.into_iter().map(|(_, w)| w).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_yolo_head, ep_registration_available, rec_layout, Ep};
    use crate::preproc::Bgra;

    #[test]
    fn yolo_timeout_discards_output_and_recovers_on_new_frame() {
        use std::time::Duration;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let model = root.join("src/EfootballBot/models/yolo/yolo26n.onnx");
        let mut engine = super::YoloEngine::new(model.to_str().unwrap(), model.with_file_name("classes.txt").to_str(), 8, Ep::Cpu).unwrap();
        let frame = |file: &str| {
            let path = root.join("tests/EfootballBot.Tests/TestData/weekly").join(file);
            crate::imgio::load_png_bgra(path.to_str().unwrap()).unwrap()
        };
        let first = frame("weekly_event_home.png");
        let second = frame("../myleague_gp_reward_popup.png");
        let detect = |engine: &mut super::YoloEngine, (data, w, h): &(Vec<u8>, u32, u32)| {
            engine.detect(&Bgra { data, w: *w, h: *h, stride: *w * 4 }, 0.25, 0.45)
        };
        let baseline = detect(&mut engine, &second).unwrap();
        assert!(!baseline.is_empty());
        engine.timeout = Duration::ZERO;
        assert!(detect(&mut engine, &first).unwrap_err().to_string().contains("超时"));
        assert!(engine.reduce_threads);
        engine.timeout = Duration::from_secs(2);
        let recovered = detect(&mut engine, &second).unwrap();
        assert!(engine.cpu_fallback.is_none());
        assert_eq!(baseline.len(), recovered.len());
        for (a, b) in baseline.iter().zip(&recovered) {
            assert_eq!(a.c, b.c);
            for (x, y) in [(a.x,b.x), (a.y,b.y), (a.w,b.w), (a.h,b.h), (a.s,b.s)] {
                assert!((x-y).abs() < 0.0001);
            }
        }
        assert!(detect(&mut engine, &first).is_ok());
    }

    #[test]
    fn ep_registration_probe_is_stable_and_cpu_is_always_available() {
        // CPU 恒为真；探针只问一次（OnceLock 缓存），两次调用结果一致。
        assert!(ep_registration_available(Ep::Cpu));
        let dml = ep_registration_available(Ep::Dml);
        let cuda = ep_registration_available(Ep::Cuda);
        assert_eq!(dml, ep_registration_available(Ep::Dml));
        assert_eq!(cuda, ep_registration_available(Ep::Cuda));
        // Linux 上没有 DirectML/CUDA：探针必须报 false（与 is_available
        // 在此平台上的答案一致；探针的价值在 Windows 上——注册成功才报真）。
        #[cfg(not(windows))]
        {
            assert!(!dml, "Linux 上 DirectML 注册应失败");
            assert!(!cuda, "Linux 无 GPU 时 CUDA 注册应失败");
        }
    }

    #[test]
    fn rec_layout_accepts_both_class_counts() {
        let dict = 6623usize; // PP-OCRv6 small 词典规模（classes = dict + 1 或 + 2）
        for classes in [dict + 1, dict + 2] {
            // [1, C, T]（v6 实测）：steps 在前、classes 在后
            assert_eq!(rec_layout(classes, 40, dict), (40, classes, false));
            // [1, T, C]：classes 在后
            assert_eq!(rec_layout(40, classes, dict), (40, classes, true));
        }
    }

    #[test]
    fn rec_layout_falls_back_to_t_major_on_unknown_shape() {
        assert_eq!(rec_layout(7, 9, 6623), (7, 9, true));
    }

    #[test]
    fn yolo_nms_suppresses_overlapping_different_classes() {
        // C# NonMaxSuppression 不分：重叠的不同类框只留分数高的一个。
        let dummy = vec![0u8; 1280 * 720 * 4];
        let img = Bgra {
            data: &dummy,
            w: 1280,
            h: 720,
            stride: 1280 * 4,
        };
        let rows = 13usize;
        // 列数须大于属性数（C# chFirst 要求 d2 > d1），只填前两列，其余为 0 分。
        let cols = 20usize;
        let mut data = vec![0.0f32; rows * cols];
        for (col, cls, score) in [(0, 4, 0.92f32), (1, 8, 0.78f32)] {
            data[0 * cols + col] = 320.0;
            data[1 * cols + col] = 180.0;
            data[2 * cols + col] = 128.0;
            data[3 * cols + col] = 72.0;
            data[(4 + cls) * cols + col] = score;
        }
        let dets = decode_yolo_head(
            &[1, rows, cols],
            &data,
            0.25,
            0.45,
            0.5,
            0,
            140,
            640,
            640,
            &img,
            9,
        );
        assert_eq!(dets.len(), 1);
        assert_eq!(dets[0].c, 4);
    }

    #[test]
    fn sparse_head_preserves_ties_threshold_and_tail() {
        let pixels = vec![0; 640 * 640 * 4];
        let img = Bgra { data: &pixels, w: 640, h: 640, stride: 2560 };
        let (rows, cols) = (13, 35);
        let mut data = vec![0.0; rows * cols];
        for (col, x, score) in [(31, 100.0, 0.75), (34, 400.0, 0.25)] {
            for (row, value) in [(0, x), (1, 100.0), (2, 30.0), (3, 30.0), (7, score), (12, score)] {
                data[row * cols + col] = value;
            }
        }
        let dets = decode_yolo_head(&[1, rows, cols], &data, 0.25, 0.45, 1.0, 0, 0, 640, 640, &img, 9);
        assert_eq!(dets.len(), 2);
        assert!(dets.iter().all(|d| d.c == 3));
    }

    #[test]
    fn yolo_nms_preserves_neighboring_boxes_at_left_edge() {
        let pixels = vec![0; 100 * 100 * 4];
        let img = Bgra { data: &pixels, w: 100, h: 100, stride: 400 };
        // x limits before clipping: [-10,15] and [4,29]. IoU = 11/39; clipping x
        // before NMS moves the first box right and incorrectly raises IoU to 21/29.
        let output = [-10.0, 20.0, 15.0, 40.0, 0.9, 2.0, 4.0, 20.0, 29.0, 40.0, 0.8, 1.0];
        let dets = decode_yolo_head(&[1, 2, 6], &output, 0.25, 0.45, 1.0, 0, 0, 100, 100, &img, 9);
        assert_eq!(dets.len(), 2);
        assert_eq!(dets[0].x, 0.0);
        assert!((dets[1].x - 0.04).abs() < 1e-6);
        assert_eq!(dets[0].c, 2);
        assert_eq!(dets[1].c, 1);
    }

    #[test]
    fn yolo_head_batch_must_be_one_and_166_is_rows_first() {
        let dummy = vec![0u8; 1280 * 720 * 4];
        let img = Bgra {
            data: &dummy,
            w: 1280,
            h: 720,
            stride: 1280 * 4,
        };
        // batch=2：C# 零检出。
        let data = vec![0.9f32; 2 * 13 * 2];
        let dets = decode_yolo_head(
            &[2, 13, 2],
            &data,
            0.25,
            0.45,
            0.5,
            0,
            140,
            640,
            640,
            &img,
            9,
        );
        assert!(dets.is_empty());
        // [1,6,6] 按 C# rowsFirst 规则走 [1,6,N]：row4 是 score，row5 是 class。
        // 6 行 × 6 列：每列一个框，列 0 的框 score 0.9 class 3，其余列 score 0。
        let mut data = vec![0.0f32; 36];
        data[0] = 100.0; // x1
        data[6] = 100.0; // y1
        data[12] = 200.0; // x2
        data[18] = 200.0; // y2
        data[24] = 0.9; // score
        data[30] = 3.0; // class
        let dets = decode_yolo_head(&[1, 6, 6], &data, 0.25, 0.45, 1.0, 0, 0, 640, 640, &img, 9);
        assert_eq!(dets.len(), 1);
        assert_eq!(dets[0].c, 3);
        assert!((dets[0].s - 0.9).abs() < 1e-5);
        // 类别数钳制：classes.txt 只有 4 类时第 5~9 类不出框。
        let rows = 13usize;
        let cols = 1usize;
        let mut data = vec![0.0f32; rows * cols];
        data[0] = 320.0;
        data[1] = 180.0;
        data[2] = 128.0;
        data[3] = 72.0;
        data[(4 + 8) * cols] = 0.92; // 只有 class 8 有分
        let dets = decode_yolo_head(
            &[1, rows, cols],
            &data,
            0.25,
            0.45,
            0.5,
            0,
            140,
            640,
            640,
            &img,
            4,
        );
        assert!(dets.is_empty(), "类别数被钳到 4，class 8 不应出框");
        // 缺失 classes.txt（num_classes=0）：常规头零检出。
        let dets = decode_yolo_head(
            &[1, rows, cols],
            &data,
            0.25,
            0.45,
            0.5,
            0,
            140,
            640,
            640,
            &img,
            0,
        );
        assert!(dets.is_empty());
    }

    #[test]
    fn yolo_head_decodes_9_classes_and_applies_nms() {
        // [1, 13, 8400]：4 坐标 + 9 类别（与 20261203 yolo26n.onnx 一致）
        let rows = 13usize;
        let cols = 8400usize;
        let mut data = vec![0.0f32; rows * cols];
        // anchor 0: class 4 (main_menu, 0.92)
        data[0 * cols + 0] = 320.0;
        data[1 * cols + 0] = 180.0;
        data[2 * cols + 0] = 128.0;
        data[3 * cols + 0] = 72.0;
        data[(4 + 4) * cols + 0] = 0.92;
        // anchor 1: class 8 (sort_arrow_down, 0.78)
        data[0 * cols + 1] = 160.0;
        data[1 * cols + 1] = 270.0;
        data[2 * cols + 1] = 64.0;
        data[3 * cols + 1] = 36.0;
        data[(4 + 8) * cols + 1] = 0.78;
        // anchor 2: class 8 重叠框 (0.60)，应被 NMS 抑制
        data[0 * cols + 2] = 162.0;
        data[1 * cols + 2] = 271.0;
        data[2 * cols + 2] = 64.0;
        data[3 * cols + 2] = 36.0;
        data[(4 + 8) * cols + 2] = 0.60;

        let dummy = vec![0u8; 1280 * 720 * 4];
        let img = Bgra {
            data: &dummy,
            w: 1280,
            h: 720,
            stride: 1280 * 4,
        };
        let dets = decode_yolo_head(
            &[1, rows, cols], &data, 0.25, 0.45, 0.5, 0, 140, 640, 640, &img, 9,
        );
        assert_eq!(dets.len(), 2);
        assert_eq!(dets[0].c, 4);
        assert!((dets[0].s - 0.92).abs() < 1e-5);
        assert_eq!(dets[1].c, 8);
        assert!((dets[1].s - 0.78).abs() < 1e-5);
        for d in &dets {
            assert!((0.0..=1.0).contains(&d.x) && (0.0..=1.0).contains(&d.y));
            assert!(d.w > 0.0 && d.w <= 1.0 && d.h > 0.0 && d.h <= 1.0);
        }
    }
}
