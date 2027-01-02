//! Local developer workspace. Never share the bot's live model or mutation paths.
use crate::bot_host::{base64_encode, BotHost};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tauri::Manager;
use v2_vision::{Bgra, Ep, YoloEngine, YOLO_CLASSES_11, YOLO_CLASS_COUNT_11};

mod assist;
pub(crate) use assist::{notify_sample, start_assistant};

type Row = [f64; 5];

use std::io::{self, Read};
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_TEXT: u64 = 65536;
const MAX_MODEL: u64 = 128 * 1024 * 1024;
const MAX_CLASSES: u64 = 16 * 1024;
// At most one candidate ORT session; release after each validation.
static CANDIDATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static REVIEW_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn fail(e: io::Error) -> String {
    e.to_string()
}

fn day_ok(day: &str) -> bool {
    day.len() == 8 && day.bytes().all(|c| c.is_ascii_digit())
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
        ["yolo11", "originals", day, name] => (*day, *name, true),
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

fn checked_file(root: &Path, path: &Path, max: u64) -> Result<Option<fs::File>, String> {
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
    let file = fs::File::open(path).map_err(fail)?;
    let opened = file.metadata().map_err(fail)?;
    if !opened.is_file() || opened.len() > max || opened.len() != meta.len() {
        return Err("样本文件已变化或超过大小限制".into());
    }
    Ok(Some(file))
}

fn bounded(root: &Path, path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = checked_file(root, path, max)? else {
        return Ok(None);
    };
    let len = file.metadata().map_err(fail)?.len();
    let mut bytes = Vec::with_capacity(len.min(max) as usize);
    file.take(max + 1).read_to_end(&mut bytes).map_err(fail)?;
    if bytes.len() as u64 != len || len > max {
        return Err("样本文件已变化或超过大小限制".into());
    }
    Ok(Some(bytes))
}

fn image_identity(root: &Path, path: &Path) -> Result<(u32, u32, String), String> {
    let file = checked_file(root, path, MAX_IMAGE)?.ok_or("样本已不存在")?;
    let meta = file.metadata().map_err(fail)?;
    let len = meta.len();
    // Only the gallery can reuse this fingerprint. Reads, saves and exports verify bytes again.
    type Index = BTreeMap<PathBuf, (std::time::SystemTime, u64, (u32, u32, String))>;
    static INDEX: std::sync::Mutex<Index> = std::sync::Mutex::new(BTreeMap::new());
    let modified = meta.modified().ok();
    if let Some((_, _, hit)) = INDEX
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .filter(|(time, size, _)| Some(*time) == modified && *size == len)
    {
        return Ok(hit.clone());
    }
    let mut input = file.take(MAX_IMAGE + 1);
    let mut header = [0u8; 24];
    input.read_exact(&mut header).map_err(fail)?;
    let (width, height) = dimensions(&header)?;
    let mut sha = Sha256::new();
    sha.update(header);
    let mut buf = [0u8; 32 * 1024];
    let mut total = 24;
    loop {
        let n = input.read(&mut buf).map_err(fail)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        total += n as u64;
    }
    if total != len || total > MAX_IMAGE {
        return Err("样本文件已变化或超过大小限制".into());
    }
    let digest = sha
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let result: (u32, u32, String) = (width, height, digest);
    if let Some(time) = modified {
        let mut index = INDEX.lock().unwrap_or_else(|e| e.into_inner());
        if index.len() >= 16384 {
            index.pop_first();
        }
        index.insert(path.to_owned(), (time, len, result.clone()));
    }
    Ok(result)
}

fn dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.len() < 24
        || bytes[8..12] != 13u32.to_be_bytes()
        || &bytes[12..16] != b"IHDR"
    {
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

fn validate_review(data: Vec<u8>) -> Result<String, String> {
    let text = String::from_utf8(data).map_err(|_| "复核文件编码无效")?;
    if text.is_empty() {
        return Ok(text); // Explicit zero-byte negative, not a blank draft.
    }
    let mut rows = Vec::new();
    for line in text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|l| !l.trim().is_empty())
    {
        let mut fields = line.split_whitespace();
        let id = fields
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|id| *id < YOLO_CLASS_COUNT_11)
            .ok_or("复核标注类别无效")?;
        let mut row = [0.0; 5];
        row[0] = id as f64;
        for value in &mut row[1..] {
            *value = fields
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .ok_or("复核标注坐标无效")?;
        }
        if fields.next().is_some() || rows.len() >= 300 {
            return Err("复核标注字段或数量无效".into());
        }
        rows.push(row);
    }
    labels(&rows, false)?;
    Ok(text)
}

fn has_archived_sample(root: &Path, sha: &str) -> Result<bool, String> {
    let Some(dir) = directory(root, &["yolo11", "originals"], false)? else {
        return Ok(false);
    };
    let name = format!("{sha}.png");
    for day in fs::read_dir(dir).map_err(fail)? {
        let day = day.map_err(fail)?;
        let Some(date) = day.file_name().into_string().ok().filter(|s| day_ok(s)) else {
            continue;
        };
        let Some(dir) = directory(root, &["yolo11", "originals", &date], false)? else {
            continue;
        };
        match fs::symlink_metadata(dir.join(&name)) {
            Ok(_) => return Ok(true), // Even damaged archive is evidence of a prior review attempt.
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(fail(e)),
        }
    }
    Ok(false)
}
fn active_review(
    root: &Path,
    sha: &str,
    archive_known: Option<bool>,
) -> Result<Option<Review>, String> {
    let base = root.join("yolo11/reviews").join(format!("{sha}.txt"));
    let revisions = directory(root, &["yolo11", "revisions", sha], false)?;
    let found = if directory(root, &["yolo11", "reviews"], false)?.is_some() {
        bounded(root, &base, MAX_TEXT)?
    } else {
        None
    };
    let Some(found) = found else {
        // A known history without its immutable base is damaged, never eligible for save.
        if revisions.is_some()
            || match archive_known {
                Some(known) => known,
                None => has_archived_sample(root, sha)?,
            }
        {
            return Err("复核初版已丢失，不能创建或覆盖复核".into());
        }
        return Ok(None);
    };
    let mut newest = (0, validate_review(found)?);
    if let Some(dir) = revisions {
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
            newest = (n, validate_review(data)?);
        }
    }
    if !fs::symlink_metadata(&base).map_err(fail)?.is_file() {
        return Err("复核初版正在变更，请刷新后重试".into());
    }
    Ok(Some(Review {
        text: newest.1,
        version: newest.0,
    }))
}

fn class_ids(text: &str) -> Vec<usize> {
    let mut found = [false; YOLO_CLASS_COUNT_11];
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
    // 门禁：若采样目录存在 classes.txt，必须严格匹配正式 11 类；避免把旧 9 类标注错当 11 类草稿。
    if let Some(parent) = path.parent() {
        let classes_path = parent.join("classes.txt");
        if let Ok(Some(bytes)) = bounded(root, &classes_path, MAX_CLASSES) {
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return String::new();
            };
            let matches_11 = text
                .trim_start_matches('\u{feff}')
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .eq(YOLO_CLASSES_11.iter().copied());
            if !matches_11 {
                return String::new();
            }
        }
    }
    bounded(root, &path.with_extension("txt"), MAX_TEXT)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

fn catalog_paths(root: &Path, parts: &[&str], skipped: &mut usize) -> Result<Vec<String>, String> {
    let Some(dir) = directory(root, parts, false)? else {
        return Ok(Vec::new());
    };
    let prefix = parts.join("/");
    let mut rels = Vec::new();
    for day in fs::read_dir(dir).map_err(fail)?.flatten() {
        let Some(date) = day.file_name().into_string().ok().filter(|s| day_ok(s)) else {
            continue;
        };
        let mut day_parts = parts.to_vec();
        day_parts.push(&date);
        let Ok(Some(dir)) = directory(root, &day_parts, false) else {
            *skipped += 1;
            continue;
        };
        let Ok(files) = fs::read_dir(dir) else {
            *skipped += 1;
            continue;
        };
        for file in files.flatten() {
            if let Ok(name) = file.file_name().into_string() {
                if name.ends_with(".png") {
                    rels.push(format!("{prefix}/{date}/{name}"));
                }
            }
        }
    }
    rels.sort_unstable_by(|a, b| b.cmp(a));
    Ok(rels)
}

fn captured_black(root: &Path, path: &Path) -> bool {
    bounded(root, &path.with_extension("meta.json"), MAX_TEXT)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|meta| meta["black"].as_bool())
        .unwrap_or(false)
}

// A journal contains the exact validated initial review. Recover only if
// its corresponding complete PNG was published before interruption.
fn recover(root: &Path) -> Result<(), String> {
    let _guard = REVIEW_WRITE_LOCK.lock().map_err(|_| "复核锁异常")?;
    let Some(dir) = directory(root, &["yolo11", "transactions"], false)? else {
        return Ok(());
    };
    for item in fs::read_dir(dir).map_err(fail)?.flatten() {
        let path = item.path();
        let Some((day, sha)) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        if !day_ok(day) || !hex_sha(sha) || path.extension().is_none_or(|s| s != "json") {
            continue;
        }
        let Ok(Some(raw)) = bounded(root, &path, MAX_TEXT * 2) else {
            continue;
        };
        let Ok((text, checksum)) = serde_json::from_slice::<(String, String)>(&raw) else {
            continue;
        };
        if hash(text.as_bytes()) != checksum || validate_review(text.as_bytes().to_vec()).is_err() {
            continue;
        }
        let archive = root
            .join("yolo11/originals")
            .join(day)
            .join(format!("{sha}.png"));
        let target = directory(root, &["yolo11", "reviews"], true)?
            .unwrap()
            .join(format!("{sha}.txt"));
        if !target.exists() {
            match bounded(root, &archive, MAX_IMAGE) {
                Ok(Some(bytes)) if hash(&bytes) == sha => {
                    if publish_bytes(&target, text.as_bytes()).is_err() {
                        continue;
                    }
                }
                Ok(None) => {}
                _ => continue,
            }
        }
        let _ = fs::remove_file(path);
    }
    Ok(())
}

fn catalog(root: &Path) -> Result<Value, String> {
    let mut skipped = 0usize;
    recover(root)?;
    let mut rels = catalog_paths(root, &["captures"], &mut skipped)?;
    // A current capture has its original draft/metadata, so prefer it over
    // archive-only copies, with stable newest-first ordering within each group.
    rels.extend(catalog_paths(root, &["yolo11", "originals"], &mut skipped)?);
    struct Entry {
        rel: String,
        date: String,
        dates: BTreeSet<String>,
        width: u32,
        height: u32,
        archived: bool,
    }
    let mut by_sha = BTreeMap::<String, Entry>::new();
    let mut known_archives = BTreeSet::new();
    for rel in rels {
        let Ok((date, name, archived)) = source_parts(&rel) else {
            continue;
        };
        if archived {
            known_archives.insert(name.trim_end_matches(".png").to_owned());
        }
        let path = root.join(&rel);
        if !archived && captured_black(root, &path) {
            skipped += 1;
            continue;
        }
        let Ok((width, height, sha)) = image_identity(root, &path) else {
            skipped += 1;
            continue;
        };
        if archived && name.strip_suffix(".png") != Some(sha.as_str()) {
            skipped += 1;
            continue;
        }
        let date = date.to_owned();
        by_sha
            .entry(sha)
            .and_modify(|e| {
                e.dates.insert(date.clone());
            })
            .or_insert_with(|| Entry {
                rel,
                date: date.clone(),
                dates: BTreeSet::from([date]),
                width,
                height,
                archived,
            });
    }

    let mut items = Vec::new();
    let mut counts = [0usize; YOLO_CLASS_COUNT_11];
    let mut reviewed = 0usize;
    let mut review_errors = 0usize;
    for (sha, entry) in by_sha {
        let review = match active_review(root, &sha, Some(known_archives.contains(&sha))) {
            Ok(value) => value,
            Err(_) => {
                // Corrupt, redirected or concurrently removed review: quarantine it in
                // the overview, rather than presenting a writable "pending" draft.
                review_errors += 1;
                continue;
            }
        };
        if entry.archived && review.is_none() {
            continue;
        }
        let assisted = assist::cached(root, &sha);
        let mut classes = review
            .as_ref()
            .map(|r| class_ids(&r.text))
            .unwrap_or_else(|| class_ids(&draft_text(root, &root.join(&entry.rel))));
        let mut styles = BTreeSet::new();
        if let Some(auto) = &assisted {
            for (i, row) in auto["suggestions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let id = row[0].as_f64().unwrap_or_default() as usize;
                if review.is_none() && !classes.contains(&id) {
                    classes.push(id);
                }
                if classes.contains(&id) {
                    if let Some(name) = auto["styles"][i].as_str() {
                        styles.insert(format!("{id} · {name}"));
                    }
                }
            }
        }
        if review.is_some() {
            reviewed += 1;
            for &id in &classes {
                counts[id] += 1;
            }
        }
        items.push(
            json!({"rel_path":entry.rel,"width":entry.width,"height":entry.height,
            "sha":sha,"date":entry.date,"dates":entry.dates,"assisted":assisted.is_some(),"styles":styles,"reviewed":review.is_some(),"classes":classes,
            "revision":review.as_ref().map(Review::revision)}),
        );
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
        json!({"paused":assist::PAUSED.load(std::sync::atomic::Ordering::Relaxed),"items":items,"counts":counts,"pending":total-reviewed,
        "reviewed":reviewed,"total":total,"missing":missing,"skipped":skipped,"review_errors":review_errors}),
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
            || !(0.0..(YOLO_CLASS_COUNT_11 as f64)).contains(&id)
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
    if matches!(action, "pause" | "resume") {
        assist::PAUSED.store(action == "pause", std::sync::atomic::Ordering::Relaxed);
        return Ok(json!({"paused":action=="pause"}));
    }
    if action == "catalog" {
        return catalog(root);
    }
    let _candidate = if action == "verify" {
        Some(
            CANDIDATE_LOCK
                .try_lock()
                .map_err(|_| "已有候选模型验证正在运行，请稍后重试")?,
        )
    } else {
        None
    };
    let (day, name, archived) = source_parts(rel)?;
    let path = root.join(rel);
    let bytes = bounded(root, &path, MAX_IMAGE)?.ok_or("采样原图已不存在，请刷新列表")?;
    dimensions(&bytes)?;
    let sha = hash(&bytes);
    if archived && name.strip_suffix(".png") != Some(&sha) {
        return Err("归档原图与原始文件摘要不一致".into());
    }
    if action == "previous" {
        if digest != sha {
            return Err("原图已变化".into());
        }
        let n = revision
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v < 100_000_000)
            .ok_or("无效版本")?;
        let target = if n == 0 {
            root.join("yolo11/reviews").join(format!("{sha}.txt"))
        } else {
            root.join("yolo11/revisions")
                .join(&sha)
                .join(format!("{n:08}.txt"))
        };
        return Ok(
            json!({"text":validate_review(bounded(root,&target,MAX_TEXT)?.ok_or("该版本不存在")?)?}),
        );
    }
    if action == "read" {
        let review = active_review(root, &sha, None)?;
        let text = review
            .as_ref()
            .map(|r| r.text.clone())
            .unwrap_or_else(|| draft_text(root, &path));
        return Ok(
            json!({"auto":assist::cached(root,&sha),"sha":sha,"image":base64_encode(&bytes),"text":text,
            "reviewed":review.is_some(),"classes":YOLO_CLASSES_11,
            "revision":review.as_ref().map(Review::revision),
            "history_count":review.as_ref().map(|r| r.version).unwrap_or(0)}),
        );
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
        let current = active_review(root, &sha, None)?;
        let (version, target) = match (action, current) {
            ("save", None) if !archived => {
                let dir = directory(root, &["yolo11", "reviews"], true)?.unwrap();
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
                let dir = directory(root, &["yolo11", "revisions", &sha], true)?.unwrap();
                (version, dir.join(format!("{version:08}.txt")))
            }
            ("save", _) => return Err("此图已有复核，请刷新并明确选择修订".into()),
            _ => return Err("复核版本已改变，请刷新后再修订".into()),
        };
        let archive = directory(root, &["yolo11", "originals", day], true)?
            .unwrap()
            .join(format!("{sha}.png"));
        let journal = if version == 0 {
            let path = directory(root, &["yolo11", "transactions"], true)?
                .unwrap()
                .join(format!("{day}-{sha}.json"));
            publish_bytes(
                &path,
                &serde_json::to_vec(&(&text, hash(text.as_bytes()))).map_err(|e| e.to_string())?,
            )?;
            Some(path)
        } else {
            None
        };
        if let Some(prior) = bounded(root, &archive, MAX_IMAGE)? {
            if prior != bytes {
                return Err("归档原图已变化，未保存标注".into());
            }
        } else {
            publish_bytes(&archive, &bytes)?;
        }
        publish_bytes(&target, text.as_bytes())?;
        if let Some(p) = journal {
            let _ = fs::remove_file(p);
        }
        return Ok(
            json!({"saved":true,"revision":Review{text,version}.revision(),"history_count":version}),
        );
    }

    if action != "verify" {
        return Err("未知操作".into());
    }
    let dir = directory(root, &["yolo11"], false)?.ok_or("请先放入候选模型")?;
    let model = dir.join("candidate.onnx");
    let classes = dir.join("classes.txt");
    let _model = checked_file(root, &model, MAX_MODEL)?
        .ok_or("请在 data/yolo11 放入 candidate.onnx（大小不超过 128 MiB）")?;
    let class_bytes = bounded(root, &classes, MAX_CLASSES)?
        .ok_or("请在 data/yolo11 放入 11 类 classes.txt（大小不超过 16 KiB）")?;
    let class_text = std::str::from_utf8(&class_bytes).map_err(|_| "类别文件必须是 UTF-8")?;
    if !class_text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .eq(YOLO_CLASSES_11.iter().copied())
    {
        return Err("候选模型类别文件必须严格使用 11 类固定顺序".into());
    }
    let mut engine = YoloEngine::new(
        model.to_str().ok_or("模型路径无效")?,
        Some(classes.to_str().ok_or("类别路径无效")?),
        2,
        Ep::Cpu,
    )
    .map_err(|e| e.to_string())?;
    if engine.classes != YOLO_CLASSES_11 {
        return Err("此处只验证 11 类候选模型".into());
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
pub async fn yolo_assist(
    app: tauri::AppHandle,
    items: Vec<(String, String)>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        let root = host.data_dir();
        let models = crate::bot_host::resolve_models_dir("", root);
        assist::batch(root, &models, items)
    })
    .await
    .map_err(|e| e.to_string())?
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_negatives_and_valid_eleven_class_boxes() {
        assert!(labels(&[], false).is_err());
        assert_eq!(labels(&[], true).unwrap(), "");
        for id in 0..YOLO_CLASS_COUNT_11 {
            assert!(labels(&[[id as f64, 0.5, 0.5, 1., 1.]], false).is_ok());
        }
        for id in [-1., 2.5, 11., f64::NAN] {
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
        let row = [10., 0.5, 0.5, 0.1, 0.1];
        assert!(inspect(&root, rel, "save", "wrong", &[row], false, None).is_err());
        assert!(labels(&[row, row], false).is_err());
        inspect(&root, rel, "save", sha, &[row], false, None).unwrap();
        assert!(inspect(&root, rel, "save", sha, &[], true, None).is_err());
        let after = read();
        assert_eq!(after["reviewed"], true);
        assert!(after["text"].as_str().unwrap().starts_with("10 "));
        assert_eq!(fs::read_to_string(txt).unwrap(), before["text"]);
        assert_eq!(catalog(&root).unwrap()["counts"][10], 1);
        assert_eq!(catalog(&root).unwrap()["total"], 1);
        let first = after["revision"].as_str().unwrap();
        assert!(inspect(&root, rel, "revise", sha, &[], true, None).is_err());
        assert!(inspect(&root, rel, "revise", sha, &[row], false, Some(first)).is_err());
        let revised = inspect(&root, rel, "revise", sha, &[], true, Some(first)).unwrap();
        assert_eq!(revised["history_count"], 1);
        assert_ne!(revised["revision"], first);
        assert!(inspect(&root, rel, "revise", sha, &[row], false, Some(first)).is_err());
        let prior = root.join("yolo11/reviews").join(format!("{sha}.txt"));
        assert_eq!(
            fs::read_to_string(prior).unwrap(),
            after["text"].as_str().unwrap()
        );
        fs::remove_file(path).unwrap();
        let index = catalog(&root).unwrap();
        assert_eq!(index["reviewed"], 1);
        assert_eq!(index["pending"], 0);
        assert_eq!(index["missing"].as_array().unwrap().len(), YOLO_CLASS_COUNT_11);
        let archived_rel = index["items"][0]["rel_path"].as_str().unwrap();
        assert!(archived_rel.starts_with("yolo11/originals/20261222/"));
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
        assert_eq!(active_review(&root, sha, None).unwrap().unwrap().version, 2);
        assert_eq!(
            fs::read(root.join("yolo11/revisions").join(sha).join("00000001.txt")).unwrap(),
            b""
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_counts_each_sha_once_across_pending_dates_and_archives() {
        let root = std::env::temp_dir().join(format!(
            "catalog-sha-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let raw = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/EfootballBot.Tests/TestData/match_start_page.png"),
        )
        .unwrap();
        let sha = hash(&raw);
        let first = "captures/20261220/a.png";
        let second = "captures/20261222/b.png";
        for rel in [first, second] {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, &raw).unwrap();
        }
        let pending = catalog(&root).unwrap();
        assert_eq!(pending["total"], 1);
        assert_eq!(pending["pending"], 1);
        assert_eq!(pending["items"][0]["sha"], sha);
        assert_eq!(
            pending["items"][0]["dates"],
            json!(["20261220", "20261222"])
        );

        inspect(
            &root,
            first,
            "save",
            &sha,
            &[[8., 0.5, 0.5, 0.1, 0.1]],
            false,
            None,
        )
        .unwrap();
        fs::remove_file(root.join(first)).unwrap();
        let reviewed = catalog(&root).unwrap();
        assert_eq!(reviewed["total"], 1);
        assert_eq!(reviewed["reviewed"], 1);
        assert_eq!(reviewed["pending"], 0);
        assert_eq!(reviewed["counts"][8], 1);
        assert_eq!(
            reviewed["items"][0]["dates"],
            json!(["20261220", "20261222"])
        );
        assert_eq!(reviewed["items"][0]["rel_path"], second);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_quarantines_corrupt_reviews_without_enabling_first_save() {
        let root = std::env::temp_dir().join(format!(
            "catalog-corrupt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/EfootballBot.Tests/TestData/match_start_page.png");
        let raw = fs::read(fixture).unwrap();
        let bad_rel = "captures/20261222/bad.png";
        let bad_path = root.join(bad_rel);
        fs::create_dir_all(bad_path.parent().unwrap()).unwrap();
        fs::write(&bad_path, &raw).unwrap();
        // Keep another valid-header candidate in the catalog to detect a whole-scan failure.
        let mut second = raw.clone();
        second.push(0);
        fs::write(root.join("captures/20261222/good.png"), second).unwrap();
        let sha = hash(&raw);
        let dir = root.join("yolo11/reviews");
        fs::create_dir_all(&dir).unwrap();
        let label = dir.join(format!("{sha}.txt"));
        for corrupt in [
            vec![0xff],
            vec![b'x'; MAX_TEXT as usize + 1],
            b" \r\n".to_vec(),
            b"11 .5 .5 .1 .1".to_vec(),
            b"0 .02 .5 .3 .3".to_vec(),
            b"0 .5 .5 .1 .1\n0 .5 .5 .1 .1".to_vec(),
        ] {
            fs::write(&label, &corrupt).unwrap();
            let index = catalog(&root).unwrap();
            assert_eq!(index["review_errors"], 1);
            assert_eq!(index["pending"], 1);
            assert_eq!(index["items"][0]["rel_path"], "captures/20261222/good.png");
            assert!(inspect(&root, bad_rel, "read", "", &[], false, None).is_err());
            assert!(inspect(&root, bad_rel, "save", &sha, &[], true, None).is_err());
            assert_eq!(fs::read(&label).unwrap(), corrupt);
        }
        fs::remove_file(&label).unwrap();
        let archive = root.join("yolo11/originals/20261221");
        fs::create_dir_all(&archive).unwrap();
        fs::write(archive.join(format!("{sha}.png")), &raw).unwrap();
        assert_eq!(catalog(&root).unwrap()["review_errors"], 1);
        assert!(inspect(&root, bad_rel, "save", &sha, &[], true, None).is_err());
        fs::create_dir_all(root.join("yolo11/revisions").join(&sha)).unwrap();
        assert_eq!(catalog(&root).unwrap()["review_errors"], 1);
        assert!(inspect(&root, bad_rel, "save", &sha, &[], true, None).is_err());
        assert!(!label.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
