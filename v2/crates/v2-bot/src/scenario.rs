//! 场景（模块）的统一接口。
//!
//! 对应 C# 侧 `Core/Bot/Scenarios` 的各 `*Scenario` + 注册表
//! `BotModuleCatalog`：引擎只认这个 trait，不认具体场景类型
//!（C# `ARCH-ENGINE-KNOWLEDGE` 同款约束）。
//!
//! 场景必须是自包含的：`step` 只拿感知结果与配置，内部状态自己持有；
//! 场景之间不许互相引用（C# `ARCH-SCENARIO-CROSS` 同款约束）；
//! 场景里不做场次记账，比赛相关记账只走引擎（C# `ARCH-MATCHPLAY-OWNED`
//! 同款约束）。

#[derive(Clone, Debug, serde::Serialize)]
pub struct StudProgress {
    pub player: i32,
    pub card: i32,
    pub delivery: &'static str,
    pub close_attempts: u8,
    pub bought: i32,
    pub target: i32,
    pub trained: i32,
    pub training: bool,
    pub expected: &'static str,
    pub status: &'static str,
    pub skills: String,
}

/// Evidence from this decision's hardware boundary, never a game receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudDelivery {
    BlockedBeforePress,
    Unknown,
    Submitted,
    ProxyRead,
}

use v2_core::AppConfig;

use crate::{BotAction, Observation};

pub use crate::contracts::DecisionReason;

/// Optional extra OCR on the exact frame supplying this observation.
pub type FragmentReread<'a> = dyn FnMut(&Observation) -> Option<Observation> + 'a;

/// Recognition memo bound to one immutable observation, never shared with OCR enrichment.
pub struct ScenarioFrame<'a> {
    pub observation: &'a Observation,
    weekly_page: std::cell::OnceCell<crate::scenarios::weekly::WkScreen>,
}

impl<'a> ScenarioFrame<'a> {
    pub(crate) fn new(observation: &'a Observation) -> Self {
        Self { observation, weekly_page: std::cell::OnceCell::new() }
    }

    pub(crate) fn weekly_page(&self) -> crate::scenarios::weekly::WkScreen {
        *self.weekly_page.get_or_init(|| crate::scenarios::weekly::classify_weekly(self.observation))
    }
}

/// 一个可挂机场景。
///
/// `Send` 界是 M3 宿主的要求：引擎要进 `Mutex<BotEngine>` 交给后台线程，
/// 场景随引擎一起跨线程，故场景结构体只许放可跨线程的字段。
pub trait Scenario: Send {
    /// 场景 id（与 C# `ModuleIds` 常量同名，如 `"myleague"`）。
    fn id(&self) -> &'static str;

    /// 复位到初始状态（对应 C# `IModuleLifecycle.Reset`）。
    fn reset(&mut self);

    /// Discard menu input planned for the screen behind a verified dialog.
    fn clear_dialog_navigation(&mut self) {}

    /// A scenario may own a specific control before generic popup handling.
    fn priority_control(&mut self, _obs: &Observation, _cfg: &AppConfig) -> Option<BotAction> { None }

    fn priority_control_detail(&self) -> &'static str { "" }

    /// Only an accepted key-down starts the ladder approval receipt window.
    fn ladder_approval_pending(&self) -> bool { false }
    fn finish_ladder_approval(&mut self, _submitted: bool) {}

    /// The task may abandon a verified unrelated menu only while navigation is idle.
    fn permits_unrelated_submenu_exit(&self) -> bool { false }

    /// Clear pending input only if this task can yield to an activity reward.
    fn prepare_activity_reward(&mut self) -> bool { false }

    /// Only an idle navigation flow may discard its outstanding moves and
    /// return from a positively identified match hub. Other tasks opt out.
    fn prepare_hub_return(&mut self) -> bool { false }

    /// Monotonic count of completed objectives in this task, never a retry
    /// counter, an OCR reading, or the currently selected slot.
    fn completed_menu_objectives(&self) -> usize { 0 }

    /// Only re-arm navigation. The scenario must still decide whether to submit.
    fn recheck_match_entry(&mut self, _hub: bool) -> bool { false }

    /// Opt in only while waiting for navigation, never for scheduled delays.
    fn navigation_wait_reason(&self) -> Option<&'static str> { None }

    /// Non-transactional navigation only. Unknown shared pages require a
    /// positive scenario-specific menu classification.
    fn menu_wait_reason(&self, _obs: &Observation) -> Option<&'static str> { None }

    /// Clear optional work without emitting an input. Unsafe screens must decline.
    fn skip_optional_navigation(&mut self, _obs: &Observation) -> bool { false }

    /// Only a pending training action can request a local result reread.
    fn expects_skill_receipt(&self) -> bool { false }
    /// The sign footer was submitted. Prefer a current-frame amount reread.
    fn expects_free_payment(&self) -> bool { false }

    /// Display only. Never feed workshop counters into match or queue accounting.
    fn stud_progress(&self) -> Option<StudProgress> { None }

    /// Native host supplies the local journal directory and account verifier.
    /// Offline replay and non-workshop scenarios have no side effects.
    fn configure_stud_guard(&mut self, _dir: std::path::PathBuf,
        _account_reader: std::sync::Arc<dyn Fn() -> Option<u32> + Send + Sync>) {}
    /// Host binds the exact reviewed configuration, including before the first
    /// workshop frame (hot config may otherwise change it during startup).
    fn bind_stud_start_config(&mut self, _key: (i32, i32, bool, i32, bool)) {}
    fn stud_debit_requested(&self) -> bool { false }
    fn finish_stud_debit(&mut self, _delivery: StudDelivery) {}
    /// Whether this scenario just emitted a reward-track Confirm awaiting pad delivery.
    fn reward_track_confirm_pending(&self) -> bool { false }
    /// Commit or roll back a pending reward-track Confirm after hardware submission.
    fn finish_reward_track_confirm(&mut self, _submitted: bool) {}
    fn on_pause_changed(&mut self, _paused: bool, _at: std::time::Instant) {}

    /// Expected panel before the decision and its bounds in client percentages.
    fn stud_review(&self) -> Option<(&'static str, [u8; 4])> { None }

    /// Opt in to a same-frame focused-row reread in the league item list.
    fn wants_league_exp_reread(&self, _cfg: &AppConfig) -> bool { false }

    /// A pending decision needs another capture with uncached OCR.
    fn discard_frame_review(&mut self) {}
    fn needs_frame_review(&self) -> bool { false }
    fn review_frame(&mut self, _obs: &Observation, _fresh: bool,
        _read: &mut dyn FnMut([f32; 4]) -> Option<String>) {}

    /// Optional same-frame OCR request for a known menu and one missing field.
    fn ui_ocr_request(&self, _obs: &Observation, _cfg: &AppConfig) -> Option<crate::ui_ocr::UiOcrRequest> {
        None
    }

    /// Reject enrichment if it would change the scenario's page classification.
    fn accepts_ui_ocr(&self, _before: &Observation, _after: &Observation) -> bool {
        true
    }

    /// 一个节拍的决策：只读感知结果与配置，返回本节拍的动作。
    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction;

    /// Runtime variant with an on-demand OCR pass. Other scenarios keep their normal step.
    fn step_with_fragment_reread(
        &mut self,
        obs: &Observation,
        cfg: &AppConfig,
        _reread: &mut FragmentReread<'_>,
    ) -> BotAction {
        self.step(obs, cfg)
    }

    fn step_on_frame(
        &mut self, frame: &ScenarioFrame<'_>, cfg: &AppConfig, reread: &mut FragmentReread<'_>,
    ) -> BotAction {
        self.step_with_fragment_reread(frame.observation, cfg, reread)
    }

    fn transition_reached_on_frame(&self, frame: &ScenarioFrame<'_>) -> bool {
        self.ui_transition_reached(frame.observation)
    }

    fn suppress_popup_on_frame(&self, frame: &ScenarioFrame<'_>) -> bool {
        self.suppress_popup_brain(frame.observation)
    }

    /// Take an optional reason from the immediately preceding scenario step.
    /// A non-owning scenario must not attach its reason to another handler's action.
    fn take_decision_reason(&mut self) -> Option<DecisionReason> { None }

    /// Consume one bounded navigation failure. The host owns opt-in and quotas.
    fn take_ocr_miss(&mut self) -> Option<&'static str> { None }

    // ---- M2 遗留边信道（M3 接线，全部带默认实现 = 无动作）----
    //
    // 引擎每轮 `run_step` 后调 `BotEngine::poll_side_channels` 读这些钩子，
    // 再由宿主记日志/更新状态；`check_match_stop` 则在每场结束后由引擎
    // 在 `note_match_done` 里调一次。场景里已有的同名方法在这里委托，
    // 不要在 trait 方法里直接调同名方法（会递归）——各场景实现里用
    // `Self::方法(self)` 的形式调固有方法。

    /// 仅返回当前场景核实过的状态，供界面及诊断使用。
    fn pre_match_status(&self, _cfg: &AppConfig) -> Option<&'static str> { None }

    /// 暂停菜单无跳过命令时的场景专属判据（默认 false）。
    fn is_pause_without_skip(&self, _obs: &Observation) -> bool { false }

    /// 评分结算回执覆盖判定（默认 false）。
    fn is_rating_receipt_override(&self, _obs: &Observation) -> bool { false }

    /// 场景感知的界面覆盖标签（共享关键页/弹窗保持 `PageKind::describe()` 稳定口径）。
    fn describe_screen(
        &self,
        _page: crate::match_brain::PageKind,
        _obs: &Observation,
    ) -> Option<&'static str> {
        None
    }

    /// 已完成菜单归零操作时，要求引擎从新采集的一帧重读 OCR。
    /// 强制重读失败不推进场景，因此不会用旧的磁贴位置发送按键。
    fn wants_fresh_ocr(&self) -> bool {
        false
    }

    /// Label of a pending UI transition following a scenario-owned confirm.
    fn pending_ui_transition(&self) -> Option<&'static str> { None }

    /// A current observation independently identifies a destination for that transition.
    fn ui_transition_reached(&self, _obs: &Observation) -> bool { false }

    /// 是否请求停机（买完/训完/刷完/熔断/场次达标）。
    fn should_stop(&self) -> bool {
        false
    }

    /// 停机原因（一句人话，如「已达到设定组别 3」）。
    ///
    /// 引擎在停机那一刻读一次，宿主写进运行日志与前端「停止原因」。
    /// 默认 `None` = 由引擎按场次计数兜底出一句通用原因。
    /// 2026-12-05 之前这里没有出口：明明是按设定完成的任务，界面上却和
    /// 崩溃一样只显示「已停止」。
    fn stop_reason(&self) -> Option<String> {
        None
    }

    /// True only after a scenario positively verifies its goal.
    fn goal_completed(&self) -> bool { false }

    /// 场景子流程攒下的日志行（消费一次）。引擎每轮 `run_step` 后调
    /// `BotEngine::poll_side_channels` 读走，宿主记环；默认无日志。
    fn take_pending_logs(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// 本轮新增的满级球员数（消费一次）。引擎加到 `maxed_count`
    ///（G23 通知/每日统计共用该计数）；默认 0。
    fn take_maxed_delta(&mut self) -> u32 {
        0
    }

    /// 当前场景是否要求引擎级弹窗大脑（`PopupBrain`）让路。
    ///
    /// 两种情形都返回 true：
    /// 1. 场景正在多步操作专属页（满级换人巡逻等）——专属弹窗与普通弹窗
    ///    同屏有「取消」等词，`PopupBrain` 先跑会抢按；
    /// 2. 当前帧是**别的模块的残留页**（周活动卡片页、锦标赛页…）——这些
    ///    页面底栏/卡片上印着「继续 / 进入 / 领取」，字高与位置都落在弹窗
    ///    按钮带内，`PopupBrain` 会把它当成「单键确认弹窗」一路静默按 A，
    ///    场景层的启动引导（按 B 退回）永远轮不到。用户实机 2026-12-05：
    ///    停在周活动页启动 AI 天梯，20 秒一步没动，日志只有一条
    ///    `WaitAfter(Confirm, 2000)`。
    ///
    /// 传 `obs` 是为了按当前帧判断（引擎在 `step` 之前问，不能靠上一轮状态）。
    fn suppress_popup_brain(&self, _obs: &Observation) -> bool {
        false
    }

    /// An overwrite confirmation must belong to an active item purchase.
    fn accepts_item_replacement(&self, _cfg: &AppConfig) -> bool {
        false
    }

    /// Record a verified, non-spending shop rejection before generic OK consumes it.
    fn note_item_purchase_unavailable(&mut self, _obs: &Observation, _cfg: &AppConfig) -> bool { false }

    /// Exact points price for a pending EXP purchase only.
    fn pending_exp_charge(&self, _cfg: &AppConfig) -> Option<u32> {
        None
    }

    /// Only a scenario with an outstanding item selection can authorize a points debit.
    fn accepts_item_charge(&self, _price: u32, _cfg: &AppConfig) -> bool {
        false
    }

    /// 取走接力目标（周活动刷完后的 `AfterCompleteModule`），消费一次。
    fn take_handoff(&mut self) -> Option<String> {
        None
    }

    /// 取走重启游戏请求（只打关键比赛时跳过普通比赛），消费一次。
    fn take_restart_request(&mut self) -> bool {
        false
    }

    /// A requested restart did not reach an actual termination attempt.
    /// Re-resolve against a fresh frame; do not charge a failed restart.
    fn on_restart_cancelled(&mut self) {}

    /// 重启游戏执行完后的回调（`success` 为是否真的重启成功）。
    fn on_restarted(&mut self, _success: bool) {}

    /// 场次停止判定（纯判定，记账在引擎）：总场次 / 关键场次任一达标
    /// 即返回 `true`，引擎随后停机。
    fn check_match_stop(
        &mut self,
        _matches_done: i32,
        _key_matches_done: i32,
        _cfg: &AppConfig,
    ) -> bool {
        false
    }

    /// 当前帧是否是本场景的菜单/主页（P1-4：C# `MarkAtMenu` 的 v2 形态）。
    ///
    /// 引擎在 `observe_match_session` 里每帧问一次：只有当前场景认领
    /// “这是我的菜单/主页”，引擎才把 LeaguePage 帧当作“回到菜单”
    /// （清「须先见菜单」门、可信关场）。默认 `false` = 不认领——不认领
    /// 时 LeaguePage 帧不清门、不关场（安全默认；MatchHub/MainMenu 是
    /// 无歧义的菜单页，仍由引擎直接认，不走这个钩子）。
    ///
    /// C# 里场景层在自己的主页上调 `MatchPlay.MarkAtMenu()`（AI 天梯：
    /// 组别主页 `DivisionHome` 与分类选择页 `CategorySelect`）；v2 里
    /// 天梯场景用自己的 `classify_menu` 认主页，在这里返回 true 即可，
    /// 不用改引擎的页面分类。注意对方阵容页同样印着“前往比赛”，只凭
    /// 词路分不清主页与阵容页，所以引擎不再用“含前往比赛/下个赛季”
    /// 的词路认 LeaguePage 主页。
    fn is_at_menu(&self, _obs: &Observation) -> bool {
        false
    }

    /// 一场比赛刚开赛时由引擎回调（会话跟踪器确认开赛后调一次）。
    /// 场景用它复位“本场一次性”状态（如暂停菜单的跳过封锁、跳过倒计时起点）。
    fn on_match_started(&mut self) {}

    /// 一场可信的比赛结束时由引擎回调（终场页 / 回到菜单；5 分钟超时
    /// 收尾不可信，不调）。场景用它复位每场状态（购买核验、换人间隔计数等）。
    fn on_match_ended(&mut self, _cfg: &AppConfig) {}

    /// 暂停菜单里 MatchBrain 回了 Back（本场确认无法跳过）时由引擎回调。
    /// 只有我的联赛用它置位 `skip_blocked_this_match`。
    fn note_match_pause_back(&mut self) {}

    /// 暂停菜单是否已确认本场无法跳过（MatchBrain 的 `allow_match_skip`
    /// 开关由引擎按此值同步）。
    fn match_skip_blocked(&self) -> bool {
        false
    }

    // ---- G23：Notifier 事件源（默认空串/0，不编造）----
    //
    /// 当前组别（如 AI 天梯的 "Division 3"）。无该信息时返回空串。
    fn division(&self) -> String {
        String::new()
    }

    /// 当前组别数字（O1：`division()` 是展示串 `"Division 8"`，宿主侧
    /// `parse::<i32>()` 永远失败，`BotStatus.division` 恒为 0、前端恒显 —；
    /// 数值版由有组别信息的场景直接返回数字，默认 0 = 未知）。
    fn division_number(&self) -> u32 {
        0
    }

    /// 当前评分（AI 天梯主页读数）。无该信息时返回 0。
    fn rating(&self) -> u32 {
        0
    }
}
