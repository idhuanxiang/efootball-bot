use v2_bot::scenarios::weekly::{classify_weekly, WeeklyScenario, WkScreen};
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::AppConfig;

fn word(text: &str, x: f32, y: f32) -> Word {
    Word { text: text.into(), x, y, w: 0.09, h: 0.022, score: 0.95 }
}

#[derive(Copy, Clone)]
enum Layout { Four, Three, Challenge, MissingTeamOcr }

fn panel(layout: Layout, auto: &str, flexible: &str) -> Observation {
    let mut words = vec![word("活动设置", 0.55, 0.10), word("完成", 0.55, 0.91)];
    let auto_y = match layout {
        Layout::Four | Layout::MissingTeamOcr => 0.448,
        Layout::Three => 0.314,
        Layout::Challenge => 0.180,
    };
    if matches!(layout, Layout::Challenge) {
        // Both labels are visible on the dimmed card, not in the settings panel.
        words.extend([word("赛事等级", 0.33, 0.53), word("顶尖球员", 0.34, 0.58), word("完成的条件", 0.32, 0.20)]);
    } else {
        words.extend([word("赛事等级", 0.55, 0.180), word("超级球星", 0.55, 0.226)]);
    }
    if matches!(layout, Layout::Four) {
        words.extend([word("选择的球队", 0.55, 0.314), word("Madrid Chamartin B", 0.55, 0.36)]);
    }
    words.extend([word("自动控制", 0.55, auto_y), word(auto, 0.55, auto_y + 0.046),
        word("弹性自动控制", 0.55, auto_y + 0.134), word(flexible, 0.55, auto_y + 0.180)]);
    let mut obs=Observation { words, ..Observation::default() };
    obs.probes.has_pixels=true;
    obs
}

fn cfg() -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.weekly.event_level = "超级球星".into();
    cfg
}

fn entered(obs: &Observation, cfg: &AppConfig) -> WeeklyScenario {
    assert_eq!(classify_weekly(obs), WkScreen::EventSettings);
    let mut s=WeeklyScenario::new();
    assert_eq!(s.step(obs, cfg), BotAction::Wait(800));
    s
}

fn check_tap(s: &mut WeeklyScenario, obs: &Observation, cfg: &AppConfig, offset: usize) {
    for _ in 0..9 { assert_eq!(s.step(obs, cfg), BotAction::DpadUp); }
    for _ in 0..offset { assert_eq!(s.step(obs, cfg), BotAction::DpadDown); }
    assert_eq!(s.step(obs, cfg), BotAction::Confirm);
}

#[test]
fn ordinary_offsets_follow_the_visible_team_row_and_read_back_one_switch_at_a_time() {
    let c=cfg();
    let both_wrong=panel(Layout::Four, "关", "开");
    let flex_only=panel(Layout::Four, "开", "开");
    let done=panel(Layout::Four, "开", "关");
    let mut s=entered(&both_wrong, &c);
    check_tap(&mut s, &both_wrong, &c, 2);
    check_tap(&mut s, &flex_only, &c, 3);
    assert_eq!(s.step(&done, &c), BotAction::Back);
    let mut ready=entered(&done, &c);
    assert_eq!(ready.step(&done, &c), BotAction::Back);
    let auto_only=panel(Layout::Four, "关", "关");
    let mut s=entered(&auto_only, &c);
    check_tap(&mut s, &auto_only, &c, 2);
    assert_eq!(s.step(&done, &c), BotAction::Back);
}

#[test]
fn three_row_variant_keeps_old_offsets_and_challenge_uses_its_two_settings_rows() {
    let c=cfg();
    for (layout, auto, flexible, offset) in [
        (Layout::Three, "关", "关", 1),
        (Layout::Three, "开", "开", 2),
        (Layout::Challenge, "关", "关", 0),
        (Layout::Challenge, "开", "开", 1),
    ] {
        let obs=panel(layout, auto, flexible);
        let mut s=entered(&obs, &c);
        check_tap(&mut s, &obs, &c, offset);
    }
}

#[test]
fn a_missed_team_label_does_not_make_a_four_row_layout_three_rows() {
    let c=cfg();
    let obs=panel(Layout::MissingTeamOcr, "开", "开");
    let mut s=entered(&obs, &c);
    assert_eq!(s.step(&obs, &c), BotAction::Wait(600));
    assert_eq!(s.step(&obs, &c), BotAction::Wait(600));
    let recovered=panel(Layout::Four, "开", "开");
    check_tap(&mut s, &recovered, &c, 3);
}
