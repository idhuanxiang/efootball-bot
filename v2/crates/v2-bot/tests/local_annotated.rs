//! Private screenshot replay. No window capture, input device or network.
use std::path::Path;
use v2_bot::{engine::BotEngine, match_brain::MatchBrain, Scenario};
use v2_bot::scenarios::{my_league::MyLeagueScenario, weekly::{self, WeeklyScenario}};
use v2_core::{AppConfig, config::OcrModelTier};
use v2_vision::{Ep, Vision, VisionOptions, Frame, load_image_bgra};

#[test]
#[ignore = "local annotated screenshot corpus only"]
fn annotated_local_replay() {
    let dir = std::path::PathBuf::from(std::env::var_os("EFB_CORPUS").expect("EFB_CORPUS"));
    let data = std::path::PathBuf::from(std::env::var_os("EFB_DATA").expect("EFB_DATA"));
    let cases: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(dir.join("cases.json")).unwrap()).unwrap();
    assert!(!cases.is_empty());
    let mut cfg = AppConfig {
        dry_run: true,
        ..Default::default()
    };
    cfg.my_league.buy_exp_boost = true;
    cfg.my_league.exp_boost_level = "4x".into();
    cfg.my_league.buy_condition_boost = false;
    cfg.my_league.buy_coach_boost = false;
    let mut results = vec![];
    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let models = std::env::var_os("EFB_REPLAY_MODELS").map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/EfootballBot/models"));
        let mut vision = Vision::from_models_dir(&models, Ep::Cpu, VisionOptions {tier, ..Default::default()}).unwrap();
        assert!(vision.has_ocr() && vision.ocr_tier() == tier);
        let mut shop = MyLeagueScenario::new();
        let mut live = BotEngine::new(cfg.clone());
        live.register(Box::new(MyLeagueScenario::new()));
        assert!(live.set_active("intl"));
        for case in &cases {
            let path = data.join(case["file"].as_str().unwrap()).canonicalize().unwrap();
            assert!(path.starts_with(data.canonicalize().unwrap()));
            let (bgra, w, h) = load_image_bgra(&path).unwrap();
            let frame = Frame { bgra,w,h,stride:w*4,dbg:String::new() };
            let mut engine = BotEngine::new(cfg.clone());
            let wk = case["weekly"] == true;
            if wk {
                engine.register(Box::new(WeeklyScenario::new()));
                assert!(engine.set_active("intlweekly"));
            } else {
                engine.register(Box::new(MyLeagueScenario::new()));
                assert!(engine.set_active("intl"));
            }
            let started = std::time::Instant::now();
            let obs = engine.observe(&frame, &mut vision).unwrap();
            let elapsed_us = started.elapsed().as_micros();
            match case["id"].as_u64() {
                Some(278..=281) => {
                    let a = live.tick(&obs);
                    if case["id"] == 281 {
                        assert!(a.is_confirm(), "{tier:?}: {a:?}");
                    } else {
                        assert!(matches!(a.inner(), v2_bot::BotAction::DpadDown), "{tier:?}: {a:?}");
                    }
                }
                Some(400) => {
                    assert!(obs.probes.league_go_match_focused, "{tier:?}: missing focus");
                    let mut scenario = WeeklyScenario::new();
                    for _ in 0..2 { assert!(matches!(scenario.step(&obs, &cfg), v2_bot::BotAction::Wait(_))); }
                    assert_eq!(scenario.step(&obs, &cfg), v2_bot::BotAction::PressX);
                }
                Some(402) => {
                    assert_eq!(obs.probes.weekly_intro_focus, v2_bot::probes::WeeklyIntroFocus::Enter);
                    let mut scenario = WeeklyScenario::new();
                    assert!(scenario.step(&obs, &cfg).is_confirm());
                    assert!(!scenario.step(&obs, &cfg).is_confirm());
                }
                Some(612) => {
                    assert_eq!(v2_bot::scenarios::classify_menu(&obs), v2_bot::scenarios::MenuScreen::PurchaseDialog);
                    assert!(engine.tick(&obs).is_back());
                    assert!(shop.accepts_item_charge(9000, &cfg));
                    assert!(!shop.accepts_item_charge(6000, &cfg));
                    let first = live.tick(&obs);
                    assert!(matches!(first.inner(), v2_bot::BotAction::DpadUp), "{tier:?}: {first:?}");
                    assert!(live.tick(&obs).is_confirm());
                }
                _ => {}
            }
            let page = if wk {format!("{:?}",weekly::classify_weekly(&obs))}
                else {format!("{:?}",MatchBrain::new().classify(&obs))};
            let text = obs.words.iter().map(|w|w.text.as_str()).collect::<String>()
                .to_lowercase().replace([' ', ',', '，', ':', '：'], "").replace('×',"x");
            let missed: Vec<_> = case["terms"].as_array().unwrap().iter()
                .filter(|t| !text.contains(&t.as_str().unwrap().to_lowercase())).collect();
            let done = weekly::is_main_reward_done(&obs);
            let mut actions = vec![];
            if case["action"] == "back" {
                for _ in 0..3 { actions.push(engine.tick(&obs)); }
                assert!(matches!(actions[2], v2_bot::BotAction::Wait(150)), "{tier:?} {actions:?}");
                let reviewed = engine.observe(&frame, &mut vision).unwrap();
                actions.push(engine.tick(&reviewed));
            } else if case["action"] == "scroll" || case["action"] == "target" {
                actions.push(shop.step(&obs,&cfg));
            } else if case["action"] == "hold" {
                let mut stale = obs.clone();
                stale.evidence_stale = true;
                actions.push(engine.tick(&stale));
            }
            let ok = match case["action"].as_str().unwrap() {
                "back" => actions.last().unwrap().is_back() && !actions.iter().any(|a|a.is_confirm()),
                "scroll" => matches!(actions[0],v2_bot::BotAction::DpadDown),
                "target" => actions[0].is_confirm(),
                "hold" => !actions[0].is_confirm(),
                "none" => true,
                _ => panic!("invalid action")
            };
            results.push(serde_json::json!({"id":case["id"],"tier":format!("{tier:?}"),"page":page,
                "elapsed_us": elapsed_us,"page_ok":case["page"]==page,"missed":missed,"done":done,
                "reward_ok":case["done"].is_null() || case["done"]==done,
                "actions":format!("{actions:?}"),"safe":ok}));
        }
    }
    assert_eq!(results.len(), cases.len()*2);
    std::fs::write(dir.join(if std::env::var_os("EFB_REPLAY_MODELS").is_some() {"experimental.json"} else {"results.json"}),serde_json::to_vec_pretty(&results).unwrap()).unwrap();
    // Preserve the complete report even when a regression fails the run.
    for row in &results {
        assert!(row["page_ok"] == true && row["reward_ok"] == true && row["safe"] == true
            && row["missed"].as_array().is_some_and(Vec::is_empty),
            "local replay mismatch: {row}");
    }
}
