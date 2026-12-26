//! Offline YOLO regression. Each measured row must match the warmed detector exactly.
//! --models-dir isolates engine changes from changed weights; --semantic-gate checks
//! the actual public fixtures against independently reviewed UI expectations.
use std::{error::Error, path::{Path, PathBuf}};
use vision_core::{infer::{Detect, Ep, ModelPaths, YoloEngine}, preproc::Bgra};

const FIXTURES: [&str; 5] = ["match_start_page.png", "inmatch_user_1.png",
    "inmatch_popup_tr.png", "difficulty_1.png", "itempage_inuse_1.png"];

fn iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let w = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.0);
    let h = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    inter / (a[2] * a[3] + b[2] * b[3] - inter)
}

fn check_fixture(name: &str, boxes: &[Detect]) -> Result<(), String> {
    if name == FIXTURES[0] {
        // Manually read from the 1280x720 fixture: blue "Next" button at
        // (1000,648)..(1240,696). Do not derive truth from either model.
        let target = [1000.0 / 1280.0, 648.0 / 720.0, 240.0 / 1280.0, 48.0 / 720.0];
        let [d] = boxes else { return Err(format!("{name}: expected one confirm box, got {}", boxes.len())); };
        let rect = [d.x, d.y, d.w, d.h];
        let overlap = iou(rect, target);
        if d.c != 2 || !(0.55..=1.0).contains(&d.s)
            || !rect.iter().all(|v| v.is_finite()) || d.w <= 0.0 || d.h <= 0.0
            || !(0.75..=1.0).contains(&overlap) {
            return Err(format!("{name}: incorrect confirm detection (class={}, score={}, IoU={overlap})", d.c, d.s));
        }
    } else if FIXTURES[1..=2].contains(&name) {
        // Two live/replay football frames: strictly expect zero UI detections.
        if !boxes.is_empty() {
            return Err(format!("{name}: unexpected UI boxes: {boxes:?}"));
        }
    } else if FIXTURES[3..].contains(&name) {
        // Two UI screenshots: 11-class extended classes (5..=10: popup_panel,
        // button_focused, etc.) are expected; core classes (0..=4) must stay clean.
        let core: Vec<_> = boxes.iter().filter(|d| d.c <= 4).collect();
        if !core.is_empty() {
            return Err(format!("{name}: unexpected core UI boxes: {core:?}"));
        }
    } else {
        return Err(format!("no reviewed fixture expectation for {name}"));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut models = root.join("src/EfootballBot/models");
    let mut semantic_gate = false;
    let mut extra = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--models-dir" {
            models = PathBuf::from(args.next().ok_or("missing --models-dir value")?);
        } else if arg == "--semantic-gate" {
            semantic_gate = true;
        } else {
            extra.push(PathBuf::from(arg));
        }
    }
    if semantic_gate && !extra.is_empty() {
        return Err("semantic gate only accepts reviewed built-in fixtures".into());
    }
    let paths = ModelPaths::from_dir(models.to_str().ok_or("path")?);
    let mut engine = YoloEngine::new(paths.yolo.as_deref().ok_or("model")?,
        paths.classes.as_deref(), 8, Ep::Cpu)?.without_output_diagnostics();
    let mut files: Vec<_> = FIXTURES.iter()
        .map(|name| root.join("tests/EfootballBot.Tests/TestData").join(name)).collect();
    files.extend(extra);
    println!("frame,pass,prep,infer,post,total,boxes,digest");
    for path in files {
        let (pixels, w, h) = v2_vision::load_image_bgra(&path)?;
        let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
        let name = path.file_name().unwrap().to_string_lossy();
        let mut reference = None;
        for pass in 0..=12 {
            let boxes = engine.detect(&frame, 0.25, 0.45)?;
            if semantic_gate { check_fixture(&name, &boxes)?; }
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
            println!("{name},{pass},{:.4},{:.4},{:.4},{:.4},{},{digest:016x}",
                engine.last_prep_ms, engine.last_infer_ms,
                engine.last_post_ms, engine.last_ms, boxes.len());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn confirm() -> Detect {
        Detect { c: 2, s: 0.83, x: 1000.0 / 1280.0, y: 648.0 / 720.0,
            w: 240.0 / 1280.0, h: 48.0 / 720.0 }
    }
    #[test]
    fn semantic_gate_checks_truth_not_old_output_bits() {
        let a = confirm();
        assert!(check_fixture(FIXTURES[0], &[a.clone()]).is_ok());
        let mut b = a.clone();
        b.s = 0.95;
        b.x += 0.004;
        assert!(check_fixture(FIXTURES[0], &[b]).is_ok());
        assert!(check_fixture(FIXTURES[0], &[]).is_err());
        assert!(check_fixture(FIXTURES[0], &[a.clone(), a.clone()]).is_err());
        for invalid in [Detect { c: 1, ..a.clone() }, Detect { s: 0.549, ..a.clone() },
            Detect { s: f32::NAN, ..a.clone() }, Detect { x: 0.02, ..a.clone() },
            Detect { w: f32::NAN, ..a.clone() }, Detect { w: 0.0, ..a.clone() }] {
            assert!(check_fixture(FIXTURES[0], &[invalid]).is_err());
        }
        for name in &FIXTURES[1..] {
            assert!(check_fixture(name, &[]).is_ok());
            assert!(check_fixture(name, &[a.clone()]).is_err());
        }
        assert!(check_fixture("unreviewed.png", &[]).is_err());
    }
}
