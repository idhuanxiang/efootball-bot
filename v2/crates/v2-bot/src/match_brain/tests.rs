use super::*;

#[test]
fn prematch_footer_fragments_do_not_override_a_modal() {
    let fragment = |text, x: f32, y: f32| Word { x, y, w: 0.017, h: 0.028, ..w(text, x, y) };
    let base = vec![
        w("Stadium", 0.30, 0.22),
        fragment("下", 0.861, 0.915),
        fragment("一", 0.879, 0.919),
        fragment("步", 0.899, 0.913),
        // A tall OCR block from the row above used to get interleaved with the footer.
        Word { x: 0.888, y: 0.785, w: 0.022, h: 0.135, ..w("噪", 0.90, 0.85) },
    ];
    let footer = obs(base.clone());
    assert!(!footer.contains_joined("下一步"));
    assert!(find_bottom_push_word(&footer, 0.80).is_none());
    assert!(has_match_start_text(&footer));
    for modal in ["付款确认", "取消", "选择赛事等级"] {
        let overlay = obs([base.clone(), vec![w(modal, 0.5, 0.4)]].concat());
        assert!(!has_match_start_text(&overlay));
        assert_ne!(MatchBrain::new().classify(&overlay), PageKind::MatchStartPage);
    }
}

fn w(text: &str, cx: f32, cy: f32) -> Word {
    Word {
        text: text.to_string(),
        x: cx - 0.05,
        y: cy - 0.015,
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

#[test]
fn unknown_pixels_require_controls_and_never_escalate_into_a_blind_sequence() {
    let visual = ScreenProbes { has_pixels: true, ..Default::default() };
    for (text, expected) in [("活动", 2), ("购买", 0), ("退出比赛", 0)] {
        let screen = obs(vec![w(text, 0.5, 0.3), w("返回", 0.1, 0.92)]);
        let mut brain = MatchBrain::new();
        let mut backs = 0;
        for streak in 0..30 {
            let action = brain.decide_unknown(&screen, &visual, PageKind::Unknown, streak);
            if action.is_back() { backs += 1; } else { assert!(matches!(action, BotAction::Wait(_))); }
        }
        assert_eq!(backs, expected);
    }
}

#[test]
fn unknown_next_button_gets_one_earlier_attempt_not_a_popup_retry() {
    let screen = PageKind::Unknown;
    let footer = obs(vec![w("下一步", 0.88, 0.93)]);
    let visual = ScreenProbes { has_pixels: true, blue_advance_button: true, ..Default::default() };
    let mut brain = MatchBrain::new();
    assert_eq!(brain.decide_classified(&footer, &visual, screen), BotAction::Wait(4000));
    assert_eq!(brain.decide_classified(&footer, &visual, screen), BotAction::Confirm.with_wait(350));
    for _ in 2..UNKNOWN_ESCAPE_STREAK {
        assert_eq!(brain.decide_classified(&footer, &visual, screen), BotAction::Wait(650));
    }
    for unsafe_frame in [
        obs(vec![w("付款确认", 0.5, 0.35), w("下一步", 0.88, 0.93)]),
        obs(vec![w("取消", 0.54, 0.55), w("下一步", 0.88, 0.93)]),
        Observation { evidence_stale: true, ..footer.clone() },
    ] {
        let mut brain = MatchBrain::new();
        brain.decide_classified(&unsafe_frame, &visual, screen);
        assert_ne!(brain.decide_classified(&unsafe_frame, &visual, screen), BotAction::Confirm.with_wait(350));
    }
}

#[test]
fn decision_text_has_exact_parity_with_uncached_matching() {
    let o = obs(vec![
        w("劇情", 0.10, 0.13), w("關鍵", 0.35, 0.13), w("比賽", 0.5, 0.13),
        w("0K", 0.43, 0.6), w("TEAM Effort", 0.7, 0.65), w("Ｎｅｘｔ", 0.5, 0.76),
        w("跳过比赛！", 0.5, 0.88),
    ]);
    let cache = DecisionText::new(&o);
    for needle in ["剧情", "关键比赛", "關鍵比賽", "0k", "TEAMEFFORT", "next", "跳过比赛",
        "不相关", "NEXT STEP", "A", ""] {
        assert_eq!(cache.contains(needle), contains(&o, needle), "{needle}");
    }
}

#[test]
fn matching_uses_csharp_style_normalized_text() {
    // 繁体与 C# Norm 里的常见误识词都必须能命中简体规则；
    // 这条回归锁住 compact_joined/text_lines 不再退回原始 OCR 文本。
    let brain = MatchBrain::new();
    let traditional = obs(vec![w("關鍵比賽", 0.5, 0.2), w("OK", 0.5, 0.8)]);
    assert_eq!(brain.classify(&traditional), PageKind::KeyMatchDialog);

    let misread = obs(vec![w("北赛", 0.5, 0.2), w("OK", 0.5, 0.8)]);
    assert!(contains(&misread, "比赛"));

    // 行匹配同样走归一（难度页标题置顶那条）。
    let line = obs(vec![w("選擇賽事等級", 0.5, 0.05)]);
    assert_eq!(brain.classify(&line), PageKind::DifficultyPage);
}

#[test]
fn yolo_class_ids_match() {
    let classes = v2_vision::YOLO_CLASSES_11;
    assert_eq!(classes.len(), 11);
    assert_eq!(classes[CLASS_PLAYER_CARD as usize], "player_card");
    assert_eq!(classes[CLASS_BTN_BACK as usize], "btn_back");
    assert_eq!(classes[CLASS_BTN_CONFIRM as usize], "btn_confirm");
    assert_eq!(classes[CLASS_MAIN_MENU as usize], "main_menu");
    assert_eq!(classes[CLASS_ITEM_ROW as usize], "item_row");
    assert_eq!(classes[CLASS_POPUP_PANEL as usize], "popup_panel");
    assert_eq!(classes[CLASS_BUTTON_FOCUSED as usize], "button_focused");
    assert_eq!(classes[CLASS_EVENT_CARD as usize], "event_card");
    assert_eq!(classes[CLASS_REWARD_CLAIMED as usize], "reward_claimed");
    assert_eq!(classes[CLASS_LOADING_INDICATOR as usize], "loading_indicator");
    assert_eq!(classes[CLASS_SKIP_PROMPT as usize], "skip_prompt");
}

#[test]
fn clock_standalone_accepts_colon_variants() {
    assert!(is_clock_standalone("0:57"));
    assert!(is_clock_standalone("45:00"));
    assert!(is_clock_standalone("38：28"));
    assert!(is_clock_standalone("38;28"));
    assert!(is_clock_standalone("38: 28"));
    assert!(!is_clock_standalone("38:68"));
    assert!(!is_clock_standalone("1234:56"));
    assert!(!is_clock_standalone("abc"));
}

#[test]
fn clock_embedded_matches_scoreboard_line() {
    assert!(contains_clock_embedded("FRA 2 - 0 ALB 38:28"));
    assert!(contains_clock_embedded("GS 14:47 e"));
    assert!(!contains_clock_embedded("FRA ALB"));
}

#[test]
fn has_live_match_hud_variants() {
    // 全角冒号 / 分号抖动照认（RecogWalkHardeningTests 对照）。
    let o = obs(vec![w("FRA", 0.06, 0.055), w("38：28", 0.27, 0.055)]);
    assert!(has_live_match_hud(&o));
    // 粘连时钟 3828 + 队名缩写照认；无队名不认。
    let glued = obs(vec![w("FRA", 0.06, 0.055), w("3828", 0.27, 0.055)]);
    assert!(has_live_match_hud(&glued));
    let bare = obs(vec![w("3828", 0.27, 0.055)]);
    assert!(!has_live_match_hud(&bare));
    // 时钟被拆成两个词 + 队名照认。
    let split = obs(vec![
        w("FRA", 0.06, 0.055),
        w("38", 0.27, 0.055),
        w("28", 0.33, 0.055),
    ]);
    assert!(has_live_match_hud(&split));
    // 菜单页左上之外的数字不认（位置门控）。
    let menu = obs(vec![w("FRA", 0.60, 0.50), w("38:28", 0.70, 0.50)]);
    assert!(!has_live_match_hud(&menu));
    // 严格口径 has_scoreboard 不放宽粘连时钟。
    assert!(!has_scoreboard(&glued));
}

#[test]
fn is_replay_cutscene_title_words_and_exclusions() {
    for word in [
        "今天的进球",
        "比赛回放",
        "精彩回放",
        "进球回放",
        "集锦",
        "全场最佳",
    ] {
        assert!(is_replay_cutscene(&obs(vec![w(word, 0.5, 0.2)])), "{word}");
    }
    // 暂停菜单左列同屏印着菜单词：一律不成立。
    let pause = obs(vec![w("跳过比赛", 0.14, 0.13), w("比赛回放", 0.14, 0.35)]);
    assert!(!is_replay_cutscene(&pause));
    let pause2 = obs(vec![w("重新开始", 0.14, 0.28), w("比赛回放", 0.14, 0.35)]);
    assert!(!is_replay_cutscene(&pause2));
    // 普通比赛帧（队名/球员名）不得被误认。
    let plain = obs(vec![
        w("REAL MADRID", 0.30, 0.40),
        w("BARCELONA", 0.60, 0.40),
    ]);
    assert!(!is_replay_cutscene(&plain));
}

#[test]
fn is_skip_overlay_rules() {
    assert!(is_skip_overlay(&obs(vec![w("跳过", 0.5, 0.5)])));
    assert!(is_skip_overlay(&obs(vec![w("回放", 0.5, 0.5)])));
    assert!(is_skip_overlay(&obs(vec![w("SKIP", 0.5, 0.6)])));
    assert!(!is_skip_overlay(&obs(vec![w("SKIP", 0.5, 0.3)])));
    // “跳过比赛”是旧客户端横幅，不是过场提示；暂停菜单的“比赛回放”也排除。
    assert!(!is_skip_overlay(&obs(vec![w("跳过比赛", 0.5, 0.5)])));
    assert!(!is_skip_overlay(&obs(vec![w("比赛回放", 0.5, 0.5)])));
}

#[test]
fn is_in_match_advance_ok_substring_does_not_count() {
    assert!(is_in_match_advance(&obs(vec![w("下一步", 0.5, 0.9)])));
    assert!(is_in_match_advance(&obs(vec![w("0K", 0.5, 0.9)])));
    // 球员名 Koke 含 ok 子串：整词匹配，不算推进键。
    assert!(!is_in_match_advance(&obs(vec![w("Koke", 0.5, 0.5)])));
}

#[test]
fn is_watermark_page_rules() {
    let wm = obs(vec![w("eFootball", 0.50, 0.50), w("11.1.0.1", 0.50, 0.55)]);
    assert!(is_watermark_page(&wm));
    let wm_cn = obs(vec![w("eFootball", 0.50, 0.50), w("实况足球", 0.50, 0.55)]);
    assert!(is_watermark_page(&wm_cn));
    // 真内容：两个以上字母/汉字，或单个汉字。
    let real = obs(vec![w("eFootball", 0.50, 0.50), w("比赛回放", 0.50, 0.55)]);
    assert!(!is_watermark_page(&real));
    let single_cjk = obs(vec![w("eFootball", 0.50, 0.50), w("号", 0.50, 0.55)]);
    assert!(!is_watermark_page(&single_cjk));
    // 完全空页不是水印页（另有黑屏/空等处理）。
    assert!(!is_watermark_page(&obs(vec![])));
}

#[test]
fn text_lines_group_by_row() {
    let o = obs(vec![
        w("B", 0.30, 0.10),
        w("A", 0.10, 0.10),
        w("C", 0.10, 0.50),
    ]);
    let lines = text_lines(&o);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].text, "AB");
    assert_eq!(lines[1].text, "C");
}

#[test]
fn collect_training_frame_tags() {
    let brain = MatchBrain::new();
    // 真主菜单导航条。
    let menu = obs(vec![
        w("游戏主菜单", 0.10, 0.08),
        w("商店", 0.30, 0.08),
        w("学院", 0.50, 0.08),
    ]);
    assert_eq!(
        brain.collect_training_frame(&menu).map(|(t, _)| t),
        Some("train_main_menu")
    );
    // 周活动卡片页。
    let weekly = obs(vec![w("对阵AI", 0.30, 0.30), w("赛事等级", 0.50, 0.30)]);
    assert_eq!(
        brain.collect_training_frame(&weekly).map(|(t, _)| t),
        Some("train_weekly_cards")
    );
    // 锦标赛卡片页。
    let tourney = obs(vec![
        w("锦标赛", 0.30, 0.10),
        w("查看", 0.50, 0.50),
        w("已结束", 0.60, 0.50),
    ]);
    assert_eq!(
        brain.collect_training_frame(&tourney).map(|(t, _)| t),
        Some("train_tournament_cards")
    );
    // 无关帧不抓。
    let plain = obs(vec![w("FRA", 0.06, 0.055), w("38:28", 0.27, 0.055)]);
    assert_eq!(brain.collect_training_frame(&plain), None);
}

#[test]
fn classify_scoreboard_frame_is_in_match() {
    let brain = MatchBrain::new();
    let o = obs(vec![
        w("FRA", 0.06, 0.055),
        w("ALB", 0.20, 0.055),
        w("38:28", 0.27, 0.055),
    ]);
    assert_eq!(brain.classify(&o), PageKind::InMatch);
}

#[test]
fn classify_title_screen_and_full_time() {
    let brain = MatchBrain::new();
    let title = obs(vec![w("eFootball", 0.50, 0.50), w("X", 0.50, 0.60)]);
    assert_eq!(brain.classify(&title), PageKind::TitleScreen);
    let full = obs(vec![w("全场", 0.62, 0.074), w("下一步", 0.86, 0.92)]);
    assert_eq!(brain.classify(&full), PageKind::FullTime);
}

#[test]
fn classify_black_and_watermark() {
    let brain = MatchBrain::new();
    let black = Observation {
        words: vec![],
        mostly_black: true,
        ..Default::default()
    };
    assert_eq!(brain.classify(&black), PageKind::Black);
    // 只有水印词（含中文水印词，避开 TitleScreen 的纯 ASCII 规则）。
    let wm = obs(vec![w("eFootball", 0.50, 0.50), w("实况足球", 0.50, 0.55)]);
    assert_eq!(brain.classify(&wm), PageKind::Watermark);
    // 0 词且不黑：Unknown，不是 Black。
    assert_eq!(brain.classify(&obs(vec![])), PageKind::Unknown);
}

#[test]
fn decide_black_waits_and_title_presses_x() {
    let mut brain = MatchBrain::new();
    let black = Observation {
        words: vec![],
        mostly_black: true,
        ..Default::default()
    };
    assert_eq!(brain.decide(&black), BotAction::Wait(4000));
    let title = obs(vec![w("eFootball", 0.50, 0.50), w("X", 0.50, 0.60)]);
    // G03：标题页按 X 后等 3000ms（C# `PadXPress, 3000`）。
    assert_eq!(
        brain.decide(&title),
        BotAction::WaitAfter(Box::new(BotAction::PressX), 3000)
    );
}

// ---------------- P1-1 / P1-2 / P1-3 ----------------

fn det(class: i32, score: f32, cx: f32, cy: f32) -> crate::Detect {
    crate::Detect {
        c: class,
        s: score,
        x: cx - 0.03,
        y: cy - 0.03,
        w: 0.06,
        h: 0.06,
    }
}

fn obs_d(words: Vec<Word>, detects: Vec<crate::Detect>) -> Observation {
    Observation {
        words,
        detects,
        ..Default::default()
    }
}

/// 真在踢的比赛帧（左上比分框时钟），用来建立比赛上下文。
fn clock_obs() -> Observation {
    obs(vec![
        w("12:34", 0.15, 0.08),
        w("RMA", 0.08, 0.08),
        w("BAR", 0.30, 0.08),
    ])
}

fn brain_in_match() -> MatchBrain {
    let mut brain = MatchBrain::new();
    let _ = brain.decide(&clock_obs());
    assert!(brain.in_match_recently());
    brain
}

/// 有真实像素输入的探针（`has_pixels`，C# 的 `frame is not null` 同义；
/// `pitch_like` 为 false = 画面不是球场）。
fn pixels() -> ScreenProbes {
    ScreenProbes {
        has_pixels: true,
        ..Default::default()
    }
}

#[test]
fn settlement_chain_disables_periodic_back_in_has_confirm() {
    // P1-1：结算页（球员评分 + 下一步 + 确认键）连推 31 拍到 streak 30：
    // 旧逻辑在 streak 30 按 B 退回上一页，下一轮 A 又点回来，无限循环；
    // 链上只允许 A 推进（Confirm 5000），绝不按 B。
    let frame = obs_d(
        vec![w("球员评分", 0.50, 0.20), w("下一步", 0.86, 0.92)],
        vec![det(2, 0.9, 0.50, 0.80)],
    );
    let mut brain = MatchBrain::new();
    assert_eq!(brain.classify(&frame), PageKind::HasConfirm);
    let mut last = BotAction::Nothing;
    for _ in 0..31 {
        last = brain.decide(&frame);
    }
    assert_eq!(brain.screen_streak(), 30);
    assert!(brain.in_settlement_chain());
    assert!(!last.is_back(), "结算链上不该按 B：{last:?}");
    assert_eq!(last, BotAction::Confirm.with_wait(5000));
}

#[test]
fn non_settlement_has_confirm_still_escapes_with_back() {
    // P1-1 对照：非结算 HasConfirm 弹窗连推 31 拍到 streak 30，周期性 B 逃生照常。
    let frame = obs_d(vec![w("确定", 0.50, 0.90)], vec![det(2, 0.9, 0.50, 0.80)]);
    let mut brain = MatchBrain::new();
    assert_eq!(brain.classify(&frame), PageKind::HasConfirm);
    let mut last = BotAction::Nothing;
    for _ in 0..31 {
        last = brain.decide(&frame);
    }
    assert_eq!(brain.screen_streak(), 30);
    assert!(!brain.in_settlement_chain());
    assert_eq!(last, BotAction::Back.with_wait(2400));
}

#[test]
fn settlement_chain_clears_on_menu_page() {
    // P1-1：回到主菜单即出链，之后非结算弹窗的 B 逃生不受影响。
    let mut brain = MatchBrain::new();
    let full = obs(vec![w("全场", 0.62, 0.074), w("下一步", 0.86, 0.92)]);
    assert_eq!(brain.classify(&full), PageKind::FullTime);
    let _ = brain.decide(&full);
    assert!(brain.in_settlement_chain());
    let menu = obs_d(vec![], vec![det(CLASS_MAIN_MENU, 0.9, 0.50, 0.50)]);
    assert_eq!(brain.classify(&menu), PageKind::MainMenu);
    let _ = brain.decide(&menu);
    assert!(!brain.in_settlement_chain());
}

#[test]
fn visual_signature_changes_with_words_and_coords() {
    // P1-2：签名只认（归一化词，量化中心坐标）；词序抖动不改变签名。
    let a = obs(vec![w("前往比赛", 0.5, 0.5)]);
    let same = obs(vec![w("前往比赛", 0.5, 0.5)]);
    let other_word = obs(vec![w("下个赛季", 0.5, 0.5)]);
    let other_coord = obs(vec![w("前往比赛", 0.6, 0.5)]);
    let reordered = obs(vec![w("下个赛季", 0.3, 0.3), w("前往比赛", 0.5, 0.5)]);
    let reordered2 = obs(vec![w("前往比赛", 0.5, 0.5), w("下个赛季", 0.3, 0.3)]);
    assert_eq!(visual_signature(&a), visual_signature(&same));
    assert_ne!(visual_signature(&a), visual_signature(&other_word));
    assert_ne!(visual_signature(&a), visual_signature(&other_coord));
    assert_eq!(visual_signature(&reordered), visual_signature(&reordered2));
    // 0 词帧签名为空且相等。
    assert_eq!(
        visual_signature(&obs(vec![])),
        visual_signature(&obs(vec![]))
    );
}

#[test]
fn screen_streak_resets_when_content_changes_but_page_stays() {
    // P1-2：同一 LeaguePage，内容变了（多了一个词 / 词坐标挪了）streak 归零；
    // 完全相同的帧 streak 继续累加。
    let mut brain = MatchBrain::new();
    let a = obs(vec![w("前往比赛", 0.5, 0.5)]);
    let b = obs(vec![w("前往比赛", 0.5, 0.5), w("下个赛季", 0.3, 0.3)]);
    assert_eq!(brain.classify(&a), PageKind::LeaguePage);
    assert_eq!(brain.classify(&b), PageKind::LeaguePage);
    brain.decide(&a);
    assert_eq!(brain.screen_streak(), 0);
    brain.decide(&a);
    assert_eq!(brain.screen_streak(), 1);
    brain.decide(&b);
    assert_eq!(brain.screen_streak(), 0);
    let c = obs(vec![w("前往比赛", 0.6, 0.5), w("下个赛季", 0.3, 0.3)]);
    brain.decide(&c);
    assert_eq!(brain.screen_streak(), 0);
    brain.decide(&c);
    assert_eq!(brain.screen_streak(), 1);
    brain.decide(&c);
    assert_eq!(brain.screen_streak(), 2);
}

#[test]
fn cutscene_many_words_no_hud_taps_fast() {
    // P1-3：比分板 + 球员姓名条，22 词、无 HUD、无草地——旧规则（InMatch ≤8 词、
    // Unknown ≤12 词）会落到 IdleTap / Wait(4000)；C# cutsceneWaiting 无词数门，
    // 首拍即 600ms 按 A。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("REAL MADRID", 0.30, 0.40),
        w("BARCELONA", 0.60, 0.40),
        w("MBAPPE", 0.30, 0.50),
        w("BELLINGHAM", 0.60, 0.50),
        w("VINICIUS", 0.30, 0.55),
        w("PEDRI", 0.60, 0.55),
        w("YAMAL", 0.30, 0.60),
        w("LEWANDOWSKI", 0.60, 0.60),
        w("COURTOIS", 0.30, 0.65),
        w("TER STEGEN", 0.60, 0.65),
        w("RODRIGO", 0.30, 0.70),
        w("GAVI", 0.60, 0.70),
        w("KOUND", 0.30, 0.75),
        w("BALDE", 0.60, 0.75),
        w("10", 0.30, 0.80),
        w("9", 0.60, 0.80),
        w("7", 0.30, 0.85),
        w("8", 0.60, 0.85),
        w("5", 0.30, 0.90),
        w("4", 0.60, 0.90),
        w("11", 0.30, 0.95),
        w("2", 0.60, 0.95),
    ]);
    assert_eq!(o.word_count(), 22);
    assert_eq!(brain.classify(&o), PageKind::Unknown);
    assert!(!has_live_match_hud(&o));
    assert_eq!(
        brain.decide_with_probes(&o, &pixels()),
        BotAction::Confirm.with_wait(600)
    );
}

#[test]
fn cutscene_zero_words_never_presses() {
    // P1-3 护栏：0 词帧（黑屏 / 捕获退化）绝不按键，只等。
    let mut brain = brain_in_match();
    assert_eq!(
        brain.decide_with_probes(&obs(vec![]), &pixels()),
        BotAction::Wait(4000)
    );
}

#[test]
fn cutscene_settlement_frame_does_not_fast_press() {
    // P1-3 护栏：结算证据页（球员评分 / 本场最佳）+ 22 词、无 HUD——
    // cutsceneWaiting 明确排除结算页；首拍只等，不快按 A。
    let mut brain = brain_in_match();
    let o = obs(vec![
        w("球员评分", 0.50, 0.15),
        w("本场最佳", 0.50, 0.25),
        w("MBAPPE", 0.30, 0.50),
        w("BELLINGHAM", 0.60, 0.50),
        w("VINICIUS", 0.30, 0.55),
        w("PEDRI", 0.60, 0.55),
        w("YAMAL", 0.30, 0.60),
        w("LEWANDOWSKI", 0.60, 0.60),
        w("COURTOIS", 0.30, 0.65),
        w("TER STEGEN", 0.60, 0.65),
        w("RODRIGO", 0.30, 0.70),
        w("GAVI", 0.60, 0.70),
        w("KOUND", 0.30, 0.75),
        w("BALDE", 0.60, 0.75),
        w("10", 0.30, 0.80),
        w("9", 0.60, 0.80),
        w("7", 0.30, 0.85),
        w("8", 0.60, 0.85),
        w("5", 0.30, 0.90),
        w("4", 0.60, 0.90),
        w("11", 0.30, 0.95),
        w("2", 0.60, 0.95),
    ]);
    assert_eq!(o.word_count(), 22);
    assert!(is_settlement_evidence(&o));
    assert_eq!(
        brain.decide_with_probes(&o, &pixels()),
        BotAction::Wait(4000)
    );
    assert!(brain.in_settlement_chain());
}

#[test]
fn league_item_list_is_known_without_yolo_or_focus_but_rejects_overlay() {
    let word = |text: &str, x, y| crate::Word { text: text.into(), x, y, w: 0.06, h: 0.02, score: 0.9 };
    let mut obs = Observation {
        words: vec![
            word("我的联赛物品", 0.13, 0.09), word("状态:普通+", 0.22, 0.24),
            word("状态:好+", 0.22, 0.41), word("经验值:2x", 0.22, 0.74),
            word("返回", 0.08, 0.91), word("商品详情", 0.55, 0.91),
        ],
        ..Observation::default()
    };
    obs.probes.has_pixels = true;
    assert_eq!(MatchBrain::new().classify_with_probes(&obs, &obs.probes), PageKind::ItemList);
    assert_eq!(crate::scenarios::classify_menu(&obs), crate::scenarios::MenuScreen::ItemList);
    let mut words = obs.words.clone();
    words.push(word("付款确认", 0.46, 0.38));
    obs.replace_words(words);
    assert!(!has_league_item_list_layout(&obs));
    assert_ne!(MatchBrain::new().classify_with_probes(&obs, &obs.probes), PageKind::ItemList);
    let mut words = obs.words.clone();
    words.retain(|w| !matches!(w.text.as_str(), "付款确认" | "商品详情"));
    obs.replace_words(words);
    assert!(!has_league_item_list_layout(&obs));
}

#[test]
fn pre_kickoff_cutscene_presses_confirm_even_without_skip_or_chinese() {
    let mut brain = MatchBrain::new();
    let start_obs = obs(vec![w("球场", 0.50, 0.90), w("下一步", 0.86, 0.92)]);
    assert_eq!(brain.classify_with_probes(&start_obs, &pixels()), PageKind::MatchStartPage);
    let _ = brain.decide_with_probes(&start_obs, &pixels());
    assert!(brain.in_pre_kickoff_window());

    // 0-word non-black bus / tunnel cutscene before "跳过 A >" appears
    let zero_word = Observation {
        probes: pixels(),
        mostly_black: false,
        ..Observation::default()
    };
    assert_eq!(brain.classify_with_probes(&zero_word, &zero_word.probes), PageKind::Unknown);
    assert_eq!(
        brain.decide_with_probes(&zero_word, &zero_word.probes),
        BotAction::Confirm.with_wait(500)
    );

    // ASCII-only dressing-room cutscene ("Home Team Dressingroom", "FPS 120")
    let ascii_room = Observation {
        words: vec![w("Home Team Dressingroom", 0.80, 0.12), w("FPS 120", 0.10, 0.05)],
        probes: pixels(),
        mostly_black: false,
        ..Observation::default()
    };
    assert_eq!(
        brain.decide_with_probes(&ascii_room, &ascii_room.probes),
        BotAction::Confirm.with_wait(500)
    );

    // Safety guard: black frame must Wait, not press Confirm
    let black = Observation {
        probes: pixels(),
        mostly_black: true,
        ..Observation::default()
    };
    assert_eq!(brain.decide_with_probes(&black, &black.probes), BotAction::Wait(4000));

    // Safety guard: unlabelled popup button or stale evidence must NOT press Confirm
    let mut popup_like = zero_word.clone();
    popup_like.probes.unlabelled_popup_button = true;
    assert_ne!(
        brain.decide_with_probes(&popup_like, &popup_like.probes),
        BotAction::Confirm.with_wait(500)
    );
    let mut stale = zero_word.clone();
    stale.evidence_stale = true;
    assert_ne!(
        brain.decide_with_probes(&stale, &stale.probes),
        BotAction::Confirm.with_wait(500)
    );

    // Kit selection refreshes the pre-kickoff window too.
    let kit = obs(vec![
        w("主场球衣", 0.30, 0.90),
        w("客场球衣", 0.55, 0.90),
        w("下一步", 0.86, 0.92),
    ]);
    assert_eq!(brain.classify_with_probes(&kit, &pixels()), PageKind::MatchStartPage);

    // Once InMatch is observed, 0-word Unknown must NOT press Confirm under pre-kickoff rule.
    let _ = brain.decide_with_probes(&clock_obs(), &pixels());
    assert!(!brain.in_pre_kickoff_window());
    assert_ne!(
        brain.decide_with_probes(&zero_word, &zero_word.probes),
        BotAction::Confirm.with_wait(500)
    );
}

#[test]
fn pixel_has_confirm_with_cancel_and_empty_buttons_waits() {
    let mut brain = MatchBrain::new();
    let mut o = obs(vec![w("确定", 0.45, 0.70), w("取消", 0.55, 0.70)]);
    o.probes.has_pixels = true;
    o.probes.unlabelled_popup_button = true;
    let text = DecisionText::new(&o);
    for streak in 0..4 {
        let act = brain.decide_has_confirm(&o, &text, streak);
        assert!(matches!(act, BotAction::Wait(_)), "streak {streak} emitted {act:?}");
    }
}

#[test]
fn pixel_difficulty_page_never_hits_unknown_probe_confirm() {
    let mut brain = MatchBrain::new();
    let mut o = obs(vec![w("选择赛事等级", 0.50, 0.08), w("业余", 0.50, 0.40)]);
    o.probes.has_pixels = true;
    let act = brain.decide_unknown(&o, &o.probes, PageKind::DifficultyPage, UNKNOWN_PROBE_A_STREAK);
    assert!(!act.is_confirm(), "pixel DifficultyPage must not blind-confirm: {act:?}");
}

#[test]
fn boot_splash_live_update_waits_and_resumes_login_after_completion() {
    let mut brain = MatchBrain::new();
    let boot = obs(vec![
        w("按“确认”按钮", 0.50, 0.80),
        w("法律及隐私政策", 0.50, 0.90),
    ]);
    let first = brain.decide_with_probes(&boot, &boot.probes);
    assert_eq!(first, BotAction::DpadDown);

    let updating = obs(vec![
        w("实时更新正在进行", 0.50, 0.40),
        w("应用实时更新可确保你使用最新的球队选手名单和球员数据。", 0.50, 0.48),
        w("2%", 0.50, 0.55),
        w("按“确认”按钮", 0.50, 0.80),
        w("法律及隐私政策", 0.50, 0.90),
    ]);
    assert_eq!(
        brain.classify_with_probes(&updating, &updating.probes),
        PageKind::BootSplash
    );
    assert_eq!(
        brain.decide_with_probes(&updating, &updating.probes),
        BotAction::Wait(2500)
    );

    let resumed = brain.decide_with_probes(&boot, &boot.probes);
    assert_eq!(resumed, BotAction::DpadDown);

    let rating = obs(vec![w("实时更新评价", 0.50, 0.50)]);
    assert!(!is_live_update_in_progress(&rating));
}

#[test]
#[ignore = "requires local OCR models and EFB_LIVE_UPDATE_SHOT image"]
fn actual_boot_splash_live_update_ocr_both_tiers() {
    use v2_core::config::OcrModelTier;
    use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

    let shot = std::env::var("EFB_LIVE_UPDATE_SHOT")
        .expect("set EFB_LIVE_UPDATE_SHOT to the screenshot path");
    let (bgra, w, h) = load_image_bgra(std::path::Path::new(&shot)).unwrap();
    let frame = Frame { bgra, w, h, stride: w * 4, dbg: String::new() };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let model = root.join("src/EfootballBot/models");

    for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
        let mut vision = Vision::from_models_dir(
            &model,
            Ep::Cpu,
            VisionOptions {
                tier,
                det_limit: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let cfg = v2_core::AppConfig {
            ocr_tier: tier,
            ..Default::default()
        };
        let mut engine = crate::engine::BotEngine::new(cfg);
        let observed = engine.observe(&frame, &mut vision).unwrap();
        let words: Vec<_> = observed
            .words
            .iter()
            .map(|word| format!("{:?}({:.2})", word.text, word.score))
            .collect();
        let live_update = is_live_update_in_progress(&observed);
        let mut brain = MatchBrain::new();
        let page = brain.classify_with_probes(&observed, &observed.probes);
        let action = brain.decide_with_probes(&observed, &observed.probes);
        println!("TIER={tier:?} res={w}x{h} words={}", words.join(" | "));
        println!("  joined={:?}", observed.joined_text());
        println!("  live_update={live_update} page={page:?} action={action:?}");
        assert!(live_update, "{tier:?} failed to detect live update modal");
        assert_eq!(page, PageKind::BootSplash, "{tier:?} misclassified page");
        assert_eq!(action, BotAction::Wait(2500), "{tier:?} did not wait on live update");
    }
}
