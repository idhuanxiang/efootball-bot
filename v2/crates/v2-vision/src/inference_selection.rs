//! Compare both engines across two in-memory scenes before enabling automatic input.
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

#[derive(Clone, Copy)]
struct Timing {
    median: f64,
    worst: f64,
}

impl Timing {
    // Do not let a lower median hide a severe spike on either calibration scene.
    fn wins(self, cpu: Self, incumbent: f64) -> bool {
        self.median < incumbent && self.worst <= cpu.worst * 1.10
    }
}

fn measure<T: Eq>(stop: &AtomicBool, until: Instant, mut run: impl FnMut() -> Option<T>) -> Option<(T, Timing)> {
    if stop.load(Ordering::Relaxed) || Instant::now() >= until { return None; }
    let expected = run()?;
    let mut costs = [0.; 3];
    for cost in &mut costs {
        if stop.load(Ordering::Relaxed) || Instant::now() >= until { return None; }
        let t = Instant::now();
        if run()? != expected { return None; }
        *cost = t.elapsed().as_secs_f64() * 1000.;
    }
    costs.sort_by(f64::total_cmp);
    if stop.load(Ordering::Relaxed) || Instant::now() >= until { return None; }
    Some((expected, Timing { median: costs[1], worst: costs[2] }))
}

pub fn calibrate(dir: &Path, options: &VisionOptions, frame: &Frame, y: bool, o: bool, stop: &AtomicBool)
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
    let samples = [frame.as_bgra(), list.as_bgra()];
    let until = Instant::now() + Duration::from_secs(20);
    let mut options = options.clone();
    options.yolo_device = None;
    options.ocr_device = None;
    options.ocr_ep = Ep::Cpu;
    let Ok(mut cpu) = Vision::from_models_dir(dir, Ep::Cpu, options.clone()) else {
        return (None, None, "[DirectML] CPU benchmark baseline unavailable".into());
    };
    let yolo = |v: &mut Vision| samples.iter().map(|sample| {
        let mut classes: Vec<_> = v.detect(sample, 0.25, 0.45).ok()?.iter().map(|d| (d.c, (d.x * 32.).round() as i32, (d.y * 32.).round() as i32, (d.w * 32.).round() as i32, (d.h * 32.).round() as i32)).collect();
        classes.sort_unstable(); (!classes.is_empty()).then_some(classes)
    }).collect::<Option<Vec<_>>>();
    let ocr = |v: &mut Vision| samples.iter().map(|sample| {
        let mut words: Vec<_> = v.recognize_frame(sample, false).ok()?.into_iter().map(|w| (w.text, (w.x * 32.).round() as i32, (w.y * 32.).round() as i32,
            (w.w * 32.).round() as i32, (w.h * 32.).round() as i32)).collect();
        words.sort(); (!words.is_empty()).then_some(words)
    }).collect::<Option<Vec<_>>>();
    let y_base = y.then(|| measure(stop, until, || yolo(&mut cpu))).flatten();
    let o_base = o.then(|| measure(stop, until, || ocr(&mut cpu))).flatten();
    drop(cpu);
    let mut y_best = y_base.as_ref().map(|x| x.1.median * 0.9).unwrap_or(0.);
    let mut o_best = o_base.as_ref().map(|x| x.1.median * 0.9).unwrap_or(0.);
    let (mut yp, mut op) = (None, None);
    let display = |ms: Option<f64>| ms.map_or_else(|| "未测".to_owned(), |v| format!("{:.1}", v / samples.len() as f64));
    let mut summary = format!("[视觉] 双场景测速每帧中位耗时(ms) CPU YOLO={} OCR={};",
        display(y_base.as_ref().map(|x| x.1.median)), display(o_base.as_ref().map(|x| x.1.median)));
    for a in adapters {
        if (y_base.is_none() && o_base.is_none()) || stop.load(Ordering::Relaxed) || Instant::now() >= until { break; }
        options.yolo_device = Some(a.index);
        options.ocr_device = Some(a.index);
        options.ocr_ep = if o_base.is_some() { Ep::Dml } else { Ep::Cpu };
        let Ok(mut gpu) = Vision::from_models_dir(dir, if y_base.is_some() { Ep::Dml } else { Ep::Cpu }, options.clone()) else { continue; };
        if let Some(reason) = gpu.yolo.as_ref().and_then(|e|e.fallback_reason.as_ref()) { summary.push_str(&format!(" {} YOLO: {reason};", a.name)); }
        if let Some(reason) = &gpu.ocr_fallback_reason { summary.push_str(&format!(" {} OCR: {reason};", a.name)); }
        if let Some((expected, baseline)) = &y_base {
            if gpu.yolo_ep == Some(Ep::Dml) {
                if let Some((got, ms)) = measure(stop, until, || yolo(&mut gpu)) {
                    summary.push_str(&format!(" {} YOLO={:.1} (最慢批次均帧 {:.1});", a.name, ms.median / samples.len() as f64, ms.worst / samples.len() as f64));
                    if got != *expected { summary.push_str(" YOLO 结果不一致，跳过该设备；"); }
                    else if ms.wins(*baseline, y_best) { y_best = ms.median; yp = Some(a.index); }
                }
            }
        }
        if let Some((expected, baseline)) = &o_base {
            if gpu.ocr_ep == Some(Ep::Dml) {
                if let Some((got, ms)) = measure(stop, until, || ocr(&mut gpu)) {
                    summary.push_str(&format!(" {} OCR={:.1} (最慢批次均帧 {:.1});", a.name, ms.median / samples.len() as f64, ms.worst / samples.len() as f64));
                    if got != *expected { summary.push_str(" OCR 结果不一致，跳过该设备；"); }
                    else if ms.wins(*baseline, o_best) { o_best = ms.median; op = Some(a.index); }
                }
            }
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
    fn lower_median_cannot_hide_a_gpu_stall() {
        let cpu = Timing { median: 40., worst: 50. };
        assert!(!Timing { median: 20., worst: 90. }.wins(cpu, 36.));
        assert!(Timing { median: 20., worst: 45. }.wins(cpu, 36.));
        assert!(!Timing { median: 37., worst: 39. }.wins(cpu, 36.));
    }

    #[test]
    fn bundled_sample_and_unstable_measurements() {
        let sample = startup_sample().unwrap();
        assert_eq!(sample.bgra.len(), (sample.stride * sample.h) as usize);
        let stop = AtomicBool::new(false);
        let mut n = 0;
        assert!(measure(&stop, Instant::now() + Duration::from_secs(1), || { n += 1; Some(n) }).is_none());
        stop.store(true, Ordering::Relaxed);
        assert!(measure(&stop, Instant::now() + Duration::from_secs(1), || Some(1)).is_none());
    }

    #[test]
    fn parse_pinned_adapter_independently_of_cpu_or_auto() {
        assert_eq!(parse("dml:2"), (Ep::Dml, Some(2)));
        assert_eq!(parse("dml:-1"), (Ep::Cpu, None));
        assert_eq!(parse("auto"), (Ep::Cpu, None));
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
