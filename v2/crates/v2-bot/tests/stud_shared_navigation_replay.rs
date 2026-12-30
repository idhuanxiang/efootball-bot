//! Replay workshop page handoff using existing original screenshots, without
//! touching a game, device or transaction. Target modes are cold starts.
mod common;
use v2_bot::{engine::BotEngine, scenarios::stud::classify_stud};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
use std::path::Path;

#[test]
fn release_replay_stud_to_match_modules_focus_exit() {
    common::ensure_ort_dylib();
    let base=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let images=base.join("tests/EfootballBot.Tests/TestData/stud");
    let mut files:Vec<_>=std::fs::read_dir(&images).unwrap()
        .map(|e|e.unwrap().path()).filter(|p|p.extension().is_some_and(|e|e=="png"))
        .filter(|p|!p.file_name().unwrap().to_string_lossy().contains("slots_crop")).collect();
    files.sort();assert_eq!(files.len(),33);
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small]{
        let cfg=AppConfig{ocr_tier:tier,dry_run:false,..Default::default()};
        let mut vision=Vision::from_models_dir(base.join("src/EfootballBot/models"),Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
        let mut observations=std::collections::BTreeMap::new();
        for path in &files{
            let name=path.file_name().unwrap().to_string_lossy();
            let (bgra,w,h)=load_image_bgra(path).unwrap();
            let f=Frame{bgra,w,h,stride:w*4,dbg:name.to_string()};
            let mut perception=BotEngine::new(cfg.clone());
            let o=perception.observe(&f,&mut vision).unwrap();
            let index:u8=name.split('_').nth(1).unwrap().parse().unwrap();
            observations.insert(index,o.clone());

            for target in ["intl","intlweekly","intlladder"] {
                let mut e=BotEngine::new(cfg.clone());
                for s in v2_bot::scenarios::all_scenarios(){e.register(s);}
                assert!(e.set_active(target));let a=e.tick(&o);
                println!("ROUTE|{tier:?}|{name}|{target}|stud={:?}|page={}|action={a:?}|reason={:?}|back={}|popup={}",classify_stud(&o),e.last_page_label(),e.decision_code(),o.probes.back_only_footer,o.popup_buttons.len());
                match index {
                    1|2|12 => {}, // main-menu existing routes are kept, not workshop exits
                    9|10|11|32|33 => assert!(!a.is_confirm()&&!a.is_back(), "transaction/receipt must wait {target} {tier:?} {name} {a:?}"),
                    _ => {
                        assert!(a.is_back(), "ordinary workshop exit {target} {tier:?} {name} {a:?}");
                        assert!(!e.tick(&o).is_back(), "same screen must not repeat immediately");
                        for (variant, stale, ring) in [("stale",true,false),("ring",false,true)] {
                            let mut altered=o.clone();
                            altered.evidence_stale=stale;
                            altered.probes.corner_loading_spinner=ring;
                            altered.probes.corner_loading_verified=ring;
                            let mut guarded=BotEngine::new(cfg.clone());
                            for s in v2_bot::scenarios::all_scenarios(){guarded.register(s);}
                            assert!(guarded.set_active(target));
                            let action=guarded.tick(&altered);
                            assert!(!action.is_confirm()&&!action.is_back(),"{variant} {tier:?} {target} {name}: {action:?}");
                        }
                    }
                }

            }
        }
        // Same engine follows each real reverse route; no hard-coded key count.
        // Each positive screen independently grants exactly one Back.
        for target in ["intl","intlweekly","intlladder"] {
            for route in [vec![31,29,27,26,25,13,12],vec![22,17,16,15,13,12],vec![7,6,4,12]] {
                let mut e=BotEngine::new(cfg.clone());
                for s in v2_bot::scenarios::all_scenarios(){e.register(s);}
                assert!(e.set_active(target));
                for id in route {
                    let act=e.tick(observations.get(&id).unwrap());
                    if id!=12 {assert!(act.is_back(), "chain {tier:?} {target} stud_{id} {act:?}");}
                    else {assert!(!act.is_back(),"arrived main menu");}
                }
            }
        }
    }
}


/// A genuinely resampled frame, not simulated OCR.
#[test]
fn release_replay_stud_exit_low_resolution_never_confirms() {
    common::ensure_ort_dylib();
    let base=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let images=base.join("tests/EfootballBot.Tests/TestData/stud");
    let mut files:Vec<_>=std::fs::read_dir(&images).unwrap()
        .map(|e|e.unwrap().path()).filter(|p|p.extension().is_some_and(|e|e=="png"))
        .filter(|p|!p.file_name().unwrap().to_string_lossy().contains("slots_crop")).collect();
    files.sort();
    let mut failures=Vec::new();
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let cfg=AppConfig{ocr_tier:tier,dry_run:false,..Default::default()};
        let mut vision=Vision::from_models_dir(base.join("src/EfootballBot/models"),Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
        for path in &files {
            let name=path.file_name().unwrap().to_string_lossy();
            let index:u8=name.split('_').nth(1).unwrap().parse().unwrap();
            if matches!(index,1|2|12) { continue; }
            let (src,w,h)=load_image_bgra(path).unwrap();
            let (tw,th)=(640,360);
            let mut bgra=vec![0;(tw*th*4) as usize];
            for y in 0..th {
                for x in 0..tw {
                    let si=((y*h/th)*w*4+(x*w/tw)*4) as usize;
                    let di=((y*tw+x)*4) as usize;
                    bgra[di..di+4].copy_from_slice(&src[si..si+4]);
                }
            }
            let f=Frame{bgra,w:tw,h:th,stride:tw*4,dbg:name.to_string()};
            let mut p=BotEngine::new(cfg.clone());
            let o=p.observe(&f,&mut vision).unwrap();
            for target in ["intl","intlweekly","intlladder"] {
                let mut e=BotEngine::new(cfg.clone());
                for s in v2_bot::scenarios::all_scenarios(){e.register(s);}
                assert!(e.set_active(target));
                let action=e.tick(&o);
                println!("LOW|{tier:?}|{name}|{target}|stud={:?}|action={action:?}|reason={:?}",classify_stud(&o),e.decision_code());
                if action.is_confirm() || (matches!(index,9|10|11|32|33)&&action.is_back()) {
                    let failure=format!("{tier:?}|{name}|{target}|{action:?}");
                    println!("BAD|{failure}|words={:?}|probes={:?}",o.words,o.probes);
                    failures.push(failure);
                }
            }
        }
    }
    assert!(failures.is_empty(),"unsafe low-resolution workshop exits: {failures:?}");
}

/// Drives `StudScenario::step()` directly on real Tiny & Small screenshots to
/// verify P1-1 end-to-end: stripping 返回 or injecting stale/loading flags must
/// prevent Back even when raw other-module keywords appear in OCR.
#[test]
fn release_replay_stud_step_guards_real_frames() {
    use v2_bot::{scenarios::stud::StudScenario, Scenario};
    common::ensure_ort_dylib();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let root = base.join("tests/EfootballBot.Tests/TestData");
    let models = base.join("src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, dry_run: true, ..Default::default() };
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
        for name in ["weekly/weekly_events_list.png", "weekly/challenge_list.png"] {
            let (bgra, w, h) = load_image_bgra(&root.join(name)).unwrap();
            let f = Frame { bgra, w, h, stride: w * 4, dbg: name.into() };
            let mut p = BotEngine::new(cfg.clone());
            let obs = p.observe(&f, &mut vision).unwrap();
            // Stale frame and true loading ring must never Back through StudScenario::step().
            for variant in ["stale", "ring", "no_back"] {
                let mut altered = obs.clone();
                match variant {
                    "stale" => altered.evidence_stale = true,
                    "ring" => {
                        altered.probes.corner_loading_spinner = true;
                        altered.probes.corner_loading_verified = true;
                    }
                    "no_back" => {
                        let mut rebuilt = v2_bot::Observation {
                            words: altered.words.iter().filter(|w| !w.text.contains("返回")).cloned().collect(),
                            detects: altered.detects.clone(),
                            popup_buttons: altered.popup_buttons.clone(),
                            evidence_stale: altered.evidence_stale,
                            mostly_black: altered.mostly_black,
                            probes: altered.probes,
                            ..Default::default()
                        };
                        rebuilt.yolo_timed_out = altered.yolo_timed_out;
                        altered = rebuilt;
                    }
                    _ => unreachable!(),
                }
                let mut s = StudScenario::buy();
                let act = s.step(&altered, &cfg);
                assert!(!act.is_back() && !act.is_confirm(), "{tier:?} {name} {variant}: {act:?}");
            }
            if name == "weekly/challenge_list.png" {
                let mut s = StudScenario::buy();
                let act = s.step(&obs, &cfg);
                assert!(act.is_back(), "{tier:?} {name} clean frame should Back: {act:?}");
            }
        }
    }
}
