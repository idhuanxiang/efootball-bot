mod common;
use v2_bot::{
    engine::BotEngine,
    scenarios::{classify_menu, MyLeagueScenario},
    BotAction,
};
use v2_core::{config::OcrModelTier, AppConfig};
use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

#[test]
#[ignore = "Provide ITEM_FRAMES with first.png, three.png and four.png"]
fn league_item_scroll() {
    common::ensure_ort_dylib();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dir = common::resolve_item_frames_dir(&root);
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.my_league.buy_condition_boost = false;
        cfg.my_league.buy_coach_boost = false;
        let mut e = BotEngine::new(cfg);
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
        for name in ["first", "three", "four"] {
            let (bgra, w, h) = load_image_bgra(&dir.join(format!("{name}.png"))).unwrap();
            let frame = Frame {
                bgra,
                w,
                h,
                stride: w * 4,
                dbg: String::new(),
            };
            let o = BotEngine::new(AppConfig::default())
                .observe(&frame, &mut vision)
                .unwrap();
            let a = e.tick(&o);
            println!(
                "{tier:?} {name}: {:?} {:?} panel={} stale={} action={a:?}",
                classify_menu(&o),
                o.probes.league_item_focus,
                o.probes.dialog_panel_on_black,
                o.evidence_stale
            );
            actual.push(a);
        }
        assert_eq!(
            actual,
            [BotAction::DpadDown, BotAction::DpadDown, BotAction::Confirm]
        );
    }
}
