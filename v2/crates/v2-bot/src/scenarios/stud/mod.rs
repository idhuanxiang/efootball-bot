//! 种马球员购买 / 培训场景（`intlstudbuy` / `intlstudtrain`）。
//!
//! 对应 C# `Scenarios/Stud/StudTrainingScenario.cs`（薄壳）+
//! `StudFlowController.cs`（状态机）+ `StudTrainingBrain.cs`（判定），
//! 参考基线 main v1.2.3。两个场景共用一个状态机，`training` 开关区分：
//!
//! ```text
//! 购买：主菜单 → 合约 → 普通球员 → X 排序（价格·升序）→ 选第 1 张（门将）/
//!       第 2 张（非门将）→ 签下 → 付款确认上移 + A → 获得弹窗 A → 详情 A
//!       → 回列表重复，直到买够配置数量后停止。
//! 培训：主菜单 → 我的球队 → 球员 → X 动作 → 筛选（最佳位置除 GK 外 12 类、
//!       培育→未完成培育、球员评价→最后一档）→ 完成 → 逐名球员 → X 球员动作
//!       → 技巧训练 → 确认当前空槽为蓝色加号 → 随机道具 → 执行训练课
//!       → 记录结果大字 → B/B 回列表，循环到设定数量。
//! ```
//!
//! 移植口径与缺口：
//! - 界面分类用 [`classify_stud`]（`StudTrainingBrain.Classify` 的 OCR
//!   移植；子页高亮行、技能槽蓝像素、排序箭头像素探针未移植，
//!   其中排序箭头与技能空槽有 YOLO 分支可替：
//!   排序箭头用 `sort_arrow_up/down`（类别 7/8）检出，技能空槽用
//!   `skill_slot_empty`（类别 6）检出；读不出时按 C# 原样保守处理）；
//! - 培育子页「未完成培育」选中行读取（`SelectedRightRowText`，白底行
//!   亮度探针）未移植：本移植归顶后逐行下移，帧里出现「未完成培育」
//!   即按 A（固定步数假设，需实机验证，见 `TrainTrainingSelect` 注释）；
//! - 主菜单、合约和我的球队用当前帧的卡片焦点与标题定位，移焦后重新核对；
//! - 流程总时长（1500s）、同屏停滞（90s）、无进展（90s）三档熔断按 C# 轮数
//!   折墙钟保留（B11：旧 tick 口径排空拍不计、比 C# 松 2~5 倍）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use v2_core::AppConfig;

use crate::home_guide::ReturnToHomeGuide;
use crate::post_match::PostMatchActivityController;
use crate::scenarios::{cx, cy, norm, word_contains, Seq};
use crate::{BotAction, Observation, Scenario};
use crate::scenario::StudDelivery;
mod journal;
mod other_module_nav;
pub(crate) use other_module_nav::verified_weekly_events_back;
pub use journal::{reconcile_guard, discard_reconciled_guard, acknowledge_completed_guard, guard_summary, StudGuardSummary};
use journal::Pending;

mod buy;
mod classify;
mod train;
pub use classify::*;

/// 流程阶段（C# `StudFlowController.Phase` 原样）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    BuyGoContract,
    BuyGoNormal,
    BuySortOpen,
    BuySortNavigate,
    BuySortConfirm,
    BuySortClose,
    BuyPick,
    BuyDetail,
    BuyPayment,
    BuyAcquired,
    BuyPostAcquire,
    BuyAfterList,
    BuyDone,
    TrainGoMyTeam,
    TrainGoPlayers,
    TrainOpenAction,
    TrainOpenFilter,
    TrainFilterReset,
    TrainFilterPosition,
    TrainPositionSelect,
    TrainFilterTraining,
    TrainTrainingSelect,
    TrainTrainingConfirm,
    TrainFilterRating,
    TrainRatingSelect,
    TrainFilterComplete,
    TrainApplied,
    TrainPickPlayer,
    TrainPlayerDetail,
    TrainPlayerActions,
    TrainSkillPage,
    TrainSkillItem,
    TrainSkillConfirm,
    TrainSkillResult,
    TrainSkillBackPage,
    TrainSkillBackDetail,
    TrainSkillBackList,
    TrainStopped,
}

/// 流程总时长上限（C# `MaxRounds = 1500` 轮 × 每轮约 1s ≈ 25 分钟；B11：
/// 旧实现按 `1500*5` tick 计，且排空拍不计、单拍墙钟远超 200ms，
/// 熔断比 C# 松 2~5 倍，现按墙钟计）。
pub const MAX_ROUNDS_DURATION: Duration = Duration::from_secs(1500);
/// 同屏停滞上限（C# `MaxStall = 45` 轮，每轮约 1~2s，取 90s 墙钟）。
pub const MAX_STALL_DURATION: Duration = Duration::from_secs(90);
/// 无实质进展上限（C# `MaxNoProgressRounds = 45` 轮，同上取 90s 墙钟）。
pub const MAX_NO_PROGRESS_DURATION: Duration = Duration::from_secs(90);
/// 列表人数未识别时连续跳过无空槽球员上限
///（C# `MaxConsecutiveSkipsWhenCountUnknown = 12`）。
pub const MAX_CONSECUTIVE_SKIPS_WHEN_COUNT_UNKNOWN: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrainingEnd { QuotaMet, ListExhausted, UnverifiedEnd, InsufficientSkillCards }

/// 种马场景（购买 `training=false` / 培训 `training=true` 共用一个状态机）。
pub struct StudScenario {
    /// 当前是否为培训模式（含 `intlstud` 买完切入培训阶段）。
    training: bool,
    /// `intlstud`：买完 0GP 种马后自动切到培训阶段。
    chain_to_train: bool,
    /// 赛后活动任务页状态机（G06：step 开头优先拦截）。
    pm: PostMatchActivityController,
    /// 启动引导（G07：停在别的模块页时 B 收敛回主菜单）。
    guide: ReturnToHomeGuide,
    seq: Seq,
    phase: Phase,
    gk_left: i32,
    outfield_left: i32,
    buying_gk: bool,
    acquired_counted: bool,
    /// One authorized submission awaits positive receipt; never re-submit on an unchanged modal.
    transaction_sent_at: Option<Instant>,
    transaction_review_since: Option<Instant>,
    focus_moves: u8,
    debit_requested: bool,
    debit_delivery: Option<StudDelivery>,
    blocked_presses: u8,
    close_attempts: u8,
    result_identity: (Option<String>, Option<u32>),
    paused_at: Option<Instant>,
    resume_review: bool,
    review_reason: Option<&'static str>,
    skill_summary: String,
    sort_flips: i32,
    sort_price_moves: u8,
    sort_close_frames: u8,
    sort_skipped: bool,
    force_sort: bool,
    wrong_candidates: u8,
    category_review_since: Option<Instant>,
    filter_reset: bool,
    filter_plan_misses: u8,
    training_entry_retries: u8,
    position_started: bool,
    position_index: i32,
    training_seek_started: bool,
    training_seek_steps: i32,
    rating_started: bool,
    rating_moved: bool,
    rating_selected: bool,
    train_remaining: i32,
    train_all: bool,
    training_end: Option<TrainingEnd>,
    trained_runs: i32,
    player_index: i32,
    list_player_count: i32,
    list_count_exact: bool,
    consecutive_skips: i32,
    skill_completed: bool,
    skill_result_recorded: bool,
    skill_overlay_rechecked: bool,
    skill_slot_empty: bool,
    slot_probe_tries: i32,
    skill_results: HashMap<String, i32>,
    /// 流程开始时刻（总时长熔断用，B11：按墙钟计）。
    started_at: Option<Instant>,
    /// 当前界面持续开始的时刻（同屏停滞熔断用）。
    screen_since: Option<Instant>,
    /// 上次有实质进展的时刻（无进展熔断用）。
    last_progress_at: Option<Instant>,
    last_progress_key: (i32, i32, i32, i32, i32, i32),
    last_screen: StudScreen,
    stop_requested: bool,
    aborted: Option<String>,
    cfg_snapshot: Option<(i32, i32, bool, i32, bool)>,
    start_config: Option<(i32, i32, bool, i32, bool)>,
    journal: Option<journal::Binding>,
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<StudScreen>,
    /// 主菜单从顶部页签下移后允许的有界单步下移复核次数（防中间横幅死等 90s）。
    main_menu_down_probes: u8,
    // Armed persists across OCR dropout and conflicting focus until proven navigation progress.
    main_menu_down_armed: bool,
    /// 下移后先等待一帧复核再决定是否继续单步下移（避开动画过渡帧）。
    main_menu_down_settled: bool,
    /// 单次主菜单访问内的横向恢复上限，焦点闪断不能补充次数。
    main_menu_scan_left: u8,
}

impl StudScenario {
    /// 种马购买场景（`intlstudbuy`）。
    #[must_use]
    pub fn buy() -> Self {
        Self::new_with_mode(false, false)
    }

    /// 种马培训场景（`intlstudtrain`）。
    #[must_use]
    pub fn train() -> Self {
        Self::new_with_mode(true, false)
    }

    /// 种马买完自动培训场景（`intlstud`）。
    #[must_use]
    pub fn buy_and_train() -> Self {
        Self::new_with_mode(false, true)
    }

    pub(super) fn new_with_mode(training: bool, chain_to_train: bool) -> Self {
        Self {
            training,
            chain_to_train,
            pm: PostMatchActivityController::new(),
            guide: ReturnToHomeGuide::new(),
            seq: Seq::new(),
            phase: if training {
                Phase::TrainGoMyTeam
            } else {
                Phase::BuyGoContract
            },
            gk_left: 0,
            outfield_left: 0,
            buying_gk: false,
            acquired_counted: false,
            transaction_sent_at: None,
            transaction_review_since: None,
            focus_moves: 0,
            debit_requested: false,
            debit_delivery: None,
            blocked_presses: 0,
            close_attempts: 0,
            result_identity: (None, None),
            paused_at: None,
            resume_review: false,
            review_reason: None,
            skill_summary: String::new(),
            sort_flips: 0,
            sort_price_moves: 0,
            sort_close_frames: 0,
            sort_skipped: false,
            force_sort: false,
            wrong_candidates: 0,
            category_review_since: None,
            filter_reset: false,
            filter_plan_misses: 0,
            training_entry_retries: 0,
            position_started: false,
            position_index: 0,
            training_seek_started: false,
            training_seek_steps: 0,
            rating_started: false,
            rating_moved: false,
            rating_selected: false,
            train_remaining: 0,
            train_all: false,
            training_end: None,
            trained_runs: 0,
            player_index: 0,
            list_player_count: 0,
            list_count_exact: false,
            consecutive_skips: 0,
            skill_completed: false,
            skill_result_recorded: false,
            skill_overlay_rechecked: false,
            skill_slot_empty: false,
            slot_probe_tries: 0,
            skill_results: HashMap::new(),
            started_at: None,
            screen_since: None,
            last_progress_at: None,
            last_progress_key: (0, 0, 0, 0, 0, 0),
            last_screen: StudScreen::Unknown,
            stop_requested: false,
            aborted: None,
            cfg_snapshot: None,
            start_config: None,
            journal: None,
            seq_screen: None,
            main_menu_down_probes: 0,
            main_menu_down_armed: false,
            main_menu_down_settled: false,
            main_menu_scan_left: 6,
        }
    }

    /// 是否为培训模式（`false` = 购买）。
    #[must_use]
    pub fn is_training(&self) -> bool {
        self.training
    }

    /// 是否应停止挂机（买完/训完/熔断中止）。
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested
    }

    /// 熔断中止原因（`None` = 正常结束或进行中）。
    #[must_use]
    pub fn aborted_reason(&self) -> Option<&str> {
        self.aborted.as_deref()
    }

    /// 停机原因（人话）：熔断带原原因，买完/训完各给一句。
    #[must_use]
    pub fn stop_reason(&self) -> Option<String> {
        if let Some(reason) = self.aborted.as_deref() {
            return Some(format!("熔断中止：{reason}"));
        }
        match self.phase {
            Phase::BuyDone => Some("球员购买任务已完成，自动停止挂机".to_string()),
            Phase::TrainStopped => Some(match self.training_end {
                Some(TrainingEnd::QuotaMet) => format!("已完成 {} 次球员培训，达到设定数量", self.trained_runs),
                Some(TrainingEnd::ListExhausted) => format!("已检查可见筛选列表，完成 {} 次培训，未继续处理其他球员", self.trained_runs),
                Some(TrainingEnd::InsufficientSkillCards) => "技能卡数量不足，已停止本次培训".to_string(),
                _ => format!("未核验筛选列表末尾，完成 {} 次培训后已停止", self.trained_runs),
            }),
            _ => None,
        }
    }

    /// 已买入门将 / 非门将种马剩余数。
    #[must_use]
    pub fn remaining(&self) -> (i32, i32) {
        (self.gk_left, self.outfield_left)
    }

    /// 已完成技巧训练的球员数。
    #[must_use]
    pub fn trained_runs(&self) -> i32 {
        self.trained_runs
    }

    /// 各技巧名的获得次数统计。
    #[must_use]
    pub fn skill_results(&self) -> &HashMap<String, i32> {
        &self.skill_results
    }

    /// 从配置初始化计数（首次 `step` 时执行一次；运行中改配置不重算，
    /// 与 C# 构造时一次性读取一致）。
    pub(super) fn ensure_cfg(&mut self, cfg: &AppConfig) {
        let key = (
            cfg.stud_training.buy_goalkeeper_count,
            cfg.stud_training.buy_outfield_count,
            cfg.stud_training.train_goalkeepers,
            cfg.stud_training.skill_card_count,
            cfg.stud_training.skill_card_all,
        );
        if self.cfg_snapshot.is_some() {
            return;
        }
        self.cfg_snapshot = Some(key);
        let c = &cfg.stud_training;
        self.gk_left = c.buy_goalkeeper_count.clamp(0, 999);
        self.outfield_left = c.buy_outfield_count.clamp(0, 999);
        self.train_all = c.skill_card_all;
        self.train_remaining = if self.train_all {
            0
        } else {
            c.skill_card_count.clamp(0, 999)
        };
    }

    pub(super) fn initialize_guard(&mut self, cfg: &AppConfig) -> Result<(), String> {
        if self.start_config.is_some_and(|key| Some(key) != self.cfg_snapshot) {
            return Err("工坊配置在启动审核后发生变化，请重新核对后启动".into());
        }
        let Some(binding) = self.journal.as_mut() else { return Ok(()); };
        if cfg.dry_run {
            if binding.account.is_some() {
                return Err("真实工坊批次中途切换影子模式，请停止后重新启动".into());
            }
            binding.dry_seen = true;
            return Ok(());
        }
        if binding.dry_seen {
            return Err("影子工坊批次不能直接切换实际交易，请停止后重新启动".into());
        }
        if binding.account.is_some() {
            binding.verified_account()?;
            return Ok(());
        }
        let account = binding.verified_account()?;
        let previous = journal::load(&binding.dir, account)?;
        binding.account = Some(account);
        let Some(previous) = previous else { return Ok(()); };
        if previous.pending.is_some() {
            // A previous process' generic receipt has no reliable identity.
            // Human reconciliation is explicit and changes local counters only.
            return Err("上次工坊交易尚未核对，请在停止状态下核对该笔结果后使用工坊恢复入口；不会重复提交".into());
        }
        if previous.mode != self.id() || Some(previous.config) != self.cfg_snapshot {
            return Err("已有不同配置或模式的工坊批次，请明确结束旧批次后再启动".into());
        }
        self.gk_left = previous.gk_left;
        self.outfield_left = previous.outfield_left;
        self.train_remaining = previous.train_remaining;
        self.trained_runs = previous.trained;
        self.training = previous.training;
        self.phase = if self.training { Phase::TrainGoMyTeam } else { Phase::BuyGoContract };
        if previous.completed {
            // This completion is also evidence for an interrupted queue before
            // its next-task checkpoint. Never submit another debit.
            self.stop_requested = true;
            if self.training {
                self.phase = Phase::TrainStopped;
                self.training_end = Some(if self.train_all { TrainingEnd::ListExhausted } else { TrainingEnd::QuotaMet });
            } else {
                self.phase = Phase::BuyDone;
            }
        }
        Ok(())
    }

    fn persist_guard(&self, pending: Option<Pending>) -> Result<(), String> {
        self.persist_guard_state(pending, false)
    }

    fn persist_guard_state(&self, pending: Option<Pending>, completed: bool) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        // Offline replay and dry-run do not write real transaction records.
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        let config = self.cfg_snapshot.ok_or("工坊批次配置未绑定")?;
        let credited = i32::from(self.skill_completed);
        journal::save(&binding.dir, &journal::Record {
            version: 1, account, mode: self.id().into(), config, training: self.training,
            gk_left: self.gk_left, outfield_left: self.outfield_left,
            train_remaining: (self.train_remaining - credited).max(0),
            trained: self.trained_runs + credited, pending, completed,
        })
    }

    pub(super) fn finish_guard(&self) -> Result<(), String> {
        // A completion marker outlives a process crash or queue checkpoint
        // failure. The host acknowledges only a verified completion.
        self.persist_terminal_guard(true)
    }

    pub(super) fn persist_terminal_guard(&self, completed: bool) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        if journal::load(&binding.dir, account)?.is_some_and(|record| record.pending.is_some()) {
            return Err("工坊交易结果仍待核对，保留旧记录".into());
        }
        self.persist_guard_state(None, completed)
    }

    pub(super) fn clear_reconciled_guard(&self) -> Result<(), String> {
        let Some(binding) = &self.journal else { return Ok(()); };
        if binding.dry_seen { return Ok(()); }
        let account = binding.verified_account()?;
        if binding.account != Some(account) { return Err("工坊交易账号未绑定".into()); }
        journal::discard_reconciled_guard(&binding.dir, account)
    }

    /// 测试/诊断钩子：把熔断计时（流程起点/同屏起点/上次进展）往前拨
    /// `duration`（模拟墙钟流逝；真实运行不调）。
    pub fn fast_forward_clock(&mut self, duration: Duration) {
        if let Some(t) = self.started_at {
            self.started_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.screen_since {
            self.screen_since = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.transaction_review_since {
            self.transaction_review_since = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.transaction_sent_at {
            self.transaction_sent_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
        if let Some(t) = self.last_progress_at {
            self.last_progress_at = Some(t.checked_sub(duration).unwrap_or(t));
        }
    }

    /// 熔断中止（C# `Abort`）：停止挂机并记录原因。
    pub(super) fn abort(&mut self, reason: &str) -> BotAction {
        self.aborted = Some(reason.to_string());
        self.stop_requested = true;
        BotAction::Nothing
    }

    /// 下一单：门将优先，买完门将再买非门将（C# `PrepareNextPurchase`）。
    pub(super) fn prepare_next_purchase(&mut self) -> bool {
        if self.gk_left > 0 {
            self.buying_gk = true;
            return true;
        }
        if self.outfield_left > 0 {
            self.buying_gk = false;
            return true;
        }
        false
    }

    /// 购买全部完成（C# `BuyFinishAsync`）；`intlstud` 模式下无缝切入培训流程。
    pub(super) fn buy_finish(&mut self) -> BotAction {
        if self.chain_to_train {
            self.training = true;
            self.phase = Phase::TrainGoMyTeam;
            self.player_index = 0;
            self.training_entry_retries = 0;
            self.stop_requested = false;
            self.seq.clear();
            self.seq_screen = None;
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
            self.main_menu_scan_left = 6;
            if let Err(e) = self.persist_guard(None) { return self.abort(&e); }
            return BotAction::Wait(400);
        }
        if let Err(e) = self.finish_guard() { return self.abort(&e); }
        self.phase = Phase::BuyDone;
        self.stop_requested = true;
        BotAction::Nothing
    }

    pub(super) fn is_other_module_menu(obs: &Observation) -> bool {
        other_module_nav::verified_other_module_back(obs).is_some()
    }

    /// 培训结束（C# `FinishTrainingAsync`）。
    fn finish_training(&mut self, outcome: TrainingEnd) -> BotAction {
        if self.transaction_sent_at.is_none() {
            if outcome == TrainingEnd::InsufficientSkillCards {
                // Out of skill cards means the user has nothing left to run;
                // clear any reconciled ledger so the next launch starts fresh
                // while never discarding an unresolved pending debit.
                if let Err(e) = self.clear_reconciled_guard() { return self.abort(&e); }
            } else {
                // A finite quota with an exhausted list is a partial batch, not
                // completion. Keep confirmed counts across a subsequent restart.
                let completed = outcome == TrainingEnd::QuotaMet
                    || (self.train_all && outcome == TrainingEnd::ListExhausted);
                if let Err(e) = self.persist_terminal_guard(completed) { return self.abort(&e); }
            }
        }
        self.training_end = Some(outcome);
        self.phase = Phase::TrainStopped;
        self.stop_requested = true;
        BotAction::Nothing
    }

    pub(super) fn invalidate_unsubmitted_selection(&mut self) {
        if self.skill_completed { self.credit_training(); }
        self.clear_dialog_navigation();
        self.main_menu_down_armed = false;
        self.main_menu_down_probes = 0;
        self.main_menu_down_settled = false;
        self.main_menu_scan_left = 6;
        self.seq.clear_main_menu_position();
        self.guide = ReturnToHomeGuide::new();
        self.pm = PostMatchActivityController::new();
        self.phase = if self.training { Phase::TrainGoMyTeam } else { Phase::BuyGoContract };
        self.transaction_review_since = None;
        self.category_review_since = None;
        self.focus_moves = 0;
        self.review_reason = None;
        self.wrong_candidates = 0;
        self.sort_skipped = false;
        self.force_sort = false;
        self.filter_reset = false;
        self.filter_plan_misses = 0;
        self.training_entry_retries = 0;
        self.position_started = false;
        self.position_index = 0;
        self.training_seek_started = false;
        self.training_seek_steps = 0;
        self.rating_started = false;
        self.rating_moved = false;
        self.rating_selected = false;
        self.player_index = 0;
        self.list_player_count = 0;
        self.list_count_exact = false;
        self.consecutive_skips = 0;
        self.skill_result_recorded = false;
        self.skill_overlay_rechecked = false;
        self.skill_slot_empty = false;
        self.slot_probe_tries = 0;
    }

    pub(super) fn wait(&self) -> BotAction {
        BotAction::Wait(900)
    }

    pub(super) fn begin_card(&mut self) {
        // A pending debit must be reconciled before we can ever pick another card.
        debug_assert!(self.transaction_sent_at.is_none());
        self.transaction_review_since = None;
        self.focus_moves = 0;
        self.debit_requested = false;
        self.debit_delivery = None;
        self.blocked_presses = 0;
        self.close_attempts = 0;
        self.result_identity = (None, None);
        self.review_reason = None;
    }

    pub(super) fn review_problem(&self, obs: &Observation) -> &'static str {
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            "等待加载完成后的新画面"
        } else if !obs.contains_joined(if self.training { "执行训练课" } else { "付款确认" }) {
            "等待确认窗口加载"
        } else if obs.probes.stud_transaction_focus == Some(false) && self.focus_moves >= 3 {
            "上移三次后仍停在取消，等待焦点变化"
        } else if obs.probes.stud_transaction_focus == Some(false) {
            "焦点仍在取消"
        } else if !self.training && (obs.probes.stud_amount_review == Some("nonzero")
            || obs.words.iter().any(|w| (0.51..0.60).contains(&cy(w))
                && (0.35..=0.65).contains(&cx(w)) && w.text.chars().any(|c| matches!(c, '1'..='9')))) {
            "读到非零金额，已拦截付款"
        } else if !obs.contains_joined("取消") {
            "未读到取消按钮"
        } else if obs.probes.stud_amount_review != Some("0")
            && !obs.words.iter().any(|w| (0.51..0.60).contains(&cy(w))
            && (0.35..=0.65).contains(&(w.x + w.w * 0.5)) && w.text.chars().any(char::is_numeric)) {
            "未读到按钮上的金额或数量"
        } else {
            "交易文字、金额或按钮高亮未通过核验"
        }
    }

    pub(super) fn abort_transaction_review(&mut self, obs: &Observation) -> BotAction {
        let reason = self.review_problem(obs);
        let target = if self.training { "随机技能卡 ×1" } else { "0 GP 付款" };
        self.abort(&format!("未能确认{target}（{reason}），已停止以避免误操作"))
    }

    /// No queued A for a sensitive operation: each movement needs new pixels
    /// proving the exact intended transaction and current focus. Allow a slow
    /// game to render, then stop with an actionable error rather than guess.
    fn verify_transaction(&mut self, obs: &Observation, next: Phase) -> BotAction {
        // Single-step while paused cannot attest the player's identity between
        // a manually controlled detail and a later payment/consumption modal.
        if self.paused_at.is_some() { return BotAction::Wait(350); }
        if self.transaction_review_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(12) {
            return self.abort_transaction_review(obs);
        }
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            return BotAction::Wait(350);
        }
        // Native execution must carry the independently read amount from
        // this same frame, not just the full-frame OCR candidate. Direct
        // scenario replay without a host journal may inject verified probes.
        if self.journal.is_some() && !self.training && obs.probes.stud_amount_review != Some("0") {
            return BotAction::Wait(350);
        }
        match obs.probes.stud_transaction_focus {
            Some(true) => {
                let pending = if self.training { Pending::Train }
                    else if self.buying_gk { Pending::BuyGk } else { Pending::BuyOutfield };
                if let Err(e) = self.persist_guard(Some(pending)) { return self.abort(&e); }
                self.phase = next;
                self.transaction_review_since = None;
                self.review_reason = None;
                // Lock the transaction before returning A. Only a proven pre-press
                // suppression can reopen it. Offline step() callers remain locked too.
                self.debit_requested = true;
                self.debit_delivery = None;
                self.transaction_sent_at = Some(Instant::now());
                BotAction::Confirm
            }
            Some(false) if self.focus_moves < 3 => {
                self.focus_moves += 1;
                self.review_reason = Some("已请求上移，等待焦点切换");
                BotAction::DpadUp.with_wait(500)
            }
            Some(false) => {
                self.review_reason = Some(self.review_problem(obs));
                BotAction::Wait(350)
            }
            None => BotAction::Wait(350),
        }
    }

    pub(super) fn await_transaction_receipt(&mut self) -> BotAction {
        if self.transaction_sent_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            let target = if self.training { "随机技能卡" } else { "0 GP 签约" };
            let reason = self.review_reason.unwrap_or("没有收到可核实的回执");
            self.abort(&format!("{target}已请求提交但未确认结果（{reason}），请核对数量后再启动"))
        } else {
            BotAction::Wait(500)
        }
    }

    // ---- 购买分支（每函数返回本轮动作；阶段切换由调用方在 step 里完成） ----

}

impl Default for StudScenario {
    fn default() -> Self {
        Self::buy()
    }
}

impl Scenario for StudScenario {
    fn menu_wait_reason(&self, obs: &Observation) -> Option<&'static str> {
        if !self.seq.is_empty() { return None; }
        let screen = if self.training { classify_training_stud(obs) } else { classify_stud(obs) };
        match (self.phase, screen) {
            (Phase::BuyGoContract | Phase::BuyGoNormal, StudScreen::MainMenu | StudScreen::ContractHome) => Some("合约入口定位"),
            (Phase::BuySortOpen | Phase::BuyPick, StudScreen::ContractPlayerList) => Some("合约列表定位"),
            (Phase::TrainGoMyTeam | Phase::TrainGoPlayers, StudScreen::MainMenu | StudScreen::MyTeamHome) => Some("培训入口定位"),
            (Phase::TrainOpenAction | Phase::TrainOpenFilter | Phase::TrainPickPlayer, StudScreen::SquadList) => Some("培训球员列表定位"),
            _ => None,
        }
    }

    fn id(&self) -> &'static str {
        if self.chain_to_train {
            "intlstud"
        } else if self.training {
            "intlstudtrain"
        } else {
            "intlstudbuy"
        }
    }

    /// 种马打的是我的联赛比赛，回到菜单即我的联赛主页（C# `isHome` 同款词路）。
    fn is_at_menu(&self, obs: &Observation) -> bool {
        obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季")
    }

    fn reset(&mut self) {
        let chain = self.chain_to_train;
        let training = if chain { false } else { self.training };
        let start_config = self.start_config;
        let mut journal = self.journal.take();
        if let Some(binding) = &mut journal { binding.account = None; binding.dry_seen = false; }
        *self = Self::new_with_mode(training, chain);
        self.start_config = start_config;
        self.journal = journal;
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
    }

    fn describe_screen(
        &self,
        page: crate::match_brain::PageKind,
        obs: &Observation,
    ) -> Option<&'static str> {
        use crate::match_brain::PageKind;
        let allow = matches!(
            page,
            PageKind::LeaguePage
                | PageKind::Unknown
                | PageKind::ItemList
                | PageKind::DifficultyPage
                | PageKind::PointsPage
                | PageKind::LeagueInfoPage
                | PageKind::LeagueSquadPage
                | PageKind::MainMenu
                | PageKind::HasConfirm
                | PageKind::PaymentConfirmDialog
        );
        allow.then(|| describe_stud_screen(self.id(), obs)).flatten()
    }

    fn goal_completed(&self) -> bool {
        self.aborted.is_none() && match self.phase {
            Phase::BuyDone => self.gk_left <= 0 && self.outfield_left <= 0,
            // The unknown-count consecutive-skip fallback is not confirmation.
            Phase::TrainStopped => self.training_end == Some(TrainingEnd::QuotaMet)
                || (self.train_all && self.training_end == Some(TrainingEnd::ListExhausted)),
            _ => false,
        }
    }

    // Non-sensitive activity receipts may interrupt only the initial
    // navigation into these otherwise independent purchase/training flows.
    fn prepare_activity_reward(&mut self) -> bool {
        if self.stop_requested || self.pm.is_active()
            || !matches!(self.phase, Phase::BuyGoContract | Phase::BuyGoNormal
                | Phase::TrainGoMyTeam | Phase::TrainGoPlayers)
        { return false; }
        self.clear_dialog_navigation();
        true
    }

    fn clear_dialog_navigation(&mut self) {
        self.seq.clear();
        self.seq_screen = None;
        // A notice/rebind or OCR dropout is not a new navigation episode.
        self.main_menu_down_settled = false;
    }

    fn on_pause_changed(&mut self, paused: bool, at: Instant) {
        if paused {
            self.paused_at.get_or_insert(at);
            self.clear_dialog_navigation();
            self.resume_review = true;
        } else if let Some(start) = self.paused_at.take() {
            for timer in [&mut self.transaction_review_since, &mut self.transaction_sent_at,
                &mut self.category_review_since, &mut self.started_at, &mut self.screen_since, &mut self.last_progress_at]
                .into_iter().flatten()
            {
                // A single step while paused may have armed a newer timer.
                *timer += at.saturating_duration_since(start.max(*timer));
            }
            self.resume_review = true;
        }
    }

    fn configure_stud_guard(&mut self, dir: std::path::PathBuf, account_reader: journal::AccountReader) {
        self.journal = Some(journal::Binding { dir, account_reader, account: None, dry_seen: false });
    }

    fn bind_stud_start_config(&mut self, key: (i32,i32,bool,i32,bool)) {
        self.start_config = Some(key);
    }

    fn stud_debit_requested(&self) -> bool { self.debit_requested }

    fn finish_stud_debit(&mut self, delivery: StudDelivery) {
        if !std::mem::take(&mut self.debit_requested) { return; }
        self.debit_delivery = Some(delivery);
        if delivery == StudDelivery::BlockedBeforePress {
            if let Err(e) = self.persist_guard(None) {
                self.abort(&e);
                return;
            }
            self.transaction_sent_at = None;
            self.phase = if self.training { Phase::TrainSkillConfirm } else { Phase::BuyPayment };
            self.blocked_presses += 1;
            self.transaction_review_since = Some(Instant::now());
            self.review_reason = Some("确认未发送，正在重新核对焦点");
            if self.blocked_presses >= 3 {
                self.abort("工坊确认连续三次在按下前被拦截，请检查输入状态后再启动");
            }
        } else {
            self.transaction_sent_at = Some(Instant::now());
            self.review_reason = Some("等待游戏显示结果");
        }
    }

    fn stud_review(&self) -> Option<(&'static str, [u8; 4])> {
        if self.transaction_sent_at.is_some() {
            return Some(if self.training { ("技巧结果", [32, 50, 68, 86]) }
                else { ("签约结果", [32, 28, 68, 74]) });
        }
        match self.phase {
            Phase::TrainSkillBackPage | Phase::TrainSkillResult if self.skill_result_recorded =>
                Some(("技巧结果关闭", [32, 50, 68, 86])),
            Phase::BuyPayment => Some(("0 GP 付款", [32, 30, 68, 72])),
            Phase::TrainSkillConfirm if self.seq.is_empty() => Some(("随机技巧代币 ×1", [32, 30, 68, 72])),
            _ => None,
        }
    }

    fn stud_progress(&self) -> Option<crate::scenario::StudProgress> {
        let (gk, outfield, _, _, _) = self.cfg_snapshot?;
        let target = if self.training && !self.chain_to_train { 0 }
            else { gk.clamp(0, 999) + outfield.clamp(0, 999) };
        let (expected, status) = if self.transaction_sent_at.is_some() {
            (if self.training { "技巧结果" } else { "签约结果" },
                self.review_reason.unwrap_or("已请求提交，等待结果"))
        } else if self.transaction_review_since.is_some()
            || matches!(self.phase, Phase::BuyPayment | Phase::TrainSkillConfirm) {
            (if self.training { "随机技巧代币 ×1" } else { "0 GP 付款" },
                self.review_reason.unwrap_or("等待确认窗口加载"))
        } else if self.training && self.skill_result_recorded
            && matches!(self.phase, Phase::TrainSkillBackPage | Phase::TrainSkillBackDetail
                | Phase::TrainSkillResult | Phase::TrainSkillBackList) {
            ("球员列表", "已核实技巧，正在返回")
        } else if self.training {
            ("技巧训练", "正在处理球员")
        } else if self.acquired_counted {
            ("普通球员列表", "已核实签约，正在返回")
        } else {
            ("球员详情", "正在选择球员")
        };
        let bought = (target - self.gk_left - self.outfield_left).max(0);
        let delivery = match self.debit_delivery {
            Some(StudDelivery::BlockedBeforePress) => "按下前已拦截",
            Some(StudDelivery::Unknown) => "提交结果未知",
            Some(StudDelivery::Submitted) => "已提交至手柄",
            Some(StudDelivery::ProxyRead) => "代理已回报读取",
            None if self.debit_requested => "已请求确认",
            None => "",
        };
        Some(crate::scenario::StudProgress {
            player: if self.training { self.trained_runs + self.player_index + i32::from(!self.stop_requested || self.skill_completed) }
                else { (bought + i32::from(!self.acquired_counted)).min(target) },
            card: if self.training { self.trained_runs + i32::from(!self.stop_requested || self.skill_completed) } else { 0 },
            delivery, close_attempts: self.close_attempts,
            bought,
            target, trained: self.trained_runs + i32::from(self.skill_completed),
            training: self.training, expected, status, skills: self.skill_summary.clone(),
        })
    }

    fn expects_skill_receipt(&self) -> bool {
        self.training && self.phase == Phase::TrainSkillResult && self.transaction_sent_at.is_some()
    }

    fn expects_free_payment(&self) -> bool {
        !self.training && self.phase == Phase::BuyPayment && self.transaction_sent_at.is_none()
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        let screen = classify_stud(obs);
        self.expects_free_payment() || self.transaction_sent_at.is_some() || self.transaction_review_since.is_some()
            || (self.training && self.skill_result_recorded
                && matches!(self.phase, Phase::TrainSkillBackPage | Phase::TrainSkillResult)
                && expected_skill_ok(obs))
            || matches!(screen, StudScreen::AcquiredPopup | StudScreen::PaymentConfirm
                | StudScreen::SkillResult | StudScreen::SkillConfirm)
            || (!self.training && matches!(screen, StudScreen::PostAcquireDetail | StudScreen::ContractDetail))
            || (self.training && owns_training_menu(obs))
    }

    fn wants_fresh_ocr(&self) -> bool {
        self.resume_review || self.seq.is_empty() && (matches!(self.phase, Phase::BuySortConfirm | Phase::BuySortClose | Phase::BuyPick
            | Phase::BuyDetail | Phase::BuyPayment | Phase::BuyAcquired
            | Phase::TrainSkillConfirm | Phase::TrainSkillResult | Phase::TrainSkillBackPage) || matches!(self.phase, Phase::BuyGoContract | Phase::BuyGoNormal | Phase::TrainGoMyTeam | Phase::TrainGoPlayers) || (self.training
            && matches!(self.phase, Phase::TrainOpenAction | Phase::TrainOpenFilter
                | Phase::TrainFilterReset | Phase::TrainFilterPosition
                | Phase::TrainFilterTraining | Phase::TrainFilterRating
                | Phase::TrainFilterComplete | Phase::TrainApplied | Phase::TrainPickPlayer
                | Phase::TrainPlayerDetail | Phase::TrainPlayerActions)))
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        self.ensure_cfg(cfg);
        self.debit_requested = false;
        if self.stop_requested { return BotAction::Nothing; }
        if let Err(e) = self.initialize_guard(cfg) { return self.abort(&e); }
        if self.resume_review {
            if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
                return BotAction::Wait(180);
            }
            self.resume_review = false;
            if self.transaction_sent_at.is_none() && self.paused_at.is_none() {
                // Manual controls may have changed the player/filter while
                // paused. The prior detail check cannot authorize this modal.
                // Start from verified selection; never carry queued keys over.
                self.invalidate_unsubmitted_selection();
            }
        }
        if self.stop_requested { return BotAction::Nothing; }
        if self.transaction_sent_at.is_some() {
            self.review_reason = Some(if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
                "已请求提交，等待新画面"
            } else if obs.contains_joined(if self.training { "执行训练课" } else { "付款确认" }) {
                "确认窗口尚未关闭，不重复提交"
            } else {
                "画面已变化，等待核实结果"
            });
        } else if matches!(self.phase, Phase::BuyPayment | Phase::TrainSkillConfirm)
            && (obs.evidence_stale || obs.mostly_black || obs.probes.stud_transaction_focus.is_none()) {
            self.review_reason = Some(self.review_problem(obs));
        }
        if self.transaction_sent_at.is_none() && self.transaction_review_since
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            self.clear_dialog_navigation();
            return self.abort_transaction_review(obs);
        }
        if (obs.evidence_stale || obs.mostly_black)
            && matches!(self.phase, Phase::BuyPayment | Phase::BuyAcquired
                | Phase::TrainSkillConfirm | Phase::TrainSkillResult | Phase::TrainSkillBackPage) {
            return if self.transaction_sent_at.is_some() { self.await_transaction_receipt() }
                else { BotAction::Wait(350) };
        }
        let mut screen = if self.training { classify_training_stud(obs) } else { classify_stud(obs) };
        if self.expects_free_payment() && obs.probes.stud_amount_review == Some("0")
            && obs.probes.stud_transaction_focus.is_some() && obs.contains_joined("付款") {
            screen = StudScreen::PaymentConfirm;
        }
        // Only a submitted training transaction can authorize an OCR-light receipt.
        if self.training && (self.transaction_sent_at.is_some() || self.skill_result_recorded)
            && matches!(self.phase, Phase::TrainSkillResult | Phase::TrainSkillBackPage)
            && expected_skill_ok(obs) {
            screen = StudScreen::SkillResult;
        }
        // The last token can disappear from the background before its result
        // animates in. Only an explicit failure may interrupt an outstanding debit.
        if self.training && (skill_card_shortage(obs)
            || (self.transaction_sent_at.is_none()
                && matches!(screen, StudScreen::SkillTraining | StudScreen::SkillItemSelect)
                && random_skill_stock(obs) == Some(0)))
        {
            self.clear_dialog_navigation();
            if self.skill_completed {
                self.credit_training();
                if !self.train_all && self.train_remaining == 0 {
                    return self.finish_training(TrainingEnd::QuotaMet);
                }
            }
            return self.finish_training(TrainingEnd::InsufficientSkillCards);
        }
        if self.transaction_sent_at.is_some() {
            return if self.training { self.train_skill_result(screen, obs) }
                else { self.buy_acquired(screen, obs) };
        }
        if self.journal.is_some() && !self.train_all && self.training
            && self.train_remaining == 0 && self.trained_runs > 0
            && self.phase == Phase::TrainGoMyTeam {
            return self.finish_training(TrainingEnd::QuotaMet);
        }
        if self.journal.is_some() && !self.training
            && self.gk_left == 0 && self.outfield_left == 0
            && self.phase == Phase::BuyGoContract {
            return self.buy_finish();
        }
        if screen == StudScreen::Unknown {
            use crate::match_brain::{MatchBrain, PageKind};
            let page = MatchBrain::new().classify(obs);
            if matches!(page, PageKind::BootSplash | PageKind::TitleScreen
                | PageKind::NotLoggedIn | PageKind::AnnouncementPage) {
                return BotAction::Nothing;
            }
            // C# 种马允许共享层确认主菜单；下移后顶部标题暂不可见时，
            // 只在这次入口导航中接受由 C# 底栏条件确认的目标行。
            if page == PageKind::MainMenu
                || (matches!(self.phase, Phase::BuyGoContract | Phase::TrainGoMyTeam)
                    && (obs.probes.stud_main_focus_x.is_some() || obs.probes.stud_top_focus_verified))
            {
                screen = StudScreen::MainMenu;
            }
        }
        if screen != StudScreen::MainMenu {
            self.seq.clear_main_menu_position();
        }
        // G06：赛后活动任务页优先拦截（与 C# `RunOnce` 开头同位置）。
        if let Some(a) = self
            .pm
            .step(obs, cfg.post_match_activity.auto_advance_weekly_tasks)
        {
            return a;
        }
        // 熔断（B11）：总时长放在启动引导之前，防止引导早返回绕过超时；
        // 同屏停留/无进展计时在引导退出后才懒初始化，避免返回引导耗时误触发 90s 熔断。
        let now = Instant::now();
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        if let Some(started) = self.started_at {
            if now.duration_since(started) > MAX_ROUNDS_DURATION {
                return self.abort("流程轮数超限");
            }
        }
        // G07：启动引导——只允许经 `other_module_nav::verified_other_module_back`
        // 核验过的安全退出页（新鲜帧、非加载、可见「返回」、无敏感弹窗）触发 B。
        if let Some(a) = self.guide.step(
            screen == StudScreen::MainMenu,
            screen != StudScreen::Unknown,
            Self::is_other_module_menu(obs),
            false,
            false,
        ) {
            return a;
        }
        if !matches!(screen, StudScreen::MainMenu | StudScreen::Unknown)
            && Self::verified_navigation_frame(obs)
        {
            self.main_menu_scan_left = 6;
            self.main_menu_down_armed = false;
            self.main_menu_down_probes = 0;
            self.main_menu_down_settled = false;
        }
        self.screen_since.get_or_insert(now);
        self.last_progress_at.get_or_insert(now);
        let progress_key = (
            self.gk_left,
            self.outfield_left,
            self.trained_runs,
            self.player_index,
            self.position_index,
            self.training_seek_steps,
        );
        if progress_key != self.last_progress_key {
            self.last_progress_key = progress_key;
            self.last_progress_at = Some(now);
        } else if let Some(last) = self.last_progress_at {
            if now.duration_since(last) > MAX_NO_PROGRESS_DURATION {
                return self.abort("流程长时间无进展");
            }
        }
        if screen != self.last_screen {
            self.last_screen = screen;
            self.screen_since = Some(now);
        } else if let Some(since) = self.screen_since {
            if now.duration_since(since) > MAX_STALL_DURATION {
                return self.abort("在同一界面停留过久");
            }
        }
        // A genuine loader can temporarily overlay the signed-player detail.
        // Retain the wall-clock watchdog and never commit a purchase receipt
        // or advance the detail based on such a transition frame.
        if screen == StudScreen::PostAcquireDetail && obs.probes.loading_veto(true) {
            return BotAction::Wait(350);
        }
        // 待发动作队列先排空，但每拍核对分类（B8）：排队期间界面变了
        // （如已按 A 离开当前页），剩下的键不再属于当前界面，清掉交回决策。
        if !self.seq.is_empty() {
            if let Some(prev) = self.seq_screen {
                if prev != screen {
                    self.seq.clear();
                }
            }
            if self.seq.guard_page(obs, 0) {
                if let Some(a) = self.seq.next() {
                    return a;
                }
            }
        }
        self.seq_screen = Some(screen);
        if self.stop_requested {
            return BotAction::Nothing;
        }
        match self.phase {
            Phase::BuyGoContract => self.buy_go_contract(screen, obs),
            Phase::BuyGoNormal => self.buy_go_normal(screen, obs),
            Phase::BuySortOpen => self.buy_sort_open(screen, obs),
            Phase::BuySortNavigate => self.buy_sort_navigate(screen),
            Phase::BuySortConfirm => self.buy_sort_confirm(screen, obs),
            Phase::BuySortClose => self.buy_sort_close(screen),
            Phase::BuyPick => self.buy_pick(screen),
            Phase::BuyDetail => self.buy_detail(screen, obs),
            Phase::BuyPayment => self.buy_payment(screen, obs),
            Phase::BuyAcquired => self.buy_acquired(screen, obs),
            Phase::BuyPostAcquire => self.buy_post_acquire(screen),
            Phase::BuyAfterList => self.buy_after_list(screen),
            Phase::BuyDone => BotAction::Nothing,
            Phase::TrainGoMyTeam => self.train_go_my_team(screen, obs),
            Phase::TrainGoPlayers => self.train_go_players(screen, obs),
            Phase::TrainOpenAction => self.train_open_action(screen, obs),
            Phase::TrainOpenFilter => self.train_open_filter(screen, obs),
            Phase::TrainFilterReset => {
                self.train_filter_reset(screen, self.cfg_snapshot.is_some_and(|c| c.2))
            }
            Phase::TrainFilterPosition => self.train_filter_position(screen, obs),
            Phase::TrainPositionSelect => self.train_position_select(screen),
            Phase::TrainFilterTraining => self.train_filter_training(screen, obs),
            Phase::TrainTrainingSelect => self.train_training_select(screen, obs),
            Phase::TrainTrainingConfirm => self.train_training_confirm(screen),
            Phase::TrainFilterRating => self.train_filter_rating(screen, obs),
            Phase::TrainRatingSelect => self.train_rating_select(screen),
            Phase::TrainFilterComplete => self.train_filter_complete(screen, obs),
            Phase::TrainApplied => self.train_applied(screen, obs),
            Phase::TrainPickPlayer => self.train_pick_player(screen, obs),
            Phase::TrainPlayerDetail => self.train_player_detail(screen, obs),
            Phase::TrainPlayerActions => self.train_player_actions(screen, obs),
            Phase::TrainSkillPage => self.train_skill_page(screen, obs),
            Phase::TrainSkillItem => self.train_skill_item(screen),
            Phase::TrainSkillConfirm => self.train_skill_confirm(screen, obs),
            Phase::TrainSkillResult => self.train_skill_result(screen, obs),
            Phase::TrainSkillBackPage => self.train_skill_back_page(screen),
            Phase::TrainSkillBackDetail => self.train_skill_back_detail(screen),
            Phase::TrainSkillBackList => self.train_skill_back_list(screen, obs),
            Phase::TrainStopped => BotAction::Nothing,
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod is_at_menu_tests;
