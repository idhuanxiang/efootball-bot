//! Release-mode OCR replay with labelled game fields and optional incremental reuse.
//! cargo run --release -p v2-vision --example ocr_regression -- tiny 5 [incremental]
use std::{error::Error, path::Path, time::Instant};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};

const CASES: &[(&str, &[&str])] = &[
    ("difficulty_2.png", &["选择赛事等级", "新手", "标准", "超级球星", "传奇"]),
    ("matchhub_after_category_exit.png", &["比赛", "锦标赛", "活动"]),
    ("user_focus_go.png", &["比赛记录", "赛程表", "前往比赛", "兑换积分", "赛季纪录"]),
    ("user_focus_points.png", &["比赛记录", "赛程表", "前往比赛", "兑换积分", "赛季纪录"]),
    ("weekly/weekly_event_home.png", &["总活动积分", "前往比赛", "活动设置", "比赛历史"]),
    ("weekly/wk_difficulty_focus.png", &["选择赛事等级", "业余", "标准", "职业", "顶尖球员", "传奇"]),
];

// Long-run mode never opens a capture device or sends input. Alternate two models across real
// menus, run a fresh control every third frame and fail on any output change.
fn soak(seconds: u64) -> Result<(), Box<dyn Error>> {
    use std::time::Duration;
    if !(1..=86400).contains(&seconds) { return Err("expected 1..86400 seconds".into()); }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    let mut engines = Vec::new();
    let mut frames = Vec::new();
    for (name, _) in CASES {
        frames.push(load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData").join(name))?);
    }
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut engine = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() })?;
        assert_eq!(engine.ocr_tier(), tier);
        let mut reference = Vec::new();
        for (pixels, w, h) in &frames {
            let img = Bgra { data: pixels, w: *w, h: *h, stride: w*4 };
            reference.push(format!("{:?}", engine.recognize(&img)?));
        }
        engines.push((engine, reference));
    }
    let start = Instant::now();
    let mut n = 0usize;
    let mut window = Vec::new();
    println!("elapsed_s,frames,p50_us,p95_us,max_us,status");
    while start.elapsed() < Duration::from_secs(seconds) {
        let iteration = Instant::now();
        let i = (n / 6) % frames.len();
        let (engine, reference) = &mut engines[n % 2];
        let (pixels, w, h) = &frames[i];
        let img = Bgra { data: pixels, w: *w, h: *h, stride: w*4 };
        let words = engine.recognize_frame(&img, n % 6 >= 2)?;
        window.push(iteration.elapsed().as_micros());
        if format!("{words:?}") != reference[i] {
            return Err(format!("frame {n}: {:?} {}", engine.ocr_tier(), CASES[i].0).into());
        }
        n += 1;
        if n == 1 || n.is_multiple_of(60) {
            window.sort_unstable();
            println!("{},{n},{},{},{},running", start.elapsed().as_secs(), window[window.len()/2],
                window[(window.len()*95).div_ceil(100)-1], window.last().unwrap());
            window.clear();
        }
        std::thread::sleep(Duration::from_secs(1).saturating_sub(iteration.elapsed()));
    }
    println!("{},{n},,,,complete", start.elapsed().as_secs());
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|v| v == "soak") {
        return soak(args.get(1).ok_or("missing duration in seconds")?.parse()?);
    }
    let tier = match args.first().map(String::as_str) {
        Some("tiny") => OcrModelTier::Tiny,
        Some("small") => OcrModelTier::Small,
        _ => return Err("expected tiny or small".into()),
    };
    let passes: usize = args.get(1).map(String::as_str).unwrap_or("5").parse()?;
    let incremental = args.get(2).is_some_and(|v| v == "incremental");
    if !(1..=10000).contains(&passes) { return Err("invalid pass count".into()); }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu,
        VisionOptions { tier, ..Default::default() })?;
    assert_eq!(vision.ocr_tier(), tier);
    let mut failed = false;
    println!("tier,incremental,fixture,pass,total_us,pre_us,det_us,boxes_us,rec_us,recheck_us,lines,reused,hits,expected,identical");
    for &(file, labels) in CASES {
        let (mut pixels, w, h) = load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData").join(file))?;
        let stride = w * 4;
        let mut reference = [String::new(), String::new()];
        // Alternate two frames differing in one corner; both have an uncached reference.
        for pass in 0..passes+2 {
            pixels[0] ^= 1;
            let img = Bgra { data: &pixels, w, h, stride };
            let start = Instant::now();
            let words = vision.recognize_frame(&img, incremental && pass >= 2)?;
            let us = start.elapsed().as_micros();
            let t = vision.ocr_timings().unwrap();
            let output = format!("{words:?}");
            if pass < 2 { reference[pass] = output; continue; }
            let same = output == reference[pass % 2];
            let hits = labels.iter().filter(|&&label| words.iter().any(|w| w.text.trim() == label)).count();
            // Compare labels without leading or trailing OCR whitespace.
            failed |= !same || hits != labels.len();
            println!("{tier:?},{incremental},{file},{},{us},{},{},{},{},{},{},{},{hits},{},{same}",
                pass - 1, t.preprocess.as_micros(), t.detect.as_micros(), t.boxes.as_micros(),
                t.recognize.as_micros(), t.reread.as_micros(), t.lines, t.cached, labels.len());
        }
    }
    if failed { return Err("field or parity failure".into()); }
    Ok(())
}
