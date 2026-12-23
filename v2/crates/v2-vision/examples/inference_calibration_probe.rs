//! Bounded, offline calibration and paired YOLO/OCR measurement.
//! Reads public project fixtures only; never captures, sends input or starts the game.
use std::{error::Error, path::Path, sync::atomic::AtomicBool, time::Instant};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{inference_selection, load_image_bgra, Bgra, Ep, Vision, VisionOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let args: Vec<_> = std::env::args().skip(1).collect();
    let tier = match args.first().map(String::as_str).unwrap_or("tiny") {
        "tiny" => OcrModelTier::Tiny,
        "small" => OcrModelTier::Small,
        _ => return Err("expected tiny|small".into()),
    };
    let backend = args.get(1).map(String::as_str).unwrap_or("calibrate");
    let models = args.get(2).map(std::path::PathBuf::from).unwrap_or(root.join("src/EfootballBot/models"));
    let cfg = AppConfig::default();
    let mut options = VisionOptions {
        tier, det_limit: cfg.ocr_perf.det_limit_side_length.max(0) as u32,
        line_reread: cfg.ocr_perf.line_reread, max_lines: 12,
        prefer_int8: cfg.ocr_perf.prefer_int8, low_cpu_impact: cfg.ocr_perf.desktop_smooth_mode,
        ..Default::default()
    };
    if backend == "calibrate" {
        let sample = inference_selection::startup_sample()?;
        let clock = Instant::now();
        let (y, o, message) = inference_selection::calibrate(&models, &options, &sample,
            true, true, &AtomicBool::new(false));
        println!("tier={tier:?} elapsed_ms={} yolo={y:?} ocr={o:?} {message}", clock.elapsed().as_millis());
        return Ok(());
    }
    let (ep, adapter) = match backend {
        "cpu" => (Ep::Cpu, None),
        x if x.starts_with("dml:") => (Ep::Dml, Some(x[4..].parse::<i32>()?)),
        _ => return Err("expected calibrate|cpu|dml:N".into()),
    };
    options.ocr_ep = ep;
    options.ocr_device = adapter;
    options.yolo_device = adapter;
    let files = ["weekly/weekly_event_home.png", "weekly/weekly_events_list.png",
                 "weekly/weekly_reward_done.png", "myleague_items_user_1.png"];
    let frames = files.iter().map(|file| load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData").join(file)))
        .collect::<Result<Vec<_>, _>>()?;
    let start = Instant::now();
    let mut vision = Vision::from_models_dir(&models, ep, options)?;
    eprintln!("init_ms={} actual={} tier={:?}", start.elapsed().as_millis(), vision.device_summary(), vision.ocr_tier());
    if vision.ocr_ep != Some(ep) || vision.yolo_ep != Some(ep) || vision.ocr_tier() != tier {
        return Err("actual provider/tier changed".into());
    }
    println!("tier,provider,cycle,fixture,yolo_us,ocr_us,total_us,success,same");
    let mut expected = vec![None; frames.len()];
    for cycle in 0..=5 {
        for (i, (pixels, w, h)) in frames.iter().enumerate() {
            let frame = Bgra { data: pixels, w: *w, h: *h, stride: *w * 4 };
            let clock = Instant::now();
            let y = vision.detect(&frame, 0.25, 0.45);
            let y_us = clock.elapsed().as_micros();
            let clock_ocr = Instant::now();
            let o = vision.recognize_frame(&frame, false);
            let o_us = clock_ocr.elapsed().as_micros();
            let cost = clock.elapsed().as_micros();
            let success = y.is_ok() && o.is_ok();
            let got = format!("{y:?}{o:?}");
            if cycle == 0 && success { expected[i] = Some(got.clone()); }
            let same = expected[i].as_ref().is_some_and(|exp| *exp == got);
            println!("{tier:?},{backend},{cycle},{i},{y_us},{o_us},{cost},{success},{same}");
        }
    }
    Ok(())
}
