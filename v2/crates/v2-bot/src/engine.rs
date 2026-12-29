//! 引擎：移植 C# `BotEngine`（`Core/Bot/BotEngine.cs`，基线 main v1.2.3）的主循环与派发。
//!
//! 架构锁（C# `ARCH-ENGINE-KNOWLEDGE` 同款）：引擎不认识具体场景类型，
//! 场景只靠 [`BotEngine::register`] 注册进来（[`Scenario`] trait）；
//! 场景复位走 [`Scenario::reset`]，不直接 `new` 具体场景。
//!
//! # 派发顺序（`tick`，纯决策，不碰手柄）
//!
//! 1. 暂停/停止门控（热键 [`HotkeyState`]，Ctrl+T 语义）；
//! 2. 黑帧门控：`mostly_black` 的帧不决策（C#「黑帧下不识别不按键」）；
//! 3. 掉线重连弹窗优先（[`ReconnectWatch`] 文字证据一票通过，版式证据
//!    需连成两轮——无像素帧时版式路径不启用）；
//! 4. 弹窗优先（[`PopupBrain`]，但 KeyMatchDialog / MatchPause /
//!    PurchaseDialog 三类专属页除外——它们由场景/MatchBrain 的专属处理接管，
//!    PopupBrain 的单枚 OK 直接 Confirm 会抢掉 MatchBrain 的 Up+Confirm）；
//! 5. 当前场景（[`Scenario::step`]）：有动作就直接返回；
//! 6. [`MatchBrain`]：有动作就直接返回（暂停菜单回 Back 时引擎记到场景上，
//!    封锁本场跳过）；
//! 7. 比赛内无事 → [`BotAction::IdleTap`]，其它 → [`BotAction::Nothing`]。
//!
//! 场次记账只在引擎里做（[`BotEngine::note_match_done`] /
//! [`BotEngine::note_match_skipped`]，计数器只归引擎所有）；场景里不记。
//! 比赛会话跟踪（开赛/终场/超时判定）也在引擎里：`tick` 每轮先按
//! [`MatchBrain::classify`] 观察一轮（C# `MatchSessionTracker` 最小移植），
//! 与派发无关——FullTime/回菜单一到就记账并调当前场景的 `on_match_ended`。
//!
//! # 执行（`execute`）
//!
//! 把 [`BotAction`] 翻译成 [`PadState`] 发布到 `PadSharedV1`：
//! Confirm→A、Back→B、方向键/X/Y/Start 对应位；
//! `IdleTap` 按挂机节奏节流按 A（未到随机间隔只发中性状态）；
//! Wait/Nothing 只发一次中性状态防残留半按。
//! 按压时长用 `AppConfig.timing` 的 `tap_hold_ms` / `tap_gap_ms`，
//! IdleTap 间隔用 `idle_tap_min_ms` ~ `idle_tap_max_ms`（每次按完重抽）。
//! 长等待（`Wait` / 按住 / 间隔）切成 ≤50ms 的小片，每片检查外部停机信号
//! [`BotEngine::set_stop_flag`]，置位即中断并先发中性状态。
//!
//! # 运行外壳（`run_step` / `observe`）
//!
//! 薄壳：捕获一帧 → OCR 节流 + 换帧时独立刷新 YOLO →
//! [`BotEngine::tick`] → [`BotEngine::execute`]。比赛平稳时可跳过感知，
//! 但过场、弹窗和待执行输入走当前帧复核。
//! Linux 上 [`open_capturer`] 直接报 `Unsupported`，这里把它翻成明确的
//! [`EngineError::CaptureUnavailable`]，不 panic、不假装工作。
//! 真机才有的东西（DXGI/WGC 捕获、DML、共享内存跨进程、ViGEmBus 真连接、
//! 热键钩子 `GlobalHotkey::register`）本层只留接口与错误，不冒充已验证。

use std::error::Error as StdError;
use std::fmt;
use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::cell::Cell;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use v2_core::{AppConfig, DailyStatsStore, DailyStatsWriter};
use v2_input::pad::buttons;
use v2_input::{HotkeyState, MainPressOutcome, PadSink, PadState};
use v2_vision::{
    open_capturer, open_capturer_with_data_dir, resolve_ep, Capturer, Ep, Frame, Vision,
    VisionOptions, YOLO_DEFAULT_IOU_THRESH, YOLO_DEFAULT_SCORE_THRESH,
};

use crate::human_pacer::HumanPacer;
use crate::match_brain::{MatchBrain, PageClassifierContext, PageKind};
use crate::own_window_guard::looks_like_own_gui;
use crate::pad_rebuild::{PadRebuildAction, PadRebuildTracker};
use crate::popup_brain::{PopupBrain, ReconnectVerdict, ReconnectWatch, MULTI_BUTTON_WAIT_MS, ORDINARY_CONFIRM_WAIT_MS, VERIFIED_POPUP_RECHECK_MS};
use crate::probes::{compute_screen_probes, inspect_hub_focus, probe_match_wake, MatchWakeCue};
use crate::scheduler::SessionScheduler;
use crate::step_metrics::{ActionTiming, FrameTiming, MeasuredPad, StepMetrics};
use crate::title_grace::TitleGrace;
use crate::{BotAction, Detect, Observation, Scenario, Word};

/// Lock-free snapshot for a host stop command; reading it never waits for
/// the engine mutex or for a native capture/model call to return.
#[derive(Clone, Default)]
pub struct EnginePhaseProbe(Arc<AtomicU8>);

#[derive(Clone, Copy)]
#[repr(u8)]
enum EnginePhase { Idle, Capture, Inference, Decision, Input }

impl EnginePhaseProbe {
    fn mark(&self, phase: EnginePhase) {
        self.0.store(phase as u8, Ordering::Release);
    }

    #[must_use]
    pub fn label(&self) -> Option<&'static str> {
        match self.0.load(Ordering::Acquire) {
            x if x == EnginePhase::Capture as u8 => Some("抓图"),
            x if x == EnginePhase::Inference as u8 => Some("OCR / YOLO 识别"),
            x if x == EnginePhase::Decision as u8 => Some("界面判断或局部 OCR 复读"),
            x if x == EnginePhase::Input as u8 => Some("手柄动作"),
            _ => None,
        }
    }
}

struct ClearPhase(EnginePhaseProbe);
impl Drop for ClearPhase {
    fn drop(&mut self) { self.0.mark(EnginePhase::Idle); }
}

/// One actual full-frame call, including failures that return before a decision.
/// Cached frames and CPU-only line reviews do not count as new GPU samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InferenceSample {
    pub elapsed: Duration,
    pub failed: bool,
}

/// 引擎错误：调用方按种类处理，绝不 panic。
#[derive(Debug)]
pub enum EngineError {
    /// 屏幕捕获不可用（Linux 上 DXGI/WGC 不存在；见 [`BotEngine::open_capturer`]）。
    CaptureUnavailable(String),
    /// 视觉模型装配失败（模型目录缺文件等）。
    VisionMissing(String),
    /// 推理失败（OCR/YOLO 本轮不可用且无可复用的上次结果）。
    Inference(String),
    /// 捕获 I/O 错误。
    Io(io::Error),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CaptureUnavailable(msg) => write!(f, "捕获不可用：{msg}"),
            Self::VisionMissing(msg) => write!(f, "视觉模型未装配：{msg}"),
            Self::Inference(msg) => write!(f, "推理失败：{msg}"),
            Self::Io(e) => write!(f, "捕获 I/O 错误：{e}"),
        }
    }
}

impl StdError for EngineError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for EngineError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Keep native capture and inference outside any held gamepad input.
fn capture_with_released_input(
    capturer: &mut dyn Capturer,
    pad: &mut dyn PadSink,
) -> io::Result<Option<(Frame, bool)>> {
    pad.publish(&PadState::neutral());
    pad.heartbeat(pad_tick_ms());
    capturer.next_frame_with_quality(CAPTURE_TIMEOUT_MS)
}

/// Return borrowed capture storage even on early exits and inference errors.
/// A frame whose ownership moved to an asynchronous sample cannot be reused.
struct RecyclableCapture<'a> {
    source: &'a mut dyn Capturer,
    frame: Option<Frame>,
}

impl Drop for RecyclableCapture<'_> {
    fn drop(&mut self) {
        if let Some(frame) = self.frame.take() {
            self.source.recycle(frame.bgra);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 手柄共享内存心跳时钟：Windows 上与代理 DLL 的 `GetTickCount64()` 同源，
/// 避免写入 Unix 纪元毫秒被代理判为未来时间戳而拒收。
pub(super) fn pad_tick_ms() -> u64 {
    #[cfg(windows)]
    {
        v2_input::shm::tick_ms()
    }
    #[cfg(not(windows))]
    {
        now_ms()
    }
}

/// 黑帧等待：单帧黑是过场闪黑，连续 3 帧才判定捕获真的看不见画面
/// （C# `BotEngine` 黑帧分支：前两帧静默跳过，连续 3 帧告警；这里用
/// `Wait` 表达同一节奏，告警日志归调用方）。
const BLACK_STREAK_SUSTAINED: u32 = 3;

/// 进度保护停机的触发条件，不是手柄、游戏或捕获链路的根因诊断。
pub const INPUT_DEAD_NOTE: &str = "进度保护已停止挂机：持续未确认页面推进。原因未确认。";

mod faults;
mod match_session;
mod decision;
mod detection;
mod side_channels;
mod telemetry;
mod execution;
pub(crate) mod menu_labels;
mod observation;
mod visual_policy;
mod frame_review;
mod frame_costs;
mod frame_health;
mod lifecycle;
mod progress;
mod wait_watch;
mod loop_watch;
mod recovery;
mod input_review;
mod confirm_gate;
mod dialog_review;
mod queue_return;
mod field_review;
mod outage_watch;
mod static_menu;
pub mod fault_diag;
pub(crate) mod popup_safety;
#[cfg(test)]
use progress::stall_observation;

/// 引擎主循环的节拍：捕获取帧超时（毫秒）。心跳 200ms 的节拍锚点。
const CAPTURE_TIMEOUT_MS: u32 = 200;

/// 掉线重连只有版式证据时的观察等待（C# 主循环 `1200ms`）。
const RECONNECT_PENDING_WAIT_MS: u64 = 1200;

const MATCH_POPUP_FAST_RECHECKS: u8 = 2;
const CUTSCENE_CONFIRM_WAIT_MS: u64 = 600;
const CUTSCENE_RECHECK_MS: u64 = 100;

/// 主循环一轮的默认延时（C# 主循环场景返回后的 `300ms` 档）。
pub const DEFAULT_TICK_DELAY_MS: u64 = 300;

/// 关场后重开冷却 90s（C# `MatchSessionTracker.RestartCooldown`：
/// 结算链里的比赛帧一两秒就“又开一场”，一场被反复计数）。
const MATCH_RESTART_COOLDOWN: Duration = Duration::from_secs(90);
/// 「须见菜单」门的最长等待 5 分钟（C# `MenuGateMaxWait`：结算链一般 1~3 分钟）。
const MATCH_MENU_GATE_MAX_WAIT: Duration = Duration::from_secs(300);
const MATCH_STOP_SETTLEMENT_MAX_WAIT: Duration = Duration::from_secs(90);
/// 「回到菜单」关场的最小本场时长 60s（C# `MenuCloseMinDuration`：
/// 真比赛不可能 60 秒打完，进球庆祝 CG 骗出的菜单判定一律拦下）。
const MATCH_MENU_CLOSE_MIN_DURATION: Duration = Duration::from_secs(60);
/// 连续 5 分钟无比赛特征即超时收尾（C# `MatchSessionTracker`：不计场次）。
const MATCH_NO_FEATURE_TIMEOUT: Duration = Duration::from_secs(300);
/// OCR 失败时复用上次词块的上限（P1-9）：连续失败 ≤3 次沿用旧词块继续
/// 决策，第 4 次起返回推理错误，让 G32 的连续错误计数/退避/failure-dump
/// 接管。3 次 ≈ 2.7s（`ocr_interval_ms` 900ms 档），旧画面不会无限续命。
/// 连续 3 次复用上限。
const OCR_STALE_MAX_REUSE: u32 = 3;
/// 比赛平稳期判定：连续至少多少拍处于 InMatch + 球场绿才进入降频模式。
const STEADY_IN_MATCH_MIN_STREAK: u32 = 4;
/// 比赛平稳期 OCR 节流间隔（ms，4 秒；遇到异常画面瞬时唤醒）。
const STEADY_IN_MATCH_OCR_INTERVAL_MS: u128 = 4_000;
/// Bound repeat OCR attempts on animated popup frames while bypassing the
/// normal ~900 ms sampling interval for the first visible transition.
const POPUP_REREAD_MIN_MS: u128 = 180;
/// Bound the immediate path if visually different overlays alternate rapidly.
const MATCH_WAKE_EDGE_FLOOR: Duration = Duration::from_millis(80);

/// 比赛会话超时收尾的原因（P2-8）：5 分钟无比赛特征时，两种成因的
/// 事后定位完全不同，必须分开记。判据是本场“见过比赛画面的跨度”
/// （`match_started_at` → `match_last_in_match_at`）：真比赛不可能
/// 短于 60s（与 `MATCH_MENU_CLOSE_MIN_DURATION` 同口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchTimeoutCause {
    /// 开赛后整个窗口再没见过比赛画面（特征跨度 < 60s）：疑似单帧误判
    /// 开场，或卡在某页不动。
    Stuck,
    /// 曾持续见到比赛画面，之后 5 分钟全无：检测丢了（断线/切屏/分类失效）。
    DetectionLost,
}

impl MatchTimeoutCause {
    /// 日志/诊断用的一句话原因。
    #[must_use]
    pub const fn describe(&self) -> &'static str {
        match self {
            Self::Stuck => "疑似未开赛/卡住",
            Self::DetectionLost => "检测丢失",
        }
    }
}

/// `poll_side_channels` 的结果：宿主按它记日志/更新状态。
/// 引擎本身只做状态变迁（停机/切场景/重启回调），日志归宿主，
/// 这样引擎保持纯决策、可离线单测。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SideChannelOutcome {
    /// 当前场景请求停机（引擎已置 `stopped = true`）。
    pub stop_requested: bool,
    /// 接力成功切换到的场景 id。
    pub handoff_switched: Option<String>,
    /// 队列任务在会话内无缝完成并移交下一项时，刚完成的场景 id（与 `handoff_switched` 成对出现）。
    pub queue_task_completed: Option<String>,
    /// 接力目标不在注册表里（引擎未切换，宿主记错误）。
    pub handoff_unknown: Option<String>,
    /// 当前场景请求重启游戏（引擎已消费该请求；真重启是 Windows 进程操作，
    /// v2 尚未接入，**不发** `on_restarted(false)` 假失败回调——假失败会烧掉
    /// OnlyKeyMatches 的熔断额度。宿主据此记 `last_error` / 接线真重启）。
    pub restart_requested: bool,
    /// 场景子流程攒下的日志行（G15② 巡逻逐人日志等，宿主按 `info` 记环）。
    pub logs: Vec<String>,
    pub navigation: Vec<NavigationEvent>,
}

/// Evidence from the decision frame and the next usable observation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NavigationEvent {
    pub frame: u64,
    pub captured_at_ms: u64,
    pub scenario: String,
    pub from: &'static str,
    pub expected: &'static str,
    pub action: String,
    /// Monotonic interval to the final non-neutral submission, not game acknowledgement.
    pub dequeue_to_pad_ms: Option<u64>,
    pub focus_before: Option<usize>,
    /// First unchanged item-list observation while a scroll may still be animating.
    pub unchanged_at_ms: Option<u64>,
    pub observed_frame: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub observed: Option<&'static str>,
    pub focus_after: Option<usize>,
    pub ocr_words: usize,
    pub fresh_ocr: bool,
    pub ignored_frames: u32,
    pub evidence_before: FrameEvidence,
    pub evidence_after: Option<FrameEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum EvidenceOrigin {
    CurrentFrame,
    IdenticalFrame,
    StaleOrUnavailable,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct FrameEvidence {
    ocr: EvidenceOrigin,
    yolo: EvidenceOrigin,
    visual_focus: bool,
}

impl FrameEvidence {
    fn from_observation(
        obs: &Observation, fresh_ocr: bool, fresh_yolo: bool, yolo_enabled: bool,
    ) -> Self {
        let origin = |fresh| {
            if obs.mostly_black {
                EvidenceOrigin::StaleOrUnavailable
            } else if fresh {
                EvidenceOrigin::CurrentFrame
            } else if obs.evidence_stale {
                EvidenceOrigin::StaleOrUnavailable
            } else {
                EvidenceOrigin::IdenticalFrame
            }
        };
        Self {
            ocr: origin(fresh_ocr),
            // OCR-only recovery may still be actionable after a soft YOLO timeout.
            // Its absent boxes are not a cache hit on an identical frame.
            yolo: if !yolo_enabled {
                EvidenceOrigin::Disabled
            } else if obs.yolo_timed_out {
                EvidenceOrigin::StaleOrUnavailable
            } else {
                origin(fresh_yolo)
            },
            visual_focus: obs.focused_hub_slot.is_some(),
        }
    }
}

// Diagnostic focus only. Never use a direction-only row to authorize a purchase.
fn navigation_focus(page: PageKind, obs: &Observation) -> Option<usize> {
    if page == PageKind::PointsPage {
        return obs.probes.league_points_focus.map(|f| match f {
            crate::probes::LeaguePointsFocus::Loan => 0,
            crate::probes::LeaguePointsFocus::Items => 1,
        });
    }
    if page == PageKind::ItemList {
        return obs.probes.league_item_focus.map(|item| item.row)
            .or(obs.probes.league_item_directional_row)
            .and_then(|row| usize::try_from(row).ok());
    }
    obs.focused_hub_slot
}

fn transition_expectation(page: PageKind, action: &BotAction) -> Option<&'static str> {
    match (page, action.inner()) {
        (PageKind::MainMenu, BotAction::Confirm) => Some("比赛页"),
        (PageKind::MatchHub, BotAction::Confirm) => Some("模块入口"),
        (PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage
            | PageKind::PointsPage | PageKind::ItemList | PageKind::DifficultyPage,
            BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
            => Some("目标焦点"),
        (PageKind::HasConfirm | PageKind::FullTime | PageKind::MatchStartPage
            | PageKind::MatchPause | PageKind::KeyMatchDialog | PageKind::DifficultyPage,
            BotAction::Confirm) => Some("确认后的页面"),
        (page, BotAction::Back) if page != PageKind::InMatch => Some("上一级页面"),
        _ => None,
    }
}
/// Owns one engine-side navigation window. Scenarios still own success/retry predicates.
#[derive(Default)]
struct PageTransition {
    focus_review: Option<input_review::FocusReview>,
    difficulty_review: Option<input_review::DifficultyReview>,
    menu_settle: Option<input_review::MenuSettleReview>,
    cadence: input_review::MenuCadence,
    observation: Option<NavigationEvent>,
    trace: Option<ActionTiming>,
    capture_not_before: Option<Instant>,
}

impl PageTransition {
    fn settle_after(&mut self, released: Instant) {
        self.capture_not_before = Some(released + PAGE_CAPTURE_SETTLE);
    }

    fn prepare_capture(
        &mut self, capture: &mut dyn Capturer, wait_interrupted: impl FnOnce(u64) -> bool,
    ) -> bool {
        let Some(ready) = self.capture_not_before.take() else { return true };
        let left = ready.saturating_duration_since(Instant::now());
        if !left.is_zero() && wait_interrupted(left.as_millis() as u64 + 1) {
            self.capture_not_before = Some(ready);
            return false;
        }
        capture.discard_frames_before(ready);
        true
    }
}

const PAGE_CAPTURE_SETTLE: Duration = Duration::from_secs(1);

fn wait_for_page_capture(page: PageKind, action: &BotAction, scenario_transition: bool) -> bool {
    match action.inner() {
        BotAction::Confirm => scenario_transition || matches!(
            page, PageKind::MainMenu | PageKind::MatchHub | PageKind::MatchStartPage
                | PageKind::FullTime | PageKind::DifficultyPage
        ),
        BotAction::Back => matches!(
            page, PageKind::MatchHub | PageKind::LeaguePage | PageKind::ItemList
                | PageKind::PointsPage | PageKind::DifficultyPage | PageKind::LeagueSquadPage
                | PageKind::LeagueInfoPage
        ),
        _ => false,
    }
}

/// 一场已结束的对局记录（G-match_id：可信关场时排出，宿主归档 +
/// 最近对局；超时关场不产生记录）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedMatch {
    /// 对局 id（`M{YYYYMMDD}-{HHMMSS}-{seq:03}`，开赛时生成）。
    pub match_id: String,
    /// 关场时的活跃场景 id（无场景为空串）。
    pub scenario: String,
    /// 开赛时刻（墙钟）。
    pub started_at: SystemTime,
    /// 关场时刻（墙钟）。
    pub ended_at: SystemTime,
    /// 对局时长（秒，单调时钟算）。
    pub duration_secs: u64,
    /// 是否关键场（关场前见过关键比赛信号）。
    pub key_match: bool,
}

/// 对局 id 生成（纯函数，可单测）：`M{YYYYMMDD}-{HHMMSS}-{seq:03}`，
/// `seq` 为本进程第几场（单调递增，不随 `reset_session` 回绕，
/// 防同秒重开撞 id）。
#[must_use]
pub fn format_match_id(now: SystemTime, seq: u32) -> String {
    let dt: chrono::DateTime<chrono::Local> = now.into();
    format!("M{}-{:03}", dt.format("%Y%m%d-%H%M%S"), seq)
}

/// `apply_hot_config` 的结果：`applied` = 已热更新的段；`needs_restart` =
/// 改了但要下次重启才生效的段（手柄后端 / 捕获后端 / OCR 引擎 / 热键 /
/// DryRun 变更）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HotApplyReport {
    /// 已热更新的配置段。
    pub applied: Vec<String>,
    /// 需要重启才生效的配置段。
    pub needs_restart: Vec<String>,
}

/// PerfTrace 行的宿主接收端（任务 7）：宿主接线后，分段耗时经宿主日志通道
/// 进内存环 + 文件日志。`Box<dyn FnMut>` 直接放字段会触发
/// `clippy::type_complexity`，故抽成别名。
type PerfTraceSink = Box<dyn FnMut(&str) + Send>;

/// An owned capture and the fresh inference computed on that exact capture.
pub struct TrainingFrame {
    frame: Frame,
    observation: Observation,
    page: PageKind,
}

impl TrainingFrame {
    pub fn page(&self) -> PageKind {
        self.page
    }

    pub fn into_parts(self) -> (Frame, Observation, PageKind) {
        (self.frame, self.observation, self.page)
    }

    fn from_fresh(
        frame: &mut Option<Frame>,
        observation: Observation,
        classify: impl FnOnce(&Observation) -> PageKind,
        fresh_ocr: bool,
        fresh_yolo: bool,
    ) -> Option<Self> {
        if !fresh_ocr || !fresh_yolo || observation.evidence_stale || observation.mostly_black {
            return None;
        }
        let frame = frame.take()?;
        let page = classify(&observation);
        Some(Self { frame, observation, page })
    }
}

struct ObservedFrame {
    observation: Observation,
    fresh_ocr: bool,
    fresh_yolo: bool,
}

/// Local to one immutable, fully processed observation. Reading a crop or a
/// new frame cannot reuse this value because it borrows the original evidence.
struct FramePage<'a> {
    obs: &'a Observation,
    scenario: crate::scenario::ScenarioFrame<'a>,
    known: Cell<Option<(PageClassifierContext, PageKind)>>,
    vetoed_weak_in_match: Cell<bool>,
    weekly_pause_without_skip: bool,
    ladder_rating_receipt: bool,
    #[cfg(test)]
    bypass: bool,
}

impl<'a> FramePage<'a> {
    fn new(obs: &'a Observation) -> Self {
        Self {
            obs,
            scenario: crate::scenario::ScenarioFrame::new(obs),
            known: Cell::new(None),
            vetoed_weak_in_match: Cell::new(false),
            weekly_pause_without_skip: false,
            ladder_rating_receipt: false,
            #[cfg(test)]
            bypass: false,
        }
    }

    fn for_scenario(obs: &'a Observation, scenario: Option<&str>) -> Self {
        Self {
            weekly_pause_without_skip: scenario == Some("intlweekly")
                && crate::scenarios::weekly::is_pause_without_skip(obs),
            ladder_rating_receipt: scenario == Some("intlladder")
                && PopupBrain::verified_ladder_rating_layout(obs),
            ..Self::new(obs)
        }
    }

    fn with_scenario_override(&self, page: PageKind) -> PageKind {
        if self.ladder_rating_receipt {
            return PageKind::HasConfirm;
        }
        if self.weekly_pause_without_skip
            && matches!(page, PageKind::HasConfirm | PageKind::Unknown | PageKind::InMatch)
        {
            PageKind::MatchPause
        } else {
            page
        }
    }

    fn veto_weak_in_match(&self) {
        self.vetoed_weak_in_match.set(true);
        if let Some((ctx, PageKind::InMatch)) = self.known.get() {
            self.known.set(Some((ctx, PageKind::Unknown)));
        }
    }

    fn get(&self, brain: &MatchBrain) -> PageKind {
        #[cfg(test)]
        if self.bypass {
            let page = self.with_scenario_override(brain.classify_without_same_frame_reuse(self.obs, &self.obs.probes));
            return if self.vetoed_weak_in_match.get() && page == PageKind::InMatch {
                PageKind::Unknown
            } else {
                page
            };
        }
        let context = brain.page_classifier_context();
        if let Some((known_context, page)) = self.known.get() {
            if known_context == context {
                return if self.vetoed_weak_in_match.get() && page == PageKind::InMatch {
                    PageKind::Unknown
                } else {
                    page
                };
            }
        }
        let raw_page = self.with_scenario_override(brain.classify_with_probes(self.obs, &self.obs.probes));
        let page = if self.vetoed_weak_in_match.get() && raw_page == PageKind::InMatch {
            PageKind::Unknown
        } else {
            raw_page
        };
        // The two time-based contexts can expire during a classification.
        // Do not retain a result evaluated across that boundary.
        self.known.set((context == brain.page_classifier_context()).then_some((context, page)));
        page
    }
}

/// This policy controls only timing after an already authorized A. It does not
/// select buttons, bypass focus checks, or change ordinary-dialog decisions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ConfirmPacing {
    #[default]
    Ordinary,
    VerifiedReplay,
    Cutscene,
}

impl ConfirmPacing {
    fn deferred(self, action: &BotAction) -> bool {
        let planned = match self {
            Self::Ordinary => return false, // Keep the caller's full fixed delay.
            Self::VerifiedReplay => VERIFIED_POPUP_RECHECK_MS,
            Self::Cutscene => CUTSCENE_CONFIRM_WAIT_MS,
        };
        action.is_confirm() && action.wait_ms() == planned
    }

    fn begin(self, pressed: Instant, input_ready: Instant) -> Option<ConfirmWatch> {
        let expires = match self {
            Self::Ordinary => return None,
            Self::VerifiedReplay => pressed + Duration::from_millis(ORDINARY_CONFIRM_WAIT_MS),
            // Preserve the original fallback: key hold, configured gap, then 600 ms.
            Self::Cutscene => input_ready + Duration::from_millis(CUTSCENE_CONFIRM_WAIT_MS),
        };
        Some(ConfirmWatch { policy: self, expires })
    }

    fn recheck_ms(self) -> u64 {
        match self {
            Self::Ordinary => ORDINARY_CONFIRM_WAIT_MS,
            Self::VerifiedReplay => VERIFIED_POPUP_RECHECK_MS,
            Self::Cutscene => CUTSCENE_RECHECK_MS,
        }
    }
}

#[derive(Clone, Copy)]
struct ConfirmWatch {
    policy: ConfirmPacing,
    expires: Instant,
}

pub struct BotEngine {
    cfg: AppConfig,
    collection_guard: bool,
    collection_needs_main_menu: bool,
    popup: PopupBrain,
    dialog_review: dialog_review::DialogReview,
    replay_popup_fast_waits: u8,
    confirm_pacing: ConfirmPacing,
    confirm_watch: Option<ConfirmWatch>,
    // A physical minimum, independent of scenario switches or observation state.
    next_input_at: Option<Instant>,
    confirmed_after_release: Option<u64>,
    match_brain: MatchBrain,
    reconnect_watch: ReconnectWatch,
    scenarios: Vec<Box<dyn Scenario>>,
    /// 当前场景在 `scenarios` 里的下标（`None` = 未注册任何场景）。
    active: Option<usize>,
    hotkey: HotkeyState,
    session: lifecycle::SessionState,
    /// 连续全黑帧计数。
    black_streak: u32,
    /// 引擎记账：已完成场次（只在引擎里改，场景里不记）。
    matches_done: u32,
    /// 引擎记账：其中关键比赛场次。
    key_matches: u32,
    /// 引擎记账：跳过（重启游戏放弃）的普通比赛场次。
    skipped_matches: u32,
    /// 最近一次分类出的游戏画面（H5：预览“当前画面：xxx”芯片的来源）。
    last_page: PageKind,
    /// 种马场景下更精确的页面中文名（避免球员列表等被误报为“联赛主页”）。
    last_screen_label: Option<&'static str>,
    /// 上一次写入运行日志的页面标签（配合 `last_screen_label` 去重）。
    last_logged_screen: Option<&'static str>,
    observation_sequence: u64,
    page_transition: PageTransition,
    navigation_events: Vec<NavigationEvent>,
    /// 上次 OCR 的时间（按 `ocr_interval_ms` 节流）。
    last_ocr_at: Option<Instant>,
    last_ocr_frame: Option<u64>,
    /// Previous frame's 4x4 central luma grid for zero-cost cutscene motion detection.
    last_luma_grid: Option<[u8; 16]>,
    /// Multi-frame debounce stabilizer for `page_lite` multi-signal classification.
    page_stabilizer: crate::page_lite::PageStabilizer,
    /// Reuse the previous menu key and deterministic probes only after a
    /// byte-for-byte comparison of the same frame layout.
    static_ocr_pixels: Option<static_menu::Snapshot>,
    /// One early inference is allowed after our input actually changes the UI.
    pending_ui_refresh: bool,
    hub_focus_waited: bool,
    last_ocr_attempt_at: Option<Instant>,
    last_match_wake_cue: Option<MatchWakeCue>,
    last_match_wake_edge: Option<Instant>,
    /// 上次 OCR 的词块（间隔内复用，避免同帧双跑 OCR）。
    last_words: Vec<Word>,
    /// 当前帧 YOLO 检测缓存（也用于采样标注 G-YOLO.txt）。
    last_detects: Vec<Detect>,
    /// YOLO 缓存所属的像素指纹。
    last_detect_frame: Option<u64>,
    /// 连续 OCR 失败且复用了上次词块的次数（P1-9：到上限即返回错误，
    /// 不再无限续命；OCR 成功一次即清零）。
    ocr_stale_failures: u32,
    /// 外部停机信号（bot_host 侧，见 [`BotEngine::set_stop_flag`]）：置位后
    /// `execute` 里的长等待立即中断。`None` = 无外部信号，保持原有行为。
    stop_flag: Option<Arc<AtomicBool>>,
    pause_requested_flag: Option<Arc<AtomicBool>>,
    phase_probe: EnginePhaseProbe,
    /// 上次 IdleTap 按 A 的时刻（`None` = 还没按过，下次到间隔即按）。
    last_idle_tap_at: Option<Instant>,
    /// 下一次 IdleTap 按 A 的间隔（毫秒）：每次按完在配置区间内重抽。
    idle_tap_next_interval_ms: u64,
    /// IdleTap 随机间隔的种子（无 rand 依赖的小 xorshift）。
    idle_tap_seed: u64,
    /// 比赛会话跟踪（B3，C# `MatchSessionTracker` 最小移植）：是否在比赛中。
    match_active: bool,
    /// 本场开始时间（首次判到 InMatch 的时刻）。
    match_started_at: Option<Instant>,
    /// 最后一次见到比赛画面的时间（5 分钟无比赛特征即超时收尾）。
    match_last_in_match_at: Option<Instant>,
    /// 本场是否见过关键比赛证据（弹窗/文案）。
    match_saw_key: bool,
    /// 关场后是否须先见菜单才能开下一场。
    match_need_menu: bool,
    /// 「须见菜单」门的起始时间（超 5 分钟自动放行）。
    match_need_menu_since: Option<Instant>,
    /// 场次已计满、但仍在赛后结算链/等待回菜单，暂缓停机（防止切模式时卡在完赛页）。
    pending_match_stop: bool,
    finish_current_requested: bool,
    finish_current_settling_at: Option<Instant>,
    finish_current_stopped: bool,
    /// `pending_match_stop` 的起始时间（90s 安全超时兜底）。
    pending_match_stop_since: Option<Instant>,
    /// 上次关场时间（90s 重开冷却用）。
    match_last_end_at: Option<Instant>,
    /// G-match_id：当前对局 id（开赛时生成，关场时清掉；无对局为 `None`）。
    current_match_id: Option<String>,
    // Retain the last closed identity after the archive drains its record.
    last_closed_match: Option<(String, bool)>,
    /// G-match_id：当前对局开赛时刻（墙钟，归档用）。
    match_started_at_wall: Option<SystemTime>,
    /// G-match_id：刚可信关场的对局记录（宿主 `take_finished_match` 取走）。
    finished_match: Option<FinishedMatch>,
    /// G-match_id：本进程开赛序号（单调递增，不随 `reset_session` 回绕）。
    match_seq: u32,
    /// P2-9：本进程累计开赛次数（每次会话跟踪确认开赛恰好 +1；
    /// `reset_session` 不清零，与 `matches_done` 同口径）。
    matches_started: i32,
    /// P2-8：上次比赛会话超时收尾的原因（`None` = 尚未超时收尾过）。
    match_last_timeout_cause: Option<MatchTimeoutCause>,
    /// 拟人节奏抖动器（G18：对数正态抖动 + 小概率犹豫停顿）。
    pacer: HumanPacer,
    /// 作息调度器（G13：`ScheduleConfig` 的纯逻辑执行点；默认未启用）。
    scheduler: SessionScheduler,
    /// 标题画面宽限（G16：3 分钟流程记忆 + 30s/90s 两档 + 非 X 动作清计时）。
    title_grace: TitleGrace,
    /// 每日统计存储（G12：`None` = 未接线，行为与原来一致）。
    daily_stats: Option<DailyStatsStore>,
    /// 每日统计会话起点（首次 tick 时定下，供 `DailyStatsStore::observe` 判新会话）。
    stats_session_start: Option<SystemTime>,
    /// 比赛中满级提示累计（G15①：OCR 含“满级”+ 60s 节流）。
    maxed_count: u32,
    /// 上次满级提示计数的时刻（60s 节流用）。
    last_maxed_at: Option<Instant>,
    progress: progress::Progress,
    outage_watch: outage_watch::OutageWatch,
    stale_watch: wait_watch::StaleWatch,
    wait_watch: wait_watch::WaitWatch,
    loop_watch: loop_watch::LoopWatch,
    field_review: field_review::FieldReview,
    /// 输入活性探针是否已触发停机（G10①）。
    input_not_responding: bool,
    return_after_goal: bool,
    queue_return: Option<queue_return::QueueReturn>,
    queue_chain: VecDeque<String>,
    pending_queue_handoff: Option<(String, String)>,
    /// 连续异常次数（G32：指数退避 1s→8s；10 次升级触发 failure-dump 信号）。
    step_faults: faults::StepFaults,
    consecutive_yolo_timeouts: u32,
    latency: frame_health::LatencyState,
    /// 虚拟手柄提交失败计数与重建决策（G32：3 次失败重建，2 次重建失败放弃）。
    pad_rebuild: PadRebuildTracker,
    hard_case: HardCaseWatch,
    park: ParkWatch,
    /// 接力后场次计数基线（G05：`set_active` 时记当前累计，`check_match_stop` 用差值）。
    matches_baseline: u32,
    stats_matches_baseline: u32,
    stats_key_matches_baseline: u32,
    /// 接力后关键场次计数基线（G05）。
    key_matches_baseline: u32,
    /// 最近一次重启请求是否待回调（`note_restart_result` 消费）。
    restart_request_pending: bool,
    /// 上次 PerfTrace 日志时间（G32：每 60s 一条分段耗时）。
    perf_last_log_at: Option<Instant>,
    runtime_ocr_log_at: Option<Instant>,
    runtime_raw_ocr: Vec<String>,
    menu_repairs: Vec<(&'static str, &'static str)>,
    runtime_stale_since: Option<Instant>,
    runtime_stale_reported: bool,
    pending_samples: [Option<InferenceSample>; 2],
    costs: frame_costs::FrameCosts,
    foreground_notice_confirm_this_tick: bool,
    last_decision_reason: Option<crate::scenario::DecisionReason>,
    last_feedback_submitted: bool,
    last_suppressed_action: Option<(String, &'static str)>,
    last_live_observation: bool,
    timing_frame: Option<FrameTiming>,
    /// PerfTrace 日志宿（任务 7）：宿主接线后，分段耗时经宿主日志通道
    /// 进内存环 + 文件日志；`None` 时仍走 `eprintln!`（单测 / 无宿主不断流）。
    perf_trace_sink: Option<PerfTraceSink>,
    step_metrics: StepMetrics,
    session_performance: Option<Arc<crate::session_perf::SessionPerformance>>,
    timestamps: MatchTimestamps,
    /// 连续平稳处于 InMatch + 球场绿的拍数（≥4 拍跳过 YOLO 并将 OCR 降频至 4s）。
    pitch_pressure: u8,
    inference_pressure: u8,
    steady_in_match_streak: u32,
    /// This frame intentionally did not enter inference or decision; do not
    /// report routine low-load ticks as a stalled OCR or YOLO backend.
    steady_observation_skipped: bool,
    /// 引擎级根因诊断日志（经 `poll_side_channels` 交给宿主写日志）。
    diag_logs: Vec<String>,
    /// 最近非 InMatch/Unknown 界面跳转历史（检测 A↔B 跨页乒乓循环）。
    page_history: VecDeque<(PageKind, Instant)>,
    /// 上次跨页循环告警时刻（30s 节流）。
    last_loop_diag_at: Option<Instant>,
    diag: DiagState,
    observed_page_seq: u64,
}

#[derive(Default)]
struct HardCaseWatch {
    pending: Option<String>,
    unknown_since: Option<Instant>,
    last_at: Option<Instant>,
}

#[derive(Default)]
struct MatchTimestamps {
    last_fulltime_at: Option<Instant>,
    last_league_at: Option<Instant>,
}

#[derive(Default)]
struct ParkWatch {
    blind_count: u32,
    last_seen_at: Option<Instant>,
    restore_requested: bool,
}

#[derive(Default)]
struct DiagState {
    last_pad_submit_failed_at: Option<Instant>,
    last_proxy_read_advanced: Option<bool>,
    last_proxy_heartbeat_fresh: Option<bool>,
    last_fault_cause: Option<fault_diag::FaultCause>,
    last_popup_basis: Option<fault_diag::PopupDecisionInfo>,
}

impl BotEngine {
    /// 新建引擎（只做装配，不启动捕获/手柄/热键钩子）。
    #[must_use]
    pub fn new(cfg: AppConfig) -> Self {
        let classify_score = cfg.yolo.classify_score;
        let scheduler = SessionScheduler::new(cfg.schedule.clone());
        let mut match_brain = MatchBrain::new();
        // G38：引擎分类处读 `config.yolo.classify_score` 替代硬编码 MIN_SCORE。
        match_brain.set_min_score(classify_score as f32);
        // G-教学：控制器随引擎构造，配置在 `apply_config` 里同步一次
        //（默认 Off，不读盘、不轮询）。
        Self {
            cfg,
            collection_guard: false,
            collection_needs_main_menu: false,
            match_brain,
            popup: PopupBrain::new(),
            dialog_review: Default::default(),
            replay_popup_fast_waits: 0,
            confirm_pacing: ConfirmPacing::Ordinary,
            confirm_watch: None,
            next_input_at: None,
            confirmed_after_release: None,
            reconnect_watch: ReconnectWatch::new(),
            scenarios: Vec::new(),
            active: None,
            hotkey: HotkeyState::new(),
            session: Default::default(),
            black_streak: 0,
            matches_done: 0,
            key_matches: 0,
            skipped_matches: 0,
            last_page: PageKind::Unknown,
            last_screen_label: None,
            last_logged_screen: None,
            observation_sequence: 0,
            page_transition: PageTransition::default(),
            navigation_events: Vec::new(),
            last_ocr_at: None,
            last_ocr_frame: None,
            last_luma_grid: None,
            page_stabilizer: crate::page_lite::PageStabilizer::new(2),
            static_ocr_pixels: None,
            pending_ui_refresh: false,
            hub_focus_waited: false,
            last_ocr_attempt_at: None,
            last_match_wake_cue: None,
            last_match_wake_edge: None,
            last_words: Vec::new(),
            last_detects: Vec::new(),
            last_detect_frame: None,
            ocr_stale_failures: 0,
            stop_flag: None,
            pause_requested_flag: None,
            phase_probe: EnginePhaseProbe::default(),
            last_idle_tap_at: None,
            idle_tap_next_interval_ms: 0,
            idle_tap_seed: 0,
            match_active: false,
            match_started_at: None,
            match_last_in_match_at: None,
            match_saw_key: false,
            match_need_menu: false,
            match_need_menu_since: None,
            pending_match_stop: false,
            finish_current_requested: false,
            finish_current_settling_at: None,
            finish_current_stopped: false,
            pending_match_stop_since: None,
            match_last_end_at: None,
            current_match_id: None,
            last_closed_match: None,
            match_started_at_wall: None,
            finished_match: None,
            match_seq: 0,
            matches_started: 0,
            match_last_timeout_cause: None,
            pacer: HumanPacer::with_system_seed(),
            scheduler,
            title_grace: TitleGrace::new(),
            daily_stats: None,
            stats_session_start: None,
            maxed_count: 0,
            last_maxed_at: None,
            progress: progress::Progress::default(),
            outage_watch: outage_watch::OutageWatch::default(),
            stale_watch: Default::default(),
            wait_watch: Default::default(),
            loop_watch: Default::default(),
            field_review: field_review::FieldReview::default(),
            input_not_responding: false,
            return_after_goal: false,
            queue_return: None,
            queue_chain: VecDeque::new(),
            pending_queue_handoff: None,
            step_faults: faults::StepFaults::default(),
            consecutive_yolo_timeouts: 0,
            latency: Default::default(),
            pad_rebuild: PadRebuildTracker::new(),
            hard_case: HardCaseWatch::default(),
            park: ParkWatch::default(),
            matches_baseline: 0,
            stats_matches_baseline: 0,
            stats_key_matches_baseline: 0,
            key_matches_baseline: 0,
            restart_request_pending: false,
            perf_last_log_at: None,
            runtime_ocr_log_at: None,
            runtime_raw_ocr: Vec::new(),
            menu_repairs: Vec::new(),
            runtime_stale_since: None,
            runtime_stale_reported: false,
            pending_samples: [None; 2],
            costs: Default::default(),
            foreground_notice_confirm_this_tick: false,
            last_decision_reason: None,
            last_feedback_submitted: false,
            last_suppressed_action: None,
            last_live_observation: false,
            timing_frame: None,
            perf_trace_sink: None,
            step_metrics: StepMetrics::default(),
            session_performance: None,
            timestamps: MatchTimestamps::default(),
            pitch_pressure: 0,
            inference_pressure: 0,
            steady_in_match_streak: 0,
            steady_observation_skipped: false,
            diag_logs: Vec::new(),
            page_history: VecDeque::with_capacity(12),
            last_loop_diag_at: None,
            diag: DiagState::default(),
            observed_page_seq: 0,
        }
    }

    /// 当前配置。
    #[must_use]
    pub fn config(&self) -> &AppConfig {
        &self.cfg
    }

    /// 注册一个场景（引擎不认具体场景类型，只认 [`Scenario`] trait）。
    /// 首个注册的场景自动成为当前场景；后续用 [`BotEngine::set_active`] 切换。
    pub fn register(&mut self, scenario: Box<dyn Scenario>) {
        self.scenarios.push(scenario);
        if self.active.is_none() {
            self.active = Some(self.scenarios.len() - 1);
        }
    }

    /// 已注册的场景数。
    #[must_use]
    pub fn scenario_count(&self) -> usize {
        self.scenarios.len()
    }

    #[must_use]
    fn stud_delivery(pressed: bool, evidence: Option<(bool, Option<bool>)>) -> crate::scenario::StudDelivery {
        use crate::scenario::StudDelivery;
        // A backend error can be a failed *release* after a successful press.
        // Only the absence of a press at the engine boundary permits a retry.
        match (pressed, evidence) {
            (false, _) => StudDelivery::BlockedBeforePress,
            (true, Some((true, Some(true)))) => StudDelivery::ProxyRead,
            (true, Some((true, _))) => StudDelivery::Submitted,
            (true, _) => StudDelivery::Unknown,
        }
    }

    #[must_use]
    pub fn stud_progress(&self) -> Option<crate::scenario::StudProgress> {
        self.scenarios.get(self.active?)?.stud_progress()
    }

    #[must_use]
    pub fn pre_match_status(&self) -> Option<&'static str> {
        self.scenarios.get(self.active?)?.pre_match_status(&self.cfg)
    }

    /// 当前场景的 id（未注册时 `None`）。
    #[must_use]
    pub fn active_scenario_id(&self) -> Option<&str> {
        self.active.map(|i| self.scenarios[i].id())
    }

    /// 切换当前场景（接力用）：按 id 找，找到就复位该场景并切过去。
    /// 切场景 = 新一局：大脑的流程记忆/连续轮数/动作队列与比赛会话
    /// 一并复位，别让上一局的证据串场（B10）。
    pub fn set_active(&mut self, id: &str) -> bool {
        match self.scenarios.iter().position(|s| s.id() == id) {
            Some(i) => {
                self.clear_liveness();
                self.active = Some(i);
                self.last_screen_label = None;
                self.last_logged_screen = None;
                self.page_transition.observation = None;
                self.hub_focus_waited = false;
                self.scenarios[i].reset();
                self.popup.reset();
                self.dialog_review = Default::default();
                self.confirm_pacing = ConfirmPacing::Ordinary;
                self.confirm_watch = None;
                self.confirmed_after_release = None;
                self.page_transition.trace = None;
                self.timing_frame = None;
                self.replay_popup_fast_waits = 0;
                self.match_brain.reset();
                self.black_streak = 0;
                self.steady_in_match_streak = 0;
                self.page_history.clear();
                self.reset_match_session();
                // G05：接力时把当前累计记为新场景基线，场次停止判定用差值。
                self.matches_baseline = self.matches_done;
                self.key_matches_baseline = self.key_matches;
                true
            }
            None => false,
        }
    }

    /// 设置外部停机信号（bot_host 侧接线）：`execute` 里的长等待
    /// （`Wait` / 按住 / IdleTap 间隔等待）切成 ≤50ms 的小片，每片检查
    /// 该 flag，置位则立即停止等待并先发中性状态后返回。
    /// flag 为 `None`（默认）时保持原有行为。
    pub fn phase_probe(&self) -> EnginePhaseProbe {
        self.phase_probe.clone()
    }

    pub fn set_stop_flag(&mut self, flag: Arc<AtomicBool>) {
        self.stop_flag = Some(flag);
    }

    /// 外部停机信号是否已置位（无 flag 时恒为 false）。
    fn stop_flag_set(&self) -> bool {
        self.stop_flag
            .as_ref()
            .is_some_and(|f| f.load(Ordering::SeqCst))
    }

    /// Host acknowledges a pending pause only between ticks. The request can already
    /// interrupt a reversible wait or suppress the next action while OCR is in flight.
    pub fn set_pause_requested_flag(&mut self, flag: Arc<AtomicBool>) {
        self.pause_requested_flag = Some(flag);
    }

    fn step_interrupted(&self) -> bool {
        self.stop_flag_set()
            || self.pause_requested_flag.as_ref().is_some_and(|f| f.load(Ordering::Acquire))
    }

    /// 可中断的睡眠：切成 ≤50ms 的小片，每片检查外部暂停/停机信号。
    fn sleep_interruptible(&self, ms: u64) -> bool {
        let mut left = ms;
        while left > 0 {
            if self.step_interrupted() {
                return true;
            }
            let chunk = left.min(50);
            std::thread::sleep(Duration::from_millis(chunk));
            left -= chunk;
        }
        self.step_interrupted()
    }

    /// 在配置区间内抽下一个 IdleTap 间隔（xorshift64，种子取纳秒时间戳；
    /// 智能模式下根据稳态比赛持续帧数自动在「过场/切换快速区间」与「稳态低频区间」间切换；
    /// 自定义模式下沿用配置区间并钳制，间隔下限 200ms 防同拍连按）。
    pub(super) fn idle_tap_bounds_ms(&self) -> (u64, u64) {
        const SMART_IDLE_STEADY_STREAK: u32 = 6;
        const SMART_IDLE_TRANSITION_MIN_MS: u64 = 1_000;
        const SMART_IDLE_TRANSITION_MAX_MS: u64 = 2_500;
        const SMART_IDLE_STEADY_MIN_MS: u64 = 10_000;
        const SMART_IDLE_STEADY_MAX_MS: u64 = 15_000;
        if self.cfg.timing.idle_tap_mode == v2_core::config::IdleTapMode::Smart {
            return if self.steady_in_match_streak >= SMART_IDLE_STEADY_STREAK {
                (SMART_IDLE_STEADY_MIN_MS, SMART_IDLE_STEADY_MAX_MS)
            } else {
                (SMART_IDLE_TRANSITION_MIN_MS, SMART_IDLE_TRANSITION_MAX_MS)
            };
        }
        let min = self.cfg.timing.idle_tap_min_ms.max(0) as u64;
        let max = self.cfg.timing.idle_tap_max_ms.max(0) as u64;
        let (mut lo, mut hi) = if min == 0 && max == 0 {
            (1000, 4000)
        } else if min <= max {
            (min, max)
        } else {
            (max, min)
        };
        lo = lo.max(200);
        hi = hi.max(lo);
        (lo, hi)
    }

    pub(super) fn next_idle_tap_interval_ms(&mut self) -> u64 {
        let (lo, hi) = self.idle_tap_bounds_ms();
        if lo == hi {
            return lo;
        }
        let mut x = self.idle_tap_seed;
        if x == 0 {
            x = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
                | 1;
        }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.idle_tap_seed = x;
        lo + (x >> 11) % (hi - lo + 1)
    }

    /// 连续全黑帧计数（测试与诊断用）。
    #[must_use]
    pub const fn black_frame_streak(&self) -> u32 {
        self.black_streak
    }

    // ---- 场次记账（只在引擎里做）----

    pub(super) fn waiting_post_match_exit(&self) -> bool {
        self.match_need_menu || self.match_brain.in_settlement_chain()
    }

    pub(super) fn apply_match_stop_check(&mut self) {
        self.pending_match_stop = false;
        self.pending_match_stop_since = None;
        if let Some(i) = self.active {
            // G05：接力后用差值比较（基线在 `set_active` / `reset_session` 记）。
            let m = self.matches_done.saturating_sub(self.matches_baseline) as i32;
            let k = self.key_matches.saturating_sub(self.key_matches_baseline) as i32;
            let cfg = self.cfg.clone();
            if self.scenarios[i].check_match_stop(m, k, &cfg) {
                self.session.stopped = true;
                self.session.task_completed = true;
                // 场次达标：优先用场景给的详细原因（几场 / 哪一项达标），
                // 场景没给就报一句带数字的通用原因，不再静默停机。
                self.session.stop_note = Some(
                    self.scenarios[i]
                        .stop_reason()
                        .unwrap_or_else(|| format!("已完成 {m} 场（关键 {k} 场），达到设定的场次上限，自动停止挂机")),
                );
            }
        }
    }

    /// 一场比赛完成（由 `MatchBrain` 的完赛信号调用，场景不直接改计数）。
    /// 随后调当前场景的 `check_match_stop` 做场次停止判定：
    /// 若仍在赛后结算链中，先记 `pending_match_stop` 并继续走完结算直到回到菜单，
    /// 避免全流程采集在完赛页提前停机并切换下一模式。
    pub fn note_match_done(&mut self, key_match: bool) {
        self.matches_done += 1;
        if key_match {
            self.key_matches += 1;
        }
        if self.finish_current_requested {
            self.finish_current_settling_at = Some(Instant::now());
            return;
        }
        if (self.collection_guard || self.has_queued_next()) && self.waiting_post_match_exit() {
            self.pending_match_stop = true;
            self.pending_match_stop_since = Some(Instant::now());
            return;
        }
        self.apply_match_stop_check();
    }

    /// 跳过一场普通比赛（只打关键比赛模式下重启游戏放弃的那场）。
    pub fn note_match_skipped(&mut self) {
        self.skipped_matches += 1;
    }

    /// Fresh page classifications only; cached frames cannot close a pending input.
    #[must_use]
    pub fn observed_page_seq(&self) -> u64 { self.observed_page_seq }

    /// 最近一次分类出的游戏画面的中文名（H5 预览芯片用）。
    #[must_use]
    pub fn last_page_label(&self) -> &'static str {
        self.last_screen_label.unwrap_or_else(|| self.last_page.describe())
    }

    /// 场景感知的界面覆盖标签（共享关键页/弹窗保持 `PageKind::describe()` 稳定口径）。
    pub(super) fn resolve_screen_override(&self, page: PageKind, obs: &Observation) -> Option<&'static str> {
        if obs.evidence_stale || obs.mostly_black {
            return None;
        }
        let id = self.active_scenario_id()?;
        if matches!(id, "intlstud" | "intlstudbuy" | "intlstudtrain") {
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
            return if allow {
                crate::scenarios::stud::describe_stud_screen(id, obs)
            } else {
                None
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
        match id {
            "intlweekly" if matches!(page, PageKind::HasConfirm) => {
                use crate::scenarios::weekly::WkScreen;
                match crate::scenarios::weekly::classify_weekly(obs) {
                    WkScreen::EntryPopup
                    | WkScreen::ChallengeUnlockPopup
                    | WkScreen::TeamConfirm
                    | WkScreen::PlayerCardRestrictPopup
                    | WkScreen::MatchPlanInvalidPopup
                    | WkScreen::AutoConfigOptions => {
                        crate::scenarios::weekly::describe_weekly_screen(obs)
                    }
                    _ => None,
                }
            }
            "intlweekly" if allow_non_stud => crate::scenarios::weekly::describe_weekly_screen(obs),
            "intlladder" if allow_non_stud => crate::scenarios::ai_ladder::describe_ai_ladder_screen(obs),
            "intl" if allow_non_stud => crate::max_level::describe_swap_screen(obs),
            _ => None,
        }
    }

    pub(super) fn resolve_screen_label(&self, page: PageKind, obs: &Observation) -> &'static str {
        self.resolve_screen_override(page, obs)
            .unwrap_or_else(|| page.describe())
    }

    pub(super) fn sync_observed_page(&mut self, page: PageKind, obs: &Observation) {
        self.last_page = page;
        self.last_screen_label = self.resolve_screen_override(page, obs);
    }

    /// 最近一次分类出的游戏画面（采样标注的反标整帧丢弃判定用）。
    #[must_use]
    pub const fn last_page_kind(&self) -> PageKind {
        self.last_page
    }

    /// 上次 OCR 的词块（采样标注的跳过/菜单词判定用；节流内复用上次结果）。
    #[must_use]
    pub fn last_words(&self) -> &[Word] {
        &self.last_words
    }

    /// 上次 YOLO 检测（采样标注用；每帧新鲜）。
    #[must_use]
    pub fn last_detects(&self) -> &[Detect] {
        &self.last_detects
    }

    pub const fn matches_done(&self) -> u32 {
        self.matches_done
    }

    /// 本进程累计开赛次数（P2-9：每次会话跟踪确认开赛恰好 +1；通知侧
    /// 据此认“开赛事件”。`reset_session` 不清零，与 `matches_done` 同口径）。
    #[must_use]
    pub const fn matches_started(&self) -> i32 {
        self.matches_started
    }

    /// 上次比赛会话超时收尾的原因（P2-8；`None` = 尚未超时收尾过）。
    #[must_use]
    pub const fn last_match_timeout_cause(&self) -> Option<MatchTimeoutCause> {
        self.match_last_timeout_cause
    }

    /// 其中关键比赛场次。
    #[must_use]
    pub const fn key_matches(&self) -> u32 {
        self.key_matches
    }

    /// 其中关键比赛场次（契约 6，与 `key_matches` 同值）。
    #[must_use]
    pub const fn key_matches_done(&self) -> u32 {
        self.key_matches
    }

    /// 比赛中满级提示累计（G15①，契约 6）。
    #[must_use]
    pub const fn maxed_count(&self) -> u32 {
        self.maxed_count
    }

    /// G32：宿主每拍汇报一次手柄提交情况——本拍有提交失败（已按拍
    /// 折叠成一次事件）记一次，满 3 次返回 [`PadRebuildAction::Rebuild`]。
    pub fn note_pad_submit_failure(&mut self) -> PadRebuildAction {
        self.pad_rebuild.note_pad_submit_failure()
    }

    /// G32：本拍提交全部成功，清零连续失败计数。
    pub fn note_pad_submit_ok(&mut self) {
        self.pad_rebuild.note_pad_submit_ok();
    }

    /// G32：宿主重建手柄后的结果回填（成功清零两计数；失败满 2 次
    /// 返回 [`PadRebuildAction::GiveUp`]，宿主应停机）。
    pub fn note_pad_rebuilt(&mut self, ok: bool) -> PadRebuildAction {
        self.pad_rebuild.note_pad_rebuilt(ok)
    }

    /// G32：连续提交失败次数（宿主日志行「连续第 N 次」用）。
    #[must_use]
    pub const fn pad_fail_streak(&self) -> u32 {
        self.pad_rebuild.fail_streak()
    }

    /// 当前组别（G23：从当前场景回填；无则空串，不编造）。
    #[must_use]
    pub fn division(&self) -> String {
        self.active
            .map(|i| self.scenarios[i].division())
            .unwrap_or_default()
    }

    /// 当前组别数字（O1：与 `division()` 同源的数值版；宿主侧直接用它，
    /// 不再解析 `"Division 8"` 展示串——旧写法 `parse::<i32>()` 恒失败，
    /// `BotStatus.division` 恒为 0，前端组别恒显 —）。
    #[must_use]
    pub fn division_number(&self) -> u32 {
        self.active
            .map(|i| self.scenarios[i].division_number())
            .unwrap_or(0)
    }

    /// 当前评分（G23：从当前场景回填；无则 0，不编造）。
    #[must_use]
    pub fn rating(&self) -> u32 {
        self.active.map(|i| self.scenarios[i].rating()).unwrap_or(0)
    }

    /// 输入活性探针是否已触发（G10①：同屏文字 45s 一字不差且期间 ≥3 次按键）。
    #[must_use]
    pub const fn input_not_responding(&self) -> bool {
        self.input_not_responding
    }

    /// Connect the host's writer; sync-on-disk stores cannot be installed
    /// into the gameplay engine.
    pub fn set_daily_stats_writer(&mut self, writer: DailyStatsWriter, utc_offset_secs: i64) {
        self.daily_stats = Some(DailyStatsStore::from_writer(writer).with_utc_offset(utc_offset_secs));
    }

    /// 重启游戏执行完后的回调（契约 3）：路由给当前场景的
    /// `on_restarted(restarted)`，并清重启请求标记。
    pub fn note_restart_result(&mut self, restarted: bool) {
        self.restart_request_pending = false;
        if restarted {
            self.clear_liveness();
            self.capture_rebound();
            self.page_history.clear();
            if self.match_active {
                self.note_match_skipped();
            }
            self.reset_match_session();
            self.match_brain.reset();
            self.popup.reset();
            self.dialog_review = Default::default();
            self.reconnect_watch.reset();
            self.title_grace.reset();
            self.timestamps = MatchTimestamps::default();
        }
        if let Some(i) = self.active {
            self.scenarios[i].on_restarted(restarted);
        }
    }

    /// 取走 ParkedBlindWatch 恢复请求（契约 4）：连续 3 帧全黑且每次观察
    /// 间隔 ≥1s 时返回 `true` 并消费一次。
    pub fn take_park_restore_request(&mut self) -> bool {
        std::mem::replace(&mut self.park.restore_requested, false)
    }

    /// Diagnostic context only. Never treat a ring-buffer snapshot as a paired label.
    pub fn take_hard_case(&mut self) -> Option<String> {
        self.hard_case.pending.take()
    }

    pub fn take_ocr_miss(&mut self) -> Option<&'static str> {
        let reason = self.scenarios[self.active?].take_ocr_miss()?;
        (self.cfg.learning.collect_suspicious && !self.session.paused && !self.cfg.dry_run
            && !self.collection_guard).then_some(reason)
    }

    /// 取走 failure-dump 请求（契约 5）：连续 10 次异常升级时返回 `true` 并消费一次。
    pub fn take_failure_dump_request(&mut self) -> bool {
        std::mem::replace(&mut self.session.failure_dump_requested, false)
    }

    /// 取走本次停机的原因（消费一次）。宿主在观察到 `is_stopped()` 变真时
    /// 读一次，写进运行日志与前端「停止原因」。`None` = 用户自己按了停止，
    /// 或没有任何需要解释的原因。
    pub fn task_completed(&self) -> bool {
        self.session.task_completed
    }

    /// 读取本次停机原因（不消费）。
    #[must_use]
    pub fn stop_note(&self) -> Option<&str> {
        self.session.stop_note.as_deref()
    }

    /// 取走本次停机原因（仅消费一次）。
    pub fn take_stop_note(&mut self) -> Option<String> {
        self.session.stop_note.take()
    }

    /// 每日统计会话收尾（G12）：停止时将最后快照交给后台写入者。
    pub fn end_daily_session(&mut self) {
        if let Some(store) = self.daily_stats.as_mut() {
            store.end_session(SystemTime::now());
        }
    }

    /// Capture a handle for a bounded final flush after releasing the engine lock.
    pub fn daily_stats_writer(&self) -> Option<DailyStatsWriter> {
        self.daily_stats.as_ref().and_then(DailyStatsStore::background_writer)
    }

    /// 热更新配置（契约 1，C# `BotEngine.ApplyHotConfig` 白名单逐段换）。
    ///
    /// 热更新：Timing 全段、Schedule（原地换，不 new——否则当日累计/
    /// 休息日/短暂离开排程清零）、Notify、PostMatchActivity、
    /// MyLeague/AiLadder/Weekly、Learning.CollectSuspicious/ThrottleSeconds、
    /// YOLO `classify_score`（G38）。
    /// 下次重启生效（进 `needs_restart`）：DryRun 变更、手柄后端、
    /// 捕获后端、OCR 配置、热键。
    pub fn apply_hot_config(&mut self, cfg: &AppConfig) -> HotApplyReport {
        let mut report = HotApplyReport::default();
        self.static_ocr_pixels = None;
        self.cfg.timing = cfg.timing.clone();
        report.applied.push("timing".to_string());
        self.cfg.dry_run = cfg.dry_run;
        report.applied.push("dry_run".to_string());
        // N3：静音开关拨动即生效——`save_config` 已直接调 `set_game_muted`
        // 立即生效；这里同步内存里的值，不让引擎配置与落盘值脱节。
        self.cfg.audio = cfg.audio.clone();
        report.applied.push("audio".to_string());
        self.scheduler.apply_config(cfg.schedule.clone());
        self.cfg.schedule = cfg.schedule.clone();
        report.applied.push("schedule".to_string());
        if self.cfg.notify != cfg.notify {
            report.needs_restart.push("notify".to_string());
        }
        self.cfg.post_match_activity = cfg.post_match_activity.clone();
        report.applied.push("post_match_activity".to_string());
        self.cfg.my_league = cfg.my_league.clone();
        report.applied.push("my_league".to_string());
        self.cfg.ai_ladder = cfg.ai_ladder.clone();
        report.applied.push("ai_ladder".to_string());
        self.cfg.weekly = cfg.weekly.clone();
        report.applied.push("weekly".to_string());
        self.cfg.learning.collect_suspicious = cfg.learning.collect_suspicious;
        self.cfg.learning.diagnostic_replay = cfg.learning.diagnostic_replay;
        self.cfg.learning.throttle_seconds = cfg.learning.throttle_seconds;
        report.applied.push("learning".to_string());
        self.match_brain
            .set_min_score(cfg.yolo.classify_score as f32);
        // Same pixels are reusable only under the same detector configuration.
        if self.cfg.yolo.enabled != cfg.yolo.enabled
            || self.cfg.yolo.score_threshold != cfg.yolo.score_threshold
            || self.cfg.yolo.nms_iou != cfg.yolo.nms_iou
        {
            self.last_detect_frame = None;
            self.last_detects.clear();
        }
        self.cfg.yolo = cfg.yolo.clone();
        report.applied.push("yolo.classify_score".to_string());
        // 不热更新的段：值保持旧的，标 needs_restart。
        if self.cfg.capture_mode != cfg.capture_mode {
            report.needs_restart.push("capture_mode".to_string());
        }
        if self.cfg.pad.backend != cfg.pad.backend {
            report.needs_restart.push("pad_backend".to_string());
        }
        if self.cfg.ocr_tier != cfg.ocr_tier {
            report.needs_restart.push("ocr_tier".to_string());
        }
        if self.cfg.vision_runtime != cfg.vision_runtime {
            report.needs_restart.push("vision_runtime".to_string());
        }
        if self.cfg.ocr_perf != cfg.ocr_perf {
            report.needs_restart.push("ocr_perf".to_string());
        }
        if self.cfg.hotkey != cfg.hotkey {
            report.needs_restart.push("hotkey".to_string());
        }
        report
    }

    /// Store the binding only after the host has applied it to the input hook.
    pub fn acknowledge_hotkey(&mut self, config: v2_core::config::HotkeyConfig) {
        self.cfg.hotkey = config;
    }

    /// 跳过的普通比赛场次。
    #[must_use]
    pub const fn skipped_matches(&self) -> u32 {
        self.skipped_matches
    }

    /// 跑一轮完整节拍：作息门控 → 取帧（200ms 超时）→ 感知 → 决策 → 执行。
    /// 无新帧时返回 [`BotAction::Nothing`]（只刷心跳，不按键）。
    /// G13：非活跃时段只发中性状态 + 慢轮询 2500ms，不捕获、不决策。
    /// G32：异常计数 + 指数退避（1s→8s，10 次升级触发 failure-dump 信号）；
    /// PerfTrace 每 60s 打一条分段耗时日志（有宿走宿主日志通道进环 + 写文件，
    /// 见 [`BotEngine::set_perf_trace_sink`]；无宿走 `eprintln!`）。
    ///
    /// # Errors
    /// - 捕获 I/O 错误或推理失败时返回 `EngineError`，调用方按退避处理。
    pub fn run_step(
        &mut self,
        capturer: &mut dyn Capturer,
        vision: &mut Vision,
        pad: &mut dyn PadSink,
    ) -> Result<BotAction, EngineError> {
        self.run_step_with_sample(capturer, vision, pad, None::<fn(TrainingFrame)>)
    }

    /// Developer collection runs the usual read/navigate path, but must stop
    /// before a recognized purchase or training-material confirmation.
    pub fn enable_collection_guard(&mut self, require_main_menu: bool) {
        self.collection_guard = true;
        self.collection_needs_main_menu = require_main_menu;
    }

    fn collection_blocked(&self, frame_page: &FramePage<'_>) -> bool {
        let obs = frame_page.obs;
        use crate::scenarios::stud::{classify_stud, StudScreen};
        self.collection_guard && !obs.evidence_stale && (
            frame_page.get(&self.match_brain) == PageKind::PurchaseDialog
                || matches!(classify_stud(obs), StudScreen::PaymentConfirm
                    | StudScreen::SkillItemSelect | StudScreen::SkillConfirm)
        )
    }

    /// As `run_step`, with an optional consumer for a fresh, same-capture sample.
    /// The consumer runs after controller execution; it must not do blocking I/O.
    pub fn run_step_with_sample(
        &mut self,
        capturer: &mut dyn Capturer,
        vision: &mut Vision,
        pad: &mut dyn PadSink,
        sample: Option<impl FnOnce(TrainingFrame)>,
    ) -> Result<BotAction, EngineError> {
        self.pending_samples = [None; 2];
        if self.step_interrupted() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            return Ok(BotAction::Nothing);
        }
        // G13：作息调度门控（非活跃时中性状态 + 慢轮询 2500ms）。
        if !self.scheduler.should_run_now() {
            self.clear_liveness();
            pad.publish(&PadState::neutral());
            pad.heartbeat(pad_tick_ms());
            self.sleep_interruptible(2500);
            return Ok(BotAction::Nothing);
        }
        let t0 = Instant::now();
        let result = self.run_step_inner(capturer, vision, pad, sample);
        let total = t0.elapsed();
        if let Err(error) = &result {
            let backoff_ms = self.step_failure(error);
            self.sleep_interruptible(backoff_ms);
        }
        // G32：PerfTrace 每 60s 一条（总耗时；分段耗时见 `run_step_inner` 内计时）。
        if self.perf_trace_due() {
            self.perf_last_log_at = Some(Instant::now());
            let total_ms = total.as_millis();
            let errors = self.step_faults.count;
            self.emit_perf_trace(&Self::perf_trace_total_line(total_ms, errors));
            for summary in self.step_metrics.drain_lines() {
                self.emit_perf_trace(&summary);
            }
        }
        result
    }


    /// `run_step` 的内层（取帧 → 感知 → 决策 → 执行），带分段计时。
    fn run_step_inner(
        &mut self,
        capturer: &mut dyn Capturer,
        vision: &mut Vision,
        pad: &mut dyn PadSink,
        sample: Option<impl FnOnce(TrainingFrame)>,
    ) -> Result<BotAction, EngineError> {
        if self.session.stopped {
            return Ok(BotAction::Nothing);
        }
        // Keep the existing interruptible wait without borrowing the engine and
        // its transition state simultaneously.
        if self.page_transition.capture_not_before.is_some() {
            let mut transition = std::mem::take(&mut self.page_transition);
            let ready = transition.prepare_capture(capturer, |ms| self.sleep_interruptible(ms));
            self.page_transition = transition;
            if !ready {
                return Ok(BotAction::Nothing);
            }
        }
        let t_cap = Instant::now();
        let _phase_guard = ClearPhase(self.phase_probe.clone());
        self.phase_probe.mark(EnginePhase::Capture);
        let frame = capture_with_released_input(capturer, pad);
        let capture_cost = t_cap.elapsed();
        if let Some(perf) = &self.session_performance {
            perf.set_provider_once(|| vision.ep_diagnostic());
            perf.capture(capture_cost, matches!(&frame, Ok(Some(_))));
        }
        let frame = frame?;
        let cap_ms = capture_cost.as_millis();
        let model = match vision.ocr_tier() {
            v2_core::config::OcrModelTier::Tiny => "Tiny",
            v2_core::config::OcrModelTier::Small => "Small",
            _ => "未知 OCR 档位",
        };
        let Some((frame, mostly_black)) = frame else {
            if self.perf_trace_sink.is_some() {
                self.step_metrics.record(capturer.backend_name(), model, self.last_page, [
                    Some(capture_cost), None, None, None, None, None, None, None, None,
                ]);
            }
            return Ok(BotAction::Nothing);
        };
        let captured_at_ms = now_ms();
        let dequeued_at = Instant::now();
        let capture_stamp = capturer.last_capture_stamp();
        let native_capture_at = capture_stamp.map(|stamp| stamp.at);
        let timestamp_source = capture_stamp.map(|stamp| stamp.source);
        let mut captured = RecyclableCapture { source: capturer, frame: Some(frame) };
        let frame = captured.frame.as_ref().expect("captured frame is still owned");
        // P1-5：停机信号已置位时跳过本拍的感知与执行——OCR 约 771ms
        //（真机实测）不可打断，刚置位就又花一拍做 OCR 才退出，是 2s
        // join 超时吃紧的原因之一；上一拍结束时手柄已是中性状态，
        // 直接返回是安全的。
        if self.step_interrupted() {
            return Ok(BotAction::Nothing);
        }
        self.phase_probe.mark(EnginePhase::Inference);
        let t_obs = Instant::now();
        let scenario_force_ocr = (!self.session.paused || self.session.step_once)
            && self.active.is_some_and(|i| self.scenarios[i].wants_fresh_ocr())
            && !mostly_black;
        let foreground_notice_force_ocr = self.foreground_notice_ocr_due(mostly_black, Instant::now());
        let recovery_review = !self.session.paused && !self.collection_guard && !mostly_black
            && (self.stale_watch.overdue(500) || std::mem::take(&mut self.wait_watch.force_read) || self.progress.needs_confirmation() || self.progress.review_due(Instant::now()));
        let focus_review = (self.page_transition.focus_review.is_some()
            || self.page_transition.difficulty_review.is_some()) && !mostly_black;
        let force_ocr = (!self.session.paused && !mostly_black && self.dialog_review.needs_read())
            || scenario_force_ocr || foreground_notice_force_ocr || recovery_review || focus_review
            || (self.step_faults.count > 0 && !mostly_black);
        let review_start = vision.small_line_reviews();
        let ObservedFrame { observation: mut obs, fresh_ocr, fresh_yolo } =
            self.observe_with_quality(frame, vision, force_ocr, Some(mostly_black))?;
        self.review_frame_health(&mut obs, mostly_black, dequeued_at.elapsed());
        self.last_live_observation = fresh_ocr && !obs.evidence_stale && !obs.mostly_black;
        self.observed_live_frame(fresh_ocr, mostly_black);
        let frame_page = FramePage::for_scenario(&obs, self.active_scenario_id());
        let evidence = FrameEvidence::from_observation(
            &obs, fresh_ocr, fresh_yolo, self.cfg.yolo.enabled && vision.yolo.is_some(),
        );
        self.observation_sequence = self.observation_sequence.saturating_add(1);
        let mut feedback_observation = None;
        let mut feedback_progress = false;
        if let Some(mut event) = self.page_transition.observation.take() {
            if obs.evidence_stale || obs.mostly_black {
                event.ignored_frames = event.ignored_frames.saturating_add(1);
                if event.ignored_frames.is_power_of_two() {
                    self.navigation_events.push(event.clone());
                }
                self.page_transition.observation = Some(event);
            } else {
                event.observed_frame = Some(self.observation_sequence);
                event.observed_at_ms = Some(captured_at_ms);
                let observed_page = frame_page.get(&self.match_brain);
                let observed_label = self.resolve_screen_label(observed_page, &obs);
                event.observed = Some(observed_label);
                event.focus_after = navigation_focus(observed_page, &obs);
                event.ocr_words = obs.word_count();
                event.fresh_ocr = fresh_ocr;
                event.evidence_after = Some(evidence);
                // Keep one more observation for a delayed scroll. This is telemetry
                // only: no extra capture, OCR request or controller input.
                if observed_page == PageKind::ItemList && event.from == observed_label
                    && event.focus_before.is_some() && event.focus_before == event.focus_after
                    && event.unchanged_at_ms.is_none()
                    && matches!(event.action.as_str(), "DpadDown" | "DpadUp")
                {
                    let mut follow_up = event.clone();
                    follow_up.unchanged_at_ms = Some(captured_at_ms);
                    self.page_transition.observation = Some(follow_up);
                }
                let result = if event.from != observed_label {
                    if matches!(observed_page, PageKind::Unknown | PageKind::Black) {
                        "unclassified_page"
                    } else {
                        feedback_progress = true;
                        "page_changed"
                    }
                } else if let (Some(before), Some(after)) = (event.focus_before, event.focus_after) {
                    if before != after {
                        feedback_progress = true;
                        "focus_changed"
                    } else { "no_change_seen" }
                } else { "focus_unknown" };
                feedback_observation = Some((event.frame, result));
                self.navigation_events.push(event);
            }
        }
        if let Some(perf) = &self.session_performance {
            perf.recovery_frame(perf.recovery_pending() && (fresh_ocr || fresh_yolo) && !obs.evidence_stale && !obs.mostly_black
                && !obs.yolo_timed_out && !matches!(frame_page.get(&self.match_brain), PageKind::Unknown | PageKind::Black),
                feedback_progress);
        }
        let observation_done = Instant::now();
        let obs_ms = observation_done.duration_since(t_obs).as_millis();
        if let Some(trace) = self.page_transition.trace.as_ref() {
            let next = FrameTiming {
                seq: self.observation_sequence, captured: native_capture_at, source: timestamp_source,
                dequeued: dequeued_at, inferred: observation_done,
            };
            let line = if observation_done.saturating_duration_since(trace.pressed) >= Duration::from_secs(8) {
                Some(trace.render(None, "超时或缺少出帧时间"))
            } else if trace.is_post_input(next)
                && fresh_ocr && !obs.mostly_black && !obs.evidence_stale
                && (if let Some(label) = trace.scenario_transition {
                    self.active.is_some_and(|i| {
                        let scenario = &self.scenarios[i];
                        scenario.pending_ui_transition() == Some(label)
                            && scenario.transition_reached_on_frame(&frame_page.scenario)
                    })
                } else {
                    Self::confirmed_match_destination(frame_page.get(&self.match_brain), &obs, true)
                })
            {
                Some(trace.render(Some(next), ""))
            } else { None };
            if let Some(line) = line {
                self.page_transition.trace = None;
                self.emit_perf_trace(&line);
            }
        }
        // Native inference cannot be cancelled; do not decide an action after
        // returning from a blocked call if pause or stop arrived meanwhile.
        if self.step_interrupted() {
            return Ok(BotAction::Nothing);
        }
        let stud_review = self.active.and_then(|i| self.scenarios[i].stud_review());
        let collection_stop = if self.collection_blocked(&frame_page) {
            Some("采集已停在资源消耗确认前；没有提交按键。")
        } else if self.collection_needs_main_menu {
            if obs.evidence_stale || obs.mostly_black {
                return Ok(BotAction::Nothing);
            }
            if frame_page.get(&self.match_brain) != PageKind::MainMenu {
                Some("全流程采集需要从游戏主菜单开始；没有提交按键。")
            } else {
                self.collection_needs_main_menu = false;
                None
            }
        } else {
            None
        };
        if let Some(note) = collection_stop {
            self.session.stopped = true;
            self.session.stop_note = Some(note.into());
            if let Some(consume) = sample {
                if let Some(paired) = TrainingFrame::from_fresh(
                    &mut captured.frame, obs, |obs| self.match_brain.classify_with_probes(obs, &obs.probes),
                    fresh_ocr, fresh_yolo,
                ) {
                    consume(paired);
                }
            }
            return Ok(BotAction::Nothing);
        }
        let previous = self.last_page;
        let previous_label = self.last_page_label();
        self.phase_probe.mark(EnginePhase::Decision);
        let t_tick = Instant::now();
        let mut fragment_cost = None;
        let mut reread = |base: &Observation| {
            // Never combine crops from a different frame with cached OCR or YOLO.
            if base.evidence_stale || base.mostly_black {
                return None;
            }
            let start = Instant::now();
            let result = vision.reread_fragments(&frame.as_bgra(), &base.words);
            fragment_cost = Some(fragment_cost.unwrap_or(Duration::ZERO) + start.elapsed());
            let words = result?;
            Some(Self::enrich_fragment_ocr(base, frame, words))
        };
        self.last_decision_reason = None;
        self.foreground_notice_confirm_this_tick = false;
        self.dialog_review.clear_pending_confirm();
        let action = self.reviewed_decision(&frame_page, fresh_ocr, &mut reread);
        let reserved_stud = self.active.filter(|&i| !self.cfg.dry_run && self.scenarios[i].stud_debit_requested());
        let reserved_notice = self.foreground_notice_confirm_this_tick;
        let reserved_dialog = !self.cfg.dry_run && action.is_confirm()
            && self.dialog_review.has_pending_confirm();
        let requested_input = !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_) | BotAction::IdleTap);
        if let Some(cost) = fragment_cost { self.add_roi_ocr_cost(cost); }
        if let Some(perf) = &self.session_performance {
            perf.evaluated(self.costs.ocr, self.costs.yolo);
            if self.steady_observation_skipped {
                perf.record_steady_skip();
            }
        }
        if action == BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)
            || self.confirm_watch.is_some()
            || self.next_input_at.is_some()
            || (matches!(action, BotAction::Wait(_))
                && self.active.is_some_and(|i| self.scenarios[i].pending_ui_transition().is_some()))
        {
            // New pixels can trigger an early OCR read without changing the
            // normal sampling interval or polling an unchanged frame faster.
            self.pending_ui_refresh = true;
        }
        // On-demand fragment inference is already included in OCR metrics.
        // Attribute it once, without discarding decision-side enrichment time.
        let decision_cost = t_tick.elapsed().saturating_sub(fragment_cost.unwrap_or_default());
        let tick_ms = decision_cost.as_millis();
        if !self.session.paused || self.last_page_label() != previous_label {
            self.log_runtime_observation(previous, &obs, Instant::now());
        }
        // P1-5：执行前再检查一次——感知（OCR+YOLO）耗时近 1s，期间置位的
        // 停机信号不应再花按键保持时间才退出。
        if self.step_interrupted() {
            if let Some(i) = reserved_stud {
                self.scenarios[i].finish_stud_debit(crate::scenario::StudDelivery::BlockedBeforePress);
            }
            if reserved_notice { self.popup.finish_notice_input(false); }
            if reserved_dialog { self.dialog_review.reject_confirmation(); }
            return Ok(BotAction::Nothing);
        }
        self.phase_probe.mark(EnginePhase::Input);
        let t_exec = Instant::now();
        if self.perf_trace_sink.is_some() || self.session_performance.is_some() {
            self.timing_frame = Some(FrameTiming {
                seq: self.observation_sequence, captured: native_capture_at, source: timestamp_source,
                dequeued: dequeued_at, inferred: observation_done,
            });
        }
        let (action, submit_cost) =
            self.execute_on_observation(action, &obs, evidence, captured_at_ms, captured.source, pad);
        let execute_cost = t_exec.elapsed();
        let delivery = pad.submission_evidence();
        if let Some(i) = reserved_stud {
            let outcome = Self::stud_delivery(self.last_feedback_submitted, delivery);
            self.scenarios[i].finish_stud_debit(outcome);
            if outcome == crate::scenario::StudDelivery::BlockedBeforePress {
                self.wait_watch.force_read = true;
                self.diagnostic_reason("stud_not_submitted", "工坊确认在按下前被拦截，将重新核对当前画面。");
            }
        }
        self.last_feedback_submitted &= delivery.is_none_or(|(sent, _)| sent);
        if reserved_dialog {
            if self.last_feedback_submitted && action.is_confirm() {
                self.dialog_review.commit_confirmation();
            } else {
                self.dialog_review.reject_confirmation();
                self.wait_watch.force_read = true;
                self.diagnostic_reason("dialog_not_submitted", "确认未提交，保留弹窗重试次数并重新识别。");
            }
        }
        if reserved_notice {
            let sent = self.last_feedback_submitted && action.is_confirm();
            self.popup.finish_notice_input(sent);
            if !sent && !self.cfg.dry_run {
                self.wait_watch.force_read = true;
                self.diagnostic_reason("notice_not_submitted", "本次确认未提交，保留次数并重新识别。");
            }
        }
        let decision_json = || {
            // Restrict OCR evidence to known game controls. Never dump names or free text.
            let markers = ["前往比赛", "比赛历史", "活动设置", "主要奖励", "进入", "详情",
                "使用物品", "取消", "经验值", "4x", "4×", "积分不足", "下一步", "确认", "返回"];
            let labels: Vec<_> = markers.iter().copied().filter(|s| {
                obs.words.iter().any(|w| w.text.contains(*s))
            }).collect();
            let reviews = vision.small_line_reviews();
            serde_json::json!({
                "frame": self.observation_sequence, "captured_at_ms": captured_at_ms,
                "page": self.last_page_label(), "page_kind": self.last_page.describe(),
                "action": format!("{action:?}"),
                "suppressed_action": self.last_suppressed_action.as_ref().map(|(act, reason)| {
                    serde_json::json!({ "action": act, "reason": reason })
                }),
                "scenario": self.active_scenario_id(),
                "decision_reason": self.last_decision_reason,
                "visual_evidence": {
                    "footer": obs.footer_caption,
                    "focus_matches_ok": crate::visual_signals::focus_agrees(&obs),
                    "corner_loading_hint_or_verified": obs.probes.corner_loading_spinner,
                    "corner_loading_verified": obs.probes.corner_loading_verified,
                    "blue_advance_button": obs.probes.blue_advance_button,
                    "dialog_panel_on_black": obs.probes.dialog_panel_on_black,
                    "unlabelled_popup_button": obs.probes.unlabelled_popup_button,
                    "weekly_card_badge_masks": crate::visual_signals::weekly(&obs),
                    "class_counts": obs.detects.iter().fold([0u16; 11], |mut counts,d| {
                        if let Some(n) = counts.get_mut(d.c as usize) { *n = n.saturating_add(1); }
                        counts
                    }),
                },
                "proxy_read": delivery.filter(|_| self.last_feedback_submitted).and_then(|(_, read)| read),
                "notice": self.popup.notice_status().map(|(title,count,limit,expired)| serde_json::json!({
                    "title": title, "submitted": count, "limit": limit, "expired": expired,
                    "waiting": if self.last_feedback_submitted { "" } else { self.popup.notice_wait() }
                })),
                "input_submission": if self.last_feedback_submitted { "submitted_to_pad" }
                    else if requested_input { "not_submitted" } else { "not_requested" },
                "observation": feedback_observation.map(|(prior, result)| serde_json::json!({
                    "prior_decision_frame": prior, "result": result
                })),
                "focus": navigation_focus(self.last_page, &obs), "evidence": evidence,
                "ocr_tier": model, "ocr_words": obs.words.len(), "menu_labels": labels,
                "stud_review": stud_review.map(|(expected, region)| {
                    // Only diagnostic control text, never the account, balance or squad list.
                    let controls: Vec<_> = obs.words.iter().filter(|w| {
                        let x = (w.x + w.w * 0.5) * 100.0;
                        let y = (w.y + w.h * 0.5) * 100.0;
                        (region[0] as f32..region[2] as f32).contains(&x)
                            && (region[1] as f32..region[3] as f32).contains(&y)
                            && (matches!(w.text.trim(), "取消" | "付款确认" | "执行训练课" | "OK" | "获得")
                                || (w.text.len() <= 12 && w.text.chars().all(|c| "GPgpOo0123456789×x, ".contains(c))))
                    }).take(6).map(|w| (&w.text, w.score)).collect();
                    serde_json::json!({"expected":expected, "actual":self.last_page_label(),
                        "controls":controls, "region_pct":region, "skill_panel":obs.probes.stud_skill_panel,
                        "amount_review":obs.probes.stud_amount_review,
                        "progress":self.stud_progress().map(|p| serde_json::json!({
                            "status":p.status, "bought":p.bought, "trained":p.trained,
                            "player":p.player, "card":p.card, "delivery":p.delivery,
                            "close_attempts":p.close_attempts
                        }))})
                }),
                "stud_transaction_focus": obs.probes.stud_transaction_focus.map(|selected|
                    if selected { "action" } else { "cancel" }),
                "league_points_focus": obs.probes.league_points_focus.map(|f| format!("{f:?}")),
                "item_reread_row": obs.probes.league_item_reread_row,
                "popup_buttons": obs.popup_buttons.len(),
                "popup_focus_unknown": obs.probes.unlabelled_popup_button,
                "menu_repairs": self.menu_repairs,
                "small_line_attempts": reviews.0.saturating_sub(review_start.0),
                "small_line_nonempty": reviews.1.saturating_sub(review_start.1),
                "ocr_ms": self.costs.ocr.map(|t| t.as_millis()),
                "yolo_ms": self.costs.yolo.map(|t| t.as_millis()),
                "boxes": obs.detects.iter().take(12).map(|d| [d.c as f32, d.s, d.x, d.y, d.w, d.h]).collect::<Vec<_>>(),
                "detections": obs.detects.len(), "stale": obs.evidence_stale,
                "pre_match": self.pre_match_status(),
            }).to_string()
        };
        let cached_decision = std::cell::OnceCell::<String>::new();
        let build = || cached_decision.get_or_init(decision_json).clone();
        captured.source.annotate_preview(&build);
        captured.source.retain_feedback(frame, v2_vision::FeedbackFrameHint {
            frame: self.observation_sequence,
            native_region_pct: stud_review.filter(|_| self.last_feedback_submitted
                || feedback_observation.is_some()
                || self.active.is_some_and(|i| self.scenarios[i].should_stop()))
                .map(|(_, region)| region),
            input_submitted: self.last_feedback_submitted,
            observed_input: feedback_observation.map(|(prior, _)| prior),
            visible_progress: feedback_progress,
            notice_fault: self.last_decision_reason.as_ref().is_some_and(|r|
                matches!(r.code, "foreground_notice_timeout" | "notice_not_submitted")),
            inference_fault: obs.yolo_timed_out || self.ocr_stale_failures > 0,
            unchanged_focus: matches!(feedback_observation, Some((_, "no_change_seen"))) && !obs.evidence_stale,
            black: obs.mostly_black,
        }, &build);
        let exec_ms = execute_cost.as_millis();
        if self.perf_trace_sink.is_some() {
            self.step_metrics.record(captured.source.backend_name(), model, self.last_page, [
                Some(capture_cost), self.costs.ocr, self.costs.yolo,
                Some(decision_cost), Some(submit_cost), Some(execute_cost),
                native_capture_at.and_then(|at| dequeued_at.checked_duration_since(at)),
                self.costs.full_ocr, self.costs.roi_ocr,
            ]);
        }
        if self.perf_trace_sink.is_some() {
            if let Some((orig, reason)) = self.last_suppressed_action.clone() {
                let page = self.last_page_label();
                self.emit_perf_trace(&format!(
                    "[决策抑制] 界面：{page} / 原动作={orig} / 原因={reason}"
                ));
            }
        }
        if self.perf_trace_sink.is_some()
            && !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_) | BotAction::IdleTap)
        {
            let page = self.last_page_label();
            self.emit_perf_trace(&format!("[决策] 界面：{page} / {action:?} / 执行 {exec_ms}ms"));
            if self.last_page == PageKind::MatchHub {
                let (_, focus_diag) = crate::probes::find_focused_slot_with_diag(frame);
                let titles = crate::hub_tiles::collect_tiles_for_focus(&obs);
                self.emit_perf_trace(&format!(
                    "[比赛页定位] {} · 焦点={:?} {focus_diag} · 标题={titles:?}",
                    frame.dbg, obs.focused_hub_slot
                ));
            }
        }
        // 任务 5 的定性就靠这行末尾的动作：执行段 1516ms = `Wait(1500)` 的
        // 合法等待（赛后 `Phase::Done` 等画面切走），不是代理确认超时。
        if self.perf_trace_due() {
            let line = Self::perf_trace_segments_line(cap_ms, obs_ms, tick_ms, exec_ms, &action);
            let ocr = Self::inference_cost(self.costs.ocr, true);
            let detect_enabled = self.cfg.yolo.enabled && vision.yolo.is_some();
            let yolo = Self::inference_cost(self.costs.yolo, detect_enabled);
            let stages = line.replace("[PerfTrace]", "[性能]");
            self.emit_perf_trace(&format!("{stages} / OCR {ocr} / YOLO {yolo}"));
        }
        if let Some(consume) = sample {
            if let Some(paired) = TrainingFrame::from_fresh(
                &mut captured.frame,
                obs,
                |obs| self.match_brain.classify_with_probes(obs, &obs.probes),
                fresh_ocr,
                fresh_yolo,
            ) {
                consume(paired);
            }
        }
        Ok(action)
    }
}

#[cfg(test)]
mod tests;

impl BotEngine {
    pub fn vision_reloaded(&mut self, info: String) {
        if let Some(perf) = &self.session_performance { perf.update_provider(info); }
        self.capture_rebound();
    }

    /// YOLO, then OCR. Each sample belongs to this step and is consumed once.
    pub fn take_inference_samples(&mut self) -> [Option<InferenceSample>; 2] {
        std::mem::take(&mut self.pending_samples)
    }

    pub fn take_inference_costs(&mut self) -> [Option<Duration>; 2] {
        self.take_inference_samples().map(|sample| sample.map(|s| s.elapsed))
    }
}
