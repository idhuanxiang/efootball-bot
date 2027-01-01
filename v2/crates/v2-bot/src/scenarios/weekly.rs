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
use crate::screen_predicates::{has_ai_ladder_evidence, looks_like_league_home};
use crate::post_match::{is_reward_track, PostMatchActivityController};
use crate::scenarios::{
    classify_menu, cx, cy, detect_difficulty_options,
    has_ocr_ok_button, has_ok_button, norm, word_contains, MenuScreen, Seq, DIFFICULTIES,
};
use crate::{BotAction, Observation, Scenario};

/// Normal completion, not a recovery failure or an operator interruption.
pub const WEEKLY_COMPLETED_STOP_REASON: &str = "对阵 AI 活动已逐张核验完成，自动停止挂机";

#[derive(Default)]
struct TailScan {
    index: i32,
    from: Option<crate::probes::WeeklyListPosition>,
    settling: Option<(crate::probes::WeeklyListPosition, bool)>,
    left_moves: u8,
    retried: bool,
}


mod challenge;
mod classify;
mod popup;
mod reward;
mod settings;

pub(crate) use classify::{challenge_wins, failed_challenge_home};
pub use reward::is_main_reward_done;
pub use classify::{WkScreen, is_weekly_only, is_activity_completed, is_team_effort_home, is_player_card_restrict_popup, is_match_plan_invalid_popup, is_squad_lineup_edit, is_auto_config_options_popup, is_challenge_unlock_popup, has_challenge_list_card_numbers, is_advice_panel, is_event_difficulty_page, is_team_confirm_popup, is_region_select_page, is_team_select_page, is_tournament_page, classify_weekly, WkActivitySettings, parse_activity_settings, WkChallengeCard, scan_challenge_cards, is_challenge_card_home, challenge_progress_done, is_intro_detail_panel};
pub(crate) use classify::{describe_weekly_screen, is_pause_without_skip, verified_footer_notice, is_verified_activity_points_award};
#[allow(unused_imports)]
use classify::{INTRO_RECHECK_MS, is_intro_destination, has_squad_sidebar, has_match_tab_row, is_event_difficulty_confirm_popup, has_random_chip, challenge_list_visual_evidence, setup_over_contract_reward, home_notice, verified_home_notice, activity_points_receipt_title, activity_settings_switch_rows, verified_next_opponent, next_opponent_title, verified_loan_players, loan_players_title};
use challenge::{ChallengeProbe, PlayedChallenge};
use popup::{PopupFocusWait, WeeklyPopupId, WeeklyPopupSubmission};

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
    /// Only a challenge detail has completed; verify the parent before marking any event.
    CompletedChallengeReturn,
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
    track_confirm: crate::post_match::RewardTrackGate,
    track_confirm_pending: bool,
    slot_press_queued: bool,
    slot_submitted: Option<Instant>,
    final_card_submitted: Option<i32>,
    tail: TailScan,
    pixel_list_seen: bool,
    final_card_waits: u8,
    final_card_return_moves: u8,
    hub_submitted: Option<Instant>,
    entry_retry_slot: Option<i32>,
    entry_list_returns: u8,
    slot_entry_return_verified: bool,
    entry_log_state: Option<EntryLogState>,
    challenge_pending: Option<i32>,
    retreat_started: Option<Instant>,
    failed_return: Option<(i32, Instant)>,
    challenge_replay: Option<PlayedChallenge>,
    challenge_active: Option<i32>,
    challenge_entry_tries: u8,
    challenge_entry_waits: u8,
    challenge_tried: HashSet<i32>,
    challenge_checked: HashSet<i32>,
    challenge_highest: i32,
    challenge_tail_probes: u8,
    challenge_pair_focus_moves: u8,
    challenge_pair_right_probes: u8,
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
    difficulty_loading_anchor: Option<Instant>,
    difficulty_submit_retried: bool,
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
            track_confirm: crate::post_match::RewardTrackGate::default(),
            track_confirm_pending: false,
            slot_press_queued: false,
            slot_submitted: None,
            final_card_submitted: None,
            tail: TailScan::default(),
            pixel_list_seen: false,
            final_card_waits: 0,
            final_card_return_moves: 0,
            hub_submitted: None,
            entry_retry_slot: None,
            entry_list_returns: 0,
            slot_entry_return_verified: false,
            entry_log_state: None,
            challenge_pending: None,
            retreat_started: None,
            failed_return: None,
            challenge_replay: None,
            challenge_active: None,
            challenge_entry_tries: 0,
            challenge_entry_waits: 0,
            challenge_tried: HashSet::new(),
            challenge_checked: HashSet::new(),
            challenge_highest: 0,
            challenge_tail_probes: 0,
            challenge_pair_focus_moves: 0,
            challenge_pair_right_probes: 0,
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
            difficulty_loading_anchor: None,
            difficulty_submit_retried: false,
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
        let focus = if wk == WkScreen::EventsList {
            format!("{:?} · 边界={:?}", obs.probes.weekly_list_focus, obs.probes.weekly_list_card_edge)
        } else {
            obs.focused_hub_slot.map_or_else(|| "未识别".to_owned(), |i| (i + 1).to_string())
        };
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

    /// Only a verified destination on the difficulty submission path can
    /// override a clipped generic page classification. No broad page changes.
    fn difficulty_transition_menu(&self, wk: WkScreen, obs: &Observation) -> MenuScreen {
        if wk != WkScreen::None {
            return MenuScreen::Unknown;
        }
        let menu = classify_menu(obs);
        if (self.difficulty_modal_submitted || self.difficulty_submit_deadline.is_some())
            && self.popup_submitted.is_none()
            && self.slot_submitted.is_none()
            && self.hub_submitted.is_none()
            && !matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. } | ChallengeProbe::BackSent)
            && super::pre_match::stadium_after_difficulty(obs, menu, false)
        {
            MenuScreen::MatchStartPage
        } else {
            menu
        }
    }

    fn note_decision(&mut self, code: &'static str, page: &'static str, detail: &'static str) {
        self.decision_reason = Some(crate::scenario::DecisionReason::new(code, Some(page), detail));
    }

    fn set_phase(&mut self, phase: WkPhase) {
        self.reward = Default::default();
        self.retreat_started = (phase == WkPhase::ChallengeRetreat).then(Instant::now);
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
            self.logs.push(format!("[周活动] 已核验 {} 张对阵 AI 活动卡，返回比赛页接力", self.done_slots.len()));
            self.set_phase(WkPhase::Handoff);
            return BotAction::Back;
        }
        self.logs
            .push(format!("[周活动] 已核验 {} 张对阵 AI 活动卡，自动停止挂机", self.done_slots.len()));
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
        self.pixel_list_seen |= obs.probes.has_pixels;
        if self.pixel_list_seen && !obs.probes.has_pixels {
            return self.wait_for_tail();
        }
        while self.slot_index < 6 {
            let slot = self.slot_index;
            if self.done_slots.contains(&slot) {
                self.slot_index += 1;
            } else if !obs.evidence_stale && !obs.mostly_black
                && slot < 4
                && (!self.pixel_list_seen || (slot < 3 && obs.probes.weekly_list_card_edge == Some(0)))
                && obs.probes.weekly_card_green_checks[slot as usize]
            {
                self.done_slots.insert(slot);
                self.slot_index += 1;
                let (cards, badges) = crate::visual_signals::weekly(obs);
                let basis = if badges & (1 << slot) != 0 { " · 卡片与奖励标记均吻合" }
                    else if cards & (1 << slot) != 0 { " · 卡片位置吻合" } else { "" };
                self.logs.push(format!("[周活动] 活动列表：第 {} 张卡有绿勾，跳过{basis}", slot + 1));
            } else {
                break;
            }
        }
        if self.slot_index >= 3 && self.pixel_list_seen {
            if let Some(last) = self.final_card_submitted {
                if !(0..=last).all(|slot| self.done_slots.contains(&slot)) {
                    return self.stop_last_card("末张活动卡尚未核验完成，已停止，未接力");
                }
                return self.finish_from_last_card(obs, cfg);
            }
            if self.slot_index >= 6 {
                return self.stop_last_card("已核验六张活动卡，仍未确认列表末端，已停止");
            }
            return self.verify_tail_card(obs);
        }
        if self.slot_index >= 4 {
            return self.finish_all_events(cfg);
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
        // Activity artwork rotates weekly. Keep homing independent of card edges.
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

    fn wait_for_tail(&mut self) -> BotAction {
        self.final_card_waits += 1;
        if self.final_card_waits >= 12 {
            return self.stop_last_card("未核实活动卡焦点移动，已停止，未跳过当前活动");
        }
        BotAction::Wait(220)
    }

    // Only the verified AI card row can request a left move. A missing
    // position and a swallowed Right share one retry for the same target.
    fn retry_tail_or_wait(&mut self, obs: &Observation) -> BotAction {
        self.tail.settling = None;
        if self.final_card_waits >= 11 && self.tail.from.is_some() && !self.tail.retried
            && obs.probes.weekly_list_focus == crate::probes::WeeklyListFocus::AiCard
            && !obs.evidence_stale && !obs.mostly_black && !obs.probes.loading_veto(true)
            && obs.probes.has_pixels && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button && classify::list_controls_clear(obs)
        {
            self.tail = TailScan { retried: true, left_moves: 1, ..Default::default() };
            self.final_card_waits = 0;
            self.logs.push(format!("[周活动] 未核实右移，返回首卡后重新定位第 {} 张活动卡一次", self.slot_index + 1));
            return BotAction::DpadLeft.with_wait(180);
        }
        self.wait_for_tail()
    }

    // The end marker means rightmost, not slot four. Start from the verified
    // first card and advance only after each Right has a settled visual receipt.
    fn verify_tail_card(&mut self, obs: &Observation) -> BotAction {
        let Some(pos) = obs.probes.weekly_list_position else { return self.retry_tail_or_wait(obs) };
        let last = obs.probes.weekly_list_card_edge == Some(3);
        if let Some(from) = self.tail.from {
            let moved = pos.column == from.column + 1
                || (pos.column == from.column && pos.column > 0 && pos.distance(from) >= 14);
            if !moved {
                return self.retry_tail_or_wait(obs);
            }
            if !self.tail.settling.is_some_and(|(prev, edge)| {
                edge == last && prev.column == pos.column && prev.distance(pos) <= 5
            }) {
                let first_receipt = self.tail.settling.is_none();
                self.tail.settling = Some((pos, last));
                // A verified movement on the last observation deserves its
                // normal second frame; a fluctuating receipt cannot renew the budget.
                if first_receipt && self.final_card_waits == 11 {
                    // An intervening unknown focus clears settling, but must
                    // not renew the last sample allowance on each flicker.
                    self.final_card_waits += 1;
                    return BotAction::Wait(220);
                }
                if self.final_card_waits >= 11 { return self.retry_tail_or_wait(obs); }
                return self.wait_for_tail();
            }
            self.tail.index += 1;
            self.tail.settling = None;
            self.final_card_waits = 0;
        } else if obs.probes.weekly_list_card_edge != Some(0) || pos.column != 0 {
            if self.tail.left_moves >= 6 { return self.wait_for_tail(); }
            self.tail.left_moves += 1;
            return BotAction::DpadLeft.with_wait(180);
        }
        if self.tail.index < self.slot_index {
            if last {
                return self.stop_last_card("活动列表提前到达末端，未确认目标卡，已停止");
            }
            self.tail.from = Some(pos);
            return BotAction::DpadRight.with_wait(180);
        }
        self.tail = TailScan::default();
        self.reset_intro_entry();
        if self.entry_retry_slot != Some(self.slot_index) {
            self.entry_retry_slot = Some(self.slot_index);
            self.entry_list_returns = 0;
        }
        self.slot_submitted = Some(Instant::now());
        self.final_card_submitted = last.then_some(self.slot_index);
        self.set_phase(WkPhase::IntroPopups);
        self.logs.push(format!("[周活动] 已定位第 {} 张活动卡{}，进入详情核验",
            self.slot_index + 1, if last { "（末张）" } else { "" }));
        BotAction::Confirm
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
        // A verified informational OK is already the destination. Keep ambiguous
        // and two-choice prompts out of this shortcut, including stale frames.
        if fresh && wk == WkScreen::TeamConfirm
            && Self::ordinary_popup_choice(obs, true).0.is_confirm()
        {
            self.reset_intro_entry();
            return Some(self.handle_popup_with_page(obs, Some(wk)));
        }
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
        if self.slot_index >= 3 {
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

    fn completed_menu_objectives(&self) -> usize { self.done_slots.len() }

    fn recheck_match_entry(&mut self, hub: bool) -> bool {
        if hub && self.phase == WkPhase::Flow {
            self.hub_step = 0;
            self.hub_submitted = None;
            self.hub_entry_rounds = 0;
            self.reset_hub_position();
        } else if !hub && self.phase == WkPhase::LaunchReady {
            self.attempts = 0;
            self.launch_nudge = 0;
        } else {
            return false;
        }
        self.seq.clear();
        true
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

    fn discard_frame_review(&mut self) {
        self.reward = Default::default();
        self.tail.settling = None;
    }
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

    // Off-route workshop recovery is allowed only while seeking weekly
    // activity navigation. A real weekly lineup/intro/settings may reuse
    // the same player UI, so the shared workshop exit must not own them.
    fn permits_unrelated_submenu_exit(&self) -> bool {
        self.phase == WkPhase::Flow && self.seq.is_empty()
            && self.pending_ui_transition().is_none()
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

    fn on_match_ended(&mut self, _cfg: &AppConfig) {
        // Match frames can bypass scenario dispatch. Only a counted game
        // renews the launch budget and allows revisiting the played card.
        if self.phase == WkPhase::LaunchReady {
            self.attempts = 0;
            self.launch_nudge = 0;
            self.focus_miss_at_advice = false;
            self.clear_dialog_navigation();
        }
        self.challenge_replay = match self.challenge_active {
            Some(id) => Some(PlayedChallenge::Number(id)),
            None if self.challenge_probe == ChallengeProbe::Consumed => {
                Some(PlayedChallenge::Unnumbered { right: self.challenge_right_tried })
            }
            None => None,
        };
        self.challenge_tail_probes = 0;
        self.challenge_attempts = 0;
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
            || self.track_confirm.pending_within(Duration::from_secs(3))
            || matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. })
            || self.challenge_right_scan_waits.is_some()
            || self.failed_return.is_some()
            || matches!(self.phase, WkPhase::CompletedChallengeReturn | WkPhase::ChallengeRetreat)
            || self.slot_press_queued
            || self.challenge_pair_focus_moves != 0 || self.challenge_pair_right_probes != 0
            || self.difficulty_submit_deadline.is_some()
            || self.difficulty_modal_polls != 0
            || self.difficulty_modal_submitted
            || (self.phase == WkPhase::ChallengeList
                && (self.challenge_attempts != 0 || self.challenge_replay.is_some()))
    }

    fn pending_ui_transition(&self) -> Option<&'static str> {
        if self.popup_submitted.is_some() { Some("每周活动弹窗 → 下一页") }
        else if self.slot_submitted.is_some() { Some("每周活动卡 → 入场") }
        else if self.hub_submitted.is_some() { Some("比赛页 → 每周活动") }
        else if matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. }) { Some("挑战卡 → 入场") }
        else if self.difficulty_modal_submitted { Some("赛事等级确认 → 下一页") }
        else if self.difficulty_submit_deadline.is_some() { Some("赛事等级选择 → 确认页") }
        else if self.phase == WkPhase::ChallengeRetreat { Some("挑战清单 → 活动列表") }
        else if self.phase == WkPhase::CompletedChallengeReturn { Some("挑战详情 → 上一级") }
        else { self.intro_pending.map(|_| "每周活动介绍页 → 入场") }
    }

    fn ui_transition_reached(&self, obs: &Observation) -> bool {
        self.transition_reached_on_frame(&crate::scenario::ScenarioFrame::new(obs))
    }

    fn transition_reached_on_frame(&self, frame: &crate::scenario::ScenarioFrame<'_>) -> bool {
        let obs = frame.observation;
        let wk = frame.weekly_page();
        let ml = self.difficulty_transition_menu(wk, obs);
        if let Some(previous) = self.popup_submitted {
            Self::pending_popup_destination(previous, wk, ml, obs)
        } else if self.slot_submitted.is_some() {
            wk == WkScreen::EventIntro || is_intro_destination(wk)
        } else if self.hub_submitted.is_some() {
            is_weekly_only(wk) && wk != WkScreen::EntryPopup
        } else if matches!(self.challenge_probe, ChallengeProbe::Awaiting { .. }) {
            Self::challenge_destination(wk, ml, obs)
        } else if self.difficulty_modal_submitted || self.difficulty_submit_deadline.is_some() {
            (!self.difficulty_modal_submitted && is_event_difficulty_confirm_popup(obs))
                || verified_next_opponent(obs) || verified_loan_players(obs)
                || matches!(wk, WkScreen::EventHome | WkScreen::EventSettings | WkScreen::RegionSelect
                    | WkScreen::TeamSelect | WkScreen::TeamEffortHome | WkScreen::PlayerCardRestrictPopup)
                || matches!(ml, MenuScreen::MatchStartPage | MenuScreen::InMatch)
        } else {
            self.intro_pending.is_some() && is_intro_destination(wk)
        }
    }

    fn reward_track_confirm_pending(&self) -> bool {
        self.track_confirm_pending
    }

    fn finish_reward_track_confirm(&mut self, submitted: bool) {
        if self.track_confirm_pending {
            self.track_confirm_pending = false;
            if !submitted {
                self.track_confirm.reject_last();
            }
        }
    }

    fn clear_dialog_navigation(&mut self) {
        self.tail = TailScan::default();
        self.track_confirm_pending = false;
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
            || crate::screen_predicates::is_league_squad_page_text(obs)
            || obs.contains_joined("我的联赛物品")
            || obs.contains_joined("种马")
            || obs.contains_joined("我的联赛积分");
        let ai_ladder = has_ai_ladder_evidence(obs)
            || crate::scenarios::ai_ladder::classify_ai_ladder(obs)
                != crate::scenarios::ai_ladder::AlScreen::None;
        my_league || ai_ladder
    }

    fn is_pause_without_skip(&self, obs: &Observation) -> bool {
        is_pause_without_skip(obs)
    }

    fn describe_screen(
        &self,
        page: crate::match_brain::PageKind,
        obs: &Observation,
    ) -> Option<&'static str> {
        use crate::match_brain::PageKind;
        if page == PageKind::HasConfirm {
            return match classify_weekly(obs) {
                WkScreen::EntryPopup
                | WkScreen::ChallengeUnlockPopup
                | WkScreen::TeamConfirm
                | WkScreen::PlayerCardRestrictPopup
                | WkScreen::MatchPlanInvalidPopup
                | WkScreen::AutoConfigOptions => describe_weekly_screen(obs),
                _ => None,
            };
        }
        let allow_non_stud = matches!(
            page,
            PageKind::LeaguePage
                | PageKind::Unknown
                | PageKind::ItemList
                | PageKind::DifficultyPage
                | PageKind::PointsPage
                | PageKind::LeagueInfoPage
                | PageKind::LeagueSquadPage
        );
        allow_non_stud.then(|| describe_weekly_screen(obs)).flatten()
    }

    fn goal_completed(&self) -> bool {
        self.stop_reason.as_deref() == Some(WEEKLY_COMPLETED_STOP_REASON)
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
        let pending = if self.difficulty_modal_submitted {
            Some(*self.difficulty_modal_deadline.get_or_insert_with(|| Instant::now() + cfg.timing.verify_timeout()))
        } else {
            self.difficulty_submit_deadline
        };
        super::pre_match::remember_difficulty_loading(obs, pending, &mut self.difficulty_loading_anchor);
        if let Some(action) = pending.and_then(|deadline| super::pre_match::difficulty_transition_wait(obs, deadline)) {
            if action == BotAction::Nothing {
                self.stop_requested = true;
                self.stop_reason = Some("赛事等级确认后画面长时间未恢复，已停止，未重复按 A".into());
            }
            return action;
        }
        if self.reward.pending() && (frame.weekly_page() != WkScreen::EventHome || !is_main_reward_done(obs)) {
            self.reward = Default::default();
        }
        if self.phase == WkPhase::ChallengeRetreat {
            return self.handle_challenge_retreat(frame.weekly_page(), obs);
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
        let ml = self.difficulty_transition_menu(wk, obs);
        if let Some(action) = self.verify_popup_submission(wk, ml, obs) {
            if matches!(action, BotAction::Wait(_)) {
                self.note_decision("weekly_popup_destination_unverified", "周活动结算或确认",
                    "弹窗确认后仍未核验到下一页，等待新画面。");
            }
            return action;
        }
        if !matches!(self.phase, WkPhase::Retreating | WkPhase::Handoff) {
            if let Some(action) = self.review_failed_challenge(wk, obs) { return action; }
        }
        // A verified next-opponent notice is distinct from the difficulty modal.
        if verified_next_opponent(obs) || verified_loan_players(obs) {
            self.difficulty_active = false;
            self.difficulty_attempts = 0;
            self.difficulty_moves.clear();
            self.difficulty_submit_deadline = None;
            self.difficulty_modal_submitted = false;
            self.difficulty_modal_deadline = None;
            self.difficulty_modal_polls = 0;
            self.clear_dialog_navigation();
            self.popup_focus_wait = None;
            self.footer_stall = None;
            self.logs.push(if verified_loan_players(obs) {
                "[周活动] 租借加盟的球员：唯一高亮 OK，按 A".into()
            } else { "[周活动] 下个对手：唯一高亮 OK，按 A".into() });
            return self.handle_popup_with_page(obs, Some(WkScreen::EntryPopup));
        }
        if let Some(action) = self.verify_slot_entry(wk, obs) {
            return action;
        }
        if wk == WkScreen::RewardTrack {
            self.seq.clear();
            self.seq_screen = None;
            self.footer_stall = None;
            self.popup_focus_wait = None;
            return self.track_confirm.advance(obs, Instant::now(),
                &mut self.logs).inspect(|action| {
                    self.track_confirm_pending = action.is_confirm();
                }).unwrap_or_else(|reason| {
                    self.track_confirm_pending = false;
                    self.stop_requested = true;
                    self.stop_reason = Some(format!("每周活动：{reason}"));
                    BotAction::Nothing
                });
        }
        if !obs.evidence_stale && !obs.mostly_black && (wk != WkScreen::None
            || matches!(ml, MenuScreen::InMatch | MenuScreen::MatchStartPage | MenuScreen::MainMenu))
        {
            self.track_confirm.clear();
            self.track_confirm_pending = false;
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
            // A stable, focused single footer only needs one fresh recheck.
            let fast = verified_footer_notice(obs) && obs.popup_buttons.len() == 1
                && !obs.contains_any(&["支付", "花费", "签约", "抽取", "重置", "出售", "取消"]);
            let delay = if fast { crate::popup_brain::VERIFIED_POPUP_RECHECK_MS } else { 1000 };
            if since.elapsed() < Duration::from_millis(delay)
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
            } else if super::pre_match::effective_difficulty_deadline(
                *self.difficulty_modal_deadline.get_or_insert_with(|| Instant::now() + cfg.timing.verify_timeout()),
                self.difficulty_loading_anchor) <= Instant::now()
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
            } else if !self.difficulty_submit_retried && self.difficulty_loading_anchor != Some(deadline)
                && wk == WkScreen::EventDifficulty
                && obs.probes.has_pixels && !obs.probes.dialog_panel_on_black
                && !obs.probes.unlabelled_popup_button && obs.popup_buttons.is_empty()
                && !has_ocr_ok_button(obs) && !obs.contains_joined("取消")
                && obs.probes.weekly_difficulty_focus.and_then(|i| DIFFICULTIES.get(usize::from(i)).copied())
                    == Some(cfg.weekly.event_level.as_str())
                && obs.words.iter().any(|w| cx(w) < 0.25 && word_contains(w, &cfg.weekly.event_level))
                && deadline.saturating_duration_since(Instant::now())
                    <= cfg.timing.verify_timeout().saturating_sub(Duration::from_secs(3))
            {
                self.difficulty_submit_retried = true;
                self.difficulty_submit_deadline = Some(Instant::now() + cfg.timing.verify_timeout());
                self.logs.push("[周活动] 赛事等级仍在目标高亮，核验新画面后补按一次 A".into());
                return BotAction::Confirm.with_wait(if self.phase == WkPhase::ChallengeList { 800 } else { 2400 });
            } else if Instant::now() >= super::pre_match::effective_difficulty_deadline(deadline, self.difficulty_loading_anchor) {
                self.difficulty_submit_deadline = None;
                self.difficulty_loading_anchor = None;
                self.stop_requested = true;
                self.stop_reason = Some("赛事等级确认后未识别到下一页，已停止，未继续按 A".into());
                return BotAction::Nothing;
            } else {
                return BotAction::Wait(650);
            }
        }
        // A completed detail is only a completed individual challenge. This is
        // equally true when the user starts directly inside 01/02 without a
        // previous card selection in our state machine.
        if self.phase == WkPhase::CompletedChallengeReturn {
            return self.handle_completed_challenge_return(wk, obs);
        }
        if wk == WkScreen::EventHome
            && !matches!(self.phase, WkPhase::Retreating | WkPhase::Handoff)
            && (classify::verified_completed_challenge_home(obs)
                || (is_challenge_card_home(obs) && challenge_progress_done(obs)))
        {
            self.clear_dialog_navigation();
            self.difficulty_moves.clear();
            self.difficulty_active = false;
            if let Some(index) = self.challenge_pending.take().or(self.challenge_active.take()) {
                self.challenge_checked.insert(index);
            }
            self.challenge_entry_tries = 0;
            self.challenge_entry_waits = 0;
            self.set_phase(WkPhase::CompletedChallengeReturn);
            return BotAction::Back.with_wait(650);
        }
        if wk == WkScreen::ChallengeList && self.phase == WkPhase::LaunchReady
            && self.challenge_replay.is_some() && Self::challenge_probe_context(obs)
        {
            self.clear_dialog_navigation();
            self.set_phase(WkPhase::ChallengeList);
        }
        if wk == WkScreen::ChallengeList && self.phase == WkPhase::ChallengeList {
            if let Some(action) = self.handle_completed_pair(obs) {
                return action;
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
        if crate::match_brain::opponent_preview_layout(obs) {
            self.guide.reset();
            if !crate::match_brain::opponent_preview_ready(obs) {
                return BotAction::Wait(220);
            }
        }
        let other_strong = my_league_residual || classify_ai_ladder(obs) != AlScreen::None;
        if let Some(a) = self.guide.step(
            ml == MenuScreen::MainMenu,
            wk != WkScreen::None,
            // 其他模块残留页的证据（联赛主页/站位/物品页、天梯、种马专有词）。
            other_strong
                || ml == MenuScreen::LeagueSquadPage
                || crate::screen_predicates::is_league_squad_page_text(obs)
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
            if self.phase == WkPhase::ChallengeList {
                if let Some(index) = self.challenge_pending.take() {
                    self.challenge_replay = None;
                    self.challenge_tried.insert(index);
                    self.challenge_active = Some(index);
                }
            }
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
            let focus = if obs.evidence_stale || obs.mostly_black || obs.probes.loading_veto(true)
                || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
                || !classify::list_controls_clear(obs) {
                Unknown
            } else {
                obs.probes.weekly_list_focus
            };
            if focus == AiCard {
                self.list_focus_waits = 0;
            } else {
                self.tail.settling = None;
                if focus != Unknown {
                    self.tail = TailScan { retried: self.tail.retried, ..Default::default() };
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
                            if obs.probes.has_pixels && obs.probes.weekly_list_card_edge
                                .is_some_and(|edge| edge != self.slot_index as usize)
                            {
                                self.set_phase(WkPhase::Flow);
                                self.entry_list_returns += 1;
                                if self.entry_list_returns >= 3 {
                                    return self.stop_last_card("活动列表焦点连续 3 次未到目标卡，已停止入场");
                                }
                                self.note_decision("weekly_card_focus", "活动列表", "焦点仍在其他卡片，重新定位。");
                                return BotAction::Wait(300);
                            }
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
            let target = cfg.weekly.after_complete_module.trim().to_string();
            let hub_allowed = matches!(target.as_str(), "" | "intl" | "intlweekly" | "intlladder");
            let ready = ml == MenuScreen::MainMenu
                || (hub_allowed && ml == MenuScreen::MatchHub)
                || self.handoff_force;
            if ready {
                if !target.is_empty() {
                    self.handoff_target = Some(target);
                    self.handoff_done = true;
                    return BotAction::Nothing;
                }
                self.stop_requested = true;
                return BotAction::Nothing;
            }
            if ml == MenuScreen::MatchHub {
                // 目标是主菜单分支（如技巧工坊），在比赛大厅继续按 B 退回主菜单。
                self.attempts += 1;
                if self.attempts > 8 {
                    self.handoff_force = true;
                    return BotAction::Nothing;
                }
                return BotAction::Back;
            }
            if let Some(a) = self.handle_handoff(ml, obs) {
                return a;
            }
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
            WkPhase::ChallengeList => self.handle_challenge_list(wk, ml, obs),
            WkPhase::CompletedChallengeReturn => Some(self.handle_completed_challenge_return(wk, obs)),
            WkPhase::ChallengeRetreat => Some(self.handle_challenge_retreat(wk, obs)),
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
            MenuScreen::FullTime => {
                if crate::engine::popup_safety::fulltime_confirm_blocked(obs) {
                    BotAction::Wait(350)
                } else {
                    BotAction::Confirm
                }
            }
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



#[cfg(test)]
mod tests;
