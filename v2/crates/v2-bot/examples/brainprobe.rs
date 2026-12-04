//! 真机大脑探针：抓若干帧，跑视觉 + `MatchBrain` 分类与决策，**不发任何按键**。
//!
//! ```text
//! ORT_DYLIB_PATH=<onnxruntime.dll> cargo run --release -p v2-bot --example brainprobe -- <hwnd> <models_dir> [frames]
//! ```
//!
//! 用来在真机上核对「这一帧被判成什么页、下一步会按什么」，不执行动作。

use std::env;
use std::time::Instant;

use v2_bot::match_brain::MatchBrain;
use v2_bot::{BotAction, Observation};
use v2_vision::{
    open_capturer, Ep, Vision, YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("用法：brainprobe <hwnd> <models_dir> [frames]");
        return Ok(());
    }
    let hwnd: isize = args[1].parse()?;
    let frames: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6);

    let mut cap = open_capturer("wgc", hwnd)?;
    println!("捕获后端 = {}", cap.backend_name());
    let mut vision = Vision::from_models_dir(&args[2], Ep::Cpu)?;
    let mut brain = MatchBrain::new();

    for i in 0..frames {
        let Some(frame) = cap.next_frame(1500)? else {
            println!("[{i}] 超时");
            continue;
        };
        if frame.mostly_black() {
            println!("[{i}] 全黑帧（{}x{}）", frame.w, frame.h);
            continue;
        }
        let bgra = frame.as_bgra();
        let t0 = Instant::now();
        let dets = vision.detect(&bgra, YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH)?;
        let det_ms = t0.elapsed().as_millis();
        let t1 = Instant::now();
        let words = vision.recognize(&bgra)?;
        let ocr_ms = t1.elapsed().as_millis();

        let fw = frame.w as f32;
        let fh = frame.h as f32;
        let obs = Observation {
            words,
            detects: dets
                .iter()
                .map(|d| v2_vision::Detect {
                    c: d.c,
                    s: d.s,
                    x: d.x / fw,
                    y: d.y / fh,
                    w: d.w / fw,
                    h: d.h / fh,
                })
                .collect(),
            mostly_black: false,
            width: frame.w,
            height: frame.h,
        };
        let page = brain.classify(&obs);
        let action = brain.decide(&obs);
        let mut text = obs.joined_text();
        if text.chars().count() > 70 {
            text = text.chars().take(70).collect::<String>() + "…";
        }
        println!(
            "[{i}] {}x{} det={} ocr={} (Y{}ms/O{}ms) 页={:?} 动作={} 词={:?}",
            frame.w,
            frame.h,
            obs.detects.len(),
            obs.words.len(),
            det_ms,
            ocr_ms,
            page,
            describe(&action),
            text
        );
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    Ok(())
}

fn describe(a: &BotAction) -> String {
    match a {
        BotAction::Confirm => "A".into(),
        BotAction::Back => "B".into(),
        BotAction::DpadUp => "上".into(),
        BotAction::DpadDown => "下".into(),
        BotAction::DpadLeft => "左".into(),
        BotAction::DpadRight => "右".into(),
        BotAction::PressX => "X".into(),
        BotAction::PressY => "Y".into(),
        BotAction::Start => "Start".into(),
        BotAction::Wait(ms) => format!("等{ms}ms"),
        BotAction::IdleTap => "空闲轻点".into(),
        BotAction::Nothing => "不动".into(),
    }
}
