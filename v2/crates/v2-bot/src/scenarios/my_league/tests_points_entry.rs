    use super::*;
    use crate::probes::LeaguePointsFocus::*;
    fn frame(focus: Option<crate::probes::LeaguePointsFocus>) -> Observation {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.league_points_focus = focus;
        obs
    }


    #[test]
    fn home_purchase_follows_current_highlight_on_real_frames() {
        use crate::probes::{compute_screen_probes, LeaguePurchaseFocus::*};
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        #[cfg(windows)]
        if std::env::var_os("ORT_DYLIB_PATH").is_none() {
            std::env::set_var("ORT_DYLIB_PATH", root.join("v2/vendor/onnxruntime.dll"));
        }
        let mut config = AppConfig::default();
        config.my_league.buy_exp_boost = true;
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu,
                VisionOptions { tier, ..Default::default() }).unwrap();
            let mut scenario = MyLeagueScenario::new();
            scenario.phase = PurchasePhase::GoingPoints;
            for (name, expected, action) in [
                ("i", InfoIcon, BotAction::DpadLeft),
                ("go", Go, BotAction::DpadDown),
                ("schedule", Schedule, BotAction::DpadRight),
                ("info", Info, BotAction::DpadRight),
                ("advice", Advice, BotAction::DpadUp),
                ("season", Record, BotAction::DpadUp),
                ("points", Points, BotAction::Confirm),
            ] {
                let f = root.join(format!("tests/EfootballBot.Tests/TestData/user_focus_{name}.png"));
                let (bgra, w, h) = load_image_bgra(&f).unwrap();
                let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
                let words = vision.recognize(&frame.as_bgra()).unwrap();
                let mut obs = Observation { probes: compute_screen_probes(&frame, &words), words, ..Default::default() };
                if name == "go" {
                    let mut fresh = MyLeagueScenario::new();
                    let mut missing = obs.clone();
                    missing.replace_words(obs.words.iter().filter(|w| !word_contains(w, "挑战")).cloned().collect());
                    let request = fresh.ui_ocr_request(&missing, &config).expect("missing panel heading");
                    assert_eq!(request, crate::ui_ocr::UiOcrRequest::LeaguePanel);
                    let hit = crate::ui_ocr::recover_with_vision(&frame, &missing, request, &mut vision);
                    assert_eq!(hit.map(|w| w.text).as_deref(), Some("挑战"), "{tier:?}");
                    assert_eq!(fresh.step(&obs, &config), BotAction::RsFlickRight, "{tier:?}");
                    assert_eq!(fresh.ui_ocr_request(&missing, &config), None);
                    fresh.panel.pending_since = Some(Instant::now() - PANEL_SETTLE);
                    assert_eq!(fresh.ui_ocr_request(&missing, &config), Some(request));
                }
                assert_eq!(obs.probes.league_purchase_focus, Some(expected), "{tier:?} {name}");
                obs.evidence_stale = true;
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
                obs.evidence_stale = false;
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(action), "{tier:?} {name}");
                assert!(scenario.seq.is_empty());
                assert_eq!(scenario.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
            }
            assert!(scenario.home_purchase_entry.submitted);
        }
    }

    #[test]
    fn exchange_highlight_missing_title_still_commits_one_a_before_any_fallback() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let path = root.join("tests/EfootballBot.Tests/TestData/user_focus_points.png");
        let (bgra, w, h) = v2_vision::load_image_bgra(&path).unwrap();
        let image = v2_vision::Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
        let box_word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.04, h: 0.03, score: 0.9,
        };
        let words = vec![box_word("前往比赛",0.10,0.23), box_word("赛程表",0.08,0.36),
            box_word("赛季纪录",0.40,0.555), box_word("比赛记录",0.49,0.195)];
        let obs = Observation { probes: crate::probes::compute_screen_probes(&image, &words),
            words, ..Default::default() };
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingPoints;
        s.home_purchase_entry.seen = (1 << crate::probes::LeaguePurchaseFocus::Go as u8)
            | (1 << crate::probes::LeaguePurchaseFocus::Record as u8);
        s.home_purchase_entry.waits = 4;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &cfg), Some(BotAction::Confirm));
        assert!(s.seq.is_empty());
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &cfg), Some(BotAction::Wait(250)));
    }

    #[test]
    fn home_purchase_help_text_is_not_a_use_item_dialog() {
        let home = |extra: &str| {
            let mut obs = Observation {
                words: ["前往比赛","比赛记录","赛程表","兑换积分","赛季纪录","使用的物品",
                    "没有正在使用的物品","使用物品","来增强你的球队。",extra]
                    .iter().map(|text| crate::Word {
                        text: text.to_string(), x:0.25, y:0.4, w:0.15, h:0.03, score:1.0
                    }).collect(),
                ..Default::default()
            };
            obs.probes.has_pixels = true;
            obs.probes.league_purchase_focus = Some(crate::probes::LeaguePurchaseFocus::Points);
            obs
        };
        let mut entry = HomePurchaseEntry::default();
        for extra in ["使用物品", "确定要使用物品吗", "取消", "付款确认", "积分不足", "下个赛季"] {
            assert_eq!(entry.step(&home(extra)), Some(BotAction::Wait(250)));
        }
        assert_eq!(entry.step(&home("")), Some(BotAction::Confirm));
        assert_eq!(entry.step(&home("")), Some(BotAction::Wait(250)));
    }

    #[test]
    fn home_purchase_unknown_focus_retains_the_old_navigation() {
        let mut config = AppConfig::default();
        config.my_league.buy_exp_boost = true;
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingPoints;
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::Wait(250)));
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &obs, &config), Some(BotAction::DpadLeft));
        assert!(!s.seq.is_empty());
        assert!(!s.home_purchase_entry.submitted);
    }

    #[test]
    fn points_entry_moves_right_once_and_never_confirms_rental() {
        let mut entry=PointsEntry::default();
        assert_eq!(entry.step(&frame(Some(Loan))),Some(BotAction::DpadRight));
        assert_eq!(entry.step(&frame(Some(Loan))),Some(BotAction::Wait(250)));
        assert_eq!(entry.step(&frame(Some(Items))),Some(BotAction::Confirm));
        assert_eq!(entry.step(&frame(Some(Items))),Some(BotAction::Wait(250)));
        for _ in 0..4 { assert_ne!(entry.step(&frame(Some(Items))),Some(BotAction::Confirm)); }
        assert_eq!(entry.step(&frame(Some(Items))),None);
    }

    #[test]
    fn points_quick_check_never_repeats_input_or_shortens_the_timeout() {
        let mut cfg = AppConfig::default();
        for (compat, stable, first) in [(false, false, 120), (true, false, 250), (false, true, 250)] {
            cfg.timing.compat_mode = compat;
            cfg.timing.menu_input_pace = if stable { v2_core::config::MenuInputPace::Stable }
                else { v2_core::config::MenuInputPace::Smooth };
            let mut entry = PointsEntry::new(&cfg);
            assert_eq!(entry.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
            assert_eq!(entry.step(&frame(Some(Loan))), Some(BotAction::Wait(first)));
            assert_eq!(entry.step(&frame(Some(Items))), Some(BotAction::Confirm));
            let mut total = 0;
            for poll in 0..4 {
                let Some(BotAction::Wait(ms)) = entry.step(&frame(Some(Items))) else {
                    panic!("entry repeated an input");
                };
                if poll == 0 { assert_eq!(ms, first); }
                total += ms;
            }
            assert_eq!(total, 1000);
            assert_eq!(entry.step(&frame(Some(Items))), None);
        }
    }

    #[test]
    fn points_entry_retries_once_only_on_fresh_unchanged_focus() {
        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..3 {
            assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        }
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..3 {
            assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        }
        assert_eq!(e.step(&frame(Some(Loan))), None);

        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        let mut stale = frame(Some(Loan));
        stale.evidence_stale = true;
        assert_eq!(e.step(&stale), Some(BotAction::Wait(220)));
        assert_eq!(e.step(&frame(None)), Some(BotAction::Wait(250)));
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::Wait(250)));
        assert_eq!(e.step(&frame(Some(Items))), Some(BotAction::Confirm));
    }

    #[test]
    fn points_entry_proceeds_as_soon_as_the_new_page_is_known() {
        let mut s = MyLeagueScenario::new();
        let mut c = AppConfig::default();
        c.my_league.buy_exp_boost = true;
        s.phase = PurchasePhase::GoingPoints;
        s.home_purchase_entry.submitted = true;
        let obs = frame(Some(Items));
        assert_eq!(s.handle_purchase(MenuScreen::PointsPage, &obs, &c), Some(BotAction::Confirm));
        assert_eq!(s.phase, PurchasePhase::GoingItems);
    }

    #[test]
    fn release_replay_points_dropout_after_move_never_confirms_twice() {
        let mut e = PointsEntry::default();
        assert_eq!(e.step(&frame(Some(Loan))), Some(BotAction::DpadRight));
        for _ in 0..4 { assert!(matches!(e.step(&frame(None)), Some(BotAction::Wait(_)))); }
        assert_eq!(e.step(&frame(Some(Items))), Some(BotAction::Confirm));
        for _ in 0..6 { assert_ne!(e.step(&frame(Some(Items))), Some(BotAction::Confirm)); }
    }

    #[test]
    fn points_entry_already_selected_or_uncertain() {
        let mut ready=PointsEntry::default();
        assert_eq!(ready.step(&frame(Some(Items))),Some(BotAction::Confirm));
        let mut fallback=PointsEntry::default();
        for _ in 0..3 { assert_eq!(fallback.step(&frame(None)),Some(BotAction::Wait(250))); }
        assert_eq!(fallback.step(&frame(None)),None);
        let mut stale=PointsEntry::default();
        let mut old=frame(Some(Items)); old.evidence_stale=true;
        assert_eq!(stale.step(&old),Some(BotAction::Wait(220)));
    }

    #[test]
    fn scroll_past_two_and_three_without_leaving_or_repeating_the_shop() {
        use crate::probes::LeagueItemFocus;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.my_league.buy_condition_boost = false;
        cfg.my_league.buy_coach_boost = false;
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::GoingItems;
        let mut frame = Observation::default();
        frame.words.push(crate::Word { text:"我的联赛物品".into(), x:0.14, y:0.1, w:0.2, h:0.05, score:1.0 });
        frame.probes.has_pixels = true;
        for row in 1..=6 {
            frame.probes.league_item_focus = Some(LeagueItemFocus { row, in_use:false });
            assert_eq!(s.step(&frame,&cfg), if row == 6 { BotAction::Confirm } else { BotAction::DpadDown });
            if row == 4 {
                assert!(matches!(s.step(&frame,&cfg), BotAction::Wait(_)));
                assert!(s.wants_fresh_ocr());
            }
        }
        let mut stalled = MyLeagueScenario::new();
        stalled.phase = PurchasePhase::GoingItems;
        frame.probes.league_item_focus = Some(LeagueItemFocus { row:4, in_use:false });
        assert_eq!(stalled.step(&frame,&cfg), BotAction::DpadDown);
        for ms in [80, 120, 160, 160] {
            assert_eq!(stalled.step(&frame,&cfg), BotAction::Wait(ms));
        }
        assert_eq!(stalled.step(&frame,&cfg), BotAction::DpadDown);
        for ms in [80, 120, 160, 160, 250] {
            assert_eq!(stalled.step(&frame,&cfg), BotAction::Wait(ms));
        }
        assert!(stalled.take_ocr_miss().is_some());
        assert!(stalled.take_ocr_miss().is_none());
        assert_eq!(stalled.step(&frame,&cfg), BotAction::Back);
        let targets = MyLeagueScenario::configured_items(&cfg);
        stalled.evaluate_panel(&Observation::default(), &targets);
        assert!(stalled.purchase_satisfied);
        stalled.on_match_ended(&cfg);
        assert!(stalled.unverified_items.is_empty());
    }

    #[test]
    fn release_replay_item_charge_then_optional_replacement() {
        let word = |text: &str, y| crate::Word {
            text: text.into(), x: 0.45, y, w: 0.1, h: 0.03, score: 0.99,
        };
        let mut debit = Observation::default();
        debit.replace_words(vec![word("使用物品", 0.33), word("消耗我的联赛积分以使用物品", 0.43),
            word("9,000", 0.53), word("取消", 0.63)]);
        let mut replace = Observation::default();
        replace.replace_words(vec![word("要覆盖目前的物品吗？", 0.33), word("覆盖", 0.53), word("取消", 0.63)]);
        check_charge_then_replace(AppConfig::default(), debit, replace);
    }

    fn check_charge_then_replace(mut cfg: AppConfig, debit: Observation, replace: Observation) {
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut idle = crate::engine::BotEngine::new(cfg.clone());
        idle.register(Box::new(MyLeagueScenario::new()));
        assert!(idle.tick(&debit).is_back());
        assert!(idle.tick(&replace).is_back());
        assert!(idle.tick(&replace).is_back());
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::Buying;
        scenario.pending_target = Some(MlItemTarget { kind: MlItemKind::ExpBoost, level: "4x".into() });
        assert!(scenario.accepts_item_charge(9000, &cfg));
        assert!(!scenario.accepts_item_charge(6000, &cfg));
        // The archived window has a blue 9,000 button and white Cancel.
        // Exercise it unchanged first, then inject the opposite focus separately.
        if debit.probes.has_pixels {
            assert_eq!(debit.probes.league_debit_focus, Some(true), "archived price-focused debit");
            let mut direct = crate::engine::BotEngine::new(cfg.clone());
            let mut active = MyLeagueScenario::new();
            active.phase = PurchasePhase::Buying;
            active.pending_target = scenario.pending_target.clone();
            direct.register(Box::new(active));
            assert!(direct.tick(&debit).is_confirm());
            assert!(matches!(direct.tick(&debit), BotAction::Wait(_)));
            assert_eq!(direct.tick(&replace).inner(), &BotAction::DpadUp);
            assert!(direct.tick(&replace).is_confirm());
        }
        let mut buying = crate::engine::BotEngine::new(cfg);
        buying.register(Box::new(scenario));
        let mut debit = debit;
        if debit.probes.has_pixels {
            debit.probes.league_debit_focus = Some(false);
        } else {
            assert!(matches!(buying.tick(&debit), BotAction::Wait(_)));
            debit.probes.league_debit_focus = Some(false);
            debit.probes.has_pixels = true;
        }
        assert_eq!(buying.tick(&debit).inner(), &BotAction::DpadUp);
        for _ in 0..6 {
            assert!(matches!(buying.tick(&debit), BotAction::Wait(_)), "same cancel focus must not confirm");
        }
        let mut unknown = debit.clone();
        unknown.probes.league_debit_focus = None;
        assert!(matches!(buying.tick(&unknown), BotAction::Wait(_)));
        let mut selected = debit.clone();
        selected.probes.league_debit_focus = Some(true);
        selected.evidence_stale = true;
        assert!(matches!(buying.tick(&selected), BotAction::Wait(_)));
        selected.evidence_stale = false;
        assert!(buying.tick(&selected).is_confirm());
        assert!(matches!(buying.tick(&selected), BotAction::Wait(_)), "no duplicate debit");
        let first = buying.tick(&replace);
        let second = buying.tick(&replace);
        assert_eq!(first.inner(), &BotAction::DpadUp);
        assert!(second.is_confirm());
    }

    #[test]
    fn release_replay_exp_debit_all_multipliers_and_identical_price_non_exp() {
        let word = |text: &str, y| crate::Word {
            text: text.into(), x: 0.45, y, w: 0.1, h: 0.03, score: 0.99,
        };
        let prompt = |price: &str, focus| {
            let mut o = Observation::default();
            o.replace_words(vec![word("使用物品",0.33), word("消耗我的联赛积分以使用物品",0.43),
                word(price,0.53), word("取消",0.63)]);
            o.probes.has_pixels = true;
            o.probes.league_debit_focus = focus;
            o
        };
        for (level, price, label, wrong) in [
            ("2x",3000,"3,000","6,000"), ("3x",6000,"6,000","9,000"), ("4x",9000,"9,000","3,000")
        ] {
            let mut cfg = AppConfig::default();
            cfg.my_league.buy_exp_boost = true;
            cfg.my_league.exp_boost_level = level.into();
            let mut scenario = MyLeagueScenario::new();
            scenario.phase = PurchasePhase::Buying;
            scenario.pending_target = Some(MlItemTarget { kind: MlItemKind::ExpBoost, level: level.into() });
            assert_eq!(scenario.pending_exp_charge(&cfg), Some(price));
            let mut e = crate::engine::BotEngine::new(cfg);
            e.register(Box::new(scenario));
            assert!(e.tick(&prompt(wrong,Some(true))).is_back(), "wrong amount {level}");
            let cancel = prompt(label,Some(false));
            assert_eq!(e.tick(&cancel).inner(), &BotAction::DpadUp);
            assert!(matches!(e.tick(&cancel),BotAction::Wait(_)));
            let mut missing = prompt("",Some(true));
            missing.probes.league_debit_focus = Some(true);
            assert!(matches!(e.tick(&missing),BotAction::Wait(_)), "missing price {level}");
            let mut stale = prompt(label,Some(true));
            stale.evidence_stale = true;
            assert!(matches!(e.tick(&stale),BotAction::Wait(_)));
            let target = prompt(label,Some(true));
            assert!(e.tick(&target).is_confirm(), "verified price {level}");
            assert!(matches!(e.tick(&target),BotAction::Wait(_)), "duplicate {level}");
        }
        // 3000 points are also the good condition boost; it is not EXP.
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_condition_boost = true;
        cfg.my_league.condition_level = "好+".into();
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::Buying;
        scenario.pending_target = Some(MlItemTarget { kind: MlItemKind::ConditionBoost, level: "好+".into() });
        assert!(scenario.accepts_item_charge(3000, &cfg));
        assert!(scenario.pending_exp_charge(&cfg).is_none());
        let mut e = crate::engine::BotEngine::new(cfg);
        e.register(Box::new(scenario));
        let same = prompt("3,000", Some(false));
        assert_eq!(e.tick(&same).inner(), &BotAction::DpadUp);
        assert!(e.tick(&same).is_confirm(), "non-EXP route unchanged");
    }

    #[test]
    #[ignore = "LEAGUE_PURCHASE_WINDOW and LEAGUE_REPLACE_WINDOW: 1280x759 window captures"]
    fn local_league_purchase_then_replace() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, ..Default::default() };
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu,
                VisionOptions { tier, ..Default::default() }).unwrap();
            let [debit, replace] = ["LEAGUE_PURCHASE_WINDOW", "LEAGUE_REPLACE_WINDOW"].map(|key| {
                let path = std::env::var_os(key).unwrap();
                let (pixels, w, h) = load_image_bgra(std::path::Path::new(&path)).unwrap();
                assert_eq!((w, h), (1280, 759));
                let stride = w * 4;
                let frame = Frame { w, h: 720, stride, dbg: String::new(),
                    bgra: pixels[38 * stride as usize..758 * stride as usize].to_vec() };
                crate::engine::BotEngine::new(cfg.clone()).observe(&frame, &mut vision).unwrap()
            });
            check_charge_then_replace(cfg, debit, replace);
        }
    }

    #[test]
    #[ignore = "private 4x and inbox fixtures; run offline"]
    fn local_popup_matrix() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        use crate::engine::BotEngine;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut failures = Vec::new();
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let cfg = AppConfig { ocr_tier: tier, ..Default::default() };
            let mut vision = Vision::from_models_dir(root.join("src/EfootballBot/models"), Ep::Cpu, VisionOptions { tier, ..Default::default() }).unwrap();
            let mut debits = Vec::new();
            for name in ["LEAGUE_PURCHASE_WINDOW","LEAGUE_REPLACE_WINDOW","WEEKLY_INBOX","weekly/popup_inbox_ok_1109.png","weekly/campaign_popup.png","intlboot/inbox_popup.png","intlboot/boot_abandoned_popup.png","intlboot/login_bonus_popup.png","myleague_gp_reward_popup.png","postmatch_popup_1.png","postmatch_popup_2.png"] {
                let path = if name.ends_with(".png") { root.join("tests/EfootballBot.Tests/TestData").join(name) }
                    else { std::path::PathBuf::from(std::env::var_os(name).unwrap()) };
                let (pixels, sw, sh) = load_image_bgra(&path).unwrap();
                let (top, height) = if name.starts_with("LEAGUE_") { (38,720) } else { (0,sh) };
                for w in [1280,1600,1920,2240,2560] {
                    let h = w*9/16;
                    let mut bgra = Vec::with_capacity((w*h*4) as usize);
                    for y in 0..h {
                        for x in 0..w {
                            let i = (((top+y*height/h)*sw+x*sw/w)*4) as usize;
                            bgra.extend_from_slice(&pixels[i..i+4]);
                        }
                    }
                    let mut e = BotEngine::new(cfg.clone());
                    if name.starts_with("weekly") || name=="WEEKLY_INBOX" {
                        e.register(Box::new(crate::scenarios::WeeklyScenario::new()));
                    } else {
                        e.register(Box::new(MyLeagueScenario::new()));
                    }
                    let o=e.observe(&Frame{bgra,w,h,stride:w*4,dbg:String::new()}, &mut vision).unwrap();
                    let first = e.tick(&o);
                    let ok = match name {
                        "LEAGUE_PURCHASE_WINDOW" => {
                            debits.push(o);
                            first.is_back()
                        }
                        "LEAGUE_REPLACE_WINDOW" => {
                            check_charge_then_replace(cfg.clone(), debits.remove(0), o);
                            first.is_back()
                        }
                        "WEEKLY_INBOX" => first.is_confirm() && !e.tick(&o).is_confirm(),
                        "weekly/campaign_popup.png" => first.inner() == &crate::BotAction::DpadUp,
                        _ => first.is_confirm() || (matches!(first, crate::BotAction::Wait(_)) && e.tick(&o).is_confirm()),
                    };
                    eprintln!("MATRIX {tier:?} {name} {w} {first:?} ok={ok}");
                    if !ok { failures.push((name, tier, w)); }
                }
            }
        }
        assert!(failures.is_empty(),"{failures:?}");
    }

    #[test]
    fn condition_charge_must_match_the_selected_row() {
        for (level, price) in [("普通+", 1000), ("好+", 3000), ("杰出", 5000)] {
            let mut cfg = AppConfig::default();
            cfg.my_league.buy_condition_boost = true;
            cfg.my_league.condition_level = level.into();
            let mut scenario = MyLeagueScenario::new();
            scenario.phase = PurchasePhase::Buying;
            scenario.pending_target = Some(MlItemTarget {
                kind: MlItemKind::ConditionBoost,
                level: level.into(),
            });
            assert!(scenario.accepts_item_charge(price, &cfg));
            assert!(!scenario.accepts_item_charge(9000, &cfg));
            cfg.my_league.buy_condition_boost = false;
            assert!(!scenario.accepts_item_charge(price, &cfg));
        }
    }

    #[test]
    fn purchase_waits_through_old_list_frames_before_handing_off_dialog() {
        use crate::probes::LeagueItemFocus;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::GoingItems;
        let mut list = Observation::default();
        list.words.push(crate::Word {
            text: "我的联赛物品".into(), x: 0.14, y: 0.1, w: 0.2, h: 0.05, score: 1.0,
        });
        list.probes.has_pixels = true;
        list.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(scenario.step(&list, &cfg), BotAction::Confirm);
        assert!(scenario.suppress_popup_brain(&list));
        for _ in 0..2 {
            assert_eq!(scenario.step(&list, &cfg), BotAction::Wait(100));
        }
        assert!(matches!(scenario.step(&Observation::default(), &cfg), BotAction::Wait(_)));
        let mut dialog = Observation {
            evidence_stale: true,
            ..Default::default()
        };
        assert_eq!(
            scenario.handle_purchase(MenuScreen::PurchaseDialog, &dialog, &cfg),
            Some(BotAction::Wait(100))
        );
        dialog.evidence_stale = false;
        assert_eq!(scenario.handle_purchase(MenuScreen::PurchaseDialog, &dialog, &cfg), None);
        assert!(!scenario.suppress_popup_brain(&list));
        assert_eq!(scenario.step(&list, &cfg), BotAction::Back);
    }

    #[test]
    fn purchase_dialog_timeout_can_leave_without_resubmitting() {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut scenario = MyLeagueScenario::new();
        scenario.phase = PurchasePhase::Buying;
        scenario.pending_target = MyLeagueScenario::configured_items(&cfg).pop();
        scenario.item_dialog_deadline = Some(Instant::now() - Duration::from_secs(1));
        assert_eq!(
            scenario.handle_purchase(MenuScreen::ItemList, &Observation::default(), &cfg),
            Some(BotAction::Back)
        );
        assert!(scenario.item_dialog_deadline.is_none());
    }

    #[test]
    fn item_aim_can_pass_unpriced_intermediate_but_cannot_confirm_unverified_target() {
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.league_item_directional_row = Some(4);
        let mut aim = ItemAim::default();
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_directional_row = Some(5);
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);
        obs.probes.league_item_directional_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);
    }

    #[test]
    fn item_aim_moves_once_and_proves_the_actual_row_before_a() {
        use crate::probes::LeagueItemFocus;
        let row = |number, in_use| {
            let mut frame = Observation::default();
            frame.probes.has_pixels = true;
            frame.probes.league_item_focus = Some(LeagueItemFocus { row: number, in_use });
            frame
        };
        let mut aim=ItemAim::default();
        assert_eq!(aim.step(&row(1,false),6), ItemStep::Down);
        assert_eq!(aim.step(&row(1,false),6), ItemStep::Wait);
        assert_eq!(aim.step(&row(5,false),6), ItemStep::Down);
        assert_eq!(aim.step(&row(5,false),6), ItemStep::Wait);
        assert_eq!(aim.step(&row(6,false),6), ItemStep::Confirm);
        assert_eq!(ItemAim::default().step(&row(5,false),6), ItemStep::Down);
        for want in [4,5,6] {
            assert_eq!(ItemAim::default().step(&row(want,false),want), ItemStep::Confirm);
        }
        let mut aiming_up = ItemAim::default();
        assert_eq!(aiming_up.step(&row(6,false),4), ItemStep::Up);
        assert_eq!(aiming_up.step(&row(5,false),4), ItemStep::Up);
        assert_eq!(aiming_up.step(&row(5,false),4), ItemStep::Wait);
        assert_eq!(aiming_up.step(&row(4,false),4), ItemStep::Confirm);
        assert_eq!(ItemAim::default().step(&row(6,true),6), ItemStep::Skip);
        let mut uncertain=ItemAim::default();
        for _ in 0..4 { assert_eq!(uncertain.step(&Observation::default(),6),ItemStep::Wait); }
        assert_eq!(uncertain.step(&Observation::default(),6),ItemStep::Skip);
    }

    #[test]
    fn item_aim_retries_a_still_visible_row_once_and_does_not_reconfirm_purchase() {
        let row = |n| {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.league_item_directional_row = Some(n);
            o
        };
        let mut s = MyLeagueScenario::new();
        s.phase = PurchasePhase::Buying;
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        let mut tap = |o: &Observation| s.handle_purchase(MenuScreen::ItemList, o, &cfg);
        assert_eq!(tap(&row(1)), Some(BotAction::DpadDown));
        for _ in 0..4 {
            assert!(matches!(tap(&row(1)), Some(BotAction::Wait(_))));
        }
        assert_eq!(tap(&row(1)), Some(BotAction::DpadDown));
        for n in 2..=5 {
            assert_eq!(tap(&row(n)), Some(BotAction::DpadDown));
        }
        let mut target = row(6);
        target.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(tap(&target), Some(BotAction::Confirm));
        assert!(matches!(tap(&target), Some(BotAction::Wait(_))));
        assert!(matches!(tap(&target), Some(BotAction::Wait(_))));

        let mut held = ItemAim::default();
        assert_eq!(held.step(&row(1), 6), ItemStep::Down);
        for _ in 0..4 { assert_eq!(held.step(&row(1), 6), ItemStep::Wait); }
        assert_eq!(held.step(&row(1), 6), ItemStep::Down);
        for _ in 0..4 { assert_eq!(held.step(&row(1), 6), ItemStep::Wait); }
        assert_eq!(held.step(&row(1), 6), ItemStep::Skip);
    }

    #[test]
    fn release_replay_item_aim_interrupted_scroll_does_not_retry_on_weak_evidence() {
        let mut row = Observation::default();
        row.probes.has_pixels = true;
        row.probes.league_item_directional_row = Some(5);
        for fault in 0..4 {
            let mut aim = ItemAim::default();
            assert_eq!(aim.step(&row, 6), ItemStep::Down);
            for _ in 0..3 { assert_eq!(aim.step(&row, 6), ItemStep::Wait); }
            let mut interrupted = row.clone();
            match fault {
                0 => interrupted.evidence_stale = true,
                1 => interrupted.mostly_black = true,
                2 => interrupted.probes.dialog_panel_on_black = true,
                _ => interrupted.probes.league_item_directional_row = None,
            }
            assert_eq!(aim.step(&interrupted, 6), ItemStep::Wait);
            assert!(matches!(aim.step(&row, 6), ItemStep::Wait | ItemStep::Skip));
            if fault < 2 {
                let mut target = row.clone();
                target.probes.league_item_directional_row = Some(6);
                target.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
                assert_eq!(aim.step(&target, 6), ItemStep::Confirm);
            }
        }
    }

    #[test]
    fn item_aim_recovers_from_overshoot_without_reentry() {
        use crate::probes::LeagueItemFocus;
        let row = |number| {
            let mut frame = Observation::default();
            frame.probes.has_pixels = true;
            frame.probes.league_item_focus = Some(LeagueItemFocus { row: number, in_use: false });
            frame
        };
        let mut aim = ItemAim::default();
        assert_eq!(aim.step(&row(4), 6), ItemStep::Down);
        assert_eq!(aim.step(&row(5), 6), ItemStep::Down);
        // 滚过头到第 7 行：触发一次有界回拉。
        assert_eq!(aim.step(&row(7), 6), ItemStep::Up);
        assert_eq!(aim.step(&row(6), 6), ItemStep::Confirm);

        // 二次滚过头后仍无更近位移：等待 4 拍后有界退出并归因 BoundaryOrNoMove。
        let mut bounded = ItemAim::default();
        assert_eq!(bounded.step(&row(5), 6), ItemStep::Down);
        assert_eq!(bounded.step(&row(7), 6), ItemStep::Up);
        for _ in 0..4 {
            assert_eq!(bounded.step(&row(5), 6), ItemStep::Wait);
        }
        assert_eq!(bounded.step(&row(5), 6), ItemStep::Skip);
        assert_eq!(bounded.skip_reason, Some(ItemSkipReason::BoundaryOrNoMove));
    }

    #[test]
    fn four_x_initial_focus_loss_can_recover_on_the_same_page() {
        use crate::probes::LeagueItemFocus;
        let mut aim = ItemAim::default();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        // Full-frame OCR only read a different row. It must not override a
        // verified local reread of the uniquely highlighted row.
        obs.words.push(v2_vision::Word {
            text: "经验值3x".into(), x: 0.25, y: 0.4, w: 0.15, h: 0.03, score: 0.9,
        });
        for _ in 0..5 {
            assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        }
        assert!(aim.four_x_reacquire_until.is_some());
        obs.probes.league_item_directional_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);

        let mut aim = ItemAim::default();
        obs.probes.league_item_directional_row = None;
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.probes.league_item_reread_row = Some(6);
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: true });
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);
        assert_eq!(aim.skip_reason, Some(ItemSkipReason::InUse));
    }

    #[test]
    fn item_aim_four_x_reacquires_after_scroll_without_blind_input() {
        use crate::probes::LeagueItemFocus;
        let mut aim = ItemAim::default();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.words = vec![v2_vision::Word {
            text: "经验值:4x".into(), x: 0.25, y: 0.40, w: 0.15, h: 0.03, score: 0.9,
        }];
        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 4, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);

        obs.probes.league_item_focus = None;
        for _ in 0..6 {
            assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        }
        assert!(aim.four_x_reacquire_until.is_some());

        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 5, in_use: false });
        assert_eq!(aim.step(&obs, 6), ItemStep::Down);

        obs.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        obs.evidence_stale = true;
        assert_eq!(aim.step(&obs, 6), ItemStep::Wait);
        obs.evidence_stale = false;
        assert_eq!(aim.step(&obs, 6), ItemStep::Confirm);

        obs.probes.league_item_focus = None;
        aim.polls = 4;
        aim.four_x_reacquire_until = Some(Instant::now() - Duration::from_millis(1));
        assert_eq!(aim.step(&obs, 6), ItemStep::Skip);
        assert_eq!(aim.skip_reason, Some(ItemSkipReason::FocusLost));
    }

    #[test]
    fn item_aim_never_confirms_on_stale_popup_missing_multiplier_or_insufficient_points() {
        use crate::probes::LeagueItemFocus;
        let mut stale = Observation {
            evidence_stale: true,
            ..Default::default()
        };
        stale.probes.has_pixels = true;
        stale.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        let mut aim = ItemAim::default();
        for _ in 0..6 {
            assert_eq!(aim.step(&stale, 6), ItemStep::Wait);
        }

        let mut popup = Observation::default();
        popup.probes.has_pixels = true;
        popup.probes.dialog_panel_on_black = true;
        popup.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        let mut pop_aim = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(pop_aim.step(&popup, 6), ItemStep::Wait);
        }
        assert_eq!(pop_aim.step(&popup, 6), ItemStep::Skip);
        assert_eq!(pop_aim.skip_reason, Some(ItemSkipReason::PopupBlocked));

        let mut missing_mult = Observation::default();
        missing_mult.probes.has_pixels = true;
        missing_mult.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        missing_mult.words = vec![
            v2_vision::Word { text: "3×".into(), x: 0.25, y: 0.40, w: 0.05, h: 0.03, score: 0.9 },
            v2_vision::Word { text: "1000".into(), x: 0.72, y: 0.55, w: 0.08, h: 0.03, score: 0.9 },
        ];
        let mut mult_aim = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(mult_aim.step(&missing_mult, 6), ItemStep::Wait);
        }
        assert_eq!(mult_aim.step(&missing_mult, 6), ItemStep::Skip);
        assert_eq!(mult_aim.skip_reason, Some(ItemSkipReason::MultiplierMissing));

        let mut insufficient = Observation::default();
        insufficient.probes.has_pixels = true;
        insufficient.probes.league_item_focus = Some(LeagueItemFocus { row: 6, in_use: false });
        insufficient.words = vec![
            v2_vision::Word { text: "积分不足".into(), x: 0.4, y: 0.5, w: 0.2, h: 0.04, score: 0.95 },
        ];
        let mut ins_aim = ItemAim::default();
        assert_eq!(ins_aim.step(&insufficient, 6), ItemStep::Skip);
        assert_eq!(ins_aim.skip_reason, Some(ItemSkipReason::InsufficientPoints));

        let mut lost = ItemAim::default();
        for _ in 0..4 {
            assert_eq!(lost.step(&Observation::default(), 6), ItemStep::Wait);
        }
        assert_eq!(lost.step(&Observation::default(), 6), ItemStep::Skip);
        assert_eq!(lost.skip_reason, Some(ItemSkipReason::FocusLost));
    }

