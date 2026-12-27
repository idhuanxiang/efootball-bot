//! Offline proposals only. Never call the gameplay engine or create a review.
use super::*;
type Proposal = [f64; 6];

fn overlap(a: &Proposal, b: &Proposal) -> f64 {
    let shared = |i: usize| {
        ((a[i] + a[i + 2] / 2.).min(b[i] + b[i + 2] / 2.)
            - (a[i] - a[i + 2] / 2.).max(b[i] - b[i + 2] / 2.))
        .max(0.)
    };
    let area = shared(1) * shared(2);
    area / (a[3] * a[4] + b[3] * b[4] - area).max(1e-9)
}

fn push(out: &mut Vec<Proposal>, p: Proposal) {
    if out.len() >= 300 || p.iter().any(|x| !x.is_finite()) || p[3] < 0.002 || p[4] < 0.002 {
        return;
    }
    if let Some(old) = out.iter_mut().find(|a| {
        (a[0] == p[0] || ([10., 11.].contains(&a[0]) && [10., 11.].contains(&p[0])))
            && overlap(a, &p) > 0.6
    }) {
        if old[5] < p[5] {
            *old = p;
        }
    } else {
        out.push(p);
    }
}

fn draft_id(name: &str) -> Option<usize> {
    YOLO_CLASSES_16.iter().position(|label| *label == name)
}

#[test]
fn live_labels_map_by_name_and_unsupported_prompts_are_not_drafted() {
    assert_eq!(v2_vision::YOLO_CLASSES_11.map(draft_id),
        [Some(0), Some(1), Some(2), Some(4), Some(5), Some(9), Some(10), Some(13), Some(14), Some(15), None]);
}

fn detect(engine: &mut YoloEngine, frame: &Bgra<'_>) -> Result<Vec<Proposal>, String> {
    let mut out = vec![];
    for d in engine
        .detect(frame, 0.25, 0.45)
        .map_err(|e| e.to_string())?
    {
        let Some(id) = engine.classes.get(d.c as usize).and_then(|name| draft_id(name)) else { continue; };
        let w = d.w.min(1. - d.x);
        let h = d.h.min(1. - d.y);
        push(
            &mut out,
            [
                id as f64,
                d.x as f64 + w as f64 / 2.,
                d.y as f64 + h as f64 / 2.,
                w as f64,
                h as f64,
                d.s as f64,
            ],
        );
    }
    Ok(out)
}

// Connected regions on a small grid. Geometry scores are hints, not model probabilities.
fn visual(f: &Bgra<'_>, out: &mut Vec<Proposal>) -> (bool, u64) {
    const W: usize = 480;
    const H: usize = 270;
    let mut tags = vec![0u8; W * H];
    let mut gradient = 0usize;
    let mut brightness = [0usize; 64];
    let mut light = 0;
    for y in 0..H {
        let mut prev = 0i32;
        for x in 0..W {
            let offset = (y * f.h as usize / H) * f.stride as usize + (x * f.w as usize / W) * 4;
            let b = f.data[offset];
            let g = f.data[offset + 1];
            let r = f.data[offset + 2];
            let l = (r as i32 + 2 * g as i32 + b as i32) / 4;
            if x > 0 {
                gradient += (l - prev).unsigned_abs() as usize;
            }
            prev = l;
            light += l as usize;
            brightness[y * 8 / H * 8 + x * 8 / W] += l as usize;
            tags[y * W + x] = if r > 245 && b > 245 && g > 245 {
                1
            } else if r < 66 && b > 210 && g > 110 {
                2
            } else if r < 32 && g < 48 && b > 118 && x < W / 4 && y > H * 8 / 10 {
                6
            } else if r < 90 && g > 182 && b < 158 {
                3
            } else if (212..=240).contains(&r) && r.abs_diff(g) < 5 && r.abs_diff(b) < 5 {
                4
            } else if (39..=61).contains(&r) && r.abs_diff(g) < 6 && b >= r && b - r < 16 {
                5
            } else {
                0
            };
        }
    }
    let mut stack = vec![];
    // Dark settings drawer masks the underlying match controls.
    let drawer = (0..H)
        .filter(|y| tags[y * W + W * 53 / 100] == 5 && tags[y * W + W * 98 / 100] == 5)
        .count()
        > H / 2;
    if drawer {
        out.clear();
        push(out, [9., 0.756, 0.527, 0.486, 0.944, 0.58]);
    }
    let mut blue = false;
    let mut neutral = vec![];
    for start in 0..tags.len() {
        let t = tags[start];
        if t == 0 {
            continue;
        }
        tags[start] = 0;
        stack.push(start);
        let (mut l, mut r, mut u, mut d, mut n) = (W, 0, H, 0, 0);
        while let Some(i) = stack.pop() {
            let x = i % W;
            let y = i / W;
            l = l.min(x);
            r = r.max(x);
            u = u.min(y);
            d = d.max(y);
            n += 1;
            for j in [
                i.wrapping_sub(W),
                i + W,
                if x > 0 { i - 1 } else { i },
                if x < W - 1 { i + 1 } else { i },
            ] {
                if tags.get(j) == Some(&t) {
                    tags[j] = 0;
                    stack.push(j);
                }
            }
        }
        let (w, h) = ((r - l + 1) as f64, (d - u + 1) as f64);
        let fill = n as f64 / (w * h);
        let x = (l + r + 1) as f64 / (2. * W as f64);
        let y = (u + d + 1) as f64 / (2. * H as f64);
        let rect = |id: f64| [id, x, y, w / W as f64, h / H as f64, 0.54];
        if t == 6
            && (78. ..=99.).contains(&w)
            && (13. ..=22.).contains(&h)
            && fill > 0.65
            && x < 0.15
            && y > 0.89
        {
            push(out, rect(1.));
        }
        if t == 4 && fill > 0.42 && (x - 0.5).abs() < 0.04 && w > 180. && h > 85. {
            push(out, rect(9.));
        }
        if (t == 1 || t == 2 || t == 5)
            && fill > 0.62
            && (9. ..=26.).contains(&h)
            && (75. ..=180.).contains(&w)
            && y > 0.42
        {
            if t == 2 {
                blue = true;
            }
            if t == 2 || t == 1 && y > 0.65 && !blue {
                push(out, rect(10.));
            } else {
                neutral.push(rect(11.));
            }
        }
        if t == 2
            && (5. ..=11.).contains(&w)
            && (4. ..=11.).contains(&h)
            && fill < 0.58
            && (drawer && x > 0.85 || out.iter().any(|p| p[0] == 9.) && x > 0.2)
            && y > 0.2
            && y < 0.8
        {
            push(out, rect(12.));
        }
        if t == 1
            && light < W * H * 24
            && (10. ..=34.).contains(&w)
            && (0.88..1.15).contains(&(w / h))
            && (0.18..0.45).contains(&fill)
            && (y > 0.8 || (x - 0.5).abs() < 0.08 && (y - 0.5).abs() < 0.1)
        {
            push(out, rect(15.));
        }
        if t == 3
            && (7. ..=14.).contains(&w)
            && (0.8..1.25).contains(&(w / h))
            && (0.38..0.85).contains(&fill)
        {
            push(out, rect(14.));
        }
    }
    for &p in &neutral {
        if out.iter().any(|a| {
            a[0] == 10.
                && ((a[1] - p[1]).abs() < 0.035 && (a[2] - p[2]).abs() < 0.17
                    || (a[2] - p[2]).abs() < 0.03 && (a[1] - p[1]).abs() < 0.36)
        }) {
            push(out, p);
        }
    }
    // Three aligned action buttons on a carousel locate full visible cards.
    let mut actions: Vec<_> = out
        .iter()
        .filter(|p| {
            [10., 11.].contains(&p[0])
                && (0.77..0.88).contains(&p[2])
                && (0.20..0.27).contains(&p[3])
        })
        .copied()
        .collect();
    actions.extend(
        neutral
            .iter()
            .filter(|p| (0.77..0.88).contains(&p[2]) && (0.20..0.27).contains(&p[3]))
            .copied(),
    );
    actions.sort_by(|a, b| a[1].total_cmp(&b[1]));
    actions.dedup_by(|a, b| (a[1] - b[1]).abs() < 0.02);
    if actions.len() == 3
        && actions
            .windows(2)
            .all(|p| (0.27..0.33).contains(&(p[1][1] - p[0][1])))
        && actions.iter().any(|a| a[0] == 10.)
    {
        for p in actions {
            push(out, p);
            push(
                out,
                [
                    13.,
                    p[1],
                    p[2] - 0.26,
                    p[3] + 0.04,
                    if p[0] == 10. { 0.67 } else { 0.63 },
                    0.51,
                ],
            );
        }
    }
    if out.iter().any(|p| p[0] == 9.) {
        out.retain(|p| ![1., 3., 6.].contains(&p[0]));
    }
    // Never treat a single hollow or dark frame as verified training data.
    // Never reject an action solely for its colour. Keep the original model
    // output separate; layout hints are only proposals for review.
    let signature = brightness
        .iter()
        .enumerate()
        .fold(0u64, |v, (i, b)| v | ((b * 64 > light) as u64) << i);
    (gradient < W * H * 2, signature)
}

// Appearance is independent of the class id. Ignore position and scale so
// 720p / 1440p and layouts with shifted controls can share one style.
fn style(f: &Bgra<'_>, p: &Proposal) -> String {
    let mut colors = [0u16; 8];
    let mut edges = 0;
    for y in 0..10 {
        let mut prev = 0;
        for x in 0..24 {
            let at = |n: usize, k: f64, t: i32, limit: u32| {
                ((p[n] + p[n + 2] * ((t as f64 + 0.5) / k - 0.5)) * limit as f64)
                    .clamp(0., (limit - 1) as f64) as usize
            };
            let i = at(2, 10., y, f.h) * f.stride as usize + 4 * at(1, 24., x, f.w);
            let (b, g, r) = (f.data[i] as i32, f.data[i + 1] as i32, f.data[i + 2] as i32);
            let l = (r + g * 2 + b) / 4;
            if x > 0 && (l - prev).abs() > 40 {
                edges += 1;
            }
            prev = l;
            let bin = if r.max(g).max(b) - r.min(g).min(b) < 36 {
                if l > 196 {
                    0
                } else if l < 90 {
                    1
                } else {
                    2
                }
            } else if b > r && b >= g {
                3
            } else if g > r {
                4
            } else if g > b + 48 && r - g < 90 {
                5
            } else if b > g + 35 {
                6
            } else {
                7
            };
            colors[bin] += 1;
        }
    }
    let (idx, count) = colors.iter().enumerate().max_by_key(|(_, v)| **v).unwrap();
    let tone = if *count < 96 {
        "多色"
    } else {
        [
            "浅色", "深色", "灰色", "蓝色", "绿色", "黄色", "紫色", "红色",
        ][idx]
    };
    let ratio = p[3] * f.w as f64 / (p[4] * f.h as f64);
    let shape = if ratio > 3.0 {
        "长条"
    } else if ratio > 1.25 {
        "横版"
    } else if ratio < 0.8 {
        "竖版"
    } else {
        "方形"
    };
    format!(
        "{tone}·{shape}·{}",
        if edges > 42 { "图文" } else { "简洁" }
    )
}

fn propose(root: &Path, rel: &str, digest: &str, engine: &mut YoloEngine) -> Result<Value, String> {
    if source_parts(rel)?.2 || !hex_sha(digest) {
        return Err("只处理待复核原图".into());
    }
    if active_review(root, digest, None)?.is_some() {
        return Ok(json!({"skip":true}));
    }
    let dir = directory(root, &["yolo16", "proposals-v2"], true)?.unwrap();
    let target = dir.join(format!("{digest}.json"));
    if let Some(existing) = cached(root, digest) {
        return Ok(existing);
    }
    let bytes = bounded(root, &root.join(rel), MAX_IMAGE)?.ok_or("原图不存在")?;
    if hash(&bytes) != digest {
        return Err("图片已改变".into());
    }
    dimensions(&bytes)?;
    let (pixels, w, h) = v2_vision::decode_png_bytes_bgra(&bytes).map_err(fail)?;
    let frame = Bgra {
        data: &pixels,
        w,
        h,
        stride: w * 4,
    };
    let mut boxes = detect(engine, &frame)?;
    let baseline = boxes.clone();
    let (weak, signature) = visual(&frame, &mut boxes);
    let styles: Vec<_> = boxes.iter().map(|p| style(&frame, p)).collect();
    let value = json!({"styles":styles,"suggestions":boxes,"baseline":baseline,"low_detail":weak,"signature":format!("{signature:016x}")});
    let raw = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    if raw.len() > MAX_TEXT as usize {
        return Err("草稿过大".into());
    }
    publish_bytes(&target, &raw)?;
    Ok(value)
}

pub(super) fn cached(root: &Path, sha: &str) -> Option<Value> {
    if !hex_sha(sha) {
        return None;
    }
    let p = root.join("yolo16/proposals-v2").join(format!("{sha}.json"));
    let raw = bounded(root, &p, MAX_TEXT).ok()??;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    let rows: Vec<Proposal> = serde_json::from_value(v["suggestions"].clone()).ok()?;
    if rows.len() > 300
        || rows.iter().any(|p| {
            labels(&[[p[0], p[1], p[2], p[3], p[4]]], false).is_err()
                || !(0.0..=1.0).contains(&p[5])
        })
    {
        return None;
    }
    if let Some(raw) = v.get("baseline") {
        let base: Vec<Proposal> = serde_json::from_value(raw.clone()).ok()?;
        if base.len() > 300
            || base.iter().any(|p| {
                !(0.0..16.0).contains(&p[0])
                    || labels(&[[p[0], p[1], p[2], p[3], p[4]]], false).is_err()
            })
        {
            return None;
        }
    }
    Some(v)
}

#[test]
fn cached_accepts_16_class_mapped_baseline_ids() {
    let dir = std::env::temp_dir().join(format!("v2-assist-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache_dir = dir.join("yolo16/proposals-v2");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let sha = "a".repeat(64);
    let path = cache_dir.join(format!("{sha}.json"));
    let v = serde_json::json!({
        "suggestions": [[15.0, 0.5, 0.5, 0.1, 0.1, 0.9]],
        "baseline": [[10.0, 0.5, 0.5, 0.1, 0.1, 0.9], [15.0, 0.8, 0.9, 0.1, 0.05, 0.85]],
    });
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(cached(&dir, &sha).is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn style_changes_without_changing_button_id() {
    let row = [2., 0.5, 0.5, 1., 1., 0.9];
    let sample = |color: [u8; 4], w: u32| {
        style(
            &Bgra {
                data: &color.repeat((w * w) as usize),
                w,
                h: w,
                stride: w * 4,
            },
            &row,
        )
    };
    assert_eq!(sample([255; 4], 16), sample([255; 4], 32));
    assert_ne!(sample([255; 4], 16), sample([255, 165, 0, 255], 16));
}

pub(super) fn batch(
    root: &Path,
    models: &Path,
    items: Vec<(String, String)>,
) -> Result<Value, String> {
    if items.is_empty() || items.len() > 16 {
        return Err("每批限 1 到 16 张图片".into());
    }
    let _lock = CANDIDATE_LOCK
        .try_lock()
        .map_err(|_| "验证中，请稍后继续")?;
    let dir = directory(root, &["yolo16", "proposals-v2"], true)?.unwrap();
    let total = fs::read_dir(&dir)
        .map_err(fail)?
        .try_fold(0u64, |sum, item| {
            item?.metadata().map(|m| sum.saturating_add(m.len()))
        })
        .map_err(fail)?;
    if total + MAX_TEXT * items.len() as u64 > 256 * 1024 * 1024 {
        return Err("自动草稿达到 256 MiB 限额，已暂停".into());
    }
    let path = models.join("yolo/yolo26n.onnx");
    let classes_path = models.join("yolo/classes.txt");
    let classes_arg = classes_path.is_file().then_some(classes_path);
    let mut engine = YoloEngine::new(
        path.to_str().ok_or("模型路径无效")?,
        classes_arg.as_deref().and_then(|p| p.to_str()),
        1,
        Ep::Cpu,
    )
    .map_err(|e| e.to_string())?;
    let mut stats = [0usize; 4];
    let mut errors = vec![];
    for (rel, sha) in items {
        match propose(root, &rel, &sha, &mut engine) {
            Ok(v) if v["skip"] == true => continue,
            Ok(v) => {
                stats[0] += 1;
                stats[1] += v["suggestions"].as_array().map_or(0, Vec::len);
                stats[2] += usize::from(v["low_detail"] == true);
                stats[3] += usize::from(v["suggestions"].as_array().is_none_or(Vec::is_empty));
            }
            Err(e) => errors.push(format!("{rel} · {e}")),
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Ok(json!({"stats":stats,"errors":errors}))
}

#[test]
fn overlapping_hints_do_not_duplicate_or_hide_focus() {
    let mut v = vec![];
    for c in [2., 10., 11., 2.] {
        push(&mut v, [c, 0.5, 0.5, 0.3, 0.1, 0.9]);
    }
    assert_eq!(v.len(), 2);
}

#[test]
fn local_model_produces_drafts_and_recovers_first_save() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let models = repo.join("src/EfootballBot/models");
    if !models.join("yolo/yolo26n.onnx").exists() {
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "efb-403-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let rel = "captures/20261222/sample.png";
    let source = repo.join("tests/EfootballBot.Tests/TestData/match_start_page.png");
    fs::create_dir_all(root.join("captures/20261222")).unwrap();
    fs::copy(&source, root.join(rel)).unwrap();
    let sha = hash(&fs::read(&source).unwrap());
    let stats = batch(&root, &models, vec![(rel.into(), sha.clone())]).unwrap();
    assert_eq!(stats["stats"][0], 1, "{stats}");
    assert!(cached(&root, &sha).is_some());
    assert!(active_review(&root, &sha, None).unwrap().is_none());
    let archive = directory(&root, &["yolo16", "originals", "20261222"], true)
        .unwrap()
        .unwrap()
        .join(format!("{sha}.png"));
    fs::copy(source, archive).unwrap();
    let journal = directory(&root, &["yolo16", "transactions"], true)
        .unwrap()
        .unwrap()
        .join(format!("20261222-{sha}.json"));
    let txt = "2 0.5 0.5 0.1 0.1";
    publish_bytes(
        &journal,
        &serde_json::to_vec(&(txt, hash(txt.as_bytes()))).unwrap(),
    )
    .unwrap();
    recover(&root).unwrap();
    recover(&root).unwrap();
    assert!(!journal.exists());
    assert_eq!(active_review(&root, &sha, None).unwrap().unwrap().text, txt);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "optional local prelabel benchmark on a disposable copy of captures"]
fn offline_batch() {
    let root = PathBuf::from(std::env::var_os("EFB_ASSIST_FIXTURE").unwrap());
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/EfootballBot/models");
    let v = catalog(&root).unwrap();
    let tasks: Vec<_> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["rel_path"].as_str().unwrap().to_owned(),
                v["sha"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(!tasks.is_empty());
    for group in tasks.chunks(16) {
        let s = batch(&root, &models, group.to_vec()).unwrap();
        assert_eq!(s["errors"], json!([]));
        println!("{s}");
    }
}

use std::sync::{mpsc, OnceLock};
static QUEUE: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();

pub(crate) fn notify_sample(root: &Path, path: &Path) {
    if let (Some(sender), Ok(rel)) = (QUEUE.get(), path.strip_prefix(root)) {
        // Never block capture. A full queue is picked up by the next idle scan.
        if sender
            .try_send(rel.to_string_lossy().replace('\\', "/"))
            .is_err()
        {
            RESCAN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(super) static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RESCAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub(crate) fn start_assistant(app: tauri::AppHandle) {
    let (tx, rx) = mpsc::sync_channel::<String>(128);
    if QUEUE.set(tx).is_err() {
        return;
    }
    let worker = std::thread::Builder::new()
        .name("sample-assistant".into())
        .spawn(move || {
            use std::sync::atomic::Ordering::Relaxed;
            use std::time::Duration;
            let host = app.state::<BotHost>();
            let root = host.data_dir();
            let mut queue = Vec::new();
            std::thread::sleep(Duration::from_secs(15));
            loop {
                if queue.is_empty() && !RESCAN.load(Relaxed) {
                    let Ok(rel) = rx.recv() else {
                        return;
                    };
                    queue.push(rel);
                    std::thread::sleep(Duration::from_secs(3));
                }
                if PAUSED.load(Relaxed) || host.status().running {
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                if queue.is_empty() && RESCAN.swap(false, Relaxed) {
                    if let Err(e) = recover(root) {
                        crate::file_log::write("warn", &format!("复核恢复失败：{e}"));
                    }
                    queue = catalog_paths(root, &["captures"], &mut 0).unwrap_or_default();
                    queue.reverse();
                }
                queue.extend(rx.try_iter().take(128));
                let mut tasks = vec![];
                while tasks.len() < 16 && !queue.is_empty() {
                    if PAUSED.load(Relaxed) || host.status().running {
                        break;
                    }
                    let rel = queue.pop().unwrap();
                    let path = root.join(&rel);
                    if source_parts(&rel).is_err() || captured_black(root, &path) {
                        continue;
                    }
                    let Ok((_, _, sha)) = image_identity(root, &path) else {
                        continue;
                    };
                    if root
                        .join("yolo16/reviews")
                        .join(format!("{sha}.txt"))
                        .exists()
                        || root
                            .join("yolo16/proposals-v2")
                            .join(format!("{sha}.json"))
                            .exists()
                    {
                        continue;
                    }
                    tasks.push((rel, sha));
                }
                if tasks.is_empty() {
                    continue;
                }
                if host.status().running {
                    queue.extend(tasks.into_iter().map(|(rel, _)| rel));
                    continue;
                }
                let models = crate::bot_host::resolve_models_dir("", root);
                match batch(root, &models, tasks.clone()) {
                    Ok(report) => {
                        if let Some(err) = report["errors"].as_array().and_then(|list| list.first())
                        {
                            crate::file_log::write("warn", &format!("预标注待定：{err}"));
                        }
                    }
                    Err(e) => {
                        crate::file_log::write("warn", &format!("预标注暂缓：{e}"));
                        queue.extend(tasks.into_iter().map(|(rel, _)| rel));
                        std::thread::sleep(Duration::from_secs(60));
                    }
                }
                std::thread::sleep(Duration::from_millis(600));
            }
        });
    if let Err(e) = worker {
        crate::file_log::write("warn", &format!("预标注队列无法启动：{e}"));
    }
}
