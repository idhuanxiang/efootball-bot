//! 满级换人 11 人巡逻控制器：C# `MaxLevelSwapController` 的逐拍移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Scenarios/MyLeague/MaxLevelSwapController.cs`
//!（21 个相位、巡检路径 `↑←↑→→→→→↓←`、能力点分配、后备换入、
//! 排序/筛选只做一次、卡住逃生、700 轮保险丝）。
//!
//! # 与 C# 的执行模型差异
//!
//! C# 的 `StepCore` 每轮直接 await 手柄调用（一轮内可连发多键）；
//! v2 的场景每拍只返回一个 [`BotAction`]，故本控制器自带动作队列：
//! 相位逻辑一次把一批按键推进队（队尾附 C# 的返回延时），之后每拍
//! 只弹队首一键；队空时才用新一帧跑相位逻辑。队内按键由引擎按
//! `timing.dpad_hold_ms / tap_hold_ms / tap_gap_ms` 起搏，与 C# 的
//! `DpadRepeat` 节奏同口径。
//!
//! # 满级判定
//!
//! 不 OCR 任何等级数字：球员动作弹窗首项白字「等级训练完成」= 满级、
//! 灰字「等级训练」= 未满级；能力点有无走像素探针
//! （`SwapProbes.has_ability_point_badge`）。数字读数
//! （`read_level_loose`）只作逐人日志的补充证据，读不出不阻塞巡检。
//!
//! # 未移植项
//!
//! - 读不出详情页帧的 `data\dump\` 落帧：场景层不写盘，可疑帧收集
//!   由宿主 `sampling.rs` 覆盖（引擎出错时节流落盘）；
//! - C# 的详情裁切重读仍保留为工具函数，但 `StepCore` 不调用读取回调；
//!   v2 与 C# 实际运行路径一致，不额外重读、不用等级数字控制换人。
//! - C# 的 `_readTries` 字段在原版里只声明/清零、从未使用，本移植不含它。

use std::collections::VecDeque;

use crate::max_level::{
    classify_swap_screen, has_dialog_confirm_words, is_card_type_filter_set, is_game_error_dialog,
    read_level_loose, SwapScreen,
};
use crate::{BotAction, Observation};

/// 光标巡检路径（C# `CursorMoves`）：位置 0 = 门将（进页默认位）；
/// `moves[i]` = 从位置 i-1 到位置 i 的移动（共 11 位）。
const CURSOR_MOVES: [BotAction; 10] = [
    BotAction::DpadUp,
    BotAction::DpadLeft,
    BotAction::DpadUp,
    BotAction::DpadRight,
    BotAction::DpadRight,
    BotAction::DpadRight,
    BotAction::DpadRight,
    BotAction::DpadRight,
    BotAction::DpadDown,
    BotAction::DpadLeft,
];

/// 整轮巡检轮数保险丝（C# `MaxRounds`，约 700 轮 × ~1.2s ≈ 14 分钟上限）。
const MAX_ROUNDS: u32 = 700;
/// `Done` 相位累计轮数上限（C# `MaxDoneRounds`，防收尾无限卡死）。
const MAX_DONE_ROUNDS: u32 = 15;

/// 巡逻相位（与 C# `Phase` 同名同义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    /// 已按 Y，等待进入比赛计划（站位页）。
    Opening,
    /// 站位页：光标移动到当前巡检位 + Y 进详情。
    Inspect,
    /// 详情页：X 球员动作（弹窗「等级训练完成」判满级，不读任何数字）。
    DetailRead,
    /// 详情页 B 后：确认回站位页并推进到下一位。
    InspectAdvance,
    /// 球员动作弹窗：白字「等级训练完成」=满级→↓+A；灰字「等级训练」=未满级→B。
    ActionPopup,
    /// 分配页：Y 推荐分配（只按一次即归零）；弹窗滞留=无能力点→B 直接换人。
    AllocWait,
    /// 分配完成：B 关闭分配页（不读数不复按）→ 详情页。
    AllocDone,
    /// 回详情页确认能力点 = 0 → B。
    DetailVerify,
    /// 站位页：A 选中该球员。
    LineupSelect,
    /// ←×8 进侧栏 → 上×5 下×3 落「后备球员」→ A。
    SidebarNav,
    /// 后备列表：←+A 开排序弹窗。
    BenchWait,
    /// 排序弹窗：上×6 下×2 落「整体评价」+ 箭头核验 + A。
    SortWait,
    /// 排序已应用：回列表 ← ↓ A 开筛选。
    SortApplied,
    /// 筛选页：↓×4 落「卡片类型」→ A。
    FilterWait,
    /// 卡片类型子页：固定勾选序列 → B。
    CardTypeWait,
    /// 回筛选页：↓×4 落比赛风格 ↓ 落完成 → A 应用。
    FilterApply,
    /// 筛选后的列表：跳过头像压暗的卡，A 换入第一张亮卡。
    BenchSwap,
    /// A 后直接退出：反复 B 完成（动画吞输入）→ 确认窗上移+A、错误弹窗 A → 主页。
    SwapExit,
    /// 主页 Y 重进比赛计划（光标回门将）。
    Reopen,
    /// 盲走光标回刚换人的位置（不带等级识别）。
    Rewind,
    /// 巡检完成：B 返回主页后收尾。
    Done,
}

/// 满级换人 11 人巡逻控制器。
pub struct SwapController {
    phase: Phase,
    /// 当前巡检位（0=门将 … 10=最后一位）。
    pos: usize,
    /// 刚完成换人的位置（重进后盲走回这里）。
    swap_pos: usize,
    /// 阶段内画面不符的连续观察轮数。
    stall: u32,
    /// B 逃生次数（≤3，超了整场放弃）。
    escapes: u32,
    /// 本轮巡检总轮数（保险丝）。
    rounds: u32,
    /// 已交给引擎的换人尝试，不代表游戏完成了换人。
    swap_attempts: u32,
    pending_swap_press: bool,
    /// 已检出满级球员数。
    maxed: u32,
    /// 本次排序弹窗已按过几次 Y 翻方向（至多 2 次）。
    sort_flips: u32,
    /// 本轮巡检已完成过一次排序+筛选（每轮 Reset 清零，逐轮重设
    /// 把一次失败的方向/筛选状态损失封顶在一轮）。
    sort_filter_done: bool,
    /// 当前位详情页读到的「有剩余能力点」（橙圈徽标像素判定）。
    has_points: bool,
    /// 暗卡探针连续全暗中重探计数（网格未渲染完的过场帧）。
    dark_probe_tries: u32,
    /// `SwapExit` 内的观察轮计数。
    verify_rounds: u32,
    /// `Rewind` 是否需要从门将盲走到换人位。
    rewind_walk: bool,
    /// `Rewind` 已把光标走到本巡检位，`Inspect` 不再补移动（只按 Y）。
    skip_inspect_move: bool,
    /// 退出驱动的上一次逃生键是否为 A（A/B 交替，防止卡死在确认窗上）。
    exit_used_a: bool,
    /// `Done` 相位累计轮数。
    done_rounds: u32,
    finished_patrol: bool,
    completed: bool,
    /// 待发动作队列（相位逻辑一次推进一批，`step` 每拍只弹队首一键）。
    queue: VecDeque<BotAction>,
    /// 待排出的日志行（场景经 `Scenario::take_pending_logs` 交给宿主）。
    pending_logs: Vec<String>,
    /// 本轮新增的满级球员数（场景经 `Scenario::take_maxed_delta` 交给引擎）。
    maxed_delta: u32,
}

impl SwapController {
    /// 新控制器（空闲）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            pos: 0,
            swap_pos: 0,
            stall: 0,
            escapes: 0,
            rounds: 0,
            swap_attempts: 0,
            pending_swap_press: false,
            maxed: 0,
            sort_flips: 0,
            sort_filter_done: false,
            has_points: false,
            dark_probe_tries: 0,
            verify_rounds: 0,
            rewind_walk: false,
            skip_inspect_move: false,
            exit_used_a: false,
            done_rounds: 0,
            finished_patrol: false,
            completed: false,
            queue: VecDeque::new(),
            pending_logs: Vec::new(),
            maxed_delta: 0,
        }
    }

    /// 巡检是否激活（激活时场景层才允许触发新的巡检）。
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// True only after the patrol finished and the home page was observed.
    pub fn completed(&self) -> bool { self.completed }

    /// 已检出满级球员数（本轮累计）。
    #[must_use]
    pub fn maxed_count(&self) -> u32 {
        self.maxed
    }

    /// 换人动作建议（本轮累计）；无名单变化证据时不报成功数。
    #[must_use]
    pub fn swap_attempt_count(&self) -> u32 {
        self.swap_attempts
    }

    /// 复位到空闲（清空队列；待排出的日志与满级增量保留——它们由
    /// 场景 `take_pending_logs` / `take_maxed_delta` 在本拍结束后
    /// 才读走，复位时清掉会丢最后一批逐人日志/计数）。
    pub fn reset(&mut self) {
        let logs = std::mem::take(&mut self.pending_logs);
        let delta = self.maxed_delta;
        *self = Self::new();
        self.pending_logs = logs;
        self.maxed_delta = delta;
    }

    /// 在联赛主页触发：调用方已按 Y 打开比赛计划，本控制器等站位页出现。
    pub fn start_from_home(&mut self) {
        self.reset();
        self.phase = Phase::Opening;
        self.log("满级巡检开始：按 Y 打开比赛计划（光标默认门将）");
    }

    /// 已在比赛计划（首发站位页）触发：跳过按 Y，直接从门将开始巡检。
    pub fn start_on_plan(&mut self) {
        self.reset();
        self.phase = Phase::Inspect;
        self.pos = 0;
        self.log("满级巡检开始：已在比赛计划内，直接从门将巡检");
    }

    /// 取走待排出的日志行（消费一次）。
    #[must_use]
    pub fn take_pending_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_logs)
    }

    /// 取走本轮新增的满级球员数（消费一次）。
    #[must_use]
    pub fn take_maxed_delta(&mut self) -> u32 {
        std::mem::take(&mut self.maxed_delta)
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.pending_logs.push(format!("[我的联赛] {}", msg.into()));
    }

    fn push(&mut self, action: BotAction) {
        self.queue.push_back(action);
    }

    fn push_n(&mut self, action: BotAction, n: usize) {
        for _ in 0..n {
            self.queue.push_back(action.clone());
        }
    }

    /// 队首动作（队列空时 `None`，调用方跑相位逻辑）。
    fn next_queued(&mut self) -> Option<BotAction> {
        let action = self.queue.pop_front()?;
        if self.pending_swap_press && action.is_confirm() {
            self.pending_swap_press = false;
            self.swap_attempts += 1;
        }
        Some(action)
    }

    /// 当前位详情页读数（日志补充证据，读不出为空串，不阻塞巡检）。
    fn level_note(obs: &Observation) -> String {
        match read_level_loose(obs) {
            Some(s) if s.level_max > 0 => {
                format!("等级 {}/{}，能力点 {}", s.level, s.level_max, s.points)
            }
            Some(s) => format!("等级 {}（上限读不出），能力点 {}", s.level, s.points),
            None => String::new(),
        }
    }

    /// 一拍决策：先关游戏错误弹窗，再取队首动作；队空时跑相位逻辑。
    /// 返回 `None` = 巡检结束（已复位，交还场景正常流程）。
    pub fn step(&mut self, obs: &Observation) -> Option<BotAction> {
        if !self.is_active() {
            return None;
        }
        // 保险丝：每拍都计轮数（含队内排空拍）。
        if self.phase != Phase::Done {
            self.rounds += 1;
            if self.rounds > MAX_ROUNDS {
                return self.abort("巡检轮数超限");
            }
        }
        if self.phase == Phase::Done {
            self.done_rounds += 1;
            if self.done_rounds > MAX_DONE_ROUNDS {
                self.log(format!("满级巡检收尾超过 {MAX_DONE_ROUNDS} 轮，未确认回主页"));
                self.reset();
                return None;
            }
        }
        // 与 C# 一样先处理错误弹窗。此确认不入队，避免被旧页面的按键挡住，
        // 也不消耗原队列：弹窗消失后才恢复该相位尚未发送的动作。
        if is_game_error_dialog(obs) {
            self.log("游戏错误弹窗（功能暂时不可用）：按 A 关闭后继续");
            return Some(BotAction::Confirm.with_wait(1200));
        }
        if let Some(a) = self.next_queued() {
            return Some(a);
        }
        let screen = classify_swap_screen(obs);
        let home = obs.contains_joined("前往比赛") || obs.contains_joined("下个赛季");
        match self.phase {
            Phase::Idle => None,
            Phase::Opening => self.phase_opening(screen),
            Phase::Inspect => self.phase_inspect(screen),
            Phase::DetailRead => self.phase_detail_read(obs, screen),
            Phase::InspectAdvance => self.phase_inspect_advance(screen),
            Phase::ActionPopup => self.phase_action_popup(obs, screen),
            Phase::AllocWait => self.phase_alloc_wait(screen),
            Phase::AllocDone => self.phase_alloc_done(screen),
            Phase::DetailVerify => self.phase_detail_verify(screen),
            Phase::LineupSelect => self.phase_lineup_select(screen),
            Phase::SidebarNav => self.phase_sidebar_nav(screen),
            Phase::BenchWait => self.phase_bench_wait(screen),
            Phase::SortWait => self.phase_sort_wait(obs, screen),
            Phase::SortApplied => self.phase_sort_applied(screen),
            Phase::FilterWait => self.phase_filter_wait(obs, screen),
            Phase::CardTypeWait => self.phase_card_type_wait(screen),
            Phase::FilterApply => self.phase_filter_apply(screen),
            Phase::BenchSwap => self.phase_bench_swap(obs, screen),
            Phase::SwapExit => self.phase_swap_exit(obs, screen, home),
            Phase::Reopen => self.phase_reopen(screen, home),
            Phase::Rewind => self.phase_rewind(screen),
            Phase::Done => self.phase_done(obs, screen, home),
        }
    }

    /// 阶段内画面不符合预期：连续 3 轮先观察，再 B 逃生一次；
    /// 逃生 3 次整场放弃。
    fn stall(&mut self, what: &str, screen: SwapScreen) -> Option<BotAction> {
        self.stall += 1;
        if self.stall <= 3 {
            return Some(BotAction::Wait(1100));
        }
        self.stall = 0;
        self.escapes += 1;
        if self.escapes <= 3 {
            self.log(format!(
                "满级巡检卡住（{what}，画面 {screen:?}）：按 B 逃生（第 {} 次）",
                self.escapes
            ));
            self.push(BotAction::Back.with_wait(1100));
            return self.next_queued();
        }
        self.abort(&format!("连续卡住（{what}）"))
    }

    fn abort(&mut self, reason: &str) -> Option<BotAction> {
        self.log(format!(
            "满级巡检放弃：{reason}。按 B 尝试退出，下次比赛结束后重试"
        ));
        self.queue.clear();
        self.pending_swap_press = false;
        self.done_rounds = 0;
        self.phase = Phase::Done;
        self.finished_patrol = false;
        self.rounds = 0;
        self.push(BotAction::Back.with_wait(2000));
        self.next_queued()
    }

    fn phase_opening(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Lineup {
            self.stall = 0;
            self.pos = 0;
            self.phase = Phase::Inspect;
            self.log("已进入比赛计划，从门将开始巡检");
            return Some(BotAction::Wait(600));
        }
        // Y 未生效（弹窗/加载）：重按，最多 3 次。
        self.stall += 1;
        if self.stall <= 3 {
            self.push(BotAction::PressY.with_wait(1200));
            return self.next_queued();
        }
        self.abort("打开比赛计划失败")
    }

    fn phase_inspect(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Detail {
            self.stall = 0;
            self.phase = Phase::DetailRead; // 上一轮 Y 已生效
            return Some(BotAction::Wait(300));
        }
        if screen != SwapScreen::Lineup {
            return self.stall("站位页异常", screen);
        }
        self.stall = 0;
        if self.skip_inspect_move {
            self.skip_inspect_move = false; // Rewind 已把光标走到本巡检位
        } else if self.pos > 0 {
            self.push(CURSOR_MOVES[self.pos - 1].clone());
        }
        self.push(BotAction::PressY.with_wait(1300));
        self.log(format!("巡检第 {}/11 位：打开球员详情", self.pos + 1));
        self.phase = Phase::DetailRead;
        self.next_queued()
    }

    fn phase_detail_read(&mut self, obs: &Observation, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Detail {
            self.stall = 0;
            // 先判能力点（橙圈徽标=有剩余能力点需加点，白字 0=无需加点），
            // 再 X 球员动作，弹窗首项判满级——不 OCR 任何等级数字。
            self.has_points = obs.probes.swap.has_ability_point_badge;
            self.push(BotAction::PressX.with_wait(1100));
            self.phase = Phase::ActionPopup;
            return self.next_queued();
        }
        if screen == SwapScreen::ActionPopup {
            self.phase = Phase::ActionPopup; // X 已生效
            return Some(BotAction::Wait(300));
        }
        if screen == SwapScreen::Lineup {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::PressY.with_wait(1100)); // Y 未生效，重按
                return self.next_queued();
            }
        }
        self.stall("详情页未打开", screen)
    }

    fn phase_inspect_advance(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Lineup {
            self.stall = 0;
            if self.pos >= CURSOR_MOVES.len() {
                self.log(format!(
                    "首发巡检完成（逐位巡检）：满级 {} 名，换人尝试 {} 次（未核对名单）",
                    self.maxed, self.swap_attempts
                ));
                self.phase = Phase::Done;
                self.finished_patrol = true;
                self.push(BotAction::Back.with_wait(1200));
                return self.next_queued();
            }
            self.pos += 1;
            self.phase = Phase::Inspect;
            return Some(BotAction::Wait(500));
        }
        if screen == SwapScreen::Detail {
            self.push(BotAction::Back.with_wait(1000)); // B 未生效再按
            return self.next_queued();
        }
        self.stall("详情退出异常", screen)
    }

    fn phase_action_popup(&mut self, obs: &Observation, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::ActionPopup {
            self.stall = 0;
            let note = Self::level_note(obs);
            let note = if note.is_empty() {
                String::new()
            } else {
                format!("（{note}）")
            };
            if !obs.contains_joined("等级训练完成") {
                // 未满级（弹窗首项灰字「等级训练」）→ 不用加点，下一位。
                self.log(format!(
                    "第 {}/11 位未满级（弹窗「等级训练」无「完成」{note}）：下一位",
                    self.pos + 1
                ));
                self.push(BotAction::Back.with_wait(1100));
                self.phase = Phase::InspectAdvance;
                return self.next_queued();
            }
            self.maxed += 1;
            self.maxed_delta += 1;
            self.swap_pos = self.pos;
            if !self.has_points {
                // 满级 + 能力点 0 → 不用加点，B 关弹窗直接走选人换人。
                self.log(format!(
                    "第 {}/11 位球员满级（弹窗「等级训练完成」，能力点 0{note}）：直接换人",
                    self.pos + 1
                ));
                self.push(BotAction::Back.with_wait(1100));
                self.phase = Phase::LineupSelect;
                return self.next_queued();
            }
            // 满级 + 有剩余能力点 → 先 ↓+A 分配，完成后换人。
            self.log(format!(
                "第 {}/11 位球员满级（弹窗「等级训练完成」，有剩余能力点{note}）：分配能力点并换人",
                self.pos + 1
            ));
            self.push(BotAction::DpadDown);
            self.push(BotAction::Confirm.with_wait(1400));
            self.phase = Phase::AllocWait;
            return self.next_queued();
        }
        if screen == SwapScreen::Detail {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::PressX.with_wait(1100)); // X 未生效
                return self.next_queued();
            }
        }
        self.stall("球员动作弹窗未出现", screen)
    }

    fn phase_alloc_wait(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Alloc {
            self.stall = 0;
            // 推荐分配一次即归零，不读数不复按（OCR 把 0/86 丢斜杠读成
            // 086 会误判「还有剩余」无限按 Y，2026-10-24 实机死循环）。
            self.push(BotAction::PressY.with_wait(1300));
            self.phase = Phase::AllocDone;
            return self.next_queued();
        }
        if screen == SwapScreen::ActionPopup {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::Confirm.with_wait(1100)); // A 未生效
                return self.next_queued();
            }
            // ↓+A 后弹窗仍在：满级但无剩余能力点，「能力点分配」不可用——
            // B 关弹窗直接走换人（LineupSelect 会补一次 B 退详情）。
            self.stall = 0;
            self.log("能力点分配项不可用（无剩余能力点）：B 关弹窗直接换人");
            self.push(BotAction::Back.with_wait(1100));
            self.phase = Phase::LineupSelect;
            return self.next_queued();
        }
        self.stall("能力点分配页未打开", screen)
    }

    fn phase_alloc_done(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Alloc {
            self.stall = 0;
            self.push(BotAction::Back.with_wait(1100)); // B 关闭分配页 → 详情页
            self.phase = Phase::DetailVerify;
            return self.next_queued();
        }
        if screen == SwapScreen::Detail {
            self.phase = Phase::DetailVerify; // 已自动关闭
            return Some(BotAction::Wait(300));
        }
        self.stall("分配页关闭异常", screen)
    }

    fn phase_detail_verify(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Detail {
            self.stall = 0;
            self.push(BotAction::Back.with_wait(1100)); // B 退出详情 → 站位页选中该球员
            self.phase = Phase::LineupSelect;
            return self.next_queued();
        }
        if screen == SwapScreen::Alloc {
            self.push(BotAction::Back.with_wait(1000));
            return self.next_queued();
        }
        self.stall("分配后详情页异常", screen)
    }

    fn phase_lineup_select(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Lineup {
            self.stall = 0;
            self.push(BotAction::Confirm.with_wait(1300)); // A 选中该球员
            self.phase = Phase::SidebarNav;
            return self.next_queued();
        }
        if screen == SwapScreen::Detail {
            self.push(BotAction::Back.with_wait(1000));
            return self.next_queued();
        }
        self.stall("选中球员异常", screen)
    }

    fn phase_sidebar_nav(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen != SwapScreen::Lineup {
            return self.stall("侧栏导航异常", screen);
        }
        self.stall = 0;
        self.push_n(BotAction::DpadLeft, 8); // 饱和进侧栏
        self.push_n(BotAction::DpadUp, 5); // 饱和到「战术」
        self.push_n(BotAction::DpadDown, 3); // 战术→球队→替补球员→后备球员
        self.push(BotAction::Confirm.with_wait(1600));
        self.phase = Phase::BenchWait;
        self.next_queued()
    }

    fn phase_bench_wait(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Bench {
            self.stall = 0;
            if self.sort_filter_done {
                // 本轮巡检已设置过排序+筛选（设置会持久）：不再重复进出
                // 两个页面，直奔选卡。
                self.log("排序/筛选本轮巡检已设置：直接选卡换人");
                self.phase = Phase::BenchSwap;
                return Some(BotAction::Wait(300));
            }
            self.push(BotAction::DpadLeft); // 列表 → 侧栏排序图标
            self.push(BotAction::Confirm.with_wait(1100));
            self.phase = Phase::SortWait;
            return self.next_queued();
        }
        if screen == SwapScreen::Lineup {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::Confirm.with_wait(1100)); // 侧栏 A 未生效
                return self.next_queued();
            }
        }
        self.stall("后备球员页未打开", screen)
    }

    fn phase_sort_wait(&mut self, obs: &Observation, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Sort {
            self.stall = 0;
            // 先识别是否已设置（中断续跑/重复进入）：整体评价已勾 + 箭头为上
            // = 正确，直接 B 返回走筛选。按 Y 翻方向至多 2 次（翻过之后
            // 下一帧重新读箭头）。
            if obs.probes.swap.overall_rating_checked {
                let arrow_up = obs.probes.swap.sort_arrow_up;
                if arrow_up == Some(false) && self.sort_flips < 2 {
                    self.sort_flips += 1;
                    let (top, bottom, total) = obs.probes.swap.sort_arrow_diag;
                    self.push(BotAction::PressY.with_wait(1100));
                    self.log(format!(
                        "整体评价已勾选、箭头读数为下（{top}/{bottom}/{total}）：按 Y 翻方向（第 {} 次）",
                        self.sort_flips
                    ));
                    return self.next_queued();
                }
                if arrow_up == Some(false) {
                    self.log("翻方向两次后箭头仍读为下：按升序继续（探针读数见上条日志）");
                }
                self.log("排序键已是「整体评价」：B 返回，继续筛选");
                self.push(BotAction::Back.with_wait(1100));
                self.phase = Phase::SortApplied;
                return self.next_queued();
            }
            self.push_n(BotAction::DpadUp, 6); // 饱和到「球员姓名」
            self.push_n(BotAction::DpadDown, 2); // 球员姓名→位置→整体评价
            let up = obs.probes.swap.sort_arrow_up;
            if up == Some(false) {
                self.push(BotAction::PressY.with_wait(250)); // 降序 → 改升序
                self.log("排序箭头为下，按 Y 切为升序");
            } else if up.is_none() {
                self.log("排序箭头方向读不出，按升序继续");
            }
            self.push(BotAction::Confirm.with_wait(1500)); // 应用「整体评价」排序
            self.phase = Phase::SortApplied;
            return self.next_queued();
        }
        if screen == SwapScreen::Bench {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::DpadLeft);
                self.push(BotAction::Confirm.with_wait(1600)); // 排序弹窗没开，重试
                return self.next_queued();
            }
        }
        self.stall("排序弹窗未出现", screen)
    }

    fn phase_sort_applied(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Bench {
            self.stall = 0;
            self.sort_flips = 0; // 排序弹窗已关闭，下次重新识别方向
            self.push(BotAction::DpadLeft); // 列表 → 排序图标
            self.push(BotAction::DpadDown); // → 筛选图标
            self.push(BotAction::Confirm.with_wait(1000));
            self.phase = Phase::FilterWait;
            return self.next_queued();
        }
        if screen == SwapScreen::Sort {
            self.stall += 1;
            if self.stall <= 2 {
                // 又见排序弹窗（B 未生效或 A 又开了排序）：按 B 关闭，绝不再 A。
                self.push(BotAction::Back.with_wait(1100));
                return self.next_queued();
            }
        }
        self.stall("排序应用异常", screen)
    }

    fn phase_filter_wait(&mut self, obs: &Observation, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Filter {
            self.stall = 0;
            self.push_n(BotAction::DpadUp, 9); // 饱和到「俱乐部球队」
            if is_card_type_filter_set(obs) {
                // 已设置过（中断续跑/游戏本来就设置好）：归顶 ↓×9 直达
                // 「完成」应用，不进子页重复勾选；同样置本轮标志。
                self.log("卡片类型筛选已设置：直接完成应用");
                self.push_n(BotAction::DpadDown, 9);
                self.push(BotAction::Confirm.with_wait(1500));
                self.sort_filter_done = true;
                self.phase = Phase::BenchSwap;
                return self.next_queued();
            }
            self.push_n(BotAction::DpadDown, 4); // → 卡片类型
            self.push(BotAction::Confirm.with_wait(1300));
            self.phase = Phase::CardTypeWait;
            return self.next_queued();
        }
        self.stall("筛选页未打开", screen)
    }

    fn phase_card_type_wait(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen != SwapScreen::CardType {
            if screen == SwapScreen::Filter {
                self.stall += 1;
                if self.stall <= 2 {
                    self.push(BotAction::Confirm.with_wait(1100)); // A 未生效
                    return self.next_queued();
                }
            }
            return self.stall("卡片类型页未打开", screen);
        }
        self.stall = 0;
        // 固定勾选（进页光标在「普通」）：↓↓ 落「精选」，之后
        // 高光/ShowTime/传奇/史诗/BigTime 逐个 ↓+A 勾选，末尾多余的 ↓
        // 落「不可用的球员」（不勾）→ B 回筛选页。
        self.push_n(BotAction::DpadUp, 9);
        self.push_n(BotAction::DpadDown, 2);
        for _ in 0..6 {
            self.push(BotAction::Confirm);
            self.push(BotAction::DpadDown);
        }
        self.push(BotAction::Back.with_wait(2300));
        self.phase = Phase::FilterApply;
        self.next_queued()
    }

    fn phase_filter_apply(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Filter {
            self.stall = 0;
            // 卡牌子页 B 返回后光标在「卡片类型」：归顶后 ↓×9 直达「完成」
            //（到头多按无害）。
            self.push_n(BotAction::DpadUp, 9);
            self.push_n(BotAction::DpadDown, 9);
            self.push(BotAction::Confirm.with_wait(1100)); // 应用筛选
            self.sort_filter_done = true; // 本轮挂机不再重复排序/筛选
            self.phase = Phase::BenchSwap;
            return self.next_queued();
        }
        if screen == SwapScreen::CardType {
            self.push(BotAction::Back.with_wait(1000)); // B 未生效
            return self.next_queued();
        }
        self.stall("筛选应用异常", screen)
    }

    fn phase_bench_swap(&mut self, obs: &Observation, screen: SwapScreen) -> Option<BotAction> {
        if screen == SwapScreen::Bench {
            self.stall = 0;
            // 跳过头像压暗的卡（同名卡在首发/替补名单内，游戏禁止重复登场）。
            // 探针 -1 = 网格有效但一张亮卡都没探到（多为列表未渲染完的过场帧）：
            // 等一帧重探，重试 2 次仍全暗才按第一张兜底。
            let mut dark_skip = obs.probes.swap.first_bright_card;
            if dark_skip < 0 {
                self.dark_probe_tries += 1;
                if self.dark_probe_tries <= 2 {
                    return Some(BotAction::Wait(700));
                }
                self.log("暗卡探针连续全暗（帧未渲染？）：按第一张兜底");
                dark_skip = 0;
            }
            self.dark_probe_tries = 0;
            if dark_skip > 0 {
                self.log(format!(
                    "前 {dark_skip} 张后备卡头像压暗（同名卡在名单内）：→×{dark_skip} 跳到第 {} 张",
                    dark_skip + 1
                ));
                self.push_n(BotAction::DpadRight, dark_skip as usize);
            }
            self.log(format!(
                "换人尝试：从后备列表选第 {} 张亮卡，对应第 {} 位",
                dark_skip + 1,
                self.swap_pos + 1
            ));
            self.push(BotAction::Confirm.with_wait(1300)); // A 交换
            self.pending_swap_press = true;
            self.phase = Phase::SwapExit;
            self.verify_rounds = 0;
            self.exit_used_a = false;
            return self.next_queued();
        }
        self.stall("筛选后列表异常", screen)
    }

    fn phase_swap_exit(
        &mut self,
        obs: &Observation,
        screen: SwapScreen,
        home: bool,
    ) -> Option<BotAction> {
        self.verify_rounds += 1;
        if home {
            // 意外已退出到主页：Y 重进后盲走光标回换人位（Reopen 置 rewind_walk）。
            self.stall = 0;
            self.phase = Phase::Reopen;
            return Some(BotAction::Wait(500));
        }
        if screen == SwapScreen::Lineup {
            self.stall = 0;
            if has_dialog_confirm_words(obs) {
                // 确认窗盖在站位页上（兜底）：取消/关闭在下方时先上移再 A。
                if obs.contains_joined("取消") || obs.contains_joined("关闭") {
                    self.push(BotAction::DpadUp.with_wait(250));
                }
                self.log("退出确认弹窗：按 A 确认（巡检中）");
                self.push(BotAction::Confirm.with_wait(1300));
                self.exit_used_a = true;
                return self.next_queued();
            }
            // 换人后 B 回到的就是这个站位页（侧栏光标停在「后备球员」、
            // 右侧预览后备名单）：不退出比赛计划，→ 进阵（光标固定在
            // 第 3 位）→ Rewind 按阵型步走到 换人位+1 继续巡检。
            if self.verify_rounds < 2 {
                return Some(BotAction::Wait(1100)); // 换人动画收尾
            }
            // 末位（第 11 位）换人后没有下一位：不进阵走位，直接收尾。
            if self.swap_pos + 2 > 11 {
                self.log("已返回站位页：末位换人操作已结束，未核对结果");
                self.phase = Phase::Done;
                self.finished_patrol = true;
                self.verify_rounds = 0;
                return Some(BotAction::Wait(1000));
            }
            self.log(format!(
                "已返回站位页：→ 进阵（第 3 位）→ 走到第 {}/11 位继续巡检",
                self.swap_pos + 2
            ));
            self.push(BotAction::DpadRight.with_wait(1000));
            self.rewind_walk = false;
            self.phase = Phase::Rewind;
            self.verify_rounds = 0;
            return self.next_queued();
        }
        if screen == SwapScreen::Bench {
            self.stall = 0;
            if self.verify_rounds >= 2 {
                self.push(BotAction::Back.with_wait(1200)); // 卡格子页：B 返回站位页
            }
            return self.next_queued().or(Some(BotAction::Wait(1200)));
        }
        if screen == SwapScreen::None {
            if self.verify_rounds <= 3 {
                return Some(BotAction::Wait(1100)); // 换人过场/加载
            }
            self.stall = 0;
            if self.exit_used_a {
                self.push(BotAction::Back.with_wait(1300));
                self.exit_used_a = false;
            } else {
                self.push(BotAction::Confirm.with_wait(1300)); // 确认窗直接 A
                self.exit_used_a = true;
            }
            return self.next_queued();
        }
        self.stall("换人后返回异常", screen)
    }

    fn phase_reopen(&mut self, screen: SwapScreen, home: bool) -> Option<BotAction> {
        if home {
            self.stall = 0;
            self.push(BotAction::PressY.with_wait(1300)); // 重进比赛计划，光标回门将
            self.rewind_walk = true; // 从主页重进：光标在门将，Rewind 需盲走回换人位
            self.phase = Phase::Rewind;
            return self.next_queued();
        }
        if screen == SwapScreen::Lineup {
            self.stall += 1;
            if self.stall <= 2 {
                self.push(BotAction::Back.with_wait(1100)); // B 未生效
                return self.next_queued();
            }
        }
        self.stall("回主页异常", screen)
    }

    fn phase_rewind(&mut self, screen: SwapScreen) -> Option<BotAction> {
        if screen != SwapScreen::Lineup {
            return self.stall("重进比赛计划异常", screen);
        }
        self.stall = 0;
        // 目标 = 换人位 + 1（换入的新球员不再识别）。
        // 正常路径（换人后 B→→ 进阵）：光标固定落在第 3 位，按阵型步走到目标位；
        // 兜底路径（意外退回主页→Y 重进）：光标回门将，盲走 CursorMoves[0..换人位-1]，
        // Inspect 补最后一步到目标位。
        let target = self.swap_pos + 1; // 0 基：下一巡检位；11 = 已越过末位（10）
        let last_pos = CURSOR_MOVES.len(); // 10 = 末位（第 11 位）
        if self.rewind_walk {
            // 从门将盲走到刚换人的位置：最多 10 步。
            for m in CURSOR_MOVES.iter().take(self.swap_pos) {
                self.push(m.clone());
            }
            self.skip_inspect_move = false;
        } else {
            if target == 1 {
                self.push(BotAction::DpadRight); // 2→1（边界反走）
            } else {
                // 末位换人时 target=11 已越过阵型步表（CursorMoves 只有 10 条）：
                // 2026-10-27 实机 IndexOutOfRange 教训，越界即不再走位，
                // 由下面的相位判定直接收尾。
                let steps = target.min(CURSOR_MOVES.len()).saturating_sub(2);
                for m in CURSOR_MOVES.iter().skip(2).take(steps) {
                    self.push(m.clone());
                }
            }
            self.skip_inspect_move = true;
        }
        self.pos = target;
        // 目标位「越过末位」才算巡检完成；目标刚好是末位（10）仍要 Inspect 一次。
        self.phase = if self.pos > last_pos {
            Phase::Done
        } else {
            Phase::Inspect
        };
        if self.phase == Phase::Done {
            self.finished_patrol = true;
            self.log(format!(
                "首发巡检完成（换人后回绕）：满级 {} 名，换人尝试 {} 次（未核对名单）",
                self.maxed, self.swap_attempts
            ));
            self.push(BotAction::Back.with_wait(1200));
        } else {
            self.log(format!("已走到第 {}/11 位，继续巡检", self.pos + 1));
        }
        let wait_ms = if self.rewind_walk {
            700 + 110 * self.swap_pos as u64
        } else {
            600
        };
        self.push(BotAction::Wait(wait_ms));
        self.next_queued()
    }

    fn phase_done(
        &mut self,
        obs: &Observation,
        screen: SwapScreen,
        home: bool,
    ) -> Option<BotAction> {
        if home {
            self.log("满级巡检结束，交还正常流程");
            let completed = self.finished_patrol;
            self.reset();
            self.completed = completed;
            return None;
        }
        if screen == SwapScreen::Lineup || screen == SwapScreen::Bench {
            self.stall = 0;
            if has_dialog_confirm_words(obs) {
                // 巡检结束时阵容已变更，B 完成会弹确认窗：取消/关闭在下方时先上移再 A。
                if obs.contains_joined("取消") || obs.contains_joined("关闭") {
                    self.push(BotAction::DpadUp.with_wait(250));
                }
                self.log("退出确认弹窗：按 A 确认（收尾）");
                self.push(BotAction::Confirm.with_wait(1300));
                return self.next_queued();
            }
            self.push(BotAction::Back.with_wait(1100)); // 逐级 B 退出到主页
            return self.next_queued();
        }
        self.stall += 1;
        if self.stall > 6 {
            self.log("满级巡检收尾超时，放弃等待");
            self.reset();
            return None;
        }
        if screen == SwapScreen::None && self.stall <= 2 {
            return Some(BotAction::Wait(1300)); // 过场/确认窗未渲染出页面词
        }
        if screen == SwapScreen::None {
            // 确认窗（无页面词可判）：取消/关闭在下方时先上移再 A。
            if obs.contains_joined("取消") || obs.contains_joined("关闭") {
                self.push(BotAction::DpadUp.with_wait(250));
            }
            self.push(BotAction::Confirm.with_wait(1200));
            return self.next_queued();
        }
        self.push(BotAction::Back.with_wait(1100)); // 其他意外页面：B 退出
        self.next_queued()
    }
}

impl Default for SwapController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn w(text: &str, cx: f32, cy: f32) -> Word {
        Word {
            text: text.to_string(),
            x: cx - 0.05,
            y: cy - 0.015,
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

    /// 连续调 `step` 直到队列排空（`step` 返回 `Wait` 也算推进一拍）：
    /// 驱动控制器走完当前相位的一批按键，返回最后一次的动作。
    fn drain(c: &mut SwapController, o: &Observation) -> Option<BotAction> {
        let mut last = None;
        for _ in 0..64 {
            match c.step(o) {
                Some(a) => last = Some(a),
                None => break,
            }
            if c.queue.is_empty() {
                break;
            }
        }
        last
    }

    fn lineup_obs() -> Observation {
        obs(vec![w("替补球员", 0.1, 0.3), w("整体实力", 0.8, 0.2)])
    }

    fn detail_obs() -> Observation {
        obs(vec![
            w("球员动作", 0.5, 0.9),
            w("等级", 0.30, 0.35),
            w("26/26", 0.30, 0.40),
            w("能力点", 0.45, 0.35),
            w("12", 0.45, 0.40),
        ])
    }

    fn popup_maxed_obs() -> Observation {
        obs(vec![
            w("球员动作", 0.5, 0.3),
            w("等级训练完成", 0.5, 0.4),
            w("取消", 0.5, 0.8),
        ])
    }

    fn popup_not_maxed_obs() -> Observation {
        obs(vec![
            w("球员动作", 0.5, 0.3),
            w("等级训练", 0.5, 0.4),
            w("取消", 0.5, 0.8),
        ])
    }

    #[test]
    fn game_error_preempts_and_preserves_queued_phase_input() {
        let mut c = SwapController::new();
        c.start_on_plan();
        c.pos = 1;
        assert_eq!(c.step(&lineup_obs()), Some(BotAction::DpadUp));
        assert_eq!(c.phase, Phase::DetailRead);

        // 错误弹窗覆盖站位页，原来排好的 Y 不能先按。
        let mut words = lineup_obs().words;
        words.extend([w("功能目前无法使用", 0.47, 0.47), w("OK", 0.5, 0.65)]);
        let error = obs(words);
        for _ in 0..2 {
            assert_eq!(c.step(&error), Some(BotAction::Confirm.with_wait(1200)));
            assert_eq!(c.phase, Phase::DetailRead);
            assert_eq!(c.queue.len(), 1);
        }
        assert_eq!(
            c.step(&lineup_obs()),
            Some(BotAction::PressY.with_wait(1300))
        );
        assert!(c.queue.is_empty());
        assert_eq!(
            c.step(&detail_obs()),
            Some(BotAction::PressX.with_wait(1100))
        );
    }

    #[test]
    fn unmaxed_player_advances_to_next_position() {
        let mut c = SwapController::new();
        c.start_on_plan();
        assert!(c.is_active());
        // Inspect（站位页，门将位）：Y 进详情。
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::PressY.with_wait(1300)));
        // DetailRead：X 开球员动作。
        let a = c.step(&detail_obs());
        assert_eq!(a, Some(BotAction::PressX.with_wait(1100)));
        // ActionPopup：未满级 → B 关弹窗，下一位。
        let a = c.step(&popup_not_maxed_obs());
        assert_eq!(a, Some(BotAction::Back.with_wait(1100)));
        // InspectAdvance：回站位页 → pos=1，Inspect。
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Wait(500)));
        assert_eq!(c.pos, 1);
        assert_eq!(c.maxed_count(), 0);
        // 下一位 Inspect：光标移动 + Y。
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::DpadUp));
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::PressY.with_wait(1300)));
        let logs = c.take_pending_logs();
        assert!(logs.iter().any(|l| l.contains("第 1/11 位未满级")));
        assert!(logs.iter().any(|l| l.contains("巡检第 2/11 位")));
    }

    #[test]
    fn maxed_player_without_points_goes_straight_to_swap() {
        let mut c = SwapController::new();
        c.start_on_plan();
        let _ = c.step(&lineup_obs());
        let _ = c.step(&detail_obs()); // 详情页：无橙圈 → has_points=false
        let a = c.step(&popup_maxed_obs());
        assert_eq!(a, Some(BotAction::Back.with_wait(1100)));
        assert_eq!(c.maxed_count(), 1);
        assert_eq!(c.take_maxed_delta(), 1);
        assert_eq!(c.take_maxed_delta(), 0);
        // LineupSelect：站位页 A 选中。
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Confirm.with_wait(1300)));
        // SidebarNav：←×8 ↑×5 ↓×3 A。
        let first = c.step(&lineup_obs());
        assert_eq!(first, Some(BotAction::DpadLeft));
        let last = drain(&mut c, &lineup_obs());
        assert_eq!(last, Some(BotAction::Confirm.with_wait(1600)));
        let logs = c.take_pending_logs();
        assert!(logs.iter().any(|l| l.contains("能力点 0")));
        assert!(logs.iter().any(|l| l.contains("直接换人")));
    }

    #[test]
    fn maxed_player_with_points_allocates_first() {
        let mut c = SwapController::new();
        c.start_on_plan();
        let _ = c.step(&lineup_obs());
        // 详情页带橙圈徽标 → 有剩余能力点。
        let mut detail = detail_obs();
        detail.probes.swap.has_ability_point_badge = true;
        let _ = c.step(&detail);
        let a = c.step(&popup_maxed_obs());
        assert_eq!(a, Some(BotAction::DpadDown));
        let a = c.step(&popup_maxed_obs());
        assert_eq!(a, Some(BotAction::Confirm.with_wait(1400)));
        // AllocWait：分配页 Y 推荐分配。
        let alloc = obs(vec![w("推荐分配", 0.5, 0.9)]);
        let a = c.step(&alloc);
        assert_eq!(a, Some(BotAction::PressY.with_wait(1300)));
        // AllocDone：B 关分配页。
        let a = c.step(&alloc);
        assert_eq!(a, Some(BotAction::Back.with_wait(1100)));
        // DetailVerify：B 退详情 → 站位页选中。
        let a = c.step(&detail_obs());
        assert_eq!(a, Some(BotAction::Back.with_wait(1100)));
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Confirm.with_wait(1300)));
    }

    #[test]
    fn bench_swap_skips_dark_cards_and_exits_to_next() {
        let mut c = SwapController::new();
        c.start_on_plan();
        // 快进到 BenchSwap：门将满级无能力点 → 选人 → 侧栏 → 后备页。
        let _ = c.step(&lineup_obs());
        let _ = c.step(&detail_obs());
        let _ = c.step(&popup_maxed_obs());
        let _ = c.step(&lineup_obs()); // LineupSelect A
        let _ = drain(&mut c, &lineup_obs()); // SidebarNav 全批
        let bench = obs(vec![w("后备球员", 0.5, 0.1), w("剩余球员数", 0.2, 0.9)]);
        let a = c.step(&bench); // BenchWait：← A 开排序
        assert_eq!(a, Some(BotAction::DpadLeft));
        let _ = c.step(&bench);
        // SortWait：排序弹窗（整体评价未勾）：↑×6 ↓×2 + A。
        let sort = obs(vec![w("整体评价", 0.3, 0.3), w("取消", 0.5, 0.8)]);
        let first = c.step(&sort);
        assert_eq!(first, Some(BotAction::DpadUp));
        let last = drain(&mut c, &sort);
        assert_eq!(last, Some(BotAction::Confirm.with_wait(1500)));
        // SortApplied：回列表 ← ↓ A 开筛选。
        let a = c.step(&bench);
        assert_eq!(a, Some(BotAction::DpadLeft));
        let _ = c.step(&bench);
        let _ = c.step(&bench);
        // FilterWait：筛选页 ↑×9 后 ↓×4 A 进卡片类型。
        let filter = obs(vec![w("俱乐部球队", 0.3, 0.2)]);
        let first = c.step(&filter);
        assert_eq!(first, Some(BotAction::DpadUp));
        let last = drain(&mut c, &filter);
        assert_eq!(last, Some(BotAction::Confirm.with_wait(1300)));
        // CardTypeWait：↑×9 ↓×2 + 6×(A ↓) + B。
        let cardtype = obs(vec![w("不可用的球员", 0.5, 0.8)]);
        let first = c.step(&cardtype);
        assert_eq!(first, Some(BotAction::DpadUp));
        let last = drain(&mut c, &cardtype);
        assert_eq!(last, Some(BotAction::Back.with_wait(2300)));
        // FilterApply：↑×9 ↓×9 A 应用筛选。
        let first = c.step(&filter);
        assert_eq!(first, Some(BotAction::DpadUp));
        let last = drain(&mut c, &filter);
        assert_eq!(last, Some(BotAction::Confirm.with_wait(1100)));
        // BenchSwap：第一张亮卡（first_bright_card=0）→ A 换入。
        let a = c.step(&bench);
        assert_eq!(a, Some(BotAction::Confirm.with_wait(1300)));
        assert_eq!(c.swap_attempt_count(), 1);
        // SwapExit：动画收尾两拍后 → 进阵 → Rewind 到第 2 位。
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Wait(1100)));
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::DpadRight.with_wait(1000)));
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::DpadRight)); // Rewind：target=1 边界反走
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Wait(600)));
        assert_eq!(c.pos, 1);
    }

    #[test]
    fn stall_three_observations_then_escape_then_abort() {
        let mut c = SwapController::new();
        c.start_on_plan();
        // 站位页一直异常（空帧）：3 轮观察 → B 逃生 ×3 → 放弃。
        let empty = obs(vec![]);
        let mut actions = Vec::new();
        for _ in 0..40 {
            match c.step(&empty) {
                Some(a) => actions.push(a),
                None => break,
            }
            if !c.is_active() {
                break;
            }
        }
        assert!(actions.contains(&BotAction::Back.with_wait(1100)));
        assert!(actions.contains(&BotAction::Back.with_wait(2000)));
        assert!(!c.is_active());
        let logs = c.take_pending_logs();
        assert!(logs.iter().any(|l| l.contains("巡检放弃")));
    }

    #[test]
    fn choosing_reserve_position_does_not_record_a_swap_before_the_confirm_action() {
        let mut c = SwapController::new();
        c.phase = Phase::BenchSwap;
        let mut bench = obs(vec![w("后备球员", 0.5, 0.1), w("剩余球员数", 0.2, 0.9)]);
        bench.probes.swap.first_bright_card = 1;
        assert_eq!(c.step(&bench), Some(BotAction::DpadRight));
        assert_eq!(c.swap_attempt_count(), 0);
        assert_eq!(c.step(&bench), Some(BotAction::Confirm.with_wait(1300)));
        assert_eq!(c.swap_attempt_count(), 1);
        assert!(!c.completed());
    }

    #[test]
    fn done_error_popup_is_bounded_and_not_a_success() {
        let mut c = SwapController::new();
        c.start_on_plan();
        c.phase = Phase::Done;
        c.finished_patrol = true;
        let error = obs(vec![w("错误", 0.4, 0.3), w("功能目前无法使用", 0.4, 0.4), w("OK", 0.4, 0.6)]);
        assert!(is_game_error_dialog(&error));
        for _ in 0..MAX_DONE_ROUNDS { assert!(c.step(&error).is_some()); }
        assert_eq!(c.step(&error), None);
        assert!(!c.completed());
    }

    #[test]
    fn done_phase_returns_home_and_resets() {
        let mut c = SwapController::new();
        c.start_on_plan();
        // 11 人全部走完：直接把控制器推到 Done（pos=10 时 InspectAdvance
        // 见站位页即收尾），再回主页。
        c.pos = 10;
        c.phase = Phase::InspectAdvance;
        let a = c.step(&lineup_obs());
        assert_eq!(a, Some(BotAction::Back.with_wait(1200)));
        let home = obs(vec![w("前往比赛", 0.5, 0.9)]);
        let a = c.step(&home);
        assert_eq!(a, None);
        assert!(c.completed());
        assert!(!c.is_active());
    }
}
