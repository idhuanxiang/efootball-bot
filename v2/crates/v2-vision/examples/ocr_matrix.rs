//! CPU-only cross-version benchmark. Read/decode and validation are outside
//! the timed section. No game, controller, screenshot capture or network.
use std::{error::Error, path::Path, time::Instant};
use v2_core::config::OcrModelTier;
use v2_vision::{load_image_bgra, Bgra, Ep, Vision, VisionOptions};

type Case = (&'static str, &'static [&'static str]);
const LEAGUE: &[&str] = &["比赛记录", "赛程表", "前往比赛", "兑换积分", "赛季纪录"];
const SCENES: &[Case] = &[
    (
        "difficulty_2",
        &["选择赛事等级", "新手", "标准", "超级球星", "传奇"],
    ),
    ("matchhub_after_category_exit", &["比赛", "锦标赛", "活动"]),
    ("user_focus_go", LEAGUE),
    (
        "weekly/weekly_event_home",
        &["总活动积分", "前往比赛", "活动设置", "比赛历史"],
    ),
    (
        "weekly/wk_difficulty_focus",
        &["选择赛事等级", "业余", "标准", "职业", "顶尖球员", "传奇"],
    ),
    ("intlboot/not_logged_in", &["未登录", "登录", "退出游戏"]),
    ("match_start_page", &["设置", "球场", "下一步"]),
    (
        "intlboot/payment_confirm",
        &["付款确认", "取消", "1名球员", "10名球员"],
    ),
    ("fulltime_user_1", &["全场", "球员评价", "建议"]),
    (
        "stud/stud_01_main_menu",
        &["比赛", "我的球队", "合约", "任务"],
    ),
    (
        "myleague_exp_result_page",
        &["经验值", "查看经验值", "下一步"],
    ),
    (
        "matchhub_focus_friends",
        &["比赛", "友谊赛", "我的联赛", "好友对战", "快速配对"],
    ),
    (
        "difficulty_new_ui",
        &["选择赛事等级", "业余", "职业", "顶尖球员", "传奇"],
    ),
    ("intlboot/login_bonus_popup", &["登录奖励", "详情", "继续"]),
    ("purchase_flow_8", &["我的联赛物品", "使用物品", "取消"]),
    (
        "myleague_gp_reward_popup",
        &["物品已送到收件箱", "我的联赛奖励"],
    ),
    ("intlboot/boot_abandoned_popup", &["上一场比赛被放弃"]),
    ("keymatch_cancel_focused", &["取消"]),
    ("keymatch_ok_focused", &["OK"]),
    ("postmatch_popup_2", &["比赛回放"]),
];
const FOCUS: &[Case] = &[
    ("user_focus_go", LEAGUE),
    ("user_focus_points", LEAGUE),
    ("user_focus_schedule", LEAGUE),
    ("user_focus_season", LEAGUE),
    ("user_focus_info", LEAGUE),
    ("user_focus_advice", LEAGUE),
    ("user_focus_i", LEAGUE),
];
// Isolated A -> B -> A pairs. Start each trip with an uncached control
// so previous trips cannot seed the menu snapshot.
const RETURN: &[Case] = &[
    ("user_focus_go", LEAGUE),
    ("user_focus_points", LEAGUE),
    ("user_focus_go", LEAGUE),
    ("weekly/weekly_event_home", &["总活动积分", "前往比赛", "活动设置", "比赛历史"]),
    ("weekly/wk_difficulty_focus", &["选择赛事等级", "业余", "标准", "职业", "顶尖球员", "传奇"]),
    ("weekly/weekly_event_home", &["总活动积分", "前往比赛", "活动设置", "比赛历史"]),
];
const SETTLE: &[Case] = &[
    ("fulltime_user_1", &["全场", "球员评价", "建议"]),
    ("purchase_flow_8", &["我的联赛物品", "使用物品", "取消"]),
    (
        "difficulty_2",
        &["选择赛事等级", "新手", "标准", "超级球星", "传奇"],
    ),
    ("match_start_page", &["设置", "球场", "下一步"]),
    (
        "myleague_exp_result_page",
        &["经验值", "查看经验值", "下一步"],
    ),
];

fn digest(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let tier = match args.first().map(String::as_str) {
        Some("tiny") => OcrModelTier::Tiny,
        Some("small") => OcrModelTier::Small,
        _ => return Err("expected tiny|small [passes] [full|switch|focus|static|settle|return|all]".into()),
    };
    let passes: usize = args.get(1).map_or(Ok(3), |s| s.parse())?;
    let mode = args.get(2).map_or("all", String::as_str);
    if !(1..=1000).contains(&passes)
        || !matches!(mode, "all" | "full" | "switch" | "focus" | "static" | "settle" | "return")
    {
        return Err("invalid passes or mode".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let det_limit = args.get(3).map_or(Ok(0u32), |s| s.parse())?;
    if args.len() > 7 || (det_limit != 0 && !(320..=1536).contains(&det_limit)) {
        return Err("expected tier passes mode [det_limit [threads [models_dir [cpu|dml|dml:N]]]]".into());
    }
    let dir = args.get(5).map_or_else(|| root.join("src/EfootballBot/models"), Into::into);
    let (ocr_ep, ocr_device) = match args.get(6).map(String::as_str).unwrap_or("cpu") {
        "cpu" => (Ep::Cpu, None),
        "dml" => (Ep::Dml, None),
        s if s.starts_with("dml:") => (Ep::Dml, Some(i32::try_from(s[4..].parse::<u32>()?)?)),
        _ => return Err("expected cpu, dml or dml:N".into()),
    };
    let options = VisionOptions { tier, det_limit, ocr_ep, ocr_device, ..Default::default() };
    let loading = std::time::Instant::now();
    let mut vision = match args.get(4) {
        Some(n) => Vision::from_models_dir_with_threads(dir, Ep::Cpu, options, n.parse()?)?,
        None => Vision::from_models_dir(dir, Ep::Cpu, options)?,
    };
    eprintln!("vision_init_ms={} OCR={:?} adapter={:?}", loading.elapsed().as_millis(), vision.ocr_ep, vision.ocr_adapter_name);
    if vision.ocr_ep != Some(ocr_ep) { return Err("unexpected OCR backend fallback".into()); }
    let mut first = true;
    if !vision.has_ocr() || vision.ocr_tier() != tier {
        return Err("requested model unavailable".into());
    }
    println!("tier,mode,fixture,pass,total_us,pre_us,det_us,boxes_us,rec_us,recheck_us,lines,reused,hits,expected,identical,digest");
    let mut failed = false;
    let matrix: &[(&str, &[Case])] = if mode == "return" {
        &[("return", RETURN)]
    } else if mode == "settle" {
        &[("settle_full", SETTLE), ("settle_inc", SETTLE)]
    } else {
        &[
            ("full", SCENES),
            ("switch", SCENES),
            ("focus", FOCUS),
            ("static", &FOCUS[..1]),
        ]
    };
    for &(kind, cases) in matrix {
        if mode != "all" && mode != "settle" && mode != kind {
            continue;
        }
        let mut frames = Vec::new();
        for &(file, labels) in cases {
            let (pixels, w, h) = load_image_bgra(
                &root
                    .join("tests/EfootballBot.Tests/TestData")
                    .join(format!("{file}.png")),
            )?;
            let img = Bgra {
                data: &pixels,
                w,
                h,
                stride: w * 4,
            };
            let start = std::time::Instant::now();
            let words = vision.recognize_frame(&img, false)?;
            if first {
                eprintln!("first_live_ocr_us={}", start.elapsed().as_micros());
                first = false;
            }
            let reference = format!("{words:?}");
            frames.push((file, labels, pixels, w, h, reference));
        }
        for pass in 0..=passes {
            for (i, (file, labels, pixels, w, h, reference)) in frames.iter().enumerate() {
                let img = Bgra {
                    data: pixels,
                    w: *w,
                    h: *h,
                    stride: w * 4,
                };
                if kind == "return" && i % 3 == 0 {
                    let _ = vision.recognize_frame(&img, false)?;
                }
                if kind == "settle_inc" {
                    let _ = vision.recognize_frame(&img, true)?;
                }
                if kind == "return" && pass == 0 && i % 3 == 2 {
                    // A single changed alpha byte must reject the old packed result.
                    // Text stays identical; B's detector input differs from A's.
                    let mut changed = pixels.clone();
                    changed[3] ^= 1;
                    let changed_img = Bgra { data: &changed, w: *w, h: *h, stride: w * 4 };
                    let words = vision.recognize_frame(&changed_img, true)?;
                    if vision.ocr_timings().unwrap().detect.is_zero() || format!("{words:?}") != *reference {
                        return Err("changed return frame did not use current evidence".into());
                    }
                    let _ = vision.recognize_frame(&img, false)?;
                    if vision.ocr_timings().unwrap().detect.is_zero() {
                        return Err("forced read reused menu evidence".into());
                    }
                }
                let start = Instant::now();
                let words = vision.recognize_frame(&img, kind != "full" && kind != "settle_full")?;
                let us = start.elapsed().as_micros();
                let t = vision.ocr_timings().ok_or("missing timings")?;
                if kind == "return" && pass > 0 && i % 3 == 2
                    && (!t.detect.is_zero() || t.cached != t.lines || t.lines == 0) {
                    return Err("exact menu return missed snapshot".into());
                }
                let output = format!("{words:?}");
                let same = output == *reference;
                let hits = labels
                    .iter()
                    .filter(|&&s| words.iter().any(|w| w.text.trim() == s))
                    .count();
                if !same || hits != labels.len() {
                    eprintln!(
                        "failed {tier:?}/{kind}/{file} hits={hits}/{} same={same}",
                        labels.len()
                    );
                    failed = true;
                }
                if pass > 0 {
                    println!("{tier:?},{kind},{file},{pass},{us},{},{},{},{},{},{},{},{hits},{},{same},{:016x}",t.preprocess.as_micros(),t.detect.as_micros(),t.boxes.as_micros(),t.recognize.as_micros(),t.reread.as_micros(),t.lines,t.cached,labels.len(),digest(&output));
                }
            }
        }
    }
    if failed {
        return Err("OCR matrix mismatch".into());
    }
    Ok(())
}
