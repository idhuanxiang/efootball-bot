//! Offline replay tool for `diag-*.zip` evidence directories or single PNGs.
//! Runs real Vision (Tiny / Small OCR + YOLO), pixel probes, popup buttons, and
//! `MatchBrain` classify/decide — zero controller input.
//!
//! Usage:
//!   diag_replay <dir_or_png> [--models <dir>] [--tier tiny|small|both] [--stateful]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use v2_bot::match_brain::MatchBrain;
use v2_bot::Observation;
use v2_core::config::OcrModelTier;
use v2_vision::{
    load_image_bgra, Ep, Frame, Vision, VisionOptions, YOLO_DEFAULT_IOU_THRESH,
    YOLO_DEFAULT_SCORE_THRESH,
};

struct Recorded {
    frame_no: Option<u64>,
    page: String,
    action: String,
    focus: String,
}

fn load_evidence(dir: &Path) -> BTreeMap<String, Recorded> {
    let mut map = BTreeMap::new();
    let path = dir.join("evidence.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return map;
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return map;
    };
    let Some(items) = json["screenshots"].as_array() else {
        return map;
    };
    for item in items {
        let Some(member) = item["member"].as_str() else {
            continue;
        };
        let dec = &item["decision"];
        let page = dec["page"].as_str().unwrap_or("?").to_owned();
        let action = dec["action"].as_str().unwrap_or("?").to_owned();
        let focus = dec["focus"]
            .as_u64()
            .map_or_else(|| "-".to_owned(), |n| n.to_string());
        let frame_no = item["frame"].as_u64();
        map.insert(
            member.to_owned(),
            Recorded {
                frame_no,
                page,
                action,
                focus,
            },
        );
    }
    map
}

fn collect_pngs(target: &Path) -> Result<Vec<PathBuf>, String> {
    if target.is_file() {
        return Ok(vec![target.to_path_buf()]);
    }
    if !target.is_dir() {
        return Err(format!("路径不存在：{}", target.display()));
    }
    let mut files: Vec<PathBuf> = fs::read_dir(target)
        .map_err(|e| format!("读取目录失败：{e}"))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("png"))
        })
        .collect();
    files.sort();
    Ok(files)
}

fn default_models_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/EfootballBot/models")
}

fn run_tier(
    tier: OcrModelTier,
    tier_name: &str,
    models: &Path,
    files: &[PathBuf],
    evidence: &BTreeMap<String, Recorded>,
    stateful: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let opts = VisionOptions {
        tier,
        ..VisionOptions::default()
    };
    let mut vision = Vision::from_models_dir(models, Ep::Cpu, opts)?;
    let mode_label = if stateful { "stateful" } else { "stateless" };
    println!("\n=== Tier: {tier_name} ({mode_label}, {}) ===", vision.ep_diagnostic());
    println!(
        "{:<20} {:<16} {:<18} {:<16} {:<18} {:<10} {:<6} OCR词预览",
        "文件", "旧页面", "新页面", "旧动作", "新动作", "帧/焦点", "变化"
    );
    println!("{}", "-".repeat(128));

    let mut shared_brain = MatchBrain::new();
    for path in files {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("?")
            .to_owned();
        let (bgra, w, h) = load_image_bgra(path)?;
        let frame = Frame {
            bgra,
            w,
            h,
            stride: w * 4,
            dbg: name.clone(),
        };
        let bgra_ref = frame.as_bgra();
        let dets = vision.detect(&bgra_ref, YOLO_DEFAULT_SCORE_THRESH, YOLO_DEFAULT_IOU_THRESH)?;
        let words = vision.recognize(&bgra_ref)?;
        let probes = v2_bot::probes::compute_screen_probes(&frame, &words);
        let focused_hub_slot = v2_bot::probes::find_focused_slot(&frame);
        let mut obs = Observation {
            words,
            detects: dets
                .into_iter()
                .filter(v2_bot::perception::valid_live_detect)
                .collect(),
            mostly_black: frame.mostly_black(),
            width: w,
            height: h,
            probes,
            focused_hub_slot,
            popup_buttons: Vec::new(),
            ..Default::default()
        };
        obs.popup_buttons = v2_bot::popup_brain::PopupBrain::find_buttons_with_frame(&obs, &frame);
        let (new_page, new_action) = if stateful {
            (
                format!("{:?}", shared_brain.classify(&obs)),
                format!("{:?}", shared_brain.decide(&obs)),
            )
        } else {
            let mut brain = MatchBrain::new();
            (
                format!("{:?}", brain.classify(&obs)),
                format!("{:?}", brain.decide(&obs)),
            )
        };

        let (old_page, old_action, meta, changed) = if let Some(rec) = evidence.get(&name) {
            let diff = rec.page != new_page || rec.action != new_action;
            let frame_label = rec
                .frame_no
                .map_or_else(|| "-".to_owned(), |n| format!("#{n}"));
            (
                rec.page.as_str(),
                rec.action.as_str(),
                format!("{frame_label}/f={}", rec.focus),
                if diff { "DIFF" } else { "same" },
            )
        } else {
            ("-", "-", "-".to_owned(), "-")
        };
        let mut preview = obs.joined_text();
        if preview.chars().count() > 42 {
            preview = preview.chars().take(42).collect::<String>() + "…";
        }
        println!(
            "{:<20} {:<16} {:<18} {:<16} {:<18} {:<10} {:<6} {}",
            name, old_page, new_page, old_action, new_action, meta, changed, preview
        );
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let Some(target) = args.next() else {
        eprintln!("用法：diag_replay <extracted_dir_or_png> [--models <dir>] [--tier tiny|small|both] [--stateful]");
        std::process::exit(2);
    };
    let mut models = default_models_dir();
    let mut tier = "both".to_owned();
    let mut stateful = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--models" => {
                models = PathBuf::from(args.next().ok_or("--models 缺少路径")?);
            }
            "--tier" => {
                tier = args.next().ok_or("--tier 缺少参数")?.to_ascii_lowercase();
            }
            "--stateful" => {
                stateful = true;
            }
            other => return Err(format!("未知参数：{other}").into()),
        }
    }
    let target = PathBuf::from(target);
    let files = collect_pngs(&target)?;
    if files.is_empty() {
        return Err(format!("未找到 PNG 截图：{}", target.display()).into());
    }
    let evidence = if target.is_dir() {
        load_evidence(&target)
    } else {
        BTreeMap::new()
    };
    if matches!(tier.as_str(), "tiny" | "both") {
        run_tier(OcrModelTier::Tiny, "Tiny", &models, &files, &evidence, stateful)?;
    }
    if matches!(tier.as_str(), "small" | "both") {
        run_tier(OcrModelTier::Small, "Small", &models, &files, &evidence, stateful)?;
    }
    if !matches!(tier.as_str(), "tiny" | "small" | "both") {
        return Err(format!("无效 --tier：{tier}（可选 tiny | small | both）").into());
    }
    Ok(())
}
