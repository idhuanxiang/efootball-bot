    use super::*;

    fn config() -> AppConfig {
        let mut c = AppConfig::default();
        c.my_league.buy_exp_boost = true;
        c.my_league.exp_boost_level = "4x".into();
        c.my_league.buy_coach_boost = false;
        c.my_league.buy_condition_boost = false;
        c
    }

    fn home(panel: &[&str]) -> Observation {
        let mut o = Observation::default();
        o.probes.has_pixels = true;
        o.probes.league_go_match_focused = true;
        o.replace_words(["前往比赛", "赛程表", "兑换积分", "赛季纪录"].iter()
            .chain(panel).enumerate().map(|(i, label)| crate::Word {
                text: label.to_string(), x: if i < 4 { 0.11 } else { 0.68 },
                y: if i == 0 { 0.23 } else { 0.35 + i as f32 * 0.03 },
                w: 0.06, h: 0.025, score: 0.99,
            }).collect());
        o
    }

    #[test]
    fn release_replay_exp_panel_interrupt_does_not_clear_the_purchase_check() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let challenge = home(&["挑战"]);
        let check = |s: &mut MyLeagueScenario, o: &Observation| s.handle_purchase(MenuScreen::LeaguePage, o, &cfg);
        assert_eq!(check(&mut s, &challenge), Some(BotAction::RsFlickRight));
        s.clear_dialog_navigation();
        assert_eq!(check(&mut s, &challenge), Some(BotAction::RsFlickRight));
        assert!(matches!(check(&mut s, &challenge), Some(BotAction::Wait(_))));
        assert!(!s.purchase_satisfied && s.wants_fresh_ocr());
        assert_eq!(check(&mut s, &home(&["使用的物品", "经验值:4x"])), Some(BotAction::RsFlickLeft));
        assert!(s.purchase_satisfied);
        assert_eq!(check(&mut s, &challenge), None);
        assert_eq!(s.pre_match_status(&cfg), Some("已核实经验加成达到目标"));
        s.on_match_started();
        assert_eq!(s.pre_match_status(&cfg), None);
    }

    #[test]
    fn release_replay_exp_panel_missing_label_never_immediately_launches() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let o = home(&[]);
        assert!(matches!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(_))));
        assert!(!s.purchase_satisfied);
        assert!(s.wants_fresh_ocr());
        for _ in 0..2 {
            assert!(matches!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(_))));
        }
        assert!(s.phase == PurchasePhase::GoingPoints && s.pending_target.is_none());
    }

    #[test]
    fn release_replay_late_ok_during_panel_switch_requires_new_home_evidence() {
        let cfg = config();
        let mut s = MyLeagueScenario::new();
        let challenge = home(&["挑战"]);
        assert_eq!(s.step(&challenge, &cfg), BotAction::RsFlickRight);
        let mut overlay = home(&["使用的物品", "经验值:4x"]);
        overlay.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.91,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &overlay, &cfg), Some(BotAction::Wait(200)));
        assert!(!s.purchase_satisfied);
        assert_eq!(s.step(&challenge, &cfg), BotAction::RsFlickRight);
        assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &home(&["使用的物品","经验值:3x"]), &cfg),
            Some(BotAction::Wait(1200)));
        assert!(s.phase == PurchasePhase::GoingPoints);
    }

    #[test]
    fn exp_panel_bounded_fallback_and_match_reset() {
        let mut s = MyLeagueScenario::new();
        let cfg = config();
        let o = home(&["挑战"]);
        let check = |s: &mut MyLeagueScenario| s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg);
        for _ in 0..2 {
            assert_eq!(check(&mut s), Some(BotAction::RsFlickRight));
            assert!(matches!(check(&mut s), Some(BotAction::Wait(_))));
            s.panel.pending_since = Some(Instant::now() - Duration::from_secs(1));
        }
        assert!(matches!(check(&mut s), Some(BotAction::Wait(_))));
        assert!(s.phase == PurchasePhase::GoingPoints && !s.purchase_satisfied);
        s.phase = PurchasePhase::Returning;
        assert_eq!(check(&mut s), Some(BotAction::Wait(600)));
        assert_eq!(check(&mut s), Some(BotAction::RsFlickLeft));
        assert_eq!(check(&mut s), None);
        s.on_match_ended(&cfg);
        assert_eq!(check(&mut s), Some(BotAction::RsFlickRight));
    }

    #[test]
    fn exp_panel_partial_multiplier_reread_is_bounded_and_never_rebuys() {
        let cfg = config();
        let partial = home(&["使用的物品", "经验值加成"]);
        let read = |s: &mut MyLeagueScenario, o: &Observation| s.handle_purchase(MenuScreen::LeaguePage, o, &cfg);
        let mut s = MyLeagueScenario::new();
        assert!(matches!(read(&mut s, &partial), Some(BotAction::Wait(_))));
        assert!(s.phase == PurchasePhase::Idle && s.wants_fresh_ocr());
        let mut stale = partial.clone();
        stale.evidence_stale = true;
        read(&mut s, &stale);
        assert_eq!(read(&mut s, &home(&["使用的物品", "经验值:4x"])), Some(BotAction::RsFlickLeft));
        assert!(s.purchase_satisfied && s.verify_retries == 0);
        let mut s = MyLeagueScenario::new();
        for _ in 0..3 { read(&mut s, &partial); }
        assert!(s.phase == PurchasePhase::GoingPoints && s.pending_target.is_none());
        let mut s = MyLeagueScenario::new();
        s.attempted_items.extend(MyLeagueScenario::configured_items(&cfg));
        for _ in 0..3 { read(&mut s, &partial); }
        assert!(s.phase == PurchasePhase::Idle && !s.attempted_items.is_empty());
    }

    #[test]
    fn exp_panel_lower_boost_needs_shop_but_stale_frames_cannot_authorize_it() {
        let cfg = config();
        for label in ["经验值:2x", "经验值:3x", "无"] {
            let mut s = MyLeagueScenario::new();
            let mut o = home(&["使用的物品", label]);
            o.evidence_stale = true;
            assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(200)));
            assert!(s.phase == PurchasePhase::Idle && !s.purchase_satisfied);
            o.evidence_stale = false;
            assert_eq!(s.handle_purchase(MenuScreen::LeaguePage, &o, &cfg), Some(BotAction::Wait(1200)));
            assert!(s.phase == PurchasePhase::GoingPoints && s.pending_target.is_none());
        }
    }
