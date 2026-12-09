//! 真机探针：抓一帧游戏窗口，跑 YOLO + OCR，把原始帧写到磁盘供人工核对。
//!
//! ```text
//! ORT_DYLIB_PATH=<onnxruntime.dll> cargo run --release -p v2-vision --example probe -- <hwnd> <models_dir> <out_prefix>
//! ```
//!
//! 不发任何按键，只读。

use std::env;
use std::fs;

use v2_vision::{
    open_capturer, Ep, Vision, VisionOptions, YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 4 {
        eprintln!("用法：probe <hwnd> <models_dir> <out_prefix>");
        return Ok(());
    }
    let hwnd: isize = args[1].parse()?;
    let models = &args[2];
    let out = &args[3];

    // 与引擎同口径（`BotEngine::open_capturer`）：无窗口句柄时 WGC 必失败，
    // 走 auto（DXGI 整屏兜底），而不是硬编码 "wgc" 直接报错。
    let backend = if hwnd == 0 { "auto" } else { "wgc" };
    let mut cap = open_capturer(backend, hwnd)?;
    println!("[1] 捕获后端 = {}", cap.backend_name());

    let mut frame = None;
    for i in 0..20 {
        match cap.next_frame(1500)? {
            Some(f) => {
                println!(
                    "[2] 第 {} 次拿到帧 {}x{} stride={} 黑={} dbg={}",
                    i + 1,
                    f.w,
                    f.h,
                    f.stride,
                    f.mostly_black(),
                    f.dbg
                );
                if !f.mostly_black() {
                    frame = Some(f);
                    break;
                }
            }
            None => println!("[2] 第 {} 次超时", i + 1),
        }
    }
    let frame = frame.ok_or("20 次都没拿到非黑帧")?;

    // 原始 BGRA 落盘，交给 Python/PIL 转 PNG 看一眼。
    let raw = format!("{out}.bgra");
    fs::write(&raw, &frame.bgra)?;
    fs::write(
        format!("{out}.txt"),
        format!("{} {} {}", frame.w, frame.h, frame.stride),
    )?;
    println!("[3] 原始帧写到 {raw}");

    let t0 = std::time::Instant::now();
    let mut vision = Vision::from_models_dir(models, Ep::Cpu, VisionOptions::default())?;
    println!("[4] 模型装载 {} ms", t0.elapsed().as_millis());

    let t1 = std::time::Instant::now();
    let dets = vision.detect(
        &frame.as_bgra(),
        YOLO_DEFAULT_SCORE_THRESH,
        YOLO_DEFAULT_IOU_THRESH,
    )?;
    println!("[5] YOLO {} 框 {} ms", dets.len(), t1.elapsed().as_millis());
    for d in dets.iter().take(20) {
        println!(
            "      {} {:.3} ({:.0},{:.0})-({:.0},{:.0})",
            vision.class_name(d.c),
            d.s,
            d.x,
            d.y,
            d.x + d.w,
            d.y + d.h
        );
    }

    let t2 = std::time::Instant::now();
    let words = vision.recognize(&frame.as_bgra())?;
    println!("[6] OCR {} 词 {} ms", words.len(), t2.elapsed().as_millis());
    for w in words.iter().take(40) {
        println!("      {} {:.2} @({},{})", w.text, w.score, w.x, w.y);
    }

    Ok(())
}
