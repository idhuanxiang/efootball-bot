//! Offline deployed/candidate YOLO evidence. No app, pad or screen capture.
use std::{env, error::Error, path::Path};
use vision_core::{
    infer::{Ep, ModelPaths, YoloEngine},
    preproc::Bgra,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let profiles = args.by_ref().take(3).collect::<Vec<_>>();
    let device: i32 = args
        .next()
        .ok_or("expected 11, 10 and 9 model directories, DML index and frames")?
        .parse()?;
    let mut frames = Vec::new();
    for file in args {
        frames.push(v2_vision::load_image_bgra(Path::new(&file))?);
    }
    if frames.is_empty() {
        return Err("missing samples".into());
    }
    println!("classes,device,round,frame,ms,boxes");
    for (path, classes) in profiles.iter().zip([11, 10, 9]) {
        let p = ModelPaths::from_dir(path);
        for adapter in [None, Some(device)] {
            let ep = if adapter.is_some() { Ep::Dml } else { Ep::Cpu };
            let mut y = YoloEngine::new_on_adapter(
                p.yolo.as_deref().ok_or("model missing")?,
                p.classes.as_deref(),
                4,
                ep,
                adapter,
            )?
            .without_output_diagnostics();
            if y.effective_ep != ep || y.classes.len() != classes {
                return Err(format!("unexpected model or backend: {:?}", y.fallback_reason).into());
            }
            eprintln!("{classes} {ep:?} {:?}", y.adapter_name);
            for pass in 0..=3 {
                for (id, (data, w, h)) in frames.iter().enumerate() {
                    let f = Bgra {
                        data,
                        w: *w,
                        h: *h,
                        stride: w * 4,
                    };
                    let boxes = y.detect(&f, 0.25, 0.45)?;
                    if pass == 0 {
                        continue;
                    }
                    let mut row = Vec::new();
                    for d in boxes {
                        row.push(format!(
                            "{}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}",
                            y.classes[d.c as usize], d.s, d.x, d.y, d.w, d.h
                        ));
                    }
                    println!(
                        "{classes},{ep:?},{pass},{id},{:.4},{}",
                        y.last_ms,
                        row.join("|")
                    );
                }
            }
        }
    }
    Ok(())
}
