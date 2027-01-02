    #[test]
    fn v512_only_first_completion_of_each_slot_counts_as_progress() {
        let mut s = WeeklyScenario::new();
        s.slot_index = 1;
        assert_eq!(s.completed_menu_objectives(), 0);
        s.retire_completed_event();
        s.retire_completed_event();
        s.slot_index = 0;
        assert_eq!(s.completed_menu_objectives(), 1);
        s.retire_completed_event();
        assert_eq!(s.completed_menu_objectives(), 2);
    }

    #[test]
    fn release_replay_team_notice_single_ok_is_not_team_choice() {
        let notice = |title: &str, extra: &str| {
            let mut o = obs(vec![w(title, 0.45, 0.40), w("活动期间可更改选择的球队。", 0.42, 0.50),
                w("OK", 0.45, 0.60), w(extra, 0.46, 0.71)]);
            o.probes.has_pixels = true;
            o.popup_buttons.push(crate::popup_brain::PopupButton { label: "ok".into(),
                is_confirm: true, center_x: 0.5, center_y: 0.61, w: 0.05, h: 0.03, luma: 180, accent: 0.9 });
            o
        };
        let mut o = notice("选择活动球队", "随机");
        assert!(WeeklyScenario::ordinary_popup_choice(&o, true).0.is_confirm());
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::IntroPopups);
        let cfg = AppConfig::default();
        assert!(s.step(&o, &cfg).is_confirm());
        assert!(!s.step(&o, &cfg).is_confirm());
        let mut entering = WeeklyScenario::new();
        entering.set_phase(WkPhase::IntroPopups);
        let mut intro = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        intro.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert!(entering.step(&intro, &cfg).is_confirm());
        assert!(entering.intro_pending.is_some());
        let mut old = o.clone();
        old.evidence_stale = true;
        assert!(!entering.step(&old, &cfg).is_confirm());
        assert!(entering.intro_pending.is_some());
        assert!(entering.step(&o, &cfg).is_confirm());
        assert!(entering.intro_pending.is_none());
        assert!(!entering.step(&o, &cfg).is_confirm());
        for extra in ["取消", "消耗", "购买", "覆盖", "删除"] {
            let mut pending = WeeklyScenario::new();
            pending.intro_pending = Some((Instant::now(), false));
            let unsafe_frame = notice("选择活动球队", extra);
            assert_eq!(pending.verify_intro_entry(WkScreen::TeamConfirm, &unsafe_frame),
                Some(BotAction::Wait(250)));
        }
        o.evidence_stale = true;
        assert!(!WeeklyScenario::ordinary_popup_choice(&o, false).0.is_confirm());
        for extra in ["取消", "消耗", "购买", "覆盖", "删除"] {
            assert!(!WeeklyScenario::ordinary_popup_choice(&notice("选择活动球队", extra), false).0.is_confirm());
        }
        assert!(!WeeklyScenario::ordinary_popup_choice(&notice("要使用曼联吗？", ""), false).0.is_confirm());
    }

    use super::*;
    use crate::Word;

    #[test]
    fn launch_rechecks_focus_before_confirming_on_the_same_event_home() {
        let mut scenario = WeeklyScenario::new();
        let mut home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        home.probes.has_pixels = true;
        let cfg = AppConfig::default();
        scenario.set_phase(WkPhase::LaunchReady);
        scenario.launch_nudge = 1;
        assert_eq!(scenario.step(&home, &cfg), BotAction::DpadUp);
        assert!(scenario.wants_fresh_ocr());
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(350));
        assert_eq!(scenario.step(&home, &cfg), BotAction::DpadUp);
        home.probes.league_go_match_focused = true;
        assert_eq!(scenario.step(&home, &cfg), BotAction::Confirm);
    }

    #[test]
    fn foreign_skill_dialog_never_enters_the_team_confirmation_route() {
        let item = obs(vec![w("选择要使用的物品", 0.42, 0.32),
            w("选择", 0.40, 0.55), w("取消", 0.45, 0.66)]);
        assert!(!is_team_confirm_popup(&item));
        let mut scenario = WeeklyScenario::new();
        scenario.set_phase(WkPhase::IntroPopups);
        assert_eq!(scenario.step(&item, &AppConfig::default()), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_confirmation_ignores_same_and_unreadable_frames_then_proceeds_on_known_destination() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        scenario.set_phase(WkPhase::IntroPopups);
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Confirm);
        assert!(matches!(scenario.step(&modal, &cfg), BotAction::Wait(_)));
        assert!(matches!(scenario.step(&Observation::default(), &cfg), BotAction::Wait(_)));
        let mut next = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        next.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert_eq!(scenario.step(&next, &cfg), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.popup_submitted.is_none());
    }

    #[test]
    fn launch_ready_routes_verified_receipt_before_queued_navigation() {
        let cfg = AppConfig::default();
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
            w("返回", 0.09, 0.93),
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        receipt.popup_buttons[0].luma = 255;
        assert!(is_verified_activity_points_award(&receipt));

        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        s.seq.push(BotAction::DpadUp);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert!(s.seq.is_empty());
        assert!(s.popup_submitted.is_some_and(|popup| popup.id.activity_points_award));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        let mut stale = receipt.clone();
        stale.evidence_stale = true;
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
    }

    #[test]
    fn release_replay_delayed_and_consecutive_notices() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let home = obs(vec![w("前往比赛", 0.1, 0.23), w("总活动积分", 0.6, 0.54)]);
        s.step(&home, &cfg);
        s.step(&home, &cfg);
        let notice = |title: &str, label: &str| {
            let mut o = obs(vec![
                w("前往比赛", 0.1, 0.23), w("总活动积分", 0.6, 0.54),
                Word { w: 0.24, h: 0.06, ..w(title, 0.38, 0.32) },
                w(label, 0.46, 0.64),
            ]);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o
        };
        let first = notice("本周比赛说明", "OK");
        assert!(s.step(&first, &cfg).is_confirm());
        for (title, label) in [("任务完成通知", "确定"), ("新奖励到账", "继续"), ("奖励领取成功", "确认")] {
            let o = notice(title, label);
            assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
            assert!(s.step(&o, &cfg).is_confirm(), "{title}");
            assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
        }
        let danger = notice("确认购买物品", "确认");
        for _ in 0..4 { assert!(!s.step(&danger, &cfg).is_confirm()); }
        assert!(!s.should_stop());
    }

    #[test]
    fn release_replay_weekly_delayed_setup_over_contract_reward() {
        for reward in ["球品合约×]", "球员合约 ×1"] {
            let make = |extra: Vec<Word>| {
                let mut words = vec![
                    w("赛事等级奖励", 0.53, 0.20), w("前往比赛", 0.1, 0.23),
                    Word { w: 0.23, ..w("设置专用比赛计划", 0.38, 0.36) },
                    Word { w: 0.03, ..w("OK", 0.48, 0.58) },
                    w(reward, 0.78, 0.65), w("返回", 0.08, 0.94),
                ];
                words.extend(extra);
                let mut modal = obs(words);
                modal.probes.has_pixels = true;
                modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
                modal.popup_buttons[0].luma = 145;
                modal.popup_buttons[0].accent = 0.78;
                modal
            };
            let modal = make(vec![]);
            let mut scenario = WeeklyScenario::new();
            scenario.set_phase(WkPhase::AtHome);
            assert_eq!(scenario.step(&modal, &AppConfig::default()), BotAction::Confirm);
            for text in ["购买", "签订合约", "消耗", "取消"] {
                assert!(!verified_home_notice(&make(vec![w(text, 0.45, 0.46)])));
            }
            for tab in ["对阵AI", "对阵玩家"] {
                assert!(!home_notice(&make(vec![w(tab, 0.15, 0.06)])));
            }
        }
    }

    #[test]
    fn release_replay_weekly_home_ok_preempts_background_back() {
        let cfg = AppConfig::default();
        let mut modal = obs(vec![
            w("赛事等级奖励", 0.52, 0.2), w("前往比赛", 0.1, 0.23),
            Word { w: 0.22, h: 0.05, ..w("设置专用比赛计划", 0.39, 0.38) },
            Word { w: 0.03, ..w("OK", 0.48, 0.58) }, w("返回", 0.08, 0.94),
        ]);
        modal.probes.has_pixels = true;
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        modal.popup_buttons[0].luma = 141;
        modal.popup_buttons[0].accent = 0.89;
        for phase in [WkPhase::AtHome, WkPhase::LaunchReady, WkPhase::Settings] {
            let mut s = WeeklyScenario::new();
            s.set_phase(phase);
            let mut ambiguous = modal.clone();
            ambiguous.probes.unlabelled_popup_button = true;
            assert!(matches!(s.step(&ambiguous, &cfg), BotAction::Wait(_)));
            assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
            assert!(s.wants_fresh_ocr());
            for _ in 0..24 { assert_eq!(s.step(&modal, &cfg), BotAction::Wait(220)); }
            for i in 0..3 {
                let p = s.popup_submitted.as_mut().unwrap();
                p.receipt_last_a_at = Some(Instant::now() - Duration::from_secs(3));
                assert_eq!(s.step(&ambiguous, &cfg), BotAction::Wait(220));
                assert_eq!(s.step(&modal, &cfg), if i < 2 { BotAction::Confirm } else { BotAction::Wait(220) });
            }
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(9);
            assert_eq!(s.step(&modal, &cfg), BotAction::Nothing);
            assert!(s.should_stop());
        }
    }

    #[test]
    fn at_home_routes_verified_receipt_after_a_brief_glimpse_of_home() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(600));
        assert_eq!(s.phase, WkPhase::AtHome);
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        receipt.popup_buttons[0].luma = 255;
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
    }

    #[test]
    fn unknown_after_popup_only_tries_one_stable_safe_hint() {
        let cfg = AppConfig::default();
        for label in ["OK", "确认", "确定", "返回", "下一步"] {
            let mut s = WeeklyScenario::new();
            let old = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
            assert_eq!(s.step(&old, &cfg), BotAction::Confirm);
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(3);
            let (x, y) = match label {
                "返回" => (0.05, 0.91),
                "下一步" => (0.83, 0.91),
                _ => (0.45, 0.67),
            };
            let mut page = obs(vec![w("赛后信息通知", 0.42, 0.32), w(label, x, y)]);
            page.probes.has_pixels = true;
            page.probes.blue_advance_button = label == "下一步";
            if y < 0.8 {
                page.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&page);
                page.popup_buttons[0].luma = 255;
            }
            let mut danger = obs(page.words.clone());
            danger.words.push(w("购买", 0.4, 0.4));
            danger.probes = page.probes;
            danger.popup_buttons = page.popup_buttons.clone();
            assert!(WeeklyScenario::unknown_exit(&danger, s.popup_submitted.unwrap()).is_none());
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(220), "{label}");
            s.popup_submitted.as_mut().unwrap().escape_candidate.as_mut().expect(label).2 -= Duration::from_secs(1);
            let action = if label == "返回" { BotAction::Back } else { BotAction::Confirm };
            assert_eq!(s.step(&page, &cfg), action.with_wait(650), "{label}");
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(220));
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(6);
            assert_eq!(s.step(&page, &cfg), BotAction::Nothing);
            assert!(s.should_stop());
        }
    }

    #[test]
    fn reward_track_uses_opposite_corners_without_reading_cards() {
        for label in ["下一步", "下一步 A", "下一步a"] {
            let mut o = obs(vec![w("奖励", 0.76, 0.06), w(label, 0.85, 0.91)]);
            o.probes.has_pixels = true;
            assert_eq!(classify_weekly(&o), WkScreen::RewardTrack);
            let mut s = WeeklyScenario::new();
            assert_eq!(s.step(&o, &AppConfig::default()), BotAction::Confirm);
        }
        for case in 0..7 {
            let mut o = obs(vec![w("奖励", 0.76, 0.06), w("下一步", 0.85, 0.91)]);
            o.probes.has_pixels = true;
            match case {
                0 => o.words[0].y = 0.55,
                1 => o.words[1].x = 0.45,
                2 => o.words[0].text = "奖励详情".into(),
                3 => o.words.push(w("付款确认", 0.43, 0.33)),
                4 => o.evidence_stale = true,
                5 => o.words.push(w("当前位置", 0.30, 0.93)),
                _ => o.probes.dialog_panel_on_black = true,
            }
            assert!(!is_reward_track(&o), "case {case}");
        }
    }

    #[test]
    fn reward_track_accepts_changed_campaign_and_card_labels_only_with_progress() {
        let mut o = obs(vec![
            w("新赛季特别活动", 0.08, 0.07),
            w("距离下一档奖励还差5", 0.40, 0.23),
            w("主要奖励剩余23", 0.69, 0.23),
            w("球员训练券", 0.40, 0.65),
            w("详情", 0.38, 0.92),
            w("下一步", 0.86, 0.92),
        ]);
        o.probes.has_pixels = true;
        assert_eq!(classify_weekly(&o), WkScreen::RewardTrack);
        let mut same_column = obs(o.words.clone());
        same_column.probes.has_pixels = true;
        same_column.words[2].x = 0.42;
        assert!(!is_reward_track(&same_column));
        let mut cards_only = obs(o.words.clone());
        cards_only.probes.has_pixels = true;
        cards_only.words[1].y = 0.60;
        cards_only.words[2].y = 0.60;
        assert!(!is_reward_track(&cards_only));
    }

    #[test]
    fn reward_track_completes_popup_only_with_fresh_unambiguous_next() {
        let cfg = AppConfig::default();
        let track = || {
            let mut o = obs(vec![
                w("进行一场比赛即可前进1格子", 0.08, 0.30),
                w("距离下一个主要奖励的格子数:55", 0.65, 0.26),
                w("机会交易", 0.41, 0.32),
                w("详情", 0.38, 0.92),
                w("下一步", 0.86, 0.92),
            ]);
            o.probes.has_pixels = true;
            o
        };
        let mut s = WeeklyScenario::new();
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        for case in 0..7 {
            let mut bad = track();
            match case {
                0 => bad.evidence_stale = true,
                1 => bad.mostly_black = true,
                2 => bad.words.push(w("取消", 0.40, 0.58)),
                3 => bad.words.push(w("消耗", 0.40, 0.58)),
                4 => bad.words[4].x = 0.45,
                5 => bad.probes.unlabelled_popup_button = true,
                _ => bad.words.push(w("购买", 0.45, 0.5)),
            }
            assert!(!is_reward_track(&bad));
            assert!(!s.ui_transition_reached(&bad));
        }
        let o = track();
        assert!(s.ui_transition_reached(&o));
        assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        assert!(s.pending_ui_transition().is_none());
        for _ in 0..2 {
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(220));
            s.track_confirm.rewind_last_press(Duration::from_secs(2));
            assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        }
        s.track_confirm.rewind_last_press(Duration::from_secs(2));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn release_replay_activity_inbox_ignores_hud_but_keeps_safety_guards() {
        let cfg = AppConfig::default();
        let receipt = |noise: &str, extra: &str| {
            let mut lines = vec![
                w(noise, 0.1, 0.06),
                Word { w: 0.12, h: 0.052, ..w("活动奖励", 0.44, 0.20) },
                Word { w: 0.14, ..w("奖励已发送至收件箱。", 0.43, 0.30) },
                w("30,000", 0.37, 0.58), w("OK", 0.45, 0.91),
            ];
            if !extra.is_empty() { lines.push(w(extra, 0.45, 0.50)); }
            let mut o = obs(lines);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            o
        };
        let mut s = WeeklyScenario::new();
        assert!(s.step(&receipt("Furopcan Clubs", ""), &cfg).is_confirm());
        assert!(!s.step(&receipt("European Clubs", ""), &cfg).is_confirm());
        for extra in ["取消", "消耗GP", "支付金币", "覆盖"] {
            assert!(!WeeklyScenario::new().step(&receipt("FPS", extra), &cfg).is_confirm(), "{extra}");
        }
        let mut stale = receipt("GPU", "");
        stale.evidence_stale = true;
        assert!(!WeeklyScenario::new().step(&stale, &cfg).is_confirm());
    }

    #[test]
    fn verified_single_notice_ignores_hud_only_for_stability() {
        let notice = |hud: &str, title: &str| {
            let mut o = obs(vec![w(hud, 0.46, 0.01),
                Word { w: 0.18, h: 0.07, ..w(title, 0.41, 0.19) },
                w("OK", 0.45, 0.91)]);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            WeeklyScenario::footer_notice_text(&o)
        };
        let key = notice("FPS120", "比赛结算通知");
        assert_eq!(key, notice("FPS119", "比赛结算通知"));
        assert_ne!(key, notice("FPS119", "其他结算通知"));
        assert_ne!(key, notice("取消", "比赛结算通知"));
    }

    #[test]
    fn inbox_reward_ignores_flickering_quantity_but_not_changed_title() {
        let cfg = AppConfig::default();
        let reward = |title: &str, qty: bool| {
            let mut lines = vec![
                Word { w: 0.18, h: 0.07, ..w(title, 0.41, 0.19) },
                Word { w: 0.14, ..w("奖励已发送至收件箱。", 0.43, 0.30) },
                w("OK", 0.455, 0.91),
            ];
            if qty { lines.push(w("×1", 0.48, 0.58)); }
            let mut o = obs(lines);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            o
        };
        let first = reward("活动中心奖励", false);
        let second = reward("活动中心奖励", true);
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&first, &cfg), BotAction::Wait(220));
        s.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
        assert_eq!(s.step(&second, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&reward("其他通知标题", false), &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&first, &cfg), BotAction::Confirm);
    }

    fn weekly_points_receipt() -> Observation {
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
            Word { w: 0.095, h: 0.07, ..w("2,030", 0.82, 0.24) },
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        assert_eq!(receipt.popup_buttons.len(), 1);
        receipt.popup_buttons[0].luma = 255;
        assert!(is_verified_activity_points_award(&receipt));

        receipt
    }

    #[test]
    fn same_weekly_points_receipt_stops_after_three_retries_and_keeps_the_original_deadline() {
        let cfg = AppConfig::default();
        let receipt = weekly_points_receipt();
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        let first = Instant::now() - Duration::from_millis(2100);
        s.popup_submitted.as_mut().unwrap().since = first;
        for case in 0..7 {
            let mut candidate = receipt.clone();
            match case {
                0 => { candidate.words.remove(3); } // missing title
                1 => candidate.evidence_stale = true,
                2 => candidate.mostly_black = true,
                3 => candidate.probes.unlabelled_popup_button = true,
                4 => candidate.popup_buttons[0].luma = 30,
                5 => candidate.popup_buttons.push(candidate.popup_buttons[0].clone()),
                6 => {
                    candidate.words.truncate(4);
                    candidate.popup_buttons.clear();
                    assert!(!s.ui_transition_reached(&candidate));
                }
                _ => unreachable!(),
            }
            assert_eq!(s.step(&candidate, &cfg), BotAction::Wait(220), "case {case}");
        }
        let mut same = receipt.clone();
        same.words[2].text = "２，７１６".into();
        assert_eq!(s.step(&same, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().since, first);
        for expected in 2..=3 {
            assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
            s.popup_submitted.as_mut().unwrap().receipt_last_a_at = Some(Instant::now() - Duration::from_secs(2));
            assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
            assert_eq!(s.popup_submitted.unwrap().receipt_retries, expected);
        }
        s.popup_submitted.as_mut().unwrap().receipt_last_a_at = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since = Instant::now() - Duration::from_secs(8);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn second_weekly_receipt_retries_on_title_and_ok_without_reading_the_score() {
        let cfg = AppConfig::default();
        let receipt = weekly_points_receipt();
        let home = obs(vec![w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25)]);
        let mut second = weekly_points_receipt();
        let mut words = second.words.clone();
        words[2].text = "2716".into();
        second.replace_words(words);
        let mut no_score = second.clone();
        let mut words = no_score.words.clone();
        words.remove(2);
        no_score.replace_words(words);
        assert!(is_verified_activity_points_award(&no_score));

        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert!(s.ui_transition_reached(&home));
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert!(s.popup_submitted.is_none());

        assert_eq!(s.step(&second, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().receipt_retries, 0);
        assert_eq!(s.step(&no_score, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&no_score, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().receipt_retries, 1);
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert!(s.popup_submitted.is_none());
    }

    #[test]
    fn same_weekly_popup_has_one_retry_one_reposition_and_one_back() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        for (age, action) in [
            (1400, BotAction::Confirm), (1400, BotAction::DpadUp),
            (300, BotAction::Confirm), (1400, BotAction::Back),
        ] {
            assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)));
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_millis(age);
            assert_eq!(s.step(&modal, &cfg), action);
        }
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)), "never repeat B");
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(7);
        assert_eq!(s.step(&modal, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn same_weekly_popup_does_not_retry_a_when_cancel_is_focused_or_unread() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut modal = obs(vec![w("要使用Mozambique吗？", 0.42, 0.33),
            w("进入", 0.44, 0.53), w("取消", 0.45, 0.67)]);
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        for b in &mut modal.popup_buttons { b.luma = if b.is_confirm { 235 } else { 50 }; }
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        let mut unread = modal.clone();
        unread.popup_buttons.retain(|b| b.is_confirm);
        assert!(matches!(s.step(&unread, &cfg), BotAction::Wait(_)));
        for b in &mut modal.popup_buttons { b.luma = if b.is_confirm { 50 } else { 235 }; }
        assert_eq!(s.step(&modal, &cfg), BotAction::DpadUp.with_wait(250));
        assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)));
    }

    #[test]
    fn weekly_slot_pending_does_not_consume_a_return_before_settling() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        assert_eq!(scenario.step(&list, &cfg), BotAction::DpadDown);
        for _ in 0..6 {
            assert_eq!(scenario.step(&list, &cfg), BotAction::DpadLeft);
        }
        assert_eq!(scenario.step(&list, &cfg), BotAction::Confirm);
        assert!(scenario.slot_submitted.is_some());
        assert!(matches!(scenario.step(&list, &cfg), BotAction::Wait(_)));
        assert_eq!(scenario.entry_list_returns, 0);
        let mut intro = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        intro.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert_eq!(scenario.step(&intro, &cfg), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.slot_submitted.is_none());
    }

    #[test]
    fn shared_weekly_frame_keeps_the_same_decision_without_cross_frame_cache() {
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        let blank = Observation::default();
        let frame = crate::scenario::ScenarioFrame::new(&list);
        let mut prior = WeeklyScenario::new();
        let mut shared = WeeklyScenario::new();
        assert!(shared.suppress_popup_on_frame(&frame));
        assert_eq!(frame.weekly_page(), classify_weekly(&list));
        assert_eq!(prior.step(&list, &cfg), shared.step_on_frame(&frame, &cfg, &mut |_| None));
        let new_frame = crate::scenario::ScenarioFrame::new(&blank);
        assert_eq!(new_frame.weekly_page(), WkScreen::None);
    }

    #[test]
    fn popup_cached_page_matches_reclassification() {
        for text in ["确定", "取消", "进入", "对阵AI", "挑战清单"] {
            let frame = obs(vec![w(text, 0.44, 0.58)]);
            let mut old = WeeklyScenario::new();
            let mut cached = WeeklyScenario::new();
            assert_eq!(
                old.handle_popup(&frame),
                cached.handle_popup_with_page(&frame, Some(classify_weekly(&frame)))
            );
            let signature = |s: &WeeklyScenario| s.popup_submitted.as_ref()
                .map(|p| (p.id, p.title, p.requires_multiple, p.stage));
            assert!(signature(&old) == signature(&cached), "popup state differs for {text}");
        }
    }

    #[test]
    fn ordinary_popup_direct_confirm_requires_a_single_choice_or_verified_focus() {
        let mut scenario = WeeklyScenario::new();
        let ok = obs(vec![w("确定", 0.44, 0.58)]);
        assert_eq!(scenario.handle_popup(&ok), BotAction::Confirm);

        for (confirm_y, cancel_y, direction) in [
            (0.50, 0.68, BotAction::DpadUp),
            (0.68, 0.50, BotAction::DpadDown),
        ] {
            let mut pair = obs(vec![w("确定", 0.44, confirm_y), w("取消", 0.44, cancel_y)]);
            pair.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&pair);
            for button in &mut pair.popup_buttons {
                button.luma = if button.is_confirm { 50 } else { 235 };
            }
            assert_eq!(scenario.handle_popup(&pair), direction.with_wait(250));
            assert!(matches!(scenario.handle_popup(&pair), BotAction::Wait(_)));
            assert!(matches!(scenario.handle_popup(&ok), BotAction::Wait(_)), "lost cancel label");
            assert!(scenario.seq.is_empty(), "never queue A after movement");
            for button in &mut pair.popup_buttons {
                button.luma = if button.is_confirm { 235 } else { 50 };
            }
            let mut already_focused = WeeklyScenario::new();
            assert_eq!(already_focused.handle_popup(&pair), BotAction::Confirm);
            assert_eq!(scenario.handle_popup(&pair), BotAction::Confirm);
        }
    }

    #[test]
    fn full_screen_confirmation_uses_button_not_title() {
        for (title, label) in [("本场获得的奖励", "OK"), ("本周福利发放完成", "确定"),
            ("不固定的未来标题", "确认"), ("其他活动结算提示", "下一步")]
        {
            let mut frame = obs(vec![
                Word { x: 0.36, y: 0.24, w: 0.28, h: 0.06, ..w(title, 0.36, 0.24) },
                Word { x: 0.48, y: 0.91, w: 0.04, h: 0.04, ..w(label, 0.48, 0.91) },
            ]);
            frame.probes.has_pixels = true;
            frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
            frame.popup_buttons[0].luma = 255;
            assert_eq!(classify_weekly(&frame), WkScreen::EntryPopup);
            let cfg = AppConfig::default();
            let mut scenario = WeeklyScenario::new();
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(220));
            let mut quick = WeeklyScenario::new();
            assert_eq!(quick.step(&frame, &cfg), BotAction::Wait(220));
            quick.footer_stall.as_mut().unwrap().1 -= Duration::from_millis(225);
            assert_eq!(quick.step(&frame, &cfg), BotAction::Confirm);
            assert_eq!(quick.step(&frame, &cfg), BotAction::Wait(220));
            scenario.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Confirm);
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(220));
            let mut stale = frame.clone();
            stale.evidence_stale = true;
            assert!(!verified_footer_notice(&stale));
            let mut blank_sibling = frame.clone();
            blank_sibling.probes.unlabelled_popup_button = true;
            assert!(!verified_footer_notice(&blank_sibling));
            blank_sibling.probes.unlabelled_popup_button = false;
            blank_sibling.probes.weekly_footer_unlabelled_button = true;
            assert!(!verified_footer_notice(&blank_sibling));
            let mut pair = frame;
            pair.words.push(w("取消", 0.76, 0.91));
            assert!(!verified_footer_notice(&pair));
        }
    }

    #[test]
    fn footer_fallback_restarts_when_screen_changes_and_waits_for_confirm_focus() {
        let mut frame = obs(vec![
            Word { x: 0.35, y: 0.25, w: 0.30, h: 0.06, ..w("结算通知标题", 0.35, 0.25) },
            w("取消", 0.34, 0.88),
            w("下一步", 0.57, 0.88),
        ]);
        frame.probes.has_pixels = true;
        frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
        assert_eq!(frame.popup_buttons.len(), 2);
        frame.popup_buttons[0].luma = 255;
        frame.popup_buttons[1].luma = 60;
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadRight.with_wait(250));
        assert!(s.seq.is_empty());
        assert_eq!(s.step(&frame, &cfg), BotAction::Wait(220));
        let mut focused = frame.clone();
        focused.popup_buttons[0].luma = 60;
        focused.popup_buttons[1].luma = 255;
        assert_eq!(WeeklyScenario::new().step(&focused, &cfg), BotAction::Confirm);
        let mut stale = focused.clone();
        stale.evidence_stale = true;
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&focused, &cfg), BotAction::Confirm);
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadRight.with_wait(250));
        let mut changed = obs(vec![
            Word { text: "另一张结算通知".into(), ..frame.words[0].clone() },
            frame.words[1].clone(), frame.words[2].clone(),
        ]);
        changed.popup_buttons = frame.popup_buttons.clone();
        changed.probes = frame.probes;
        changed.popup_buttons[0].luma = 60;
        changed.popup_buttons[1].luma = 255;
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        // No immediate retry or A on changed text, stale frames or Cancel.
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&frame, &cfg), BotAction::Wait(220));
        let mut wrong_focus = changed.clone();
        wrong_focus.popup_buttons[0].luma = 255;
        wrong_focus.popup_buttons[1].luma = 60;
        assert_eq!(s.step(&wrong_focus, &cfg), BotAction::DpadRight.with_wait(250));
        assert_eq!(s.step(&wrong_focus, &cfg), BotAction::Wait(220));
        let mut stale = changed.clone();
        stale.evidence_stale = true;
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.65, 0.30)]);
        assert!(!s.step(&home, &cfg).is_confirm());
        assert!(s.popup_submitted.is_none());
    }

    #[test]
    fn two_confirm_choices_need_distinct_confirm_focus() {
        let mut frame = obs(vec![w("确定", 0.44, 0.55), w("继续", 0.44, 0.68)]);
        frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
        assert!(matches!(WeeklyScenario::ordinary_popup_choice(&frame, false).0, BotAction::Wait(_)));
        frame.popup_buttons[0].luma = 240;
        frame.popup_buttons[1].luma = 80;
        assert_eq!(WeeklyScenario::ordinary_popup_choice(&frame, false).0, BotAction::Confirm);
    }

    #[test]
    fn ordinary_popup_does_not_guess_from_cancel_or_an_unlabelled_sibling() {
        let mut scenario = WeeklyScenario::new();
        let cancel = obs(vec![w("取消", 0.44, 0.64)]);
        assert!(matches!(scenario.handle_popup(&cancel), BotAction::Wait(_)));
        let mut possible_pair = obs(vec![w("OK", 0.44, 0.55)]);
        possible_pair.probes.unlabelled_popup_button = true;
        assert!(matches!(WeeklyScenario::new().handle_popup(&possible_pair), BotAction::Wait(_)));
        scenario.popup_focus_wait.as_mut().unwrap().since -= Duration::from_secs(9);
        assert_eq!(scenario.handle_popup(&cancel), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_intro_enters_highlighted_button_even_with_unrelated_close_text() {
        use crate::probes::WeeklyIntroFocus;
        let mut scenario = WeeklyScenario::new();
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83), w("关闭", 0.85, 0.11)]);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Enter;
        assert_eq!(classify_weekly(&frame), WkScreen::EventIntro);
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Detail;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::DpadUp);
        assert!(scenario.seq.is_empty(), "recheck focus instead of queuing A");
    }

    #[test]
    fn weekly_intro_backs_once_only_after_confirmed_details() {
        let mut scenario = WeeklyScenario::new();
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        assert!(scenario.press_intro_enter(&frame).is_confirm());
        let start = Instant::now() - Duration::from_millis(800);
        scenario.intro_pending = Some((start, false));
        let mut details = obs(vec![w("关闭", 0.10, 0.05); 8]);
        assert!(is_intro_detail_panel(&details));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        details.evidence_stale = true;
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        details.evidence_stale = false;
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Back.with_wait(2200)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &frame), None);
        frame.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert!(scenario.press_intro_enter(&frame).is_confirm());
    }

    #[test]
    fn weekly_intro_times_out_without_guessing_or_repeat_confirm() {
        let mut scenario = WeeklyScenario::new();
        let intro = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        assert!(scenario.press_intro_enter(&intro).is_confirm());
        scenario.intro_pending = Some((Instant::now() - Duration::from_secs(3), false));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &intro), None);
        assert_eq!(scenario.press_intro_enter(&intro), BotAction::Nothing);
        assert!(scenario.stop_requested);

        let mut scenario = WeeklyScenario::new();
        assert!(scenario.press_intro_enter(&intro).is_confirm());
        scenario.intro_pending = Some((Instant::now() - Duration::from_secs(9), false));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &Observation::default()), Some(BotAction::Nothing));
        assert!(scenario.stop_requested);
    }

    #[test]
    fn entry_logs_only_on_state_change_and_reports_observed_progress() {
        use crate::probes::WeeklyIntroFocus;
        let mut scenario = WeeklyScenario::new();
        scenario.set_phase(WkPhase::IntroPopups);
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Unknown;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &frame), Some(BotAction::Wait(250)));
        assert_eq!(scenario.take_pending_logs().len(), 1);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Enter;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.take_pending_logs()[0].contains("已识别「进入」高亮"));
        assert_eq!(
            scenario.handle_intro_popups(WkScreen::ChallengeList, MenuScreen::Unknown, &frame),
            Some(BotAction::Wait(800))
        );
        assert!(scenario.take_pending_logs()[0].contains("已识别挑战清单"));
    }

    #[test]
    fn weekly_entry_waits_after_list_confirm_and_bounds_same_slot_returns() {
        let mut scenario = WeeklyScenario::new();
        let frame = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        let config = AppConfig::default();
        for attempt in 1..=3 {
            assert_eq!(scenario.enter_next_event(&frame, &config), BotAction::DpadDown);
            for _ in 0..6 { assert_eq!(scenario.seq.next(), Some(BotAction::DpadLeft)); }
            assert_eq!(scenario.seq.next(), Some(BotAction::Confirm));
            scenario.slot_press_queued = false;
            scenario.slot_submitted = Some(Instant::now() - Duration::from_secs(3));
            assert_eq!(scenario.verify_slot_entry(WkScreen::EventsList, &frame), None);
            let result = scenario.handle_intro_popups(WkScreen::EventsList, MenuScreen::Unknown, &frame);
            assert_eq!(result, Some(if attempt == 3 { BotAction::Nothing } else { BotAction::Wait(800) }));
            let logs = scenario.take_pending_logs();
            if attempt < 3 {
                assert!(logs.iter().any(|line| line.contains(&format!("准备重试（{attempt}/3）"))));
            } else {
                assert!(logs.iter().any(|line| line.contains("连续 3 次入场未推进")));
                assert!(!logs.iter().any(|line| line.contains("准备重试")));
            }
        }
        assert!(scenario.should_stop());
        assert!(scenario.done_slots().is_empty(), "a failed entry isn't a completed event");
    }

    fn set_list_position(list: &mut Observation, index: usize, total: usize) {
        list.probes.weekly_list_card_edge = if index == 0 { Some(0) }
            else if index + 1 == total { Some(3) } else { None };
        list.probes.weekly_list_position = Some(crate::probes::WeeklyListPosition {
            column: index.min(2), art: [30 * index as u8; 24],
        });
        list.probes.weekly_list_neighbor_art = (index.min(2) == 2)
            .then_some([30 * index.saturating_sub(1) as u8; 24]);
    }

    fn set_list_card(
        list: &mut Observation,
        column: usize,
        card_id: u8,
        edge: Option<usize>,
        neighbor_id: Option<u8>,
    ) {
        list.probes.weekly_list_card_edge = edge;
        list.probes.weekly_list_position = Some(crate::probes::WeeklyListPosition {
            column,
            art: [card_id.wrapping_mul(30); 24],
        });
        list.probes.weekly_list_neighbor_art = neighbor_id.map(|id| [id.wrapping_mul(30); 24]);
    }

    fn drive_right_wall_unchanged(s: &mut WeeklyScenario, list: &Observation, cfg: &AppConfig) -> BotAction {
        assert_eq!(s.step(list, cfg), BotAction::Wait(220));
        assert_eq!(s.step(list, cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.step(list, cfg), BotAction::Wait(220));
        s.step(list, cfg)
    }

    #[test]
    fn r5_fourth_card_before_right_edge_is_not_skipped() {
        // (a) Unfinished card 4 is never blindly skipped by edge==Some(0) green checks.
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true; 4];
        for index in 0..4 {
            set_list_position(&mut list, index, 5);
            if index == 3 {
                list.probes.weekly_card_green_checks = [true, true, false, false];
            }
            if index > 0 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
            let action = s.step(&list, &cfg);
            if index == 3 {
                assert_eq!(action, BotAction::Confirm);
                assert_eq!(s.slot_index(), 3);
                assert!(s.final_card_submitted.is_none());
            } else {
                assert_eq!(action, BotAction::DpadRight.with_wait(180));
            }
        }
        // (b) Green-checked card 4 in a 5-card list probes Right first and skips card 4.
        let mut s = WeeklyScenario::new();
        list.probes.weekly_card_green_checks = [true, true, true, false];
        for index in 0..4 {
            set_list_position(&mut list, index, 5);
            if index > 0 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
            assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        }
        set_list_position(&mut list, 4, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.slot_index(), 4);
        assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::Confirm);
        assert_eq!(s.slot_index(), 4);
        assert_eq!(s.final_card_submitted, Some(4));
    }

    #[test]
    fn r5_ai_carousel_checks_every_extra_card_and_requires_last_receipt() {
        for total in 4..=6 {
            let mut s = WeeklyScenario::new();
            let cfg = AppConfig::default();
            let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
            list.probes.has_pixels = true;
            list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
            list.probes.weekly_card_green_checks = [true, true, true, false];
            for target in 3..total {
                if target == 3 {
                    for index in 0..=target {
                        set_list_position(&mut list, index, total);
                        if index == target {
                            list.probes.weekly_card_green_checks = [true, true, false, false];
                        }
                        if index > 0 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
                        if index < target {
                            assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
                            assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
                        }
                    }
                } else {
                    // Direct continuation from the just-verified card at column 2.
                    set_list_position(&mut list, target - 1, total);
                    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
                    list.probes.weekly_card_green_checks = [true, true, false, false];
                    set_list_position(&mut list, target, total);
                    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
                }
                assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
                assert_eq!(s.slot_index(), target as i32);
                assert!(s.final_card_submitted.is_none(), "must not assume last before Right wall proof");
                assert!(!s.should_stop());
                s.slot_submitted = None;
                assert_eq!(s.retire_completed_event(), BotAction::Back);
                assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
            }
            // After retiring the real last card, prove right wall by Right failing twice.
            set_list_position(&mut list, total - 1, total);
            assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
            assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::DpadLeft.with_wait(180));
            assert_eq!(s.final_card_submitted, Some(total as i32 - 1));
            set_list_position(&mut list, 0, total);
            assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
            assert_eq!(s.done_slots().len(), total);
            assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
        }
    }

    #[test]
    fn r5_missing_final_receipt_cannot_finish_or_handoff() {
        let mut s = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.after_complete_module = "intl".into();
        s.done_slots.extend(0..4);
        s.slot_index = 4;
        s.final_card_submitted = Some(4);
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        set_list_position(&mut list, 0, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
        assert_ne!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
        assert_ne!(s.phase, WkPhase::Handoff);
    }

    #[test]
    fn r5_stuck_carousel_never_counts_duplicate_frames_or_confirms() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true; 4];
        set_list_position(&mut list, 0, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.slot_index(), 3);
        for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
        assert_ne!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
    }

    #[test]
    fn final_card_verifies_once_even_with_green_then_returns_to_first() {
        use crate::probes::WeeklyListFocus::AiCard;
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = AiCard;
        list.probes.weekly_card_green_checks = [true; 4];
        set_list_position(&mut list, 0, 4);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.done_slots().len(), 3);
        for index in 1..=3 {
            set_list_position(&mut list, index, 4);
            assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
            if index < 3 { assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180)); }
        }
        // On card 3 (col 2, green check true), probe Right first to prove right wall.
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::Confirm);
        assert_eq!(s.final_card_submitted, Some(3));
        assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_)));
        assert_eq!(s.entry_list_returns, 0);
        // The ordinary in-activity completion handler, not the outside check,
        // authorized backing out after inspecting the last card.
        s.slot_submitted = None;
        assert_eq!(s.retire_completed_event(), BotAction::Back);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        // Right wall was already proven before entering card 3; return left immediately.
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        set_list_position(&mut list, 0, 4);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn cancelling_queued_entry_does_not_count_as_a_failed_press() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        assert_eq!(s.enter_next_event(&list, &cfg), BotAction::DpadDown);
        s.clear_dialog_navigation();
        assert_eq!(s.handle_intro_popups(WkScreen::EventsList, MenuScreen::Unknown, &list),
            Some(BotAction::Wait(220)));
        assert_eq!(s.entry_list_returns, 0);
    }

    fn w(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }
    }

    fn obs(words: Vec<Word>) -> Observation {
        Observation {
            words,
            ..Default::default()
        }
    }

    fn difficulty_obs(rows: &[(&str, f32)], focus: Option<u8>) -> Observation {
        let mut words = vec![w("选择赛事等级", 0.05, 0.09)];
        words.extend(rows.iter().map(|(label, y)| w(label, 0.05, *y)));
        let mut frame = obs(words);
        frame.probes.weekly_difficulty_focus = focus;
        frame
    }

    #[test]
    fn weekly_flow_home_accepts_ocr_box_jitter_but_not_stale_frames() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let home = obs(vec![
            w("总活动积分", 0.50, 0.20), w("前往比赛", 0.15, 0.35),
        ]);
        assert_eq!(classify_weekly(&home), WkScreen::EventHome);
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(800));
        let mut changed = home.clone();
        changed.words[0].x += 0.04;
        changed.evidence_stale = true;
        assert!(!scenario.step(&changed, &cfg).is_confirm());
        assert_eq!(scenario.phase, WkPhase::Flow);
        changed.evidence_stale = false;
        assert_eq!(scenario.step(&changed, &cfg), BotAction::Wait(800));
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(600));
        assert_eq!(scenario.phase, WkPhase::AtHome);
        assert_eq!(scenario.step(&home, &cfg), BotAction::PressX);
    }

    #[test]
    fn feedback_reasons_report_actual_weekly_wait_branch_and_reset() {
        use crate::probes::WeeklySettingsRow;
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let home = obs(vec![
            w("总活动积分", 0.50, 0.20), w("前往比赛", 0.15, 0.35),
            w("不该出现在反馈里的账号", 0.20, 0.69),
        ]);
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(800));
        let reason = scenario.take_decision_reason().expect("home reason");
        assert_eq!(reason.code, "weekly_home_unstable");
        let json = serde_json::to_string(&reason).unwrap();
        assert!(!json.contains("不该出现在反馈里的账号"));
        assert!(scenario.take_decision_reason().is_none());
        scenario.set_phase(WkPhase::Settings);
        let mut settings = obs(vec![
            w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19),
            w("自动控制", 0.55, 0.47), w("开", 0.55, 0.52),
            w("弹性自动控制", 0.55, 0.61), w("关", 0.55, 0.66),
        ]);
        settings.probes.has_pixels = true;
        settings.probes.weekly_settings_focus = Some(WeeklySettingsRow::Difficulty);
        assert_eq!(scenario.step(&settings, &cfg), BotAction::Wait(600));
        let reason = scenario.take_decision_reason().expect("settings reason");
        assert_eq!(reason.code, "weekly_settings_level_unread");
        assert_eq!(reason.page, Some("活动设置"));
        assert!(reason.detail.contains("已定位"));
        let _ = scenario.step(&Observation::default(), &cfg);
        assert!(scenario.take_decision_reason().is_none());
    }

    #[test]
    fn already_highlighted_settings_difficulty_opens_once_and_waits_for_real_options() {
        use crate::probes::WeeklySettingsRow;
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "传奇".into();
        scenario.set_phase(WkPhase::Settings);
        let mut closed = obs(vec![
            w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19),
            w("顶尖球员", 0.55, 0.24), w("传奇难度", 0.23, 0.83),
            w("自动控制", 0.55, 0.47), w("开", 0.55, 0.52),
            w("弹性自动控制", 0.55, 0.61), w("关", 0.55, 0.66),
        ]);
        closed.probes.has_pixels = true;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Wait(600)));
        closed.probes.weekly_settings_focus = Some(WeeklySettingsRow::Team);
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::DpadUp.with_wait(400)));
        closed.probes.weekly_settings_focus = Some(WeeklySettingsRow::Difficulty);
        closed.evidence_stale = true;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Wait(220)));
        closed.evidence_stale = false;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Confirm.with_wait(450)));
        assert!(scenario.seq.is_empty());
        assert_eq!(scenario.handle_level_dropdown(&closed, &cfg), Some(BotAction::Wait(300)));
        let mut dropdown = obs(vec![w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19), w("顶尖球员", 0.55, 0.52), w("传奇", 0.55, 0.67)]);
        dropdown.probes.has_pixels = true;
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Wait(300)));
        dropdown.probes.weekly_dropdown_focus = Some(4);
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::DpadDown.with_wait(300)));
        assert!(scenario.seq.is_empty());
        dropdown.probes.weekly_dropdown_focus = Some(6);
        cfg.weekly.event_level = "超级球星".into();
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::DpadUp.with_wait(300)));
        dropdown.probes.weekly_dropdown_focus = Some(5);
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Confirm.with_wait(450)));
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Wait(300)));
        assert_eq!(scenario.handle_level_dropdown(&closed, &cfg), Some(BotAction::Wait(300)));
        assert_eq!(scenario.phase, WkPhase::Settings);
    }

    #[test]
    fn settings_dropdown_uses_physical_row_when_an_earlier_label_is_unread() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "标准".into();
        let frame = obs(vec![w("新手", 0.4, 0.2), w("标准", 0.4, 0.4)]);
        assert_eq!(scenario.handle_level_dropdown(&frame, &cfg), Some(BotAction::DpadDown));
        assert_eq!(scenario.seq.next(), Some(BotAction::DpadDown));
        assert_eq!(scenario.seq.next(), Some(BotAction::Confirm));
    }

    #[test]
    fn weekly_difficulty_from_intro_scrolls_towards_offscreen_target_then_confirms() {
        let mut scenario = WeeklyScenario::new();
        scenario.phase = WkPhase::IntroPopups;
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "新手".to_string();
        let scrolled = difficulty_obs(&[("职业", 0.20), ("顶尖球员", 0.31)], Some(3));
        assert_eq!(scenario.step(&scrolled, &cfg), BotAction::DpadUp.with_wait(1200));
        let reached = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], Some(0));
        assert_eq!(scenario.step(&reached, &cfg), BotAction::Confirm.with_wait(2400));
    }

    #[test]
    fn weekly_difficulty_navigates_visible_rows_then_reads_focus_before_confirming() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "标准".to_string();
        let rows = [("新手", 0.20), ("业余", 0.31), ("标准", 0.42)];
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(0)), &cfg), BotAction::DpadDown);
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(1)), &cfg), BotAction::DpadDown.with_wait(1400));
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(2)), &cfg), BotAction::Confirm.with_wait(2400));
    }

    #[test]
    fn weekly_difficulty_intro_ok_and_final_modal_use_distinct_actions() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let rows = [("新手", 0.20), ("业余", 0.31)];
        let mut with_ok = difficulty_obs(&rows, None);
        with_ok.words.push(w("OK", 0.45, 0.56));
        assert_eq!(scenario.step(&with_ok, &cfg), BotAction::Confirm.with_wait(2500));
        let mut modal = obs(vec![w("是否要选择传奇？", 0.40, 0.38),
                                  w("进入", 0.45, 0.52), w("取消", 0.45, 0.64)]);
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        for b in &mut modal.popup_buttons {
            b.luma = 230;
            b.accent = if b.label == "取消" { 0.9 } else { 0.0 };
        }
        assert_eq!(scenario.step(&modal, &cfg), BotAction::DpadUp.with_wait(250));
        assert!(!scenario.step(&modal, &cfg).is_confirm());
        for b in &mut modal.popup_buttons {
            b.accent = if b.label == "进入" { 0.9 } else { 0.0 };
        }
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Confirm.with_wait(2600));
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Wait(450));
        assert_eq!(scenario.step(&obs(vec![]), &cfg), BotAction::Wait(450));
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Wait(450));
    }

    #[test]
    fn release_replay_difficulty_confirm_then_next_opponent_notice() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        s.set_phase(WkPhase::ChallengeList);
        let mut modal = obs(vec![w("是否要选择传奇？", 0.40, 0.38),
            w("进入", 0.45, 0.52), w("取消", 0.45, 0.64)]);
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        for button in &mut modal.popup_buttons {
            button.luma = 230;
            button.accent = if button.label == "进入" { 0.9 } else { 0.0 };
        }
        s.difficulty_active = true;
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm.with_wait(800));
        assert!(s.difficulty_modal_submitted);
        assert_eq!(s.step(&modal, &cfg), BotAction::Wait(450));
        let mut next = obs(vec![w("前往比赛", 0.10, 0.23), w("赛事等级", 0.7, 0.50),
            w("下个对手", 0.45, 0.55), w("你将面对Piemonte BN。", 0.43, 0.65),
            w("OK", 0.45, 0.75)]);
        next.probes.has_pixels = true;
        next.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&next);
        assert_eq!(next.popup_buttons.len(), 1);
        next.popup_buttons[0].accent = 0.9;
        next.popup_buttons[0].luma = 180;
        let mut stale = next.clone();
        stale.evidence_stale = true;
        assert!(!s.step(&stale, &cfg).is_confirm());
        let mut ambiguous = next.clone();
        ambiguous.words.push(w("取消", 0.45, 0.81));
        assert!(!s.step(&ambiguous, &cfg).is_confirm());
        let mut unrelated = next.clone();
        unrelated.words.retain(|w| w.text != "下个对手");
        assert!(!s.step(&unrelated, &cfg).is_confirm());
        assert!(s.difficulty_modal_submitted);
        assert_eq!(classify_weekly(&next), WkScreen::EntryPopup);
        assert_eq!(s.step(&next, &cfg), BotAction::Confirm);
        assert!(!s.difficulty_modal_submitted);
        assert!(s.popup_submitted.is_some_and(|p| p.id.next_opponent));
        assert_eq!(s.step(&next, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&next, &cfg), BotAction::Confirm);
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        let _ = s.step(&home, &cfg);
        assert!(s.popup_submitted.is_none());
        assert!(!s.should_stop());
    }

    #[test]
    fn release_replay_weekly_next_opponent_then_loan_players_each_own_their_ok() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeList);
        let notice = |title, body| {
            let mut o = obs(vec![w("前往比赛", 0.10, 0.23), w(title, 0.43, 0.55),
                w(body, 0.43, 0.65), w("OK", 0.45, 0.75)]);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            assert_eq!(o.popup_buttons.len(), 1);
            o.popup_buttons[0].accent = 0.9;
            o.popup_buttons[0].luma = 180;
            o
        };
        let next = notice("下个对手", "你将面对Piemonte BN。");
        let loan = notice("租借加盟的球员", "租借球员只能在此活动中使用。");
        assert_eq!(s.step(&next, &cfg), BotAction::Confirm);
        let stale = Observation { evidence_stale: true, ..loan.clone() };
        assert!(!s.step(&stale, &cfg).is_confirm());
        let mut ambiguous = loan.clone();
        ambiguous.probes.unlabelled_popup_button = true;
        assert!(!s.step(&ambiguous, &cfg).is_confirm());
        assert_eq!(s.step(&loan, &cfg), BotAction::Confirm);
        assert!(s.popup_submitted.is_some_and(|p| p.id.loan_players));
        assert_eq!(s.step(&loan, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&loan, &cfg), BotAction::Confirm);
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        let _ = s.step(&home, &cfg);
        assert!(s.popup_submitted.is_none());
        assert!(!s.should_stop());
    }

    #[test]
    fn release_replay_weekly_difficulty_retries_only_once_on_verified_unchanged_target() {
        let mut s = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        s.set_phase(WkPhase::ChallengeList);
        cfg.weekly.event_level = "传奇".into();
        let rows = [("标准", 0.20), ("顶尖球员", 0.31), ("传奇", 0.42)];
        let mut current = difficulty_obs(&rows, Some(6));
        current.probes.has_pixels = true;
        assert_eq!(s.step(&current, &cfg), BotAction::Confirm.with_wait(800));
        assert_eq!(s.step(&current, &cfg), BotAction::Wait(650));
        s.difficulty_submit_deadline = Some(Instant::now() + cfg.timing.verify_timeout().saturating_sub(Duration::from_secs(4)));
        let stale = Observation { evidence_stale: true, ..current.clone() };
        assert!(!s.step(&stale, &cfg).is_confirm());
        let mut wrong_focus = current.clone();
        wrong_focus.probes.weekly_difficulty_focus = Some(5);
        assert!(!s.step(&wrong_focus, &cfg).is_confirm());
        let mut overlay = current.clone();
        overlay.probes.unlabelled_popup_button = true;
        assert!(!s.step(&overlay, &cfg).is_confirm());
        assert_eq!(s.step(&current, &cfg), BotAction::Confirm.with_wait(800));
        assert!(s.difficulty_submit_retried);
        s.difficulty_submit_deadline = Some(Instant::now());
        assert_eq!(s.step(&current, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn weekly_difficulty_stops_after_twelve_moves_without_focus() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut frame = difficulty_obs(&[("职业", 0.20), ("顶尖球员", 0.31)], None);
        frame.words.push(w("OK", 0.30, 0.91)); // 底栏不是说明弹窗。
        for i in 0..12 {
            let direction = if i < 6 { BotAction::DpadDown } else { BotAction::DpadUp };
            assert_eq!(scenario.step(&frame, &cfg), direction.with_wait(1200));
        }
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_verified_difficulty_waits_for_new_page_and_does_not_repeat_a() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "新手".into();
        let same = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], Some(0));
        assert_eq!(scenario.step(&same, &cfg), BotAction::Confirm.with_wait(2400));
        // 墙钟窗口内只等不重复按 A（慢机页面转换慢）；窗口过期才停机。
        for _ in 0..5 {
            assert_eq!(scenario.step(&same, &cfg), BotAction::Wait(650));
        }
        assert!(!scenario.should_stop());
        scenario.difficulty_submit_deadline = Some(Instant::now());
        assert_eq!(scenario.step(&same, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_difficulty_rejects_invalid_config_and_handles_collapsed_rows() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        let frame = difficulty_obs(&[("新手业余", 0.20)], Some(0));
        cfg.weekly.event_level.clear();
        for _ in 0..14 {
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(600));
        }
        cfg.weekly.event_level = "业余".to_string();
        assert_eq!(scenario.step(&frame, &cfg), BotAction::DpadDown.with_wait(1200));
    }

    #[test]
    fn weekly_difficulty_probe_uses_current_bgra_highlight() {
        let words = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], None).words;
        let mut frame = v2_vision::Frame {
            w: 640,
            h: 480,
            stride: 640 * 4,
            bgra: vec![0; 640 * 480 * 4],
            dbg: String::new(),
        };
        assert_eq!(crate::probes::compute_screen_probes(&frame, &words).weekly_difficulty_focus, None);
        for y in 140..170 {
            frame.bgra[y * 640 * 4..(y * 640 + 140) * 4].fill(255);
        }
        assert_eq!(crate::probes::compute_screen_probes(&frame, &words).weekly_difficulty_focus, Some(1));
    }

    /// 全场结算页：比分 a-b（内容键随比分变）。
    fn fulltime_obs(a: &str, b: &str) -> Observation {
        obs(vec![
            w("全场", 0.45, 0.10),
            w(a, 0.30, 0.50),
            w("-", 0.48, 0.50),
            w(b, 0.60, 0.50),
        ])
    }

    #[test]
    fn weekly_moves_on_cards_only_after_ai_tab_and_card_are_verified() {
        use crate::probes::WeeklyListFocus::*;
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = AiTab;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadDown.with_wait(500));
        list.probes.weekly_list_focus = Unknown;
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
        list.probes.weekly_list_focus = AiCard;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
        assert!(s.slot_press_queued);
        list.probes.weekly_list_focus = PlayersCard;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadUp.with_wait(500));
        assert!(!s.slot_press_queued);
        assert!(s.seq.is_empty());
        list.probes.weekly_list_focus = PlayersTab;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(500));
    }

    #[test]
    fn weekly_conflicting_hub_focus_never_sends_a_direction_to_another_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut o = c_hub(&[("锦标赛", 0.10), ("活动", 0.40), ("eFootball联赛", 0.75)], None);
        o.hub_focus_needs_retry = true;
        for _ in 0..8 { assert_eq!(s.step(&o, &cfg), BotAction::Wait(180)); }
        s.hub_focus_wait_since = Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn weekly_enters_focused_event_despite_changing_hub_artwork() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut entered = false;
        for round in 0..5 {
            let mut frame = obs(vec![
                w("比赛", 0.08, 0.08),
                w("锦标赛", 0.10, 0.70),
                w("活动", 0.40, 0.70),
                w("eFootball联赛", 0.72, 0.70),
                w(&format!("Ranking Event {round}"), 0.12, 0.32),
            ]);
            frame.focused_hub_slot = Some(1);
            assert_eq!(classify_menu(&frame), MenuScreen::MatchHub);
            match scenario.step(&frame, &cfg) {
                action if action.is_confirm() => { entered = true; break; }
                BotAction::Wait(_) => {}
                other => panic!("活动已聚焦，意外动作 {other:?}"),
            }
        }
        assert!(entered, "卡面 OCR 波动时仍应确认活动入口");
    }

    #[test]
    fn weekly_guidance_stops_on_hub_with_only_activity_title_read() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert!(scenario.guide.step(false, false, true, false, false).is_some());
        let mut frame = obs(vec![w("比赛", 0.08, 0.08), w("活动", 0.40, 0.70)]);
        frame.focused_hub_slot = Some(1);
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        assert!(!scenario.guide.is_guiding());
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Confirm);
    }

    fn c_hub(titles: &[(&str, f32)], focus: Option<usize>) -> Observation {
        let mut words = vec![w("比赛", 0.08, 0.08)];
        words.extend(titles.iter().map(|(title, x)| w(title, *x, 0.70)));
        let mut frame = obs(words);
        frame.focused_hub_slot = focus;
        frame
    }

    #[test]
    fn c_hub_uses_canonical_direction_for_offscreen_target_then_confirms_focus() {
        let cfg = AppConfig::default();
        for (start, direction) in [("锦标赛", BotAction::DpadRight), ("我的联赛", BotAction::DpadLeft)] {
            let mut scenario = WeeklyScenario::new();
            // 活动在屏外：C# 按当前焦点的标题推方向，左右都可。
            let hidden = c_hub(&[(start, 0.40)], Some(1));
            assert_eq!(scenario.step(&hidden, &cfg), BotAction::Wait(500));
            assert_eq!(scenario.step(&hidden, &cfg), direction.with_wait(350));
            let visible = c_hub(&[("活动", 0.40)], Some(1));
            assert_eq!(scenario.step(&visible, &cfg), BotAction::Confirm);
        }
    }

    #[test]
    fn c_hub_uses_visible_delta_and_rechecks_until_target_is_focused() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let titles = [("锦标赛", 0.10), ("活动", 0.40), ("eFootball联赛", 0.73)];
        let from_right = c_hub(&titles, Some(2));
        assert_eq!(scenario.step(&from_right, &cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&from_right, &cfg), BotAction::DpadLeft.with_wait(350));
        let focused = c_hub(&titles, Some(1));
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Confirm);
    }

    fn begin_focused_activity_entry(scenario: &mut WeeklyScenario, cfg: &AppConfig) {
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.40)], Some(1));
        assert_eq!(scenario.step(&frame, cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&frame, cfg), BotAction::Confirm);
    }

    #[test]
    fn release_replay_weekly_setup_waits_for_the_activity_list() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let popup = obs(vec![w("设置专用比赛计划", 0.4, 0.38), w("OK", 0.45, 0.66)]);
        let mut stale = popup.clone();
        stale.evidence_stale = true;
        assert!(matches!(scenario.step(&stale, &cfg), BotAction::Wait(_)));
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Confirm);
        // The delayed/cached popup frame must not trigger another A.
        assert!(matches!(scenario.step(&stale, &cfg), BotAction::Wait(_)));
        assert!(scenario.hub_step > 0);
        assert_eq!(scenario.phase, WkPhase::Flow);
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        assert_eq!(classify_weekly(&list), WkScreen::EventsList);
        assert_eq!(scenario.step(&list, &cfg), BotAction::DpadDown);
        assert_eq!(scenario.hub_step, 0);
        assert_eq!(scenario.phase, WkPhase::IntroPopups);
    }

    #[test]
    fn hub_entry_does_not_confirm_foreign_or_multi_button_popup() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let foreign = obs(vec![
            w("对阵AI", 0.2, 0.06),
            w("其他提示", 0.4, 0.38),
            w("OK", 0.45, 0.60),
        ]);
        assert_eq!(classify_weekly(&foreign), WkScreen::EntryPopup);
        assert!(matches!(scenario.step(&foreign, &cfg), BotAction::Wait(_)));
        // Only after the old settling budget do foreign screens consume recovery attempts.
        scenario.hub_submitted = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(scenario.step(&foreign, &cfg), BotAction::Wait(1500));
        let multi = obs(vec![
            w("设置专用比赛计划", 0.4, 0.38),
            w("OK", 0.45, 0.60),
            w("取消", 0.45, 0.75),
        ]);
        assert_eq!(scenario.step(&multi, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&multi, &cfg), BotAction::Back.with_wait(2200));
    }

    #[test]
    fn release_replay_weekly_retries_are_bounded() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let popup = obs(vec![w("设置专用比赛计划", 0.4, 0.38), w("OK", 0.45, 0.66)]);
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Confirm);
        assert!(matches!(scenario.step(&popup, &cfg), BotAction::Wait(_)));
        scenario.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(9);
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_hub_recovery_remains_bounded_after_the_settling_window() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let unknown = obs(vec![w("苏格兰足球超级联赛", 0.40, 0.50), w("返回", 0.10, 0.90)]);
        for _ in 0..4 {
            assert!(matches!(scenario.step(&unknown, &cfg), BotAction::Wait(_)));
        }
        assert_eq!(scenario.hub_entry_rounds, 0);
        scenario.hub_submitted = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Back.with_wait(2200));
    }

    #[test]
    fn c_hub_limits_relative_moves_without_homing_or_blind_confirm() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.40)], Some(0));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        for _ in 0..4 {
            assert_eq!(scenario.step(&frame, &cfg), BotAction::DpadRight.with_wait(350));
        }
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn c_hub_recovers_from_missing_focus_without_moving_or_resetting() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.73)], None);
        for _ in 0..6 { assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180)); }
        let focused = c_hub(&[("锦标赛", 0.10), ("活动", 0.73)], Some(2));
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Confirm);
        assert_eq!(scenario.hub_step, 1);
    }

    #[test]
    fn c_hub_without_readable_focus_or_titles_never_guesses() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("友谊", 0.40)], None);
        for _ in 0..8 { assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180)); }
        scenario.hub_focus_wait_since = Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn c_hub_conflicting_titles_in_target_slot_do_not_press_a() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.39), ("我的联赛", 0.53)], Some(1));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180));
        assert!(scenario.hub_submitted.is_none());
    }

    #[test]
    fn streak_resets_when_same_screen_content_changes() {
        // P1-2：同名界面（FullTime）、内容变了（比分 2-1 → 3-1）→ streak 重置。
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let a = fulltime_obs("2", "1");
        let b = fulltime_obs("3", "1");
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 1);
        // 内容变了：重置，不再累加。
        assert_eq!(s.step(&b, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        // 内容变回去：键又不同，仍重置。
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        // 再来一帧相同内容：重新累加。
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 1);
    }

    #[test]
    fn settlement_watchdog_warns_once_after_30s() {
        // P2-7：同一结算页内容 30 秒不变且仍在按 A → 只报一次错。
        let mut s = WeeklyScenario::new();
        let t0 = Instant::now();
        let a = fulltime_obs("2", "1");
        let b = fulltime_obs("3", "1");
        let confirm = BotAction::Confirm;
        // 首帧：记下内容与起点，不报警。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0);
        assert!(s.take_pending_logs().is_empty());
        // 29 秒后仍不动：不报警。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(29));
        assert!(s.take_pending_logs().is_empty());
        // 31 秒：报一次。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(31));
        let logs = s.take_pending_logs();
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("结算页"));
        // 再过 30 秒：不再重复报。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(61));
        assert!(s.take_pending_logs().is_empty());
        // 内容变了：重新计时，29 秒内不报警，31 秒再报一次。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(62));
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(91));
        assert!(s.take_pending_logs().is_empty());
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(93));
        assert_eq!(s.take_pending_logs().len(), 1);
        // 非 A 动作：复位，下一帧重新计时，不报警。
        s.note_settlement_stuck(
            MenuScreen::FullTime,
            &BotAction::Wait(500),
            &b,
            t0 + Duration::from_secs(94),
        );
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(95));
        assert!(s.take_pending_logs().is_empty());
        // 非结算页：同样复位。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(126));
        assert_eq!(s.take_pending_logs().len(), 1);
        s.note_settlement_stuck(MenuScreen::MatchHub, &confirm, &b, t0 + Duration::from_secs(127));
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(128));
        assert!(s.take_pending_logs().is_empty());
    }

    #[test]
    fn is_at_menu_on_module_home_pages() {
        // P1-4：C# `isModuleHome` = 活动列表 / 活动主页 / 阵容挑战主页 / 挑战清单。
        let s = WeeklyScenario::new();
        assert!(s.is_at_menu(&obs(vec![w("挑战清单", 0.3, 0.3)])));
        assert!(!s.is_at_menu(&obs(vec![w("无关词", 0.3, 0.3)])));
    }

    #[test]
    fn category_labels_are_not_weekly_tabs() {
        for text in ["对阵AI类别", "对阵玩家类别"] {
            assert!(!has_match_tab_row(&obs(vec![w(text, 0.2, 0.06)])));
        }
        assert!(has_match_tab_row(&obs(vec![w("对阵AI", 0.2, 0.06)])));
    }

    #[test]
    fn challenge_card_is_only_counted_after_entering_it() {
        let mut scenario = WeeklyScenario::new();
        let mut card = w("01", 0.2, 0.2);
        card.h = 0.10;
        let list = obs(vec![card]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &list), Some(BotAction::DpadLeft));
        for _ in 0..2 {
            assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &list), Some(BotAction::Wait(800)));
        }
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &list), Some(BotAction::DpadLeft));
        assert!(scenario.challenge_tried.is_empty());
        assert!(scenario.done_slots.is_empty());
        scenario.handle_challenge_list(WkScreen::EventHome, MenuScreen::Unknown, &list);
        assert!(scenario.challenge_pending.is_none());
        assert!(scenario.challenge_tried.contains(&1));
    }

    #[test]
    fn challenge_tail_probe_finds_card_on_next_page() {
        let mut scenario = WeeklyScenario::new();
        scenario.challenge_tried.extend([1, 2]);
        let card = |index: &str, x| {
            let mut card = w(index, x, 0.2);
            card.h = 0.10;
            card
        };
        let first = obs(vec![card("01", 0.2), card("02", 0.45)]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &first), Some(BotAction::DpadLeft));
        assert!(scenario.done_slots.is_empty());
        while scenario.seq.next().is_some() {}

        let next = obs(vec![card("02", 0.2), card("03", 0.45)]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &next), Some(BotAction::DpadLeft));
        assert_eq!(scenario.challenge_pending, Some(3));
        let actions: Vec<_> = std::iter::from_fn(|| scenario.seq.next()).collect();
        assert!(actions.ends_with(&[BotAction::DpadRight, BotAction::DpadRight, BotAction::Confirm]));
    }

    #[test]
    fn exhausted_challenge_advances_to_the_next_event_slot() {
        let mut scenario = WeeklyScenario::new();
        let mut card = w("01", 0.2, 0.2);
        card.h = 0.10;
        scenario.slot_index = 1;
        scenario.challenge_tried.insert(1);
        scenario.challenge_checked.insert(1);
        scenario.challenge_highest = 1;
        scenario.challenge_tail_probes = 2;
        assert_eq!(
            scenario.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &obs(vec![card])),
            Some(BotAction::Back)
        );
        let mut settings = obs(vec![w("活动设置",0.3,0.1), w("赛事等级",0.3,0.4), w("返回",0.1,0.94)]);
        settings.probes.has_pixels = true;
        assert_eq!(scenario.handle_challenge_retreat(WkScreen::EventSettings, &settings), BotAction::Wait(300));
        scenario.retreat_started = Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(scenario.handle_challenge_retreat(WkScreen::EventSettings, &settings), BotAction::Back.with_wait(650));
        assert_eq!(scenario.handle_challenge_retreat(WkScreen::EventSettings, &settings), BotAction::Wait(300));
        scenario.handle_challenge_retreat(WkScreen::EventsList, &obs(vec![]));
        assert!(scenario.challenge_tried.is_empty());
        scenario.enter_next_event(&obs(vec![]), &AppConfig::default());
        assert_eq!(scenario.slot_index(), 2);
    }

    #[test]
    fn unknown_screen_returns_nothing_and_residual_pages_suppress_popup_brain() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert_eq!(s.step(&obs(vec![w("未知提示", 0.5, 0.5)]), &cfg), BotAction::Nothing);
        assert!(s.suppress_popup_brain(&obs(vec![w("我的联赛物品", 0.4, 0.3)])));
        assert!(!s.suppress_popup_brain(&obs(vec![w("活动列表", 0.4, 0.2)])));
    }

    #[test]
    fn list_skips_green_checks_and_selects_the_next_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.58, 0.08)]);
        list.probes.weekly_card_green_checks = [true, true, true, false];
        assert_eq!(s.step(&list, &cfg), BotAction::DpadDown);
        assert_eq!(s.slot_index(), 3);
        assert_eq!(s.done_slots().len(), 3);
        for _ in 0..6 { assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft); }
        for _ in 0..3 { assert_eq!(s.step(&list, &cfg), BotAction::DpadRight); }
        assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    }

    #[test]
    fn login_grid_continue_is_not_a_checked_weekly_card() {
        use crate::probes::WeeklyListFocus::*;
        let mut grid = obs(vec![
            w("Campaign", 0.45, 0.07),
            w("10,000 GP", 0.2, 0.33),
            w("机会交易×1", 0.45, 0.55),
            w("详情", 0.05, 0.92),
            w("继续", 0.45, 0.92),
        ]);
        grid.probes.has_pixels = true;
        grid.probes.weekly_card_green_checks = [true, false, true, false];
        grid.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "继续".into(),
            is_confirm: true,
            center_x: 0.50,
            center_y: 0.93,
            w: 0.04,
            h: 0.04,
            luma: 255,
            accent: 0.02,
        });
        let league = || {
            let mut engine = crate::engine::BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
            engine.register(Box::new(crate::scenarios::my_league::MyLeagueScenario::new()));
            assert!(engine.set_active("intl"));
            engine
        };
        for focus in [AiTab, PlayersTab, AiCard, PlayersCard] {
            grid.probes.weekly_list_focus = focus;
            assert_eq!(classify_weekly(&grid), WkScreen::None, "{focus:?}");
            assert!(!crate::scenarios::my_league::is_weekly_residual(&grid));
            let mut engine = league();
            let action = engine.tick(&grid);
            assert!(action.is_confirm(), "{focus:?}: {action:?}");
            assert!(matches!(engine.tick(&grid), BotAction::Wait(_)), "no double A");
        }
        let mut blocked = grid.clone();
        blocked.evidence_stale = true;
        assert!(matches!(league().tick(&blocked), BotAction::Wait(_)));
        blocked = grid.clone();
        blocked.mostly_black = true;
        assert!(matches!(league().tick(&blocked), BotAction::Wait(_)));
        blocked = grid.clone();
        blocked.probes.corner_loading_spinner = true;
        blocked.probes.corner_loading_verified = true;
        let mut engine = league();
        assert!(matches!(engine.tick(&blocked), BotAction::Wait(_)));
        blocked.probes.corner_loading_verified = false;
        assert!(engine.tick(&blocked).is_confirm(), "weak corner hints alone must not block");
        grid.words.push(w("付款确认", 0.45, 0.35));
        grid.words.push(w("使用GP签下这名球员", 0.45, 0.45));
        assert!(!league().tick(&grid).is_confirm());
    }

    #[test]
    fn weekly_checks_still_work_when_the_tab_text_is_missing() {
        use crate::probes::WeeklyListFocus::*;
        for focus in [AiTab, PlayersTab, AiCard, PlayersCard] {
            let mut list = obs(vec![]);
            list.probes.has_pixels = true;
            list.probes.weekly_list_focus = focus;
            list.probes.weekly_card_green_checks = [true, false, true, false];
            assert_eq!(classify_weekly(&list), WkScreen::EventsList, "{focus:?}");
            list.probes.weekly_card_green_checks[2] = false;
            assert_eq!(classify_weekly(&list), WkScreen::None);
            list.words.push(w("返回", 0.07, 0.92));
            assert_eq!(classify_weekly(&list), WkScreen::EventsList);
            list.evidence_stale = true;
            assert_eq!(classify_weekly(&list), WkScreen::None);
        }
    }

    #[test]
    fn weekly_retreat_sees_the_list_instead_of_confirming_the_same_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        s.slot_index = 2;
        assert_eq!(s.retire_completed_event(), BotAction::Back);
        let mut list = obs(vec![w("对库AI", 0.38, 0.07), w("对陈玩京", 0.58, 0.07),
                                w("返回", 0.07, 0.92), w("继续", 0.79, 0.80)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true, true, true, false];
        list.detects.push(crate::Detect { c: 2, s: 0.90, x: 0.69, y: 0.78, w: 0.21, h: 0.05 });
        list.words.push(w("European Club", 0.47, 0.31));
        list.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "继续".into(), is_confirm: true, center_x: 0.50, center_y: 0.80,
            w: 0.04, h: 0.04, luma: 41, accent: 0.02,
        });
        assert_eq!(classify_weekly(&list), WkScreen::EventsList);
        set_list_position(&mut list, 2, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        assert_eq!(s.slot_index(), 3);
        // Re-anchor before seeking card four. A focused Continue button
        // on the just-completed third card must not be confirmed again.
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        set_list_position(&mut list, 1, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        set_list_position(&mut list, 0, 5);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));

        list.words.push(w("OK", 0.49, 0.64));
        assert_eq!(classify_weekly(&list), WkScreen::EntryPopup);
    }

    #[test]
    fn all_verified_slots_can_stop_or_handoff() {
        let list = obs(vec![w("对阵AI", 0.2, 0.08), w("对阵玩家", 0.4, 0.08)]);
        let mut cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.done_slots.extend(0..4);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());

        let mut s = WeeklyScenario::new();
        s.done_slots.extend(0..4);
        cfg.weekly.after_complete_module = "intl".to_string();
        assert_eq!(s.step(&list, &cfg), BotAction::Back);
        assert!(!s.should_stop());
        let hub = obs(vec![
            w("比赛", 0.15, 0.08), w("锦标赛", 0.2, 0.6),
            w("活动", 0.5, 0.6), w("我的联赛", 0.8, 0.6),
        ]);
        assert_eq!(s.step(&hub, &cfg), BotAction::Nothing);
        assert_eq!(s.take_handoff(), Some("intl".to_string()));
    }

    #[test]
    fn release_replay_weekly_completed_challenge_returns_instead_of_confirming() {
        let completed = || {
            let mut o = obs(vec![
                w("前往比赛", 0.10, 0.23), w("活动信息", 0.36, 0.36),
                w("完成挑战1", 0.40, 0.215), w("不要忘记从收件箱领取奖励哦。", 0.37, 0.26),
                w("进度", 0.37, 0.42), w("1/1", 0.37, 0.46), w("赛事等级", 0.37, 0.53),
                w("主要奖励", 0.68, 0.42), w("返回", 0.08, 0.93),
            ]);
            o.probes.has_pixels = true;
            o.probes.weekly_completed_challenge_checks = true;
            o
        };
        let cfg = AppConfig::default();
        for phase in [WkPhase::Flow, WkPhase::Settings, WkPhase::AtHome, WkPhase::LaunchReady] {
            let mut s = WeeklyScenario::new();
            s.set_phase(phase);
            s.seq.push(BotAction::Confirm);
            let home = completed();
            assert_eq!(classify_weekly(&home), WkScreen::EventHome);
            assert!(classify::verified_completed_challenge_home(&home));
            assert!(!is_main_reward_done(&home));
            assert_eq!(s.step(&home, &cfg), BotAction::Back.with_wait(650));
            assert!(s.done_slots().is_empty());
            assert_eq!(s.phase, WkPhase::CompletedChallengeReturn);
            assert!(s.seq.is_empty());
        }
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::Settings);
        s.challenge_active = Some(2);
        assert_eq!(s.step(&completed(), &cfg), BotAction::Back.with_wait(650));
        assert!(s.challenge_checked.contains(&2));
        assert!(s.done_slots().is_empty());
        assert_eq!(s.phase, WkPhase::CompletedChallengeReturn);

        for (idx, replacement) in [(2, "挑战1"), (3, "获得奖励"), (4, "目标"),
            (5, "0/1"), (5, "1/2"), (5, "0/0"), (5, "11"), (7, "等级奖励"), (8, "下一步")]
        {
            let mut o = completed();
            o.words[idx].text = replacement.into();
            assert!(!classify::verified_completed_challenge_home(&o), "{replacement}");
        }
        for case in 0..5 {
            let mut o = completed();
            match case {
                0 => o.probes.weekly_completed_challenge_checks = false,
                1 => o.evidence_stale = true,
                2 => o.mostly_black = true,
                3 => o.probes.unlabelled_popup_button = true,
                _ => o.words.push(w("距离下个奖励还差100点积分", 0.66, 0.43)),
            }
            assert!(!classify::verified_completed_challenge_home(&o), "{case}");
        }
    }

    fn challenge_completion_detail(number: &str) -> Observation {
        let mut o = obs(vec![
            w("前往比赛", 0.10, 0.23), w("活动信息", 0.36, 0.36),
            w(number, 0.40, 0.215), w("不要忘记从收件箱领取奖励哦。", 0.37, 0.26),
            w("进度", 0.37, 0.42), w("1/1", 0.37, 0.46), w("赛事等级", 0.37, 0.53),
            w("主要奖励", 0.68, 0.42), w("返回", 0.08, 0.93),
        ]);
        o.probes.has_pixels = true;
        o.probes.weekly_completed_challenge_checks = true;
        o
    }

    fn challenge_pair_list(left: Option<&str>, right: Option<&str>, checks: [bool; 2], focus_right: bool) -> Observation {
        let mut o = obs(vec![w("挑战清单", 0.05, 0.08), w("以1胜为目标", 0.08, 0.40),
            w("比赛次数上限:1", 0.08, 0.48), w("返回", 0.08, 0.93)]);
        for (i, id) in [left, right].into_iter().enumerate() {
            if let Some(id) = id {
                o.words.push(Word { h: 0.10, ..w(id, if i == 0 { 0.09 } else { 0.40 }, 0.23) });
            }
        }
        o.probes.has_pixels = true;
        o.probes.weekly_challenge_checks = checks;
        o.probes.weekly_challenge_first_focused = !focus_right;
        o.probes.weekly_challenge_second_focused = focus_right;
        o.probes.weekly_challenge_second_visible = true;
        o
    }

    #[test]
    fn weekly_loss_after_unread_number_rechecks_list_without_inventing_card_id() {
        let cfg = AppConfig::default();
        let right = challenge_pair_list(Some("01"), None, [true, false], true);
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeList);
        assert!(s.step(&right, &cfg).is_confirm());
        assert_eq!(s.step(&right, &cfg), BotAction::Wait(650));
        s.step(&loss_home(), &cfg);
        assert_eq!(s.challenge_probe, ChallengeProbe::Consumed);
        s.set_phase(WkPhase::LaunchReady);
        s.on_match_ended(&cfg);
        let mut stale = right.clone();
        stale.evidence_stale = true;
        assert!(!s.step(&stale, &cfg).is_confirm());
        let mut locked = right.clone();
        locked.probes.weekly_challenge_locks[1] = true;
        assert!(matches!(s.step(&locked, &cfg), BotAction::Wait(_)));
        assert!(s.step(&right, &cfg).is_confirm());
        assert_eq!(s.challenge_pending, None);
        assert!(!s.challenge_checked.contains(&2));
        for _ in 0..9 { assert!(!s.step(&right, &cfg).is_confirm()); }
        assert!(s.stop_requested && s.done_slots.is_empty());
    }

    #[test]
    fn weekly_fast_verified_first_card_skips_homing() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeList);
        let first = challenge_pair_list(Some("01"), Some("02"), [false, false], false);
        assert_eq!(s.step(&first, &cfg), BotAction::Confirm);
        assert!(s.seq.is_empty() && s.challenge_tried.is_empty());
        assert_eq!(s.challenge_pending, Some(1));
        assert_eq!(s.step(&first, &cfg), BotAction::Wait(800));
    }

    #[test]
    fn weekly_loss_checks_focus_locks_and_entry_once() {
        let cfg = AppConfig::default();
        let setup = || {
            let mut s = WeeklyScenario::new();
            s.challenge_active = Some(2);
            s.challenge_tried.extend([1, 2]);
            s.challenge_checked.insert(1);
            s.set_phase(WkPhase::LaunchReady);
            s.on_match_ended(&cfg);
            s
        };
        let list = challenge_pair_list(Some("01"), Some("02"), [true, false], true);
        for case in 0..6 {
            let mut s = setup();
            let mut blocked = list.clone();
            match case {
                0 => blocked.probes.weekly_challenge_locks[1] = true,
                1 => blocked.probes.weekly_challenge_first_focused = true,
                2 => blocked.probes.weekly_challenge_second_focused = false,
                3 => blocked.probes.unlabelled_popup_button = true,
                4 => blocked.words.retain(|w| w.text != "02"),
                _ => blocked.words.iter_mut().find(|w| w.text == "02").unwrap().text = "03".into(),
            }
            for _ in 0..6 {
                assert!(matches!(s.step(&blocked, &cfg), BotAction::Wait(_) | BotAction::Nothing));
            }
            assert!(s.stop_requested && s.done_slots.is_empty(), "case {case}");
        }
        let mut s = setup();
        let left = challenge_pair_list(Some("01"), Some("02"), [true, false], false);
        assert_eq!(s.step(&left, &cfg), BotAction::DpadRight.with_wait(650));
        assert!(s.step(&list, &cfg).is_confirm());
        for _ in 0..6 {
            assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_) | BotAction::Nothing));
        }
        assert!(s.stop_requested && s.done_slots.is_empty());
        let mut won = setup();
        let both = challenge_pair_list(Some("01"), Some("02"), [true, true], true);
        assert_eq!(won.step(&both, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(won.step(&both, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(won.step(&both, &cfg), BotAction::Back);
        assert!(won.done_slots.contains(&0));
    }

    #[test]
    fn r2_failed_challenge_never_repeats_back_or_confirms_a_locked_card() {
        let cfg = AppConfig::default();
        let mut detail = obs(vec![w("未能完成挑战2",0.40,0.215), w("前往比赛",0.1,0.22),
            w("试试提高球队实力,再试一次吧",0.39,0.27), w("返回",0.06,0.92),
            w("主要奖励",0.74,0.43), w("进度",0.38,0.43), w("1/1",0.38,0.48),
            w("活动信息",0.37,0.38), w("活动设置",0.29,0.93), w("比赛历史",0.06,0.42)]);
        detail.probes.has_pixels = true;
        detail.probes.league_go_match_focused = true;
        for phase in [WkPhase::Settings, WkPhase::LaunchReady, WkPhase::Flow] {
            let mut s = WeeklyScenario::new();
            s.challenge_checked.insert(1);
            s.set_phase(phase);
            assert!(s.step(&detail,&cfg).is_back());
            assert!(matches!(s.step(&detail,&cfg), BotAction::Wait(_)));
            let mut list = challenge_pair_list(Some("01"),Some("02"),[true,false],true);
            list.probes.weekly_challenge_locks[1] = true;
            assert!(matches!(s.step(&list,&cfg), BotAction::Wait(_)));
            list.probes.weekly_challenge_locks[1] = false;
            assert_eq!(s.step(&list,&cfg), BotAction::Confirm.with_wait(650));
            s.discard_frame_review();
            assert!(matches!(s.step(&list,&cfg), BotAction::Wait(_)));
            let mut loading = loss_home();
            loading.probes.corner_loading_verified = true;
            assert!(matches!(s.step(&loading,&cfg), BotAction::Wait(_)));
            assert!(s.failed_return.is_some());
            assert!(matches!(s.step(&loss_home(),&cfg), BotAction::Wait(_)));
            assert!(s.step(&loss_home(),&cfg).is_confirm());
            assert!(s.challenge_checked.contains(&1) && !s.challenge_checked.contains(&2));
            assert!(s.done_slots.is_empty());
        }
    }

    #[test]
    fn r2_retry_win_returns_to_events_when_both_stylised_numbers_are_unreadable() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        s.challenge_active = Some(2);
        s.on_match_ended(&cfg);
        assert!(s.step(&challenge_completion_detail("完成挑战2"), &cfg).is_back());
        let mut list = challenge_pair_list(None, None, [true, true], true);
        list.words.push(w("以1胜为目标", 0.39, 0.40));
        list.words.push(w("比赛次数上限:1", 0.39, 0.48));
        assert!(matches!(s.step(&list,&cfg), BotAction::Wait(_)));
        for _ in 0..2 {
            assert_eq!(s.step(&list,&cfg), BotAction::DpadRight.with_wait(650));
            assert!(s.done_slots.is_empty());
        }
        assert!(s.step(&list,&cfg).is_back());
        assert!(s.done_slots.contains(&0));
        let outer = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.58, 0.08)]);
        assert_eq!(s.step(&outer,&cfg), BotAction::Wait(800));
        assert_eq!(s.phase, WkPhase::Flow);
        assert!(!s.should_stop());
        for case in 0..6 {
            let mut t = WeeklyScenario::new();
            t.set_phase(WkPhase::ChallengeList);
            let mut frame = list.clone();
            match case {
                0 => frame.probes.weekly_challenge_third_visible = true,
                1 => frame.probes.weekly_challenge_checks[1] = false,
                2 => frame.probes.weekly_challenge_locks[1] = true,
                3 => frame.evidence_stale = true,
                4 => { frame.words.pop(); }
                _ => t.challenge_highest = 3,
            }
            assert_eq!(t.handle_completed_pair(&frame), None, "case {case}");
            assert!(t.done_slots.is_empty());
        }
    }

    #[test]
    fn v509_retreat_waits_through_blank_and_stale_frames() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeRetreat);
        let mut outer = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        outer.evidence_stale = true;
        for frame in [obs(vec![]), obs(vec![]), outer.clone(), loss_home()] {
            assert!(matches!(s.step(&frame, &cfg), BotAction::Wait(_)));
            assert_eq!(s.phase, WkPhase::ChallengeRetreat);
        }
        outer.evidence_stale = false;
        assert_eq!(s.step(&outer, &cfg), BotAction::Wait(800));
        assert_eq!(s.phase, WkPhase::Flow);
    }

    #[test]
    fn v509_split_score_and_false_positive() {
        let mut o = loss_home();
        o.words[4] = w("1", 0.74, 0.26);
        o.words.push(w("／1", 0.84, 0.26));
        assert!(challenge_progress_done(&o));
        o.words.pop();
        for text in ["11", "0/1", "1/", "1/0", "1/2", "1/1/2"] {
            o.words[4] = w(text, 0.80, 0.26);
            assert!(!challenge_progress_done(&o), "{text}");
        }
        o.words.push(w("1/1", 0.8, 0.31));
        o.words[4] = w("0/1", 0.8, 0.25);
        assert!(!challenge_progress_done(&o));
    }

    #[test]
    fn v509_rotation_keeps_six_left_moves_even_with_first_card_edge() {
        use crate::probes::WeeklyListFocus::AiCard;
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = AiCard;
        list.probes.weekly_list_card_edge = Some(0);
        let cfg = AppConfig::default();
        for slot in 0..=2 {
            let mut s = WeeklyScenario::new();
            s.slot_index = slot;
            for _ in 0..6 { assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft); }
            for _ in 0..slot {
                assert_eq!(s.step(&list, &cfg), BotAction::DpadRight);
                list.probes.weekly_list_card_edge = None;
            }
            assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
            assert!(s.slot_submitted.is_some());
            list.probes.weekly_list_card_edge = Some(0);
        }
    }


    #[test]
    fn v509_return_deadline_and_reset_need_a_complete_score() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeRetreat);
        s.retreat_started = Some(Instant::now() - Duration::from_secs(16));
        assert_eq!(s.step(&obs(vec![]), &cfg), BotAction::Nothing);
        assert!(s.should_stop());

        let mut s = WeeklyScenario::new();
        s.failed_return = Some((2, Instant::now()));
        let mut frame = loss_home();
        frame.words[4] = w("0/", 0.77, 0.26);
        assert!(matches!(s.step(&frame, &cfg), BotAction::Wait(_)));
        assert!(s.failed_return.is_some());
        frame.words[4] = w("0", 0.77, 0.26);
        frame.words.push(w("/1", 0.87, 0.26));
        assert!(matches!(s.step(&frame, &cfg), BotAction::Wait(_)));
        assert!(s.failed_return.is_none());
        assert!(s.step(&frame, &cfg).is_confirm());
    }


    #[test]
    fn v509_right_key_without_movement_never_confirms_the_first_card() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.slot_index = 1;
        let mut list = obs(vec![w("对阵AI",0.38,0.08), w("对阵玩家",0.59,0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        list.probes.weekly_list_card_edge = Some(0);
        for n in 1..=3 {
            for _ in 0..6 { assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft); }
            assert_eq!(s.step(&list, &cfg), BotAction::DpadRight);
            assert!(!s.step(&list, &cfg).is_confirm());
            assert_eq!(s.should_stop(), n == 3);
            assert!(s.slot_submitted.is_none());
        }
    }


    #[test]
    fn v509_weekly_reset_drops_previous_activity_slots() {
        let mut s = WeeklyScenario::new();
        s.done_slots.extend([0,1,2]);
        s.slot_index = 3;
        s.challenge_checked.extend([1,2]);
        s.reset();
        assert!(s.done_slots.is_empty() && s.challenge_checked.is_empty());
        assert_eq!(s.slot_index, 0);
    }


    #[test]
    fn v509_blank_after_popup_keeps_original_deadline() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let old = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(s.step(&old, &cfg), BotAction::Confirm);
        let mut blank = obs(vec![]);
        blank.probes.has_pixels = true;
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(9);
        assert_eq!(s.step(&blank, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn v509_settle_early_only_after_verified_ai_row() {
        let mut s = WeeklyScenario::new();
        let mut list = obs(vec![w("对阵AI",0.38,0.08), w("对阵玩家",0.59,0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        s.set_phase(WkPhase::ChallengeRetreat);
        assert_eq!(s.step(&list, &AppConfig::default()), BotAction::Wait(180));
        assert_eq!(s.step(&list, &AppConfig::default()), BotAction::DpadLeft);
    }


    fn loss_home() -> Observation {
        let mut o = obs(vec![w("前往比赛", 0.10, 0.23), w("完成的条件", 0.37, 0.22),
            w("以1胜为目标", 0.37, 0.26), w("胜场", 0.80, 0.22), w("0/1", 0.80, 0.26),
            w("主要奖励", 0.74, 0.43), w("进度", 0.38, 0.43), w("0/1", 0.38, 0.48),
            w("活动条件", 0.38, 0.63), w("比赛历史", 0.06, 0.42), w("1-2", 0.06, 0.51),
            w("返回", 0.06, 0.92), w("活动设置", 0.3, 0.92)]);
        o.probes.has_pixels = true;
        o.probes.league_go_match_focused = true;
        o
    }

    #[test]
    fn weekly_loss_restarts_on_focused_home_without_spending_last_match_attempts() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        s.challenge_active = Some(2);
        s.challenge_tried.extend([1, 2]);
        s.challenge_checked.insert(1);
        let home = loss_home();
        assert_eq!(classify_weekly(&home), WkScreen::EventHome);
        for _ in 0..3 {
            s.attempts = 3;
            s.on_match_ended(&cfg);
            let mut notice = home.clone();
            notice.words.push(w("未能完成挑战2", 0.4, 0.23));
            for frame in [&notice, &notice, &home] {
                assert!(s.step(frame, &cfg).is_confirm(), "retry on the same card");
            }
            assert!(!s.challenge_checked.contains(&2) && s.done_slots.is_empty());
        }
        for _ in 0..6 { s.step(&home, &cfg); }
        assert_ne!(s.phase, WkPhase::LaunchReady, "unchanged frames cannot renew attempts");
    }

    #[test]
    fn weekly_loss_reselects_only_played_unfinished_card_on_list_return() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let right = challenge_pair_list(Some("01"), Some("02"), [true, false], true);
        s.set_phase(WkPhase::ChallengeList);
        assert!(s.step(&right, &cfg).is_confirm());
        s.step(&loss_home(), &cfg);
        assert_eq!(s.challenge_active, Some(2));
        s.set_phase(WkPhase::LaunchReady);
        s.on_match_ended(&cfg);
        for _ in 0..3 {
            let a = s.step(&right, &cfg);
            if a.is_confirm() {
                assert_eq!(s.challenge_pending, Some(2));
                assert!(!s.stop_requested && s.done_slots.is_empty());
                return;
            }
            assert!(matches!(a, BotAction::Wait(_)), "unexpected {a:?}");
        }
        panic!("did not retry 02");
    }

    #[test]
    fn release_replay_weekly_01_02_resume_and_finish_complete_chain() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let first_done = challenge_completion_detail("完成挑战1");
        assert_eq!(s.step(&first_done, &cfg), BotAction::Back.with_wait(650));
        assert!(s.done_slots().is_empty(), "starting inside 01 must not finish outer event");
        let unlock = obs(vec![w("挑战2已解锁", 0.43, 0.40), w("OK", 0.45, 0.67)]);
        assert_eq!(classify_weekly(&unlock), WkScreen::ChallengeUnlockPopup);
        assert!(s.step(&unlock, &cfg).is_confirm());
        assert!(s.done_slots().is_empty());
        let next = challenge_pair_list(Some("01"), None, [true, false], false);
        assert_eq!(s.step(&next, &cfg), BotAction::Wait(200));
        assert_eq!(s.step(&next, &cfg), BotAction::DpadRight.with_wait(650));
        let right = challenge_pair_list(None, Some("02"), [true, false], true);
        assert!(s.step(&right, &cfg).is_confirm(), "enter incomplete 02, not return outer");
        assert!(s.done_slots().is_empty());

        let second_done = challenge_completion_detail("完成挑战2");
        assert_eq!(s.step(&second_done, &cfg), BotAction::Back.with_wait(650));
        assert!(s.done_slots().is_empty());
        let both = challenge_pair_list(Some("01"), None, [true, true], true);
        assert_eq!(s.step(&both, &cfg), BotAction::Wait(200));
        assert_eq!(s.step(&both, &cfg), BotAction::DpadRight.with_wait(650));
        let both_other_read = challenge_pair_list(None, Some("02"), [true, true], true);
        assert_eq!(s.step(&both_other_read, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(s.step(&both, &cfg), BotAction::Back);
        assert!(s.done_slots().contains(&0));
        let outer = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.58, 0.08)]);
        assert_eq!(s.step(&outer, &cfg), BotAction::Wait(800));
        assert_eq!(s.phase, WkPhase::Flow);
        assert!(!s.should_stop());
    }

    #[test]
    fn release_replay_weekly_two_checks_still_requires_real_tail() {
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::ChallengeList);
        let both = challenge_pair_list(Some("01"), None, [true, true], true);
        assert_eq!(s.handle_completed_pair(&both), Some(BotAction::DpadRight.with_wait(650)));
        let third = challenge_pair_list(Some("02"), Some("03"), [true, false], true);
        assert_eq!(s.handle_completed_pair(&third), None);
        assert!(s.done_slots().is_empty());
        assert_eq!(s.handle_challenge_list(WkScreen::ChallengeList, MenuScreen::Unknown, &third), Some(BotAction::Confirm));
        assert_eq!(s.challenge_pending, Some(3));

        for case in 0..6 {
            let mut t = WeeklyScenario::new();
            t.set_phase(WkPhase::ChallengeList);
            let mut frame = both.clone();
            match case {
                0 => frame.probes.weekly_challenge_third_visible = true,
                1 => frame.probes.weekly_challenge_checks[1] = false,
                2 => frame.probes.weekly_challenge_locks[1] = true,
                3 => frame.evidence_stale = true,
                4 => frame.probes.unlabelled_popup_button = true,
                _ => t.challenge_highest = 3,
            }
            assert_eq!(t.handle_completed_pair(&frame), None, "case {case}");
            assert!(t.done_slots().is_empty());
        }
        // Starting directly with both complete and the left card selected.
        let cfg = AppConfig::default();
        let mut t = WeeklyScenario::new();
        let left = challenge_pair_list(Some("01"), None, [true, true], false);
        assert_eq!(t.step(&left, &cfg), BotAction::Wait(800));
        assert_eq!(t.step(&left, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(t.step(&both, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(t.step(&both, &cfg), BotAction::DpadRight.with_wait(650));
        assert_eq!(t.step(&both, &cfg), BotAction::Back);
    }

    #[test]
    fn release_replay_weekly_readable_02_uses_direct_right_from_completed_01() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let list = challenge_pair_list(Some("01"), Some("02"), [true, false], false);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(650));
        let right = challenge_pair_list(Some("01"), Some("02"), [true, false], true);
        assert_eq!(s.step(&right, &cfg), BotAction::Confirm);
        assert!(s.done_slots().is_empty());
    }

    fn event_reward_home(next: &str, amount_width: f32, green: bool) -> Observation {
        let mut o = obs(vec![
            w("前往比赛", 0.15, 0.20), w("总活动积分", 0.37, 0.20),
            w("距离下个奖励还差910点积分", 0.67, 0.41),
            Word { w: amount_width, ..w(next, 0.73, 0.49) },
        ]);
        o.probes.weekly_main_reward_green_check = green;
        o
    }

    #[test]
    fn event_home_retires_only_for_a_fresh_main_check_and_exact_right_side_100_gp() {
        let cfg = AppConfig::default();
        for (reward, width, green, completed) in [
            ("100 GP", 0.049, true, true), ("１００ ＧＰ", 0.049, true, true),
            ("99 GP", 0.049, true, false), ("101 GP", 0.049, true, false),
            ("２００ ＧＰ", 0.049, true, false), ("４９９ ＧＰ", 0.049, true, false),
            ("100 点积分", 0.049, true, false),
            ("500 GP", 0.049, true, false), ("10,000 GP", 0.070, true, false),
            ("100 GP", 0.070, true, false), ("1,000 GP", 0.049, true, false),
            ("随机位置代币×1", 0.095, true, false), ("随机技巧代币×1", 0.095, true, false),
            ("100 GP", 0.049, false, false),
        ] {
            let mut o = event_reward_home(reward, width, green);
            o.words[2].text = if completed { "距离下个奖励还差760点积分" }
                else { "距离下个奖励还差100点积分" }.into();
            if !completed {
                o.words.push(w("获得的主要奖励", 0.67, 0.59));
                o.words.push(Word { w: 0.049, ..w("100 GP", 0.73, 0.66) });
                o.words.push(Word { w: 0.049, ..w("100 GP", 0.23, 0.49) });
            }
            assert_eq!(is_main_reward_done(&o), completed, "{reward} green={green}");
            let mut s = WeeklyScenario::new();
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(800));
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(600));
            if completed { assert_eq!(s.step(&o, &cfg), BotAction::Wait(150)); }
            assert_eq!(s.step(&o, &cfg), if completed { BotAction::Back } else { BotAction::PressX });
            assert_eq!(s.done_slots().contains(&0), completed);
        }
        let mut fragmented = event_reward_home("100", 0.022, true);
        fragmented.words.push(Word { w: 0.018, ..w("GP", 0.758, 0.492) });
        assert!(is_main_reward_done(&fragmented));
        fragmented.words.push(Word { w: 0.020, ..w("1,", 0.716, 0.49) });
        assert!(!is_main_reward_done(&fragmented), "must not take a subset of the amount row");
        let mut stale = event_reward_home("100 GP", 0.049, true);
        stale.evidence_stale = true;
        assert!(!is_main_reward_done(&stale));
        stale.evidence_stale = false;
        stale.mostly_black = true;
        assert!(!is_main_reward_done(&stale));
    }

    #[test]
    fn weekly_own_screens_suppress_popup_brain() {
        let s = WeeklyScenario::new();
        let events_list = obs(vec![
            w("对阵AI", 0.2, 0.08),
            w("对阵玩家", 0.4, 0.08),
            w("进入", 0.2, 0.6),
            w("返回", 0.1, 0.9),
        ]);
        assert!(s.suppress_popup_brain(&events_list));

        let event_intro = obs(vec![w("进入", 0.8, 0.5), w("详情", 0.8, 0.6)]);
        assert!(s.suppress_popup_brain(&event_intro));

        let generic_popup = obs(vec![w("OK", 0.5, 0.7)]);
        assert!(!s.suppress_popup_brain(&generic_popup));
    }

    #[test]
    fn release_replay_weekly_reward_conflict_never_retires() {
        let cfg = AppConfig::default();
        let done = event_reward_home("100 GP", 0.049, true);
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        s.review_frame(&done, false, &mut |_| panic!("stale crop"));
        assert!(!s.needs_frame_review());
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        for i in 1..=3 {
            s.review_frame(&done, true, &mut |_| Some("1,000 GP".into()));
            let action = s.step(&done, &cfg);
            assert_eq!(action, if i == 3 { BotAction::Nothing } else { BotAction::Wait(150) });
            assert!(s.done_slots().is_empty());
        }
        assert!(s.should_stop());
        s.reset();
        assert!(!s.needs_frame_review());
        let mut tiny = event_reward_home("100 GP", 0.049, true);
        tiny.words[2].text = "距离下个奖助还差910点积分".into();
        assert!(is_main_reward_done(&tiny));
        tiny.words[2].text = "距离下个奖助".into();
        assert!(!is_main_reward_done(&tiny));
        for bad in ["0 GP", "000 GP", "050 GP"] {
            assert!(!is_main_reward_done(&event_reward_home(bad, 0.049, true)));
        }
    }

    #[test]
    fn launch_and_queued_launch_recheck_the_same_verified_reward_gate() {
        let cfg = AppConfig::default();
        let mut done = event_reward_home("100 GP", 0.049, true);
        done.probes.has_pixels = true;
        done.probes.league_go_match_focused = true;
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        assert_eq!(s.step(&done, &cfg), BotAction::Back);
        assert_eq!(s.phase, WkPhase::Retreating);
        assert!(s.done_slots().contains(&0));

        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.seq.align_launch(0, 1), BotAction::DpadUp);
        s.seq_screen = Some((WkScreen::EventHome, MenuScreen::Unknown));
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(350));
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        assert_eq!(s.step(&done, &cfg), BotAction::Back);
        assert!(s.done_slots().contains(&0));

        let mut pending = event_reward_home("10,000 GP", 0.070, true);
        pending.probes.has_pixels = true;
        pending.probes.league_go_match_focused = true;
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&pending, &cfg), BotAction::Confirm);
        assert!(s.done_slots().is_empty());
    }

    #[test]
    fn launch_ready_retires_team_effort_when_activity_completed() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        s.set_phase(WkPhase::LaunchReady);
        let mut o = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            w("活动已完成", 0.6, 0.5),
        ]);
        o.probes.has_pixels = true;
        o.probes.league_go_match_focused = true;
        assert_eq!(s.step(&o, &cfg), BotAction::Back);
        assert_eq!(s.phase, WkPhase::Retreating);
        assert!(s.done_slots().contains(&0));
    }

    #[test]
    fn r1_team_effort_deduplicates_single_100gp_and_requires_two_distinct_boxes() {
        let word_box = |text: &str, x: f32, y: f32, w: f32, h: f32| crate::Word {
            text: text.to_string(),
            x,
            y,
            w,
            h,
            score: 0.96,
        };
        // 1) 单处 (0.55, 0.60, 0.09, 0.04) 即使与拆分 "100"+"GP" / 重叠框同时出现也不重复计数。
        let single_with_split = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            word_box("100", 0.55, 0.60, 0.045, 0.04),
            word_box("GP", 0.595, 0.60, 0.045, 0.04),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
        ]);
        assert!(!super::is_activity_completed(&single_with_split));

        // 2) 区域外干扰 (cx <= 0.35 或 cy <= 0.50) 不计入。
        let out_of_region = obs(vec![
            word_box("100 GP", 0.20, 0.60, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.40, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
        ]);
        assert!(!super::is_activity_completed(&out_of_region));

        // 3) 两处空间独立框 (y=0.60 与 y=0.72) 触发双框兜底完成。
        let two_distinct = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.72, 0.09, 0.04),
        ]);
        assert!(super::is_activity_completed(&two_distinct));

        // 4) 空白与明确完成文案。
        assert!(!super::is_activity_completed(&obs(vec![])));
        assert!(super::is_activity_completed(&obs(vec![w("收件箱领取奖励", 0.6, 0.5)])));
    }


#[test]
fn release_replay_weekly_workshop_exit_is_only_entry_navigation() {
    let mut s=WeeklyScenario::new();
    assert!(s.permits_unrelated_submenu_exit());
    for phase in [WkPhase::IntroPopups,WkPhase::AtHome,WkPhase::Settings,
        WkPhase::LevelDropdown,WkPhase::LaunchReady,WkPhase::MatchPlanSetup,
        WkPhase::Retreating,WkPhase::ChallengeList,WkPhase::CompletedChallengeReturn,
        WkPhase::ChallengeRetreat,WkPhase::Handoff] {
        s.set_phase(phase);
        assert!(!s.permits_unrelated_submenu_exit(),"{phase:?}");
    }
}

fn clipped_weekly_stadium_preview() -> Observation {
    let word = |text: &str, x, y, w| crate::Word {
        text: text.into(), x, y, w, h: 0.025, score: 0.9,
    };
    let mut obs = Observation { words: vec![
        word("Club A", 0.25, 0.08, 0.18),
        word("Club B", 0.25, 0.15, 0.25),
        word("Stadium", 0.25, 0.22, 0.08),
        word("球场", 0.55, 0.92, 0.04),
        word("步", 0.89, 0.92, 0.02),
    ], ..Default::default() };
    obs.probes.has_pixels = true;
    obs.probes.blue_advance_button = true;
    obs.probes.pre_match_stadium_footer_layout = true;
    obs.probes.pitch_share = 0.11333;
    obs.detects.push(crate::Detect { c: 2, s: 0.796875, x: 0.7779297, y: 0.8996528,
        w: 0.1894531, h: 0.0673611 });
    assert_eq!(classify_weekly(&obs), WkScreen::None);
    assert!(matches!(classify_menu(&obs), MenuScreen::HasConfirm | MenuScreen::Unknown));
    obs
}

fn expired_weekly_difficulty(modal: bool, phase: WkPhase) -> WeeklyScenario {
    let mut scenario = WeeklyScenario::new();
    scenario.set_phase(phase);
    scenario.difficulty_active = true;
    if modal {
        scenario.difficulty_modal_submitted = true;
        scenario.difficulty_modal_deadline = Some(Instant::now());
    } else {
        scenario.difficulty_submit_deadline = Some(Instant::now());
    }
    scenario
}

#[test]
fn release_replay_weekly_difficulty_accepts_verified_stadium_after_deadline() {
    let cfg = AppConfig::default();
    let obs = clipped_weekly_stadium_preview();
    for phase in [WkPhase::Flow, WkPhase::ChallengeList, WkPhase::IntroPopups, WkPhase::LaunchReady] {
        for modal in [false, true] {
            let mut s = expired_weekly_difficulty(modal, phase);
            if phase == WkPhase::ChallengeList {
                s.challenge_pending = Some(2);
            }
            let reached = s.ui_transition_reached(&obs);
            let action = s.step(&obs, &cfg);
            assert_eq!(action, BotAction::Confirm, "{phase:?}/{modal}: {:?}", s.stop_reason());
            assert!(reached, "input review must recognize the same verified destination");
            assert!(!s.should_stop());
            assert!(s.difficulty_submit_deadline.is_none());
            assert!(!s.difficulty_modal_submitted && !s.difficulty_active);
            if phase == WkPhase::ChallengeList {
                assert_eq!(s.challenge_active, Some(2));
                assert!(s.challenge_tried.contains(&2));
                assert_eq!(s.phase, WkPhase::Flow);
            }
        }
    }
}

#[test]
fn release_replay_weekly_difficulty_stadium_rejects_unsafe_or_unowned_frames() {
    let cfg = AppConfig::default();
    let obs = clipped_weekly_stadium_preview();
    for modal in [false, true] {
        for variant in 0..9 {
            let mut bad = obs.clone();
            match variant {
                0 => bad.evidence_stale = true,
                1 => bad.probes.corner_loading_verified = true,
                2 => bad.probes.dialog_panel_on_black = true,
                3 => bad.probes.unlabelled_popup_button = true,
                4 => bad.probes.pre_match_stadium_footer_layout = false,
                5 => bad.replace_words(bad.words[..1].to_vec()),
                6 => bad = bad.with_additional_words([w("购买", 0.45, 0.48)]),
                7 => bad.popup_buttons.push(crate::popup_brain::PopupButton {
                    label: "unknown".into(), is_confirm: false, center_x: 0.5,
                    center_y: 0.6, w: 0.05, h: 0.03, luma: 180, accent: 0.9,
                }),
                _ => bad.probes.blue_advance_button = false,
            }
            let mut s = expired_weekly_difficulty(modal, WkPhase::Flow);
            assert!(!s.ui_transition_reached(&bad), "unsafe {variant}/{modal}");
            assert!(!s.step(&bad, &cfg).is_confirm(), "unsafe {variant}/{modal}");
        }
    }
    // A weak corner hint alone must not defeat independently verified layout.
    let mut weak_spinner = obs.clone();
    weak_spinner.probes.corner_loading_spinner = true;
    let mut pending = expired_weekly_difficulty(true, WkPhase::Flow);
    assert!(pending.ui_transition_reached(&weak_spinner));
    assert_eq!(pending.step(&weak_spinner, &cfg), BotAction::Confirm);

    let mut unowned = WeeklyScenario::new();
    assert!(!unowned.ui_transition_reached(&obs));
    assert!(!unowned.step(&obs, &cfg).is_confirm());
}

#[test]
fn navigation_recovers_weekly_loading_without_duplicate_input() {
    let cfg = AppConfig::default();
    for modal in [false, true] {
        let mut s = expired_weekly_difficulty(modal, WkPhase::Flow);
        let mut page = clipped_weekly_stadium_preview();
        page.probes.corner_loading_verified = true;
        for _ in 0..3 {
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(300));
            assert!(!s.should_stop());
        }
        let mut unknown = Observation::default();
        unknown.probes.has_pixels = true;
        assert!(matches!(s.step(&unknown, &cfg), BotAction::Wait(_)));
        assert!(!s.should_stop());
        page.probes.corner_loading_verified = false;
        assert!(s.step(&page, &cfg).is_confirm());
    }
}

#[test]
fn navigation_recovers_delayed_right_by_relocating_the_same_card() {
    let cfg = AppConfig::default();
    let mut s = WeeklyScenario::new();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    list.probes.weekly_card_green_checks = [true; 4];
    set_list_position(&mut list, 0, 5);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
    // A real receipt may arrive on the last allowed observation; give it the
    // normal second frame for settling, not an immediate stop or extra Right.
    let mut late = WeeklyScenario::new();
    let mut late_list = list.clone();
    assert_eq!(late.step(&late_list, &cfg), BotAction::DpadRight.with_wait(180));
    for _ in 0..11 { assert_eq!(late.step(&late_list, &cfg), BotAction::Wait(220)); }
    set_list_position(&mut late_list, 1, 5);
    assert_eq!(late.step(&late_list, &cfg), BotAction::Wait(220));
    assert_eq!(late.step(&late_list, &cfg), BotAction::DpadRight.with_wait(180));
    assert!(!late.should_stop());
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_position(&mut list, 1, 5);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_position(&mut list, 0, 5);
    for index in 1..=3 {
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        set_list_position(&mut list, index, 5);
        if index == 3 {
            list.probes.weekly_card_green_checks = [true, true, false, false];
        }
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    }
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 3);
    assert_eq!(s.done_slots().len(), 3);
}

#[test]
fn v516_weekly_four_to_six_cards_reanchor_on_missing_position_once() {
    for total in 4..=6 {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        s.done_slots.extend(0..total as i32 - 1);
        set_list_position(&mut list, 0, total);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        list.probes.weekly_list_position = None;
        for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        for index in 0..total {
            set_list_position(&mut list, index, total);
            if index > 0 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
            if index + 1 == total { break; }
            assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        }
        assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
        assert_eq!(s.slot_index(), total as i32 - 1);
        assert!(s.final_card_submitted.is_none());
        assert_eq!(s.done_slots().len(), total - 1);
        s.slot_submitted = None;
        assert_eq!(s.retire_completed_event(), BotAction::Back);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::DpadLeft.with_wait(180));
        assert_eq!(s.final_card_submitted, Some(total as i32 - 1));
    }
}

#[test]
fn v516_late_activity_motion_cannot_use_stale_frames_or_renew_forever() {
    let cfg = AppConfig::default();
    let mut s = WeeklyScenario::new();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    s.done_slots.extend(0..3);
    set_list_position(&mut list, 0, 5);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
    set_list_position(&mut list, 1, 5);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    list.evidence_stale = true;
    assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_)));
    list.evidence_stale = false;
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_position(&mut list, 0, 5);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    list.probes.weekly_list_position = None;
    for _ in 0..11 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert!(s.should_stop());
    assert_eq!(s.done_slots().len(), 3);
}

#[test]
fn handoff_log_premature_edge_continues_to_fifth_card_then_finishes() {
    let mut s = WeeklyScenario::new();
    let cfg = AppConfig::default();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    list.probes.weekly_card_green_checks = [true, true, true, false];
    s.done_slots.extend([0, 1, 2, 3]);
    s.slot_index = 4;
    // Simulate returning to card 3 after retiring it, with premature edge Some(3).
    set_list_card(&mut list, 2, 3, Some(3), Some(2));
    s.entered_card = Some((3, list.probes.weekly_list_position.unwrap(), list.probes.weekly_list_neighbor_art));
    s.verified_done_cards.insert(3, (list.probes.weekly_list_position.unwrap(), list.probes.weekly_list_neighbor_art));
    // Must NOT stop on premature Some(3); must test Right.
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    // Real card 5 exists and is green; probe Right to confirm it's the actual last card.
    set_list_card(&mut list, 2, 4, Some(3), Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 4);
    assert_eq!(s.final_card_submitted, Some(4));
    assert!(!s.should_stop());
    s.slot_submitted = None;
    assert_eq!(s.retire_completed_event(), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
    // Right wall was already proven; return left immediately to card 0.
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert_eq!(s.done_slots().len(), 5);
    assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
}

#[test]
fn handoff_log_real_four_cards_reuses_verified_receipt_and_returns_to_first() {
    let mut s = WeeklyScenario::new();
    let cfg = AppConfig::default();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    list.probes.weekly_card_green_checks = [true, true, true, false];
    s.done_slots.extend([0, 1, 2]);
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    set_list_card(&mut list, 1, 1, None, None);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    set_list_card(&mut list, 2, 2, None, Some(1));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    // Edge probe missing (None) on real unfinished card 4.
    list.probes.weekly_card_green_checks = [true, true, false, false];
    set_list_card(&mut list, 2, 3, None, Some(2));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    s.slot_submitted = None;
    assert_eq!(s.retire_completed_event(), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
    // Probe Right; wall proven without re-entering card 4!
    set_list_card(&mut list, 2, 3, Some(3), Some(2));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.final_card_submitted, Some(3));
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert_eq!(s.done_slots().len(), 4);
    assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
}

#[test]
fn handoff_seven_cards_and_missing_edge_verify_last_and_return_to_first() {
    let total = 7usize;
    let mut s = WeeklyScenario::new();
    let cfg = AppConfig::default();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    // Mixed week: slots 0..=2 green, slot 3 green (skipped), slot 4 unfinished (entered),
    // slot 5 green (skipped), slot 6 green (actual last, entered once).
    list.probes.weekly_card_green_checks = [true, true, true, false];
    for index in 0..=3 {
        let edge = if index == 0 { Some(0) } else { None };
        set_list_card(&mut list, index.min(2), index as u8, edge, (index.min(2) == 2).then_some(index.saturating_sub(1) as u8));
        if index > 0 { assert_eq!(s.step(&list, &cfg), BotAction::Wait(220)); }
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    }
    // Card 4 arrives unfinished; card 3 is skipped automatically.
    list.probes.weekly_card_green_checks = [true, true, false, false];
    set_list_card(&mut list, 2, 4, None, Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 4);
    assert!(s.done_slots().contains(&3));
    s.slot_submitted = None;
    assert_eq!(s.retire_completed_event(), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
    // Direct Right from card 4 to card 5 (green).
    list.probes.weekly_card_green_checks = [true, true, true, false];
    set_list_card(&mut list, 2, 4, None, Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    set_list_card(&mut list, 2, 5, None, Some(4));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    // Card 6 arrives green; card 5 is skipped automatically.
    set_list_card(&mut list, 2, 6, None, Some(5));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 6);
    assert_eq!(s.final_card_submitted, Some(6));
    assert!(s.done_slots().contains(&5));
    s.slot_submitted = None;
    assert_eq!(s.retire_completed_event(), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
    // Return 6 steps left across 7 cards, with a false Some(0) on card 1 and missing edge on card 0.
    for idx in (1..total).rev() {
        let false_edge = (idx == 1).then_some(0);
        set_list_card(&mut list, idx.min(2), idx as u8, false_edge, None);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    }
    set_list_card(&mut list, 0, 0, None, None);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert_eq!(s.done_slots().len(), total);
    assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
}

#[test]
fn handoff_similar_adjacent_cards_and_swallowed_right_do_not_stop_early() {
    let mut s = WeeklyScenario::new();
    let cfg = AppConfig::default();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
    s.done_slots.extend([0, 1, 2, 3]);
    s.slot_index = 4;
    // Card 3 and card 4 share identical artwork (card_id = 3), only neighbor shifted (1 -> 2).
    set_list_card(&mut list, 2, 3, None, Some(1));
    s.entered_card = Some((3, list.probes.weekly_list_position.unwrap(), list.probes.weekly_list_neighbor_art));
    s.verified_done_cards.insert(3, (list.probes.weekly_list_position.unwrap(), list.probes.weekly_list_neighbor_art));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    // Simulate stale frames during wait: must NOT count as wall.
    list.evidence_stale = true;
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    list.evidence_stale = false;
    // First Right swallowed (unchanged 2 frames -> controlled retry #1).
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    // Retry succeeds; card 4 has same art but neighbor shifted from 1 to 2!
    set_list_card(&mut list, 2, 3, None, Some(2));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 4);
    assert!(!s.should_stop());
}

#[test]
fn handoff_queued_first_card_aborts_when_homing_reveals_green_check() {
    use crate::probes::WeeklyListFocus::{AiCard, AiTab};
    let cfg = AppConfig::default();

    // Case A (02:48:15-02:48:16): AiTab -> DpadDown -> first AiCard has edge=None, then edge=Some(0) with green checks.
    let mut s = WeeklyScenario::new();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = AiTab;
    assert_eq!(s.step(&list, &cfg), BotAction::DpadDown.with_wait(500));
    list.probes.weekly_list_focus = AiCard;
    set_list_card(&mut list, 0, 0, None, None);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
    assert!(s.slot_press_queued);
    // Next tick reveals edge=Some(0) and green checks on cards 0..=2.
    set_list_card(&mut list, 0, 0, Some(0), None);
    list.probes.weekly_card_green_checks = [true, true, true, false];
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    assert!(!s.slot_press_queued);
    assert_eq!(s.slot_index(), 3);
    assert_eq!(s.done_slots().len(), 3);

    // Case B (02:18:40): starts on AiCard at card 4 (edge=Some(3)), drains DpadLeft to card 0 (edge=Some(0)).
    let mut s = WeeklyScenario::new();
    set_list_card(&mut list, 2, 4, Some(3), Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
    assert!(s.slot_press_queued);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
    assert!(!s.slot_press_queued);
    assert_eq!(s.slot_index(), 3);
    assert_eq!(s.done_slots().len(), 3);

    // Case C (negative): card 0 without green check must NOT abort and must still confirm card 0.
    let mut s = WeeklyScenario::new();
    set_list_card(&mut list, 0, 0, None, None);
    list.probes.weekly_card_green_checks = [false, true, true, false];
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
    assert!(s.slot_press_queued);
    set_list_card(&mut list, 0, 0, Some(0), None);
    for _ in 0..5 {
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
    }
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 0);
    assert!(s.done_slots().is_empty());
}

#[test]
fn handoff_five_all_green_cards_enters_only_actual_last_card() {
    use crate::probes::WeeklyListFocus::{AiCard, AiTab};
    let cfg = AppConfig::default();
    let mut s = WeeklyScenario::new();
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = AiTab;
    list.probes.weekly_card_green_checks = [true, true, true, false];

    let mut confirms = Vec::new();
    let mut record = |sc: &WeeklyScenario, act: &BotAction| {
        if act.is_confirm() {
            confirms.push(sc.slot_index());
        }
    };

    let a = s.step(&list, &cfg);
    record(&s, &a);
    assert_eq!(a, BotAction::DpadDown.with_wait(500));

    list.probes.weekly_list_focus = AiCard;
    set_list_card(&mut list, 0, 0, None, None);
    let a = s.step(&list, &cfg);
    record(&s, &a);
    assert_eq!(a, BotAction::DpadLeft);

    set_list_card(&mut list, 0, 0, Some(0), None);
    let a = s.step(&list, &cfg);
    record(&s, &a);
    assert_eq!(a, BotAction::DpadRight.with_wait(180));

    for idx in 1..=4 {
        let edge = (idx == 4).then_some(3);
        let col = idx.min(2);
        let neigh = (col == 2).then_some((idx - 1) as u8);
        set_list_card(&mut list, col, idx as u8, edge, neigh);
        let a = s.step(&list, &cfg);
        record(&s, &a);
        assert_eq!(a, BotAction::Wait(220));
        let a = s.step(&list, &cfg);
        record(&s, &a);
        assert_eq!(a, BotAction::DpadRight.with_wait(180));
    }

    // Card 4 hits physical right wall; Confirm is sent ONLY for slot 4.
    let a = drive_right_wall_unchanged(&mut s, &list, &cfg);
    record(&s, &a);
    assert_eq!(a, BotAction::Confirm);
    assert_eq!(confirms, vec![4]);
    assert_eq!(s.final_card_submitted, Some(4));

    s.slot_submitted = None;
    assert_eq!(s.retire_completed_event(), BotAction::Back);
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
    for idx in (1..=4).rev() {
        set_list_card(&mut list, idx.min(2), idx as u8, (idx == 4).then_some(3), (idx >= 2).then_some((idx - 1) as u8));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    }
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert_eq!(s.done_slots().len(), 5);
    assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));

    // Single-frame green-check flicker on card 4 must NOT skip card 4.
    let mut f = WeeklyScenario::new();
    let mut flist = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    flist.probes.has_pixels = true;
    flist.probes.weekly_list_focus = AiCard;
    flist.probes.weekly_card_green_checks = [true, true, true, false];
    f.done_slots.extend([0, 1, 2]);
    f.slot_index = 3;
    set_list_card(&mut flist, 2, 2, None, Some(1));
    assert_eq!(f.step(&flist, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_card(&mut flist, 1, 1, None, None);
    assert_eq!(f.step(&flist, &cfg), BotAction::DpadLeft.with_wait(180));
    set_list_card(&mut flist, 0, 0, Some(0), None);
    assert_eq!(f.step(&flist, &cfg), BotAction::DpadRight.with_wait(180));
    set_list_card(&mut flist, 1, 1, None, None);
    assert_eq!(f.step(&flist, &cfg), BotAction::Wait(220));
    assert_eq!(f.step(&flist, &cfg), BotAction::DpadRight.with_wait(180));
    set_list_card(&mut flist, 2, 2, None, Some(1));
    assert_eq!(f.step(&flist, &cfg), BotAction::Wait(220));
    assert_eq!(f.step(&flist, &cfg), BotAction::DpadRight.with_wait(180));
    // First settling frame flickers green=true, second frame shows green=false -> must Confirm card 3.
    set_list_card(&mut flist, 2, 3, None, Some(2));
    flist.probes.weekly_card_green_checks = [true, true, true, false];
    assert_eq!(f.step(&flist, &cfg), BotAction::Wait(220));
    flist.probes.weekly_card_green_checks = [true, true, false, false];
    assert_eq!(f.step(&flist, &cfg), BotAction::Confirm);
    assert_eq!(f.slot_index(), 3);
}

#[test]
fn handoff_audit_resets_waits_retried_aligns_slot_and_guards_first_card_art() {
    use crate::probes::WeeklyListFocus::AiCard;
    let cfg = AppConfig::default();

    // (a) final_card_waits resets on mark_slot_verified_done and on finish_from_last_card progress.
    let mut s = WeeklyScenario::new();
    s.slot_index = 4;
    s.final_card_waits = 9;
    s.mark_slot_verified_done();
    assert_eq!(s.final_card_waits, 0);
    s.final_card_submitted = Some(4);
    s.done_slots.extend(0..=4);
    s.final_card_waits = 10;
    let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
    list.probes.has_pixels = true;
    list.probes.weekly_list_focus = AiCard;
    set_list_card(&mut list, 2, 4, Some(3), Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
    assert_eq!(s.final_card_waits, 0);

    // (b) Right-wall drift aligns slot_index to tail.index even when verified_done_cards had old art.
    let mut s = WeeklyScenario::new();
    s.done_slots.extend(0..=4);
    s.slot_index = 5;
    s.tail.index = 4;
    let old_pos = crate::probes::WeeklyListPosition { column: 2, art: [0; 24] };
    s.verified_done_cards.insert(4, (old_pos, None));
    set_list_card(&mut list, 2, 5, Some(3), Some(4));
    s.tail.from = Some((list.probes.weekly_list_position.unwrap(), list.probes.weekly_list_neighbor_art));
    assert_eq!(drive_right_wall_unchanged(&mut s, &list, &cfg), BotAction::Confirm);
    assert_eq!(s.slot_index(), 4);
    assert_eq!(s.final_card_submitted, Some(4));
    assert!(!s.done_slots().contains(&4));

    // (c) tail.retried resets after green-skipping a middle card.
    let mut s = WeeklyScenario::new();
    s.done_slots.extend(0..3);
    s.slot_index = 3;
    s.tail.index = 3;
    s.tail.retried = true;
    s.tail.green_skip_slot = Some(3);
    let from_pos = crate::probes::WeeklyListPosition { column: 2, art: [3u8.wrapping_mul(30); 24] };
    s.tail.from = Some((from_pos, Some([2u8.wrapping_mul(30); 24])));
    list.probes.weekly_card_green_checks = [true, true, false, false];
    set_list_card(&mut list, 2, 4, None, Some(3));
    assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
    assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    assert!(!s.tail.retried);
    assert_eq!(s.slot_index(), 4);

    // (d) wall_first rejects swallowed DpadLeft at column 0 when card art != first_card_art.
    let mut s = WeeklyScenario::new();
    s.done_slots.extend(0..=4);
    s.slot_index = 4;
    s.final_card_submitted = Some(4);
    s.first_card_art = Some(crate::probes::WeeklyListPosition { column: 0, art: [0; 24] });
    set_list_card(&mut list, 0, 2, None, None);
    for _ in 0..5 {
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        assert!(!s.should_stop());
    }
    set_list_card(&mut list, 0, 0, Some(0), None);
    assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
    assert_eq!(s.stop_reason.as_deref(), Some(WEEKLY_COMPLETED_STOP_REASON));
}
