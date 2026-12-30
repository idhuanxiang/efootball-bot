//! User-local historical My League post-match screenshots. No game or pad
//! access. The archived screenshots contain the Windows titlebar; also
//! exercise the client-area crop and a low-resolution view.
mod common;
use std::path::{Path, PathBuf};
use v2_bot::engine::BotEngine;
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

fn engine(cfg: &AppConfig) -> BotEngine {
    let mut e = BotEngine::new(cfg.clone());
    for s in v2_bot::scenarios::all_scenarios() { e.register(s); }
    assert!(e.set_active("intl"));
    e
}
fn scaled(frame: &Frame, w: u32, h: u32) -> Frame {
    let mut bgra = vec![0; (w*h*4) as usize];
    for y in 0..h {
        for x in 0..w {
            let src = ((y*frame.h/h)*frame.stride + (x*frame.w/w)*4) as usize;
            let dst = ((y*w+x)*4) as usize;
            bgra[dst..dst+4].copy_from_slice(&frame.bgra[src..src+4]);
        }
    }
    Frame { bgra, w, h, stride:w*4, dbg: frame.dbg.clone() }
}
#[test]
#[ignore = "requires six local historical screenshots; EFB_LEAGUE_POSTMATCH_HISTORY"]
fn local_league_postmatch_history() {
    common::ensure_ort_dylib();
    let paths: Vec<PathBuf> = std::env::split_paths(
        &std::env::var_os("EFB_LEAGUE_POSTMATCH_HISTORY").expect("local fixture paths"),
    ).collect();
    assert_eq!(paths.len(),6);
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/EfootballBot/models");
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let mut cfg=AppConfig{ocr_tier:tier,dry_run:false,..Default::default()};
        cfg.my_league.buy_exp_boost=true;cfg.my_league.exp_boost_level="4x".into();
        let mut vision=Vision::from_models_dir(&models,Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
        for path in &paths {
            let name=path.file_name().unwrap().to_string_lossy();
            let (bgra,w,h)=load_image_bgra(path).unwrap();
            let f=Frame{bgra,w,h,stride:w*4,dbg:name.to_string()};
            let mut frames=vec![("original",f)];
            let content_height=(w*9+8)/16;
            if h>content_height && h-content_height<80 {
                let f=&frames[0].1;
                let bgra=f.bgra[((h-content_height)*f.stride) as usize..].to_vec();
                frames.push(("content",Frame{bgra,w,h:content_height,stride:w*4,dbg:name.to_string()}));
            }
            let content=&frames.last().unwrap().1;
            frames.push(("640",scaled(content,640,360)));
            for (variant,f) in frames {
                let mut p=engine(&cfg);let o=p.observe(&f,&mut vision).unwrap();
                for (label,weak,strong) in [("raw",o.probes.corner_loading_spinner,o.probes.corner_loading_verified),("weak",true,false),("clear",false,false),("strong",true,true)] {
                    let mut o=o.clone();o.probes.corner_loading_spinner=weak;o.probes.corner_loading_verified=strong;
                    let mut e=engine(&cfg);let a=e.tick(&o);
                    println!("HISTORY|{tier:?}|{name}|{variant}|{label}|page={}|action={a:?}|reason={:?}|blue={}|back={}",e.last_page_label(),e.decision_code(),o.probes.blue_advance_button,o.probes.back_only_footer);
                    if strong || name=="overview-03.jpg" {
                        assert!(!a.is_confirm() && !a.is_back(), "loading/empty cards: {name} {tier:?} {variant} {label} {a:?}");
                    } else if name.starts_with("overview") {
                        assert!(a.is_back(), "complete overview: {name} {tier:?} {variant} {label} {a:?}");
                        assert_eq!(e.last_page_label(),"联赛说明页");
                    } else {
                        assert!(a.is_confirm(), "results next: {name} {tier:?} {variant} {label} {a:?}");
                        assert_eq!(e.last_page_label(),"确认/下一步页");
                    }

                }
            }
        }
    }
}
