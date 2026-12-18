use v2_bot::scenarios::weekly::{classify_weekly, WeeklyScenario, WkScreen};
use v2_bot::{BotAction, Observation, Scenario, Word};
use v2_core::AppConfig;
use v2_bot::probes::WeeklySettingsRow::{self, *};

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

fn focus(mut obs: Observation, row: WeeklySettingsRow) -> Observation {
    obs.probes.weekly_settings_focus = Some(row);
    obs
}

fn check(s: &mut WeeklyScenario, obs: &Observation, cfg: &AppConfig, action: BotAction) {
    assert_eq!(s.step(obs, cfg).inner(), &action);
}

#[test]
fn both_switches_wrong_correct_auto_first_then_prove_flexible_disabled() {
    let c = cfg();
    let both = panel(Layout::Four, "关", "开");
    let flex_only = panel(Layout::Four, "开", "开");
    let done = panel(Layout::Four, "开", "关");
    let mut s = entered(&both, &c);
    check(&mut s, &focus(both.clone(), Difficulty), &c, BotAction::DpadDown);
    check(&mut s, &focus(both.clone(), Team), &c, BotAction::DpadDown);
    check(&mut s, &focus(both, Auto), &c, BotAction::Confirm);
    check(&mut s, &focus(flex_only.clone(), Auto), &c, BotAction::DpadDown);
    check(&mut s, &focus(flex_only, Flexible), &c, BotAction::Confirm);
    check(&mut s, &done, &c, BotAction::Back);
    let mut ready = entered(&done, &c);
    check(&mut ready, &done, &c, BotAction::Back);
}

#[test]
fn flexible_only_never_queues_nine_up_from_difficulty_or_confirms_on_other_rows() {
    let c = cfg();
    let obs = panel(Layout::Four, "开", "开");
    let mut s = entered(&obs, &c);
    for row in [Difficulty, Team, Auto] {
        check(&mut s, &focus(obs.clone(), row), &c, BotAction::DpadDown);
    }
    let mut stale = focus(obs.clone(), Flexible);
    stale.evidence_stale = true;
    check(&mut s, &stale, &c, BotAction::Wait(220));
    check(&mut s, &focus(obs, Flexible), &c, BotAction::Confirm);
}

#[test]
fn auto_only_and_three_row_variant_follow_actual_focus() {
    let c = cfg();
    let auto = panel(Layout::Three, "关", "关");
    let done = panel(Layout::Three, "开", "关");
    let mut s = entered(&auto, &c);
    check(&mut s, &focus(auto.clone(), Flexible), &c, BotAction::DpadUp);
    check(&mut s, &focus(auto, Auto), &c, BotAction::Confirm);
    check(&mut s, &done, &c, BotAction::Back);
}

#[test]
fn challenge_keeps_existing_two_row_navigation() {
    let c = cfg();
    for (auto, flexible, offset) in [("关", "关", 0), ("开", "开", 1)] {
        let obs = panel(Layout::Challenge, auto, flexible);
        let mut s = entered(&obs, &c);
        check_tap(&mut s, &obs, &c, offset);
    }
}

#[test]
fn missing_team_or_unknown_focus_does_not_authorize_a_key_or_start() {
    let c = cfg();
    let missing_team = focus(panel(Layout::MissingTeamOcr, "开", "开"), Difficulty);
    let mut s = entered(&missing_team, &c);
    check(&mut s, &missing_team, &c, BotAction::Wait(600));
    let missing_focus = panel(Layout::Four, "开", "开");
    for _ in 0..6 { check(&mut s, &missing_focus, &c, BotAction::Wait(600)); }
    check(&mut s, &missing_focus, &c, BotAction::Nothing);
    assert!(s.should_stop());
}

#[test]
fn settings_focus_probe_requires_one_bright_row_on_a_verified_panel() {
    let obs = panel(Layout::Four, "开", "开");
    let cases = [
        (1_u8, Some(Difficulty)),
        (2, Some(Team)),
        (4, Some(Auto)),
        (8, Some(Flexible)),
        (3, None),
        (0, None),
    ];
    for (mask, selected) in cases {
        let (w, h) = (640_u32, 360_u32);
        let mut f = v2_vision::Frame {
            w, h, stride: w * 4, bgra: [45_u8, 40, 40, 255].repeat((w*h) as usize),
            dbg: String::new(),
        };
        for (i, row_y) in [0.191_f32, 0.325, 0.459, 0.593].into_iter().enumerate() {
            let center = ((row_y + 0.134 * 0.34) * h as f32) as usize;
            let color = if mask & (1 << i) != 0 { [255, 255, 255, 255] } else { [75, 70, 70, 255] };
            for y in center - 9..=center + 9 {
                for x in 345..610 {
                    let n = (y * w as usize + x) * 4;
                    f.bgra[n..n+4].copy_from_slice(&color);
                }
            }
        }
        let probes = v2_bot::probes::compute_screen_probes(&f, &obs.words);
        assert_eq!(probes.weekly_settings_focus, selected);
    }
}
