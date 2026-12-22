//! Local developer workspace. Never share the bot's live model or mutation paths.
use crate::bot_host::{base64_encode, BotHost};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tauri::Manager;
use v2_vision::{Bgra, Ep, YoloEngine, YOLO_CLASSES_16};

type Row = [f64; 5];

use std::io::{self, Read};
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_TEXT: u64 = 65536;
static REVIEW_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn fail(e: io::Error) -> String {
    e.to_string()
}

fn day_ok(day: &str) -> bool {
    day.len() == 8 && day.bytes().all(|c| c.is_ascii_digit())
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn source_parts(rel: &str) -> Result<(&str, &str, bool), String> {
    let parts: Vec<_> = rel.split('/').collect();
    let (day, name, archived) = match parts.as_slice() {
        ["captures", day, name] => (*day, *name, false),
        ["yolo16", "originals", day, name] => (*day, *name, true),
        _ => return Err("请选择采样目录中的图片".into()),
    };
    let Some(stem) = name.strip_suffix(".png") else {
        return Err("采样文件名无效".into());
    };
    if !day_ok(day)
        || stem.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        || (archived && !hex_sha(stem))
    {
        return Err("采样文件名无效".into());
    }
    Ok((day, name, archived))
}

fn bounded(root: &Path, path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(fail(e)),
    };
    if !meta.is_file()
        || meta.len() > max
        || path.canonicalize().map_err(fail)?
            != root.canonicalize().map_err(fail)?.join(
                path.strip_prefix(root)
                    .map_err(|_| "文件不在开发工具目录中")?,
            )
    {
        return Err("样本文件无效、超限或路径被重定向".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)
        .map_err(fail)?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(fail)?;
    if bytes.len() as u64 > max {
        return Err("样本文件超过大小限制".into());
    }
    Ok(Some(bytes))
}

fn dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return Err("需要 PNG 原图".into());
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if w <= 640 || h == 0 || u64::from(w) * u64::from(h) > 16_777_216 {
        return Err("请选择宽度超过 640 的高清原图".into());
    }
    Ok((w, h))
}

// Validate each parent before creating its child, so junctions cannot redirect writes.
fn directory(root: &Path, parts: &[&str], create: bool) -> Result<Option<PathBuf>, String> {
    let canon = match root.canonicalize() {
        Ok(path) => path,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(fail(e)),
    };
    let mut path = root.to_path_buf();
    let mut expected = canon;
    for part in parts {
        path.push(part);
        expected.push(part);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(fail(e)),
            }
        }
        match path.canonicalize() {
            Ok(found) if found == expected && path.is_dir() => (),
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            _ => return Err("复核目录不能重定向".into()),
        }
    }
    Ok(Some(path))
}

fn publish_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut file = fs::File::create_new(&tmp).map_err(fail)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| publish(&tmp, path));
    let _ = fs::remove_file(tmp);
    result.map_err(|e| format!("未保存，已有结果不会覆盖。{e}"))
}

struct Review {
    text: String,
    version: u32,
}

impl Review {
    fn revision(&self) -> String {
        format!("{:08}-{}", self.version, hash(self.text.as_bytes()))
    }
}

fn active_review(root: &Path, sha: &str) -> Result<Option<Review>, String> {
    let Some(dir) = directory(root, &["yolo16", "reviews"], false)? else {
        return Ok(None);
    };
    let Some(found) = bounded(root, &dir.join(format!("{sha}.txt")), MAX_TEXT)? else {
        return Ok(None);
    };
    let mut newest = (0, found);
    if let Some(dir) = directory(root, &["yolo16", "revisions", sha], false)? {
        // Commits are append-only. No active pointer is separately updated.
        let max = fs::read_dir(&dir)
            .map_err(fail)?
            .filter_map(|entry| {
                let name = entry.ok()?.file_name();
                let stem = name.to_str()?.strip_suffix(".txt")?;
                if stem.len() != 8 || !stem.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n = stem.parse::<u32>().ok()?;
                (n > 0).then_some(n)
            })
            .max();
        if let Some(n) = max {
            let Some(data) = bounded(root, &dir.join(format!("{n:08}.txt")), MAX_TEXT)? else {
                return Err("复核历史正在变更，请刷新后重试".into());
            };
            newest = (n, data);
        }
    }
    Ok(Some(Review {
        text: String::from_utf8(newest.1).map_err(|_| "复核文件编码无效")?,
        version: newest.0,
    }))
}

fn class_ids(text: &str) -> Vec<usize> {
    let mut found = [false; 16];
    for id in text
        .lines()
        .filter_map(|l| l.split_whitespace().next()?.parse::<usize>().ok())
    {
        if id < found.len() {
            found[id] = true;
        }
    }
    found
        .iter()
        .enumerate()
        .filter_map(|(id, present)| present.then_some(id))
        .collect()
}

fn draft_text(root: &Path, path: &Path) -> String {
    bounded(root, &path.with_extension("txt"), MAX_TEXT)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

fn catalog(root: &Path) -> Result<Value, String> {
    let mut rels: Vec<_> = crate::sampling::list_samples(
        root,
        &crate::sampling::SampleFilter {
            source: "manual".to_string(),
            ..Default::default()
        },
    )
    .into_iter()
    .filter(|it| !it.black && (it.width == 0 || it.width > 640))
    .map(|it| it.rel_path)
    .collect();
    if let Some(dir) = directory(root, &["yolo16", "originals"], false)? {
        for day in fs::read_dir(dir).map_err(fail)?.flatten() {
            let Some(date) = day.file_name().into_string().ok().filter(|s| day_ok(s)) else {
                continue;
            };
            if let Some(dir) = directory(root, &["yolo16", "originals", &date], false)? {
                for file in fs::read_dir(dir).map_err(fail)?.flatten() {
                    if let Ok(name) = file.file_name().into_string() {
                        rels.push(format!("yolo16/originals/{date}/{name}"));
                    }
                }
            }
        }
    }
    let mut items = Vec::new();
    let mut counts = [0usize; 16];
    let mut reviewed = 0usize;
    let mut skipped = 0usize;
    let mut reviewed_date = std::collections::HashSet::new();
    for rel in rels {
        let Ok((date, name, archived)) = source_parts(&rel) else {
            continue;
        };
        let path = root.join(&rel);
        let Ok(Some(bytes)) = bounded(root, &path, MAX_IMAGE) else {
            skipped += 1;
            continue;
        };
        let Ok((width, height)) = dimensions(&bytes) else {
            skipped += 1;
            continue;
        };
        let sha = hash(&bytes);
        if archived && name.strip_suffix(".png") != Some(&sha) {
            skipped += 1;
            continue;
        }
        let review = active_review(root, &sha)?;
        if archived && review.is_none() {
            continue;
        } // Failed/interrupted save is not a review.
        if review.is_some() && !reviewed_date.insert((sha, date.to_string())) {
            continue;
        }
        let classes = review
            .as_ref()
            .map(|r| class_ids(&r.text))
            .unwrap_or_else(|| class_ids(&draft_text(root, &path)));
        if review.is_some() {
            reviewed += 1;
            for &id in &classes {
                counts[id] += 1;
            }
        }
        items.push(json!({"rel_path":rel,"width":width,"height":height,"date":date,
            "reviewed":review.is_some(),"classes":classes,"revision":review.as_ref().map(Review::revision)}));
    }
    items.sort_by(|a, b| {
        b["date"]
            .as_str()
            .cmp(&a["date"].as_str())
            .then_with(|| b["rel_path"].as_str().cmp(&a["rel_path"].as_str()))
    });
    let missing: Vec<_> = counts
        .iter()
        .enumerate()
        .filter_map(|(id, &n)| (n == 0).then_some(id))
        .collect();
    let total = items.len();
    Ok(
        json!({"items":items,"counts":counts,"pending":total-reviewed,
        "reviewed":reviewed,"total":total,"missing":missing,"skipped":skipped}),
    )
}

fn labels(rows: &[Row], negative: bool) -> Result<String, String> {
    if rows.len() > 300 || negative != rows.is_empty() {
        return Err("请标出目标或明确确认无目标".into());
    }
    let mut out = String::new();
    let mut seen = std::collections::HashSet::new();
    for &[id, x, y, w, h] in rows {
        if ![id, x, y, w, h].iter().all(|v| v.is_finite())
            || id.fract() != 0.0
            || !(0.0..16.0).contains(&id)
            || ![x, y, w, h].iter().all(|v| (0.0..=1.0).contains(v))
            || w < 0.00001
            || h < 0.00001
            || x - w / 2. < -0.000001
            || y - h / 2. < -0.000001
            || x + w / 2. > 1.000001
            || y + h / 2. > 1.000001
        {
            return Err("标注类别或边界无效".into());
        }
        let line = format!("{} {x:.8} {y:.8} {w:.8} {h:.8}\n", id as usize);
        if !seen.insert(line.clone()) {
            return Err("请移除重复标注框".into());
        }
        out.push_str(&line);
    }
    Ok(out)
}

// Publish only complete labels. A zero-byte file means a reviewed negative.
// std::fs::rename can replace an existing file; MoveFileW refuses to do that.
#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let parent = to.parent().unwrap().canonicalize()?;
    let (src, dst) = (
        wide(&from.canonicalize()?),
        wide(&parent.join(to.file_name().unwrap())),
    );
    // SAFETY: both nul-terminated buffers remain alive for this synchronous call.
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to)
}

fn inspect(
    root: &Path,
    rel: &str,
    action: &str,
    digest: &str,
    rows: &[Row],
    negative: bool,
    revision: Option<&str>,
) -> Result<Value, String> {
    if action == "catalog" {
        return catalog(root);
    }
    let (day, name, archived) = source_parts(rel)?;
    let path = root.join(rel);
    let bytes = bounded(root, &path, MAX_IMAGE)?.ok_or("采样原图已不存在，请刷新列表")?;
    dimensions(&bytes)?;
    let sha = hash(&bytes);
    if archived && name.strip_suffix(".png") != Some(&sha) {
        return Err("归档原图与原始文件摘要不一致".into());
    }
    if action == "read" {
        let review = active_review(root, &sha)?;
        let text = review
            .as_ref()
            .map(|r| r.text.clone())
            .unwrap_or_else(|| draft_text(root, &path));
        return Ok(json!({"sha":sha,"image":base64_encode(&bytes),"text":text,
            "reviewed":review.is_some(),"classes":YOLO_CLASSES_16,
            "revision":review.as_ref().map(Review::revision),
            "history_count":review.as_ref().map(|r| r.version).unwrap_or(0)}));
    }
    if digest != sha {
        return Err("图片已改变，请刷新后再操作".into());
    }
    if action == "save" || action == "revise" {
        // Validate the same source bytes before retaining an immutable reviewed original.
        v2_vision::decode_png_bytes_bgra(&bytes).map_err(fail)?;
        let text = labels(rows, negative)?;
        let _lock = REVIEW_WRITE_LOCK
            .lock()
            .map_err(|_| "复核锁异常，请重新打开应用")?;
        let current = active_review(root, &sha)?;
        let (version, target) = match (action, current) {
            ("save", None) if !archived => {
                let dir = directory(root, &["yolo16", "reviews"], true)?.unwrap();
                (0, dir.join(format!("{sha}.txt")))
            }
            ("revise", Some(current)) if revision == Some(current.revision().as_str()) => {
                if current.text == text {
                    return Err("标注未改变，不需要创建新版本".into());
                }
                let version = current
                    .version
                    .checked_add(1)
                    .filter(|n| *n < 100_000_000)
                    .ok_or("历史版本数达到上限")?;
                let dir = directory(root, &["yolo16", "revisions", &sha], true)?.unwrap();
                (version, dir.join(format!("{version:08}.txt")))
            }
            ("save", _) => return Err("此图已有复核，请刷新并明确选择修订".into()),
            _ => return Err("复核版本已改变，请刷新后再修订".into()),
        };
        let archive = directory(root, &["yolo16", "originals", day], true)?
            .unwrap()
            .join(format!("{sha}.png"));
        if let Some(prior) = bounded(root, &archive, MAX_IMAGE)? {
            if prior != bytes {
                return Err("归档原图已变化，未保存标注".into());
            }
        } else {
            publish_bytes(&archive, &bytes)?;
        }
        publish_bytes(&target, text.as_bytes())?;
        return Ok(
            json!({"saved":true,"revision":Review{text,version}.revision(),"history_count":version}),
        );
    }

    if action != "verify" {
        return Err("未知操作".into());
    }
    let dir = directory(root, &["yolo16"], false)?.ok_or("请先放入候选模型")?;
    let model = dir.join("candidate.onnx");
    let classes = dir.join("classes.txt");
    if !model.is_file()
        || !classes.is_file()
        || model.canonicalize().ok() != dir.canonicalize().ok().map(|p| p.join("candidate.onnx"))
        || classes.canonicalize().ok() != dir.canonicalize().ok().map(|p| p.join("classes.txt"))
    {
        return Err("请在 data/yolo16 放入 candidate.onnx 和十六类 classes.txt".into());
    }
    let mut engine = YoloEngine::new(
        model.to_str().ok_or("模型路径无效")?,
        Some(classes.to_str().ok_or("类别路径无效")?),
        2,
        Ep::Cpu,
    )
    .map_err(|e| e.to_string())?;
    if engine.classes != YOLO_CLASSES_16 {
        return Err("此处只验证十六类候选模型".into());
    }
    let (pixels, w, h) = v2_vision::decode_png_bytes_bgra(&bytes).map_err(fail)?;
    let frame = Bgra {
        data: &pixels,
        w,
        h,
        stride: w * 4,
    };
    let boxes = engine
        .detect(&frame, 0.25, 0.45)
        .map_err(|e| e.to_string())?;
    let suggestions: Vec<_> = boxes
        .iter()
        .take(300)
        .map(|d| [d.c as f32, d.x + d.w / 2., d.y + d.h / 2., d.w, d.h, d.s])
        .collect();
    Ok(json!({"spec":engine.model_spec().describe(),"suggestions":suggestions}))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn yolo_review(
    app: tauri::AppHandle,
    rel: String,
    action: String,
    digest: String,
    rows: Vec<Row>,
    negative: bool,
    revision: Option<String>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        inspect(
            host.data_dir(),
            &rel,
            &action,
            &digest,
            &rows,
            negative,
            revision.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[test]
fn only_explicit_negatives_and_valid_sixteen_class_boxes() {
    assert!(labels(&[], false).is_err());
    assert_eq!(labels(&[], true).unwrap(), "");
    for id in 0..16 {
        assert!(labels(&[[id as f64, 0.5, 0.5, 1., 1.]], false).is_ok());
    }
    for id in [-1., 2.5, 16., f64::NAN] {
        assert!(labels(&[[id, 0.5, 0.5, 1., 1.]], false).is_err());
    }
    assert!(labels(&[[2., 0., 0., 1., 1.]], false).is_err());
    assert!(labels(&[[2., 0.5, 0.5, 1.000001, 1.]], false).is_err());
    assert!(source_parts("captures/20261212/../x.png").is_err());
}

#[test]
fn review_is_bound_to_original_and_never_replaces_legacy_or_reviewed_labels() {
    let root = std::env::temp_dir().join(format!(
        "review-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let rel = "captures/20261222/a.png";
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/EfootballBot.Tests/TestData/match_start_page.png"),
        &path,
    )
    .unwrap();
    let txt = path.with_extension("txt");
    fs::write(&txt, "2 0.5 0.5 0.1 0.1").unwrap();
    let read = || inspect(&root, rel, "read", "", &[], false, None).unwrap();
    let before = read();
    assert_eq!(before["reviewed"], false);
    let sha = before["sha"].as_str().unwrap();
    let row = [15., 0.5, 0.5, 0.1, 0.1];
    assert!(inspect(&root, rel, "save", "wrong", &[row], false, None).is_err());
    assert!(labels(&[row, row], false).is_err());
    inspect(&root, rel, "save", sha, &[row], false, None).unwrap();
    assert!(inspect(&root, rel, "save", sha, &[], true, None).is_err());
    let after = read();
    assert_eq!(after["reviewed"], true);
    assert!(after["text"].as_str().unwrap().starts_with("15 "));
    assert_eq!(fs::read_to_string(txt).unwrap(), before["text"]);
    assert_eq!(catalog(&root).unwrap()["counts"][15], 1);
    assert_eq!(catalog(&root).unwrap()["total"], 1);
    let first = after["revision"].as_str().unwrap();
    assert!(inspect(&root, rel, "revise", sha, &[], true, None).is_err());
    assert!(inspect(&root, rel, "revise", sha, &[row], false, Some(first)).is_err());
    let revised = inspect(&root, rel, "revise", sha, &[], true, Some(first)).unwrap();
    assert_eq!(revised["history_count"], 1);
    assert_ne!(revised["revision"], first);
    assert!(inspect(&root, rel, "revise", sha, &[row], false, Some(first)).is_err());
    let prior = root.join("yolo16/reviews").join(format!("{sha}.txt"));
    assert_eq!(
        fs::read_to_string(prior).unwrap(),
        after["text"].as_str().unwrap()
    );
    fs::remove_file(path).unwrap();
    let index = catalog(&root).unwrap();
    assert_eq!(index["reviewed"], 1);
    assert_eq!(index["pending"], 0);
    assert_eq!(index["missing"].as_array().unwrap().len(), 16);
    let archived_rel = index["items"][0]["rel_path"].as_str().unwrap();
    assert!(archived_rel.starts_with("yolo16/originals/20261222/"));
    let archived = inspect(&root, archived_rel, "read", "", &[], false, None).unwrap();
    assert_eq!(archived["sha"], sha);
    assert_eq!(archived["text"], "");
    assert_eq!(archived["revision"], revised["revision"]);
    assert_eq!(archived["history_count"], 1);
    let second = revised["revision"].as_str().unwrap();
    inspect(
        &root,
        archived_rel,
        "revise",
        sha,
        &[row],
        false,
        Some(second),
    )
    .unwrap();
    assert_eq!(active_review(&root, sha).unwrap().unwrap().version, 2);
    assert_eq!(
        fs::read(root.join("yolo16/revisions").join(sha).join("00000001.txt")).unwrap(),
        b""
    );
    fs::remove_dir_all(root).unwrap();
}
