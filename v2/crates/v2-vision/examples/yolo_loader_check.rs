//! Exercise the production Vision loader on an explicit offline model directory.
//! Usage: yolo_loader_check <models_dir> <cpu|dml:index> <yolo|ocr> <score>
//! Image paths on stdin. No game, input hooks, config or packaged models are modified.
use std::{error::Error, io::{self, BufRead, Read}, path::Path};
use v2_vision::{Bgra, Ep, Vision, VisionOptions, YOLO_CLASSES_11};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or("models_dir")?;
    let (ep, device) = match args.next().as_deref() {
        Some("cpu") => (Ep::Cpu, None),
        Some(s) if s.starts_with("dml:") => {
            let d = s[4..].parse::<i32>()?;
            if d < 0 { return Err("negative adapter".into()); }
            (Ep::Dml, Some(d))
        }
        _ => return Err("expected cpu or dml:index".into()),
    };
    let expected = args.next().ok_or("expected yolo or ocr")?;
    if !matches!(expected.as_str(), "yolo" | "ocr") {
        return Err("expected yolo or ocr".into());
    }
    let score = args.next().ok_or("score threshold")?.parse::<f32>()?;
    if !(0.0..=1.0).contains(&score) || args.next().is_some() {
        return Err("invalid score or unexpected argument".into());
    }
    let options = VisionOptions { yolo_device: device, ..VisionOptions::default() };
    let mut vision = Vision::from_models_dir_with_threads(&dir, ep, options, 2)?;
    if expected == "ocr" {
        if vision.yolo_ep.is_some() || vision.ocr_ep.is_none() {
            return Err("expected OCR-only fallback".into());
        }
        return Ok(());
    }
    if vision.yolo_ep != Some(ep) {
        return Err(format!("expected YOLO {ep:?}, got {:?}", vision.yolo_ep).into());
    }
    for (id, expected) in YOLO_CLASSES_11.iter().enumerate() {
        assert_eq!(vision.class_name(id as i32), *expected);
    }
    assert_eq!(vision.class_name(YOLO_CLASSES_11.len() as i32), "<unk>");
    let mut count = 0;
    for path in io::stdin().lock().lines() {
        let path = path?;
        let mut signature = [0; 8];
        std::fs::File::open(&path)?.read_exact(&mut signature)?;
        let (pixels, w, h) = if signature == *b"\x89PNG\r\n\x1a\n" {
            vision_core::imgio::load_png_bgra(&path)?
        } else {
            v2_vision::load_image_bgra(Path::new(&path))?
        };
        let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
        let boxes = vision.detect(&frame, score, 0.45)?;
        print!("frame");
        for b in boxes {
            assert!((0..YOLO_CLASSES_11.len() as i32).contains(&b.c));
            print!(" {} {} {} {} {} {}", b.c, b.s, b.x, b.y, b.w, b.h);
        }
        println!();
        count += 1;
    }
    if count == 0 { return Err("at least one image required".into()); }
    Ok(())
}
