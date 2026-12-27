use super::*;

/// 周活动菜单侧界面（C# `WkScreen`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WkScreen {
    /// 非周活动界面，交给通用分类。
    None,
    /// 活动列表页（对阵AI / 对阵玩家 两个页签）。
    EventsList,
    /// 活动介绍页（巡回活动大图，光标默认在「进入」）。
    EventIntro,
    /// 进入活动时的弹窗（「设置专用比赛计划」等）。
    EntryPopup,
    /// 赛后奖励进度页（中央详情、右下下一步）。
    RewardTrack,
    /// 活动主页（左上「前往比赛」+ 右栏活动积分/主要奖励进度）。
    EventHome,
    /// 活动主页左列「比赛历史」面板点开的赛事列表页。
    MatchHistory,
    /// 活动设置浮层（按 X 呼出）。
    EventSettings,
    /// 左列「建议」被 A 点开后的建议面板。
    AdvicePanel,
    /// 挑战活动「挑战清单」弹窗。
    ChallengeList,
    /// 挑战解锁弹窗「挑战N已解锁 / OK」。
    ChallengeUnlockPopup,
    /// 单场周活动「选择赛事等级」整页。
    EventDifficulty,
    /// 挑战活动「选择地区」页。
    RegionSelect,
    /// 挑战活动「选择球队」页。
    TeamSelect,
    /// 球队选择后的确认弹窗「要使用<队名>吗？」。
    TeamConfirm,
    /// 阵容挑战（Team Effort）主页。
    TeamEffortHome,
    /// 阵容挑战入场弹窗「球员卡限制 / OK」。
    PlayerCardRestrictPopup,
    /// 赛后「无法进行比赛」弹窗。
    MatchPlanInvalidPopup,
    /// 比赛计划编辑页。
    SquadLineupEdit,
    /// 「自动配置球员」的选项弹窗。
    AutoConfigOptions,
}

pub(super) const INTRO_RECHECK_MS: u64 = 180;

pub(super) fn is_intro_destination(wk: WkScreen) -> bool {
    matches!(wk, WkScreen::ChallengeList | WkScreen::EventDifficulty | WkScreen::EventHome
        | WkScreen::TeamEffortHome | WkScreen::EntryPopup | WkScreen::ChallengeUnlockPopup
        | WkScreen::PlayerCardRestrictPopup | WkScreen::RegionSelect | WkScreen::TeamSelect)
}

/// 该分类是否「只可能出现在周活动板块」。
///
/// `classify_weekly` 里有几类界面是所有模块共用的（比赛历史页、选球队/选地区、
/// 球队确认、阵容编辑、自动配置弹窗）——它们出现在我的联赛/天梯的比赛流程里
/// 完全正常。场景层拿「周活动分类命中」当「别家残留页」证据时，必须先过这一层，
/// 否则联赛的选球队页会被误判成周活动页按 B 退出，整个开赛流程直接崩。
#[must_use]
pub fn is_weekly_only(wk: WkScreen) -> bool {
    matches!(
        wk,
        WkScreen::EventsList
            | WkScreen::EventIntro
            | WkScreen::EntryPopup
            | WkScreen::RewardTrack
            | WkScreen::EventHome
            | WkScreen::EventSettings
            | WkScreen::ChallengeList
            | WkScreen::ChallengeUnlockPopup
            | WkScreen::EventDifficulty
            | WkScreen::TeamEffortHome
            | WkScreen::PlayerCardRestrictPopup
    )
}

/// 阵容挑战是否已完成（C# `WeeklyBrain.IsActivityCompleted`）。
/// 「活动已完成 / 不要忘记从收件箱领取奖励哦。」+ 全 100 GP 安慰奖
///（奖励区 ≥2 处空间独立的「100 GP」；对 `words` 与 `merged_words` 按空间去重）。
#[must_use]
pub fn is_activity_completed(obs: &Observation) -> bool {
    if obs.contains_joined("活动已完成") || obs.contains_joined("收件箱领取奖励") {
        return true;
    }
    let merged = obs.merged_words();
    let mut unique: Vec<(f32, f32, f32, f32, f32, f32)> = Vec::new();
    for w in obs.words.iter().chain(merged.iter()) {
        if cx(w) <= 0.35 || cy(w) <= 0.50 || norm(&w.text) != "100GP" {
            continue;
        }
        let (acx, acy) = (cx(w), cy(w));
        let (ax0, ax1, ay0, ay1) = (w.x, w.x + w.w, w.y, w.y + w.h);
        let duplicate = unique.iter().any(|&(bcx, bcy, bx0, bx1, by0, by1)| {
            ((acx - bcx).abs() < 0.08 && (acy - bcy).abs() < 0.045)
                || (ax0 < bx1 && ax1 > bx0 && ay0 < by1 && ay1 > by0)
        });
        if !duplicate {
            unique.push((acx, acy, ax0, ax1, ay0, ay1));
        }
    }
    unique.len() >= 2
}

/// 阵容挑战（Team Effort）主页判定（C# `WeeklyBrain.IsTeamEffortHome`）。
#[must_use]
pub fn is_team_effort_home(obs: &Observation) -> bool {
    obs.contains_joined("前往比赛")
        && obs.contains_joined("赛程")
        && (obs.contains_joined("下一场比赛")
            || obs.contains_joined("赛事等级")
            || is_activity_completed(obs))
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
pub(super) fn has_squad_sidebar(obs: &Observation) -> bool {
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

/// 挑战解锁弹窗（C# `IsChallengeUnlockPopup`）。
#[must_use]
pub fn is_challenge_unlock_popup(obs: &Observation) -> bool {
    if obs.contains_joined("已解锁")
        && (has_ocr_ok_button(obs) || obs.contains_joined("测试自己的技巧"))
    {
        return true;
    }
    // 兜底：盖在挑战清单上的其它单按钮 OK 弹窗（排除活动积分回执）。
    has_ocr_ok_button(obs)
        && !obs.contains_joined("获得的活动积分")
        && (obs.contains_joined("挑战清单") || has_challenge_list_card_numbers(obs))
}

/// 挑战清单卡号兜底特征（C# `HasChallengeListCardNumbers`）：
/// 卡号带（y 0.15~0.40、x<0.72）左右两卡位各一枚 H≥0.08 的两位数字大字 + 底栏「返回」。
#[must_use]
pub fn has_challenge_list_card_numbers(obs: &Observation) -> bool {
    let mut left = false;
    let mut right = false;
    for w in &obs.words {
        if w.h < 0.08 || cy(w) < 0.15 || cy(w) > 0.40 || cx(w) >= 0.72 {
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

/// 建议面板（C# `IsAdvicePanel`）。
#[must_use]
pub fn is_advice_panel(obs: &Observation) -> bool {
    if obs.contains_joined("建议列表") || obs.contains_joined("场比赛的建议") {
        return true;
    }
    let close_header = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.16 && word_contains(w, "关闭"));
    close_header && (obs.contains_joined("分析师") || obs.contains_joined("建议"))
}

/// 顶部页签行是否有「对阵AI / 对阵玩家」（C# `HasMatchTabRow`，限 y<0.16）。
pub(super) fn has_match_tab_row(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| {
            cy(w) < 0.16
                && ((word_contains(w, "对阵AI") && !word_contains(w, "对阵AI类别"))
                    || (word_contains(w, "对阵玩家") && !word_contains(w, "对阵玩家类别")))
        })
}

/// 单场周活动「选择赛事等级」整页（C# `IsEventDifficultyPage`）。
#[must_use]
pub fn is_event_difficulty_page(obs: &Observation) -> bool {
    let title = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.18 && word_contains(w, "选择赛事等级"));
    let left_count = DIFFICULTIES
        .iter()
        .filter(|d| {
            obs.words
                .iter()
                .any(|w| cx(w) < 0.25 && word_contains(w, d))
        })
        .count();
    (title && left_count >= 2) || obs.probes.weekly_difficulty_layout
}

/// 最终确认窗：标题词或中间纵排「进入 / 取消」，默认焦点在下方取消。
pub(super) fn is_event_difficulty_confirm_popup(obs: &Observation) -> bool {
    let button = |label: &str, y_max| {
        obs.words.iter().any(|w| {
            (0.4..0.6).contains(&cx(w)) && (0.45..y_max).contains(&cy(w))
                && word_contains(w, label)
        })
    };
    obs.contains_joined("是否要选择") || (button("进入", 0.62) && button("取消", 0.75))
}

/// 底栏「Y 随机」胶囊（词「随机」落在屏幕底部 y>0.85）。
pub(super) fn has_random_chip(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cy(w) > 0.85 && word_contains(w, "随机"))
}

/// 球队确认弹窗「要使用<队名>吗？」（C# `IsTeamConfirmPopup`）。
#[must_use]
pub fn is_team_confirm_popup(obs: &Observation) -> bool {
    if obs.contains_joined("选择要使用的物品")
        || obs.contains_any(&["物品", "代币", "金币", "GP", "经验值"])
    {
        return false;
    }
    obs.contains_joined("更改选择的球队") || obs.words.iter().chain(&obs.merged_words()).any(|w| {
        let title = norm(&w.text);
        (0.18..=0.55).contains(&cy(w)) && (0.25..=0.75).contains(&cx(w))
            && title.starts_with("要使用")
            && title.trim_end_matches(['?', '？']).ends_with(['吗', '嗎'])
    })
}

/// 「选择地区」页（C# `IsRegionSelectPage`）。
#[must_use]
pub fn is_region_select_page(obs: &Observation) -> bool {
    has_random_chip(obs) && obs.words.iter().any(|w| word_contains(w, "选择地区"))
}

/// 「选择球队」页（C# `IsTeamSelectPage`）。
#[must_use]
pub fn is_team_select_page(obs: &Observation) -> bool {
    has_random_chip(obs) && obs.words.iter().any(|w| word_contains(w, "选择球队"))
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

pub(super) fn challenge_list_visual_evidence(obs: &Observation) -> bool {
    (obs.probes.weekly_challenge_first_focused || obs.probes.weekly_challenge_second_focused)
        && obs.contains_joined("返回")
        && (obs.contains_joined("挑战清") || obs.contains_joined("战清单"))
        && (obs.contains_joined("比赛次数上限") || obs.contains_joined("为目标"))
        && !is_challenge_card_home(obs)
        && !has_ocr_ok_button(obs)
}

/// A pause menu with no readable skip command still has the left action list,
/// team-statistics panel, and the explicit B/Back footer. A real replay does not.
pub(crate) fn is_pause_without_skip(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.popup_buttons.iter().any(|b| (0.30..=0.70).contains(&b.center_x)
            && (0.30..=0.87).contains(&b.center_y))
        || obs.contains_any(&["跳过比赛", "确认", "确定", "取消", "关闭"])
    {
        return false;
    }
    use crate::perception::find_local_label;
    let left = |label: &str| find_local_label(&obs.words, label, |w| {
        cx(w) <= 0.34 && (0.08..=0.81).contains(&cy(w))
    }).is_some();
    let stats = |label: &str| find_local_label(&obs.words, label, |w| {
        cx(w) >= 0.35 && (0.18..=0.83).contains(&cy(w))
    }).is_some();
    (left("重新开始") || left("放弃"))
        && ["指令表", "比赛回放", "重新开始", "放弃"].into_iter().filter(|label| left(label)).count() >= 2
        && (stats("球队数据") || ["控球率", "射门", "射正", "成功传球"].into_iter().filter(|label| stats(label)).count() >= 2)
        && find_local_label(&obs.words, "返回", |w| cx(w) <= 0.30 && cy(w) >= 0.84).is_some()
}

// The dimmed event home can still expose "赛事等级奖励", which the
// shared match flow treats as a foreign menu. Prefer a real foreground OK.
// A delayed setup notice can overlay the right-hand player contract reward.
// Keep contract protection for the foreground, split OCR and every other page.
pub(super) fn setup_over_contract_reward(obs: &Observation) -> bool {
    matches!(obs.popup_buttons.as_slice(), [b] if b.label == "ok" && b.is_confirm)
        && !has_match_tab_row(obs)
        && obs.contains_joined("前往比赛")
        && obs.words.iter().any(|w| (0.35..=0.65).contains(&cx(w))
            && (0.28..=0.46).contains(&cy(w))
            && crate::ocr_norm::normalize_text(&w.text) == "设置专用比赛计划")
        && obs.normalized_joined().matches("合约").count() == 1
        && obs.words.iter().any(|w| w.x >= 0.74 && cy(w) >= 0.60
            && word_contains(w, "合约"))
}

/// The next-opponent notice has a large team image above its low title.
pub(super) fn next_opponent_title(obs: &Observation) -> bool {
    obs.words.iter().chain(&obs.merged_words()).any(|w|
        (0.35..=0.65).contains(&cx(w)) && (0.48..=0.63).contains(&cy(w))
        && crate::ocr_norm::normalize_text(&w.text) == "下个对手")
        && obs.words.iter().chain(&obs.merged_words()).any(|w|
            (0.30..=0.70).contains(&cx(w)) && (0.59..=0.73).contains(&cy(w))
            && word_contains(w, "你将面对"))
}

pub(super) fn verified_next_opponent(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button
        || obs.contains_any(&["取消", "购买", "付款", "选择要使用的物品", "消耗", "删除", "覆盖"])
        || !next_opponent_title(obs) || !obs.contains_joined("前往比赛")
    { return false; }
    matches!(obs.popup_buttons.as_slice(), [ok] if ok.is_confirm && ok.label == "ok"
        && (0.43..=0.57).contains(&ok.center_x) && (0.69..=0.83).contains(&ok.center_y)
        && ok.accent >= crate::popup_brain::FOCUSED_ACCENT_SHARE)
}

pub(super) fn loan_players_title(obs: &Observation) -> bool {
    obs.words.iter().chain(&obs.merged_words()).any(|w|
        (0.35..=0.65).contains(&cx(w)) && (0.48..=0.63).contains(&cy(w))
        && crate::ocr_norm::normalize_text(&w.text) == "租借加盟的球员")
        && obs.words.iter().chain(&obs.merged_words()).any(|w|
            (0.30..=0.70).contains(&cx(w)) && (0.59..=0.73).contains(&cy(w))
            && word_contains(w, "只能在此活动中使用"))
}

pub(super) fn verified_loan_players(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button
        || obs.contains_any(&["取消", "购买", "付款", "选择要使用的物品", "消耗", "删除", "覆盖"])
        || !loan_players_title(obs) || !obs.contains_joined("前往比赛")
    { return false; }
    matches!(obs.popup_buttons.as_slice(), [ok] if ok.is_confirm && ok.label == "ok"
        && (0.43..=0.57).contains(&ok.center_x) && (0.69..=0.83).contains(&ok.center_y)
        && ok.accent >= crate::popup_brain::FOCUSED_ACCENT_SHARE)
}

pub(super) fn home_notice(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || obs.mostly_black || obs.evidence_stale
        || obs.probes.pitch_like || is_team_confirm_popup(obs)
        || obs.contains_any(&["购买", "付款", "兑换", "消耗", "使用物品", "删除", "覆盖",
            "退出比赛", "放弃", "换人", "对阵玩家合作赛活动", "执行训练课", "重试", "解约", "出售", "重置"])
        || (obs.contains_joined("合约") && !setup_over_contract_reward(obs))
    { return false; }
    let [ok] = obs.popup_buttons.as_slice() else { return false };
    ok.is_confirm && matches!(ok.label.as_str(), "ok" | "确认" | "确定" | "確定" | "继续" | "下一步" | "完成")
        && (0.37..=0.63).contains(&ok.center_x)
        && (0.50..=0.81).contains(&ok.center_y)
        && obs.words.iter().any(|w| (0.32..=0.68).contains(&cx(w))
            && (0.24..=0.49).contains(&cy(w)) && cy(w) + 0.08 < ok.center_y
            && w.text.chars().count() >= 4 && w.w >= 0.09)
}

pub(super) fn verified_home_notice(obs: &Observation) -> bool {
    home_notice(obs) && !obs.probes.unlabelled_popup_button
        && !obs.probes.weekly_footer_unlabelled_button && !obs.contains_joined("取消")
}

/// Only fresh, same-frame evidence for the one-button activity points receipt.
/// Its title is below the generic popup title band, and the dimmed event home
/// behind it also has a selectable-looking "前往比赛" card.
pub(crate) fn is_verified_activity_points_award(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.unlabelled_popup_button
    {
        return false;
    }
    let [ok] = obs.popup_buttons.as_slice() else { return false };
    if !ok.is_confirm || ok.label != "ok"
        || !(0.35..=0.65).contains(&ok.center_x) || !(0.64..=0.86).contains(&ok.center_y)
        || (ok.luma < crate::popup_brain::FOCUSED_BUTTON_LUMA
            && ok.accent < crate::popup_brain::FOCUSED_ACCENT_SHARE)
    {
        return false;
    }
    activity_points_receipt_title(obs).is_some_and(|label| ok.center_y - label.center_y >= 0.08)
}

// The title and confirmation control identify the receipt; its score is not evidence.
pub(super) fn activity_points_receipt_title(obs: &Observation) -> Option<crate::perception::LocalLabel> {
    crate::perception::find_local_label(&obs.words, "获得的活动积分", |w| {
        (0.35..=0.65).contains(&cx(w)) && (0.46..=0.61).contains(&cy(w))
    }).filter(|label| label.right - label.left >= 0.10)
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
    let is_confirm = |button: &crate::popup_brain::PopupButton|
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

/// 周活动界面分类（C# `WeeklyBrain.Classify` 的 OCR+YOLO 移植；
/// 判定顺序与原版一致，像素探针分支除外，见模块文档）。
#[must_use]
pub fn classify_weekly(obs: &Observation) -> WkScreen {
    if is_player_card_restrict_popup(obs) {
        return WkScreen::PlayerCardRestrictPopup;
    }
    if is_match_plan_invalid_popup(obs) {
        return WkScreen::MatchPlanInvalidPopup;
    }
    if is_auto_config_options_popup(obs) {
        return WkScreen::AutoConfigOptions;
    }
    if is_squad_lineup_edit(obs) {
        return WkScreen::SquadLineupEdit;
    }
    if is_challenge_unlock_popup(obs) {
        return WkScreen::ChallengeUnlockPopup;
    }
    if is_reward_track(obs) {
        return WkScreen::RewardTrack;
    }
    if verified_next_opponent(obs)
        || verified_loan_players(obs)
        || is_verified_activity_points_award(obs)
        || verified_footer_notice(obs)
    {
        return WkScreen::EntryPopup;
    }
    if crate::match_brain::has_main_menu_top_bar(obs) {
        return WkScreen::None;
    }
    if obs.contains_joined("挑战清单") || has_challenge_list_card_numbers(obs)
        || challenge_list_visual_evidence(obs)
    {
        return WkScreen::ChallengeList;
    }
    if is_advice_panel(obs) {
        return WkScreen::AdvicePanel;
    }
    // 比赛历史页：页首「比赛历史」（y<0.22）+ 底栏「返回」，且无「前往比赛」。
    if !obs.contains_joined("前往比赛")
        && obs.contains_joined("返回")
        && obs
            .words
            .iter()
            .any(|w| cy(w) < 0.22 && word_contains(w, "比赛历史"))
    {
        return WkScreen::MatchHistory;
    }
    if is_team_confirm_popup(obs) {
        return WkScreen::TeamConfirm;
    }
    if is_region_select_page(obs) {
        return WkScreen::RegionSelect;
    }
    if is_team_select_page(obs) {
        return WkScreen::TeamSelect;
    }
    if is_event_difficulty_page(obs) {
        return WkScreen::EventDifficulty;
    }
    // 盖层弹窗探测：主页词透过暗化背景仍可读，命中推进词/确认按钮即先清弹窗。
    // A focused activity card has its own white "Continue" button. On this
    // list only, it is not evidence of a popup sitting above the cards.
    use crate::probes::WeeklyListFocus;
    let tab_words = has_match_tab_row(obs);
    let checked_cards = obs.probes.weekly_card_green_checks.iter().filter(|&&checked| checked).count();
    let list_pixels = obs.probes.has_pixels && !obs.evidence_stale && !obs.mostly_black
        && obs.probes.weekly_list_focus != WeeklyListFocus::Unknown
        && (tab_words || checked_cards >= 2 || (checked_cards == 1
            && obs.words.iter().any(|w| cx(w) < 0.25 && cy(w) > 0.87
                && word_contains(w, "返回"))));
    let in_card_footer = |x: f32, y: f32| {
        (0.76..=0.87).contains(&y)
            && [0.20_f32, 0.50, 0.80].into_iter().any(|c| (x - c).abs() <= 0.10)
    };
    let is_card_footer = |x, y| list_pixels && !obs.probes.dialog_panel_on_black
        && !obs.probes.unlabelled_popup_button && in_card_footer(x, y);
    let card_continue = matches!(obs.popup_buttons.as_slice(), [button]
        if button.label == "继续" && is_card_footer(button.center_x, button.center_y));
    let ocr_popup_on_top = obs.contains_joined("下一步")
        || obs.contains_joined("确认")
        || obs.contains_joined("确定")
        || has_ocr_ok_button(obs)
        || (!card_continue
            && obs.contains_any(&["取消", "关闭"]))
        || (!card_continue && home_notice(obs));
    let yolo_confirm_on_top = obs.detects.iter().any(|d| {
        let y = d.y + d.h / 2.0;
        d.c == 2 && d.s >= 0.45 && y < 0.85
            && !is_card_footer(d.x + d.w / 2.0, y)
    });
    let settings_title = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.2 && word_contains(w, "活动设置"));
    let event_home_body = obs.contains_joined("前往比赛")
        && (obs.contains_joined("总活动积分")
            || obs.contains_joined("胜场积分")
            || obs.contains_joined("球员加分")
            || obs.contains_joined("主要奖励"));
    let team_effort_home_body = is_team_effort_home(obs);
    let team_effort_completed = team_effort_home_body && is_activity_completed(obs);
    let popup_on_top = ocr_popup_on_top || (yolo_confirm_on_top && !team_effort_completed);
    let events_list_tabs = tab_words || list_pixels;
    if popup_on_top
        && (settings_title || event_home_body || team_effort_home_body || events_list_tabs)
    {
        return WkScreen::EntryPopup;
    }
    if settings_title {
        return WkScreen::EventSettings;
    }
    if obs.contains_joined("专用比赛计划") {
        return WkScreen::EntryPopup;
    }
    if event_home_body {
        return WkScreen::EventHome;
    }
    if team_effort_home_body {
        return WkScreen::TeamEffortHome;
    }
    if events_list_tabs {
        return WkScreen::EventsList;
    }
    // 活动介绍页：「进入」+「详情」两枚按钮同屏。
    if obs.contains_joined("进入")
        && obs.contains_joined("详情")
        && !obs.contains_joined("商品详情")
        && !obs.contains_joined("我的联赛物品")
    {
        return WkScreen::EventIntro;
    }
    WkScreen::None
}

/// 每周活动界面中文标签（用于日志、实时状态与导航 telemetry）。
pub(crate) fn describe_weekly_screen(obs: &Observation) -> Option<&'static str> {
    if obs.evidence_stale || obs.mostly_black {
        return None;
    }
    Some(match classify_weekly(obs) {
        WkScreen::None => return None,
        WkScreen::EventsList => "每周活动·活动列表",
        WkScreen::EventIntro => "每周活动·活动介绍",
        WkScreen::EntryPopup => "每周活动·入场弹窗",
        WkScreen::RewardTrack => "每周活动·奖励进度",
        WkScreen::EventHome => "每周活动·活动主页",
        WkScreen::MatchHistory => "每周活动·比赛历史",
        WkScreen::EventSettings => "每周活动·活动设置",
        WkScreen::AdvicePanel => "每周活动·建议面板",
        WkScreen::ChallengeList => "每周活动·挑战清单",
        WkScreen::ChallengeUnlockPopup => "每周活动·解锁挑战弹窗",
        WkScreen::EventDifficulty => "每周活动·难度选择",
        WkScreen::RegionSelect => "每周活动·地区选择",
        WkScreen::TeamSelect => "每周活动·球队选择",
        WkScreen::TeamConfirm => "每周活动·球队确认",
        WkScreen::TeamEffortHome => "每周活动·团队活动主页",
        WkScreen::PlayerCardRestrictPopup => "每周活动·球员卡限制弹窗",
        WkScreen::MatchPlanInvalidPopup => "每周活动·比赛计划无效弹窗",
        WkScreen::SquadLineupEdit => "每周活动·阵容编辑",
        WkScreen::AutoConfigOptions => "每周活动·自动配置选项",
    })
}

/// 活动设置浮层的解析结果（C# `WkActivitySettings`）。
/// `None` = 该项 OCR 未读出（调用方保守处理，绝不盲按）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WkActivitySettings {
    /// 赛事等级。
    pub level: Option<String>,
    /// 自动控制（开/关）。
    pub auto_control: Option<bool>,
    /// 弹性自动控制（开/关）。
    pub flexible_auto_control: Option<bool>,
}

/// 解析活动设置浮层当前值（C# `WeeklyBrain.ParseActivitySettings` 的词级移植；
/// C# 用 OCR 行，本移植用词块几何：值在标签下一行右半屏）。
#[must_use]
pub fn parse_activity_settings(obs: &Observation) -> WkActivitySettings {
    let label_y = |needle: &str, exact: bool| -> Option<f32> {
        obs.words
            .iter()
            .find(|w| {
                if exact {
                    norm(&w.text) == needle
                } else {
                    word_contains(w, needle)
                }
            })
            .map(cy)
    };
    let value_below = |label_y: Option<f32>, is_level: bool| -> Option<String> {
        let y = label_y?;
        obs.words
            .iter()
            .find(|w| {
                cx(w) > 0.45 && cy(w) > y + 0.015 && cy(w) < y + 0.13 && {
                    let t = norm(&w.text);
                    if is_level {
                        DIFFICULTIES.iter().any(|d| t.contains(d))
                    } else {
                        t == "开" || t == "关"
                    }
                }
            })
            .map(|w| norm(&w.text))
    };
    let level_y = label_y("赛事等级", false);
    let auto_y = label_y("自动控制", true);
    let flex_y = label_y("弹性", false);
    let level = value_below(level_y, true).and_then(|t| {
        DIFFICULTIES
            .iter()
            .find(|d| t.contains(*d))
            .map(|d| (*d).to_string())
    });
    let parse_switch =
        |y: Option<f32>| -> Option<bool> { value_below(y, false).map(|t| t == "开") };
    WkActivitySettings {
        level,
        auto_control: parse_switch(auto_y),
        flexible_auto_control: parse_switch(flex_y),
    }
}

/// Zero-based offsets from the top of the visible right-side settings panel.
/// C# single-match has a selectable team row; a challenge card has only the
/// two switch rows. Do not infer a missing team row from a single OCR miss.
pub(super) fn activity_settings_switch_rows(obs: &Observation, challenge_card: bool) -> Option<(usize, usize)> {
    let row = |label| crate::perception::find_local_label(&obs.words, label, |w| {
        (0.50..=0.96).contains(&cx(w)) && (0.13..=0.78).contains(&cy(w))
    }).map(|label| label.center_y);
    let flexible = row("弹性自动控制").or_else(|| {
        let mut hits = obs.words.iter().filter(|w| {
            let t = norm(&w.text);
            (0.50..=0.96).contains(&cx(w)) && (0.13..=0.78).contains(&cy(w))
                && t.starts_with("弹性") && t.ends_with("动控制")
        });
        let y = cy(hits.next()?);
        hits.next().is_none().then_some(y)
    })?;
    let auto = row("自动控制")?;
    let row_pitch = flexible - auto;
    if !(0.065..=0.25).contains(&row_pitch) {
        return None;
    }
    match (row("赛事等级"), row("选择的球队")) {
        (Some(level), Some(team)) if level < team && team < auto => Some((2, 3)),
        (Some(level), None) if (0.75..=1.30).contains(&((auto - level) / row_pitch)) => Some((1, 2)),
        (None, None) if auto <= 0.30 && (challenge_card || obs.contains_joined("完成的条件")) => {
            Some((0, 1))
        }
        _ => None,
    }
}

/// 挑战清单里一张可见卡的解析结果（C# `WkChallengeCard`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WkChallengeCard {
    /// 卡上大字编号（1 起）。
    pub index: i32,
    /// 屏幕卡位（0=左卡，1=右卡）。
    pub slot: i32,
    /// 是否锁定（右下角灰锁图标）。
    pub locked: bool,
    /// 是否已通关（右上角绿勾）。
    pub checked: bool,
}

/// 扫描挑战清单当前可见卡（C# `WeeklyBrain.ScanChallengeCards`）。
#[must_use]
pub fn scan_challenge_cards(obs: &Observation) -> Vec<WkChallengeCard> {
    let mut cards: Vec<WkChallengeCard> = Vec::new();
    for w in &obs.words {
        if w.h < 0.08 || cy(w) < 0.15 || cy(w) > 0.40 || cx(w) >= 0.72 {
            continue;
        }
        let t: String = norm(&w.text).to_ascii_uppercase().replace('O', "0");
        if t.len() != 2 || !t.chars().all(|c| c.is_ascii_digit()) || t == "00" {
            continue;
        }
        if let Ok(n) = t.parse::<i32>() {
            let slot = if cx(w) < 0.33 { 0 } else { 1 };
            let idx = slot as usize;
            cards.push(WkChallengeCard {
                index: n,
                slot,
                locked: obs.probes.weekly_challenge_locks[idx],
                checked: obs.probes.weekly_challenge_checks[idx],
            });
        }
    }
    cards.sort_by_key(|c| c.index);
    cards.dedup_by_key(|c| c.index);
    cards
}

/// Non-points activity home showing an explicitly completed challenge.
/// The progress and two green badges belong to this layout, not the 100 GP
/// points-reward gate or a dialog laid over the home.
pub(super) fn verified_completed_challenge_home(obs: &Observation) -> bool {
    if !obs.probes.has_pixels || !obs.probes.weekly_completed_challenge_checks
        || obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
        || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
        || obs.contains_joined("距离下个奖励") || !obs.contains_joined("前往比赛")
        || !obs.contains_joined("活动信息")
    {
        return false;
    }
    let merged = obs.merged_words();
    let words = || obs.words.iter().chain(merged.iter())
        .filter(|w| crate::perception::is_finite_word(w));
    let title = words().any(|w| {
        (0.38..=0.70).contains(&w.x) && (0.18..=0.27).contains(&cy(w))
            && crate::ocr_norm::normalize_text(&w.text).strip_prefix("完成挑战")
                .is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|c| c.is_ascii_digit()))
    });
    let inbox = words().any(|w| {
        (0.35..=0.72).contains(&w.x) && (0.24..=0.32).contains(&cy(w))
            && word_contains(w, "收件箱领取奖励")
    });
    let progress_label = words().any(|w| {
        (0.34..=0.55).contains(&w.x) && (0.39..=0.46).contains(&cy(w)) && word_contains(w, "进度")
    });
    let progress = words().any(|w| {
        if !(0.34..=0.55).contains(&w.x) || !(0.45..=0.53).contains(&cy(w)) { return false; }
        let text: String = w.text.chars().map(crate::ocr_norm::normalize_char)
            .filter(|c| !c.is_whitespace()).collect();
        text.split_once('/').is_some_and(|(a, b)| {
            a.parse::<u16>().ok().zip(b.parse::<u16>().ok())
                .is_some_and(|(a, b)| a > 0 && a == b)
        })
    });
    let main_reward = words().any(|w| {
        (0.65..=0.87).contains(&w.x) && (0.39..=0.48).contains(&cy(w))
            && word_contains(w, "主要奖励")
    });
    let back = words().any(|w| cx(w) < 0.25 && cy(w) > 0.88 && word_contains(w, "返回"));
    title && inbox && progress_label && progress && main_reward && back
}

/// 挑战卡详情页判定（C# `WeeklyBrain.IsChallengeCardHome`）。
#[must_use]
pub fn is_challenge_card_home(obs: &Observation) -> bool {
    obs.contains_joined("完成的条件")
}

/// 挑战卡详情页通关判定：右上区 `x > 0.65 && y < 0.35` 出现各位数字全等的 2~4 位非零数字（如 1/1 -> 11）。
#[must_use]
pub fn challenge_progress_done(obs: &Observation) -> bool {
    obs.words.iter().any(|w| {
        if cx(w) <= 0.65 || cy(w) >= 0.35 {
            return false;
        }
        let n = norm(&w.text);
        let len = n.len();
        (2..=4).contains(&len)
            && n.chars().all(|c| c.is_ascii_digit())
            && n.chars().next().is_some_and(|first| first != '0' && n.chars().all(|c| c == first))
    })
}

/// 介绍页「详情」说明面板判定（C# `WeeklyBrain.IsIntroDetailPanel`）。
#[must_use]
pub fn is_intro_detail_panel(obs: &Observation) -> bool {
    obs.words.len() >= 8
        && !obs.contains_joined("进入")
        && obs.words.iter().any(|w| cy(w) < 0.16 && word_contains(w, "关闭"))
}

