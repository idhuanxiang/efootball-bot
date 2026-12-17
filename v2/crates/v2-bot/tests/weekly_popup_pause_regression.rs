use std::time::Duration;
use v2_bot::engine::BotEngine;
use v2_bot::popup_brain::PopupButton;
use v2_bot::scenarios::weekly::{classify_weekly, WeeklyScenario, WkScreen};
use v2_bot::scenarios::MyLeagueScenario;
use v2_bot::{BotAction, Detect, Observation, Scenario, Word};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32) -> Word {
    Word { text: text.into(), x, y, w: 0.09, h: 0.022, score: 0.95 }
}
fn observation(words: Vec<Word>) -> Observation {
    let mut obs = Observation { words, ..Observation::default() };
    obs.probes.has_pixels = true;
    obs
}
fn button(label: &str, confirm: bool, y: f32, luma: i32) -> PopupButton {
    PopupButton { label: label.into(), is_confirm: confirm, center_x: 0.5, center_y: y,
        w: 0.05, h: 0.04, luma, accent: 0.0 }
}
fn weekly_engine(cfg: &AppConfig) -> BotEngine {
    let mut e = BotEngine::new(cfg.clone());
    e.register(Box::new(WeeklyScenario::new()));
    e
}
fn earlier_popup() -> Observation {
    observation(vec![word("前往比赛", 0.15, 0.25), word("胜场积分", 0.76, 0.25),
        word("测试先前普通弹窗", 0.45, 0.39), word("OK", 0.45, 0.66)])
}
fn receipt() -> Observation {
    let mut title = word("获得的活动积分", 0.40, 0.50);
    title.w = 0.20;
    title.h = 0.063;
    let mut obs = observation(vec![title, word("OK", 0.48, 0.71)]);
    obs.popup_buttons.push(button("ok", true, 0.73, 255));
    obs
}

#[test]
fn verified_weekly_receipt_replaces_old_generic_popup_once_but_cannot_self_transition() {
    let cfg = AppConfig::default();
    let mut s = WeeklyScenario::new();
    assert_eq!(s.step(&earlier_popup(), &cfg), BotAction::Confirm);
    assert_eq!(s.pending_ui_transition(), Some("每周活动弹窗 → 下一页"));
    let receipt = receipt();
    assert_eq!(classify_weekly(&receipt), WkScreen::EntryPopup);
    assert!(s.ui_transition_reached(&receipt));
    assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
    assert!(!s.ui_transition_reached(&receipt));
    assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
    std::thread::sleep(Duration::from_millis(820));
    assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
    let home = observation(vec![word("前往比赛", 0.15, 0.25), word("胜场积分", 0.76, 0.25)]);
    assert!(s.ui_transition_reached(&home));
    assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
    assert!(s.pending_ui_transition().is_none());

    let mut e = weekly_engine(&cfg);
    assert_eq!(e.tick(&earlier_popup()), BotAction::Confirm);
    assert_eq!(e.tick(&receipt), BotAction::Confirm);
    assert_eq!(e.tick(&receipt), BotAction::Wait(220));
}

#[test]
fn stale_ambiguous_or_unfocused_receipt_keeps_the_old_protection() {
    let cfg = AppConfig::default();
    for difficulty in 0..5 {
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&earlier_popup(), &cfg), BotAction::Confirm);
        let mut obs = receipt();
        match difficulty {
            0 => obs.evidence_stale = true,
            1 => obs.probes.unlabelled_popup_button = true,
            2 => obs.popup_buttons.push(button("取消", false, 0.80, 30)),
            3 => obs.popup_buttons[0].luma = 30,
            4 => obs.mostly_black = true,
            _ => unreachable!(),
        }
        if !obs.evidence_stale && !obs.mostly_black {
            assert!(!s.ui_transition_reached(&obs));
        }
        assert_eq!(s.step(&obs, &cfg), BotAction::Wait(220));
        assert!(s.pending_ui_transition().is_some());
    }
}

fn pause(replay: bool, skip: bool) -> Observation {
    let mut words = vec![word("18:54", 0.60, 0.12), word("指令表", 0.08, 0.15),
        word("重新开始", 0.08, 0.54), word("放弃", 0.08, 0.71),
        word("球队数据", 0.55, 0.32), word("控球率", 0.55, 0.42),
        word("返回", 0.08, 0.93), word("设置", 0.35, 0.93)];
    if replay { words.push(word("比赛回放", 0.08, 0.36)); }
    if skip { words.extend([word("跳过比赛", 0.08, 0.25), word("对局获胜", 0.09, 0.30)]); }
    observation(words)
}
fn confirm_detection(x: f32) -> Detect {
    Detect { c: 2, s: 0.88, x, y: 0.45, w: 0.14, h: 0.07 }
}

#[test]
fn weekly_no_skip_pause_never_presses_confirm_and_preserves_other_routes() {
    let cfg = AppConfig::default();
    for (replay, button_x) in [(true, None), (false, Some(0.06)), (true, Some(0.06)), (true, Some(0.43))] {
        let mut obs = pause(replay, false);
        if let Some(x) = button_x { obs.detects.push(confirm_detection(x)); }
        let mut e = weekly_engine(&cfg);
        let expected = if button_x == Some(0.43) { BotAction::Wait(220) } else { BotAction::Back.with_wait(2600) };
        assert_eq!(e.tick(&obs), expected);
        assert_eq!(e.last_page_label(), "比赛暂停菜单");
    }
    let mut same_base_other_mode = BotEngine::new(cfg.clone());
    same_base_other_mode.register(Box::new(MyLeagueScenario::new()));
    let _ = same_base_other_mode.tick(&pause(true, false));
    assert_eq!(same_base_other_mode.last_page_label(), "确认/下一步页");
    let mut e = weekly_engine(&cfg);
    assert_eq!(e.tick(&pause(true, true)), BotAction::Confirm.with_wait(2600));
    assert_eq!(e.last_page_label(), "比赛暂停菜单");

    let mut modal = pause(true, false);
    modal.words.extend([word("确定", 0.45, 0.50), word("取消", 0.45, 0.66)]);
    modal.popup_buttons.extend([button("确定", true, 0.52, 30), button("取消", false, 0.68, 245)]);
    let mut e = weekly_engine(&cfg);
    let action = e.tick(&modal);
    assert!(!action.is_confirm() && !action.is_back());
    assert_eq!(e.last_page_label(), "确认/下一步页");

    let mut live = observation(vec![word("JUB", 0.04, 0.08), word("SET", 0.24, 0.08), word("41:54", 0.31, 0.08)]);
    live.probes.pitch_like = true;
    let replay = observation(vec![word("比赛回放", 0.15, 0.11), word("跳过", 0.82, 0.91)]);
    let mut e = weekly_engine(&cfg);
    let _ = e.tick(&live);
    assert!(e.tick(&replay).is_confirm());
    assert_ne!(e.last_page_label(), "比赛暂停菜单");
    let commands = observation(vec![word("指令表", 0.10, 0.10), word("进攻技能", 0.26, 0.20),
        word("防守技能", 0.45, 0.20), word("基本指令", 0.63, 0.20), word("返回", 0.08, 0.93)]);
    let mut e = weekly_engine(&cfg);
    assert!(!e.tick(&commands).is_confirm());
    assert_ne!(e.last_page_label(), "比赛暂停菜单");
}
