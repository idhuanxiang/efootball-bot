use super::*;

#[test]
fn early_candidates_reuse_current_focus_and_keep_text_fallback() {
    let mut obs = Observation {
        words: vec![
            crate::Word { text: "进入".into(), x: 0.46, y: 0.52, w: 0.08, h: 0.035, score: 0.99 },
            crate::Word { text: "取消".into(), x: 0.46, y: 0.63, w: 0.08, h: 0.035, score: 0.99 },
        ],
        ..Default::default()
    };
    let fallback = PopupBrain::button_candidates(&obs);
    assert_eq!(fallback.len(), 2);
    assert!(matches!(fallback, std::borrow::Cow::Owned(_)));
    assert_eq!(PopupBrain::new().decide_with_buttons(&obs, &fallback), BotAction::Wait(MULTI_BUTTON_WAIT_MS));

    obs.popup_buttons = fallback.into_owned();
    obs.probes.has_pixels = true;
    obs.popup_buttons[0].luma = 20;
    obs.popup_buttons[1].luma = 240;
    let current = PopupBrain::button_candidates(&obs);
    assert!(std::ptr::eq(current.as_ref(), obs.popup_buttons.as_slice()));
    assert_eq!(PopupBrain::new().decide_with_buttons(&obs, &current), BotAction::DpadUp.with_wait(250));

    obs.popup_buttons[0].luma = 240;
    obs.popup_buttons[1].luma = 20;
    assert_eq!(PopupBrain::new().decide(&obs), BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
}

fn word(text: &str, x: f32, y: f32) -> crate::Word {
    crate::Word {
        text: text.to_string(),
        x,
        y,
        w: 0.08,
        h: 0.04,
        score: 0.99,
    }
}

fn league_points_word_only() -> Observation {
    let mut title = word("收到我的联赛积分", 0.40, 0.42);
    title.w = 0.20;
    Observation { words: vec![title], ..Default::default() }
}

#[test]
fn release_replay_league_points_persistent_ok_rechecks_with_a_finite_budget() {
    let mut obs = league_points_word_only();
    obs.probes.has_pixels = true;
    obs.popup_buttons.push(PopupButton {
        label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.80,
        w: 0.025, h: 0.04, luma: 255, accent: 0.0,
    });
    let mut brain = PopupBrain::new();
    let run = |brain: &mut PopupBrain, o: &Observation, fresh| {
        brain.arbitrate_foreground_notice(o, fresh, true, false)
    };
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let confirm = Some(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    assert_eq!(run(&mut brain, &obs, true), confirm);
    assert_eq!(run(&mut brain, &obs, true), wait);
    for attempt in 2..=4 {
        brain.foreground_notice.as_mut().unwrap().confirmed_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
        assert_eq!(run(&mut brain, &obs, false), wait);
        let mut dim = obs.clone();
        dim.popup_buttons[0].luma = 100;
        assert_eq!(run(&mut brain, &dim, true), wait);
        let mut unsafe_frame = obs.clone();
        let mut words = obs.words.clone();
        words.push(word("确认购买", 0.40, 0.61));
        unsafe_frame.replace_words(words);
        assert_eq!(run(&mut brain, &unsafe_frame, true), wait);
        let mut extra = obs.clone();
        extra.popup_buttons.push(PopupButton { label: "取消".into(), is_confirm: false, ..obs.popup_buttons[0].clone() });
        assert_eq!(run(&mut brain, &extra, true), wait);
        assert_eq!(run(&mut brain, &obs, true), if attempt <= 3 { confirm.clone() } else { wait.clone() });
    }
    assert_eq!(brain.notice_status(), Some(("收到我的联赛积分", 3, 3, false)));
    brain.foreground_notice.as_mut().unwrap().first_seen =
        std::time::Instant::now() - std::time::Duration::from_secs(13);
    assert_eq!(run(&mut brain, &obs, true), wait);
    assert_eq!(brain.notice_status(), Some(("收到我的联赛积分", 3, 3, true)));
    assert_eq!(run(&mut brain, &Observation::default(), true), None);
    assert_eq!(brain.notice_status(), None);
    assert!(!brain.foreground_notice_pending());
}

#[test]
fn release_replay_reward_labels_are_not_clocks_or_invalid_confidences() {
    let read = |s: &str, score: f32| {
        let mut obs = Observation::default();
        let mut w = word(s, 0.46, 0.48);
        w.score = score;
        obs.replace_words(vec![w]);
        receipt_text(&obs, 0.30, 0.79)
    };
    assert!(distinct_receipt(&read("GP 5",0.99).unwrap(), &read("GP 8",0.99).unwrap()));
    assert_eq!(read("GP ５",0.99), read("GP 5",0.99));
    assert_eq!(read("５ GP",0.99),read("GP 5",0.99));
    assert!(distinct_receipt(&read("5 GP",0.99).unwrap(),&read("8 GP",0.99).unwrap()));
    assert!(read("1,00 GP",0.99).is_none());
    assert!(read("1:30 GP",0.99).is_none());
    assert!(read("5",0.99).is_none());
    assert_eq!(read("GP 1,000",0.99), read("GP 1000",0.99));
    for (left, right) in [("EXP：4,000", "4000 exp"), ("５ 金币", "金币 5")] {
        assert!(read(left, 0.99).is_some());
        assert_eq!(read(left, 0.99), read(right, 0.99));
    }
    for bad in ["EXP 1,00", "金币 5.00", "金币 -50", "EXP 12:01", "Expires 12", "剩余金币 15"] {
        assert!(read(bad, 0.99).is_none(), "{bad}");
    }
    for bad in ["GP 1,00", "GP 1.00", "GP 11:00", "GP -5", "GP 1，"] {
        assert!(read(bad,0.99).is_none(), "{bad}");
    }
    assert_eq!(read("奖励数量：1,000", 0.99), read("奖励数量:1000", 0.99));
    assert!(distinct_receipt(&read("奖励数量：1000", 0.99).unwrap(),
        &read("奖励数量：1500", 0.99).unwrap()));
    assert_eq!(read("奖励数量：１，０００", 0.99), read("奖励数量:1000", 0.99));
    assert!(distinct_receipt(&read("奖励数量：１，０００", 0.99).unwrap(),
        &read("奖励数量：１，５００", 0.99).unwrap()));
    for s in ["积分:1,00", "积分:12,,345", "积分:１：３０", "剩余时间：00:59", "GP 01:45", "积分:10:59", "积分还差：1000"] {
        assert!(read(s, 0.99).is_none());
    }
    for score in [f32::NAN, f32::INFINITY, 0.88] {
        assert!(read("获得积分2000", score).is_none());
    }
}

#[test]
fn release_replay_493_known_notice_late_body_needs_two_fresh_changed_reads() {
    let mut brain = PopupBrain::new();
    let mut obs = league_points_word_only();
    obs.probes.has_pixels = true;
    obs.popup_buttons.push(PopupButton {
        label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.80,
        w: 0.025, h: 0.04, luma: 255, accent: 0.0,
    });
    let mut read = |body: &str, fresh| {
        let mut words = league_points_word_only().words;
        if !body.is_empty() { words.push(word(body, 0.46, 0.55)); }
        obs.replace_words(words);
        brain.arbitrate_foreground_notice(&obs, fresh, true, false)
            .is_some_and(|a| a.is_confirm())
    };
    assert!(read("", true));
    assert!(!read("积分 1000", true));
    assert!(!read("积分 1000", true));
    assert!(!read("积分 1200", true));
    assert!(!read("积分 1200", false));
    assert!(!read("积分 1200", true));
    assert!(read("积分 1200", true));
    assert_eq!(brain.notice_status(), Some(("收到我的联赛积分", 2, 3, false)));
}

#[test]
fn release_replay_center_lines_ignore_animation_and_require_matching_structure() {
    let read = |body: &str, footer: &str, background: &str| {
        let mut obs = Observation::default();
        obs.replace_words(vec![word(background, 0.10, 0.44), word(body, 0.46, 0.44),
            word(footer, 0.46, 0.56), word("倒计时10秒", 0.46, 0.65)]);
        receipt_text(&obs, 0.30, 0.79).unwrap()
    };
    let first = read("挑战奖励", "获得1,000积分", "上一场比赛");
    assert_eq!(first, read("挑战奖励", "获得1000积分", "下一场比赛"));
    assert!(distinct_receipt(&first, &read("挑战奖励","获得1500积分","上一场比赛")));
    assert!(distinct_receipt(&first, &read("挑战奖励","物品已送达","上一场比赛")));
    assert!(!distinct_receipt(&first, &read("挑战奖励","","上一场比赛")));
}

#[test]
fn release_replay_470_season_end_is_not_the_home_tile() {
    let mut o = verified_item_expiry();
    o.popup_buttons[0].center_y = 0.76;
    o.probes.has_pixels = true;
    o.replace_words(vec![word("下个赛季",0.08,0.24),word("赛季结束",0.11,0.53),
        word("赛季结束",0.46,0.54),word("你的球队在本赛季排名第1名",0.42,0.64),word("OK",0.46,0.76)]);
    let mut brain = PopupBrain::new();
    let run = |b: &mut PopupBrain, o: &Observation| b.arbitrate_foreground_notice(o,true,true,false);
    assert!(run(&mut brain,&o).unwrap().is_confirm());
    assert!(!run(&mut brain,&o).unwrap().is_confirm());
    assert_eq!(brain.notice_status(),Some(("赛季结束",1,3,false)));
    for index in [2,3,2,3] {
        let mut partial = o.clone();
        let mut words = o.words.clone();
        words.remove(index);
        partial.replace_words(words);
        assert_eq!(run(&mut brain,&partial),Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
        assert!(!run(&mut brain,&o).unwrap().is_confirm());
        assert_eq!(brain.notice_status(),Some(("赛季结束",1,3,false)));
    }
    let mut misplaced = o.clone();
    misplaced.popup_buttons[0].center_y = 0.681;
    assert!(!run(&mut PopupBrain::new(),&misplaced).unwrap().is_confirm());
    for danger in ["付款确认","使用物品","覆盖","取消","购买","花费","是否扣除","签约","抽取"] {
        let mut bad = o.clone();
        let mut words = o.words.clone();
        words.push(word(danger,0.4,0.70));
        bad.replace_words(words);
        assert!(!run(&mut PopupBrain::new(),&bad).is_some_and(|a| a.is_confirm()));
    }
    let mut dim = o.clone();
    dim.popup_buttons[0].accent = 0.0;
    assert!(!run(&mut PopupBrain::new(), &dim).unwrap().is_confirm());
    o.replace_words(vec![word("下个赛季",0.08,0.24),word("赛季结束",0.11,0.53)]);
    // With the old OK still visible, the title dropout guard must hold.
    assert_eq!(run(&mut brain,&o),Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
    o.popup_buttons.clear();
    assert_eq!(run(&mut brain,&o),None);
}

#[test]
fn release_replay_challenge_failure_owns_single_ok_over_background() {
    let mut failed = verified_item_expiry();
    failed.popup_buttons[0].center_y = 0.78;
    failed.probes.has_pixels = true;
    failed.replace_words(vec![word("挑战失败",0.46,0.50),word("新的挑战出炉。",0.46,0.62),
        word("OK",0.46,0.76),word("前往比赛",0.09,0.16)]);
    let confirm = Some(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let mut brain = PopupBrain::new();
    let run = |b: &mut PopupBrain, o: &Observation, fresh| b.arbitrate_foreground_notice(o, fresh, true, false);
    assert_eq!(run(&mut brain, &failed, true), confirm);
    assert_eq!(brain.notice_status(), Some(("挑战失败", 1, 3, false)));
    assert_eq!(run(&mut brain, &failed, true), wait);
    let mut residual = failed.clone();
    residual.replace_words(failed.words.iter().filter(|w| w.text != "挑战失败").cloned().collect());
    assert_eq!(run(&mut brain, &residual, false), wait);
    assert_eq!(run(&mut brain, &residual, true), wait);
    let mut done = failed.clone();
    done.replace_words(vec![word("挑战已完成",0.46,0.50),word("新的挑战出炉。",0.46,0.62),word("OK",0.46,0.76)]);
    assert_eq!(run(&mut brain, &done, true), confirm);
    assert_eq!(brain.notice_status(), Some(("挑战已完成",1,3,false)));
    assert_eq!(run(&mut brain, &done, true), wait);
    assert_eq!(run(&mut brain,&Observation::default(),true), None);
    for invalid in ["", "扣除100GP", "取消", "付款确认"] {
        let mut o = failed.clone();
        o.replace_words(vec![word("挑战失败",0.46,0.50),word(invalid,0.46,0.62),word("OK",0.46,0.76)]);
        assert_eq!(run(&mut PopupBrain::new(), &o, true), wait, "{invalid}");
    }
    let mut dim = failed.clone(); dim.popup_buttons[0].accent = 0.0;
    assert_eq!(run(&mut PopupBrain::new(),&dim,true),wait);
    let mut two = failed.clone(); two.popup_buttons.push(PopupButton { label: "取消".into(),
        is_confirm: false, ..failed.popup_buttons[0].clone() });
    assert_eq!(run(&mut PopupBrain::new(),&two,true),wait);
}

#[test]
fn release_replay_challenge_season_end_requires_current_safe_single_ok() {
    let mut notice = verified_item_expiry();
    notice.popup_buttons[0].center_y = 0.76;
    notice.probes.has_pixels = true;
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let run = |b: &mut PopupBrain, o: &Observation| b.arbitrate_foreground_notice(o, true, true, false);
    for body in ["本赛季的挑战已全部结束。", "本赛李的桃战已全部结束。", "本轮挑战结束，数据已更新。"] {
        let words = vec![word("挑战失败",0.46,0.53),word(body,0.36,0.64),
            word("查看结果。",0.55,0.64),word("OK",0.46,0.74)];
        notice.replace_words(words.clone());
        let mut brain = PopupBrain::new();
        assert!(run(&mut brain, &notice).unwrap().is_confirm());
        assert_eq!(run(&mut brain, &notice), wait);
        let mut residual = notice.clone();
        residual.replace_words(words[1..].to_vec());
        assert_eq!(run(&mut brain, &residual), wait);
        assert!(brain.challenge_notice_pending());
        let mut unsafe_frame = notice.clone();
        unsafe_frame.evidence_stale = true;
        assert_eq!(run(&mut brain, &unsafe_frame), wait);
        unsafe_frame.evidence_stale = false;
        unsafe_frame.probes.unlabelled_popup_button = true;
        assert_eq!(run(&mut PopupBrain::new(), &unsafe_frame), wait);
        unsafe_frame.popup_buttons.clear();
        assert_eq!(run(&mut PopupBrain::new(), &unsafe_frame), wait);
        for blocked in ["付款", "取消", "覆盖", "签约", "扣除100GP", "花 费", "是否重试"] {
            let mut bad = words.clone();
            bad.push(word(blocked, 0.40, 0.41));
            residual.replace_words(bad);
            assert_eq!(run(&mut PopupBrain::new(), &residual), wait);
        }
        let mut bad = words.clone();
        bad[1].y = 0.90;
        bad[2].y = 0.90;
        residual.replace_words(bad);
        assert_eq!(run(&mut PopupBrain::new(), &residual), wait);
    }
}

#[test]
fn release_replay_same_layout_reward_changes_require_fresh_reads_and_keep_budget() {
    let mut brain = PopupBrain::new();
    let mut obs = verified_item_expiry();
    obs.popup_buttons[0].center_y = 0.78;
    obs.probes.has_pixels = true;
    let mut run = |body: &str, fresh| {
        obs.replace_words(vec![word("挑战已完成",0.46,0.50),word(body,0.46,0.62),word("OK",0.46,0.76)]);
        brain.arbitrate_foreground_notice(&obs, fresh, true, false).unwrap().is_confirm()
    };
    assert!(run("获得100积分",true));
    assert!(!run("获得100积分",true));
    assert!(!run("获得200积分",true));
    assert!(!run("获得200积分",false));
    assert!(!run("获得200积分",true));
    assert!(run("获得200积分",true));
    assert!(!run("获得300积分",true));
    assert!(run("获得300积分",true));
    assert!(!run("获得400积分",true));
    assert!(!run("获得400积分",true));
}

#[test]
fn release_replay_notice_budget_survives_missing_title_and_blocks_transactions() {
    let mut rating = verified_item_expiry();
    rating.replace_words(vec![word("实力评分保持不变", 0.46, 0.46)]);
    let mut points = rating.clone();
    points.replace_words(league_points_word_only().words);
    points.popup_buttons[0].center_y = 0.8;
    for obs in [verified_item_expiry(), rating, points] {
        let mut brain = PopupBrain::new();
        let run = |brain: &mut PopupBrain, frame: &Observation| {
            brain.arbitrate_foreground_notice(frame, true, true, false)
        };
        let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        for label in ["购买", "覆盖", "使用"] {
            let mut pair = obs.clone();
            pair.popup_buttons[0].label = label.into();
            pair.popup_buttons[0].luma = 141;
            pair.popup_buttons[0].accent = 0.94;
            pair.popup_buttons[0].center_x = 0.63;
            pair.popup_buttons.push(PopupButton { label: "取消".into(), is_confirm: false,
                center_x: 0.37, accent: 0.0, luma: 240, ..pair.popup_buttons[0].clone() });
            assert_eq!(run(&mut brain, &pair), wait, "{label}");
            pair.popup_buttons[0].accent = 0.0;
            pair.popup_buttons[1].accent = 0.9;
            assert_eq!(run(&mut brain, &pair), wait);
        }
        assert!(run(&mut brain, &obs).unwrap().is_confirm());
        let mut gap = obs.clone();
        gap.replace_words(vec![word("OK", 0.46, 0.68)]);
        assert_eq!(run(&mut brain, &gap), wait);
        assert_eq!(run(&mut brain, &obs), wait);
        brain.foreground_notice.as_mut().unwrap().confirmed_at =
            std::time::Instant::now().checked_sub(std::time::Duration::from_secs(3));
        assert!(run(&mut brain, &obs).unwrap().is_confirm());
        let state = brain.foreground_notice.as_mut().unwrap();
        state.first_seen -= std::time::Duration::from_secs(5);
        assert!(brain.take_notice_refresh());
        assert!(!brain.take_notice_refresh());
        let state = brain.foreground_notice.as_mut().unwrap();
        state.first_seen -= std::time::Duration::from_secs(8);
        state.confirmed_at = Some(state.first_seen);
        assert_eq!(run(&mut brain, &obs), wait);
    }
}

#[test]
fn release_replay_460_notice_rejection_preserves_budget_and_deadline() {
    let mut brain = PopupBrain::new();
    let mut o = verified_item_expiry();
    let run = |b: &mut PopupBrain, obs: &Observation| b.arbitrate_foreground_notice(obs,true,true,false).unwrap();
    o.replace_words(vec![word("物品已过期",0.45,0.45),word("请获取新物品",0.35,0.54),word("后参加比赛",0.51,0.54)]);
    assert!(run(&mut brain,&o).is_confirm());
    brain.finish_notice_input(false);
    brain.finish_notice_input(false);
    assert_eq!(brain.notice_status().unwrap().1,0);
    assert!(run(&mut brain,&o).is_confirm());
    brain.finish_notice_input(true);
    assert!(!run(&mut brain,&o).is_confirm());
    let n = brain.foreground_notice.as_mut().unwrap();
    n.confirmed_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
    assert!(run(&mut brain,&o).is_confirm());
    brain.finish_notice_input(false);
    assert_eq!(brain.notice_status().unwrap().1,1);
    brain.foreground_notice.as_mut().unwrap().first_seen -= std::time::Duration::from_secs(13);
    assert!(!run(&mut brain,&o).is_confirm());
    for msg in ["购买新物品参加比赛", "获取新物品", "是否使用新物品比赛", "花 费积分获取新物品比赛"] {
        o.replace_words(vec![word("物品已过期",0.45,0.45),word(msg,0.4,0.55)]);
        assert!(!run(&mut PopupBrain::new(),&o).is_confirm(),"{msg}");
    }
}

fn verified_item_expiry() -> Observation {
    let mut obs = Observation {
        words: vec![
            word("物品已过期", 0.46, 0.46),
            word("获取新物品并进行比赛!", 0.46, 0.56),
        ],
        popup_buttons: vec![PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.70,
            w: 0.025, h: 0.04, luma: 138, accent: 0.86,
        }],
        ..Default::default()
    };
    obs.probes.has_pixels = true;
    obs
}

#[test]
fn item_expiry_takes_over_league_points_and_retries_at_most_once() {
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let confirm = Some(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    let mut brain = PopupBrain::new();
    let item = verified_item_expiry();
    assert_eq!(PopupBrain::new().arbitrate_foreground_notice(&item, true, true, false), confirm);
    assert_eq!(PopupBrain::new().arbitrate_foreground_notice(&item, true, false, false), None);
    assert_eq!(brain.arbitrate_foreground_notice(&league_points_word_only(), true, true, false), wait);
    assert_eq!(brain.arbitrate_foreground_notice(&item, false, true, false), wait);
    assert_eq!(brain.arbitrate_foreground_notice(&item, true, true, false), confirm);
    assert_eq!(brain.arbitrate_foreground_notice(&item, true, true, false), wait);
    brain.foreground_notice.as_mut().unwrap().confirmed_at =
        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(3));
    let mut no_focus = item.clone();
    no_focus.popup_buttons[0].accent = 0.0;
    assert_eq!(brain.arbitrate_foreground_notice(&no_focus, true, true, false), wait);
    assert_eq!(brain.arbitrate_foreground_notice(&item, true, true, false), confirm);
    brain.foreground_notice.as_mut().unwrap().confirmed_at =
        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(3));
    assert_eq!(brain.arbitrate_foreground_notice(&item, true, true, false), wait);
}

#[test]
fn ai_rating_white_ok_is_verified_and_has_a_bounded_retry_budget() {
    let mut rating = Observation {
        words: vec![word("实力评分保持不", 0.46, 0.65)],
        popup_buttons: vec![PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.77,
            w: 0.026, h: 0.04, luma: 255, accent: 0.10,
        }],
        detects: vec![v2_vision::Detect {
            c: crate::match_brain::CLASS_BTN_CONFIRM, s: 0.90, x: 0.33, y: 0.73, w: 0.33, h: 0.075,
        }],
        ..Default::default()
    };
    rating.probes.has_pixels = true;
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let confirm = Some(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
    let mut brain = PopupBrain::new();
    assert_eq!(brain.arbitrate_foreground_notice(&rating, true, false, false), None);
    assert_eq!(brain.arbitrate_foreground_notice(&rating, false, false, true), None);
    assert_eq!(brain.arbitrate_foreground_notice(&rating, true, false, true), confirm);
    assert_eq!(brain.arbitrate_foreground_notice(&rating, true, false, true), wait);
    let mut stale = rating.clone();
    stale.evidence_stale = true;
    for expected in [confirm.clone(), confirm, wait.clone()] {
        brain.foreground_notice.as_mut().unwrap().confirmed_at =
            std::time::Instant::now().checked_sub(std::time::Duration::from_secs(3));
        assert_eq!(brain.arbitrate_foreground_notice(&stale, true, false, true), wait);
        assert_eq!(brain.arbitrate_foreground_notice(&rating, true, false, true), expected);
    }
    let mut unknown = rating.clone();
    unknown.replace_words(vec![word("其他弹窗", 0.46, 0.65)]);
    assert_eq!(brain.arbitrate_foreground_notice(&unknown, true, false, true), None);
    for variant in 0..5 {
        let mut unsafe_frame = rating.clone();
        match variant {
            0 => unsafe_frame.popup_buttons.push(PopupButton {
                label: "取消".into(), is_confirm: false, ..rating.popup_buttons[0].clone()
            }),
            1 => unsafe_frame.probes.unlabelled_popup_button = true,
            2 => unsafe_frame.detects.clear(),
            3 => unsafe_frame.popup_buttons[0].luma = 180,
            _ => unsafe_frame.detects.push(v2_vision::Detect {
                x: 0.57, ..rating.detects[0].clone()
            }),
        }
        let action = PopupBrain::new().arbitrate_foreground_notice(&unsafe_frame, true, false, true);
        assert!(!action.is_some_and(|a| a.is_confirm()));
    }
}

#[test]
fn fresh_unrelated_screen_does_not_wait_for_the_previous_notice() {
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let mut brain = PopupBrain::new();
    let old = league_points_word_only();
    let mut unknown = verified_item_expiry();
    unknown.words[0].text = "其他弹窗".into();
    assert_eq!(brain.arbitrate_foreground_notice(&old, true, true, false), wait);
    assert_eq!(brain.arbitrate_foreground_notice(&unknown, false, true, false), wait);
    assert_eq!(brain.arbitrate_foreground_notice(&unknown, true, true, false), None);
    assert!(!brain.foreground_notice_pending());
}

#[test]
fn current_known_notice_never_confirms_unverified_or_multiple_buttons() {
    let wait = Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    let item = verified_item_expiry();
    let mut hidden = item.clone();
    hidden.probes.unlabelled_popup_button = true;
    let mut two = item.clone();
    two.popup_buttons.push(PopupButton {
        label: "取消".into(), is_confirm: false, center_y: 0.78, ..item.popup_buttons[0].clone()
    });
    let mut no_pixels = item.clone();
    no_pixels.probes.has_pixels = false;
    let mut no_subtitle = item.clone();
    no_subtitle.words.pop();
    two.popup_buttons[1].accent = two.popup_buttons[0].accent;
    for obs in [hidden, two, no_pixels, no_subtitle] {
        assert_eq!(PopupBrain::new().arbitrate_foreground_notice(&obs, true, true, false), wait);
    }
}

#[test]
fn text_only_pending_confirmation_does_not_cross_dialog_titles() {
    let dialog = |title| Observation {
        words: vec![word(title, 0.46, 0.37), word("确定", 0.46, 0.53), word("取消", 0.46, 0.65)],
        ..Observation::default()
    };
    let mut brain = PopupBrain::default();
    let a = dialog("领取提示");
    let b = dialog("模式提示");
    for _ in 0..MULTI_BUTTON_TRY_UP_AFTER {
        assert_eq!(brain.decide(&a), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    }
    assert_eq!(brain.decide(&a), BotAction::DpadUp.with_wait(250));
    assert_eq!(brain.decide(&b), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
}

#[test]
fn pending_replace_needs_the_same_modal_text() {
    let dialog = |item| Observation {
        words: vec![
            word("要覆盖目前的物品吗", 0.46, 0.37), word(item, 0.46, 0.47),
            word("覆盖", 0.46, 0.57), word("取消", 0.46, 0.67),
        ],
        ..Observation::default()
    };
    let mut brain = PopupBrain::default();
    assert_eq!(brain.decide(&dialog("经验加成")), BotAction::DpadUp);
    assert_eq!(brain.decide(&dialog("积分加成")), BotAction::DpadUp);
    assert!(brain.decide(&dialog("积分加成")).is_confirm());
}

#[test]
fn cancel_only_multi_button_never_queues_text_only_confirm() {
    let obs = Observation {
        words: vec![word("取消", 0.46, 0.53), word("关闭", 0.46, 0.65)],
        ..Observation::default()
    };
    let mut brain = PopupBrain::default();
    for _ in 0..CONFIRM_ESCAPE_STREAK - 1 {
        assert_eq!(brain.decide(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
    }
    assert!(brain.decide(&obs).is_back());
}

#[test]
fn one_readable_label_uses_current_pixels_without_disabling_real_single_buttons() {
    // Sanely bounded fixture test: run existing game pixels with one supplied
    // OCR label, reproducing the specific lost-label situation deterministically.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/EfootballBot.Tests/TestData");
    for (name, y, dual) in [
        ("weekly/campaign_popup.png", 0.754, true),
        ("cnmatch/cn_skip_popup.png", 0.757, true),
        ("cnmatch/cn_reconnect_popup_20261120.png", 0.544, true),
        ("intlboot/inbox_popup.png", 0.778, false),
        ("intlboot/boot_abandoned_popup.png", 0.596, false),
        ("weekly/weekly_event_home_popup.png", 0.596, false),
    ] {
        let (bgra, w, h) = v2_vision::load_image_bgra(&fixture.join(name)).expect(name);
        let frame = v2_vision::Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
        let mut obs = Observation {
            words: vec![word("OK", 0.46, y - 0.02)],
            ..Default::default()
        };
        PopupBrain::observe_buttons(&mut obs, &frame);
        assert_eq!(obs.popup_buttons.len(), 1, "{name}");
        assert_eq!(obs.probes.unlabelled_popup_button, dual, "{name}");
        let mut brain = PopupBrain::default();
        let expected = if dual {
            BotAction::Wait(MULTI_BUTTON_WAIT_MS)
        } else {
            BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS)
        };
        assert_eq!(brain.decide(&obs), expected, "{name}");
    }
}

#[test]
fn adjacent_horizontal_button_fill_blocks_unverified_a() {
    let mut frame = v2_vision::Frame {
        w: 1280, h: 720, stride: 1280 * 4,
        bgra: vec![219; 1280 * 720 * 4],
        dbg: String::new(),
    };
    // One bright confirm-looking fill and a separate unread button.
    for (x0, x1, color) in [(332, 588, [228, 155, 14, 255]), (668, 924, [247, 247, 247, 255])] {
        for y in 420..478 {
            for x in x0..x1 {
                let offset = y * frame.stride as usize + x * 4;
                frame.bgra[offset..offset + 4].copy_from_slice(&color);
            }
        }
    }
    let mut obs = Observation {
        words: vec![word("OK", 0.32, 0.604)],
        ..Default::default()
    };
    PopupBrain::observe_buttons(&mut obs, &frame);
    assert!(obs.probes.unlabelled_popup_button);
    assert_eq!(PopupBrain::default().decide(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
}

#[test]
fn traditional_chinese_dual_button_is_not_treated_as_single_confirm() {
    let mut pb = PopupBrain::default();
    let obs = Observation {
        words: vec![
            word("確定", 0.45, 0.50),
            word("關閉", 0.45, 0.60),
        ],
        ..Default::default()
    };
    assert_eq!(pb.decide(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
}

#[test]
fn stuck_pixel_multi_button_dialog_escapes_with_back() {
    let mut pb = PopupBrain::default();
    let obs = Observation {
        words: vec![word("确定", 0.45, 0.50), word("取消", 0.45, 0.60)],
        popup_buttons: vec![
            PopupButton {
                label: "确定".to_string(),
                is_confirm: true,
                center_x: 0.49,
                center_y: 0.52,
                w: 0.08,
                h: 0.04,
                luma: 100,
                accent: 0.0,
            },
            PopupButton {
                label: "取消".to_string(),
                is_confirm: false,
                center_x: 0.49,
                center_y: 0.62,
                w: 0.08,
                h: 0.04,
                luma: 100,
                accent: 0.0,
            },
        ],
        ..Default::default()
    };
    let mut saw_back = false;
    for _ in 0..CONFIRM_ESCAPE_STREAK {
        if pb.decide(&obs).is_back() {
            saw_back = true;
            break;
        }
    }
    assert!(saw_back, "卡死的多按钮弹窗应触发 Back 逃生");
}

#[test]
fn centered_modal_isolates_peripheral_cancel_words_on_dimmed_background() {
    let mk = |text: &str, cx: f32, cy: f32| crate::Word {
        text: text.to_string(),
        x: cx - 0.04,
        y: cy - 0.02,
        w: 0.08,
        h: 0.04,
        score: 0.9,
    };
    let mut obs = Observation {
        words: vec![mk("确定", 0.50, 0.65), mk("返回", 0.12, 0.88)],
        ..Default::default()
    };
    obs.probes.dialog_panel_on_black = true;
    let buttons = PopupBrain::find_buttons(&obs);
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0].label, "确定");
    assert!(buttons[0].is_confirm);

    let mut both_obs = Observation {
        words: vec![mk("确定", 0.50, 0.58), mk("取消", 0.50, 0.68)],
        ..Default::default()
    };
    both_obs.probes.dialog_panel_on_black = true;
    let both_buttons = PopupBrain::find_buttons(&both_obs);
    assert_eq!(both_buttons.len(), 2);
}

#[test]
fn windowed_centered_ok_button_at_y_093_is_recognized_immediately() {
    let mk = |text: &str, cx: f32, cy: f32| crate::Word {
        text: text.to_string(),
        x: cx - 0.04,
        y: cy - 0.02,
        w: 0.08,
        h: 0.035,
        score: 0.95,
    };
    let obs = Observation {
        words: vec![
            mk("活动奖励", 0.50, 0.27),
            mk("奖励已发送至收件箱。", 0.50, 0.36),
            mk("OK", 0.50, 0.93),
            mk("返回", 0.12, 0.94),
        ],
        ..Default::default()
    };
    let buttons = PopupBrain::find_buttons(&obs);
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0].label, "ok");
    assert!(buttons[0].is_confirm);
    let mut brain = PopupBrain::new();
    assert_eq!(
        brain.decide(&obs),
        BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS)
    );
}
