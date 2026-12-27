//! Offline ablation. Pass models_dir, candidate.onnx, classes.txt and tiny|small.
//! Append --ablate to drop classes individually and evaluate reduced sets.
//! Read image paths on stdin. No capture, input, or raw OCR text in the report.
use std::{
    env,
    error::Error,
    io::{self, BufRead},
    path::Path,
};
use v2_bot::{
    engine::BotEngine,
    match_brain::MatchBrain,
    popup_brain::PopupBrain,
    probes,
    scenarios::{
        classify_menu, stud,
        weekly::{classify_weekly, WeeklyScenario},
    },
    Observation,
};
use v2_core::config::OcrModelTier;
use v2_vision::{
    load_image_bgra, Ep, Frame, Vision, VisionOptions, YoloEngine, YOLO_CLASSES, YOLO_CLASSES_11,
    YOLO_CLASSES_16, YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let root = args.next().ok_or("models_dir")?;
    let candidate = args.next().ok_or("candidate.onnx")?;
    let labels = args.next().ok_or("classes.txt")?;
    let tier = match args.next().as_deref() {
        Some("tiny") => OcrModelTier::Tiny,
        Some("small") => OcrModelTier::Small,
        _ => return Err("expected tiny or small".into()),
    };
    let ablate = match args.next().as_deref() {
        Some("--ablate") => true,
        None => false,
        _ => return Err("unexpected argument".into()),
    };
    let cfg = v2_core::AppConfig {
        dry_run: true,
        ocr_tier: tier,
        ..Default::default()
    };
    let mut live = Vision::from_models_dir(
        &root,
        Ep::Cpu,
        VisionOptions {
            tier,
            ..Default::default()
        },
    )?;
    if !live.has_ocr() || live.ocr_tier() != tier {
        return Err("requested OCR tier unavailable".into());
    }
    let mut shadow = YoloEngine::new(&candidate, Some(&labels), 8, Ep::Cpu)?;
    let baseline = live.yolo.as_ref().ok_or("no baseline detector")?;
    let a = baseline.model_spec();
    let b = shadow.model_spec();
    if !(baseline.classes == YOLO_CLASSES_11 || baseline.classes == YOLO_CLASSES)
        || !(shadow.classes == YOLO_CLASSES_16 || shadow.classes == YOLO_CLASSES_11 || shadow.classes == YOLO_CLASSES)
        || (a.input_w, a.input_h, a.classes) != (640, 640, baseline.classes.len())
        || (b.input_w, b.input_h, b.classes) != (640, 640, shadow.classes.len())
    {
        return Err("incompatible model profiles".into());
    }
    println!("frame,source,menu,weekly,brain,action,stud,slot_pixel,slot_combined,arrow_pixel,arrow_combined,classes45,weekly_start,league_start");
    for (id, line) in io::stdin().lock().lines().enumerate() {
        let (bgra, w, h) = load_image_bgra(Path::new(&line?))?;
        let frame = Frame {
            w,
            h,
            bgra,
            stride: w * 4,
            dbg: String::new(),
        };
        let img = frame.as_bgra();
        let words = live.recognize(&img)?;
        let base = Observation {
            probes: probes::compute_screen_probes(&frame, &words),
            focused_hub_slot: probes::find_focused_slot(&frame),
            words,
            mostly_black: frame.mostly_black(),
            width: w,
            height: h,
            ..Default::default()
        };
        let score = YOLO_DEFAULT_SCORE_THRESH;
        let iou = YOLO_DEFAULT_IOU_THRESH;
        for (model, mut boxes) in [
            ("off", vec![]),
            ("official", live.detect(&img, score, iou)?),
            ("candidate", shadow.detect(&img, score, iou)?),
        ] {
            // vision-core already returns normalized boxes, irrespective of frame
            // resolution. Applying a second division destroys their geometry.
            boxes.retain(v2_bot::perception::valid_live_detect);
            let mut variants = vec![(model.to_owned(), 0x7ffu16)];
            if ablate && model != "off" {
                for c in 0..11 {
                    variants.push((format!("{model}-drop{c}"), 0x7ff ^ (1 << c)));
                }
                for (name, keep) in [
                    ("124", &[1, 2, 4][..]),
                    ("1245", &[1, 2, 4, 5]),
                    ("1245678", &[1, 2, 4, 5, 6, 7, 8]),
                    ("1245678910", &[1, 2, 4, 5, 6, 7, 8, 9, 10]),
                ] {
                    variants.push((
                        format!("{model}-keep{name}"),
                        keep.iter().fold(0u16, |bits, c| bits | (1 << c)),
                    ));
                }
            }
            if ablate {
                for mode in ["no-text", "no-pixels", "boxes-only"] {
                    variants.push((format!("{model}-{mode}"), 0x1ff));
                }
            }
            for (source, mask) in variants {
                let mut obs = base.clone();
                // Clone before any text caches are populated. Recompute hybrid
                // probes without OCR so they cannot leak hidden text evidence.
                let pixels = !(source.ends_with("-no-pixels") || source.ends_with("-boxes-only"));
                if source.ends_with("-no-text") || source.ends_with("-boxes-only") {
                    obs.words.clear();
                    if pixels {
                        obs.probes = probes::compute_screen_probes(&frame, &[]);
                    }
                }
                if !pixels {
                    obs.probes = Default::default();
                    obs.focused_hub_slot = None;
                }
                obs.detects = boxes
                    .iter()
                    .filter(|d| mask & (1 << d.c) != 0)
                    .cloned()
                    .collect();
                if pixels {
                    obs.popup_buttons = PopupBrain::find_buttons_with_frame(&obs, &frame);
                }
                let mut brain = MatchBrain::new();
                let page = brain.classify_with_probes(&obs, &obs.probes);
                let action = brain.decide_with_probes(&obs, &obs.probes);
                // Cold-start weekly dispatch is distinct from the generic brain.
                // Never carry state from one independent screenshot into the next.
                let mut weekly = BotEngine::new(cfg.clone());
                weekly.register(Box::new(WeeklyScenario::new()));
                let weekly_action = weekly.tick(&obs);
                let mut league = BotEngine::new(cfg.clone());
                league.register(Box::new(
                    v2_bot::scenarios::my_league::MyLeagueScenario::new(),
                ));
                let league_action = league.tick(&obs);
                let classes = obs
                    .detects
                    .iter()
                    .filter(|d| d.s >= 0.45)
                    .map(|d| d.c.to_string())
                    .collect::<Vec<_>>()
                    .join("|");
                println!(
                "{id},{source},{:?},{:?},{page:?},\"{:?}\",{:?},{},{},{:?},{:?},{classes},\"{weekly_action:?}\",\"{league_action:?}\"",
                classify_menu(&obs),
                classify_weekly(&obs),
                action,
                stud::classify_stud(&obs),
                obs.probes.stud_empty_skill_slot,
                stud::has_empty_skill_slot(&obs),
                obs.probes.swap.sort_arrow_up,
                stud::sort_arrow_up(&obs)
            );
            }
        }
    }
    Ok(())
}
