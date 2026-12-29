use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use v2_vision::{Capturer, Frame};

use crate::match_brain::PageKind;
use crate::step_metrics::ActionTiming;
use crate::{BotAction, Observation};

use super::fault_diag;
use super::input_review;

/// Lock-free snapshot for a host stop command; reading it never waits for
/// the engine mutex or for a native capture/model call to return.
#[derive(Clone, Default)]
pub struct EnginePhaseProbe(Arc<AtomicU8>);

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum EnginePhase {
    Idle,
    Capture,
    Inference,
    Decision,
    Input,
}

impl EnginePhaseProbe {
    pub(super) fn mark(&self, phase: EnginePhase) {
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

pub(super) struct ClearPhase(pub(super) EnginePhaseProbe);
impl Drop for ClearPhase {
    fn drop(&mut self) {
        self.0.mark(EnginePhase::Idle);
    }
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
    /// 屏幕捕获不可用（Linux 上 DXGI/WGC 不存在；见 [`super::BotEngine::open_capturer`]）。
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

/// Return borrowed capture storage even on early exits and inference errors.
/// A frame whose ownership moved to an asynchronous sample cannot be reused.
pub(super) struct RecyclableCapture<'a> {
    pub(super) source: &'a mut dyn Capturer,
    pub(super) frame: Option<Frame>,
}

impl Drop for RecyclableCapture<'_> {
    fn drop(&mut self) {
        if let Some(frame) = self.frame.take() {
            self.source.recycle(frame.bgra);
        }
    }
}

/// 超时收尾的原因（G16②）：同样是「5 分钟无比赛特征」，这两种情况
/// 事后定位完全不同，必须分开记。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchTimeoutCause {
    /// 开赛后整个窗口再没见过比赛画面（特征跨度 < 60s）：疑似单帧误判开场，或卡在某页不动。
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
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SideChannelOutcome {
    /// 当前场景请求停机（引擎已置 `stopped = true`）。
    pub stop_requested: bool,
    /// 接力成功切换到的场景 id。
    pub handoff_switched: Option<String>,
    /// 队列任务在会话内无缝完成并移交下一项时，刚完成的场景 id。
    pub queue_task_completed: Option<String>,
    /// 接力目标不在注册表里（引擎未切换，宿主记错误）。
    pub handoff_unknown: Option<String>,
    /// 当前场景请求重启游戏。
    pub restart_requested: bool,
    /// 场景子流程攒下的日志行。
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
pub(super) enum EvidenceOrigin {
    CurrentFrame,
    IdenticalFrame,
    StaleOrUnavailable,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct FrameEvidence {
    pub(super) ocr: EvidenceOrigin,
    pub(super) yolo: EvidenceOrigin,
    pub(super) visual_focus: bool,
}

impl FrameEvidence {
    pub(super) fn from_observation(
        obs: &Observation,
        fresh_ocr: bool,
        fresh_yolo: bool,
        yolo_enabled: bool,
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

pub(super) const PAGE_CAPTURE_SETTLE: Duration = Duration::from_secs(1);

// Diagnostic focus only. Never use a direction-only row to authorize a purchase.
pub(super) fn navigation_focus(page: PageKind, obs: &Observation) -> Option<usize> {
    if page == PageKind::PointsPage {
        return obs.probes.league_points_focus.map(|f| match f {
            crate::probes::LeaguePointsFocus::Loan => 0,
            crate::probes::LeaguePointsFocus::Items => 1,
        });
    }
    if page == PageKind::ItemList {
        return obs
            .probes
            .league_item_focus
            .map(|item| item.row)
            .or(obs.probes.league_item_directional_row)
            .and_then(|row| usize::try_from(row).ok());
    }
    obs.focused_hub_slot
}

pub(super) fn transition_expectation(page: PageKind, action: &BotAction) -> Option<&'static str> {
    match (page, action.inner()) {
        (PageKind::MainMenu, BotAction::Confirm) => Some("比赛页"),
        (PageKind::MatchHub, BotAction::Confirm) => Some("模块入口"),
        (
            PageKind::MainMenu
            | PageKind::MatchHub
            | PageKind::LeaguePage
            | PageKind::PointsPage
            | PageKind::ItemList
            | PageKind::DifficultyPage,
            BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight,
        ) => Some("目标焦点"),
        (
            PageKind::HasConfirm
            | PageKind::FullTime
            | PageKind::MatchStartPage
            | PageKind::MatchPause
            | PageKind::KeyMatchDialog
            | PageKind::DifficultyPage,
            BotAction::Confirm,
        ) => Some("确认后的页面"),
        (page, BotAction::Back) if page != PageKind::InMatch => Some("上一级页面"),
        _ => None,
    }
}

pub(super) fn wait_for_page_capture(
    page: PageKind,
    action: &BotAction,
    scenario_transition: bool,
) -> bool {
    match action.inner() {
        BotAction::Confirm => {
            scenario_transition
                || matches!(
                    page,
                    PageKind::MainMenu
                        | PageKind::MatchHub
                        | PageKind::MatchStartPage
                        | PageKind::FullTime
                        | PageKind::DifficultyPage
                )
        }
        BotAction::Back => matches!(
            page,
            PageKind::MatchHub
                | PageKind::LeaguePage
                | PageKind::ItemList
                | PageKind::PointsPage
                | PageKind::DifficultyPage
                | PageKind::LeagueSquadPage
                | PageKind::LeagueInfoPage
        ),
        _ => false,
    }
}

/// Owns one engine-side navigation window. Scenarios still own success/retry predicates.
#[derive(Default)]
pub(super) struct PageTransition {
    pub(super) focus_review: Option<input_review::FocusReview>,
    pub(super) difficulty_review: Option<input_review::DifficultyReview>,
    pub(super) menu_settle: Option<input_review::MenuSettleReview>,
    pub(super) cadence: input_review::MenuCadence,
    pub(super) observation: Option<NavigationEvent>,
    pub(super) observation_receipt_seq: Option<u64>,
    pub(super) trace: Option<ActionTiming>,
    pub(super) capture_not_before: Option<Instant>,
}

impl PageTransition {
    pub(super) fn settle_after(&mut self, released: Instant) {
        self.capture_not_before = Some(released + PAGE_CAPTURE_SETTLE);
    }

    pub(super) fn prepare_capture(
        &mut self,
        capture: &mut dyn Capturer,
        wait_interrupted: impl FnOnce(u64) -> bool,
    ) -> bool {
        let Some(ready) = self.capture_not_before.take() else {
            return true;
        };
        let left = ready.saturating_duration_since(Instant::now());
        if !left.is_zero() && wait_interrupted(left.as_millis() as u64 + 1) {
            self.capture_not_before = Some(ready);
            return false;
        }
        capture.discard_frames_before(ready);
        true
    }
}

/// 一场已结束的对局记录（可信关场时排出，宿主归档 + 最近对局；超时关场不产生记录）。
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

/// `apply_hot_config` 的结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HotApplyReport {
    /// 已热更新的配置段。
    pub applied: Vec<String>,
    /// 需要重启才生效的配置段。
    pub needs_restart: Vec<String>,
}

/// PerfTrace 行的宿主接收端。
pub(super) type PerfTraceSink = Box<dyn FnMut(&str) + Send>;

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

    pub(super) fn from_fresh(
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

pub(super) struct ObservedFrame {
    pub(super) observation: Observation,
    pub(super) fresh_ocr: bool,
    pub(super) fresh_yolo: bool,
}

/// This policy controls only timing after an already authorized A.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ConfirmPacing {
    #[default]
    Ordinary,
    VerifiedReplay,
    Cutscene,
}

impl ConfirmPacing {
    pub(super) fn deferred(self, action: &BotAction) -> bool {
        let planned = match self {
            Self::Ordinary => return false,
            Self::VerifiedReplay => super::VERIFIED_POPUP_RECHECK_MS,
            Self::Cutscene => super::CUTSCENE_CONFIRM_WAIT_MS,
        };
        action.is_confirm() && action.wait_ms() == planned
    }

    pub(super) fn begin(self, pressed: Instant, input_ready: Instant) -> Option<ConfirmWatch> {
        let expires = match self {
            Self::Ordinary => return None,
            Self::VerifiedReplay => pressed + Duration::from_millis(super::ORDINARY_CONFIRM_WAIT_MS),
            Self::Cutscene => input_ready + Duration::from_millis(super::CUTSCENE_CONFIRM_WAIT_MS),
        };
        Some(ConfirmWatch { policy: self, expires })
    }

    pub(super) fn recheck_ms(self) -> u64 {
        match self {
            Self::Ordinary => super::ORDINARY_CONFIRM_WAIT_MS,
            Self::VerifiedReplay => super::VERIFIED_POPUP_RECHECK_MS,
            Self::Cutscene => super::CUTSCENE_RECHECK_MS,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ConfirmWatch {
    pub(super) policy: ConfirmPacing,
    pub(super) expires: Instant,
}

#[derive(Default)]
pub(super) struct HardCaseWatch {
    pub(super) pending: Option<String>,
    pub(super) unknown_since: Option<Instant>,
    pub(super) last_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct MatchTimestamps {
    pub(super) last_fulltime_at: Option<Instant>,
    pub(super) last_league_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct ParkWatch {
    pub(super) blind_count: u32,
    pub(super) last_seen_at: Option<Instant>,
    pub(super) restore_requested: bool,
}

#[derive(Default)]
pub(super) struct DiagState {
    pub(super) last_pad_submit_failed_at: Option<Instant>,
    pub(super) last_proxy_read_advanced: Option<bool>,
    pub(super) last_proxy_heartbeat_fresh: Option<bool>,
    pub(super) last_fault_cause: Option<fault_diag::FaultCause>,
    pub(super) last_popup_basis: Option<fault_diag::PopupDecisionInfo>,
}
