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
//! 4. 弹窗优先（[`PopupBrain`]）：有动作就直接返回；
//! 5. 当前场景（[`Scenario::step`]）：有动作就直接返回；
//! 6. [`MatchBrain`]：有动作就直接返回；
//! 7. 比赛内无事 → [`BotAction::IdleTap`]，其它 → [`BotAction::Nothing`]。
//!
//! 场次记账只在引擎里做（[`BotEngine::note_match_done`] /
//! [`BotEngine::note_match_skipped`]，计数器只归引擎所有）；场景里不记。
//!
//! # 执行（`execute`）
//!
//! 把 [`BotAction`] 翻译成 [`PadState`] 发布到 `PadSharedV1`：
//! Confirm→A、Back→B、方向键/X/Y/Start 对应位；
//! Wait/IdleTap/Nothing 不按键（只发一次中性状态防残留半按）。
//! 按压时长用 `AppConfig.timing` 的 `tap_hold_ms` / `tap_gap_ms`。
//!
//! # 运行外壳（`run_step` / `observe`）
//!
//! 薄壳：捕获一帧（200ms 节拍）→ OCR（按 `ocr_interval_ms` 节流复用
//! 上次结果）+ YOLO → [`BotEngine::tick`] → [`BotEngine::execute`]。
//! Linux 上 [`open_capturer`] 直接报 `Unsupported`，这里把它翻成明确的
//! [`EngineError::CaptureUnavailable`]，不 panic、不假装工作。
//! 真机才有的东西（DXGI/WGC 捕获、DML、共享内存跨进程、ViGEmBus 真连接、
//! 热键钩子 `GlobalHotkey::register`）本层只留接口与错误，不冒充已验证。

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use v2_core::AppConfig;
use v2_input::pad::buttons;
use v2_input::{HotkeyState, MainPressOutcome, PadState, PadWriter};
use v2_vision::{
    open_capturer, resolve_ep, Capturer, Ep, Frame, Vision, YOLO_DEFAULT_IOU_THRESH,
    YOLO_DEFAULT_SCORE_THRESH,
};

use crate::match_brain::{MatchBrain, PageKind};
use crate::popup_brain::{PopupBrain, ReconnectVerdict, ReconnectWatch};
use crate::{BotAction, Observation, Scenario, Word};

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

/// 引擎主循环的节拍：捕获取帧超时（毫秒）。心跳 200ms 的节拍锚点。
const CAPTURE_TIMEOUT_MS: u32 = 200;

/// 掉线重连只有版式证据时的观察等待（C# 主循环 `1200ms`）。
const RECONNECT_PENDING_WAIT_MS: u64 = 1200;

/// 主循环一轮的默认延时（C# 主循环场景返回后的 `300ms` 档）。
pub const DEFAULT_TICK_DELAY_MS: u64 = 300;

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
    /// 当前场景请求重启游戏（引擎已按“失败”回调 `on_restarted(false)`；
    /// 真重启是 Windows 进程操作，v2 尚未接入，宿主据此记 `last_error`）。
    pub restart_requested: bool,
}
pub struct BotEngine {
    cfg: AppConfig,
    popup: PopupBrain,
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
    /// 上次 OCR 的时间（按 `ocr_interval_ms` 节流）。
    last_ocr_at: Option<Instant>,
    /// 上次 OCR 的词块（间隔内复用，避免同帧双跑 OCR）。
    last_words: Vec<Word>,
}

impl BotEngine {
    /// 新建引擎（只做装配，不启动捕获/手柄/热键钩子）。
    #[must_use]
    pub fn new(cfg: AppConfig) -> Self {
        Self {
            cfg,
            popup: PopupBrain::new(),
            match_brain: MatchBrain::new(),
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
            last_ocr_at: None,
            last_words: Vec::new(),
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
    pub fn set_active(&mut self, id: &str) -> bool {
        match self.scenarios.iter().position(|s| s.id() == id) {
            Some(i) => {
                self.active = Some(i);
                self.scenarios[i].reset();
                true
            }
            None => false,
        }
    }

    // ---- 热键 / 暂停（Ctrl+T 语义走 v2_input::HotkeyState）----

    /// 主热键（默认 Ctrl+T）按下：运行中 → 暂停；暂停中 → 彻底停止。
    /// 调用方须先做「同一主键未松开不重复触发」的去抖（见 `HotkeyState` 文档）。
    pub fn on_main_hotkey(&mut self) -> MainPressOutcome {
        match self.hotkey.on_main_press() {
            MainPressOutcome::Pause => {
                self.paused = true;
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
            true
        } else {
            false
        }
    }

    /// 直接置暂停/恢复（GUI 按钮等非热键入口用）。
    pub fn set_paused(&mut self, on: bool) {
        self.paused = on;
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
    /// 各大脑内部状态；场次计数不清零（会话统计由调用方在新建引擎时起算）。
    pub fn reset_session(&mut self) {
        self.hotkey = HotkeyState::new();
        self.paused = false;
        self.stopped = false;
        self.step_once = false;
        self.black_streak = 0;
        self.popup.reset();
        self.reconnect_watch.reset();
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
            let (m, k) = (self.matches_done as i32, self.key_matches as i32);
            let cfg = self.cfg.clone();
            if self.scenarios[i].check_match_stop(m, k, &cfg) {
                self.stopped = true;
            }
        }
    }

    /// 跳过一场普通比赛（只打关键比赛模式下重启游戏放弃的那场）。
    pub fn note_match_skipped(&mut self) {
        self.skipped_matches += 1;
    }

    /// 已完成场次。
    #[must_use]
    pub const fn matches_done(&self) -> u32 {
        self.matches_done
    }

    /// 其中关键比赛场次。
    #[must_use]
    pub const fn key_matches(&self) -> u32 {
        self.key_matches
    }

    /// 跳过的普通比赛场次。
    #[must_use]
    pub const fn skipped_matches(&self) -> u32 {
        self.skipped_matches
    }

    // ---- M2 遗留边信道（M3 接线）----

    /// 每轮 `run_step` 后由宿主调一次：读当前场景的边信道钩子并应用。
    ///
    /// 顺序：停机优先（`should_stop` 为真 → `stopped = true`，不再切场景
    /// 或处理重启）；接力（`take_handoff` 有值 → `set_active` 切场景，
    /// 找不到 id 则只报 `handoff_unknown`，不崩）；重启请求
    /// （`take_restart_request` 为真 → 直接回调 `on_restarted(false)`，
    /// 因为真重启是 Windows 进程操作、v2 尚未接入，绝不假装重启成功；
    /// 回调作用在发出请求的原场景上，即使本轮同时发生了接力切换）。
    /// 不改 `tick` / `run_step` 的既有派发顺序。
    #[must_use]
    pub fn poll_side_channels(&mut self) -> SideChannelOutcome {
        let mut out = SideChannelOutcome::default();
        let Some(i) = self.active else {
            return out;
        };
        // 三个信号一次性读出来（take_* 会消费），再应用，避免借用冲突。
        let stop = self.scenarios[i].should_stop();
        let handoff = self.scenarios[i].take_handoff();
        let restart = self.scenarios[i].take_restart_request();
        if stop {
            self.stopped = true;
            out.stop_requested = true;
            return out;
        }
        if let Some(target) = handoff {
            if self.set_active(&target) {
                out.handoff_switched = Some(target);
            } else {
                out.handoff_unknown = Some(target);
            }
        }
        if restart {
            out.restart_requested = true;
            self.scenarios[i].on_restarted(false);
        }
        out
    }

    // ---- 纯决策：派发 ----

    /// 一轮决策：按「弹窗 > 场景 > MatchBrain > IdleTap」派发。
    /// 纯函数（不碰手柄、不做 I/O），便于离线单测。
    pub fn tick(&mut self, obs: &Observation) -> BotAction {
        if self.stopped {
            return BotAction::Nothing;
        }
        if self.paused {
            if !self.step_once {
                return BotAction::Nothing;
            }
            // 单步：消费掉请求，跑一轮决策，本轮结束后仍处于暂停。
            self.step_once = false;
        }

        // 黑帧门控：捕获全黑时不识别不按键（单帧黑只是过场闪黑）。
        if obs.mostly_black {
            self.black_streak += 1;
            return if self.black_streak >= BLACK_STREAK_SUSTAINED {
                BotAction::Wait(1000)
            } else {
                BotAction::Wait(350)
            };
        }
        self.black_streak = 0;

        // 掉线重连弹窗（系统级，盖在任何界面上）：引擎层统一拦截。
        let (verdict, _text_evidence) = self.reconnect_watch.observe(obs);
        match verdict {
            ReconnectVerdict::Act => return self.popup.decide_reconnect(obs),
            ReconnectVerdict::Pending => return BotAction::Wait(RECONNECT_PENDING_WAIT_MS),
            ReconnectVerdict::None => {}
        }

        // ① 弹窗优先。
        let popup_action = self.popup.decide(obs);
        if popup_action != BotAction::Nothing {
            return popup_action;
        }

        // ② 当前场景。
        if let Some(i) = self.active {
            let action = self.scenarios[i].step(obs, &self.cfg);
            if action != BotAction::Nothing {
                return action;
            }
        }

        // ③ 共享决策大脑。
        let match_action = self.match_brain.decide(obs);
        if match_action != BotAction::Nothing {
            return match_action;
        }

        // ④ 比赛内无事 → 空闲轻点；其它 → 什么都不做。
        if self.match_brain.classify(obs) == PageKind::InMatch {
            BotAction::IdleTap
        } else {
            BotAction::Nothing
        }
    }

    // ---- 执行：BotAction → PadState ----

    /// 纯映射：动作 → 手柄状态（测试用；`Wait` / `IdleTap` / `Nothing`
    /// 不按键，返回中性状态）。
    #[must_use]
    pub fn action_to_pad_state(action: BotAction) -> PadState {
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
            BotAction::Wait(_) | BotAction::IdleTap | BotAction::Nothing => 0,
        };
        PadState::neutral().with_button(button)
    }

    /// 执行一个动作：按键类先发布按压态（并刷一次心跳），按
    /// `tap_hold_ms` 后松手，再等 `tap_gap_ms`；`Wait(ms)` 只等不等按；
    /// `IdleTap` / `Nothing` 只发一次中性状态防残留半按。
    pub fn execute(&mut self, action: BotAction, pad: &mut PadWriter) {
        match action {
            BotAction::Wait(ms) => {
                std::thread::sleep(Duration::from_millis(ms));
            }
            BotAction::IdleTap | BotAction::Nothing => {
                pad.publish(&PadState::neutral());
                pad.heartbeat(now_ms());
            }
            _ => {
                pad.publish(&Self::action_to_pad_state(action));
                pad.heartbeat(now_ms());
                let hold = self.cfg.timing.tap_hold_ms.max(0) as u64;
                std::thread::sleep(Duration::from_millis(hold));
                pad.publish(&PadState::neutral());
                let gap = self.cfg.timing.tap_gap_ms.max(0) as u64;
                std::thread::sleep(Duration::from_millis(gap));
            }
        }
    }

    /// 200ms 节拍心跳：刷新共享内存里的心跳时间戳（调用方每轮都应调，
    /// 即使本轮无按键——代理侧按心跳判写者存活）。
    pub fn heartbeat(&mut self, pad: &mut PadWriter) {
        let _ = self;
        pad.heartbeat(now_ms());
    }

    // ---- 运行外壳：捕获 + 推理 + 决策 + 执行 ----

    /// 按配置的捕获后端打开捕获器。Linux 上返回
    /// [`EngineError::CaptureUnavailable`]（DXGI/WGC 是 Windows API）。
    ///
    /// # Errors
    /// - 捕获后端不受支持（Linux 上恒错）时返回 `CaptureUnavailable`。
    pub fn open_capturer(&self, hwnd: isize) -> Result<Box<dyn Capturer>, EngineError> {
        // 配置默认是 WGC（与 C# 同默认），但 v2 还没有窗口定位，调用方传的是
        // `hwnd = 0`（整屏）。WGC 必须要窗口句柄，`hwnd = 0` 必然报错——
        // 这里把「WGC + 无窗口」降级成 auto（无句柄时 auto 即 DXGI 整屏），
        // 否则默认配置一启动就掉进降级循环，挂机根本跑不起来。
        let backend = match (self.cfg.capture_mode.as_i32() == 1, hwnd) {
            (true, 0) => "auto",
            (true, _) => "wgc",
            (false, _) => "dxgi",
        };
        open_capturer(backend, hwnd).map_err(|e| {
            EngineError::CaptureUnavailable(format!(
                "捕获后端 {backend} 打开失败（{e}）；DXGI/WGC 仅支持 Windows"
            ))
        })
    }

    /// 从模型目录装配视觉管线（YOLO + PP-OCR）。
    ///
    /// # Errors
    /// - 模型目录缺文件或 ONNX 会话建不出时返回 `VisionMissing`。
    pub fn load_vision(models_dir: &Path, ep_name: &str) -> Result<Vision, EngineError> {
        let ep: Ep = resolve_ep(ep_name);
        Vision::from_models_dir(models_dir, ep).map_err(|e| {
            EngineError::VisionMissing(format!("模型目录 {} 装配失败：{e}", models_dir.display()))
        })
    }

    /// 对一帧做感知：OCR（按 `ocr_interval_ms` 节流，间隔内复用上次词块）
    /// + YOLO 检测，拼成 [`Observation`]。
    ///
    /// YOLO 模型缺失时只跑 OCR（检测为空），与 C#「YOLO 缺失不阻塞启动」一致。
    ///
    /// # Errors
    /// - OCR 引擎缺失且无可复用的上次结果时返回 `Inference`；
    /// - YOLO 已加载但本轮推理失败时返回 `Inference`。
    pub fn observe(
        &mut self,
        frame: &Frame,
        vision: &mut Vision,
    ) -> Result<Observation, EngineError> {
        let interval = self.cfg.timing.ocr_interval_ms.max(0) as u128;
        let ocr_due = match self.last_ocr_at {
            None => true,
            Some(t) => t.elapsed().as_millis() >= interval,
        };
        let words = if ocr_due {
            match vision.recognize(&frame.as_bgra()) {
                Ok(words) => {
                    self.last_ocr_at = Some(Instant::now());
                    self.last_words = words.clone();
                    words
                }
                Err(e) => {
                    if self.last_words.is_empty() {
                        return Err(EngineError::Inference(format!("OCR 推理失败：{e}")));
                    }
                    // OCR 单轮失败不丢整帧：沿用上次词块继续决策。
                    self.last_words.clone()
                }
            }
        } else {
            self.last_words.clone()
        };
        let detects = match vision.detect(
            &frame.as_bgra(),
            YOLO_DEFAULT_SCORE_THRESH,
            YOLO_DEFAULT_IOU_THRESH,
        ) {
            Ok(detects) => detects,
            Err(e) => {
                if vision.yolo.is_none() {
                    Vec::new()
                } else {
                    return Err(EngineError::Inference(format!("YOLO 推理失败：{e}")));
                }
            }
        };
        Ok(Observation {
            words,
            detects,
            mostly_black: frame.mostly_black(),
            width: frame.w,
            height: frame.h,
        })
    }

    /// 跑一轮完整节拍：取帧（200ms 超时）→ 感知 → 决策 → 执行。
    /// 无新帧时返回 [`BotAction::Nothing`]（只刷心跳，不按键）。
    ///
    /// # Errors
    /// - 捕获 I/O 错误或推理失败时返回 `EngineError`，调用方按退避处理。
    pub fn run_step(
        &mut self,
        capturer: &mut dyn Capturer,
        vision: &mut Vision,
        pad: &mut PadWriter,
    ) -> Result<BotAction, EngineError> {
        let frame = capturer.next_frame(CAPTURE_TIMEOUT_MS)?;
        let Some(frame) = frame else {
            pad.heartbeat(now_ms());
            return Ok(BotAction::Nothing);
        };
        let obs = self.observe(&frame, vision)?;
        let action = self.tick(&obs);
        self.execute(action, pad);
        Ok(action)
    }
}
