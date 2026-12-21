//! 周活动场景（`intlweekly`）。
//!
//! 对应 C# `Scenarios/Weekly/WeeklyEventScenario.cs`（+
//! `WeeklyEventScenario.Challenge/SingleMatch/SquadPlan.cs`）与
//! `WeeklyBrain.cs`（+ `WeeklyBrain.Challenge/Entry/Pick/SquadPlan.cs`），
//! 参考基线 main v1.2.3。菜单侧状态机：
//!
//! ```text
//! 主菜单 → 比赛页（扫格进活动板块）→ 活动列表 → 介绍页/入场弹窗
//!   → 活动主页（主要奖励复查）→ X 活动设置（赛事等级/自动控制）
//!   → 前往比赛 → 比赛中（共用流程）→ 赛后回主页循环
//!   → 全部刷完 → 接力到联赛/天梯（配置 AfterCompleteModule）
//! ```
//!
//! 子流程：挑战清单（逐卡扫描）、阵容挑战 Team Effort（比赛计划失效修复）。
//!
//! 移植口径与缺口：
//! - 界面分类用 [`classify_weekly`]（`WeeklyBrain.Classify` 的 OCR+YOLO
//!   移植；像素探针——列表绿勾、挑战卡锁/勾、侧边栏/介绍页按钮焦点、
//!   比赛计划红点、主要奖励绿勾——不在 `Observation` 里，故：
//!   普通活动以主页主奖绿勾和下个奖励小额 GP 同时成立为准；挑战卡锁/勾读不出，
//!   清单扫描按卡号顺序进卡、进过即记已尝试；介绍页/侧边栏焦点
//!   改用固定归位导航）；
//! - 赛后活动任务页（`PostMatchActivityController`，全屏活动地图）
//!   是独立状态机，本文件未移植，见遗留说明；
//! - 比赛内挂机节奏与场次记账只走引擎：比赛中只返回 `IdleTap`，
//!   停止场次由引擎调 [`WeeklyScenario::check_match_stop`] 判定。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use v2_core::AppConfig;

use crate::home_guide::ReturnToHomeGuide;
use crate::match_brain::VisualSignature;
use crate::scenarios::ai_ladder::{classify_ai_ladder, AlScreen};
use crate::scenarios::my_league::looks_like_league_home;
use crate::post_match::{is_reward_track, PostMatchActivityController};
use crate::scenarios::{
    classify_menu, cx, cy, detect_difficulty_options,
    has_ocr_ok_button, has_ok_button, norm, word_contains, MenuScreen, Seq, DIFFICULTIES,
};
use crate::{BotAction, Observation, Scenario};

/// Normal completion, not a recovery failure or an operator interruption.
pub const WEEKLY_COMPLETED_STOP_REASON: &str = "周活动已核验的 4 个卡位均已完成，自动停止挂机";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChallengeProbe {
    Ready,
    Homed(u8),
    Awaiting { polls: u8, wrong: Option<(WkScreen, MenuScreen)> },
    Consumed,
    BackSent,
}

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

const INTRO_RECHECK_MS: u64 = 180;

fn is_intro_destination(wk: WkScreen) -> bool {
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

mod reward;
pub use reward::is_main_reward_done;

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
fn has_squad_sidebar(obs: &Observation) -> bool {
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
    // 兜底：盖在挑战清单上的其它单按钮 OK 弹窗。
    has_ocr_ok_button(obs)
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
fn has_match_tab_row(obs: &Observation) -> bool {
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
fn is_event_difficulty_confirm_popup(obs: &Observation) -> bool {
    let button = |label: &str, y_max| {
        obs.words.iter().any(|w| {
            (0.4..0.6).contains(&cx(w)) && (0.45..y_max).contains(&cy(w))
                && word_contains(w, label)
        })
    };
    obs.contains_joined("是否要选择") || (button("进入", 0.62) && button("取消", 0.75))
}

/// 底栏「Y 随机」胶囊（词「随机」落在屏幕底部 y>0.85）。
fn has_random_chip(obs: &Observation) -> bool {
    obs.words
        .iter()
        .any(|w| cy(w) > 0.85 && word_contains(w, "随机"))
}

/// 球队确认弹窗「要使用<队名>吗？」（C# `IsTeamConfirmPopup`）。
#[must_use]
pub fn is_team_confirm_popup(obs: &Observation) -> bool {
    if obs.contains_joined("选择要使用的物品") {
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

fn challenge_list_visual_evidence(obs: &Observation) -> bool {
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
fn setup_over_contract_reward(obs: &Observation) -> bool {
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

fn home_notice(obs: &Observation) -> bool {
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

fn verified_home_notice(obs: &Observation) -> bool {
    home_notice(obs) && !obs.probes.unlabelled_popup_button
        && !obs.probes.weekly_footer_unlabelled_button && !obs.contains_joined("取消")
}

/// Only fresh, same-frame evidence for the one-button activity points receipt.
/// Its title is below the generic popup title band, and the dimmed event home
/// behind it also has a selectable-looking "前往比赛" card.
fn is_verified_activity_points_award(obs: &Observation) -> bool {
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
fn activity_points_receipt_title(obs: &Observation) -> Option<crate::perception::LocalLabel> {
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
    if is_verified_activity_points_award(obs) || verified_footer_notice(obs) {
        return WkScreen::EntryPopup;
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
    let ocr_popup_on_top =
        obs.contains_joined("下一步") || obs.contains_joined("确认") || has_ocr_ok_button(obs)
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
    if obs.contains_joined("进入") && obs.contains_joined("详情") {
        return WkScreen::EventIntro;
    }
    WkScreen::None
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
fn activity_settings_switch_rows(obs: &Observation, challenge_card: bool) -> Option<(usize, usize)> {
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct WeeklyPopupId {
    screen: WkScreen,
    setup_notice: bool,
    activity_points_award: bool,
    footer_notice: bool,
}

impl WeeklyPopupId {
    fn classify(screen: WkScreen, obs: &Observation) -> Self {
        let entry = screen == WkScreen::EntryPopup;
        Self {
            screen,
            setup_notice: entry && obs.contains_joined("专用比赛计划"),
            activity_points_award: entry && is_verified_activity_points_award(obs),
            footer_notice: entry && verified_footer_notice(obs),
        }
    }

    fn is_known(self) -> bool {
        matches!(self.screen, WkScreen::EntryPopup | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup | WkScreen::MatchPlanInvalidPopup | WkScreen::TeamConfirm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupRetryStage {
    FirstA,
    SecondA,
    AfterMove { corrected: bool },
    ThirdA,
    Returned,
}

#[derive(Clone, Copy)]
struct WeeklyPopupSubmission {
    id: WeeklyPopupId,
    title: Option<u64>,
    home_notice: bool,
    next_notice: Option<u64>,
    receipt_last_a_at: Option<Instant>,
    receipt_retries: u8,
    // Text/button identity, last A, and whether focus was moved since that A.
    footer_retry: Option<(u64, Instant, bool)>,
    escape_candidate: Option<(u64, bool, Instant)>,
    escape_used: bool,
    requires_multiple: bool,
    since: Instant,
    stage: PopupRetryStage,
}

struct PopupFocusWait {
    since: Instant,
    requires_multiple: bool,
    moves: u8,
    last_move: Option<Instant>,
}

/// 菜单侧流程阶段（C# `WeeklyEventScenario.WkPhase`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WkPhase {
    /// 菜单导航：主菜单→比赛页→活动列表→进入当前槽位活动。
    Flow,
    /// 活动介绍页 + 入场弹窗连点推进，直到活动主页。
    IntroPopups,
    /// 活动主页：复查主要奖励 → 已完成拉黑返回 / 未完成按 X 开设置。
    AtHome,
    /// 活动设置浮层：逐项核验修正，全部就绪 B 返回。
    Settings,
    /// 赛事等级下拉已展开：按配置选择。
    LevelDropdown,
    /// 设置完成回活动主页：A 前往比赛，之后交给共用比赛流程。
    LaunchReady,
    /// 阵容挑战「比赛计划失效」修复。
    MatchPlanSetup,
    /// 主要奖励已完成：B 返回活动列表换下一个。
    Retreating,
    /// 挑战活动「挑战清单」。
    ChallengeList,
    /// 挑战全部完成/异常放弃：B 退介绍页退活动列表。
    ChallengeRetreat,
    /// 全部活动刷完且配置了接力模块：先 B 退回中性页后换场景。
    Handoff,
}

/// 比赛计划修复子步骤（C# `WeeklyEventScenario.PlanStep`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanStep {
    /// 等主页/阵容页出现（弹窗关掉后先看主页红点，不重复按 Y）。
    Waiting,
    /// Y 已按：等比赛计划页/弹窗。
    Open,
    /// 阵容页：左移到侧边栏，走到「自动配置球员」。
    Lineup,
    /// 自动配置选项弹窗：选「重视能力值」。
    Options,
    /// 修复完成退出中。
    Exiting,
}

/// 只用于日志去重，不参与入场决策。
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryLogState {
    EnterFocused,
    DetailsFocused,
    FocusUnclear,
    WaitingForPage,
}

/// 周活动场景。
pub struct WeeklyScenario {
    reward: reward::Review,
    seq: Seq,
    phase: WkPhase,
    attempts: i32,
    settings_switch_evidence: Option<(Option<crate::probes::WeeklySettingsRow>, Option<bool>, Option<bool>)>,
    hub_step: i32,
    hub_entry_rounds: u8,
    hub_moves: u8,
    hub_focus_wait_since: Option<Instant>,
    list_focus_waits: u8,
    slot_index: i32,
    done_slots: HashSet<i32>,
    launch_nudge: i32,
    focus_miss_at_advice: bool,
    blacklist_escape: i32,
    intro_moves: u8,
    intro_submissions: u8,
    intro_pending: Option<(Instant, bool)>,
    intro_back_pending: Option<Instant>,
    popup_focus_wait: Option<PopupFocusWait>,
    popup_submitted: Option<WeeklyPopupSubmission>,
    home_ok_wait: Option<Instant>,
    footer_stall: Option<(String, Instant)>,
    track_confirm: Option<(Instant, u8)>,
    slot_press_queued: bool,
    slot_submitted: Option<Instant>,
    final_card_submitted: bool,
    final_card_moves: u8,
    final_card_waits: u8,
    final_card_return_moves: u8,
    hub_submitted: Option<Instant>,
    entry_retry_slot: Option<i32>,
    entry_list_returns: u8,
    slot_entry_return_verified: bool,
    entry_log_state: Option<EntryLogState>,
    challenge_pending: Option<i32>,
    challenge_active: Option<i32>,
    challenge_entry_tries: u8,
    challenge_entry_waits: u8,
    challenge_tried: HashSet<i32>,
    challenge_checked: HashSet<i32>,
    challenge_highest: i32,
    challenge_tail_probes: u8,
    challenge_attempts: i32,
    challenge_probe: ChallengeProbe,
    challenge_right_scan_waits: Option<u8>,
    challenge_right_tried: bool,
    pick_random_pressed: bool,
    pick_same_frames: i32,
    pick_next_attempts: i32,
    pick_escapes: i32,
    plan_step: PlanStep,
    plan_attempts: i32,
    plan_fix_attempts: i32,
    options_tries: i32,
    completed_retreats: i32,
    level_attempts: i32,
    dropdown_submitted: bool,
    difficulty_active: bool,
    difficulty_attempts: u8,
    difficulty_modal_polls: u8,
    difficulty_modal_deadline: Option<Instant>,
    difficulty_modal_submitted: bool,
    difficulty_submit_deadline: Option<Instant>,
    difficulty_moves: Seq,
    handoff_target: Option<String>,
    handoff_done: bool,
    /// 接力退出受阻（非中性页连 Back 8 次以上仍回不去）：照 C# 做法照样交班，
    /// 不在未知落点盲按 A（见 `handle_handoff`）。
    handoff_force: bool,
    stop_requested: bool,
    /// 请求停机的原因（人话，引擎停机瞬间取走写日志/前端）。
    stop_reason: Option<String>,
    last_screen: MenuScreen,
    last_wk: WkScreen,
    flow_home_candidate: Option<WkScreen>,
    streak: i32,
    /// 上次 streak 计数的界面内容签名（`crate::match_brain::visual_signature`）。
    last_streak_visual: Option<VisualSignature>,
    /// 结算看门狗（P2-7）：当前结算页的内容签名。
    stuck_visual: Option<VisualSignature>,
    /// 结算看门狗：当前内容首次见到的时间（`None` = 尚未开始计时）。
    stuck_since: Option<Instant>,
    /// 结算看门狗：当前内容是否已报过一次错。
    stuck_warned: bool,
    /// 场景自定义日志行（经 `Scenario::take_pending_logs` 交给宿主入环）。
    logs: Vec<String>,
    /// 赛后活动任务页状态机（G06：step 开头优先拦截）。
    pm: PostMatchActivityController,
    /// 启动引导（G07：停在别的模块页时 B 收敛回主菜单/比赛页）。
    guide: ReturnToHomeGuide,
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<(WkScreen, MenuScreen)>,
    /// 诊断日志节流时间戳与上次状态键（切页或每 3 秒输出一次）。
    last_diag_at: Option<Instant>,
    last_diag_key: Option<(WkScreen, MenuScreen, WkPhase)>,
    decision_reason: Option<crate::scenario::DecisionReason>,
}

impl WeeklyScenario {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self {
            seq: Seq::new(),
            reward: Default::default(),
            phase: WkPhase::Flow,
            attempts: 0,
            settings_switch_evidence: None,
            hub_step: 0,
            hub_entry_rounds: 0,
            hub_moves: 0,
            hub_focus_wait_since: None,
            list_focus_waits: 0,
            slot_index: 0,
            done_slots: HashSet::new(),
            launch_nudge: 0,
            focus_miss_at_advice: false,
            blacklist_escape: 0,
            intro_moves: 0,
            intro_submissions: 0,
            intro_pending: None,
            intro_back_pending: None,
            popup_focus_wait: None,
            popup_submitted: None,
            home_ok_wait: None,
            footer_stall: None,
            track_confirm: None,
            slot_press_queued: false,
            slot_submitted: None,
            final_card_submitted: false,
            final_card_moves: 0,
            final_card_waits: 0,
            final_card_return_moves: 0,
            hub_submitted: None,
            entry_retry_slot: None,
            entry_list_returns: 0,
            slot_entry_return_verified: false,
            entry_log_state: None,
            challenge_pending: None,
            challenge_active: None,
            challenge_entry_tries: 0,
            challenge_entry_waits: 0,
            challenge_tried: HashSet::new(),
            challenge_checked: HashSet::new(),
            challenge_highest: 0,
            challenge_tail_probes: 0,
            challenge_attempts: 0,
            challenge_probe: ChallengeProbe::Ready,
            challenge_right_scan_waits: None,
            challenge_right_tried: false,
            pick_random_pressed: false,
            pick_same_frames: 0,
            pick_next_attempts: 0,
            pick_escapes: 0,
            plan_step: PlanStep::Waiting,
            plan_attempts: 0,
            plan_fix_attempts: 0,
            options_tries: 0,
            completed_retreats: 0,
            level_attempts: 0,
            dropdown_submitted: false,
            difficulty_active: false,
            difficulty_attempts: 0,
            difficulty_modal_polls: 0,
            difficulty_modal_deadline: None,
            difficulty_modal_submitted: false,
            difficulty_submit_deadline: None,
            difficulty_moves: Seq::new(),
            handoff_target: None,
            handoff_done: false,
            handoff_force: false,
            stop_requested: false,
            stop_reason: None,
            last_screen: MenuScreen::Unknown,
            last_wk: WkScreen::None,
            flow_home_candidate: None,
            streak: 0,
            last_streak_visual: None,
            stuck_visual: None,
            stuck_since: None,
            stuck_warned: false,
            logs: Vec::new(),
            pm: PostMatchActivityController::new(),
            guide: ReturnToHomeGuide::new(),
            seq_screen: None,
            last_diag_at: None,
            last_diag_key: None,
            decision_reason: None,
        }
    }

    /// 节流记录当前周活动界面/阶段/绿勾状态，便于实机排查导航或完成态误判。
    fn maybe_log_diag(&mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation) {
        if ml == MenuScreen::InMatch {
            return;
        }
        let now = Instant::now();
        let key = (wk, ml, self.phase);
        let key_changed = self.last_diag_key != Some(key);
        let elapsed_ok = self
            .last_diag_at
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3));
        if !key_changed && !elapsed_ok {
            return;
        }
        self.last_diag_key = Some(key);
        self.last_diag_at = Some(now);
        let preview: String = obs
            .words
            .iter()
            .take(12)
            .map(|w| w.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("|");
        let focus = obs.focused_hub_slot.map_or_else(|| "未识别".to_owned(), |i| (i + 1).to_string());
        self.logs.push(format!(
            "[周活动] 界面：{wk:?}/{ml:?} · 阶段={:?} · 槽位={} · 高亮格={} · 绿勾={:?} · OCR {} 词 / YOLO {} 框：{preview}",
            self.phase,
            self.slot_index,
            focus,
            obs.probes.weekly_card_green_checks,
            obs.words.len(),
            obs.detects.len()
        ));
    }

    /// 结算页「按了 A 但画面不动」看门狗（P2-7；C# `NoteSettlementStuck` 同款）。
    ///
    /// 结算页（FullTime/HasConfirm）上按 A 且 OCR 内容连续 30 秒不变 → 记一次
    /// 错误日志。只报警不换招：结算页上按 B 只会退回上一页、下一轮 A 又按回来
    /// 死循环（P1-1）。过场动画/可跳过横幅不参与（空按是正常行为）。
    /// `now` 由调用方传 `Instant::now()`，测试可直接传合成时间。
    fn note_settlement_stuck(
        &mut self,
        ml: MenuScreen,
        action: &BotAction,
        obs: &Observation,
        now: Instant,
    ) {
        let stalled_settlement = action.is_confirm()
            || (ml == MenuScreen::HasConfirm && matches!(action, BotAction::Nothing));
        let confirm_page = matches!(ml, MenuScreen::FullTime | MenuScreen::HasConfirm);
        let sig = crate::match_brain::visual_signature(obs);
        if !confirm_page
            || !stalled_settlement
            || obs.word_count() == 0
            || crate::match_brain::is_replay_cutscene(obs)
            || crate::match_brain::is_skip_overlay(obs)
        {
            self.stuck_visual = Some(sig);
            self.stuck_since = None;
            self.stuck_warned = false;
            return;
        }
        if self.stuck_visual.as_ref() != Some(&sig) {
            self.stuck_visual = Some(sig);
            self.stuck_since = Some(now);
            self.stuck_warned = false;
            return;
        }
        let Some(since) = self.stuck_since else {
            self.stuck_since = Some(now);
            return;
        };
        let elapsed = now.checked_duration_since(since).unwrap_or(Duration::ZERO);
        if self.stuck_warned || elapsed < Duration::from_secs(30) {
            return;
        }
        self.stuck_warned = true;
        self.logs.push(format!(
            "[周活动] 结算页 {} 秒未观察到推进（OCR 内容未变化），请检查游戏画面与输入状态",
            elapsed.as_secs()
        ));
    }

    /// 是否应停止挂机（全部刷完且无接力配置时）。
    /// 有接力配置时不由本场景停机——接力目标由引擎切换场景（B2）。
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested
    }

    /// 取走接力目标（`AfterCompleteModule` 的值，`"intl"` / `"intlladder"`）。
    /// 引擎在中性页（主菜单/比赛页）读到后切换场景。
    pub fn take_handoff(&mut self) -> Option<String> {
        self.handoff_target.take()
    }

    /// 当前槽位（0 起，按可见卡位计）。
    #[must_use]
    pub fn slot_index(&self) -> i32 {
        self.slot_index
    }

    /// 已拉黑（完成）的槽位。
    #[must_use]
    pub fn done_slots(&self) -> &HashSet<i32> {
        &self.done_slots
    }

    /// 场次停止判定（纯判定，记账在引擎）：`StopAfterMatches` 达标即请求停止。
    pub fn check_match_stop(&mut self, matches_done: i32, cfg: &AppConfig) -> bool {
        if cfg.weekly.stop_after_matches > 0 && matches_done >= cfg.weekly.stop_after_matches {
            self.stop_requested = true;
            self.stop_reason = Some(format!(
                "已完成 {matches_done} 场，达到设定的 {} 场上限，自动停止挂机",
                cfg.weekly.stop_after_matches
            ));
        }
        self.stop_requested
    }

    /// 停机原因（人话）。`None` = 没有需要解释的原因。
    #[must_use]
    pub fn stop_reason(&self) -> Option<String> {
        self.stop_reason.clone()
    }

    fn note_decision(&mut self, code: &'static str, page: &'static str, detail: &'static str) {
        self.decision_reason = Some(crate::scenario::DecisionReason::new(code, Some(page), detail));
    }

    fn set_phase(&mut self, phase: WkPhase) {
        self.reward = Default::default();
        self.phase = phase;
        self.flow_home_candidate = None;
        self.dropdown_submitted = false;
        self.attempts = 0;
        self.settings_switch_evidence = None;
        self.entry_log_state = None;
        if phase == WkPhase::AtHome {
            self.level_attempts = 0;
        }
    }

    /// 全部活动刷完：有接力配置 → `Handoff`，否则停止挂机
    ///（C# `FinishAllEventsAsync`）。
    fn finish_all_events(&mut self, cfg: &AppConfig) -> BotAction {
        if !cfg.weekly.after_complete_module.trim().is_empty() {
            self.logs.push(
                "[周活动] 已核验的 4 个周活动卡位均已完成，B 退回比赛页后接力目标模块"
                    .to_string(),
            );
            self.set_phase(WkPhase::Handoff);
            return BotAction::Back;
        }
        self.logs
            .push("[周活动] 已核验的 4 个周活动卡位均已完成，自动停止挂机".to_string());
        self.stop_requested = true;
        self.stop_reason = Some(WEEKLY_COMPLETED_STOP_REASON.to_string());
        BotAction::Nothing
    }

    /// 进入当前槽位活动（C# `EnterNextEventAsync`）：
    /// 下×1（页签行→卡行）→ 饱和左移 → 略过已核验槽位 → 右×槽位 → A。
    fn enter_next_event(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.plan_fix_attempts = 0;
        self.completed_retreats = 0;
        // v2.8 list behavior: skip a visibly checked card without opening it.
        // This does not change the separate reward check inside an activity.
        while self.slot_index < 4 {
            let slot = self.slot_index;
            if self.done_slots.contains(&slot) {
                self.slot_index += 1;
            } else if !obs.evidence_stale && !obs.mostly_black
                && !(slot == 3 && obs.probes.has_pixels)
                && obs.probes.weekly_card_green_checks[slot as usize]
            {
                self.done_slots.insert(slot);
                self.slot_index += 1;
                self.logs.push(format!("[周活动] 活动列表：第 {} 张卡有绿勾，跳过", slot + 1));
            } else {
                break;
            }
        }
        if self.slot_index >= 4 {
            if self.final_card_submitted && obs.probes.has_pixels {
                return self.finish_from_last_card(obs, cfg);
            }
            return self.finish_all_events(cfg);
        }
        if self.slot_index == 3 && obs.probes.has_pixels {
            return self.verify_last_card(obs);
        }
        if self.entry_retry_slot != Some(self.slot_index) {
            self.entry_retry_slot = Some(self.slot_index);
            self.entry_list_returns = 0;
        }
        self.reset_intro_entry();
        self.logs.push(format!(
            "[每周活动] 活动列表：准备进入第 {} 张活动卡，等待入场页面",
            self.slot_index + 1
        ));
        // The Windows list guard has already verified the highlight is on a card.
        if !obs.probes.has_pixels {
            self.seq.push(BotAction::DpadDown);
        }
        self.seq.push_n(BotAction::DpadLeft, 6);
        if self.slot_index > 0 {
            self.seq
                .push_n(BotAction::DpadRight, self.slot_index as usize);
        }
        self.seq.push(BotAction::Confirm);
        self.slot_press_queued = true;
        self.set_phase(WkPhase::IntroPopups);
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    fn stop_last_card(&mut self, reason: &str) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(reason.into());
        BotAction::Nothing
    }

    fn verify_last_card(&mut self, obs: &Observation) -> BotAction {
        use crate::probes::WeeklyListFocus::AiCard;
        if self.final_card_submitted {
            return self.stop_last_card("最后一张活动卡按 A 后未进入详情，未重复进入");
        }
        if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_list_focus != AiCard
        {
            self.final_card_waits += 1;
            if self.final_card_waits >= 12 {
                return self.stop_last_card("未确认最后一张活动卡的焦点，未按 A");
            }
            return BotAction::Wait(220);
        }
        if obs.probes.weekly_list_card_edge == Some(3) {
            self.reset_intro_entry();
            self.entry_retry_slot = None;
            self.slot_submitted = Some(Instant::now());
            self.final_card_submitted = true;
            self.set_phase(WkPhase::IntroPopups);
            self.logs.push("[周活动] 已确认最后一张卡焦点，按一次 A 验证详情".into());
            return BotAction::Confirm;
        }
        if self.final_card_moves >= 5 {
            self.final_card_waits += 1;
            if self.final_card_waits >= 12 {
                return self.stop_last_card("右移后未核验到最后一张活动卡，未按 A");
            }
            return BotAction::Wait(220);
        }
        self.final_card_moves += 1;
        BotAction::DpadRight.with_wait(180)
    }

    fn finish_from_last_card(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        use crate::probes::WeeklyListFocus::AiCard;
        if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_list_focus != AiCard
        {
            self.final_card_waits += 1;
            if self.final_card_waits >= 12 {
                return self.stop_last_card("周活动已完成，但未核验到第一张卡焦点");
            }
            return BotAction::Wait(220);
        }
        if obs.probes.weekly_list_card_edge == Some(0) {
            return self.finish_all_events(cfg);
        }
        if self.final_card_return_moves >= 6 {
            return self.stop_last_card("周活动已完成，但未核验到第一张卡焦点");
        }
        self.final_card_return_moves += 1;
        BotAction::DpadLeft.with_wait(180)
    }

    fn ordinary_popup_choice(obs: &Observation, require_pair: bool) -> (BotAction, bool) {
        use crate::popup_brain::{PopupBrain, VERIFIED_POPUP_RECHECK_MS};
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if obs.evidence_stale || obs.mostly_black {
            return (wait, require_pair);
        }
        let inferred;
        let buttons = if obs.popup_buttons.is_empty() {
            inferred = PopupBrain::find_buttons(obs);
            inferred.as_slice()
        } else {
            obs.popup_buttons.as_slice()
        };
        let requires_multiple = require_pair || is_team_confirm_popup(obs)
            || obs.probes.unlabelled_popup_button || buttons.len() > 1
            || buttons.iter().any(|b| !b.is_confirm);
        let action = PopupBrain::ordinary_choice(obs, buttons, requires_multiple);
        (action, requires_multiple)
    }

    fn popup_title_fingerprint(obs: &Observation) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        // Only use stable central title text above the buttons. Changing
        // highlight or a missing button word cannot identify a new popup.
        let mut words: Vec<_> = obs.words.iter()
            .filter(|w| (0.22..=0.49).contains(&cy(w)) && (0.32..=0.68).contains(&cx(w)))
            .map(|w| crate::ocr_norm::normalize_text(&w.text))
            .filter(|word| word.chars().count() >= 4)
            .collect();
        words.sort_unstable();
        words.dedup();
        if words.is_empty() { return None; }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        words.hash(&mut hasher);
        Some(hasher.finish())
    }

    // The inbox overlay is translucent. HUD counters, club names and reward
    // icons underneath it can change every frame without a new dialog.
    fn focused_inbox_receipt(obs: &Observation) -> bool {
        let [ok] = obs.popup_buttons.as_slice() else { return false };
        if ok.label != "ok" || !ok.is_confirm || !verified_footer_notice(obs)
            || obs.contains_joined("取消")
            || crate::engine::popup_safety::sensitive_reason(obs).is_some()
        {
            return false;
        }
        let centered = |word: &crate::Word| (0.40..=0.60).contains(&cx(word));
        obs.words.iter().any(|word| centered(word) && (0.16..=0.27).contains(&cy(word))
            && crate::ocr_norm::normalize_text(&word.text) == "活动奖励")
            && obs.words.iter().any(|word| centered(word) && (0.28..=0.42).contains(&cy(word))
                && crate::ocr_norm::normalize_text(&word.text) == "奖励已发送至收件箱")
    }

    // Only the inbox receipt has a known optional central ×1. Keep every
    // other label and quantity significant, including multi-button dialogs.
    fn footer_notice_text(obs: &Observation) -> String {
        if Self::focused_inbox_receipt(obs) {
            return "活动奖励奖励已发送至收件箱OK".into();
        }
        // Compare the modal, not the performance overlay or background cards.
        // Only the stability key is cropped. Safety still sees the complete frame.
        let text = if matches!(obs.popup_buttons.as_slice(), [b] if b.is_confirm)
            && verified_footer_notice(obs) && !obs.contains_joined("取消")
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
        {
            let mut body = String::new();
            for word in crate::perception::grouped_lines(&obs.words).into_iter().flatten() {
                if cy(word) >= 0.14 && (0.18..=0.82).contains(&cx(word)) {
                    body.push_str(&word.text);
                }
            }
            crate::ocr_norm::normalize_text(&body)
        } else {
            obs.normalized_joined().to_owned()
        };
        if text == "活动中心奖励奖励已发送至收件箱1OK"
            && matches!(obs.popup_buttons.as_slice(), [ok] if ok.label == "ok")
            && obs.words.iter().any(|w| w.text.trim() == "×1"
                && (0.42..=0.58).contains(&cx(w)) && (0.48..=0.68).contains(&cy(w)))
        {
            return "活动中心奖励奖励已发送至收件箱OK".into();
        }
        text
    }

    fn footer_notice_key(obs: &Observation) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        Self::footer_notice_text(obs).hash(&mut hasher);
        for button in &obs.popup_buttons {
            button.label.hash(&mut hasher);
        }
        hasher.finish()
    }

    fn popup_direction(action: &BotAction) -> bool {
        matches!(action.inner(), BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
    }

    fn handle_popup(&mut self, obs: &Observation) -> BotAction {
        self.handle_popup_with_page(obs, None)
    }

    fn handle_popup_with_page(&mut self, obs: &Observation, raw_page: Option<WkScreen>) -> BotAction {
        use crate::popup_brain::VERIFIED_POPUP_RECHECK_MS;
        if self.popup_focus_wait.as_ref().is_some_and(|state| state.since.elapsed() >= Duration::from_secs(8)) {
            self.popup_focus_wait = None;
            self.stop_requested = true;
            let note = "每周活动：弹窗焦点未确认，已停止，未继续按键";
            self.stop_reason = Some(note.into());
            self.logs.push(note.into());
            return BotAction::Nothing;
        }
        let (action, requires_multiple) = Self::ordinary_popup_choice(obs,
            self.popup_focus_wait.as_ref().is_some_and(|state| state.requires_multiple));
        if action.is_confirm() {
            self.popup_focus_wait = None;
            let id = WeeklyPopupId::classify(raw_page.unwrap_or_else(|| classify_weekly(obs)), obs);
            self.popup_submitted = Some(WeeklyPopupSubmission {
                id,
                title: Self::popup_title_fingerprint(obs),
                home_notice: false,
                next_notice: None,
                receipt_last_a_at: None,
                receipt_retries: 0,
                escape_candidate: None,
                escape_used: false,
                footer_retry: id.footer_notice.then(|| (Self::footer_notice_key(obs), Instant::now(), false)),
                requires_multiple,
                since: Instant::now(),
                stage: PopupRetryStage::FirstA,
            });
        } else if !obs.evidence_stale && !obs.mostly_black {
            let state = self.popup_focus_wait.get_or_insert_with(|| PopupFocusWait {
                since: Instant::now(), requires_multiple: false, moves: 0, last_move: None,
            });
            state.requires_multiple |= requires_multiple;
            if Self::popup_direction(&action) {
                if state.moves >= 2 || state.last_move.is_some_and(|at| at.elapsed() < Duration::from_millis(700)) {
                    return BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
                }
                state.moves += 1;
                state.last_move = Some(Instant::now());
            }
        }
        action
    }

    fn verify_slot_entry(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        let started = self.slot_submitted?;
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if fresh && (wk == WkScreen::EventIntro || is_intro_destination(wk) || verified_footer_notice(obs)) {
            self.slot_submitted = None;
            return None;
        }
        if fresh && wk == WkScreen::EventsList && started.elapsed() >= Duration::from_millis(2800) {
            if self.final_card_submitted {
                self.slot_submitted = None;
                return Some(self.stop_last_card("最后一张活动卡按 A 后未进入详情，未重复进入"));
            }
            // Count returns only after an A was sent and its wait elapsed.
            self.slot_entry_return_verified = true;
            self.slot_submitted = None;
            return None;
        }
        if started.elapsed() >= Duration::from_secs(8) {
            self.slot_submitted = None;
            self.stop_requested = true;
            self.stop_reason = Some("每周活动：进卡后没有确认到下一页，未重按 A/B".into());
            return Some(BotAction::Nothing);
        }
        Some(BotAction::Wait(crate::popup_brain::VERIFIED_POPUP_RECHECK_MS))
    }

    fn popup_destination(previous: WeeklyPopupId, wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        if wk == WkScreen::RewardTrack { return true; }
        let now = WeeklyPopupId::classify(wk, obs);
        let consistent_change = now.is_known()
            && if wk == WkScreen::EntryPopup {
                // The generic class may just mean the current modal lost its title.
                // Only a distinct, positively verified subtype proves a transition.
                (now.setup_notice && !previous.setup_notice)
                    || (now.activity_points_award && !previous.activity_points_award)
                    || (now.footer_notice && !previous.footer_notice)
            } else {
                now.screen != previous.screen
            };
        let main_page = matches!(wk, WkScreen::EventsList | WkScreen::EventIntro | WkScreen::ChallengeList
            | WkScreen::EventHome | WkScreen::EventSettings | WkScreen::EventDifficulty
            | WkScreen::RegionSelect | WkScreen::TeamSelect | WkScreen::TeamEffortHome
            | WkScreen::SquadLineupEdit | WkScreen::AutoConfigOptions)
            || matches!(ml, MenuScreen::MainMenu | MenuScreen::MatchHub | MenuScreen::MatchStartPage
                | MenuScreen::InMatch | MenuScreen::FullTime);
        let still_overlay = obs.probes.unlabelled_popup_button || obs.probes.dialog_panel_on_black
            || obs.popup_buttons.iter().any(|b| b.is_confirm
                && (0.32..=0.68).contains(&b.center_x) && (0.32..=0.96).contains(&b.center_y));
        consistent_change || (main_page && (!still_overlay || is_event_difficulty_confirm_popup(obs)))
    }

    fn pending_popup_destination(previous: WeeklyPopupSubmission, wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        // A dimmed home is not a destination if the receipt title or a
        // centered confirm control is still visible, even with missing OCR.
        if previous.id.activity_points_award && wk == WkScreen::EventHome
            && (activity_points_receipt_title(obs).is_some()
                || obs.detects.iter().any(|d| d.c == 2 && d.s >= 0.45
                    && (0.35..=0.65).contains(&(d.x + d.w / 2.0))
                    && (0.64..=0.86).contains(&(d.y + d.h / 2.0))))
        {
            return false;
        }
        Self::popup_destination(previous.id, wk, ml, obs)
    }

    // The pending popup owns input, so the shared unknown-page recovery is
    // suspended here. Only probe a different, stable page with a visible hint.
    fn unknown_exit(obs: &Observation, previous: WeeklyPopupSubmission) -> Option<bool> {
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
            || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
            || obs.probes.weekly_footer_unlabelled_button || previous.requires_multiple
            || obs.contains_any(&["购买", "付款", "消耗", "兑换", "取消", "删除", "放弃", "退出",
                "换人", "使用物品", "使用的物品", "覆盖", "结束比赛", "重新开始", "活动设置",
                "前往比赛", "比赛计划", "获得的活动积分", "前进步数", "赛事等级"])
            || crate::post_match::is_popup(obs)
        {
            return None;
        }
        if let [button] = obs.popup_buttons.as_slice() {
            let title = Self::popup_title_fingerprint(obs)?;
            return (button.is_confirm && matches!(button.label.as_str(), "ok" | "确认" | "确定" | "confirm")
                && (0.35..=0.65).contains(&button.center_x) && (0.52..=0.94).contains(&button.center_y)
                && (button.luma >= crate::popup_brain::FOCUSED_BUTTON_LUMA
                    || button.accent >= crate::popup_brain::FOCUSED_ACCENT_SHARE)
                && previous.title.is_some_and(|old| old != title)
                && !previous.id.activity_points_award && !previous.id.footer_notice).then_some(true);
        }
        if !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
            || obs.words.len() < 2 || obs.contains_any(&["确认", "确定", "OK"])
        {
            return None;
        }
        let hint = |label, left, right| crate::perception::find_local_label(&obs.words, label, |w| {
            (left..=right).contains(&cx(w)) && (0.87..=0.99).contains(&cy(w))
        }).is_some();
        if hint("下一步", 0.78, 0.98) || hint("继续", 0.78, 0.98) {
            return obs.probes.blue_advance_button.then_some(true);
        }
        (hint("返回", 0.02, 0.25) && !obs.probes.blue_advance_button
            && !obs.contains_any(&["下一步", "继续", "选择", "进入"])).then_some(false)
    }

    fn verify_popup_submission(
        &mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation,
    ) -> Option<BotAction> {
        use crate::popup_brain::VERIFIED_POPUP_RECHECK_MS;
        let mut previous = self.popup_submitted?;
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if fresh && Self::pending_popup_destination(previous, wk, ml, obs) {
            self.popup_submitted = None;
            return None;
        }
        // Two different notices can use the same class and button coordinates.
        // A single changed OCR result is not a transition. A second matching
        // fresh read hands control to the new prompt, including its own focus.
        let next = if fresh && wk == WkScreen::EntryPopup && !is_verified_activity_points_award(obs)
            && (verified_footer_notice(obs) || verified_home_notice(obs))
            && (!previous.requires_multiple || obs.popup_buttons.len() > 1)
        {
            Self::popup_title_fingerprint(obs).filter(|key| previous.title.is_some_and(|old| old != *key))
        } else { None };
        if next.is_some() && previous.next_notice == next {
            self.popup_submitted = None;
            self.footer_stall = None;
            self.seq.clear();
            self.seq_screen = None;
            self.logs.push("[周活动] 新提示已出现，按当前按钮继续".into());
            let action = self.handle_popup_with_page(obs, Some(wk));
            if let Some(current) = &mut self.popup_submitted { current.home_notice = verified_home_notice(obs); }
            return Some(action);
        }
        previous.next_notice = next;
        self.popup_submitted = Some(previous);
        let age = previous.since.elapsed();
        if age >= Duration::from_secs(8) {
            self.popup_submitted = None;
            self.stop_requested = true;
            self.stop_reason = Some("每周活动：弹窗未核验到下一页，已停止继续按键".into());
            return Some(BotAction::Nothing);
        }
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if next.is_some() { return Some(wait); }
        // The points receipt owns its own retries before generic recovery.
        // Keep the original deadline, and never send a direction or B here.
        if previous.id.activity_points_award {
            const MAX_RETRIES: u8 = 3;
            const RETRY_INTERVAL: Duration = Duration::from_secs(2);
            if previous.receipt_retries >= MAX_RETRIES || !fresh
                || wk != WkScreen::EntryPopup || !is_verified_activity_points_award(obs)
            {
                return Some(wait);
            }
            let now = Instant::now();
            if now.saturating_duration_since(previous.receipt_last_a_at.unwrap_or(previous.since)) < RETRY_INTERVAL {
                return Some(wait);
            }
            previous.receipt_retries += 1;
            previous.receipt_last_a_at = Some(now);
            self.logs.push(format!("[周活动] 活动积分弹窗未关闭，核验标题和唯一高亮 OK 后补按 A（{}/{}）",
                previous.receipt_retries, MAX_RETRIES));
            self.popup_submitted = Some(previous);
            return Some(BotAction::Confirm);
        }
        if previous.home_notice {
            if fresh && wk == WkScreen::EntryPopup && verified_home_notice(obs)
                && previous.title.is_some() && previous.title == Self::popup_title_fingerprint(obs)
                && previous.receipt_retries < 2
                && previous.receipt_last_a_at.unwrap_or(previous.since).elapsed() >= Duration::from_secs(2)
            {
                previous.receipt_retries += 1;
                previous.receipt_last_a_at = Some(Instant::now());
                self.popup_submitted = Some(previous);
                self.logs.push("[周活动] 主页提示仍在，复核唯一确认按钮 后补按 A".into());
                return Some(BotAction::Confirm);
            }
            return Some(wait);
        }
        if previous.escape_used { return Some(wait); }
        let candidate = if wk == WkScreen::None && matches!(ml, MenuScreen::Unknown | MenuScreen::HasConfirm)
            && (Duration::from_secs(2)..Duration::from_secs(6)).contains(&age)
        {
            Self::unknown_exit(obs, previous)
        } else { None };
        if let Some(confirm) = candidate {
            let key = Self::footer_notice_key(obs);
            if let Some((_, _, since)) = previous.escape_candidate
                .filter(|(old, old_confirm, _)| *old == key && *old_confirm == confirm)
            {
                if since.elapsed() >= Duration::from_millis(650) {
                    self.popup_submitted = Some(WeeklyPopupSubmission { escape_used: true, ..previous });
                    let action = if confirm { BotAction::Confirm } else { BotAction::Back };
                    self.logs.push(format!("[周活动] 弹窗后页面未知，复核按钮后尝试一次 {action:?}"));
                    return Some(action.with_wait(650));
                }
            } else {
                self.popup_submitted = Some(WeeklyPopupSubmission {
                    escape_candidate: Some((key, confirm, Instant::now())), ..previous
                });
            }
            return Some(wait);
        }
        if previous.escape_candidate.is_some() {
            previous.escape_candidate = None;
            self.popup_submitted = Some(previous);
        }
        if previous.id.footer_notice {
            let Some((key, last_a, moved)) = previous.footer_retry else { return Some(wait); };
            if !fresh || !verified_footer_notice(obs) || wk != WkScreen::EntryPopup
                || last_a.elapsed() < Duration::from_secs(2) || key != Self::footer_notice_key(obs)
            {
                return Some(wait);
            }
            let stage = match previous.stage {
                PopupRetryStage::FirstA => PopupRetryStage::SecondA,
                PopupRetryStage::SecondA => PopupRetryStage::ThirdA,
                _ => return Some(wait),
            };
            let (action, _) = Self::ordinary_popup_choice(obs, previous.requires_multiple);
            if !moved && Self::popup_direction(&action) {
                self.popup_submitted = Some(WeeklyPopupSubmission {
                    footer_retry: Some((key, last_a, true)), ..previous
                });
                return Some(action);
            }
            if !action.is_confirm() { return Some(wait); }
            self.popup_submitted = Some(WeeklyPopupSubmission {
                stage, footer_retry: Some((key, Instant::now(), false)), ..previous
            });
            self.logs.push("[周活动] 同一确认弹窗仍未关闭，复核确认项后补按 A（间隔至少 2 秒）".into());
            return Some(BotAction::Confirm);
        }
        let settle = if matches!(previous.stage, PopupRetryStage::AfterMove { .. }) { 250 } else { 700 };
        if !fresh || age < Duration::from_millis(settle) || !previous.id.is_known()
            || previous.title.is_none() || previous.title != Self::popup_title_fingerprint(obs)
            || previous.id != WeeklyPopupId::classify(wk, obs)
        {
            return Some(wait);
        }
        let (choice, _) = Self::ordinary_popup_choice(obs, previous.requires_multiple);
        let confirm = choice.is_confirm();
        let direction = Self::popup_direction(&choice);
        let (stage, action) = match previous.stage {
            PopupRetryStage::FirstA if confirm => (PopupRetryStage::SecondA, choice),
            PopupRetryStage::FirstA | PopupRetryStage::SecondA if direction => {
                (PopupRetryStage::AfterMove { corrected: false }, choice)
            }
            PopupRetryStage::SecondA if confirm => {
                // A harmless directional probe on this verified popup, never
                // queue A on the old focus. Correct only once if it moves.
                (PopupRetryStage::AfterMove { corrected: false }, BotAction::DpadUp)
            }
            PopupRetryStage::AfterMove { .. } if confirm => (PopupRetryStage::ThirdA, choice),
            PopupRetryStage::AfterMove { corrected: false } if direction => {
                (PopupRetryStage::AfterMove { corrected: true }, choice)
            }
            PopupRetryStage::ThirdA if confirm || direction => (PopupRetryStage::Returned, BotAction::Back),
            _ => return Some(wait),
        };
        self.popup_submitted = Some(WeeklyPopupSubmission { stage, since: Instant::now(), ..previous });
        self.logs.push(format!("[周活动] 同一弹窗未推进，执行有限恢复动作：{action:?}"));
        Some(action)
    }

    fn note_entry_state(&mut self, state: EntryLogState, message: &str) {
        if self.entry_log_state != Some(state) {
            self.logs.push(format!("[每周活动] 活动介绍页：{message}"));
            self.entry_log_state = Some(state);
        }
    }

    fn reset_intro_entry(&mut self) {
        self.intro_moves = 0;
        self.intro_submissions = 0;
        self.intro_pending = None;
        self.intro_back_pending = None;
    }

    fn stop_intro_entry(&mut self, reason: &str) -> BotAction {
        self.stop_requested = true;
        let note = format!("每周活动介绍页：{reason}，已停止，未继续按键");
        self.logs.push(format!("[每周活动] {note}"));
        self.stop_reason = Some(note);
        self.intro_pending = None;
        self.intro_back_pending = None;
        BotAction::Nothing
    }

    fn press_intro_enter(&mut self, obs: &Observation) -> BotAction {
        use crate::probes::WeeklyIntroFocus;
        if obs.evidence_stale || obs.mostly_black {
            return BotAction::Wait(250);
        }
        let focus = obs.probes.weekly_intro_focus;
        if focus == WeeklyIntroFocus::Detail {
            if self.intro_moves >= 2 {
                return self.stop_intro_entry("焦点仍在「详情」");
            }
            self.intro_moves += 1;
            self.note_entry_state(EntryLogState::DetailsFocused, "焦点在「详情」，先上移，再看焦点");
            return BotAction::DpadUp;
        }
        if self.intro_submissions >= 2
            || (self.intro_submissions > 0 && focus != WeeklyIntroFocus::Enter)
        {
            return self.stop_intro_entry("按 A 后未识别到下一页");
        }
        self.intro_submissions += 1;
        self.intro_pending = Some((Instant::now(), false));
        if focus == WeeklyIntroFocus::Enter {
            self.note_entry_state(EntryLogState::EnterFocused, "已识别「进入」高亮，按 A 后观察下一页");
        } else {
            self.note_entry_state(EntryLogState::FocusUnclear, "介绍页已识别，焦点不明确，试按一次 A");
        }
        BotAction::Confirm.with_wait(INTRO_RECHECK_MS)
    }

    // Known destinations can proceed immediately. A weak/blank frame is not a
    // wrong destination. Keep the old settling budget before retrying.
    fn verify_intro_entry(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        let fresh = !obs.evidence_stale && !obs.mostly_black;
        if let Some(started) = self.intro_back_pending {
            if fresh && matches!(wk, WkScreen::EventIntro | WkScreen::EventsList) {
                self.intro_back_pending = None;
                return None;
            }
            if started.elapsed() >= Duration::from_secs(6) {
                return Some(self.stop_intro_entry("按 B 后未确认返回"));
            }
            return Some(BotAction::Wait(250));
        }
        let (started, detail_seen) = self.intro_pending?;
        let age = started.elapsed();
        if fresh && is_intro_destination(wk) {
            self.reset_intro_entry();
            return None;
        }
        if fresh && wk == WkScreen::None && is_intro_detail_panel(obs) {
            if detail_seen && age >= Duration::from_millis(650) {
                self.intro_pending = None;
                self.intro_back_pending = Some(Instant::now());
                return Some(self.close_intro_details());
            }
            self.intro_pending = Some((started, true));
        } else {
            self.intro_pending = Some((started, false));
        }
        if fresh && age >= Duration::from_millis(2500)
            && matches!(wk, WkScreen::EventIntro | WkScreen::EventsList)
        {
            self.intro_pending = None;
            return None;
        }
        if age >= Duration::from_secs(8) {
            return Some(self.stop_intro_entry("按 A 后未确认到达下一页"));
        }
        Some(BotAction::Wait(250))
    }

    fn close_intro_details(&mut self) -> BotAction {
        self.logs.push("[周活动] 确认是活动说明页，按 B 关闭并重新确认「进入」焦点".into());
        BotAction::Back.with_wait(2200)
    }

    /// 活动已完成 → 拉黑槽位并返回列表换下一个（C# `RetireCompletedEventAsync`）。
    fn retire_completed_event(&mut self) -> BotAction {
        self.done_slots.insert(self.slot_index);
        if self.slot_index == 3 {
            self.final_card_waits = 0;
        }
        self.logs.push(format!(
            "[周活动] 槽位 {} 主要奖励/活动已完成，B 返回活动列表换下一个",
            self.slot_index
        ));
        self.set_phase(WkPhase::Retreating);
        BotAction::Back
    }

    /// 比赛计划失效修复：放弃，回到开赛准备（C# `AbandonPlanFixAsync`）。
    fn abandon_plan_fix(&mut self) -> BotAction {
        self.plan_step = PlanStep::Waiting;
        self.set_phase(WkPhase::LaunchReady);
        BotAction::Back
    }

    /// 比赛计划修复总调度（C# `HandleMatchPlanFixAsync` + `PlanStep` 分派）。
    fn handle_match_plan_fix(&mut self, wk: WkScreen, obs: &Observation) -> BotAction {
        // 弹窗优先清掉。
        if matches!(
            wk,
            WkScreen::EntryPopup | WkScreen::ChallengeUnlockPopup | WkScreen::MatchPlanInvalidPopup
        ) {
            self.plan_attempts += 1;
            if self.plan_attempts > 8 {
                return self.abandon_plan_fix();
            }
            return self.handle_popup(obs);
        }
        match self.plan_step {
            PlanStep::Waiting => {
                if wk == WkScreen::SquadLineupEdit {
                    self.plan_step = PlanStep::Lineup;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::AutoConfigOptions {
                    self.plan_step = PlanStep::Options;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::TeamEffortHome {
                    // 底栏 Y 打开比赛计划（C# BeginMatchPlanFixAsync）。
                    self.plan_step = PlanStep::Open;
                    self.plan_attempts = 0;
                    return BotAction::PressY;
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 8 {
                    return self.abandon_plan_fix();
                }
                BotAction::Wait(1200)
            }
            PlanStep::Open => {
                // Y 已按：等比赛计划页/弹窗出现。
                self.plan_attempts += 1;
                if self.plan_attempts > 4 {
                    return self.abandon_plan_fix();
                }
                self.plan_step = PlanStep::Waiting;
                BotAction::Wait(2000)
            }
            PlanStep::Lineup => {
                if wk == WkScreen::AutoConfigOptions {
                    self.plan_step = PlanStep::Options;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk == WkScreen::TeamEffortHome {
                    self.plan_step = PlanStep::Waiting;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                if wk != WkScreen::SquadLineupEdit {
                    self.plan_attempts += 1;
                    if self.plan_attempts > 8 {
                        return self.abandon_plan_fix();
                    }
                    return BotAction::Wait(1000);
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 16 {
                    return self.abandon_plan_fix();
                }
                match obs.probes.weekly_sidebar_focus {
                    Some(3) => {
                        self.seq.push(BotAction::Confirm);
                    }
                    Some(idx) if idx < 3 => {
                        self.seq.push_n(BotAction::DpadDown, (3 - idx) as usize);
                        self.seq.push(BotAction::Confirm);
                    }
                    _ => {
                        // 侧边栏焦点读不出：固定归位——
                        // 左×6 到侧边栏 → 上×5 回顶 → 下×4 到「自动配置球员」→ A。
                        self.seq.push_n(BotAction::DpadLeft, 6);
                        self.seq.push_n(BotAction::DpadUp, 5);
                        self.seq.push_n(BotAction::DpadDown, 4);
                        self.seq.push(BotAction::Confirm);
                    }
                }
                self.plan_step = PlanStep::Options;
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            PlanStep::Options => {
                if wk != WkScreen::AutoConfigOptions {
                    // 选项弹窗已关 → 退出修复。
                    self.plan_step = PlanStep::Exiting;
                    self.plan_attempts = 0;
                    return BotAction::Wait(900);
                }
                self.options_tries += 1;
                if self.options_tries > 5 {
                    return self.abandon_plan_fix();
                }
                // 「重视能力值」选项：下移一格选中后 A（首次），之后直接 A。
                // 保持在 PlanStep::Options，等下一帧确认弹窗已关闭再切 Exiting，避免 Exiting 误按 B 取消。
                if self.options_tries == 1 {
                    self.seq.push(BotAction::DpadDown);
                    self.seq.push(BotAction::Confirm);
                } else {
                    self.seq.push(BotAction::Confirm);
                }
                self.seq.next().unwrap_or(BotAction::Nothing)
            }
            PlanStep::Exiting => {
                if wk == WkScreen::TeamEffortHome {
                    self.plan_step = PlanStep::Waiting;
                    self.set_phase(WkPhase::LaunchReady);
                    return BotAction::Wait(900);
                }
                self.plan_attempts += 1;
                if self.plan_attempts > 4 {
                    return self.abandon_plan_fix();
                }
                BotAction::Back
            }
        }
    }

    fn reset_hub_position(&mut self) {
        self.hub_moves = 0;
        self.hub_focus_wait_since = None;
    }

    fn stop_unverified_hub_focus(&mut self, note: &str) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(note.into());
        self.logs.push(format!("[周活动] {note}"));
        BotAction::Nothing
    }

    fn wait_for_hub_focus(&mut self) -> BotAction {
        let since = self.hub_focus_wait_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(4) {
            return self.stop_unverified_hub_focus("活动入口焦点未确认，已停止，未继续按键");
        }
        BotAction::Wait(180)
    }

    /// Flow 阶段（菜单导航）。
    /// 返回 `Some(action)` = 已接管本轮，`None` = 交通用流程。
    fn handle_flow(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
        home_verified: bool,
    ) -> Option<BotAction> {
        let wk_handled: Option<BotAction> = match wk {
            WkScreen::EventsList => {
                self.hub_step = 0;
                self.clear_challenge_scan();
                Some(self.enter_next_event(obs, cfg))
            }
            WkScreen::None if is_intro_detail_panel(obs) => Some(self.close_intro_details()),
            WkScreen::EventIntro => {
                if self.done_slots.contains(&self.slot_index) {
                    self.blacklist_escape += 1;
                    if self.blacklist_escape > 3 {
                        self.slot_index += 1;
                        self.blacklist_escape = 0;
                        self.set_phase(WkPhase::Flow);
                        return Some(BotAction::Wait(800));
                    }
                    return Some(BotAction::Back);
                }
                self.hub_step = 0;
                self.blacklist_escape = 0;
                self.set_phase(WkPhase::IntroPopups);
                Some(self.press_intro_enter(obs))
            }
            WkScreen::EventHome | WkScreen::TeamEffortHome => {
                self.hub_step = 0;
                if !home_verified {
                    self.note_decision("weekly_home_unstable", "周活动主页",
                        "已识别活动主页，正在等待下一帧确认仍是同一种活动主页。");
                    return Some(BotAction::Wait(800));
                }
                self.set_phase(WkPhase::AtHome);
                self.note_decision("weekly_home_verified", "周活动主页",
                    "已连续识别活动主页，下一步复核活动状态。");
                Some(BotAction::Wait(600))
            }
            WkScreen::EventSettings => {
                self.hub_step = 0;
                self.set_phase(WkPhase::Settings);
                Some(BotAction::Wait(800))
            }
            WkScreen::ChallengeList => {
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup => Some(self.handle_popup(obs)),
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                Some(self.handle_popup(obs))
            }
            // 赛事等级整页在阶段分派前接管。
            WkScreen::EventDifficulty => None,
            WkScreen::MatchHistory | WkScreen::AdvicePanel => Some(BotAction::Back),
            WkScreen::TeamConfirm => Some(self.handle_popup(obs)),
            WkScreen::RegionSelect | WkScreen::TeamSelect => {
                self.set_phase(WkPhase::IntroPopups);
                Some(BotAction::Wait(400))
            }
            WkScreen::SquadLineupEdit | WkScreen::AutoConfigOptions => {
                self.set_phase(WkPhase::MatchPlanSetup);
                Some(BotAction::Wait(400))
            }
            // RewardTrack is handled before phase dispatch.
            WkScreen::RewardTrack | WkScreen::None => None,
        };
        if let Some(a) = wk_handled {
            return Some(a);
        }
        match ml {
            MenuScreen::MainMenu => {
                Some(self.seq.enter_match_from_main_menu(obs))
            }
            MenuScreen::MatchHub => {
                // Confirmation owns its own wait. Never start scanning other
                // cards when the verified Activities A didn't advance.
                if self.hub_step != 0 {
                    return Some(self.stop_unverified_hub_focus("活动入口按 A 后仍停在比赛页，已停止"));
                }
                if obs.evidence_stale || obs.mostly_black || obs.hub_focus_needs_retry
                    || obs.focused_hub_slot.is_none() || obs.probes.unlabelled_popup_button
                    || !obs.popup_buttons.is_empty()
                {
                    return Some(self.wait_for_hub_focus());
                }
                if self.streak == 0 && self.hub_focus_wait_since.is_none() {
                    return Some(BotAction::Wait(500));
                }
                // Prefer the current physical gap. For an off-screen card,
                // the existing C title order may guide one move and re-read.
                let Some(plan) = crate::hub_tiles::plan_c_one_shot_move(
                    obs, obs.focused_hub_slot, "活动",
                ) else {
                    return Some(self.wait_for_hub_focus());
                };
                if plan.target_visible && plan.delta == 0
                    && plan.focused_title == "活动"
                    && obs.focused_hub_slot.is_some_and(|slot|
                        crate::hub_tiles::has_unique_activity_hub_title(obs, slot))
                {
                    self.reset_hub_position();
                    self.hub_step = 1;
                    self.logs.push("[周活动] 比赛页：焦点在「活动」磁贴，按 A 后核验页面".into());
                    self.hub_submitted = Some(Instant::now());
                    return Some(BotAction::Confirm);
                }
                if plan.delta == 0 {
                    return Some(self.wait_for_hub_focus());
                }
                if self.hub_moves >= 4 {
                    return Some(self.stop_unverified_hub_focus("活动入口多次移焦后未确认，已停止，未继续按键"));
                }
                self.hub_focus_wait_since = None;
                self.hub_moves += 1;
                let action = if plan.delta > 0 { BotAction::DpadRight } else { BotAction::DpadLeft };
                Some(action.with_wait(350))
            }
            MenuScreen::HasConfirm => None,
            _ => None,
        }
    }

    /// IntroPopups 阶段。
    fn handle_intro_popups(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        let wk_handled: Option<BotAction> = match wk {
            WkScreen::EventIntro => Some(self.press_intro_enter(obs)),
            WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup
            | WkScreen::ChallengeUnlockPopup => Some(self.handle_popup(obs)),
            WkScreen::ChallengeList => {
                self.logs.push("[每周活动] 入场成功：已识别挑战清单".into());
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventHome | WkScreen::TeamEffortHome => {
                self.logs.push("[每周活动] 入场成功：已识别活动主页".into());
                self.reset_intro_entry();
                self.set_phase(WkPhase::AtHome);
                Some(BotAction::Wait(600))
            }
            WkScreen::EventsList => {
                if !std::mem::take(&mut self.slot_entry_return_verified) {
                    self.seq.clear();
                    self.slot_press_queued = false;
                    self.set_phase(WkPhase::Flow);
                    return Some(BotAction::Wait(220));
                }
                if self.entry_retry_slot == Some(self.slot_index) {
                    self.entry_list_returns = self.entry_list_returns.saturating_add(1);
                    if self.entry_list_returns >= 3 {
                        let note = format!("周活动槽位 {} 连续 3 次入场未推进，已停止，避免反复进入同一活动", self.slot_index);
                        self.logs.push(format!("[周活动] {note}"));
                        self.stop_requested = true;
                        self.stop_reason = Some(note);
                        return Some(BotAction::Nothing);
                    }
                    self.logs.push(format!(
                        "[每周活动] 入场后仍返回活动列表：第 {} 张卡，准备重试（{}/3）",
                        self.slot_index + 1, self.entry_list_returns,
                    ));
                }
                self.set_phase(WkPhase::Flow);
                Some(BotAction::Wait(800))
            }
            WkScreen::RegionSelect | WkScreen::TeamSelect => {
                // 选择页：各按一次 Y 随机后直接 A 下一步（无确认键、不来回随机）。
                if !self.pick_random_pressed {
                    self.pick_random_pressed = true;
                    self.pick_same_frames = 0;
                    return Some(BotAction::PressY);
                }
                self.pick_same_frames += 1;
                if self.pick_same_frames < 2 {
                    return Some(BotAction::Wait(1400));
                }
                if self.pick_next_attempts < 3 {
                    self.pick_next_attempts += 1;
                    return Some(BotAction::Confirm);
                }
                self.pick_escapes += 1;
                if self.pick_escapes > 3 {
                    self.stop_requested = true;
                    self.stop_reason =
                        Some("周活动选项目录连续 4 次没能选中，已停止挂机".to_string());
                    return Some(BotAction::Nothing);
                }
                self.pick_random_pressed = false;
                self.pick_next_attempts = 0;
                Some(BotAction::Back)
            }
            WkScreen::TeamConfirm => Some(self.handle_popup(obs)),
            WkScreen::None if is_intro_detail_panel(obs) => Some(self.close_intro_details()),
            _ => None,
        };
        if let Some(a) = wk_handled {
            return Some(a);
        }
        // 已开赛（开赛链/比赛中/赛后弹窗链）：交通用流程。
        if matches!(
            ml,
            MenuScreen::MatchStartPage | MenuScreen::InMatch | MenuScreen::FullTime
        ) {
            return None;
        }
        if obs.contains_any(&["下一步", "OK", "确认", "进入"]) {
            return Some(self.handle_popup(obs));
        }
        self.attempts += 1;
        if self.attempts > 10 {
            self.logs.push("[每周活动] 等待入场超时：仍未识别到下一页，按 B 返回列表核验".into());
            self.entry_log_state = None;
            // Keep the pending-entry phase so an observed return counts toward its retry budget.
            self.attempts = 0;
            return Some(BotAction::Back.with_wait(2200));
        }
        self.note_entry_state(EntryLogState::WaitingForPage, "尚未识别到下一页，继续观察");
        Some(BotAction::Wait(1500))
    }

    /// AtHome 阶段。
    fn handle_at_home(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        match wk {
            WkScreen::TeamEffortHome => {
                if is_activity_completed(obs) {
                    return Some(self.retire_completed_event());
                }
                // 阵容挑战主页无积分/主要奖励栏：跳过活动设置核验直接开赛。
                self.set_phase(WkPhase::LaunchReady);
                Some(BotAction::Wait(400))
            }
            WkScreen::EventHome => {
                if is_main_reward_done(obs) {
                    return Some(self.review_reward(obs));
                }
                self.set_phase(WkPhase::Settings);
                self.note_decision("weekly_open_settings", "周活动主页", "准备打开活动设置复核难度和控制选项。");
                Some(BotAction::PressX)
            }
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                Some(self.handle_popup(obs))
            }
            WkScreen::ChallengeList => {
                self.set_phase(WkPhase::ChallengeList);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventSettings => {
                self.set_phase(WkPhase::Settings);
                Some(BotAction::Wait(800))
            }
            WkScreen::EventsList => {
                self.set_phase(WkPhase::Flow);
                Some(BotAction::Wait(800))
            }
            _ => None,
        }
    }

    /// 单场周活动「选择赛事等级」整页导航，独立于活动设置下拉状态。
    fn handle_event_difficulty(&mut self, obs: &Observation, wanted: &str, verify_timeout: Duration) -> BotAction {
        if obs.evidence_stale || obs.mostly_black {
            return BotAction::Wait(300);
        }
        if has_ocr_ok_button(obs) || obs.merged_words().iter().any(|w| {
            cy(w) < 0.85 && norm(&w.text).replace('0', "O").eq_ignore_ascii_case("OK")
        }) {
            self.difficulty_moves.clear();
            self.difficulty_modal_polls = 0;
            self.difficulty_modal_deadline = None;
            self.difficulty_modal_submitted = false;
            self.logs.push("[周活动] 选择赛事等级·说明弹窗 OK".to_string());
            return BotAction::Confirm.with_wait(2500);
        }
        if is_event_difficulty_confirm_popup(obs) {
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            let action = crate::popup_brain::PopupBrain::decide_verified_pair(obs, "进入", "取消", 2600);
            if action.is_confirm() && !self.difficulty_modal_submitted {
                self.difficulty_modal_submitted = true;
                self.difficulty_modal_polls = 0;
                self.difficulty_modal_deadline = None;
                self.logs.push("[周活动] 难度最终确认弹窗：「进入」高亮，按 A".into());
                return action;
            }
            let deadline = *self.difficulty_modal_deadline
                .get_or_insert_with(|| Instant::now() + verify_timeout);
            if Instant::now() >= deadline {
                self.stop_requested = true;
                self.stop_reason = Some(if self.difficulty_modal_submitted {
                    "赛事等级最终确认后未离开弹窗，已停止，未重复按 A".into()
                } else {
                    "未能确认赛事等级弹窗的「进入」焦点，已停止，未按 A".into()
                });
                return BotAction::Nothing;
            }
            self.difficulty_modal_polls += 1;
            return if self.difficulty_modal_submitted || self.difficulty_modal_polls % 2 == 0 {
                BotAction::Wait(450)
            } else {
                action
            };
        }
        self.difficulty_modal_polls = 0;
        self.difficulty_modal_deadline = None;
        self.difficulty_modal_submitted = false;

        let index = |difficulty| DIFFICULTIES.iter().position(|d| *d == difficulty);
        let Some(wanted_idx) = index(wanted) else {
            // 无效配置不触发「焦点兜底」，避免擅自开赛。
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            return BotAction::Wait(600);
        };
        let focus = obs.probes.weekly_difficulty_focus
            .and_then(|idx| DIFFICULTIES.get(usize::from(idx)).copied());
        let row = |difficulty| obs.words.iter().find(|w| cx(w) < 0.25 && word_contains(w, difficulty));
        let target = row(wanted);

        if focus == Some(wanted) && target.is_some() {
            self.difficulty_moves.clear();
            self.difficulty_attempts = 0;
            self.logs.push(format!("[周活动] 赛事等级已选「{wanted}」，A 确认"));
            self.difficulty_submit_deadline = Some(Instant::now() + verify_timeout);
            return BotAction::Confirm.with_wait(2400);
        }
        if let Some(a) = self.difficulty_moves.next() {
            return a;
        }
        self.difficulty_attempts += 1;
        if self.difficulty_attempts > 12 {
            self.difficulty_attempts = 0;
            self.stop_requested = true;
            self.stop_reason = Some(format!("未能核验目标赛事等级「{wanted}」，已停止，未确认其他档位"));
            return BotAction::Nothing;
        }

        if let (Some(target), Some(focused)) = (target, focus.and_then(row)) {
            let delta = cy(target) - cy(focused);
            // 两个难度名若被 OCR 合并到同一行，行距不可信，走下面按顺序单步重读。
            if delta.abs() >= 0.055 {
                let steps = (delta.abs() / 0.11).round_ties_even().clamp(1.0, 6.0) as usize;
                let (direction, label) = if delta > 0.0 {
                    (BotAction::DpadDown, "下")
                } else {
                    (BotAction::DpadUp, "上")
                };
                self.logs.push(format!("[周活动] 选择赛事等级：{} → {wanted}（{label}×{steps}）", focus.unwrap_or("未检出")));
                self.difficulty_moves.push_n(direction.clone(), steps - 1);
                self.difficulty_moves.push(direction.with_wait(1400));
                return self.difficulty_moves.next().unwrap_or(BotAction::Nothing);
            }
        }

        let direction_up = focus.and_then(index).map_or_else(
            || self.difficulty_attempts > 6,
            |from| wanted_idx < from,
        );
        let (direction, label) = if direction_up {
            (BotAction::DpadUp, "上")
        } else {
            (BotAction::DpadDown, "下")
        };
        self.logs.push(format!("[周活动] 选择赛事等级：目标「{wanted}」，焦点「{}」，{label}×1 滚动查找", focus.unwrap_or("未检出")));
        direction.with_wait(1200)
    }

    /// Settings 阶段：逐项核验修正（每轮最多一个动作），全部就绪 B 返回。
    /// 开关行号由右侧设置布局确定，区分普通活动和挑战卡。
    fn handle_settings(
        &mut self,
        wk: WkScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        if wk == WkScreen::EntryPopup {
            return Some(self.handle_popup(obs));
        }
        if wk != WkScreen::EventSettings {
            return None;
        }
        if obs.probes.weekly_dropdown_focus.is_some() {
            self.set_phase(WkPhase::LevelDropdown);
            return self.handle_level_dropdown(obs, cfg);
        }
        let settings = parse_activity_settings(obs);
        let wanted_level = &cfg.weekly.event_level;
        let pending_switch = settings.auto_control == Some(false)
            || settings.flexible_auto_control == Some(true);
        let challenge_settings = self.challenge_active.is_some()
            || (settings.level.is_none() && obs.contains_joined("完成的条件"));
        let ordinary_switch = !challenge_settings
            && (pending_switch || settings.auto_control.is_none() || settings.flexible_auto_control.is_none())
            && (settings.level.as_ref() == Some(wanted_level) || settings.level.is_none());
        if ordinary_switch {
            use crate::probes::WeeklySettingsRow::*;
            let focus = obs.probes.weekly_settings_focus;
            if obs.evidence_stale || obs.mostly_black { return Some(BotAction::Wait(220)); }
            let evidence = (focus, settings.auto_control, settings.flexible_auto_control);
            if self.settings_switch_evidence != Some(evidence) {
                self.settings_switch_evidence = Some(evidence);
                self.attempts = 0;
            }
            self.attempts += 1;
            if self.attempts > 6 {
                self.stop_requested = true;
                self.stop_reason = Some("周活动设置：未核验开关焦点或开关值，未继续开赛".into());
                return Some(BotAction::Nothing);
            }
            if !pending_switch || settings.auto_control.is_none() {
                self.note_decision("weekly_settings_switch_unread", "活动设置", "控制开关状态未读全，等待复核。");
                return Some(BotAction::Wait(600));
            }
            let Some((auto, flexible)) = activity_settings_switch_rows(obs, false) else {
                self.note_decision("weekly_settings_layout_unverified", "活动设置", "未确认控制开关的行位置。");
                return Some(BotAction::Wait(600));
            };
            let Some(current) = focus.and_then(|row| match row {
                Difficulty => Some(0),
                Team if auto == 2 => Some(1),
                Team => None,
                Auto => Some(auto),
                Flexible => Some(flexible),
            }) else {
                self.note_decision("weekly_settings_switch_focus_unverified", "活动设置", "未确认当前高亮行，暂不切换控制开关。");
                return Some(BotAction::Wait(600));
            };
            let target = if settings.auto_control == Some(false) { auto } else { flexible };
            return Some(match current.cmp(&target) {
                std::cmp::Ordering::Less => BotAction::DpadDown.with_wait(300),
                std::cmp::Ordering::Greater => BotAction::DpadUp.with_wait(300),
                std::cmp::Ordering::Equal => BotAction::Confirm.with_wait(650),
            });
        }
        let has_level_row = obs.contains_joined("赛事等级");
        if !challenge_settings && (has_level_row || settings.level.is_some())
            && settings.level.as_ref() != Some(wanted_level)
        {
            use crate::probes::WeeklySettingsRow::Difficulty;
            if obs.evidence_stale || obs.mostly_black {
                return Some(BotAction::Wait(220));
            }
            self.attempts += 1;
            if self.attempts > 6 || self.level_attempts >= 2 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("活动设置未能核验「{wanted_level}」或赛事等级焦点，未继续开赛"));
                return Some(BotAction::Nothing);
            }
            // The setting value and focus are independent evidence. Never
            // queue a blind top-reset or confirm an unknown focus.
            if settings.level.is_none() || !obs.probes.has_pixels
                || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
            {
                if settings.level.is_none() {
                    let detail = if obs.probes.weekly_settings_focus == Some(Difficulty) {
                        "已定位到赛事等级，但当前档位未读到。"
                    } else {
                        "当前赛事等级档位未读到。"
                    };
                    self.note_decision("weekly_settings_level_unread", "活动设置", detail);
                } else {
                    self.note_decision("weekly_settings_blocked", "活动设置", "像素证据不足或可能存在弹窗，未确认可操作的难度行。");
                }
                return Some(BotAction::Wait(600));
            }
            return Some(match obs.probes.weekly_settings_focus {
                Some(Difficulty) => {
                    self.level_attempts += 1;
                    self.set_phase(WkPhase::LevelDropdown);
                    self.note_decision("weekly_settings_open_difficulty", "活动设置",
                        "赛事等级行已高亮，当前档位与目标不符，准备按 A 打开下拉。");
                    BotAction::Confirm.with_wait(450)
                }
                Some(_) => {
                    self.note_decision("weekly_settings_move_to_difficulty", "活动设置", "焦点在其他设置行，准备向上移一格。");
                    BotAction::DpadUp.with_wait(400)
                }
                None => {
                    self.note_decision("weekly_settings_level_focus_unverified", "活动设置", "当前档位与目标不符，但高亮行未确认。");
                    BotAction::Wait(600)
                },
            });
        }
        self.attempts += 1;
        if self.attempts > 6 {
            self.set_phase(WkPhase::LaunchReady);
            return Some(BotAction::Back);
        }
        // 自动控制强制开，弹性自动控制强制关；先核对布局，再排原有按键。
        let auto_needs_change = settings.auto_control == Some(false);
        if auto_needs_change || settings.flexible_auto_control == Some(true) {
            if !challenge_settings { return Some(BotAction::Wait(600)); }
            let Some((auto_row, flexible_row)) = activity_settings_switch_rows(obs, self.challenge_active.is_some())
            else {
                return Some(BotAction::Wait(600));
            };
            let offset = if auto_needs_change { auto_row } else { flexible_row };
            self.seq.push_n(BotAction::DpadUp, 9);
            self.seq.push_n(BotAction::DpadDown, offset);
            self.seq.push(BotAction::Confirm);
            return self.seq.next();
        }
        // 有项读不出：保守等待，不盲按（挑战赛设置页没有「赛事等级」行，仅在页面含该词时才强检）。
        if (has_level_row && settings.level.is_none())
            || settings.auto_control.is_none()
            || settings.flexible_auto_control.is_none()
        {
            return Some(BotAction::Wait(600));
        }
        if settings.level.as_ref().is_some_and(|level| level != wanted_level) {
            self.stop_requested = true;
            self.stop_reason = Some(format!("活动设置未能选中「{wanted_level}」，未继续开赛"));
            return Some(BotAction::Nothing);
        }
        // 全部就绪：B 返回主页开赛。
        self.set_phase(WkPhase::LaunchReady);
        Some(BotAction::Back)
    }

    /// 下拉展开时保留已选档位，实际焦点可能在另一行。每帧只走一步。
    fn handle_level_dropdown(&mut self, obs: &Observation, cfg: &AppConfig) -> Option<BotAction> {
        let wanted = &cfg.weekly.event_level;
        if obs.evidence_stale || obs.mostly_black { return Some(BotAction::Wait(220)); }
        let options = if obs.probes.has_pixels {
            self.attempts += 1;
            if self.attempts > 12 {
                self.stop_requested = true;
                self.stop_reason = Some(format!("周活动设置：未能核验赛事等级下拉框或选中「{wanted}」"));
                return Some(BotAction::Nothing);
            }
            if classify_weekly(obs) != WkScreen::EventSettings || !obs.popup_buttons.is_empty()
                || obs.probes.unlabelled_popup_button
            {
                return Some(BotAction::Wait(300));
            }
            let Some(current) = obs.probes.weekly_dropdown_focus else {
                if obs.probes.weekly_settings_focus.is_some() && (self.dropdown_submitted || self.attempts >= 4) {
                    self.set_phase(WkPhase::Settings);
                }
                return Some(BotAction::Wait(300));
            };
            if self.dropdown_submitted { return Some(BotAction::Wait(300)); }
            let Some(target) = DIFFICULTIES.iter().position(|d| *d == wanted.as_str()) else {
                self.stop_requested = true;
                self.stop_reason = Some(format!("活动设置未识别目标档位「{wanted}」"));
                return Some(BotAction::Nothing);
            };
            return Some(match current.cmp(&target) {
                std::cmp::Ordering::Greater => BotAction::DpadUp.with_wait(300),
                std::cmp::Ordering::Less => BotAction::DpadDown.with_wait(300),
                std::cmp::Ordering::Equal => {
                    self.dropdown_submitted = true;
                    BotAction::Confirm.with_wait(450)
                }
            });
        } else {
            detect_difficulty_options(obs)
        };
        if options.is_empty() {
            self.set_phase(WkPhase::Settings);
            return Some(BotAction::Back);
        }
        // OCR may omit an earlier option. Its observed rank is not the physical row.
        if let Some(idx) = DIFFICULTIES.iter().position(|d| *d == wanted.as_str())
            .filter(|_| options.iter().any(|option| option == wanted))
        {
            self.seq.push_n(BotAction::DpadDown, idx);
            self.seq.push(BotAction::Confirm);
            self.set_phase(WkPhase::Settings);
            return self.seq.next();
        }
        self.set_phase(WkPhase::Settings);
        Some(BotAction::Back)
    }

    /// LaunchReady 阶段：A 前往比赛（焦点归位档位递增）。
    fn handle_launch_ready(
        &mut self,
        wk: WkScreen,
        ml: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        match wk {
            WkScreen::MatchPlanInvalidPopup => {
                self.set_phase(WkPhase::MatchPlanSetup);
                self.plan_step = PlanStep::Waiting;
                self.plan_attempts = 0;
                return Some(self.handle_popup(obs));
            }
            WkScreen::MatchHistory => {
                // A 落在比赛历史页：归位档位递增，B 退回主页再试。
                self.launch_nudge = (self.launch_nudge + 1).min(3);
                return Some(BotAction::Back);
            }
            WkScreen::AdvicePanel => {
                // A 落在建议上：归位第一档改用上×2。
                self.focus_miss_at_advice = true;
                self.launch_nudge = (self.launch_nudge + 1).min(3);
                return Some(BotAction::Back);
            }
            WkScreen::EventsList => {
                self.set_phase(WkPhase::Flow);
                return Some(BotAction::Wait(800));
            }
            WkScreen::TeamEffortHome | WkScreen::EventHome => {
                if wk == WkScreen::EventHome && is_main_reward_done(obs) {
                    return Some(self.review_reward(obs));
                }
                if wk == WkScreen::TeamEffortHome && is_activity_completed(obs)
                {
                    return Some(self.retire_completed_event());
                }
                if wk == WkScreen::TeamEffortHome && obs.probes.weekly_plan_badge {
                    self.plan_fix_attempts += 1;
                    if self.plan_fix_attempts > 3 {
                        self.stop_requested = true;
                        self.stop_reason =
                            Some("阵容挑战比赛计划连续 3 次自动修复失败，已停止挂机".to_string());
                        return Some(BotAction::Nothing);
                    }
                    self.set_phase(WkPhase::MatchPlanSetup);
                    self.plan_step = PlanStep::Waiting;
                    self.plan_attempts = 0;
                    return Some(BotAction::PressY);
                }
            }
            _ => return None,
        }
        // 已开赛（开赛链/比赛中/赛后弹窗链）：交通用流程，赛后回主页自动循环。
        if matches!(
            ml,
            MenuScreen::MatchStartPage | MenuScreen::InMatch | MenuScreen::FullTime
        ) {
            self.set_phase(WkPhase::Flow);
            self.launch_nudge = 0;
            return None;
        }
        self.attempts += 1;
        if self.attempts > 5 {
            self.set_phase(WkPhase::Flow);
            return Some(BotAction::Back);
        }
        // 开赛前的焦点归位档位：0=直接 A；1=上×1；2=左×2+上×2；3=左×4+上×6。
        // 建议面板实证后第一档改用上×2。
        if !Seq::current_menu(obs) {
            return Some(BotAction::Wait(350));
        }
        if self.launch_nudge == 0 && Self::launch_target(obs) {
            return Some(BotAction::Confirm);
        }
        let (left, up) = match self.launch_nudge {
            1 => (0, if self.focus_miss_at_advice { 2 } else { 1 }),
            2 => (2, 2),
            _ => (4, 6),
        };
        Some(self.seq.align_launch(left, up))
    }

    fn launch_target(obs: &Observation) -> bool {
        obs.contains_joined("前往比赛") && (!obs.probes.has_pixels || obs.probes.league_go_match_focused)
    }

    fn clear_challenge_scan(&mut self) {
        self.challenge_tried.clear();
        self.challenge_active = None;
        self.challenge_checked.clear();
        self.challenge_highest = 0;
        self.challenge_tail_probes = 0;
        self.challenge_probe = ChallengeProbe::Ready;
        self.challenge_right_scan_waits = None;
        self.challenge_right_tried = false;
    }

    fn challenge_probe_context(obs: &Observation) -> bool {
        !obs.evidence_stale
            && !obs.mostly_black
            && !obs.probes.dialog_panel_on_black
            && (obs.contains_joined("挑战清单") || challenge_list_visual_evidence(obs))
            && obs.contains_joined("返回")
            && !has_ocr_ok_button(obs)
    }

    fn challenge_first_focus(obs: &Observation) -> bool {
        Self::challenge_probe_context(obs)
            && obs.probes.weekly_challenge_first_focused
            && !obs.probes.weekly_challenge_locks[0]
            && !obs.probes.weekly_challenge_checks[0]
    }

    fn stop_challenge_probe(&mut self, reason: &str) -> BotAction {
        self.challenge_probe = ChallengeProbe::Consumed;
        self.stop_requested = true;
        self.stop_reason = Some(reason.into());
        BotAction::Nothing
    }

    fn challenge_destination(wk: WkScreen, ml: MenuScreen, obs: &Observation) -> bool {
        if wk == WkScreen::EventsList || ml == MenuScreen::MainMenu
            || (wk == WkScreen::EntryPopup && has_match_tab_row(obs))
        {
            return false;
        }
        is_challenge_card_home(obs) || matches!(wk,
            WkScreen::EventHome | WkScreen::EventSettings | WkScreen::EventDifficulty
            | WkScreen::RegionSelect | WkScreen::TeamSelect | WkScreen::TeamConfirm
            | WkScreen::TeamEffortHome | WkScreen::EntryPopup
            | WkScreen::PlayerCardRestrictPopup | WkScreen::ChallengeUnlockPopup)
            || (wk == WkScreen::None && ml == MenuScreen::DifficultyPage)
    }

    // Hold the action until a fresh page establishes the result. A generic
    // HasConfirm/LeaguePage classification is not evidence of a wrong page.
    fn verify_challenge_probe(
        &mut self, wk: WkScreen, ml: MenuScreen, obs: &Observation,
    ) -> Option<BotAction> {
        if self.challenge_probe == ChallengeProbe::BackSent {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后进入了错误页面，已尝试按 B 返回，未核验返回结果，已停止周活动"));
        }
        let ChallengeProbe::Awaiting { polls, wrong: previous_wrong } = self.challenge_probe else {
            return None;
        };
        if obs.evidence_stale || obs.mostly_black {
            return Some(BotAction::Wait(300));
        }
        if wk == WkScreen::EventsList || ml == MenuScreen::MainMenu
            || (wk == WkScreen::EntryPopup && has_match_tab_row(obs))
        {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后已离开挑战流程，已停止周活动，未重进同一活动"));
        }
        // Prioritize positive evidence of the actual destination. In particular
        // a card home can look like the list to the generic classifier.
        if Self::challenge_destination(wk, ml, obs)
        {
            self.challenge_probe = ChallengeProbe::Consumed;
            self.challenge_attempts = 0;
            self.logs.push("[周活动] 挑战卡：试按 A 后已确认进入挑战流程".into());
            if wk != WkScreen::EventDifficulty && ml != MenuScreen::DifficultyPage {
                // Let the normal flow route settings, challenge home, or a
                // confirmed popup/selection page. Don't synthesize a card ID.
                self.set_phase(WkPhase::Flow);
            }
            return None;
        }
        let wrong = (matches!(wk, WkScreen::EventIntro | WkScreen::AdvicePanel | WkScreen::MatchHistory)
            || (wk == WkScreen::None
                && (is_intro_detail_panel(obs) || looks_like_league_home(obs) || is_tournament_page(obs)
                    || classify_ai_ladder(obs) != AlScreen::None
                    || matches!(ml, MenuScreen::PointsPage | MenuScreen::ItemList))))
            .then_some((wk, ml));
        if wrong.is_some() && wrong == previous_wrong {
            self.challenge_probe = ChallengeProbe::BackSent;
            self.logs.push(format!("[周活动] 挑战卡：试按 A 后确认进入错误页面（{wk:?}/{ml:?}），按 B 返回"));
            return Some(BotAction::Back.with_wait(1200));
        }
        if polls >= 8 {
            return Some(self.stop_challenge_probe("挑战卡试按 A 后未确认进入，已停止周活动，未按 B 退回"));
        }
        self.challenge_probe = ChallengeProbe::Awaiting { polls: polls + 1, wrong };
        Some(BotAction::Wait(650))
    }

    /// ChallengeList 阶段：逐卡进卡，确认右侧没有更多卡后再退出。
    fn handle_challenge_list(&mut self, wk: WkScreen, obs: &Observation) -> Option<BotAction> {
        if matches!(
            wk,
            WkScreen::EventHome
                | WkScreen::EventSettings
                | WkScreen::EntryPopup
                | WkScreen::TeamEffortHome
                | WkScreen::EventIntro
                | WkScreen::RegionSelect
                | WkScreen::TeamSelect
                | WkScreen::PlayerCardRestrictPopup
        ) {
            if let Some(index) = self.challenge_pending.take() {
                self.challenge_tried.insert(index);
                self.challenge_active = Some(index);
            }
            self.challenge_entry_tries = 0;
            self.challenge_entry_waits = 0;
            self.challenge_attempts = 0;
        }
        match wk {
            WkScreen::EventHome => {
                self.set_phase(WkPhase::AtHome);
                return Some(BotAction::Wait(600));
            }
            WkScreen::EventSettings => {
                self.set_phase(WkPhase::Settings);
                return Some(BotAction::Wait(800));
            }
            WkScreen::EntryPopup
            | WkScreen::TeamEffortHome
            | WkScreen::EventIntro
            | WkScreen::RegionSelect
            | WkScreen::TeamSelect
            | WkScreen::PlayerCardRestrictPopup => {
                self.set_phase(WkPhase::Flow);
                return None;
            }
            WkScreen::EventsList => {
                self.challenge_pending = None;
                self.challenge_entry_tries = 0;
                self.challenge_entry_waits = 0;
                self.challenge_attempts = 0;
                self.clear_challenge_scan();
                self.set_phase(WkPhase::Flow);
                return Some(BotAction::Wait(800));
            }
            WkScreen::ChallengeUnlockPopup => {
                self.set_phase(WkPhase::ChallengeList);
                return Some(self.handle_popup(obs));
            }
            WkScreen::ChallengeList => {}
            _ => {
                self.challenge_attempts += 1;
                if self.challenge_attempts > 10 {
                    if let Some(index) = self.challenge_pending {
                        return Some(self.stop_unconfirmed_challenge(index));
                    }
                    self.set_phase(WkPhase::Flow);
                    return Some(BotAction::Wait(600));
                }
                return Some(BotAction::Wait(1200));
            }
        }
        let cards = scan_challenge_cards(obs);
        // If the completed left card is selected, try one reversible right
        // move to recover an unreadable second card. Never infer a card ID.
        let right_unread = !cards.iter().any(|card| card.slot == 1);
        if self.challenge_pending.is_none() && Self::challenge_probe_context(obs) {
            if let Some(waits) = self.challenge_right_scan_waits {
                if right_unread && obs.probes.weekly_challenge_second_focused
                    && !obs.probes.weekly_challenge_checks[1]
                    && !obs.probes.weekly_challenge_locks[1]
                {
                    self.challenge_right_scan_waits = None;
                    self.challenge_right_tried = true;
                    self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                    self.logs.push("[周活动] 挑战卡：右移后确认右卡高亮、无锁无勾，试按一次 A".into());
                    return Some(BotAction::Confirm);
                }
                if right_unread && waits < 3 {
                    self.challenge_right_scan_waits = Some(waits + 1);
                    return Some(BotAction::Wait(600));
                }
                self.challenge_right_scan_waits = None;
                self.challenge_right_tried = true;
            } else if !self.challenge_right_tried && right_unread
                && obs.probes.weekly_challenge_second_focused
                && obs.probes.weekly_challenge_checks[0]
                && !obs.probes.weekly_challenge_checks[1]
                && !obs.probes.weekly_challenge_locks[1]
            {
                self.challenge_right_tried = true;
                self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                self.logs.push("[周活动] 挑战卡：已完成左卡，右卡高亮、无锁无勾，试按一次 A".into());
                return Some(BotAction::Confirm);
            } else if !self.challenge_right_tried && right_unread
                && obs.probes.weekly_challenge_first_focused
                && obs.probes.weekly_challenge_second_visible
                && obs.probes.weekly_challenge_checks[0]
                && !obs.probes.weekly_challenge_checks[1]
                && !obs.probes.weekly_challenge_locks[1]
            {
                self.challenge_right_scan_waits = Some(0);
                return Some(BotAction::DpadRight.with_wait(650));
            }
        }
        if let Some(last) = cards.last() {
            if last.index > self.challenge_highest {
                self.challenge_highest = last.index;
                self.challenge_tail_probes = 0;
            }
        }
        self.challenge_checked
            .extend(cards.iter().filter(|card| card.checked).map(|card| card.index));
        if let Some(index) = self.challenge_pending {
            if self.challenge_entry_waits < 2 {
                self.challenge_entry_waits += 1;
                return Some(BotAction::Wait(800));
            }
            if self.challenge_entry_tries >= 3 {
                return Some(self.stop_unconfirmed_challenge(index));
            }
            if !cards.iter().any(|card| card.index == index) {
                if self.challenge_entry_waits < 4 {
                    self.challenge_entry_waits += 1;
                    return Some(BotAction::Wait(800));
                }
                return Some(self.stop_unconfirmed_challenge(index));
            }
        }
        // A missing first card is not the tail of the list. Card 02 may
        // still be readable and locked, as in the reported Tiny frames.
        let missing_first = self.challenge_pending.is_none()
            && self.challenge_tried.is_empty()
            && self.challenge_checked.is_empty()
            && !cards.iter().any(|card| card.index == 1)
            && (Self::challenge_first_focus(obs)
                || matches!(self.challenge_probe, ChallengeProbe::Homed(_))
                || !cards.iter().any(|card| !card.locked && !card.checked));
        if missing_first || cards.is_empty() {
            if obs.evidence_stale || obs.mostly_black {
                return Some(BotAction::Wait(300));
            }
            // A clearly highlighted, unlocked first visible card gives us
            // enough evidence to start returning left. Waiting for 01 here
            // does not change that safe move. Uncertain layouts keep the wait.
            if self.challenge_attempts < 3
                && self.challenge_probe == ChallengeProbe::Ready
                && !Self::challenge_first_focus(obs)
            {
                self.challenge_attempts += 1;
                return Some(BotAction::Wait(800));
            }
            if missing_first {
                match self.challenge_probe {
                    ChallengeProbe::Ready if Self::challenge_probe_context(obs) => {
                        self.challenge_probe = ChallengeProbe::Homed(0);
                        self.logs.push("[周活动] 挑战卡：编号未读全，左移归位后重新核验首卡".into());
                        self.seq.push_n(BotAction::DpadLeft, 6);
                        self.seq.push(BotAction::Wait(650));
                        return self.seq.next();
                    }
                    ChallengeProbe::Homed(_) if Self::challenge_first_focus(obs) => {
                        self.challenge_probe = ChallengeProbe::Awaiting { polls: 0, wrong: None };
                        self.logs.push("[周活动] 挑战卡：首卡白底高亮且无锁无勾，试按一次 A 并核验新页面".into());
                        return Some(BotAction::Confirm);
                    }
                    ChallengeProbe::Homed(polls) if polls < 2 => {
                        self.challenge_probe = ChallengeProbe::Homed(polls + 1);
                        return Some(BotAction::Wait(650));
                    }
                    _ => {}
                }
                return Some(self.stop_challenge_probe("挑战卡编号未读全，无法确认可进入的卡，已停止周活动，未退出重进"));
            }
        }
        let next = cards.iter().find(|card| {
            self.challenge_pending.map_or_else(
                || !card.locked && !card.checked && !self.challenge_tried.contains(&card.index),
                |index| card.index == index,
            )
        });
        let Some(card) = next else {
            if self.challenge_highest == 0 {
                return Some(self.stop_challenge_probe("挑战清单未取得可靠卡号，已停止周活动"));
            }
            if !cards.iter().any(|card| card.index == self.challenge_highest) {
                self.challenge_attempts += 1;
                if self.challenge_attempts <= 6 {
                    return Some(BotAction::Wait(800));
                }
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单卡号识别不稳定，无法确认是否已到末尾".into());
                return Some(BotAction::Nothing);
            }
            self.challenge_attempts = 0;
            if self.challenge_tail_probes < 2 {
                self.challenge_tail_probes += 1;
                self.seq.push_n(BotAction::DpadLeft, self.challenge_highest.max(6) as usize);
                // 从第一张移到已知末卡后，再向右探一格。
                self.seq.push_n(BotAction::DpadRight, self.challenge_highest as usize);
                self.seq.push(BotAction::Wait(800));
                return self.seq.next();
            }
            if !(1..=self.challenge_highest).all(|index| self.challenge_checked.contains(&index)) {
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单仍有锁定或未核实的卡片，已停止周活动".into());
                return Some(BotAction::Nothing);
            }
            if obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
                || has_ocr_ok_button(obs)
            {
                self.stop_requested = true;
                self.stop_reason = Some("挑战清单未取得可靠的新画面，无法确认完成".into());
                return Some(BotAction::Nothing);
            }
            if right_unread && (obs.probes.weekly_challenge_second_visible
                || obs.probes.weekly_challenge_second_focused
                || obs.probes.weekly_challenge_locks[1])
                && !obs.probes.weekly_challenge_checks[1]
            {
                self.stop_requested = true;
                self.stop_reason = Some("仍有可见挑战卡未核验，未标记活动完成".into());
                return Some(BotAction::Nothing);
            }
            self.done_slots.insert(self.slot_index);
            self.set_phase(WkPhase::ChallengeRetreat);
            return Some(BotAction::Back);
        };
        self.challenge_pending = Some(card.index);
        self.challenge_entry_tries += 1;
        self.challenge_entry_waits = 0;
        // 局部补读若在归位后认出 01，焦点仍在首卡时不用再左移六次。
        self.challenge_tail_probes = 0;
        if card.index == 1 && card.slot == 0
            && matches!(self.challenge_probe, ChallengeProbe::Homed(_))
            && Self::challenge_first_focus(obs)
        {
            self.challenge_probe = ChallengeProbe::Consumed;
            return Some(BotAction::Confirm);
        }
        // 卡号是全清单编号，滚屏后也从首卡按编号定位。
        self.seq.push_n(BotAction::DpadLeft, self.challenge_highest.max(6) as usize);
        self.seq.push_n(BotAction::DpadRight, (card.index - 1) as usize);
        self.seq.push(BotAction::Confirm);
        self.seq.next()
    }

    fn stop_unconfirmed_challenge(&mut self, index: i32) -> BotAction {
        self.stop_requested = true;
        self.stop_reason = Some(format!("未能确认已进入挑战卡 {index:02}，已停止周活动"));
        BotAction::Nothing
    }

    /// ChallengeRetreat 阶段。
    fn handle_challenge_retreat(&mut self, wk: WkScreen) -> Option<BotAction> {
        match wk {
            WkScreen::EventsList => {
                self.clear_challenge_scan();
                self.challenge_attempts = 0;
                self.set_phase(WkPhase::Flow);
                Some(BotAction::Wait(800))
            }
            _ => {
                self.attempts += 1;
                if self.attempts > 3 {
                    self.clear_challenge_scan();
                    self.challenge_attempts = 0;
                    self.set_phase(WkPhase::Flow);
                    return Some(BotAction::Wait(600));
                }
                Some(BotAction::Back)
            }
        }
    }

    /// Handoff 阶段：到中性页（主菜单/比赛页）后交出接力目标。
    /// C# `HandleHandoffAsync` 同款：确认框先 B 尝试取消，3 次后按 A（视为
    /// 确认退出）；其它页只管 B 退，8 次仍回不去也照样交班（目标模块自带 B 逃生）。
    /// 绝不在未知落点盲按 A——旧实现 3 次 Back 无果后直接 Confirm，落点页未知。
    fn handle_handoff(&mut self, ml: MenuScreen, obs: &Observation) -> Option<BotAction> {
        if self.handoff_done {
            return Some(BotAction::Nothing);
        }
        if matches!(ml, MenuScreen::MainMenu | MenuScreen::MatchHub) {
            // 活动列表的词会干扰目标模块的界面判定，绝不在列表上直接交班。
            return None;
        }
        if ml == MenuScreen::HasConfirm {
            // 返回途中的确认框：先 B 尝试取消，3 次后按 A（视为确认退出）。
            self.attempts += 1;
            if self.attempts <= 3 {
                return Some(BotAction::Back);
            }
            return Some(self.handle_popup(obs));
        }
        if has_ok_button(obs) {
            // 盖在已知页上的单键弹窗：按弹窗规则推进（有取消先上移再 A）。
            return Some(self.handle_popup(obs));
        }
        self.attempts += 1;
        if self.attempts > 8 {
            // 退出受阻也照样交班：目标模块自带 B 逃生，绝不停在原地。
            self.handoff_force = true;
            return Some(BotAction::Nothing);
        }
        Some(BotAction::Back)
    }
}

impl Default for WeeklyScenario {
    fn default() -> Self {
        Self::new()
    }
}

impl Scenario for WeeklyScenario {
    fn menu_wait_reason(&self, obs: &Observation) -> Option<&'static str> {
        if !self.seq.is_empty() || self.hub_submitted.is_some() { return None; }
        match (self.phase, classify_weekly(obs)) {
            (WkPhase::Flow, WkScreen::EventsList) => Some("周活动列表定位"),
            (WkPhase::Flow, WkScreen::None) if matches!(classify_menu(obs), MenuScreen::MainMenu | MenuScreen::MatchHub) => Some("周活动入口定位"),
            (WkPhase::AtHome | WkPhase::LaunchReady, WkScreen::EventHome) => Some("周活动主页定位"),
            (WkPhase::Settings, WkScreen::EventSettings) => Some("周活动设置定位"),
            _ => None,
        }
    }

    fn prepare_hub_return(&mut self) -> bool {
        if self.phase != WkPhase::Flow || self.hub_submitted.is_some() || self.hub_step != 0
            || self.hub_focus_wait_since.is_some() || self.hub_moves > 0
        {
            return false;
        }
        self.hub_step = 0;
        self.hub_entry_rounds = 0;
        self.reset_hub_position();
        self.seq.clear();
        true
    }

    fn discard_frame_review(&mut self) { self.reward = Default::default(); }
    fn needs_frame_review(&self) -> bool { self.reward.pending() }

    fn review_frame(&mut self, obs: &Observation, fresh: bool,
        read: &mut dyn FnMut([f32; 4]) -> Option<String>) {
        if self.reward.check(obs, self.slot_index, fresh, read) {
            self.stop_requested = true;
            self.stop_reason = Some("周活动奖励金额复核冲突 3 次，已停止操作，请检查奖励栏".into());
        }
    }

    fn ui_ocr_request(&self, obs: &Observation, cfg: &AppConfig) -> Option<crate::ui_ocr::UiOcrRequest> {
        use crate::ui_ocr::UiOcrRequest;
        let page = classify_weekly(obs);
        if self.phase == WkPhase::Settings && page == WkScreen::EventSettings
            && obs.probes.weekly_settings_focus == Some(crate::probes::WeeklySettingsRow::Difficulty)
            && parse_activity_settings(obs).level.is_none()
        {
            return UiOcrRequest::weekly_settings_level(obs);
        }
        if self.phase == WkPhase::ChallengeList
            && page == WkScreen::ChallengeList
            // Only reread once the left-alignment sequence has finished;
            // when this request is allowed, the next step acts on the result.
            && matches!(self.challenge_probe, ChallengeProbe::Homed(_))
            && self.seq.is_empty()
            && self.challenge_pending.is_none()
            && self.challenge_tried.is_empty()
            && self.challenge_checked.is_empty()
            && Self::challenge_first_focus(obs)
            && !scan_challenge_cards(obs).iter().any(|c| c.index == 1)
        {
            return Some(UiOcrRequest::WeeklyFirstChallenge);
        }
        let menu = if page == WkScreen::None {
            classify_menu(obs)
        } else {
            MenuScreen::Unknown
        };
        let weekly_difficulty = page == WkScreen::EventDifficulty;
        let menu_difficulty = menu == MenuScreen::DifficultyPage && self.phase != WkPhase::LevelDropdown;
        if (weekly_difficulty || menu_difficulty)
            && !is_event_difficulty_confirm_popup(obs)
            && !has_ocr_ok_button(obs)
        {
            return UiOcrRequest::difficulty(obs, &cfg.weekly.event_level, !weekly_difficulty);
        }
        if menu == MenuScreen::MatchHub {
            return UiOcrRequest::hub(obs, "活动");
        }
        None
    }

    fn accepts_ui_ocr(&self, before: &Observation, after: &Observation) -> bool {
        classify_weekly(before) == classify_weekly(after)
            && !is_event_difficulty_confirm_popup(after)
    }

    fn id(&self) -> &'static str {
        "intlweekly"
    }

    /// 是否在周活动自己的菜单页（C# `MarkAtMenu` 同款：`isModuleHome` =
    /// 活动列表 / 活动主页 / 阵容挑战主页 / 挑战清单时调）。
    fn is_at_menu(&self, obs: &Observation) -> bool {
        matches!(
            classify_weekly(obs),
            WkScreen::EventsList
                | WkScreen::EventHome
                | WkScreen::TeamEffortHome
                | WkScreen::ChallengeList
        )
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
    }

    fn take_handoff(&mut self) -> Option<String> {
        Self::take_handoff(self)
    }

    fn take_pending_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    fn check_match_stop(
        &mut self,
        matches_done: i32,
        _key_matches_done: i32,
        cfg: &AppConfig,
    ) -> bool {
        Self::check_match_stop(self, matches_done, cfg)
    }

    fn wants_fresh_ocr(&self) -> bool {
        self.seq.wants_launch_ocr() || self.seq.wants_main_menu_ocr()
            || matches!(self.phase, WkPhase::Settings | WkPhase::LevelDropdown)
            || self.home_ok_wait.is_some() || self.popup_submitted.is_some()
            || self.settings_switch_evidence.is_some()
            || self.hub_focus_wait_since.is_some()
            || self.track_confirm.is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
            || matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. })
            || self.challenge_right_scan_waits.is_some()
            || self.difficulty_submit_deadline.is_some()
            || self.difficulty_modal_polls != 0
            || self.difficulty_modal_submitted
            || (self.phase == WkPhase::ChallengeList && self.challenge_attempts != 0)
    }

    fn pending_ui_transition(&self) -> Option<&'static str> {
        if self.popup_submitted.is_some() { Some("每周活动弹窗 → 下一页") }
        else if self.slot_submitted.is_some() { Some("每周活动卡 → 入场") }
        else if self.hub_submitted.is_some() { Some("比赛页 → 每周活动") }
        else if matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. }) { Some("挑战卡 → 入场") }
        else { self.intro_pending.map(|_| "每周活动介绍页 → 入场") }
    }

    fn ui_transition_reached(&self, obs: &Observation) -> bool {
        self.transition_reached_on_frame(&crate::scenario::ScenarioFrame::new(obs))
    }

    fn transition_reached_on_frame(&self, frame: &crate::scenario::ScenarioFrame<'_>) -> bool {
        let obs = frame.observation;
        let wk = frame.weekly_page();
        let ml = if wk == WkScreen::None { classify_menu(obs) } else { MenuScreen::Unknown };
        if let Some(previous) = self.popup_submitted {
            Self::pending_popup_destination(previous, wk, ml, obs)
        } else if self.slot_submitted.is_some() {
            wk == WkScreen::EventIntro || is_intro_destination(wk)
        } else if self.hub_submitted.is_some() {
            is_weekly_only(wk) && wk != WkScreen::EntryPopup
        } else if matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. }) {
            Self::challenge_destination(wk, ml, obs)
        } else {
            self.intro_pending.is_some() && is_intro_destination(wk)
        }
    }

    fn clear_dialog_navigation(&mut self) {
        self.seq.clear();
        self.seq_screen = None;
        self.slot_press_queued = false;
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        self.suppress_popup_on_frame(&crate::scenario::ScenarioFrame::new(obs))
    }

    fn suppress_popup_on_frame(&self, frame: &crate::scenario::ScenarioFrame<'_>) -> bool {
        let obs = frame.observation;
        if self.pending_ui_transition().is_some()
            || self.intro_back_pending.is_some()
            || self.popup_focus_wait.is_some()
            || matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. } | ChallengeProbe::BackSent)
            || self.difficulty_submit_deadline.is_some()
            || self.difficulty_modal_submitted
            || (self.hub_step > 0 && self.seq.is_empty()) || frame.weekly_page() != WkScreen::None
            || (self.difficulty_active && is_event_difficulty_confirm_popup(obs))
        {
            return true;
        }
        if obs.contains_joined("选择要使用的物品") {
            return true;
        }
        let my_league = looks_like_league_home(obs)
            || obs.contains_joined("整体实力")
            || obs.contains_joined("我的联赛物品")
            || obs.contains_joined("种马")
            || obs.contains_joined("我的联赛积分");
        let ai_ladder = crate::scenarios::my_league::has_ai_ladder_evidence(obs)
            || crate::scenarios::ai_ladder::classify_ai_ladder(obs)
                != crate::scenarios::ai_ladder::AlScreen::None;
        my_league || ai_ladder
    }

    fn take_decision_reason(&mut self) -> Option<crate::scenario::DecisionReason> {
        self.decision_reason.take()
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.step_on_frame(&crate::scenario::ScenarioFrame::new(obs), cfg, &mut |_| None)
    }

    fn step_on_frame(
        &mut self, frame: &crate::scenario::ScenarioFrame<'_>, cfg: &AppConfig,
        _reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        let obs = frame.observation;
        self.decision_reason = None;
        if self.stop_requested { return BotAction::Nothing; }
        if self.reward.pending() && (frame.weekly_page() != WkScreen::EventHome || !is_main_reward_done(obs)) {
            self.reward = Default::default();
        }
        if let Some(action) = self.seq.dismiss_startup_overlay(obs) {
            self.flow_home_candidate = None;
            return action;
        }
        if !obs.evidence_stale && !obs.mostly_black && obs.contains_joined("选择要使用的物品") {
            self.stop_requested = true;
            self.stop_reason = Some("每周活动：当前是物品选择弹窗，不是选队页，未按键".into());
            return BotAction::Nothing;
        }
        let raw_wk = frame.weekly_page();
        // Home identity is established by its page-specific classifier. Poster
        // animation and unrelated OCR box jitter must not reset confirmation.
        let home_candidate = (self.phase == WkPhase::Flow
            && matches!(raw_wk, WkScreen::EventHome | WkScreen::TeamEffortHome)
            && !obs.evidence_stale && !obs.mostly_black
            && obs.popup_buttons.is_empty() && !obs.probes.unlabelled_popup_button)
            .then_some(raw_wk);
        let previous_home = std::mem::replace(&mut self.flow_home_candidate, home_candidate);
        let home_verified = home_candidate.is_some() && home_candidate == previous_home;
        if raw_wk != WkScreen::EntryPopup && !obs.evidence_stale && !obs.mostly_black {
            self.home_ok_wait = None;
        }
        let mut wk = raw_wk;
        if wk == WkScreen::ChallengeList
            && matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. } | ChallengeProbe::Consumed)
            && is_challenge_card_home(obs)
        {
            wk = WkScreen::EventHome;
        }
        if matches!(wk, WkScreen::ChallengeList | WkScreen::EventHome | WkScreen::TeamEffortHome
            | WkScreen::EventSettings | WkScreen::EventDifficulty
            | WkScreen::RegionSelect | WkScreen::TeamSelect)
        {
            self.entry_retry_slot = None;
            self.entry_list_returns = 0;
            self.slot_entry_return_verified = false;
        }
        let ml = if wk == WkScreen::None {
            classify_menu(obs)
        } else {
            MenuScreen::Unknown
        };
        if let Some(action) = self.verify_popup_submission(wk, ml, obs) {
            if matches!(action, BotAction::Wait(_)) {
                self.note_decision("weekly_popup_destination_unverified", "周活动结算或确认",
                    "弹窗确认后仍未核验到下一页，等待新画面。");
            }
            return action;
        }
        if let Some(action) = self.verify_slot_entry(wk, obs) {
            return action;
        }
        if wk == WkScreen::RewardTrack {
            self.seq.clear();
            self.seq_screen = None;
            self.footer_stall = None;
            self.popup_focus_wait = None;
            return crate::post_match::advance_reward_track(&mut self.track_confirm, Instant::now(),
                &mut self.logs).unwrap_or_else(|reason| {
                    self.stop_requested = true;
                    self.stop_reason = Some(format!("每周活动：{reason}"));
                    BotAction::Nothing
                });
        }
        if !obs.evidence_stale && !obs.mostly_black && (wk != WkScreen::None
            || matches!(ml, MenuScreen::InMatch | MenuScreen::MatchStartPage | MenuScreen::MainMenu))
        {
            self.track_confirm = None;
        }
        // Two home observations can advance Flow to AtHome before the points
        // animation opens. In either phase the verified receipt owns input.
        if matches!(self.phase, WkPhase::AtHome | WkPhase::LaunchReady)
            && wk == WkScreen::EntryPopup
            && is_verified_activity_points_award(obs)
        {
            self.seq.clear();
            self.seq_screen = None;
            return self.handle_popup_with_page(obs, Some(raw_wk));
        }
        if matches!(self.phase, WkPhase::AtHome | WkPhase::LaunchReady | WkPhase::Settings)
            && wk == WkScreen::EntryPopup && !self.difficulty_modal_submitted
            && self.difficulty_submit_deadline.is_none() && !self.difficulty_active
            && home_notice(obs)
        {
            self.seq.clear();
            self.seq_screen = None;
            if !verified_home_notice(obs) || self.popup_focus_wait.as_ref().is_some_and(|w| w.requires_multiple) {
                if self.home_ok_wait.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(8) {
                    self.stop_requested = true;
                    self.stop_reason = Some("每周活动：主页提示未确认唯一确认按钮，停止按键".into());
                    return BotAction::Nothing;
                }
                self.note_decision("weekly_home_wait_ok", "活动主页提示", "等待唯一确认按钮，不按返回。");
                return BotAction::Wait(crate::popup_brain::VERIFIED_POPUP_RECHECK_MS);
            }
            self.home_ok_wait = None;
            self.note_decision("weekly_home_ok", "活动主页提示", "唯一确认按钮 优先于背景菜单，按 A 后复核。");
            let action = self.handle_popup_with_page(obs, Some(raw_wk));
            if let Some(previous) = &mut self.popup_submitted { previous.home_notice = true; }
            return action;
        }
        // A fallback, not a replacement for a known modal's handler.
        let popup_id = WeeklyPopupId::classify(wk, obs);
        if popup_id.footer_notice && !popup_id.activity_points_award && !popup_id.setup_notice
            && !self.difficulty_modal_submitted && self.difficulty_submit_deadline.is_none()
        {
            let wait = BotAction::Wait(crate::popup_brain::VERIFIED_POPUP_RECHECK_MS);
            if Self::focused_inbox_receipt(obs) && Self::ordinary_popup_choice(obs, false).0.is_confirm() {
                self.footer_stall = None;
                self.note_decision("weekly_inbox_ok", "活动奖励", "已发送至收件箱，确认底部单个 OK。");
                return self.handle_popup_with_page(obs, Some(raw_wk));
            }
            let key = Self::footer_notice_text(obs);
            if matches!(obs.popup_buttons.as_slice(), [a, b] if a.is_confirm != b.is_confirm) {
                // Never queue A behind a direction. The shared pair handler
                // rechecks the new frame, including missing Cancel and focus.
                let changed = self.footer_stall.as_ref().is_some_and(|(old, _)| old != &key);
                if changed || self.footer_stall.is_none() {
                    self.footer_stall = Some((key.to_owned(), Instant::now()));
                }
                if changed { return wait; }
                return self.handle_popup_with_page(obs, Some(raw_wk));
            }
            let Some((previous, since)) = self.footer_stall.as_ref() else {
                self.footer_stall = Some((key.to_owned(), Instant::now()));
                return wait;
            };
            if &key != previous {
                self.footer_stall = Some((key.to_owned(), Instant::now()));
                return wait;
            }
            if since.elapsed() < Duration::from_secs(1)
                || !Self::ordinary_popup_choice(obs, false).0.is_confirm()
            {
                return wait;
            }
            self.footer_stall = None;
            return self.handle_popup_with_page(obs, Some(raw_wk));
        }
        self.footer_stall = None;
        if let Some(action) = self.verify_intro_entry(wk, obs) {
            return action;
        }
        if let Some(action) = self.verify_challenge_probe(wk, ml, obs) {
            return action;
        }
        if self.popup_focus_wait.is_some() {
            let still_popup = WeeklyPopupId::classify(wk, obs).is_known();
            let known_exit = !still_popup && (wk != WkScreen::None || matches!(ml,
                MenuScreen::MainMenu | MenuScreen::MatchHub | MenuScreen::MatchStartPage
                | MenuScreen::InMatch | MenuScreen::FullTime));
            if known_exit && !obs.evidence_stale && !obs.mostly_black
                && !obs.probes.unlabelled_popup_button && obs.popup_buttons.is_empty()
            {
                self.popup_focus_wait = None;
            } else {
                return self.handle_popup_with_page(obs, Some(raw_wk));
            }
        }
        // An OCR flicker is not proof that the final modal closed. Keep the
        // one-shot lock until a recognized continuation, even if both labels drop.
        if self.difficulty_modal_submitted && !is_event_difficulty_confirm_popup(obs) {
            if obs.evidence_stale || obs.mostly_black {
                return BotAction::Wait(300);
            }
            if matches!(wk, WkScreen::EventHome | WkScreen::EventSettings | WkScreen::RegionSelect
                | WkScreen::TeamSelect | WkScreen::TeamEffortHome | WkScreen::PlayerCardRestrictPopup)
                || matches!(ml, MenuScreen::MatchStartPage | MenuScreen::InMatch)
            {
                self.difficulty_modal_submitted = false;
                self.difficulty_modal_polls = 0;
                self.difficulty_modal_deadline = None;
            } else if *self.difficulty_modal_deadline
                .get_or_insert_with(|| Instant::now() + cfg.timing.verify_timeout())
                <= Instant::now()
            {
                self.stop_requested = true;
                self.stop_reason = Some("赛事等级最终确认后未核验到下一页，已停止，未重复按 A".into());
                return BotAction::Nothing;
            } else {
                self.difficulty_modal_polls += 1;
                return BotAction::Wait(450);
            }
        }
        if let Some(deadline) = self.difficulty_submit_deadline {
            if obs.evidence_stale || obs.mostly_black {
                return BotAction::Wait(300);
            }
            if is_event_difficulty_confirm_popup(obs)
                || matches!(wk, WkScreen::EventHome | WkScreen::EventSettings | WkScreen::RegionSelect
                    | WkScreen::TeamSelect | WkScreen::TeamEffortHome | WkScreen::PlayerCardRestrictPopup)
                || matches!(ml, MenuScreen::MatchStartPage | MenuScreen::InMatch)
            {
                self.difficulty_submit_deadline = None;
            } else if Instant::now() >= deadline {
                self.difficulty_submit_deadline = None;
                self.stop_requested = true;
                self.stop_reason = Some("赛事等级确认后未识别到下一页，已停止，未重复按 A".into());
                return BotAction::Nothing;
            } else {
                return BotAction::Wait(650);
            }
        }
        self.seq.reset_main_menu_on_exit(ml);
        if let Some(action) = self.seq.wait_for_match_hub() {
            return action;
        }
        self.maybe_log_diag(wk, ml, obs);
        if self.phase == WkPhase::Flow && self.hub_step > 0 && self.seq.is_empty() {
            let at_hub = crate::hub_tiles::is_real_match_hub(obs, ml == MenuScreen::MatchHub);
            let wrong_page = !at_hub
                && (is_tournament_page(obs)
                    || classify_ai_ladder(obs) != AlScreen::None
                    || looks_like_league_home(obs)
                    || matches!(ml, MenuScreen::PointsPage | MenuScreen::ItemList));
            // Closing the setup notice is not proof that the activity list loaded.
            // Keep entry pending, and share the existing bounded wait/back budget.
            if !at_hub
                && !wrong_page
                && !obs.evidence_stale
                && !obs.mostly_black
                && wk == WkScreen::EntryPopup
                && obs.contains_joined("专用比赛计划")
                && has_ocr_ok_button(obs)
            {
                let buttons = crate::popup_brain::PopupBrain::find_buttons(obs);
                if matches!(buttons.as_slice(), [ok] if ok.is_confirm && ok.label == "ok")
                    && !obs.contains_joined("取消")
                    && !obs.contains_joined("关闭")
                {
                    let fallback =
                        Seq::unverified_hub_entry(obs, &mut self.hub_entry_rounds, false);
                    if !fallback.is_back() {
                        return self.handle_popup_with_page(obs, Some(raw_wk));
                    }
                    self.logs.push("[周活动] 入场提示反复出现，按 B 退回重定位".into());
                    return fallback;
                }
            }
            let main_menu = ml == MenuScreen::MainMenu;
            let destination = main_menu || (is_weekly_only(wk) && wk != WkScreen::EntryPopup);
            if let Some(started) = self.hub_submitted {
                if !destination && !wrong_page && started.elapsed() < Duration::from_millis(2800) {
                    return BotAction::Wait(crate::popup_brain::VERIFIED_POPUP_RECHECK_MS);
                }
                self.hub_submitted = None;
            }
            if let Some(action) = Seq::verify_hub_entry(
                obs, &mut self.hub_entry_rounds, at_hub, destination, wrong_page && !main_menu,
            ) {
                if action.is_back() {
                    self.logs.push(format!("[周活动] 进卡后未到活动板块（{wk:?}/{ml:?}），按 B 退回重定位"));
                }
                return action;
            }
        }
        // G06：赛后活动任务页优先拦截（与 C# `RunOnce` 开头同位置）。
        if let Some(a) = self
            .pm
            .step(obs, cfg.post_match_activity.auto_advance_weekly_tasks)
        {
            return a;
        }
        // G07：启动引导——停在别的模块页时 B 收敛回主菜单/比赛页；
        // 共用比赛流程界面立即放行。
        // 注意：`LeagueSquadPage` 不在共用比赛流程里——它是联赛模块的站位页，
        // 对本场景是“其他模块残留页”，必须进引导（C# `IsSharedMatchFlow` 含它
        // 是因为联赛模块的换人巡逻用它；联赛模块那边它是本模块页，本就跳过）。
        let shared_flow = matches!(
            ml,
            MenuScreen::MatchStartPage
                | MenuScreen::InMatch
                | MenuScreen::FullTime
                | MenuScreen::DifficultyPage
                | MenuScreen::HasConfirm
                | MenuScreen::KeyMatchDialog
        );
        // 我的联赛残留页：只有真读到联赛主页专有词才算（C# `LooksLikeLeagueHome`
        // 同款）。LeaguePage 分类本身不可信——点「前往比赛」后的过渡页也会被
        // 共享分类兜底成 LeaguePage，按分类判会把过渡页误踢回主页。
        let my_league_residual = ml == MenuScreen::PointsPage
            || ml == MenuScreen::ItemList
            || (ml == MenuScreen::LeaguePage && looks_like_league_home(obs));
        // 强证据：别的模块页面独有的特征。命中时压过「共用流程放行」——
        // 否则站在我的联赛主页（带确认按钮，被判 HasConfirm）切到周活动，
        // 会直接按 A 开错赛，永远轮不到 B 退回。
        let other_strong = my_league_residual || classify_ai_ladder(obs) != AlScreen::None;
        if let Some(a) = self.guide.step(
            ml == MenuScreen::MainMenu,
            wk != WkScreen::None,
            // 其他模块残留页的证据（联赛主页/站位/物品页、天梯、种马专有词）。
            other_strong
                || ml == MenuScreen::LeagueSquadPage
                || obs.contains_joined("整体实力")
                || obs.contains_joined("我的联赛物品")
                || obs.contains_joined("种马")
                || obs.contains_joined("天梯"),
            ml == MenuScreen::MatchHub
                && (crate::hub_tiles::is_real_match_hub(obs, true)
                    || crate::hub_tiles::visible_tile_slot(obs, "活动").is_some()),
            shared_flow && !other_strong,
        ) {
            return a;
        }
        // 整页在任何阶段接管；只在确认为活动设置下拉时把通用难度分类还给原流程。
        if wk == WkScreen::EventDifficulty
            || (self.phase != WkPhase::LevelDropdown && ml == MenuScreen::DifficultyPage)
            || (self.difficulty_active && is_event_difficulty_confirm_popup(obs))
        {
            self.seq.clear();
            self.slot_press_queued = false;
            self.seq_screen = None;
            self.difficulty_active = true;
            return self.handle_event_difficulty(obs, &cfg.weekly.event_level, cfg.timing.verify_timeout());
        }
        if self.difficulty_active {
            self.difficulty_active = false;
            self.difficulty_attempts = 0;
            self.difficulty_modal_polls = 0;
            self.difficulty_modal_deadline = None;
            self.difficulty_modal_submitted = false;
            self.difficulty_moves.clear();
        }
        // List tabs and cards share the same page class. Validate the row before
        // sending a queued direction or A, not just the page name.
        use crate::probes::WeeklyListFocus::*;
        if matches!(wk, WkScreen::EntryPopup | WkScreen::EventIntro)
            && obs.contains_joined("对阵玩家合作赛活动")
        {
            self.seq.clear();
            self.slot_press_queued = false;
            self.slot_submitted = None;
            self.set_phase(WkPhase::Flow);
            return BotAction::Back.with_wait(500);
        }
        if wk == WkScreen::EventsList && obs.probes.has_pixels
            && (self.phase == WkPhase::Flow || self.slot_press_queued
                || matches!(obs.probes.weekly_list_focus, PlayersTab | PlayersCard))
        {
            let focus = if obs.evidence_stale || obs.mostly_black {
                Unknown
            } else {
                obs.probes.weekly_list_focus
            };
            if focus == AiCard {
                self.list_focus_waits = 0;
            } else {
                if focus != Unknown {
                    self.seq.clear();
                    self.slot_press_queued = false;
                    self.slot_submitted = None;
                    self.set_phase(WkPhase::Flow);
                }
                self.list_focus_waits = self.list_focus_waits.saturating_add(1);
                if self.list_focus_waits >= 12 {
                    self.stop_requested = true;
                    self.stop_reason = Some("周活动未确认对阵 AI 的卡片焦点，已停止，未进入玩家活动".into());
                    return BotAction::Nothing;
                }
                return match focus {
                    AiTab => BotAction::DpadDown.with_wait(500),
                    PlayersTab => BotAction::DpadLeft.with_wait(500),
                    PlayersCard => BotAction::DpadUp.with_wait(500),
                    _ => BotAction::Wait(220),
                };
            }
        }
        // 待发动作队列先排空，但每拍核对分类（B8）：排队期间界面变了
        // （如已按 A 离开当前页），剩下的键不再属于当前界面，清掉交回决策。
        if !self.seq.is_empty() {
            if let Some(prev) = self.seq_screen {
                // 主菜单 1 帧闪烁成 Unknown 时不清队列（与 MyLeague / AiLadder 同款）。
                let flicker = prev == (WkScreen::None, MenuScreen::MainMenu)
                    && (wk, ml) == (WkScreen::None, MenuScreen::Unknown);
                if prev != (wk, ml) && !flicker {
                    self.seq.clear();
                    self.slot_press_queued = false;
                    self.reset_hub_position();
                }
            }
            if !self.seq.guard_page(obs, 0) {
                self.slot_press_queued = false;
                self.reset_hub_position();
            } else {
                if self.seq.reached_launch(obs) {
                    return BotAction::Wait(100);
                }
                if let Some(a) = self.seq.next() {
                    if a.is_confirm() {
                        if std::mem::take(&mut self.slot_press_queued) {
                            self.slot_submitted = Some(Instant::now());
                        } else if self.phase == WkPhase::Flow && self.hub_step > 0 && ml == MenuScreen::MatchHub {
                            self.hub_submitted = Some(Instant::now());
                        }
                    }
                    return a;
                }
            }
        }
        if ml != MenuScreen::MatchHub {
            self.reset_hub_position();
        }
        if let Some(action) = self.seq.finish_launch(obs, || {
            self.seq_screen == Some((wk, ml)) && self.phase == WkPhase::LaunchReady
                && matches!(wk, WkScreen::EventHome | WkScreen::TeamEffortHome)
                && !(wk == WkScreen::EventHome && is_main_reward_done(obs))
                && !(wk == WkScreen::TeamEffortHome && is_activity_completed(obs))
                && !obs.probes.weekly_plan_badge && Self::launch_target(obs)
        }) {
            return action;
        }
        self.seq_screen = Some((wk, ml));
        // P1-2：同名界面但内容变了（结算多页链/活动卡片翻页）也要重置——
        // 旧实现只比界面名，多页结算全叫「确认/下一步页」，streak 会一直累加
        // 到 B 逃生阈值，把进度按回去（与 P1-1 叠加成死循环）。
        // 内容签名走共享层 `crate::match_brain::visual_signature`（排序词 +
        // 量化中心坐标），不要在本文件里另写一份签名 helper。
        let visual = crate::match_brain::visual_signature(obs);
        if wk == self.last_wk
            && ml == self.last_screen
            // 比赛入口的卡面广告会变化；连续认出比赛页即可开始定位磁贴。
            && (ml == MenuScreen::MatchHub || self.last_streak_visual.as_ref() == Some(&visual))
        {
            self.streak += 1;
        } else {
            self.streak = 0;
            self.last_wk = wk;
            self.last_screen = ml;
            self.last_streak_visual = Some(visual);
        }
        // 开赛成功清零（赛后回主页焦点通常已回前往比赛）。
        if matches!(ml, MenuScreen::MatchStartPage | MenuScreen::InMatch) {
            self.launch_nudge = 0;
            self.focus_miss_at_advice = false;
            self.reset_intro_entry();
        }
        // Handoff：到中性页（或退出受阻 8 次以上）即交出目标。
        // B2：交接力时不置 `stop_requested`——停机信号会盖掉接力，引擎停机；
        // 无接力配置时才停机。
        if self.phase == WkPhase::Handoff {
            if matches!(ml, MenuScreen::MainMenu | MenuScreen::MatchHub) || self.handoff_force {
                let target = cfg.weekly.after_complete_module.trim().to_string();
                if !target.is_empty() {
                    self.handoff_target = Some(target);
                    self.handoff_done = true;
                    return BotAction::Nothing;
                }
                self.stop_requested = true;
                return BotAction::Nothing;
            }
            if let Some(a) = self.handle_handoff(ml, obs) {
                return a;
            }
        }
        // 卡片已经完成时，从赛后回主页也能回到挑战清单。
        if wk == WkScreen::EventHome && is_challenge_card_home(obs) && challenge_progress_done(obs) {
            if let Some(index) = self.challenge_pending.take().or(self.challenge_active.take()) {
                self.challenge_checked.insert(index);
            }
            self.challenge_entry_tries = 0;
            self.challenge_entry_waits = 0;
            self.set_phase(WkPhase::ChallengeList);
            return BotAction::Back;
        }
        let handled = match self.phase {
            WkPhase::Flow => self.handle_flow(wk, ml, obs, cfg, home_verified),
            WkPhase::IntroPopups => self.handle_intro_popups(wk, ml, obs),
            WkPhase::AtHome => self.handle_at_home(wk, obs),
            WkPhase::Settings => self.handle_settings(wk, obs, cfg),
            WkPhase::LevelDropdown => self.handle_level_dropdown(obs, cfg),
            WkPhase::LaunchReady => self.handle_launch_ready(wk, ml, obs),
            WkPhase::MatchPlanSetup => Some(self.handle_match_plan_fix(wk, obs)),
            WkPhase::Retreating => match wk {
                WkScreen::EventsList => {
                    self.slot_index += 1;
                    self.set_phase(WkPhase::Flow);
                    Some(BotAction::Wait(800))
                }
                WkScreen::EntryPopup
                | WkScreen::PlayerCardRestrictPopup
                | WkScreen::ChallengeUnlockPopup => Some(self.handle_popup(obs)),
                _ if ml == MenuScreen::HasConfirm => {
                    self.attempts += 1;
                    if self.attempts <= 3 {
                        Some(BotAction::Back)
                    } else {
                        Some(self.handle_popup(obs))
                    }
                }
                _ => {
                    self.completed_retreats += 1;
                    if self.completed_retreats > 5 {
                        self.stop_requested = true;
                        self.stop_reason = Some("周活动已完成但无法退回活动列表，已停止挂机".to_string());
                        return BotAction::Nothing;
                    }
                    self.attempts += 1;
                    if self.attempts > 3 {
                        self.set_phase(WkPhase::Flow);
                        Some(BotAction::Wait(600))
                    } else {
                        Some(BotAction::Back)
                    }
                }
            },
            WkPhase::ChallengeList => self.handle_challenge_list(wk, obs),
            WkPhase::ChallengeRetreat => self.handle_challenge_retreat(wk),
            WkPhase::Handoff => None,
        };
        if let Some(a) = handled {
            self.note_settlement_stuck(ml, &a, obs, Instant::now());
            return a;
        }
        // 通用流程（比赛中/终场/弹窗/起始页/标题画面）。
        let action = match ml {
            // B1：比赛中不回 IdleTap，交给 MatchBrain（见 MyLeague 同款注释）。
            MenuScreen::InMatch => BotAction::Nothing,
            MenuScreen::FullTime => BotAction::Confirm,
            MenuScreen::HasConfirm => BotAction::Nothing,
            // B6：关键比赛弹窗与购买确认弹窗交给 MatchBrain 的专属处理
            //（Up+Confirm），本场景盲按 A 会落在取消上。
            MenuScreen::KeyMatchDialog | MenuScreen::PurchaseDialog => BotAction::Nothing,
            MenuScreen::MatchStartPage => BotAction::Confirm,
            // G04：暂停菜单不无条件按 B——交还 MatchBrain（见 MyLeague B4）。
            MenuScreen::MatchPause => BotAction::Nothing,
            MenuScreen::MainMenu => {
                self.set_phase(WkPhase::Flow);
                BotAction::Wait(800)
            }
            // G16：标题画面宽限改走引擎/共享层统一逻辑（`TitleGrace`）；
            // 本场景只交还 Nothing。
            MenuScreen::TitleScreen => BotAction::Nothing,
            _ => BotAction::Nothing,
        };
        // P2-7 结算看门狗：只报警，不换招（结算页按 B 会死循环，见 P1-1）。
        self.note_settlement_stuck(ml, &action, obs, Instant::now());
        action
    }
}

// ---------------------------------------------------------------------------
// 单测（P1-2 streak 内容键、P2-7 结算看门狗）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    #[test]
    fn launch_rechecks_focus_before_confirming_on_the_same_event_home() {
        let mut scenario = WeeklyScenario::new();
        let mut home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        home.probes.has_pixels = true;
        let cfg = AppConfig::default();
        scenario.set_phase(WkPhase::LaunchReady);
        scenario.launch_nudge = 1;
        assert_eq!(scenario.step(&home, &cfg), BotAction::DpadUp);
        assert!(scenario.wants_fresh_ocr());
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(350));
        assert_eq!(scenario.step(&home, &cfg), BotAction::DpadUp);
        home.probes.league_go_match_focused = true;
        assert_eq!(scenario.step(&home, &cfg), BotAction::Confirm);
    }

    #[test]
    fn foreign_skill_dialog_never_enters_the_team_confirmation_route() {
        let item = obs(vec![w("选择要使用的物品", 0.42, 0.32),
            w("选择", 0.40, 0.55), w("取消", 0.45, 0.66)]);
        assert!(!is_team_confirm_popup(&item));
        let mut scenario = WeeklyScenario::new();
        scenario.set_phase(WkPhase::IntroPopups);
        assert_eq!(scenario.step(&item, &AppConfig::default()), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_confirmation_ignores_same_and_unreadable_frames_then_proceeds_on_known_destination() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        scenario.set_phase(WkPhase::IntroPopups);
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Confirm);
        assert!(matches!(scenario.step(&modal, &cfg), BotAction::Wait(_)));
        assert!(matches!(scenario.step(&Observation::default(), &cfg), BotAction::Wait(_)));
        let mut next = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        next.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert_eq!(scenario.step(&next, &cfg), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.popup_submitted.is_none());
    }

    #[test]
    fn launch_ready_routes_verified_receipt_before_queued_navigation() {
        let cfg = AppConfig::default();
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
            w("返回", 0.09, 0.93),
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        receipt.popup_buttons[0].luma = 255;
        assert!(is_verified_activity_points_award(&receipt));

        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        s.seq.push(BotAction::DpadUp);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert!(s.seq.is_empty());
        assert!(s.popup_submitted.is_some_and(|popup| popup.id.activity_points_award));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        let mut stale = receipt.clone();
        stale.evidence_stale = true;
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
    }

    #[test]
    fn release_replay_delayed_and_consecutive_notices() {
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let home = obs(vec![w("前往比赛", 0.1, 0.23), w("总活动积分", 0.6, 0.54)]);
        s.step(&home, &cfg);
        s.step(&home, &cfg);
        let notice = |title: &str, label: &str| {
            let mut o = obs(vec![
                w("前往比赛", 0.1, 0.23), w("总活动积分", 0.6, 0.54),
                Word { w: 0.24, h: 0.06, ..w(title, 0.38, 0.32) },
                w(label, 0.46, 0.64),
            ]);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o
        };
        let first = notice("本周比赛说明", "OK");
        assert!(s.step(&first, &cfg).is_confirm());
        for (title, label) in [("任务完成通知", "确定"), ("新奖励到账", "继续"), ("奖励领取成功", "确认")] {
            let o = notice(title, label);
            assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
            assert!(s.step(&o, &cfg).is_confirm(), "{title}");
            assert!(matches!(s.step(&o, &cfg), BotAction::Wait(_)));
        }
        let danger = notice("确认购买物品", "确认");
        for _ in 0..4 { assert!(!s.step(&danger, &cfg).is_confirm()); }
        assert!(!s.should_stop());
    }

    #[test]
    fn release_replay_weekly_delayed_setup_over_contract_reward() {
        for reward in ["球品合约×]", "球员合约 ×1"] {
            let make = |extra: Vec<Word>| {
                let mut words = vec![
                    w("赛事等级奖励", 0.53, 0.20), w("前往比赛", 0.1, 0.23),
                    Word { w: 0.23, ..w("设置专用比赛计划", 0.38, 0.36) },
                    Word { w: 0.03, ..w("OK", 0.48, 0.58) },
                    w(reward, 0.78, 0.65), w("返回", 0.08, 0.94),
                ];
                words.extend(extra);
                let mut modal = obs(words);
                modal.probes.has_pixels = true;
                modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
                modal.popup_buttons[0].luma = 145;
                modal.popup_buttons[0].accent = 0.78;
                modal
            };
            let modal = make(vec![]);
            let mut scenario = WeeklyScenario::new();
            scenario.set_phase(WkPhase::AtHome);
            assert_eq!(scenario.step(&modal, &AppConfig::default()), BotAction::Confirm);
            for text in ["购买", "签订合约", "消耗", "取消"] {
                assert!(!verified_home_notice(&make(vec![w(text, 0.45, 0.46)])));
            }
            for tab in ["对阵AI", "对阵玩家"] {
                assert!(!home_notice(&make(vec![w(tab, 0.15, 0.06)])));
            }
        }
    }

    #[test]
    fn release_replay_weekly_home_ok_preempts_background_back() {
        let cfg = AppConfig::default();
        let mut modal = obs(vec![
            w("赛事等级奖励", 0.52, 0.2), w("前往比赛", 0.1, 0.23),
            Word { w: 0.22, h: 0.05, ..w("设置专用比赛计划", 0.39, 0.38) },
            Word { w: 0.03, ..w("OK", 0.48, 0.58) }, w("返回", 0.08, 0.94),
        ]);
        modal.probes.has_pixels = true;
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        modal.popup_buttons[0].luma = 141;
        modal.popup_buttons[0].accent = 0.89;
        for phase in [WkPhase::AtHome, WkPhase::LaunchReady, WkPhase::Settings] {
            let mut s = WeeklyScenario::new();
            s.set_phase(phase);
            let mut ambiguous = modal.clone();
            ambiguous.probes.unlabelled_popup_button = true;
            assert!(matches!(s.step(&ambiguous, &cfg), BotAction::Wait(_)));
            assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
            assert!(s.wants_fresh_ocr());
            for _ in 0..24 { assert_eq!(s.step(&modal, &cfg), BotAction::Wait(220)); }
            for i in 0..3 {
                let p = s.popup_submitted.as_mut().unwrap();
                p.receipt_last_a_at = Some(Instant::now() - Duration::from_secs(3));
                assert_eq!(s.step(&ambiguous, &cfg), BotAction::Wait(220));
                assert_eq!(s.step(&modal, &cfg), if i < 2 { BotAction::Confirm } else { BotAction::Wait(220) });
            }
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(9);
            assert_eq!(s.step(&modal, &cfg), BotAction::Nothing);
            assert!(s.should_stop());
        }
    }

    #[test]
    fn at_home_routes_verified_receipt_after_a_brief_glimpse_of_home() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.6, 0.54)]);
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(600));
        assert_eq!(s.phase, WkPhase::AtHome);
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        receipt.popup_buttons[0].luma = 255;
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
    }

    #[test]
    fn unknown_after_popup_only_tries_one_stable_safe_hint() {
        let cfg = AppConfig::default();
        for label in ["OK", "确认", "确定", "返回", "下一步"] {
            let mut s = WeeklyScenario::new();
            let old = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
            assert_eq!(s.step(&old, &cfg), BotAction::Confirm);
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(3);
            let (x, y) = match label {
                "返回" => (0.05, 0.91),
                "下一步" => (0.83, 0.91),
                _ => (0.45, 0.67),
            };
            let mut page = obs(vec![w("赛后信息通知", 0.42, 0.32), w(label, x, y)]);
            page.probes.has_pixels = true;
            page.probes.blue_advance_button = label == "下一步";
            if y < 0.8 {
                page.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&page);
                page.popup_buttons[0].luma = 255;
            }
            let mut danger = obs(page.words.clone());
            danger.words.push(w("购买", 0.4, 0.4));
            danger.probes = page.probes.clone();
            danger.popup_buttons = page.popup_buttons.clone();
            assert!(WeeklyScenario::unknown_exit(&danger, s.popup_submitted.unwrap()).is_none());
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(220), "{label}");
            s.popup_submitted.as_mut().unwrap().escape_candidate.as_mut().expect(label).2 -= Duration::from_secs(1);
            let action = if label == "返回" { BotAction::Back } else { BotAction::Confirm };
            assert_eq!(s.step(&page, &cfg), action.with_wait(650), "{label}");
            assert_eq!(s.step(&page, &cfg), BotAction::Wait(220));
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(6);
            assert_eq!(s.step(&page, &cfg), BotAction::Nothing);
            assert!(s.should_stop());
        }
    }

    #[test]
    fn reward_track_uses_opposite_corners_without_reading_cards() {
        for label in ["下一步", "下一步 A", "下一步a"] {
            let mut o = obs(vec![w("奖励", 0.76, 0.06), w(label, 0.85, 0.91)]);
            o.probes.has_pixels = true;
            assert_eq!(classify_weekly(&o), WkScreen::RewardTrack);
            let mut s = WeeklyScenario::new();
            assert_eq!(s.step(&o, &AppConfig::default()), BotAction::Confirm);
        }
        for case in 0..7 {
            let mut o = obs(vec![w("奖励", 0.76, 0.06), w("下一步", 0.85, 0.91)]);
            o.probes.has_pixels = true;
            match case {
                0 => o.words[0].y = 0.55,
                1 => o.words[1].x = 0.45,
                2 => o.words[0].text = "奖励详情".into(),
                3 => o.words.push(w("付款确认", 0.43, 0.33)),
                4 => o.evidence_stale = true,
                5 => o.words.push(w("当前位置", 0.30, 0.93)),
                _ => o.probes.dialog_panel_on_black = true,
            }
            assert!(!is_reward_track(&o), "case {case}");
        }
    }

    #[test]
    fn reward_track_accepts_changed_campaign_and_card_labels_only_with_progress() {
        let mut o = obs(vec![
            w("新赛季特别活动", 0.08, 0.07),
            w("距离下一档奖励还差5", 0.40, 0.23),
            w("主要奖励剩余23", 0.69, 0.23),
            w("球员训练券", 0.40, 0.65),
            w("详情", 0.38, 0.92),
            w("下一步", 0.86, 0.92),
        ]);
        o.probes.has_pixels = true;
        assert_eq!(classify_weekly(&o), WkScreen::RewardTrack);
        let mut same_column = obs(o.words.clone());
        same_column.probes.has_pixels = true;
        same_column.words[2].x = 0.42;
        assert!(!is_reward_track(&same_column));
        let mut cards_only = obs(o.words.clone());
        cards_only.probes.has_pixels = true;
        cards_only.words[1].y = 0.60;
        cards_only.words[2].y = 0.60;
        assert!(!is_reward_track(&cards_only));
    }

    #[test]
    fn reward_track_completes_popup_only_with_fresh_unambiguous_next() {
        let cfg = AppConfig::default();
        let track = || {
            let mut o = obs(vec![
                w("进行一场比赛即可前进1格子", 0.08, 0.30),
                w("距离下一个主要奖励的格子数:55", 0.65, 0.26),
                w("机会交易", 0.41, 0.32),
                w("详情", 0.38, 0.92),
                w("下一步", 0.86, 0.92),
            ]);
            o.probes.has_pixels = true;
            o
        };
        let mut s = WeeklyScenario::new();
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        for case in 0..7 {
            let mut bad = track();
            match case {
                0 => bad.evidence_stale = true,
                1 => bad.mostly_black = true,
                2 => bad.words.push(w("取消", 0.40, 0.58)),
                3 => bad.words.push(w("消耗", 0.40, 0.58)),
                4 => bad.words[4].x = 0.45,
                5 => bad.probes.unlabelled_popup_button = true,
                _ => bad.words.push(w("购买", 0.45, 0.5)),
            }
            assert!(!is_reward_track(&bad));
            assert!(!s.ui_transition_reached(&bad));
        }
        let o = track();
        assert!(s.ui_transition_reached(&o));
        assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        assert!(s.pending_ui_transition().is_none());
        for _ in 0..2 {
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(220));
            s.track_confirm.as_mut().unwrap().0 -= Duration::from_secs(2);
            assert_eq!(s.step(&o, &cfg), BotAction::Confirm);
        }
        s.track_confirm.as_mut().unwrap().0 -= Duration::from_secs(2);
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn release_replay_activity_inbox_ignores_hud_but_keeps_safety_guards() {
        let cfg = AppConfig::default();
        let receipt = |noise: &str, extra: &str| {
            let mut lines = vec![
                w(noise, 0.1, 0.06),
                Word { w: 0.12, h: 0.052, ..w("活动奖励", 0.44, 0.20) },
                Word { w: 0.14, ..w("奖励已发送至收件箱。", 0.43, 0.30) },
                w("30,000", 0.37, 0.58), w("OK", 0.45, 0.91),
            ];
            if !extra.is_empty() { lines.push(w(extra, 0.45, 0.50)); }
            let mut o = obs(lines);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            o
        };
        let mut s = WeeklyScenario::new();
        assert!(s.step(&receipt("Furopcan Clubs", ""), &cfg).is_confirm());
        assert!(!s.step(&receipt("European Clubs", ""), &cfg).is_confirm());
        for extra in ["取消", "消耗GP", "支付金币", "覆盖"] {
            assert!(!WeeklyScenario::new().step(&receipt("FPS", extra), &cfg).is_confirm(), "{extra}");
        }
        let mut stale = receipt("GPU", "");
        stale.evidence_stale = true;
        assert!(!WeeklyScenario::new().step(&stale, &cfg).is_confirm());
    }

    #[test]
    fn verified_single_notice_ignores_hud_only_for_stability() {
        let notice = |hud: &str, title: &str| {
            let mut o = obs(vec![w(hud, 0.46, 0.01),
                Word { w: 0.18, h: 0.07, ..w(title, 0.41, 0.19) },
                w("OK", 0.45, 0.91)]);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            WeeklyScenario::footer_notice_text(&o)
        };
        let key = notice("FPS120", "比赛结算通知");
        assert_eq!(key, notice("FPS119", "比赛结算通知"));
        assert_ne!(key, notice("FPS119", "其他结算通知"));
        assert_ne!(key, notice("取消", "比赛结算通知"));
    }

    #[test]
    fn inbox_reward_ignores_flickering_quantity_but_not_changed_title() {
        let cfg = AppConfig::default();
        let reward = |title: &str, qty: bool| {
            let mut lines = vec![
                Word { w: 0.18, h: 0.07, ..w(title, 0.41, 0.19) },
                Word { w: 0.14, ..w("奖励已发送至收件箱。", 0.43, 0.30) },
                w("OK", 0.455, 0.91),
            ];
            if qty { lines.push(w("×1", 0.48, 0.58)); }
            let mut o = obs(lines);
            o.probes.has_pixels = true;
            o.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 255;
            o
        };
        let first = reward("活动中心奖励", false);
        let second = reward("活动中心奖励", true);
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&first, &cfg), BotAction::Wait(220));
        s.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
        assert_eq!(s.step(&second, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&reward("其他通知标题", false), &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&first, &cfg), BotAction::Confirm);
    }

    fn weekly_points_receipt() -> Observation {
        let mut receipt = obs(vec![
            w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25),
            Word { w: 0.27, h: 0.20, ..w("2030", 0.36, 0.25) },
            Word { w: 0.20, h: 0.06, ..w("获得的活动积分", 0.40, 0.50) },
            w("OK", 0.45, 0.71),
            Word { w: 0.095, h: 0.07, ..w("2,030", 0.82, 0.24) },
        ]);
        receipt.probes.has_pixels = true;
        receipt.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&receipt);
        assert_eq!(receipt.popup_buttons.len(), 1);
        receipt.popup_buttons[0].luma = 255;
        assert!(is_verified_activity_points_award(&receipt));

        receipt
    }

    #[test]
    fn same_weekly_points_receipt_stops_after_three_retries_and_keeps_the_original_deadline() {
        let cfg = AppConfig::default();
        let receipt = weekly_points_receipt();
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        let first = Instant::now() - Duration::from_millis(2100);
        s.popup_submitted.as_mut().unwrap().since = first;
        for case in 0..7 {
            let mut candidate = receipt.clone();
            match case {
                0 => { candidate.words.remove(3); } // missing title
                1 => candidate.evidence_stale = true,
                2 => candidate.mostly_black = true,
                3 => candidate.probes.unlabelled_popup_button = true,
                4 => candidate.popup_buttons[0].luma = 30,
                5 => candidate.popup_buttons.push(candidate.popup_buttons[0].clone()),
                6 => {
                    candidate.words.truncate(4);
                    candidate.popup_buttons.clear();
                    assert!(!s.ui_transition_reached(&candidate));
                }
                _ => unreachable!(),
            }
            assert_eq!(s.step(&candidate, &cfg), BotAction::Wait(220), "case {case}");
        }
        let mut same = receipt.clone();
        same.words[2].text = "２，７１６".into();
        assert_eq!(s.step(&same, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().since, first);
        for expected in 2..=3 {
            assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
            s.popup_submitted.as_mut().unwrap().receipt_last_a_at = Some(Instant::now() - Duration::from_secs(2));
            assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
            assert_eq!(s.popup_submitted.unwrap().receipt_retries, expected);
        }
        s.popup_submitted.as_mut().unwrap().receipt_last_a_at = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(s.step(&receipt, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since = Instant::now() - Duration::from_secs(8);
        assert_eq!(s.step(&receipt, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn second_weekly_receipt_retries_on_title_and_ok_without_reading_the_score() {
        let cfg = AppConfig::default();
        let receipt = weekly_points_receipt();
        let home = obs(vec![w("前往比赛", 0.15, 0.25), w("胜场积分", 0.76, 0.25)]);
        let mut second = weekly_points_receipt();
        let mut words = second.words.clone();
        words[2].text = "2716".into();
        second.replace_words(words);
        let mut no_score = second.clone();
        let mut words = no_score.words.clone();
        words.remove(2);
        no_score.replace_words(words);
        assert!(is_verified_activity_points_award(&no_score));

        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&receipt, &cfg), BotAction::Confirm);
        assert!(s.ui_transition_reached(&home));
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert!(s.popup_submitted.is_none());

        assert_eq!(s.step(&second, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().receipt_retries, 0);
        assert_eq!(s.step(&no_score, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert_eq!(s.step(&no_score, &cfg), BotAction::Confirm);
        assert_eq!(s.popup_submitted.unwrap().receipt_retries, 1);
        assert_eq!(s.step(&home, &cfg), BotAction::Wait(800));
        assert!(s.popup_submitted.is_none());
    }

    #[test]
    fn same_weekly_popup_has_one_retry_one_reposition_and_one_back() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let modal = obs(vec![w("球员卡限制", 0.42, 0.33), w("OK", 0.45, 0.66)]);
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        for (age, action) in [
            (1400, BotAction::Confirm), (1400, BotAction::DpadUp),
            (300, BotAction::Confirm), (1400, BotAction::Back),
        ] {
            assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)));
            s.popup_submitted.as_mut().unwrap().since -= Duration::from_millis(age);
            assert_eq!(s.step(&modal, &cfg), action);
        }
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)), "never repeat B");
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(7);
        assert_eq!(s.step(&modal, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn same_weekly_popup_does_not_retry_a_when_cancel_is_focused_or_unread() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut modal = obs(vec![w("要使用Mozambique吗？", 0.42, 0.33),
            w("进入", 0.44, 0.53), w("取消", 0.45, 0.67)]);
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        for b in &mut modal.popup_buttons { b.luma = if b.is_confirm { 235 } else { 50 }; }
        assert_eq!(s.step(&modal, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(2);
        let mut unread = modal.clone();
        unread.popup_buttons.retain(|b| b.is_confirm);
        assert!(matches!(s.step(&unread, &cfg), BotAction::Wait(_)));
        for b in &mut modal.popup_buttons { b.luma = if b.is_confirm { 50 } else { 235 }; }
        assert_eq!(s.step(&modal, &cfg), BotAction::DpadUp.with_wait(250));
        assert!(matches!(s.step(&modal, &cfg), BotAction::Wait(_)));
    }

    #[test]
    fn weekly_slot_pending_does_not_consume_a_return_before_settling() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        assert_eq!(scenario.step(&list, &cfg), BotAction::DpadDown);
        for _ in 0..6 {
            assert_eq!(scenario.step(&list, &cfg), BotAction::DpadLeft);
        }
        assert_eq!(scenario.step(&list, &cfg), BotAction::Confirm);
        assert!(scenario.slot_submitted.is_some());
        assert!(matches!(scenario.step(&list, &cfg), BotAction::Wait(_)));
        assert_eq!(scenario.entry_list_returns, 0);
        let mut intro = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        intro.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert_eq!(scenario.step(&intro, &cfg), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.slot_submitted.is_none());
    }

    #[test]
    fn shared_weekly_frame_keeps_the_same_decision_without_cross_frame_cache() {
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        let blank = Observation::default();
        let frame = crate::scenario::ScenarioFrame::new(&list);
        let mut prior = WeeklyScenario::new();
        let mut shared = WeeklyScenario::new();
        assert!(shared.suppress_popup_on_frame(&frame));
        assert_eq!(frame.weekly_page(), classify_weekly(&list));
        assert_eq!(prior.step(&list, &cfg), shared.step_on_frame(&frame, &cfg, &mut |_| None));
        let new_frame = crate::scenario::ScenarioFrame::new(&blank);
        assert_eq!(new_frame.weekly_page(), WkScreen::None);
    }

    #[test]
    fn popup_cached_page_matches_reclassification() {
        for text in ["确定", "取消", "进入", "对阵AI", "挑战清单"] {
            let frame = obs(vec![w(text, 0.44, 0.58)]);
            let mut old = WeeklyScenario::new();
            let mut cached = WeeklyScenario::new();
            assert_eq!(
                old.handle_popup(&frame),
                cached.handle_popup_with_page(&frame, Some(classify_weekly(&frame)))
            );
            let signature = |s: &WeeklyScenario| s.popup_submitted.as_ref()
                .map(|p| (p.id, p.title, p.requires_multiple, p.stage));
            assert!(signature(&old) == signature(&cached), "popup state differs for {text}");
        }
    }

    #[test]
    fn ordinary_popup_direct_confirm_requires_a_single_choice_or_verified_focus() {
        let mut scenario = WeeklyScenario::new();
        let ok = obs(vec![w("确定", 0.44, 0.58)]);
        assert_eq!(scenario.handle_popup(&ok), BotAction::Confirm);

        for (confirm_y, cancel_y, direction) in [
            (0.50, 0.68, BotAction::DpadUp),
            (0.68, 0.50, BotAction::DpadDown),
        ] {
            let mut pair = obs(vec![w("确定", 0.44, confirm_y), w("取消", 0.44, cancel_y)]);
            pair.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&pair);
            for button in &mut pair.popup_buttons {
                button.luma = if button.is_confirm { 50 } else { 235 };
            }
            assert_eq!(scenario.handle_popup(&pair), direction.with_wait(250));
            assert!(matches!(scenario.handle_popup(&pair), BotAction::Wait(_)));
            assert!(matches!(scenario.handle_popup(&ok), BotAction::Wait(_)), "lost cancel label");
            assert!(scenario.seq.is_empty(), "never queue A after movement");
            for button in &mut pair.popup_buttons {
                button.luma = if button.is_confirm { 235 } else { 50 };
            }
            let mut already_focused = WeeklyScenario::new();
            assert_eq!(already_focused.handle_popup(&pair), BotAction::Confirm);
            assert_eq!(scenario.handle_popup(&pair), BotAction::Confirm);
        }
    }

    #[test]
    fn full_screen_confirmation_uses_button_not_title() {
        for (title, label) in [("本场获得的奖励", "OK"), ("本周福利发放完成", "确定"),
            ("不固定的未来标题", "确认"), ("其他活动结算提示", "下一步")]
        {
            let mut frame = obs(vec![
                Word { x: 0.36, y: 0.24, w: 0.28, h: 0.06, ..w(title, 0.36, 0.24) },
                Word { x: 0.48, y: 0.91, w: 0.04, h: 0.04, ..w(label, 0.48, 0.91) },
            ]);
            frame.probes.has_pixels = true;
            frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
            frame.popup_buttons[0].luma = 255;
            assert_eq!(classify_weekly(&frame), WkScreen::EntryPopup);
            let cfg = AppConfig::default();
            let mut scenario = WeeklyScenario::new();
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(220));
            scenario.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Confirm);
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(220));
            let mut stale = frame.clone();
            stale.evidence_stale = true;
            assert!(!verified_footer_notice(&stale));
            let mut blank_sibling = frame.clone();
            blank_sibling.probes.unlabelled_popup_button = true;
            assert!(!verified_footer_notice(&blank_sibling));
            blank_sibling.probes.unlabelled_popup_button = false;
            blank_sibling.probes.weekly_footer_unlabelled_button = true;
            assert!(!verified_footer_notice(&blank_sibling));
            let mut pair = frame;
            pair.words.push(w("取消", 0.76, 0.91));
            assert!(!verified_footer_notice(&pair));
        }
    }

    #[test]
    fn footer_fallback_restarts_when_screen_changes_and_waits_for_confirm_focus() {
        let mut frame = obs(vec![
            Word { x: 0.35, y: 0.25, w: 0.30, h: 0.06, ..w("结算通知标题", 0.35, 0.25) },
            w("取消", 0.34, 0.88),
            w("下一步", 0.57, 0.88),
        ]);
        frame.probes.has_pixels = true;
        frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
        assert_eq!(frame.popup_buttons.len(), 2);
        frame.popup_buttons[0].luma = 255;
        frame.popup_buttons[1].luma = 60;
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadRight.with_wait(250));
        assert!(s.seq.is_empty());
        assert_eq!(s.step(&frame, &cfg), BotAction::Wait(220));
        let mut focused = frame.clone();
        focused.popup_buttons[0].luma = 60;
        focused.popup_buttons[1].luma = 255;
        assert_eq!(WeeklyScenario::new().step(&focused, &cfg), BotAction::Confirm);
        let mut stale = focused.clone();
        stale.evidence_stale = true;
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&focused, &cfg), BotAction::Confirm);
        let mut s = WeeklyScenario::new();
        assert_eq!(s.step(&frame, &cfg), BotAction::DpadRight.with_wait(250));
        let mut changed = obs(vec![
            Word { text: "另一张结算通知".into(), ..frame.words[0].clone() },
            frame.words[1].clone(), frame.words[2].clone(),
        ]);
        changed.popup_buttons = frame.popup_buttons.clone();
        changed.probes = frame.probes.clone();
        changed.popup_buttons[0].luma = 60;
        changed.popup_buttons[1].luma = 255;
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.footer_stall.as_mut().unwrap().1 -= Duration::from_secs(1);
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        // No immediate retry or A on changed text, stale frames or Cancel.
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&frame, &cfg), BotAction::Wait(220));
        let mut wrong_focus = changed.clone();
        wrong_focus.popup_buttons[0].luma = 255;
        wrong_focus.popup_buttons[1].luma = 60;
        assert_eq!(s.step(&wrong_focus, &cfg), BotAction::DpadRight.with_wait(250));
        assert_eq!(s.step(&wrong_focus, &cfg), BotAction::Wait(220));
        let mut stale = changed.clone();
        stale.evidence_stale = true;
        assert_eq!(s.step(&stale, &cfg), BotAction::Wait(220));
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&changed, &cfg), BotAction::Confirm);
        s.popup_submitted.as_mut().unwrap().footer_retry.as_mut().unwrap().1 -= Duration::from_secs(2);
        assert_eq!(s.step(&changed, &cfg), BotAction::Wait(220));
        let home = obs(vec![w("前往比赛", 0.10, 0.23), w("总活动积分", 0.65, 0.30)]);
        assert!(!s.step(&home, &cfg).is_confirm());
        assert!(s.popup_submitted.is_none());
    }

    #[test]
    fn two_confirm_choices_need_distinct_confirm_focus() {
        let mut frame = obs(vec![w("确定", 0.44, 0.55), w("继续", 0.44, 0.68)]);
        frame.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&frame);
        assert!(matches!(WeeklyScenario::ordinary_popup_choice(&frame, false).0, BotAction::Wait(_)));
        frame.popup_buttons[0].luma = 240;
        frame.popup_buttons[1].luma = 80;
        assert_eq!(WeeklyScenario::ordinary_popup_choice(&frame, false).0, BotAction::Confirm);
    }

    #[test]
    fn ordinary_popup_does_not_guess_from_cancel_or_an_unlabelled_sibling() {
        let mut scenario = WeeklyScenario::new();
        let cancel = obs(vec![w("取消", 0.44, 0.64)]);
        assert!(matches!(scenario.handle_popup(&cancel), BotAction::Wait(_)));
        let mut possible_pair = obs(vec![w("OK", 0.44, 0.55)]);
        possible_pair.probes.unlabelled_popup_button = true;
        assert!(matches!(WeeklyScenario::new().handle_popup(&possible_pair), BotAction::Wait(_)));
        scenario.popup_focus_wait.as_mut().unwrap().since -= Duration::from_secs(9);
        assert_eq!(scenario.handle_popup(&cancel), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_intro_enters_highlighted_button_even_with_unrelated_close_text() {
        use crate::probes::WeeklyIntroFocus;
        let mut scenario = WeeklyScenario::new();
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83), w("关闭", 0.85, 0.11)]);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Enter;
        assert_eq!(classify_weekly(&frame), WkScreen::EventIntro);
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Detail;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::DpadUp);
        assert!(scenario.seq.is_empty(), "recheck focus instead of queuing A");
    }

    #[test]
    fn weekly_intro_backs_once_only_after_confirmed_details() {
        let mut scenario = WeeklyScenario::new();
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        assert!(scenario.press_intro_enter(&frame).is_confirm());
        let start = Instant::now() - Duration::from_millis(800);
        scenario.intro_pending = Some((start, false));
        let mut details = obs(vec![w("关闭", 0.10, 0.05); 8]);
        assert!(is_intro_detail_panel(&details));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        details.evidence_stale = true;
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        details.evidence_stale = false;
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Back.with_wait(2200)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &details), Some(BotAction::Wait(250)));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &frame), None);
        frame.probes.weekly_intro_focus = crate::probes::WeeklyIntroFocus::Enter;
        assert!(scenario.press_intro_enter(&frame).is_confirm());
    }

    #[test]
    fn weekly_intro_times_out_without_guessing_or_repeat_confirm() {
        let mut scenario = WeeklyScenario::new();
        let intro = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        assert!(scenario.press_intro_enter(&intro).is_confirm());
        scenario.intro_pending = Some((Instant::now() - Duration::from_secs(3), false));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &intro), None);
        assert_eq!(scenario.press_intro_enter(&intro), BotAction::Nothing);
        assert!(scenario.stop_requested);

        let mut scenario = WeeklyScenario::new();
        assert!(scenario.press_intro_enter(&intro).is_confirm());
        scenario.intro_pending = Some((Instant::now() - Duration::from_secs(9), false));
        assert_eq!(scenario.verify_intro_entry(WkScreen::None, &Observation::default()), Some(BotAction::Nothing));
        assert!(scenario.stop_requested);
    }

    #[test]
    fn entry_logs_only_on_state_change_and_reports_observed_progress() {
        use crate::probes::WeeklyIntroFocus;
        let mut scenario = WeeklyScenario::new();
        scenario.set_phase(WkPhase::IntroPopups);
        let mut frame = obs(vec![w("进入", 0.24, 0.73), w("详情", 0.25, 0.83)]);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Unknown;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert_eq!(scenario.verify_intro_entry(WkScreen::EventIntro, &frame), Some(BotAction::Wait(250)));
        assert_eq!(scenario.take_pending_logs().len(), 1);
        frame.probes.weekly_intro_focus = WeeklyIntroFocus::Enter;
        assert_eq!(scenario.press_intro_enter(&frame), BotAction::Confirm.with_wait(INTRO_RECHECK_MS));
        assert!(scenario.take_pending_logs()[0].contains("已识别「进入」高亮"));
        assert_eq!(
            scenario.handle_intro_popups(WkScreen::ChallengeList, MenuScreen::Unknown, &frame),
            Some(BotAction::Wait(800))
        );
        assert!(scenario.take_pending_logs()[0].contains("已识别挑战清单"));
    }

    #[test]
    fn weekly_entry_waits_after_list_confirm_and_bounds_same_slot_returns() {
        let mut scenario = WeeklyScenario::new();
        let frame = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        let config = AppConfig::default();
        for attempt in 1..=3 {
            assert_eq!(scenario.enter_next_event(&frame, &config), BotAction::DpadDown);
            for _ in 0..6 { assert_eq!(scenario.seq.next(), Some(BotAction::DpadLeft)); }
            assert_eq!(scenario.seq.next(), Some(BotAction::Confirm));
            scenario.slot_press_queued = false;
            scenario.slot_submitted = Some(Instant::now() - Duration::from_secs(3));
            assert_eq!(scenario.verify_slot_entry(WkScreen::EventsList, &frame), None);
            let result = scenario.handle_intro_popups(WkScreen::EventsList, MenuScreen::Unknown, &frame);
            assert_eq!(result, Some(if attempt == 3 { BotAction::Nothing } else { BotAction::Wait(800) }));
            let logs = scenario.take_pending_logs();
            if attempt < 3 {
                assert!(logs.iter().any(|line| line.contains(&format!("准备重试（{attempt}/3）"))));
            } else {
                assert!(logs.iter().any(|line| line.contains("连续 3 次入场未推进")));
                assert!(!logs.iter().any(|line| line.contains("准备重试")));
            }
        }
        assert!(scenario.should_stop());
        assert!(scenario.done_slots().is_empty(), "a failed entry isn't a completed event");
    }

    #[test]
    fn final_card_verifies_once_even_with_green_then_returns_to_first() {
        use crate::probes::WeeklyListFocus::AiCard;
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = AiCard;
        list.probes.weekly_card_green_checks = [true; 4];
        list.probes.weekly_list_card_edge = Some(0);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));
        assert_eq!(s.done_slots().len(), 3);
        list.probes.weekly_list_card_edge = Some(3);
        assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
        assert!(matches!(s.step(&list, &cfg), BotAction::Wait(_)));
        assert_eq!(s.entry_list_returns, 0);
        // The ordinary in-activity completion handler, not the outside check,
        // authorized backing out after inspecting the last card.
        s.slot_submitted = None;
        assert_eq!(s.retire_completed_event(), BotAction::Back);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(180));
        list.probes.weekly_list_card_edge = Some(0);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn cancelling_queued_entry_does_not_count_as_a_failed_press() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        assert_eq!(s.enter_next_event(&list, &cfg), BotAction::DpadDown);
        s.clear_dialog_navigation();
        assert_eq!(s.handle_intro_popups(WkScreen::EventsList, MenuScreen::Unknown, &list),
            Some(BotAction::Wait(220)));
        assert_eq!(s.entry_list_returns, 0);
    }

    fn w(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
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

    fn difficulty_obs(rows: &[(&str, f32)], focus: Option<u8>) -> Observation {
        let mut words = vec![w("选择赛事等级", 0.05, 0.09)];
        words.extend(rows.iter().map(|(label, y)| w(label, 0.05, *y)));
        let mut frame = obs(words);
        frame.probes.weekly_difficulty_focus = focus;
        frame
    }

    #[test]
    fn weekly_flow_home_accepts_ocr_box_jitter_but_not_stale_frames() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let home = obs(vec![
            w("总活动积分", 0.50, 0.20), w("前往比赛", 0.15, 0.35),
        ]);
        assert_eq!(classify_weekly(&home), WkScreen::EventHome);
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(800));
        let mut changed = home.clone();
        changed.words[0].x += 0.04;
        changed.evidence_stale = true;
        assert!(!scenario.step(&changed, &cfg).is_confirm());
        assert_eq!(scenario.phase, WkPhase::Flow);
        changed.evidence_stale = false;
        assert_eq!(scenario.step(&changed, &cfg), BotAction::Wait(800));
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(600));
        assert_eq!(scenario.phase, WkPhase::AtHome);
        assert_eq!(scenario.step(&home, &cfg), BotAction::PressX);
    }

    #[test]
    fn feedback_reasons_report_actual_weekly_wait_branch_and_reset() {
        use crate::probes::WeeklySettingsRow;
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let home = obs(vec![
            w("总活动积分", 0.50, 0.20), w("前往比赛", 0.15, 0.35),
            w("不该出现在反馈里的账号", 0.20, 0.69),
        ]);
        assert_eq!(scenario.step(&home, &cfg), BotAction::Wait(800));
        let reason = scenario.take_decision_reason().expect("home reason");
        assert_eq!(reason.code, "weekly_home_unstable");
        let json = serde_json::to_string(&reason).unwrap();
        assert!(!json.contains("不该出现在反馈里的账号"));
        assert!(scenario.take_decision_reason().is_none());
        scenario.set_phase(WkPhase::Settings);
        let mut settings = obs(vec![
            w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19),
            w("自动控制", 0.55, 0.47), w("开", 0.55, 0.52),
            w("弹性自动控制", 0.55, 0.61), w("关", 0.55, 0.66),
        ]);
        settings.probes.has_pixels = true;
        settings.probes.weekly_settings_focus = Some(WeeklySettingsRow::Difficulty);
        assert_eq!(scenario.step(&settings, &cfg), BotAction::Wait(600));
        let reason = scenario.take_decision_reason().expect("settings reason");
        assert_eq!(reason.code, "weekly_settings_level_unread");
        assert_eq!(reason.page, Some("活动设置"));
        assert!(reason.detail.contains("已定位"));
        let _ = scenario.step(&Observation::default(), &cfg);
        assert!(scenario.take_decision_reason().is_none());
    }

    #[test]
    fn already_highlighted_settings_difficulty_opens_once_and_waits_for_real_options() {
        use crate::probes::WeeklySettingsRow;
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "传奇".into();
        scenario.set_phase(WkPhase::Settings);
        let mut closed = obs(vec![
            w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19),
            w("顶尖球员", 0.55, 0.24), w("传奇难度", 0.23, 0.83),
            w("自动控制", 0.55, 0.47), w("开", 0.55, 0.52),
            w("弹性自动控制", 0.55, 0.61), w("关", 0.55, 0.66),
        ]);
        closed.probes.has_pixels = true;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Wait(600)));
        closed.probes.weekly_settings_focus = Some(WeeklySettingsRow::Team);
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::DpadUp.with_wait(400)));
        closed.probes.weekly_settings_focus = Some(WeeklySettingsRow::Difficulty);
        closed.evidence_stale = true;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Wait(220)));
        closed.evidence_stale = false;
        assert_eq!(scenario.handle_settings(WkScreen::EventSettings, &closed, &cfg), Some(BotAction::Confirm.with_wait(450)));
        assert!(scenario.seq.is_empty());
        assert_eq!(scenario.handle_level_dropdown(&closed, &cfg), Some(BotAction::Wait(300)));
        let mut dropdown = obs(vec![w("活动设置", 0.55, 0.08), w("赛事等级", 0.55, 0.19), w("顶尖球员", 0.55, 0.52), w("传奇", 0.55, 0.67)]);
        dropdown.probes.has_pixels = true;
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Wait(300)));
        dropdown.probes.weekly_dropdown_focus = Some(4);
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::DpadDown.with_wait(300)));
        assert!(scenario.seq.is_empty());
        dropdown.probes.weekly_dropdown_focus = Some(6);
        cfg.weekly.event_level = "超级球星".into();
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::DpadUp.with_wait(300)));
        dropdown.probes.weekly_dropdown_focus = Some(5);
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Confirm.with_wait(450)));
        assert_eq!(scenario.handle_level_dropdown(&dropdown, &cfg), Some(BotAction::Wait(300)));
        assert_eq!(scenario.handle_level_dropdown(&closed, &cfg), Some(BotAction::Wait(300)));
        assert_eq!(scenario.phase, WkPhase::Settings);
    }

    #[test]
    fn settings_dropdown_uses_physical_row_when_an_earlier_label_is_unread() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "标准".into();
        let frame = obs(vec![w("新手", 0.4, 0.2), w("标准", 0.4, 0.4)]);
        assert_eq!(scenario.handle_level_dropdown(&frame, &cfg), Some(BotAction::DpadDown));
        assert_eq!(scenario.seq.next(), Some(BotAction::DpadDown));
        assert_eq!(scenario.seq.next(), Some(BotAction::Confirm));
    }

    #[test]
    fn weekly_difficulty_from_intro_scrolls_towards_offscreen_target_then_confirms() {
        let mut scenario = WeeklyScenario::new();
        scenario.phase = WkPhase::IntroPopups;
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "新手".to_string();
        let scrolled = difficulty_obs(&[("职业", 0.20), ("顶尖球员", 0.31)], Some(3));
        assert_eq!(scenario.step(&scrolled, &cfg), BotAction::DpadUp.with_wait(1200));
        let reached = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], Some(0));
        assert_eq!(scenario.step(&reached, &cfg), BotAction::Confirm.with_wait(2400));
    }

    #[test]
    fn weekly_difficulty_navigates_visible_rows_then_reads_focus_before_confirming() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "标准".to_string();
        let rows = [("新手", 0.20), ("业余", 0.31), ("标准", 0.42)];
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(0)), &cfg), BotAction::DpadDown);
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(1)), &cfg), BotAction::DpadDown.with_wait(1400));
        assert_eq!(scenario.step(&difficulty_obs(&rows, Some(2)), &cfg), BotAction::Confirm.with_wait(2400));
    }

    #[test]
    fn weekly_difficulty_intro_ok_and_final_modal_use_distinct_actions() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let rows = [("新手", 0.20), ("业余", 0.31)];
        let mut with_ok = difficulty_obs(&rows, None);
        with_ok.words.push(w("OK", 0.45, 0.56));
        assert_eq!(scenario.step(&with_ok, &cfg), BotAction::Confirm.with_wait(2500));
        let mut modal = obs(vec![w("是否要选择传奇？", 0.40, 0.38),
                                  w("进入", 0.45, 0.52), w("取消", 0.45, 0.64)]);
        modal.popup_buttons = crate::popup_brain::PopupBrain::find_buttons(&modal);
        for b in &mut modal.popup_buttons {
            b.luma = 230;
            b.accent = if b.label == "取消" { 0.9 } else { 0.0 };
        }
        assert_eq!(scenario.step(&modal, &cfg), BotAction::DpadUp.with_wait(250));
        assert!(!scenario.step(&modal, &cfg).is_confirm());
        for b in &mut modal.popup_buttons {
            b.accent = if b.label == "进入" { 0.9 } else { 0.0 };
        }
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Confirm.with_wait(2600));
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Wait(450));
        assert_eq!(scenario.step(&obs(vec![]), &cfg), BotAction::Wait(450));
        assert_eq!(scenario.step(&modal, &cfg), BotAction::Wait(450));
    }

    #[test]
    fn weekly_difficulty_stops_after_twelve_moves_without_focus() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut frame = difficulty_obs(&[("职业", 0.20), ("顶尖球员", 0.31)], None);
        frame.words.push(w("OK", 0.30, 0.91)); // 底栏不是说明弹窗。
        for i in 0..12 {
            let direction = if i < 6 { BotAction::DpadDown } else { BotAction::DpadUp };
            assert_eq!(scenario.step(&frame, &cfg), direction.with_wait(1200));
        }
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_verified_difficulty_waits_for_new_page_and_does_not_repeat_a() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        cfg.weekly.event_level = "新手".into();
        let same = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], Some(0));
        assert_eq!(scenario.step(&same, &cfg), BotAction::Confirm.with_wait(2400));
        // 墙钟窗口内只等不重复按 A（慢机页面转换慢）；窗口过期才停机。
        for _ in 0..5 {
            assert_eq!(scenario.step(&same, &cfg), BotAction::Wait(650));
        }
        assert!(!scenario.should_stop());
        scenario.difficulty_submit_deadline = Some(Instant::now());
        assert_eq!(scenario.step(&same, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_difficulty_rejects_invalid_config_and_handles_collapsed_rows() {
        let mut scenario = WeeklyScenario::new();
        let mut cfg = AppConfig::default();
        let frame = difficulty_obs(&[("新手业余", 0.20)], Some(0));
        cfg.weekly.event_level.clear();
        for _ in 0..14 {
            assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(600));
        }
        cfg.weekly.event_level = "业余".to_string();
        assert_eq!(scenario.step(&frame, &cfg), BotAction::DpadDown.with_wait(1200));
    }

    #[test]
    fn weekly_difficulty_probe_uses_current_bgra_highlight() {
        let words = difficulty_obs(&[("新手", 0.20), ("业余", 0.31)], None).words;
        let mut frame = v2_vision::Frame {
            w: 640,
            h: 480,
            stride: 640 * 4,
            bgra: vec![0; 640 * 480 * 4],
            dbg: String::new(),
        };
        assert_eq!(crate::probes::compute_screen_probes(&frame, &words).weekly_difficulty_focus, None);
        for y in 140..170 {
            frame.bgra[y * 640 * 4..(y * 640 + 140) * 4].fill(255);
        }
        assert_eq!(crate::probes::compute_screen_probes(&frame, &words).weekly_difficulty_focus, Some(1));
    }

    /// 全场结算页：比分 a-b（内容键随比分变）。
    fn fulltime_obs(a: &str, b: &str) -> Observation {
        obs(vec![
            w("全场", 0.45, 0.10),
            w(a, 0.30, 0.50),
            w("-", 0.48, 0.50),
            w(b, 0.60, 0.50),
        ])
    }

    #[test]
    fn weekly_moves_on_cards_only_after_ai_tab_and_card_are_verified() {
        use crate::probes::WeeklyListFocus::*;
        let cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.59, 0.08)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = AiTab;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadDown.with_wait(500));
        list.probes.weekly_list_focus = Unknown;
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(220));
        list.probes.weekly_list_focus = AiCard;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft);
        assert!(s.slot_press_queued);
        list.probes.weekly_list_focus = PlayersCard;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadUp.with_wait(500));
        assert!(!s.slot_press_queued);
        assert!(s.seq.is_empty());
        list.probes.weekly_list_focus = PlayersTab;
        assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft.with_wait(500));
    }

    #[test]
    fn weekly_conflicting_hub_focus_never_sends_a_direction_to_another_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut o = c_hub(&[("锦标赛", 0.10), ("活动", 0.40), ("eFootball联赛", 0.75)], None);
        o.hub_focus_needs_retry = true;
        for _ in 0..8 { assert_eq!(s.step(&o, &cfg), BotAction::Wait(180)); }
        s.hub_focus_wait_since = Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(s.step(&o, &cfg), BotAction::Nothing);
        assert!(s.should_stop());
    }

    #[test]
    fn weekly_enters_focused_event_despite_changing_hub_artwork() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut entered = false;
        for round in 0..5 {
            let mut frame = obs(vec![
                w("比赛", 0.08, 0.08),
                w("锦标赛", 0.10, 0.70),
                w("活动", 0.40, 0.70),
                w("eFootball联赛", 0.72, 0.70),
                w(&format!("Ranking Event {round}"), 0.12, 0.32),
            ]);
            frame.focused_hub_slot = Some(1);
            assert_eq!(classify_menu(&frame), MenuScreen::MatchHub);
            match scenario.step(&frame, &cfg) {
                action if action.is_confirm() => { entered = true; break; }
                BotAction::Wait(_) => {}
                other => panic!("活动已聚焦，意外动作 {other:?}"),
            }
        }
        assert!(entered, "卡面 OCR 波动时仍应确认活动入口");
    }

    #[test]
    fn weekly_guidance_stops_on_hub_with_only_activity_title_read() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert!(scenario.guide.step(false, false, true, false, false).is_some());
        let mut frame = obs(vec![w("比赛", 0.08, 0.08), w("活动", 0.40, 0.70)]);
        frame.focused_hub_slot = Some(1);
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        assert!(!scenario.guide.is_guiding());
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Confirm);
    }

    fn c_hub(titles: &[(&str, f32)], focus: Option<usize>) -> Observation {
        let mut words = vec![w("比赛", 0.08, 0.08)];
        words.extend(titles.iter().map(|(title, x)| w(title, *x, 0.70)));
        let mut frame = obs(words);
        frame.focused_hub_slot = focus;
        frame
    }

    #[test]
    fn c_hub_uses_canonical_direction_for_offscreen_target_then_confirms_focus() {
        let cfg = AppConfig::default();
        for (start, direction) in [("锦标赛", BotAction::DpadRight), ("我的联赛", BotAction::DpadLeft)] {
            let mut scenario = WeeklyScenario::new();
            // 活动在屏外：C# 按当前焦点的标题推方向，左右都可。
            let hidden = c_hub(&[(start, 0.40)], Some(1));
            assert_eq!(scenario.step(&hidden, &cfg), BotAction::Wait(500));
            assert_eq!(scenario.step(&hidden, &cfg), direction.with_wait(350));
            let visible = c_hub(&[("活动", 0.40)], Some(1));
            assert_eq!(scenario.step(&visible, &cfg), BotAction::Confirm);
        }
    }

    #[test]
    fn c_hub_uses_visible_delta_and_rechecks_until_target_is_focused() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let titles = [("锦标赛", 0.10), ("活动", 0.40), ("eFootball联赛", 0.73)];
        let from_right = c_hub(&titles, Some(2));
        assert_eq!(scenario.step(&from_right, &cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&from_right, &cfg), BotAction::DpadLeft.with_wait(350));
        let focused = c_hub(&titles, Some(1));
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Confirm);
    }

    fn begin_focused_activity_entry(scenario: &mut WeeklyScenario, cfg: &AppConfig) {
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.40)], Some(1));
        assert_eq!(scenario.step(&frame, cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&frame, cfg), BotAction::Confirm);
    }

    #[test]
    fn release_replay_weekly_setup_waits_for_the_activity_list() {
        let mut scenario = WeeklyScenario::new();
        let cfg = AppConfig::default();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let popup = obs(vec![w("设置专用比赛计划", 0.4, 0.38), w("OK", 0.45, 0.66)]);
        let mut stale = popup.clone();
        stale.evidence_stale = true;
        assert!(matches!(scenario.step(&stale, &cfg), BotAction::Wait(_)));
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Confirm);
        // The delayed/cached popup frame must not trigger another A.
        assert!(matches!(scenario.step(&stale, &cfg), BotAction::Wait(_)));
        assert!(scenario.hub_step > 0);
        assert_eq!(scenario.phase, WkPhase::Flow);
        let list = obs(vec![w("对阵AI", 0.2, 0.06), w("对阵玩家", 0.5, 0.06)]);
        assert_eq!(classify_weekly(&list), WkScreen::EventsList);
        assert_eq!(scenario.step(&list, &cfg), BotAction::DpadDown);
        assert_eq!(scenario.hub_step, 0);
        assert_eq!(scenario.phase, WkPhase::IntroPopups);
    }

    #[test]
    fn hub_entry_does_not_confirm_foreign_or_multi_button_popup() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let foreign = obs(vec![
            w("对阵AI", 0.2, 0.06),
            w("其他提示", 0.4, 0.38),
            w("OK", 0.45, 0.60),
        ]);
        assert_eq!(classify_weekly(&foreign), WkScreen::EntryPopup);
        assert!(matches!(scenario.step(&foreign, &cfg), BotAction::Wait(_)));
        // Only after the old settling budget do foreign screens consume recovery attempts.
        scenario.hub_submitted = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(scenario.step(&foreign, &cfg), BotAction::Wait(1500));
        let multi = obs(vec![
            w("设置专用比赛计划", 0.4, 0.38),
            w("OK", 0.45, 0.60),
            w("取消", 0.45, 0.75),
        ]);
        assert_eq!(scenario.step(&multi, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&multi, &cfg), BotAction::Back.with_wait(2200));
    }

    #[test]
    fn release_replay_weekly_retries_are_bounded() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let popup = obs(vec![w("设置专用比赛计划", 0.4, 0.38), w("OK", 0.45, 0.66)]);
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Confirm);
        assert!(matches!(scenario.step(&popup, &cfg), BotAction::Wait(_)));
        scenario.popup_submitted.as_mut().unwrap().since -= Duration::from_secs(9);
        assert_eq!(scenario.step(&popup, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn weekly_hub_recovery_remains_bounded_after_the_settling_window() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        begin_focused_activity_entry(&mut scenario, &cfg);
        let unknown = obs(vec![w("苏格兰足球超级联赛", 0.40, 0.50), w("返回", 0.10, 0.90)]);
        for _ in 0..4 {
            assert!(matches!(scenario.step(&unknown, &cfg), BotAction::Wait(_)));
        }
        assert_eq!(scenario.hub_entry_rounds, 0);
        scenario.hub_submitted = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Wait(1500));
        assert_eq!(scenario.step(&unknown, &cfg), BotAction::Back.with_wait(2200));
    }

    #[test]
    fn c_hub_limits_relative_moves_without_homing_or_blind_confirm() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.40)], Some(0));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        for _ in 0..4 {
            assert_eq!(scenario.step(&frame, &cfg), BotAction::DpadRight.with_wait(350));
        }
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn c_hub_recovers_from_missing_focus_without_moving_or_resetting() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.73)], None);
        for _ in 0..6 { assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180)); }
        let focused = c_hub(&[("锦标赛", 0.10), ("活动", 0.73)], Some(2));
        assert_eq!(scenario.step(&focused, &cfg), BotAction::Confirm);
        assert_eq!(scenario.hub_step, 1);
    }

    #[test]
    fn c_hub_without_readable_focus_or_titles_never_guesses() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("友谊", 0.40)], None);
        for _ in 0..8 { assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180)); }
        scenario.hub_focus_wait_since = Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Nothing);
        assert!(scenario.should_stop());
    }

    #[test]
    fn c_hub_conflicting_titles_in_target_slot_do_not_press_a() {
        let cfg = AppConfig::default();
        let mut scenario = WeeklyScenario::new();
        let frame = c_hub(&[("锦标赛", 0.10), ("活动", 0.39), ("我的联赛", 0.53)], Some(1));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(500));
        assert_eq!(scenario.step(&frame, &cfg), BotAction::Wait(180));
        assert!(scenario.hub_submitted.is_none());
    }

    #[test]
    fn streak_resets_when_same_screen_content_changes() {
        // P1-2：同名界面（FullTime）、内容变了（比分 2-1 → 3-1）→ streak 重置。
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let a = fulltime_obs("2", "1");
        let b = fulltime_obs("3", "1");
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 1);
        // 内容变了：重置，不再累加。
        assert_eq!(s.step(&b, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        // 内容变回去：键又不同，仍重置。
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 0);
        // 再来一帧相同内容：重新累加。
        assert_eq!(s.step(&a, &cfg), BotAction::Confirm);
        assert_eq!(s.streak, 1);
    }

    #[test]
    fn settlement_watchdog_warns_once_after_30s() {
        // P2-7：同一结算页内容 30 秒不变且仍在按 A → 只报一次错。
        let mut s = WeeklyScenario::new();
        let t0 = Instant::now();
        let a = fulltime_obs("2", "1");
        let b = fulltime_obs("3", "1");
        let confirm = BotAction::Confirm;
        // 首帧：记下内容与起点，不报警。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0);
        assert!(s.take_pending_logs().is_empty());
        // 29 秒后仍不动：不报警。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(29));
        assert!(s.take_pending_logs().is_empty());
        // 31 秒：报一次。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(31));
        let logs = s.take_pending_logs();
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("结算页"));
        // 再过 30 秒：不再重复报。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &a, t0 + Duration::from_secs(61));
        assert!(s.take_pending_logs().is_empty());
        // 内容变了：重新计时，29 秒内不报警，31 秒再报一次。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(62));
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(91));
        assert!(s.take_pending_logs().is_empty());
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(93));
        assert_eq!(s.take_pending_logs().len(), 1);
        // 非 A 动作：复位，下一帧重新计时，不报警。
        s.note_settlement_stuck(
            MenuScreen::FullTime,
            &BotAction::Wait(500),
            &b,
            t0 + Duration::from_secs(94),
        );
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(95));
        assert!(s.take_pending_logs().is_empty());
        // 非结算页：同样复位。
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(126));
        assert_eq!(s.take_pending_logs().len(), 1);
        s.note_settlement_stuck(MenuScreen::MatchHub, &confirm, &b, t0 + Duration::from_secs(127));
        s.note_settlement_stuck(MenuScreen::FullTime, &confirm, &b, t0 + Duration::from_secs(128));
        assert!(s.take_pending_logs().is_empty());
    }

    #[test]
    fn is_at_menu_on_module_home_pages() {
        // P1-4：C# `isModuleHome` = 活动列表 / 活动主页 / 阵容挑战主页 / 挑战清单。
        let s = WeeklyScenario::new();
        assert!(s.is_at_menu(&obs(vec![w("挑战清单", 0.3, 0.3)])));
        assert!(!s.is_at_menu(&obs(vec![w("无关词", 0.3, 0.3)])));
    }

    #[test]
    fn category_labels_are_not_weekly_tabs() {
        for text in ["对阵AI类别", "对阵玩家类别"] {
            assert!(!has_match_tab_row(&obs(vec![w(text, 0.2, 0.06)])));
        }
        assert!(has_match_tab_row(&obs(vec![w("对阵AI", 0.2, 0.06)])));
    }

    #[test]
    fn challenge_card_is_only_counted_after_entering_it() {
        let mut scenario = WeeklyScenario::new();
        let mut card = w("01", 0.2, 0.2);
        card.h = 0.10;
        let list = obs(vec![card]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, &list), Some(BotAction::DpadLeft));
        for _ in 0..2 {
            assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, &list), Some(BotAction::Wait(800)));
        }
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, &list), Some(BotAction::DpadLeft));
        assert!(scenario.challenge_tried.is_empty());
        assert!(scenario.done_slots.is_empty());
        scenario.handle_challenge_list(WkScreen::EventHome, &list);
        assert!(scenario.challenge_pending.is_none());
        assert!(scenario.challenge_tried.contains(&1));
    }

    #[test]
    fn challenge_tail_probe_finds_card_on_next_page() {
        let mut scenario = WeeklyScenario::new();
        scenario.challenge_tried.extend([1, 2]);
        let card = |index: &str, x| {
            let mut card = w(index, x, 0.2);
            card.h = 0.10;
            card
        };
        let first = obs(vec![card("01", 0.2), card("02", 0.45)]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, &first), Some(BotAction::DpadLeft));
        assert!(scenario.done_slots.is_empty());
        while scenario.seq.next().is_some() {}

        let next = obs(vec![card("02", 0.2), card("03", 0.45)]);
        assert_eq!(scenario.handle_challenge_list(WkScreen::ChallengeList, &next), Some(BotAction::DpadLeft));
        assert_eq!(scenario.challenge_pending, Some(3));
        let actions: Vec<_> = std::iter::from_fn(|| scenario.seq.next()).collect();
        assert!(actions.ends_with(&[BotAction::DpadRight, BotAction::DpadRight, BotAction::Confirm]));
    }

    #[test]
    fn exhausted_challenge_advances_to_the_next_event_slot() {
        let mut scenario = WeeklyScenario::new();
        let mut card = w("01", 0.2, 0.2);
        card.h = 0.10;
        scenario.slot_index = 1;
        scenario.challenge_tried.insert(1);
        scenario.challenge_checked.insert(1);
        scenario.challenge_highest = 1;
        scenario.challenge_tail_probes = 2;
        assert_eq!(
            scenario.handle_challenge_list(WkScreen::ChallengeList, &obs(vec![card])),
            Some(BotAction::Back)
        );
        assert_eq!(scenario.handle_challenge_retreat(WkScreen::EventSettings), Some(BotAction::Back));
        scenario.handle_challenge_retreat(WkScreen::EventsList);
        assert!(scenario.challenge_tried.is_empty());
        scenario.enter_next_event(&obs(vec![]), &AppConfig::default());
        assert_eq!(scenario.slot_index(), 2);
    }

    #[test]
    fn unknown_screen_returns_nothing_and_residual_pages_suppress_popup_brain() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        assert_eq!(s.step(&obs(vec![w("未知提示", 0.5, 0.5)]), &cfg), BotAction::Nothing);
        assert!(s.suppress_popup_brain(&obs(vec![w("我的联赛物品", 0.4, 0.3)])));
        assert!(!s.suppress_popup_brain(&obs(vec![w("活动列表", 0.4, 0.2)])));
    }

    #[test]
    fn list_skips_green_checks_and_selects_the_next_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        let mut list = obs(vec![w("对阵AI", 0.38, 0.08), w("对阵玩家", 0.58, 0.08)]);
        list.probes.weekly_card_green_checks = [true, true, true, false];
        assert_eq!(s.step(&list, &cfg), BotAction::DpadDown);
        assert_eq!(s.slot_index(), 3);
        assert_eq!(s.done_slots().len(), 3);
        for _ in 0..6 { assert_eq!(s.step(&list, &cfg), BotAction::DpadLeft); }
        for _ in 0..3 { assert_eq!(s.step(&list, &cfg), BotAction::DpadRight); }
        assert_eq!(s.step(&list, &cfg), BotAction::Confirm);
    }

    #[test]
    fn weekly_retreat_sees_the_list_instead_of_confirming_the_same_card() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        s.slot_index = 2;
        assert_eq!(s.retire_completed_event(), BotAction::Back);
        let mut list = obs(vec![w("对库AI", 0.38, 0.07), w("对陈玩京", 0.58, 0.07),
                                w("返回", 0.07, 0.92), w("继续", 0.79, 0.80)]);
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = crate::probes::WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true, true, true, false];
        list.detects.push(crate::Detect { c: 2, s: 0.90, x: 0.69, y: 0.78, w: 0.21, h: 0.05 });
        list.words.push(w("European Club", 0.47, 0.31));
        list.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "继续".into(), is_confirm: true, center_x: 0.50, center_y: 0.80,
            w: 0.04, h: 0.04, luma: 41, accent: 0.02,
        });
        assert_eq!(classify_weekly(&list), WkScreen::EventsList);
        assert_eq!(s.step(&list, &cfg), BotAction::Wait(800));
        assert_eq!(s.slot_index(), 3);
        assert_eq!(s.step(&list, &cfg), BotAction::DpadRight.with_wait(180));

        list.words.push(w("OK", 0.49, 0.64));
        assert_eq!(classify_weekly(&list), WkScreen::EntryPopup);
    }

    #[test]
    fn all_verified_slots_can_stop_or_handoff() {
        let list = obs(vec![w("对阵AI", 0.2, 0.08), w("对阵玩家", 0.4, 0.08)]);
        let mut cfg = AppConfig::default();
        let mut s = WeeklyScenario::new();
        s.done_slots.extend(0..4);
        assert_eq!(s.step(&list, &cfg), BotAction::Nothing);
        assert!(s.should_stop());

        let mut s = WeeklyScenario::new();
        s.done_slots.extend(0..4);
        cfg.weekly.after_complete_module = "intl".to_string();
        assert_eq!(s.step(&list, &cfg), BotAction::Back);
        assert!(!s.should_stop());
        let hub = obs(vec![
            w("比赛", 0.15, 0.08), w("锦标赛", 0.2, 0.6),
            w("活动", 0.5, 0.6), w("我的联赛", 0.8, 0.6),
        ]);
        assert_eq!(s.step(&hub, &cfg), BotAction::Nothing);
        assert_eq!(s.take_handoff(), Some("intl".to_string()));
    }

    fn event_reward_home(next: &str, amount_width: f32, green: bool) -> Observation {
        let mut o = obs(vec![
            w("前往比赛", 0.15, 0.20), w("总活动积分", 0.37, 0.20),
            w("距离下个奖励还差910点积分", 0.67, 0.41),
            Word { w: amount_width, ..w(next, 0.73, 0.49) },
        ]);
        o.probes.weekly_main_reward_green_check = green;
        o
    }

    #[test]
    fn event_home_retires_only_for_a_fresh_main_check_and_exact_right_side_100_gp() {
        let cfg = AppConfig::default();
        for (reward, width, green, completed) in [
            ("100 GP", 0.049, true, true), ("１００ ＧＰ", 0.049, true, true),
            ("99 GP", 0.049, true, false), ("101 GP", 0.049, true, false),
            ("２００ ＧＰ", 0.049, true, false), ("４９９ ＧＰ", 0.049, true, false),
            ("100 点积分", 0.049, true, false),
            ("500 GP", 0.049, true, false), ("10,000 GP", 0.070, true, false),
            ("100 GP", 0.070, true, false), ("1,000 GP", 0.049, true, false),
            ("随机位置代币×1", 0.095, true, false), ("随机技巧代币×1", 0.095, true, false),
            ("100 GP", 0.049, false, false),
        ] {
            let mut o = event_reward_home(reward, width, green);
            o.words[2].text = if completed { "距离下个奖励还差760点积分" }
                else { "距离下个奖励还差100点积分" }.into();
            if !completed {
                o.words.push(w("获得的主要奖励", 0.67, 0.59));
                o.words.push(Word { w: 0.049, ..w("100 GP", 0.73, 0.66) });
                o.words.push(Word { w: 0.049, ..w("100 GP", 0.23, 0.49) });
            }
            assert_eq!(is_main_reward_done(&o), completed, "{reward} green={green}");
            let mut s = WeeklyScenario::new();
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(800));
            assert_eq!(s.step(&o, &cfg), BotAction::Wait(600));
            if completed { assert_eq!(s.step(&o, &cfg), BotAction::Wait(150)); }
            assert_eq!(s.step(&o, &cfg), if completed { BotAction::Back } else { BotAction::PressX });
            assert_eq!(s.done_slots().contains(&0), completed);
        }
        let mut fragmented = event_reward_home("100", 0.022, true);
        fragmented.words.push(Word { w: 0.018, ..w("GP", 0.758, 0.492) });
        assert!(is_main_reward_done(&fragmented));
        fragmented.words.push(Word { w: 0.020, ..w("1,", 0.716, 0.49) });
        assert!(!is_main_reward_done(&fragmented), "must not take a subset of the amount row");
        let mut stale = event_reward_home("100 GP", 0.049, true);
        stale.evidence_stale = true;
        assert!(!is_main_reward_done(&stale));
        stale.evidence_stale = false;
        stale.mostly_black = true;
        assert!(!is_main_reward_done(&stale));
    }

    #[test]
    fn weekly_own_screens_suppress_popup_brain() {
        let s = WeeklyScenario::new();
        let events_list = obs(vec![
            w("对阵AI", 0.2, 0.08),
            w("对阵玩家", 0.4, 0.08),
            w("进入", 0.2, 0.6),
            w("返回", 0.1, 0.9),
        ]);
        assert!(s.suppress_popup_brain(&events_list));

        let event_intro = obs(vec![w("进入", 0.8, 0.5), w("详情", 0.8, 0.6)]);
        assert!(s.suppress_popup_brain(&event_intro));

        let generic_popup = obs(vec![w("OK", 0.5, 0.7)]);
        assert!(!s.suppress_popup_brain(&generic_popup));
    }

    #[test]
    fn release_replay_weekly_reward_conflict_never_retires() {
        let cfg = AppConfig::default();
        let done = event_reward_home("100 GP", 0.049, true);
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        s.review_frame(&done, false, &mut |_| panic!("stale crop"));
        assert!(!s.needs_frame_review());
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        for i in 1..=3 {
            s.review_frame(&done, true, &mut |_| Some("1,000 GP".into()));
            let action = s.step(&done, &cfg);
            assert_eq!(action, if i == 3 { BotAction::Nothing } else { BotAction::Wait(150) });
            assert!(s.done_slots().is_empty());
        }
        assert!(s.should_stop());
        s.reset();
        assert!(!s.needs_frame_review());
        let mut tiny = event_reward_home("100 GP", 0.049, true);
        tiny.words[2].text = "距离下个奖助还差910点积分".into();
        assert!(is_main_reward_done(&tiny));
        tiny.words[2].text = "距离下个奖助".into();
        assert!(!is_main_reward_done(&tiny));
        for bad in ["0 GP", "000 GP", "050 GP"] {
            assert!(!is_main_reward_done(&event_reward_home(bad, 0.049, true)));
        }
    }

    #[test]
    fn launch_and_queued_launch_recheck_the_same_verified_reward_gate() {
        let cfg = AppConfig::default();
        let mut done = event_reward_home("100 GP", 0.049, true);
        done.probes.has_pixels = true;
        done.probes.league_go_match_focused = true;
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        assert_eq!(s.step(&done, &cfg), BotAction::Back);
        assert_eq!(s.phase, WkPhase::Retreating);
        assert!(s.done_slots().contains(&0));

        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.seq.align_launch(0, 1), BotAction::DpadUp);
        s.seq_screen = Some((WkScreen::EventHome, MenuScreen::Unknown));
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(350));
        assert_eq!(s.step(&done, &cfg), BotAction::Wait(150));
        assert_eq!(s.step(&done, &cfg), BotAction::Back);
        assert!(s.done_slots().contains(&0));

        let mut pending = event_reward_home("10,000 GP", 0.070, true);
        pending.probes.has_pixels = true;
        pending.probes.league_go_match_focused = true;
        let mut s = WeeklyScenario::new();
        s.set_phase(WkPhase::LaunchReady);
        assert_eq!(s.step(&pending, &cfg), BotAction::Confirm);
        assert!(s.done_slots().is_empty());
    }

    #[test]
    fn launch_ready_retires_team_effort_when_activity_completed() {
        let mut s = WeeklyScenario::new();
        let cfg = AppConfig::default();
        s.set_phase(WkPhase::LaunchReady);
        let mut o = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            w("活动已完成", 0.6, 0.5),
        ]);
        o.probes.has_pixels = true;
        o.probes.league_go_match_focused = true;
        assert_eq!(s.step(&o, &cfg), BotAction::Back);
        assert_eq!(s.phase, WkPhase::Retreating);
        assert!(s.done_slots().contains(&0));
    }

    #[test]
    fn r1_team_effort_deduplicates_single_100gp_and_requires_two_distinct_boxes() {
        let word_box = |text: &str, x: f32, y: f32, w: f32, h: f32| crate::Word {
            text: text.to_string(),
            x,
            y,
            w,
            h,
            score: 0.96,
        };
        // 1) 单处 (0.55, 0.60, 0.09, 0.04) 即使与拆分 "100"+"GP" / 重叠框同时出现也不重复计数。
        let single_with_split = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            word_box("100", 0.55, 0.60, 0.045, 0.04),
            word_box("GP", 0.595, 0.60, 0.045, 0.04),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
        ]);
        assert!(!super::is_activity_completed(&single_with_split));

        // 2) 区域外干扰 (cx <= 0.35 或 cy <= 0.50) 不计入。
        let out_of_region = obs(vec![
            word_box("100 GP", 0.20, 0.60, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.40, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
        ]);
        assert!(!super::is_activity_completed(&out_of_region));

        // 3) 两处空间独立框 (y=0.60 与 y=0.72) 触发双框兜底完成。
        let two_distinct = obs(vec![
            w("前往比赛", 0.15, 0.2),
            w("赛程表", 0.15, 0.4),
            word_box("100 GP", 0.55, 0.60, 0.09, 0.04),
            word_box("100 GP", 0.55, 0.72, 0.09, 0.04),
        ]);
        assert!(super::is_activity_completed(&two_distinct));

        // 4) 空白与明确完成文案。
        assert!(!super::is_activity_completed(&obs(vec![])));
        assert!(super::is_activity_completed(&obs(vec![w("收件箱领取奖励", 0.6, 0.5)])));
    }
}
