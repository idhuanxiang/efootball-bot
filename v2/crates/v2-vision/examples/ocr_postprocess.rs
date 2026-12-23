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
    let options = VisionOptions { ocr_ep, ocr_device, tier, ..Default::default() };
    let mut v = Vision::from_models_dir_with_threads(root.join("src/EfootballBot/models"), Ep::Cpu, options, 4)?;
    if v.ocr_ep != Some(ocr_ep) || v.ocr_tier() != tier { return Err("unexpected OCR fallback".into()); }
    println!("tier,backend,fixture,mode,iteration,total_us,reread_us,small_attempts,small_successes");
    for file in ["weekly_reward_done", "weekly_home_titani_done", "weekly_intro_vsai_body", "weekly_event_home"] {
        let (pixels, w, h) = load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData/weekly").join(format!("{file}.png")))?;
        let frame = Bgra { data: &pixels, w, h, stride: w*4 };
        let reference = format!("{:?}", v.recognize_frame(&frame, false)?);
        for (kind, incremental) in [("force", false), ("menu", true)] {
            for i in 0..=passes {
                let before = v.small_line_reviews();
                let begin = Instant::now();
                let words = v.recognize_frame(&frame, incremental)?;
                let elapsed = begin.elapsed().as_micros();
                if format!("{words:?}") != reference { return Err(format!("OCR changed on {file} {kind} {i}").into()); }
                let after = v.small_line_reviews();
                let reread = v.ocr_timings().unwrap().reread.as_micros();
                if i > 0 {
                    println!("{tier:?},{ocr_ep:?},{file},{kind},{i},{elapsed},{reread},{},{}",after.0-before.0,after.1-before.1);
                }
            }
        }
    }
    Ok(())
}
