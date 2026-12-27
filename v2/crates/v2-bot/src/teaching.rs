//! 教学控制器（G-教学，对应 C# `TeachingController.cs` + `ActionTrace.cs`）。
//!
//! 只录「OCR 词 + YOLO 计数 + 按键」到 `data/traces/<name>.json`，不存像素、
//! 不联网、不入库；复现画面不匹配就停手，连续多次不匹配自动退出交回正常挂机。
//!
//! # 模式（默认 Off，须配置显式开启；前端在设置页开发者区改
//! # `Learning.TeachingEnabled/TeachingMode/TeachingTraceName`，
//! # 经 `set_config` → `apply_hot_config` 热更新）
//!
//! - `Off`：不拦截；
//! - `Record`：轮询物理手柄（slot 0）白名单按键的新按下或 RT 上升沿，
//!   逐条记轨迹；录制期间场景决策一律让路（用户在亲自演示，
//!   引擎不注入任何按键），脏轨迹每 2s 落盘，停机时 `flush()`；
//! - `ReplaySequential`：只比 `_nextIndex` 那步，跑完 → Off；
//! - `ReplayRuleBook`：取全轨迹最高分那步，不按顺序。
//!
//! # 与 C# 的差异（诚实记录）
//!
//! - 前台窗口门：C# 只在游戏窗口前台时录制（`GetForegroundWindow` +
//!   标题含 eFootball）；v2 由宿主每拍调 `set_game_foreground`
//!   （`GetForegroundWindow == 游戏 hwnd`）同步，非前台时不录新键——
//!   宿主未同步时默认前台（`true`）。
//! - Record 在 Linux 上无输入源（`try_read_slot` 返回 `None`），
//!   故 Record 仅 Windows 可用；Replay 不依赖手柄输入，跨平台可用。
//! - 白名单内多键同拍新按下时只取一枚（固定优先级 A > B > X > Y >
//!   方向键 > Start > LB > RB > RT；C# 未定顺序，v2 显式定死）。
//! - YOLO 类别计数一致率取「计数相等的类别数 / 9」（C# 只说“类别计数
//!   一致率”，未给公式；v2 取最直白的口径）。
//! - 轨迹步的 `delay_ms` 在 Record 时是与上一步的间隔（夹 100–10000ms，
//!   首步 100ms）；Replay 时按 `delay_ms`（夹 100–5000ms）
//!   以 `WaitAfter(按键, delay)` 发出（C#：按键后等 `teachDelay`）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use v2_core::config::LearningConfig;
use v2_input::pad_probe::XInputState;

use crate::ocr_norm::normalize_text;
use crate::{BotAction, Detect, Observation, Word};

/// YOLO 类别数（唯一数据源：`v2_vision::YOLO_CLASS_COUNT_11`，0–10）。
const YOLO_CLASS_COUNT: usize = v2_vision::YOLO_CLASS_COUNT_11;

fn deserialize_yolo_counts<'de, D>(deserializer: D) -> Result<[u32; YOLO_CLASS_COUNT], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Vec<u32> = Vec::deserialize(deserializer)?;
    let mut out = [0u32; YOLO_CLASS_COUNT];
    for (i, v) in raw.into_iter().take(YOLO_CLASS_COUNT).enumerate() {
        out[i] = v;
    }
    Ok(out)
}

/// 录制白名单（C# `WhiteMask`）：方向键 / Start / 肩键 / A/B/X/Y；
/// Back、摇杆按下、扳机不录（RT ≥128 单独记）。
const WHITE_MASK: u16 = 0x000F | 0x0010 | 0x0100 | 0x0200 | 0xF000;

/// RT 录制阈值（C#：`RT ≥ 128` 单独记）。
const RT_THRESHOLD: u8 = 128;

/// 录制步间隔夹取（C#：`gap` 夹 100–10000ms）。
const RECORD_GAP_MIN_MS: u64 = 100;
const RECORD_GAP_MAX_MS: u64 = 10_000;

/// 回放延迟夹取（C#：`delayMs` 夹 100–5000ms）。
const REPLAY_DELAY_MIN_MS: u64 = 100;
const REPLAY_DELAY_MAX_MS: u64 = 5_000;

/// 脏轨迹落盘间隔（C#：每 2s）。
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);

/// 教学模式（对应 C# `TeachingMode`；配置字符串解析，未知 → Off）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TeachingMode {
    /// 关闭（默认）。
    #[default]
    Off,
    /// 录制。
    Record,
    /// 顺序复现。
    ReplaySequential,
    /// 规则书复现（全轨迹最高分）。
    ReplayRuleBook,
}

impl TeachingMode {
    /// 配置字符串 → 模式（大小写不敏感；未知值 → Off）。
    /// 命名 `parse` 而不用 `from_str`（后者易与 `FromStr::from_str` 混淆）。
    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "record" => Self::Record,
            "replaysequential" | "replay_sequential" => Self::ReplaySequential,
            "replayrulebook" | "replay_rulebook" => Self::ReplayRuleBook,
            _ => Self::Off,
        }
    }

    /// 模式 → 配置字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Record => "Record",
            Self::ReplaySequential => "ReplaySequential",
            Self::ReplayRuleBook => "ReplayRuleBook",
        }
    }
}

/// 一帧的画面签名（C# `TraceSignature`）：OCR 词（归一化、长度≥2、
/// 去重、排序、最多 60 个）+ YOLO 各类别命中数（Score ≥ `min_score`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceSignature {
    /// 归一化 OCR 词（已去重、排序、上限 60）。
    pub words: Vec<String>,
    /// YOLO 各类别命中数（下标 = 类别 id，0–10；兼容读取旧 9 类轨迹）。
    #[serde(deserialize_with = "deserialize_yolo_counts")]
    pub yolo_counts: [u32; YOLO_CLASS_COUNT],
}

impl TraceSignature {
    /// 从一帧观测捕获签名。
    #[must_use]
    pub fn capture(words: &[Word], detects: &[Detect], min_score: f32) -> Self {
        let mut uniq: HashSet<String> = HashSet::new();
        for w in words {
            let n = normalize_text(&w.text);
            if n.chars().count() >= 2 {
                uniq.insert(n);
            }
        }
        let mut ws: Vec<String> = uniq.into_iter().collect();
        ws.sort();
        ws.truncate(60);
        let mut counts = [0u32; YOLO_CLASS_COUNT];
        for d in detects {
            if d.s >= min_score && (0..YOLO_CLASS_COUNT as i32).contains(&d.c) {
                counts[d.c as usize] += 1;
            }
        }
        Self {
            words: ws,
            yolo_counts: counts,
        }
    }

    /// 相似度（C# `SimilarityTo`）：0.8 × Jaccard（词集）+ 0.2 × YOLO
    /// 类别计数一致率（计数相等的类别数 / 9）。两词集皆空时 Jaccard 记 1.0
    ///（同为空屏，算相同画面）。
    #[must_use]
    pub fn similarity(&self, other: &Self) -> f64 {
        let a: HashSet<&str> = self.words.iter().map(String::as_str).collect();
        let b: HashSet<&str> = other.words.iter().map(String::as_str).collect();
        let jaccard = if a.is_empty() && b.is_empty() {
            1.0
        } else {
            let inter = a.intersection(&b).count() as f64;
            let union = a.union(&b).count() as f64;
            if union == 0.0 {
                1.0
            } else {
                inter / union
            }
        };
        let agree = self
            .yolo_counts
            .iter()
            .zip(other.yolo_counts.iter())
            .filter(|(x, y)| x == y)
            .count() as f64
            / YOLO_CLASS_COUNT as f64;
        0.8 * jaccard + 0.2 * agree
    }
}

/// 轨迹一步（C# `TraceStep`）：画面签名 + 按键 + 按后等待毫秒。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceStep {
    /// 步序号（0 起）。
    pub index: usize,
    /// 该步执行前的画面签名。
    pub signature: TraceSignature,
    /// 按键规范名（`A` / `B` / `X` / `Y` / `DPadUp` / … / `LB` / `RB` / `RT`）。
    pub button: String,
    /// 按后等待毫秒（Record 时是与上一步的间隔）。
    pub delay_ms: u64,
}

/// 一条轨迹（C# `ActionTrace`）：JSON 存 `data/traces/<name>.json`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionTrace {
    /// 轨迹名（即文件名 stem，须过 `safe_trace_name`）。
    pub name: String,
    /// 步（按 `index` 升序）。
    pub steps: Vec<TraceStep>,
}

impl ActionTrace {
    /// 新空轨迹。
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            steps: Vec::new(),
        }
    }

    /// 轨迹文件路径（`dir/<name>.json`）。
    #[must_use]
    pub fn path(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!("{name}.json"))
    }

    /// 存盘（父目录不存在时创建；失败返回错误文本，不 panic）。
    ///
    /// # Errors
    /// - 建目录 / 序列化 / 写盘失败时返回错误文本。
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("建轨迹目录失败：{e}"))?;
        let text =
            serde_json::to_string_pretty(self).map_err(|e| format!("轨迹序列化失败：{e}"))?;
        std::fs::write(Self::path(dir, &self.name), text).map_err(|e| format!("轨迹写盘失败：{e}"))
    }

    /// 读盘（名须过 `safe_trace_name`；文件缺失/损坏返回错误文本）。
    ///
    /// # Errors
    /// - 名字非法 / 文件缺失 / JSON 解析失败时返回错误文本。
    pub fn load(dir: &Path, name: &str) -> Result<Self, String> {
        if !safe_trace_name(name) {
            return Err(format!("轨迹名非法（只允许字母/数字/_/-）：{name}"));
        }
        let text = std::fs::read_to_string(Self::path(dir, name))
            .map_err(|e| format!("轨迹读盘失败：{e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("轨迹解析失败：{e}"))
    }

    /// 列出目录下全部轨迹名（只认 `.json`，按名字排序；目录不存在为空）。
    #[must_use]
    pub fn list_names(dir: &Path) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "json") {
                    p.file_stem().map(|s| s.to_string_lossy().into_owned())
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        names
    }
}

/// 轨迹名安全检查（C# `SafePath`）：只允许字母/数字/`_`/`-`，
/// 防路径穿越；空串非法。
#[must_use]
pub fn safe_trace_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 教学控制器（C# `TeachingController`）。
pub struct TeachingController {
    /// 是否启用（`Learning.TeachingEnabled`；false 时 `tick` 恒返回 `None`）。
    enabled: bool,
    configured_mode: TeachingMode,
    /// 当前模式。
    mode: TeachingMode,
    /// 当前轨迹（Record 时攒，Replay 时读）。
    trace: ActionTrace,
    /// 当前轨迹名（`Learning.TeachingTraceName`）。
    trace_name: String,
    /// 画面匹配阈值（夹 0.1–1.0，默认 `Learning.TeachingSimilarity`）。
    threshold: f64,
    /// 最大连续不匹配（≥1，默认 `Learning.TeachingMaxMisses`）。
    max_misses: u32,
    /// 当前连续不匹配。
    miss_streak: u32,
    /// 顺序复现的下一步下标。
    next_index: usize,
    /// YOLO 命中阈值（`config.yolo.classify_score`）。
    min_score: f32,
    /// 轨迹目录（`data_dir/traces`；`None` = 宿主未设置，录制/复现不可用）。
    data_dir: Option<PathBuf>,
    /// 上拍物理手柄白名单按键位（新按下判定用）。
    prev_buttons: u16,
    /// 上拍 RT 是否 ≥128（上升沿判定用）。
    prev_rt: bool,
    /// 上次录到按键的时刻（步间隔用）。
    last_press_at: Option<Instant>,
    /// 上次落盘时刻（脏轨迹 2s 一刷用）。
    last_flush_at: Option<Instant>,
    /// 轨迹有未落盘的改动。
    dirty: bool,
    /// 游戏窗口是否前台（宿主每拍同步；默认 true）。
    game_foreground: bool,
    /// 待排日志（引擎 `poll_side_channels` 经 `take_pending_logs` 排出）。
    pending_logs: Vec<String>,
}

impl TeachingController {
    /// 新控制器（默认 Off；`min_score` 取 `config.yolo.classify_score`）。
    #[must_use]
    pub fn new(min_score: f32) -> Self {
        Self {
            enabled: false,
            configured_mode: TeachingMode::Off,
            mode: TeachingMode::Off,
            trace: ActionTrace::new("demo"),
            trace_name: "demo".to_string(),
            threshold: 0.72,
            max_misses: 3,
            miss_streak: 0,
            next_index: 0,
            min_score,
            data_dir: None,
            prev_buttons: 0,
            prev_rt: false,
            last_press_at: None,
            last_flush_at: None,
            dirty: false,
            game_foreground: true,
            pending_logs: Vec::new(),
        }
    }

    /// 当前模式（引擎据此决定是否轮询物理手柄）。
    #[must_use]
    pub const fn mode(&self) -> TeachingMode {
        self.mode
    }

    /// 是否处于录制（引擎只在此时轮询物理手柄）。
    #[must_use]
    pub fn needs_pad_poll(&self) -> bool {
        self.enabled && self.mode == TeachingMode::Record
    }

    /// 设置轨迹目录（宿主传 `data_dir/traces`；只存路径，不读写）。
    pub fn set_data_dir(&mut self, dir: &Path) {
        self.data_dir = Some(dir.to_path_buf());
    }

    /// 设置 YOLO 命中阈值（`apply_hot_config` 里随 `classify_score` 同步）。
    pub fn set_min_score(&mut self, min_score: f32) {
        self.min_score = min_score;
    }

    /// 设置游戏窗口是否前台（宿主每拍同步；非前台时不录新键）。
    pub fn set_game_foreground(&mut self, foreground: bool) {
        self.game_foreground = foreground;
    }

    /// 取走待排日志（引擎 `poll_side_channels` 排出进日志环）。
    pub fn take_pending_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_logs)
    }

    /// 从 `LearningConfig` 应用教学配置（构造与 `apply_hot_config` 共用）。
    ///
    /// 模式切换的副作用：
    /// - 进 Record：开新空轨迹（名取配置），复位轮询状态；
    /// - 进 Replay*：读盘（目录未设/读盘失败 → 记日志并回 Off）；
    /// - 出 Off 以外 → Off：脏轨迹先落盘。
    ///
    /// 阈值夹 0.1–1.0，`max_misses` 下限 1；轨迹名非法时记日志并回 Off。
    pub fn apply_config(&mut self, cfg: &LearningConfig) {
        let new_enabled = cfg.teaching_enabled;
        let new_mode = TeachingMode::parse(&cfg.teaching_mode);
        let new_name = cfg.teaching_trace_name.clone();
        self.threshold = cfg.teaching_similarity.clamp(0.1, 1.0);
        self.max_misses = cfg.teaching_max_misses.max(1) as u32;
        let mode_changed = new_enabled != self.enabled
            || new_mode != self.configured_mode
            || new_name != self.trace_name;
        self.enabled = new_enabled;
        self.configured_mode = new_mode;
        self.trace_name = new_name;
        if !mode_changed {
            return;
        }
        // 离开旧模式：脏轨迹先落盘（Record 切走时不丢已录的步）。
        if self.dirty {
            self.flush();
        }
        self.mode = if self.enabled {
            new_mode
        } else {
            TeachingMode::Off
        };
        self.miss_streak = 0;
        self.next_index = 0;
        self.prev_buttons = 0;
        self.prev_rt = false;
        self.last_press_at = None;
        match self.mode {
            TeachingMode::Off => {}
            TeachingMode::Record => {
                if !safe_trace_name(&self.trace_name) {
                    self.pending_logs.push(format!(
                        "教学录制：轨迹名非法（只允许字母/数字/_/-）：{}，已关闭教学",
                        self.trace_name
                    ));
                    self.mode = TeachingMode::Off;
                    return;
                }
                self.trace = ActionTrace::new(&self.trace_name);
                self.dirty = false;
                self.last_flush_at = Some(Instant::now());
                self.pending_logs
                    .push(format!("教学录制开始：轨迹 {}", self.trace_name));
            }
            TeachingMode::ReplaySequential | TeachingMode::ReplayRuleBook => {
                let Some(dir) = self.data_dir.clone() else {
                    self.pending_logs
                        .push("教学复现：轨迹目录未设置（宿主未接线），已关闭教学".to_string());
                    self.mode = TeachingMode::Off;
                    return;
                };
                match ActionTrace::load(&dir, &self.trace_name) {
                    Ok(trace) => {
                        let n = trace.steps.len();
                        self.trace = trace;
                        self.pending_logs.push(format!(
                            "教学复现开始：轨迹 {}（{} 步，{}）",
                            self.trace_name,
                            n,
                            self.mode.as_str()
                        ));
                        if n == 0 {
                            self.pending_logs
                                .push("教学复现：轨迹为空，已关闭教学".to_string());
                            self.mode = TeachingMode::Off;
                        }
                    }
                    Err(e) => {
                        self.pending_logs.push(format!("教学复现：{e}，已关闭教学"));
                        self.mode = TeachingMode::Off;
                    }
                }
            }
        }
    }

    /// 教学 tick（引擎在黑帧/掉线重连门控之后、场景决策之前调）。
    ///
    /// 返回 `Some(action)` = 本拍由教学接管（场景/MatchBrain 不跑）；
    /// `None` = 交回正常决策。`pad` 只在 Record 时由引擎传入
    ///（`try_read_slot(0)`，其余模式传 `None`）。
    pub fn tick(&mut self, obs: &Observation, pad: Option<XInputState>) -> Option<BotAction> {
        if !self.enabled || self.mode == TeachingMode::Off {
            return None;
        }
        match self.mode {
            TeachingMode::Off => None,
            TeachingMode::Record => {
                self.record_tick(obs, pad);
                // 录制期间场景决策一律让路（用户在亲自演示）。
                Some(BotAction::Nothing)
            }
            TeachingMode::ReplaySequential | TeachingMode::ReplayRuleBook => self.replay_tick(obs),
        }
    }

    /// 录制一拍：轮询到的新按键记一步；脏轨迹每 2s 落盘。
    fn record_tick(&mut self, obs: &Observation, pad: Option<XInputState>) {
        let Some(state) = pad else {
            // 无手柄输入源（Linux / 手柄未接）：只复位上一拍状态，
            // 避免之后接上手柄把旧按住误记成新按下。
            self.prev_buttons = 0;
            self.prev_rt = false;
            return;
        };
        let new_buttons = state.buttons & WHITE_MASK & !self.prev_buttons;
        let rt_rising = state.right_trigger >= RT_THRESHOLD && !self.prev_rt;
        self.prev_buttons = state.buttons & WHITE_MASK;
        self.prev_rt = state.right_trigger >= RT_THRESHOLD;
        if !self.game_foreground {
            return;
        }
        let Some(button) = pick_new_button(new_buttons, rt_rising) else {
            return;
        };
        let now = Instant::now();
        let gap = self
            .last_press_at
            .map_or(RECORD_GAP_MIN_MS, |t| {
                now.duration_since(t).as_millis() as u64
            })
            .clamp(RECORD_GAP_MIN_MS, RECORD_GAP_MAX_MS);
        self.last_press_at = Some(now);
        let step = TraceStep {
            index: self.trace.steps.len(),
            signature: TraceSignature::capture(&obs.words, &obs.detects, self.min_score),
            button: button.to_string(),
            delay_ms: gap,
        };
        self.trace.steps.push(step);
        self.dirty = true;
        self.pending_logs.push(format!(
            "教学录制：{}（第 {} 步，{} 个词）",
            button,
            self.trace.steps.len(),
            self.trace
                .steps
                .last()
                .map_or(0, |s| s.signature.words.len())
        ));
        if self
            .last_flush_at
            .is_none_or(|t| t.elapsed() >= FLUSH_INTERVAL)
        {
            self.flush();
        }
    }

    /// 复现一拍：画面匹配则按键 + 等待；不匹配攒 miss，满额回 Off 交回场景。
    fn replay_tick(&mut self, obs: &Observation) -> Option<BotAction> {
        if self.trace.steps.is_empty() {
            self.pending_logs
                .push("教学复现：轨迹为空，已关闭教学".to_string());
            self.mode = TeachingMode::Off;
            return None;
        }
        if self.mode == TeachingMode::ReplaySequential && self.next_index >= self.trace.steps.len()
        {
            self.pending_logs.push("流程回放完毕".to_string());
            self.mode = TeachingMode::Off;
            return None;
        }
        let sig = TraceSignature::capture(&obs.words, &obs.detects, self.min_score);
        let (step, sim) = match self.mode {
            TeachingMode::ReplaySequential => {
                let step = &self.trace.steps[self.next_index];
                (step, sig.similarity(&step.signature))
            }
            TeachingMode::ReplayRuleBook => {
                let mut best: Option<(&TraceStep, f64)> = None;
                for step in &self.trace.steps {
                    let s = sig.similarity(&step.signature);
                    if best.is_none_or(|(_, bs)| s > bs) {
                        best = Some((step, s));
                    }
                }
                best.expect("轨迹非空时必有最高分步")
            }
            _ => unreachable!("replay_tick 只处理两种复现模式"),
        };
        if sim >= self.threshold {
            self.miss_streak = 0;
            if self.mode == TeachingMode::ReplaySequential {
                self.next_index += 1;
            }
            let Some(action) = button_to_action(&step.button) else {
                self.pending_logs
                    .push(format!("教学复现：未知按键 {}，已关闭教学", step.button));
                self.mode = TeachingMode::Off;
                return None;
            };
            let delay = step
                .delay_ms
                .clamp(REPLAY_DELAY_MIN_MS, REPLAY_DELAY_MAX_MS);
            return Some(BotAction::WaitAfter(Box::new(action), delay));
        }
        self.miss_streak += 1;
        if self.miss_streak >= self.max_misses {
            self.pending_logs.push(format!(
                "教学复现：画面连续 {} 次不匹配（阈值 {:.2}），已退出交回正常挂机",
                self.miss_streak, self.threshold
            ));
            self.mode = TeachingMode::Off;
            self.miss_streak = 0;
            return None;
        }
        // 未满额：只等一拍再比（画面可能在过场），不交回场景乱按。
        Some(BotAction::Wait(200))
    }

    /// 脏轨迹落盘（停机时调；目录未设时静默跳过）。
    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(dir) = self.data_dir.clone() else {
            return;
        };
        match self.trace.save(&dir) {
            Ok(()) => {
                self.dirty = false;
                self.last_flush_at = Some(Instant::now());
            }
            Err(e) => {
                self.pending_logs
                    .push(format!("教学录制：轨迹落盘失败：{e}"));
            }
        }
    }
}

/// 从新按下的白名单位里取一枚（固定优先级 A > B > X > Y > 方向键 >
/// Start > LB > RB；RT 上升沿最后——RT 是扳机不是按键，单独记）。
/// 返回规范名。
fn pick_new_button(new_buttons: u16, rt_rising: bool) -> Option<&'static str> {
    const ORDER: &[(u16, &str)] = &[
        (0x1000, "A"),
        (0x2000, "B"),
        (0x4000, "X"),
        (0x8000, "Y"),
        (0x0001, "DPadUp"),
        (0x0002, "DPadDown"),
        (0x0004, "DPadLeft"),
        (0x0008, "DPadRight"),
        (0x0010, "Start"),
        (0x0100, "LB"),
        (0x0200, "RB"),
    ];
    for (mask, name) in ORDER {
        if new_buttons & mask != 0 {
            return Some(name);
        }
    }
    if rt_rising {
        return Some("RT");
    }
    None
}

/// 规范名 → 按键动作（`BotAction::PressLb/PressRb/PressRt` 为教学新增；
/// 未知名返回 `None`，调用方关教学并告警）。
fn button_to_action(name: &str) -> Option<BotAction> {
    Some(match name {
        "A" => BotAction::Confirm,
        "B" => BotAction::Back,
        "X" => BotAction::PressX,
        "Y" => BotAction::PressY,
        "DPadUp" => BotAction::DpadUp,
        "DPadDown" => BotAction::DpadDown,
        "DPadLeft" => BotAction::DpadLeft,
        "DPadRight" => BotAction::DpadRight,
        "Start" => BotAction::Start,
        "LB" => BotAction::PressLb,
        "RB" => BotAction::PressRb,
        "RT" => BotAction::PressRt,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word as W;

    fn word(text: &str) -> W {
        W {
            text: text.to_string(),
            x: 0.0,
            y: 0.0,
            w: 0.1,
            h: 0.1,
            score: 1.0,
        }
    }

    fn detect(c: i32, s: f32) -> Detect {
        Detect {
            c,
            s,
            x: 0.0,
            y: 0.0,
            w: 0.1,
            h: 0.1,
        }
    }

    fn obs(words: Vec<W>, detects: Vec<Detect>) -> Observation {
        Observation {
            words,
            detects,
            ..Default::default()
        }
    }

    fn learning(mode: &str) -> LearningConfig {
        LearningConfig {
            teaching_enabled: true,
            teaching_mode: mode.to_string(),
            teaching_trace_name: "demo".to_string(),
            teaching_similarity: 0.72,
            teaching_max_misses: 3,
            ..Default::default()
        }
    }

    #[test]
    fn signature_capture_dedups_sorts_and_caps() {
        let sig = TraceSignature::capture(
            &[
                word("我的联赛"),
                word("我的联赛"),
                word("，"),
                word("a"),
                word("对阵AI"),
            ],
            &[
                detect(0, 0.9),
                detect(0, 0.9),
                detect(3, 0.4),
                detect(10, 0.9),
                detect(11, 0.9),
            ],
            0.45,
        );
        // "，" 归一化后为空（<2 字）丢弃；"a" 1 字丢弃；类别 11 越界丢弃；
        // 0.4 分的类别 3 低于阈值丢弃；类别 10（skip_prompt）正常保留。
        assert_eq!(sig.words, vec!["对阵AI", "我的联赛"]);
        assert_eq!(sig.yolo_counts[0], 2);
        assert_eq!(sig.yolo_counts[3], 0);
        assert_eq!(sig.yolo_counts[10], 1);
    }

    #[test]
    fn similarity_weights_words_over_yolo() {
        let a = TraceSignature {
            words: vec!["甲".to_string(), "乙".to_string()],
            yolo_counts: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        let same = a.clone();
        assert!((a.similarity(&same) - 1.0).abs() < 1e-9);
        let b = TraceSignature {
            words: vec!["甲".to_string(), "丙".to_string()],
            yolo_counts: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        // Jaccard 1/3，YOLO 全等：0.8/3 + 0.2 = 0.4667。
        assert!((a.similarity(&b) - (0.8 / 3.0 + 0.2)).abs() < 1e-9);
        let empty = TraceSignature {
            words: vec![],
            yolo_counts: [0; YOLO_CLASS_COUNT],
        };
        assert!((empty.similarity(&empty) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn loads_legacy_9_class_trace_signature() {
        let json = r#"{"words":["我的联赛"],"yolo_counts":[1,2,0,0,0,0,0,0,3]}"#;
        let sig: TraceSignature = serde_json::from_str(json).expect("legacy 9-class should load");
        assert_eq!(sig.yolo_counts, [1, 2, 0, 0, 0, 0, 0, 0, 3, 0, 0]);
    }

    #[test]
    fn unchanged_config_does_not_rearm_teaching_after_it_turns_off() {
        let mut controller = TeachingController::new(0.45);
        let config = learning("Record");
        controller.apply_config(&config);
        assert_eq!(controller.mode, TeachingMode::Record);
        controller.mode = TeachingMode::Off;
        controller.apply_config(&config);
        assert_eq!(controller.mode, TeachingMode::Off);
        let mut disabled = config.clone();
        disabled.teaching_enabled = false;
        controller.apply_config(&disabled);
        controller.apply_config(&config);
        assert_eq!(controller.mode, TeachingMode::Record);
    }

    #[test]
    fn safe_trace_name_rejects_traversal() {
        assert!(safe_trace_name("demo-1_x"));
        assert!(!safe_trace_name("../evil"));
        assert!(!safe_trace_name("a/b"));
        assert!(!safe_trace_name(""));
        assert!(!safe_trace_name("a b"));
    }

    #[test]
    fn trace_save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "v2-teaching-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let trace = ActionTrace {
            name: "demo".to_string(),
            steps: vec![TraceStep {
                index: 0,
                signature: TraceSignature {
                    words: vec!["我的联赛".to_string()],
                    yolo_counts: [0; YOLO_CLASS_COUNT],
                },
                button: "A".to_string(),
                delay_ms: 500,
            }],
        };
        trace.save(&dir).expect("存盘应成功");
        assert_eq!(ActionTrace::list_names(&dir), vec!["demo".to_string()]);
        let back = ActionTrace::load(&dir, "demo").expect("读盘应成功");
        assert_eq!(back, trace);
        assert!(ActionTrace::load(&dir, "../x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_appends_step_on_new_press_and_ignores_back() {
        let mut c = TeachingController::new(0.45);
        c.set_data_dir(&std::env::temp_dir());
        c.apply_config(&learning("Record"));
        assert_eq!(c.mode(), TeachingMode::Record);
        let o = obs(vec![word("我的联赛")], vec![]);
        // Back（0x0020）不在白名单 → 不记步，但 tick 仍接管（Nothing）。
        let pad_back = XInputState {
            buttons: 0x0020,
            ..Default::default()
        };
        assert_eq!(c.tick(&o, Some(pad_back)), Some(BotAction::Nothing));
        assert_eq!(c.trace.steps.len(), 0);
        // A 新按下 → 记一步。
        let pad_a = XInputState {
            buttons: 0x1000,
            ..Default::default()
        };
        assert_eq!(c.tick(&o, Some(pad_a)), Some(BotAction::Nothing));
        assert_eq!(c.trace.steps.len(), 1);
        assert_eq!(c.trace.steps[0].button, "A");
        // A 按住不放 → 不重复记。
        assert_eq!(c.tick(&o, Some(pad_a)), Some(BotAction::Nothing));
        assert_eq!(c.trace.steps.len(), 1);
        // 松开再按 B → 记第二步。
        let pad_none = XInputState::default();
        let _ = c.tick(&o, Some(pad_none));
        let pad_b = XInputState {
            buttons: 0x2000,
            ..Default::default()
        };
        let _ = c.tick(&o, Some(pad_b));
        assert_eq!(c.trace.steps.len(), 2);
        assert_eq!(c.trace.steps[1].button, "B");
    }

    #[test]
    fn replay_sequential_hits_then_finishes() {
        let dir = std::env::temp_dir().join(format!(
            "v2-teaching-replay-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sig = TraceSignature {
            words: vec!["我的联赛".to_string()],
            yolo_counts: [0; YOLO_CLASS_COUNT],
        };
        ActionTrace {
            name: "demo".to_string(),
            steps: vec![TraceStep {
                index: 0,
                signature: sig.clone(),
                button: "A".to_string(),
                delay_ms: 500,
            }],
        }
        .save(&dir)
        .expect("存盘应成功");
        let mut c = TeachingController::new(0.45);
        c.set_data_dir(&dir);
        c.apply_config(&learning("ReplaySequential"));
        assert_eq!(c.mode(), TeachingMode::ReplaySequential);
        let o = obs(vec![word("我的联赛")], vec![]);
        // 命中 → WaitAfter(Confirm, 500)。
        assert_eq!(
            c.tick(&o, None),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 500))
        );
        // 下一步已跑完 → Off + 交回（None）。
        assert_eq!(c.tick(&o, None), None);
        assert_eq!(c.mode(), TeachingMode::Off);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_misses_three_times_then_hands_back() {
        let dir = std::env::temp_dir().join(format!(
            "v2-teaching-miss-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        ActionTrace {
            name: "demo".to_string(),
            steps: vec![TraceStep {
                index: 0,
                signature: TraceSignature {
                    words: vec!["我的联赛".to_string()],
                    yolo_counts: [0; YOLO_CLASS_COUNT],
                },
                button: "A".to_string(),
                delay_ms: 500,
            }],
        }
        .save(&dir)
        .expect("存盘应成功");
        let mut c = TeachingController::new(0.45);
        c.set_data_dir(&dir);
        c.apply_config(&learning("ReplayRuleBook"));
        let o = obs(vec![word("完全不同的画面词组")], vec![]);
        // 前两次不匹配 → 只等一拍（Wait 200），不交回。
        assert_eq!(c.tick(&o, None), Some(BotAction::Wait(200)));
        assert_eq!(c.tick(&o, None), Some(BotAction::Wait(200)));
        // 第三次达上限 → Off + 交回。
        assert_eq!(c.tick(&o, None), None);
        assert_eq!(c.mode(), TeachingMode::Off);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_without_data_dir_turns_off() {
        let mut c = TeachingController::new(0.45);
        c.apply_config(&learning("ReplaySequential"));
        assert_eq!(c.mode(), TeachingMode::Off);
        assert!(c.tick(&obs(vec![], vec![]), None).is_none());
    }
}
