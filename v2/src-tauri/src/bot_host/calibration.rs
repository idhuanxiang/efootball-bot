//! Keep benchmark inputs independent of any manually pinned provider. Only
//! measured winners may replace an automatic CPU default, never a manual choice.
use super::{lock, resolve_models_dir, BotEngine, BotHost, HostState};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex, OnceLock};
use v2_core::AppConfig;
use v2_vision::{inference_selection, Ep, Vision, VisionOptions};

type Winners = [Option<i32>; 2];

const CALIBRATION_CACHE_FILE: &str = "vision-calibration.json";
const CALIBRATION_CACHE_VERSION: u32 = 1;
const CALIBRATION_CACHE_TTL_SECS: u64 = 7 * 24 * 3600;

#[derive(serde::Serialize, serde::Deserialize)]
struct CalibrationCacheFile {
    version: u32,
    fingerprint: String,
    saved_at_unix: u64,
    winners: Winners,
    summary: String,
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn calibration_fingerprint(req: &Request) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let feed_u64 = |h: &mut Sha256, v: u64| h.update(v.to_le_bytes());
    let feed_str = |h: &mut Sha256, s: &str| {
        feed_u64(h, s.len() as u64);
        h.update(s.as_bytes());
    };
    feed_u64(&mut hasher, u64::from(CALIBRATION_CACHE_VERSION));
    feed_str(&mut hasher, &req.models.to_string_lossy());
    feed_u64(&mut hasher, req.files.len() as u64);
    for (path, len, mtime) in &req.files {
        feed_str(&mut hasher, &path.to_string_lossy());
        feed_u64(&mut hasher, *len);
        let secs = mtime
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        feed_u64(&mut hasher, secs);
    }
    feed_u64(&mut hasher, req.adapters.len() as u64);
    for (idx, name) in &req.adapters {
        hasher.update(idx.to_le_bytes());
        feed_str(&mut hasher, name);
    }
    feed_str(&mut hasher, &format!("{:?}", req.options.tier));
    hasher.update(req.options.det_limit.to_le_bytes());
    hasher.update([
        u8::from(req.options.line_reread),
        u8::from(req.options.prefer_int8),
        u8::from(req.options.low_cpu_impact),
    ]);
    feed_u64(&mut hasher, req.options.max_lines as u64);
    hasher.update(req.yolo_thresholds.detection.to_bits().to_le_bytes());
    hasher.update(req.yolo_thresholds.iou.to_bits().to_le_bytes());
    hasher.update(req.yolo_thresholds.classify.to_bits().to_le_bytes());
    hasher.update([u8::from(req.auto[0]), u8::from(req.auto[1])]);
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get() as u64);
    feed_u64(&mut hasher, cores);
    hasher.update([u8::from(v2_vision::ep_registration_available(Ep::Dml))]);
    let ort_path = std::env::var_os("ORT_DYLIB_PATH")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join("onnxruntime.dll")))
        });
    let (ort_len, ort_mtime) = ort_path
        .as_deref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map_or((0u64, 0u64), |m| {
            let secs = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            (m.len(), secs)
        });
    feed_u64(&mut hasher, ort_len);
    feed_u64(&mut hasher, ort_mtime);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn should_persist_calibration(summary: &str) -> bool {
    !summary.starts_with("[DirectML]")
        && ![
            "已取消测速",
            "测速样本",
            "没有可用",
            "无法解码",
            "未完成或结果不稳定",
            "未测",
        ]
        .iter()
        .any(|needle| summary.contains(needle))
}

fn load_cached_calibration(
    path: &Path,
    fingerprint: &str,
    adapters: &[(i32, String)],
    auto: [bool; 2],
    now_unix: u64,
) -> Option<(Winners, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let entry: CalibrationCacheFile = serde_json::from_str(&text).ok()?;
    if entry.version != CALIBRATION_CACHE_VERSION || entry.fingerprint != fingerprint {
        return None;
    }
    if entry.saved_at_unix > now_unix.saturating_add(86_400)
        || now_unix.saturating_sub(entry.saved_at_unix) > CALIBRATION_CACHE_TTL_SECS
    {
        return None;
    }
    for i in 0..2 {
        if let Some(id) = entry.winners[i] {
            if !auto[i] || !adapters.iter().any(|(idx, _)| *idx == id) {
                return None;
            }
        }
    }
    Some((entry.winners, entry.summary))
}

fn save_cached_calibration(
    path: &Path,
    fingerprint: &str,
    winners: Winners,
    summary: &str,
    now_unix: u64,
) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let payload = CalibrationCacheFile {
        version: CALIBRATION_CACHE_VERSION,
        fingerprint: fingerprint.to_owned(),
        saved_at_unix: now_unix,
        winners,
        summary: summary.to_owned(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_err() {
        return;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::rename(&tmp, path);
    }
}

fn lower_current_thread_priority() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[derive(Clone, PartialEq)]
struct Request {
    models: PathBuf,
    files: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
    adapters: Vec<(i32, String)>,
    options: VisionOptions,
    yolo_thresholds: inference_selection::YoloCalibrationThresholds,
    auto: [bool; 2],
}

pub(super) struct Benchmark {
    request: Request,
    cache_path: PathBuf,
    fingerprint: String,
    result: OnceLock<Winners>,
    cancel: AtomicBool,
}

// Revalidate at calibration boundaries only. No hashing or I/O per frame.
fn model_stamp(root: &Path) -> Vec<(PathBuf, u64, Option<std::time::SystemTime>)> {
    let mut files = Vec::new();
    for dir in ["yolo", "v6", "v6_tiny"] {
        for entry in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    files.push((path, meta.len(), meta.modified().ok()));
                }
            }
        }
    }
    files.sort_unstable();
    files
}

#[test]
fn calibration_key_tracks_in_place_model_replacement() {
    let root = std::env::temp_dir().join(format!("calibration-{}", std::process::id()));
    let dir = root.join("yolo");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.onnx");
    std::fs::write(&path, b"old").unwrap();
    let old = model_stamp(&root);
    assert_eq!(model_stamp(&root), old);
    std::fs::write(&path, b"new-model").unwrap();
    assert_ne!(model_stamp(&root), old);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    std::fs::remove_dir(root).unwrap();
}

impl Benchmark {
    fn run(&self) -> (Winners, String) {
        if inference_selection::eligible_adapters().is_empty()
            || !v2_vision::ep_registration_available(Ep::Dml)
        {
            return ([None; 2], "[视觉] 没有可用的 DirectML 设备，自动模式使用 CPU".into());
        }
        let frame = match inference_selection::startup_sample() {
            Ok(frame) => frame,
            Err(e) => return ([None; 2], format!("[视觉] 测速样本读取失败，使用 CPU：{e}")),
        };
        let r = &self.request;
        let (y, o, message) = inference_selection::calibrate_with_thresholds(
            &r.models, &r.options, &frame, r.auto[0], r.auto[1], &self.cancel, r.yolo_thresholds,
        );
        ([y, o], message)
    }
}

pub(super) struct Plan {
    request: Request,
    cache_path: PathBuf,
    manual: [(Ep, Option<i32>); 2],
    pending: Option<Arc<Benchmark>>,
    winners: Winners,
}

impl Plan {
    pub fn new(cfg: &AppConfig, data_dir: &Path) -> Self {
        let runtime = &cfg.vision_runtime;
        let choices = [runtime.ep.as_str(), runtime.ocr_ep.as_str()];
        let options = VisionOptions {
            det_limit: cfg.ocr_perf.det_limit_side_length.max(0) as u32,
            line_reread: cfg.ocr_perf.line_reread,
            max_lines: 12,
            prefer_int8: cfg.ocr_perf.prefer_int8,
            tier: cfg.ocr_tier,
            low_cpu_impact: cfg.ocr_perf.desktop_smooth_mode,
            ..VisionOptions::default()
        };
        let models = resolve_models_dir(&runtime.models_dir, data_dir);
        let auto = choices.map(|s| !cfg.load_failed && s.eq_ignore_ascii_case("auto"));
        let (files, adapters) = if auto.contains(&true) {
            (model_stamp(&models), inference_selection::eligible_adapters().into_iter()
                .map(|a| (a.index, a.name.to_string())).collect())
        } else { (Vec::new(), Vec::new()) };
        Self {
            request: Request {
                models, files, adapters, options,
                yolo_thresholds: (&cfg.yolo).into(), auto,
            },
            cache_path: data_dir.join(CALIBRATION_CACHE_FILE),
            manual: choices.map(inference_selection::parse),
            pending: None,
            winners: [None; 2],
        }
    }

    /// Reuse one result per host and configuration. A changed tier/model, or
    /// switching from a pinned provider to auto, needs a fresh comparison.
    pub fn prepare(&mut self, state: &Arc<Mutex<HostState>>, allow_start: bool) {
        let _ = self.schedule(state, allow_start, false);
    }

    fn schedule(&mut self, state: &Arc<Mutex<HostState>>, allow_start: bool, manual: bool) -> Result<(), String> {
        if !self.request.auto.contains(&true) {
            return Err("请先保存至少一项自动推理设备设置".into());
        }
        let job = {
            let mut st = lock(state);
            if manual && (st.running || st.starting || st.stopping || st.rotation_owner.is_some() || st.collection.is_some()) {
                return Err("请等挂机、轮换或采集结束后再测速".into());
            }
            if let Some(current) = &st.calibration {
                if manual && current.result.get().is_none() {
                    return Err("后台正在测速，请稍后查看视觉日志".into());
                }
                if !manual && current.request == self.request {
                    self.pending = Some(Arc::clone(current));
                    return Ok(());
                }
                if !allow_start { return Ok(()); }
                current.cancel.store(true, Ordering::Release);
            } else if !allow_start {
                return Ok(());
            }
            let fingerprint = calibration_fingerprint(&self.request);
            if allow_start && !manual && v2_vision::check_runtime().is_ok() {
                if let Some((winners, _)) = load_cached_calibration(
                    &self.cache_path,
                    &fingerprint,
                    &self.request.adapters,
                    self.request.auto,
                    now_unix_secs(),
                )
                .filter(|(w, _)| {
                    !w.iter().any(Option::is_some) || v2_vision::ep_registration_available(Ep::Dml)
                }) {
                    let job = Arc::new(Benchmark {
                        request: self.request.clone(),
                        cache_path: self.cache_path.clone(),
                        fingerprint,
                        result: OnceLock::new(),
                        cancel: AtomicBool::new(false),
                    });
                    let _ = job.result.set(winners);
                    st.calibration = Some(Arc::clone(&job));
                    let label = |id: Option<i32>| id.map_or_else(|| "CPU".to_owned(), |i| format!("GPU {i}"));
                    st.push_log(
                        "info",
                        format!(
                            "[视觉] 复用上次测速结果（7天有效）：YOLO={} OCR={}",
                            label(winners[0]),
                            label(winners[1])
                        ),
                    );
                    drop(st);
                    self.pending = Some(job);
                    return Ok(());
                }
            }
            let job = Arc::new(Benchmark {
                request: self.request.clone(),
                cache_path: self.cache_path.clone(),
                fingerprint,
                result: OnceLock::new(),
                cancel: AtomicBool::new(false),
            });
            st.calibration = Some(Arc::clone(&job));
            job
        };
        self.pending = Some(Arc::clone(&job));
        let host = Arc::clone(state);
        let spawn = std::thread::Builder::new().name("vision-calibration".into()).spawn(move || {
            lower_current_thread_priority();
            // Never contend for the accelerator with a superseded benchmark.
            static SERIAL: Mutex<()> = Mutex::new(());
            let _permit = lock(&SERIAL);
            if job.cancel.load(Ordering::Acquire) { return; }
            if let Err(error) = v2_vision::check_runtime() {
                let mut st = lock(&host);
                if st.calibration.as_ref().is_some_and(|current| Arc::ptr_eq(current, &job)) {
                    // 不把运行库错误缓存成“CPU 胜出”，下次启动可在修复后重新测速。
                    st.calibration = None;
                    let _ = job.result.set([None; 2]);
                    if !job.cancel.load(Ordering::Acquire) {
                        st.push_log("warn", format!("[视觉] 无法测速：{error}"));
                    }
                }
                return;
            }
            let (winners, message) = job.run();
            let mut st = lock(&host);
            if !job.cancel.load(Ordering::Acquire) {
                if should_persist_calibration(&message) {
                    save_cached_calibration(
                        &job.cache_path,
                        &job.fingerprint,
                        winners,
                        &message,
                        now_unix_secs(),
                    );
                }
                let _ = job.result.set(winners);
                st.push_log("info", message);
            }
        });
        if let Err(e) = spawn {
            if let Some(job) = self.pending.take() { let _ = job.result.set([None; 2]); }
            lock(state).push_log("warn", format!("[视觉] 后台测速未启动，使用 CPU：{e}"));
            return Err(e.to_string());
        }
        Ok(())
    }

    /// Consume a completed benchmark once, at startup or between actions.
    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.pending else { return false };
        let Some(&winners) = job.result.get() else { return false };
        self.pending = None;
        self.winners = winners;
        self.winners.iter().any(Option::is_some)
    }

    pub fn pending(&self) -> bool { self.pending.is_some() }

    pub fn tier(&self) -> v2_core::config::OcrModelTier { self.request.options.tier }

    pub fn auto_gpu(&self) -> [bool; 2] {
        [0, 1].map(|i| self.request.auto[i] && self.winners[i].is_some())
    }

    fn providers(&self, cpu: [bool; 2]) -> (Ep, VisionOptions) {
        let [yolo, ocr] = [0, 1].map(|i| {
            if !self.request.auto[i] { return self.manual[i]; }
            match self.winners[i] {
                Some(id) if !cpu[i] => (Ep::Dml, Some(id)),
                _ => (Ep::Cpu, None),
            }
        });
        let mut opts = self.request.options.clone();
        opts.yolo_device = yolo.1;
        (opts.ocr_ep, opts.ocr_device) = ocr;
        (yolo.0, opts)
    }

    fn accepts_devices(
        &self, before: [Option<Ep>; 2], after: [Option<Ep>; 2],
        target: [bool; 2], previous: [bool; 2],
    ) -> bool {
        let auto = self.auto_gpu();
        // No change to the fallback mask means the startup benchmark just finished.
        let startup = target == previous;
        (0..2).all(|i| {
            if !auto[i] || (!startup && target[i] == previous[i]) {
                return before[i] == after[i];
            }
            after[i] == Some(if target[i] { Ep::Cpu } else { Ep::Dml })
        })
    }

    pub fn validate_replacement(
        &self, vision: &Vision, candidate: Vision, switching: bool,
        target: [bool; 2], previous: [bool; 2],
    ) -> Result<Vision, String> {
        if !candidate.has_ocr() || (vision.yolo.is_some() && candidate.yolo.is_none()) {
            return Err("重载后缺少必要模型".to_owned());
        }
        if switching {
            let before = [vision.yolo_ep, vision.ocr_ep];
            let after = [candidate.yolo_ep, candidate.ocr_ep];
            if !self.accepts_devices(before, after, target, previous) {
                return Err(format!("目标设备未生效，{}", candidate.ep_diagnostic()));
            }
        }
        Ok(candidate)
    }

    pub fn load(&self, cpu: [bool; 2]) -> Result<Vision, String> {
        let (ep, opts) = self.providers(cpu);
        BotEngine::load_vision_with_options(&self.request.models, ep.name(), opts)
            .map_err(|err| err.to_string())
    }
}

impl BotHost {
    pub(super) fn recalibrate(&self) -> Result<(), String> {
        Plan::new(&self.load_config(), &self.data_dir).schedule(&self.state, true, true)
    }

    pub(crate) fn start_inference_calibration(&self) {
        Plan::new(&self.load_config(), &self.data_dir).prepare(&self.state, true);
    }
}


/// Publish a coherent snapshot only after installing a session. Old inference
/// timings do not belong to a new device, even if it uses the same provider.
pub(super) fn publish(state: &mut HostState, vision: &Vision, adaptive_cpu: [bool; 2]) {
    state.ocr_tier_active = Some(match vision.ocr_tier() {
        v2_core::config::OcrModelTier::Tiny => "Tiny",
        v2_core::config::OcrModelTier::Small => "Small",
        _ => "未知",
    });
    state.inference_backend_active = Some(match (vision.yolo_ep, vision.ocr_ep) {
        (Some(y), Some(o)) if y != o => "混合",
        (None, Some(Ep::Dml)) => "DirectML",
        (None, Some(Ep::Cuda)) => "CUDA",
        _ => vision.effective_backend_label(),
    });
    let mut label = vision.device_summary();
    if adaptive_cpu.contains(&true) { label.push_str("（运行中自动降级）"); }
    state.inference_device_summary = Some(label);
    state.inference_threads_active = Some(vision.inference_threads_active());
    state.inference_fallback_cpu = vision.fell_back_to_cpu();
    state.yolo_inference_ms = None;
    state.ocr_inference_ms = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(yolo: &str, ocr: &str) -> Plan {
        let mut cfg = AppConfig::default();
        cfg.vision_runtime.ep = yolo.into();
        cfg.vision_runtime.ocr_ep = ocr.into();
        Plan::new(&cfg, Path::new("."))
    }

    fn prime(p: &Plan, result: Option<Winners>) -> Arc<Mutex<HostState>> {
        let mut state = HostState::default();
        let job = Arc::new(Benchmark {
            request: p.request.clone(),
            cache_path: p.cache_path.clone(),
            fingerprint: calibration_fingerprint(&p.request),
            result: OnceLock::new(),
            cancel: AtomicBool::new(false),
        });
        if let Some(value) = result { job.result.set(value).unwrap(); }
        state.calibration = Some(job);
        Arc::new(Mutex::new(state))
    }

    #[test]
    fn calibration_cache_validates_fingerprint_ttl_adapters_and_summary() {
        let dir = std::env::temp_dir().join(format!(
            "efootball-cal-cache-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(CALIBRATION_CACHE_FILE);
        let adapters = vec![(0, "RTX 5060".to_owned()), (1, "Intel Graphics".to_owned())];
        let fp = "abc123";
        let now = 1_800_000_000u64;

        save_cached_calibration(&path, fp, [Some(0), None], "[视觉] YOLO 选择 GPU 0 OCR 选择 CPU", now);
        assert_eq!(
            load_cached_calibration(&path, fp, &adapters, [true, true], now + 60),
            Some(([Some(0), None], "[视觉] YOLO 选择 GPU 0 OCR 选择 CPU".to_owned()))
        );
        // Wrong fingerprint, expired TTL, missing adapter, or non-auto slot invalidates cache.
        assert!(load_cached_calibration(&path, "other", &adapters, [true, true], now + 60).is_none());
        assert!(load_cached_calibration(&path, fp, &adapters, [true, true], now + CALIBRATION_CACHE_TTL_SECS + 1).is_none());
        assert!(load_cached_calibration(&path, fp, &[(1, "Intel Graphics".to_owned())], [true, true], now + 60).is_none());
        assert!(load_cached_calibration(&path, fp, &adapters, [false, true], now + 60).is_none());

        // Corrupt JSON is ignored cleanly.
        std::fs::write(&path, b"{not valid json").unwrap();
        assert!(load_cached_calibration(&path, fp, &adapters, [true, true], now + 60).is_none());

        // Incomplete or error summaries are never persisted.
        assert!(should_persist_calibration("[视觉] 逐帧测速(ms) YOLO 选择 GPU 0 OCR 选择 CPU"));
        assert!(!should_persist_calibration("[DirectML] CPU benchmark baseline unavailable"));
        assert!(!should_persist_calibration("[视觉] 已取消测速"));
        assert!(!should_persist_calibration("[视觉] OCR 测速未完成或结果不稳定；"));
        assert!(!should_persist_calibration("[视觉] 逐帧测速(ms) OCR[未测]"));
        assert!(!should_persist_calibration("[视觉] 未启用测速或没有可用显卡"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_recheck_does_not_cancel_a_live_job_or_disturb_running_tasks() {
        let mut p = plan("auto", "cpu");
        let state = prime(&p, None);
        assert!(p.schedule(&state, true, true).is_err());
        let job = lock(&state).calibration.clone().unwrap();
        job.result.set([None; 2]).unwrap();
        lock(&state).running = true;
        assert!(p.schedule(&state, true, true).is_err());
        assert!(!job.cancel.load(Ordering::Acquire));
    }

    #[test]
    fn startup_selection_does_not_depend_on_other_pinned_device() {
        for (y, o, expected) in [
            ("auto", "auto", (Ep::Dml, Some(1), Ep::Dml, Some(2))),
            ("dml:3", "auto", (Ep::Dml, Some(3), Ep::Dml, Some(2))),
            ("auto", "dml:4", (Ep::Dml, Some(1), Ep::Dml, Some(4))),
            ("auto", "dml", (Ep::Dml, Some(1), Ep::Dml, None)),
            ("cpu", "auto", (Ep::Cpu, None, Ep::Dml, Some(2))),
            ("auto", "cpu", (Ep::Dml, Some(1), Ep::Cpu, None)),
        ] {
            let mut p = plan(y, o);
            let winners = [0, 1].map(|i| p.request.auto[i].then_some(1 + i as i32));
            p.prepare(&prime(&p, Some(winners)), false);
            assert!(p.poll(), "{y} {o}");
            let (ep, opts) = p.providers([false; 2]);
            assert_eq!((ep, opts.yolo_device, opts.ocr_ep, opts.ocr_device), expected);
            let (ep, opts) = p.providers([true; 2]);
            assert_eq!((ep, opts.yolo_device), inference_selection::parse(y));
            assert_eq!((opts.ocr_ep, opts.ocr_device), inference_selection::parse(o));
        }
    }

    #[test]
    fn changed_yolo_cutoffs_do_not_reuse_a_previous_calibration() {
        let old = plan("auto", "auto");
        let state = prime(&old, Some([Some(1), None]));
        let mut cfg = AppConfig::default();
        cfg.vision_runtime.ep = "auto".into();
        cfg.vision_runtime.ocr_ep = "auto".into();
        cfg.yolo.classify_score = 0.61;
        let mut changed = Plan::new(&cfg, Path::new("."));
        assert_ne!(changed.request.yolo_thresholds, old.request.yolo_thresholds);
        assert_eq!(changed.request.yolo_thresholds.classify, 0.61);
        changed.prepare(&state, false);
        assert!(!changed.pending());
        assert!(!changed.poll());
        assert_eq!(changed.providers([false; 2]).0, Ep::Cpu);
    }

    #[test]
    fn failed_or_partial_switch_cannot_replace_a_working_session() {
        let mut p = plan("auto", "auto");
        p.winners = [Some(1), Some(2)];
        let cpu = Some(Ep::Cpu);
        let gpu = Some(Ep::Dml);
        let none = [false; 2];
        assert!(!p.accepts_devices([cpu; 2], [cpu, gpu], none, none));
        assert!(p.accepts_devices([cpu; 2], [gpu; 2], none, none));
        let yolo_cpu = [true, false];
        assert!(!p.accepts_devices([gpu; 2], [cpu; 2], yolo_cpu, none));
        assert!(p.accepts_devices([gpu; 2], [cpu, gpu], yolo_cpu, none));
        assert!(!p.accepts_devices([cpu, gpu], [cpu, gpu], none, yolo_cpu));
        assert!(p.accepts_devices([cpu, gpu], [gpu; 2], none, yolo_cpu));
    }

    #[test]
    fn late_result_is_consumed_once_and_changed_options_do_not_reuse_it() {
        let mut p = plan("auto", "auto");
        let state = prime(&p, None);
        p.prepare(&state, false);
        assert!(!p.poll());
        assert!(p.pending());
        assert_eq!(p.providers([false; 2]).0, Ep::Cpu);
        lock(&state).calibration.as_ref().unwrap().result.set([Some(1), None]).unwrap();
        assert!(p.poll());
        assert_eq!(p.auto_gpu(), [true, false]);
        assert!(!p.poll());
        let mut other = plan("auto", "auto");
        other.request.options.tier = v2_core::config::OcrModelTier::Small;
        other.prepare(&state, false);
        assert!(!other.pending());
        assert!(!other.poll());
        assert_eq!(other.providers([false; 2]).0, Ep::Cpu);
        let mut changed = plan("auto", "auto");
        changed.request.models.push("different");
        changed.prepare(&state, false);
        assert!(!changed.pending());
        let mut manual = plan("dml:2", "cpu");
        manual.prepare(&state, true);
        assert!(!manual.pending());
        assert_eq!(manual.providers([true; 2]).1.yolo_device, Some(2));
    }
}
