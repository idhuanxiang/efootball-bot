//! Local-only screenshot regression, supplied separately from the repository.
use v2_bot::{engine::BotEngine, scenarios::weekly::{classify_weekly, WeeklyScenario}};
use v2_core::{AppConfig, config::OcrModelTier};
use v2_vision::{Frame, Ep, Vision, VisionOptions, load_image_bgra};
#[test]
#[ignore = "requires user-provided private diagnostic screenshots"]
fn local_challenge_notice_replay() {
    let dir = std::path::PathBuf::from(std::env::var_os("EFB_CHALLENGE_DIAG").expect("EFB_CHALLENGE_DIAG"));
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut v = Vision::from_models_dir(repo.join("src/EfootballBot/models"), Ep::Cpu, VisionOptions {tier, ..Default::default()}).unwrap();
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(WeeklyScenario::new()));
        assert!(engine.set_active("intlweekly"));
        let mut seen = 0;
        for (i, name) in ["before-3.png", "before-2.png", "before-1.png", "screenshot.png"].into_iter().enumerate() {
            let (bgra, w, h) = load_image_bgra(&dir.join(name)).unwrap();
            let frame = Frame { bgra, w, h, stride:w*4, dbg:String::new() };
            let mut observer = BotEngine::new(AppConfig::default());
            let o = observer.observe(&frame, &mut v).unwrap();
            let mut single = BotEngine::new(AppConfig::default());
            single.register(Box::new(WeeklyScenario::new()));
            assert!(single.set_active("intlweekly"));
            let a = single.tick(&o);
            let chain = engine.tick(&o);
            assert_eq!(chain.is_confirm(), i == 0 || i == 2, "{tier:?} {name} chained action={chain:?}");
            println!("{tier:?} {name} {:?} {a:?} words={:?}, buttons={:?}", classify_weekly(&o), o.words.iter().map(|w| &w.text).collect::<Vec<_>>(), o.popup_buttons);
            if o.contains_joined("下个对手") || o.contains_joined("租借加盟的球员") {
                assert!(a.is_confirm(), "{tier:?} {name} {a:?}");
                seen += 1;
            }
        }
        assert_eq!(seen, 4, "{tier:?}: not all diagnostic notices identified");
    }
}
