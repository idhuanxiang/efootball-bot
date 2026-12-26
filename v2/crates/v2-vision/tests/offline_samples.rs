//! 离线样本推理对照（M1 核心）：用 V2 进程内 Rust OCR 管线
//! 跑同一批样本图，与 C# 单测的期望逐项对照。
//!
//! 期望来源（只读，不改 C# 文件）：
//! - `tests/EfootballBot.Tests/YoloRealImageValTests.cs`：3 张 val 图的
//!   类别出现/数量断言；
//! - `tests/EfootballBot.Tests/MyLeagueRealFrameTests.cs`：`233412_804.jpg`
//!   含 `btn_confirm`、`weekly_match_history.png` 不得有 `btn_confirm ≥ 0.45`
//!   且应检出 `item_row`；
//! - `tests/EfootballBot.Tests/InMatchRealFrameTests.cs`：`inmatch_user_1.png`
//!   须读出左上比分板时钟（`HasLiveMatchHud` 的 OCR 前置条件）；
//! - `tests/EfootballBot.Tests/WeeklyRealFrameTests.cs`：`weekly_hub.png`
//!   活动磁贴偏移 1 且含「参加锦标赛形制的活动。」、
//!   `weekly_reward_done.png` / `weekly_home_titani_done.png` 含
//!   「获得的主要奖励」、`weekly_event_home.png` 不含、
//!   `weekly_intro_vsai_body.png` 含「对阵AI」；
//! - `tests/EfootballBot.Tests/RecogWalkHardeningTests.cs`：全是合成 OCR
//!   词输入（锁 `MatchBrain` 分类逻辑，不属视觉层），只取其实机帧
//!   形态：`match_start_page.png` 含球场词 + 推进词；
//!   `fulltime_user_1.png` 的终场证据按 `MatchBrain.Classify` 的 FullTime
//!   规则是顶部「全场」（「比赛结束」是该文件合成用例的另一种写法，
//!   不是这张实机帧的文案）。
//! - `weekly_event_intro.png` 断言进入按钮；「这是一个对阵AI活动」
//!   正文在 `weekly_intro_vsai_body.png`。基础识别可能压扁长行丢笔画，
//!   只在同时看到「进入 / 详情」时用一次针对该行的原图复核。
//! - `weekly_match_history.png` 的 YOLO 注释（`btn_confirm` 最高 0.299、
//!   检出 `item_row` 0.72）来自 2026-11-29 的初始导入，早于 2026-12-03
//!   换上的 20261203 版 9 类模型，已过期；现模型对底栏 B 返回蓝框
//!   的真实输出是 `btn_confirm` 0.87（Python onnxruntime 独立交叉验证
//!   0.855，同框），C# 断言本身（`Classify == MatchHistory`，靠 OCR
//!   「比赛历史」标题）不受影响。这里断言 OCR 含「比赛历史」，YOLO
//!   只记录不做断言。
//!
//! 框对照：C# 文件里没有逐框坐标真值，用 `training/dataset/labels/val/`
//! 的 YOLO 标签（与 `data.yaml` 的 9 类一致）做 IoU 对照（阈值 0.5），
//! 覆盖全部 63 张 val 图；TestData 的 173 张图跑 YOLO + OCR 全量 dump，
//! 有明确 C# 锚点的做断言，其余只记录。
//!
//! 运行要求：ORT 1.31.0 的 Linux 动态库（ort 2.0.0-rc.15 配 `api-31`）。
//! 优先读 `ORT_DYLIB_PATH`，否则找
//! `~/.cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so`
//! （NuGet `Microsoft.ML.OnnxRuntime 1.31.0` 的
//! `runtimes/linux-x64/native/libonnxruntime.so`）。
//! 找不到时测试直接失败并说明获取方式。
//!
//! 注意：C# 的分类断言（`MatchScreen` / `WkScreen`）属于 v2-bot 的
//! Brain 层，不在本 crate 对照；这里只对照视觉层输出（框 + OCR 词）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use v2_vision::{
    box_iou, default_ep, load_image_bgra, Bgra, Vision, Word, YOLO_CLASSES_11,
    YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

fn map_legacy_9_to_11(c: i32) -> Option<i32> {
    match c {
        0 => Some(0),
        1 => Some(1),
        2 => Some(2),
        4 => Some(3),
        5 => Some(4),
        _ => None, // removed coin_bar / skill_slot_empty / sort_arrow_up / sort_arrow_down
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("仓库根目录解析失败")
}

fn ensure_ort_dylib(root: &Path) {
    if std::env::var_os("ORT_DYLIB_PATH").is_some() {
        return;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let candidates = [
        home.join(".cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so"),
        root.join("v2/.ort-linux-x64/lib/libonnxruntime.so"),
    ];
    for c in &candidates {
        if c.exists() {
            std::env::set_var("ORT_DYLIB_PATH", c);
            return;
        }
    }
    panic!(
        "找不到 ONNX Runtime 1.31.0 动态库（ort 2.0.0-rc.15 需 api-31）。\
         请从 NuGet Microsoft.ML.OnnxRuntime 1.31.0 取 \
         runtimes/linux-x64/native/libonnxruntime.so，放到 \
         ~/.cache/ort-1.31.0-linux-x64/lib/，或设置 ORT_DYLIB_PATH"
    );
}

fn collect_images(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("png") | Some("jpg") | Some("jpeg")
            ) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// YOLO 标签：`class cx cy w h`（归一化中心点坐标）。
type GtBox = (i32, f32, f32, f32, f32);

fn load_labels(dir: &Path) -> HashMap<String, Vec<GtBox>> {
    let mut map = HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return map;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("txt") {
            continue;
        }
        let stem = p
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let mut boxes = Vec::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 5 {
                continue;
            }
            let (Ok(c), Ok(cx), Ok(cy), Ok(w), Ok(h)) = (
                f[0].parse::<i32>(),
                f[1].parse::<f32>(),
                f[2].parse::<f32>(),
                f[3].parse::<f32>(),
                f[4].parse::<f32>(),
            ) else {
                continue;
            };
            boxes.push((c, cx, cy, w, h));
        }
        map.insert(stem, boxes);
    }
    map
}

struct Check {
    name: String,
    passed: bool,
    detail: String,
}

fn check(name: &str, passed: bool, detail: String, out: &mut Vec<Check>) {
    out.push(Check {
        name: name.to_string(),
        passed,
        detail,
    });
}

fn count_class(dets: &[v2_vision::Detect], class: &str, vision: &Vision) -> usize {
    dets.iter()
        .filter(|d| vision.class_name(d.c) == class)
        .count()
}

fn max_score_class(dets: &[v2_vision::Detect], class: &str, vision: &Vision) -> f32 {
    dets.iter()
        .filter(|d| vision.class_name(d.c) == class)
        .map(|d| d.s)
        .fold(0.0f32, f32::max)
}

fn joined_text(words: &[Word]) -> String {
    words.iter().map(|w| w.text.as_str()).collect()
}

fn is_clock_token(raw: &str) -> bool {
    let s: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let b = s.as_bytes();
    // "38:28" / "38：28" / "38;28"
    if b.len() >= 4 {
        for (i, &c) in b.iter().enumerate() {
            if c == b':' || c == b';' {
                let (a, d) = (&s[..i], &s[i + 1..]);
                return a.chars().all(|c| c.is_ascii_digit())
                    && !a.is_empty()
                    && d.len() == 2
                    && d.chars().all(|c| c.is_ascii_digit());
            }
        }
        // 全角冒号是 3 字节 UTF-8
        if let Some(pos) = s.find('：') {
            let (a, d) = (&s[..pos], &s[pos + '：'.len_utf8()..]);
            return !a.is_empty()
                && a.chars().all(|c| c.is_ascii_digit())
                && d.len() == 2
                && d.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

fn has_live_match_hud(words: &[Word]) -> bool {
    let clock_here = words
        .iter()
        .any(|w| w.y < 0.20 && w.x < 0.40 && is_clock_token(&w.text));
    if clock_here {
        return true;
    }
    // 冒号被吞成 "3828"：需同时有左上队名缩写（2~4 位大写字母）
    let glued = words.iter().any(|w| {
        w.y < 0.20 && w.x < 0.40 && w.text.len() == 4 && w.text.chars().all(|c| c.is_ascii_digit())
    });
    let abbrev = words.iter().any(|w| {
        w.y < 0.20
            && (2..=4).contains(&w.text.len())
            && w.text.chars().all(|c| c.is_ascii_uppercase())
    });
    glued && abbrev
}

#[test]
fn offline_samples_contrast() {
    let t_all = Instant::now();
    let root = repo_root();
    ensure_ort_dylib(&root);
    let models = root.join("src/EfootballBot/models");
    assert!(
        models.join("yolo/yolo26n.onnx").exists(),
        "缺模型: {}",
        models.display()
    );
    assert!(
        models.join("v6/PP-OCRv6_det_small.onnx").exists(),
        "缺模型: {}",
        models.display()
    );

    let t_load = Instant::now();
    // 保留旧对照设置：通用碎词行重读开启。周活动的定向复核不依赖此设置。
    let mut vision = Vision::from_models_dir(
        &models,
        default_ep(),
        v2_vision::VisionOptions {
            det_limit: 0,
            line_reread: true,
            max_lines: 12,
            prefer_int8: true,
            ..v2_vision::VisionOptions::default()
        },
    )
    .expect("模型加载失败");
    assert_eq!(vision.classes, YOLO_CLASSES_11);
    assert_eq!(
        vision.ocr_engine(),
        v2_core::config::OcrEngineKind::RustOcr,
        "默认应使用 Rust OCR：{}",
        vision.ocr_engine_line()
    );
    println!("引擎加载: {:.1}s", t_load.elapsed().as_secs_f64());

    let testdata = root.join("tests/EfootballBot.Tests/TestData");
    let val_dir = root.join("training/dataset/images/val");
    let label_dir = root.join("training/dataset/labels/val");
    let samples = collect_images(&testdata);
    let val_samples = collect_images(&val_dir);
    println!(
        "样本: TestData {} 张, val {} 张",
        samples.len(),
        val_samples.len()
    );
    assert!(!samples.is_empty(), "TestData 为空: {}", testdata.display());
    assert!(!val_samples.is_empty(), "val 集为空: {}", val_dir.display());

    let labels = load_labels(&label_dir);
    let mut checks: Vec<Check> = Vec::new();
    let mut rows: Vec<String> = Vec::new();
    let mut val_matched = 0usize;
    let mut val_gt = 0usize;
    let mut val_extra = 0usize;
    let mut val_missed: Vec<String> = Vec::new();
    let mut val_extras: Vec<String> = Vec::new();

    // ---- val 集：YOLO 全量 + IoU 对照（标签真值）----
    for path in &val_samples {
        let stem = path
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_string();
        let (bgra, w, h) = load_image_bgra(path).expect("图片读取失败");
        let img = Bgra {
            data: &bgra,
            w,
            h,
            stride: w * 4,
        };
        let dets = vision
            .detect(&img, YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH)
            .expect("YOLO 推理失败");
        let det_sum: String = dets
            .iter()
            .map(|d| format!("{}:{:.2}", vision.class_name(d.c), d.s))
            .collect::<Vec<_>>()
            .join(",");
        rows.push(format!(
            "val/{stem} {w}x{h} dets={} [{det_sum}]",
            dets.len()
        ));

        // C# YoloRealImageValTests / MyLeagueRealFrameTests 的 4 张锚点图
        match stem.as_str() {
            "225603_680" => {
                let (r, b) = (
                    count_class(&dets, "item_row", &vision),
                    count_class(&dets, "btn_back", &vision),
                );
                check(
                    "val/225603_680 item_row>=2,btn_back>=1",
                    r >= 2 && b >= 1,
                    format!("item_row={r} btn_back={b} [{det_sum}]"),
                    &mut checks,
                );
            }
            "224710_125" => {
                let (m, p) = (
                    count_class(&dets, "main_menu", &vision),
                    count_class(&dets, "player_card", &vision),
                );
                check(
                    "val/224710_125 main_menu>=1,player_card>=1",
                    m >= 1 && p >= 1,
                    format!("main_menu={m} player_card={p} [{det_sum}]"),
                    &mut checks,
                );
            }
            "231402_084" => {
                check(
                    "val/231402_084 total<=2",
                    dets.len() <= 2,
                    format!("total={} [{det_sum}]", dets.len()),
                    &mut checks,
                );
            }
            "233412_804" => {
                let n = count_class(&dets, "btn_confirm", &vision);
                check(
                    "val/233412_804 btn_confirm>=1 (HasConfirm 前置)",
                    n >= 1,
                    format!("btn_confirm={n} [{det_sum}]"),
                    &mut checks,
                );
            }
            _ => {}
        }

        // IoU 对照：逐个 GT 框找同类最佳预测（旧 9 类标签按 9→11 映射，跳过已下线类别）
        if let Some(gt) = labels.get(&stem) {
            let mut used = vec![false; dets.len()];
            for &(raw_c, cx, cy, w, h) in gt {
                let Some(c) = map_legacy_9_to_11(raw_c) else {
                    continue;
                };
                val_gt += 1;
                let gt_box = (cx - w / 2.0, cy - h / 2.0, w, h);
                let mut best = (0.0f32, None);
                for (i, d) in dets.iter().enumerate() {
                    if d.c != c || used[i] {
                        continue;
                    }
                    let iou = box_iou((d.x, d.y, d.w, d.h), gt_box);
                    if iou > best.0 {
                        best = (iou, Some(i));
                    }
                }
                if best.0 >= 0.5 {
                    val_matched += 1;
                    used[best.1.unwrap()] = true;
                } else {
                    val_missed.push(format!(
                        "{stem}: {} IoU={:.2} (gt cx={cx:.2} cy={cy:.2} {w:.2}x{h:.2})",
                        YOLO_CLASSES_11.get(c as usize).copied().unwrap_or("?"),
                        best.0
                    ));
                }
            }
            let extras: Vec<&v2_vision::Detect> = dets
                .iter()
                .enumerate()
                .filter(|(i, _)| !used[*i])
                .map(|(_, d)| d)
                .collect();
            val_extra += extras.len();
            for d in extras {
                val_extras.push(format!(
                    "{stem}: {} {:.2} @({:.2},{:.2},{:.2}x{:.2})",
                    vision.class_name(d.c),
                    d.s,
                    d.x,
                    d.y,
                    d.w,
                    d.h
                ));
            }
        }
    }

    // ---- TestData：YOLO + OCR 全量，锚点图断言 ----
    // OCR 只对锚点图跑全量断言；其余图跑 OCR 只记词数（耗时考虑：全量仍跑，
    // 保证管线在每张图上都不报错）。
    let anchors = [
        "inmatch_user_1.png",
        "weekly_hub.png",
        "weekly_reward_done.png",
        "weekly_home_titani_done.png",
        "weekly_event_home.png",
        "weekly_event_intro.png",
        "weekly_intro_vsai_body.png",
        "weekly_advice_panel.png",
        "weekly_events_list.png",
        "weekly_events_list_1029.png",
        "match_start_page.png",
        "fulltime_user_1.png",
    ];
    for path in &samples {
        let rel = path.strip_prefix(&testdata).unwrap_or(path);
        let name = rel.to_string_lossy().to_string();
        let (bgra, w, h) = load_image_bgra(path).expect("图片读取失败");
        let img = Bgra {
            data: &bgra,
            w,
            h,
            stride: w * 4,
        };
        let dets = vision
            .detect(&img, YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH)
            .expect("YOLO 推理失败");
        let det_sum: String = dets
            .iter()
            .map(|d| format!("{}:{:.2}", vision.class_name(d.c), d.s))
            .collect::<Vec<_>>()
            .join(",");
        let words = vision.recognize(&img).expect("OCR 推理失败");
        let joined = joined_text(&words);
        let short: String = joined.chars().take(60).collect();
        rows.push(format!(
            "{name} {w}x{h} dets={} [{det_sum}] words={} \"{short}\"",
            dets.len(),
            words.len()
        ));

        let base = rel.file_name().and_then(|x| x.to_str()).unwrap_or("");
        // YOLO 锚点（weekly_match_history 的旧注释已过期，见文件头说明）
        if base == "weekly_match_history.png" {
            let max_confirm = max_score_class(&dets, "btn_confirm", &vision);
            let n_row = count_class(&dets, "item_row", &vision);
            check(
                "weekly_match_history: OCR 含「比赛历史」（MatchHistory 分类的视觉证据）",
                joined.contains("比赛历史"),
                format!(
                    "YOLO 观察（不做断言）: btn_confirm 最高 {max_confirm:.3} item_row={n_row} [{det_sum}]"
                ),
                &mut checks,
            );
        }
        // 11 类 YOLO 已移除 sort_arrow_up/down，箭头方向由 v2-bot 像素探针验证。
        if base == "sort_arrow_up.png" || base == "sort_arrow_down.png" {
            let n = count_class(&dets, "popup_panel", &vision);
            check(
                &format!("swap/{base} 检出 popup_panel"),
                n >= 1,
                format!("popup_panel={n} [{det_sum}]"),
                &mut checks,
            );
        }
        // OCR 锚点（只对列出的 12 张做文本断言）
        if !anchors.contains(&base) {
            continue;
        }
        match base {
            "inmatch_user_1.png" => check(
                "inmatch_user_1: 左上读出比分板时钟",
                has_live_match_hud(&words),
                format!("words={words:?}"),
                &mut checks,
            ),
            "weekly_hub.png" => {
                let has_tournament = joined.contains("锦标赛");
                let has_activity = joined.contains("活动");
                let cx_of = |t: &str| {
                    words
                        .iter()
                        .find(|w| w.text.contains(t))
                        .map(|w| w.x + w.w / 2.0)
                };
                let order_ok = match (cx_of("锦标赛"), cx_of("活动")) {
                    (Some(a), Some(b)) => a < b,
                    _ => false,
                };
                check(
                    "weekly_hub: 锦标赛在左、活动在右（活动磁贴偏移 1）且含描述句",
                    has_tournament
                        && has_activity
                        && order_ok
                        && joined.contains("锦标赛形制的活动"),
                    format!("joined=\"{joined}\""),
                    &mut checks,
                );
            }
            "weekly_reward_done.png" | "weekly_home_titani_done.png" => check(
                &format!("{base}: 含「获得的主要奖励」"),
                joined.contains("获得的主要奖励"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "weekly_event_home.png" => check(
                "weekly_event_home: 不含「获得的主要奖励」（进行中）",
                !joined.contains("获得的主要奖励"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "weekly_event_intro.png" => check(
                "weekly_event_intro: 含进入按钮（介绍页）",
                joined.contains("进入"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "weekly_intro_vsai_body.png" => check(
                "weekly_intro_vsai_body: 含「对阵AI」",
                joined.contains("对阵AI"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "weekly_advice_panel.png" => check(
                "weekly_advice_panel: 含「建议」",
                joined.contains("建议"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "weekly_events_list.png" | "weekly_events_list_1029.png" => check(
                &format!("{base}: 含「活动」"),
                joined.contains("活动"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "match_start_page.png" => check(
                "match_start_page: 含球场词 + 推进词（下一步/开始比赛/继续）",
                joined.contains("球场")
                    && (joined.contains("下一步")
                        || joined.contains("开始比赛")
                        || joined.contains("继续")),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            "fulltime_user_1.png" => check(
                "fulltime_user_1: 含「全场」（FullTime 规则的顶部终场词）",
                joined.contains("全场"),
                format!("joined=\"{joined}\""),
                &mut checks,
            ),
            _ => {}
        }
    }

    // ---- 输出对照表 ----
    println!(
        "==== 对照表（{} 张 val + {} 张 TestData）====",
        val_samples.len(),
        samples.len()
    );
    for r in &rows {
        println!("  {r}");
    }
    println!("---- val IoU 对照（阈值 0.5）----");
    println!("  GT 框 {val_gt} 个，匹配 {val_matched} 个，多余预测 {val_extra} 个");
    for m in &val_missed {
        println!("  漏检: {m}");
    }
    for e in &val_extras {
        println!("  多余: {e}");
    }
    println!("---- C# 期望断言（{} 项）----", checks.len());
    let mut failed: Vec<&Check> = Vec::new();
    for c in &checks {
        println!(
            "  [{}] {} -- {}",
            if c.passed { "一致" } else { "不一致" },
            c.name,
            c.detail
        );
        if !c.passed {
            failed.push(c);
        }
    }
    let passed = checks.len() - failed.len();
    println!(
        "汇总: 断言 {passed}/{} 一致；val IoU 匹配 {val_matched}/{val_gt}；总耗时 {:.1}s",
        checks.len(),
        t_all.elapsed().as_secs_f64()
    );
    // val IoU 汇总断言：GT 框匹配率不得低于 80%（低于则说明阈值/预处理/
    // 后处理与 C# 训练集口径有系统性偏差，需定位修掉）。
    // 注意：C9 把 NMS 改为 C# 的跨类抑制后，个别与高分异类框重叠的 GT 框
    // 会被压掉（C# 同样会压掉），匹配数会比旧的按类 NMS 少 1 个左右，
    // 属于对齐后的预期变化，不是回归。
    let iou_rate = if val_gt == 0 {
        1.0
    } else {
        val_matched as f64 / val_gt as f64
    };
    assert!(
        iou_rate >= 0.80,
        "val IoU 匹配率 {iou_rate:.2} < 0.80（{val_matched}/{val_gt}），漏检见上表"
    );
    assert!(
        failed.is_empty(),
        "{} 项 C# 期望对照不一致（见上表 [不一致] 行）",
        failed.len()
    );
}
