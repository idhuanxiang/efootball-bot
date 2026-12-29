//! Offline counterfactual audit of the corner loading probe. Never drives a pad.
//! The ignored audit is diagnostic, not a claim that every cross-scenario cold start is valid.
mod common;
use std::path::{Path, PathBuf};
use v2_bot::{engine::BotEngine, probes::compute_screen_probes, Observation};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

fn images(root: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(root).expect("fixture root") {
        let path = entry.expect("fixture entry").path();
        if path.is_dir() { images(&path, files); }
        else if path.extension().and_then(|s| s.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")) { files.push(path); }
    }
}
fn frame(path: &Path) -> Frame {
    let (bgra,w,h) = load_image_bgra(path).expect("fixture decode");
    Frame { bgra,w,h,stride:w*4,dbg:String::new() }
}
fn scale_640(frame: &Frame) -> Frame {
    let w = 640; let h = frame.h * w / frame.w;
    let mut bgra = vec![0; (w*h*4) as usize];
    for y in 0..h { for x in 0..w {
        let sy = y * frame.h / h; let sx = x * frame.w / w;
        let src = (sy*frame.stride + sx*4) as usize;
        let dst = ((y*w+x)*4) as usize;
        bgra[dst..dst+4].copy_from_slice(&frame.bgra[src..src+4]);
    }}
    Frame { w,h,stride:w*4,bgra,dbg:String::new() }
}
fn configured(tier: OcrModelTier) -> AppConfig {
    let mut cfg=AppConfig { ocr_tier:tier, dry_run:false, ..Default::default() };
    cfg.my_league.buy_exp_boost=true; cfg.my_league.exp_boost_level="4x".into();
    cfg
}
fn engine(cfg: &AppConfig, mode: &str) -> BotEngine {
    let mut e=BotEngine::new(cfg.clone());
    for s in v2_bot::scenarios::all_scenarios(){e.register(s);}
    assert!(e.set_active(mode)); e
}
fn cold(cfg: &AppConfig, mode: &str, o: &Observation, spin: bool) -> (String,String,String) {
    let mut e=engine(cfg,mode);let mut o=o.clone();o.probes.corner_loading_spinner=spin || o.probes.corner_loading_verified;
    let a=e.tick(&o);(e.last_page_label().into(),format!("{a:?}"),e.decision_code().unwrap_or("-").into())
}
// Multiple independent cold observations and a same-engine alternating sequence
// are counterfactual decision tests (tick emits decisions only, no game input).
#[test]
#[ignore = "explicit multi-frame offline audit; optional EFB_SPINNER_PRIVATE fixture root"]
fn spinner_counterfactual_real_frames() {
    common::ensure_ort_dylib();
    let root=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let public=root.join("tests/EfootballBot.Tests/TestData");
    let models=root.join("src/EfootballBot/models");
    let mut roots=vec![("public",public)];
    if let Some(private)=std::env::var_os("EFB_SPINNER_PRIVATE") { roots.push(("private",PathBuf::from(private))); }
    let controls=["boot_splash_loading.png","boot_splash.png","payment_confirm.png","boot_abandoned_popup.png","inbox_popup.png","login_bonus_popup.png","postmatch_popup_1.png","postmatch_popup_2.png","fulltime_user_1.png","weekly_reward_done.png","weekly_intro.png","purchase.png","replace.png","four.png","track.png","reward.png"];
    let mut selected=Vec::new();let mut total=0;let mut flagged=0;let mut verified=0;
    for (group,folder) in &roots {
        let mut files=Vec::new();images(folder,&mut files);files.sort();
        for path in files {
            let f=frame(&path);if f.w<100 || f.h<100 {continue;}
            total+=1;let probes=compute_screen_probes(&f,&[]);let spin=probes.corner_loading_spinner;verified+=usize::from(probes.corner_loading_verified);
            flagged+=usize::from(spin);
            let name=path.file_name().unwrap().to_string_lossy();
            if spin || controls.contains(&name.as_ref()) {
                selected.push((*group,path.strip_prefix(folder).unwrap().to_string_lossy().replace('\\',"/"),path,spin));
            }
        }
    }
    println!("AUDIT_CORPUS count={total} raw_flagged={flagged} verified={verified} selected={}", selected.len());
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let cfg=configured(tier);
        let mut vision=Vision::from_models_dir(&models,Ep::Cpu,VisionOptions {tier, ..Default::default()}).expect("vision");
        assert_eq!(vision.ocr_tier(),tier);
        for (group,name,path,raw_spin) in &selected {
            if std::env::var("EFB_SPINNER_TARGET").is_ok_and(|target| !name.contains(&target)) { continue; }
            let f=frame(path);
            let mut variants=vec![("original",f)];
            if name.contains("campaign_grid") || name.contains("playing_style_campaign") || name.ends_with("stud_11_post_acquire_detail.png") || name.ends_with("challenge_settings.png") || name=="auto.png" || name=="flexible.png" || name.ends_with("matchhub_after_category_exit.png") {
                variants.push(("scaled640",scale_640(&variants[0].1)));
            }
            for (variant,f) in variants {
                let mut perception=BotEngine::new(cfg.clone());
                let o=perception.observe(&f,&mut vision).expect("real observe");
                let spin=o.probes.corner_loading_spinner;
                let mut modes=vec!["intl","intlweekly","intlladder"];
                if name.starts_with("stud/") || name.starts_with("intlboot/") || name=="contract.png" {modes.push("intlstudtrain");modes.push("intlstudbuy");}
                for mode in modes {
                    let a=cold(&cfg,mode,&o,true);let b=cold(&cfg,mode,&o,false);
                    for _ in 0..2 {assert_eq!(cold(&cfg,mode,&o,true),a,"repeat on {name} {mode} {tier:?}");assert_eq!(cold(&cfg,mode,&o,false),b,"repeat off {name} {mode} {tier:?}");}
                    let expected_safe = (mode == "intlstudtrain" && name.ends_with("stud_11_post_acquire_detail.png")
                        && (variant == "original" || tier == OcrModelTier::Small))
                        || ((*group == "private") && (name=="reward.png" || name=="track.png")
                        && matches!(mode,"intl" | "intlladder"));
                    if expected_safe {
                        assert_eq!(a,b,"verified safe page must not depend on weak corner: {name} {mode} {tier:?}");
                        assert!(a.1.contains("Confirm"),"verified safe page must advance: {name} {mode} {tier:?}");
                        assert!(!o.probes.corner_loading_verified);
                    }
                    if a!=b || mode=="intl" {
                        println!("AUDIT|{tier:?}|{group}|{name}|{variant}|{mode}|raw={raw_spin}|probe={spin}|on={:?}|off={:?}",a,b);
                    }
                    if a!=b || mode=="intlstudtrain" || (mode=="intl" && (name=="reward.png" || name=="track.png")) {
                        let seq=|flags:&[bool]| {
                            let mut e=engine(&cfg,mode);flags.iter().map(|&s| {let mut x=o.clone();x.probes.corner_loading_spinner=s || x.probes.corner_loading_verified;format!("{:?}",e.tick(&x))}).collect::<Vec<_>>()
                        };
                        let flicker=seq(&[true,false,true,false,true,false]);let no_spin=seq(&[false;6]);
                        if expected_safe {
                            assert_eq!(flicker,no_spin,"alternating weak evidence: {name} {mode} {tier:?}");
                            assert_eq!(flicker.iter().filter(|a| a.contains("Confirm")).count(),1,"same frame must not repeatedly confirm");
                        }
                        println!("ALTER|{tier:?}|{group}|{name}|{variant}|{mode}|flicker={flicker:?}|control={no_spin:?}");
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "explicit true-loader screenshot and simulated variations; EFB_SPINNER_POSITIVE_ROOT"]
fn spinner_real_logo_positive_variants() {
    let root = PathBuf::from(std::env::var_os("EFB_SPINNER_POSITIVE_ROOT").expect("positive root"));
    let mut files = Vec::new();
    images(&root, &mut files);
    assert!(files.len() >= 29);
    for path in &files {
        let f = frame(path);
        let p = compute_screen_probes(&f, &[]);
        assert!(p.corner_loading_verified && p.corner_loading_spinner, "{}", path.display());
    }
    println!("POSITIVE_LOADER count={} all verified", files.len());
}
