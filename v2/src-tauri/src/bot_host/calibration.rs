use super::{lock, resolve_models_dir, BotHost};
use std::{path::PathBuf, sync::{OnceLock, atomic::AtomicBool}};
use v2_core::AppConfig;
use v2_vision::{VisionOptions, inference_selection};

struct Selection {
    models: PathBuf,
    options: VisionOptions,
    yolo: Option<i32>,
    ocr: Option<i32>,
}

static SELECTED: OnceLock<Selection> = OnceLock::new();

pub(super) fn options(cfg: &AppConfig) -> VisionOptions {
    VisionOptions {
        det_limit: cfg.ocr_perf.det_limit_side_length.max(0) as u32,
        line_reread: cfg.ocr_perf.line_reread,
        max_lines: 12,
        prefer_int8: cfg.ocr_perf.prefer_int8,
        tier: cfg.ocr_tier,
        low_cpu_impact: cfg.ocr_perf.desktop_smooth_mode,
        ..VisionOptions::default()
    }
}

pub(super) fn selected(models: &std::path::Path, options: &VisionOptions) -> Option<(Option<i32>, Option<i32>)> {
    let s = SELECTED.get()?;
    (s.models == models && s.options == *options).then_some((s.yolo, s.ocr))
}

impl BotHost {
    pub(crate) fn start_inference_calibration(&self) {
        let cfg = self.load_config();
        let y = cfg.vision_runtime.ep.eq_ignore_ascii_case("auto");
        let o = cfg.vision_runtime.ocr_ep.eq_ignore_ascii_case("auto");
        if cfg.load_failed || !(y || o) { return; }
        let models = resolve_models_dir(&cfg.vision_runtime.models_dir, &self.data_dir);
        let options = options(&cfg);
        let state = self.state.clone();
        let spawn = std::thread::Builder::new().name("vision-calibration".into()).spawn(move || {
            let (yolo, ocr, message) = if inference_selection::eligible_adapters().is_empty() || !v2_vision::ep_registration_available(v2_vision::Ep::Dml) {
                (None, None, "[视觉] 没有可用的 DirectML 设备，自动模式使用 CPU".to_owned())
            } else {
                match inference_selection::startup_sample() {
                    Ok(frame) => inference_selection::calibrate(&models, &options, &frame, y, o, &AtomicBool::new(false)),
                    Err(e) => (None, None, format!("[视觉] 测速样本读取失败，使用 CPU：{e}")),
                }
            };
            let _ = SELECTED.set(Selection { models, options, yolo, ocr });
            lock(&state).push_log("info", message);
        });
        if let Err(e) = spawn {
            lock(&self.state).push_log("warn", format!("[视觉] 后台测速未启动，使用 CPU：{e}"));
        }
    }
}
