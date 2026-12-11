//! Lightweight evidence-scoring. No capture, inference, sleeps, input, or I/O.
//! Scores express strength of present evidence, not probabilities.
use crate::Observation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Hub,
    Home,
    Points,
    Result,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vote {
    pub page: Page,
    pub score: u8,
    pub margin: u8,
}

const MIN_SCORE: u8 = 69;
const MIN_MARGIN: u8 = 14;
fn choose(scores: [u8; 4]) -> Vote {
    let labels = [Page::Hub, Page::Home, Page::Points, Page::Result];
    let (mut best, mut second, mut idx) = (0, 0, 0);
    for (i, pts) in scores.into_iter().enumerate() {
        if pts > best {
            second = best;
            best = pts;
            idx = i;
        } else {
            second = second.max(pts);
        }
    }
    let margin = best - second;
    Vote {
        page: if best >= MIN_SCORE && margin >= MIN_MARGIN {
            labels[idx]
        } else {
            Page::Unknown
        },
        score: best,
        margin,
    }
}

fn has_hub_heading(o: &Observation) -> bool {
    let top = |word: &crate::Word| word.y + word.h * 0.5 < 0.27;
    let first = o.words.iter().filter(|word| top(word));
    for l in first {
        if l.text.trim() == "比赛" {
            return true;
        }
        // Tiny sometimes emits the two characters separately. Only join
        // neighbouring glyphs on the same top row, not an arbitrary substring.
        if l.text.trim() == "比"
            && o.words.iter().any(|r| {
                let gap = r.x - (l.x + l.w);
                top(r)
                    && r.text.trim() == "赛"
                    && r.x > l.x
                    && (r.y - l.y).abs() < 0.023
                    && (-0.015..=0.04).contains(&gap)
            })
        {
            return true;
        }
    }
    false
}

/// Opt in only at an ordinary navigation seam. Existing specific page and
/// dialog decisions win; a vote never authorizes a button or completes a match.
pub(crate) fn refine_my_league_navigation(
    obs: &Observation,
    original: crate::scenarios::MenuScreen,
) -> crate::scenarios::MenuScreen {
    use crate::scenarios::MenuScreen;
    if !matches!(original, MenuScreen::Unknown | MenuScreen::LeaguePage)
        || !obs.probes.has_pixels
        || obs.evidence_stale
        || obs.mostly_black
        || obs.probes.pitch_like
        || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button
        || (original == MenuScreen::LeaguePage
            && !obs
                .words
                .iter()
                .any(|w| w.y < 0.27 && matches!(w.text.trim(), "比" | "比赛")))
        || obs.popup_buttons.iter().any(|b| {
            (0.30..=0.80).contains(&b.center_y)
                && (b.is_confirm || matches!(b.label.as_str(), "取消" | "关闭"))
        })
    {
        return original;
    }
    let exact_header = obs
        .words
        .iter()
        .any(|w| w.y + w.h * 0.5 < 0.27 && w.text.trim() == "比赛");
    let Some(focus) = obs.focused_hub_slot.filter(|_| !obs.hub_focus_needs_retry) else {
        return original;
    };
    if exact_header || !has_hub_heading(obs) {
        return original;
    }
    let Some(&(lo, hi)) = crate::hub_tiles::HUB_SLOT_RANGES.get(focus) else {
        return original;
    };
    let titles = crate::hub_tiles::collect_tiles_for_focus(obs);
    let Some((_, focused_title)) = titles.iter().find(|(x, _)| (lo..hi).contains(x)) else {
        return original;
    };
    if !titles.iter().any(|(x, title)| {
        title != focused_title
            && crate::hub_tiles::HUB_SLOT_RANGES
                .iter()
                .enumerate()
                .any(|(slot, (start, end))| slot != focus && (*start..*end).contains(x))
    }) {
        return original;
    }
    let vote = classify(obs);
    if vote.page == Page::Hub && vote.score >= 80 && vote.margin >= 20 {
        MenuScreen::MatchHub
    } else {
        // All other votes stay diagnostic; original code owns decisions.
        original
    }
}

pub fn classify(o: &Observation) -> Vote {
    if o.evidence_stale || o.mostly_black || o.words.is_empty() {
        return choose([0; 4]);
    }
    let j = o.normalized_joined();
    let has = |s: &str| j.contains(s);
    let any = |ss: &[&str]| ss.iter().any(|s| has(s));
    if any(&[
        "付款确认",
        "物品已过期",
        "重新连接",
        "收到我的联赛积分",
        "联赛积分领取",
        "添加控制器",
        "下一场是关键比赛",
        "获取机会交易",
        "选择要使用的物品",
    ]) {
        return choose([0; 4]);
    }
    let zone = |s: &str, lo: f32, hi: f32| {
        o.words.iter().any(|w| {
            let y = w.y + w.h * 0.5;
            y >= lo && y < hi && w.text.contains(s)
        })
    };
    let at_top = has_hub_heading(o);
    let home_cta = any(&["前往比赛", "下个赛季"]);
    let home_sections = [
        any(&["赛程表", "比赛日"]),
        any(&["最近5场比赛", "比赛记录"]),
        any(&["赛季纪录", "赛季记录"]),
        any(&["赛事信息", "建议"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;
    let hub_groups = [
        has("我的联赛"),
        any(&["活动", "锦标赛", "eFootball联赛"]),
        any(&["好友比赛", "友谊赛", "初出茅庐", "自定义"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;
    let mut hub = 0;
    if !o.probes.pitch_like
        && !home_cta
        && at_top
        && (hub_groups >= 2 || o.focused_hub_slot.is_some() && hub_groups >= 1)
    {
        hub = (56
            + hub_groups * 9
            + if o.focused_hub_slot.is_some() && !o.hub_focus_needs_retry {
                16
            } else {
                0
            })
        .min(100);
    }

    let mut home = 0;
    let specific_home =
        any(&["赛程表", "赛季纪录", "赛季记录"]) && any(&["我的联赛积分", "兑换积分"]);
    if !o.probes.pitch_like
        && (home_cta && (home_sections >= 2 || specific_home) || home_sections >= 3 && has("排名"))
    {
        home = (if home_cta { 45 } else { 29 })
            + home_sections * 13
            + if any(&["排名", "我的联赛积分", "兑换积分"]) {
                11
            } else {
                0
            };
    }

    let mut points = 0;
    let points_top = zone("我的联赛积分", 0.0, 0.33) || zone("兑换积分", 0.0, 0.33);
    let redeem_groups = has("租借球员") && any(&["我的联赛物品", "联赛物品"]);
    if !home_cta
        && home_sections == 0
        && !o.probes.pitch_like
        && (points_top && has("租借球员") || redeem_groups && has("我的联赛积分"))
    {
        points = 52 + if points_top { 20 } else { 0 } + if redeem_groups { 22 } else { 0 };
    }

    let result_header = any(&["全场结束", "比赛结束", "全场", "终场", "赛事结束", "满场"]);
    let possession = any(&["控球率", "控球时间"]);
    let match_stat = [
        possession,
        any(&["射门", "射正"]),
        any(&["角球", "犯规"]),
        any(&["传球", "抢断", "扑救"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;
    let mut result = 0;
    let result_title_pos = ["全场", "比赛结束", "终场", "赛事结束"]
        .iter()
        .any(|s| zone(s, 0.0, 0.35));
    if result_header
        && (!o.probes.pitch_like || match_stat >= 2)
        && !home_cta
        && !any(&["比赛历史", "比赛记录", "上半场", "下半场"])
    {
        result = (52
            + match_stat * 10
            + if has("下一步") || result_title_pos {
                20
            } else {
                0
            })
        .min(100);
    } else if !home_cta
        && home_sections == 0
        && possession
        && match_stat >= 3
        && has("下一步")
        && !has("比赛历史")
    {
        result = (49 + match_stat * 10 + 10).min(100);
    }
    // A centered popup can leave full background OCR visible. Leave normal
    // popup/focus handling untouched if its pixel/word evidence is present.
    if o.probes.dialog_panel_on_black && any(&["确定", "取消", "关闭", "确认"]) {
        return choose([0; 4]);
    }
    choose([hub, home.min(100), points.min(100), result])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;
    fn obs(xs: &[(&str, f32)]) -> Observation {
        Observation {
            words: xs
                .iter()
                .map(|&(text, y)| Word {
                    text: text.into(),
                    x: 0.1,
                    y,
                    w: 0.10,
                    h: 0.02,
                    score: 0.9,
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn runtime_recovers_a_split_hub_heading_but_preserves_protected_states() {
        use crate::scenarios::{classify_menu, MenuScreen};
        let mut frame = obs(&[
            ("比", 0.1),
            ("赛", 0.1),
            ("我的联赛", 0.4),
            ("活动", 0.50),
            ("好友比赛", 0.60),
        ]);
        frame.words[0].w = 0.035;
        frame.words[1].x = 0.14;
        frame.probes.has_pixels = true;
        frame.words[2].x = 0.18;
        frame.words[3].x = 0.47;
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
        frame.focused_hub_slot = Some(0);
        assert_eq!(classify_menu(&frame), MenuScreen::Unknown);
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::MatchHub
        );
        for protected in [
            MenuScreen::HasConfirm,
            MenuScreen::PaymentConfirm,
            MenuScreen::PurchaseDialog,
            MenuScreen::FullTime,
            MenuScreen::PointsPage,
            MenuScreen::DifficultyPage,
            MenuScreen::InMatch,
        ] {
            assert_eq!(refine_my_league_navigation(&frame, protected), protected);
        }
        let mut collapsed = frame.clone();
        collapsed.words[3].x = 0.19;
        assert_eq!(
            refine_my_league_navigation(&collapsed, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
        frame.hub_focus_needs_retry = true;
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
        frame.hub_focus_needs_retry = false;
        frame.evidence_stale = true;
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
        frame.evidence_stale = false;
        frame.probes.dialog_panel_on_black = true;
        assert_eq!(
            refine_my_league_navigation(&frame, MenuScreen::Unknown),
            MenuScreen::Unknown
        );
    }

    #[test]
    fn runtime_never_promotes_points_or_results_to_actions() {
        use crate::scenarios::MenuScreen;
        for mut frame in [
            obs(&[
                ("我的联赛积分", 0.14),
                ("租借球员", 0.40),
                ("我的联赛物品", 0.45),
            ]),
            obs(&[("全场结束", 0.11), ("下一步", 0.80)]),
        ] {
            frame.probes.has_pixels = true;
            assert_ne!(classify(&frame).page, Page::Unknown);
            assert_eq!(
                refine_my_league_navigation(&frame, MenuScreen::Unknown),
                MenuScreen::Unknown
            );
        }
    }

    #[test]
    fn clear_winner_beats_a_high_near_tie() {
        assert_eq!(choose([91, 90, 25, 10]).page, Page::Unknown);
        assert_eq!(choose([88, 55, 25, 10]).page, Page::Hub);
    }
    #[test]
    fn collision_and_true_points_are_distinct() {
        let home = obs(&[
            ("前往比赛", 0.22),
            ("赛程表", 0.40),
            ("兑换积分", 0.55),
            ("使用租借球员赢得1场比赛", 0.45),
            ("我的联赛积分", 0.6),
        ]);
        assert_eq!(classify(&home).page, Page::Home);
        let pts = obs(&[
            ("我的联赛积分", 0.14),
            ("租借球员", 0.4),
            ("我的联赛物品", 0.45),
        ]);
        assert_eq!(classify(&pts).page, Page::Points);
    }
    #[test]
    fn generic_other_mode_and_player_attributes_are_not_match_pages() {
        let other_mode = obs(&[("前往比赛", 0.22), ("排名", 0.2), ("比赛记录", 0.34)]);
        let player_details = obs(&[("射门", 0.41), ("传球", 0.50), ("下一步", 0.80)]);
        assert_eq!(classify(&other_mode).page, Page::Unknown);
        assert_eq!(classify(&player_details).page, Page::Unknown);
    }

    #[test]
    fn transition_frame_does_not_reuse_prior_page_or_force_a_guess() {
        let hub = obs(&[
            ("比赛", 0.1),
            ("我的联赛", 0.4),
            ("活动", 0.45),
            ("好友比赛", 0.46),
        ]);
        let mut transition = obs(&[("兑换积分", 0.30), ("租借", 0.52)]);
        transition.evidence_stale = true;
        let home = obs(&[
            ("前往比赛", 0.22),
            ("赛程表", 0.41),
            ("比赛记录", 0.30),
            ("兑换积分", 0.55),
        ]);
        assert_eq!(
            [
                classify(&hub).page,
                classify(&transition).page,
                classify(&home).page
            ],
            [Page::Hub, Page::Unknown, Page::Home]
        );
    }
    #[test]
    fn score_not_required_and_popup_never_inherits_background() {
        assert_eq!(
            classify(&obs(&[("全场结束", 0.15), ("下一步", 0.80)])).page,
            Page::Result
        );
        assert_eq!(
            classify(&obs(&[
                ("前往比赛", 0.25),
                ("赛程表", 0.41),
                ("物品已过期", 0.56),
                ("OK", 0.70)
            ]))
            .page,
            Page::Unknown
        );
    }
}
