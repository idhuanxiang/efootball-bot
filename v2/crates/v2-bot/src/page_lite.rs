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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VetoReason {
    None,
    Stale,
    Black,
    NoWords,
    PopupWord,
    PopupPanel,
    DialogPanel,
    UnlabelledPopup,
    InboxOverlay,
    LoadingSpinner,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DetailedVote {
    pub vote: Vote,
    pub veto: VetoReason,
}

/// Multi-frame debounce helper preventing single-frame page flicker.
/// Hard vetoes immediately clear the stable page back to `Page::Unknown`.
#[derive(Clone, Copy, Debug)]
pub struct PageStabilizer {
    required_frames: u8,
    stable: Page,
    candidate: Page,
    streak: u8,
}

impl Default for PageStabilizer {
    fn default() -> Self {
        Self::new(2)
    }
}

impl PageStabilizer {
    #[must_use]
    pub const fn new(required_frames: u8) -> Self {
        Self {
            required_frames: if required_frames == 0 { 1 } else { required_frames },
            stable: Page::Unknown,
            candidate: Page::Unknown,
            streak: 0,
        }
    }

    #[allow(dead_code)]
    #[must_use]
    pub const fn stable(&self) -> Page {
        self.stable
    }

    pub fn reset(&mut self) {
        self.stable = Page::Unknown;
        self.candidate = Page::Unknown;
        self.streak = 0;
    }

    pub fn observe(&mut self, detailed: DetailedVote) -> Page {
        if detailed.veto != VetoReason::None {
            self.reset();
            return self.stable;
        }
        let next = detailed.vote.page;
        if next == Page::Unknown {
            self.candidate = Page::Unknown;
            self.streak = 0;
            return self.stable;
        }
        if next == self.candidate {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.candidate = next;
            self.streak = 1;
        }
        if self.streak >= self.required_frames {
            self.stable = next;
        }
        self.stable
    }
}

const MIN_SCORE: u8 = 69;
const MIN_MARGIN: u8 = 14;

/// Single-pass extracted evidence reusing `Observation::normalized_joined()` and
/// scanning `obs.words` / `obs.popup_buttons` once without allocations or logs.
struct Evidence<'a> {
    joined: &'a str,
    hub_top_exact: bool,
    hub_top_split: bool,
    hub_header_word: bool,
    points_top: bool,
    result_top: bool,
    popup_button_mid: bool,
    veto_popup_word: bool,
    dialog_popup_word: bool,
}

impl<'a> Evidence<'a> {
    #[inline]
    fn has(&self, s: &str) -> bool {
        self.joined.contains(s)
    }

    #[inline]
    fn any(&self, ss: &[&str]) -> bool {
        ss.iter().any(|s| self.has(s))
    }

    #[inline]
    fn has_hub_heading(&self) -> bool {
        self.hub_top_exact || self.hub_top_split
    }
}

fn extract_evidence<'a>(o: &'a Observation) -> Evidence<'a> {
    let joined = o.normalized_joined();
    let any = |ss: &[&str]| ss.iter().any(|s| joined.contains(s));
    let veto_popup_word = any(&[
        "付款确认",
        "物品已过期",
        "重新连接",
        "收到我的联赛积分",
        "联赛积分领取",
        "添加控制器",
        "下一场是关键比赛",
        "获取机会交易",
        "选择要使用的物品",
        "积分不足",
        "跳过剩余比赛",
        "活动奖励",
        "活动中心奖励",
        "奖励已发送至收件箱",
        "物品已送到收件箱",
        "挑战失败",
        "挑战已完成",
        "已升级至组别",
        "新的一轮开始了",
    ]);
    let dialog_popup_word = any(&["确定", "取消", "关闭", "确认"]);

    let mut hub_top_exact = false;
    let mut hub_top_split = false;
    let mut hub_header_word = false;
    let mut points_top = false;
    let mut result_top = false;
    // Collect top-row "比" / "赛" positions in the single pass to preserve split-heading check.
    let mut bi_words: [(f32, f32, f32); 4] = [(0.0, 0.0, 0.0); 4];
    let mut bi_count = 0usize;
    let mut sai_words: [(f32, f32); 4] = [(0.0, 0.0); 4];
    let mut sai_count = 0usize;

    for w in &o.words {
        let cy = w.y + w.h * 0.5;
        let trimmed = w.text.trim();

        if w.y < 0.27 && matches!(trimmed, "比" | "比赛") {
            hub_header_word = true;
        }
        if cy < 0.27 {
            if trimmed == "比赛" {
                hub_top_exact = true;
            } else if trimmed == "比" && bi_count < bi_words.len() {
                bi_words[bi_count] = (w.x, w.y, w.w);
                bi_count += 1;
            } else if trimmed == "赛" && sai_count < sai_words.len() {
                sai_words[sai_count] = (w.x, w.y);
                sai_count += 1;
            }
        }
        if cy < 0.33 && (w.text.contains("我的联赛积分") || w.text.contains("兑换积分")) {
            points_top = true;
        }
        if cy < 0.35
            && (w.text.contains("全场")
                || w.text.contains("比赛结束")
                || w.text.contains("终场")
                || w.text.contains("赛事结束"))
        {
            result_top = true;
        }
    }

    if !hub_top_exact && bi_count > 0 && sai_count > 0 {
        'pair: for &(lx, ly, lw) in &bi_words[..bi_count] {
            for &(rx, ry) in &sai_words[..sai_count] {
                let gap = rx - (lx + lw);
                if rx > lx && (ry - ly).abs() < 0.023 && (-0.015..=0.04).contains(&gap) {
                    hub_top_split = true;
                    break 'pair;
                }
            }
        }
    }

    let popup_button_mid = o.popup_buttons.iter().any(|b| {
        ((0.30..=0.80).contains(&b.center_y)
            && (b.is_confirm || matches!(b.label.as_str(), "取消" | "关闭")))
            || ((0.30..=0.96).contains(&b.center_y)
                && b.is_confirm
                && matches!(b.label.as_str(), "ok" | "确定" | "确认" | "跳过"))
    });

    Evidence {
        joined,
        hub_top_exact,
        hub_top_split,
        hub_header_word,
        points_top,
        result_top,
        popup_button_mid,
        veto_popup_word,
        dialog_popup_word,
    }
}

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
        || obs.probes.activity_inbox_overlay
        || (obs.probes.corner_loading_spinner && obs.words.len() <= 3)
    {
        return original;
    }
    let Some(focus) = obs.focused_hub_slot.filter(|_| !obs.hub_focus_needs_retry) else {
        return original;
    };
    let Some(&(lo, hi)) = crate::hub_tiles::HUB_SLOT_RANGES.get(focus) else {
        return original;
    };
    let ev = extract_evidence(obs);
    if (original == MenuScreen::LeaguePage && !ev.hub_header_word) || ev.popup_button_mid {
        return original;
    }
    if ev.hub_top_exact || !ev.has_hub_heading() {
        return original;
    }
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
    let vote = classify_with_evidence(obs, &ev);
    if vote.page == Page::Hub && vote.score >= 80 && vote.margin >= 20 {
        MenuScreen::MatchHub
    } else {
        // All other votes stay diagnostic; original code owns decisions.
        original
    }
}

fn score_core_four(o: &Observation, ev: &Evidence<'_>) -> [u8; 4] {
    let home_cta = ev.any(&["前往比赛", "下个赛季"]);
    let home_sections = [
        ev.any(&["赛程表", "比赛日"]),
        ev.any(&["最近5场比赛", "比赛记录"]),
        ev.any(&["赛季纪录", "赛季记录"]),
        ev.any(&["赛事信息", "建议"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;
    let hub_groups = [
        ev.has("我的联赛"),
        ev.any(&["活动", "锦标赛", "eFootball联赛"]),
        ev.any(&["好友比赛", "友谊赛", "初出茅庐", "自定义"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;

    let mut hub = 0;
    if !o.probes.pitch_like
        && !o.probes.pre_match_roster_layout
        && !o.probes.pre_match_stadium_layout
        && !home_cta
        && ev.has_hub_heading()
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
        ev.any(&["赛程表", "赛季纪录", "赛季记录"]) && ev.any(&["我的联赛积分", "兑换积分"]);
    if !o.probes.pitch_like
        && (home_cta && (home_sections >= 2 || specific_home)
            || home_sections >= 3 && ev.has("排名"))
    {
        home = (if home_cta { 45 } else { 29 })
            + home_sections * 13
            + if ev.any(&["排名", "我的联赛积分", "兑换积分"]) {
                11
            } else {
                0
            }
            + if o.probes.league_go_match_focused || o.probes.league_season_end_focused {
                10
            } else {
                0
            };
    }

    let mut points = 0;
    let redeem_groups = ev.has("租借球员") && ev.any(&["我的联赛物品", "联赛物品"]);
    if !home_cta
        && home_sections == 0
        && !o.probes.pitch_like
        && (ev.points_top && ev.has("租借球员") || redeem_groups && ev.has("我的联赛积分"))
    {
        points = 52
            + if ev.points_top { 20 } else { 0 }
            + if redeem_groups { 22 } else { 0 }
            + if o.probes.league_points_focus.is_some() {
                10
            } else {
                0
            };
    }

    let result_header = ev.any(&["全场结束", "比赛结束", "全场", "终场", "赛事结束", "满场"]);
    let possession = ev.any(&["控球率", "控球时间"]);
    let match_stat = [
        possession,
        ev.any(&["射门", "射正"]),
        ev.any(&["角球", "犯规"]),
        ev.any(&["传球", "抢断", "扑救"]),
    ]
    .into_iter()
    .filter(|&b| b)
    .count() as u8;
    let mut result = 0;
    if result_header
        && (!o.probes.pitch_like || match_stat >= 2)
        && !home_cta
        && !ev.any(&["比赛历史", "比赛记录", "上半场", "下半场"])
    {
        result = (52
            + match_stat * 10
            + if ev.has("下一步") || ev.result_top {
                20
            } else {
                0
            })
        .min(100);
    } else if !home_cta
        && home_sections == 0
        && possession
        && match_stat >= 3
        && ev.has("下一步")
        && !ev.has("比赛历史")
    {
        result = (49 + match_stat * 10 + 10).min(100);
    }
    // A real "skip" caption is not supporting evidence for a results page.
    if result > 0 && o.footer_caption != Some("跳过") {
        if o.probes.blue_advance_button
            && !o.probes.pre_match_roster_layout
            && !o.probes.pre_match_stadium_layout
        {
            result = result.saturating_add(8).min(100);
        }
        if o.detects.iter().any(|d| {
            matches!(
                d.c,
                crate::match_brain::CLASS_BTN_CONFIRM | crate::match_brain::CLASS_SKIP_PROMPT
            ) && d.s >= 0.45
                && d.x >= 0.72
                && d.y >= 0.84
        }) {
            result = result.saturating_add(4).min(100);
        }
    }

    [hub, home.min(100), points.min(100), result]
}

fn classify_detailed_with_evidence(o: &Observation, ev: &Evidence<'_>) -> DetailedVote {
    let has_yolo_popup_panel = o
        .detects
        .iter()
        .any(|d| d.c == crate::match_brain::CLASS_POPUP_PANEL && d.s >= 0.45);
    let has_yolo_loading = o
        .detects
        .iter()
        .any(|d| d.c == crate::match_brain::CLASS_LOADING_INDICATOR && d.s >= 0.45);
    let veto = if o.evidence_stale {
        VetoReason::Stale
    } else if o.mostly_black {
        VetoReason::Black
    } else if o.words.is_empty() {
        VetoReason::NoWords
    } else if ev.veto_popup_word {
        VetoReason::PopupWord
    } else if has_yolo_popup_panel && (ev.dialog_popup_word || ev.popup_button_mid) {
        VetoReason::PopupPanel
    } else if o.probes.dialog_panel_on_black && ev.dialog_popup_word {
        VetoReason::DialogPanel
    } else if o.probes.unlabelled_popup_button {
        VetoReason::UnlabelledPopup
    } else if o.probes.activity_inbox_overlay {
        VetoReason::InboxOverlay
    } else if (o.probes.corner_loading_spinner || has_yolo_loading) && o.words.len() <= 3 {
        VetoReason::LoadingSpinner
    } else {
        VetoReason::None
    };
    if veto != VetoReason::None {
        return DetailedVote {
            vote: choose([0; 4]),
            veto,
        };
    }
    DetailedVote {
        vote: choose(score_core_four(o, ev)),
        veto: VetoReason::None,
    }
}

fn classify_with_evidence(o: &Observation, ev: &Evidence<'_>) -> Vote {
    classify_detailed_with_evidence(o, ev).vote
}

#[allow(dead_code)]
pub fn classify_detailed(o: &Observation) -> DetailedVote {
    let ev = extract_evidence(o);
    classify_detailed_with_evidence(o, &ev)
}

#[allow(dead_code)]
pub fn classify(o: &Observation) -> Vote {
    classify_detailed(o).vote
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

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum OfflinePage {
        Hub,
        Home,
        Points,
        Result,
        ItemList,
        Difficulty,
        Unknown,
    }

    impl OfflinePage {
        fn idx(self) -> usize {
            match self {
                Self::Hub => 0,
                Self::Home => 1,
                Self::Points => 2,
                Self::Result => 3,
                Self::ItemList => 4,
                Self::Difficulty => 5,
                Self::Unknown => 6,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum RejectReason {
        None,
        StaleEvidence,
        BlackFrame,
        NoWords,
        PopupWord,
        DialogPanel,
        UnlabelledPopup,
        LowScore,
        LowMargin,
        EvidenceConflict,
    }

    #[derive(Clone, Copy, Debug)]
    struct DiagnosticVote {
        top: OfflinePage,
        top_score: u8,
        runner_up: OfflinePage,
        runner_up_score: u8,
        margin: u8,
        reject_reason: RejectReason,
        final_menu: crate::scenarios::MenuScreen,
    }

    // Keep diagnostic-only normalization and row counting out of live navigation.
    struct OfflineRows {
        item_list_top: bool,
        item_list_footer: bool,
        item_list_rows: u8,
        difficulty_top: bool,
        difficulty_rows: u8,
    }

    fn offline_rows(o: &Observation) -> OfflineRows {
        let mut item_list_top = false;
        let mut item_list_footer_back = false;
        let mut item_list_footer_detail = false;
        let mut item_row_ys: [f32; 6] = [0.0; 6];
        let mut item_list_rows: u8 = 0;
        let mut difficulty_top = false;
        let mut difficulty_rows: u8 = 0;

        for w in &o.words {
            let cx = w.x + w.w * 0.5;
            let cy = w.y + w.h * 0.5;
            if (0.05..0.24).contains(&cy)
                && (0.12..0.42).contains(&cx)
                && w.text.contains("我的联赛物品")
            {
                item_list_top = true;
            }
            if (0.85..0.98).contains(&cy) {
                if (0.05..0.22).contains(&cx) && w.text.contains("返回") {
                    item_list_footer_back = true;
                }
                if (0.53..0.77).contains(&cx) && w.text.contains("商品详情") {
                    item_list_footer_detail = true;
                }
            }
            if (0.19..0.48).contains(&cx) && (0.17..0.84).contains(&cy) {
                let norm = crate::ocr_norm::normalize_text(&w.text);
                if ["有效场数", "状态", "经验值", "教练强化", "教练加成"]
                    .iter()
                    .any(|p| norm.starts_with(p))
                    && !item_row_ys[..item_list_rows as usize]
                        .iter()
                        .any(|&py| (cy - py).abs() <= 0.08)
                    && (item_list_rows as usize) < item_row_ys.len()
                {
                    item_row_ys[item_list_rows as usize] = cy;
                    item_list_rows += 1;
                }
            }
            if cy < 0.18 && w.text.contains("选择赛事等级") {
                difficulty_top = true;
            }
            if (0.20..0.82).contains(&cy)
                && ["新手", "业余", "普通", "职业", "专家", "超级巨星", "传奇"]
                    .iter()
                    .any(|d| w.text.contains(d))
            {
                difficulty_rows = difficulty_rows.saturating_add(1);
            }
        }
        OfflineRows {
            item_list_top,
            item_list_footer: item_list_footer_back && item_list_footer_detail,
            item_list_rows,
            difficulty_top,
            difficulty_rows,
        }
    }

    fn classify_offline(o: &Observation) -> DiagnosticVote {
        let final_menu = crate::scenarios::classify_menu(o);
        let ev = extract_evidence(o);
        let rows = offline_rows(o);
        if o.evidence_stale {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::StaleEvidence,
                final_menu,
            };
        }
        if o.mostly_black {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::BlackFrame,
                final_menu,
            };
        }
        if o.words.is_empty() {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::NoWords,
                final_menu,
            };
        }
        if ev.veto_popup_word
            || ev.any(&["使用物品", "消耗我的联赛积分", "覆盖目前的物品", "要覆盖"])
        {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::PopupWord,
                final_menu,
            };
        }
        if o.probes.dialog_panel_on_black && ev.dialog_popup_word {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::DialogPanel,
                final_menu,
            };
        }
        if o.probes.unlabelled_popup_button || ev.popup_button_mid {
            return DiagnosticVote {
                top: OfflinePage::Unknown,
                top_score: 0,
                runner_up: OfflinePage::Unknown,
                runner_up_score: 0,
                margin: 0,
                reject_reason: RejectReason::UnlabelledPopup,
                final_menu,
            };
        }

        // Core 4 scores stay identical to runtime `classify()`.
        let core = score_core_four(o, &ev);

        // Offline-only candidates (never merged into core 4 runtime ranking).
        let mut item_list: u8 = 0;
        if !o.probes.pitch_like && !ev.any(&["前往比赛", "下个赛季"]) && rows.item_list_top {
            item_list = 48
                + if rows.item_list_footer { 18 } else { 0 }
                + if rows.item_list_rows >= 2 { 18 } else if rows.item_list_rows == 1 { 8 } else { 0 }
                + if o.probes.league_item_focus.is_some() { 14 } else { 0 };
        }
        let mut difficulty: u8 = 0;
        if !o.probes.pitch_like && rows.difficulty_top {
            difficulty = 54
                + if rows.difficulty_rows >= 2 { 24 } else if rows.difficulty_rows == 1 { 12 } else { 0 }
                + if o.probes.league_difficulty.rows != 0 || o.probes.league_difficulty.focus.is_some() {
                    18
                } else {
                    0
                };
        }

        let candidates = [
            (OfflinePage::Hub, core[0]),
            (OfflinePage::Home, core[1]),
            (OfflinePage::Points, core[2]),
            (OfflinePage::Result, core[3]),
            (OfflinePage::ItemList, item_list.min(100)),
            (OfflinePage::Difficulty, difficulty.min(100)),
        ];
        let mut sorted = candidates;
        sorted.sort_by(|a, b| b.1.cmp(&a.1));
        let (top_page, top_score) = sorted[0];
        let (runner_up, runner_up_score) = sorted[1];
        let margin = top_score.saturating_sub(runner_up_score);

        // Evidence conflict check: e.g. both core Home/Points and ItemList/Difficulty high.
        let (page, reject_reason) = if top_score < MIN_SCORE {
            (OfflinePage::Unknown, RejectReason::LowScore)
        } else if margin < MIN_MARGIN {
            let reason = if top_score >= MIN_SCORE && runner_up_score >= MIN_SCORE {
                RejectReason::EvidenceConflict
            } else {
                RejectReason::LowMargin
            };
            (OfflinePage::Unknown, reason)
        } else {
            (top_page, RejectReason::None)
        };

        DiagnosticVote {
            top: page,
            top_score,
            runner_up,
            runner_up_score,
            margin,
            reject_reason,
            final_menu,
        }
    }

    #[test]
    fn offline_diagnostics_cover_item_list_difficulty_and_rejections() {
        let mut item = obs(&[
            ("我的联赛物品", 0.09),
            ("返回", 0.91),
            ("商品详情", 0.91),
            ("状态:普通+", 0.24),
            ("经验值:4x", 0.72),
        ]);
        item.words[0].x = 0.16;
        item.words[1].x = 0.09;
        item.words[2].x = 0.62;
        item.words[3].x = 0.25;
        item.words[4].x = 0.25;
        item.probes.has_pixels = true;
        item.probes.league_item_focus = Some(crate::probes::LeagueItemFocus { row: 6, in_use: false });
        let vote = classify_offline(&item);
        assert_eq!(vote.top, OfflinePage::ItemList);
        assert_eq!(vote.runner_up_score, 0);
        assert_ne!(vote.runner_up, OfflinePage::ItemList);
        assert_eq!(vote.final_menu, crate::scenarios::MenuScreen::ItemList);
        assert_eq!(vote.reject_reason, RejectReason::None);
        // Core 4-class runtime classifier must NOT pick up offline ItemList candidate.
        assert_eq!(classify(&item).page, Page::Unknown);

        // Insufficient points must reject.
        let mut no_pts = item.clone();
        let mut words = no_pts.words.clone();
        words.push(Word {
            text: "积分不足".into(),
            x: 0.45,
            y: 0.45,
            w: 0.12,
            h: 0.03,
            score: 0.95,
        });
        no_pts.replace_words(words);
        assert_eq!(classify_offline(&no_pts).reject_reason, RejectReason::PopupWord);

        // Difficulty candidate.
        let mut diff = obs(&[
            ("选择赛事等级", 0.09),
            ("新手", 0.28),
            ("业余", 0.36),
            ("传奇", 0.64),
        ]);
        diff.probes.has_pixels = true;
        diff.probes.league_difficulty.rows = 0b1000011;
        let dv = classify_offline(&diff);
        assert_eq!(dv.top, OfflinePage::Difficulty);
        assert_eq!(dv.reject_reason, RejectReason::None);
    }

    #[test]
    fn offline_page_lite_metrics_tiny_and_small() {
        use std::path::Path;
        use std::time::Instant;
        use v2_core::{config::OcrModelTier, AppConfig};
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};

        let ort = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/onnxruntime.dll");
        if std::env::var_os("ORT_DYLIB_PATH").is_none() && ort.is_file() {
            std::env::set_var("ORT_DYLIB_PATH", ort);
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let fixtures = root.join("tests/EfootballBot.Tests/TestData");
        let models = root.join("src/EfootballBot/models");

        // Same real TestData manifest sequences (Tuning + Acceptance).
        let samples: &[(&str, &str, usize, OfflinePage)] = &[
            ("matchhub_user_1.png", "tune_hub", 0, OfflinePage::Hub),
            ("matchhub_focus_friends.png", "tune_hub", 1, OfflinePage::Hub),
            ("user_focus_go.png", "tune_league_home", 0, OfflinePage::Home),
            ("user_focus_points.png", "tune_league_home", 1, OfflinePage::Home),
            ("user_focus_schedule.png", "tune_league_home", 2, OfflinePage::Home),
            ("purchase_flow_5.png", "tune_points", 0, OfflinePage::Points),
            ("purchase_flow_6.png", "tune_item_list", 0, OfflinePage::ItemList),
            ("item_scan_miss_20261123.jpg", "tune_item_list", 1, OfflinePage::ItemList),
            ("difficulty_2.png", "tune_difficulty", 0, OfflinePage::Difficulty),
            ("difficulty_3.png", "tune_difficulty", 1, OfflinePage::Difficulty),
            ("fulltime_user_1.png", "tune_result", 0, OfflinePage::Result),
            ("keymatch_dialog.png", "tune_protected_popup", 0, OfflinePage::Unknown),
            ("intlboot/payment_confirm.png", "tune_protected_popup", 1, OfflinePage::Unknown),
            ("matchhub_user_2.png", "acc_hub", 0, OfflinePage::Hub),
            ("matchhub_after_category_exit.png", "acc_hub", 1, OfflinePage::Hub),
            ("user_focus_season.png", "acc_league_home", 0, OfflinePage::Home),
            ("next_season.png", "acc_league_home", 1, OfflinePage::Home),
            ("purchase_flow_3.png", "acc_league_home", 2, OfflinePage::Home),
            ("item_scan_4x_visible_focus_other.jpg", "acc_item_list", 0, OfflinePage::ItemList),
            ("purchase_flow_8.png", "acc_protected_popup", 0, OfflinePage::Unknown),
            ("difficulty_4.png", "acc_difficulty", 0, OfflinePage::Difficulty),
            ("difficulty_live_20261020.png", "acc_difficulty", 1, OfflinePage::Difficulty),
            ("difficulty_new_ui.png", "acc_difficulty", 2, OfflinePage::Difficulty),
            ("keymatch_cancel_focused.png", "acc_protected_popup", 1, OfflinePage::Unknown),
            ("weekly/weekly_match_history.png", "acc_protected_other", 0, OfflinePage::Unknown),
            ("match_start_page.png", "acc_protected_other", 1, OfflinePage::Unknown),
            ("inmatch_user_1.png", "acc_protected_other", 2, OfflinePage::Unknown),
            ("myleague_items_user_1.png", "acc_protected_other", 3, OfflinePage::Unknown),
        ];

        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(
                &models,
                Ep::Cpu,
                VisionOptions {
                    tier,
                    ..Default::default()
                },
            )
            .expect("load vision");

            let mut matrix = [[0usize; 7]; 7];
            let mut counts = [0usize; 7];
            let mut misclass = [0usize; 7];
            let mut rejected = [0usize; 7];
            let mut seq_first_ok: std::collections::BTreeMap<&str, Option<usize>> =
                std::collections::BTreeMap::new();
            let mut cls_us = Vec::with_capacity(samples.len());
            let mut ocr_ms_total = 0u128;

            for &(src, seq, fidx, exp) in samples {
                seq_first_ok.entry(seq).or_insert(None);
                let (bgra, w, h) = load_image_bgra(&fixtures.join(src)).expect("load fixture");
                let frame = Frame {
                    bgra,
                    w,
                    h,
                    stride: w * 4,
                    dbg: String::new(),
                };
                let t_ocr = Instant::now();
                let obs = crate::engine::BotEngine::new(AppConfig::default())
                    .observe(&frame, &mut vision)
                    .expect("observe");
                ocr_ms_total += t_ocr.elapsed().as_millis();

                let t_cls = Instant::now();
                let vote = classify_offline(&obs);
                cls_us.push(t_cls.elapsed().as_micros());

                counts[exp.idx()] += 1;
                matrix[exp.idx()][vote.top.idx()] += 1;
                if vote.top == exp {
                    if let Some(slot) = seq_first_ok.get_mut(seq) {
                        if slot.is_none() {
                            *slot = Some(fidx);
                        }
                    }
                } else if vote.top == OfflinePage::Unknown {
                    rejected[exp.idx()] += 1;
                } else {
                    misclass[exp.idx()] += 1;
                }

                // Protected frames must never be misclassified into Hub/Home/Points/Result/ItemList/Difficulty.
                if exp == OfflinePage::Unknown {
                    assert_eq!(
                        vote.top,
                        OfflinePage::Unknown,
                        "{tier:?} {src} protected frame misclassified as {:?} (score={} margin={})",
                        vote.top,
                        vote.top_score,
                        vote.margin
                    );
                }
            }

            cls_us.sort_unstable();
            let p50 = cls_us[cls_us.len() / 2];
            let p95 = cls_us[(cls_us.len() * 95) / 100];
            let names = ["Hub", "Home", "Points", "Result", "ItemList", "Difficulty", "Protected/Other"];
            println!(
                "[OfflinePageLite {tier:?}] p50={}us p95={}us avg_ocr={}ms",
                p50,
                p95,
                ocr_ms_total / samples.len() as u128
            );
            for (i, name) in names.iter().enumerate() {
                println!(
                    "  class={name} count={} misclass={} rejected={} row={:?}",
                    counts[i], misclass[i], rejected[i], matrix[i]
                );
            }
            println!("  seq_first_correct={seq_first_ok:?}");
            // Zero misclassifications into wrong active class on protected frames.
            assert_eq!(misclass[OfflinePage::Unknown.idx()], 0);
        }
    }

    #[test]
    fn multi_signal_fusion_vetoes_and_stabilizer() {
        let mut home = obs(&[
            ("前往比赛", 0.22),
            ("赛程表", 0.40),
            ("兑换积分", 0.55),
        ]);
        let base_score = classify(&home).score;
        home.probes.league_go_match_focused = true;
        let boosted_score = classify(&home).score;
        assert!(boosted_score >= base_score.saturating_add(10).min(100));

        // New safety vetoes.
        let mut inbox = home.clone();
        inbox.probes.activity_inbox_overlay = true;
        assert_eq!(classify_detailed(&inbox).veto, VetoReason::InboxOverlay);
        assert_eq!(classify(&inbox).page, Page::Unknown);

        let mut unlabelled = home.clone();
        unlabelled.probes.unlabelled_popup_button = true;
        assert_eq!(classify_detailed(&unlabelled).veto, VetoReason::UnlabelledPopup);
        assert_eq!(classify(&unlabelled).page, Page::Unknown);

        let mut spinner = obs(&[("加载中", 0.50)]);
        spinner.probes.corner_loading_spinner = true;
        assert_eq!(classify_detailed(&spinner).veto, VetoReason::LoadingSpinner);
        assert_eq!(classify(&spinner).page, Page::Unknown);

        // Result fusion boost with blue advance + bottom-right btn_confirm detect.
        let mut res = obs(&[("全场结束", 0.15), ("下一步", 0.80)]);
        let res_base = classify(&res).score;
        res.probes.blue_advance_button = true;
        res.detects.push(v2_vision::Detect {
            c: 2,
            s: 0.80,
            x: 0.80,
            y: 0.90,
            w: 0.16,
            h: 0.06,
        });
        assert!(classify(&res).score >= res_base.saturating_add(12).min(100));

        res.footer_caption = Some("跳过");
        assert_eq!(classify(&res).score, res_base);
        res.detects[0].c = crate::match_brain::CLASS_SKIP_PROMPT;
        assert_eq!(classify(&res).score, res_base);
        res.footer_caption = Some("下一步");
        assert!(classify(&res).score >= res_base.saturating_add(12).min(100));

        // Pre-match roster layout vetoes Hub.
        let mut hub = obs(&[
            ("比赛", 0.1),
            ("我的联赛", 0.4),
            ("活动", 0.5),
            ("好友比赛", 0.6),
        ]);
        assert_eq!(classify(&hub).page, Page::Hub);
        hub.probes.pre_match_roster_layout = true;
        assert_eq!(classify(&hub).page, Page::Unknown);

        // PageStabilizer: ignore single-frame flicker, commit on 2nd frame, clear immediately on veto.
        let mut stab = PageStabilizer::new(2);
        let ok_home = classify_detailed(&home);
        assert_eq!(ok_home.vote.page, Page::Home);
        assert_eq!(stab.observe(ok_home), Page::Unknown);
        assert_eq!(stab.observe(ok_home), Page::Home);
        assert_eq!(stab.observe(classify_detailed(&inbox)), Page::Unknown);
        assert_eq!(stab.stable(), Page::Unknown);
    }
}
