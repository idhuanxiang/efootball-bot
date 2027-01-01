use super::*;
use crate::{Detect, Word};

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

fn obs(words: Vec<Word>, detects: Vec<Detect>) -> Observation {
    Observation {
        words,
        detects,
        ..Default::default()
    }
}

#[test]
fn ladder_off_route_requires_idle_flow_and_no_pending_owner() {
    let mut scenario = AiLadderScenario::new();
    assert!(scenario.permits_unrelated_submenu_exit());
    scenario.phase = AlPhase::Home;
    assert!(!scenario.permits_unrelated_submenu_exit());
    scenario.phase = AlPhase::Flow;
    scenario.seq.push(BotAction::Confirm);
    assert!(!scenario.permits_unrelated_submenu_exit());
    scenario.seq.clear();
    scenario.hub_try = 1;
    assert!(!scenario.permits_unrelated_submenu_exit());
    scenario.hub_try = 0;
    scenario.hub_entry_rounds = 1;
    assert!(!scenario.permits_unrelated_submenu_exit());
    scenario.hub_entry_rounds = 0;
    scenario.stop_requested = true;
    assert!(!scenario.permits_unrelated_submenu_exit());
    scenario.stop_requested = false;
    let map = obs(vec![w("当前位置", 0.5, 0.9), w("下一步", 0.85, 0.9), w("奖励", 0.85, 0.1)], vec![]);
    assert!(scenario.pm.step(&map, true).is_some());
    assert!(scenario.pm.is_active());
    assert!(!scenario.permits_unrelated_submenu_exit());
}

#[test]
fn ladder_home_needs_verified_focus_on_the_upper_left_card() {
    let mut scenario = AiLadderScenario::new();
    scenario.set_phase(AlPhase::Home);
    let mut frame = obs(vec![w("前往比赛", 0.10, 0.23), w("组别分布", 0.55, 0.6)], vec![]);
    frame.probes.has_pixels = true;
    let cfg = AppConfig::default();
    for _ in 0..13 {
        assert!(!scenario.step(&frame, &cfg).is_confirm());
    }
    frame.probes.league_go_match_focused = true;
    assert!(matches!(scenario.step(&frame, &cfg), BotAction::Wait(_)));
    assert!(scenario.wants_fresh_ocr());
    assert!(scenario.step(&frame, &cfg).is_confirm());
}

#[test]
fn ladder_fix_success_banner_can_replace_missing_points_on_verified_home() {
    use crate::probes::LadderSkipFocus::*;
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.auto_skip_division = true;
    cfg.ai_ladder.stop_at_division = 3;
    let banner = "你已成功升级！你可以选择跳过剩余的比赛井进入下一轮。";
    let home = || {
        let mut o = obs(vec![w("组别4",0.11,0.04), w("前往比赛",0.09,0.23),
            w("跳过",0.4,0.23), w("组别分布",0.35,0.34), w(banner,0.53,0.27)], vec![]);
        o.probes.has_pixels = true;
        o.probes.ladder_skip_focus = Some(Skip);
        o
    };
    for case in 0..9 {
        let mut o = home();
        match case {
            0 => o.words[4].y = 0.6,
            1 => o.words[4].text = "可以选择跳过剩余的比赛".into(),
            2 => { o.words.remove(3); }
            3 => o.words.push(w("购买",0.5,0.5)),
            4 => o.words.push(w("Sign",0.5,0.5)),
            5 => o.evidence_stale = true,
            6 => o.probes.unlabelled_popup_button = true,
            7 => o.probes.ladder_skip_focus = None,
            _ => o.words[0].text = "组别3".into(),
        }
        let a = AiLadderScenario::new().priority_control(&o, &cfg);
        assert!(matches!(a, None | Some(BotAction::Wait(_))), "{case} {a:?}");
    }
    let mut s = AiLadderScenario::new();
    let mut o = home();
    for (focus, action) in [(Match, BotAction::DpadRight), (Info, BotAction::DpadRight),
        (Skip, BotAction::Confirm), (Cancel, BotAction::DpadUp), (Approve, BotAction::Confirm)] {
        if focus == Cancel {
            o.replace_words(vec![w("组别4",0.1,0.1),w("跳过剩余比赛",0.4,0.3),w("取消",0.45,0.62)]);
        }
        o.probes.ladder_skip_focus = Some(focus);
        assert_eq!(s.priority_control(&o, &cfg), Some(action.with_wait(350)), "{focus:?}");
        assert_eq!(s.priority_control(&o, &cfg), Some(BotAction::Wait(220)));
    }
}

#[test]
fn release_replay_ladder_skip_requires_current_division_and_button() {
    use crate::probes::LadderSkipFocus::*;
    let mut cfg = AppConfig::default();
    let mut s = AiLadderScenario::new();
    let mut o = obs(vec![w("组别7",0.1,0.1), w("前往比赛",0.1,0.2),
        w("当前积分",0.6,0.2), w("跳过",0.38,0.24)], vec![]);
    o.probes.has_pixels = true;
    o.probes.ladder_skip_focus = Some(Match);
    assert_eq!(s.priority_control(&o,&cfg), None);
    cfg.ai_ladder.auto_skip_division = true;
    cfg.ai_ladder.stop_at_division = 7;
    assert_eq!(s.priority_control(&o,&cfg), None);
    cfg.ai_ladder.stop_at_division = 3;
    for div in 1..=10 {
        o.replace_words(vec![w(&format!("组别{div}"),0.1,0.1), w("前往比赛",0.1,0.2),
            w("当前积分",0.6,0.2), w("跳过",0.38,0.24)]);
        let action = s.priority_control(&o,&cfg);
        if div < 4 { assert_eq!(action,None); } else {
            assert_eq!(action,Some(BotAction::DpadRight.with_wait(350)));
            assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
        }
    }
    o.probes.ladder_skip_focus = Some(Skip);
    o.evidence_stale = true;
    assert_eq!(s.priority_control(&o,&cfg), Some(BotAction::Wait(220)));
    o.evidence_stale = false;
    o.replace_words(vec![w("组别7",0.1,0.1),w("前往比赛",0.1,0.2),w("当前积分",0.6,0.2),
        w("你可以跳过剩余的比赛",0.6,0.3)]);
    assert_eq!(s.priority_control(&o,&cfg),None);
    cfg.ai_ladder.stop_at_division = 7;
    s.streak = 2;
    assert_eq!(s.handle_home(AlScreen::DivisionHome, MenuScreen::Unknown, &o, &cfg), Some(BotAction::Nothing));
    assert!(s.stop_requested);
    s.reset();
    cfg.ai_ladder.stop_at_division = 3;
    o.replace_words(vec![w("组别7",0.1,0.1),w("跳过剩余比赛",0.4,0.3),w("取消",0.45,0.62)]);
    o.probes.ladder_skip_focus = Some(Cancel);
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::DpadUp.with_wait(350)));
    o.probes.ladder_skip_focus = None;
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
    o.probes.ladder_skip_focus = Some(Approve);
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Confirm.with_wait(350)));
}

#[test]
fn release_replay_ladder_promotion_failure_is_not_a_goal_or_repeated_approval() {
    use crate::probes::LadderSkipFocus::*;
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.auto_skip_division = true;
    cfg.ai_ladder.stop_at_division = 3;
    let mut s = AiLadderScenario::new();
    let mut o = obs(vec![w("组别7",0.1,0.1),w("跳过剩余比赛",0.4,0.3),w("取消",0.45,0.62)], vec![]);
    o.probes.has_pixels = true;
    o.probes.ladder_skip_focus = Some(Approve);
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Confirm.with_wait(350)));
    s.promotion = Some((7, Approve, Instant::now() - Duration::from_secs(2)));
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
    let mut unknown = obs(vec![], vec![]);
    unknown.probes.has_pixels = true;
    assert_eq!(s.priority_control(&unknown,&cfg),Some(BotAction::Wait(220)));
    s.promotion = Some((7, Approve, Instant::now() - Duration::from_secs(16)));
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Nothing));
    assert!(s.should_stop());
    assert!(!s.goal_completed(), "verification failure must not advance the task queue");
    cfg.ai_ladder.stop_after_matches = 2;
    assert!(s.check_match_stop(2,&cfg) && !s.goal_completed(), "late match count cannot relabel failure");
    s.reset();
    s.promotion_since = Some(Instant::now() - Duration::from_secs(16));
    assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Nothing));
    assert!(s.should_stop() && !s.goal_completed());
    s.reset();
    cfg.ai_ladder.stop_after_matches = 2;
    assert!(s.check_match_stop(2,&cfg) && s.goal_completed());
    s.reset();
    s.streak = 2;
    let home = obs(vec![w("组别3",0.10,0.10), w("前往比赛",0.1,0.2),
        w("当前积分",0.6,0.2)],vec![]);
    assert_eq!(s.handle_home(AlScreen::DivisionHome, MenuScreen::Unknown, &home, &cfg), Some(BotAction::Nothing));
    assert!(s.goal_completed());
}

#[test]
fn generic_league_page_does_not_stop_on_division_like_text() {
    let mut scenario = AiLadderScenario::new();
    scenario.streak = 1;
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_at_division = 3;
    let frame = obs(vec![w("组别3", 0.12, 0.12)], vec![]);
    assert_eq!(scenario.handle_home(AlScreen::None, MenuScreen::LeaguePage, &frame, &cfg), Some(BotAction::Wait(350)));
    assert!(!scenario.stop_requested);
    assert_eq!(scenario.last_division, None);
}

#[test]
fn rating_joins_split_label_and_digits_but_not_neighboring_rank() {
    let narrow = |text, x, y, width| Word { w: width, ..w(text, x, y) };
    let frame = obs(vec![
        narrow("当前", 0.28, 0.4, 0.02),
        narrow("实力评分", 0.34, 0.4, 0.04),
        w("当前排名", 0.48, 0.4),
        narrow("1", 0.31, 0.46, 0.01),
        narrow("869", 0.322, 0.46, 0.03),
        narrow("12345", 0.48, 0.46, 0.06),
    ], vec![]);
    assert_eq!(parse_home_rating(&frame), Some(1869));
}

#[test]
fn rating_only_updates_from_fresh_group_home_and_skips_unrated_groups() {
    let mut cfg = AppConfig::default();
    cfg.ai_ladder.stop_at_rating = 1800;
    let frame = obs(vec![
        w("组别3", 0.12, 0.12),
        w("当前实力评分", 0.3, 0.4),
        w("1869", 0.3, 0.46),
    ], vec![]);
    for (screen, stale, modal, div, expected_rating) in [
        (AlScreen::None, false, false, "组别3", Some(1700)),
        (AlScreen::DivisionHome, true, false, "组别3", Some(1700)),
        (AlScreen::DivisionHome, false, true, "组别3", Some(1700)),
        (AlScreen::DivisionHome, false, false, "组别4", None),
        (AlScreen::DivisionHome, false, false, "组别3", Some(1869)),
    ] {
        let mut scenario = AiLadderScenario::new();
        scenario.streak = 1;
        scenario.last_rating = Some(1700);
        let mut frame = frame.clone();
        frame.evidence_stale = stale;
        frame.words[0].text = div.to_string();
        if modal {
            frame.words.push(w("实力评分保持不变", 0.5, 0.3));
        }
        scenario.handle_home(screen, MenuScreen::LeaguePage, &frame, &cfg);
        assert_eq!(scenario.last_rating(), expected_rating);
        assert_eq!(scenario.stop_requested, expected_rating == Some(1869));
        assert_eq!(scenario.goal_completed(), expected_rating == Some(1869));
    }
}

fn hub_observation(tiles: &[(&str, f32)], focused: Option<usize>) -> Observation {
    Observation {
        focused_hub_slot: focused,
        words: std::iter::once(w("比赛", 0.11, 0.12))
            .chain(tiles.iter().map(|(title, x)| w(title, *x, 0.50)))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn visible_hub_target_batches_moves_then_requires_current_focus() {
    let mut scenario = AiLadderScenario::new();
    let mut hub = hub_observation(
        &[("锦标赛", 0.11), ("活动", 0.42), ("eFootball™联赛", 0.72)],
        Some(0),
    );
    assert_eq!(classify_menu(&hub), MenuScreen::MatchHub);
    // Already at the real hub; skip startup guide and the initial settling frame.
    scenario.last_screen = MenuScreen::MatchHub;
    let cfg = AppConfig::default();
    assert_eq!(scenario.step(&hub, &cfg), BotAction::DpadRight);
    hub.evidence_stale = true;
    assert_eq!(scenario.step(&hub, &cfg), BotAction::Wait(HUB_MOVE_SETTLE_MS));
    hub.evidence_stale = false;
    assert_eq!(
        scenario.step(&hub, &cfg),
        BotAction::DpadRight.with_wait(HUB_MOVE_SETTLE_MS)
    );
    hub.focused_hub_slot = Some(2);
    assert_eq!(
        scenario.step(&hub, &cfg),
        BotAction::Confirm.with_wait(HUB_CONFIRM_SETTLE_MS)
    );
}

#[test]
fn offscreen_hub_plan_moves_left_without_blind_confirm_on_missing_focus() {
    let mut scenario = AiLadderScenario::new();
    let hub = hub_observation(&[("初出茅庐", 0.42), ("我的联赛", 0.72)], Some(2));
    assert_eq!(scenario.try_hub_relative_move(&hub), Some(BotAction::DpadLeft));
    assert_eq!(
        scenario.seq.next(),
        Some(BotAction::DpadLeft.with_wait(HUB_MOVE_SETTLE_MS))
    );
    let no_focus = hub_observation(&[("活动", 0.42), ("eFootball联赛", 0.72)], None);
    for _ in 1..HUB_RELOCATE_LIMIT {
        assert_eq!(
            scenario.try_hub_relative_move(&no_focus),
            Some(BotAction::Wait(HUB_MOVE_SETTLE_MS))
        );
    }
    assert_eq!(
        scenario.try_hub_relative_move(&no_focus),
        Some(BotAction::Back.with_wait(2500))
    );
}

#[test]
fn is_at_menu_on_division_home_and_category_select() {
    let s = AiLadderScenario::new();
    // 组别主页：前往比赛 + 组别特征词 → 菜单。
    let home = obs(
        vec![
            w("前往比赛", 0.45, 0.88),
            w("组别分布", 0.2, 0.20),
            w("当前积分", 0.2, 0.30),
        ],
        vec![],
    );
    assert!(s.is_at_menu(&home));
    // 对方阵容页：前往比赛 + btn_confirm，无组别特征词 → 不是菜单。
    let lineup = obs(
        vec![w("前往比赛", 0.45, 0.88), w("对方阵容", 0.4, 0.10)],
        vec![Detect {
            c: 2,
            s: 0.9,
            x: 0.45,
            y: 0.88,
            w: 0.12,
            h: 0.05,
        }],
    );
    assert!(!s.is_at_menu(&lineup));
    // 类别选择页 → 也是菜单（C# `MarkAtMenu` 对组别主页与类别页都调）。
    let category = obs(vec![w("对阵AI类别", 0.3, 0.4)], vec![]);
    assert!(s.is_at_menu(&category));
}

#[test]
fn release_replay_ladder_opponent_preview_does_not_reenter_the_residual_guide() {
    let cfg = AppConfig::default();
    let mut preview = obs(
        vec![
            w("对手", 0.06, 0.08),
            w("整体实力:3336", 0.16, 0.27),
            w("值得关注的球员", 0.06, 0.40),
            w("下一步", 0.87, 0.92),
        ],
        vec![],
    );
    preview.probes.has_pixels = true;
    preview.probes.blue_advance_button = true;
    let league = obs(vec![w("替补球员", 0.1, 0.4), w("整体实力", 0.8, 0.2)], vec![]);
    let mut scenario = AiLadderScenario::new();
    assert!(scenario.step(&league, &cfg).is_back(), "genuine league lineup still retreats");
    for dropped in ["", "对手", "整体实力:3336", "值得关注的球员", "下一步"] {
        let mut frame = preview.clone();
        frame.replace_words(frame.words.iter().filter(|word| word.text != dropped).cloned().collect());
        assert!(crate::match_brain::opponent_preview_ready(&frame), "missed {dropped}");
        assert_eq!(classify_menu(&frame), MenuScreen::MatchStartPage);
        assert_eq!(
            crate::match_brain::MatchBrain::new().classify(&frame),
            crate::match_brain::PageKind::MatchStartPage
        );
        assert!(scenario.step(&frame, &cfg).is_confirm(), "missed {dropped}");
        assert_eq!(scenario.guide.escape_attempts(), 0);
    }
    let mut disabled = preview.clone();
    disabled.probes.blue_advance_button = false;
    assert!(matches!(scenario.step(&disabled, &cfg), BotAction::Wait(_)));
    disabled.probes.blue_advance_button = true;
    disabled.probes.corner_loading_verified = true;
    assert!(matches!(scenario.step(&disabled, &cfg), BotAction::Wait(_)));
    disabled.probes.corner_loading_verified = false;
    disabled.evidence_stale = true;
    assert!(matches!(scenario.step(&disabled, &cfg), BotAction::Wait(_)));
    let overlay = obs(
        vec![w("整体实力", 0.1, 0.4), w("付款确认", 0.45, 0.35), w("取消", 0.6, 0.55)],
        vec![],
    );
    assert_ne!(classify_menu(&overlay), MenuScreen::MatchStartPage);
    assert!(!AiLadderScenario::new().step(&overlay, &cfg).is_confirm());
    let mut pairing = obs(vec![w("整体实力", 0.2, 0.4), w("整体实力", 0.75, 0.4)], vec![]);
    pairing.probes.has_pixels = true;
    let mut scenario = AiLadderScenario::new();
    assert!(!scenario.suppress_popup_brain(&pairing));
    assert!(!scenario.step(&pairing, &cfg).is_back());
}
