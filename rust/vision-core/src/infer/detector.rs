//! The model filename is a packaging convention, not a decoder selector.
use super::{
    commit_session, contract, decoder::decode_yolo_head_into, dml_adapters, open_session, Detect,
    Ep,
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
    model_path: String,
    cpu_threads: usize,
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
        let spec = validate_model(&session, &classes)?;
        let mut engine = YoloEngine {
            session,
            timer: RunTimer::new()?,
            timeout: Duration::from_secs(2),
            cpu_fallback: (effective_ep == Ep::Cpu && threads > 2).then(|| model.to_owned()),
            reduce_threads: false,
            model_path: model.to_owned(),
            cpu_threads: threads.max(1),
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
                eprintln!("[vision-core] DirectML YOLO 预热失败（不影响启动）：{err}");
            }
        }
    }

    /// The V2 hot path reads timing and detections, not sidecar tensor diagnostics.
    pub fn without_output_diagnostics(mut self) -> Self {
        self.collect_output_diagnostics = false;
        self
    }

    fn fallback_dml_to_cpu(&mut self, reason: &str) -> Result<(), Box<dyn std::error::Error>> {
        let replacement = super::open_session_exact(
            Ep::Cpu,
            self.cpu_threads,
            std::path::Path::new(&self.model_path),
            None,
            false,
        )?;
        let spec = validate_model(&replacement, &self.classes)?;
        if spec != self.model_spec {
            return Err("YOLO DML 降级 CPU 时模型接口改变，请重新加载模型".into());
        }
        self.session = replacement;
        self.effective_ep = Ep::Cpu;
        self.adapter_name = None;
        self.cpu_fallback = (self.cpu_threads > 2).then(|| self.model_path.clone());
        self.fallback_reason = Some(super::diagnostic_error(
            &std::io::Error::other(reason),
            &[std::path::Path::new(&self.model_path)],
        ));
        eprintln!("[vision-core] YOLO DirectML 设备丢失，已热切换至 CPU：{reason}");
        Ok(())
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
                let spec = validate_model(&replacement, &self.classes)?;
                if spec != self.model_spec {
                    return Err("YOLO 重建时模型接口改变，请重新加载模型".into());
                }
                self.session = replacement;
                self.cpu_fallback = None;
                self.effective_ep = Ep::Cpu;
                self.adapter_name = None;
            }
            self.reduce_threads = false;
        }
        let t0 = Instant::now();
        let (iw, ih) = (self.input_w, self.input_h);
        let t_prep = Instant::now();
        let (scale, ox, oy, _, _) = self.preprocess.run(img, iw, ih, 114);
        self.last_prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;

        let t_infer = Instant::now();
        let dets = match self.run_and_decode(t0, t_infer, iw, ih, scale, ox, oy, img, score_thresh, iou_thresh)? {
            Ok(dets) => dets,
            Err(dml_lost_msg) => {
                self.fallback_dml_to_cpu(&dml_lost_msg)?;
                match self.run_and_decode(t0, t_infer, iw, ih, scale, ox, oy, img, score_thresh, iou_thresh)? {
                    Ok(dets) => dets,
                    Err(msg) => return Err(msg.into()),
                }
            }
        };
        Ok(dets)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_and_decode(
        &mut self,
        t0: Instant,
        t_infer: Instant,
        iw: u32,
        ih: u32,
        scale: f32,
        ox: u32,
        oy: u32,
        img: &Bgra<'_>,
        score_thresh: f32,
        iou_thresh: f32,
    ) -> Result<Result<Vec<Detect>, String>, Box<dyn std::error::Error>> {
        // 借用张量输入：chw 就地复用，不再把 4.9MB Vec 交给 ORT 所有权
        let input = TensorRef::<f32>::from_array_view((
            [1usize, 3, ih as usize, iw as usize],
            self.preprocess.tensor(),
        ))?;
        let token = Arc::new(RunOptions::new()?);
        let deadline = Instant::now() + self.timeout;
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
        let outputs = match result {
            Ok(out) => out,
            Err(err)
                if self.effective_ep == Ep::Dml
                    && super::is_dml_device_lost_error(&err.to_string()) =>
            {
                return Ok(Err(err.to_string()));
            }
            Err(err) => return Err(err.into()),
        };
        if outputs.len() == 0 {
            return Err("YOLO 会话未返回任何输出".into());
        }
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        if !self.model_spec.head.matches_output(shape) {
            return Err(format!("YOLO 运行时输出与载入时不匹配：{shape:?}").into());
        }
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
            Some(self.model_spec.head),
        );
        self.last_post_ms = t_post.elapsed().as_secs_f64() * 1000.0;
        self.last_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(Ok(dets))
    }
}

pub const YOLO_CLASSES_11: [&str; 11] = [
    "player_card",
    "btn_back",
    "btn_confirm",
    "main_menu",
    "item_row",
    "popup_panel",
    "button_focused",
    "event_card",
    "reward_claimed",
    "loading_indicator",
    "skip_prompt",
];

pub const YOLO_CLASSES_16: [&str; 16] = [
    YOLO_CLASSES[0],
    YOLO_CLASSES[1],
    YOLO_CLASSES[2],
    YOLO_CLASSES[3],
    YOLO_CLASSES[4],
    YOLO_CLASSES[5],
    YOLO_CLASSES[6],
    YOLO_CLASSES[7],
    YOLO_CLASSES[8],
    "popup_panel",
    "button_focused",
    "button_unfocused",
    "checkmark_selected",
    "event_card",
    "reward_claimed",
    "loading_indicator",
];

// Six-column output doesn't encode nc. Parse only known labels; never
// evaluate Ultralytics' Python-style metadata or use dictionary insertion order.
fn names_match(text: &str, classes: &[String]) -> bool {
    fn atom(s: &str) -> &str {
        let s = s.trim();
        s.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(s)
    }
    let text = text.trim();
    if let Some(body) = text.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
        let mut seen = [false; YOLO_CLASSES_16.len()];
        if classes.len() > seen.len() {
            return false;
        }
        for item in body.trim().trim_end_matches(',').split(',') {
            let Some((key, value)) = item.split_once(':') else {
                return false;
            };
            let Ok(index) = atom(key).parse::<usize>() else {
                return false;
            };
            if classes
                .get(index)
                .is_none_or(|expected| atom(value) != expected)
                || seen[index]
            {
                return false;
            }
            seen[index] = true;
        }
        seen[..classes.len()].iter().all(|v| *v)
    } else if let Some(body) = text.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        body.trim()
            .trim_end_matches(',')
            .split(',')
            .map(atom)
            .eq(classes.iter().map(String::as_str))
    } else {
        false
    }
}

fn validate_model(
    session: &Session,
    classes: &[String],
) -> Result<contract::ModelSpec, Box<dyn std::error::Error>> {
    if classes == YOLO_CLASSES {
        // End-to-end [1,N,6] does not encode class count. Keep legacy exports
        // without structured names, but never ignore a conflicting class map.
        let metadata = session.metadata()?;
        if let Some(names) = metadata.custom("names") {
            if names.trim_start().starts_with(['{', '[']) && !names_match(&names, classes) {
                return Err("YOLO names 与九类顺序不匹配".into());
            }
        }
        let end2end = parse_end2end(metadata.custom("end2end").as_deref())?;
        return Ok(contract::validate(session, classes.len(), end2end)?);
    }
    // Ten is an offline R21c ablation. The application has a separate,
    // tighter allowlist and never interprets this candidate as a deployed model.
    if classes != YOLO_CLASSES_11 && classes != YOLO_CLASSES_16 && classes != &YOLO_CLASSES_11[..10] {
        return Err("YOLO 类别须按项目九类、实验十类、十一类或十六类顺序排列".into());
    }
    let metadata = session.metadata()?;
    let names = metadata
        .custom("names")
        .ok_or("扩展类别模型缺少 names 元数据")?;
    if !names_match(&names, classes) {
        return Err("YOLO names 与类别文件不匹配".into());
    }
    let end2end = parse_end2end(metadata.custom("end2end").as_deref())?;
    Ok(contract::validate(session, classes.len(), end2end)?)
}

fn parse_end2end(value: Option<&str>) -> Result<Option<bool>, &'static str> {
    match value {
        Some(v) if v.trim().eq_ignore_ascii_case("true") => Ok(Some(true)),
        Some(v) if v.trim().eq_ignore_ascii_case("false") => Ok(Some(false)),
        Some(_) => Err("YOLO end2end 元数据须为 true 或 false"),
        None => Ok(None),
    }
}

#[test]
fn extended_contract_matches_manifest_and_rejects_reordered_metadata() {
    let labels = YOLO_CLASSES_16.map(str::to_owned);
    assert_eq!(
        include_str!("../../../../training/yolo16/classes.txt")
            .lines()
            .collect::<Vec<_>>(),
        YOLO_CLASSES_16
    );
    let names = format!(
        "{{{}}}",
        labels
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{i}: '{n}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(names_match(&names, &labels));
    assert!(!names_match(&names.replace("10:", "11:"), &labels));
    assert!(!names_match(&names, &labels[..9]));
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

#[cfg(test)]
mod onnx_contract_tests {
    use super::*;
    use std::path::PathBuf;

    // Tiny in-memory protobuf writer for fixed synthetic ONNX test graphs.
    // Each graph has a real image input and Identity of a constant prediction.
    fn varint(mut value: u64, out: &mut Vec<u8>) {
        while value >= 128 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn number(out: &mut Vec<u8>, key: u64, value: u64) {
        varint(key << 3, out);
        varint(value, out);
    }

    fn bytes(out: &mut Vec<u8>, key: u64, value: &[u8]) {
        varint((key << 3) | 2, out);
        varint(value.len() as u64, out);
        out.extend_from_slice(value);
    }

    fn info(name: &[u8], dims: &[usize]) -> Vec<u8> {
        let mut shape = Vec::new();
        for &dim in dims {
            let mut field = Vec::new();
            number(&mut field, 1, dim as u64);
            bytes(&mut shape, 1, &field);
        }
        let mut tensor = Vec::new();
        number(&mut tensor, 1, 1);
        bytes(&mut tensor, 2, &shape);
        let mut kind = Vec::new();
        bytes(&mut kind, 1, &tensor);
        let mut value = Vec::new();
        bytes(&mut value, 1, name);
        bytes(&mut value, 2, &kind);
        value
    }

    fn model(shape: &[usize], data: &[f32], metadata: &[(&str, &str)]) -> Vec<u8> {
        assert_eq!(shape.iter().product::<usize>(), data.len());
        let mut initializer = Vec::new();
        for &dim in shape {
            number(&mut initializer, 1, dim as u64);
        }
        number(&mut initializer, 2, 1);
        bytes(&mut initializer, 8, b"constant");
        let raw = data
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        bytes(&mut initializer, 9, &raw);
        let mut node = Vec::new();
        bytes(&mut node, 1, b"constant");
        bytes(&mut node, 2, b"predictions");
        bytes(&mut node, 4, b"Identity");
        let mut graph = Vec::new();
        bytes(&mut graph, 1, &node);
        bytes(&mut graph, 2, b"synthetic_yolo_head");
        bytes(&mut graph, 5, &initializer);
        bytes(&mut graph, 11, &info(b"image", &[1, 3, 16, 16]));
        bytes(&mut graph, 12, &info(b"predictions", shape));
        let mut opset = Vec::new();
        number(&mut opset, 2, 13);
        let mut model = Vec::new();
        number(&mut model, 1, 8);
        bytes(&mut model, 7, &graph);
        bytes(&mut model, 8, &opset);
        for (key, value) in metadata {
            let mut entry = Vec::new();
            bytes(&mut entry, 1, key.as_bytes());
            bytes(&mut entry, 2, value.as_bytes());
            bytes(&mut model, 14, &entry);
        }
        model
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(classes: &[&str]) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static ID: AtomicU32 = AtomicU32::new(0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "efootball-yolo-test-{}-{now}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("classes.txt"), classes.join("\n")).unwrap();
            Self(dir)
        }

        fn engine(
            &self,
            data: &[u8],
            threads: usize,
        ) -> Result<YoloEngine, Box<dyn std::error::Error>> {
            let path = self.0.join("head.onnx");
            let classes = self.0.join("classes.txt");
            std::fs::write(&path, data)?;
            YoloEngine::new(path.to_str().unwrap(), classes.to_str(), threads, Ep::Cpu)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("head.onnx"));
            let _ = std::fs::remove_file(self.0.join("classes.txt"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    fn detect(engine: &mut YoloEngine) -> Result<Vec<Detect>, Box<dyn std::error::Error>> {
        let frame = [0u8; 16 * 16 * 4];
        engine.detect(
            &Bgra {
                data: &frame,
                w: 16,
                h: 16,
                stride: 64,
            },
            0.25,
            0.45,
        )
    }

    #[test]
    fn candidate_onnx_loads_and_decodes_both_heads_in_both_directions() {
        let fixture = Fixture::new(&YOLO_CLASSES_16);
        // Integer-string keyed JSON is a supported exporter representation.
        let names = format!(
            "{{{}}}",
            YOLO_CLASSES_16
                .iter()
                .enumerate()
                .rev()
                .map(|(i, label)| format!("\"{i}\":\"{label}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        for (is_e2e, channel_first) in [(false, false), (false, true), (true, false), (true, true)]
        {
            let (n, attrs) = if is_e2e { (20, 6) } else { (6, 20) };
            let shape = if channel_first {
                [1, attrs, n]
            } else {
                [1, n, attrs]
            };
            let mut data = vec![0.0; n * attrs];
            let mut first = |i, value| data[if channel_first { i * n } else { i }] = value;
            if is_e2e {
                for (i, x) in [-2.0, 3.0, 6.0, 11.0, 0.9, 15.0].into_iter().enumerate() {
                    first(i, x);
                }
            } else {
                for (i, x) in [(0, 2.0), (1, 7.0), (2, 8.0), (3, 8.0), (19, 0.9)] {
                    first(i, x);
                }
            }
            let data = model(
                &shape,
                &data,
                &[
                    ("names", &names),
                    ("end2end", if is_e2e { "True" } else { "False" }),
                ],
            );
            let mut engine = fixture.engine(&data, 2).unwrap();
            assert_eq!(engine.effective_ep, Ep::Cpu);
            let boxes = detect(&mut engine).unwrap();
            assert_eq!(boxes.len(), 1);
            let b = &boxes[0];
            assert_eq!(b.c, 15);
            assert_eq!(
                (b.x, b.y, b.w, b.h, b.s),
                (0.0, 3.0 / 16.0, 6.0 / 16.0, 0.5, 0.9)
            );
        }
    }

    #[test]
    fn candidate_onnx_rejects_missing_reordered_or_mismatched_metadata() {
        let fixture = Fixture::new(&YOLO_CLASSES_16);
        let mut labels = YOLO_CLASSES_16;
        labels.swap(10, 11);
        let incorrect = serde_json::to_string(&labels).unwrap();
        let correct = serde_json::to_string(&YOLO_CLASSES_16).unwrap();
        for (shape, metadata, expected) in [
            ([1, 1, 6], vec![], "缺少 names"),
            (
                [1, 1, 6],
                vec![("names", incorrect.as_str())],
                "与类别文件不匹配",
            ),
            (
                [1, 1, 6],
                vec![("names", correct.as_str()), ("end2end", "false")],
                "与输出形状不一致",
            ),
            ([1, 6, 20], vec![("names", correct.as_str())], "有歧义"),
            ([1, 1, 13], vec![("names", correct.as_str())], "16 类不匹配"),
        ] {
            let data = model(&shape, &vec![0.0; shape.iter().product()], &metadata);
            let err = fixture
                .engine(&data, 2)
                .err()
                .expect("bad model must be rejected");
            assert!(
                err.to_string().contains(expected),
                "unexpected error: {err}"
            );
        }
        let data = model(&[1, 1, 6], &[0.0; 6], &[("names", &correct)]);
        let wrong_class_file = Fixture::new(&labels);
        assert!(wrong_class_file
            .engine(&data, 2)
            .err()
            .unwrap()
            .to_string()
            .contains("顺序"));
    }

    #[test]
    fn nine_class_end_to_end_does_not_accept_conflicting_names() {
        let fixture = Fixture::new(&YOLO_CLASSES);
        let mut swapped = YOLO_CLASSES;
        swapped.swap(7, 8);
        for names in [
            serde_json::to_string(&swapped).unwrap(),
            serde_json::to_string(&YOLO_CLASSES_16).unwrap(),
        ] {
            let data = model(&[1, 1, 6], &[0.0; 6], &[("names", &names)]);
            assert!(fixture.engine(&data, 2).err().unwrap().to_string().contains("names"));
        }
    }

    #[test]
    fn nine_class_explicit_head_metadata_cannot_disagree_with_shape() {
        let fixture = Fixture::new(&YOLO_CLASSES);
        for (shape, declared) in [
            ([1, 1, 6], "false"),
            ([1, 13, 1], "true"),
            ([1, 13, 1], "invalid"),
        ] {
            let data = model(&shape, &vec![0.0; shape.iter().product()], &[("end2end", declared)]);
            assert!(fixture.engine(&data, 2).is_err());
        }
        // An explicit conventional head must win over the legacy six-column
        // heuristic when the proposal dimension happens to be six.
        let mut boxes = [0.0f32; 78];
        boxes[..4].copy_from_slice(&[6.0, 7.0, 8.0, 8.0]);
        boxes[12] = 0.9;
        let data = model(&[1, 6, 13], &boxes, &[("end2end", "false")]);
        let mut engine = fixture.engine(&data, 2).unwrap();
        let actual = detect(&mut engine).unwrap();
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].c, 8);
    }

    #[test]
    fn only_complete_canonical_class_profiles_can_load() {
        let data = model(&[1, 1, 6], &[2.0, 3.0, 10.0, 11.0, 0.9, 8.0], &[]);
        let mut swapped = YOLO_CLASSES;
        swapped.swap(0, 1);
        for classes in [
            &YOLO_CLASSES[..8],
            &swapped[..],
            &YOLO_CLASSES_16[..10],
            &YOLO_CLASSES_16[..15],
        ] {
            let fixture = Fixture::new(classes);
            let err = fixture
                .engine(&data, 2)
                .err()
                .expect("noncanonical classes must fail");
            assert!(err.to_string().contains("顺序"), "unexpected error: {err}");
        }
    }

    #[test]
    fn old_nine_class_onnx_without_names_keeps_cpu_timeout_recovery() {
        let fixture = Fixture::new(&YOLO_CLASSES);
        let boxes = [2.0, 3.0, 10.0, 11.0, 0.9, 8.0];
        let data = model(&[1, 1, 6], &boxes, &[]);
        let mut engine = fixture.engine(&data, 4).unwrap();
        let baseline = detect(&mut engine).unwrap();
        assert_eq!(baseline[0].c, 8);
        engine.timeout = Duration::ZERO;
        let err = detect(&mut engine).unwrap_err();
        assert!(err.downcast_ref::<YoloTimeoutError>().is_some());
        assert!(engine.reduce_threads);
        engine.timeout = Duration::from_secs(2);
        let recovered = detect(&mut engine).unwrap();
        assert!(engine.cpu_fallback.is_none());
        assert_eq!(recovered.len(), 1);
        let a = &baseline[0];
        let b = &recovered[0];
        assert_eq!(
            (a.c, a.x, a.y, a.w, a.h, a.s),
            (b.c, b.x, b.y, b.w, b.h, b.s)
        );
    }
}
