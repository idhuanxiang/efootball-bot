//! Line protocol used by training/model_gate.py. One UTF-8 image path per line.
use std::{
    error::Error,
    io::{self, BufRead, Read},
    path::Path,
};
use vision_core::{infer::{Ep, YoloEngine}, preproc::Bgra};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let model = args.next().ok_or("model")?;
    let (ep, adapter) = match args.next().as_deref() {
        Some("cpu") => (Ep::Cpu, None),
        Some("dml") => (Ep::Dml, None),
        Some(s) if s.starts_with("dml:") => {
            let id = s[4..].parse::<i32>()?;
            if id < 0 { return Err("negative adapter index".into()); }
            (Ep::Dml, Some(id))
        }
        _ => return Err("expected cpu, dml or dml:index".into()),
    };
    let score = args.next().ok_or("score")?.parse::<f32>()?;
    let iou = args.next().ok_or("iou")?.parse::<f32>()?;
    let default_classes = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/EfootballBot/models/yolo/classes.txt");
    let classes_arg = args.next();
    let (mut trace, mut stream) = (false, false);
    for flag in args {
        match flag.as_str() {
            "--timings" => trace = true,
            "--stream" => stream = true,
            _ => return Err(format!("unknown option: {flag}").into()),
        }
    }
    let classes_path = classes_arg
        .as_deref()
        .map(Path::new)
        .unwrap_or(default_classes.as_path());
    let mut engine = YoloEngine::new_on_adapter(&model, Some(classes_path.to_str().ok_or("classes")?), 8, ep, adapter)?
        .without_output_diagnostics();
    if !matches!((ep, engine.effective_ep), (Ep::Cpu, Ep::Cpu) | (Ep::Dml, Ep::Dml)) {
        return Err("backend fallback".into());
    }
    if trace {
        eprintln!("adapter={:?} stream={stream}", engine.adapter_name);
    }
    for line in io::stdin().lock().lines() {
        // Legacy captures include a PNG with a .jpg suffix.
        let file = line?;
        let mut signature = [0; 8];
        std::fs::File::open(&file)?.read_exact(&mut signature)?;
        let (pixels, w, h) = if signature == *b"\x89PNG\r\n\x1a\n" {
            vision_core::imgio::load_png_bgra(&file)?
        } else {
            v2_vision::load_image_bgra(Path::new(&file))?
        };
        let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
        // Keep the historical model-gate protocol. Streaming measures the
        // first run of every changed frame, with only session warmup.
        if !stream {
            engine.detect(&frame, score, iou)?;
        }
        let boxes = engine.detect(&frame, score, iou)?;
        if trace {
            eprintln!("stages,{},{},{}", engine.last_prep_ms, engine.last_infer_ms, engine.last_post_ms);
        }
        print!("frame {}", engine.last_ms);
        for b in boxes {
            print!(" {} {} {} {} {} {}", b.c, b.s, b.x, b.y, b.w, b.h);
        }
        println!();
    }
    Ok(())
}
