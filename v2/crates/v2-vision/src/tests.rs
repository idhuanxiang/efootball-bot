use super::*;

#[test]
fn replay_heading_requires_adjacent_aligned_confident_fragments() {
    let a = Word { text: "比赛".into(), x: 0.14, y: 0.08, w: 0.025, h: 0.025, score: 0.99 };
    let b = Word { text: "回放".into(), x: 0.163, y: 0.081, score: 0.97, ..a.clone() };
    let mut words = vec![a.clone(), b.clone()];
    join_replay_heading(&mut words);
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].text, "比赛回放");
    assert_eq!(words[0].score, 0.97);
    assert!((words[0].w - 0.048).abs() < 1e-6);
    for other in [
        Word { x: 0.24, ..b.clone() },
        Word { y: 0.12, ..b.clone() },
        Word { score: 0.7, ..b.clone() },
        Word { text: "回访".into(), ..b.clone() },
    ] {
        let mut words = vec![a.clone(), other];
        join_replay_heading(&mut words);
        assert_eq!(words.len(), 2);
    }
}

#[test]
fn ep_diagnostic_line_reports_effective_eps_and_missing_engines() {
    let line = ep_diagnostic_line(Ep::Dml, Some(Ep::Cpu), Some(Ep::Dml), 960, 8, false);
    assert!(line.contains("请求 dml"), "{line}");
    assert!(line.contains("实际生效 YOLO=cpu OCR=dml"), "{line}");
    assert!(
        line.contains("OCR det_limit=960 线程=8 int8=false"),
        "{line}"
    );
    // 引擎缺失时显示“无”，不把请求值冒充成实际生效值。
    let line = ep_diagnostic_line(Ep::Cpu, None, None, 960, 2, true);
    assert!(line.contains("实际生效 YOLO=无 OCR=无"), "{line}");
    assert!(line.contains("请求 cpu"), "{line}");
}

#[test]
fn yolo_classes_match_classes_txt_order() {
    let shipped = include_str!("../../../../src/EfootballBot/models/yolo/classes.txt");
    assert_eq!(shipped.lines().collect::<Vec<_>>(), YOLO_CLASSES_11);
    let mut swapped_6_7 = YOLO_CLASSES_11.map(str::to_owned);
    swapped_6_7.swap(6, 7);
    let mut swapped_0_1 = YOLO_CLASSES_11.map(str::to_owned);
    swapped_0_1.swap(0, 1);
    let mut extra_12 = YOLO_CLASSES_11.map(str::to_owned).to_vec();
    extra_12.push("extra_label".to_owned());

    assert!(!compatible_yolo_classes(&swapped_6_7));
    assert!(!compatible_yolo_classes(&swapped_0_1));
    assert!(!compatible_yolo_classes(&swapped_6_7[..6]));
    assert!(!compatible_yolo_classes(&[]));
    assert!(!compatible_yolo_classes(&YOLO_CLASSES_11.map(str::to_owned)[..10]));
    assert!(!compatible_yolo_classes(&extra_12));
    assert!(compatible_yolo_classes(&YOLO_CLASSES_11.map(str::to_owned)));
    assert!(
        !compatible_yolo_classes(&vision_core::infer::YOLO_CLASSES.map(str::to_owned)),
        "legacy 9-class table must be rejected by live runtime"
    );
    assert!(
        !compatible_yolo_classes(&vision_core::infer::YOLO_CLASSES_16.map(str::to_owned)),
        "candidate 16-class table must never enter live bot decisions"
    );
    assert_eq!(YOLO_CLASSES_11.len(), 11);
    assert_eq!(YOLO_CLASSES_11[0], "player_card");
    assert_eq!(YOLO_CLASSES_11[3], "main_menu");
    assert_eq!(YOLO_CLASSES_11[10], "skip_prompt");
}

#[test]
fn from_models_dir_rejects_non_11_class_and_loads_formal_11_class() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let shipped_onnx = manifest.join("../../../src/EfootballBot/models/yolo/yolo26n.onnx");
    let shipped_classes = manifest.join("../../../src/EfootballBot/models/yolo/classes.txt");
    if !shipped_onnx.is_file() || !shipped_classes.is_file() {
        panic!("missing shipped yolo26n.onnx or classes.txt at {}", shipped_onnx.display());
    }

    let make_temp_dir = |tag: &str| {
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-11class-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("yolo")).unwrap();
        dir
    };
    let copy_onnx = |dir: &Path| {
        let dst = dir.join("yolo/yolo26n.onnx");
        if std::fs::hard_link(&shipped_onnx, &dst).is_err() {
            std::fs::copy(&shipped_onnx, &dst).unwrap();
        }
    };

    let mut swapped_11 = YOLO_CLASSES_11;
    swapped_11.swap(0, 1);
    let legacy_9 = vision_core::infer::YOLO_CLASSES.join("\n");
    let swapped_11_txt = swapped_11.join("\n");
    let candidate_16 = vision_core::infer::YOLO_CLASSES_16.join("\n");

    for (tag, classes_txt) in [
        ("legacy9", Some(legacy_9.as_str())),
        ("swapped11", Some(swapped_11_txt.as_str())),
        ("missing_classes", None),
        ("candidate16", Some(candidate_16.as_str())),
    ] {
        let dir = make_temp_dir(tag);
        copy_onnx(&dir);
        if let Some(txt) = classes_txt {
            std::fs::write(dir.join("yolo/classes.txt"), txt).unwrap();
        }
        let res = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default());
        assert!(
            res.is_err(),
            "case {tag} must reject YOLO and error when OCR is also missing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Positive control: shipped 11-class model loads with 640x640x11 spec.
    let dir = make_temp_dir("positive11");
    copy_onnx(&dir);
    std::fs::copy(&shipped_classes, dir.join("yolo/classes.txt")).unwrap();
    let vision = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default())
        .expect("formal 11-class YOLO should load cleanly");
    let yolo = vision.yolo.as_ref().expect("formal 11-class YOLO engine must be Some");
    assert_eq!(yolo.classes, YOLO_CLASSES_11);
    let spec = yolo.model_spec();
    assert_eq!((spec.input_w, spec.input_h, spec.classes), (640, 640, 11));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn from_models_dir_rejects_wrong_dimensions_even_with_formal_11_classes() {
    fn varint(mut value: u64, out: &mut Vec<u8>) {
        while value >= 128 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }
    fn number(out: &mut Vec<u8>, key: u64, value: u64) {
        varint(key << 3, out);
        varint(value, out);
    }
    fn bytes(out: &mut Vec<u8>, key: u64, value: &[u8]) {
        varint((key << 3) | 2, out);
        varint(value.len() as u64, out);
        out.extend_from_slice(value);
    }
    fn info(name: &[u8], dims: &[usize]) -> Vec<u8> {
        let mut shape = Vec::new();
        for &dim in dims {
            let mut field = Vec::new();
            number(&mut field, 1, dim as u64);
            bytes(&mut shape, 1, &field);
        }
        let mut tensor = Vec::new();
        number(&mut tensor, 1, 1);
        bytes(&mut tensor, 2, &shape);
        let mut kind = Vec::new();
        bytes(&mut kind, 1, &tensor);
        let mut value = Vec::new();
        bytes(&mut value, 1, name);
        bytes(&mut value, 2, &kind);
        value
    }
    fn synthetic_onnx(in_dims: &[usize], out_dims: &[usize], names_meta: &str) -> Vec<u8> {
        let data = vec![0.0_f32; out_dims.iter().product()];
        let mut initializer = Vec::new();
        for &dim in out_dims {
            number(&mut initializer, 1, dim as u64);
        }
        number(&mut initializer, 2, 1);
        bytes(&mut initializer, 8, b"constant");
        let raw = data.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        bytes(&mut initializer, 9, &raw);
        let mut node = Vec::new();
        bytes(&mut node, 1, b"constant");
        bytes(&mut node, 2, b"predictions");
        bytes(&mut node, 4, b"Identity");
        let mut graph = Vec::new();
        bytes(&mut graph, 1, &node);
        bytes(&mut graph, 2, b"synthetic_bad_yolo");
        bytes(&mut graph, 5, &initializer);
        bytes(&mut graph, 11, &info(b"image", in_dims));
        bytes(&mut graph, 12, &info(b"predictions", out_dims));
        let mut opset = Vec::new();
        number(&mut opset, 2, 13);
        let mut model = Vec::new();
        number(&mut model, 1, 8);
        bytes(&mut model, 7, &graph);
        bytes(&mut model, 8, &opset);
        for (key, value) in [("names", names_meta), ("end2end", "false")] {
            let mut entry = Vec::new();
            bytes(&mut entry, 1, key.as_bytes());
            bytes(&mut entry, 2, value.as_bytes());
            bytes(&mut model, 14, &entry);
        }
        model
    }

    let names_11 = format!(
        "{{{}}}",
        YOLO_CLASSES_11
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{i}: '{n}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let classes_txt = YOLO_CLASSES_11.join("\n");

    for (tag, in_dims, out_dims) in [
        ("bad_input_320", vec![1, 3, 320, 320], vec![1, 15, 16]),
        ("bad_output_9class", vec![1, 3, 640, 640], vec![1, 13, 16]),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-baddim-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("yolo")).unwrap();
        std::fs::write(
            dir.join("yolo/yolo26n.onnx"),
            synthetic_onnx(&in_dims, &out_dims, &names_11),
        )
        .unwrap();
        std::fs::write(dir.join("yolo/classes.txt"), &classes_txt).unwrap();
        let res = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default());
        assert!(
            res.is_err(),
            "case {tag} must reject mismatched ONNX dimensions without panic"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn box_iou_identical_is_one_and_disjoint_is_zero() {
    assert!((box_iou((0.1, 0.1, 0.2, 0.2), (0.1, 0.1, 0.2, 0.2)) - 1.0).abs() < 1e-6);
    assert_eq!(box_iou((0.0, 0.0, 0.1, 0.1), (0.9, 0.9, 0.1, 0.1)), 0.0);
    // 半重叠：交 0.1*0.2=0.02，并 0.04+0.04-0.02=0.06 → 1/3
    assert!((box_iou((0.0, 0.0, 0.2, 0.2), (0.1, 0.0, 0.2, 0.2)) - 1.0 / 3.0).abs() < 1e-6);
}

#[test]
fn resolve_ep_is_cpu_by_default_and_dml_is_windows_only() {
    assert_eq!(default_ep(), Ep::Cpu);
    assert_eq!(resolve_ep("cpu"), Ep::Cpu);
    assert_eq!(resolve_ep("bogus"), Ep::Cpu);
    // cuda 在所有平台都认（有 CUDA EP 时用，无则回落 CPU 并记日志，不静默）。
    assert_eq!(resolve_ep("cuda"), Ep::Cuda);
    assert_eq!(Ep::from_name("cuda"), Ep::Cuda);
    #[cfg(not(windows))]
    assert_eq!(resolve_ep("dml"), Ep::Cpu);
    #[cfg(not(windows))]
    assert_eq!(resolve_ep("auto"), Ep::Cpu);
    #[cfg(windows)]
    assert_eq!(resolve_ep("dml"), Ep::Dml);
}

#[test]
fn ocr_tier_fallback_only_loads_an_installed_small_after_tiny_failure() {
    use OcrModelTier::{Small, Tiny};
    let (tier, got) = load_ocr_tier(Tiny, || panic!("successful Tiny cannot check Small"), Some);
    assert_eq!((tier, got), (Tiny, Some(Tiny)));

    let mut attempts = Vec::new();
    let (tier, got) = load_ocr_tier(Tiny, || true, |t| {
        attempts.push(t);
        (t == Small).then_some(t)
    });
    assert_eq!(attempts, [Tiny, Small]);
    assert_eq!((tier, got), (Small, Some(Small)));

    assert_eq!(load_ocr_tier::<()>(Tiny, || false, |t| {
        assert_eq!(t, Tiny);
        None
    }), (Tiny, None));
    assert_eq!(load_ocr_tier::<()>(Tiny, || true, |_| None), (Tiny, None));
    assert_eq!(load_ocr_tier::<()>(Small, || panic!("Small never falls back"), |t| {
        assert_eq!(t, Small);
        None
    }), (Small, None));
}

#[test]
fn select_ocr_model_paths_prefers_int8_when_present() {
    let dir = std::env::temp_dir().join(format!(
        "v2-vision-int8-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let v6 = dir.join("v6");
    let int8 = v6.join("int8");
    std::fs::create_dir_all(&int8).unwrap();
    std::fs::write(v6.join("PP-OCRv6_det_small.onnx"), b"fp32").unwrap();
    std::fs::write(v6.join("PP-OCRv6_rec_small.onnx"), b"fp32").unwrap();
    // 只有 rec 有 int8：det 走 fp32，rec 走 int8。
    std::fs::write(int8.join("PP-OCRv6_rec_small_int8.onnx"), b"int8").unwrap();
    let (det, rec, det_int8, rec_int8) =
        select_ocr_model_paths(&dir, OcrModelTier::Small, true);
    assert!(!det_int8 && rec_int8);
    assert!(det.ends_with("PP-OCRv6_det_small.onnx"));
    assert!(rec.ends_with("PP-OCRv6_rec_small_int8.onnx"));
    // prefer_int8=false 时全部走 fp32。
    let (_, _, det_int8, rec_int8) = select_ocr_model_paths(&dir, OcrModelTier::Small, false);
    assert!(!det_int8 && !rec_int8);
    // int8 文件缺失时回退 fp32。
    std::fs::remove_file(int8.join("PP-OCRv6_rec_small_int8.onnx")).unwrap();
    let (_, _, det_int8, rec_int8) = select_ocr_model_paths(&dir, OcrModelTier::Small, true);
    assert!(!det_int8 && !rec_int8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn select_ocr_model_paths_tier_tiny_uses_v6_tiny_and_small_uses_v6() {
    // P2-3：档位决定模型目录——Tiny 走 v6_tiny/，Small 走 v6/。
    let dir = PathBuf::from("/tmp/v2-vision-tier-test");
    let (det, rec, det_int8, rec_int8) =
        select_ocr_model_paths(&dir, OcrModelTier::Tiny, true);
    assert_eq!(det, dir.join("v6_tiny").join("PP-OCRv6_det_tiny.onnx"));
    assert_eq!(rec, dir.join("v6_tiny").join("PP-OCRv6_rec_tiny.onnx"));
    // tiny 没有 int8 量化版：prefer_int8=true 也恒为 false。
    assert!(!det_int8 && !rec_int8);
    let (det, rec, _, _) = select_ocr_model_paths(&dir, OcrModelTier::Tiny, false);
    assert_eq!(det, dir.join("v6_tiny").join("PP-OCRv6_det_tiny.onnx"));
    assert_eq!(rec, dir.join("v6_tiny").join("PP-OCRv6_rec_tiny.onnx"));
    let (det, rec, _, _) = select_ocr_model_paths(&dir, OcrModelTier::Small, true);
    assert_eq!(det, dir.join("v6").join("PP-OCRv6_det_small.onnx"));
    assert_eq!(rec, dir.join("v6").join("PP-OCRv6_rec_small.onnx"));
}

#[test]
fn vision_options_default_tier_is_small() {
    // 默认档位 Tiny，与 AppConfig.ocr_tier 一致。
    assert_eq!(VisionOptions::default().tier, OcrModelTier::Tiny);
}

#[test]
fn open_capturer_is_unsupported_on_linux() {
    #[cfg(not(windows))]
    {
        let err = open_capturer("auto", 0)
            .err()
            .expect("Linux 上 open_capturer 应返回 Unsupported 错误");
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }
}

#[test]
fn load_image_rejects_unknown_extension() {
    let err = load_image_bgra(Path::new("x.bmp")).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
}

fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w,
        h,
        score: 0.9,
    }
}

#[test]
fn norm_text_len_strips_spaces_and_punctuation() {
    assert_eq!(norm_text_len("对阵 AI"), 4);
    assert_eq!(norm_text_len("比 赛："), 2);
    assert_eq!(norm_text_len("，、。"), 0);
}

#[test]
fn fragment_lines_only_picks_fragment_rows() {
    // 第 1 行：3 个单字词 → 碎词行；第 2 行：2 个双字词 → 平均词长 2，不治；
    // 第 3 行：只有 1 个词 → 不治。
    let words = vec![
        word("前", 0.1, 0.10, 0.05, 0.05),
        word("往", 0.16, 0.10, 0.05, 0.05),
        word("比", 0.22, 0.10, 0.05, 0.05),
        word("对阵", 0.1, 0.20, 0.10, 0.05),
        word("AI", 0.21, 0.20, 0.08, 0.05),
        word("设置", 0.1, 0.30, 0.10, 0.05),
    ];
    let lines = fragment_lines(&words, 12);
    assert_eq!(lines, vec![0..3]);
}

#[test]
fn fragment_lines_respects_max_lines() {
    let mut words = Vec::new();
    for row in 0..3 {
        let y = 0.1 + row as f32 * 0.1;
        words.push(word("前", 0.1, y, 0.05, 0.05));
        words.push(word("往", 0.16, y, 0.05, 0.05));
    }
    assert_eq!(fragment_lines(&words, 2).len(), 2);
    assert_eq!(fragment_lines(&words, 0).len(), 0);
}

#[test]
fn from_models_dir_errors_when_both_engines_missing() {
    // 模型目录为空：YOLO 与 OCR 皆无 → Err（旧行为是 Ok 空 Vision）。
    let dir = std::env::temp_dir().join(format!(
        "v2-vision-empty-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let err = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default())
        .err()
        .expect("空模型目录应返回 Err");
    assert!(err.to_string().contains("均未加载"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn from_models_dir_degrades_corrupt_yolo_but_keeps_ocr_missing() {
    // 损坏的 YOLO 文件 + 缺失 OCR：YOLO 降级为 None，OCR 也无 → 仍返回 Err，
    // 但不能 panic（损坏文件不得拖垮装配流程本身）。
    let dir = std::env::temp_dir().join(format!(
        "v2-vision-corrupt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("yolo")).unwrap();
    std::fs::write(dir.join("yolo/yolo26n.onnx"), b"not an onnx model").unwrap();
    let res = Vision::from_models_dir(&dir, default_ep(), VisionOptions::default());
    assert!(
        res.is_err(),
        "YOLO 损坏且 OCR 缺失时应返回 Err（不是 panic）"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recognize_and_detect_matches_sequential_on_real_frame() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let models = root.join("src/EfootballBot/models");
    let sample = root.join("tests/EfootballBot.Tests/TestData/match_start_page.png");
    if !models.join("yolo/yolo26n.onnx").is_file() || !sample.is_file() {
        eprintln!("skipping: models or match_start_page.png missing");
        return;
    }
    let (pixels, w, h) = load_image_bgra(&sample).expect("decode match_start_page.png");
    let frame = Bgra { data: &pixels, w, h, stride: w * 4 };
    fn words_key(words: &[Word]) -> Vec<(&str, [u32; 5])> {
        words
            .iter()
            .map(|word| {
                (
                    word.text.as_str(),
                    [word.x, word.y, word.w, word.h, word.score].map(f32::to_bits),
                )
            })
            .collect()
    }
    let dets_key = |dets: &[Detect]| -> Vec<(i32, [u32; 5])> {
        dets.iter()
            .map(|d| (d.c, [d.s, d.x, d.y, d.w, d.h].map(f32::to_bits)))
            .collect()
    };

    let Ok(mut cpu_vision) = Vision::from_models_dir_with_threads(
        &models,
        Ep::Cpu,
        VisionOptions {
            tier: OcrModelTier::Tiny,
            ocr_ep: Ep::Cpu,
            prefer_int8: false,
            ..Default::default()
        },
        4,
    ) else {
        eprintln!("skipping: ORT DLL unavailable for CPU Vision");
        return;
    };
    assert!(!cpu_vision.can_parallel_ocr_and_yolo());
    let seq_words = cpu_vision.recognize_frame(&frame, false).expect("cpu seq ocr");
    let seq_dets = cpu_vision.detect(&frame, 0.25, 0.45).expect("cpu seq yolo");
    let (par_words, _, par_dets, _) = cpu_vision.recognize_and_detect(&frame, false, 0.25, 0.45);
    let par_words = par_words.expect("cpu fallback ocr");
    let par_dets = par_dets.expect("cpu fallback yolo");
    assert_eq!(words_key(&par_words), words_key(&seq_words));
    assert_eq!(dets_key(&par_dets), dets_key(&seq_dets));
    drop(cpu_vision);

    if !ep_registration_available(Ep::Dml) {
        eprintln!("skipping parallel DML check: DirectML unavailable");
        return;
    }
    let mut adapters = inference_selection::eligible_adapters();
    // Prefer Intel iGPU when present so idle measurements match calibration winner.
    adapters.sort_by_key(|a| (!a.name.to_ascii_lowercase().contains("intel"), a.index));
    let Some(adapter) = adapters.first() else {
        eprintln!("skipping parallel DML check: no eligible adapters");
        return;
    };
    let Ok(mut mixed) = Vision::from_models_dir_with_threads(
        &models,
        Ep::Dml,
        VisionOptions {
            tier: OcrModelTier::Tiny,
            yolo_device: Some(adapter.index),
            ocr_ep: Ep::Cpu,
            ocr_device: None,
            prefer_int8: false,
            ..Default::default()
        },
        8,
    ) else {
        eprintln!("skipping parallel DML check: mixed Vision failed to load");
        return;
    };
    if !mixed.can_parallel_ocr_and_yolo() {
        eprintln!(
            "skipping parallel DML check: fell back (yolo={:?} ocr={:?})",
            mixed.yolo_ep, mixed.ocr_ep
        );
        return;
    }
    // Warmup both paths once, then verify exact parity.
    let exp_words = mixed.recognize_frame(&frame, false).expect("mixed seq ocr");
    let exp_dets = mixed.detect(&frame, 0.25, 0.45).expect("mixed seq yolo");
    let (got_words, _, got_dets, _) = mixed.recognize_and_detect(&frame, false, 0.25, 0.45);
    let got_words = got_words.expect("mixed par ocr");
    let got_dets = got_dets.expect("mixed par yolo");
    assert_eq!(words_key(&got_words), words_key(&exp_words));
    assert_eq!(dets_key(&got_dets), dets_key(&exp_dets));

    let p50 = |mut v: Vec<f64>| -> f64 {
        v.sort_by(f64::total_cmp);
        (v[(v.len() - 1) / 2] + v[v.len() / 2]) / 2.0
    };
    let mut seq_ms = Vec::with_capacity(6);
    let mut par_ms = Vec::with_capacity(6);
    let mut ocr_ms = Vec::with_capacity(6);
    let mut yolo_ms = Vec::with_capacity(6);
    for _ in 0..6 {
        let t_seq = std::time::Instant::now();
        let sw = mixed.recognize_frame(&frame, false).expect("seq ocr");
        let sd = mixed.detect(&frame, 0.25, 0.45).expect("seq yolo");
        seq_ms.push(t_seq.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(words_key(&sw), words_key(&exp_words));
        assert_eq!(dets_key(&sd), dets_key(&exp_dets));

        let t_par = std::time::Instant::now();
        let (pw, oe, pd, ye) = mixed.recognize_and_detect(&frame, false, 0.25, 0.45);
        par_ms.push(t_par.elapsed().as_secs_f64() * 1000.0);
        ocr_ms.push(oe.as_secs_f64() * 1000.0);
        yolo_ms.push(ye.as_secs_f64() * 1000.0);
        assert_eq!(words_key(&pw.expect("par ocr")), words_key(&exp_words));
        assert_eq!(dets_key(&pd.expect("par yolo")), dets_key(&exp_dets));
    }
    println!(
        "parallel_parity_ok adapter={}({}) seq_p50_ms={:.2} par_p50_ms={:.2} ocr_p50_ms={:.2} yolo_p50_ms={:.2}",
        adapter.index,
        adapter.name,
        p50(seq_ms),
        p50(par_ms),
        p50(ocr_ms),
        p50(yolo_ms),
    );
}
