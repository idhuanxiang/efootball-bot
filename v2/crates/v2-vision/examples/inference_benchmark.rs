//! Offline benchmark; reads explicit local frames, never opens the game.
use std::{error::Error, path::Path, time::Instant};
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};
use vision_core::infer::dml_adapters;

fn stats(mut v: Vec<f64>) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    (v[v.len()/2], v[(v.len()*95).div_ceil(100)-1])
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dynamic = args.iter().any(|x| x == "--dynamic");
    let cpu = args.iter().any(|x| x == "--cpu");
    let menu = args.iter().any(|x| x == "--menu");
    let args: Vec<_> = args.into_iter().filter(|x| !matches!(x.as_str(), "--dynamic" | "--cpu" | "--menu")).collect();
    let check_fallback = args.iter().any(|x| x=="--check-fallback");
    let args: Vec<String> = args.into_iter().filter(|x| x!="--check-fallback").collect();
    let candidates = dml_adapters();
    for a in &candidates { println!("adapter {} {} [{}]", a.index, a.name, a.kind); }
    let fixture_root = root.join("tests/EfootballBot.Tests/TestData");
    let defaults = ["weekly/weekly_event_home.png", "user_focus_go.png", "fulltime_user_1.png"]
        .map(|f| fixture_root.join(f));
    let paths: Vec<_> = if args.is_empty() { defaults.into() }
        else { args.iter().map(std::path::PathBuf::from).collect() };
    let frames = paths.iter().map(|p| load_image_bgra(p)).collect::<Result<Vec<_>,_>>()?;
    if check_fallback {
        let v = Vision::from_models_dir_with_threads(root.join("src/EfootballBot/models"), Ep::Dml,
            VisionOptions { yolo_device: Some(i32::MAX), ocr_device: Some(i32::MAX), ocr_ep: Ep::Dml, ..Default::default() }, 4)?;
        assert_eq!((v.yolo_ep, v.ocr_ep), (Some(Ep::Cpu), Some(Ep::Cpu)));
        assert!(v.ocr_fallback_reason.is_some() && v.yolo.as_ref().and_then(|e| e.fallback_reason.as_ref()).is_some());
        println!("{}", v.ep_diagnostic());
        return Ok(());
    }
    let mut baseline: Option<Vec<(Vec<usize>, Vec<String>)>> = None;
    for adapter in std::iter::once(None).chain(candidates.iter()
        .filter(|a| !cpu && !matches!(a.kind, "software" | "virtual")).map(Some)) {
        let device = adapter.map(|a| a.index);
        let ep = if device.is_some() { Ep::Dml } else { Ep::Cpu };
        let mut v = Vision::from_models_dir_with_threads(root.join("src/EfootballBot/models"), ep,
            VisionOptions { ocr_ep: ep, ocr_device: device, yolo_device: device,
                prefer_int8: false, ..Default::default() }, 4)?;
        println!("{}", v.ep_diagnostic());
        let mut y = Vec::new();
        let mut o = Vec::new();
        let mut checks = Vec::new();
        let mut digest = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        for i in 0..frames.len() {
            for n in 0..=12 {
                let idx = if dynamic { (i * 13 + n) % frames.len() } else { i };
                let (bytes, w, h) = &frames[idx];
                let frame = Bgra { data: bytes, w: *w, h: *h, stride: *w * 4 };
                let now = Instant::now();
                let boxes = v.detect(&frame, 0.35, 0.45)?;
                let yd = now.elapsed().as_secs_f64()*1000.;
                let now = Instant::now();
                let words = v.recognize_frame(&frame, menu)?;
                let od = now.elapsed().as_secs_f64()*1000.;
                format!("{boxes:?}{words:?}").hash(&mut digest);
                if n != 0 { y.push(yd); o.push(od); } else {
                    let mut ids: Vec<_> = boxes.iter().map(|d| d.c as usize).collect(); ids.sort();
                    let mut texts: Vec<_> = words.into_iter().map(|w| w.text).collect(); texts.sort();
                    checks.push((ids, texts));
                }
            }
        }
        println!("dynamic={dynamic} menu={menu} result_hash={:016x}", digest.finish());
        let (y50,y95) = stats(y); let (o50,o95) = stats(o);
        let equal = baseline.as_ref().map_or((checks.len(),checks.len()), |b| (
            checks.iter().zip(b).filter(|(l,r)|l.0==r.0).count(),
            checks.iter().zip(b).filter(|(l,r)|l.1==r.1).count()));
        println!("device={device:?} actual={:?}/{:?} YOLO p50={y50:.2} p95={y95:.2} OCR p50={o50:.2} p95={o95:.2} detection classes match={}/{} OCR text match={}/{}",
            v.yolo_ep,v.ocr_ep,equal.0,checks.len(),equal.1,checks.len());
        if baseline.is_none() { baseline = Some(checks); }
    }
    Ok(())
}
