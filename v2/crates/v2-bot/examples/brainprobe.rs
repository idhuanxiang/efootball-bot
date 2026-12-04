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
    open_capturer, Ep, Vision, VisionOptions, YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("用法：brainprobe <hwnd> <models_dir> [frames]");
        return Ok(());
    }
    let hwnd: isize = args[1].parse()?;
    let frames: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6);

    // 与引擎同口径（`BotEngine::open_capturer`）：无窗口句柄时 WGC 必失败，
    // 走 auto（DXGI 整屏兜底），而不是硬编码 "wgc" 直接报错。
    let backend = if hwnd == 0 { "auto" } else { "wgc" };
    let mut cap = open_capturer(backend, hwnd)?;
    println!("捕获后端 = {}", cap.backend_name());
    let mut vision = Vision::from_models_dir(&args[2], Ep::Cpu, VisionOptions::default())?;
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
        // 合入修正：G01 像素探针 / 磁贴焦点格 / 弹窗按钮探针是 `Observation` 的
        // 必填字段——探针的意义就是在真帧上核对大脑决策，必须算真实值
        //（与引擎 `observe` 同口径），不能填 Default 蒙混。
        let probes = v2_bot::probes::compute_screen_probes(&frame, &words);
        let focused_hub_slot = v2_bot::probes::find_focused_slot(&frame);
        let mut obs = Observation {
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
            probes,
            focused_hub_slot,
            popup_buttons: Vec::new(),
            ..Default::default()
        };
        obs.popup_buttons = v2_bot::popup_brain::PopupBrain::find_buttons_with_frame(&obs, &frame);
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
        BotAction::PressLb => "LB".into(),
        BotAction::PressRb => "RB".into(),
        BotAction::PressRt => "RT".into(),
        BotAction::Wait(ms) => format!("等{ms}ms"),
        BotAction::WaitAfter(inner, ms) => format!("等{ms}ms后{}", describe(inner)),
        BotAction::RsFlickLeft => "右摇杆左拨".into(),
        BotAction::RsFlickRight => "右摇杆右拨".into(),
        BotAction::IdleTap => "空闲轻点".into(),
        BotAction::Nothing => "不动".into(),
    }
}
