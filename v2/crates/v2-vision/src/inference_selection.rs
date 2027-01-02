//! Calibrate independent engines on changed, in-memory scenes without blocking input.
use super::{ Ep, Frame, Vision, VisionOptions};
use std::{path::Path, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

pub fn parse(s: &str) -> (Ep, Option<i32>) {
    if let Some(id) = s.strip_prefix("dml:").and_then(|n| n.parse::<i32>().ok()).filter(|i| (0..32).contains(i)) {
        return (Ep::Dml, Some(id));
    }
    if s.eq_ignore_ascii_case("auto") { return (Ep::Cpu, None); }
    (Ep::from_name(s), None)
}

pub fn deduplicate_adapters(mut adapters: Vec<super::DmlAdapter>) -> Vec<super::DmlAdapter> {
    adapters.retain(|a| !matches!(a.kind, "virtual" | "software"));
    adapters.sort_by_key(|a| (a.kind != "dedicated", a.index));
    let mut seen = Vec::<(String, &'static str)>::new();
    adapters.retain(|a| {
        let key = (a.name.trim().to_ascii_lowercase(), a.kind);
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    adapters
}

pub fn eligible_adapters() -> Vec<super::DmlAdapter> {
    deduplicate_adapters(super::dml_adapters())
}

/// No screen capture or input required during application startup.
pub fn startup_sample() -> std::io::Result<Frame> {
    let bytes = include_bytes!("../../../../tests/EfootballBot.Tests/TestData/weekly/weekly_event_home.png");
    decode_sample(bytes)
}

fn decode_sample(bytes: &[u8]) -> std::io::Result<Frame> {
    let (bgra, w, h) = vision_core::imgio::decode_png_bgra(bytes)?;
    Ok(Frame { bgra, w, h, stride: w * 4, dbg: "startup-calibration".into() })
}

const TIMED_ROUNDS: usize = 5;
const CPU_BASE_BUDGET: Duration = Duration::from_secs(12);
const ADAPTER_MEASURE_BUDGET: Duration = Duration::from_secs(12);
const OVERALL_CALIBRATION_CAP: Duration = Duration::from_secs(45);

fn phase_deadline(now: Instant, overall_until: Instant, budget: Duration) -> Instant {
    now.checked_add(budget)
        .map_or(overall_until, |end| end.min(overall_until))
}

#[test]
fn sustained_tail_is_costlier_than_isolated_peak() {
    let stable = Timing { median: 10., p95: 12., worst: 40., warmup_peak: 200. };
    assert!(stable.cost() < Timing { p95: 36., ..stable }.cost());
    assert_eq!(stable.cost(), Timing { warmup_peak: 0., ..stable }.cost());
}

#[derive(Clone, Copy)]
struct Timing {
    median: f64,
    p95: f64,
    worst: f64,
    warmup_peak: f64,
}

impl Timing {
    fn from_costs(mut costs: Vec<f64>, warmup_peak: f64) -> Self {
        costs.sort_by(f64::total_cmp);
        let n = costs.len();
        let median = (costs[(n - 1) / 2] + costs[n / 2]) / 2.;
        let p95 = costs[(n * 95).div_ceil(100) - 1];
        Self { median, p95, worst: costs[n - 1], warmup_peak }
    }

    // A fast median never offsets a materially worse tail or peak.
    // Keep the existing CPU safety margins and penalize stalls in ranking.
    fn cost(self) -> f64 {
        self.median + (self.p95 - self.median) / 3.0 + (self.worst - self.p95) / 6.0
    }

    fn wins(self, cpu: Self, incumbent: f64) -> bool {
        self.median < cpu.median * 0.9
            && self.p95 <= cpu.p95 * 1.10
            && self.worst <= cpu.worst * 1.10
            && self.cost() < incumbent
    }

    fn summary(self) -> String {
        format!("P50={:.1} P95={:.1} MAX={:.1} warm-up MAX={:.1}",
            self.median, self.p95, self.worst, self.warmup_peak)
    }
}

fn measure<T: Eq>(
    stop: &AtomicBool, until: Instant, scenes: usize, mut run: impl FnMut(usize) -> Option<T>,
) -> Option<(Vec<T>, Timing)> {
    if scenes == 0 { return None; }
    let active = || !stop.load(Ordering::Relaxed) && Instant::now() < until;
    let mut expected = Vec::with_capacity(scenes);
    let mut warmup_peak = 0.0_f64;
    for scene in 0..scenes {
        if !active() { return None; }
        let t = Instant::now();
        expected.push(run(scene)?);
        warmup_peak = warmup_peak.max(t.elapsed().as_secs_f64() * 1000.);
    }
    let mut costs = Vec::with_capacity(scenes * TIMED_ROUNDS);
    // Interleave different frames, forcing actual OCR rather than a cached menu.
    // Compare per-frame results to warmup and CPU, not just aggregate timings.
    for _ in 0..TIMED_ROUNDS {
        for (scene, expected_result) in expected.iter().enumerate() {
            if !active() {
                return None;
            }
            let t = Instant::now();
            if run(scene)? != *expected_result {
                return None;
            }
            costs.push(t.elapsed().as_secs_f64() * 1000.);
        }
    }
    if !active() { return None; }
    Some((expected, Timing::from_costs(costs, warmup_peak)))
}
/// The settings which affect actual model output and shared classification.
/// Include them in the host's calibration request identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YoloCalibrationThresholds {
    pub detection: f32,
    pub iou: f32,
    pub classify: f32,
}

impl From<&v2_core::config::YoloConfig> for YoloCalibrationThresholds {
    fn from(cfg: &v2_core::config::YoloConfig) -> Self {
        Self {
            // Match BotEngine's live detection fallback exactly.
            detection: if cfg.score_threshold > 0.0 { cfg.score_threshold as f32 }
                else { super::YOLO_DEFAULT_SCORE_THRESH },
            iou: if cfg.nms_iou > 0.0 { cfg.nms_iou as f32 }
                else { super::YOLO_DEFAULT_IOU_THRESH },
            classify: cfg.classify_score as f32,
        }
    }
}

pub fn calibrate(dir: &Path, options: &VisionOptions, frame: &Frame, y: bool, o: bool, stop: &AtomicBool)
    -> (Option<i32>, Option<i32>, String)
{
    calibrate_with_thresholds(dir, options, frame, y, o, stop,
        YoloCalibrationThresholds::from(&v2_core::config::YoloConfig::default()))
}

pub fn calibrate_with_thresholds(dir: &Path, options: &VisionOptions, frame: &Frame, y: bool, o: bool,
    stop: &AtomicBool, thresholds: YoloCalibrationThresholds)
    -> (Option<i32>, Option<i32>, String)
{
    if !(y || o) || stop.load(Ordering::Relaxed) { return (None, None, "[视觉] 已取消测速".into()); }
    let adapters = eligible_adapters();
    if adapters.is_empty() {
        return (None, None, "[视觉] 未启用测速或没有可用显卡".into());
    }
    let Ok(list) = decode_sample(include_bytes!("../../../../tests/EfootballBot.Tests/TestData/weekly/weekly_events_list.png")) else {
        return (None, None, "[视觉] 活动列表测速样本无法解码".into());
    };
    let yolo_samples = [frame.as_bgra(), list.as_bgra()];
    // Two additional compact real screenshots include a reward and a text-dense
    // item list. Add only ~278 KiB of bundled PNGs; no private captures.
    let Ok(reward) = decode_sample(include_bytes!("../../../../tests/EfootballBot.Tests/TestData/weekly/weekly_reward_done.png")) else {
        return (None, None, "[视觉] 奖励测速样本无法解码".into());
    };
    let Ok(items) = decode_sample(include_bytes!("../../../../tests/EfootballBot.Tests/TestData/myleague_items_user_1.png")) else {
        return (None, None, "[视觉] 物品测速样本无法解码".into());
    };
    let ocr_samples = [frame.as_bgra(), list.as_bgra(), reward.as_bgra(), items.as_bgra()];
    let overall_until = Instant::now() + OVERALL_CALIBRATION_CAP;
    let mut options = options.clone();
    options.yolo_device = None;
    options.ocr_device = None;
    options.ocr_ep = Ep::Cpu;
    let init = Instant::now();
    let Ok(mut cpu) = Vision::from_models_dir_for_calibration(dir, Ep::Cpu, options.clone()) else {
        return (None, None, "[DirectML] CPU benchmark baseline unavailable".into());
    };
    let cpu_init_ms = init.elapsed().as_secs_f64() * 1000.;
    let ocr_tier = cpu.ocr_tier();
    let yolo = |v: &mut Vision, scene: usize| {
        super::inference_evidence::yolo_signature(
            v.detect(&yolo_samples[scene], thresholds.detection, thresholds.iou).ok()?,
            thresholds.classify)
    };
    let ocr = |v: &mut Vision, scene: usize| {
        super::inference_evidence::ocr_signature(v.recognize_frame(&ocr_samples[scene], false).ok()?)
    };
    let cpu_until = phase_deadline(Instant::now(), overall_until, CPU_BASE_BUDGET);
    let y_base = y.then(|| measure(stop, cpu_until, yolo_samples.len(), |i| yolo(&mut cpu, i))).flatten();
    let o_base = o.then(|| measure(stop, cpu_until, ocr_samples.len(), |i| ocr(&mut cpu, i))).flatten();
    drop(cpu);
    let mut y_best = y_base.as_ref().map(|x| x.1.cost() * 0.9).unwrap_or(0.);
    let mut o_best = o_base.as_ref().map(|x| x.1.cost() * 0.9).unwrap_or(0.);
    let (mut yp, mut op) = (None, None);
    let display = |ms: Option<Timing>| ms.map_or_else(|| "未测".to_owned(), Timing::summary);
    let mut summary = format!("[视觉] 逐帧测速(ms) YOLO {}帧 / OCR {:?} {}帧 CPU init={:.1}; YOLO[{}] OCR[{}];",
        yolo_samples.len() * TIMED_ROUNDS, ocr_tier, ocr_samples.len() * TIMED_ROUNDS,
        cpu_init_ms, display(y_base.as_ref().map(|x| x.1)), display(o_base.as_ref().map(|x| x.1)));
    for a in adapters {
        if (y_base.is_none() && o_base.is_none()) || stop.load(Ordering::Relaxed) || Instant::now() >= overall_until { break; }
        options.yolo_device = Some(a.index);
        options.ocr_device = Some(a.index);
        options.ocr_ep = if o_base.is_some() { Ep::Dml } else { Ep::Cpu };
        let init = Instant::now();
        let Ok(mut gpu) = Vision::from_models_dir_for_calibration(dir, if y_base.is_some() { Ep::Dml } else { Ep::Cpu }, options.clone()) else { summary.push_str(&format!(" {} 初始化失败；", a.name)); continue; };
        summary.push_str(&format!(" {} init={:.1};", a.name, init.elapsed().as_secs_f64() * 1000.));
        if let Some(reason) = gpu.yolo.as_ref().and_then(|e|e.fallback_reason.as_ref()) { summary.push_str(&format!(" {} YOLO: {reason};", a.name)); }
        if let Some(reason) = &gpu.ocr_fallback_reason { summary.push_str(&format!(" {} OCR: {reason};", a.name)); }
        let adapter_until = phase_deadline(Instant::now(), overall_until, ADAPTER_MEASURE_BUDGET);
        if let Some((expected, baseline)) = &y_base {
            if gpu.yolo_ep == Some(Ep::Dml) {
                if let Some((got, ms)) = measure(stop, adapter_until, yolo_samples.len(), |i| yolo(&mut gpu, i)) {
                    if gpu.yolo_ep != Some(Ep::Dml) { summary.push_str(" YOLO 测速期间回落 CPU，跳过该设备；"); }
                    else {
                        summary.push_str(&format!(" {} YOLO[{}];", a.name, ms.summary()));
                        if got != *expected { summary.push_str(" YOLO 结果不一致，跳过该设备；"); }
                        else if ms.wins(*baseline, y_best) { y_best = ms.cost(); yp = Some(a.index); }
                        else { summary.push_str(" YOLO 延迟门槛或排序未胜出；"); }
                    }
                } else { summary.push_str(" YOLO 测速未完成或结果不稳定；"); }
            }
        }
        if let Some((expected, baseline)) = &o_base {
            if gpu.ocr_ep == Some(Ep::Dml) && gpu.ocr_tier() == ocr_tier {
                if let Some((got, ms)) = measure(stop, adapter_until, ocr_samples.len(), |i| ocr(&mut gpu, i)) {
                    if gpu.ocr_ep != Some(Ep::Dml) { summary.push_str(" OCR 测速期间回落 CPU，跳过该设备；"); }
                    else {
                        summary.push_str(&format!(" {} OCR[{}];", a.name, ms.summary()));
                        if got != *expected { summary.push_str(" OCR 结果不一致，跳过该设备；"); }
                        else if ms.wins(*baseline, o_best) { o_best = ms.cost(); op = Some(a.index); }
                        else { summary.push_str(" OCR 延迟门槛或排序未胜出；"); }
                    }
                } else { summary.push_str(" OCR 测速未完成或结果不稳定；"); }
            } else { summary.push_str(" OCR 后端或档位不匹配；"); }
        }
    }
    let label = |id: Option<i32>| id.map_or_else(|| "CPU".to_owned(), |i| format!("GPU {i}"));
    if y { summary.push_str(&format!(" YOLO 选择 {}", label(yp))); }
    if o { summary.push_str(&format!(" OCR 选择 {}", label(op))); }
    (yp, op, summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calibration_uses_the_live_yolo_settings_and_fallbacks() {
        let mut cfg = v2_core::config::YoloConfig::default();
        assert_eq!(YoloCalibrationThresholds::from(&cfg),
            YoloCalibrationThresholds { detection: 0.25, iou: 0.45, classify: 0.45 });
        cfg.score_threshold = 0.4;
        cfg.nms_iou = 0.6;
        cfg.classify_score = 0.61;
        assert_eq!(YoloCalibrationThresholds::from(&cfg),
            YoloCalibrationThresholds { detection: 0.4, iou: 0.6, classify: 0.61 });
        cfg.score_threshold = 0.0;
        cfg.nms_iou = -1.0;
        assert_eq!(YoloCalibrationThresholds::from(&cfg),
            YoloCalibrationThresholds { detection: 0.25, iou: 0.45, classify: 0.61 });
    }

    #[test]
    fn lower_median_cannot_hide_a_gpu_stall() {
        let cpu = Timing { median: 40., p95: 50., worst: 50., warmup_peak: 0. };
        assert!(!Timing { median: 20., p95: 90., worst: 90., warmup_peak: 0. }.wins(cpu, 36.));
        assert!(Timing { median: 20., p95: 45., worst: 45., warmup_peak: 0. }.wins(cpu, 36.));
        assert!(!Timing { median: 37., p95: 39., worst: 39., warmup_peak: 0. }.wins(cpu, 36.));
    }

    #[test]
    fn stable_adapter_beats_lower_median_with_a_spike_in_either_order() {
        let cpu = Timing { median: 40., p95: 50., worst: 50., warmup_peak: 0. };
        let spiky = Timing { median: 8., p95: 40., worst: 40., warmup_peak: 0. };
        let stable = Timing { median: 10., p95: 12., worst: 12., warmup_peak: 0. };
        assert!(stable.wins(cpu, spiky.cost()));
        assert!(!spiky.wins(cpu, stable.cost()));
        assert!(!Timing { median: 35., p95: 53., worst: 53., warmup_peak: 0. }.wins(cpu, 36.));
    }

    #[test]
    fn scene_tail_disqualifies_fast_small_ocr_and_warmup_is_separate() {
        // Reconstructed representative latencies from the local Small replay;
        // faster median, but three >575ms calls in twenty.
        let mut gpu_costs = vec![118.1; 17];
        gpu_costs.extend([576.67, 579.67, 604.77]);
        let gpu = Timing::from_costs(gpu_costs, 800.);
        let cpu = Timing::from_costs(vec![205.; 20], 1000.);
        assert_eq!(gpu.median, 118.1);
        assert_eq!(gpu.p95, 579.67);
        assert_eq!(gpu.worst, 604.77);
        assert!(!gpu.wins(cpu, cpu.median * 0.9));
        let stable = Timing::from_costs(vec![105.; 20], 1000.);
        assert!(stable.wins(cpu, cpu.median * 0.9));
        assert_eq!(stable.warmup_peak, 1000.);
    }

    #[test]
    fn candidate_and_cpu_use_the_same_cost_for_diverse_scene_ranking() {
        let mut cpu_costs = vec![20.; 15];
        cpu_costs.extend([200.; 5]);
        let cpu = Timing::from_costs(cpu_costs, 0.);
        let mut gpu_costs = vec![10.; 15];
        gpu_costs.extend([100.; 5]);
        let gpu = Timing::from_costs(gpu_costs, 0.);
        // Every measured scene is twice as fast, but natural scene variation
        // would reject it if we compared its tail-weighted cost to CPU median.
        assert!(!gpu.wins(cpu, cpu.median * 0.9));
        assert!(gpu.wins(cpu, cpu.cost() * 0.9));
    }
    #[test]
    fn interleaves_all_four_changed_scenes_and_preserves_per_frame_results() {
        let stop = AtomicBool::new(false);
        let mut order = Vec::new();
        let (result, _) = measure(&stop, Instant::now() + Duration::from_secs(1), 4, |i| {
            order.push(i);
            Some(i + 20)
        }).unwrap();
        assert_eq!(result, vec![20, 21, 22, 23]);
        assert_eq!(order, [0, 1, 2, 3].repeat(TIMED_ROUNDS + 1));
    }
    #[test]
    fn bundled_sample_and_unstable_measurements() {
        let sample = startup_sample().unwrap();
        assert_eq!(sample.bgra.len(), (sample.stride * sample.h) as usize);
        let stop = AtomicBool::new(false);
        let mut n = 0;
        assert!(measure(&stop, Instant::now() + Duration::from_secs(1), 2, |_| { n += 1; Some(n) }).is_none());
        stop.store(true, Ordering::Relaxed);
        assert!(measure(&stop, Instant::now() + Duration::from_secs(1), 2, |_| Some(1)).is_none());
    }

    #[test]
    fn parse_pinned_adapter_independently_of_cpu_or_auto() {
        assert_eq!(parse("dml:2"), (Ep::Dml, Some(2)));
        assert_eq!(parse("dml:-1"), (Ep::Cpu, None));
        assert_eq!(parse("auto"), (Ep::Cpu, None));
    }

    #[test]
    fn phase_deadline_caps_each_phase_without_exceeding_overall_limit() {
        let now = Instant::now();
        let overall = now + Duration::from_secs(20);
        assert_eq!(
            phase_deadline(now, overall, Duration::from_secs(12)),
            now + Duration::from_secs(12)
        );
        assert_eq!(
            phase_deadline(now, overall, Duration::from_secs(30)),
            overall
        );
    }

    #[test]
    fn deduplicate_adapters_keeps_first_dedicated_and_drops_duplicates() {
        let list = vec![
            super::super::DmlAdapter { index: 1, name: "Intel(R) Graphics".into(), kind: "integrated" },
            super::super::DmlAdapter { index: 0, name: "NVIDIA GeForce RTX 5060".into(), kind: "dedicated" },
            super::super::DmlAdapter { index: 2, name: "nvidia geforce rtx 5060 ".into(), kind: "dedicated" },
            super::super::DmlAdapter { index: 3, name: "Microsoft Basic Render Driver".into(), kind: "software" },
        ];
        let out = deduplicate_adapters(list);
        assert_eq!(out.iter().map(|a| a.index).collect::<Vec<_>>(), vec![0, 1]);
    }
}
