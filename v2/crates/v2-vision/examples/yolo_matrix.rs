//! Offline YOLO regression. Each measured row must match the warmed detector exactly.
use std::{error::Error, path::Path};
use vision_core::{infer::{Ep, ModelPaths, YoloEngine}, preproc::Bgra};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let paths = ModelPaths::from_dir(root.join("src/EfootballBot/models").to_str().ok_or("path")?);
    let mut engine = YoloEngine::new(paths.yolo.as_deref().ok_or("model")?,
        paths.classes.as_deref(), 8, Ep::Cpu)?.without_output_diagnostics();
    let mut files: Vec<_> = ["match_start_page.png", "inmatch_user_1.png", "inmatch_popup_tr.png",
        "difficulty_1.png", "itempage_inuse_1.png"].iter()
        .map(|name| root.join("tests/EfootballBot.Tests/TestData").join(name)).collect();
    files.extend(std::env::args_os().skip(1).map(std::path::PathBuf::from));
    println!("frame,pass,prep,infer,post,total,boxes,digest");
    for path in files {
        let (pixels, w, h) = v2_vision::load_image_bgra(&path)?;
        let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
        let mut reference = None;
        for pass in 0..=12 {
            let boxes = engine.detect(&frame, 0.25, 0.45)?;
            let mut digest = 0xcbf29ce484222325u64;
            for det in &boxes {
                for v in [det.c as u32, det.s.to_bits(), det.x.to_bits(), det.y.to_bits(), det.w.to_bits(), det.h.to_bits()] {
                    digest = (digest ^ u64::from(v)).wrapping_mul(0x100000001b3);
                }
            }
            if pass == 0 {
                reference = Some(digest);
                continue;
            }
            assert_eq!(reference, Some(digest), "changed detection on {path:?}");
            println!("{},{pass},{:.4},{:.4},{:.4},{:.4},{},{digest:016x}",
                path.file_name().unwrap().to_string_lossy(), engine.last_prep_ms, engine.last_infer_ms,
                engine.last_post_ms, engine.last_ms, boxes.len());
        }
    }
    Ok(())
}
