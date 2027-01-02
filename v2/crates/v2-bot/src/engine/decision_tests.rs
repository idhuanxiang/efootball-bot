    use super::*;

    #[test]
    fn feedback_decision_reason_follows_the_same_tick_and_owning_branch() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        assert!(engine.set_active("intlweekly"));
        let home = Observation {
            words: vec![
                crate::Word { text: "总活动积分".into(), x: 0.52, y: 0.18, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "前往比赛".into(), x: 0.15, y: 0.34, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&home), BotAction::Wait(800));
        assert_eq!(engine.last_decision_reason.unwrap().code, "weekly_home_unstable");
        let stale = Observation { evidence_stale: true, ..Default::default() };
        assert!(matches!(engine.tick(&stale), BotAction::Wait(_)));
        assert_eq!(engine.last_decision_reason.unwrap().code, "stale_evidence");
        let black = Observation { mostly_black: true, ..Default::default() };
        assert!(matches!(engine.tick(&black), BotAction::Wait(_)));
        assert_eq!(engine.last_decision_reason.unwrap().code, "black_frame");
    }

    #[test]
    fn degraded_inference_allows_low_risk_popup_but_blocks_purchase_and_delete() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let ordinary_popup = Observation {
            yolo_timed_out: true,
            words: vec![
                crate::Word { text: "提示".into(), x: 0.48, y: 0.25, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "OK".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(),
                is_confirm: true,
                center_x: 0.50,
                center_y: 0.87,
                w: 0.12,
                h: 0.06,
                luma: 240,
                accent: 0.0,
            }],
            ..Default::default()
        };
        assert_eq!(engine.tick(&ordinary_popup), BotAction::Confirm.with_wait(700));
        engine.reset_session();

        let spend_popup = Observation {
            yolo_timed_out: true,
            words: vec![
                crate::Word { text: "使用物品".into(), x: 0.46, y: 0.30, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "消耗我的联赛积分".into(), x: 0.42, y: 0.45, w: 0.16, h: 0.04, score: 0.98 },
                crate::Word { text: "确定".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&spend_popup), BotAction::Wait(150));
        assert_eq!(engine.last_decision_reason.unwrap().code, "degraded_high_risk_guard");

        let delete_popup = Observation {
            slow_frame_degraded: true,
            words: vec![
                crate::Word { text: "确认删除该球员吗".into(), x: 0.45, y: 0.40, w: 0.20, h: 0.04, score: 0.98 },
                crate::Word { text: "确定".into(), x: 0.48, y: 0.85, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        assert_eq!(engine.tick(&delete_popup), BotAction::Wait(150));
        assert_eq!(engine.last_decision_reason.unwrap().code, "degraded_high_risk_guard");
    }

    #[test]
    fn release_replay_structural_non_reconnect_modal_never_traps_forever() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "OK".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;
        let mut trapped = 0usize;
        for _ in 0..12 {
            let act = engine.tick(&obs);
            if act == BotAction::Wait(VERIFIED_POPUP_RECHECK_MS) {
                trapped += 1;
            }
        }
        assert!(trapped <= 6, "structural fallback must release non-reconnect modal, trapped={trapped}");
    }

    #[test]
    fn fulltime_replay_footer_requires_fresh_safe_ocr() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "全场".into(), x: 0.45, y: 0.12, w: 0.10, h: 0.05, score: 0.98 },
                crate::Word { text: "比赛统计".into(), x: 0.42, y: 0.25, w: 0.16, h: 0.05, score: 0.98 },
                crate::Word { text: "下一步".into(), x: 0.84, y: 0.88, w: 0.10, h: 0.05, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.blue_advance_button = true;

        let stale = engine.tick_with_fragment_reread(&obs, false, &mut |_| None);
        assert!(!stale.is_confirm(), "stale OCR must not confirm FullTime replay footer: {stale:?}");
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));

        engine.collection_guard = true;
        let _guarded = engine.tick_with_fragment_reread(&obs, true, &mut |_| None);
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));

        engine.collection_guard = false;
        let mut sensitive = obs.clone();
        let mut sw = sensitive.words.clone();
        sw.push(crate::Word { text: "取消".into(), x: 0.45, y: 0.60, w: 0.10, h: 0.05, score: 0.98 });
        sensitive.replace_words(sw);
        let sens = engine.tick_with_fragment_reread(&sensitive, true, &mut |_| None);
        assert_ne!(engine.last_decision_reason.as_ref().map(|r| r.code), Some("post_match_replay_footer"));
        assert!(!sens.is_confirm(), "FullTime with cancel word must not confirm: {sens:?}");

        let mut loading = obs.clone();
        loading.probes.corner_loading_verified = true;
        let load_act = engine.tick_with_fragment_reread(&loading, true, &mut |_| None);
        assert!(!load_act.is_confirm(), "FullTime with verified loader must not confirm: {load_act:?}");

        // Clean FullTime replay footer still advances immediately on tick 1.
        assert!(engine.tick_with_fragment_reread(&obs, true, &mut |_| None).is_confirm());
    }

    #[test]
    fn release_replay_modal_escape_never_blind_confirms_on_pixel_frame() {
        struct RecordingPad {
            a_pressed: bool,
        }
        impl v2_input::PadSink for RecordingPad {
            fn publish(&mut self, state: &v2_input::PadState) {
                if (state.buttons & v2_input::buttons::A) != 0 {
                    self.a_pressed = true;
                }
            }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        struct OkSource;
        impl crate::engine::Capturer for OkSource {
            fn next_frame(&mut self, _: u32) -> std::io::Result<Option<v2_vision::Frame>> { Ok(None) }
            fn input_target_valid(&self) -> bool { true }
            fn backend_name(&self) -> &'static str { "test" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }

        let mut engine = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
        engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
        assert!(engine.set_active("intl"));

        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "取消".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;

        let mut pad = RecordingPad { a_pressed: false };
        let mut src = OkSource;
        for step in 0..55 {
            let act = engine.tick(&obs);
            assert!(!act.is_confirm(), "step {step} emitted confirm: {act:?}");
            assert!(!matches!(act.inner(), BotAction::DpadUp), "step {step} emitted DpadUp: {act:?}");
            if !matches!(act.inner(), BotAction::Nothing | BotAction::Wait(_) | BotAction::IdleTap) {
                let _ = engine.execute_on_observation(
                    act.inner().clone(),
                    &obs,
                    crate::engine::FrameEvidence::from_observation(&obs, true, true, false),
                    0,
                    &mut src,
                    &mut pad,
                );
            }
        }
        assert!(!pad.a_pressed, "modal escape must never press A on dummy pad");
    }

    #[test]
    fn release_replay_reconnect_structural_flicker_budget_stays_bounded() {
        let mut obs = Observation {
            words: vec![
                crate::Word { text: "异常".into(), x: 0.46, y: 0.40, w: 0.08, h: 0.04, score: 0.98 },
                crate::Word { text: "取消".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;
        let mut blank = Observation::default();
        blank.probes.has_pixels = true;
        blank.probes.dialog_panel_on_black = true;
        // A flicker frame with too many words drops structural matching for 1 tick.
        let mut ocr_flicker = obs.clone();
        let mut fw = ocr_flicker.words.clone();
        for i in 0..6 {
            fw.push(crate::Word { text: format!("字{i}"), x: 0.1, y: 0.1 + i as f32 * 0.05, w: 0.05, h: 0.03, score: 0.9 });
        }
        ocr_flicker.replace_words(fw);
        // Layout-only flicker drops dialog_panel_on_black for 1 tick.
        let mut panel_flicker = obs.clone();
        panel_flicker.probes.dialog_panel_on_black = false;
        // Combined flicker drops dialog_panel_on_black AND yields > 6 OCR words for 1 tick.
        let mut combined_flicker = ocr_flicker.clone();
        combined_flicker.probes.dialog_panel_on_black = false;

        for (mode, flicker) in [
            ("panel_only", &panel_flicker),
            ("ocr_only", &ocr_flicker),
            ("combined", &combined_flicker),
        ] {
            for period in [0usize, 8, 2] {
                let mut watch = crate::popup_brain::ReconnectWatch::new();
                let (mut act, mut pending) = (0usize, 0usize);
                for i in 0..48usize {
                    let is_flicker = period != 0 && (i + 1) % period == 0;
                    let frame = if is_flicker { flicker } else { &obs };
                    match watch.observe_with_probes(frame, &frame.probes).0 {
                        crate::popup_brain::ReconnectVerdict::Act => act += 1,
                        crate::popup_brain::ReconnectVerdict::Pending => pending += 1,
                        crate::popup_brain::ReconnectVerdict::None => {}
                    }
                }
                assert!(act <= 6, "mode={mode} period={period} exceeded structural Act cap: act={act}, pending={pending}");
                assert!(pending <= 6, "mode={mode} period={period} exceeded structural Pending cap: act={act}, pending={pending}");
                if mode == "combined" && period == 8 {
                    assert_eq!(act, 6, "mode=combined period=8 must stay at Act=6, got {act}");
                }
            }
        }
        // Exhaust budget, then confirm 1 or 2 combined non-modal frames do NOT reset it.
        let mut watch = crate::popup_brain::ReconnectWatch::new();
        for _ in 0..10 {
            let _ = watch.observe_with_probes(&obs, &obs.probes);
        }
        for _ in 0..2 {
            assert_eq!(
                watch.observe_with_probes(&combined_flicker, &combined_flicker.probes).0,
                crate::popup_brain::ReconnectVerdict::None
            );
        }
        assert_eq!(watch.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Pending);
        assert_eq!(watch.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::None);
        // Sustained clear departure (3 non-modal frames, plain OR combined) resets budget cleanly for a new modal.
        let mut clear = Observation::default();
        clear.probes.has_pixels = true;
        for departure in [&clear, &combined_flicker] {
            let mut w = crate::popup_brain::ReconnectWatch::new();
            for _ in 0..10 {
                let _ = w.observe_with_probes(&obs, &obs.probes);
            }
            for _ in 0..3 {
                assert_eq!(w.observe_with_probes(departure, &departure.probes).0, crate::popup_brain::ReconnectVerdict::None);
            }
            assert_eq!(w.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Pending);
            assert_eq!(w.observe_with_probes(&obs, &obs.probes).0, crate::popup_brain::ReconnectVerdict::Act);
        }
        // Positive reconnect text immediately passes even after structural budget is exhausted.
        let mut reconn = Observation {
            words: vec![
                crate::Word { text: "重新连接".into(), x: 0.42, y: 0.40, w: 0.16, h: 0.04, score: 0.98 },
                crate::Word { text: "重试".into(), x: 0.46, y: 0.72, w: 0.08, h: 0.04, score: 0.98 },
            ],
            ..Default::default()
        };
        reconn.probes.has_pixels = true;
        assert_eq!(
            watch.observe_with_probes(&reconn, &reconn.probes),
            (crate::popup_brain::ReconnectVerdict::Act, true)
        );
    }

    #[test]
    fn release_replay_fulltime_guards_all_three_modules_with_or_without_next_word() {
        use std::path::Path;
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

        let make_engine = |id: &str| {
            let mut engine = BotEngine::new(AppConfig::default());
            for scenario in crate::scenarios::all_scenarios() {
                engine.register(scenario);
            }
            assert!(engine.set_active(id), "failed to activate {id}");
            engine
        };

        let make_frame = |with_next: bool| {
            let mut words = vec![
                crate::Word { text: "全场".into(), x: 0.45, y: 0.12, w: 0.10, h: 0.05, score: 0.98 },
                crate::Word { text: "比赛统计".into(), x: 0.42, y: 0.25, w: 0.16, h: 0.05, score: 0.98 },
            ];
            if with_next {
                words.push(crate::Word { text: "下一步".into(), x: 0.84, y: 0.88, w: 0.10, h: 0.05, score: 0.98 });
            }
            let mut obs = Observation { words, ..Default::default() };
            obs.probes.has_pixels = true;
            obs.probes.blue_advance_button = true;
            obs
        };

        let with_variant = |base: &Observation, variant: &str| {
            let mut obs = base.clone();
            match variant {
                "clean" => {}
                "loading" => obs.probes.corner_loading_verified = true,
                word => {
                    let mut words = obs.words.clone();
                    words.push(crate::Word { text: word.into(), x: 0.45, y: 0.60, w: 0.10, h: 0.05, score: 0.98 });
                    obs.replace_words(words);
                }
            }
            obs
        };

        for with_next in [true, false] {
            let base = make_frame(with_next);
            for scenario_id in ["intl", "intlweekly", "intlladder"] {
                let clean = with_variant(&base, "clean");
                let mut e = make_engine(scenario_id);
                let act = e.tick_with_fragment_reread(&clean, true, &mut |_| None);
                assert!(
                    act.is_confirm(),
                    "{scenario_id} with_next={with_next} clean FullTime must confirm, got {act:?}"
                );
                for variant in ["loading", "取消", "消耗", "购买"] {
                    let obs = with_variant(&base, variant);
                    let mut e = make_engine(scenario_id);
                    let act = e.tick_with_fragment_reread(&obs, true, &mut |_| None);
                    assert_eq!(
                        act,
                        BotAction::Wait(350),
                        "{scenario_id} with_next={with_next} variant={variant} must wait, got {act:?}"
                    );
                }
            }

            // Generic MatchBrain FullTime fallback without scenario ownership.
            let mut mb = crate::match_brain::MatchBrain::new();
            let clean = with_variant(&base, "clean");
            assert!(
                mb.decide_classified(&clean, &clean.probes, PageKind::FullTime).is_confirm(),
                "MatchBrain with_next={with_next} clean FullTime must confirm"
            );
            for variant in ["loading", "取消", "消耗"] {
                let obs = with_variant(&base, variant);
                let mut mb = crate::match_brain::MatchBrain::new();
                let act = mb.decide_classified(&obs, &obs.probes, PageKind::FullTime);
                assert_eq!(
                    act,
                    BotAction::Wait(350),
                    "MatchBrain with_next={with_next} variant={variant} must wait, got {act:?}"
                );
            }
        }

        // Real public FullTime fixture across all three modules, unmodified and with "下一步" dropped.
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (bgra, w, h) = load_image_bgra(&repo.join("tests/EfootballBot.Tests/TestData/fulltime_user_1.png")).unwrap();
        let frame = Frame { bgra, w, h, stride: w * 4, dbg: "fulltime_user_1.png".into() };
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"),
            Ep::Cpu,
            VisionOptions { tier: OcrModelTier::Tiny, ..Default::default() },
        ).unwrap();
        let real_obs = BotEngine::new(AppConfig::default()).observe(&frame, &mut vision).unwrap();
        let mut dropped_obs = real_obs.clone();
        let kept: Vec<_> = real_obs
            .words
            .iter()
            .filter(|word| !word.text.contains("下一步"))
            .cloned()
            .collect();
        dropped_obs.replace_words(kept);

        for scenario_id in ["intl", "intlweekly", "intlladder"] {
            let mut e_real = make_engine(scenario_id);
            let act_real = e_real.tick_with_fragment_reread(&real_obs, true, &mut |_| None);
            assert!(
                act_real.is_confirm(),
                "{scenario_id} unmodified fulltime_user_1.png must confirm, got {act_real:?}"
            );

            let mut e_drop = make_engine(scenario_id);
            let act_drop = e_drop.tick_with_fragment_reread(&dropped_obs, true, &mut |_| None);
            assert!(
                act_drop.is_confirm(),
                "{scenario_id} fulltime_user_1.png without 下一步 must confirm, got {act_drop:?}"
            );

            for variant in ["loading", "取消", "消耗"] {
                let blocked = with_variant(&dropped_obs, variant);
                let mut e_block = make_engine(scenario_id);
                let act_block = e_block.tick_with_fragment_reread(&blocked, true, &mut |_| None);
                assert!(
                    !act_block.is_confirm(),
                    "{scenario_id} fulltime_user_1.png without 下一步 + {variant} must not confirm, got {act_block:?}"
                );
            }
        }
    }
