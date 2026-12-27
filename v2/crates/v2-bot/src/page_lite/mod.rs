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
mod tests;
