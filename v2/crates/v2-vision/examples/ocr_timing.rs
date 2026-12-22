//! OCR/YOLO 计时探针（离线样本）：确认生效 EP 与 det/rec 各阶段耗时。
//!
//! 用法（Linux，需 ORT 动态库）：
//! ```text
//! ORT_DYLIB_PATH=$HOME/.cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so \
//!   cargo run --release -p v2-vision --example ocr_timing -- \
//!   <image.png> <models_dir> [det_limit=960] [threads=8] [ep=cpu] [iters=5]
//! ```
//!
//! `ep` 认 `vision-core` 的 `Ep::from_name`（`auto`/`gpu`/`dml` 都先试
//! DirectML，建不出时 `commit_session` 回落 CPU 并打 stderr 日志——
//! 回落与否看 stderr 有没有 `[vision] DirectML 初始化失败` 这一行）。
//! Windows 上 DML 是否真的生效，只能在真机上用同样的命令看：
//! 无回落日志 + 耗时骤降 = DML 生效；有回落日志 = 仍在 CPU。
//!
//! 另含 `ctc_decode` 微基准：合成 80 步 × 6625 类 logits，
//! 逐行解码 50 次，隔离 CTC 解码（含每字一次全类别 softmax）在
//! `last_rec_ms` 里的占比。

use std::time::Instant;

use v2_vision::load_image_bgra;
use vision_core::infer::{Ep, ModelPaths, OcrEngine, YoloEngine};
use vision_core::ocr::ctc_decode;
use vision_core::preproc::Bgra;

fn median(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if v.is_empty() {
        return 0.0;
    }
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

/// 从识别词的宽高反推 rec 分桶：与 `OcrEngine::recognize` 同规则
/// （行高 48、宽按 16 对齐分桶、每桶最多 8 个一批）。
/// 返回 `(桶数, 会话 run 次数)`：桶越多、每桶越零散，ORT run 次数越多，
/// 小 batch 的固定开销占比就越大。
fn rec_bucket_stats(words: &[v2_vision::Word], img_w: u32, img_h: u32) -> (usize, usize) {
    use std::collections::HashMap;
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for wd in words {
        let bw = wd.w * img_w as f32;
        let bh = (wd.h * img_h as f32).max(1.0);
        let rw = ((bw / bh * 48.0).round() as u32).clamp(1, 320);
        let bucket = rw.div_ceil(16) * 16;
        *counts.entry(bucket).or_default() += 1;
    }
    let runs: usize = counts.values().map(|&n| n.div_ceil(8)).sum();
    (counts.len(), runs)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!(
            "用法：ocr_timing <image.png> <models_dir> [det_limit=960] [threads=8] [ep=cpu] [iters=5]"
        );
        return Ok(());
    }
    let image = &args[1];
    let models_dir = &args[2];
    let det_limit: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(960);
    let threads: usize = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(8);
    let ep_name = args.get(5).map(String::as_str).unwrap_or("cpu");
    let iters: usize = args.get(6).and_then(|s| s.parse().ok()).unwrap_or(5);
    let ep = Ep::from_name(ep_name);

    println!(
        "cpu 并行度 = {:?}，请求 EP = {ep_name}（解析为 {:?}），det_limit = {det_limit}，threads = {threads}",
        std::thread::available_parallelism(),
        ep
    );

    let (bgra, w, h) = load_image_bgra(std::path::Path::new(image))?;
    println!("图片 {image}：{w}x{h}，{} 像素", w * h);
    let img = Bgra {
        data: &bgra,
        w,
        h,
        stride: w * 4,
    };

    let paths = ModelPaths::from_dir(models_dir);
    println!("det 模型：{}", paths.det);
    println!("rec 模型：{}", paths.rec);

    // ---- YOLO（对照：上机实测 79ms）----
    if let Some(yolo_path) = &paths.yolo {
        let t0 = Instant::now();
        let mut yolo = YoloEngine::new(yolo_path, paths.classes.as_deref(), threads, ep)?;
        println!("YOLO 会话装载 {} ms", t0.elapsed().as_millis());
        let mut ms = Vec::new();
        for _ in 0..iters {
            let dets = yolo.detect(&img, 0.25, 0.45)?;
            ms.push(yolo.last_ms);
            println!(
                "  YOLO：{} 框，总 {:.1} ms（prep {:.1} / infer {:.1} / post {:.1}）",
                dets.len(),
                yolo.last_ms,
                yolo.last_prep_ms,
                yolo.last_infer_ms,
                yolo.last_post_ms
            );
        }
        println!("YOLO 中位 {:.1} ms", median(&ms));
    }

    // ---- OCR：预热 1 次 + 计时 iters 次 ----
    let t0 = Instant::now();
    let mut ocr = OcrEngine::new(&paths, det_limit, threads, ep)?;
    println!("OCR 会话装载 {} ms", t0.elapsed().as_millis());
    let mut det_ms = Vec::new();
    let mut rec_ms = Vec::new();
    let mut prep_ms = Vec::new();
    let mut infer_ms = Vec::new();
    let mut post_ms = Vec::new();
    let mut last_words: Vec<v2_vision::Word> = Vec::new();
    for i in 0..=iters {
        let t = Instant::now();
        let words = ocr.recognize(&img)?;
        let total = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "  OCR{}：{} 词，{} 框，总 {:.1} ms（det {:.1} / rec {:.1} / prep {:.1} / infer {:.1} / post {:.1}）",
            if i == 0 { "（预热）" } else { "" },
            words.len(),
            ocr.last_boxes,
            total,
            ocr.last_det_ms,
            ocr.last_rec_ms,
            ocr.last_prep_ms,
            ocr.last_infer_ms,
            ocr.last_post_ms
        );
        if i > 0 {
            det_ms.push(ocr.last_det_ms);
            rec_ms.push(ocr.last_rec_ms);
            prep_ms.push(ocr.last_prep_ms);
            infer_ms.push(ocr.last_infer_ms);
            post_ms.push(ocr.last_post_ms);
        }
        last_words = words;
    }
    let (buckets, runs) = rec_bucket_stats(&last_words, w, h);
    println!(
        "rec 分桶：{} 词分在 {} 个宽度桶，共约 {runs} 次 ORT run（每桶 ≤8 个一批）",
        last_words.len(),
        buckets
    );
    println!(
        "OCR 中位：det {:.1} ms / rec {:.1} ms / prep {:.1} ms / infer {:.1} ms / post {:.1} ms / 合计 {:.1} ms",
        median(&det_ms),
        median(&rec_ms),
        median(&prep_ms),
        median(&infer_ms),
        median(&post_ms),
        median(&det_ms) + median(&rec_ms)
    );

    // ---- ctc_decode 微基准：80 步 × 6625 类，50 行 ----
    let steps = 80usize;
    let classes = 6625usize;
    let dict: Vec<String> = (0..6624).map(|i| format!("字{i}")).collect();
    let mut logits = vec![0.0f32; steps * classes];
    // 真实行：每 8 步重复同一字符（CTC 会折叠重复），全行约 10 个出字，
    // 而非每步都出字——旧合成数据 80 字/行会把 softmax 部分高估约 8 倍。
    for t in 0..steps {
        logits[t * classes + (t / 8 % 10) + 1] = 5.0;
    }
    let t = Instant::now();
    let mut total_chars = 0usize;
    for _ in 0..50 {
        let (text, _score) = ctc_decode(&logits, steps, classes, &dict, true);
        total_chars += text.chars().count();
    }
    let decode_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "ctc_decode 微基准：50 行 × {steps} 步 × {classes} 类 = {decode_ms:.1} ms（每行 {:.2} ms，共解出 {total_chars} 字）",
        decode_ms / 50.0
    );
    Ok(())
}
