    use super::*;
    use crate::probes::{LeagueDifficultyFocus as Focus, LeagueDifficultyProbe};

    fn menu(focus: Option<Focus>, selected: Option<u8>, rows: u8) -> Observation {
        let mut obs = Observation::default();
        obs.probes.league_difficulty = LeagueDifficultyProbe { rows, checked: selected, focus };
        obs
    }

    fn clipped_stadium_footer() -> Observation {
        let word = |text: &str, x: f32, y: f32| crate::Word {
            text: text.into(), x, y, w: 0.05, h: 0.02, score: 0.9,
        };
        let mut obs = Observation {
            words: vec![word("Club A", 0.28, 0.10), word("Club B", 0.28, 0.18),
                word("Estadio", 0.28, 0.24), word("设置", 0.28, 0.92), word("下-", 0.88, 0.92)],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.blue_advance_button = true;
        obs
    }

    #[test]
    fn league_roster_layout_only_fills_a_missing_ordinary_advance_label() {
        let mut obs = Observation {
            words: vec![crate::Word {
                text: "比赛计划".into(), x: 0.43, y: 0.91, w: 0.08, h: 0.025, score: 0.9,
            }],
            ..Default::default()
        };
        obs.probes.pre_match_roster_layout = true;
        assert!(league_roster_before_kickoff(&obs, MenuScreen::Unknown));
        let mut scenario = MyLeagueScenario::new();
        scenario.unknown_streak = 1;
        let mut rereads = 0;
        let result = scenario.step_with_fragment_reread(&obs, &AppConfig::default(), &mut |_| {
            rereads += 1;
            None
        });
        assert_eq!(result, BotAction::Confirm);
        assert_eq!(rereads, 0, "confirmed layout must not trigger another OCR pass");
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::PaymentConfirm));
        obs.probes.dialog_panel_on_black = true;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::HasConfirm));
        obs.probes.dialog_panel_on_black = false;
        obs.evidence_stale = true;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::HasConfirm));
        obs.evidence_stale = false;
        obs.probes.pre_match_roster_layout = false;
        assert!(!league_roster_before_kickoff(&obs, MenuScreen::Unknown));
    }

    #[test]
    fn difficulty_progress_accepts_the_next_screen_with_clipped_footer_ocr() {
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        let obs = clipped_stadium_footer();
        assert_eq!(classify_menu(&obs), MenuScreen::MatchStartPage);
        assert_eq!(s.step(&obs, &AppConfig::default()), BotAction::Confirm);
        assert!(s.difficulty_launch_deadline.is_none());
        assert!(!s.stop_requested);
    }

    #[test]
    fn difficulty_progress_accepts_return_to_league_home() {
        // 慢机实机：难度确认后面板关闭、回到联赛主页（前往比赛在），
        // 即使墙钟窗口已过期也算核验通过，不停机。
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        let word = |text: &str, x: f32, y: f32| crate::Word {
            text: text.into(), x, y, w: 0.08, h: 0.02, score: 0.9,
        };
        let home = Observation {
            words: vec![
                word("任务", 0.10, 0.10), word("排名", 0.20, 0.10),
                word("比赛记录", 0.30, 0.10), word("最近5场比赛", 0.10, 0.30),
                word("前往比赛", 0.10, 0.24), word("积分", 0.30, 0.30),
                word("挑战", 0.50, 0.50),
            ],
            ..Default::default()
        };
        assert_eq!(classify_menu(&home), MenuScreen::LeaguePage);
        let _ = s.step(&home, &AppConfig::default());
        assert!(s.difficulty_launch_deadline.is_none());
        assert!(!s.stop_requested);
    }

    #[test]
    fn stadium_layout_recovers_when_tiny_only_reads_the_last_character() {
        let mut obs = clipped_stadium_footer();
        obs.replace_words(vec![crate::Word {
            text: "步".into(), x: 0.89, y: 0.92, w: 0.02, h: 0.025, score: 0.9,
        }]);
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::Unknown));
        obs.probes.pre_match_stadium_layout = true;
        let mut s = MyLeagueScenario::new();
        s.difficulty_launch_deadline = Some(Instant::now());
        assert_eq!(s.step(&obs, &AppConfig::default()), BotAction::Confirm);
        assert!(!s.stop_requested);
        obs.replace_words(Vec::new());
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::Unknown));
    }

    #[test]
    fn difficulty_progress_does_not_accept_popup_stale_or_only_a_blue_button() {
        let obs = clipped_stadium_footer();
        assert!(league_stadium_after_difficulty(&obs, MenuScreen::HasConfirm));
        assert!(!league_stadium_after_difficulty(&obs, MenuScreen::DifficultyPage));
        for mut candidate in [obs.clone(), obs.clone(), obs.clone(), obs.clone()].into_iter()
            .enumerate().map(|(index, mut candidate)| {
                match index {
                    0 => candidate.probes.dialog_panel_on_black = true,
                    1 => candidate.evidence_stale = true,
                    2 => candidate.words.pop().map(|_| ()).unwrap(),
                    _ => candidate.probes.blue_advance_button = false,
                }
                candidate
            })
        {
            assert!(!league_stadium_after_difficulty(&candidate, MenuScreen::HasConfirm));
            candidate.probes.unlabelled_popup_button = true;
            assert!(!league_stadium_after_difficulty(&candidate, MenuScreen::HasConfirm));
        }
    }

    #[test]
    fn release_replay_stadium_after_difficulty_accepts_small_pitch_with_verified_titles_and_footer() {
        // Stadium preview can show more stands than grass. The 12% pitch
        // threshold must remain unchanged for all other consumers.
        use v2_vision::Frame;
        let (w, h) = (1280u32, 720u32);
        let mut frame = Frame { bgra: vec![90; (w*h*4) as usize], w, h, stride: w*4, dbg: String::new() };
        let paint = |frame: &mut Frame, x0: usize, x1: usize, y0: usize, y1: usize, color: [u8;4]| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = y*(w as usize)*4+x*4;
                    frame.bgra[i..i+4].copy_from_slice(&color);
                }
            }
        };
        paint(&mut frame, 490, 790, 290, 400, [30,120,60,255]); // below 12% central green
        paint(&mut frame, 312, 624, 648, 696, [0,0,0,255]);
        paint(&mut frame, 656, 967, 648, 696, [0,0,0,255]);
        paint(&mut frame, 1000, 1240, 648, 696, [152,0,0,255]);
        let word = |text: &str, x, y, w| crate::Word {
            text: text.into(), x, y, w, h: 0.025, score: 0.9,
        };
        let words = vec![
            word("Santander VB",0.25,0.08,0.18),
            word("Madrid Chamartin B",0.25,0.15,0.25),
            word("Burg Stadion",0.25,0.22,0.08),
            word("球场",0.55,0.92,0.04),
            word("步",0.89,0.92,0.02),
        ];
        let mut obs = Observation { probes: crate::probes::compute_screen_probes(&frame,&words),
            words, width:w, height:h, ..Default::default() };
        assert!(obs.probes.blue_advance_button);
        assert!(obs.probes.pitch_share < 0.12 && !obs.probes.pre_match_stadium_layout);
        assert!(league_stadium_after_difficulty(&obs,MenuScreen::HasConfirm),
            "complete footer + titles must bridge the low-pitch preview");

        let mut scenario=MyLeagueScenario::new();
        scenario.difficulty_launch_deadline=Some(Instant::now());
        assert_eq!(scenario.step(&obs,&AppConfig::default()),BotAction::Confirm);
        assert!(scenario.difficulty_launch_deadline.is_none() && !scenario.stop_requested);

        for variant in 0..7 {
            let mut bad=obs.clone();
            match variant {
                0 => bad.evidence_stale=true,
                1 => bad.probes.corner_loading_verified=true,
                2 => bad.probes.dialog_panel_on_black=true,
                3 => bad.probes.unlabelled_popup_button=true,
                4 => bad.replace_words(vec![word("步",0.89,0.92,0.02)]),
                5 => {
                    let mut words=bad.words.clone();
                    words.push(word("购买",0.45,0.5,0.07)); bad.replace_words(words);
                },
                _ => bad.probes.blue_advance_button=false,
            }
            assert!(!league_stadium_after_difficulty(&bad,MenuScreen::HasConfirm),"unsafe variant {variant}");
        }
        // One blue right footer, no pair of dark footer controls.
        paint(&mut frame, 312, 624, 648, 696, [100,100,100,255]);
        obs.probes=crate::probes::compute_screen_probes(&frame,&obs.words);
        assert!(!league_stadium_after_difficulty(&obs,MenuScreen::HasConfirm));
    }


    #[test]
    fn adjacent_target_needs_one_move_and_two_separate_proofs() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        assert_eq!(
            scenario.handle_difficulty(&menu(Some(Focus::Row(5)), Some(5), 127), &config),
            BotAction::DpadDown.with_wait(420),
        );
        assert!(scenario.seq.is_empty(), "no queued A after the move");
        let reached = menu(Some(Focus::Row(6)), Some(5), 127);
        assert_eq!(scenario.handle_difficulty(&reached, &config), BotAction::Confirm.with_wait(480));
        assert_eq!(scenario.handle_difficulty(&reached, &config), BotAction::Wait(500));
        assert_eq!(
            scenario.handle_difficulty(&menu(Some(Focus::Cancel), Some(6), 127), &config),
            BotAction::DpadRight.with_wait(350),
        );
        let ready = menu(Some(Focus::Confirm), Some(6), 127);
        assert_eq!(scenario.handle_difficulty(&ready, &config), BotAction::Confirm.with_wait(1200));
        assert_eq!(scenario.handle_difficulty(&ready, &config), BotAction::Wait(500));
    }

    #[test]
    fn verified_spacing_uses_row_distance_and_never_queues_a() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "职业".into();
        let obs = menu(Some(Focus::Row(1)), Some(1), 127);
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::DpadDown);
        assert_eq!(scenario.seq.next(), Some(BotAction::DpadDown.with_wait(420)));
        assert!(scenario.seq.is_empty());

        let obscured = menu(Some(Focus::Row(1)), Some(1), 127 & !(1 << 2));
        assert_eq!(scenario.handle_difficulty(&obscured, &config), BotAction::DpadDown.with_wait(420));
        assert!(scenario.seq.is_empty(), "missing middle row means one verified move only");
    }

    #[test]
    fn missing_target_and_stale_focus_never_confirm() {
        let mut scenario = MyLeagueScenario::new();
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        let mut obs = menu(Some(Focus::Confirm), Some(6), 127);
        obs.evidence_stale = true;
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::Wait(450));
        let missing = menu(Some(Focus::Confirm), None, 63);
        assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::DpadUp.with_wait(380));
        for _ in 0..4 {
            assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::Wait(500));
        }
        assert_eq!(scenario.handle_difficulty(&missing, &config), BotAction::Wait(1200));
        assert!(scenario.stop_reason().unwrap().contains("未继续开赛"));
    }

    #[test]
    fn release_replay_key_difficulty_rechecks_missing_superstar_without_legend() {
        let mut cfg = AppConfig::default();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        let mut s = MyLeagueScenario::new();
        s.next_match_is_key = true;
        let partial = menu(Some(Focus::Row(4)), Some(3), 0b0011100);
        assert!(!s.handle_difficulty(&partial, &cfg).is_confirm());
        let corrected = menu(Some(Focus::Row(4)), Some(3), 0b0111100);
        assert_eq!(s.handle_difficulty(&corrected, &cfg).inner(), &BotAction::DpadDown);
        let selected = menu(Some(Focus::Row(5)), Some(5), 0b0111100);
        assert_eq!(s.handle_difficulty(&selected, &cfg).inner(), &BotAction::DpadDown);
        let confirm = menu(Some(Focus::Confirm), Some(5), 0b0111100);
        assert!(s.handle_difficulty(&confirm, &cfg).is_confirm());
    }

    #[test]
    fn release_replay_key_difficulty_uses_visible_names_and_checks_footer() {
        for rows in 1u8..128 {
            for wanted in 0u8..7 {
                let target = MyLeagueScenario::key_target(rows, wanted).unwrap();
                assert_ne!(rows & (1 << target), 0);
                for visible in (0u8..7).filter(|r| rows & (1 << r) != 0) {
                    assert!((target.abs_diff(wanted), target) <= (visible.abs_diff(wanted), visible));
                }
            }
        }
        let mut cfg = AppConfig::default();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        for rows in [0b1111100, 0b1110000, 0b1100100, 0b1111111] {
            let mut s = MyLeagueScenario::new();
            s.next_match_is_key = true;
            let mut run = |focus, checked| s.handle_difficulty(&menu(Some(focus), Some(checked), rows), &cfg);
            assert_eq!(run(Focus::Confirm, 6).inner(), &BotAction::DpadUp);
            assert_eq!(run(Focus::Row(6), 6).inner(), &BotAction::DpadUp);
            assert!(run(Focus::Row(5), 6).is_confirm());
            assert!(!run(Focus::Row(5), 6).is_confirm());
            assert_eq!(run(Focus::Row(5), 5).inner(), &BotAction::DpadDown);
            assert!(run(Focus::Confirm, 5).is_confirm());
        }
        let mut s = MyLeagueScenario::new();
        s.next_match_is_key = true;
        let sparse = menu(Some(Focus::Row(4)), Some(6), 0b1010100);
        assert!(!s.handle_difficulty(&sparse, &cfg).is_confirm());
        assert!(s.handle_difficulty(&sparse, &cfg).is_confirm());
        assert!(!s.handle_difficulty(&sparse, &cfg).is_confirm());
        s.clear_safe_difficulty();
        let mut obs = menu(Some(Focus::Confirm), Some(4), 0b1010100);
        obs.evidence_stale = true;
        assert!(!s.handle_difficulty(&obs, &cfg).is_confirm());
        obs.evidence_stale = false;
        assert!(!s.handle_difficulty(&obs, &cfg).is_confirm());
        assert!(s.handle_difficulty(&obs, &cfg).is_confirm());
    }

    #[test]
    fn key_match_does_not_choose_ordinary_target() {
        let mut scenario = MyLeagueScenario::new();
        scenario.next_match_is_key = true;
        let mut config = AppConfig::default();
        config.my_league.difficulty = "传奇".into();
        let obs = menu(Some(Focus::Confirm), Some(3), 127);
        assert_eq!(scenario.handle_difficulty(&obs, &config), BotAction::Confirm);
        assert!(scenario.seq.is_empty());
    }

    #[test]
    fn pre_kickoff_zero_word_cutscene_hands_off_to_match_brain() {
        let mut s = MyLeagueScenario::new();
        let cfg = AppConfig::default();
        let start = clipped_stadium_footer();
        assert_eq!(classify_menu(&start), MenuScreen::MatchStartPage);
        assert_eq!(s.step(&start, &cfg), BotAction::Confirm);
        assert!(s.last_match_start_at.is_some());

        // Non-black 0-word 3D cutscene should yield Nothing (to MatchBrain), not Wait(600).
        let mut cutscene = Observation::default();
        cutscene.probes.has_pixels = true;
        cutscene.mostly_black = false;
        assert_eq!(classify_menu(&cutscene), MenuScreen::Unknown);
        assert_eq!(s.step(&cutscene, &cfg), BotAction::Nothing);

        // Black frame must still wait safely.
        cutscene.mostly_black = true;
        assert_eq!(s.step(&cutscene, &cfg), BotAction::Wait(600));
    }

    #[test]
    fn navigation_recovers_league_loading_without_repeating_difficulty() {
        let mut s = MyLeagueScenario::new();
        let cfg = AppConfig::default();
        let mut page = clipped_stadium_footer();
        page.probes.corner_loading_verified = true;
        s.difficulty_launch_deadline = Some(Instant::now());
        for _ in 0..3 {
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(300));
            assert!(!s.should_stop() && s.difficulty_launch_deadline.is_some());
        }
        // A single fresh OCR miss between loading and the verified destination must not stop.
        let mut unknown = Observation::default();
        unknown.probes.has_pixels = true;
        assert!(matches!(s.step(&unknown, &cfg), BotAction::Wait(_)));
        assert!(!s.should_stop());
        page.probes.corner_loading_verified = false;
        assert_eq!(s.step(&page, &cfg), BotAction::Confirm);
        s.difficulty_launch_deadline = Some(Instant::now() - Duration::from_secs(31));
        page.probes.corner_loading_verified = true;
        assert_eq!(s.step(&page, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }
