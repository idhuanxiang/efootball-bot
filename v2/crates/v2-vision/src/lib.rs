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
//! 消失；C# 侧能读出 `对阵AI`。本层对这类长行做保守重读：只用更大的
//! rec 宽度（1024）重认，且只在读出**更多字**时替换原文。

use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};

use ort::session::Session;
use ort::value::Tensor;
use vision_svc::ocr::{ctc_decode, load_dict, rec_preprocess, DetBox};

pub use vision_svc::infer::{Detect, Ep, ModelPaths, OcrEngine, YoloEngine};
pub use vision_svc::ocr::Word;
pub use vision_svc::preproc::Bgra;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub use capture::{DxgiCapturer, WgcCapturer};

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

/// YOLO 输入尺寸（与 C# `YoloDetector`、vision-svc 一致）。
pub const YOLO_INPUT_SIZE: u32 = 640;
/// YOLO 默认置信度阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_SCORE_THRESH: f32 = 0.25;
/// YOLO 默认 NMS IoU 阈值（与 C# `YoloDetector` 默认参数一致）。
pub const YOLO_DEFAULT_IOU_THRESH: f32 = 0.45;
/// OCR det 长边上限（与 vision-svc `--det-limit` 默认值一致）。
pub const OCR_DEFAULT_DET_LIMIT: u32 = 960;
/// 长行重读的触发线：行按高 48 缩放后的 rec 宽度超过该值，说明 base rec
/// 已把它压扁（vision-svc 的 rec 宽上限就是 320）。
pub const REREAD_TRIGGER_W: f32 = 320.0;
/// 长行重读的 rec 宽度上限（实测 508px 宽、25px 高的行需 975）。
pub const REREAD_MAX_W: u32 = 1024;

/// 默认推理后端：CPU（所有平台）。
#[must_use]
pub fn default_ep() -> Ep {
    Ep::Cpu
}

/// 按名字解析推理后端。`dml` / `directml` / `auto` / `gpu` 只在 Windows
/// 上启用 DirectML；其它平台上一律回落 CPU（DirectML 需要 Windows 的
/// `onnxruntime.dll`，Linux 上不存在）。
#[must_use]
pub fn resolve_ep(name: &str) -> Ep {
    match name {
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
    let info = dec.info().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "JPEG 解码后读不到图片信息")
    })?;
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

    /// 采样判断是否基本全黑（每 64 个像素取 1，阈值与 vision-svc
    /// `capture::mostly_black` / C# `BotEngine.IsMostlyBlack` 同口径）。
    #[must_use]
    pub fn mostly_black(&self) -> bool {
        let step = 4 * 64;
        let mut sum: u64 = 0;
        let mut n: u64 = 0;
        let mut i = 0usize;
        while i + 3 < self.bgra.len() {
            sum += self.bgra[i] as u64 + self.bgra[i + 1] as u64 + self.bgra[i + 2] as u64;
            n += 1;
            i += step;
        }
        n == 0 || sum / (n * 3) < 8
    }
}

/// 捕获后端统一接口：DXGI（整屏/窗口裁剪）与 WGC（窗口级）都实现它。
/// Windows-only：Linux 上没有实现，见 [`open_capturer`]。
pub trait Capturer {
    /// 取一帧；超时/无新帧返回 `Ok(None)`。
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>>;
    /// 后端名：`"dxgi"` 或 `"wgc"`。
    fn backend_name(&self) -> &'static str;
    /// 归还一帧缓冲复用（与 vision-svc 的 `recycle` 同语义）。
    fn recycle(&mut self, buf: Vec<u8>);
}

/// 打开捕获器。`backend`: `"dxgi"` | `"wgc"` | 其它（= auto：有窗口时
/// 优先 WGC，失败回退 DXGI；整屏走 DXGI），与 vision-svc 的
/// `Capturer::new` 同语义；`hwnd = 0` 表示整块主屏（仅 DXGI）。
///
/// Linux 上返回 `Unsupported` 错误：DXGI/WGC 是 Windows API，测试与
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
            "屏幕捕获（DXGI/WGC）仅支持 Windows；Linux 上请用图片文件离线推理",
        ))
    }
}

/// 装配好的视觉管线：YOLO26n + PP-OCR，共享一个 ort 环境
///（vision-svc 的 `infer::env` 全进程单例）。
pub struct Vision {
    /// YOLO 引擎；模型文件缺失时为 `None`（只跑 OCR 的场景）。
    pub yolo: Option<YoloEngine>,
    /// OCR 引擎；模型文件缺失时为 `None`。
    pub ocr: Option<OcrEngine>,
    /// 长行重读的 rec 会话；建不出时为 `None`（重读关闭，只出 base 结果）。
    reread: Option<RereadRec>,
    /// YOLO 类别名（读自 `classes.txt`；读不到时用 [`YOLO_CLASSES`]）。
    pub classes: Vec<String>,
    /// 模型目录（`src/EfootballBot/models`）。
    pub models_dir: PathBuf,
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
        let input =
            Tensor::<f32>::from_array(([1usize, 3usize, 48usize, bw as usize], data))?;
        let outputs = self.session.run(ort::inputs![input])?;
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
fn build_reread_session(
    ep: Ep,
    threads: usize,
    path: &str,
) -> Result<Session, Box<dyn Error>> {
    let attempt = |ep: Ep| -> Result<Session, Box<dyn Error>> {
        let mut b =
            Session::builder(vision_svc::infer::env())?.with_intra_threads(threads)?;
        if ep == Ep::Dml {
            b = b.with_execution_providers([ort::ep::DirectML::default().build()])?;
        }
        Ok(b.commit_from_file(path)?)
    };
    match attempt(ep) {
        Ok(s) => Ok(s),
        Err(e) if ep == Ep::Dml => {
            eprintln!("[v2-vision] DirectML 重读会话初始化失败（{e}），回落 CPU");
            attempt(Ep::Cpu)
        }
        Err(e) => Err(e),
    }
}

impl Vision {
    /// 从模型目录装配。`ep` 见 [`resolve_ep`]；线程数沿用 vision-svc
    /// 主程序的口径（OCR 8 线程，YOLO 按物理核数/2 夹到 2~8）。
    pub fn from_models_dir(
        dir: impl AsRef<Path>,
        ep: Ep,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = dir.as_ref().to_path_buf();
        let paths = ModelPaths::from_dir(
            dir.to_str()
                .ok_or("模型目录路径不是合法 UTF-8")?,
        );
        let classes = paths
            .classes
            .as_deref()
            .and_then(|p| load_class_names(Path::new(p)).ok())
            .filter(|c| c.len() == YOLO_CLASSES.len())
            .unwrap_or_else(|| YOLO_CLASSES.iter().map(|s| (*s).to_string()).collect());
        let yolo = match &paths.yolo {
            Some(model) => Some(YoloEngine::new(
                model,
                paths.classes.as_deref(),
                yolo_threads(),
                ep,
            )?),
            None => None,
        };
        let ocr = if Path::new(&paths.det).exists() && Path::new(&paths.rec).exists() {
            Some(OcrEngine::new(&paths, OCR_DEFAULT_DET_LIMIT, 8, ep)?)
        } else {
            None
        };
        let reread = match load_dict(&paths.dict) {
            Ok(dict) => match build_reread_session(ep, 2, &paths.rec) {
                Ok(session) => Some(RereadRec { session, dict }),
                Err(e) => {
                    eprintln!("[v2-vision] 长行重读会话建不出（{e}），重读关闭");
                    None
                }
            },
            Err(e) => {
                eprintln!("[v2-vision] 词典读不到（{e}），长行重读关闭");
                None
            }
        };
        Ok(Self {
            yolo,
            ocr,
            reread,
            classes,
            models_dir: dir,
        })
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
    /// 另含长行重读：base 引擎把每行 rec 宽压到 320，宽高比大的行会被压扁
    /// 丢细笔画（实测 `对阵AI` 读成 `对阵A`，`max_w` 放到 960 即恢复）。
    /// 对这类行（按高 48 缩放后宽 > 320）用宽 1024 重认一遍，只在读出
    /// **更多字**时替换原文（与 C# `LineReread` 同一条保守规则：只做加法），
    /// 坐标与原词框不变；重读会话不可用时直接返回 base 结果。
    pub fn recognize(&mut self, img: &Bgra<'_>) -> Result<Vec<Word>, Box<dyn Error>> {
        let Some(ocr) = self.ocr.as_mut() else {
            return Err("OCR 模型未加载（models/v6/*.onnx 缺失）".into());
        };
        let mut words = ocr.recognize(img)?;
        self.reread_long_lines(img, &mut words);
        Ok(words)
    }

    fn reread_long_lines(&mut self, img: &Bgra<'_>, words: &mut [Word]) {
        let Some(rr) = self.reread.as_mut() else {
            return;
        };
        for w in words.iter_mut() {
            let wp = w.w * img.w as f32;
            let hp = w.h * img.h as f32;
            if hp < 8.0 || wp <= 0.0 || wp * 48.0 / hp <= REREAD_TRIGGER_W {
                continue;
            }
            let b = DetBox {
                x0: w.x * img.w as f32,
                y0: w.y * img.h as f32,
                x1: (w.x + w.w) * img.w as f32,
                y1: (w.y + w.h) * img.h as f32,
            };
            match rr.recognize_line(img, &b) {
                Ok((text, score)) if text.chars().count() > w.text.chars().count() => {
                    w.text = text;
                    w.score = score;
                }
                _ => {}
            }
        }
    }
}

fn yolo_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8))
        .unwrap_or(4)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        #[cfg(not(windows))]
        assert_eq!(resolve_ep("dml"), Ep::Cpu);
        #[cfg(not(windows))]
        assert_eq!(resolve_ep("auto"), Ep::Cpu);
        #[cfg(windows)]
        assert_eq!(resolve_ep("dml"), Ep::Dml);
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
}
