//! Line protocol used by training/model_gate.py. One UTF-8 image path per line.
use std::{
    error::Error,
    io::{self, BufRead, Read},
    path::Path,
};
use vision_svc::{infer::{Ep, YoloEngine}, preproc::Bgra};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let model = args.next().ok_or("model")?;
    let ep = match args.next().as_deref() {
        Some("cpu") => Ep::Cpu,
        Some("dml") => Ep::Dml,
        _ => return Err("expected cpu or dml".into()),
    };
    let score = args.next().ok_or("score")?.parse::<f32>()?;
    let iou = args.next().ok_or("iou")?.parse::<f32>()?;
    let default_classes = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/EfootballBot/models/yolo/classes.txt");
    let classes_arg = args.next();
    let classes_path = classes_arg
        .as_deref()
        .map(Path::new)
        .unwrap_or(default_classes.as_path());
    let mut engine = YoloEngine::new(&model, Some(classes_path.to_str().ok_or("classes")?), 8, ep)?
        .without_output_diagnostics();
    if !matches!((ep, engine.effective_ep), (Ep::Cpu, Ep::Cpu) | (Ep::Dml, Ep::Dml)) {
        return Err("backend fallback".into());
    }
    for line in io::stdin().lock().lines() {
        // Legacy captures include a PNG with a .jpg suffix.
        let file = line?;
        let mut signature = [0; 8];
        std::fs::File::open(&file)?.read_exact(&mut signature)?;
        let (pixels, w, h) = if signature == *b"\x89PNG\r\n\x1a\n" {
            vision_svc::imgio::load_png_bgra(&file)?
        } else {
            v2_vision::load_image_bgra(Path::new(&file))?
        };
        let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
        engine.detect(&frame, score, iou)?;
        let boxes = engine.detect(&frame, score, iou)?;
        print!("frame {}", engine.last_ms);
        for b in boxes {
            print!(" {} {} {} {} {} {}", b.c, b.s, b.x, b.y, b.w, b.h);
        }
        println!();
    }
    Ok(())
}
