mod common;
use v2_input::{PadSink, PadState};
use v2_vision::Capturer;
struct Source(Option<Frame>, usize);
impl Capturer for Source {
    fn next_frame(&mut self, _: u32) -> std::io::Result<Option<Frame>> {
        Ok(self.0.take())
    }
    fn backend_name(&self) -> &'static str {
        "offline"
    }
    fn recycle(&mut self, _: Vec<u8>) {}
    fn discard_frames_before(&mut self, _: std::time::Instant) {
        self.1 += 1;
    }
}
#[derive(Default)]
struct MockPad(Vec<PadState>);
impl PadSink for MockPad {
    fn publish(&mut self, s: &PadState) {
        if *s != PadState::neutral() {
            self.0.push(*s);
        }
    }
    fn heartbeat(&mut self, _: u64) {}
    fn panic_release(&mut self) {}
}
use v2_bot::{engine::BotEngine, scenarios::MyLeagueScenario, BotAction};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

#[test]
#[ignore = "Provide ITEM_FRAMES with first.png, three.png and four.png"]
fn league_item_scroll() {
    replay(false);
}

#[test]
#[ignore = "Provide ITEM_FRAMES with first.png, three.png and four.png"]
fn delayed_scroll_does_not_repeat_the_direction_or_confirm_3x() {
    replay(true);
}

fn replay(delayed: bool) {
    common::ensure_ort_dylib();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = common::resolve_item_frames_dir(&root);
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.my_league.buy_condition_boost = false;
        cfg.my_league.buy_coach_boost = false;
        cfg.dry_run = false;
        let mut e = BotEngine::new(cfg);
        e.set_session_performance(std::sync::Arc::default());
        e.register(Box::new(MyLeagueScenario::new()));
        let mut vision = Vision::from_models_dir(
            root.join("src/EfootballBot/models"),
            Ep::Cpu,
            VisionOptions {
                tier,
                ..Default::default()
            },
        )
        .unwrap();
        let mut actual = Vec::new();
        let frames: &[&str] = if delayed {
            &["first", "three", "three", "four"]
        } else {
            &["first", "three", "four"]
        };
        for (i, name) in frames.iter().enumerate() {
            let (bgra, w, h) = load_image_bgra(&dir.join(format!("{name}.png"))).unwrap();
            let frame = Frame {
                bgra,
                w,
                h,
                stride: w * 4,
                dbg: String::new(),
            };
            let mut pad = MockPad::default();
            let mut source = Source(Some(frame), 0);
            let a = e.run_step(&mut source, &mut vision, &mut pad).unwrap();
            let events = e.poll_side_channels().navigation;
            if i < 2 {
                let decision = events.last().expect("missing shop decision");
                assert_eq!(decision.focus_before, Some(if i == 0 { 1 } else { 5 }));
                assert!(decision.dequeue_to_pad_ms.is_some());
            }
            if *name == "four" {
                assert!(events.iter().any(|event| event.focus_after == Some(6) && event.unchanged_at_ms.is_some() == delayed), "{events:?}");
            }
            println!("{tier:?} {name} {a:?} pulses={}", pad.0.len());
            if delayed && i == 2 {
                assert!(matches!(a, BotAction::Wait(_)));
                assert!(pad.0.is_empty());
                continue;
            }
            if i < 2 { assert!(source.1 > 0, "direction must invalidate queued captures"); }
            assert_eq!(pad.0, vec![BotEngine::action_to_pad_state(a.clone())]);
            actual.push(a);
        }
        assert_eq!(
            actual,
            [BotAction::DpadDown, BotAction::DpadDown, BotAction::Confirm]
        );
    }
}
