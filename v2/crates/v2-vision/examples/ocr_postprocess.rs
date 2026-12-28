//! Short fixture replay for OCR post-processing and exact repeated menu reads.
//! No capture, input or network; optional tier and backend arguments.
use std::{error::Error, path::Path, time::Instant};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let args: Vec<_> = std::env::args().skip(1).collect();
    let tier = match args.first().map(String::as_str).unwrap_or("tiny") {
        "tiny" => OcrModelTier::Tiny,
        "small" => OcrModelTier::Small,
        _ => return Err("expected tiny|small".into()),
    };
    let (ocr_ep, ocr_device) = match args.get(1).map(String::as_str).unwrap_or("cpu") {
        "cpu" => (Ep::Cpu, None),
        s if s.starts_with("dml:") => (Ep::Dml, Some(s[4..].parse::<i32>()?)),
        _ => return Err("expected cpu|dml:N".into()),
    };
    let passes: usize = args.get(2).map_or(Ok(5), |s| s.parse())?;
    if !(1..=32).contains(&passes) { return Err("expected passes in 1..=32".into()); }
    let (dynamic, line_reread) = match args.get(3).map(String::as_str) {
        None => (false, false),
        Some("dynamic") => (true, false),
        Some("dynamic-lines") => (true, true),
        _ => return Err("expected optional dynamic or dynamic-lines mode".into()),
    };
    let options = VisionOptions { ocr_ep, ocr_device, tier, line_reread, ..Default::default() };
    let mut v = Vision::from_models_dir_with_threads(root.join("src/EfootballBot/models"), Ep::Cpu, options, 4)?;
    if v.ocr_ep != Some(ocr_ep) || v.ocr_tier() != tier { return Err("unexpected OCR fallback".into()); }
    println!("tier,backend,fixture,mode,iteration,total_us,reread_us,small_attempts,small_successes");
    for file in ["weekly_reward_done", "weekly_home_titani_done", "weekly_intro_vsai_body", "weekly_event_home"] {
        let (pixels, w, h) = load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/weekly").join(format!("{file}.png")))?;
        // Vary a small corner outside the weekly labels. Build independent
        // controls for every variant, including any resulting detector changes.
        let mut variants = vec![pixels];
        if dynamic {
            for level in [32, 112, 192] {
                let mut data = variants[0].clone();
                for row in data.chunks_exact_mut(w as usize * 4).take(24) {
                    let (pixels, _) = row.as_chunks_mut::<4>();
                    for pixel in pixels.iter_mut().take(32) {
                        pixel[..3].fill(level);
                    }
                }
                variants.push(data);
            }
        }
        let frames: Vec<_> = variants.iter().map(|data| Bgra { data, w, h, stride: w*4 }).collect();
        let mut references = Vec::new();
        for frame in &frames {
            references.push(format!("{:?}", v.recognize_frame(frame, false)?));
        }
        for (kind, incremental) in [("force", false), ("menu", true)] {
            let before_hits = v.ocr_cache_stats().unwrap().reread_hits;
            for i in 0..=passes {
                let index = i % frames.len();
                let before = v.small_line_reviews();
                let begin = Instant::now();
                let words = v.recognize_frame(&frames[index], incremental)?;
                let elapsed = begin.elapsed().as_micros();
                if format!("{words:?}") != references[index] { return Err(format!("OCR changed on {file} {kind} {i}").into()); }
                let after = v.small_line_reviews();
                let reread = v.ocr_timings().unwrap().reread.as_micros();
                if i > 0 {
                    println!("{tier:?},{ocr_ep:?},{file},{kind},{i},{elapsed},{reread},{},{}",after.0-before.0,after.1-before.1);
                }
            }
            if dynamic {
                let hits = v.ocr_cache_stats().unwrap().reread_hits - before_hits;
                eprintln!("{file} {kind} reread hits={hits}");
            }
        }
    }
    Ok(())
}
