    use super::is_weekly_residual;
    use super::MyLeagueScenario;
    use crate::Scenario;
    use crate::{Observation, Word};

    fn w(text: &str) -> Word {
        Word {
            text: text.to_string(),
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.05,
            score: 0.9,
        }
    }

    fn obs(texts: &[&str]) -> Observation {
        Observation {
            words: texts.iter().map(|t| w(t)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn weekly_home_is_residual() {
        // 用户实机：周活动主页（顶部两个页签 + 活动卡名）被判成联赛页，
        // 必须认成别家残留页才会 B 退。
        assert!(is_weekly_residual(&obs(&[
            "对阵AI",
            "对阵玩家",
            "Team Effort",
            "阵容挑战",
        ])));
        assert!(is_weekly_residual(&obs(&["对阵AI", "巡回活动"])));
    }

    #[test]
    fn league_home_is_not_residual() {
        // 我的联赛主页：有「前往比赛/排名/赛程表/比赛记录」，绝不能被踢回主页。
        assert!(!is_weekly_residual(&obs(&[
            "前往比赛",
            "排名",
            "赛程表",
            "比赛记录",
            "最近5场比赛"
        ])));
        // 只有「前往比赛」的过渡页同理。
        assert!(!is_weekly_residual(&obs(&["前往比赛"])));
        assert!(!is_weekly_residual(&obs(&[])));
    }

    #[test]
    fn is_at_menu_on_league_home_words() {
        // P1-4：C# `isHome` = LeaguePage 且含“前往比赛”/“下个赛季”。
        let s = MyLeagueScenario::new();
        assert!(s.is_at_menu(&obs(&["前往比赛"])));
        assert!(s.is_at_menu(&obs(&["下个赛季"])));
        assert!(!s.is_at_menu(&obs(&["排名", "赛程表"])));
    }

    #[test]
    fn main_menu_carousel_banner_is_not_weekly_residual() {
        // 实机日志 bot-20261207-021933-9068.yml：主菜单轮播横幅含「结束倒数 /
        // Championship Club Event / 好友对战活动 / 排名活动（主题）」，绝不能误判成周活动。
        let frame1 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "FC Barcelona 26-27", "结束倒数：80天7小时"]);
        let frame2 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "Championship Club Event", "结束倒数:6天20小时"]);
        let frame3 = obs(&["LS", "游戏主菜单", "商店", "学院", "额外选项", "好友对战活动", "排名活动（主题）"]);
        for f in [&frame1, &frame2, &frame3] {
            assert!(!crate::match_brain::has_weekly_evidence(f));
            assert_eq!(
                crate::scenarios::weekly::classify_weekly(f),
                crate::scenarios::weekly::WkScreen::None
            );
            assert!(!is_weekly_residual(f));
        }
    }

    #[test]
    fn my_team_page_with_back_btn_is_not_league_page() {
        let mut o = obs(&["我的球队", "WE ARE THE ARSENAL"]);
        o.detects.push(crate::Detect {
            c: 1,
            s: 0.9,
            x: 0.1,
            y: 0.9,
            w: 0.1,
            h: 0.05,
        });
        let brain = crate::match_brain::MatchBrain::new();
        assert_ne!(
            brain.classify(&o),
            crate::match_brain::PageKind::LeaguePage
        );
    }

    fn hub(focus: Option<usize>) -> Observation {
        Observation {
            words: vec![
                Word { text: "比赛".into(), x: 0.1, y: 0.08, ..w("比赛") },
                Word { text: "锦标赛".into(), x: 0.1, y: 0.5, ..w("锦标赛") },
                Word { text: "初出茅庐".into(), x: 0.4, y: 0.5, ..w("初出茅庐") },
                Word { text: "我的联赛".into(), x: 0.72, y: 0.35, ..w("我的联赛") },
            ],
            focused_hub_slot: focus,
            ..Default::default()
        }
    }

    #[test]
    fn match_hub_moves_by_offset_then_rechecks_and_never_queues_confirm() {
        use crate::BotAction;
        let mut s = MyLeagueScenario::new();
        s.streak = 1;
        let leftmost = hub(Some(0));
        let neighbor = hub(Some(1));
        assert_eq!(s.handle_match_hub(&leftmost), Some(BotAction::DpadRight.with_wait(super::HUB_SCROLL_SETTLE_MS)));
        assert!(s.seq.is_empty());
        assert!(!s.entered_from_hub);
        // First plan only got to the neighboring tile: plan again; do not confirm.
        assert_eq!(s.handle_match_hub(&neighbor), Some(BotAction::DpadRight.with_wait(super::HUB_SCROLL_SETTLE_MS)));
        assert!(!s.entered_from_hub);

        assert_eq!(s.handle_match_hub(&hub(Some(2))), Some(BotAction::Confirm.with_wait(super::HUB_CONFIRM_SETTLE_MS)));
        assert!(s.entered_from_hub);
        assert_eq!(s.hub_scroll_moves, 0);
    }

    #[test]
    fn match_hub_waits_for_focus_before_homing_and_scanning() {
        use crate::BotAction;
        let mut s = MyLeagueScenario::new();
        let hidden_focus = hub(None);
        assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::Wait(500)));
        s.streak = 1;
        for _ in 0..3 {
            assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::Wait(500)));
            assert!(s.seq.is_empty());
            assert_eq!(s.hub_scan_moves, 0);
        }
        assert_eq!(s.handle_match_hub(&hidden_focus), Some(BotAction::DpadLeft));
        for _ in 0..5 {
            assert_eq!(s.seq.next(), Some(BotAction::DpadLeft));
        }
        assert_eq!(s.seq.next(), Some(BotAction::DpadRight.with_wait(super::HUB_SCAN_SETTLE_MS)));
        for _ in 1..super::MAX_HUB_SCAN_STEPS {
            assert_eq!(s.handle_match_hub(&hub(Some(0))), Some(BotAction::DpadRight.with_wait(super::HUB_SCAN_SETTLE_MS)));
        }
        assert_eq!(s.handle_match_hub(&hub(Some(0))), Some(BotAction::Back.with_wait(2600)));
    }

    #[test]
    fn unknown_reread_runs_on_second_and_every_fourth_unknown_and_reclassifies() {
        let cfg = v2_core::AppConfig::default();
        let unknown = obs(&["a", "b"]);
        assert_eq!(super::classify_menu(&unknown), super::MenuScreen::Unknown);
        let mut s = MyLeagueScenario::new();
        let calls = std::cell::Cell::new(0);
        let mut no_improvement = |_: &Observation| -> Option<Observation> {
            calls.set(calls.get() + 1);
            None
        };
        for expected in [0, 1, 1, 2, 2, 2, 2, 3] {
            s.step_with_fragment_reread(&unknown, &cfg, &mut no_improvement);
            assert_eq!(calls.get(), expected);
        }
        let still_unknown = |_: &Observation| -> Option<Observation> { panic!("not due") };
        let stale = Observation { evidence_stale: true, ..unknown.clone() };
        let mut s = MyLeagueScenario::new();
        s.step(&unknown, &cfg);
        s.step_with_fragment_reread(&stale, &cfg, &mut still_unknown.clone());
        s.unknown_streak = 1;
        s.step_with_fragment_reread(&unknown, &cfg, &mut |_| {
            Some(obs(&["前往比赛", "比赛记录"]))
        });
        assert_eq!(s.unknown_streak, 0);
        assert!(s.take_pending_logs().iter().any(|log| log.contains("碎词重读后重分类")));
    }

    #[test]
    fn unrelated_submenu_exit_requires_idle_league_ownership() {
        let mut league = MyLeagueScenario::new();
        assert!(league.permits_unrelated_submenu_exit());
        // Queued swap still needs to return to the league home before entering
        // its own selection flow.
        league.swap_queued = true;
        assert!(league.permits_unrelated_submenu_exit());
        league.swap_active = true;
        assert!(!league.permits_unrelated_submenu_exit());
        league.swap_active = false;
        assert!(!MyLeagueScenario::swap_test().permits_unrelated_submenu_exit());
        for phase in [super::PurchasePhase::GoingPoints, super::PurchasePhase::GoingItems,
            super::PurchasePhase::Buying, super::PurchasePhase::Returning] {
            league.phase = phase;
            assert!(!league.permits_unrelated_submenu_exit());
        }
        league.phase = super::PurchasePhase::Idle;
        league.entered_from_hub = true;
        assert!(!league.permits_unrelated_submenu_exit());
        league.entered_from_hub = false;
        league.difficulty_launch_deadline = Some(std::time::Instant::now());
        assert!(!league.permits_unrelated_submenu_exit());
    }
