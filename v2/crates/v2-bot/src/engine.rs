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
use std::hash::{DefaultHasher, Hash, Hasher};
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
use crate::teaching::TeachingController;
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
    pad.heartbeat(now_ms());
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

/// 黑帧等待：单帧黑是过场闪黑，连续 3 帧才判定捕获真的看不见画面
/// （C# `BotEngine` 黑帧分支：前两帧静默跳过，连续 3 帧告警；这里用
/// `Wait` 表达同一节奏，告警日志归调用方）。
const BLACK_STREAK_SUSTAINED: u32 = 3;

/// 进度保护停机的触发条件，不是手柄、游戏或捕获链路的根因诊断。
pub const INPUT_DEAD_NOTE: &str = "进度保护已停止挂机：持续未确认页面推进。原因未确认。";

fn stall_observation(page: PageKind, actions: u32, elapsed: Duration, visual_changed: bool) -> String {
    let visual = if visual_changed {
        "观测到部分画面特征或焦点提示变化"
    } else {
        "采样的画面特征与焦点提示未观察到变化"
    };
    format!(
        "连续 {} 秒识别文字未变，期间记录 {actions} 次操作（界面={page:?}）；{visual}。无法据此确认游戏是否收到输入。",
        elapsed.as_secs()
    )
}

/// 引擎主循环的节拍：捕获取帧超时（毫秒）。心跳 200ms 的节拍锚点。
const CAPTURE_TIMEOUT_MS: u32 = 200;

/// 掉线重连只有版式证据时的观察等待（C# 主循环 `1200ms`）。
const RECONNECT_PENDING_WAIT_MS: u64 = 1200;

const AMBIGUOUS_POPUP_TIMEOUT: Duration = Duration::from_secs(10);
const AMBIGUOUS_POPUP_RETRIES: u8 = 3;
const MATCH_POPUP_FAST_RECHECKS: u8 = 2;
const CUTSCENE_CONFIRM_WAIT_MS: u64 = 600;
const CUTSCENE_RECHECK_MS: u64 = 100;
const AMBIGUOUS_POPUP_NOTE: &str =
    "弹窗疑似有多个按钮，但复读后仍无法确认按钮和焦点。为避免误操作已停止挂机；请手动处理弹窗再重新开始。";

/// 主循环一轮的默认延时（C# 主循环场景返回后的 `300ms` 档）。
pub const DEFAULT_TICK_DELAY_MS: u64 = 300;

/// 关场后重开冷却 90s（C# `MatchSessionTracker.RestartCooldown`：
/// 结算链里的比赛帧一两秒就“又开一场”，一场被反复计数）。
const MATCH_RESTART_COOLDOWN: Duration = Duration::from_secs(90);
/// 「须见菜单」门的最长等待 5 分钟（C# `MenuGateMaxWait`：结算链一般 1~3 分钟）。
const MATCH_MENU_GATE_MAX_WAIT: Duration = Duration::from_secs(300);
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
    pub focus_before: Option<usize>,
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
            yolo: if yolo_enabled { origin(fresh_yolo) } else { EvidenceOrigin::Disabled },
            visual_focus: obs.focused_hub_slot.is_some(),
        }
    }
}

fn transition_expectation(page: PageKind, action: &BotAction) -> Option<&'static str> {
    match (page, action.inner()) {
        (PageKind::MainMenu, BotAction::Confirm) => Some("比赛页"),
        (PageKind::MatchHub, BotAction::Confirm) => Some("模块入口"),
        (PageKind::MainMenu | PageKind::MatchHub,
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
    #[cfg(test)]
    bypass: bool,
}

impl<'a> FramePage<'a> {
    fn new(obs: &'a Observation) -> Self {
        Self {
            obs,
            scenario: crate::scenario::ScenarioFrame::new(obs),
            known: Cell::new(None),
            #[cfg(test)]
            bypass: false,
        }
    }

    fn get(&self, brain: &MatchBrain) -> PageKind {
        #[cfg(test)]
        if self.bypass {
            return brain.classify_without_same_frame_reuse(self.obs, &self.obs.probes);
        }
        let context = brain.page_classifier_context();
        if let Some((known_context, page)) = self.known.get() {
            if known_context == context {
                return page;
            }
        }
        let page = brain.classify_with_probes(self.obs, &self.obs.probes);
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

struct AmbiguousPopupRetry {
    since: Instant,
    forced_reads: u8,
    fresh_reads: u8,
    fast_waits: u8,
}

pub struct BotEngine {
    cfg: AppConfig,
    collection_guard: bool,
    collection_needs_main_menu: bool,
    popup: PopupBrain,
    ambiguous_popup_retry: Option<AmbiguousPopupRetry>,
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
    paused: bool,
    stopped: bool,
    /// 暂停状态下的单步请求：跑一轮决策后自动回到暂停（C# `RequestStep`）。
    step_once: bool,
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
    observation_sequence: u64,
    page_transition: PageTransition,
    navigation_events: Vec<NavigationEvent>,
    /// 上次 OCR 的时间（按 `ocr_interval_ms` 节流）。
    last_ocr_at: Option<Instant>,
    last_ocr_frame: Option<u64>,
    /// Pixels of the last successful, non-modal menu observation. A hash is
    /// only a prefilter; the periodic OCR bypass requires byte equality.
    static_ocr_pixels: Option<((u32, u32, u32), Vec<u8>)>,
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
    /// 上次关场时间（90s 重开冷却用）。
    match_last_end_at: Option<Instant>,
    /// G-match_id：当前对局 id（开赛时生成，关场时清掉；无对局为 `None`）。
    current_match_id: Option<String>,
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
    /// 输入活性探针（G10①）：上一轮归一化文字指纹。
    liveness_text: String,
    /// 同一指纹已持续的起始时刻。
    liveness_since: Option<Instant>,
    /// 同一画面期间已按过的键数（≥3 且 45s 一字不差 → 停机）。
    liveness_actions: u32,
    /// 输入活性探针是否已触发停机（G10①）。
    input_not_responding: bool,
    /// 本次停机的**原因**（人话，宿主消费一次后写进日志与「停止原因」）。
    ///
    /// 2026-12-05：探针触发时只置 `stopped`，日志与前端都没有一个字，
    /// 用户只看到「已停止」——面板上像是自己挂了。C# 那边是
    /// `InputNotRespondingException` + `Stats.LastError`，这里补回来：
    /// 三条停机路径（输入链路死 / 场次达标 / 场景判定完成）都留一句原因。
    stop_note: Option<String>,
    task_completed: bool,
    /// 连续异常次数（G32：指数退避 1s→8s；10 次升级触发 failure-dump 信号）。
    consecutive_errors: u32,
    /// 虚拟手柄提交失败计数与重建决策（G32：3 次失败重建，2 次重建失败放弃）。
    pad_rebuild: PadRebuildTracker,
    /// 连续 10 次异常升级时置位（契约 5，宿主消费后写盘）。
    failure_dump_requested: bool,
    /// ParkedBlindWatch（契约 4）：连续全黑帧计数（每次观察间隔 ≥1s 才算）。
    park_blind_count: u32,
    /// 上次黑帧观察时刻。
    park_last_seen_at: Option<Instant>,
    /// ParkedBlindWatch 触发时置位（契约 4，宿主消费后恢复）。
    park_restore_requested: bool,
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
    runtime_stale_since: Option<Instant>,
    runtime_stale_reported: bool,
    last_ocr_cost: Option<Duration>,
    last_full_ocr_cost: Option<Duration>,
    last_roi_ocr_cost: Option<Duration>,
    foreground_notice_confirm_this_tick: bool,
    timing_frame: Option<FrameTiming>,
    last_yolo_cost: Option<Duration>,
    /// PerfTrace 日志宿（任务 7）：宿主接线后，分段耗时经宿主日志通道
    /// 进内存环 + 文件日志；`None` 时仍走 `eprintln!`（单测 / 无宿主不断流）。
    perf_trace_sink: Option<PerfTraceSink>,
    step_metrics: StepMetrics,
    session_performance: Option<Arc<crate::session_perf::SessionPerformance>>,
    /// 上次见到 FullTime 的时刻（TitleGrace 赛后链 90s 档用）。
    last_fulltime_at: Option<Instant>,
    /// 上次见到 LeaguePage 的时刻（TitleGrace 3 分钟流程记忆用）。
    last_league_at: Option<Instant>,
    /// 教学控制器（G-教学：录制/复现；默认 Off，见 `teaching.rs`）。
    teaching: TeachingController,
    /// 连续平稳处于 InMatch + 球场绿的拍数（≥4 拍跳过 YOLO 并将 OCR 降频至 4s）。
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
    /// 上次同页无响应根因告警时刻（30s 节流）。
    last_stall_diag_at: Option<Instant>,
    /// 当前页面指纹起始时的视觉探针签名（区分“画面未更新”与“画面有变化但焦点未移/误点”）。
    liveness_visual_sig: Option<(u32, u32, u32, Option<usize>)>,
    /// 同页期间视觉探针是否发生过变化。
    liveness_visual_changed: bool,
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
        let mut teaching = TeachingController::new(classify_score as f32);
        teaching.apply_config(&cfg.learning);
        Self {
            cfg,
            collection_guard: false,
            collection_needs_main_menu: false,
            match_brain,
            popup: PopupBrain::new(),
            ambiguous_popup_retry: None,
            replay_popup_fast_waits: 0,
            confirm_pacing: ConfirmPacing::Ordinary,
            confirm_watch: None,
            next_input_at: None,
            confirmed_after_release: None,
            reconnect_watch: ReconnectWatch::new(),
            scenarios: Vec::new(),
            active: None,
            hotkey: HotkeyState::new(),
            paused: false,
            stopped: false,
            step_once: false,
            black_streak: 0,
            matches_done: 0,
            key_matches: 0,
            skipped_matches: 0,
            last_page: PageKind::Unknown,
            observation_sequence: 0,
            page_transition: PageTransition::default(),
            navigation_events: Vec::new(),
            last_ocr_at: None,
            last_ocr_frame: None,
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
            match_last_end_at: None,
            current_match_id: None,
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
            liveness_text: String::new(),
            liveness_since: None,
            liveness_actions: 0,
            input_not_responding: false,
            stop_note: None,
            task_completed: false,
            consecutive_errors: 0,
            pad_rebuild: PadRebuildTracker::new(),
            failure_dump_requested: false,
            park_blind_count: 0,
            park_last_seen_at: None,
            park_restore_requested: false,
            matches_baseline: 0,
            stats_matches_baseline: 0,
            stats_key_matches_baseline: 0,
            key_matches_baseline: 0,
            restart_request_pending: false,
            perf_last_log_at: None,
            runtime_ocr_log_at: None,
            runtime_raw_ocr: Vec::new(),
            runtime_stale_since: None,
            runtime_stale_reported: false,
            last_ocr_cost: None,
            last_full_ocr_cost: None,
            last_roi_ocr_cost: None,
            foreground_notice_confirm_this_tick: false,
            timing_frame: None,
            last_yolo_cost: None,
            perf_trace_sink: None,
            step_metrics: StepMetrics::default(),
            session_performance: None,
            last_fulltime_at: None,
            last_league_at: None,
            teaching,
            steady_in_match_streak: 0,
            steady_observation_skipped: false,
            diag_logs: Vec::new(),
            page_history: VecDeque::with_capacity(12),
            last_loop_diag_at: None,
            last_stall_diag_at: None,
            liveness_visual_sig: None,
            liveness_visual_changed: false,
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
                self.active = Some(i);
                self.page_transition.observation = None;
                self.hub_focus_waited = false;
                self.scenarios[i].reset();
                self.popup.reset();
                self.ambiguous_popup_retry = None;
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
    /// 区间非法时钳制，间隔下限 200ms 防同拍连按）。
    fn next_idle_tap_interval_ms(&mut self) -> u64 {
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

    // ---- 热键 / 暂停（Ctrl+T 语义走 v2_input::HotkeyState）----

    /// 主热键（默认 Ctrl+T）按下：运行中 → 暂停；暂停中 → 彻底停止。
    /// 调用方须先做「同一主键未松开不重复触发」的去抖（见 `HotkeyState` 文档）。
    fn clear_liveness(&mut self) {
        self.liveness_text.clear();
        self.liveness_since = None;
        self.liveness_actions = 0;
        self.liveness_visual_sig = None;
        self.liveness_visual_changed = false;
        self.last_stall_diag_at = None;
    }

    pub fn on_main_hotkey(&mut self) -> MainPressOutcome {
        match self.hotkey.on_main_press() {
            MainPressOutcome::Pause => {
                self.paused = true;
                self.refresh_ambiguous_popup_deadline();
                self.clear_liveness();
                MainPressOutcome::Pause
            }
            MainPressOutcome::Stop => {
                self.stopped = true;
                MainPressOutcome::Stop
            }
        }
    }

    /// 恢复热键按下：仅暂停中有效，成功恢复返回 `true`。
    pub fn on_resume_hotkey(&mut self) -> bool {
        if self.hotkey.on_resume_press() {
            self.paused = false;
            self.refresh_ambiguous_popup_deadline();
            self.clear_liveness();
            true
        } else {
            false
        }
    }

    /// 直接置暂停/恢复（GUI 按钮等非热键入口用）。
    pub fn set_paused(&mut self, on: bool) {
        if self.paused != on {
            self.refresh_ambiguous_popup_deadline();
        }
        self.paused = on;
        // N17/C20：同步热键状态机，否则 GUI 恢复后下一次 Ctrl+T 会直接 Stop 而非 Pause。
        self.hotkey.sync_paused(on);
        self.clear_liveness();
        if on {
            self.step_once = false;
        }
    }

    /// 是否处于暂停状态。
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// 是否已彻底停止（主热键在暂停中再按一次）。
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// 单步执行一拍（仅暂停状态有效）：下一轮 `tick` 跑一次决策后自动回到暂停。
    pub fn request_step(&mut self) {
        if self.paused {
            self.step_once = true;
        }
    }

    /// 复位运行状态（停止后重新开始用）：清停止/暂停/单步/黑帧 streak 与
    /// 各大脑内部状态（B10：同时复位 MatchBrain 与 PopupBrain）及比赛会话
    /// 与 IdleTap 节流状态；场次计数不清零（会话统计由调用方在新建引擎时起算）。
    /// 外部停机信号（`set_stop_flag`）不清除——那是宿主的句柄，不是会话状态。
    pub fn reset_session(&mut self) {
        self.page_transition.capture_not_before = None;
        self.end_daily_session();
        self.last_ocr_at = None;
        self.last_ocr_frame = None;
        self.static_ocr_pixels = None;
        self.pending_ui_refresh = false;
        self.timing_frame = None;
        self.page_transition.trace = None;
        self.replay_popup_fast_waits = 0;
        self.confirm_pacing = ConfirmPacing::Ordinary;
        self.confirm_watch = None;
        self.confirmed_after_release = None;
        self.hub_focus_waited = false;
        self.last_ocr_attempt_at = None;
        self.last_match_wake_cue = None;
        self.last_match_wake_edge = None;
        self.last_words.clear();
        self.last_detect_frame = None;
        self.last_detects.clear();
        self.runtime_ocr_log_at = None;
        self.runtime_raw_ocr.clear();
        self.runtime_stale_since = None;
        self.runtime_stale_reported = false;
        self.last_page = PageKind::Unknown;
        self.page_transition.observation = None;
        self.navigation_events.clear();
        self.finished_match = None;
        self.stats_matches_baseline = self.matches_done;
        self.stats_key_matches_baseline = self.key_matches;
        self.hotkey = HotkeyState::new();
        self.paused = false;
        self.stopped = false;
        self.task_completed = false;
        self.step_once = false;
        self.black_streak = 0;
        self.popup.reset();
        self.ambiguous_popup_retry = None;
        self.match_brain.reset();
        self.reconnect_watch.reset();
        self.reset_match_session();
        self.last_idle_tap_at = None;
        self.idle_tap_next_interval_ms = 0;
        self.title_grace.reset();
        self.liveness_text.clear();
        self.liveness_since = None;
        self.liveness_actions = 0;
        self.liveness_visual_sig = None;
        self.liveness_visual_changed = false;
        self.steady_in_match_streak = 0;
        self.diag_logs.clear();
        self.page_history.clear();
        self.last_loop_diag_at = None;
        self.last_stall_diag_at = None;
        self.input_not_responding = false;
        self.stop_note = None;
        self.consecutive_errors = 0;
        self.ocr_stale_failures = 0;
        self.failure_dump_requested = false;
        self.park_blind_count = 0;
        self.park_last_seen_at = None;
        self.park_restore_requested = false;
        self.restart_request_pending = false;
        self.maxed_count = 0;
        self.last_maxed_at = None;
        self.stats_session_start = None;
        self.last_fulltime_at = None;
        self.last_league_at = None;
        self.pad_rebuild = PadRebuildTracker::new();
        // G05：新会话的场次基线 = 当前累计（`reset_session` 不清场次计数）。
        self.matches_baseline = self.matches_done;
        self.key_matches_baseline = self.key_matches;
    }

    /// 连续全黑帧计数（测试与诊断用）。
    #[must_use]
    pub const fn black_frame_streak(&self) -> u32 {
        self.black_streak
    }

    // ---- 场次记账（只在引擎里做）----

    /// 一场比赛完成（由 `MatchBrain` 的完赛信号调用，场景不直接改计数）。
    /// 随后调当前场景的 `check_match_stop` 做场次停止判定：
    /// 总场次 / 关键场次任一达标，引擎直接停机（与下一轮
    /// `poll_side_channels` 读 `should_stop` 是同一结果，只是更早一拍）。
    pub fn note_match_done(&mut self, key_match: bool) {
        self.matches_done += 1;
        if key_match {
            self.key_matches += 1;
        }
        if let Some(i) = self.active {
            // G05：接力后用差值比较（基线在 `set_active` / `reset_session` 记）。
            let m = self.matches_done.saturating_sub(self.matches_baseline) as i32;
            let k = self.key_matches.saturating_sub(self.key_matches_baseline) as i32;
            let cfg = self.cfg.clone();
            if self.scenarios[i].check_match_stop(m, k, &cfg) {
                self.stopped = true;
                self.task_completed = true;
                // 场次达标：优先用场景给的详细原因（几场 / 哪一项达标），
                // 场景没给就报一句带数字的通用原因，不再静默停机。
                self.stop_note = Some(
                    self.scenarios[i]
                        .stop_reason()
                        .unwrap_or_else(|| format!("已完成 {m} 场（关键 {k} 场），达到设定的场次上限，自动停止挂机")),
                );
            }
        }
    }

    /// 跳过一场普通比赛（只打关键比赛模式下重启游戏放弃的那场）。
    pub fn note_match_skipped(&mut self) {
        self.skipped_matches += 1;
    }

    /// 已完成场次。
    #[must_use]
    /// 最近一次分类出的游戏画面的中文名（H5 预览芯片用）。
    pub fn last_page_label(&self) -> &'static str {
        self.last_page.describe()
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

    /// G-教学：设置轨迹目录（宿主传 `data_dir/traces`；未设置时
    /// 录制/复现不可用，控制器记日志并回 Off）。
    pub fn set_teaching_data_dir(&mut self, dir: &Path) {
        self.teaching.set_data_dir(dir);
    }

    /// G-教学：脏轨迹落盘（宿主在工作循环结束时调；C# 停机时 `Flush` 同款）。
    pub fn flush_teaching(&mut self) {
        self.teaching.flush();
    }

    /// G-教学：设置游戏窗口是否前台（宿主每拍同步；非前台时不录新键）。
    pub fn set_teaching_foreground(&mut self, foreground: bool) {
        self.teaching.set_game_foreground(foreground);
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
            self.steady_in_match_streak = 0;
            self.page_history.clear();
            if self.match_active {
                self.note_match_skipped();
            }
            self.reset_match_session();
            self.match_brain.reset();
            self.popup.reset();
            self.ambiguous_popup_retry = None;
            self.reconnect_watch.reset();
            self.title_grace.reset();
            self.last_fulltime_at = None;
            self.last_league_at = None;
        }
        if let Some(i) = self.active {
            self.scenarios[i].on_restarted(restarted);
        }
    }

    /// 取走 ParkedBlindWatch 恢复请求（契约 4）：连续 3 帧全黑且每次观察
    /// 间隔 ≥1s 时返回 `true` 并消费一次。
    pub fn take_park_restore_request(&mut self) -> bool {
        std::mem::replace(&mut self.park_restore_requested, false)
    }

    /// 取走 failure-dump 请求（契约 5）：连续 10 次异常升级时返回 `true` 并消费一次。
    pub fn take_failure_dump_request(&mut self) -> bool {
        std::mem::replace(&mut self.failure_dump_requested, false)
    }

    /// 取走本次停机的原因（消费一次）。宿主在观察到 `is_stopped()` 变真时
    /// 读一次，写进运行日志与前端「停止原因」。`None` = 用户自己按了停止，
    /// 或没有任何需要解释的原因。
    pub fn task_completed(&self) -> bool {
        self.task_completed
    }

    /// 取走本次停机原因（仅消费一次）。
    pub fn take_stop_note(&mut self) -> Option<String> {
        self.stop_note.take()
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
    /// MyLeague/AiLadder/Weekly、Learning.CollectSuspicious/ThrottleSeconds/
    /// Teaching*（G-教学：模式/阈值/轨迹名即时生效，Replay 读盘）、
    /// YOLO `classify_score`（G38，教学签名阈值随之同步）。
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
        // G-教学：教学配置热更新（模式切换时读盘/开新轨迹，见
        // `TeachingController::apply_config`）。
        self.teaching.apply_config(&cfg.learning);
        self.cfg.learning.teaching_enabled = cfg.learning.teaching_enabled;
        self.cfg.learning.teaching_mode = cfg.learning.teaching_mode.clone();
        self.cfg.learning.teaching_trace_name = cfg.learning.teaching_trace_name.clone();
        self.cfg.learning.teaching_similarity = cfg.learning.teaching_similarity;
        self.cfg.learning.teaching_max_misses = cfg.learning.teaching_max_misses;
        report.applied.push("learning".to_string());
        self.match_brain
            .set_min_score(cfg.yolo.classify_score as f32);
        self.teaching.set_min_score(cfg.yolo.classify_score as f32);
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

    // ---- M2 遗留边信道（M3 接线）----

    /// 每轮 `run_step` 后由宿主调一次：读当前场景的边信道钩子并应用。
    ///
    /// 顺序：接力优先（B2：`take_handoff` 有值且目标存在 → `set_active` 切场景，
    /// 本轮不触发停机——周活动刷完同时置接力与停机时，接力必须先生效；
    /// 找不到 id 则只报 `handoff_unknown`，不崩，再落到停机处理）；
    /// 停机（`should_stop` 为真 → `stopped = true`）；重启请求只消费，
    /// **不回调** `on_restarted(false)`（B5：真重启尚未接入，假失败回调会烧掉
    /// OnlyKeyMatches 的熔断额度；回调只在真实重启尝试失败时才应发生，
    /// 由接线真重启的宿主发）。
    /// 不改 `tick` / `run_step` 的既有派发顺序。
    #[must_use]
    pub fn poll_side_channels(&mut self) -> SideChannelOutcome {
        // G-教学：教学日志先读（无活跃场景时也排出，不随 early return 丢）。
        let mut out = SideChannelOutcome {
            logs: self.teaching.take_pending_logs(),
            navigation: std::mem::take(&mut self.navigation_events),
            ..Default::default()
        };
        out.logs.extend(std::mem::take(&mut self.diag_logs));
        let Some(i) = self.active else {
            return out;
        };
        // 信号一次性读出来（take_* 会消费），再应用，避免借用冲突。
        // 日志与满级增量先读：接力/停机分支会提前 return，晚读就丢了。
        out.logs.extend(self.scenarios[i].take_pending_logs());
        let maxed_delta = self.scenarios[i].take_maxed_delta();
        self.maxed_count = self.maxed_count.saturating_add(maxed_delta);
        let stop = self.scenarios[i].should_stop();
        let handoff = self.scenarios[i].take_handoff();
        let restart = self.scenarios[i].take_restart_request();
        if let Some(target) = handoff {
            if self.set_active(&target) {
                out.handoff_switched = Some(target);
                // 接力成功：停机信号属于旧场景，本轮丢弃；重启请求照常消费。
                if restart {
                    out.restart_requested = true;
                }
                return out;
            }
            out.handoff_unknown = Some(target);
        }
        if stop {
            self.stopped = true;
            self.task_completed |= self.scenarios[i].goal_completed()
                || self.scenarios[i].stop_reason().as_deref()
                == Some(crate::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON);
            out.stop_requested = true;
            self.stop_note = Some(
                self.scenarios[i]
                    .stop_reason()
                    .unwrap_or_else(|| if self.task_completed {
                        "已确认达成场景目标，自动停止挂机".to_string()
                    } else {
                        "场景请求停止，未提供具体原因；任务完成状态未确认".to_string()
                    }),
            );
            if restart {
                out.restart_requested = true;
            }
            return out;
        }
        if restart {
            self.restart_request_pending = true;
            out.restart_requested = true;
        }
        out
    }

    // ---- 比赛会话跟踪（B3，C# `MatchSessionTracker` 最小移植）----

    /// 当前是否在比赛中（会话跟踪器口径，测试与诊断用）。
    #[must_use]
    pub fn match_active(&self) -> bool {
        self.match_active
    }

    /// MatchBrain 当前连续同界面帧数（测试与诊断用）。
    #[must_use]
    pub fn match_brain_screen_streak(&self) -> u32 {
        self.match_brain.screen_streak()
    }

    /// 测试/诊断钩子：把当前比赛会话的开始与最后见比赛画面的时刻拨到
    /// `secs_ago` 秒前（模拟一场已打了一段时间的比赛；无会话时新建一个）。
    pub fn force_match_started_secs_ago(&mut self, secs_ago: u64) {
        let at = Instant::now()
            .checked_sub(Duration::from_secs(secs_ago))
            .unwrap_or_else(Instant::now);
        self.match_active = true;
        self.match_started_at = Some(at);
        self.match_last_in_match_at = Some(at);
    }

    /// 清掉比赛会话的全部状态（复位/切场景时调）。
    /// G-match_id：进行中的对局 id 随会话丢弃（未关场，无记录）；
    /// 已关场待取走的 `finished_match` 不清（宿主每拍取走，窗口 <1 拍，
    /// 切场景同拍关场也不丢）。
    fn reset_match_session(&mut self) {
        self.match_active = false;
        self.match_started_at = None;
        self.match_last_in_match_at = None;
        self.match_saw_key = false;
        self.match_need_menu = false;
        self.match_need_menu_since = None;
        self.match_last_end_at = None;
        self.current_match_id = None;
        self.match_started_at_wall = None;
        self.match_last_timeout_cause = None;
    }

    /// 当前对局 id（无对局为 `None`；宿主每拍写回 `BotStatus` 与日志默认）。
    #[must_use]
    pub fn current_match_id(&self) -> Option<&str> {
        self.current_match_id.as_deref()
    }

    /// 取走刚可信关场的对局记录（宿主归档 + 最近对局；无记录为 `None`）。
    pub fn take_finished_match(&mut self) -> Option<FinishedMatch> {
        self.finished_match.take()
    }

    /// 每轮观察一次当前界面，维护比赛会话（C# `MatchSessionTracker.Observe`
    /// 的语义，见各分支注释）：首次 InMatch = 开赛，但受「须先见菜单」门
    /// （关场后 5 分钟内没回菜单不开新场）与 90s 重开冷却约束——结算链里的
    /// 比赛帧不会反复计数；开赛时记 `matches_started` + 一行开赛日志
    /// （P2-9，C# `MatchPlay` 的 `[{module}] 比赛开始` 同款；微信动态推送
    /// 本身仍未移植，由通知侧按 `matches_started` 接线）；FullTime（权威）/
    /// 回到菜单（可信，需本场已打 ≥60s 防进球 CG 误判）= 一场结束：记账 +
    /// 调当前场景的 `on_match_ended`；连续 5 分钟无比赛特征 = 超时收尾：
    /// 只关会话、**不计场次**、不调 `on_match_ended`（C# `EndedTrusted=false`
    /// 同款），但记下收尾原因 `MatchTimeoutCause`（P2-8：卡住/未开赛 vs
    /// 检测丢失）。
    ///
    /// “回到菜单”的 LeaguePage 分支只认当前场景 `is_at_menu` 的认领
    /// （P1-4，C# `MarkAtMenu` 同款：AI 天梯只在组别主页/分类选择页调）；
    /// 场景不认领时 LeaguePage 帧不清门、不关场。MatchHub/MainMenu 是
    /// 无歧义的菜单页，仍由引擎直接认。
    fn observe_match_session(&mut self, page: PageKind, obs: &Observation) {
        let now = Instant::now();
        // G16：TitleGrace 的流程记忆时刻（FullTime → 90s 档；LeaguePage → 3 分钟记忆）。
        if page == PageKind::FullTime {
            self.last_fulltime_at = Some(now);
        }
        if page == PageKind::LeaguePage {
            self.last_league_at = Some(now);
        }
        if page == PageKind::KeyMatchDialog
            || obs.contains_joined("关键比赛")
            || obs.contains_joined("重要比赛")
        {
            self.match_saw_key = true;
        }
        // P1-4：LeaguePage 是否算“回到菜单”，只由当前场景的 `is_at_menu`
        // 认领（C# `MarkAtMenu` 同款）。旧的“含前往比赛/下个赛季即主页”
        // 词路已撤掉：对方阵容页同样印着“前往比赛”，词路分不清主页与阵容页。
        let scenario_at_menu = self
            .active
            .is_some_and(|i| self.scenarios[i].is_at_menu(obs));
        let at_menu = matches!(page, PageKind::MatchHub | PageKind::MainMenu)
            || (page == PageKind::LeaguePage && scenario_at_menu);
        if at_menu {
            self.match_need_menu = false;
        }
        if page == PageKind::InMatch {
            if !self.match_active {
                if self.match_need_menu {
                    if let Some(since) = self.match_need_menu_since {
                        if now.duration_since(since) < MATCH_MENU_GATE_MAX_WAIT {
                            return;
                        }
                    }
                }
                if let Some(last_end) = self.match_last_end_at {
                    if now.duration_since(last_end) < MATCH_RESTART_COOLDOWN {
                        return;
                    }
                }
                self.match_active = true;
                self.match_started_at = Some(now);
                // G-match_id：确认开赛即生成对局 id（贯穿本场日志/统计/
                // 最近对局，关场归档）。
                self.match_seq += 1;
                self.current_match_id = Some(format_match_id(SystemTime::now(), self.match_seq));
                self.match_started_at_wall = Some(SystemTime::now());
                // P2-9：开赛事件——计数恰好 +1（通知侧按它认开赛），并记一行
                // 开赛日志（C# `MatchPlay` 的 `[{module}] 比赛开始` 同款）。
                self.matches_started += 1;
                eprintln!(
                    "{}",
                    Self::match_started_line(
                        self.current_match_id.as_deref().unwrap_or(""),
                        self.matches_started,
                        self.active.map(|i| self.scenarios[i].id()).unwrap_or(""),
                    )
                );
                if let Some(i) = self.active {
                    self.scenarios[i].on_match_started();
                }
            }
            self.match_last_in_match_at = Some(now);
            return;
        }
        if !self.match_active {
            return;
        }
        let match_over = page == PageKind::FullTime;
        let mut back_to_menus = at_menu;
        let timed_out = self
            .match_last_in_match_at
            .is_some_and(|t| now.duration_since(t) >= MATCH_NO_FEATURE_TIMEOUT);
        if back_to_menus && !timed_out {
            if let Some(started) = self.match_started_at {
                if now.duration_since(started) < MATCH_MENU_CLOSE_MIN_DURATION {
                    back_to_menus = false;
                }
            }
        }
        if !(match_over || back_to_menus || timed_out) {
            return;
        }
        let trusted = match_over || back_to_menus;
        let was_key = self.match_saw_key;
        // G-match_id：关场前先快照开赛信息（超时关场也清 id，但不产生记录）。
        let closing_id = self.current_match_id.clone();
        let closing_started_wall = self.match_started_at_wall;
        let closing_started = self.match_started_at;
        self.match_active = false;
        self.match_need_menu = !back_to_menus;
        self.match_need_menu_since = self.match_need_menu.then_some(now);
        self.match_last_end_at = Some(now);
        self.match_started_at = None;
        self.match_saw_key = false;
        self.current_match_id = None;
        self.match_started_at_wall = None;
        if !trusted {
            // P2-8：超时收尾分原因——本场“见过比赛画面的跨度”≥60s 且之后
            // 5 分钟全无 = 检测丢失；跨度 <60s = 开赛后整个窗口再没见过
            // 比赛画面，疑似单帧误判开场/卡住。只记原因与日志，不计场次
            // （C# `EndedTrusted=false` 同款）。
            let seen_span_secs = match (closing_started, self.match_last_in_match_at) {
                (Some(started), Some(last)) => last
                    .checked_duration_since(started)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                _ => 0,
            };
            let cause = if seen_span_secs >= MATCH_MENU_CLOSE_MIN_DURATION.as_secs() {
                MatchTimeoutCause::DetectionLost
            } else {
                MatchTimeoutCause::Stuck
            };
            self.match_last_timeout_cause = Some(cause);
            eprintln!(
                "{}",
                Self::match_timeout_line(
                    cause,
                    closing_id.as_deref().unwrap_or(""),
                    seen_span_secs,
                )
            );
            return;
        }
        if let (Some(id), Some(started_wall), Some(started)) =
            (closing_id, closing_started_wall, closing_started)
        {
            self.finished_match = Some(FinishedMatch {
                match_id: id,
                scenario: self
                    .active
                    .map(|i| self.scenarios[i].id().to_string())
                    .unwrap_or_default(),
                started_at: started_wall,
                ended_at: SystemTime::now(),
                duration_secs: now.duration_since(started).as_secs(),
                key_match: was_key,
            });
        }
        self.note_match_done(was_key);
        if let Some(i) = self.active {
            let cfg = self.cfg.clone();
            self.scenarios[i].on_match_ended(&cfg);
        }
    }

    // ---- 纯决策：派发 ----

    /// 一轮决策：按「弹窗（专属页除外）> 场景 > MatchBrain > IdleTap」派发。
    /// 纯函数（不碰手柄、不做 I/O），便于离线单测。
    /// 每轮先做比赛会话观察（B3）：终场记账不依赖派发走到哪一支。
    pub fn tick(&mut self, obs: &Observation) -> BotAction {
        self.tick_with_fragment_reread(obs, true, &mut |_| None)
    }

    fn foreground_notice_ocr_due(&self, mostly_black: bool, now: Instant) -> bool {
        !self.paused && !mostly_black && self.popup.foreground_notice_pending()
            && self.last_ocr_attempt_at.is_none_or(|at|
                now.saturating_duration_since(at) >= Duration::from_millis(VERIFIED_POPUP_RECHECK_MS))
    }

    fn refresh_ambiguous_popup_deadline(&mut self) {
        self.popup.refresh_foreground_notice_timeout();
        if let Some(retry) = &mut self.ambiguous_popup_retry {
            retry.since = Instant::now();
        }
    }

    fn stop_for_ambiguous_popup(&mut self) -> BotAction {
        self.ambiguous_popup_retry = None;
        self.stopped = true;
        self.stop_note = Some(AMBIGUOUS_POPUP_NOTE.into());
        self.diag_logs.push(format!("[弹窗保护] {AMBIGUOUS_POPUP_NOTE}"));
        self.failure_dump_requested = true;
        BotAction::Nothing
    }

    fn ambiguous_popup_deadline_left(&self) -> Option<Duration> {
        if self.paused {
            return None;
        }
        self.ambiguous_popup_retry.as_ref().map(|retry| {
            AMBIGUOUS_POPUP_TIMEOUT.saturating_sub(retry.since.elapsed())
        })
    }

    fn unresolved_popup_wait(&mut self) -> BotAction {
        if !self.paused && self.ambiguous_popup_retry.as_ref().is_some_and(|retry| {
            retry.since.elapsed() >= AMBIGUOUS_POPUP_TIMEOUT
                || retry.fresh_reads > AMBIGUOUS_POPUP_RETRIES
        }) {
            return self.stop_for_ambiguous_popup();
        }
        BotAction::Wait(MULTI_BUTTON_WAIT_MS)
    }

    fn guard_ambiguous_popup(&mut self, obs: &Observation, fresh_ocr: bool) -> Option<BotAction> {
        if self.ambiguous_popup_retry.is_none() {
            if !obs.probes.unlabelled_popup_button {
                return None;
            }
            self.popup.clear_regular_dialog();
            self.ambiguous_popup_retry = Some(AmbiguousPopupRetry {
                since: Instant::now(), forced_reads: 0, fresh_reads: 0, fast_waits: 0,
            });
        } else if fresh_ocr && PopupBrain::has_verified_choices(obs) {
            self.ambiguous_popup_retry = None;
            return Some(self.popup.decide(obs));
        }
        // A frame that temporarily loses the whole button row (or stops
        // showing its sibling highlight) is not proof of a true single button.
        if let Some(retry) = &mut self.ambiguous_popup_retry {
            if fresh_ocr && !self.paused {
                retry.fresh_reads += 1;
            }
        }
        let wait = self.unresolved_popup_wait();
        if wait == BotAction::Wait(MULTI_BUTTON_WAIT_MS) && self.match_popup_fast_context() {
            if let Some(retry) = &mut self.ambiguous_popup_retry {
                if retry.fast_waits < MATCH_POPUP_FAST_RECHECKS {
                    retry.fast_waits += 1;
                    return Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
                }
            }
        }
        Some(wait)
    }

    fn match_popup_fast_context(&self) -> bool {
        !self.match_brain.login_recovery()
            && (self.match_active() || self.match_brain.in_settlement_chain()
                || self.match_brain.in_match_recently())
    }

    fn watch_verified_popup_confirm(&mut self, action: BotAction) -> BotAction {
        if action.is_confirm() && action.wait_ms() == ORDINARY_CONFIRM_WAIT_MS {
            self.confirm_pacing = ConfirmPacing::VerifiedReplay;
            return action.with_wait(VERIFIED_POPUP_RECHECK_MS);
        }
        action
    }

    // Replay modal waits run after reconnect arbitration. The cutscene
    // wait uses the same evaluator before any scenario/session step.
    fn wait_after_popup_confirm(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> Option<BotAction> {
        self.confirm_observation_wait(ConfirmPacing::VerifiedReplay, page, obs, fresh_ocr, Instant::now())
    }

    fn confirm_observation_wait(
        &mut self, policy: ConfirmPacing, page: PageKind,
        obs: &Observation, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        let watch = self.confirm_watch.filter(|watch| watch.policy == policy)?;
        let remaining = watch.expires.saturating_duration_since(now);
        if remaining.is_zero() || self.remembered_match_destination(page, obs, fresh_ocr) {
            self.confirm_watch = None;
            return None;
        }
        Some(BotAction::Wait(policy.recheck_ms().min(remaining.as_millis() as u64 + 1)))
    }

    fn confirmed_match_destination(page: PageKind, obs: &Observation, fresh_ocr: bool) -> bool {
        if !fresh_ocr || obs.evidence_stale || obs.mostly_black
            || obs.probes.unlabelled_popup_button || !obs.popup_buttons.is_empty()
        {
            return false;
        }
        let positive_destination = match page {
            PageKind::InMatch => obs.probes.pitch_like && crate::match_brain::has_live_match_hud(obs),
            PageKind::FullTime => crate::match_brain::is_settlement_evidence(obs),
            _ => false,
        };
        positive_destination && !crate::match_brain::is_replay_cutscene(obs)
            && !crate::match_brain::is_skip_overlay(obs)
    }

    fn remembered_match_destination(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> bool {
        // The same capture key is required even when the text was already read
        // during the mandatory input gap. Changed/invalid pixels never inherit it.
        let exact_read = self.confirmed_after_release.is_some()
            && self.confirmed_after_release == self.last_ocr_frame;
        let confirmed = Self::confirmed_match_destination(page, obs, fresh_ocr || exact_read);
        self.confirmed_after_release = if confirmed { self.last_ocr_frame } else { None };
        confirmed
    }

    fn input_gap_left(&self, now: Instant) -> Duration {
        self.next_input_at.map_or(Duration::ZERO, |ready| ready.saturating_duration_since(now))
    }

    fn gap_observation_wait(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        let gap = self.input_gap_left(now);
        if gap.is_zero() {
            self.next_input_at = None;
            return None;
        }
        if self.confirm_watch.is_some() {
            let obs = frame_page.obs;
            self.remembered_match_destination(frame_page.get(&self.match_brain), obs, fresh_ocr);
        }
        Some(BotAction::Wait(CUTSCENE_RECHECK_MS.min(gap.as_millis() as u64 + 1)))
    }

    fn can_watch_cutscene_confirm(
        &self, page: PageKind, obs: &Observation, action: &BotAction,
    ) -> bool {
        action.is_confirm() && action.wait_ms() == CUTSCENE_CONFIRM_WAIT_MS
            && matches!(page, PageKind::InMatch | PageKind::HasConfirm | PageKind::Unknown)
            && self.match_popup_fast_context()
            && !obs.evidence_stale && !obs.mostly_black
            && !obs.probes.unlabelled_popup_button && obs.popup_buttons.len() < 2
            && !crate::match_brain::is_game_settings_dialog(obs)
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_login_reward_overlay(obs)
            && (crate::match_brain::is_replay_cutscene(obs) || crate::match_brain::is_skip_overlay(obs))
    }

    /// In an already active match, a clear skip/continue needs only the current
    /// frame. An unclassified pitch transition may try A through the same
    /// existing post-release watch, never through a queued series of presses.
    fn fast_match_transition_confirm(
        &mut self, page: PageKind, obs: &Observation, fresh_ocr: bool,
    ) -> Option<BotAction> {
        use crate::match_brain::{
            has_live_match_hud, is_difficulty_choice, is_game_settings_dialog,
            is_login_reward_overlay, is_settlement_evidence,
            UNKNOWN_CUTSCENE_MAX_WORDS,
        };

        if !fresh_ocr
            || !self.match_active()
            || !self.match_brain.in_match_recently()
            || self.match_brain.in_settlement_chain()
            || self.match_brain.login_recovery()
            || !matches!(page, PageKind::InMatch | PageKind::Unknown | PageKind::HasConfirm)
            || obs.evidence_stale || obs.mostly_black
            || obs.probes.unlabelled_popup_button
            || has_live_match_hud(obs)
            || self.ambiguous_popup_retry.is_some()
            || self.match_brain.replay_button_count(obs) >= 2
            || obs.popup_buttons.iter().any(|button| !button.is_confirm)
            || is_difficulty_choice(obs) || is_game_settings_dialog(obs)
            || is_login_reward_overlay(obs) || is_settlement_evidence(obs)
            || obs.contains_any(&[
                "跳过比赛", "取消", "退出", "放弃", "重新开始", "付款", "购买", "领取",
                "skip match", "cancel", "quit match", "restart match",
            ])
        {
            return None;
        }

        let replay_title = obs.contains_any(&["进球回放", "精彩回放", "比赛回放"]);
        let clear_prompt = obs.words.iter().chain(obs.merged_words().iter()).any(|word| {
            if word.y + word.h * 0.5 < 0.68 {
                return false;
            }
            let token = crate::ocr_norm::normalize_text(&word.text).to_ascii_lowercase();
            matches!(token.as_str(), "跳过" | "skip" | "按任意键")
                || ((replay_title || obs.probes.pitch_like) && matches!(
                    token.as_str(), "继续" | "继续比赛" | "点击继续" | "continue"
                ))
        }) || (replay_title && obs.popup_buttons.iter().any(|button| {
            matches!(button.label.as_str(), "继续" | "确认" | "确定" | "確定" | "ok" | "confirm")
        }));
        let unknown_pitch_transition = page == PageKind::Unknown
            && obs.probes.pitch_like && !obs.probes.mostly_light_page
            && !obs.probes.dialog_panel_on_black
            && self.match_brain.replay_button_count(obs) == 0
            && (1..=UNKNOWN_CUTSCENE_MAX_WORDS).contains(&obs.word_count());
        if !clear_prompt && !unknown_pitch_transition {
            return None;
        }

        self.title_grace.clear();
        self.confirm_pacing = ConfirmPacing::Cutscene;
        Some(BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS))
    }

    fn cutscene_observation_wait(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool, now: Instant,
    ) -> Option<BotAction> {
        // Avoid classifying every tick just to discover no watch is armed.
        self.confirm_watch.filter(|watch| watch.policy == ConfirmPacing::Cutscene)?;
        self.confirm_observation_wait(
            ConfirmPacing::Cutscene, frame_page.get(&self.match_brain), frame_page.obs, fresh_ocr, now,
        )
    }

    fn tick_with_fragment_reread(
        &mut self, obs: &Observation, fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        self.tick_frame(&FramePage::new(obs), fresh_ocr, reread)
    }

    fn tick_frame(
        &mut self, frame_page: &FramePage<'_>, fresh_ocr: bool,
        reread: &mut crate::scenario::FragmentReread<'_>,
    ) -> BotAction {
        let obs = frame_page.obs;
        self.confirm_pacing = ConfirmPacing::Ordinary;
        self.foreground_notice_confirm_this_tick = false;
        if self.stopped {
            // G12：停止时每日统计 end_session 落盘（幂等：无会话时只刷盘）。
            self.end_daily_session();
            return BotAction::Nothing;
        }
        if self.paused && !self.step_once {
            return BotAction::Nothing;
        }
        let notice_now = Instant::now();
        if !self.paused && self.popup.foreground_notice_expired(notice_now)
            && !self.popup.give_foreground_progress_a_final_observation(obs, fresh_ocr, notice_now)
        {
            let note = "前景弹窗在保护时限内未能确认已关闭或换页，已停止；未继续盲按确认或返回";
            self.stopped = true;
            self.stop_note = Some(note.into());
            self.diag_logs.push(format!("[弹窗保护] {note}"));
            self.failure_dump_requested = true;
            return BotAction::Nothing;
        }
        // During this window the engine may observe, but must not move any
        // scenario/session state or retry A until the new destination is proven.
        let now = Instant::now();
        if let Some(wait) = self.gap_observation_wait(frame_page, fresh_ocr, now)
            .or_else(|| self.cutscene_observation_wait(frame_page, fresh_ocr, now))
        {
            if self.paused { self.step_once = false; }
            return wait;
        }
        // 不把旧词块/检测与新像素混用。等当前帧完成推理后，才让场景推进
        // 状态或消费队列（仅在 execute 丢弃按键会让状态机误认为已执行）。
        if obs.evidence_stale && !obs.mostly_black {
            if self.ambiguous_popup_retry.is_some() {
                return self.unresolved_popup_wait();
            }
            return BotAction::Wait(100);
        }
        if self.paused {
            // 单步：消费掉请求，跑一轮决策，本轮结束后仍处于暂停。
            self.step_once = false;
        }

        // 黑帧门控：捕获全黑时不识别不按键（单帧黑只是过场闪黑）。
        if obs.mostly_black {
            // An actual black transition belongs to the capture recovery
            // path; it doesn't consume any ambiguity retries.
            self.refresh_ambiguous_popup_deadline();
            self.black_streak += 1;
            // 契约 4 ParkedBlindWatch：连续 3 帧全黑且每次观察间隔 ≥1s
            // → 置恢复请求（宿主消费后恢复游戏窗口）；200ms 常态节拍下
            // 间隔 <1s，计数恒为 1，不会误触发。
            let now = Instant::now();
            let gap_ok = self
                .park_last_seen_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1));
            self.park_last_seen_at = Some(now);
            if gap_ok {
                self.park_blind_count += 1;
            } else {
                self.park_blind_count = 1;
            }
            if self.park_blind_count >= 3 {
                self.park_restore_requested = true;
                self.park_blind_count = 0;
            }
            return if self.black_streak >= BLACK_STREAK_SUSTAINED {
                BotAction::Wait(1000)
            } else {
                BotAction::Wait(350)
            };
        }
        self.black_streak = 0;
        self.park_blind_count = 0;
        self.park_last_seen_at = None;

        // G08：自家窗口遮挡游戏画面时整帧丢弃，本拍什么都不做。
        if looks_like_own_gui(obs) {
            self.refresh_ambiguous_popup_deadline();
            return BotAction::Nothing;
        }

        // 比赛会话跟踪：开赛/终场/超时判定 + 场次记账（B3），与派发无关。
        // G01：分类走带探针的入口。
        let page = frame_page.get(&self.match_brain);
        if !matches!(page, PageKind::Unknown | PageKind::Black | PageKind::HasConfirm)
            && !obs.probes.dialog_panel_on_black
        {
            self.popup.clear_regular_dialog();
        }
        self.last_page = page;
        if page == PageKind::InMatch && obs.probes.pitch_like && !obs.probes.mostly_light_page {
            self.steady_in_match_streak = self.steady_in_match_streak.saturating_add(1);
        } else {
            self.steady_in_match_streak = 0;
        }
        self.record_page_history(page);
        self.match_brain.observe_page(page, obs);
        self.observe_match_session(page, obs);

        // G15①：比赛中满级提示（OCR 含“满级”+ 60s 节流 → maxed_count）。
        if page == PageKind::InMatch && obs.contains_joined("满级") {
            let now = Instant::now();
            if self
                .last_maxed_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(60))
            {
                self.maxed_count += 1;
                self.last_maxed_at = Some(now);
            }
        }

        // G10① 输入活性探针：同一屏文字 45s 一字不差且期间按过 ≥3 次键 →
        // 停机（`InputNotResponding`）。20s 起先输出根因告警区分「画面未更新」与「焦点未移动」。
        if page == PageKind::InMatch {
            self.clear_liveness();
        } else if !self.stopped && !self.cfg.dry_run {
            let visual_sig = (
                obs.probes.corner_content_share.to_bits(),
                obs.probes.light_share.to_bits(),
                obs.probes.blue_share.to_bits(),
                obs.focused_hub_slot,
            );
            // O1：归一串走 Observation 的每帧缓存，不再每拍重拼重归一。
            let fp = obs.normalized_joined();
            if fp.chars().count() >= 12 {
                if fp == self.liveness_text {
                    if self.liveness_visual_sig.is_some_and(|s| s != visual_sig) {
                        self.liveness_visual_changed = true;
                    }
                    if let Some(since) = self.liveness_since {
                        let elapsed = since.elapsed();
                        if elapsed >= Duration::from_secs(20)
                            && self.liveness_actions >= 3
                            && self
                                .last_stall_diag_at
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                        {
                            self.last_stall_diag_at = Some(Instant::now());
                            let scenario = self.active.map(|i| self.scenarios[i].id()).unwrap_or("-");
                            let evidence = stall_observation(page, self.liveness_actions, elapsed, self.liveness_visual_changed);
                            self.diag_logs.push(format!(
                                "[进度告警] {evidence} 原因未确认（模块={scenario}）"
                            ));
                        }
                        if elapsed >= Duration::from_secs(45) && self.liveness_actions >= 3
                        {
                            self.input_not_responding = true;
                            self.stopped = true;
                            let evidence = stall_observation(page, self.liveness_actions, elapsed, self.liveness_visual_changed);
                            self.stop_note = Some(format!("{INPUT_DEAD_NOTE} 观测：{evidence}"));
                            return BotAction::Nothing;
                        }
                    }
                } else {
                    self.liveness_text = fp.to_string();
                    self.liveness_since = Some(Instant::now());
                    self.liveness_actions = 0;
                    self.liveness_visual_sig = Some(visual_sig);
                    self.liveness_visual_changed = false;
                }
            }
        }

        // G12：每日统计每拍 observe（5s gap 去重、会话基线与 C# 同口径；
        // 30s 刷盘由 `DailyStatsStore::observe` 内部到期触发）。
        if self.daily_stats.is_some() {
            let now = SystemTime::now();
            let session_start = *self.stats_session_start.get_or_insert(now);
            // O1：`id()` 本就是 `&'static str`，直接传，不再每拍 `to_string()`。
            let mode = self.active.map(|i| self.scenarios[i].id()).unwrap_or("");
            if let Some(store) = self.daily_stats.as_mut() {
                store.observe(
                    now,
                    Some(session_start),
                    self.matches_done.saturating_sub(self.stats_matches_baseline) as i32,
                    self.key_matches.saturating_sub(self.stats_key_matches_baseline) as i32,
                    self.maxed_count as i32,
                    mode,
                );
            }
        }

        if self.stopped {
            self.end_daily_session();
            return BotAction::Nothing;
        }

        // G16：标题画面宽限（引擎/共享层统一逻辑）：3 分钟内见过比赛流程
        // 才等（30s 档；赛后链 FullTime 2 分钟内 90s 档），无近期流程立即按 X。
        if page == PageKind::TitleScreen {
            let recent_flow = self.match_brain.in_match_recently()
                || self
                    .last_league_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(180));
            let post_match = self
                .last_fulltime_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(120));
            if self.title_grace.should_wait(recent_flow, post_match) {
                return BotAction::Wait(2000);
            }
        }

        // 掉线重连弹窗（系统级，盖在任何界面上）：引擎层统一拦截。
        // G14：版式兜底（`dialog_panel_on_black`）连成 2 轮才 Act。
        let (verdict, text_evidence) = self.reconnect_watch.observe_with_probes(obs, &obs.probes);
        match verdict {
            ReconnectVerdict::Act | ReconnectVerdict::Pending
                if !text_evidence && (obs.probes.unlabelled_popup_button || self.ambiguous_popup_retry.is_some()
                    || self.popup.foreground_notice_pending()) =>
            {
                // Geometry alone must not steal a guarded popup from its
                // normal verification and timeout path.
                self.reconnect_watch.reset();
            }
            ReconnectVerdict::Act => {
                self.ambiguous_popup_retry = None;
                return self.popup.decide_reconnect(obs);
            }
            ReconnectVerdict::Pending => return BotAction::Wait(RECONNECT_PENDING_WAIT_MS),
            ReconnectVerdict::None => {},
        }

        if let Some(wait) = self.wait_after_popup_confirm(page, obs, fresh_ocr) {
            return wait;
        }

        // 多按钮回放框不能交给场景的排队操作或普通快跳；只认本帧
        // 已验证的按钮焦点。一般弹窗与画面设置仍用原有仲裁顺序。
        if self.match_brain.defer_replay_dialog(page, obs) {
            self.popup.reset();
            self.ambiguous_popup_retry = None;
            let action = PopupBrain::decide_verified_replay_dialog(obs);
            if self.match_popup_fast_context() {
                if action.is_confirm() {
                    return self.watch_verified_popup_confirm(action);
                }
                if action == BotAction::Wait(MULTI_BUTTON_WAIT_MS)
                    && self.replay_popup_fast_waits < MATCH_POPUP_FAST_RECHECKS
                {
                    self.replay_popup_fast_waits += 1;
                    return BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
                }
            }
            return action;
        }
        self.replay_popup_fast_waits = 0;

        // Preserve explicit teaching takeover before ordinary popup automation.
        let pad = if self.teaching.needs_pad_poll() {
            v2_input::pad_probe::try_read_slot(0)
        } else {
            None
        };
        if let Some(action) = self.teaching.tick(obs, pad) {
            self.ambiguous_popup_retry = None;
            return action;
        }

        let active = self.active_scenario_id();
        if matches!(active, Some("intl" | "intlladder")) {
            if let Some(action) = self.popup.arbitrate_foreground_notice(obs, fresh_ocr, active == Some("intl")) {
                self.foreground_notice_confirm_this_tick = action.is_confirm();
                self.ambiguous_popup_retry = None;
                return action;
            }
        }

        if let Some(action) = self.fast_match_transition_confirm(page, obs, fresh_ocr) {
            return action;
        }

        // Reuse the pre-scenario eligibility only until the scenario can
        // advance its state. The later popup branch recomputes its suppression.
        let pre_scenario_popup = matches!(page, PageKind::Unknown | PageKind::Black | PageKind::HasConfirm)
            && !self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame_page.scenario))
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_game_settings_dialog(obs);
        if pre_scenario_popup && !PopupBrain::is_replace_dialog(obs) {
            if let Some(action) = self.guard_ambiguous_popup(obs, fresh_ocr) {
                return action;
            }
        } else if fresh_ocr {
            self.ambiguous_popup_retry = None;
        } else if self.ambiguous_popup_retry.is_some() {
            return self.unresolved_popup_wait();
        }

        // YOLO 可能漏掉弹窗，仅凭明确的按钮组合接管。
        if pre_scenario_popup {
            let buttons = PopupBrain::button_candidates(obs);
            let single_ok = buttons.len() == 1 && buttons[0].label.eq_ignore_ascii_case("ok");
            let confirm_cancel = buttons.iter().any(|b| b.is_confirm)
                && buttons.iter().any(|b| b.label == "取消");
            if single_ok || confirm_cancel {
                let action = self.popup.decide_with_buttons(obs, &buttons);
                if action != BotAction::Nothing {
                    return action;
                }
            }
        }

        // Never spend the first ambiguous hub frame on queued navigation.
        // On a persistently ambiguous layout, the next observation can still
        // use the existing bounded fallback instead of waiting indefinitely.
        let hub_focus_retry = obs.hub_focus_needs_retry && obs.focused_hub_slot.is_none()
            && (page == PageKind::MatchHub
                || crate::scenarios::classify_menu(obs) == crate::scenarios::MenuScreen::MatchHub);
        if hub_focus_retry && !std::mem::replace(&mut self.hub_focus_waited, true) {
            return BotAction::Wait(150);
        }
        if !hub_focus_retry {
            self.hub_focus_waited = false;
        }

        // ① 当前场景优先（C# `BotEngine.cs` + `MatchBrain.Decide.cs`：场景未接管且为
        // `HasConfirm`（排除难度选择页/画面设置弹窗/专属拦截）时再交给 `PopupBrain`）。
        if let Some(i) = self.active {
            let action = self.scenarios[i].step_on_frame(&frame_page.scenario, &self.cfg, reread);
            if action == BotAction::Nothing && self.scenarios[i].should_stop() {
                return BotAction::Nothing;
            }
            if action != BotAction::Nothing {
                // G16：非 X 动作清标题宽限计时。
                if !matches!(action.inner(), BotAction::PressX) {
                    self.title_grace.clear();
                }
                return action;
            }
        }

        // ② 弹窗大脑：仅在场景未接管且界面为 `HasConfirm`（排除难度选择/画面设置/场景屏蔽）时运行。
        let popup_excluded = matches!(
            page,
            PageKind::KeyMatchDialog | PageKind::MatchPause | PageKind::PurchaseDialog
        ) || self
            .active
            .is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame_page.scenario));
        if page == PageKind::HasConfirm
            && !popup_excluded
            && !crate::match_brain::is_difficulty_choice(obs)
            && !crate::match_brain::is_game_settings_dialog(obs)
        {
            let popup_action = self.popup.decide(obs);
            if popup_action != BotAction::Nothing {
                if !matches!(popup_action.inner(), BotAction::PressX) {
                    self.title_grace.clear();
                }
                return popup_action;
            }
        }

        // ③ 共享决策大脑：先按场景的跳过封锁同步 allow_match_skip（B4：
        // C# 每轮传 `allowMatchSkip: !_skipBlockedThisMatch`）。
        if let Some(i) = self.active {
            let blocked = self.scenarios[i].match_skip_blocked();
            self.match_brain.set_allow_match_skip(!blocked);
        }
        // observe_page above can change login/match context; get checks it.
        let current_page = frame_page.get(&self.match_brain);
        let match_action = self.match_brain.decide_classified(obs, &obs.probes, current_page);
        if match_action != BotAction::Nothing {
            // MatchBrain 在暂停菜单回了 Back = 本场确认无法跳过，记到场景上（B4）。
            // G03：Back 可能包在 `WaitAfter` 里，用 `is_back()` 递归判。
            if page == PageKind::MatchPause && match_action.is_back() {
                if let Some(i) = self.active {
                    self.scenarios[i].note_match_pause_back();
                }
            }
            // G16：非 X 动作清标题宽限计时。
            if !matches!(match_action.inner(), BotAction::PressX) {
                self.title_grace.clear();
            }
            if self.can_watch_cutscene_confirm(current_page, obs, &match_action) {
                self.confirm_pacing = ConfirmPacing::Cutscene;
            }
            return match_action;
        }

        // ④ 比赛内无事 → 空闲轻点；其它 → 什么都不做。
        if page == PageKind::InMatch {
            BotAction::IdleTap
        } else {
            BotAction::Nothing
        }
    }

    // ---- 执行：BotAction → PadState ----

    /// 纯映射：动作 → 手柄状态（测试用；`Wait` / `Nothing` 不按键，
    /// 返回中性状态；`IdleTap` 在 [`BotEngine::execute`] 里按节流另行处理，
    /// 这里同样映射为中性——映射本身不决定按不按 A）。
    #[must_use]
    pub fn action_to_pad_state(action: BotAction) -> PadState {
        // G03：`WaitAfter` 映射内层按键；G17：RsFlick 是右摇杆拨动（无按键）。
        match action {
            BotAction::WaitAfter(inner, _) => Self::action_to_pad_state(*inner),
            BotAction::RsFlickLeft => PadState {
                thumb_rx: i16::MIN,
                ..PadState::neutral()
            },
            BotAction::RsFlickRight => PadState {
                thumb_rx: i16::MAX,
                ..PadState::neutral()
            },
            // 教学复现：RT 是扳机不是按键，单独映射（与 RsFlick 同款外层分支）。
            BotAction::PressRt => PadState {
                right_trigger: u8::MAX,
                ..PadState::neutral()
            },
            _ => {
                let button = match action {
                    BotAction::Confirm => buttons::A,
                    BotAction::Back => buttons::B,
                    BotAction::DpadUp => buttons::DPAD_UP,
                    BotAction::DpadDown => buttons::DPAD_DOWN,
                    BotAction::DpadLeft => buttons::DPAD_LEFT,
                    BotAction::DpadRight => buttons::DPAD_RIGHT,
                    BotAction::PressX => buttons::X,
                    BotAction::PressY => buttons::Y,
                    BotAction::Start => buttons::START,
                    BotAction::PressLb => buttons::LEFT_SHOULDER,
                    BotAction::PressRb => buttons::RIGHT_SHOULDER,
                    BotAction::PressRt => {
                        unreachable!("已在上方分支处理")
                    }
                    BotAction::Wait(_) | BotAction::IdleTap | BotAction::Nothing => 0,
                    BotAction::WaitAfter(_, _)
                    | BotAction::RsFlickLeft
                    | BotAction::RsFlickRight => {
                        unreachable!("已在上方分支处理")
                    }
                };
                PadState::neutral().with_button(button)
            }
        }
    }

    /// 本动作的按住时长（G03 + G18）：方向键走 `dpad_hold_ms`（默认 140ms，
    /// C# `DpadRepeat` 口径），其余按键走 `tap_hold_ms`；拟人节奏开启时
    /// 叠加对数正态抖动（上限 `human_jitter_ms`，默认 200ms）。
    fn press_hold_ms(&mut self, action: &BotAction) -> u64 {
        let base = match action.inner() {
            BotAction::DpadUp
            | BotAction::DpadDown
            | BotAction::DpadLeft
            | BotAction::DpadRight => self.cfg.timing.dpad_hold_ms.max(0) as u64,
            BotAction::RsFlickLeft | BotAction::RsFlickRight => 160,
            _ => self.cfg.timing.tap_hold_ms.max(0) as u64,
        };
        self.jitter_ms(base)
    }

    /// 按键间隔（G18）：拟人节奏开启时叠加抖动，关闭时固定间隔。
    /// RsFlick 的间隔固定 200ms（C# `FlickRightStickAsync` 口径）。
    fn press_gap_ms(&mut self, action: &BotAction) -> u64 {
        let base = match action.inner() {
            BotAction::RsFlickLeft | BotAction::RsFlickRight => 200,
            _ => self.cfg.timing.tap_gap_ms.max(0) as u64,
        };
        self.jitter_ms(base)
    }

    /// G18：一次抖动采样。`human_pacing_enabled=false` 时返回原值（固定间隔）；
    /// 开启时按 `HumanPacer` 对数正态采样（上限 `human_jitter_ms`）。
    fn jitter_ms(&mut self, base: u64) -> u64 {
        if !self.cfg.timing.human_pacing_enabled {
            return base;
        }
        let cap = self.cfg.timing.human_jitter_ms.max(0) as u64;
        self.pacer.sample(base as i64, 40, cap.max(base) as i64)
    }

    fn idle_tap_due(&self) -> bool {
        self.last_idle_tap_at
            .is_none_or(|t| t.elapsed().as_millis() >= u128::from(self.idle_tap_next_interval_ms))
    }

    fn press_and_release(
        &mut self, action: &BotAction, pad: &mut dyn PadSink,
    ) -> Option<(Instant, Duration)> {
        if self.step_interrupted() || !self.input_gap_left(Instant::now()).is_zero() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            return None;
        }
        self.liveness_actions += 1;
        pad.publish(&Self::action_to_pad_state(action.clone()));
        pad.heartbeat(now_ms());
        let hold = self.press_hold_ms(action);
        let interrupted = self.sleep_interruptible(hold);
        pad.publish(&PadState::neutral());
        let released_at = Instant::now();
        // Still retain the minimum gap if a pause interrupts a held key.
        let gap = Duration::from_millis(self.press_gap_ms(action));
        if interrupted {
            pad.heartbeat(now_ms());
        }
        Some((released_at, gap))
    }

    /// 执行一个动作：按键类先发布按压态（并刷一次心跳），按
    /// `tap_hold_ms` 后松手，再等 `tap_gap_ms`；`Wait(ms)` 先发一次中性状态
    /// 并刷一次心跳再等；`IdleTap` 按挂机节奏节流按 A（B1：未到随机间隔
    /// `idle_tap_min_ms`~`idle_tap_max_ms` 只发中性状态 + 心跳，不按键，
    /// 保持 200ms 循环响应性与快速停机）；`Nothing` 只发一次中性状态
    /// 防残留半按（B12：停机路径 `tick` 返 `Nothing` 时同样走这里）。
    /// 长等待都可被 [`BotEngine::set_stop_flag`] 的信号中断，中断时先发
    /// 中性状态再返回，不留半按。
    pub fn execute(&mut self, action: BotAction, pad: &mut dyn PadSink) {
        if self.step_interrupted() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            return;
        }
        // G19：DryRun 拦截全部手柄输出并记日志，同时跳过活性探针计数。
        if self.cfg.dry_run {
            eprintln!("[DryRun] 本应按 {action:?}");
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            return;
        }
        // G10①：按键计入活性探针（同屏文字不变期间的按键数；
        // `WaitAfter` 由内层按键计一次，不重复计）。
        match action {
            BotAction::Wait(ms) => {
                pad.publish(&PadState::neutral());
                pad.heartbeat(now_ms());
                self.sleep_interruptible(ms);
            }
            BotAction::IdleTap => {
                if !self.input_gap_left(Instant::now()).is_zero() || !self.idle_tap_due() {
                    pad.publish(&PadState::neutral());
                    pad.heartbeat(now_ms());
                    return;
                }
                self.liveness_actions += 1;
                pad.publish(&Self::action_to_pad_state(BotAction::Confirm));
                pad.heartbeat(now_ms());
                let hold = self.jitter_ms(self.cfg.timing.tap_hold_ms.max(0) as u64);
                let interrupted = self.sleep_interruptible(hold);
                pad.publish(&PadState::neutral());
                if interrupted {
                    pad.heartbeat(now_ms());
                    return;
                }
                let gap = self.jitter_ms(self.cfg.timing.tap_gap_ms.max(0) as u64);
                self.sleep_interruptible(gap);
                pad.heartbeat(now_ms());
                self.last_idle_tap_at = Some(Instant::now());
                self.idle_tap_next_interval_ms = self.next_idle_tap_interval_ms();
            }
            BotAction::Nothing => {
                pad.publish(&PadState::neutral());
                pad.heartbeat(now_ms());
            }
            // G03：按键 + 等待（等待可被 stop_flag 中断，切 ≤50ms 片）。
            BotAction::WaitAfter(inner, wait_ms) => {
                let inner_action = (*inner).clone();
                self.execute(inner_action, pad);
                self.sleep_interruptible(wait_ms);
            }
            _ => {
                if let Some((_, gap)) = self.press_and_release(&action, pad) {
                    self.sleep_interruptible(gap.as_millis() as u64);
                }
            }
        }
    }

    /// 200ms 节拍心跳：刷新共享内存里的心跳时间戳（调用方每轮都应调，
    /// 即使本轮无按键——代理侧按心跳判写者存活）。
    pub fn heartbeat(&mut self, pad: &mut dyn PadSink) {
        let _ = self;
        pad.heartbeat(now_ms());
    }

    // ---- 运行外壳：捕获 + 推理 + 决策 + 执行 ----

    /// 按配置的捕获后端打开捕获器。Linux 上返回
    /// [`EngineError::CaptureUnavailable`]（DXGI/WGC 是 Windows API）。
    ///
    /// 后端映射（W3-B(a)：f2829e2 的降级逻辑已收窄，不再“WGC + hwnd=0 以外
    /// 一律 DXGI”）：
    /// - `Wgc` + 真实窗口句柄 → `"wgc"`（窗口级捕获，宿主现已传真实 hwnd）；
    /// - `Wgc` + `hwnd = 0`（游戏未启动、无窗口可定位）→ `"auto"`，
    ///   auto 链在无句柄时即 DXGI 整屏兜底；
    /// - `Dxgi` → `"dxgi"`；未知数值 → `"auto"`（探测链兜底，不硬编码某后端）。
    ///
    /// # Errors
    /// - 捕获后端不受支持（Linux 上恒错）时返回 `CaptureUnavailable`。
    pub fn open_capturer(&self, hwnd: isize) -> Result<Box<dyn Capturer>, EngineError> {
        let backend = self.capture_backend_name(hwnd);
        open_capturer(backend, hwnd).map_err(|e| {
            EngineError::CaptureUnavailable(format!(
                "捕获后端 {backend} 打开失败（{e}）；DXGI/WGC 仅支持 Windows"
            ))
        })
    }

    /// 同 [`BotEngine::open_capturer`]，但 auto 链的偏好文件
    ///（`capture-backend.json`）读写落在这个 `data_dir` 下（宿主侧传
    /// `BotHost::data_dir()`；G09-③）。不用它时偏好文件走 exe 旁默认
    /// `data\\`，与宿主解析出的数据目录（可能已兜底到 `%APPDATA%`）不一致，
    /// GDI 偏好判定会在两处目录各写一份、互相看不见。
    ///
    /// # Errors
    /// - 同 [`BotEngine::open_capturer`]。
    pub fn open_capturer_with_data_dir(
        &self,
        hwnd: isize,
        data_dir: &std::path::Path,
    ) -> Result<Box<dyn Capturer>, EngineError> {
        let backend = self.capture_backend_name(hwnd);
        open_capturer_with_data_dir(backend, hwnd, data_dir.to_path_buf()).map_err(|e| {
            EngineError::CaptureUnavailable(format!(
                "捕获后端 {backend} 打开失败（{e}）；DXGI/WGC 仅支持 Windows"
            ))
        })
    }

    /// 配置 + 窗口句柄 → `v2-vision` 的后端名（见 [`BotEngine::open_capturer`]）。
    fn capture_backend_name(&self, hwnd: isize) -> &'static str {
        use v2_core::config::CaptureMode;
        if self.cfg.background_parking.enabled && hwnd != 0 {
            return "wgc";
        }
        match self.cfg.capture_mode {
            CaptureMode::Wgc if hwnd != 0 => "wgc",
            CaptureMode::Wgc => "auto",
            CaptureMode::Dxgi => "dxgi",
            CaptureMode::Unknown(_) => "auto",
        }
    }

    /// 从模型目录装配视觉管线（YOLO + PP-OCR），用默认视觉选项
    ///（det_limit 0→960、行重读关闭，与 C# 默认一致）。
    ///
    /// # Errors
    /// - 模型目录缺文件或 ONNX 会话建不出时返回 `VisionMissing`。
    pub fn load_vision(models_dir: &Path, ep_name: &str) -> Result<Vision, EngineError> {
        Self::load_vision_with_options(models_dir, ep_name, VisionOptions::default())
    }

    /// 从模型目录装配视觉管线（YOLO + PP-OCR），视觉选项由调用方
    /// 从 `AppConfig.ocr_perf` 传入（C12 接线：det_limit / line_reread）。
    ///
    /// # Errors
    /// - 模型目录缺文件或 ONNX 会话建不出时返回 `VisionMissing`。
    pub fn load_vision_with_options(
        models_dir: &Path,
        ep_name: &str,
        options: VisionOptions,
    ) -> Result<Vision, EngineError> {
        let ep: Ep = resolve_ep(ep_name);
        Vision::from_models_dir(models_dir, ep, options).map_err(|e| {
            EngineError::VisionMissing(format!("模型目录 {} 装配失败：{e}", models_dir.display()))
        })
    }


    /// 对一帧做感知：OCR（按 `ocr_interval_ms` 节流，间隔内复用上次词块）
    /// 、YOLO（像素变化时独立检测，同帧复用）+ 像素探针，拼成 [`Observation`]。
    ///
    /// YOLO 模型缺失时只跑 OCR（检测为空），与 C#「YOLO 缺失不阻塞启动」一致。
    /// G02：OCR 词块先走词典纠错（`Word.score` 在 [0,1] 区间内才按 0.85
    /// 阈值纠错——v2-vision 的 score 是原始 logit 均值，不在区间内时
    /// 不纠，只归一化匹配用文本；纠错只改匹配用文本，不改原始词显示/日志——
    /// 这里纠错直接写回 `words` 文本，因为 `Observation` 的词文本本身就是
    /// 匹配用文本，日志层另有原始帧可查）；
    /// G01：需要判定的帧从 BGRA 算完整像素探针、磁贴焦点和弹窗按钮。
    /// 比赛平稳且没有动作到期时只做点阵探测；跳过感知的帧禁止输入。
    ///
    /// # Errors
    /// - OCR 引擎缺失且无可复用的上次结果时返回 `Inference`；
    /// - OCR 连续失败超过复用上限（`OCR_STALE_MAX_REUSE` 次）时返回 `Inference`；
    /// - YOLO 已加载但本轮推理失败时返回 `Inference`。
    pub fn observe(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
    ) -> Result<Observation, EngineError> {
        self.observe_with_request(frame, vision, false).map(|result| result.observation)
    }

    fn observe_with_request(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
        force_ocr: bool,
    ) -> Result<ObservedFrame, EngineError> {
        self.observe_with_quality(frame, vision, force_ocr, None)
    }

    fn observe_with_quality(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
        force_ocr: bool,
        captured_black: Option<bool>,
    ) -> Result<ObservedFrame, EngineError> {
        let base_interval = self.cfg.timing.ocr_interval_ms.max(0) as u128;
        self.steady_observation_skipped = false;
        self.last_ocr_cost = None;
        self.last_full_ocr_cost = None;
        self.last_roi_ocr_cost = None;
        self.last_yolo_cost = None;
        let was_steady = self.steady_in_match_streak >= STEADY_IN_MATCH_MIN_STREAK;
        // Only apply the faster popup path around active/recent match pages,
        // never to the game startup/login flow.
        let match_popup_context = was_steady
            || self.match_brain.in_settlement_chain()
            || (self.match_brain.in_match_recently()
                && matches!(
                    self.last_page,
                    PageKind::InMatch | PageKind::MatchPause | PageKind::HasConfirm | PageKind::FullTime
                ))
            || (self.last_page == PageKind::Unknown
                && self.match_active()
                && self.match_brain.in_match_recently());
        let quick = match_popup_context.then(|| probe_match_wake(frame));
        // Re-arm on a positively ordinary pitch or after leaving match context.
        // Do not re-arm across a black frame or a flickering ambiguous overlay.
        if !match_popup_context || quick.is_some_and(|q| q.ordinary_pitch) {
            self.last_match_wake_cue = None;
        }
        let steady_match = was_steady
            && quick.is_some_and(|q| q.ordinary_pitch)
            && !force_ocr
            && !self.pending_ui_refresh
            && !self.step_once;
        // The first abnormal frame always wakes immediately. Later animated
        // frames can accelerate OCR below, but with a small retry floor.
        let wakeup_now = was_steady && !steady_match;
        if wakeup_now || quick.is_some_and(|q| q.popup_hint()) {
            self.steady_in_match_streak = 0;
        }
        let interval = if steady_match {
            base_interval.max(STEADY_IN_MATCH_OCR_INTERVAL_MS)
        } else {
            base_interval
        };
        let periodic = self.last_ocr_at.is_none_or(|t| t.elapsed().as_millis() >= interval);
        // IdleTap can actually press A. Refresh before a due tap instead of
        // allowing an old screenshot to authorize input, even on a green pitch.
        let input_due = steady_match && !self.paused && self.idle_tap_due();
        if steady_match && !periodic && !input_due {
            self.steady_observation_skipped = true;
            return Ok(ObservedFrame {
                observation: Observation {
                    evidence_stale: true,
                    width: frame.w,
                    height: frame.h,
                    ..Observation::default()
                },
                fresh_ocr: false,
                fresh_yolo: false,
            });
        }

        let frame_key = Self::evidence_frame_key(frame);
        let mostly_black = captured_black.unwrap_or_else(|| frame.mostly_black());
        let detect_enabled = self.cfg.yolo.enabled && vision.yolo.is_some();
        let ocr_changed = self.last_ocr_frame != Some(frame_key);
        let popup_or_transition = quick.is_some_and(|q| {
            q.popup_hint() || (self.last_page == PageKind::InMatch && !q.ordinary_pitch)
        });
        let now = Instant::now();
        let cue = quick.and_then(|q| q.cue);
        let edge_wake = self.match_wake_edge_due(cue, ocr_changed, now);
        let popup_early = ocr_changed
            && popup_or_transition
            && !mostly_black
            && self
                .last_ocr_attempt_at
                .is_none_or(|t| t.elapsed().as_millis() >= POPUP_REREAD_MIN_MS);
        let early = Self::early_ui_refresh_due(
            self.pending_ui_refresh,
            ocr_changed,
            interval,
            self.last_ocr_attempt_at,
        );
        let ocr_due = force_ocr
            || self.step_once
            || wakeup_now
            || (edge_wake && !mostly_black)
            || popup_early
            || (input_due && ocr_changed)
            || early;
        // Never skip a requested refresh, a match transition or a retry.
        // Leave the real OCR clock untouched on reuse: when even one pixel
        // moves on this overdue frame, the normal periodic read is due at once.
        let reuse_static = periodic
            && !ocr_due
            && !self.pending_ui_refresh
            && !self.collection_guard
            && !self.match_brain.in_settlement_chain()
            && !popup_or_transition
            && cue.is_none()
            && !mostly_black
            && !input_due
            && self.ocr_stale_failures == 0
            && vision.has_ocr()
            && !ocr_changed
            && self.static_ocr_pixels.as_ref().is_some_and(|(shape, pixels)| {
                *shape == (frame.w, frame.h, frame.stride) && pixels == &frame.bgra
            });
        let ocr_due = ocr_due || (periodic && !reuse_static);
        if ocr_due {
            self.static_ocr_pixels = None;
            if let Some(cue) = cue.filter(|_| !mostly_black) {
                self.last_match_wake_cue = Some(cue);
                if edge_wake {
                    self.last_match_wake_edge = Some(now);
                }
            }
            self.last_ocr_attempt_at = Some(now);
            if ocr_changed {
                self.pending_ui_refresh = false;
            }
        }
        let mut fresh_ocr = false;
        let words = if ocr_due {
            let started = Instant::now();
            let result = vision.recognize(&frame.as_bgra());
            self.last_ocr_cost = Some(started.elapsed());
            self.last_full_ocr_cost = self.last_ocr_cost;
            match result {
                Ok(words) => {
                    if self.perf_trace_sink.is_some() {
                        self.runtime_raw_ocr = words.iter().map(|word| word.text.clone()).collect();
                    }
                    fresh_ocr = true;
                    self.last_ocr_at = Some(Instant::now());
                    self.last_ocr_frame = Some(frame_key);
                    // P1-9：OCR 一旦成功，清掉连续失败计数。
                    self.ocr_stale_failures = 0;
                    // C# `OcrRecognizer.RecognizeAsync` 的 `FilterWindowTitlebar`：
                    // 先剔窗口标题栏装饰词，再剔 RTSS/Afterburner 性能浮层词。
                    // 两步都只过滤 OCR 词块，不裁切图像，YOLO/像素探针坐标不变。
                    let words = Self::filter_titlebar_words(Self::correct_words(words));
                    let words = Self::filter_perf_osd(words);
                    self.last_words = words.clone();
                    words
                }
                Err(e) => {
                    if force_ocr || self.last_words.is_empty() {
                        return Err(EngineError::Inference(format!("OCR 推理失败：{e}")));
                    }
                    // P1-9：陈旧词块只续命有限次——连续失败超过上限即返回
                    // 错误，让 run_step 的连续错误计数/退避/failure-dump
                    // 接管，不再拿几分钟前的画面词块继续决策按键。
                    if self.ocr_stale_failures >= OCR_STALE_MAX_REUSE {
                        return Err(EngineError::Inference(format!(
                            "OCR 推理失败（连续 {n} 次失败，复用上限 {OCR_STALE_MAX_REUSE} 次已耗尽）：{e}",
                            n = self.ocr_stale_failures
                        )));
                    }
                    self.ocr_stale_failures += 1;
                    // 单轮失败仍保留诊断词块；像素变了则暂停决策。
                    self.last_words.clone()
                }
            }
        } else {
            self.last_words.clone()
        };
        let fresh_yolo = detect_enabled && self.last_detect_frame != Some(frame_key);
        let detects = if !detect_enabled {
            Vec::new()
        } else if fresh_yolo {
            let score_thresh = if self.cfg.yolo.score_threshold > 0.0 {
                self.cfg.yolo.score_threshold as f32
            } else {
                YOLO_DEFAULT_SCORE_THRESH
            };
            let iou_thresh = if self.cfg.yolo.nms_iou > 0.0 {
                self.cfg.yolo.nms_iou as f32
            } else {
                YOLO_DEFAULT_IOU_THRESH
            };
            let started = Instant::now();
            let result = vision.detect(&frame.as_bgra(), score_thresh, iou_thresh);
            self.last_yolo_cost = Some(started.elapsed());
            let detects = result.map_err(|e| EngineError::Inference(format!("YOLO 推理失败：{e}")))?;
            self.last_detect_frame = Some(frame_key);
            self.last_detects = detects.clone();
            detects
        } else {
            // 像素未变：复用当前帧的检测，不因 OCR 到期重复推理。
            self.last_detects.clone()
        };
        let evidence_stale = self.evidence_is_stale(frame_key, detect_enabled);
        // G01：像素探针（2px 步进）+ 磁贴焦点格 + 弹窗按钮探针。
        let probes = compute_screen_probes(frame, &words);
        let (focused_hub_slot, _, hub_focus_needs_retry) = inspect_hub_focus(frame);
        let mut obs = Observation {
            words,
            detects,
            evidence_stale,
            mostly_black,
            width: frame.w,
            height: frame.h,
            probes,
            focused_hub_slot,
            hub_focus_needs_retry,
            popup_buttons: Vec::new(),
            ..Default::default()
        };
        let mut cacheable_menu = false;
        // Keep the full OCR for scene/popup recognition. Reread only missing
        // numeric fields from this exact frame, never on an external backend.
        if fresh_ocr
            && !obs.evidence_stale && !obs.mostly_black && !looks_like_own_gui(&obs)
        {
            let page = self.match_brain.classify_with_probes(&obs, &obs.probes);
            cacheable_menu = matches!(page, PageKind::MainMenu | PageKind::MatchHub | PageKind::LeaguePage)
                && !obs.words.is_empty()
                && !obs.probes.dialog_panel_on_black;
            let start = Instant::now();
            let mut attempted = false;
            let recovered = crate::match_numbers::recover(frame, &obs, page, |crop| {
                attempted = true;
                vision.recognize(crop).ok()
            });
            if attempted {
                self.add_roi_ocr_cost(start.elapsed());
            }
            if !recovered.is_empty() {
                let mut augmented = Observation {
                    words: obs.words.iter().cloned().chain(recovered).collect(),
                    joined_normalized: Default::default(),
                    joined_normalized_lower: Default::default(),
                    ..obs.clone()
                };
                // The reread must not change which page drives controller actions.
                if self.match_brain.classify_with_probes(&augmented, &obs.probes) == page {
                    self.last_words = augmented.words.clone();
                    // Reset caches for calls that inspect the complete enriched observation.
                    augmented.joined_normalized = Default::default();
                    augmented.joined_normalized_lower = Default::default();
                    obs = augmented;
                }
            }
        }
        // A replay title is tiny. Only a same-frame pairing of the title-bar
        // and replay-control pixels permits one read of the known title box.
        if fresh_ocr && cue == Some(MatchWakeCue::Replay) && !looks_like_own_gui(&obs) {
            let page = self.match_brain.classify_with_probes(&obs, &obs.probes);
            let start = Instant::now();
            let mut attempted = false;
            if let Some(word) = crate::match_transition_ocr::recover_replay_title(
                frame, &obs, page, |crop| {
                    attempted = true;
                    vision.recognize(crop).ok()
                },
            ) {
                let mut augmented = obs.clone();
                augmented.replace_words(obs.words.iter().cloned().chain([word]).collect());
                let classified = self.match_brain.classify_with_probes(&augmented, &obs.probes);
                // Two exact replay titles are recognized by the normal classifier
                // as HasConfirm. No other page reassignment is allowed.
                if crate::match_brain::is_replay_cutscene(&augmented)
                    && (classified == page || classified == PageKind::HasConfirm)
                {
                    self.last_words = augmented.words.clone();
                    obs = augmented;
                }
            }
            if attempted {
                self.add_roi_ocr_cost(start.elapsed());
            }
        }
        // The active scenario can ask for one missing UI label. The full frame
        // must still agree on the page; popup/transition frames never use this scenario crop.
        if (fresh_ocr || reuse_static)
            && !obs.evidence_stale && !obs.mostly_black && !obs.probes.dialog_panel_on_black
            && !looks_like_own_gui(&obs)
        {
            if let Some(i) = self.active {
                if let Some(request) = self.scenarios[i].ui_ocr_request(&obs, &self.cfg) {
                    // Preserve on-demand rereads and don't carry augmented menu
                    // words forward as a reusable full-frame result.
                    cacheable_menu = false;
                    self.static_ocr_pixels = None;
                    let start = Instant::now();
                    let recovered = crate::ui_ocr::recover_with_vision(frame, &obs, request, vision);
                    self.add_roi_ocr_cost(start.elapsed());
                    if let Some(word) = recovered {
                        let mut augmented = Observation {
                            words: obs.words.iter().cloned().chain([word]).collect(),
                            joined_normalized: Default::default(),
                            joined_normalized_lower: Default::default(),
                            ..obs.clone()
                        };
                        if self.match_brain.classify_with_probes(&augmented, &obs.probes)
                            == self.match_brain.classify_with_probes(&obs, &obs.probes)
                            && crate::scenarios::classify_menu(&augmented)
                                == crate::scenarios::classify_menu(&obs)
                            && self.scenarios[i].accepts_ui_ocr(&obs, &augmented)
                        {
                            if matches!(request, crate::ui_ocr::UiOcrRequest::Difficulty(_, true)) {
                                augmented.probes.league_difficulty =
                                    crate::probes::recompute_league_difficulty(frame, &augmented.words);
                            } else if matches!(request, crate::ui_ocr::UiOcrRequest::Difficulty(_, false)) {
                                augmented.probes.weekly_difficulty_focus =
                                    crate::probes::recompute_weekly_difficulty_focus(frame, &augmented.words);
                            }
                            self.last_words = augmented.words.clone();
                            obs = augmented;
                        }
                    }
                }
            }
        }
        PopupBrain::observe_buttons(&mut obs, frame);
        // Limit this cache to unambiguous menu frames, and bound retained
        // memory to at most one normal 4K BGRA capture. Focus is never cached.
        if cacheable_menu && obs.popup_buttons.is_empty() && frame.bgra.len() <= 32 * 1024 * 1024 {
            self.static_ocr_pixels = Some(((frame.w, frame.h, frame.stride), frame.bgra.clone()));
        }
        Ok(ObservedFrame { observation: obs, fresh_ocr, fresh_yolo })
    }

    fn match_wake_edge_due(&self, cue: Option<MatchWakeCue>, changed: bool, now: Instant) -> bool {
        changed
            && cue.is_some()
            && cue != self.last_match_wake_cue
            && self.last_match_wake_edge.is_none_or(|last| {
                now.saturating_duration_since(last) >= MATCH_WAKE_EDGE_FLOOR
            })
    }

    fn add_roi_ocr_cost(&mut self, elapsed: Duration) {
        self.last_roi_ocr_cost = Some(self.last_roi_ocr_cost.unwrap_or_default() + elapsed);
        self.last_ocr_cost = Some(self.last_ocr_cost.unwrap_or_default() + elapsed);
    }

    fn early_ui_refresh_due(pending: bool, changed: bool, interval: u128, attempted: Option<Instant>) -> bool {
        pending && changed && attempted.is_none_or(|at| at.elapsed().as_millis() >= interval.min(220))
    }

    fn enrich_fragment_ocr(base: &Observation, frame: &Frame, words: Vec<Word>) -> Observation {
        let mut enriched = base.clone();
        enriched.replace_words(Self::filter_perf_osd(Self::filter_titlebar_words(
            Self::correct_words(words),
        )));
        enriched.probes = compute_screen_probes(frame, &enriched.words);
        PopupBrain::observe_buttons(&mut enriched, frame);
        enriched
    }

    fn evidence_is_stale(&self, frame_key: u64, detect_enabled: bool) -> bool {
        self.last_ocr_frame != Some(frame_key)
            || (detect_enabled && self.last_detect_frame != Some(frame_key))
    }

    /// 记录非 InMatch/Unknown 界面跳转历史，并在 60s 内出现连续 3 次 A↔B 往返时输出根因告警（30s 节流）。
    fn record_page_history(&mut self, page: PageKind) {
        if matches!(page, PageKind::InMatch | PageKind::Unknown | PageKind::Black) {
            return;
        }
        let now = Instant::now();
        if self.page_history.back().is_some_and(|(p, _)| *p == page) {
            return;
        }
        if self.page_history.len() >= 10 {
            self.page_history.pop_front();
        }
        self.page_history.push_back((page, now));
        if self.page_history.len() < 6 {
            return;
        }
        let n = self.page_history.len();
        let (p0, t0) = self.page_history[n - 6];
        let p1 = self.page_history[n - 5].0;
        let p2 = self.page_history[n - 4].0;
        let p3 = self.page_history[n - 3].0;
        let p4 = self.page_history[n - 2].0;
        let (p5, t5) = self.page_history[n - 1];
        if p0 != p1
            && p0 == p2
            && p2 == p4
            && p1 == p3
            && p3 == p5
            && t5.duration_since(t0) <= Duration::from_secs(60)
            && self
                .last_loop_diag_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            self.last_loop_diag_at = Some(now);
            let scenario = self.active.map(|i| self.scenarios[i].id()).unwrap_or("-");
            self.diag_logs.push(format!(
                "[进度告警] 跨页循环：界面识别结果在 {p0:?} ↔ {p1:?} 之间多次交替；无法仅凭记录区分实际切页与识别波动（模块={scenario}）。原因未确认。"
            ));
        }
    }

    fn evidence_frame_key(frame: &Frame) -> u64 {
        let mut hash = DefaultHasher::new();
        (frame.w, frame.h, frame.stride).hash(&mut hash);
        frame.bgra.hash(&mut hash);
        hash.finish()
    }

    /// G02：OCR 词块的词典纠错（`OcrLexiconCorrector`）。
    /// `Word.score` 只有落在 [0,1] 区间内才按 0.85 阈值纠错（v2-vision
    /// 的 score 是原始 logit 均值，区间外不纠）；归一（繁→简）只用于
    /// 匹配，不在这里改词文本——纠错只改确实误读的词。
    fn correct_words(words: Vec<Word>) -> Vec<Word> {
        words
            .into_iter()
            .map(|mut w| {
                let s = f64::from(w.score);
                if (0.0..=1.0).contains(&s) {
                    w.text = crate::ocr_norm::correct_raw(&w.text, s);
                }
                w
            })
            .collect()
    }

    /// Windows 窗口标题栏词过滤（C# `IsWindowTitlebarWord` 对齐）。
    /// 必须早于 OSD 过滤：C# 的 OSD 候选也会先排除标题栏词。
    fn filter_titlebar_words(words: Vec<Word>) -> Vec<Word> {
        let refs: Vec<(&str, f32, f32, f32, f32)> = words
            .iter()
            .map(|w| (w.text.as_str(), w.x, w.y, w.w, w.h))
            .collect();
        let keep = crate::ocr_norm::titlebar_keep_mask(&refs);
        words
            .into_iter()
            .zip(keep)
            .filter_map(|(w, k)| k.then_some(w))
            .collect()
    }

    /// 顶部性能监控浮层词过滤（C# `DetectTopBandPerfOsd` 精简移植）。
    /// 词文本此时已经过 `correct_words` 和标题栏过滤，与 C# 的过滤顺序一致。
    fn filter_perf_osd(words: Vec<Word>) -> Vec<Word> {
        let refs: Vec<(&str, f32, f32, f32, f32)> = words
            .iter()
            .map(|w| (w.text.as_str(), w.x, w.y, w.w, w.h))
            .collect();
        let keep = crate::ocr_norm::perf_osd_keep_mask(&refs);
        words
            .into_iter()
            .zip(keep)
            .filter_map(|(w, k)| k.then_some(w))
            .collect()
    }

    /// 接入 PerfTrace 日志宿（任务 7）：宿主把引擎每 60s 的分段耗时经
    /// `push_log` 写进内存环 + 文件日志；未接线时仍走 `eprintln!`。
    pub fn set_perf_trace_sink(&mut self, sink: PerfTraceSink) {
        self.perf_trace_sink = Some(sink);
    }

    /// PerfTrace 节流门：首条放行，之后每 60s 放行一条（总耗时与分段共用）。
    fn perf_trace_due(&self) -> bool {
        self.perf_last_log_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
    }

    /// 发一条 PerfTrace 行：有宿走宿主日志通道（任务 7），无宿走 `eprintln!`。
    fn emit_perf_trace(&mut self, line: &str) {
        if let Some(sink) = self.perf_trace_sink.as_mut() {
            sink(line);
        } else {
            eprintln!("{line}");
        }
    }

    /// 运行日志独立于识别/派发，不重复做推理或分类。
    fn log_runtime_observation(&mut self, previous: PageKind, obs: &Observation, now: Instant) {
        if self.steady_observation_skipped || self.perf_trace_sink.is_none() {
            return;
        }
        if obs.mostly_black || looks_like_own_gui(obs) {
            self.runtime_stale_since = None;
            self.runtime_stale_reported = false;
            return;
        }
        if obs.evidence_stale {
            let since = *self.runtime_stale_since.get_or_insert(now);
            if !self.runtime_stale_reported && now.saturating_duration_since(since) >= Duration::from_millis(1200) {
                self.runtime_stale_reported = true;
                self.emit_perf_trace("[感知] 持续等待同帧 OCR/YOLO，暂不发送按键");
            }
            return;
        }
        if let Some(since) = self.runtime_stale_since.take() {
            if std::mem::take(&mut self.runtime_stale_reported) {
                let ms = now.saturating_duration_since(since).as_millis();
                self.emit_perf_trace(&format!("[感知] 同帧识别已恢复（等待 {ms}ms）"));
            }
        }
        if previous != self.last_page {
            let page = self.last_page.describe();
            self.emit_perf_trace(&format!(
                "界面：{page}（OCR {} 词 / YOLO {} 框）", obs.words.len(), obs.detects.len()
            ));
        }
        // 和 C 版用同一节流口径：无检测框 5 秒，有框 30 秒。
        let every = Duration::from_secs(if obs.detects.is_empty() { 5 } else { 30 });
        if self.runtime_ocr_log_at.is_none_or(|at| now.saturating_duration_since(at) >= every) {
            self.runtime_ocr_log_at = Some(now);
            let body = self.runtime_raw_ocr.join(" | ");
            self.emit_perf_trace(&format!("[OCR原文] {body}"));
        }
    }

    fn inference_cost(cost: Option<Duration>, enabled: bool) -> String {
        match cost {
            Some(time) => format!("{}ms", time.as_millis()),
            None if enabled => "缓存".to_owned(),
            None => "停用".to_owned(),
        }
    }

    /// PerfTrace 总耗时行（纯格式，可单测）。
    fn perf_trace_total_line(total_ms: u128, consecutive_errors: u32) -> String {
        format!("[PerfTrace] run_step 总耗时 {total_ms}ms（连续异常 {consecutive_errors} 次）")
    }

    /// 开赛日志行（纯格式，可单测）：C# `MatchPlay` 的 `[{module}] 比赛开始` 同款。
    fn match_started_line(match_id: &str, started_count: i32, scenario: &str) -> String {
        format!(
            "[MatchSession] 比赛开始：{match_id}（本进程第 {started_count} 场，场景 {scenario}）"
        )
    }

    /// 超时收尾日志行（纯格式，可单测）：原因 + 本场见过比赛画面的跨度，
    /// 不计场次（C# `EndedTrusted=false` 同款）。
    fn match_timeout_line(cause: MatchTimeoutCause, match_id: &str, seen_span_secs: u64) -> String {
        match cause {
            MatchTimeoutCause::DetectionLost => format!(
                "[MatchSession] 超时收尾（5分钟无比赛特征）：{match_id} 原因=检测丢失，曾持续见比赛画面约 {seen_span_secs}s 后丢失；不计场次"
            ),
            MatchTimeoutCause::Stuck => format!(
                "[MatchSession] 超时收尾（5分钟无比赛特征）：{match_id} 原因=疑似未开赛/卡住，见比赛画面仅约 {seen_span_secs}s；不计场次"
            ),
        }
    }

    /// PerfTrace 分段行（纯格式，可单测）：末尾带本次动作——执行段 1516ms
    /// 之谜（任务 5）就是 `Wait(1500)` 的合法等待，下次只看日志就能定性，
    /// 不用再翻代码算。
    fn perf_trace_segments_line(
        cap_ms: u128,
        obs_ms: u128,
        tick_ms: u128,
        exec_ms: u128,
        action: &BotAction,
    ) -> String {
        format!(
            "[PerfTrace] 捕获 {cap_ms}ms / 感知 {obs_ms}ms / 决策 {tick_ms}ms / 执行 {exec_ms}ms / 动作 {action:?}"
        )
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
    pub fn set_session_performance(&mut self, perf: Arc<crate::session_perf::SessionPerformance>) {
        self.session_performance = Some(perf);
    }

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
        if self.step_interrupted() {
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            return Ok(BotAction::Nothing);
        }
        // G13：作息调度门控（非活跃时中性状态 + 慢轮询 2500ms）。
        if !self.scheduler.should_run_now() {
            self.clear_liveness();
            self.refresh_ambiguous_popup_deadline();
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            self.sleep_interruptible(2500);
            return Ok(BotAction::Nothing);
        }
        let t0 = Instant::now();
        let result = self.run_step_inner(capturer, vision, pad, sample);
        let total = t0.elapsed();
        match &result {
            Ok(_) => {
                self.consecutive_errors = 0;
            }
            Err(_) => {
                // G32：异常计数 + 指数退避 1s→8s；10 次升级触发 failure-dump。
                self.consecutive_errors += 1;
                if self.consecutive_errors >= 10 {
                    self.failure_dump_requested = true;
                }
                let backoff_ms = 1000u64 << (self.consecutive_errors - 1).min(3);
                let backoff_ms = backoff_ms.min(
                    self.ambiguous_popup_deadline_left().map_or(u64::MAX, |left| left.as_millis() as u64 + 1)
                );
                if !self.sleep_interruptible(backoff_ms)
                    && self.ambiguous_popup_deadline_left() == Some(Duration::ZERO)
                {
                    return Ok(self.stop_for_ambiguous_popup());
                }
            }
        }
        // G32：PerfTrace 每 60s 一条（总耗时；分段耗时见 `run_step_inner` 内计时）。
        if self.perf_trace_due() {
            self.perf_last_log_at = Some(Instant::now());
            let total_ms = total.as_millis();
            let errors = self.consecutive_errors;
            self.emit_perf_trace(&Self::perf_trace_total_line(total_ms, errors));
            for summary in self.step_metrics.drain_lines() {
                self.emit_perf_trace(&summary);
            }
        }
        result
    }

    /// Bind a decision to the current observation before publishing gamepad input.
    fn execute_on_observation(
        &mut self,
        action: BotAction,
        obs: &Observation,
        evidence: FrameEvidence,
        captured_at_ms: u64,
        source: &mut dyn Capturer,
        pad: &mut dyn PadSink,
    ) -> (BotAction, Duration) {
        let timing = self.timing_frame.take();
        let foreground_notice_confirm = std::mem::take(&mut self.foreground_notice_confirm_this_tick)
            && action.is_confirm() && evidence.ocr == EvidenceOrigin::CurrentFrame;
        // Re-check at the hardware boundary as well as at scenario decision.
        if !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_))
            && !self.input_gap_left(Instant::now()).is_zero()
        {
            pad.publish(&PadState::neutral());
            pad.heartbeat(now_ms());
            return (BotAction::Nothing, Duration::ZERO);
        }
        // A back action from a mis-entered page has the same freshness requirement
        // as a direction or confirmation on the hub.
        let expected = if foreground_notice_confirm || obs.evidence_stale || obs.mostly_black {
            None
        } else {
            transition_expectation(self.last_page, &action)
        };
        let hub_confirm_without_focus = self.last_page == PageKind::MatchHub
            && action.is_confirm() && !evidence.visual_focus && !foreground_notice_confirm;
        let mut measured = MeasuredPad {
            sink: pad,
            submit: Duration::ZERO,
            pressed_at: None,
            released_at: None,
        };
        let action = if hub_confirm_without_focus || ((obs.evidence_stale || obs.mostly_black)
            && !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_))
        ) {
            BotAction::Nothing
        } else {
            action
        };
        let scenario_transition = self.active.filter(|_| action.is_confirm())
            .and_then(|i| self.scenarios[i].pending_ui_transition());
        let policy = std::mem::take(&mut self.confirm_pacing);
        let is_deferred = policy.deferred(&action) && !self.cfg.dry_run;
        let mut timing_release = None;
        let action = if is_deferred {
            if let Some((released_at, gap)) = self.press_and_release(&BotAction::Confirm, &mut measured) {
                let ready = released_at + gap;
                self.next_input_at = Some(ready);
                timing_release = Some(released_at);
                self.confirmed_after_release = None;
                source.discard_frames_before(released_at);
                if !self.step_interrupted() {
                    self.confirm_watch = measured.pressed_at.and_then(|pressed| policy.begin(pressed, ready));
                }
            }
            BotAction::Confirm
        } else {
            self.execute(action.clone(), &mut measured);
            action
        };
        if let Some(released_at) = measured.released_at.filter(|_| scenario_transition.is_some()) {
            source.discard_frames_before(released_at);
        }
        if let (Some(pressed_at), Some(expected)) = (measured.pressed_at, expected) {
            if scenario_transition.is_none() || measured.released_at.is_none() {
                source.discard_frames_before(pressed_at);
            }
            let event = NavigationEvent {
                frame: self.observation_sequence,
                captured_at_ms,
                scenario: self.active_scenario_id().unwrap_or_default().to_string(),
                from: self.last_page.describe(),
                expected,
                action: format!("{:?}", action.inner()),
                focus_before: obs.focused_hub_slot,
                observed_frame: None,
                observed_at_ms: None,
                observed: None,
                focus_after: None,
                ocr_words: 0,
                fresh_ocr: false,
                ignored_frames: 0,
                evidence_before: evidence,
                evidence_after: None,
            };
            self.navigation_events.push(event.clone());
            self.page_transition.observation = Some(event);
        }
        if !foreground_notice_confirm && (!is_deferred || scenario_transition.is_some())
            && wait_for_page_capture(self.last_page, &action, scenario_transition.is_some())
        {
            if let Some(released) = measured.released_at {
                self.page_transition.settle_after(released);
            }
        }
        if let Some((origin, pressed)) = timing.zip(measured.pressed_at) {
            if let Some(previous) = self.page_transition.trace.take() {
                self.emit_perf_trace(&previous.render(None, "已有下一次输入"));
            }
            // Only trace confirmed match destinations where validation is known.
            // Other UI changes are observations, not evidence a key was consumed.
            if (is_deferred && timing_release.is_some())
                || scenario_transition.is_some()
                || (self.last_page == PageKind::MatchStartPage && action.is_confirm())
            {
                self.page_transition.trace = Some(ActionTiming {
                    origin, pressed, released: timing_release.or(measured.released_at), scenario_transition,
                });
            }
        }
        if measured.pressed_at.is_some() && !matches!(action.inner(), BotAction::IdleTap) {
            self.pending_ui_refresh = true;
        }
        let action = if self.step_interrupted() && measured.pressed_at.is_none() {
            BotAction::Nothing
        } else {
            action
        };
        (action, measured.submit)
    }

    /// `run_step` 的内层（取帧 → 感知 → 决策 → 执行），带分段计时。
    fn run_step_inner(
        &mut self,
        capturer: &mut dyn Capturer,
        vision: &mut Vision,
        pad: &mut dyn PadSink,
        sample: Option<impl FnOnce(TrainingFrame)>,
    ) -> Result<BotAction, EngineError> {
        if self.stopped {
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
            if !self.step_interrupted()
                && self.ambiguous_popup_deadline_left() == Some(Duration::ZERO)
            {
                return Ok(self.stop_for_ambiguous_popup());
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
        let scenario_force_ocr = (!self.paused || self.step_once)
            && self.active.is_some_and(|i| self.scenarios[i].wants_fresh_ocr())
            && !mostly_black;
        let popup_force_ocr = !self.paused && !mostly_black
            && self.ambiguous_popup_retry.as_mut().is_some_and(|retry| {
                if retry.forced_reads >= AMBIGUOUS_POPUP_RETRIES {
                    return false;
                }
                retry.forced_reads += 1;
                true
            });
        let foreground_notice_force_ocr = self.foreground_notice_ocr_due(mostly_black, Instant::now());
        let force_ocr = scenario_force_ocr || popup_force_ocr || foreground_notice_force_ocr;
        let ObservedFrame { observation: obs, fresh_ocr, fresh_yolo } =
            self.observe_with_quality(frame, vision, force_ocr, Some(mostly_black))?;
        let frame_page = FramePage::new(&obs);
        let evidence = FrameEvidence::from_observation(
            &obs, fresh_ocr, fresh_yolo, self.cfg.yolo.enabled && vision.yolo.is_some(),
        );
        self.observation_sequence = self.observation_sequence.saturating_add(1);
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
                event.observed = Some(
                    frame_page.get(&self.match_brain).describe(),
                );
                event.focus_after = obs.focused_hub_slot;
                event.ocr_words = obs.word_count();
                event.fresh_ocr = fresh_ocr;
                event.evidence_after = Some(evidence);
                self.navigation_events.push(event);
            }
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
            self.stopped = true;
            self.stop_note = Some(note.into());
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
        let action = self.tick_frame(&frame_page, fresh_ocr, &mut reread);
        if let Some(cost) = fragment_cost { self.add_roi_ocr_cost(cost); }
        if let Some(perf) = &self.session_performance {
            perf.evaluated(self.last_ocr_cost, self.last_yolo_cost);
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
        let decision_cost = t_tick.elapsed();
        let tick_ms = decision_cost.as_millis();
        if !self.paused || self.last_page != previous {
            self.log_runtime_observation(previous, &obs, Instant::now());
        }
        // P1-5：执行前再检查一次——感知（OCR+YOLO）耗时近 1s，期间置位的
        // 停机信号不应再花按键保持时间才退出。
        if self.step_interrupted() {
            return Ok(BotAction::Nothing);
        }
        self.phase_probe.mark(EnginePhase::Input);
        let t_exec = Instant::now();
        if self.perf_trace_sink.is_some() {
            self.timing_frame = Some(FrameTiming {
                seq: self.observation_sequence, captured: native_capture_at, source: timestamp_source,
                dequeued: dequeued_at, inferred: observation_done,
            });
        }
        let (action, submit_cost) =
            self.execute_on_observation(action, &obs, evidence, captured_at_ms, captured.source, pad);
        let execute_cost = t_exec.elapsed();
        let exec_ms = execute_cost.as_millis();
        if self.perf_trace_sink.is_some() {
            self.step_metrics.record(captured.source.backend_name(), model, self.last_page, [
                Some(capture_cost), self.last_ocr_cost, self.last_yolo_cost,
                Some(decision_cost), Some(submit_cost), Some(execute_cost),
                native_capture_at.and_then(|at| dequeued_at.checked_duration_since(at)),
                self.last_full_ocr_cost, self.last_roi_ocr_cost,
            ]);
        }
        if self.perf_trace_sink.is_some()
            && !matches!(action.inner(), BotAction::Nothing | BotAction::Wait(_) | BotAction::IdleTap)
        {
            let page = self.last_page.describe();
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
            let ocr = Self::inference_cost(self.last_ocr_cost, true);
            let detect_enabled = self.cfg.yolo.enabled && vision.yolo.is_some();
            let yolo = Self::inference_cost(self.last_yolo_cost, detect_enabled);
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
mod tests {
    use super::*;

    #[test]
    fn stagnation_diagnostic_records_evidence_without_guessing_the_cause() {
        let stable = stall_observation(PageKind::HasConfirm, 3, Duration::from_secs(45), false);
        assert!(stable.contains("45 秒") && stable.contains("3 次操作"));
        assert!(stable.contains("采样的画面特征与焦点提示未观察到变化"));
        let changed = stall_observation(PageKind::HasConfirm, 4, Duration::from_secs(46), true);
        assert!(changed.contains("观测到部分画面特征或焦点提示变化"));
        assert!(changed.contains("无法据此确认游戏是否收到输入"));
        assert!(INPUT_DEAD_NOTE.contains("原因未确认"));
    }

    #[test]
    fn frame_transition_policy_tracks_hub_recovery_and_dialogs_but_not_match_input() {
        assert_eq!(transition_expectation(PageKind::MatchHub, &BotAction::Confirm), Some("模块入口"));
        assert_eq!(transition_expectation(PageKind::Unknown, &BotAction::Back.with_wait(2200)), Some("上一级页面"));
        assert_eq!(transition_expectation(PageKind::FullTime, &BotAction::Confirm), Some("确认后的页面"));
        assert_eq!(transition_expectation(PageKind::InMatch, &BotAction::Back), None);
    }
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use v2_vision::{Frame, Vision};

    #[test]
    fn runtime_logs_do_not_report_stale_ocr_and_are_throttled() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::clone(&lines);
        let mut engine = BotEngine::new(AppConfig::default());
        engine.set_perf_trace_sink(Box::new(move |s| out.lock().unwrap().push(s.to_owned())));
        let now = Instant::now();
        let mut obs = Observation {
            evidence_stale: true,
            words: vec![Word { text: "比赛历史".to_owned(), x: 0.2, y: 0.2, w: 0.1, h: 0.03, score: 0.98 }],
            ..Observation::default()
        };
        engine.log_runtime_observation(PageKind::Unknown, &obs, now);
        assert!(lines.lock().unwrap().is_empty());
        engine.log_runtime_observation(PageKind::Unknown, &obs, now + Duration::from_millis(1200));
        assert_eq!(lines.lock().unwrap().len(), 1);
        obs.evidence_stale = false;
        engine.last_page = PageKind::MatchHistory;
        engine.runtime_raw_ocr.push("比賽歷史".to_owned());
        engine.log_runtime_observation(PageKind::Unknown, &obs, now + Duration::from_secs(2));
        engine.log_runtime_observation(PageKind::MatchHistory, &obs, now + Duration::from_secs(3));
        let log = lines.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert!(log[1].contains("同帧识别已恢复"));
        assert!(log[2].contains("界面：比赛历史页"));
        assert!(log[3].contains("[OCR原文] 比賽歷史"));
    }

    /// 只记调用次数与累计时长的 `PadSink`：证明执行段耗时来自动作
    /// 自身的等待，而不是某次 `publish`/`heartbeat` 被拖住。
    struct RecordingPad {
        publish_calls: u32,
        publish_total: Duration,
        heartbeat_calls: u32,
    }

    impl RecordingPad {
        fn new() -> Self {
            Self {
                publish_calls: 0,
                publish_total: Duration::ZERO,
                heartbeat_calls: 0,
            }
        }
    }

    impl PadSink for RecordingPad {
        fn publish(&mut self, _state: &PadState) {
            let t0 = Instant::now();
            self.publish_calls += 1;
            self.publish_total += t0.elapsed();
        }

        fn heartbeat(&mut self, _now_ms: u64) {
            self.heartbeat_calls += 1;
        }

        fn panic_release(&mut self) {}
    }

    #[test]
    fn pending_pause_interrupts_wait_and_prevents_later_non_neutral_input() {
        use std::cell::RefCell;
        #[derive(Default)]
        struct InputLog(RefCell<Vec<PadState>>);
        impl PadSink for InputLog {
            fn publish(&mut self, state: &PadState) { self.0.borrow_mut().push(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        let mut engine = BotEngine::new(AppConfig::default());
        let pause = Arc::new(AtomicBool::new(true));
        engine.set_pause_requested_flag(Arc::clone(&pause));
        let mut output = InputLog::default();
        engine.execute(BotAction::Confirm, &mut output);
        assert_eq!(&*output.0.borrow(), &[PadState::neutral()]);
        assert!(engine.sleep_interruptible(5000));

        pause.store(false, Ordering::Release);
        assert!(!engine.sleep_interruptible(0));
        assert!(!engine.is_stopped());
    }

    #[test]
    fn releases_previous_input_before_native_capture_can_stall() {
        use std::cell::Cell;
        struct ProbePad<'a>(&'a Cell<PadState>);
        impl PadSink for ProbePad<'_> {
            fn publish(&mut self, state: &PadState) { self.0.set(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        struct StalledCapture<'a>(&'a Cell<PadState>);
        impl Capturer for StalledCapture<'_> {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
                assert_eq!(self.0.get(), PadState::neutral());
                Err(io::Error::new(io::ErrorKind::TimedOut, "simulated capture stall"))
            }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        let state = Cell::new(BotEngine::action_to_pad_state(BotAction::Confirm));
        let result = capture_with_released_input(&mut StalledCapture(&state), &mut ProbePad(&state));
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::TimedOut));
        assert_eq!(state.get(), PadState::neutral());
    }

    #[test]
    fn phase_probe_distinguishes_capture_and_inference_and_resets() {
        let probe = EnginePhaseProbe::default();
        {
            let _reset = ClearPhase(probe.clone());
            probe.mark(EnginePhase::Capture);
            assert_eq!(probe.label(), Some("抓图"));
            probe.mark(EnginePhase::Inference);
            assert_eq!(probe.label(), Some("OCR / YOLO 识别"));
        }
        assert_eq!(probe.label(), None);
    }

    fn test_engine() -> BotEngine {
        BotEngine::new(AppConfig::default())
    }

    #[test]
    fn account_rotation_requires_real_completion_and_survives_side_channel_poll() {
        let mut cfg = AppConfig::default();
        cfg.weekly.stop_after_matches = 1;
        let mut engine = BotEngine::new(cfg);
        engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        assert!(engine.set_active("intlweekly"));
        assert!(!engine.task_completed());
        engine.note_match_done(false);
        assert!(engine.is_stopped());
        assert!(engine.task_completed());
        let _ = engine.poll_side_channels();
        assert!(engine.task_completed());
        engine.reset_session();
        assert!(!engine.task_completed());
        engine.stopped = true;
        assert!(!engine.task_completed());
    }

    /// 任务 5 的算术证据：`Wait(1500)` 执行耗时 ≈1500ms（复验 3 采到的
    /// 执行段 1516ms 就是它 + 约 16ms 线程调度超调），而 `publish`
    /// 本身几乎不耗时——执行段不是代理确认超时。
    #[test]
    fn wait_1500_costs_about_1500ms_and_pad_publish_is_free() {
        let mut engine = test_engine();
        let mut pad = RecordingPad::new();
        let t0 = Instant::now();
        engine.execute(BotAction::Wait(1500), &mut pad);
        let elapsed = t0.elapsed();
        assert!(
            elapsed >= Duration::from_millis(1400),
            "Wait(1500) 至少等满 1500ms，实测 {}ms",
            elapsed.as_millis()
        );
        assert!(
            elapsed < Duration::from_millis(3000),
            "Wait(1500) 不应远超 1500ms，实测 {}ms",
            elapsed.as_millis()
        );
        assert!(
            pad.publish_total < Duration::from_millis(100),
            "publish 累计耗时应可忽略，实测 {}ms",
            pad.publish_total.as_millis()
        );
        assert_eq!(pad.publish_calls, 1, "Wait 只发一次中性状态");
    }

    /// 对照：一次普通按键（hold ≤130ms + gap ≤220ms，抖动有上限）远不到
    /// 1516ms，所以复验 3 的执行段不可能是“按键本身慢”。
    #[test]
    fn plain_press_costs_far_less_than_1500ms() {
        let mut engine = test_engine();
        let mut pad = RecordingPad::new();
        let t0 = Instant::now();
        engine.execute(BotAction::Confirm, &mut pad);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(1000),
            "单次按键应 <1000ms，实测 {}ms",
            elapsed.as_millis()
        );
    }

    /// 任务 7：接了 sink 后 PerfTrace 行走 sink，不再只打 `eprintln!`；
    /// 节流门首条放行、60s 内拦下、60s 后再次放行。
    #[test]
    fn perf_trace_sink_receives_line_and_gate_throttles() {
        let mut engine = test_engine();
        let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let lines2 = Arc::clone(&lines);
        engine.set_perf_trace_sink(Box::new(move |line: &str| {
            lines2.lock().unwrap().push(line.to_string());
        }));
        assert!(engine.perf_trace_due(), "首条应放行");
        engine.emit_perf_trace(&BotEngine::perf_trace_segments_line(
            7,
            360,
            16,
            1516,
            &BotAction::Wait(1500),
        ));
        {
            let got = lines.lock().unwrap();
            assert_eq!(got.len(), 1);
            assert!(got[0].contains("执行 1516ms"), "行里应有执行段：{}", got[0]);
            assert!(
                got[0].contains("动作 Wait(1500)"),
                "行里应标明动作：{}",
                got[0]
            );
        }
        engine.perf_last_log_at = Some(Instant::now());
        assert!(!engine.perf_trace_due(), "60s 内第二条应拦下");
        engine.perf_last_log_at = Some(Instant::now() - Duration::from_secs(61));
        assert!(engine.perf_trace_due(), "60s 后应再次放行");
    }

    /// G-match_id：id 格式 `M{YYYYMMDD}-{HHMMSS}-{seq:03}`。
    #[test]
    fn format_match_id_shape() {
        let id = format_match_id(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000),
            7,
        );
        assert!(id.starts_with('M'), "id 应以 M 开头：{id}");
        assert!(id.ends_with("-007"), "seq 应为 3 位：{id}");
        assert_eq!(
            id.len(),
            "M20261205-123045-007".len(),
            "id 长度应固定：{id}"
        );
    }

    fn empty_obs() -> Observation {
        Observation {
            ..Default::default()
        }
    }

    /// G-match_id：开赛生成 id → FullTime 可信关场排出记录（含 id/时长/关键场），
    /// 取走后不再重复排出。
    #[test]
    fn successful_restart_counts_the_active_match_as_skipped_once() {
        let mut engine = test_engine();
        let obs = empty_obs();
        engine.match_brain.observe_page(PageKind::InMatch, &obs);
        engine.observe_match_session(PageKind::InMatch, &obs);
        engine.force_match_started_secs_ago(300);
        engine.note_restart_result(false);
        assert!(engine.match_active());
        assert_eq!(engine.skipped_matches(), 0);
        engine.note_restart_result(true);
        engine.note_restart_result(true);
        engine.observe_match_session(PageKind::MatchHub, &obs);
        assert_eq!(engine.skipped_matches(), 1);
        assert_eq!(engine.matches_done(), 0);
        assert!(!engine.match_brain.in_match_recently());
    }

    #[test]
    fn textless_reconnect_never_guesses_a_button() {
        let mut engine = test_engine();
        let mut obs = empty_obs();
        obs.probes.has_pixels = true;
        obs.probes.dialog_panel_on_black = true;
        assert_eq!(engine.tick(&obs), BotAction::Wait(RECONNECT_PENDING_WAIT_MS));
        assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
    }

    #[test]
    fn reaching_target_after_handoff_records_both_matches_and_stops_without_confirm() {
        let path = std::env::temp_dir().join(format!(
            "v2-stats-handoff-{}-{}.json",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let mut cfg = AppConfig::default();
        cfg.weekly.stop_after_matches = 1;
        let mut engine = BotEngine::new(cfg);
        let writer = DailyStatsWriter::new(&path).unwrap();
        engine.set_daily_stats_writer(writer.clone(), 0);
        engine.register(Box::new(PlainScenario));
        engine.register(Box::new(crate::scenarios::weekly::WeeklyScenario::new()));
        let mut full_time = words_obs(&["Full Time"]);
        full_time.words[0].y = 0.10;
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        engine.force_match_started_secs_ago(300);
        engine.tick(&full_time);
        assert_eq!(engine.matches_done(), 1);

        assert!(engine.set_active("intlweekly"));
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        engine.force_match_started_secs_ago(300);
        assert_eq!(engine.tick(&full_time), BotAction::Nothing);
        assert!(engine.is_stopped());
        assert!(writer.wait_until_saved(Duration::from_secs(2)));
        let store = DailyStatsStore::new(&path);
        assert_eq!(store.data().days.values().map(|day| day.matches).sum::<i32>(), 2);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn release_replay_settlement_is_recorded_once() {
        let mut engine = test_engine();
        let obs = empty_obs();
        engine.observe_match_session(PageKind::InMatch, &obs);
        let id = engine
            .current_match_id()
            .expect("开赛应生成 match_id")
            .to_string();
        assert!(id.starts_with('M'));
        // 关键场证据：本场见过关键比赛文案。
        engine.observe_match_session(PageKind::KeyMatchDialog, &obs);
        engine.force_match_started_secs_ago(300);
        engine.observe_match_session(PageKind::FullTime, &obs);
        assert_eq!(engine.current_match_id(), None, "关场应清掉当前 id");
        let done = engine
            .take_finished_match()
            .expect("可信关场应排出 FinishedMatch");
        assert_eq!(done.match_id, id);
        assert!(done.key_match, "见过关键比赛证据应记关键场");
        assert!(
            done.duration_secs >= 300,
            "时长应按开赛时刻算：{}",
            done.duration_secs
        );
        for _ in 0..3 {
            engine.observe_match_session(PageKind::FullTime, &obs);
            assert_eq!(engine.take_finished_match(), None, "重复终场画面不重复归档");
        }
        // 下一场 seq 递增，id 不同（先复位清掉 90s 重开冷却与须见菜单门，
        // 否则同一拍内重开会被门挡住——门本身是既有行为）。
        engine.reset_match_session();
        engine.observe_match_session(PageKind::InMatch, &obs);
        let id2 = engine.current_match_id().expect("第二场应有新 id");
        assert_ne!(id2, id, "两场 id 不应相同");
        assert!(id2.ends_with("-002"), "第二场 seq 应为 002：{id2}");
    }

    /// G-match_id：超时关场（5 分钟无比赛特征）不清场次也不产生记录，但 id 清掉。
    #[test]
    fn match_id_timeout_closes_without_record() {
        let mut engine = test_engine();
        let obs = empty_obs();
        engine.observe_match_session(PageKind::InMatch, &obs);
        assert!(engine.current_match_id().is_some());
        engine.force_match_started_secs_ago(600);
        // 5 分钟无比赛特征：任意非比赛页即超时收尾。
        engine.observe_match_session(PageKind::Unknown, &obs);
        assert_eq!(engine.current_match_id(), None);
        assert_eq!(engine.take_finished_match(), None, "超时关场不应产生记录");
        assert_eq!(engine.matches_done(), 0, "超时关场不计场次");
    }

    /// 分段行格式：复验 3 的三条采样应原样落进同一行。
    #[test]
    fn perf_trace_lines_format() {
        let total = BotEngine::perf_trace_total_line(1751, 0);
        assert_eq!(total, "[PerfTrace] run_step 总耗时 1751ms（连续异常 0 次）");
        let seg = BotEngine::perf_trace_segments_line(3, 229, 1, 1516, &BotAction::Wait(1500));
        assert_eq!(
            seg,
            "[PerfTrace] 捕获 3ms / 感知 229ms / 决策 1ms / 执行 1516ms / 动作 Wait(1500)"
        );
    }

    // ---- P1-4：LeaguePage 菜单认领走场景 `is_at_menu` ----

    /// P1-4 测试桩：认领“含前往比赛的帧”为菜单（组别主页形态），其余帧不认领。
    struct ClaimMenuScenario;

    impl Scenario for ClaimMenuScenario {
        fn id(&self) -> &'static str {
            "stub-menu"
        }

        fn reset(&mut self) {}

        fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
            BotAction::Nothing
        }

        fn is_at_menu(&self, obs: &Observation) -> bool {
            obs.contains_joined("前往比赛")
        }
    }

    /// P1-4 测试桩：不重写 `is_at_menu`（默认 false，永不认领）。
    struct PlainScenario;

    impl Scenario for PlainScenario {
        fn id(&self) -> &'static str {
            "stub-plain"
        }

        fn reset(&mut self) {}

        fn step(&mut self, _obs: &Observation, _cfg: &AppConfig) -> BotAction {
            BotAction::Nothing
        }
    }

    /// 含给定词块的观测（P1-4：LeaguePage + 前往比赛 = 组别主页形态）。
    fn words_obs(texts: &[&str]) -> Observation {
        let words = texts
            .iter()
            .enumerate()
            .map(|(i, t)| Word {
                text: (*t).to_string(),
                x: 0.1 + i as f32 * 0.1,
                y: 0.1,
                w: 0.1,
                h: 0.05,
                score: 0.9,
            })
            .collect();
        Observation {
            words,
            ..Default::default()
        }
    }

    #[test]
    fn active_match_fast_confirm_handles_clear_and_unknown_transitions() {
        let mut engine = test_engine();
        let mut skip = words_obs(&["跳过"]);
        skip.words[0].y = 0.85;
        assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &skip, true).is_none());

        engine.force_match_started_secs_ago(60);
        engine.match_brain.observe_page(PageKind::InMatch, &empty_obs());
        let expected = Some(BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS));
        assert_eq!(engine.fast_match_transition_confirm(PageKind::Unknown, &skip, true), expected);
        assert_eq!(engine.confirm_pacing, ConfirmPacing::Cutscene);

        let mut unknown = words_obs(&["下半场"]);
        unknown.probes.pitch_like = true;
        assert_eq!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, true), expected);
        assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, false).is_none());
        unknown.probes.dialog_panel_on_black = true;
        assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &unknown, true).is_none());

        let no_old_frame = Observation { evidence_stale: true, ..skip.clone() };
        assert!(engine.fast_match_transition_confirm(PageKind::Unknown, &no_old_frame, true).is_none());
        for page in [PageKind::KeyMatchDialog, PageKind::DifficultyPage, PageKind::FullTime, PageKind::MatchPause] {
            assert!(engine.fast_match_transition_confirm(page, &skip, true).is_none());
        }
        let risky = words_obs(&["退出", "跳过"]);
        assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &risky, true).is_none());
        let mut incomplete = skip.clone();
        incomplete.probes.unlabelled_popup_button = true;
        assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &incomplete, true).is_none());
        let mut dual = skip.clone();
        dual.detects = [0.4, 0.6].into_iter().map(|x| Detect {
            c: 2, s: 0.9, x, y: 0.70, w: 0.05, h: 0.05,
        }).collect();
        assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &dual, true).is_none());
        engine.match_brain.observe_page(PageKind::FullTime, &words_obs(&["全场结束"]));
        assert!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &skip, true).is_none());
    }

    #[test]
    fn cutscene_wait_preserves_input_and_original_fallback() {
        #[derive(Default)]
        struct Source(Option<Instant>);
        impl Capturer for Source {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "cutscene fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
            fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
        }
        #[derive(Default)]
        struct Pad(Vec<PadState>);
        impl PadSink for Pad {
            fn publish(&mut self, s: &PadState) { self.0.push(*s); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }

        let mut cfg = AppConfig::default();
        cfg.timing.human_pacing_enabled = false;
        cfg.timing.tap_hold_ms = 30;
        cfg.timing.tap_gap_ms = 40;
        let mut engine = BotEngine::new(cfg);
        let mut pad = Pad::default();
        let mut source = Source::default();
        let mut old = words_obs(&["比赛回放", "跳过"]);
        old.words[1].y = 0.85;
        engine.force_match_started_secs_ago(60);
        engine.match_brain.observe_page(PageKind::InMatch, &old);
        let action = BotAction::Confirm.with_wait(CUTSCENE_CONFIRM_WAIT_MS);
        assert!(engine.can_watch_cutscene_confirm(PageKind::HasConfirm, &old, &action));
        assert!(!engine.can_watch_cutscene_confirm(PageKind::MatchPause, &old, &action));
        assert!(!engine.can_watch_cutscene_confirm(PageKind::HasConfirm, &words_obs(&["付款确认"]), &action));

        assert_eq!(engine.fast_match_transition_confirm(PageKind::HasConfirm, &old, true), Some(action.clone()));
        let start = Instant::now();
        let evidence = FrameEvidence::from_observation(&old, true, false, false);
        let (sent, _) = engine.execute_on_observation(action, &old, evidence, 0, &mut source, &mut pad);
        assert_eq!(sent, BotAction::Confirm);
        assert_eq!(pad.0, [PadState::neutral().with_button(buttons::A), PadState::neutral()]);
        assert!(start.elapsed() >= Duration::from_millis(30), "hold unchanged");
        let released = source.0.unwrap();
        assert_eq!(engine.next_input_at, Some(released + Duration::from_millis(40)));
        let deadline = engine.confirm_watch.unwrap().expires;
        assert_eq!(deadline, released + Duration::from_millis(640));
        let t = deadline - Duration::from_millis(300);
        let no_update = empty_obs();
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&old), true, t), Some(BotAction::Wait(100)));
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&no_update), true, t), Some(BotAction::Wait(100)));
        let stale = Observation { evidence_stale: true, ..words_obs(&["全场结束"]) };
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&stale), true, t), Some(BotAction::Wait(100)));
        let black = Observation { mostly_black: true, ..Default::default() };
        assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&black), true, t), Some(BotAction::Wait(100)));
        let poll = engine.tick(&old);
        assert!(matches!(poll, BotAction::Wait(_)));
        engine.execute(poll, &mut pad);
        assert_eq!(pad.0.iter().filter(|p| **p != PadState::neutral()).count(), 1);
        assert!(engine.cutscene_observation_wait(&FramePage::new(&old), true, deadline).is_none());
        assert!(engine.confirm_watch.is_none());
    }

    #[test]
    fn cutscene_wait_releases_only_on_fresh_real_destination() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for tier in [v2_core::config::OcrModelTier::Tiny, v2_core::config::OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(
                &repo.join("src/EfootballBot/models"),
                v2_vision::Ep::Cpu,
                v2_vision::VisionOptions { tier, ..Default::default() },
            ).expect("shipping models");
            let now = Instant::now();
            let live = test_engine().observe(&match_wake_fixture("inmatch_user_1.png"), &mut vision).unwrap();
            let replay = test_engine().observe(&match_wake_fixture("inmatch_popup_tr.png"), &mut vision).unwrap();
            let mut engine = test_engine();
            engine.match_brain.observe_page(PageKind::InMatch, &live);
            engine.confirm_watch = ConfirmPacing::Cutscene.begin(now, now);
            let t = now + Duration::from_millis(150);
            assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&replay), true, t), Some(BotAction::Wait(100)), "{tier:?} replay");
            assert_eq!(engine.cutscene_observation_wait(&FramePage::new(&live), false, t), Some(BotAction::Wait(100)), "{tier:?} cached live");
            assert!(engine.cutscene_observation_wait(&FramePage::new(&live), true, t).is_none(), "{tier:?} fresh live");
            assert!(engine.confirm_watch.is_none());
        }
    }

    #[test]
    fn page_capture_settle_does_not_delay_navigation_focus_or_live_skips() {
        assert_eq!(PAGE_CAPTURE_SETTLE, Duration::from_secs(1));
        for action in [BotAction::DpadRight, BotAction::DpadUp] {
            assert!(!wait_for_page_capture(PageKind::MatchHub, &action, false));
        }
        assert!(wait_for_page_capture(PageKind::MatchHub, &BotAction::Confirm, false));
        assert!(wait_for_page_capture(PageKind::Unknown, &BotAction::Confirm, true));
        assert!(!wait_for_page_capture(PageKind::InMatch, &BotAction::Confirm, false));
        assert!(!wait_for_page_capture(PageKind::HasConfirm, &BotAction::Confirm, false));
        assert!(!wait_for_page_capture(PageKind::InMatch, &BotAction::Back, false));
    }

    #[test]
    fn confirmation_pacing_keeps_ordinary_fixed_and_replay_deadlines_distinct() {
        let press = Instant::now();
        let input_ready = press + Duration::from_millis(350);
        for wait in [ORDINARY_CONFIRM_WAIT_MS, crate::popup_brain::ORDINARY_CONFIRM_RETRY_WAIT_MS] {
            assert!(!ConfirmPacing::Ordinary.deferred(&BotAction::Confirm.with_wait(wait)));
        }
        assert!(ConfirmPacing::Ordinary.begin(press, input_ready).is_none());
        let replay = ConfirmPacing::VerifiedReplay.begin(press, input_ready).unwrap();
        assert_eq!(replay.expires, press + Duration::from_millis(2000));
        let cutscene = ConfirmPacing::Cutscene.begin(press, input_ready).unwrap();
        assert_eq!(cutscene.expires, input_ready + Duration::from_millis(600));
        for policy in [ConfirmPacing::VerifiedReplay, ConfirmPacing::Cutscene] {
            assert!(!policy.deferred(&BotAction::Back.with_wait(policy.recheck_ms())));
        }
    }

    #[test]
    fn post_release_gap_checks_new_pixels_but_never_sends_a_second_key_early() {
        let mut engine = test_engine();
        let start = Instant::now();
        let ready = start + Duration::from_secs(1);
        let settlement = words_obs(&["全场结束", "比赛数据"]);
        engine.next_input_at = Some(ready);
        engine.confirm_watch = ConfirmPacing::Cutscene.begin(start, ready);
        engine.last_ocr_frame = Some(42);
        let frame = FramePage::new(&settlement);
        assert_eq!(engine.gap_observation_wait(&frame, true, start), Some(BotAction::Wait(100)));
        assert_eq!(engine.confirmed_after_release, Some(42));
        let mut pad = RecordingPad::new();
        engine.execute(BotAction::Confirm, &mut pad);
        assert_eq!(engine.liveness_actions, 0, "dispatch did not press during the gap");

        // The capture after the gap may reuse the proof only with identical
        // pixels and current probes, not a changed or unreadable image.
        assert!(engine.gap_observation_wait(&frame, false, ready).is_none());
        engine.last_ocr_frame = Some(43);
        assert_eq!(engine.cutscene_observation_wait(&frame, false, ready), Some(BotAction::Wait(100)));
        assert_eq!(engine.confirmed_after_release, None);
        assert!(engine.cutscene_observation_wait(&frame, true, ready).is_none());

        engine.next_input_at = Some(ready);
        engine.reset_session();
        assert_eq!(engine.next_input_at, Some(ready), "switch/reset cannot shorten physical gap");
    }

    #[test]
    fn post_release_verified_popup_reuses_identical_proof_after_the_gap() {
        let mut engine = test_engine();
        let now = Instant::now();
        let ready = now + Duration::from_millis(220);
        let settlement = words_obs(&["全场结束", "比赛数据"]);
        engine.confirm_watch = ConfirmPacing::VerifiedReplay.begin(now, ready);
        engine.next_input_at = Some(ready);
        engine.last_ocr_frame = Some(100);
        let frame = FramePage::new(&settlement);
        assert!(engine.gap_observation_wait(&frame, true, now).is_some());
        assert_eq!(engine.confirmed_after_release, Some(100));
        assert!(engine.gap_observation_wait(&frame, false, ready).is_none());
        assert!(engine.wait_after_popup_confirm(PageKind::FullTime, &settlement, false).is_none());
        assert!(engine.confirm_watch.is_none());
    }

    #[test]
    fn same_frame_page_rechecks_context_and_uses_new_evidence() {
        let o = words_obs(&["继续"]);
        let frame = FramePage::new(&o);
        let mut brain = MatchBrain::new();
        assert_eq!(frame.get(&brain), PageKind::Unknown);
        brain.observe_page(PageKind::BootSplash, &o);
        assert_eq!(frame.get(&brain), PageKind::HasConfirm);

        let mut next = o.clone();
        next.replace_words(words_obs(&["付款确认"]).words);
        assert_eq!(FramePage::new(&next).get(&brain), PageKind::PaymentConfirmDialog);

        let mut pitch = empty_obs();
        pitch.probes.top_right_has_content = true;
        let memo = FramePage::new(&pitch);
        assert_eq!(memo.get(&brain), PageKind::Unknown);
        brain.observe_page(PageKind::InMatch, &pitch);
        assert_eq!(memo.get(&brain), PageKind::InMatch);

        let scored = Observation {
            detects: vec![Detect { c: 4, s: 0.6, x: 0.2, y: 0.2, w: 0.1, h: 0.1 }],
            ..Default::default()
        };
        brain.set_min_score(0.5);
        let memo = FramePage::new(&scored);
        assert_eq!(memo.get(&brain), PageKind::MainMenu);
        brain.set_min_score(0.9);
        assert_eq!(memo.get(&brain), PageKind::Unknown);
    }

    #[test]
    fn release_replay_real_frames_match_uncached_decisions() {
        use crate::scenarios::{MyLeagueScenario, WeeklyScenario, AiLadderScenario};
        use v2_core::config::OcrModelTier;

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // Keep frames in flow order with both real focus changes and mode switches.
        let fixtures = [
            ("intlboot/boot_splash.png", 0),
            ("intlboot/inbox_popup.png", 0),
            ("matchhub_user_1.png", 0),
            ("matchhub_user_2.png", 0),
            ("user_focus_go.png", 0),
            ("keymatch_p3.png", 0),
            ("difficulty_3.png", 0),
            ("difficulty_2.png", 0),
            ("match_start_page.png", 0),
            ("inmatch_user_1.png", 0),
            ("inmatch_popup_tr.png", 0),
            ("fulltime_user_1.png", 0),
            ("postmatch_popup_2.png", 0),
            ("weekly/weekly_hub.png", 1),
            ("weekly/weekly_event_home_popup.png", 1),
            ("weekly/wk_difficulty_focus.png", 1),
            ("cnmatch/cn_ladder_mode_select_20261120.png", 2),
            ("rank_progress_20261107.png", 2),
            ("cnmatch/cn_reconnect_popup_20261120.png", 2),
        ];
        let mut prepared = Vec::new();
        for tier in [OcrModelTier::Tiny, OcrModelTier::Small] {
            let mut vision = Vision::from_models_dir(
                &repo.join("src/EfootballBot/models"), v2_vision::Ep::Cpu,
                v2_vision::VisionOptions { tier, ..Default::default() },
            ).expect("load shipped OCR and YOLO");
            for (file, mode) in fixtures {
                let frame = match_wake_fixture(file);
                let mut observer = test_engine();
                let observation = observer.observe(&frame, &mut vision).expect(file);
                assert!(!observation.evidence_stale, "{tier:?} {file}");
                prepared.push((file, mode, tier, observation));
            }
        }

        fn replay(
            prepared: &[(&str, usize, OcrModelTier, Observation)], bypass: bool,
        ) -> (Vec<String>, Duration) {
            let mut engines = [test_engine(), test_engine(), test_engine()];
            engines[0].register(Box::new(MyLeagueScenario::new()));
            engines[1].register(Box::new(WeeklyScenario::new()));
            engines[2].register(Box::new(AiLadderScenario::new()));
            let mut trace = Vec::new();
            let mut time = Duration::ZERO;
            for (i, (file, mode, tier, obs)) in prepared.iter().enumerate() {
                if i > 0 && tier != &prepared[i - 1].2 {
                    for engine in &mut engines { engine.reset_session(); }
                }
                let engine = &mut engines[*mode];
                let mut page = FramePage::new(obs);
                page.bypass = bypass;
                let start = Instant::now();
                let action = engine.tick_frame(&page, true, &mut |_| None);
                time += start.elapsed();
                trace.push(format!("{tier:?} {file} {action:?} {:?} {:?} {:?} {:?} {} {} {}",
                    engine.last_page, page.get(&engine.match_brain), obs.focused_hub_slot,
                    obs.probes.league_difficulty, engine.division_number(), engine.rating(),
                    engine.matches_done()));
            }
            (trace, time)
        }
        let (old, _) = replay(&prepared, true);
        let (new, _) = replay(&prepared, false);
        assert_eq!(new, old);

        if std::env::var_os("V2_SAME_FRAME_BENCH").is_some() {
            let mut baseline = Vec::new();
            let mut cached = Vec::new();
            for i in 0..101 {
                // Alternate which path runs first to reduce thermal/order effects.
                let (a, b) = if i % 2 == 0 {
                    (replay(&prepared, true), replay(&prepared, false))
                } else {
                    let b = replay(&prepared, false);
                    (replay(&prepared, true), b)
                };
                assert_eq!(a.0, b.0);
                if i > 0 {
                    baseline.push(a.1.as_secs_f64() * 1e6 / prepared.len() as f64);
                    cached.push(b.1.as_secs_f64() * 1e6 / prepared.len() as f64);
                }
            }
            baseline.sort_unstable_by(f64::total_cmp);
            cached.sort_unstable_by(f64::total_cmp);
            eprintln!("decision only ({} real observations): baseline median {:.2} µs P95 {:.2} µs; same-frame median {:.2} µs P95 {:.2} µs",
                prepared.len(), baseline[49], baseline[94], cached[49], cached[94]);
        }
    }

    #[test]
    fn borderline_hub_waits_once_for_a_fresh_observation() {
        let mut engine = test_engine();
        let hub = Observation {
            hub_focus_needs_retry: true,
            ..words_obs(&["比赛", "活动", "我的联赛"])
        };
        assert_eq!(engine.tick(&hub), BotAction::Wait(150));
        let stale = Observation { evidence_stale: true, ..hub.clone() };
        assert_eq!(engine.tick(&stale), BotAction::Wait(100));
        assert_ne!(engine.tick(&hub), BotAction::Wait(150));
        let certain = Observation { hub_focus_needs_retry: false, ..hub.clone() };
        assert_ne!(engine.tick(&certain), BotAction::Wait(150));
        assert_eq!(engine.tick(&hub), BotAction::Wait(150));
    }

    #[test]
    fn league_fragment_reread_runs_only_after_fresh_observation_reaches_scenario() {
        let mut engine = test_engine();
        for scenario in crate::scenarios::all_scenarios() {
            engine.register(scenario);
        }
        assert!(engine.set_active("intl"));
        let unknown = words_obs(&["a", "b"]);
        let stale = Observation { evidence_stale: true, ..unknown.clone() };
        let calls = std::cell::Cell::new(0);
        let mut reread = |base: &Observation| {
            assert!(!base.evidence_stale);
            calls.set(calls.get() + 1);
            Some(words_obs(&["前往比赛", "比赛记录"]))
        };
        engine.tick_with_fragment_reread(&unknown, true, &mut reread);
        assert_eq!(calls.get(), 0);
        assert_eq!(engine.tick_with_fragment_reread(&stale, false, &mut reread), BotAction::Wait(100));
        assert_eq!(calls.get(), 0);
        assert_ne!(engine.tick_with_fragment_reread(&unknown, true, &mut reread), BotAction::Wait(600));
        assert_eq!(calls.get(), 1);
    }

    fn generic_popup_observation(ambiguous: bool) -> Observation {
        let mut obs = Observation {
            words: vec![Word {
                text: "OK".into(), x: 0.47, y: 0.54, w: 0.06, h: 0.035, score: 0.99,
            }],
            ..Default::default()
        };
        obs.probes.has_pixels = true;
        obs.probes.unlabelled_popup_button = ambiguous;
        obs.popup_buttons = PopupBrain::find_buttons(&obs);
        obs.popup_buttons[0].luma = 235;
        obs.popup_buttons[0].accent = 0.8;
        obs
    }

    #[test]
    fn ambiguous_popup_stops_after_fresh_rereads_not_cached_ticks() {
        let mut engine = test_engine();
        let obs = generic_popup_observation(true);
        assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        for _ in 0..150 {
            assert_eq!(
                engine.tick_with_fragment_reread(&obs, false, &mut |_| None),
                BotAction::Wait(MULTI_BUTTON_WAIT_MS)
            );
        }
        for _ in 1..AMBIGUOUS_POPUP_RETRIES {
            assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        }
        assert_eq!(engine.tick(&obs), BotAction::Nothing);
        assert!(engine.is_stopped());
        assert_eq!(engine.take_stop_note().as_deref(), Some(AMBIGUOUS_POPUP_NOTE));
        assert!(engine.take_failure_dump_request());
        assert_eq!(engine.tick(&generic_popup_observation(false)), BotAction::Nothing);
    }

    #[test]
    fn ambiguous_popup_timeout_handles_stale_frames_but_excludes_paused_time() {
        let mut engine = test_engine();
        let obs = generic_popup_observation(true);
        assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        engine.set_paused(true);
        engine.ambiguous_popup_retry.as_mut().unwrap().since -= AMBIGUOUS_POPUP_TIMEOUT;
        let stale = Observation { evidence_stale: true, ..obs.clone() };
        assert_eq!(engine.tick(&stale), BotAction::Nothing);
        assert!(!engine.is_stopped());
        engine.set_paused(false);
        assert_eq!(engine.tick(&stale), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        engine.ambiguous_popup_retry.as_mut().unwrap().since -= AMBIGUOUS_POPUP_TIMEOUT;
        assert_eq!(engine.tick(&stale), BotAction::Nothing);
        assert_eq!(engine.take_stop_note().as_deref(), Some(AMBIGUOUS_POPUP_NOTE));
    }

    #[test]
    fn ambiguous_popup_verifies_focus_then_rearms_on_reentry() {
        let mut engine = test_engine();
        let ambiguous = generic_popup_observation(true);
        let single = generic_popup_observation(false);
        assert_eq!(engine.tick(&single), BotAction::Confirm.with_wait(2000));
        assert_eq!(engine.tick(&ambiguous), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        // A disappearing shape is not enough to prove that the obscured button is gone.
        assert_eq!(engine.tick(&single), BotAction::Wait(MULTI_BUTTON_WAIT_MS));

        let mut both = single.clone();
        both.words.push(Word {
            text: "取消".into(), x: 0.47, y: 0.65, w: 0.06, h: 0.035, score: 0.99,
        });
        both.popup_buttons = PopupBrain::find_buttons(&both);
        for button in &mut both.popup_buttons {
            button.luma = if button.is_confirm { 235 } else { 90 };
        }
        let stale = Observation { evidence_stale: true, ..both.clone() };
        assert_eq!(engine.tick(&stale), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        assert_eq!(engine.tick(&both), BotAction::Confirm.with_wait(2000));
        assert!(engine.ambiguous_popup_retry.is_none());
        assert_eq!(engine.tick(&ambiguous), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        assert_eq!(engine.ambiguous_popup_retry.as_ref().unwrap().fresh_reads, 1);
    }

    #[test]
    fn ambiguous_popup_clears_only_after_a_fresh_main_menu_observation() {
        let mut engine = test_engine();
        let obs = generic_popup_observation(true);
        assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));
        let menu = Observation {
            detects: vec![Detect { c: 4, s: 0.99, x: 0.1, y: 0.1, w: 0.3, h: 0.1 }],
            ..Default::default()
        };
        assert_eq!(
            engine.match_brain.classify_with_probes(&menu, &menu.probes), PageKind::MainMenu
        );
        assert_eq!(
            engine.tick_with_fragment_reread(&menu, false, &mut |_| None),
            BotAction::Wait(MULTI_BUTTON_WAIT_MS)
        );
        assert!(engine.ambiguous_popup_retry.is_some());
        let _ = engine.tick(&menu);
        assert!(engine.ambiguous_popup_retry.is_none());
        assert_eq!(
            engine.tick(&generic_popup_observation(false)), BotAction::Confirm.with_wait(2000)
        );
    }

    #[test]
    fn fragment_reread_reclassifies_from_new_text_not_cloned_caches() {
        let base = words_obs(&["旧界面", "UNKNOWN AI"]);
        assert!(base.contains_joined("旧界面"));
        assert!(base.contains_joined("unknown ai"));
        let frame = Frame {
            w: 160,
            h: 90,
            stride: 160 * 4,
            bgra: vec![64; 160 * 90 * 4],
            dbg: String::new(),
        };
        let words = words_obs(&["前往比赛", "比赛记录", "VS AI"]).words;

        let updated = BotEngine::enrich_fragment_ocr(&base, &frame, words);

        assert!(updated.contains_joined("前往比赛"));
        assert!(updated.contains_joined("vs ai"));
        assert!(!updated.contains_joined("旧界面"));
        assert!(!updated.contains_joined("unknown ai"));
        assert!(base.contains_joined("unknown ai"));
    }

    #[test]
    fn release_replay_dialog_never_confirms_old_focus_or_repeats_while_waiting() {
        use crate::popup_brain::PopupButton;

        #[derive(Default)]
        struct Source(Vec<Instant>);
        impl Capturer for Source {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "replay fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
            fn discard_frames_before(&mut self, at: Instant) { self.0.push(at); }
        }

        #[derive(Default)]
        struct Pad(Vec<(PadState, Instant)>);
        impl PadSink for Pad {
            fn publish(&mut self, state: &PadState) { self.0.push((*state, Instant::now())); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }

        let mut cfg = AppConfig::default();
        cfg.dry_run = false;
        cfg.timing.human_pacing_enabled = false;
        cfg.timing.tap_hold_ms = 30;
        cfg.timing.tap_gap_ms = 40;
        let mut engine = BotEngine::new(cfg);
        let mut obs = words_obs(&["精彩回放"]);
        engine.match_brain.observe_page(PageKind::InMatch, &obs);
        obs.detects = [0.4, 0.6]
            .into_iter()
            .map(|x| Detect {
                c: 2,
                s: 0.9,
                x,
                y: 0.70,
                w: 0.05,
                h: 0.05,
            })
            .collect();
        for _ in 0..MATCH_POPUP_FAST_RECHECKS {
            assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        }
        assert_eq!(engine.tick(&obs), BotAction::Wait(MULTI_BUTTON_WAIT_MS));

        obs.popup_buttons = [(false, 0.4, 240), (true, 0.6, 80)]
            .into_iter()
            .map(|(is_confirm, center_x, luma)| PopupButton {
                label: if is_confirm { "确认" } else { "取消" }.to_owned(),
                is_confirm,
                center_x,
                center_y: 0.73,
                w: 0.05,
                h: 0.04,
                luma,
                accent: 0.0,
            })
            .collect();
        assert_eq!(engine.tick(&obs), BotAction::DpadRight.with_wait(250));
        // 移动没生效，不发送已排队的 A。
        assert_eq!(engine.tick(&obs), BotAction::DpadRight.with_wait(250));
        obs.popup_buttons[0].luma = 80;
        obs.popup_buttons[1].luma = 240;
        let action = engine.tick(&obs);
        assert_eq!(action, BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS));
        assert_eq!(engine.confirm_pacing, ConfirmPacing::VerifiedReplay);
        let mut source = Source::default();
        let mut pad = Pad::default();
        let evidence = FrameEvidence::from_observation(&obs, true, false, false);
        let (sent, _) = engine.execute_on_observation(action, &obs, evidence, 0, &mut source, &mut pad);
        assert_eq!(sent, BotAction::Confirm);
        assert_eq!(pad.0.len(), 2, "one press and one release");
        assert_eq!(pad.0[0].0, PadState::neutral().with_button(buttons::A));
        assert_eq!(pad.0[1].0, PadState::neutral());
        let cutoff = *source.0.iter().max().expect("old captures must be discarded");
        assert!(cutoff >= pad.0[1].1, "discard through A release, not only key down");
        let ready = engine.next_input_at.expect("minimum input gap");
        assert_eq!(ready, cutoff + Duration::from_millis(40));
        let watch = engine.confirm_watch.expect("executor must arm the replay watch");
        assert_eq!(watch.policy, ConfirmPacing::VerifiedReplay);
        assert_eq!(engine.confirm_pacing, ConfirmPacing::Ordinary);

        // Script observation timestamps rather than sleeping through the watch.
        // Keep the waiting assertion away from expiry, even on a slow CI runner.
        let t = watch.expires - Duration::from_millis(500);
        let settlement = words_obs(&["全场结束", "比赛结果", "控球率", "射门"]);
        for (page, frame, fresh) in [
            (PageKind::HasConfirm, &obs, true),
            (PageKind::Unknown, &empty_obs(), true),
            (PageKind::FullTime, &settlement, false),
        ] {
            let wait = engine.confirm_observation_wait(ConfirmPacing::VerifiedReplay, page, frame, fresh, t);
            assert_eq!(wait, Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
        }
        assert!(engine.confirm_observation_wait(ConfirmPacing::VerifiedReplay, PageKind::FullTime, &settlement, true, t).is_none());
        assert!(engine.confirm_watch.is_none());
    }

    #[test]
    fn match_popup_fallback_is_bounded_and_never_accelerates_login() {
        let mut engine = test_engine();
        let mut obs = words_obs(&["比赛结束"]);
        obs.probes.unlabelled_popup_button = true;
        engine.match_brain.observe_page(PageKind::FullTime, &obs);
        assert_eq!(engine.guard_ambiguous_popup(&obs, true), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
        assert_eq!(engine.guard_ambiguous_popup(&obs, true), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
        assert_eq!(engine.guard_ambiguous_popup(&obs, true), Some(BotAction::Wait(MULTI_BUTTON_WAIT_MS)));

        let mut boot = test_engine();
        boot.match_brain.observe_page(PageKind::BootSplash, &obs);
        boot.match_brain.observe_page(PageKind::FullTime, &obs);
        assert_eq!(boot.guard_ambiguous_popup(&obs, true), Some(BotAction::Wait(MULTI_BUTTON_WAIT_MS)));
    }

    #[test]
    fn popup_post_press_watch_discards_old_captures_only_after_real_input() {
        #[derive(Default)]
        struct Source(Option<Instant>);
        impl Capturer for Source {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
            fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
        }
        let mut engine = test_engine();
        let mut source = Source::default();
        let mut pad = RecordingPad::new();
        let obs = empty_obs();
        let evidence = FrameEvidence::from_observation(&obs, true, false, false);
        let confirm = engine.watch_verified_popup_confirm(BotAction::Confirm.with_wait(2000));
        engine.execute_on_observation(confirm, &obs, evidence, 0, &mut source, &mut pad);
        assert!(source.0.is_some());
        assert!(source.0.unwrap() >= (engine.confirm_watch.unwrap().expires - Duration::from_millis(ORDINARY_CONFIRM_WAIT_MS)));
        assert!(engine.wait_after_popup_confirm(PageKind::Unknown, &obs, true).is_some());
        engine.confirm_watch.as_mut().unwrap().expires = Instant::now();
        assert!(engine.wait_after_popup_confirm(PageKind::Unknown, &obs, true).is_none());
    }

    /// P1-4：场景认领的 LeaguePage 主页帧清掉「须见菜单」门；不含主页词的
    /// LeaguePage 帧（钩子不认领）不清门。
    #[test]
    fn league_page_clears_menu_gate_only_when_scenario_claims_menu() {
        let mut engine = test_engine();
        engine.register(Box::new(ClaimMenuScenario));
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        assert_eq!(engine.matches_started(), 1, "开赛应计一次");
        engine.observe_match_session(PageKind::FullTime, &empty_obs());
        assert_eq!(engine.matches_done(), 1);
        assert!(engine.match_need_menu, "关场后应立起须见菜单门");
        // 无主页词的 LeaguePage：钩子不认领，门不清。
        engine.observe_match_session(PageKind::LeaguePage, &empty_obs());
        assert!(engine.match_need_menu, "无认领的 LeaguePage 不应清门");
        // 组别主页帧（LeaguePage + 前往比赛）：场景认领，门清掉。
        engine.observe_match_session(PageKind::LeaguePage, &words_obs(&["前往比赛"]));
        assert!(!engine.match_need_menu, "场景认领的菜单帧应清掉须见菜单门");
    }

    /// P1-4：场景不重写 `is_at_menu`（默认 false）时，LeaguePage 帧
    /// （哪怕印着前往比赛）不清门、不关场，下一场也被门挡住；
    /// MatchHub 仍是无歧义菜单页，不走钩子也能清门。
    #[test]
    fn league_page_without_menu_claim_keeps_menu_gate() {
        let mut engine = test_engine();
        engine.register(Box::new(PlainScenario));
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        engine.observe_match_session(PageKind::FullTime, &empty_obs());
        assert!(engine.match_need_menu);
        engine.observe_match_session(PageKind::LeaguePage, &words_obs(&["前往比赛"]));
        assert!(engine.match_need_menu, "无场景认领时 LeaguePage 不应清门");
        // 90s 重开冷却已过、门仍在：InMatch 不开新场。
        engine.match_last_end_at = Some(Instant::now() - Duration::from_secs(120));
        engine.match_need_menu_since = Some(Instant::now());
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        assert_eq!(engine.matches_started(), 1, "门未清时不应开新场");
        assert!(!engine.match_active());
        // MatchHub 不走钩子，直接清门。
        engine.observe_match_session(PageKind::MatchHub, &empty_obs());
        assert!(!engine.match_need_menu, "MatchHub 应直接清门");
    }

    // ---- P1-9 / P1-14：observe 的 OCR 复用上限与 YOLO 节流 ----

    /// 只装 YOLO 的 Vision（OCR 引擎为 None，`recognize` 恒失败；用仓库
    /// 真实 yolo26n.onnx，需 ORT dylib——与 popup_engine 测试同款前置）。
    /// 每个调用方用独立临时目录，避免并行测试同时复制模型文件互相干扰。
    fn yolo_only_vision() -> Vision {
        static DIR_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let dylib = match std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
            Some(v) => std::path::PathBuf::from(v),
            None => {
                #[cfg(windows)]
                {
                    repo.join("v2/vendor/onnxruntime.dll")
                }
                #[cfg(not(windows))]
                {
                    let home = std::env::var_os("HOME")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_default();
                    home.join(".cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so")
                }
            }
        };
        assert!(
            dylib.exists(),
            "找不到 ORT 动态库：请设置 ORT_DYLIB_PATH 或放到 {dylib:?}"
        );
        std::env::set_var("ORT_DYLIB_PATH", &dylib);
        let dir = std::env::temp_dir().join(format!("v2-bot-yolo-only-models-{n}"));
        let yolo_dir = dir.join("yolo");
        std::fs::create_dir_all(&yolo_dir).expect("建临时模型目录");
        let model = repo.join("src/EfootballBot/models/yolo/yolo26n.onnx");
        assert!(model.exists(), "仓库 YOLO 模型缺失：{model:?}");
        std::fs::copy(&model, yolo_dir.join("yolo26n.onnx")).expect("复制 YOLO 模型");
        std::fs::copy(model.with_file_name("classes.txt"), yolo_dir.join("classes.txt"))
            .expect("复制 YOLO 类别表");
        Vision::from_models_dir(
            &dir,
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions::default(),
        )
        .expect("YOLO-only Vision 应装配成功")
    }

    /// 64×64 中灰帧：`mostly_black=false`，探针/焦点格计算便宜。
    fn gray_frame() -> Frame {
        Frame {
            w: 64,
            h: 64,
            stride: 64 * 4,
            bgra: vec![128u8; 64 * 64 * 4],
            dbg: String::new(),
        }
    }

    /// 一份“上次词块”（模拟首次 OCR 成功后的状态）。
    fn seeded_words() -> Vec<Word> {
        vec![Word {
            text: "前往比赛".to_string(),
            x: 0.4,
            y: 0.8,
            w: 0.2,
            h: 0.05,
            score: 0.9,
        }]
    }

    #[test]
    fn collection_guard_stops_on_payment_and_never_changes_regular_run() {
        let mut engine = test_engine();
        let obs = words_obs(&["付款确认"]);
        assert!(!engine.collection_blocked(&FramePage::new(&obs)));
        engine.enable_collection_guard(false);
        assert!(engine.collection_blocked(&FramePage::new(&obs)));
        assert!(!engine.collection_blocked(&FramePage::new(&words_obs(&["我的联赛"]))));
    }

    #[test]
    fn foreground_rating_confirm_reaches_pad_over_unfocused_match_hub() {
        struct Fixture;
        impl Capturer for Fixture {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
        }
        #[derive(Default)]
        struct Pad(Vec<PadState>);
        impl PadSink for Pad {
            fn publish(&mut self, state: &PadState) { self.0.push(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        let mut engine = test_engine();
        engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        let word = |text: &str, x, y| Word { text: text.into(), x, y, w: 0.15, h: 0.03, score: 0.99 };
        let obs = Observation {
            words: vec![word("我的联赛", 0.10, 0.18), word("实力评分保持不变", 0.42, 0.43)],
            popup_buttons: vec![crate::popup_brain::PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.69,
                w: 0.05, h: 0.03, luma: 242, accent: 0.9,
            }],
            ..Observation::default()
        };
        let mut pad = Pad::default();
        let evidence = FrameEvidence::from_observation(&obs, true, false, false);
        assert!(!evidence.visual_focus);
        let action = engine.tick(&obs);
        assert_eq!(engine.last_page, PageKind::MatchHub);
        assert_eq!(action, BotAction::Confirm.with_wait(2000));
        let (sent, _) = engine.execute_on_observation(action, &obs, evidence, 0, &mut Fixture, &mut pad);
        assert!(sent.is_confirm());
        assert_eq!(pad.0.iter().filter(|state| **state != PadState::neutral()).count(), 1);
        assert!(engine.page_transition.observation.is_none());
        assert_eq!(engine.tick(&obs), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        let destination = words_obs(&["前往比赛", "比赛记录", "赛程表"]);
        assert_eq!(engine.tick(&destination), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        let last_read = Instant::now();
        engine.last_ocr_attempt_at = Some(last_read);
        assert!(!engine.foreground_notice_ocr_due(false, last_read));
        let due = last_read + Duration::from_millis(VERIFIED_POPUP_RECHECK_MS);
        assert!(engine.foreground_notice_ocr_due(false, due));
        assert!(!engine.foreground_notice_ocr_due(true, due));
        engine.tick(&destination);
        assert!(!engine.foreground_notice_ocr_due(false, due), "unrelated static pages keep normal OCR dedup");
    }

    #[test]
    fn observation_dispatch_rejects_stale_and_cancelled_navigation() {
        #[derive(Default)]
        struct CaptureBarrier(Option<Instant>);
        impl Capturer for CaptureBarrier {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> { Ok(None) }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, _: Vec<u8>) {}
            fn discard_frames_before(&mut self, at: Instant) { self.0 = Some(at); }
        }
        let mut engine = test_engine();
        engine.last_page = PageKind::MatchHub;
        let stop = Arc::new(AtomicBool::new(false));
        engine.set_stop_flag(Arc::clone(&stop));
        let mut source = CaptureBarrier::default();
        let mut pad = RecordingPad::new();
        let stale = Observation { evidence_stale: true, ..Observation::default() };
        let stale_evidence = FrameEvidence::from_observation(&stale, false, false, true);
        let (action, _) = engine.execute_on_observation(BotAction::Confirm, &stale, stale_evidence, 0, &mut source, &mut pad);
        assert_eq!(action, BotAction::Nothing);
        assert!(source.0.is_none() && engine.page_transition.observation.is_none());

        stop.store(true, Ordering::Release);
        let fresh = Observation { focused_hub_slot: Some(0), ..Observation::default() };
        let evidence = FrameEvidence::from_observation(&fresh, true, false, true);
        let (action, _) = engine.execute_on_observation(BotAction::Confirm, &fresh, evidence, 0, &mut source, &mut pad);
        assert_eq!(action, BotAction::Nothing);
        assert!(source.0.is_none() && engine.page_transition.observation.is_none());

        stop.store(false, Ordering::Release);
        let started = Instant::now();
        let (action, _) = engine.execute_on_observation(BotAction::Confirm, &fresh, evidence, 0, &mut source, &mut pad);
        assert_eq!(action, BotAction::Confirm);
        assert!(source.0.is_some_and(|at| at >= started));
        assert!(engine.page_transition.capture_not_before.is_some_and(|ready| ready >= started + PAGE_CAPTURE_SETTLE));
        assert_eq!(engine.page_transition.observation.unwrap().expected, "模块入口");
    }

    #[test]
    fn capture_storage_returns_on_inference_failure_and_after_capture_stop() {
        struct Fixture {
            frame: Option<Frame>,
            released: Vec<Vec<u8>>,
            stop_on_capture: Option<Arc<AtomicBool>>,
        }
        impl Capturer for Fixture {
            fn next_frame(&mut self, _: u32) -> io::Result<Option<Frame>> {
                if let Some(stop) = &self.stop_on_capture {
                    stop.store(true, Ordering::Release);
                }
                Ok(self.frame.take())
            }
            fn backend_name(&self) -> &'static str { "fixture" }
            fn recycle(&mut self, buf: Vec<u8>) { self.released.push(buf); }
        }
        struct NoInput;
        impl PadSink for NoInput {
            fn publish(&mut self, state: &PadState) { assert_eq!(*state, PadState::neutral()); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) {}
        }
        let mut vision = yolo_only_vision();
        for stop_on_capture in [false, true] {
            let mut engine = test_engine();
            let stop = Arc::new(AtomicBool::new(false));
            engine.set_stop_flag(stop.clone());
            let frame = gray_frame();
            let pixels = frame.bgra.clone();
            let mut capture = Fixture {
                frame: Some(frame),
                released: Vec::new(),
                stop_on_capture: stop_on_capture.then_some(stop),
            };
            let res = engine.run_step_inner(&mut capture, &mut vision, &mut NoInput, None::<fn(TrainingFrame)>);
            if stop_on_capture {
                assert!(matches!(res, Ok(BotAction::Nothing)));
            } else {
                assert!(matches!(res, Err(EngineError::Inference(_))));
            }
            assert_eq!(capture.released, vec![pixels]);
        }
    }

    #[test]
    fn training_frame_never_pairs_cached_or_black_evidence() {
        for (fresh_ocr, fresh_yolo, stale, black, accepted) in [
            (true, true, false, false, true),
            (false, true, false, false, false),
            (true, false, false, false, false),
            (true, true, true, false, false),
            (true, true, false, true, false),
        ] {
            let mut frame = gray_frame();
            frame.bgra[0] = 77;
            let mut observation = words_obs(&["当前帧"]);
            observation.evidence_stale = stale;
            observation.mostly_black = black;
            let mut owned = Some(frame);
            let sample = TrainingFrame::from_fresh(
                &mut owned, observation, |_| PageKind::MatchHub, fresh_ocr, fresh_yolo,
            );
            assert_eq!(sample.is_some(), accepted);
            assert_eq!(owned.is_none(), accepted);
            if let Some(sample) = sample {
                let (frame, observation, page) = sample.into_parts();
                assert_eq!(frame.bgra[0], 77);
                assert_eq!(observation.words[0].text, "当前帧");
                assert_eq!(page, PageKind::MatchHub);
            }
        }
    }

    /// P1-9：OCR 连续失败时，陈旧词块只复用 3 次，第 4 次起 `observe`
    /// 返回错误（让 run_step 的连续错误计数/退避/failure-dump 接管）；
    /// 耗尽后继续失败仍返回错误，不再悄悄复用。
    #[test]
    fn ocr_failures_reuse_stale_words_only_up_to_cap_then_error() {
        let mut engine = test_engine();
        let mut vision = yolo_only_vision();
        let frame = gray_frame();
        engine.last_words = seeded_words();
        for i in 1..=3 {
            let obs = engine
                .observe(&frame, &mut vision)
                .expect("3 次内应复用旧词块");
            assert_eq!(obs.words.len(), 1);
            assert_eq!(obs.words[0].text, "前往比赛");
            assert_eq!(engine.ocr_stale_failures, i, "第 {i} 次失败应计 1 次");
        }
        let err = engine
            .observe(&frame, &mut vision)
            .expect_err("第 4 次连续失败应返回错误");
        assert!(
            matches!(err, EngineError::Inference(_)),
            "应为 Inference 错误：{err}"
        );
        assert!(
            engine.observe(&frame, &mut vision).is_err(),
            "耗尽后仍应报错"
        );
    }

    /// P1-9：单次偶发 OCR 失败仍复用上次词块一次，不丢整帧。
    #[test]
    fn single_ocr_failure_still_reuses_last_words_once() {
        let mut engine = test_engine();
        let mut vision = yolo_only_vision();
        let frame = gray_frame();
        engine.last_words = seeded_words();
        let obs = engine
            .observe(&frame, &mut vision)
            .expect("单次 OCR 失败应复用上次词块");
        assert_eq!(obs.words.len(), 1);
        assert_eq!(obs.words[0].text, "前往比赛");
        assert_eq!(engine.ocr_stale_failures, 1);
    }

    #[test]
    fn required_ocr_does_not_accept_cached_words_after_a_failed_fresh_read() {
        let mut engine = test_engine();
        engine.cfg.yolo.enabled = false;
        engine.cfg.timing.ocr_interval_ms = 60_000;
        let mut vision = yolo_only_vision();
        let frame = gray_frame();
        engine.last_words = seeded_words();
        engine.last_ocr_at = Some(Instant::now());
        engine.last_ocr_frame = Some(BotEngine::evidence_frame_key(&frame));
        assert!(!engine.observe(&frame, &mut vision).unwrap().evidence_stale);
        assert!(engine.observe_with_request(&frame, &mut vision, true).is_err());
    }

    #[test]
    fn static_ocr_reuses_only_identical_menu_pixels_and_keeps_focus_current() {
        let mut engine = test_engine();
        engine.cfg.timing.ocr_interval_ms = 0;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions::default(),
        ).unwrap();
        let mut frame = match_wake_fixture("matchhub_user_1.png");
        let first = engine.observe_with_request(&frame, &mut vision, false).unwrap();
        assert!(first.fresh_ocr && first.fresh_yolo);
        assert_eq!(first.observation.focused_hub_slot, Some(0));
        assert!(engine.static_ocr_pixels.is_some(), "{:?}",
            engine.match_brain.classify_with_probes(&first.observation, &first.observation.probes));
        let ocr_at = engine.last_ocr_at;
        let attempted_at = engine.last_ocr_attempt_at;
        let repeated = engine.observe_with_request(&frame, &mut vision, false).unwrap();
        assert!(!repeated.fresh_ocr && !repeated.fresh_yolo);
        assert!(!repeated.observation.evidence_stale);
        assert_eq!(engine.last_ocr_at, ocr_at);
        assert_eq!(engine.last_ocr_attempt_at, attempted_at);
        assert!(engine.last_ocr_cost.is_none());
        assert_eq!(first.observation.joined_text(), repeated.observation.joined_text());
        assert_eq!(repeated.observation.focused_hub_slot, Some(0));

        // Repaint only the highlight band of the same real fixture: keep
        // the underlying tiles and all other pixels, but move the high spot.
        for y in (frame.h as usize * 14 / 100)..(frame.h as usize * 19 / 100) {
            for x in (frame.w as usize / 25)..(frame.w as usize * 24 / 25) {
                let offset = y * frame.stride as usize + x * 4;
                let value = if (40..60).contains(&(x * 100 / frame.w as usize)) { 225 } else { 25 };
                frame.bgra[offset..offset + 3].fill(value);
            }
        }
        let changed = engine.observe_with_request(&frame, &mut vision, false).unwrap();
        assert!(changed.fresh_ocr && changed.fresh_yolo);
        assert!(!changed.observation.evidence_stale);
        assert_eq!(changed.observation.focused_hub_slot, Some(1));
    }

    #[test]
    fn static_ocr_bypass_keeps_requested_refreshes_and_failure_retries() {
        let mut engine = test_engine();
        engine.cfg.timing.ocr_interval_ms = 0;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut vision = Vision::from_models_dir(
            repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions::default(),
        ).unwrap();
        let frame = match_wake_fixture("matchhub_user_1.png");
        assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
        assert!(engine.static_ocr_pixels.is_some());
        engine.pending_ui_refresh = true;
        assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
        engine.pending_ui_refresh = false;
        assert!(engine.observe_with_request(&frame, &mut vision, true).unwrap().fresh_ocr);
        // Saturate the simulated error path without touching the OCR model.
        engine.ocr_stale_failures = 1;
        assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
        assert_eq!(engine.ocr_stale_failures, 0);
        engine.step_once = true;
        assert!(engine.observe_with_request(&frame, &mut vision, false).unwrap().fresh_ocr);
        engine.step_once = false;

        let modal = match_wake_fixture("keymatch_ok_focused.png");
        assert!(engine.observe_with_request(&modal, &mut vision, false).unwrap().fresh_ocr);
        assert!(engine.static_ocr_pixels.is_none());
        let modal_repeat = engine.observe_with_request(&modal, &mut vision, false).unwrap();
        assert!(modal_repeat.fresh_ocr, "modal must not use full-frame dedup");
        engine.reset_session();
        assert!(engine.static_ocr_pixels.is_none());
    }

    #[test]
    fn new_frame_refreshes_yolo_without_waiting_for_ocr() {
        let mut engine = test_engine();
        // 即使慢速 CI 跑模型也确定仍在 OCR 间隔内。
        engine.cfg.timing.ocr_interval_ms = 60_000;
        let mut vision = yolo_only_vision();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData/match_start_page.png");
        let (bgra, w, h) = v2_vision::load_image_bgra(&fixture).expect("读取仓库开赛截图");
        let mut frame = Frame { w, h, stride: w * 4, bgra, dbg: String::new() };
        let original_key = BotEngine::evidence_frame_key(&frame);
        let ocr_at = Instant::now();
        engine.last_words = seeded_words();
        engine.last_ocr_at = Some(ocr_at);
        engine.last_ocr_frame = Some(original_key);

        let first = engine.observe(&frame, &mut vision).expect("首拍检测");
        assert!(!first.evidence_stale);
        assert!(first.detects.iter().any(|d| d.c == 2 && d.s >= 0.45));
        assert_eq!(engine.last_ocr_at, Some(ocr_at));

        // 相同像素不重跑；消掉缓存后，结果保留为空直到确实换帧。
        engine.last_detects.clear();
        assert!(engine.observe(&frame, &mut vision).unwrap().detects.is_empty());
        frame.bgra[37] ^= 1;
        let changed_key = BotEngine::evidence_frame_key(&frame);
        assert_ne!(changed_key, original_key);
        let changed = engine.observe(&frame, &mut vision).expect("新鲜 YOLO 应独立刷新");
        assert!(changed.detects.iter().any(|d| d.c == 2 && d.s >= 0.45));
        assert_eq!(engine.last_detect_frame, Some(changed_key));
        assert_eq!(engine.last_ocr_at, Some(ocr_at));
        assert_eq!(engine.last_ocr_frame, Some(original_key));
        assert_eq!(engine.ocr_stale_failures, 0);
        assert!(changed.evidence_stale, "旧 OCR 不得配合新 YOLO 执行");
        assert_eq!(engine.tick(&changed), BotAction::Wait(100));
    }

    #[test]
    fn early_refresh_requires_a_navigation_change_and_is_rate_limited() {
        let now = Instant::now();
        let prior = Some(now.checked_sub(Duration::from_millis(300)).unwrap());
        assert!(!BotEngine::early_ui_refresh_due(false, true, 900, prior));
        assert!(!BotEngine::early_ui_refresh_due(true, false, 900, prior));
        assert!(!BotEngine::early_ui_refresh_due(true, true, 900, Some(now)));
        assert!(BotEngine::early_ui_refresh_due(true, true, 900, prior));
    }

    #[test]
    fn changed_pixels_invalidate_cached_evidence_before_any_decision() {
        let mut engine = test_engine();
        let mut frame = gray_frame();
        let original_key = BotEngine::evidence_frame_key(&frame);
        engine.last_ocr_frame = Some(original_key);
        engine.last_detect_frame = Some(original_key);
        assert!(!engine.evidence_is_stale(original_key, true));

        frame.bgra[37] ^= 1;
        let changed_key = BotEngine::evidence_frame_key(&frame);
        assert!(engine.evidence_is_stale(changed_key, true));
        engine.last_ocr_frame = Some(changed_key);
        assert!(engine.evidence_is_stale(changed_key, true));
        assert!(!engine.evidence_is_stale(changed_key, false));

        let changed = Observation {
            words: seeded_words(),
            evidence_stale: engine.evidence_is_stale(changed_key, true),
            ..Default::default()
        };
        assert!(changed.contains_joined("前往比赛"));
        assert_eq!(engine.tick(&changed), BotAction::Wait(100));
        assert_eq!(engine.last_page, PageKind::Unknown);

        engine.last_detect_frame = Some(changed_key);
        assert!(!engine.evidence_is_stale(changed_key, true));
    }

    // ---- P2-8：超时收尾分原因 ----

    /// P2-8：超时收尾分原因——开赛后整个窗口再无比赛画面 = 卡住/未开赛；
    /// 曾持续见比赛画面后丢失 = 检测丢失；两种都不计场次。
    #[test]
    fn match_timeout_cause_distinguishes_stuck_from_detection_lost() {
        // 卡住/未开赛：开赛帧之后 600s 再无比赛画面（特征跨度 0s）。
        let mut engine = test_engine();
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        engine.force_match_started_secs_ago(600);
        engine.observe_match_session(PageKind::Unknown, &empty_obs());
        assert_eq!(
            engine.last_match_timeout_cause(),
            Some(MatchTimeoutCause::Stuck)
        );
        assert_eq!(engine.matches_done(), 0, "超时收尾不计场次");
        // 检测丢失：曾持续见比赛画面 300s，之后 400s 全无。
        let mut engine = test_engine();
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        let now = Instant::now();
        engine.match_started_at = Some(now - Duration::from_secs(700));
        engine.match_last_in_match_at = Some(now - Duration::from_secs(400));
        engine.observe_match_session(PageKind::Unknown, &empty_obs());
        assert_eq!(
            engine.last_match_timeout_cause(),
            Some(MatchTimeoutCause::DetectionLost)
        );
        assert_eq!(engine.matches_done(), 0, "超时收尾不计场次");
    }

    /// P2-8：超时收尾日志行格式（原因 + 特征跨度 + 不计场次）。
    #[test]
    fn match_timeout_lines_format() {
        let lost = BotEngine::match_timeout_line(
            MatchTimeoutCause::DetectionLost,
            "M20261206-120000-001",
            642,
        );
        assert_eq!(
            lost,
            "[MatchSession] 超时收尾（5分钟无比赛特征）：M20261206-120000-001 原因=检测丢失，曾持续见比赛画面约 642s 后丢失；不计场次"
        );
        let stuck =
            BotEngine::match_timeout_line(MatchTimeoutCause::Stuck, "M20261206-120000-001", 0);
        assert_eq!(
            stuck,
            "[MatchSession] 超时收尾（5分钟无比赛特征）：M20261206-120000-001 原因=疑似未开赛/卡住，见比赛画面仅约 0s；不计场次"
        );
    }

    // ---- P2-9：开赛计数与日志 ----

    /// P2-9：开赛计数恰好每场 +1——同一场内反复 InMatch 不重复计，
    /// 关场再开一场才 +1。
    #[test]
    fn matches_started_counts_exactly_one_per_match_start() {
        let mut engine = test_engine();
        assert_eq!(engine.matches_started(), 0);
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        assert_eq!(engine.matches_started(), 1);
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        assert_eq!(engine.matches_started(), 1, "同一场内不应重复计");
        engine.observe_match_session(PageKind::FullTime, &empty_obs());
        engine.reset_match_session();
        engine.observe_match_session(PageKind::InMatch, &empty_obs());
        assert_eq!(engine.matches_started(), 2);
    }

    /// P2-9：开赛日志行格式（对局 id + 累计场次 + 场景）。
    #[test]
    fn match_started_line_format() {
        let line = BotEngine::match_started_line("M20261206-120000-001", 3, "myleague");
        assert_eq!(
            line,
            "[MatchSession] 比赛开始：M20261206-120000-001（本进程第 3 场，场景 myleague）"
        );
    }

    fn match_wake_fixture(name: &str) -> Frame {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/EfootballBot.Tests/TestData")
            .join(name);
        let (bgra, w, h) = v2_vision::load_image_bgra(&path)
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        Frame { w, h, stride: w * 4, bgra, dbg: name.to_owned() }
    }

    fn steady_match_engine(pitch: &Frame) -> BotEngine {
        let mut engine = test_engine();
        // Prove the wake is independent of normal OCR timing.
        engine.cfg.timing.ocr_interval_ms = 60_000;
        engine.last_idle_tap_at = Some(Instant::now());
        engine.idle_tap_next_interval_ms = 60_000;
        engine.last_page = PageKind::InMatch;
        engine.match_brain.observe_page(PageKind::InMatch, &Observation::default());
        engine.steady_in_match_streak = STEADY_IN_MATCH_MIN_STREAK;
        engine.last_words = words_obs(&["35:10"]).words;
        engine.last_ocr_at = Some(Instant::now());
        engine.last_ocr_attempt_at = engine.last_ocr_at;
        engine.last_ocr_frame = Some(BotEngine::evidence_frame_key(pitch));
        engine
    }

    #[test]
    fn match_wake_samples_distinguish_live_pitch_replays_and_centered_panels() {
        let pitch = match_wake_fixture("inmatch_user_1.png");
        let live = probe_match_wake(&pitch);
        assert!(live.ordinary_pitch && !live.popup_hint());
        for name in ["inmatch_popup_tr.png", "postmatch_popup_2.png", "cnmatch/cn_skip_popup.png"] {
            let probe = probe_match_wake(&match_wake_fixture(name));
            assert!(!probe.ordinary_pitch && probe.popup_hint(), "{name}: {probe:?}");
        }
        // This sample is the crowd/goal celebration, not the replay control.
        let celebration = probe_match_wake(&match_wake_fixture("postmatch_popup_1.png"));
        assert!(!celebration.ordinary_pitch);

        // Small light or dark centered dialogs still leave abundant green
        // pixels around them: neither full-screen brightness nor black-base
        // detection can be relied upon as the sole wake trigger.
        for panel in [[208, 208, 208, 255], [34, 39, 50, 255]] {
            let mut frame = Frame {
                w: 400,
                h: 300,
                stride: 1600,
                bgra: [34, 125, 38, 255].repeat(400 * 300),
                dbg: String::new(),
            };
            for y in 96..171 {
                for x in 125..275 {
                    let offset = (y * 400 + x) * 4;
                    frame.bgra[offset..offset + 4].copy_from_slice(&panel);
                }
            }
            let full = compute_screen_probes(&frame, &[]);
            assert!(full.pitch_like && !full.mostly_light_page && !full.dialog_panel_on_black);
            let quick = probe_match_wake(&frame);
            assert!(!quick.ordinary_pitch && quick.popup_hint(), "{panel:?}: {quick:?}");
        }
    }

    #[test]
    fn running_match_wakes_real_replay_before_interval_and_rechecks_current_frame() {
        let live = match_wake_fixture("inmatch_user_1.png");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut vision = Vision::from_models_dir(
            &repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions::default(),
        )
        .expect("load Tiny and YOLO");
        let mut engine = steady_match_engine(&live);
        let skipped = engine.observe(&live, &mut vision).expect("steady pitch");
        assert!(engine.steady_observation_skipped && skipped.evidence_stale);
        assert!(skipped.words.is_empty() && skipped.detects.is_empty());
        assert_eq!(engine.tick(&skipped), BotAction::Wait(100));
        assert!(engine.last_ocr_cost.is_none() && engine.last_yolo_cost.is_none());

        for (i, name) in ["inmatch_popup_tr.png", "postmatch_popup_2.png"].into_iter().enumerate() {
            let frame = match_wake_fixture(name);
            if i > 0 {
                // The next replay during settlement bypasses the regular
                // interval too, without requiring a fresh steady streak.
                engine.match_brain.observe_page(PageKind::FullTime, &Observation::default());
                engine.last_page = PageKind::FullTime;
                engine.last_ocr_attempt_at = Some(Instant::now() - Duration::from_millis(200));
            }
            let obs = engine.observe(&frame, &mut vision).expect("fresh replay inference");
            assert!(crate::match_brain::is_replay_cutscene(&obs), "{name}: {:?}", obs.words);
            assert!(!obs.evidence_stale);
            assert!(engine.last_ocr_cost.is_some() && engine.last_yolo_cost.is_some());
            let key = Some(BotEngine::evidence_frame_key(&frame));
            assert_eq!(engine.last_ocr_frame, key);
            assert_eq!(engine.last_detect_frame, key);
        }
    }

    #[test]
    fn positive_transition_wakes_before_repeat_floor_without_touching_login_or_steady_pitch() {
        let pitch = match_wake_fixture("inmatch_user_1.png");
        let replay = match_wake_fixture("inmatch_popup_tr.png");
        let dialog = match_wake_fixture("cnmatch/cn_skip_popup.png");
        let final_score = match_wake_fixture("fulltime_user_1.png");
        assert_eq!(probe_match_wake(&replay).cue, Some(MatchWakeCue::Replay));
        assert_eq!(probe_match_wake(&dialog).cue, Some(MatchWakeCue::Dialog));
        assert_eq!(probe_match_wake(&final_score).cue, Some(MatchWakeCue::Settlement));
        let mut vision = yolo_only_vision(); // Intentionally fail OCR: wake never grants input.
        let mut engine = steady_match_engine(&pitch);
        engine.cfg.yolo.enabled = false;
        engine.steady_in_match_streak = 0;
        engine.last_page = PageKind::MatchPause;
        engine.last_ocr_attempt_at = Some(Instant::now());
        let missed_before = engine.observe(&dialog, &mut vision).unwrap();
        assert!(engine.last_ocr_cost.is_some(), "fresh pause overlay must beat the retry floor");
        assert!(missed_before.evidence_stale);
        assert_eq!(engine.tick(&missed_before), BotAction::Wait(100));

        let mut engine = steady_match_engine(&pitch);
        engine.cfg.yolo.enabled = false;
        engine.steady_in_match_streak = 0;
        engine.last_ocr_attempt_at = Some(Instant::now());
        let obs = engine.observe(&final_score, &mut vision).unwrap();
        assert!(engine.last_ocr_cost.is_some(), "new settlement tile wakes without steady streak");
        assert!(obs.evidence_stale);
        assert_eq!(engine.tick(&obs), BotAction::Wait(100));

        let mut engine = steady_match_engine(&pitch);
        engine.cfg.yolo.enabled = false;
        engine.steady_in_match_streak = 0;
        engine.last_page = PageKind::NotLoggedIn;
        engine.last_ocr_attempt_at = Some(Instant::now());
        let obs = engine.observe(&dialog, &mut vision).unwrap();
        assert!(obs.evidence_stale);
        assert!(engine.last_ocr_cost.is_none(), "no match wake on login");
    }

    #[test]
    fn match_wake_replay_title_rereads_real_crop_and_rejects_unsafe_contexts() {
        use crate::match_transition_ocr::recover_replay_title;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut vision = Vision::from_models_dir(
            &repo.join("src/EfootballBot/models"),
            v2_vision::Ep::Cpu,
            v2_vision::VisionOptions::default(),
        )
        .expect("load Tiny and YOLO");
        let frame = match_wake_fixture("inmatch_popup_tr.png");
        let mut obs = words_obs(&["球员甲"]);
        let title = recover_replay_title(&frame, &obs, PageKind::Unknown, |crop| {
            assert!(crop.w < frame.w / 5 && crop.h <= frame.h / 16);
            vision.recognize(crop).ok()
        })
        .expect("real replay title from its bounded crop");
        assert!((0.070..0.253).contains(&title.x));
        assert!((0.075..0.125).contains(&title.y));
        let mut augmented = obs.clone();
        augmented.replace_words(obs.words.iter().cloned().chain([title.clone()]).collect());
        assert!(crate::match_brain::is_replay_cutscene(&augmented));
        let engine = test_engine();
        assert_eq!(engine.match_brain.classify(&obs), PageKind::Unknown);
        assert_eq!(engine.match_brain.classify(&augmented), PageKind::HasConfirm);
        assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
            Some(vec![title.clone(), title.clone()])
        })
        .is_none());
        obs.replace_words(words_obs(&["取消"]).words);
        assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
            panic!("must not crop with competing controls")
        })
        .is_none());
        obs.replace_words(Vec::new());
        assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
            panic!("must not crop a frame without any readable full-frame OCR")
        })
        .is_none());
        obs.replace_words(words_obs(&["球员甲"]).words);
        obs.evidence_stale = true;
        assert!(recover_replay_title(&frame, &obs, PageKind::Unknown, |_| {
            panic!("must not crop if full-frame OCR is stale")
        })
        .is_none());
    }

    #[test]
    fn match_wake_edges_deduplicate_and_bound_flicker() {
        let mut engine = test_engine();
        let now = Instant::now();
        assert!(engine.match_wake_edge_due(Some(MatchWakeCue::Replay), true, now));
        assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Replay), false, now));
        assert!(!engine.match_wake_edge_due(None, true, now));
        engine.last_match_wake_cue = Some(MatchWakeCue::Replay);
        engine.last_match_wake_edge = Some(now);
        assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Dialog), true, now));
        assert!(engine.match_wake_edge_due(Some(MatchWakeCue::Dialog), true, now + MATCH_WAKE_EDGE_FLOOR));
        assert!(!engine.match_wake_edge_due(Some(MatchWakeCue::Replay), true, now + MATCH_WAKE_EDGE_FLOOR));
    }

    #[test]
    fn match_wake_waits_if_replay_recognition_fails_or_a_tap_would_use_old_pixels() {
        let live = match_wake_fixture("inmatch_user_1.png");
        let mut vision = yolo_only_vision(); // Deliberately cannot run OCR.
        let mut engine = steady_match_engine(&live);
        engine.cfg.yolo.enabled = false;
        let replay = match_wake_fixture("inmatch_popup_tr.png");
        let obs = engine.observe(&replay, &mut vision).expect("cached words for diagnosis only");
        assert!(engine.last_ocr_cost.is_some() && obs.evidence_stale && !obs.mostly_black);
        assert_eq!(engine.tick(&obs), BotAction::Wait(100));
        assert_eq!(engine.last_page, PageKind::InMatch, "stale text must not advance policy");

        let mut engine = steady_match_engine(&live);
        engine.cfg.yolo.enabled = false;
        engine.last_idle_tap_at = None; // Tap is due now.
        engine.last_ocr_frame = None;   // Evidence is not from this screenshot.
        let obs = engine.observe(&live, &mut vision).expect("no usable fresh OCR");
        assert!(engine.last_ocr_cost.is_some() && obs.evidence_stale);
        assert_eq!(engine.tick(&obs), BotAction::Wait(100), "no A on stale pitch");
    }

    #[test]
    fn steady_in_match_streak_activates_and_resets_on_non_pitch() {
        let mut engine = test_engine();
        let mut pitch_obs = Observation::default();
        pitch_obs.words = vec![Word {
            text: "35:10".to_string(),
            x: 0.05,
            y: 0.05,
            w: 0.05,
            h: 0.03,
            score: 0.9,
        }];
        pitch_obs.probes.has_pixels = true;
        pitch_obs.probes.pitch_like = true;
        for _ in 0..STEADY_IN_MATCH_MIN_STREAK {
            let _ = engine.tick(&pitch_obs);
        }
        assert_eq!(engine.steady_in_match_streak, STEADY_IN_MATCH_MIN_STREAK);

        let mut popup_obs = Observation::default();
        popup_obs.words = vec![Word {
            text: "确定".to_string(),
            x: 0.45,
            y: 0.6,
            w: 0.1,
            h: 0.04,
            score: 0.9,
        }];
        popup_obs.probes.has_pixels = true;
        popup_obs.probes.mostly_light_page = true;
        let _ = engine.tick(&popup_obs);
        assert_eq!(engine.steady_in_match_streak, 0);
    }

    #[test]
    fn cross_page_ping_pong_emits_root_cause_warning() {
        let mut engine = test_engine();
        for _ in 0..3 {
            engine.record_page_history(PageKind::MatchHub);
            engine.record_page_history(PageKind::LeaguePage);
        }
        let outcome = engine.poll_side_channels();
        assert!(
            outcome
                .logs
                .iter()
                .any(|l| l.contains("[进度告警]") && l.contains("跨页循环") && l.contains("原因未确认")),
            "expected cross-page loop warning, got {:?}",
            outcome.logs
        );
    }

    #[test]
    fn same_page_no_response_attributes_static_vs_changed_visual() {
        let mut engine = test_engine();
        let mut obs = Observation::default();
        obs.words = vec![Word {
            text: "前往比赛设置查看详情当前不可用请重试确认".to_string(),
            x: 0.3,
            y: 0.5,
            w: 0.3,
            h: 0.04,
            score: 0.9,
        }];
        obs.probes.light_share = 0.2;
        let _ = engine.tick(&obs);
        engine.liveness_since = Some(Instant::now() - Duration::from_secs(25));
        engine.liveness_actions = 3;
        let _ = engine.tick(&obs);
        let first = engine.poll_side_channels();
        assert!(
            first.logs.iter().any(|l| l.contains("画面特征与焦点提示未观察到变化") && l.contains("原因未确认")),
            "expected static frame attribution, got {:?}",
            first.logs
        );

        engine.last_stall_diag_at = None;
        obs.probes.light_share = 0.45;
        let _ = engine.tick(&obs);
        let second = engine.poll_side_channels();
        assert!(
            second.logs.iter().any(|l| l.contains("部分画面特征或焦点提示变化") && l.contains("原因未确认")),
            "expected visual-changed attribution, got {:?}",
            second.logs
        );

        engine.liveness_since = Some(Instant::now() - Duration::from_secs(45));
        assert_eq!(engine.tick(&obs), BotAction::Nothing);
        assert!(engine.is_stopped());
        let note = engine.take_stop_note().expect("progress stop records its trigger");
        assert!(note.contains("原因未确认") && note.contains("3 次操作"));
        assert!(!note.contains("Steam Input") && !note.contains("没有收到任何"));
    }
}
