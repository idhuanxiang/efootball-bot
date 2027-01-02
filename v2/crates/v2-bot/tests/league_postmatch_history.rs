//! User-local historical My League post-match screenshots. No game or pad
//! access. The archived screenshots contain the Windows titlebar; also
//! exercise the client-area crop and a low-resolution view.
mod common;
use std::path::{Path, PathBuf};
use v2_bot::{engine::BotEngine, Observation, PopupButton, Word};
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
fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word { text: text.into(), x, y, w, h, score: 0.98 }
}

// The seasonal map artwork changes. These two non-consuming receipts use
// the same verified layout contract as the campaign unit replay; do not
// include private screenshots or account data in the public repository.
fn campaign_frames() -> (Observation, Observation) {
    let mut reward = Observation { words: vec![
        word("活动中心奖励", 0.40, 0.21, 0.20, 0.05),
        word("奖励已发送至收件箱。", 0.41, 0.32, 0.18, 0.025),
        word("OK", 0.48, 0.914, 0.04, 0.032),
    ], ..Default::default() };
    reward.probes.has_pixels = true;
    reward.popup_buttons.push(PopupButton {
        label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
        w: 0.04, h: 0.032, luma: 240, accent: 0.0,
    });
    let mut track = Observation { words: vec![
        word("奖励", 0.76, 0.06, 0.08, 0.03),
        word("下一步", 0.87, 0.91, 0.06, 0.035),
    ], ..Default::default() };
    track.probes.has_pixels = true;
    (reward, track)
}

fn observe_named(root: &Path, name: &str, cfg: &AppConfig, vision: &mut Vision) -> Observation {
    let (bgra, w, h) = load_image_bgra(&root.join(name)).unwrap();
    engine(cfg).observe(&Frame { bgra, w, h, stride:w*4, dbg:name.into() }, vision).unwrap()
}

fn settlement_chain(cfg: &AppConfig, fulltime: &Observation, exp: &Observation,
    table: &Observation, home: &Observation, label: &str) {
    let mut e = engine(cfg);
    for (name, obs) in [("fulltime", fulltime), ("experience", exp)] {
        let action = e.tick(obs);
        assert!(action.is_confirm(), "{label}: {name} {action:?} {:?}", e.decision_code());
    }
    let (reward, track) = campaign_frames();
    for (name, obs) in [("reward", &reward), ("track", &track)] {
        let action = e.tick(obs);
        assert!(action.is_confirm(), "{label}: {name} {action:?} {:?}", e.decision_code());
        assert_eq!(e.decision_code(), Some("campaign_reward_review"));
    }
    let mut loading = table.clone();
    loading.probes.corner_loading_verified = true;
    assert!(!e.tick(&loading).is_confirm(), "{label} real loading must wait");
    let mut weak = table.clone();
    weak.probes.corner_loading_spinner = true;
    weak.probes.corner_loading_verified = false;
    let a = e.tick(&weak);
    assert!(a.is_confirm(), "{label} standings after campaign: {a:?} {:?}", e.decision_code());
    assert_eq!(e.decision_code(), Some("league_postmatch_footer"));
    assert!(!e.tick(&weak).is_confirm(), "{label}: same page must wait");
    let _ = e.tick(home);
    assert_eq!(e.last_page_label(), "联赛主页", "{label}: home recovered");
    assert_ne!(e.decision_code(), Some("campaign_reward_review"), "{label}: campaign review must not own home");
}

#[test]
#[ignore = "requires the private framed GDI ratings sample"]
fn local_gdi_ratings() {
    common::ensure_ort_dylib();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let root = repo.join("tests/EfootballBot.Tests/TestData");
    let file = PathBuf::from(std::env::var_os("EFB_GDI_RATINGS").unwrap());
    let (bgra, w, h) = load_image_bgra(&file).unwrap();
    assert_eq!((w,h), (1298,767));
    let full = Frame { bgra, w, h, stride:w*4, dbg:String::new() };
    let client = Frame {
        bgra: full.bgra.chunks_exact(full.stride as usize).skip(38).take(720)
            .flat_map(|row| row[9*4..1289*4].iter().copied()).collect(),
        w:1280, h:720, stride:5120, dbg:String::new(),
    };
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let cfg=AppConfig{ocr_tier:tier,dry_run:false,..Default::default()};
        let mut vision=Vision::from_models_dir(repo.join("src/EfootballBot/models"), Ep::Cpu,
            VisionOptions{tier,..Default::default()}).unwrap();
        let stats = observe_named(&root, "fulltime_user_1.png", &cfg, &mut vision);
        for f in [&full,&client] {
            let mut e=engine(&cfg);
            let o=e.observe(f,&mut vision).unwrap();
            assert!(e.tick(&stats).is_confirm());
            let a=e.tick(&o);
            eprintln!("{tier:?} w={} page={} action={a:?} reason={:?}",
                f.w, e.last_page_label(), e.decision_code());
            if f.w == 1280 {
                assert_eq!(e.last_page_label(), "全场结束");
                assert!(a.is_confirm(), "{tier:?} ratings: {a:?} {:?}", e.decision_code());
                assert_eq!(e.decision_code(), Some("scenario_decision"));
            }
        }
    }
}

#[test]
fn release_replay_league_settlement_real_ocr_chain() {
    common::ensure_ort_dylib();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let root = repo.join("tests/EfootballBot.Tests/TestData");
    let models = repo.join("src/EfootballBot/models");
    let mut table = Observation::default();
    table.probes.has_pixels = true;
    table.probes.blue_advance_button = true;
    table.words = vec![
        word("排名", 0.09, 0.18, 0.04, 0.04),
        word("球队", 0.32, 0.18, 0.04, 0.04),
        word("场数", 0.53, 0.18, 0.04, 0.04),
        word("胜", 0.59, 0.18, 0.02, 0.04),
        word("净胜球", 0.82, 0.18, 0.05, 0.04),
        word("积分", 0.88, 0.18, 0.04, 0.04),
        word("下一步", 0.88, 0.92, 0.07, 0.03),
    ];
    for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
        let cfg=AppConfig{ocr_tier:tier,dry_run:false,..Default::default()};
        let mut vision=Vision::from_models_dir(&models,Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
        let fulltime=observe_named(&root,"fulltime_user_1.png",&cfg,&mut vision);
        let exp=observe_named(&root,"myleague_exp_result_page.png",&cfg,&mut vision);
        let home=observe_named(&root,"user_focus_go.png",&cfg,&mut vision);
        settlement_chain(&cfg,&fulltime,&exp,&table,&home,&format!("{tier:?} public fixture chain"));
    }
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
        let root=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/EfootballBot.Tests/TestData");
        let fulltime=observe_named(&root,"fulltime_user_1.png",&cfg,&mut vision);
        let exp=observe_named(&root,"myleague_exp_result_page.png",&cfg,&mut vision);
        let home=observe_named(&root,"user_focus_go.png",&cfg,&mut vision);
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
                if !name.starts_with("overview") {
                    settlement_chain(&cfg,&fulltime,&exp,&o,&home,&format!("{tier:?} {name} {variant}"));
                }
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

#[test]
#[ignore = "requires private low-resolution standings and player ratings frames"]
fn local_small_settlement_controls() {
    common::ensure_ort_dylib();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let root = PathBuf::from(std::env::var_os("EFB_SMALL_SETTLEMENT").unwrap());
    let mut failures = Vec::new();
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let cfg = AppConfig { ocr_tier: tier, dry_run: false, ..Default::default() };
        let mut vision = Vision::from_models_dir(repo.join("src/EfootballBot/models"), Ep::Cpu,
            VisionOptions { tier, ..Default::default() }).unwrap();
        for name in ["standings.png", "ratings.png"] {
            let (bgra, w, h) = load_image_bgra(&root.join(name)).unwrap();
            let raw = Frame { bgra, w, h, stride: w * 4, dbg: name.into() };
            for frame in [&raw, &scaled(&raw, 1280, 720), &scaled(&raw, 640, 360)] {
                let mut e = engine(&cfg);
                let o = e.observe(frame, &mut vision).unwrap();
                let a = e.tick(&o);
                eprintln!("{tier:?} {name} {} {} {a:?} {:?}", frame.w, e.last_page_label(), e.decision_code());
                if !a.is_confirm() {
                    failures.push(format!("{tier:?} {name} {} {a:?}", frame.w));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
