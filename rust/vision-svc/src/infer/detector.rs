//! The model filename is a packaging convention, not a decoder selector.
use super::{
    commit_session, contract, decoder::decode_yolo_head_into, dml_adapters, open_session, Detect, Ep,
};
use crate::preproc::{Bgra, YoloPreprocess};
use ort::{session::Session, value::TensorRef};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use ort::session::RunOptions;

// One timer per session. Each run owns its cancellation token, so a late
// timeout cannot terminate a subsequent frame.
struct RunTimer(mpsc::SyncSender<Option<(Instant, Arc<RunOptions>)>>);

impl RunTimer {
    fn new() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Option<(Instant, Arc<RunOptions>)>>(2);
        std::thread::Builder::new()
            .name("yolo-deadline".into())
            .spawn(move || {
                let mut active: Option<(Instant, Arc<RunOptions>)> = None;
                loop {
                    active = match active.take() {
                        None => match rx.recv() {
                            Ok(next) => next,
                            Err(_) => break,
                        },
                        Some((deadline, token)) => match rx
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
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

/// Typed timeout error returned when a single YOLO run exceeds its deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YoloTimeoutError {
    pub elapsed_ms: u128,
    pub reducing_threads: bool,
}

impl std::fmt::Display for YoloTimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let next = if self.reducing_threads {
            "下次改用 CPU 双线程"
        } else {
            "等待新帧"
        };
        write!(f, "YOLO 超时 {}ms，已丢弃本帧，{next}", self.elapsed_ms)
    }
}

impl std::error::Error for YoloTimeoutError {}

/// ONNX detector for conventional and end-to-end detection heads.
pub struct YoloEngine {
    session: Session,
    timer: RunTimer,
    pub(super) timeout: Duration,
    pub(super) cpu_fallback: Option<String>,
    pub(super) reduce_threads: bool,
    /// 建会话实际生效的后端（请求 DML/CUDA 但注册失败回落时为 `Ep::Cpu`，
    /// 见 [`commit_session`]；诊断行用它，不用 `is_available()` 猜）。
    pub effective_ep: Ep,
    pub adapter_name: Option<String>,
    pub fallback_reason: Option<String>,
    #[allow(dead_code)]
    pub classes: Vec<String>,
    input_w: u32,
    input_h: u32,
    model_spec: contract::ModelSpec,
    preprocess: YoloPreprocess,
    scratch_dets: Vec<Detect>,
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
    pub fn new(
        model: &str,
        classes_txt: Option<&str>,
        threads: usize,
        ep: Ep,
    ) -> Result<YoloEngine, Box<dyn std::error::Error>> {
        Self::new_on_adapter(model, classes_txt, threads, ep, None)
    }

    pub fn new_on_adapter(
        model: &str,
        classes_txt: Option<&str>,
        threads: usize,
        ep: Ep,
        device: Option<i32>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (session, effective_ep, fallback_reason) =
            open_session(ep, threads, std::path::Path::new(model), device, false)?;
        let adapter_name = (effective_ep == Ep::Dml)
            .then(|| {
                device
                    .and_then(|id| dml_adapters().into_iter().find(|a| a.index == id))
                    .map(|a| a.name)
            })
            .flatten();
        let classes: Vec<String> = match classes_txt {
            Some(p) => std::fs::read_to_string(p)?
                .trim_start_matches('\u{feff}')
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            None => YOLO_CLASSES.iter().map(|s| (*s).to_owned()).collect(),
        };
        let spec = contract::validate(&session, classes.len())?;
        let mut engine = YoloEngine {
            session,
            timer: RunTimer::new()?,
            timeout: Duration::from_secs(2),
            cpu_fallback: (effective_ep == Ep::Cpu && threads > 2).then(|| model.to_owned()),
            reduce_threads: false,
            effective_ep,
            adapter_name,
            fallback_reason,
            classes,
            input_w: spec.input_w,
            input_h: spec.input_h,
            model_spec: spec,
            preprocess: YoloPreprocess::default(),
            scratch_dets: Vec::new(),
            last_ms: 0.0,
            last_prep_ms: 0.0,
            last_infer_ms: 0.0,
            last_post_ms: 0.0,
            collect_output_diagnostics: true,
            last_dims: Vec::new(),
            last_max_score: 0.0,
        };
        if effective_ep == Ep::Dml {
            engine.warmup();
        }
        Ok(engine)
    }

    /// Validated model interface descriptor for diagnostics and compatibility checks.
    #[must_use]
    pub fn model_spec(&self) -> contract::ModelSpec {
        self.model_spec
    }

    /// Run a silent zero-tensor warmup pass on DirectML to compile shaders ahead of live frames.
    pub fn warmup(&mut self) {
        let len = 3 * self.input_w as usize * self.input_h as usize;
        let zeros = vec![0.0f32; len];
        if let Ok(input) = TensorRef::<f32>::from_array_view((
            [1usize, 3, self.input_h as usize, self.input_w as usize],
            zeros.as_slice(),
        )) {
            if let Err(err) = self.session.run(ort::inputs![input]) {
                eprintln!("[vision-svc] DirectML YOLO 预热失败（不影响启动）：{err}");
            }
        }
    }

    /// The V2 hot path reads timing and detections, not sidecar tensor diagnostics.
    pub fn without_output_diagnostics(mut self) -> Self {
        self.collect_output_diagnostics = false;
        self
    }

    pub fn detect(
        &mut self,
        img: &Bgra<'_>,
        score_thresh: f32,
        iou_thresh: f32,
    ) -> Result<Vec<Detect>, Box<dyn std::error::Error>> {
        if self.reduce_threads {
            if let Some(model) = &self.cpu_fallback {
                let (replacement, _) = commit_session(Ep::Cpu, 2, model)?;
                let spec = contract::validate(&replacement, self.classes.len())?;
                if (spec.input_w, spec.input_h) != (self.input_w, self.input_h) {
                    return Err("YOLO 重建时模型尺寸改变，请重新加载模型".into());
                }
                self.model_spec = spec;
                self.session = replacement;
                self.cpu_fallback = None;
            }
            self.reduce_threads = false;
        }
        let t0 = Instant::now();
        let (iw, ih) = (self.input_w, self.input_h);
        let t_prep = Instant::now();
        let (scale, ox, oy, _, _) = self.preprocess.run(img, iw, ih, 114);
        self.last_prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;

        let t_infer = Instant::now();
        // 借用张量输入：chw 就地复用，不再把 4.9MB Vec 交给 ORT 所有权
        let input = TensorRef::<f32>::from_array_view((
            [1usize, 3, ih as usize, iw as usize],
            self.preprocess.tensor(),
        ))?;
        let token = Arc::new(RunOptions::new()?);
        let deadline = t_infer + self.timeout;
        self.timer
            .0
            .send(Some((deadline, token.clone())))
            .map_err(|_| "YOLO 计时线程已退出")?;
        let result = self.session.run_with_options(ort::inputs![input], &token);
        let expired = Instant::now() >= deadline;
        self.timer.0.send(None).map_err(|_| "YOLO 计时线程已退出")?;
        if expired {
            drop(result);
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
        contract::output_shape(shape, self.classes.len())?;
        let decoder_dims = &[1, shape[1] as usize, shape[2] as usize];
        self.last_infer_ms = t_infer.elapsed().as_secs_f64() * 1000.0;
        let t_post = Instant::now();

        if self.collect_output_diagnostics {
            self.last_dims.clear();
            self.last_dims.extend(shape.iter().map(|d| *d as usize));
            self.last_max_score = data
                .iter()
                .copied()
                .filter(|v| v.is_finite())
                .fold(f32::NEG_INFINITY, f32::max);
        }
        // 两种布局：[1, N, 4+nc] / [1, 4+nc, N] / 端到端 [1, N, 6]
        let dets = decode_yolo_head_into(
            decoder_dims,
            data,
            score_thresh,
            iou_thresh,
            scale,
            ox,
            oy,
            img,
            self.classes.len(),
            &mut self.scratch_dets,
        );
        self.last_post_ms = t_post.elapsed().as_secs_f64() * 1000.0;
        self.last_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(dets)
    }
}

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
