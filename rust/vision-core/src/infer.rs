//! ONNX 推理：PP-OCR（det + rec）与 YOLO26n 检测，全部走 ort（ONNX Runtime C API）。
//!
//! 线程模型：引擎只在捕获线程之外的单线程里跑（主循环收到 ocr/detect 才调用），
//! 避免多线程同时进同一个 Session（ORT 的 Session 本身可并发，但这边没必要）。

use std::time::Instant;
use ort::session::Session;
use ort::value::Tensor;

use crate::ocr::{ctc_decode, db_postprocess, det_preprocess, load_dict, rec_preprocess, DetBox, Word};
use crate::preproc::Bgra;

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

mod detector;
pub use detector::{YoloEngine, YoloTimeoutError, YOLO_CLASSES, YOLO_CLASSES_11, YOLO_CLASSES_16};
mod decoder;
mod contract;
#[cfg(test)]
use decoder::decode_yolo_head;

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
/// 显式加载动态库，避免 ort 首次访问 API 时将加载错误转成 panic。
/// DLL 加载失败允许修复后重试。成功加载后仍只创建一个 Environment。
pub fn env() -> Result<&'static ort::environment::Environment, Box<dyn std::error::Error>> {
    let result = if let Some(result) = ENV.get() {
        result
    } else {
        let path = std::env::var_os("ORT_DYLIB_PATH").filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
                format!("{DLL_PREFIX}onnxruntime{DLL_SUFFIX}").into()
            });
        let builder = ort::init_from(&path).map_err(runtime_load_error)?;
        ENV.get_or_init(|| builder.with_name("vision-core").build().map_err(|e| e.to_string()))
    };
    match result {
        Ok(env) => Ok(env),
        Err(e) => Err(format!("初始化 ONNX Runtime 环境失败: {e}").into()),
    }
}

fn runtime_load_error(error: ort::LoadDynamicError) -> String {
    use std::error::Error;
    use ort::LoadDynamicError::*;
    let reason = match error {
        Dlopen { error, path } => {
            // libloading 的外层 Display 只有 LoadLibraryExW failed，系统错误在 source 内。
            let detail = error.source().map(|s| s.to_string()).unwrap_or_else(|| error.to_string());
            let advice = if path.is_absolute() && !path.is_file() {
                "未找到运行库文件，请修复或重新安装完整程序包"
            } else if cfg!(windows) {
                "请核对程序包是否完整及 Microsoft Visual C++ x64 运行库是否可用"
            } else {
                "请检查运行库及其依赖"
            };
            format!("{detail}。{advice}")
        }
        MissingApi { .. } => "运行库缺少 OrtGetApiBase 接口，请使用随包版本".into(),
        BadVersion { version_str, .. } => format!("运行库版本 {version_str} 不兼容，请使用随包版本"),
        InvalidVersionString => "无法读取运行库版本，请使用随包版本".into(),
    };
    format!("ONNX Runtime 加载失败：{reason}")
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
        Ep::Cpu => b
            .with_intra_op_spinning(spin)
            .map_err(|e| io_stage("CPU options", e))?
            .with_config_entry("session.set_denormal_as_zero", "1")
            .map_err(|e| io_stage("CPU options", e))?,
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

/// Returns true when an ONNX Runtime / DirectML error indicates a lost, reset,
/// hung, or removed GPU device so callers can hot-fallback to CPU cleanly.
#[must_use]
pub fn is_dml_device_lost_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "dxgi_error_device_removed",
        "dxgi_error_device_reset",
        "dxgi_error_device_hung",
        "887a0005",
        "887a0006",
        "887a0007",
        "device has been removed",
        "device instance has been suspended",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[test]
fn dml_device_lost_error_matches_dxgi_codes_and_ignores_unrelated_errors() {
    assert!(is_dml_device_lost_error("DML failed: DXGI_ERROR_DEVICE_REMOVED"));
    assert!(is_dml_device_lost_error("HRESULT 0x887A0006 while executing graph"));
    assert!(is_dml_device_lost_error("The GPU device instance has been suspended."));
    assert!(!is_dml_device_lost_error("Invalid BGRA frame for YOLO"));
    assert!(!is_dml_device_lost_error("YOLO 超时 2005ms"));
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
    // DirectML schedules the graph sequentially. Keep the full CPU budget on fallback.
    let intra = if ep == Ep::Dml { 1 } else { threads };
    match open_session_exact(ep, intra, path, device, spin) {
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
                        eprintln!("[vision-core] OCR rec batch failed (n={n}, bw={bw}): {e}");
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
                        eprintln!("[vision-core] OCR rec extract tensor failed (n={n}, bw={bw}): {e}");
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

    #[cfg(windows)]
    #[test]
    fn invalid_runtime_returns_windows_error_without_panicking() {
        // ORT caches the first successful library process-wide. Isolate the
        // failure from other tests and never change the parent environment.
        const CHILD: &str = "EFB_TEST_ORT_LOAD_FAILURE";
        if let Ok(expected) = std::env::var(CHILD) {
            for _ in 0..2 {
                let message = super::env().err().expect("invalid DLL loaded").to_string();
                assert!(message.contains(&expected) && message.contains("ONNX Runtime"), "{message}");
                assert!(!message.contains("efb-ort-test-"), "{message}");
            }
            return;
        }
        let root = std::env::temp_dir().join(format!("efb-ort-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let dll = root.join("onnxruntime.dll");
        let mut failures = Vec::new();
        for code in ["126", "193"] {
            if code == "193" { std::fs::write(&dll, b"invalid DLL").unwrap(); }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "infer::tests::invalid_runtime_returns_windows_error_without_panicking"])
                .env(CHILD, code).env("ORT_DYLIB_PATH", &dll).output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            if !output.status.success() || !stdout.contains("1 passed") {
                failures.push(format!("{stdout} {}", String::from_utf8_lossy(&output.stderr)));
            }
        }
        std::fs::remove_file(dll).unwrap();
        std::fs::remove_dir(root).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
    }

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
            data[col] = 320.0;
            data[cols + col] = 180.0;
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
        data[0] = 320.0;
        data[cols] = 180.0;
        data[2 * cols] = 128.0;
        data[3 * cols] = 72.0;
        data[(4 + 4) * cols] = 0.92;
        // anchor 1: class 8 (sort_arrow_down, 0.78)
        data[1] = 160.0;
        data[cols + 1] = 270.0;
        data[2 * cols + 1] = 64.0;
        data[3 * cols + 1] = 36.0;
        data[(4 + 8) * cols + 1] = 0.78;
        // anchor 2: class 8 重叠框 (0.60)，应被 NMS 抑制
        data[2] = 162.0;
        data[cols + 2] = 271.0;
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
