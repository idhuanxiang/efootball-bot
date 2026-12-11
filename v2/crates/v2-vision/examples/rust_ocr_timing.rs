//! Offline timing for the OCR engine used by V2, including its usual rereads.
//! Usage: cargo run --release -p v2-vision --example rust_ocr_timing --
//!        <models_dir> <images_dir> <tiny|small> [passes=5]
//! Set ORT_DYLIB_PATH to the same runtime used by the build being compared.

use std::{error::Error, fs, hint::black_box, path::PathBuf, time::Instant};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !(3..=4).contains(&args.len()) {
        return Err("usage: rust_ocr_timing <models_dir> <images_dir> <tiny|small> [passes=5]".into());
    }
    let tier = match args[2].to_str() {
        Some("tiny") => OcrModelTier::Tiny,
        Some("small") => OcrModelTier::Small,
        _ => return Err("OCR tier must be tiny or small".into()),
    };
    let passes: usize = match args.get(3) {
        Some(n) => n.to_str().ok_or("passes must be UTF-8")?.parse()?,
        None => 5,
    };
    if !(1..=100).contains(&passes) {
        return Err("passes must be in 1..=100".into());
    }

    let mut paths: Vec<PathBuf> = fs::read_dir(&args[1])?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    paths.retain(|p| p.is_file() && p.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        ["png", "jpg", "jpeg"].iter().any(|ext| s.eq_ignore_ascii_case(ext))
    }));
    paths.sort();
    if paths.is_empty() {
        return Err("no PNG or JPEG input found".into());
    }

    let cold = Instant::now();
    let mut vision = Vision::from_models_dir(
        PathBuf::from(&args[0]), Ep::Cpu, VisionOptions { tier, ..VisionOptions::default() },
    )?;
    if !vision.has_ocr() || vision.ocr_tier() != tier {
        return Err("the requested OCR tier did not load; refusing to benchmark a fallback".into());
    }
    println!("{}; load={:.1} ms", vision.ep_diagnostic(), cold.elapsed().as_secs_f64() * 1000.0);
    let mut timings = Vec::new();
    for pass in 0..=passes {
        for path in &paths {
            let (pixels, w, h) = load_image_bgra(path)?;
            let image = Bgra { data: &pixels, w, h, stride: w.checked_mul(4).ok_or("invalid stride")? };
            let start = Instant::now();
            let words = black_box(vision.recognize(&image)?);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            if pass != 0 {
                timings.push(ms);
                println!("{pass}\t{ms:.3}\t{}\t{}", words.len(), path.display());
            }
        }
    }
    timings.sort_by(f64::total_cmp);
    let p95 = (timings.len() * 95).div_ceil(100) - 1;
    println!("samples={} p50_ms={:.3} p95_ms={:.3} (OCR only; not live capture or gameplay)",
        timings.len(), timings[timings.len() / 2], timings[p95]);
    Ok(())
}
