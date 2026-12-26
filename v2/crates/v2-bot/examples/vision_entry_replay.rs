//! Offline production-entrypoint replay. Cold mode resets for every frame and
//! rejects all non-neutral writes. Sequence mode preserves engine state and uses
//! a strictly in-memory pad (including release/timing/loop accounting); it cannot
//! open a game window or a real controller. Input is local paths or JSONL steps.
//
//! Usage: vision_entry_replay MODELS tiny|small [--sequence] [--no-yolo]
//!        [--league-exp4] [--ladder-skip] SCENARIO...
//! Sequence JSONL: {"path":"image.png","delay_ms":250,"age_ms":0,
//!   "expect":["Confirm"],"presses":[4096]}.
//! A null path simulates no new frame. "expect" compares the action's inner
//! variant, optionally with exact "wait_ms". "presses" asserts recorded button
//! bitmasks (empty list means no physical input); never accesses hardware.
use serde::Deserialize;
use std::{
    env,
    error::Error,
    io::{self, BufRead},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use v2_bot::{engine::BotEngine, scenarios::all_scenarios};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_input::{PadSink, PadState};
use v2_vision::{
    load_image_bgra, Capturer, Ep, Frame, FrameCaptureSource, FrameCaptureStamp, Vision,
    VisionOptions,
};

#[derive(Default)]
struct ReplayCapture {
    next: Option<(Frame, u64)>,
    stamp: Option<FrameCaptureStamp>,
    cutoff: Option<Instant>,
    sequence: bool,
}
impl Capturer for ReplayCapture {
    fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
        self.stamp = None;
        let Some((frame, age_ms)) = self.next.take() else {
            return Ok(None);
        };
        if self.sequence {
            let now = Instant::now();
            let at = now
                .checked_sub(Duration::from_millis(age_ms))
                .unwrap_or(now);
            if self.cutoff.is_some_and(|cutoff| at < cutoff) {
                return Ok(None);
            }
            self.stamp = Some(FrameCaptureStamp {
                at,
                source: FrameCaptureSource::Native,
            });
        }
        Ok(Some(frame))
    }
    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.stamp
    }
    fn discard_frames_before(&mut self, cutoff: Instant) {
        self.cutoff = Some(cutoff);
    }
    fn backend_name(&self) -> &'static str {
        "offline"
    }
    fn recycle(&mut self, _: Vec<u8>) {}
}
#[derive(Default)]
struct ReplayPad {
    neutral_only: bool,
    count: usize,
    pressed: Vec<PadState>,
    last: PadState,
}
impl PadSink for ReplayPad {
    fn publish(&mut self, state: &PadState) {
        if self.neutral_only {
            assert_eq!(
                *state,
                PadState::neutral(),
                "cold replay must never emit input"
            );
        }
        self.count += 1;
        if *state != PadState::neutral() {
            self.pressed.push(*state);
        }
        self.last = *state;
    }
    fn heartbeat(&mut self, _: u64) {}
    fn panic_release(&mut self) {
        self.last = PadState::neutral();
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    path: Option<PathBuf>,
    #[serde(default)]
    delay_ms: u64,
    #[serde(default)]
    age_ms: u64,
    expect: Option<Vec<String>>,
    wait_ms: Option<u64>,
    presses: Option<Vec<u16>>,
}
fn engine(cfg: &AppConfig, mode: &str) -> Result<BotEngine, Box<dyn Error>> {
    let mut bot = BotEngine::new(cfg.clone());
    for s in all_scenarios() {
        bot.register(s);
    }
    if !bot.set_active(mode) {
        return Err(format!("unknown scenario: {mode}").into());
    }
    Ok(bot)
}
fn load_frame(path: &Path) -> Result<Frame, Box<dyn Error>> {
    let (bgra, w, h) = load_image_bgra(path)?;
    Ok(Frame {
        w,
        h,
        stride: w * 4,
        bgra,
        dbg: String::new(),
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let models = args.next().ok_or("models_dir")?;
    let tier = match args.next().as_deref() {
        Some("tiny") => OcrModelTier::Tiny,
        Some("small") => OcrModelTier::Small,
        _ => return Err("expected tiny or small".into()),
    };
    let mut modes = Vec::new();
    let mut ladder_skip = false;
    let (mut sequence, mut no_yolo, mut exp4) = (false, false, false);
    for arg in args {
        match arg.as_str() {
            "--sequence" => sequence = true,
            "--no-yolo" => no_yolo = true,
            "--ladder-skip" => ladder_skip = true,
            "--league-exp4" => exp4 = true,
            a if a.starts_with("--") => return Err(format!("unknown option {a}").into()),
            _ => modes.push(arg),
        }
    }
    if modes.is_empty() {
        return Err("supply one or more scenario IDs".into());
    }
    let mut cfg = AppConfig {
        dry_run: !sequence,
        ocr_tier: tier,
        ..Default::default()
    };
    cfg.ai_ladder.auto_skip_division = ladder_skip;
    if exp4 {
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
    }
    let mut vision = Vision::from_models_dir(
        &models,
        Ep::Cpu,
        VisionOptions {
            tier,
            ..Default::default()
        },
    )?;
    if !vision.has_ocr() || vision.ocr_tier() != tier || vision.yolo.is_none() {
        return Err("requested model/tier did not load; OCR-only fallback is not a pass".into());
    }
    if no_yolo {
        vision.yolo = None;
    }
    if !sequence {
        println!("frame,scenario,page,action,boxes,neutral_writes");
        for (idx, line) in io::stdin().lock().lines().enumerate() {
            let frame = load_frame(Path::new(&line?))?;
            for mode in &modes {
                let mut bot = engine(&cfg, mode)?;
                let mut cap = ReplayCapture {
                    next: Some((
                        Frame {
                            w: frame.w,
                            h: frame.h,
                            stride: frame.stride,
                            bgra: frame.bgra.clone(),
                            dbg: String::new(),
                        },
                        0,
                    )),
                    ..Default::default()
                };
                let mut pad = ReplayPad {
                    neutral_only: true,
                    ..Default::default()
                };
                let action = bot.run_step(&mut cap, &mut vision, &mut pad)?;
                println!(
                    "{idx},{mode},{},\"{:?}\",{},{}",
                    bot.last_page_label(),
                    action,
                    bot.last_detects().len(),
                    pad.count
                );
            }
        }
        return Ok(());
    }
    let steps: Vec<Step> = io::stdin()
        .lock()
        .lines()
        .map(|line| -> Result<Step, Box<dyn Error>> { Ok(serde_json::from_str(&line?)?) })
        .collect::<Result<_, _>>()?;
    if steps.is_empty() {
        return Err("sequence requires at least one step".into());
    }
    let mut failures = 0usize;
    for mode in &modes {
        let mut bot = engine(&cfg, mode)?;
        let mut cap = ReplayCapture {
            sequence: true,
            ..Default::default()
        };
        for (idx, step) in steps.iter().enumerate() {
            if step.delay_ms > 10_000 || step.age_ms > 10_000 {
                return Err("replay delay/age exceeds 10s".into());
            }
            thread::sleep(Duration::from_millis(step.delay_ms));
            cap.next = step
                .path
                .as_deref()
                .map(load_frame)
                .transpose()?
                .map(|f| (f, step.age_ms));
            let mut pad = ReplayPad::default();
            let action = bot.run_step(&mut cap, &mut vision, &mut pad)?;
            let action_name = match action.inner() {
                v2_bot::BotAction::Wait(_) => "Wait".to_owned(),
                other => format!("{other:?}"),
            };
            let buttons: Vec<_> = pad.pressed.iter().map(|p| p.buttons).collect();
            let side = bot.poll_side_channels();
            let ok = step
                .expect
                .as_ref()
                .is_none_or(|xs| xs.contains(&action_name))
                && step.wait_ms.is_none_or(|ms| ms == action.wait_ms())
                && step.presses.as_ref().is_none_or(|xs| *xs == buttons)
                && pad.last == PadState::neutral()
                && !side.restart_requested;
            if !ok {
                failures += 1;
            }
            println!(
                "{}",
                serde_json::json!({
                    "frame":idx,"scenario":mode,"page":bot.last_page_label(),
                    "action":action_name,"wait_ms":action.wait_ms(),"boxes":bot.last_detects().len(),
                    "sequence":bot.observed_page_seq(),"simulated_buttons":buttons,
                    "nonneutral_writes":pad.pressed.len(),"stopped":bot.is_stopped(),
                    "matches_done":bot.matches_done(),"matches_started":bot.matches_started(),
                    "asserted":step.expect.is_some() || step.wait_ms.is_some() || step.presses.is_some(),
                    "pass":ok
                })
            );
        }
    }
    if failures != 0 {
        return Err(format!("{failures} sequence steps failed").into());
    }
    Ok(())
}
