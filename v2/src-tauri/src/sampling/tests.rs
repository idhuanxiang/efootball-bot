use super::*;
use crate::frame_ring::{new_frame_ring, LatestFrame};

#[test]
fn diagnostic_space_respects_existing_files() {
    let dir = std::env::temp_dir().join(format!("yolo-budget-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("prior.meta.json");
    std::fs::write(&path, [0u8; 128]).unwrap();
    assert!(diagnostic_fits(&dir, 1024, 100));
    assert!(!diagnostic_fits(&dir, 256 * 1024 * 1024 - 4096, 0));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn diagnostic_reservation_shares_quota_without_claiming_a_pending_manual_write() {
    let state = new_sampling();
    let at = chrono::Local::now();
    let now = Instant::now();
    let reserved = reserve_diagnostic(&state, &at, now, 1, 1).unwrap();
    {
        let mut guard = state.lock().unwrap();
        guard.active = true;
        assert!(guard.at_limit(1));
        assert!(guard.pending_by_day.is_empty());
        assert_eq!(guard.saved_today, 0);
        assert!(!guard.manual_due(now, 1));
    }
    drop(reserved); // Full/disconnected queue or failed disk write.
    assert!(state.lock().unwrap().manual_due(now, 1));
    reserve_diagnostic(&state, &at, now + Duration::from_secs(2), 1, 1)
        .unwrap().saved();
    let guard = state.lock().unwrap();
    assert!(guard.pending_diagnostics_by_day.is_empty());
    assert_eq!(guard.saved_today, 1);
    assert!(guard.at_limit(1));
}

#[test]
fn sampling_state_throttles_and_caps() {
    let mut s = SamplingState::new();
    let t0 = Instant::now();
    assert!(!s.manual_due(t0, 4000), "未激活不采");
    s.active = true;
    s.interval_ms = 5000;
    assert!(s.manual_due(t0, 4000));
    s.last_attempt = Some(t0);
    s.saved_today += 1;
    assert!(
        !s.manual_due(t0 + Duration::from_secs(4), 4000),
        "间隔未到不采"
    );
    assert!(s.manual_due(t0 + Duration::from_secs(5), 4000));
    // 可疑帧按 kind 节流 60s。
    assert!(s.suspicious_due("stale", t0, 60, 4000));
    assert!(!s.suspicious_due("stale", t0 + Duration::from_secs(30), 60, 4000));
    assert!(s.suspicious_due("error", t0 + Duration::from_secs(30), 60, 4000));
    // 单日上限。
    s.saved_today = 4000;
    assert!(!s.manual_due(t0 + Duration::from_secs(10), 4000));
}

#[test]
fn continuous_sampling_uses_800ms_floor_without_changing_default_or_quota() {
    assert_eq!(v2_core::config::FrameDumpConfig::default().interval_ms, 10_000);
    assert_eq!(normalized_interval_ms(10_000), 10_000);
    for interval in [-1, 0, 799, 800] {
        assert_eq!(normalized_interval_ms(interval), 800);
        let mut s = SamplingState::new();
        s.active = true;
        s.interval_ms = interval;
        let now = Instant::now();
        s.last_attempt = Some(now);
        assert!(!s.manual_due(now + Duration::from_millis(799), 2));
        assert_eq!(s.standalone_retry_delay(now), Duration::from_millis(250));
        assert_eq!(
            s.standalone_retry_delay(now + Duration::from_millis(799)),
            Duration::from_millis(1),
        );
        assert!(s.manual_due(now + Duration::from_millis(800), 2));
        s.saved_today = 2;
        assert!(!s.manual_due(now + Duration::from_millis(800), 2));
    }
    assert_eq!(normalized_interval_ms(801), 801);
}
#[test]
fn manual_pending_reserves_daily_slots_and_stop_keeps_queue() {
    let state = new_sampling();
    let mut s = state.lock().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    s.writer = Some(tx);
    s.active = true;
    let now = Instant::now();
    let ticket = s.manual_ticket(now, 1).unwrap();
    let day = s.day.clone();
    s.pending_by_day.insert(day.clone(), 1);
    s.last_attempt = Some(now);
    assert!(!s.manual_due(now + Duration::from_secs(10), ticket.1));
    let status = s.stop_manual();
    assert!(status.contains("后台待写 1 帧"));
    assert_eq!(rx.try_recv().err(), Some(mpsc::TryRecvError::Empty));
    assert!(s.manual_ticket(now + Duration::from_secs(10), 2).is_none());
    s.settle_sample(&day, true, false);
    assert_eq!(s.saved_today, 1);
    assert!(s.pending_by_day.is_empty());
    s.rollover_to("20990101".into());
    s.pending_by_day.insert(day.clone(), 1);
    s.settle_sample(&day, true, false);
    assert_eq!(s.saved_today, 0);
}

#[test]
fn paired_saves_at_identical_instant_keep_both_images_and_their_labels() {
    let dir = std::env::temp_dir().join(format!("v2-sample-unique-{}", std::process::id()));
    let at = chrono::Local::now();
    let first = LatestFrame::new(vec![255, 0, 0], 1, 1, false, std::time::SystemTime::now());
    let second = LatestFrame::new(vec![0, 255, 0], 1, 1, false, std::time::SystemTime::now());
    let a = save_paired_image_at(&dir, &first, "manual", "first",
        &[detect(4, 0.9, 0.2, 0.1, 0.2, 0.1)], &[], PageKind::MainMenu, at).unwrap();
    let b = save_paired_image_at(&dir, &second, "manual", "second",
        &[detect(4, 0.9, 0.6, 0.1, 0.2, 0.1)], &[], PageKind::MainMenu, at).unwrap();
    let snap = save_paired_image_at(&dir, &first, "manual-snap", "snap",
        &[], &[], PageKind::Unknown, at).unwrap();
    assert_eq!(snap.parent(), a.parent());
    assert!(!snap.with_extension("txt").exists());
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), first.png().unwrap());
    assert_eq!(std::fs::read(&b).unwrap(), second.png().unwrap());
    assert_ne!(std::fs::read(a.with_extension("txt")).unwrap(),
               std::fs::read(b.with_extension("txt")).unwrap());
    assert!(std::fs::read_to_string(a.with_extension("meta.json")).unwrap().contains("first"));
    assert!(std::fs::read_to_string(b.with_extension("meta.json")).unwrap().contains("second"));
    remove_sample(&a);
    assert!(!a.exists() && !a.with_extension("txt").exists());
    assert!(b.exists() && b.with_extension("txt").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn raw_manual_sampling_saves_non_black_frame_and_updates_saved_today() {
    let dir = std::env::temp_dir().join(format!(
        "v2-raw-manual-sample-{}-{}",
        std::process::id(),
        chrono::Local::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let state = new_sampling();
    start_manual(&state, &dir, 2000).unwrap();
    let ticket = {
        let mut s = state.lock().unwrap();
        s.manual_ticket(Instant::now(), 10).unwrap()
    };
    let frame = Frame {
        w: 4,
        h: 4,
        stride: 16,
        bgra: vec![200u8; 64],
        dbg: String::new(),
    };
    enqueue_raw_manual(&state, ticket, frame);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if state.lock().unwrap().saved_today >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(state.lock().unwrap().saved_today, 1);
    let stop_msg = state.lock().unwrap().stop_manual();
    assert!(stop_msg.contains("今日已存 1 帧"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_latest_frame_writes_png_and_meta() {
    let ring = new_frame_ring();
    let dir = std::env::temp_dir().join(format!("v2-sample-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        save_latest_frame(&dir, &ring, "manual", "x").is_none(),
        "无帧不写盘"
    );
    ring.lock().unwrap().latest = Some(std::sync::Arc::new(LatestFrame::new(
        vec![0; 640 * 360 * 3], 640, 360, false, std::time::SystemTime::now(),
    )));
    let path = save_latest_frame(&dir, &ring, "manual", "手动采样").unwrap();
    assert!(path.exists());
    assert!(path.with_extension("meta.json").exists());
    let sus = save_latest_frame(&dir, &ring, "stale", "陈旧帧重建").unwrap();
    assert!(sus.parent().unwrap().ends_with("suspicious"));
    assert!(dir
        .join("suspicious")
        .join(format!(
            "{}-prompt.md",
            chrono::Local::now().format("%Y%m%d")
        ))
        .exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn list_samples_scans_both_dirs_and_filters() {
    let dir = std::env::temp_dir().join(format!("v2-sample-list-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let caps = dir.join("captures").join("20261205");
    let caps_old = dir.join("captures").join("20261204");
    let sus = dir.join("suspicious");
    for d in [&caps, &caps_old, &sus] {
        std::fs::create_dir_all(d).unwrap();
    }
    let png = b"\x89PNG\r\n\x1a\n";
    let write_meta = |p: &Path, meta: &str| {
        std::fs::write(p, png).unwrap();
        std::fs::write(p.with_extension("meta.json"), meta).unwrap();
    };
    // 手动：12-05 两条（一条带标注结论 + .txt，一条无 meta），12-04 一条。
    write_meta(
        &caps.join("120000.png"),
        r#"{"at":"2026-12-05 12:00:00","kind":"manual","width":1280,"height":720,"black":false,"detail":"手动采样","labels":{"verdict":"clean","clean":3,"review":1,"rejected":0,"needs_review":false,"ocr_hard":[]}}"#,
    );
    std::fs::write(caps.join("120000.txt"), "0 0.5 0.5 0.1 0.1\n").unwrap();
    std::fs::write(caps.join("120100.png"), png).unwrap();
    write_meta(
        &caps_old.join("235959.png"),
        r#"{"at":"2026-12-04 23:59:59","kind":"manual","width":1280,"height":720,"black":false,"detail":"手动采样"}"#,
    );
    // 可疑：stale 一条（带 meta），error 一条（无 meta，kind 从文件名取）。
    write_meta(
        &sus.join("120200-stale.png"),
        r#"{"at":"2026-12-05 12:02:00","kind":"stale","width":1280,"height":720,"black":false,"detail":"陈旧帧"}"#,
    );
    std::fs::write(sus.join("120300-error.png"), png).unwrap();
    // 非 png 文件不应进表。
    std::fs::write(sus.join("20261205-prompt.md"), "- x\n").unwrap();

    let all = list_samples(&dir, &SampleFilter::default());
    assert_eq!(all.len(), 5, "3 条手动 + 2 条可疑");
    // 最新在前（at 字典序即时间序）。
    assert!(
        all.windows(2).all(|w| w[0].at >= w[1].at),
        "应按 at 倒序：{:?}",
        all.iter().map(|i| &i.at).collect::<Vec<_>>()
    );
    let by_name = |n: &str| all.iter().find(|i| i.name == n).unwrap();
    let m = by_name("120000.png");
    assert_eq!(m.source, "manual");
    assert_eq!(m.kind, "manual");
    assert_eq!(m.at, "2026-12-05 12:00:00");
    assert_eq!(m.width, 1280);
    assert_eq!(m.labels_verdict.as_deref(), Some("clean"));
    assert_eq!(m.labels_clean, 3);
    assert_eq!(m.labels_review, 1);
    assert!(m.has_txt);
    assert_eq!(m.rel_path, "captures/20261205/120000.png");
    // 无 meta 的手动帧：at 由日期目录 + 文件名拼出。
    assert_eq!(by_name("120100.png").at, "2026-12-05 12:01:00");
    assert_eq!(by_name("120100.png").labels_verdict, None);
    assert!(!by_name("120100.png").has_txt);
    // 无 meta 的可疑帧：kind 从文件名取。
    assert_eq!(by_name("120300-error.png").kind, "error");
    assert_eq!(by_name("120300-error.png").source, "suspicious");

    // 过滤：来源 / kind / 日期。
    let manual = list_samples(
        &dir,
        &SampleFilter {
            source: "manual".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(manual.len(), 3);
    let stale = list_samples(
        &dir,
        &SampleFilter {
            kind: "stale".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(stale.len(), 1);
    let day5 = list_samples(
        &dir,
        &SampleFilter {
            date: "20261205".to_string(),
            ..Default::default()
        },
    );
    // 12-05：手动 2 条 + 可疑 stale 1 条；无 meta 的 error 帧按本地
    // 修改时间归属（时区不同结果不同），不断言它，只断言不含 12-04 的。
    for n in ["120000.png", "120100.png", "120200-stale.png"] {
        assert!(day5.iter().any(|i| i.name == n), "12-05 应含 {n}");
    }
    assert!(day5.iter().all(|i| i.name != "235959.png"));
    let day4 = list_samples(
        &dir,
        &SampleFilter {
            date: "20261204".to_string(),
            ..Default::default()
        },
    );
    assert!(day4.iter().any(|i| i.name == "235959.png"));
    assert!(day4.iter().all(|i| i.name != "120000.png"));
    std::fs::remove_dir_all(&dir).ok();
}

fn detect(c: i32, s: f32, x: f32, y: f32, w: f32, h: f32) -> Detect {
    Detect { c, s, x, y, w, h }
}

fn word(text: &str, x: f32, y: f32, w: f32, h: f32, score: f32) -> Word {
    Word {
        text: text.to_string(),
        x,
        y,
        w,
        h,
        score,
    }
}

#[test]
fn yolo_line_is_six_decimals() {
    assert_eq!(
        to_yolo_line(4, 0.5, 0.116, 0.571, 0.06),
        "4 0.500000 0.116000 0.571000 0.060000"
    );
}

#[test]
fn audit_splits_clean_review_and_drops_low() {
    // 类别 4（item_row）0.9 → clean；类别 2（btn_confirm）0.5 → review；
    // 0.2 → 丢弃；类别 11 越界 → 丢弃；w 0.001 → 丢弃。
    let audit = audit_labels(
        &[
            detect(4, 0.9, 0.4, 0.1, 0.2, 0.1),
            detect(2, 0.5, 0.4, 0.3, 0.2, 0.1),
            detect(2, 0.2, 0.4, 0.5, 0.2, 0.1),
            detect(11, 0.9, 0.4, 0.5, 0.2, 0.1),
            detect(4, 0.9, 0.4, 0.5, 0.001, 0.1),
        ],
        &[],
        PageKind::MainMenu,
    );
    assert_eq!(audit.clean.len(), 1);
    assert_eq!(audit.clean[0].class_id, 4);
    assert_eq!(
        audit.clean[0].to_yolo_line(),
        "4 0.500000 0.150000 0.200000 0.100000"
    );
    assert_eq!(audit.review.len(), 1);
    assert!(!audit.drop_frame);
    assert!(audit.needs_review, "有 review 框应需复核");
}

#[test]
fn footer_conflicts_stay_in_review_without_relabelling_or_crossing_boxes() {
    let button = |c| detect(c, 0.95, 0.77, 0.88, 0.20, 0.09);
    for (c, caption, conflict) in [
        (2, "跳过", true), (10, "下一步", true), (10, "OK", true),
        (10, "SKIP", false), (2, "继续", false), (2, "确定", false),
    ] {
        let result = audit_labels(
            &[button(c)],
            &[word(caption, 0.83, 0.91, 0.08, 0.03, 0.95)],
            PageKind::Unknown,
        );
        assert_eq!(result.needs_review, conflict, "{c} {caption}");
        if conflict {
            assert_eq!(result.review[0].c, c);
            assert!(result.clean.is_empty() && !result.drop_frame);
        } else {
            assert_eq!(result.clean[0].class_id, c as usize);
        }
    }
    let same = audit_labels(&[button(2), button(10)], &[], PageKind::InMatch);
    assert!(same.clean.is_empty());
    assert_eq!(same.review.len(), 2);
    let adjacent = audit_labels(
        &[button(2), detect(10, 0.90, 0.65, 0.88, 0.10, 0.09)],
        &[word("跳过", 0.65, 0.91, 0.07, 0.02, 0.95),
          word("跳过", 0.82, 0.91, 0.07, 0.02, 0.50)],
        PageKind::MainMenu,
    );
    assert_eq!(adjacent.clean.len(), 2);
    assert!(!adjacent.needs_review);
}

#[test]
fn audit_excludes_non_finite_boxes_and_invalid_scores() {
    let audit = audit_labels(
        &[detect(2, f32::NAN, 0.2, 0.1, 0.2, 0.1),
          detect(2, 1.01, 0.2, 0.1, 0.2, 0.1),
          detect(2, 0.92, f32::INFINITY, 0.1, 0.2, 0.1),
          detect(10, 0.44, 0.2, 0.1, f32::NAN, 0.1)],
        &[],
        PageKind::Unknown,
    );
    assert!(audit.clean.is_empty() && audit.review.is_empty());
}

#[test]
fn audit_intercepts_bottom_right_btn_back_and_drops_cutscene() {
    // btn_back（类别 1）中心 (0.85, 0.85) → 右下角误检，剔除；
    // 无 clean 框、无菜单返回词、InMatch → 整帧丢弃。
    let audit = audit_labels(
        &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
        &[word("跳过", 0.8, 0.85, 0.1, 0.05, 1.0)],
        PageKind::InMatch,
    );
    assert_eq!(audit.clean.len(), 0);
    assert_eq!(audit.rejected.len(), 1);
    assert_eq!(audit.rejected[0].reason, "mislabel_skip_as_btn_back");
    assert!(audit.drop_frame);
    assert_eq!(audit.drop_reason, Some("mislabel_skip_as_btn_back"));
    assert!(!audit.needs_review, "丢弃的帧不需复核");
    // 同页有真「返回」词 → 不丢帧（只剔框）。
    let audit2 = audit_labels(
        &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
        &[word("返回", 0.1, 0.1, 0.1, 0.05, 1.0)],
        PageKind::InMatch,
    );
    assert!(!audit2.drop_frame);
    // 菜单页 → 不丢帧。
    let audit3 = audit_labels(
        &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
        &[],
        PageKind::MainMenu,
    );
    assert!(!audit3.drop_frame);
    // 左下角 btn_back 不是误检（cx < 0.70）→ 进 clean。
    let audit4 = audit_labels(
        &[detect(1, 0.9, 0.05, 0.8, 0.1, 0.1)],
        &[],
        PageKind::InMatch,
    );
    assert_eq!(audit4.clean.len(), 1);
    assert!(!audit4.drop_frame);
}

#[test]
fn inspect_ocr_hard_case_reasons() {
    // 低置信度词 + 含数字的比分冒号 → low_conf + hard_digits_low_conf；
    // 24 字长行 + 低置信度 → long_line_low_conf。
    let reasons = inspect_ocr_hard_case(&[
        word("1:0", 0.1, 0.1, 0.1, 0.05, 0.5),
        word(
            "这是一行很长很长很长很长很长很长的正文内容啊啊啊",
            0.1,
            0.2,
            0.5,
            0.05,
            0.5,
        ),
    ]);
    assert!(
        reasons.iter().any(|r| r == "low_conf:2"),
        "原因：{reasons:?}"
    );
    assert!(reasons.contains(&"hard_digits_low_conf".to_string()));
    assert!(reasons.contains(&"long_line_low_conf".to_string()));
    assert!(inspect_ocr_hard_case(&[]).is_empty());
}

#[test]
fn write_labels_writes_txt_and_classes_once() {
    let dir = std::env::temp_dir().join(format!("v2-labels-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let audit = audit_labels(
        &[
            detect(4, 0.9, 0.4, 0.1, 0.2, 0.1),
            detect(2, 0.5, 0.4, 0.3, 0.2, 0.1),
        ],
        &[],
        PageKind::MainMenu,
    );
    assert_eq!(
        write_labels(&dir, "120000", &audit).unwrap(),
        LabelWrite::Clean
    );
    let txt = std::fs::read_to_string(dir.join("120000.txt")).unwrap();
    assert_eq!(txt, "4 0.500000 0.150000 0.200000 0.100000\n");
    let classes = std::fs::read_to_string(dir.join("classes.txt")).unwrap();
    let class_lines: Vec<&str> = classes.lines().collect();
    assert_eq!(class_lines, YOLO_CLASSES_11);
    // review 框进了 review/ 子目录。
    let review_txt = std::fs::read_to_string(dir.join("review").join("120000.txt")).unwrap();
    assert!(review_txt.starts_with("2 "));
    // 无 clean 框时不写 .txt。
    let audit2 = audit_labels(
        &[detect(2, 0.5, 0.4, 0.3, 0.2, 0.1)],
        &[],
        PageKind::MainMenu,
    );
    assert_eq!(
        write_labels(&dir, "120001", &audit2).unwrap(),
        LabelWrite::ReviewOnly
    );
    assert!(!dir.join("120001.txt").exists());
    assert!(dir.join("review").join("120001.txt").exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn write_labels_preserves_11_class_ids_and_refuses_legacy_9_class_dir() {
    let audit = audit_labels(
        &[
            detect(9, 0.9, 0.4, 0.1, 0.2, 0.1),
            detect(10, 0.85, 0.7, 0.8, 0.2, 0.1),
        ],
        &[],
        PageKind::MainMenu,
    );
    assert_eq!(audit.clean.len(), 2);
    assert_eq!(audit.clean[0].class_id, 9);
    assert_eq!(audit.clean[1].class_id, 10);

    let dir = std::env::temp_dir().join(format!("v2-labels-legacy9-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let legacy = "player_card\nbtn_back\nbtn_cancel\ncoin_bar\nmatch_hud\nmodal_dialog\nmain_menu\nsettings_row\nloading_spinner\n";
    std::fs::write(dir.join("classes.txt"), legacy).unwrap();
    let err = write_labels(&dir, "should_fail", &audit).unwrap_err();
    assert!(err.contains("11"), "unexpected error: {err}");
    assert!(!dir.join("should_fail.txt").exists());
    let review = audit_labels(
        &[detect(10, 0.44, 0.7, 0.8, 0.2, 0.1)],
        &[],
        PageKind::MainMenu,
    );
    assert!(write_labels(&dir, "review_only", &review).is_err());
    assert!(!dir.join("review").exists());
    assert_eq!(std::fs::read_to_string(dir.join("classes.txt")).unwrap(), legacy);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn write_labels_reports_failure_on_unwritable_target() {
    // P1-11：写目标不可写（dir 本身是个文件）时返回 Err，不谎称已存；
    // 调用方收到 Err 后不计 note_saved。
    let file =
        std::env::temp_dir().join(format!("v2-labels-fail-{}.tmp", std::process::id()));
    std::fs::write(&file, b"x").unwrap();
    let audit = audit_labels(
        &[detect(4, 0.9, 0.4, 0.1, 0.2, 0.1)],
        &[],
        PageKind::MainMenu,
    );
    let err = write_labels(&file, "120000", &audit).expect_err("不可写目标应返回 Err");
    assert!(err.contains("120000"), "错误应指明哪个样本：{err}");
    std::fs::remove_file(&file).ok();
}

#[test]
fn flow_collection_retains_clean_training_and_unlabelled_review_separately() {
    let dir = std::env::temp_dir().join(format!("v2-flow-labels-{}", std::process::id()));
    let image = LatestFrame::new(vec![42, 18, 120], 1, 1, false, std::time::SystemTime::now());
    let mut obs = v2_bot::Observation::default();
    obs.words.push(word("我的联赛", 0.2, 0.4, 0.1, 0.05, 0.95));
    obs.detects.push(detect(4, 0.95, 0.2, 0.4, 0.2, 0.1));
    let clean = save_collection_image(&dir, &image, &obs, PageKind::MainMenu).unwrap();
    assert!(clean.starts_with(dir.join("training")));
    assert!(clean.with_extension("txt").is_file());
    let evidence = std::fs::read_to_string(clean.with_extension("ocr.json")).unwrap();
    assert!(evidence.contains("我的联赛"));
    assert!(evidence.contains(r#""qualified_for_training":true"#));
    obs.detects[0].s = 0.4;
    let review = save_collection_image(&dir, &image, &obs, PageKind::MainMenu).unwrap();
    assert!(review.starts_with(dir.join("review")));
    assert!(!review.with_extension("txt").exists());
    let evidence = std::fs::read_to_string(review.with_extension("ocr.json")).unwrap();
    assert!(evidence.contains(r#""qualified_for_training":false"#));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn save_with_labels_drops_cutscene_and_writes_clean() {
    let dir = std::env::temp_dir().join(format!("v2-labels-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let image = LatestFrame::new(vec![216, 53, 8], 1, 1, false, std::time::SystemTime::now());
    let ring = new_frame_ring();
    ring.lock().unwrap().latest = Some(std::sync::Arc::new(LatestFrame::new(
        vec![0, 0, 255], 1, 1, false, std::time::SystemTime::now(),
    )));
    // 过场跳过反标帧 → 整帧丢弃，什么都不写。
    let dropped = save_paired_image(
        &dir,
        &image,
        "manual",
        "手动采样",
        &[detect(1, 0.9, 0.8, 0.8, 0.1, 0.1)],
        &[word("跳过", 0.8, 0.85, 0.1, 0.05, 1.0)],
        PageKind::InMatch,
    );
    assert!(dropped.is_none());
    assert!(
        std::fs::read_dir(dir.join("captures"))
            .map(|mut d| d.next().is_none())
            .unwrap_or(true),
        "丢弃帧不应落盘"
    );
    // 正常帧 → PNG + .txt + meta.labels。
    let path = save_paired_image(
        &dir,
        &image,
        "manual",
        "手动采样",
        &[detect(4, 0.9, 0.4, 0.1, 0.2, 0.1)],
        &[],
        PageKind::MainMenu,
    )
    .expect("正常帧应落盘");
    assert!(path.with_extension("txt").exists());
    assert_eq!(std::fs::read(&path).unwrap(), image.png().unwrap());
    let diagnostic = save_unpaired_diagnostic(&dir, &ring, "OCR 失败").unwrap();
    assert!(diagnostic.starts_with(dir.join("diagnostics").join("unpaired-sampling")));
    assert!(!diagnostic.with_extension("txt").exists());
    assert_ne!(std::fs::read(&path).unwrap(), std::fs::read(&diagnostic).unwrap());
    let diag_meta = std::fs::read_to_string(diagnostic.with_extension("meta.json")).unwrap();
    assert!(diag_meta.contains(r#""same_capture":false"#));
    let meta = std::fs::read_to_string(path.with_extension("meta.json")).expect("meta 应存在");
    assert!(meta.contains(r#""same_capture":true"#));
    assert!(
        meta.contains("\"verdict\":\"clean\""),
        "meta 应记 verdict：{meta}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn manual_sample_queue_full_and_disconnected_never_block_or_leak_pending() {
    let (tx, rx) = mpsc::sync_channel(1);
    let today = chrono::Local::now().format("%Y%m%d").to_string();
    let mut state = SamplingState::new();
    state.active = true;
    state.epoch = 1;
    state.day = today.clone();
    state.writer = Some(tx);
    let shared = Arc::new(Mutex::new(state));

    let mk_frame = || Frame {
        bgra: vec![128; 16],
        w: 2,
        h: 2,
        stride: 8,
        dbg: String::new(),
    };

    enqueue_raw_manual(&shared, (1, 100), mk_frame());
    {
        let mut g = shared.lock().unwrap();
        let s = g.status();
        assert_eq!((s.pending, s.dropped_today), (1, 0));
        g.last_attempt = None;
    }

    // Queue full: must drop without blocking and keep pending == 1.
    enqueue_raw_manual(&shared, (1, 100), mk_frame());
    {
        let mut g = shared.lock().unwrap();
        let s = g.status();
        assert_eq!((s.pending, s.dropped_today), (1, 1));
        g.last_attempt = None;
    }

    // Disconnected writer: drops, clears pending_by_day, and detaches writer.
    drop(rx);
    enqueue_raw_manual(&shared, (1, 100), mk_frame());
    let mut g = shared.lock().unwrap();
    let s = g.status();
    assert_eq!((s.pending, s.dropped_today), (0, 2));
    assert!(g.writer.is_none());
}
