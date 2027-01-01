    use super::*;
    use super::notice::{verified_league_inbox_panel, verified_shared_inbox_receipt};
    use super::submenu::submenu_normal_anchor;
    use super::unknown::UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT;

    #[test]
    fn release_replay_reward_browse_respects_actions_and_stud() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        let sample = || {
            let mut o = Observation { words: [
                ("条件", 0.07, 0.25), ("奖励", 0.76, 0.06), ("小型奖励", 0.4, 0.25),
                ("主要奖励", 0.68, 0.25), ("详情", 0.41, 0.91), ("返回", 0.07, 0.91),
            ].into_iter().map(|(t, x, y)| crate::Word {
                text: t.into(), x, y, w: 0.04, h: 0.03, score: 0.98,
            }).collect(), ..Default::default() };
            o.probes.has_pixels = true;
            o.probes.back_only_footer = true;
            o
        };
        let now = Instant::now();
        let page = PageKind::HasConfirm;
        for id in ["intlstudbuy", "intlstudtrain"] {
            assert!(e.set_active(id));
            assert!(e.leave_wrong_submenu(&sample(), page, true, now).is_none());
        }
        assert!(e.set_active("intlweekly"));
        for t in ["下一步", "消耗", "收件箱", "对阵玩家"] {
            let mut o = sample();
            o.words[0].text.push_str(t);
            assert!(e.leave_wrong_submenu(&o, page, true, now).is_none());
        }
        let mut o = sample();
        o.probes.back_only_footer = false;
        assert!(e.leave_wrong_submenu(&o, page, true, now).is_none());
        let o = sample();
        assert!(e.leave_wrong_submenu(&o, PageKind::PurchaseDialog, true, now).is_none());
        assert!(matches!(e.leave_wrong_submenu(&o, page, false, now), Some(BotAction::Wait(_))));
        assert_eq!(e.leave_wrong_submenu(&o, page, true, now), Some(BotAction::Back.with_wait(450)));
        assert!(matches!(e.leave_wrong_submenu(&o, page, true, now), Some(BotAction::Wait(_))));
    }

    fn league_residual_frame(words: &[(&str, f32, f32)]) -> Observation {
        let mut obs = Observation { words: words.iter().map(|(text,x,y)| crate::Word {
            text: (*text).into(), x: *x, y: *y, w: 0.04, h: 0.03, score: 0.98,
        }).collect(), ..Default::default() };
        obs.probes.has_pixels = true;
        obs.probes.back_only_footer = true;
        obs
    }

    #[test]
    fn release_replay_league_unrelated_list_recovery_without_yolo() {
        let mut roster = league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9),
            ("返回", 0.08, 0.91),
        ]);
        let contracts = league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9),
            ("返回", 0.08, 0.91),
        ]);
        let reward = league_residual_frame(&[
            ("奖励", 0.08, 0.08), ("随机技巧代币", 0.2, 0.42), ("随机技巧代币", 0.2, 0.55),
            ("选择技巧代币", 0.2, 0.7), ("返回", 0.08, 0.91),
        ]);
        for yolo in [false, true] {
            if yolo {
                roster.detects.push(crate::Detect {
                    c: 2, s: 0.95, x: 0.42, y: 0.71, w: 0.08, h: 0.06,
                });
            }
            let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intl"));
            for obs in [&roster, &contracts, &reward] {
                assert!(e.tick(obs).is_back());
                assert!(matches!(e.tick(obs), BotAction::Wait(_)));
            }
            // Other modules keep the player selection page.
            for id in ["intlstudbuy", "intlstudtrain", "intlswaptest"] {
                assert!(e.set_active(id));
                assert!(e.leave_wrong_submenu(&roster, PageKind::Unknown, true, Instant::now()).is_none());
            }
        }
    }

    #[test]
    fn release_replay_league_residual_skill_chooser_never_moves_or_confirms() {
        let mut obs=league_residual_frame(&[
            ("技巧训练", 0.08, 0.10), ("选择要使用的物品", 0.39, 0.26),
            ("选择", 0.35, 0.55), ("随机", 0.61, 0.55), ("取消", 0.47, 0.71),
        ]);
        obs.probes.back_only_footer = false;
        obs.probes.dialog_panel_on_black = true;
        obs.detects.push(crate::Detect { c: 2, s: 0.97, x: 0.32, y: 0.38, w: 0.24, h: 0.24 });
        let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        // A distinct foreground modal may keep dimmed training words, but
        // its own confirm/transaction control must retain precedence.
        for label in ["OK", "确认", "购买"] {
            let mut nested = obs.clone();
            nested.words.push(crate::Word { text: label.into(), x: 0.47, y: 0.66, w: 0.05, h: 0.04, score: 0.98 });
            nested.popup_buttons.push(PopupButton { label: label.to_lowercase(), is_confirm: true,
                center_x: 0.49, center_y: 0.68, w: 0.05, h: 0.04, luma: 240, accent: 0.8 });
            assert!(e.leave_wrong_submenu(&nested, PageKind::HasConfirm, true, now).is_none());
        }
        assert!(e.tick(&obs).is_back());
        assert!(matches!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, false, now), Some(BotAction::Wait(_))));
        for seconds in [3, 6] {
            assert!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now + Duration::from_secs(seconds)).unwrap().is_back());
        }
        assert_eq!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now + Duration::from_secs(9)), Some(BotAction::Nothing));
        assert!(e.is_stopped());
        assert!(e.set_active("intlstudtrain"));
        assert!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now).is_none());
    }

    #[test]
    fn release_replay_ladder_off_route_list_and_chooser_recovery() {
        let roster = league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9), ("返回", 0.08, 0.91),
        ]);
        let contracts = league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9), ("返回", 0.08, 0.91),
        ]);
        let rewards = league_residual_frame(&[
            ("奖励", 0.08, 0.08), ("随机技巧代币", 0.2, 0.42), ("随机技巧代币", 0.2, 0.55),
            ("选择技巧代币", 0.2, 0.7), ("返回", 0.08, 0.91),
        ]);
        let mut chooser = league_residual_frame(&[
            ("技巧训练", 0.08, 0.10), ("选择要使用的物品", 0.39, 0.26),
            ("选择", 0.35, 0.55), ("随机", 0.61, 0.55), ("取消", 0.47, 0.71),
        ]);
        chooser.probes.back_only_footer = false;
        for yolo in [false, true] {
            let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlladder"));
            for original in [&roster, &contracts, &rewards, &chooser] {
                let mut frame = original.clone();
                if yolo { frame.detects.push(crate::Detect { c: 2, s: 0.97, x: 0.32, y: 0.38, w: 0.24, h: 0.24 }); }
                assert!(e.tick(&frame).is_back());
                assert!(matches!(e.tick(&frame), BotAction::Wait(_)));
            }
            let now=Instant::now();
            // Even overlapping list labels must never steal a positively
            // identified ladder category or division home.
            let mut category = roster.clone();
            let mut words = category.words.clone();
            words.push(crate::Word { text: "对阵AI类别".into(), x: 0.4, y: 0.20, w: 0.1, h: 0.04, score: 0.99 });
            category.replace_words(words);
            assert_eq!(crate::scenarios::ai_ladder::classify_ai_ladder(&category), crate::scenarios::ai_ladder::AlScreen::CategorySelect);
            assert!(e.leave_wrong_submenu(&category, PageKind::Unknown, true, now).is_none());
            let mut home = rewards.clone();
            let mut words = home.words.clone();
            words.extend([
                crate::Word { text: "前往比赛".into(), x: 0.1, y: 0.23, w: 0.1, h: 0.04, score: 0.99 },
                crate::Word { text: "组别分布".into(), x: 0.55, y: 0.6, w: 0.1, h: 0.04, score: 0.99 },
            ]);
            home.replace_words(words);
            assert_eq!(crate::scenarios::ai_ladder::classify_ai_ladder(&home), crate::scenarios::ai_ladder::AlScreen::DivisionHome);
            assert!(e.leave_wrong_submenu(&home, PageKind::Unknown, true, now).is_none());
            assert!(matches!(e.leave_wrong_submenu(&roster, PageKind::Unknown, false, now), Some(BotAction::Wait(_))));
            assert!(e.leave_wrong_submenu(&chooser, PageKind::InMatch, true, now).is_none());
            e.match_active = true;
            assert!(e.leave_wrong_submenu(&roster, PageKind::Unknown, true, now).is_none());
        }
    }

    fn p0_activity_inbox(background: &[(&str, f32, f32)]) -> Observation {
        let mut o = league_residual_frame(background);
        let mut words = o.words.clone();
        words.extend([
            crate::Word { text: "活动奖励".into(), x: 0.44, y: 0.20, w: 0.12, h: 0.052, score: 0.98 },
            crate::Word { text: "奖励已发送至收件箱。".into(), x: 0.43, y: 0.30, w: 0.14, h: 0.031, score: 0.98 },
            crate::Word { text: "OK".into(), x: 0.48, y: 0.91, w: 0.04, h: 0.03, score: 0.98 },
        ]);
        o.replace_words(words);
        o.probes.back_only_footer = false;
        o.popup_buttons = PopupBrain::find_buttons(&o);
        assert_eq!(o.popup_buttons.len(),1);
        o.popup_buttons[0].luma=255;
        o
    }

    #[test]
    fn release_replay_p0_activity_inbox_preempts_residual_background() {
        let weekly = p0_activity_inbox(&[("对阵AI", 0.1, 0.07), ("巡回活动", 0.1, 0.25)]);
        let league = p0_activity_inbox(&[("前往比赛", 0.12, 0.25), ("比赛记录", 0.12, 0.40), ("赛程表", 0.13, 0.60)]);
        for mode in ["intl", "intlweekly", "intlladder", "intlstudbuy", "intlstudtrain"] {
            for original in [&weekly, &league] {
                for yolo in [0,2,4] {
                    let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
                    for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
                    assert!(e.set_active(mode));
                    let mut obs=original.clone();
                    if yolo != 0 {
                        obs.detects.push(crate::Detect { c:yolo, s:0.95, x:0.12, y:0.25, w:0.12, h:0.08 });
                    }
                    let action=e.tick(&obs);
                    assert!(action.is_confirm(), "{mode} yolo={yolo} {:?}: {action:?}", crate::scenarios::weekly::classify_weekly(&obs));
                }
            }
        }
    }

    fn p0_wrong_roster() -> Observation {
        league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9),
            ("返回", 0.08, 0.91),
        ])
    }

    fn p0_league_home() -> Observation {
        let mut o=league_residual_frame(&[
            ("前往比赛",0.12,0.24),("比赛记录",0.12,0.40),("赛程表",0.18,0.55),("排名",0.60,0.54),
            ("返回",0.08,0.91),
        ]);
        o.probes.back_only_footer=false;
        o
    }

    #[test]
    fn release_replay_p0_submenu_success_starts_a_new_cycle() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        for cycle in 0..5 {
            let start=now+Duration::from_secs(120*cycle);
            assert_eq!(e.leave_wrong_submenu(&wrong, PageKind::Unknown,true,start),Some(BotAction::Back.with_wait(450)), "independent cycle {cycle}");
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(1)).is_none());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(2)).is_none());
        }
        assert!(!e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_alternating_unresolved_pages_are_bounded() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let roster=p0_wrong_roster();
        let contracts=league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9), ("返回", 0.08, 0.91),
        ]);
        for n in 0..7 {
            let obs=if n%2==0 { &roster } else { &contracts };
            let action=e.leave_wrong_submenu(obs,PageKind::Unknown,true,now+Duration::from_secs(3*n));
            if n<6 { assert!(action.is_some_and(|a|a.is_back())); }
            else { assert_eq!(action,Some(BotAction::Nothing)); }
        }
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_uncertain_departures_preserve_same_page_budget() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        let black = Observation {
            mostly_black: true,
            ..Default::default()
        };
        let unknown=league_residual_frame(&[("加载",0.40,0.40)]);
        let mut low=home.clone();
        let mut words=low.words.clone();
        for w in &mut words {w.score=0.40;}
        low.replace_words(words);
        for cycle in 0..3 {
            let start=now+Duration::from_secs(4*cycle);
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start).unwrap().is_back());
            // One good read cannot be joined to a later one across any
            // unverified intermediate frame.
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_millis(450)).is_none());
            for (i, (obs,page,fresh)) in [
                (&black,PageKind::Black,true), (&unknown,PageKind::Unknown,true),
                (&low,PageKind::LeaguePage,true), (&home,PageKind::LeaguePage,false),
            ].into_iter().enumerate() {
                assert!(e.leave_wrong_submenu(obs,page,fresh,start+Duration::from_millis(650+200*i as u64)).is_none());
            }
            assert!(matches!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start+Duration::from_secs(1)),Some(BotAction::Wait(_))));
        }
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(12)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_confirmed_ab_reentry_still_bounded() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        for cycle in 0..3 {
            let start=now+Duration::from_secs(4*cycle);
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start).unwrap().is_back());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(1)).is_none());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(2)).is_none());
            e.last_page=PageKind::LeaguePage;
            // Simulate the actual measured key-down hook; no real controller.
            e.note_submenu_navigation_press(&home,&BotAction::Confirm,start+Duration::from_secs(3));
        }
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(12)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_pause_preserves_budget_and_task_switch_resets() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        for i in 0..3 {
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(3*i)).unwrap().is_back());
        }
        e.set_paused(true);
        e.set_paused(false);
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(9)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
        assert!(e.set_active("intlladder"));
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(10)),Some(BotAction::Back.with_wait(450)));
        e.reset_session();
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(11)),Some(BotAction::Back.with_wait(450)));
    }

    #[test]
    fn release_replay_p0_activity_inbox_retains_cooldown_and_rejects_sensitive() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        let at=Instant::now();
        let receipt=p0_activity_inbox(&[("对阵AI",0.1,0.07),("巡回活动",0.1,0.25)]);
        for mode in ["intl","intlladder"] {
            assert!(e.set_active(mode));
            let frame=FramePage::for_scenario(&receipt,Some(mode));
            assert!(e.review_dialog(&frame,PageKind::Unknown,true,at).unwrap().is_confirm());
            assert!(!e.review_dialog(&frame,PageKind::Unknown,false,at+Duration::from_millis(220)).unwrap().is_confirm());
            assert!(!e.review_dialog(&frame,PageKind::Unknown,true,at+Duration::from_millis(440)).unwrap().is_confirm());
            let mut next=receipt.clone();
            let mut words=next.words.clone();
            words[2].text="比赛结算通知".into();
            words[3].text="奖励已领取".into();
            // New ordinary notification without the residual activity text.
            words.drain(0..2);
            next.replace_words(words);
            let next_frame=FramePage::for_scenario(&next,Some(mode));
            assert!(!e.review_dialog(&next_frame,PageKind::Unknown,true,at+Duration::from_millis(660)).unwrap().is_confirm());
            assert!(e.review_dialog(&next_frame,PageKind::Unknown,true,at+Duration::from_millis(880)).unwrap().is_confirm());
            for word in ["取消","购买","消耗GP","覆盖","删除","付款确认"] {
                let mut bad=receipt.clone();
                let mut words=bad.words.clone();
                words.push(crate::Word{text:word.into(),x:0.4,y:0.5,w:0.1,h:0.03,score:0.98});
                bad.replace_words(words);
                assert!(!verified_shared_inbox_receipt(&bad), "{word}");
            }
            let mut bad=receipt.clone();
            bad.probes.weekly_footer_unlabelled_button=true;
            assert!(!verified_shared_inbox_receipt(&bad));
        }
    }

    #[test]
    fn release_replay_p0_stud_idle_activity_points_and_inbox_hold_same_receipt() {
        let mut points = league_residual_frame(&[
            ("前往比赛",0.15,0.25),("胜场积分",0.76,0.25),("OK",0.48,0.71),
        ]);
        let mut words=points.words.clone();
        words.push(crate::Word{text:"获得的活动积分".into(),x:0.40,y:0.50,w:0.20,h:0.06,score:0.98});
        words.push(crate::Word{text:"2030".into(),x:0.36,y:0.25,w:0.27,h:0.20,score:0.98});
        points.replace_words(words);
        points.probes.back_only_footer=false;
        points.popup_buttons=PopupBrain::find_buttons(&points);
        assert_eq!(points.popup_buttons.len(),1);
        points.popup_buttons[0].luma=255;
        let inbox=p0_activity_inbox(&[("对阵AI",0.1,0.07),("巡回活动",0.1,0.25)]);
        for mode in ["intlstudbuy","intlstudtrain","intlweekly"] {
            for original in [&points,&inbox] {
                for model in [false,true] {
                    let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
                    for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
                    assert!(e.set_active(mode));
                    let mut frame=original.clone();
                    if model { frame.detects.push(crate::Detect{c:2,s:0.95,x:0.1,y:0.2,w:0.15,h:0.08}); }
                    assert!(e.tick(&frame).is_confirm(), "{mode} first receipt: {:?}", crate::scenarios::stud::classify_stud(&frame));
                    assert!(!e.tick(&frame).is_confirm(), "{mode} unchanged old frame");
                    frame.evidence_stale=true;
                    assert!(!e.tick(&frame).is_confirm(), "{mode} stale old frame");
                }
            }
        }
    }

    #[test]
    fn release_replay_p0_league_inbox_center_panel_receipt() {
        let mut obs=league_residual_frame(&[
            ("前往比赛",0.1,0.24),("赛程表",0.1,0.4),("最近5场比赛",0.81,0.2),
            ("我的联赛奖励",0.46,0.67),("OK",0.48,0.77),
        ]);
        obs.probes.back_only_footer=false;
        let mut words=obs.words.clone();
        words.push(crate::Word { text:"物品已送到收件箱".into(),x:0.39,y:0.52,w:0.22,h:0.055,score:0.98 });
        obs.replace_words(words);
        obs.popup_buttons=PopupBrain::find_buttons(&obs);
        assert_eq!(obs.popup_buttons.len(),1);
        obs.popup_buttons[0].luma=170;
        obs.popup_buttons[0].accent=0.9;
        assert!(verified_league_inbox_panel(&obs));
        for mode in ["intl","intlweekly","intlladder","intlstudbuy","intlstudtrain"] {
            let mut e=BotEngine::new(AppConfig{dry_run:true,..Default::default()});
            for scenario in crate::scenarios::all_scenarios() {e.register(scenario);}
            assert!(e.set_active(mode));
            assert!(e.tick(&obs).is_confirm(),"{mode}");
            assert!(!e.tick(&obs).is_confirm(),"{mode} old frame");
            let mut bad=obs.clone();
            let mut words=bad.words.clone();
            words.push(crate::Word{text:"购买".into(),x:0.45,y:0.66,w:0.08,h:0.035,score:0.98});
            bad.replace_words(words);
            assert!(!verified_league_inbox_panel(&bad));
        }
    }

    #[test]
    fn release_replay_p0_submenu_real_league_home_destination_both_ocr_tiers() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let path=root.join("tests/EfootballBot.Tests/TestData/user_focus_go.png");
        let (bgra,w,h)=load_image_bgra(&path).expect("load real league home");
        let frame=Frame{bgra,w,h,stride:w*4,dbg:"user_focus_go".into()};
        for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
            let mut e=BotEngine::new(AppConfig{ocr_tier:tier,dry_run:true,..Default::default()});
            for scenario in crate::scenarios::all_scenarios(){e.register(scenario);}
            assert!(e.set_active("intl"));
            let mut vision=Vision::from_models_dir(root.join("src/EfootballBot/models"),Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
            let mut obs=e.observe(&frame,&mut vision).unwrap();
            for classification in [PageKind::LeaguePage,PageKind::Unknown,PageKind::HasConfirm] {
                assert_eq!(submenu_normal_anchor("intl",&obs,classification),Some("我的联赛主页"),"{tier:?} {classification:?} words={:?} probes={:?} weekly={:?} ladder={:?} buttons={:?}",obs.words,obs.probes,crate::scenarios::weekly::classify_weekly(&obs),crate::scenarios::ai_ladder::classify_ai_ladder(&obs),obs.popup_buttons);
            }
            obs.detects.clear(); // coarse YOLO classification is not departure evidence.
            assert_eq!(submenu_normal_anchor("intl",&obs,PageKind::Unknown),Some("我的联赛主页"),"{tier:?} no YOLO");
            obs.evidence_stale=true;
            assert_eq!(submenu_normal_anchor("intl",&obs,PageKind::LeaguePage),None);
        }
    }

    #[test]
    fn release_replay_p0_inbox_dim_background_is_not_transaction_authority() {
        let mut receipt=p0_activity_inbox(&[
            ("前往比赛",0.12,0.24),("排名",0.36,0.21),("比赛记录",0.60,0.21),
            ("赛程表",0.13,0.38),("兑换积分",0.40,0.36),("赛事信息",0.12,0.76),
            ("最近5场比赛",0.81,0.2),("期间",0.82,0.5),("进度",0.8,0.55),
            ("建议",0.4,0.76),("挑战",0.66,0.34),("设置",0.30,0.93),("返回",0.10,0.93),
        ]);
        assert!(receipt.words.len()>12 && protected(&receipt));
        receipt.probes.activity_inbox_overlay=true;
        receipt.probes.activity_inbox_dim_points=true;
        assert!(verified_shared_inbox_receipt(&receipt));
        receipt.detects.extend([
            crate::Detect{c:1,s:0.97,x:0.08,y:0.08,w:0.14,h:0.13},
            crate::Detect{c:2,s:0.97,x:0.12,y:0.21,w:0.14,h:0.08},
            crate::Detect{c:crate::match_brain::CLASS_MAIN_MENU,s:0.97,x:0.32,y:0.63,w:0.25,h:0.2},
        ]);
        for mode in ["intl","intlweekly","intlladder"] {
            let mut e=BotEngine::new(AppConfig{dry_run:true,..Default::default()});
            for s in crate::scenarios::all_scenarios(){e.register(s);}
            assert!(e.set_active(mode));
            assert!(e.tick(&receipt).is_confirm(),"{mode}");
            let mut noisy=receipt.clone();
            let mut words=noisy.words.clone();
            words.push(crate::Word{text:"有未读赛事信息".into(),x:0.42,y:0.80,w:0.12,h:0.03,score:0.98});
            noisy.replace_words(words);
            assert!(!e.tick(&noisy).is_confirm(), "{mode} same foreground despite new background text");
            assert!(e.set_active(mode));
            noisy.probes.activity_inbox_overlay=false;
            noisy.probes.activity_inbox_dim_points=false;
            assert!(matches!(e.tick(&noisy),BotAction::Wait(_)), "{mode} uncertain foreground must not Back");
        }
        let mut unsafe_receipt=receipt.clone();
        let mut words=unsafe_receipt.words.clone();
        let word=words.iter_mut().find(|w|w.text=="兑换积分").unwrap();
        word.text="兑换积分后删除记录".into();
        unsafe_receipt.replace_words(words);
        assert!(!verified_shared_inbox_receipt(&unsafe_receipt));
        let mut unverified=receipt.clone();
        unverified.probes.activity_inbox_dim_points=false;
        assert!(!verified_shared_inbox_receipt(&unverified));
        let mut unlabelled=receipt.clone();
        unlabelled.probes.weekly_footer_unlabelled_button=true;
        assert!(!verified_shared_inbox_receipt(&unlabelled));
    }

    fn campaign_samples() -> (Observation, Observation) {
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.98,
        };
        let mut reward = Observation { words: vec![
            word("活动中心奖励", 0.40, 0.21, 0.20, 0.05),
            word("奖励已发送至收件箱。", 0.41, 0.32, 0.18, 0.025),
            word("OK", 0.48, 0.914, 0.04, 0.032),
        ], ..Default::default() };
        reward.probes.has_pixels = true;
        reward.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
            w: 0.04, h: 0.032, luma: 240, accent: 0.0,
        });
        let mut track = Observation { words: vec![
            word("奖励", 0.76, 0.06, 0.08, 0.03),
            word("下一步", 0.87, 0.91, 0.06, 0.035),
        ], ..Default::default() };
        track.probes.has_pixels = true;
        (reward, track)
    }

    #[test]
    fn release_replay_handoff_handles_late_league_notice_without_spending() {
        for (label, sensitive, confirm) in [
            ("挑战已完成", "", true), ("挑战失败", "", true), ("物品已送到收件箱", "", true),
            ("挑战失败", "付款", false), ("挑战失败", "取消", false),
            ("挑战已完成", "消耗", false), ("挑战已完成", "覆盖目前的物品", false),
            ("挑战已完成", "扣除", false), ("挑战已完成", "签约", false),
        ] {
            let mut cfg = AppConfig::default();
            cfg.my_league.stop_after_matches = 1;
            let mut e = BotEngine::new(cfg);
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intl"));
            e.enable_queue_return();
            e.note_match_done(false);
            let _ = e.poll_side_channels();
            assert!(e.queue_return.is_some());
            let mut o = league_residual_frame(&[(label,0.48,0.54), ("OK",0.48,0.75), (sensitive,0.4,0.65)]);
            if label == "挑战失败" {
                let mut words = o.words.clone(); words.push(crate::Word { text: "新的挑战出炉".into(), x: 0.43, y: 0.63, w: 0.14, h: 0.02, score: 0.98 }); o.replace_words(words);
            }
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            assert_eq!(o.popup_buttons.len(), if sensitive == "取消" { 2 } else { 1 });
            for button in &mut o.popup_buttons { button.luma = 170; button.accent = 0.9; }
            let now = Instant::now();
            let page = PageKind::LeaguePage;
            assert!(!e.review_queue_return(&o,page,false,now).is_confirm());
            o.yolo_timed_out = true;
            assert!(!e.review_queue_return(&o,page,true,now).is_confirm());
            o.yolo_timed_out = false;
            assert_eq!(e.review_queue_return(&o,page,true,now).is_confirm(),confirm,"{label} {sensitive}");
            assert!(!e.review_queue_return(&o,page,true,now).is_confirm());
        }
    }

    #[test]
    fn release_replay_queue_needs_the_same_destination_after_rebind() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.queue_return = Some(queue_return::QueueReturn::for_chain("intlweekly".into(), "intl".into()));
        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(["我的联赛", "活动", "返回"].into_iter().zip([(0.25,0.45),(0.55,0.45),(0.08,0.9)])
            .map(|(s,(x,y))| crate::Word { text:s.into(), x,y,w:0.12,h:0.04,score:0.99 }).collect());
        assert!(crate::hub_tiles::is_real_match_hub(&hub, true));
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        main.replace_words(vec![crate::Word { text:"主菜单".into(),x:0.08,y:0.1,w:0.1,h:0.04,score:0.99 }]);
        let at = Instant::now();
        for (i, obs, page) in [(0,&main,PageKind::MainMenu),(1,&hub,PageKind::MatchHub),(2,&hub,PageKind::MatchHub)] {
            if i == 2 { e.capture_rebound(); }
            assert!(matches!(e.review_queue_return(obs,page,true,at + Duration::from_millis(i*400)), BotAction::Wait(_)));
            assert_eq!(e.active_scenario_id(), Some("intlweekly"));
        }
        e.review_queue_return(&hub,PageKind::MatchHub,true,at + Duration::from_millis(1200));
        assert_eq!(e.active_scenario_id(), Some("intl"));
    }

    #[test]
    fn release_replay_queue_returns_only_on_fresh_safe_frames() {
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.enable_queue_return();
        e.session.stopped = true;
        let _ = e.poll_side_channels();
        assert!(e.session.stopped && e.queue_return.is_none());
        e.reset_session();
        e.enable_queue_return();
        e.note_match_done(false);
        assert!(e.task_completed());
        let _ = e.poll_side_channels();
        assert!(!e.session.stopped && e.queue_return.is_some());
        let at = Instant::now();
        let mut o = campaign_samples().0;
        o.words[0].text = "比赛结果通知".into();
        o.words.truncate(1);
        o.words.push(crate::Word { text:"OK".into(), x:0.48,y:0.914,w:0.04,h:0.032,score:0.99 });
        let run = |e: &mut BotEngine, o: &Observation, page, fresh, ms| {
            e.review_queue_return(o, page, fresh, at + Duration::from_millis(ms))
        };
        assert!(!run(&mut e,&o,PageKind::HasConfirm,false,0).is_confirm());
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,100).is_confirm());
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,200).is_confirm());
        o.words[0].text = "第二项奖励".into();
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,1200).is_confirm());
        o.replace_words(vec![crate::Word{text:"确认购买".into(),x:0.4,y:0.2,w:0.2,h:0.04,score:0.99},o.words[1].clone()]);
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,2400).is_confirm());
        o.popup_buttons.clear();
        o.replace_words(vec![crate::Word{text:"返回".into(),x:0.08,y:0.9,w:0.1,h:0.04,score:0.99}]);
        assert_eq!(run(&mut e,&o,PageKind::LeaguePage,true,2700),BotAction::Back);
        let (reward, track) = campaign_samples();
        assert!(run(&mut e,&reward,PageKind::HasConfirm,true,3900).is_confirm());
        assert!(run(&mut e,&track,PageKind::Unknown,true,5100).is_confirm());
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6300);
        assert!(!e.session.stopped);
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6700);
        assert!(e.session.stopped && e.last_page == PageKind::MainMenu);
        e.reset_session();
        assert!(e.queue_return.is_none() && !e.return_after_goal);
        e.queue_return = Some(queue_return::QueueReturn::default());
        let _ = run(&mut e,&o,PageKind::Unknown,false,15000);
        assert!(e.session.stopped && e.last_page == PageKind::Unknown);
        assert!(e.take_failure_dump_request());
        assert!(!e.take_failure_dump_request());
    }

    #[test]
    fn release_replay_queue_return_backs_out_of_weekly_events_list_with_continue_button() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.1, h: 0.04, score: 0.99,
        };
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.queue_return = Some(queue_return::QueueReturn::default());
        let at = Instant::now();

        // 1. Weekly EventsList with focused card's "继续" CTA (HasConfirm + popup_buttons len 1)
        let mut weekly = Observation::default();
        weekly.probes.has_pixels = true;
        weekly.replace_words(vec![
            word("对阵AI", 0.35, 0.06),
            word("巡回活动", 0.15, 0.24),
            word("继续", 0.14, 0.80),
            word("返回", 0.08, 0.90),
        ]);
        weekly.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "继续".into(),
            is_confirm: true,
            center_x: 0.19,
            center_y: 0.82,
            w: 0.1,
            h: 0.04,
            luma: 245,
            accent: 0.0,
        });
        assert_eq!(e.review_queue_return(&weekly, PageKind::HasConfirm, true, at), BotAction::Back);

        // 2. MyLeague LeaguePage with permanent "兑换积分" tile
        let mut league = Observation::default();
        league.probes.has_pixels = true;
        league.replace_words(vec![
            word("前往比赛", 0.12, 0.24),
            word("兑换积分", 0.40, 0.36),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(
            e.review_queue_return(&league, PageKind::LeaguePage, true, at + Duration::from_millis(1100)),
            BotAction::Back
        );

        // 3. Stud ContractHome with "合约" header
        let mut contract = Observation::default();
        contract.probes.has_pixels = true;
        contract.replace_words(vec![
            word("合约", 0.06, 0.05),
            word("特殊球员名单", 0.15, 0.45),
            word("普通球员", 0.65, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(
            e.review_queue_return(&contract, PageKind::Unknown, true, at + Duration::from_millis(2200)),
            BotAction::Back
        );

        // 4. Purchase modal with "确认购买" must NEVER press Back or Confirm
        let mut purchase = Observation::default();
        purchase.probes.has_pixels = true;
        purchase.replace_words(vec![
            word("确认购买", 0.40, 0.20),
            word("确认", 0.45, 0.60),
            word("返回", 0.08, 0.90),
        ]);
        purchase.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "确认".into(),
            is_confirm: true,
            center_x: 0.50,
            center_y: 0.62,
            w: 0.1,
            h: 0.04,
            luma: 245,
            accent: 0.0,
        });
        assert!(matches!(
            e.review_queue_return(&purchase, PageKind::HasConfirm, true, at + Duration::from_millis(3300)),
            BotAction::Wait(_)
        ));
    }

    #[test]
    fn seamless_chain_switches_directly_on_match_hub_without_main_menu() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.set_queue_chain(vec!["intl".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let out = e.poll_side_channels();
        assert!(!out.stop_requested && !e.session.stopped && e.queue_return.is_some());

        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("活动", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert!(crate::hub_tiles::is_real_match_hub(&hub, true));
        let at = Instant::now();
        // First clean MatchHub frame confirms presence without pressing Back.
        assert!(matches!(e.review_queue_return(&hub, PageKind::MatchHub, true, at), BotAction::Wait(_)));
        // Second clean MatchHub frame hot-switches directly to `intl`.
        let action = e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(400));
        assert!(matches!(action, BotAction::Wait(_)));
        assert_eq!(e.active_scenario_id(), Some("intl"));
        assert!(!e.session.stopped && !e.session.task_completed && e.queue_return.is_none());
        assert_eq!(e.task_counts(), (0, 0));
        let handoff = e.poll_side_channels();
        assert_eq!(handoff.queue_task_completed.as_deref(), Some("intlweekly"));
        assert_eq!(handoff.handoff_switched.as_deref(), Some("intl"));
    }

    #[test]
    fn seamless_chain_league_to_ladder_backs_only_to_match_hub() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.set_queue_chain(vec!["intlladder".into()]);
        e.note_match_done(false);
        assert!(e.task_completed());
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());

        let at = Instant::now();
        let mut league = Observation::default();
        league.probes.has_pixels = true;
        league.replace_words(vec![
            word("前往比赛", 0.12, 0.24),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&league, PageKind::LeaguePage, true, at), BotAction::Back);

        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("eFootball联赛", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert!(matches!(e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(1000)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(1400));
        assert_eq!(e.active_scenario_id(), Some("intlladder"));
        assert!(!e.session.stopped && !e.session.task_completed);
    }

    #[test]
    fn seamless_chain_match_to_stud_and_stud_to_match_uses_main_menu() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        // Match → Stud: must back out from MatchHub to MainMenu.
        assert!(e.set_active("intl"));
        e.set_queue_chain(vec!["intlstudtrain".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        let at = Instant::now();
        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("活动", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&hub, PageKind::MatchHub, true, at), BotAction::Back);
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        main.replace_words(vec![word("比赛", 0.15, 0.85), word("我的球队", 0.45, 0.85), word("合约", 0.65, 0.85)]);
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(1100)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(1500));
        assert_eq!(e.active_scenario_id(), Some("intlstudtrain"));
        let out = e.poll_side_channels();
        assert_eq!(out.queue_task_completed.as_deref(), Some("intl"));
        assert_eq!(out.handoff_switched.as_deref(), Some("intlstudtrain"));

        // Stud → Match: also enters queue_return and hands off on MainMenu.
        e.set_queue_chain(vec!["intlweekly".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());
        let mut my_team = Observation::default();
        my_team.probes.has_pixels = true;
        my_team.replace_words(vec![
            word("我的球队", 0.08, 0.06),
            word("比赛计划", 0.20, 0.45),
            word("球员", 0.45, 0.45),
            word("球衣", 0.70, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&my_team, PageKind::Unknown, true, at + Duration::from_millis(2600)), BotAction::Back);
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(3700)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(4100));
        assert_eq!(e.active_scenario_id(), Some("intlweekly"));
        let out = e.poll_side_channels();
        assert_eq!(out.queue_task_completed.as_deref(), Some("intlstudtrain"));
        assert_eq!(out.handoff_switched.as_deref(), Some("intlweekly"));
    }

    #[test]
    fn seamless_chain_timeout_falls_back_cleanly_preserving_task_completed() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.set_queue_chain(vec!["intl".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());
        let at = Instant::now();
        let o = Observation::default();
        // At 15s (above legacy 12s, below chain 35s) still waiting.
        assert!(matches!(e.review_queue_return(&o, PageKind::Unknown, false, at + Duration::from_secs(15)), BotAction::Wait(_)));
        assert!(!e.session.stopped && e.queue_return.is_some());
        // At 36s falls back cleanly with task_completed preserved and dump requested.
        let _ = e.review_queue_return(&o, PageKind::Unknown, false, at + Duration::from_secs(36));
        assert!(e.session.stopped && e.task_completed() && e.queue_return.is_none());
        assert_eq!(e.last_page_kind(), PageKind::Unknown);
        assert!(e.take_failure_dump_request());
    }

    #[test]
    fn release_replay_480_short_notice_chain_and_rejected_input() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let start = Instant::now();
        let sample = |body: &str| {
            let mut o = league_residual_frame(&[("通知",0.48,0.31), (body,0.48,0.54), ("OK",0.48,0.7)]);
            o.words[0].h = 0.05;
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 152;
            o.popup_buttons[0].accent = 0.80;
            o
        };
        let run = |e: &mut BotEngine, obs: &Observation, ms, fresh| {
            let f = FramePage::for_scenario(obs, Some("intl"));
            e.review_dialog(&f, PageKind::LeaguePage, fresh, start + Duration::from_millis(ms))
        };
        let old = sample("奖励数量：10");
        assert!(run(&mut e,&old,0,true).unwrap().is_confirm());
        e.dialog_review.reject_confirmation();
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 0);
        assert!(run(&mut e,&old,100,true).unwrap().is_confirm());
        let mut missing = old.clone();
        missing.replace_words(vec![old.words[2].clone()]);
        assert!(matches!(run(&mut e,&missing,150,true), Some(BotAction::Wait(_))));
        assert_eq!(e.dialog_review.current.as_ref().unwrap().confirms,1);
        let next = sample("奖励数量：20");
        for (ms, o, fresh) in [(210,&old,true),(310,&next,true),(400,&next,false),
                (520,&next,true),(650,&old,true),(710,&next,true)] {
            assert!(matches!(run(&mut e,o,ms,fresh), Some(BotAction::Wait(_))));
        }
        assert!(run(&mut e,&next,900,true).unwrap().is_confirm());
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
        for danger in ["使用物品", "覆盖", "取消", "花费", "抽取", "付款", "签下", "扣除", "购买"] {
            assert!(compact_heading(&sample(danger)).is_none());
        }
        let mut o = old.clone();
        o.probes.unlabelled_popup_button = true;
        assert!(compact_heading(&o).is_none());
        o.probes.unlabelled_popup_button = false;
        o.popup_buttons[0].accent = 0.;
        assert!(compact_heading(&o).is_none());
    }

    #[test]
    fn release_replay_480_unknown_footer_needs_fresh_safe_caption() {
        let now = Instant::now();
        for (caption, extra, blue, allowed) in [("Next","",true,true),("繼續","",true,true),
            ("Next","",false,false),("Next","Buy",true,false),("下一步","跳过",true,false),
            ("Continue","付款",true,false),("Skip","",true,false)] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlweekly"));
            let mut obs = league_residual_frame(&[(caption,0.87,0.91),(extra,0.39,0.5)]);
            obs.probes.back_only_footer = false;
            obs.probes.blue_advance_button = blue;
            assert!(!e.review_unknown_menu(&obs,false,now).is_some_and(|a| a.is_confirm()));
            assert_eq!(e.review_unknown_menu(&obs,true,now).is_some_and(|a| a.is_confirm()), allowed, "{caption}/{extra}");
            assert!(!e.review_unknown_menu(&obs,true,now + Duration::from_millis(100)).is_some_and(|a| a.is_confirm()));
        }
    }

    #[test]
    fn release_replay_late_dialog_over_foreign_menu_preempts_back() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.1, h: 0.04, score: 0.99,
        };
        for id in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { engine.register(s); }
            assert!(engine.set_active(id));
            let mut screen = Observation::default();
            screen.probes.has_pixels = true;
            screen.replace_words(vec![word("前往比赛", 0.08, 0.22), word("我的联赛", 0.08, 0.1)]);
            engine.tick(&screen);
            for (idx, (name, label)) in [("比赛结束通知", "OK"), ("任务完成通知", "确定"), ("奖励领取成功", "继续")].into_iter().enumerate() {
                screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word(name, 0.45, 0.34), word(label, 0.45, 0.65)]);
                screen.popup_buttons = PopupBrain::find_buttons(&screen);
                assert!(crate::scenarios::my_league::is_weekly_residual(&screen));
                let first = engine.tick(&screen);
                let action = if idx > 0 && matches!(first, BotAction::Wait(_)) { engine.tick(&screen) } else { first };
                assert!(action.is_confirm(), "{id} {name} {action:?}");
                assert!(!engine.tick(&screen).is_confirm());
            }
            screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word("下一步", 0.85, 0.91)]);
            screen.popup_buttons.clear();
            screen.probes.blue_advance_button = true;
            let action = engine.tick(&screen);
            assert!(action.is_confirm(), "{id} {action:?}");
            assert!(!engine.tick(&screen).is_confirm());
        }
    }

    #[test]
    fn release_replay_493_unknown_blocked_page_cannot_renew_or_recover() {
        for blocked in ["签下", "Skip", "跳过", "抽取", "扣除", "是否", "Cancel", "退出", "购买", "加载"] {
            let mut e = BotEngine::new(AppConfig::default());
            e.cfg.dry_run = false;
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlweekly"));
            let frame = |text| {
                let mut obs = league_residual_frame(&[("下一步", 0.86, 0.91), (text, 0.39, 0.50)]);
                obs.probes.blue_advance_button = true;
                obs.probes.back_only_footer = false;
                obs.probes.corner_loading_spinner = text == "加载";
                obs
            };
            let now = Instant::now();
            assert!(e.review_unknown_menu(&frame("比赛报告"), true, now).unwrap().is_confirm());
            let obs = frame(blocked);
            assert!(matches!(e.review_unknown_menu(&obs, true, now + Duration::from_secs(20)), Some(BotAction::Wait(_))));
            assert_eq!(e.dialog_review.unknown.as_ref().unwrap().page_transitions, 0, "{blocked}");
            assert!(!e.take_capture_reopen_request());
            assert_eq!(e.review_unknown_menu(&obs, true, now + Duration::from_secs(30)), Some(BotAction::Nothing));
            assert!(e.is_stopped() && !e.queue_navigation_stalled(), "{blocked}");
            e.mark_recoverable_navigation_stop(&obs);
            assert!(!e.queue_navigation_stalled(), "{blocked}");
        }
    }

    #[test]
    fn release_replay_unknown_footer_retries_then_relocates_and_stops() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        let (_, mut o) = campaign_samples();
        o.words.remove(0);
        o.probes.blue_advance_button = true;
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, secs| {
            e.review_unknown_menu(obs, true, start + Duration::from_secs(secs)).unwrap()
        };
        let first = run(&mut e, &o, 0);
        assert!(first.is_confirm());
        assert_eq!(first.wait_ms(), VERIFIED_POPUP_RECHECK_MS);
        assert_eq!(run(&mut e, &o, 1), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        assert!(run(&mut e, &o, 3).is_confirm());
        assert!(!run(&mut e, &o, 6).is_confirm());
        o.words.push(crate::Word { text: "返回".into(), x: 0.05, y: 0.93, w: 0.08, h: 0.03, score: 0.98 });
        assert!(run(&mut e, &o, 8).is_back());
        assert!(matches!(run(&mut e, &o, 12), BotAction::Wait(_)));
        assert!(matches!(run(&mut e, &o, 20), BotAction::Wait(_)));
        assert!(e.take_capture_reopen_request());
        assert!(matches!(run(&mut e, &o, 24), BotAction::Wait(_)));
        assert!(!e.take_capture_reopen_request());
        assert_eq!(run(&mut e, &o, 30), BotAction::Nothing);
        assert!(e.queue_navigation_stalled());
        assert!(e.is_stopped() && e.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_league_exp_footer_ignores_false_left_spinner_and_late_first_read() {
        let make_engine = |scenario: &str| {
            let mut e = BotEngine::new(AppConfig::default());
            e.cfg.dry_run = false;
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(scenario));
            e
        };
        // Reconstructed from the 4.9.9 feedback's verified 640x360 layout.
        // The left footer decoration was measured inside the spinner ROI.
        let mut exp = Observation::default();
        exp.probes.has_pixels = true;
        exp.probes.blue_advance_button = true;
        exp.probes.corner_loading_spinner = true;
        exp.replace_words(vec![
            crate::Word { text: "经验值".into(), x: 0.08, y: 0.09, w: 0.11, h: 0.05, score: 0.98 },
            crate::Word { text: "下一步".into(), x: 0.88, y: 0.92, w: 0.07, h: 0.03, score: 0.98 },
        ]);
        // Full dispatch: also reproduce entering directly on the results page,
        // not only the internal review function or an established match chain.
        let mut cold = make_engine("intl");
        let mut loading = exp.clone();
        loading.probes.corner_loading_verified = true;
        assert!(!make_engine("intl").tick(&loading).is_confirm());
        let cold_action = cold.tick(&exp);
        assert!(cold_action.is_confirm(), "cold experience results: {cold_action:?}");
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, fresh, secs| {
            e.review_unknown_menu(obs, fresh, start + Duration::from_secs(secs)).unwrap()
        };
        let mut e = make_engine("intl");
        assert!(run(&mut e, &exp, true, 0).is_confirm());
        assert!(!run(&mut e, &exp, true, 1).is_confirm());
        assert!(run(&mut e, &exp, true, 3).is_confirm());
        assert!(!run(&mut e, &exp, true, 8).is_confirm());
        assert_eq!(run(&mut e, &exp, true, 30), BotAction::Nothing);
        let mut e = make_engine("intl");
        assert!(!run(&mut e, &exp, false, 0).is_confirm());
        let mut stale = exp.clone();
        stale.evidence_stale = true;
        assert!(!run(&mut e, &stale, true, 8).is_confirm());
        assert!(run(&mut e, &exp, true, 9).is_confirm());
        assert!(!run(&mut e, &exp, true, 12).is_confirm());
        assert_eq!(run(&mut e, &exp, true, 30), BotAction::Nothing);
        for forbidden in ["购买", "使用物品", "取消", "付款确认", "返回"] {
            let mut e = make_engine("intl");
            let unsafe_obs = exp.with_additional_words([crate::Word { text: forbidden.into(), x: 0.05, y: 0.93, w: 0.10, h: 0.03, score: 0.98 }]);
            assert!(!run(&mut e, &unsafe_obs, true, 0).is_confirm(), "{forbidden}");
        }
        let mut e = make_engine("intl");
        let mut other = exp.clone();
        let mut words = other.words.clone();
        words[0].text = "比赛报告".into();
        other.replace_words(words);
        assert!(!run(&mut e, &other, true, 0).is_confirm());
        let mut e = make_engine("intlweekly");
        assert!(!run(&mut e, &exp, true, 0).is_confirm());
        let mut e = make_engine("intl");
        let mut modal = exp.clone();
        modal.probes.dialog_panel_on_black = true;
        assert!(!run(&mut e, &modal, true, 0).is_confirm());
    }

    #[test]
    fn release_replay_league_campaign_to_standings_preserves_bounded_footer() {
        // Reproduce a campaign -> standings transition on one engine. A cold
        // standings-only replay cannot reveal an outstanding campaign review.
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.98,
        };
        let mut table = Observation::default();
        table.probes.has_pixels = true;
        table.probes.blue_advance_button = true;
        table.probes.corner_loading_spinner = true;
        table.replace_words(vec![
            word("排名", 0.09, 0.18, 0.04, 0.04),
            word("球队", 0.32, 0.18, 0.04, 0.04),
            word("场数", 0.53, 0.18, 0.04, 0.04),
            word("胜", 0.59, 0.18, 0.02, 0.04),
            word("净胜球", 0.82, 0.18, 0.05, 0.04),
            word("积分", 0.88, 0.18, 0.04, 0.04),
            word("下一步", 0.88, 0.92, 0.07, 0.03),
        ]);
        assert!(crate::screen_predicates::verified_league_postmatch_next(&table));
        for initial_weak in [true, false] {
            let mut e = BotEngine::new(AppConfig { dry_run: false, ..Default::default() });
            for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
            assert!(e.set_active("intl"));
            let (reward, track) = campaign_samples();
            assert!(e.tick(&reward).is_confirm());
            assert!(e.tick(&track).is_confirm());
            assert_eq!(e.dialog_review.campaign_kind, Some(super::campaign::CampaignPage::Track));

            // A true loading ring and a stale frame never permit input or
            // prematurely clear the old campaign state.
            let mut strong = table.clone();
            strong.probes.corner_loading_verified = true;
            assert!(!e.tick(&strong).is_confirm());
            assert!(e.dialog_review.campaign_kind.is_some());
            let mut stale = table.clone();
            stale.evidence_stale = true;
            assert!(!e.tick(&stale).is_confirm());
            assert!(e.dialog_review.campaign_kind.is_some());

            let mut first = table.clone();
            first.probes.corner_loading_spinner = initial_weak;
            let action = e.tick(&first);
            assert!(action.is_confirm(), "new verified standings must advance despite prior campaign (weak={initial_weak}), got {action:?}, reason={:?}", e.decision_code());
            assert!(e.dialog_review.campaign_kind.is_none(), "positive standings must clear the old campaign");
            let start = e.dialog_review.unknown.as_ref().unwrap().since.unwrap();
            assert!(!e.tick(&table).is_confirm(), "same page respects cooldown");
            assert!(e.review_campaign(&table, PageKind::HasConfirm, true, start + Duration::from_secs(3)).is_none());
            assert!(e.review_unknown_menu(&table, true, start + Duration::from_secs(3)).unwrap().is_confirm());
            assert!(!e.review_unknown_menu(&table, true, start + Duration::from_secs(6)).unwrap().is_confirm());
            assert_eq!(e.review_unknown_menu(&table, true, start + Duration::from_secs(30)), Some(BotAction::Nothing));
            assert!(e.is_stopped() && e.take_failure_dump_request());
        }
    }

    #[test]
    fn release_replay_league_standings_footer_weak_hint_not_loading() {
        let make_engine = |mode: &str| {
            let mut e = BotEngine::new(AppConfig::default());
            e.cfg.dry_run = false;
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            e
        };
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.98,
        };
        // Synthetic header positions from the normal standings layout only;
        // private user's feedback screenshots and names stay out of the repo.
        let mut table = Observation::default();
        table.probes.has_pixels = true;
        table.probes.blue_advance_button = true;
        table.probes.corner_loading_spinner = true;
        table.replace_words(vec![
            word("排名", 0.09, 0.18, 0.04, 0.04),
            word("球队", 0.32, 0.18, 0.04, 0.04),
            word("场数", 0.53, 0.18, 0.04, 0.04),
            word("胜", 0.59, 0.18, 0.02, 0.04),
            word("净胜球", 0.82, 0.18, 0.05, 0.04),
            word("积分", 0.88, 0.18, 0.04, 0.04),
            word("下一步", 0.88, 0.92, 0.07, 0.03),
        ]);
        // Actual engine path, not only the predicate.
        let mut cold = make_engine("intl");
        let a = cold.tick(&table);
        assert!(a.is_confirm(), "verified standings should advance, got {a:?}");
        assert!(!cold.tick(&table).is_confirm(), "same frame respects cooldown");
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, fresh, secs| {
            e.review_unknown_menu(obs, fresh, start + Duration::from_secs(secs)).unwrap()
        };
        for omit in [0,1,2,3,4,5] {
            let mut e = make_engine("intl");
            let mut partial = table.clone();
            let mut words = partial.words.clone();
            words.remove(omit);
            partial.replace_words(words);
            assert!(run(&mut e,&partial,true,0).is_confirm(), "one header miss {omit}");
        }
        let mut e = make_engine("intl");
        assert!(!run(&mut e,&table,false,0).is_confirm());
        assert!(run(&mut e,&table,true,9).is_confirm(), "late first verified frame");
        assert!(!run(&mut e,&table,true,10).is_confirm());
        assert!(!run(&mut e,&table,true,12).is_confirm(), "late first press remains bounded");
        assert_eq!(run(&mut e,&table,true,30),BotAction::Nothing);
        for variant in 0..8 {
            let mut blocked=table.clone();
            match variant {
                0 => blocked.probes.corner_loading_verified=true,
                1 => blocked.evidence_stale=true,
                2 => blocked.probes.dialog_panel_on_black=true,
                3 => blocked.probes.blue_advance_button=false,
                4 => blocked.probes.back_only_footer=true,
                5 => { let mut words=blocked.words.clone(); words.retain(|w| !matches!(w.text.as_str(),"排名"|"球队")); blocked.replace_words(words); },
                6 => { let mut words=blocked.words.clone(); for w in &mut words { if matches!(w.text.as_str(),"积分"|"净胜球") { w.y=0.31; }} blocked.replace_words(words); },
                7 => blocked=blocked.with_additional_words([word("购买",0.42,0.58,0.12,0.05)]),
                _ => unreachable!(),
            }
            let mut e=make_engine("intl");
            assert!(!e.tick(&blocked).is_confirm(), "blocked variant {variant}");
        }
        // Resized feedback: weak but exact rank OCR, clear points header,
        // and three same-row numeric columns are independent corroboration.
        let mut low = table.clone();
        let mut words = low.words.clone();
        words.retain(|w| matches!(w.text.as_str(), "排名" | "积分" | "下一步"));
        words[0].score = 0.54;
        low.replace_words(words.clone());
        assert!(!make_engine("intl").tick(&low).is_confirm());
        for y in [0.28, 0.34, 0.40] {
            for x in [0.53,0.74,0.88] {
                words.push(word("6",x,y,0.01,0.02));
            }
        }
        low.replace_words(words);
        assert!(make_engine("intl").tick(&low).is_confirm());
        low.probes.corner_loading_verified=true;
        assert!(!make_engine("intl").tick(&low).is_confirm());
        // A partial footer ("一步") only advances with strong header and
        // numeric-row corroboration. A bare partial text must still wait.
        let mut partial=low.clone();
        partial.probes.corner_loading_verified=false;
        let mut words=partial.words.clone();
        for w in &mut words {
            if w.text=="排名" { w.score=0.81; }
            if w.text=="下一步" { w.text="一步".into();w.score=0.78; }
        }
        partial.replace_words(words.clone());
        assert!(make_engine("intl").tick(&partial).is_confirm());
        words.retain(|w| !w.text.bytes().all(|b| b.is_ascii_digit()));
        partial.replace_words(words);
        assert!(!make_engine("intl").tick(&partial).is_confirm());
        let mut e=make_engine("intlweekly");
        assert!(!run(&mut e,&table,true,0).is_confirm(), "other scenarios unchanged");
    }

    #[test]
    fn release_replay_league_matchday_and_overview_structural_routing() {
        let make_engine = || {
            let mut e=BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios(){e.register(s);}
            assert!(e.set_active("intl"));e
        };
        let word=|text:&str,x,y,w,h|crate::Word{text:text.into(),x,y,w,h,score:0.98};
        let mut result=Observation::default();
        result.probes.has_pixels=true;
        result.probes.blue_advance_button=true;
        result.probes.corner_loading_spinner=true;
        result.probes.pitch_like=true;
        result.replace_words(vec![
            word("比赛日24",0.46,0.17,0.08,0.04),
            word("Home Club",0.30,0.30,0.10,0.04),word("Away Club",0.61,0.30,0.10,0.04),
            word("North Club",0.30,0.36,0.10,0.04),word("South Club",0.61,0.36,0.10,0.04),
            word("East Club",0.30,0.42,0.10,0.04),word("West Club",0.61,0.42,0.10,0.04),
            word("下一步",0.88,0.92,0.07,0.03),
        ]);
        let mut e=make_engine();
        assert!(e.tick(&result).is_confirm());
        assert_eq!(e.last_page_label(),"确认/下一步页");
        assert!(!e.tick(&result).is_confirm());
        let mut strong=result.clone();strong.probes.corner_loading_verified=true;
        let mut e=make_engine();
        assert!(!e.tick(&strong).is_confirm());
        let mut incomplete=result.clone();
        let mut words=incomplete.words.clone();words.remove(0);incomplete.replace_words(words);
        assert!(!crate::screen_predicates::verified_league_postmatch_next(&incomplete));
        let mut modal=result.clone();modal.probes.dialog_panel_on_black=true;
        assert!(!crate::screen_predicates::verified_league_postmatch_next(&modal));
        let mut overview=Observation::default();
        overview.probes.has_pixels=true;overview.probes.back_only_footer=true;overview.probes.corner_loading_spinner=true;
        let mut words=vec![
            word("联赛排名",0.08,0.21,0.10,0.04),word("最佳射手",0.38,0.23,0.10,0.04),
            word("助攻王",0.68,0.23,0.10,0.04),word("返回",0.08,0.92,0.06,0.03),
        ];
        overview.replace_words(words.clone());
        assert!(!crate::screen_predicates::verified_league_overview_back(&overview));
        assert!(!make_engine().tick(&overview).is_confirm());
        for x in [0.15,0.45,0.75] {for y in [0.50,0.60]{words.push(word("Team name",x,y,0.1,0.04));}}
        overview.replace_words(words);
        let mut e=make_engine();assert!(e.tick(&overview).is_back());
        assert_eq!(e.last_page_label(),"联赛说明页");
        assert!(!e.tick(&overview).is_back());
        overview.probes.corner_loading_verified=true;
        let a=make_engine().tick(&overview);assert!(!a.is_back()&&!a.is_confirm());
    }

    #[test]
    fn unknown_footer_resets_budget_on_verified_next_page_after_confirm() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));

        let make_footer_obs = |words: &[(&str, f32, f32)]| -> Observation {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.blue_advance_button = true;
            for &(text, x, y) in words {
                o.words.push(crate::Word { text: text.into(), x, y, w: 0.12, h: 0.03, score: 0.98 });
            }
            o.words.push(crate::Word { text: "下一步".into(), x: 0.88, y: 0.92, w: 0.08, h: 0.03, score: 0.98 });
            o
        };

        let exp_anim = make_footer_obs(&[
            ("经验值", 0.12, 0.15),
            ("Giuliano Simeone", 0.20, 0.24),
            ("Erling Haaland", 0.65, 0.24),
        ]);
        let exp_done = make_footer_obs(&[
            ("经验值", 0.12, 0.15),
            ("Giuliano Simeone", 0.20, 0.24),
            ("Erling Haaland", 0.65, 0.24),
            ("加成", 0.20, 0.30),
        ]);
        let mut loading = Observation::default();
        loading.probes.has_pixels = true;
        let matchday = make_footer_obs(&[
            ("FPS 120 CPU 79 C", 0.40, 0.02),
            ("比赛日22", 0.48, 0.18),
            ("Albacete BN", 0.35, 0.26),
            ("Sabadell AB", 0.65, 0.26),
            ("Granada RB", 0.35, 0.36),
            ("Madrid Chamartin B", 0.65, 0.36),
        ]);

        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, secs| {
            e.review_unknown_menu(obs, true, start + Duration::from_secs(secs)).unwrap()
        };
        assert!(run(&mut e, &exp_anim, 0).is_confirm());
        // Same screen after animation completes (high word overlap): no reset, uses 2nd confirm.
        assert!(run(&mut e, &exp_done, 3).is_confirm());
        assert!(!run(&mut e, &exp_done, 6).is_confirm());
        // Empty transition frame does not reset.
        assert!(!run(&mut e, &loading, 7).is_confirm());
        // New post-match results table screen: resets budget and immediately presses A.
        assert!(run(&mut e, &matchday, 8).is_confirm());
        assert_eq!(e.dialog_review.unknown.as_ref().unwrap().page_transitions, 1);
    }

    #[test]
    fn unknown_footer_caps_chained_page_transitions_and_still_stops() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));

        let page = |label_a: &str, label_b: &str| -> Observation {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.blue_advance_button = true;
            o.words.push(crate::Word { text: label_a.into(), x: 0.30, y: 0.30, w: 0.14, h: 0.03, score: 0.98 });
            o.words.push(crate::Word { text: label_b.into(), x: 0.60, y: 0.30, w: 0.14, h: 0.03, score: 0.98 });
            o.words.push(crate::Word { text: "下一步".into(), x: 0.88, y: 0.92, w: 0.08, h: 0.03, score: 0.98 });
            o
        };
        let a = page("AlphaPage", "ScoreBoardOne");
        let b = page("BetaPage", "RankingTableTwo");
        let start = Instant::now();
        let mut t = 0u64;
        for i in 0..=UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT {
            let cur = if i % 2 == 0 { &a } else { &b };
            let act = e.review_unknown_menu(cur, true, start + Duration::from_secs(t)).unwrap();
            assert!(act.is_confirm(), "expected confirm at transition {i}");
            t += 3;
        }
        assert_eq!(e.dialog_review.unknown.as_ref().unwrap().page_transitions, UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT);
        // After hitting transition cap, alternating pages must NOT reset budget anymore.
        let extra_cur = if (UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT + 1).is_multiple_of(2) { &a } else { &b };
        assert!(e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(t)).unwrap().is_confirm());
        assert!(!e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(t + 3)).unwrap().is_confirm());
        let stop_at = t + 30;
        assert_eq!(e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(stop_at)).unwrap(), BotAction::Nothing);
        assert!(e.is_stopped() && e.session.failure_dump_requested);
    }

    #[test]
    fn shared_campaign_has_a_fresh_three_press_budget_per_verified_page() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs, page, fresh, ms| {
                e.review_campaign(obs, page, fresh, now + Duration::from_millis(ms))
            };
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 0).unwrap().is_confirm());
            assert!(!run(&mut e, &reward, PageKind::HasConfirm, true, 1999).unwrap().is_confirm());
            let mut ambiguous = reward.clone();
            ambiguous.probes.unlabelled_popup_button = true;
            assert!(!run(&mut e, &ambiguous, PageKind::HasConfirm, true, 2000).unwrap().is_confirm());
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 2100).unwrap().is_confirm());
            assert!(!run(&mut e, &track, PageKind::CampaignGridPage, false, 2300).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign_gate.attempts(), 2);
            assert!(run(&mut e, &track, PageKind::CampaignGridPage, true, 2400).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign_gate.attempts(), 1);
            assert!(run(&mut e, &track, PageKind::HasConfirm, true, 4400).unwrap().is_confirm());
            assert!(run(&mut e, &track, PageKind::Unknown, true, 6400).unwrap().is_confirm());
            assert_eq!(run(&mut e, &track, PageKind::HasConfirm, true, 8400), Some(BotAction::Nothing));
            assert!(e.is_stopped());
            assert!(e.take_failure_dump_request());
        }
    }

    #[test]
    fn shared_campaign_is_routed_through_engine_without_grabbing_other_pages() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            assert!(e.tick(&reward).is_confirm(), "{mode}");
            assert!(!e.tick(&reward).is_confirm(), "{mode}");
            assert!(e.tick(&track).is_confirm(), "{mode}");
            assert!(!e.tick(&track).is_confirm(), "{mode}");
            let mut results = track.clone();
            results.replace_words(track.words.iter().filter(|w| w.text == "下一步").cloned().collect());
            assert!(e.review_campaign(&results, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(e.review_campaign(&track, PageKind::DifficultyPage, true, Instant::now()).is_none());
            assert!(e.dialog_review.campaign_kind.is_none());
        }
    }

    #[test]
    fn release_replay_stud_league_challenge_receipts_are_navigation_only() {
        for id in ["intlstudbuy", "intlstudtrain", "intlstud"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(id));
            let mut o = league_residual_frame(&[
                ("挑战失败",0.48,0.54), ("新的挑战出炉",0.44,0.64), ("OK",0.48,0.75)
            ]);
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            assert_eq!(o.popup_buttons.len(),1);
            o.popup_buttons[0].luma=170;
            o.popup_buttons[0].accent=0.9;
            let safe = e.review_foreground_notice(&o, PageKind::LeaguePage, true);
            assert!(safe.is_some_and(|a| a.is_confirm()), "{id}");
            assert!(!e.review_foreground_notice(&o, PageKind::LeaguePage, true).unwrap().is_confirm());
            // A payment screen cannot be taken by the league receipt branch.
            assert!(e.review_foreground_notice(&o, PageKind::PaymentConfirmDialog, true).is_none());
        }
    }

    #[test]
    fn release_replay_stud_tasks_skip_shared_dialog_and_receipt_recovery() {
        for id in ["intlstudbuy", "intlstudtrain"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(id));
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.replace_words(vec![crate::Word {
                text: "实力评分保持不变".into(), x: 0.4, y: 0.44, w: 0.2, h: 0.03, score: 1.0,
            }]);
            o.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.75,
                w: 0.05, h: 0.03, luma: 141, accent: 0.94,
            });
            let frame = FramePage::for_scenario(&o, Some(id));
            assert!(e.review_foreground_notice(&o, PageKind::HasConfirm, true).is_none());
            assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(!e.popup.foreground_notice_pending() && !e.dialog_review.needs_read());
        }
    }

    #[test]
    fn release_replay_weekly_card_and_intro_keep_navigation_ownership() {
        use crate::probes::{WeeklyIntroFocus, WeeklyListFocus};
        use crate::scenarios::weekly::WkScreen;
        let word = |s: &str, x, y| crate::Word {
            text: s.into(), x, y, w: 0.05, h: 0.035, score: 0.99,
        };
        for focus in [WeeklyListFocus::AiCard, WeeklyListFocus::PlayersCard] {
            for count in [1, 3] {
                let mut obs = Observation::default();
                obs.probes.has_pixels = true;
                obs.probes.weekly_list_focus = focus;
                let mut words = vec![word("对阵AI", 0.37, 0.06), word("对阵玩家", 0.57, 0.06),
                    word("挑战活动", 0.42, 0.24), word("返回", 0.08, 0.92)];
                for x in [0.47, 0.17, 0.77].into_iter().take(count) {
                    words.push(word("继续", x, 0.78));
                }
                obs.replace_words(words);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                assert!(!obs.popup_buttons.is_empty());
                obs.popup_buttons[0].luma = 255;
                obs.popup_buttons[0].accent = 0.9;
                let mut e = BotEngine::new(AppConfig::default());
                for s in crate::scenarios::all_scenarios() { e.register(s); }
                assert!(e.set_active("intlweekly"));
                let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
                assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                if focus == WeeklyListFocus::PlayersCard { assert!(!e.tick(&obs).is_confirm()); }
                obs.replace_words(vec![word("进入", 0.23, 0.68), word("详情", 0.23, 0.80)]);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                obs.probes.weekly_list_focus = WeeklyListFocus::Unknown;
                for f in [WeeklyIntroFocus::Detail, WeeklyIntroFocus::Enter] {
                    obs.probes.weekly_intro_focus = f;
                    let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                    assert_eq!(frame.scenario.weekly_page(), WkScreen::EventIntro);
                    assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                }
            }
        }
    }

    #[test]
    fn weekly_card_continue_is_not_a_dialog_in_league_or_ai_ladder() {
        use crate::probes::WeeklyListFocus;
        use crate::scenarios::weekly::WkScreen;

        let mut list = Observation::default();
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true, true, true, false];
        let word = |label: &str, x, y| crate::Word {
            text: label.into(), x, y, w: 0.045, h: 0.029, score: 1.0,
        };
        list.replace_words(vec![
            word("对阵AI", 0.37, 0.06),
            word("对阵玩家", 0.57, 0.06),
            word("巡回活动", 0.46, 0.26),
            word("继续", 0.472, 0.781),
            word("返回", 0.10, 0.90),
        ]);
        list.popup_buttons.push(PopupButton {
            label: "继续".into(), is_confirm: true, center_x: 0.494, center_y: 0.796,
            w: 0.045, h: 0.029, luma: 41, accent: 0.02,
        });
        for mode in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active(mode));
            let frame = FramePage::for_scenario(&list, Some(mode));
            assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
            for page in [PageKind::Unknown, PageKind::HasConfirm] {
                assert!(engine.review_dialog(&frame, page, true, Instant::now()).is_none(), "{mode}");
            }
            assert!(!engine.tick(&list).is_confirm(), "{mode}");
        }
    }

    #[test]
    fn league_reward_receipt_preempts_weekly_residual_but_not_unsafe_choices() {
        for mode in ["intl", "intlweekly", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let word = |text: &str, x, y, w, h| crate::Word {
                text: text.into(), x, y, w, h, score: 0.97,
            };
            let mut obs = Observation { words: vec![
                word("我的联赛奖励", 0.41, 0.21, 0.17, 0.05),
                word("奖励已发送至收件箱。", 0.42, 0.32, 0.16, 0.025),
                word("巡回活动", 0.10, 0.45, 0.10, 0.03),
                word("OK", 0.48, 0.914, 0.04, 0.032),
            ], ..Default::default() };
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
                w: 0.04, h: 0.032, luma: 240, accent: 0.0,
            });
            assert!(crate::scenarios::my_league::is_weekly_residual(&obs));
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs: &Observation, fresh, ms| {
                e.review_dialog(&FramePage::for_scenario(obs, Some(mode)),
                    PageKind::HasConfirm, fresh, now + Duration::from_millis(ms))
            };
            let mut extra = obs.clone();
            extra.probes.weekly_footer_unlabelled_button = true;
            assert_eq!(run(&mut e, &extra, true, 0), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            extra = obs.clone();
            extra.popup_buttons[0].luma = 50;
            assert_eq!(run(&mut e, &extra, true, 30), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert_eq!(run(&mut e, &obs, false, 60), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert!(run(&mut e, &obs, true, 220).unwrap().is_confirm());
            assert!(!run(&mut e, &obs, true, 440).unwrap().is_confirm());
            let mut words = obs.words.clone();
            words[0].text = "其他奖励".into();
            obs.replace_words(words);
            if mode == "intl" { assert_eq!(run(&mut e, &obs, true, 660), None); }
        }
    }

    #[test]
    fn release_replay_493_late_body_and_stale_frames_keep_press_budget() {
        let mut engine = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { engine.register(s); }
        assert!(engine.set_active("intl"));
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, ms| {
            let f = FramePage::for_scenario(obs, Some("intl"));
            e.review_dialog(&f, PageKind::HasConfirm, true, start + Duration::from_millis(ms))
                .is_some_and(|a| a.is_confirm())
        };
        let mut panel = campaign_samples().0;
        let mut words = panel.words.clone();
        words[0].text = "活动通知".into();
        words[1].y = 0.57;
        words[1].text = "获得积分：100".into();
        panel.replace_words(vec![words[0].clone(), words[2].clone()]);
        assert!(run(&mut engine, &panel, 0));
        engine.dialog_review.commit_confirmation();
        engine.dialog_review.reject_confirmation();
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 1);
        let mut stale = panel.clone();
        stale.popup_buttons.clear();
        stale.evidence_stale = true;
        for ms in [50, 100] { assert!(!run(&mut engine, &stale, ms)); }
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 1);
        words[1].text = "积分：100".into();
        panel.replace_words(words.clone());
        assert!(!run(&mut engine, &panel, 220));
        assert!(!run(&mut engine, &panel, 440));
        words[1].text = "积分：200".into();
        panel.replace_words(words);
        assert!(!run(&mut engine, &panel, 660));
        assert!(run(&mut engine, &panel, 880));
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
    }

    #[test]
    fn release_replay_distinct_body_needs_two_reads_and_ignores_counters() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = campaign_samples().0;
        obs.words[0].text = "活动通知".into();
        obs.words[1].y = 0.57;
        for (ms, body, expected) in [(0,"完成挑战任务1",true),(220,"完成挑战任务2",false),
            (440,"完成挑战任务2",false),(660,"已领取活动奖励",false),(880,"已领取活动奖励",true)] {
            let mut words = obs.words.clone();
            words[1].text = body.into();
            obs.replace_words(words);
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.is_some_and(|a| a.is_confirm()), expected, "at {ms}");
        }
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
    }

    #[test]
    fn release_replay_late_title_does_not_reset_ok_cooldown() {
        let mut e = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (440, false), (2000, true), (8100, false)] {
            if ms == 220 { obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 }); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert!(e.queue_navigation_stalled());
    }

    #[test]
    fn release_replay_missing_heading_keeps_original_retry_budget() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (2000, true), (2220, false)] {
            if ms == 220 { obs.words.pop(); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
    }

    #[test]
    fn release_replay_two_untitled_receipts_require_distinct_verified_buttons() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut run = |y: f32, ms| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: y - 0.015, w: 0.06, h: 0.03, score: 0.95 });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: y,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(run(0.65, 0).is_confirm());
        assert!(!run(0.65, 220).is_confirm());
        assert!(!run(0.91, 440).is_confirm());
        assert!(run(0.91, 660).is_confirm());
        assert!(!run(0.91, 880).is_confirm());
        for i in 0..7 {
            let y = if i % 2 == 0 { 0.65 } else { 0.91 };
            assert!(!run(y, 1100 + i * 440).is_confirm());
            assert_eq!(run(y, 1320 + i * 440).is_confirm(), i < 6);
        }
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_ordinary_popup_survives_ocr_dropout_and_slow_black_transition() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.70 });
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let run = |engine: &mut BotEngine, o: &Observation, ms| {
            let frame = FramePage::for_scenario(o, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(!run(&mut engine, &obs, 0).is_confirm());
        assert!(run(&mut engine, &obs, 220).is_confirm());
        let mut missed = obs.clone();
        missed.popup_buttons.clear();
        assert!(!run(&mut engine, &missed, 440).is_confirm());
        assert!(!run(&mut engine, &obs, 660).is_confirm());
        engine.dialog_review.loading(now + Duration::from_secs(1));
        engine.dialog_review.loading(now + Duration::from_secs(6));
        assert!(!run(&mut engine, &obs, 13000).is_confirm());
        assert!(!engine.is_stopped());
        assert!(!run(&mut engine, &obs, 13220).is_confirm());
        assert!(run(&mut engine, &obs, 13440).is_confirm());
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
        assert_eq!(run(&mut engine, &obs, 20000), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_dialog_refresh_distinguishes_frozen_and_animated_frames() {
        for changed in [true, false] {
            let mut engine = BotEngine::new(AppConfig::default());
            engine.cfg.dry_run = false;
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active("intl"));
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let now = Instant::now();
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.last_ocr_frame = Some(1);
            assert!(engine.review_dialog(&frame, PageKind::HasConfirm, true, now).unwrap().is_confirm());
            if changed { engine.last_ocr_frame = Some(2); }
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(4));
            assert!(matches!(action, Some(BotAction::Wait(_))));
            assert_eq!(engine.take_capture_reopen_request(), !changed);
            if changed {
                for sec in [6, 7] {
                    engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(sec));
                    assert_eq!(engine.take_capture_reopen_request(), sec == 6);
                }
            }
            assert!(engine.wait_watch.force_read);
        }
    }

    #[test]
    fn release_replay_unread_sibling_on_first_frame_has_a_deadline() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.unlabelled_popup_button = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.8,
        });
        let now = Instant::now();
        let run = |e: &mut BotEngine, o: &Observation, ms, fresh| {
            e.review_dialog(&FramePage::for_scenario(o, Some("intl")), PageKind::HasConfirm,
                fresh, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(matches!(run(&mut engine, &obs, 0, false), BotAction::Wait(_)));
        assert!(engine.dialog_review.current.is_none());
        assert!(engine.dialog_review.decision_detail(&BotAction::Wait(220), &obs, true).contains("未识别选项"));
        assert!(matches!(run(&mut engine, &obs, 200, true), BotAction::Wait(_)));
        assert!(matches!(run(&mut engine, &obs, 4300, true), BotAction::Wait(_)));
        assert!(engine.take_capture_reopen_request());
        assert!(matches!(run(&mut engine, &obs, 6000, true), BotAction::Wait(_)));
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, &obs, 8300, true), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        let mut recovered = BotEngine::new(AppConfig::default());
        recovered.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        assert!(!run(&mut recovered, &obs, 0, true).is_confirm());
        obs.probes.unlabelled_popup_button = false;
        assert!(run(&mut recovered, &obs, 250, true).is_confirm());
    }

    #[test]
    fn ordinary_popup_reopens_once_then_stops_without_blind_input() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.cfg.dry_run = false;
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let frame = FramePage::for_scenario(&obs, Some("intl"));
        let run = |engine: &mut BotEngine, secs| {
            engine.review_dialog(&frame, PageKind::HasConfirm, secs == 0, now + Duration::from_secs(secs)).unwrap()
        };
        assert!(run(&mut engine, 0).is_confirm());
        assert!(!run(&mut engine, 4).is_confirm());
        assert!(engine.take_capture_reopen_request());
        assert!(!run(&mut engine, 6).is_confirm());
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, 8), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        assert!(!engine.queue_navigation_stalled());
    }

    #[test]
    fn unknown_menu_blocks_english_sensitive_phrases_for_all_scenarios() {
        for task in ["intl", "intlweekly", "intlladder", "intlstudtrain", "intlstudbuy"] {
            for phrase in ["Buy now", "Purchase now", "Pay 100 GP", "Cancel order", "Exit match"] {
                let mut engine = BotEngine::new(AppConfig::default());
                for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
                assert!(engine.set_active(task));
                let mut obs = Observation::default();
                obs.probes.has_pixels = true;
                obs.probes.blue_advance_button = true;
                obs.words.push(crate::Word {
                    text: "下一步".into(), x: 0.84, y: 0.90, w: 0.08, h: 0.04, score: 0.98,
                });
                obs.words.push(crate::Word {
                    text: phrase.into(), x: 0.35, y: 0.40, w: 0.30, h: 0.05, score: 0.98,
                });
                let action = engine.review_unknown_menu(&obs, true, Instant::now());
                assert!(
                    !action.as_ref().is_some_and(|a| a.is_confirm()),
                    "task {task} must NOT confirm on {phrase:?}, got {action:?}"
                );
            }
        }
    }

    #[test]
    fn release_replay_493_campaign_ignores_background_and_verifies_next_reward() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let run = |e: &mut BotEngine, ms, body: &str, fresh| {
            let mut obs = campaign_samples().0;
            let mut words = obs.words.clone();
            for (text, x, y) in [
                (format!("活动剩余 {ms}"), 0.16, 0.61),
                (format!("倒计时 {ms}"), 0.42, 0.68),
                (body.to_owned(), 0.43, 0.51),
            ] {
                words.push(crate::Word { text, x, y, w: 0.14, h: 0.04, score: 0.99 });
            }
            obs.replace_words(words);
            e.review_campaign(&obs, PageKind::HasConfirm, fresh, now + Duration::from_millis(ms))
                .is_some_and(|a| a.is_confirm())
        };
        assert!(run(&mut e, 0, "GP 5000", true));
        e.dialog_review.commit_confirmation();
        for (ms, text, fresh) in [(200, "5,000 GP", true), (400, "", true),
            (600, "GP 6000", true), (800, "GP 6000", false), (1000, "GP 6000", true)] {
            assert!(!run(&mut e, ms, text, fresh), "{ms}");
        }
        assert!(run(&mut e, 1200, "GP 6000", true));
        assert_eq!(e.dialog_review.campaign_gate.attempts(), 1);
        assert_eq!(e.dialog_review.campaign_evidence.presses, 2);
        e.dialog_review.reject_confirmation();
        e.dialog_review.reject_confirmation();
        assert_eq!(e.dialog_review.campaign_evidence.presses, 1);
        assert!(run(&mut e, 1400, "GP 6000", true));
    }

    #[test]
    fn release_replay_493_campaign_rejects_flicker_and_allows_last_transition() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let run = |e: &mut BotEngine, ms, n| {
            let mut obs = campaign_samples().0;
            let mut words = obs.words.clone();
            words.push(crate::Word {
                text: format!("EXP {n}"), x: 0.44, y: 0.53, w: 0.12, h: 0.04, score: 0.99,
            });
            obs.replace_words(words);
            e.review_campaign(&obs, PageKind::HasConfirm, true, now + Duration::from_millis(ms))
        };
        assert!(run(&mut e, 0, 100).is_some_and(|a| a.is_confirm()));
        e.dialog_review.commit_confirmation();
        for (ms, n) in [(200, 120), (400, 100), (600, 130), (800, 120)] {
            assert!(!run(&mut e, ms, n).is_some_and(|a| a.is_confirm()));
        }
        for n in 1..=7 {
            let ms = n * 3000;
            assert!(run(&mut e, ms, 100 + n).is_some_and(|a| a.is_confirm()));
            e.dialog_review.commit_confirmation();
        }
        assert_eq!(e.dialog_review.campaign_evidence.presses, 8);
        assert!(matches!(run(&mut e, 21200, 107), Some(BotAction::Wait(_))));
        assert!(!e.is_stopped());
        assert_eq!(run(&mut e, 24000, 107), Some(BotAction::Nothing));
        assert!(e.is_stopped());
        assert_eq!(e.dialog_review.campaign_gate.attempts(), 1);
    }

    #[test]
    fn campaign_distinct_rewards_reset_budget_and_rejected_confirm_rolls_back() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let t0 = Instant::now();
        let make_reward = |body: &str| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word {
                text: "活动中心奖励".into(), x: 0.40, y: 0.24, w: 0.20, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: "奖励已发送至收件箱".into(), x: 0.38, y: 0.35, w: 0.24, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: body.into(), x: 0.38, y: 0.50, w: 0.24, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: "OK".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.04, score: 0.98,
            });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.92,
                w: 0.06, h: 0.04, luma: 240, accent: 0.8,
            });
            obs
        };
        // Four consecutive distinct rewards must all confirm without exhausting the 3-attempt cap.
        for (i, body) in ["GP 5000", "GP 10000", "EXP 4000", "金币 50"].iter().enumerate() {
            let obs = make_reward(body);
            let now = t0 + Duration::from_secs(i as u64 * 3);
            let action = engine.review_campaign(&obs, PageKind::HasConfirm, true, now);
            assert!(
                action.as_ref().is_some_and(|a| a.is_confirm()),
                "distinct reward #{i} ({body}) should confirm, got {action:?}"
            );
            assert!(engine.dialog_review.has_pending_confirm());
            engine.dialog_review.commit_confirmation();
        }
        // Rejected confirm on the 4th reward must not consume retry budget.
        let obs4 = make_reward("金币 50");
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 1);
        let retry1 = engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(12));
        assert!(retry1.is_some_and(|a| a.is_confirm()));
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 2);
        engine.dialog_review.reject_confirmation();
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 1);
        // Same reward confirms twice more (attempts 2, 3), then exhausts on the 4th.
        assert!(engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(13)).is_some_and(|a| a.is_confirm()));
        assert!(engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(16)).is_some_and(|a| a.is_confirm()));
        assert_eq!(
            engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(19)),
            Some(BotAction::Nothing)
        );
        assert!(engine.is_stopped());
    }

    #[test]
    fn release_replay_494_fulltime_stats_to_ratings_clears_unknown_and_confirms() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() {
            e.register(s);
        }
        assert!(e.set_active("intl"));

        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.96,
        };
        // FullTime screen #1: match stats with bottom-right "下一步" button.
        let mut stats = Observation {
            words: vec![
                word("全场", 0.46, 0.23, 0.08, 0.03),
                word("下一步", 0.85, 0.90, 0.09, 0.04),
            ],
            ..Default::default()
        };
        stats.probes.has_pixels = true;
        stats.probes.blue_advance_button = true;

        let act1 = e.tick(&stats);
        assert!(act1.is_confirm(), "stats screen should confirm, got {act1:?}");
        assert!(e.dialog_review.unknown.is_some());

        // FullTime screen #2: player ratings with top-left "下一步" tile and NO bottom-right footer.
        let mut ratings = Observation {
            words: vec![
                word("全场", 0.56, 0.06, 0.06, 0.03),
                word("球员评价", 0.56, 0.25, 0.08, 0.03),
                word("下一步", 0.09, 0.28, 0.08, 0.04),
                word("建议", 0.10, 0.70, 0.06, 0.04),
            ],
            ..Default::default()
        };
        ratings.probes.has_pixels = true;
        ratings.probes.blue_advance_button = false;

        let act2 = e.tick(&ratings);
        assert!(e.dialog_review.unknown.is_none(), "ratings screen must clear unknown footer state");
        assert!(act2.is_confirm(), "ratings screen should confirm immediately via MatchBrain FullTime, got {act2:?}");
    }

    #[test]
    fn release_replay_495_footer_and_exchange_and_cancel_guards() {
        // 1. Bottom-right advance footer must not pollute PopupBrain::find_buttons.
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.96,
        };
        let mut footer_obs = Observation {
            words: vec![
                word("下一步", 0.81, 0.88, 0.08, 0.04),
                word("继续", 0.81, 0.86, 0.08, 0.04),
            ],
            ..Default::default()
        };
        footer_obs.probes.has_pixels = true;
        assert!(PopupBrain::find_buttons(&footer_obs).is_empty(), "bottom-right advance footer must be excluded from popup_buttons");

        // 2. "兑换积分" home tile is exempted by has_non_home_exchange (for arbitrate_notice_scoped),
        // while protected() intentionally keeps "兑换" guarded unless verified_shared_inbox_receipt clears it.
        let home_tile = Observation {
            words: vec![word("兑换积分", 0.40, 0.36, 0.12, 0.04)],
            ..Default::default()
        };
        assert!(!crate::screen_predicates::has_non_home_exchange(&home_tile));
        assert!(protected(&home_tile));
        let real_exchange = Observation {
            words: vec![word("积分兑换确认", 0.40, 0.36, 0.16, 0.04)],
            ..Default::default()
        };
        assert!(crate::screen_predicates::has_non_home_exchange(&real_exchange));
        assert!(protected(&real_exchange));

        // 3. Cancel-only pixel-verified HasConfirm must wait instead of blind Confirm.
        let mut cancel_only = Observation {
            words: vec![word("取消", 0.45, 0.65, 0.10, 0.04)],
            ..Default::default()
        };
        cancel_only.probes.has_pixels = true;
        cancel_only.popup_buttons.push(PopupButton {
            label: "取消".into(), is_confirm: false, center_x: 0.50, center_y: 0.67,
            w: 0.10, h: 0.04, luma: 220, accent: 0.4,
        });
        let mut brain = crate::match_brain::MatchBrain::new();
        for _ in 0..5 {
            let act = brain.decide(&cancel_only);
            assert!(!act.is_confirm(), "cancel-only dialog must never blindly confirm, got {act:?}");
        }

        // 4. Activity center reward with >12 background words clears campaign instead of stalling.
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.dialog_review.campaign_kind = Some(super::campaign::CampaignPage::Reward);
        let mut words = vec![
            word("活动中心奖励", 0.42, 0.25, 0.16, 0.04),
            word("奖励已发送至收件箱", 0.40, 0.36, 0.20, 0.04),
            word("OK", 0.48, 0.72, 0.04, 0.04),
        ];
        for i in 0..12 {
            words.push(word(&format!("背景词{i}"), 0.05, 0.05 + (i as f32) * 0.06, 0.06, 0.02));
        }
        let mut crowded = Observation { words, ..Default::default() };
        crowded.probes.has_pixels = true;
        crowded.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.74,
            w: 0.04, h: 0.04, luma: 240, accent: 0.5,
        });
        assert!(e.review_campaign(&crowded, PageKind::HasConfirm, true, Instant::now()).is_none());
        assert!(e.dialog_review.campaign_kind.is_none());
    }

    #[test]
    fn release_replay_campaign_weak_corner_alternation_does_not_block_verified_receipts() {
        for mode in ["intl", "intlladder"] {
            let (reward, track) = campaign_samples();
            for (sample,page) in [(reward,PageKind::HasConfirm),(track,PageKind::Unknown)] {
                for initial in [false,true] {
                    let mut e = BotEngine::new(AppConfig::default());
                    for s in crate::scenarios::all_scenarios() { e.register(s); }
                    assert!(e.set_active(mode));
                    let mut o = sample.clone();
                    let now = Instant::now();
                    o.probes.corner_loading_spinner = true;
                    o.probes.corner_loading_verified = true;
                    assert!(!e.review_campaign(&o,page,true,now).unwrap().is_confirm());
                    o.probes.corner_loading_verified = false;
                    o.probes.corner_loading_spinner = initial;
                    assert!(e.review_campaign(&o,page,true,now+Duration::from_millis(300)).unwrap().is_confirm());
                    for i in 1..=5 {
                        o.probes.corner_loading_spinner = i%2==0;
                        assert!(!e.review_campaign(&o,page,true,now+Duration::from_millis(300+i*100)).unwrap().is_confirm());
                    }
                    o.probes.corner_loading_spinner = true;
                    o.probes.corner_loading_verified = true;
                    assert!(!e.review_campaign(&o,page,true,now+Duration::from_secs(3)).unwrap().is_confirm());
                    o.probes.corner_loading_verified = false;
                    assert!(!e.review_campaign(&o,page,false,now+Duration::from_secs(4)).unwrap().is_confirm());
                    assert!(e.review_campaign(&o,PageKind::PaymentConfirmDialog,true,now+Duration::from_secs(5)).is_none());
                }
            }
        }
    }

    #[test]
    fn release_replay_six_layer_submenu_allows_one_retry_and_still_caps() {
        let mut e = BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let w = |text: &str, x: f32, y: f32| crate::Word {
            text: text.into(), x, y, w: 0.06, h: 0.035, score: 0.98,
        };
        let page = |words: Vec<crate::Word>| {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.replace_words(words);
            o
        };
        let skill_item = page(vec![
            w("技巧训练", 0.08, 0.09), w("选择要使用的物品", 0.48, 0.25),
            w("选择", 0.35, 0.54), w("随机", 0.62, 0.54), w("取消", 0.48, 0.72),
        ]);
        let skill_train = page(vec![w("技巧训练", 0.08, 0.09), w("附加技巧", 0.50, 0.19), w("技巧列表", 0.42, 0.92), w("关闭", 0.89, 0.06)]);
        let player_actions = page(vec![w("球员动作", 0.58, 0.12), w("技巧训练", 0.58, 0.36), w("取消", 0.58, 0.92)]);
        let player_detail = page(vec![w("能力点", 0.50, 0.25), w("返回", 0.08, 0.92), w("球员动作", 0.35, 0.92), w("切换显示", 0.62, 0.92)]);
        let squad_list = page(vec![w("储备球员", 0.14, 0.09), w("数量:10/900", 0.30, 0.09), w("返回", 0.08, 0.92)]);
        let my_team = page(vec![w("我的球队", 0.08, 0.09), w("比赛计划", 0.15, 0.70), w("返回", 0.08, 0.92)]);
        let now = Instant::now();
        // 6 distinct layers + 1 retried Back on SquadList = 7 Backs must succeed without stopping.
        for (i, frame) in [&skill_item, &skill_train, &player_actions, &player_detail, &squad_list, &squad_list, &my_team].into_iter().enumerate() {
            let act = e.leave_wrong_submenu(frame, PageKind::Unknown, true, now + Duration::from_secs(3 * i as u64));
            assert!(act.as_ref().is_some_and(|a| a.is_back()), "step {i}: {act:?}");
            assert!(!e.is_stopped(), "step {i} must not fuse");
        }
        // Exceeding SUBMENU_CHAIN_LIMIT (9) still fuses cleanly.
        for i in 7..9 {
            let frame = if i % 2 == 0 { &squad_list } else { &my_team };
            let act = e.leave_wrong_submenu(frame, PageKind::Unknown, true, now + Duration::from_secs(3 * i as u64));
            assert!(act.as_ref().is_some_and(|a| a.is_back()), "step {i}: {act:?}");
        }
        let stopped = e.leave_wrong_submenu(&skill_item, PageKind::Unknown, true, now + Duration::from_secs(27));
        assert_eq!(stopped, Some(BotAction::Nothing));
        assert!(e.is_stopped());
    }
