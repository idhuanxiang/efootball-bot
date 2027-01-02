//! 共享的页面分类谓词与常量（单一真源）。
//!
//! 同时服务 `match_brain::classify_page` 与 `scenarios::classify_menu`，避免两处
//! 各自维护弹窗/排除/难度词表而发生漂移。

use crate::{Observation, Word};

/// 词中心 x（归一化）。
#[must_use]
pub fn cx(w: &Word) -> f32 {
    w.x + w.w / 2.0
}

/// 词中心 y（归一化）。
#[must_use]
pub fn cy(w: &Word) -> f32 {
    w.y + w.h / 2.0
}

/// 去空格后的词文本（与 C# `NormText` 同语义）。
#[must_use]
pub fn norm(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 词文本（繁简归一、去空白与标点）是否包含 `needle`。
#[must_use]
pub fn word_contains(w: &Word, needle: &str) -> bool {
    crate::ocr_norm::normalize_text(&w.text)
        .contains(&crate::ocr_norm::normalize_text(needle))
}

/// 仅 OCR 的 `OK` 整词（`cy < 0.85`），不含 YOLO 证据。
#[must_use]
pub fn has_ocr_ok_button(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cy(w) < 0.85 && norm(&w.text).replace('0', "O").eq_ignore_ascii_case("OK"))
}

/// 7 档难度名（顺序从易到难）。
pub const DIFFICULTIES: [&str; 7] = [
    "新手",
    "业余",
    "标准",
    "职业",
    "顶尖球员",
    "超级球星",
    "传奇",
];

pub(crate) const NON_MAIN_MENU_GUARD: &[&str] = &[
    "特殊球员名单",
    "组合包",
    "公告",
    "收件箱",
    "登录奖励",
    "重新连接",
    "画面模式",
    "分辨率",
];

pub(crate) const ITEM_ROW_YOLO_EXCLUDED: &[&str] = &[
    "取消",
    "积分不足",
    "无法使用",
    "付款确认",
    "使用物品",
    "要覆盖",
    "选择要使用的物品",
    "物品已过期",
    "活动奖励",
];

pub(crate) const EXPLICIT_MODAL_TITLES: &[&str] = &[
    "物品已过期",
    "挑战失败",
    "挑战已完成",
    "已升级至组别",
    "新的一轮开始了",
    "积分不足",
    "活动奖励",
    "奖励已发送至收件箱",
    "活动中心奖励",
    "获取机会交易",
    "前进步数",
];

pub(crate) const OTHER_MODULE_BTN_BACK_EXCLUDED: &[&str] = &[
    "对阵AI",
    "对阵玩家",
    "特殊球员名单",
    "组合包",
    "锦标赛",
    "对阵AI类别",
    "对阵玩家类别",
    "普通球员",
    "储备球员",
    "球员筛选",
    "技巧训练",
    "当前位置",
    "横幅设置",
    "比赛历史",
];

/// A checked login grid has one Continue below the weekly card row.
/// This layout can veto a route, but never authorizes a press by itself.
pub(crate) fn has_reward_grid_footer(obs: &Observation) -> bool {
    matches!(obs.popup_buttons.as_slice(), [button]
        if button.is_confirm && button.label == "继续" && button.center_y >= 0.88
            && (0.38..=0.62).contains(&button.center_x))
        && obs.probes.weekly_card_green_checks.iter().any(|&checked| checked)
}

#[inline]
pub(crate) fn has_non_home_exchange(obs: &Observation) -> bool {
    obs.words.iter().any(|w| {
        let t = crate::ocr_norm::normalize_text(&w.text);
        t.contains("兑换") && t != "兑换积分"
    })
}

#[inline]
pub(crate) fn is_non_main_menu_guard(obs: &Observation) -> bool {
    obs.contains_any(NON_MAIN_MENU_GUARD)
}

#[inline]
pub(crate) fn is_item_row_yolo_ok(
    obs: &Observation,
    item_rows: usize,
    back_btns: usize,
    confirm_btns: usize,
) -> bool {
    item_rows >= 2
        && back_btns >= 1
        && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && obs.popup_buttons.is_empty()
        && confirm_btns == 0
        && !obs.contains_any(ITEM_ROW_YOLO_EXCLUDED)
}

#[inline]
pub(crate) fn is_post_purchase_item_receipt(obs: &Observation) -> bool {
    obs.contains_joined("使用物品")
        && !obs.contains_joined("取消")
        && !obs.contains_joined("消耗")
        && obs
            .popup_buttons
            .iter()
            .any(|b| b.is_confirm && b.label == "ok")
}

#[inline]
pub(crate) fn is_ladder_skip_modal(obs: &Observation) -> bool {
    obs.contains_joined("跳过剩余比赛") || obs.contains_joined("结束本轮前往下一轮")
}

#[inline]
pub(crate) fn is_purchase_dialog_text(obs: &Observation) -> bool {
    obs.contains_joined("覆盖目前的物品")
        || obs.contains_joined("要覆盖")
        || (obs.contains_joined("取消")
            && !obs.contains_joined("选择要使用的物品")
            && (obs.contains_joined("使用物品") || obs.contains_joined("消耗我的联赛积分")))
}

#[inline]
pub(crate) fn is_foreground_modal_fallback(obs: &Observation) -> bool {
    let has_explicit_modal_title = obs.contains_any(EXPLICIT_MODAL_TITLES);
    let has_modal_popup_button = !obs.popup_buttons.is_empty()
        && !obs.contains_joined("实力评分保持不变")
        && obs
            .popup_buttons
            .iter()
            .any(|b| matches!(b.label.as_str(), "ok" | "确定" | "确认" | "取消" | "关闭" | "跳过"));
    !crate::match_brain::has_scoreboard(obs)
        && (obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || has_explicit_modal_title
            || has_modal_popup_button)
}

#[inline]
pub(crate) fn back_has_league_context(obs: &Observation) -> bool {
    // 切页时常只剩 B / 返回、跳过或性能浮层。两个分类入口共用同一组正向证据。
    if obs.contains_any(OTHER_MODULE_BTN_BACK_EXCLUDED)
        || crate::match_brain::has_weekly_evidence(obs)
        || obs.contains_joined("我的球队")
    {
        return false;
    }
    looks_like_league_home(obs)
        || obs.contains_any(&["我的联赛积分", "我的联赛物品", "赛程表", "赛季纪录", "赛季记录"])
        || (obs.contains_joined("净胜球") && obs.contains_joined("场数") && obs.contains_joined("球队"))
        // 周活动和组别页沿用共享的内部分类，由场景接管操作与显示，保留跨页循环记录。
        || obs.contains_any(&["挑战清单", "活动设置", "组别分布", "当前实力评分"])
}

#[inline]
pub(crate) fn is_league_squad_page_text(obs: &Observation) -> bool {
    !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button
        && !crate::match_brain::has_ok_button(obs)
        && obs.popup_buttons.is_empty()
        && !obs.contains_joined("前往比赛")
        && !obs.contains_joined("下个赛季")
        && (obs.contains_joined("替补球员") || obs.contains_joined("自动配置球员"))
        && obs.contains_joined("整体实力")
}

#[inline]
pub(crate) fn is_match_pause_text(obs: &Observation) -> bool {
    obs.contains_joined("跳过比赛")
        && (obs.contains_joined("比赛回放")
            || obs.contains_joined("重新开始")
            || obs.contains_joined("放弃"))
}

#[inline]
pub(crate) fn is_title_screen_text(obs: &Observation) -> bool {
    obs.word_count() > 0
        && obs.word_count() <= 5
        && obs
            .words
            .iter()
            .all(|w| !w.text.chars().any(|ch| ch >= '\u{2E80}'))
        && obs.joined_text().to_lowercase().contains("footbal")
}

#[inline]
pub(crate) fn is_match_history_page(obs: &Observation) -> bool {
    !obs.contains_joined("前往比赛")
        && obs.contains_joined("返回")
        && obs.words.iter().any(|w| {
            let cy = w.y + w.h * 0.5;
            cy < 0.22 && crate::ocr_norm::normalize_text(&w.text).contains("比赛历史")
        })
}

#[inline]
pub(crate) fn is_full_time_header(obs: &Observation) -> bool {
    if obs.contains_joined("比赛历史") {
        return false;
    }
    focused_ratings_next(obs) || crate::match_brain::text_lines(obs).iter().any(|l| {
        (l.center_y < 0.35 && l.text.contains("全场"))
            || (l.center_y < 0.45 && {
                let compact: String = l.text.chars().filter(|c| !c.is_whitespace()).collect();
                let lower = compact.to_ascii_lowercase();
                compact.contains("比赛结束")
                    || compact.contains("终场")
                    || compact.contains("赛事结束")
                    || lower.contains("matchend")
                    || lower.contains("fulltime")
            })
    })
}

/// 联赛主页固定特征词（C# `MyLeagueBrain.LeagueHomeFixedWords`）。
pub const LEAGUE_HOME_FIXED_WORDS: [&str; 11] = [
    "前往比赛",
    "下个赛季",
    "排名",
    "比赛记录",
    "最近5场比赛",
    "兑换积分",
    "赛季纪录",
    "赛季记录",
    "赛事信息",
    "建议",
    "赛程表",
];

/// 主页专有强词（C# `MyLeagueBrain.LeagueHomeStrongWords`）。
pub const LEAGUE_HOME_STRONG_WORDS: [&str; 7] = [
    "比赛记录",
    "最近5场比赛",
    "兑换积分",
    "赛季纪录",
    "赛季记录",
    "赛事信息",
    "赛程表",
];

/// 「差不多就是我的联赛主页」：命中 ≥2 个固定特征词，且至少一个是主页专有强词。
/// 对应 C# `MyLeagueBrain.LooksLikeLeagueHome`。
#[must_use]
pub fn looks_like_league_home(obs: &Observation) -> bool {
    let hits = LEAGUE_HOME_FIXED_WORDS
        .iter()
        .filter(|w| obs.contains_joined(w))
        .count();
    hits >= 2
        && LEAGUE_HOME_STRONG_WORDS
            .iter()
            .any(|w| obs.contains_joined(w))
}

/// AI 天梯「组别主页」/类别页的 OCR 证据（判「别家残留页」用）。
#[must_use]
pub fn has_ai_ladder_evidence(obs: &Observation) -> bool {
    let home_words = obs.contains_joined("前往比赛")
        && (obs.contains_joined("组别分布")
            || obs.contains_joined("当前实力评分")
            || obs.contains_joined("比赛历史")
            || obs.contains_joined("升级不再提供奖励"));
    home_words
        || obs.contains_joined("对阵AI类别")
        || obs.contains_joined("对阵玩家类别")
        || obs.contains_joined("AI类别")
        || obs.contains_joined("玩家类别")
        || obs.contains_joined("组别分布")
        || obs.contains_joined("当前实力评分")
}

/// 误入锦标赛页（C# `WeeklyBrain.IsTournamentPage`）。
#[must_use]
pub fn is_tournament_page(obs: &Observation) -> bool {
    obs.contains_joined("参加锦标赛")
        || (obs.contains_joined("自定义锦标赛")
            && obs
                .words
                .iter()
                .any(|w| cy(w) < 0.25 && word_contains(w, "锦标赛")))
}

/// Full-screen notices can place their only confirm button in the footer.
/// The title is layout evidence, not a keyword; the actual button supplies the action.
pub(crate) fn verified_footer_notice(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button
        || obs.contains_any(&["选择要使用的物品", "购买", "付款", "覆盖", "消耗", "兑换", "放弃", "删除", "退出比赛", "换人"])
        || obs.words.len() > 12
    {
        return false;
    }
    let buttons = obs.popup_buttons.as_slice();
    let is_confirm = |button: &crate::contracts::PopupButton|
        button.is_confirm && matches!(button.label.as_str(),
            "ok" | "确定" | "確定" | "确认" | "confirm" | "下一步" | "next");
    if !obs.words.iter().any(|w| (0.35..=0.65).contains(&cx(w))
        && (0.17..=0.65).contains(&cy(w)) && w.w >= 0.08 && w.h >= 0.045)
    {
        return false;
    }
    match buttons {
        [button] => is_confirm(button)
            && (0.43..=0.57).contains(&button.center_x)
            && (0.88..=0.96).contains(&button.center_y)
            && (button.luma >= crate::popup_brain::FOCUSED_BUTTON_LUMA
                || button.accent >= crate::popup_brain::FOCUSED_ACCENT_SHARE)
            // Footer Cancel/Back hints can be excluded from the ordinary OCR buttons.
            && !obs.words.iter().any(|w| cy(w) >= 0.75 && cx(w) >= 0.12
                && cx(w) <= 0.88 && (cy(w) - button.center_y).abs() <= 0.065
                && (cx(w) - button.center_x).abs() >= 0.06),
        [a, b] => (is_confirm(a) || is_confirm(b))
            && buttons.iter().all(|b| b.luma >= 0 && (0.25..=0.75).contains(&b.center_x)
                && (0.64..=0.96).contains(&b.center_y))
            && a.center_y.max(b.center_y) >= 0.88,
        _ => false,
    }
}

/// 阵容挑战入场弹窗「球员卡限制 / OK」（C# `IsPlayerCardRestrictPopup`）。
#[must_use]
pub fn is_player_card_restrict_popup(obs: &Observation) -> bool {
    obs.contains_joined("球员卡限制")
        || (obs.contains_joined("将无法在后续比赛中使用") && has_ocr_ok_button(obs))
}

/// 赛后「无法进行比赛」弹窗（C# `IsMatchPlanInvalidPopup`）。
#[must_use]
pub fn is_match_plan_invalid_popup(obs: &Observation) -> bool {
    obs.contains_joined("无法进行比赛")
        || (obs.contains_joined("不能在后续比赛中使用") && has_ocr_ok_button(obs))
}

/// 比赛计划编辑页左列侧边栏是否有「自动配置球员」（`x < 0.30` 限定在侧边栏列）。
pub(crate) fn has_squad_sidebar(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cx(w) < 0.30 && word_contains(w, "自动配置球员"))
}

/// 比赛计划编辑页（C# `IsSquadLineupEdit`）。
#[must_use]
pub fn is_squad_lineup_edit(obs: &Observation) -> bool {
    has_squad_sidebar(obs)
        && (obs.contains_joined("实时更新评价") || obs.contains_joined("球员详细数据"))
}

/// 「自动配置球员」选项弹窗（C# `IsAutoConfigOptionsPopup`）。
#[must_use]
pub fn is_auto_config_options_popup(obs: &Observation) -> bool {
    has_squad_sidebar(obs) && obs.words.iter().any(|w| word_contains(w, "重视"))
}

/// 挑战清单卡号兜底特征（C# `HasChallengeListCardNumbers`）。
#[must_use]
pub fn has_challenge_list_card_numbers(obs: &Observation) -> bool {
    let mut left = false;
    let mut right = false;
    for w in &obs.words {
        if w.h < 0.08 || cy(w) < 0.15 || cy(w) > 0.40
            || cx(w) >= 0.72
        {
            continue;
        }
        let t: String = norm(&w.text).to_ascii_uppercase().replace('O', "0");
        if t.len() != 2 || !t.chars().all(|c| c.is_ascii_digit()) || t == "00" {
            continue;
        }
        if cx(w) < 0.33 {
            left = true;
        } else {
            right = true;
        }
    }
    left && right && obs.contains_joined("返回")
}

/// 挑战解锁弹窗（C# `IsChallengeUnlockPopup`）。
#[must_use]
pub fn is_challenge_unlock_popup(obs: &Observation) -> bool {
    if obs.contains_joined("已解锁")
        && (has_ocr_ok_button(obs) || obs.contains_joined("测试自己的技巧"))
    {
        return true;
    }
    has_ocr_ok_button(obs)
        && !obs.contains_joined("获得的活动积分")
        && (obs.contains_joined("挑战清单") || has_challenge_list_card_numbers(obs))
}

/// Shared pure predicate matching `classify_weekly(obs) == WkScreen::RewardTrack`
/// without requiring callers outside `scenarios::weekly` to depend on weekly internals.
#[must_use]
pub(crate) fn is_weekly_reward_track(obs: &Observation) -> bool {
    !is_player_card_restrict_popup(obs)
        && !is_match_plan_invalid_popup(obs)
        && !is_auto_config_options_popup(obs)
        && !is_squad_lineup_edit(obs)
        && !is_challenge_unlock_popup(obs)
        && crate::post_match::is_reward_track(obs)
}
// On small client areas the yellow Full Time title may disappear completely.
// Prove the two player score columns independently of the focused left tile.
pub(crate) fn focused_ratings_next(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || obs.mostly_black || obs.probes.back_only_footer
        || !obs.detects.iter().any(|d| d.c == crate::match_brain::CLASS_BUTTON_FOCUSED
            && d.s >= 0.60 && (0.08..0.19).contains(&(d.x + d.w * 0.5))
            && (0.15..0.34).contains(&(d.y + d.h * 0.5))
            && (0.13..0.28).contains(&d.w) && (0.27..0.52).contains(&d.h))
        || !v2_vision::next_caption(&obs.words, [0.055, 0.19, 0.225, 0.38])
    { return false; }

    let mut scores = [0u16; 2];
    for w in &obs.words {
        let y = cy(w);
        if w.score < 0.65 || !(0.30..0.81).contains(&y)
            || !matches!(w.text.trim().as_bytes(), [b'1'..=b'9', b'.', b'0' | b'5'] | [b'1', b'0', b'.', b'0'])
        { continue; }
        let x = cx(w);
        let column = if (0.50..0.58).contains(&x) { 0 }
            else if (0.85..0.94).contains(&x) { 1 } else { continue };
        scores[column] |= 1 << ((y - 0.30) * 20.0) as u32;
    }
    (scores[0] & scores[1]).count_ones() >= 3
}

pub(crate) fn competing_footer(obs: &Observation) -> bool {
    obs.words.iter().any(|w| cy(w) > 0.84
        && matches!(w.text.trim(), "返回" | "B返回" | "Back" | "back" | "取消" | "跳过" | "确认" | "确定"))
}

// A standings table has independent left, middle and right header evidence
// on the same horizontal row. Do not treat a blue footer alone as proof;
// a genuine loading ring, competing modal or stale frame still vetoes it.
pub(crate) fn verified_league_postmatch_next(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || obs.mostly_black
        || !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || !obs.probes.blue_advance_button || obs.probes.back_only_footer {
        return false;
    }
    let footer_text = |w: &crate::Word| {
        cx(w) >= 0.78 && cy(w) > 0.84
    };
    let exact_next = obs.words.iter().any(|w| footer_text(w)
        && w.score.is_finite() && w.score >= 0.70
        && matches!(w.text.trim(), "下一步" | "下一步A" | "下一步a"));
    // At 640x360 the small model may drop the leading/trailing glyph on the
    // footer button. Accept partial text only with pixel focus (`blue_advance_button`),
    // `!back_only_footer`, and independent structural proof from either
    // `league_matchday_results_layout` or the standings `row_evidence` check below.
    let partial_next = obs.words.iter().any(|w| footer_text(w) && w.score >= 0.70
        && matches!(w.text.trim(), "一步" | "下一"));
    if (exact_next || partial_next) && league_matchday_results_layout(obs) { return true; }
    if competing_footer(obs) { return false; }
    let local = obs.footer_caption == Some("下一步")
        || v2_vision::next_caption(&obs.words, [0.78, 0.845, 0.985, 0.99]);
    (exact_next || local || partial_next) && standings_layout(obs, exact_next || local)
}

// A right-hand blue control on a real table can be mislabelled btn_back.
// A missing caption warrants a local reread, never an inferred A or B.
pub(crate) fn standings_candidate(obs: &Observation) -> bool {
    obs.probes.has_pixels && obs.probes.blue_advance_button && !obs.probes.back_only_footer
        && !obs.mostly_black && standings_layout(obs, true)
}

fn standings_layout(obs: &Observation, complete_caption: bool) -> bool {
    let headers: Vec<_> = obs.words.iter()
        .filter(|w| w.score.is_finite() && w.score >= 0.45)
        .filter_map(|w| {
            let y = cy(w);
            (0.08..=0.36).contains(&y).then(|| (
                cx(w), y, w.score, crate::ocr_norm::normalize_text(&w.text)
            ))
        })
        .collect();
    headers.iter().any(|(rx, ry, rs, right)| {
        let row_evidence = right == "积分" && *rs >= 0.85
            && league_standings_numeric_rows(obs, *ry);
        let middle = headers.iter().any(|(x,y,score,label)| {
            (0.45..=0.74).contains(x) && (y-ry).abs() <= 0.045 && *score >= 0.80
                && (label.contains("场数") || matches!(label.as_str(), "胜" | "平" | "负"))
        });
        let left = headers.iter().any(|(x,y,score,label)| {
            (0.04..=0.47).contains(x) && (y-ry).abs() <= 0.045
                && (label.contains("排名") || label.contains("球队"))
                && (*score >= 0.80 || (complete_caption && row_evidence))
        });
        // An older standings sample loses BOTH left header glyphs at 640.
        // Require clear played/points headers and three independently aligned
        // team-name / numeric rows before accepting this missing-header case.
        let missing_left = row_evidence && middle && league_standings_team_rows(obs,*ry);
        (complete_caption || row_evidence)
            && (0.74..=0.97).contains(rx) && *rs >= 0.80
            && (right.contains("净胜球") || right.contains("积分"))
            && (left || missing_left) && (middle || row_evidence)
    })
}

// At reduced resolution the header glyphs can be unreadable even though
// the table's numeric body is clear. Prove three separate rows spanning
// the central and right-hand columns; never rely on a low-score title alone.
fn league_standings_numeric_rows(obs: &Observation, header_y: f32) -> bool {
    let mut points = Vec::new();
    for w in &obs.words {
        let x = cx(w);
        let y = cy(w);
        let t = w.text.trim().trim_start_matches(['-', '+']);
        if w.score >= 0.85 && (0.48..=0.94).contains(&x)
            && (header_y + 0.025..=0.87).contains(&y)
            && !t.is_empty() && t.len() <= 3 && t.bytes().all(|b| b.is_ascii_digit())
        {
            points.push((x,y));
        }
    }
    points.sort_by(|a,b| a.1.total_cmp(&b.1));
    let mut rows = 0;
    let mut i = 0;
    while i < points.len() {
        let y = points[i].1;
        let mut bands = 0u8;
        while i < points.len() && points[i].1 - y <= 0.018 {
            let x = points[i].0;
            let band = if x < 0.56 {0} else if x < 0.66 {1}
                else if x < 0.76 {2} else if x < 0.85 {3} else {4};
            bands |= 1 << band;
            i += 1;
        }
        if bands.count_ones() >= 3 && bands & 0b00011 != 0 && bands & 0b10000 != 0 {
            rows += 1;
            if rows >= 3 { return true; }
        }
    }
    false
}

// Matchday results have a centered matchday heading and paired team-name
// rows on the left and right. At reduced resolution the central numbers
// frequently fragment or disappear, so no exact score or club name is needed.
fn league_matchday_results_layout(obs: &Observation) -> bool {
    if !obs.words.iter().any(|w| w.score >= 0.80 && (0.35..=0.65).contains(&cx(w))
        && (0.07..=0.30).contains(&cy(w))
        && crate::ocr_norm::normalize_text(&w.text).starts_with("比赛日")) {
        return false;
    }
    let names: Vec<_> = obs.words.iter().filter(|w| w.score >= 0.75
        && w.w >= 0.03 && (0.23..=0.83).contains(&cy(w))
        && w.text.chars().filter(|c| c.is_alphabetic()).count() >= 3).collect();
    let mut rows = Vec::<f32>::new();
    for left in names.iter().copied().filter(|w|(0.15..=0.45).contains(&cx(w))) {
        let y=cy(left);
        if names.iter().any(|w| (0.55..=0.88).contains(&cx(w)) && (cy(w)-y).abs() <= 0.025)
            && rows.iter().all(|v|(v-y).abs()>0.025) {
            rows.push(y);
        }
    }
    rows.len() >= 3
}

fn league_standings_team_rows(obs: &Observation, header_y: f32) -> bool {
    let mut rows = Vec::<f32>::new();
    for name in obs.words.iter().filter(|w| w.score >= 0.75 && w.w >= 0.03
        && (0.15..=0.47).contains(&cx(w)) && (header_y+0.025..=0.87).contains(&cy(w))
        && w.text.chars().filter(|c|c.is_alphabetic()).count() >= 3) {
        let y=cy(name);
        let right=obs.words.iter().any(|w| w.score>=0.85 && (0.85..=0.94).contains(&cx(w))
            && (cy(w)-y).abs()<=0.025 && !w.text.trim().is_empty()
            && w.text.trim().bytes().all(|b|b.is_ascii_digit()));
        if right && rows.iter().all(|v|(v-y).abs()>0.025) {rows.push(y);}
    }
    rows.len() >= 3
}

/// The three-card league overview has only a focused Back control. The
/// transitional empty cards have headings too; require populated body text.
pub(crate) fn verified_league_overview_back(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || !obs.probes.back_only_footer || obs.probes.blue_advance_button
        || obs.probes.pitch_like || obs.mostly_black || !obs.popup_buttons.is_empty()
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button { return false; }
    let columns=[("联赛排名",0.03..0.35),("最佳射手",0.35..0.65),("助攻王",0.65..0.94)];
    columns.iter().all(|(title,range)| obs.words.iter().any(|w| w.score>=0.70
        && range.contains(&cx(w)) && (0.12..=0.40).contains(&cy(w))
        && crate::ocr_norm::normalize_text(&w.text).contains(title)))
        && columns.iter().all(|(_,range)| obs.words.iter().filter(|w| w.score>=0.70
            && range.contains(&cx(w)) && (0.43..=0.85).contains(&cy(w))
            && w.text.chars().filter(|c|c.is_alphabetic()).count()>=2).count()>=2)
}

/// Strip the fixed league-home exchange-points navigation tile token so
/// generic modal safety checks do not misclassify it as a spending dialog.
pub(crate) fn without_league_home_exchange_tile(obs: &Observation) -> Observation {
    let mut local = obs.clone();
    local.replace_words(obs.words.iter().filter(|w| {
        !(norm(&w.text) == "兑换积分"
            && (0.36..=0.50).contains(&cx(w))
            && (0.35..=0.42).contains(&cy(w)))
    }).cloned().collect());
    local
}
