//! config.json：与 C# `AppConfig`（`src/EfootballBot/Core/Config/AppConfig.cs`）1:1。
//!
//! 对齐要点（都按 C# `System.Text.Json` 的默认行为）：
//! - JSON 键名全部 PascalCase，与 C# 属性名逐字节一致；
//! - 枚举按**数字**序列化（C# 未用 `JsonStringEnumConverter`），未知数值用
//!   `Unknown(i32)` 原样保留、往返不丢；
//! - 缺失字段取 C# 属性初始化器的默认值（`#[serde(default)]` + 手写 `Default`）；
//! - 未知字段（含嵌套段里的）用 `#[serde(flatten)] extra` 保留，往返不丢失
//!   ——这是对 C# 的刻意改进：C# 反序列化会静默丢弃未知字段；
//! - 写盘格式：2 空格缩进、中文等非 ASCII 直接写出（对应
//!   `UnsafeRelaxedJsonEscaping`），`serde_json::to_string_pretty` 与之相同。
//!   唯一已知格式差异：`f64` 整数值 C# 写 `6`、serde_json 写 `6.0`，语义相同。
//!
//! 迁移逻辑完整复刻 `AppConfig.TryLoadFrom` + `Migrate` + 各段的
//! `Migrate*Defaults`（见 [`AppConfig::from_json`]）。

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::null_as_default;

/// 当前配置结构版本，对应 `AppConfig.CurrentSchemaVersion = 3`。
pub const CURRENT_SCHEMA_VERSION: i32 = 3;

/// 配置损坏：JSON 解析失败。按 C# 行为，坏文件已被改名为 `<path>.bad` 留档，
/// 调用方应按 C# `LoadFrom` 那样回退到一份干净默认配置（而不是 `LoadFailed`）。
#[derive(Debug)]
pub struct CorruptConfig {
    /// 坏文件原路径。
    pub path: PathBuf,
    /// serde_json 给出的解析错误。
    pub reason: String,
}

impl fmt::Display for CorruptConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "config.json 损坏({}): {}",
            self.path.display(),
            self.reason
        )
    }
}

impl Error for CorruptConfig {}

/// `update_on_disk` 的错误：区分“文件损坏”与“写盘 IO 失败”。
/// 旧签名把磁盘满/权限失败/锁超时也包成 `CorruptConfig`，调用方看到“配置损坏”
/// 无法区分；现在 IO 侧走 `Io` 变体，保留源错误。
#[derive(Debug)]
pub enum ConfigError {
    /// JSON 解析失败（文件已被改名 `.bad` 留档）。
    Corrupt(CorruptConfig),
    /// 写盘失败（磁盘满、权限、跨进程锁超时等），文件本身未损坏。
    Io(io::Error),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "配置写盘失败: {e}"),
        }
    }
}

impl Error for ConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Corrupt(e) => Some(e),
            Self::Io(e) => Some(e),
        }
    }
}

impl From<CorruptConfig> for ConfigError {
    fn from(e: CorruptConfig) -> Self {
        Self::Corrupt(e)
    }
}

impl From<io::Error> for ConfigError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 定义一个按 i32 序列化的枚举（与 C# 枚举的默认 JSON 形状一致）。
///
/// 未知数值不报错，而是进 `Unknown(i32)`，序列化时原样写回，
/// 与 C# `Enum.ToObject` 允许未定义数值的做法一致。
macro_rules! int_enum {
    ($(#[$meta:meta])* $name:ident, $default:ident, $( $variant:ident = $value:expr ),+ $(,)?) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $variant, )+
            /// 配置里出现的、C# 枚举未定义的数值，往返时原样保留。
            Unknown(i32),
        }

        impl $name {
            /// 序列化用的数值。
            #[must_use]
            pub fn as_i32(self) -> i32 {
                match self {
                    $( Self::$variant => $value, )+
                    Self::Unknown(v) => v,
                }
            }

            /// 从数值还原；未定义数值进 `Unknown`。
            #[must_use]
            pub fn from_i32(v: i32) -> Self {
                match v {
                    $( $value => Self::$variant, )+
                    _ => Self::Unknown(v),
                }
            }

        }

        impl Default for $name {
            fn default() -> Self {
                Self::$default
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_i32(self.as_i32())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Ok(Self::from_i32(i32::deserialize(deserializer)?))
            }
        }
    };
}

int_enum!(
    /// 画面捕获后端模式，对应 C# `CaptureMode`：`Dxgi = 0`，`Wgc = 1`。
    CaptureMode,
    Wgc,
    Dxgi = 0,
    Wgc = 1,
);

int_enum!(
    /// OCR 识别引擎，对应 C# `OcrEngineKind`：
    /// `RapidV6 = 0`，`Windows = 1`（已删除，仅编号兼容），
    /// `SimdPaddle = 2`，`UnlimitedOcr = 3`，`Sidecar = 4`。V2 自有 `RustOcr = 5`。
    OcrEngineKind,
    RustOcr,
    RapidV6 = 0,
    Windows = 1,
    SimdPaddle = 2,
    UnlimitedOcr = 3,
    Sidecar = 4,
    RustOcr = 5,
);

int_enum!(
    /// PP-OCRv6 模型档位，对应 C# `OcrModelTier`：
    /// `Tiny = 0`（更快），`Small = 1`（默认，精度优先）。
    OcrModelTier,
    Small,
    Tiny = 0,
    Small = 1,
);

int_enum!(
    /// 虚拟手柄后端，对应 C# `PadBackendKind`：`Vigem = 0`，`XInputProxy = 1`。
    PadBackendKind,
    XInputProxy,
    Vigem = 0,
    XInputProxy = 1,
);

impl PadBackendKind {
    /// 编译期急停位：C# `PadBackendInfo.ProxyBackendEnabled`，v6.5 起恒为 true。
    pub const PROXY_BACKEND_ENABLED: bool = true;

    /// 对应 `PadBackendInfo.Normalize`：未知值一律归 `Vigem`；
    /// 急停位关闭时代理也归 `Vigem`。
    #[must_use]
    pub fn normalize(kind: Self) -> Self {
        if kind == Self::XInputProxy && !Self::PROXY_BACKEND_ENABLED {
            return Self::Vigem;
        }
        match kind {
            Self::Vigem | Self::XInputProxy => kind,
            Self::Unknown(_) => Self::Vigem,
        }
    }
}

int_enum!(
    /// 页面动效偏好，对应 C# `MotionPreference`：
    /// `FollowSystem = 0`，`ForceOn = 1`，`ForceOff = 2`。
    MotionPreference,
    FollowSystem,
    FollowSystem = 0,
    ForceOn = 1,
    ForceOff = 2,
);

// ---------------------------------------------------------------------------
// 各配置段：字段、JSON 形状、默认值全部与 C# 一一对齐。
// `extra` 收集未知字段，往返不丢（见模块文档）。
// ---------------------------------------------------------------------------

/// 国际服菜单输入节奏。旧配置缺少字段时保持原有节奏。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuInputPace {
    #[default]
    Smooth,
    Stable,
}

/// 按键/识别时序，对应 C# `TimingConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TimingConfig {
    pub menu_input_pace: MenuInputPace,
    /// 单键保持时长。
    pub tap_hold_ms: i32,
    /// 按键间隔。
    pub tap_gap_ms: i32,
    pub dpad_hold_ms: i32,
    /// 屏幕识别间隔。
    pub ocr_interval_ms: i32,
    /// 随机人为抖动。
    pub human_jitter_ms: i32,
    /// 非必须立即的连点（比赛中挂机按 A、赛后弹窗确认）闭区间随机等待下限。
    pub idle_tap_min_ms: i32,
    /// 同上，上限。
    pub idle_tap_max_ms: i32,
    /// 拟人节奏：按键时长/间隔改用对数正态分布随机化，并按小概率插入「犹豫」停顿。
    pub human_pacing_enabled: bool,
    /// 兼容模式：老电脑/集显/低帧率挂机时开启，页面转换核验等待更久。
    /// 核验成功即提前退出，快机开不开都不影响速度，默认关。
    pub compat_mode: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            menu_input_pace: MenuInputPace::default(),
            tap_hold_ms: 130,
            tap_gap_ms: 220,
            dpad_hold_ms: 140,
            ocr_interval_ms: 900,
            human_jitter_ms: 90,
            idle_tap_min_ms: 1000,
            idle_tap_max_ms: 4000,
            human_pacing_enabled: true,
            compat_mode: false,
            extra: Map::new(),
        }
    }
}

impl TimingConfig {
    /// 难度确认后核验下一页的墙钟窗口。核验成功即提前退出，
    /// 快机不受窗口长度影响；兼容模式给慢机更长的页面转换时间。
    #[must_use]
    pub fn verify_timeout(&self) -> Duration {
        if self.compat_mode {
            Duration::from_secs(25)
        } else {
            Duration::from_secs(12)
        }
    }

    /// 对应 `TimingConfig.TryParseSeconds`：解析秒数文本（支持小数）为毫秒并校验。
    /// 规则：0.2s ≤ min ≤ max ≤ 30s。先转毫秒整数再比较，规避二进制浮点边界误差；
    /// 舍入用 C# `Math.Round` 默认的 round-half-to-even（Rust `f64::round` 是
    /// half-away-from-zero，故这里手写）。
    pub fn try_parse_seconds(min_text: &str, max_text: &str) -> Result<(i32, i32), &'static str> {
        // C# double.TryParse 默认接受首尾空白；Rust f64::parse 不接受，先 trim。
        let min_sec: f64 = min_text.trim().parse().map_err(|_| "请输入有效数字")?;
        let max_sec: f64 = max_text.trim().parse().map_err(|_| "请输入有效数字")?;
        // C# `(int)double` 是向零截断，且 NaN/越界时得 i32::MIN（x86 CVTTSD2SI 语义）。
        let min_raw = cs_double_to_int(round_half_even(min_sec * 1000.0));
        let max_raw = cs_double_to_int(round_half_even(max_sec * 1000.0));
        if min_raw < 200 {
            return Err("最小不能小于 0.2 秒");
        }
        if max_raw > 30000 {
            return Err("最大不能大于 30 秒");
        }
        if min_raw > max_raw {
            return Err("最小不能大于最大");
        }
        Ok((min_raw, max_raw))
    }

    /// 一次性迁移：旧版出厂默认 1~10s 收紧为 1~4s。
    /// 任何非旧默认对的值（用户手改过 json）保持不动。只在老 schema 升级时调用。
    pub fn migrate_idle_tap_defaults(&mut self) {
        if self.idle_tap_min_ms == 1000 && self.idle_tap_max_ms == 10000 {
            self.idle_tap_min_ms = 1000;
            self.idle_tap_max_ms = 4000;
        }
    }
}

/// C# `Math.Round(double)` 默认的 round-half-to-even。
fn round_half_even(x: f64) -> f64 {
    let f = x.floor();
    let d = x - f;
    if d < 0.5 {
        f
    } else if d > 0.5 {
        f + 1.0
    } else if f % 2.0 == 0.0 {
        f
    } else {
        f + 1.0
    }
}

/// C# `(int)double` 的 unchecked 转换语义：向零截断；NaN 或超出 i32 范围得 `i32::MIN`。
fn cs_double_to_int(v: f64) -> i32 {
    if v.is_nan() || v < i32::MIN as f64 || v > i32::MAX as f64 {
        i32::MIN
    } else {
        v as i32
    }
}

/// ONNX Runtime 推理执行提供者配置，对应 C# `InferenceConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct InferenceConfig {
    /// 优先执行提供者：Auto（CUDA→DirectML→CPU 依次探测）/ CUDA / DML / CPU。
    pub preferred_provider: String,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        Self {
            preferred_provider: "Auto".to_string(),
            extra: Map::new(),
        }
    }
}

/// Unlimited-OCR（百度 2026 文档解析 VLM）客户端配置，对应 C# `UnlimitedOcrConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UnlimitedOcrConfig {
    /// OpenAI 兼容 chat/completions 地址（vLLM/SGLang 官方默认端口 10000）。
    pub endpoint: String,
    /// 服务端模型名（--served-model-name）。
    pub model: String,
    /// 解析提示词（官方 gundam 单图模式为 document parsing.）。
    pub prompt: String,
    /// 单帧请求超时（秒）。
    pub timeout_seconds: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for UnlimitedOcrConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:10000/v1/chat/completions".to_string(),
            model: "Unlimited-OCR".to_string(),
            prompt: "document parsing.".to_string(),
            timeout_seconds: 120,
            extra: Map::new(),
        }
    }
}

/// YOLO 目标检测配置，对应 C# `YoloConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct YoloConfig {
    /// 模型就位（models/yolo/yolo26n.onnx）时是否启用目标检测。
    pub enabled: bool,
    /// 检测置信度阈值。
    pub score_threshold: f64,
    /// NMS IoU 阈值（仅非端到端导出格式使用）。
    pub nms_iou: f64,
    /// 共享层界面判定的最低置信度（MatchBrain.MinScore）。
    pub classify_score: f64,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for YoloConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            score_threshold: 0.25,
            nms_iou: 0.45,
            classify_score: 0.45,
            extra: Map::new(),
        }
    }
}

/// OCR 性能档（P0-9），对应 C# `OcrPerfConfig`。默认值 = 全关 = 历史行为。
/// `prefer_int8` 是 v2-only 字段（C# 没有对应配置项；C# 的
/// `RapidV6OcrBackend(preferInt8 = true)` 默认就是 true）：优先加载
/// `models/v6/int8/` 下的 int8 量化模型（CPU 约 2–4x），缺失自动回退 fp32。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct OcrPerfConfig {
    /// 检测阶段长边上限（像素）：0 = 按模型档位自动选择。
    pub det_limit_side_length: i32,
    /// 难读文本行级重读（碎词行裁切放大重识别）：更准但更慢，默认关。
    pub line_reread: bool,
    /// 优先加载 int8 量化 OCR 模型（默认 true，与 C# 默认一致）。
    pub prefer_int8: bool,
    /// 桌面流畅优先（低占用模式）：限制 CPU 推理线程并关闭 ONNX 忙等自旋。
    pub desktop_smooth_mode: bool,
    /// 启动时静默同步远端词典补丁（默认关）。
    pub auto_sync_lexicon: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for OcrPerfConfig {
    fn default() -> Self {
        Self {
            det_limit_side_length: 0,
            line_reread: false,
            prefer_int8: true,
            desktop_smooth_mode: false,
            auto_sync_lexicon: false,
            extra: Map::new(),
        }
    }
}

impl OcrPerfConfig {
    /// 是否有任何非默认项（UI 回显用；不落盘）。
    /// 对应 C# `[JsonIgnore] AnyEnabled`（C# 侧无 `PreferInt8` 字段，
    /// 这里把它关掉也算一项非默认，便于设置页标出“已修改”）。
    #[must_use]
    pub fn any_enabled(&self) -> bool {
        self.det_limit_side_length > 0
            || self.line_reread
            || !self.prefer_int8
            || self.desktop_smooth_mode
            || self.auto_sync_lexicon
    }
}

/// 训练数据采集配置，对应 C# `FrameDumpConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FrameDumpConfig {
    /// 是否开启自动存帧。
    pub enabled: bool,
    /// 存帧间隔毫秒（≥2000）。
    pub interval_ms: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for FrameDumpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_ms: 10000,
            extra: Map::new(),
        }
    }
}

/// 可疑帧自动收集 / 自学习配置，对应 C# `LearningConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LearningConfig {
    /// 是否自动收集可疑帧。默认关。
    pub collect_suspicious: bool,
    /// Keep a short, opt-in history for failure diagnostics.
    pub diagnostic_replay: bool,
    /// 同一类问题的转储节流秒数，防同一帧刷屏。
    pub throttle_seconds: i32,
    /// 单日样本目录的帧数上限（0 或负数=不限）。默认 4000。
    pub max_frames_per_day: i32,
    /// 自学习总开关。默认关。
    pub teaching_enabled: bool,
    /// Off / Record / ReplaySequential / ReplayRuleBook。
    pub teaching_mode: String,
    /// 轨迹名（data\traces\{name}.json），只允许字母数字下划线连字符。
    pub teaching_trace_name: String,
    /// 状态签名相似度阈值 0~1，默认 0.72。
    pub teaching_similarity: f64,
    /// 复现时连续多少帧画面不匹配就自动退出并交回正常挂机。
    pub teaching_max_misses: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for LearningConfig {
    fn default() -> Self {
        Self {
            collect_suspicious: false,
            diagnostic_replay: false,
            throttle_seconds: 60,
            max_frames_per_day: 4000,
            teaching_enabled: false,
            teaching_mode: "Off".to_string(),
            teaching_trace_name: "demo".to_string(),
            teaching_similarity: 0.72,
            teaching_max_misses: 3,
            extra: Map::new(),
        }
    }
}

/// 全局热键配置，对应 C# `HotkeyConfig`。
/// 主热键语义：第一次按=暂停，暂停中再按=彻底停止；恢复热键：从暂停恢复。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HotkeyConfig {
    /// 虚拟键码（VK），默认 T（0x54）。
    pub virtual_key: i32,
    /// 主热键是否为鼠标键（true 时 VirtualKey 为鼠标键码：1=左 2=右 4=中 5=X1 6=X2）。
    pub is_mouse: bool,
    /// 修饰键位：位掩码，Alt=1 Ctrl=2 Shift=4 Win=8。默认 Ctrl。
    pub modifiers: i32,
    /// 是否启用全局热键。
    pub enabled: bool,
    /// 恢复热键虚拟键码，默认 0（不启用隐藏恢复热键）。
    pub resume_virtual_key: i32,
    /// 恢复热键是否为鼠标键。
    pub resume_is_mouse: bool,
    /// 恢复热键修饰键，默认 Ctrl+Shift。
    pub resume_modifiers: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            virtual_key: 0x54,
            is_mouse: false,
            modifiers: 2,
            enabled: true,
            resume_virtual_key: 0,
            resume_is_mouse: false,
            resume_modifiers: 2 | 4,
            extra: Map::new(),
        }
    }
}

impl HotkeyConfig {
    /// 把一组键规格格式化为可读字符串，如「Ctrl+Shift+Q」「鼠标左键」。
    /// 对应 C# `HotkeyConfig.SpecDisplay`（修饰键顺序 Win/Ctrl/Shift/Alt）。
    #[must_use]
    pub fn spec_display(code: i32, modifiers: i32, is_mouse: bool) -> String {
        let mut out = String::new();
        if modifiers & 8 != 0 {
            out.push_str("Win+");
        }
        if modifiers & 2 != 0 {
            out.push_str("Ctrl+");
        }
        if modifiers & 4 != 0 {
            out.push_str("Shift+");
        }
        if modifiers & 1 != 0 {
            out.push_str("Alt+");
        }
        if is_mouse {
            let name = match code {
                1 => "鼠标左键".to_string(),
                2 => "鼠标右键".to_string(),
                4 => "鼠标中键".to_string(),
                5 => "鼠标侧键1".to_string(),
                6 => "鼠标侧键2".to_string(),
                other => format!("鼠标键{other}"),
            };
            out.push_str(&name);
        } else {
            out.push_str(&Self::key_name(code));
        }
        out
    }

    /// 主热键（暂停/停止）显示。
    #[must_use]
    pub fn display_string(&self) -> String {
        Self::spec_display(self.virtual_key, self.modifiers, self.is_mouse)
    }

    /// 恢复热键显示。
    #[must_use]
    pub fn resume_display_string(&self) -> String {
        Self::spec_display(
            self.resume_virtual_key,
            self.resume_modifiers,
            self.resume_is_mouse,
        )
    }

    fn key_name(vk: i32) -> String {
        match vk {
            0x41..=0x5A | 0x30..=0x39 => (vk as u8 as char).to_string(),
            0x70..=0x87 => format!("F{}", vk - 0x6F),
            0x0D => "Enter".to_string(),
            0x1B => "Esc".to_string(),
            0x09 => "Tab".to_string(),
            0x20 => "空格".to_string(),
            0x21 => "PageUp".to_string(),
            0x22 => "PageDown".to_string(),
            0x23 => "End".to_string(),
            0x24 => "Home".to_string(),
            0x2D => "Insert".to_string(),
            0x2E => "Delete".to_string(),
            other => format!("0x{other:02X}"),
        }
    }
}

/// 自动更新配置（主源清单 + GitHub Releases 兜底），对应 C# `UpdateConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UpdateConfig {
    /// GitHub 仓库 owner/repo 格式（如 "myname/efootball-bot"）。
    pub repository: String,
    /// 主更新源基址（对象存储 / CDN 直链根）。留空 = 用程序内置地址。
    pub primary_base_url: String,
    /// 启动时自动检查更新。
    pub check_on_startup: bool,
    /// 使用 pre-release tag。
    pub include_prerelease: bool,
    /// 发现新版本后自动下载并安装（无需手动点立即更新）。
    pub auto_download_install: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            repository: String::new(),
            primary_base_url: String::new(),
            check_on_startup: true,
            include_prerelease: false,
            auto_download_install: false,
            extra: Map::new(),
        }
    }
}

/// 虚拟手柄后端配置，对应 C# `PadConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PadConfig {
    /// 虚拟手柄后端。默认 XInputProxy（进程内代理）。
    pub backend: PadBackendKind,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for PadConfig {
    fn default() -> Self {
        Self {
            backend: PadBackendKind::XInputProxy,
            extra: Map::new(),
        }
    }
}

impl PadConfig {
    /// 对应 `PadConfig.MigrateDefaults`：未知后端值归一化（加载时无条件执行）。
    pub fn migrate_defaults(&mut self) {
        self.backend = PadBackendKind::normalize(self.backend);
    }
}

/// 真实手柄接管配置，对应 C# `PadTakeoverConfig`。
/// JSON 键名保留 "HidHide" 以兼容旧配置——其中的 DisabledPadDevs 恢复清单不能丢。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PadTakeoverConfig {
    /// 挂机期间自动禁用真实手柄以释放 XInput 玩家 1（全权接管模型）。
    pub hide_physical_gamepad: bool,
    /// 被禁用的真实手柄节点恢复清单（先记录后禁用，崩溃也能按清单恢复）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub disabled_pad_devs: Vec<String>,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for PadTakeoverConfig {
    fn default() -> Self {
        Self {
            hide_physical_gamepad: true,
            disabled_pad_devs: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl PadTakeoverConfig {
    /// 老默认迁移：3.2.x 曾把 HidePhysicalGamepad 压回 false；
    /// v3.3.0 起全权接管模型，一律翻回 true。只在老 schema 升级时调用。
    pub fn migrate_defaults(&mut self) {
        self.hide_physical_gamepad = true;
    }
}

/// 赛后活动任务页配置，对应 C# `PostMatchActivityConfig`（仅国际服）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PostMatchActivityConfig {
    /// 自动完成（推进）周任务。默认关闭（关闭时只执行退出）。
    pub auto_advance_weekly_tasks: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for PostMatchActivityConfig {
    fn default() -> Self {
        Self {
            auto_advance_weekly_tasks: false,
            extra: Map::new(),
        }
    }
}

/// 我的联赛道具自动购买配置，对应 C# `MyLeagueConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MyLeagueConfig {
    /// 购买经验值加成。
    pub buy_exp_boost: bool,
    /// 经验值加成档位：2x / 3x / 4x。
    pub exp_boost_level: String,
    /// 购买教练强化。
    pub buy_coach_boost: bool,
    /// 购买状态加成。
    pub buy_condition_boost: bool,
    /// 状态加成档位：普通+ / 好+ / 杰出。
    pub condition_level: String,
    /// 比赛难度：新手 / 业余 / 标准 / 职业 / 顶尖球员 / 超级球星 / 传奇。
    pub difficulty: String,
    /// 空字符串沿用游戏选择，其他值为七档难度名称。
    pub key_match_difficulty: String,
    /// 满级自动换人。
    pub auto_swap_max_level: bool,
    /// 自动换人间隔场次（每 N 场比赛结束后触发一次巡检，1~50）。
    pub auto_swap_every_matches: i32,
    /// 完成场次后自动停止（本次挂机累计，含关键比赛）。0 = 无限跑。
    pub stop_after_matches: i32,
    /// 完成关键比赛场次后自动停止（本次挂机累计）。0 = 无限跑。
    pub stop_after_key_matches: i32,
    /// 只打关键比赛：开赛后确认这一场不是关键比赛就杀进程重启游戏。
    pub only_key_matches: bool,
    /// 判定为普通比赛后，等比赛时钟走满该秒数再重启游戏。
    pub skip_normal_match_delay_seconds: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for MyLeagueConfig {
    fn default() -> Self {
        Self {
            buy_exp_boost: false,
            exp_boost_level: "2x".to_string(),
            buy_coach_boost: false,
            buy_condition_boost: false,
            condition_level: "普通+".to_string(),
            difficulty: "新手".to_string(),
            key_match_difficulty: String::new(),
            auto_swap_max_level: false,
            auto_swap_every_matches: 5,
            stop_after_matches: 0,
            stop_after_key_matches: 0,
            only_key_matches: false,
            skip_normal_match_delay_seconds: 60,
            extra: Map::new(),
        }
    }
}

/// 游戏路径记忆（赛前快捷设置），对应 C# `GamePathsConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct GamePathsConfig {
    /// Settings.exe 上次定位到的完整路径。
    pub intl_settings_tool: String,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for GamePathsConfig {
    fn default() -> Self {
        Self {
            intl_settings_tool: String::new(),
            extra: Map::new(),
        }
    }
}

/// 国际服 AI 天梯联赛挂机配置，对应 C# `AiLadderConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AiLadderConfig {
    /// 达到该组别后自动停止（1~10；0 = 不启用）。
    pub stop_at_division: i32,
    /// 完成场次后自动停止（本次挂机累计）。0 = 无限跑。
    pub stop_after_matches: i32,
    /// 达到实力评分后自动停止。0 = 不启用/无限。
    pub stop_at_rating: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AiLadderConfig {
    fn default() -> Self {
        Self {
            stop_at_division: 0,
            stop_after_matches: 0,
            stop_at_rating: 0,
            extra: Map::new(),
        }
    }
}

/// 种马球员培训（购买）配置，对应 C# `StudTrainingConfig`（国际服）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct StudTrainingConfig {
    /// 本次买入门将种马数量（0 = 不买）。
    pub buy_goalkeeper_count: i32,
    /// 本次买入非门将种马数量（0 = 不买；默认 1）。
    pub buy_outfield_count: i32,
    /// 是否也培训门将种马。默认否。
    pub train_goalkeepers: bool,
    /// 技能卡消耗个数（0/1/5/10/自定义）；配合 SkillCardAll 表示「全部」。
    pub skill_card_count: i32,
    /// 技能卡消耗选择「全部」。
    pub skill_card_all: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for StudTrainingConfig {
    fn default() -> Self {
        Self {
            buy_goalkeeper_count: 0,
            buy_outfield_count: 1,
            train_goalkeepers: false,
            skill_card_count: 0,
            skill_card_all: false,
            extra: Map::new(),
        }
    }
}

/// 周活动挂机配置，对应 C# `WeeklyConfig`（国际服）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WeeklyConfig {
    /// 赛事等级（7 档与游戏内「活动设置」下拉一致）。默认传奇。
    pub event_level: String,
    /// 完成场次后自动停止（本次挂机累计）。0 = 无限跑。
    pub stop_after_matches: i32,
    /// 全部活动刷完后的接力模块：空 = 停止挂机；intl = 我的联赛；intlladder = AI天梯联赛。
    pub after_complete_module: String,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for WeeklyConfig {
    fn default() -> Self {
        Self {
            event_level: "传奇".to_string(),
            stop_after_matches: 0,
            after_complete_module: String::new(),
            extra: Map::new(),
        }
    }
}

/// 后台停靠配置，对应 C# `BackgroundParkingConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BackgroundParkingConfig {
    /// 是否启用后台停靠（挂机开始时停靠，停止时还原原位置）。
    pub enabled: bool,
    /// 看门狗校验间隔毫秒：游戏自行挪回窗口时重新移出屏幕。
    pub watchdog_interval_ms: i32,
    /// 实验性零位移透明穿透停靠（WS_EX_LAYERED | WS_EX_TRANSPARENT + HWND_BOTTOM，仅 WGC 生效）。
    pub transparent_click_through: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for BackgroundParkingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            watchdog_interval_ms: 2500,
            transparent_click_through: false,
            extra: Map::new(),
        }
    }
}

/// 虚拟显示器后台（测试版）配置，对应 C# `VirtualDisplayParkConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct VirtualDisplayParkConfig {
    /// 启用虚拟显示器停靠（替代「移出屏幕」式后台停靠）。
    pub enabled: bool,
    /// 虚拟显示器分辨率宽。
    pub desktop_width: i32,
    /// 虚拟显示器分辨率高。
    pub desktop_height: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for VirtualDisplayParkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            desktop_width: 1920,
            desktop_height: 1080,
            extra: Map::new(),
        }
    }
}

/// 作息调度配置，对应 C# `ScheduleConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ScheduleConfig {
    /// 是否启用作息调度（关闭 = 引擎持续运行）。
    pub enabled: bool,
    /// 每日活跃时段开始（HH:mm，本地时间）。支持跨午夜。
    pub start_time: String,
    /// 每日活跃时段结束（HH:mm）。
    pub end_time: String,
    /// 每日累计挂机时长上限（小时，0 = 不限制）。
    pub daily_cap_hours: f64,
    /// 启停时间每日随机漂移幅度（分钟）。
    pub drift_minutes: i32,
    /// 随机整日休息概率（0~100，0 = 关闭）。
    pub rest_day_chance_percent: i32,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            start_time: "09:00".to_string(),
            end_time: "23:30".to_string(),
            daily_cap_hours: 6.0,
            drift_minutes: 20,
            rest_day_chance_percent: 0,
            extra: Map::new(),
        }
    }
}

/// 挂机时的声音策略，对应 C# `AudioConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AudioConfig {
    /// 挂机时静音游戏（默认开启）。
    pub mute_game: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            mute_game: true,
            extra: Map::new(),
        }
    }
}

/// 完成/异常通知（Webhook）配置，对应 C# `NotifyConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct NotifyConfig {
    /// 完整 Webhook URL（含 token/路径）。空 = 不发送。
    pub webhook_url: String,
    /// 挂机正常停止（用户点停止 / 打完场次）时通知。
    pub on_stop: bool,
    /// 异常终止（捕获熔断、窗口消失、崩溃兜底停止）时通知。
    pub on_error: bool,
    /// 每完成一场比赛推送一条。
    pub on_match_done: bool,
    /// 每开始一场比赛推送一条（P2-9：与完场推送同款，默认开）。
    pub on_match_started: bool,
    /// 检出满级球员时推送。
    pub on_max_level: bool,
    /// 转发警告/错误级日志（错误立即推，警告走合并窗口）。
    pub on_warn_log: bool,
    /// 挂机运行中按间隔推一条摘要。
    pub on_running_summary: bool,
    /// 运行中摘要推送间隔（分钟）。
    pub summary_interval_minutes: i32,
    /// 每日推送总条数上限（0 = 不限制）。
    pub daily_send_limit: i32,
    /// 同类事件合并窗口（分钟）。
    pub merge_minutes: i32,
    /// 通知内容里带的实例名（多开时区分是哪个号）。
    pub instance_name: String,
    /// 系统通知总开关（B5：OS 级通知，Windows 通知中心 / Linux D-Bus）。
    /// 关 = 不发任何系统通知；开时各类事件仍受各自 `On*` 开关管辖
    ///（开始事件除外：它是用户主动操作、每会话一次，只受本开关管辖）。
    /// 默认 true：不配 Webhook 也能在后台收到关键事件提醒。
    pub system_notifications: bool,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            webhook_url: String::new(),
            on_stop: true,
            on_error: true,
            on_match_done: true,
            on_match_started: true,
            on_max_level: true,
            on_warn_log: true,
            on_running_summary: false,
            summary_interval_minutes: 60,
            daily_send_limit: 50,
            merge_minutes: 5,
            instance_name: String::new(),
            system_notifications: true,
            extra: Map::new(),
        }
    }
}

/// 局域网监控页配置，对应 C# `MonitorConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MonitorConfig {
    pub enabled: bool,
    /// 监听端口（http://本机IP:端口/）。
    pub port: i32,
    /// 访问 token（URL 里 ?t=... 或页面输入）；空 = 只允许查看、禁止操作。
    pub token: String,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 18321,
            token: String::new(),
            extra: Map::new(),
        }
    }
}

/// 界面外观配置，对应 C# `AppearanceConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppearanceConfig {
    /// 视觉世界：Fluent / Glass。
    pub world: String,
    /// 窗口材质：Acrylic（默认）/ Mica / Tabbed / Auto / None。
    pub backdrop: String,
    /// 液态玻璃浓度 0~100。
    pub glass_tint: i32,
    /// 切页动效旧二态开关。仅作旧配置兼容镜像：新代码以 `motion_mode` 为准，
    /// 不读本字段；旧配置首次加载时由迁移一次性映射（false → ForceOff），
    /// 保存时由 UI 层回写 `animations_enabled` 的等效值（C# `MainWindow.Settings.cs:500`）。
    pub page_transition: bool,
    /// 页面动效偏好（H9 三态）：跟随系统（默认）/ 强制开启 / 强制关闭。
    pub motion_mode: MotionPreference,
    /// 右栏记忆宽度（像素，0 表示使用默认比例）。
    pub right_panel_width: f64,
    /// 未知字段，往返保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            world: "Glass".to_string(),
            backdrop: "Acrylic".to_string(),
            glass_tint: 50,
            page_transition: true,
            motion_mode: MotionPreference::FollowSystem,
            right_panel_width: 0.0,
            extra: Map::new(),
        }
    }
}

impl AppearanceConfig {
    /// 本次启动的动效总开关（H1–H8 全部 Storyboard 与切页动效共用此门控）：
    /// ForceOff 一律关；ForceOn 一律开；跟随系统时取系统值（MotionReduced 时关）。
    /// 对应 C# `[JsonIgnore] AnimationsEnabled`；`motion_reduced` 由调用方在启动时
    /// 从系统读一次传入（对应 C# `AppearanceConfig.RefreshMotionReduced`，
    /// 它本身不落盘、无需进 Rust 结构）。
    #[must_use]
    pub fn animations_enabled(&self, motion_reduced: bool) -> bool {
        match self.motion_mode {
            MotionPreference::ForceOn => true,
            MotionPreference::ForceOff => false,
            _ => !motion_reduced,
        }
    }

    /// 与 C# `MainWindow.Settings.cs:500` 的保存时回写一致：
    /// 把 `PageTransition` 写成 `animations_enabled` 的等效值，供降级旧版读取。
    pub fn refresh_page_transition_mirror(&mut self, motion_reduced: bool) {
        self.page_transition = self.animations_enabled(motion_reduced);
    }
}

/// 进程内视觉配置。JSON 仍使用历史键 VisionSidecar，避免旧配置丢失模型目录或 EP。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct VisionRuntimeConfig {
    /// 模型目录；空 = 按当前安装布局查找。
    pub models_dir: String,
    /// 进程内推理执行后端，如 auto / cpu / dml / cuda。
    pub ep: String,
    pub ocr_ep: String,
    /// 保留真正未知的字段，不再回写独立侧车的过时字段。
    #[serde(flatten, deserialize_with = "read_vision_runtime_extra")]
    pub extra: Map<String, Value>,
}

fn read_vision_runtime_extra<'de, D>(deserializer: D) -> Result<Map<String, Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut extra = Map::<String, Value>::deserialize(deserializer)?;
    for key in ["Enabled", "ExePath", "Backend", "Fps", "UseForCapture", "UseForYolo", "Verbose"] {
        extra.remove(key);
    }
    Ok(extra)
}

impl Default for VisionRuntimeConfig {
    fn default() -> Self {
        Self {
            models_dir: String::new(),
            ep: "auto".to_string(),
            ocr_ep: "auto".to_string(),
            extra: Map::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// AppConfig 本体
// ---------------------------------------------------------------------------

/// 应用总配置，对应 C# `AppConfig`。
///
/// 字段顺序与 C# 声明顺序一致（写盘时键的顺序也随之对齐）。
/// 两个 C# 的 `[JsonIgnore]` 成员不在 JSON 里：
/// - `LoadFailed`：见 [`AppConfig::load_failed`]，运行时状态，不落盘；
/// - `AppearanceConfig.MotionReduced` / `AnimationsEnabled`：见
///   [`AppearanceConfig::animations_enabled`]，启动时由调用方传入系统值。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppConfig {
    /// 配置结构版本。
    pub schema_version: i32,
    /// 主题：Obsidian / Silver / Violet / Emerald / Crimson / Sky（规范写法，
    /// 英文 PascalCase，与 C# 默认一致）。旧版本主题弹窗保存时写的是中文名
    ///（黑曜极夜 / 翡翠绿茵等），`from_json` 读入时按 [`canonical_theme_name`]
    /// 归一化回英文名；未知取值原样保留，不丢用户数据。
    pub theme: String,
    /// 旧版配置兼容字段；V2 推理固定使用内置 Rust OCR，不读取此项。
    pub ocr_engine: OcrEngineKind,
    /// PP-OCRv6 模型档位：Small（默认，精度优先）/ Tiny（更快）。
    /// 下次开始挂机生效；Tiny 模型缺失时回退 Small（见 `Vision::from_models_dir`）。
    pub ocr_tier: OcrModelTier,
    /// 旧版 Unlimited-OCR 设置仅保留读写兼容；V2 不调用此服务。
    #[serde(default, deserialize_with = "null_as_default")]
    pub unlimited_ocr: UnlimitedOcrConfig,
    pub auto_launch_game: bool,
    /// 画面捕获后端：WGC（默认）或 DXGI。
    pub capture_mode: CaptureMode,
    #[serde(default, deserialize_with = "null_as_default")]
    pub timing: TimingConfig,
    /// 推理（ONNX Runtime EP 降级 + YOLO 目标检测）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub inference: InferenceConfig,
    /// 进程内视觉。兼容历史 wire key，避免改变老安装或回滚时的模型路径。
    #[serde(rename = "VisionSidecar", default, deserialize_with = "null_as_default")]
    pub vision_runtime: VisionRuntimeConfig,
    #[serde(default, deserialize_with = "null_as_default")]
    pub yolo: YoloConfig,
    /// OCR 性能档（检测降采样 / 行级重读）：默认全关。
    #[serde(default, deserialize_with = "null_as_default")]
    pub ocr_perf: OcrPerfConfig,
    /// 训练数据采集。
    #[serde(default, deserialize_with = "null_as_default")]
    pub frame_dump: FrameDumpConfig,
    /// 可疑帧自动收集（半自动学习的输入；只存图不改判定）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub learning: LearningConfig,
    /// 设置面板：结束行为。
    pub auto_close_when_done: bool,
    /// 设置面板：结束行为——达标停机后自动关闭游戏进程。
    pub close_game_when_done: bool,
    /// 设置面板：结束行为——达标停机后电源动作（"" | "sleep" | "shutdown"）。
    pub power_action_when_done: String,
    /// 设置面板：结束行为——结束后最小化到托盘（H3/C 组托盘项；默认关）。
    pub minimize_to_tray_on_done: bool,
    /// 右侧实时画面的刷新间隔（毫秒）。50ms ≈ 20fps。
    pub preview_interval_ms: i32,
    /// 预览间隔默认值迁移标记（见 [`AppConfig::from_json`]）。
    pub preview_interval_migrated: bool,
    /// 一次性迁移标记：老配置里历史默认 OcrEngine=0（RapidV6）已升级为 RustOcr。
    pub ocr_engine_migrated: bool,
    /// 一次性迁移标记：历史默认模型档位 Tiny 已切到 Small（精度优先）；
    /// 之后用户显式选择不再改动（见 [`AppConfig::from_json`]）。
    pub ocr_tier_migrated: bool,
    /// 设置面板：日志。
    pub file_log_enabled: bool,
    pub max_log_files: i32,
    /// 日志保留天数：启动时删除超过该天数的旧日志。
    pub log_retention_days: i32,
    pub file_log_level: String,
    /// UI 偏好。
    pub show_runtime_log: bool,
    /// 应用内运行日志显示过滤：All / Key / Warn。
    pub runtime_log_filter: String,
    /// 日志历史查看器显示过滤：取值同 RuntimeLogFilter。
    pub history_log_filter: String,
    /// 界面外观：窗口材质 / 切页动效。
    #[serde(default, deserialize_with = "null_as_default")]
    pub appearance: AppearanceConfig,
    /// 全局停止热键。
    #[serde(default, deserialize_with = "null_as_default")]
    pub hotkey: HotkeyConfig,
    #[serde(default, deserialize_with = "null_as_default")]
    pub update: UpdateConfig,
    /// 真实手柄接管（JSON 键名 "HidHide" 为旧配置兼容保留）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub hid_hide: PadTakeoverConfig,
    /// 虚拟手柄后端。
    #[serde(default, deserialize_with = "null_as_default")]
    pub pad: PadConfig,
    /// 我的联赛道具。
    #[serde(default, deserialize_with = "null_as_default")]
    pub my_league: MyLeagueConfig,
    /// 赛后活动任务页（全屏活动地图，仅国际服）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub post_match_activity: PostMatchActivityConfig,
    /// 周活动（国际服）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub weekly: WeeklyConfig,
    /// AI天梯联赛（国际服，eFootball™联赛·对阵AI类别）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub ai_ladder: AiLadderConfig,
    /// 种马球员培训（购买，国际服）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub stud_training: StudTrainingConfig,
    /// 游戏路径记忆（赛前快捷设置）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub game_paths: GamePathsConfig,
    /// 防检测（后台停靠 / 作息调度）。
    #[serde(default, deserialize_with = "null_as_default")]
    pub background_parking: BackgroundParkingConfig,
    #[serde(default, deserialize_with = "null_as_default")]
    pub virtual_display_park: VirtualDisplayParkConfig,
    #[serde(default, deserialize_with = "null_as_default")]
    pub schedule: ScheduleConfig,
    /// 影子模式（dry-run）：感知/判定照常跑，手柄输出被吞掉并记日志。
    pub dry_run: bool,
    /// Only Steam IDs, never login secrets. Applied by the next start.
    pub steam_rotation_enabled: bool,
    /// When enabled, starts use the configured task order instead of the active page.
    pub task_queue_enabled: bool,
    pub queue_failure_policy: QueueFailurePolicy,
    pub steam_rotation_manual_order: bool,
    pub steam_rotation_accounts: String,
    pub steam_rotation_tasks: Vec<String>,
    /// 完成/异常通知与局域网监控。
    #[serde(default, deserialize_with = "null_as_default")]
    pub notify: NotifyConfig,
    #[serde(default, deserialize_with = "null_as_default")]
    pub monitor: MonitorConfig,
    /// 声音：挂机时只把游戏静音。
    #[serde(default, deserialize_with = "null_as_default")]
    pub audio: AudioConfig,
    /// 本次实例是"加载失败后的默认配置"（文件被锁/读取异常，不是"文件不存在"）。
    /// 这种实例禁止 Save：否则默认值会整份覆盖用户的真实配置。
    /// 对应 C# `[JsonIgnore] LoadFailed`，不进 JSON。
    #[serde(skip)]
    pub load_failed: bool,
    /// 未知字段，往返保留（见模块文档）。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueFailurePolicy {
    #[default]
    Stop,
    Retry,
    Skip,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            theme: "Obsidian".to_string(),
            ocr_engine: OcrEngineKind::RustOcr,
            ocr_tier: OcrModelTier::Tiny,
            unlimited_ocr: UnlimitedOcrConfig::default(),
            auto_launch_game: false,
            capture_mode: CaptureMode::Wgc,
            timing: TimingConfig::default(),
            inference: InferenceConfig::default(),
            vision_runtime: VisionRuntimeConfig::default(),
            yolo: YoloConfig::default(),
            ocr_perf: OcrPerfConfig::default(),
            frame_dump: FrameDumpConfig::default(),
            learning: LearningConfig::default(),
            auto_close_when_done: false,
            close_game_when_done: false,
            power_action_when_done: String::new(),
            minimize_to_tray_on_done: false,
            preview_interval_ms: 50,
            preview_interval_migrated: false,
            ocr_engine_migrated: true,
            ocr_tier_migrated: false,
            file_log_enabled: true,
            max_log_files: 10,
            log_retention_days: 7,
            file_log_level: "Debug".to_string(),
            show_runtime_log: true,
            runtime_log_filter: "All".to_string(),
            history_log_filter: "All".to_string(),
            appearance: AppearanceConfig::default(),
            hotkey: HotkeyConfig::default(),
            update: UpdateConfig::default(),
            hid_hide: PadTakeoverConfig::default(),
            pad: PadConfig::default(),
            my_league: MyLeagueConfig::default(),
            post_match_activity: PostMatchActivityConfig::default(),
            weekly: WeeklyConfig::default(),
            ai_ladder: AiLadderConfig::default(),
            stud_training: StudTrainingConfig::default(),
            game_paths: GamePathsConfig::default(),
            background_parking: BackgroundParkingConfig::default(),
            virtual_display_park: VirtualDisplayParkConfig::default(),
            schedule: ScheduleConfig::default(),
            dry_run: false,
            steam_rotation_enabled: false,
            task_queue_enabled: false,
            queue_failure_policy: QueueFailurePolicy::Stop,
            steam_rotation_manual_order: true,
            steam_rotation_accounts: String::new(),
            steam_rotation_tasks: Vec::new(),
            notify: NotifyConfig::default(),
            monitor: MonitorConfig::default(),
            audio: AudioConfig::default(),
            load_failed: false,
            extra: Map::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// 解析 / 迁移（纯函数，不碰文件系统）
// ---------------------------------------------------------------------------

/// 主题名 → 规范英文名（任务 8：写配置只许用英文 PascalCase）。
///
/// 读入时兼容两种写法：英文规范名原样通过；旧版本主题弹窗保存时写下的
/// 中文名（黑曜极夜 / 翡翠绿茵等）映射回对应英文名；未知取值原样返回，
/// 不丢用户数据（前端读不到未知名时回落默认主题，与之前行为一致）。
fn canonical_theme_name(name: &str) -> &str {
    match name {
        "Obsidian" | "黑曜极夜" => "Obsidian",
        "Silver" | "霜银流光" => "Silver",
        "Violet" | "玄夜幻紫" => "Violet",
        "Emerald" | "翡翠绿茵" => "Emerald",
        "Crimson" | "绯焰流火" => "Crimson",
        "Sky" | "天蓝晴空" => "Sky",
        other => other,
    }
}

impl AppConfig {
    /// 从 JSON 文本解析并执行全部迁移（对应 C# `TryLoadFrom` 的内存部分）。
    ///
    /// 迁移顺序与 C# 逐行一致：
    /// 1. 文本里没有 `"SchemaVersion"` → 视为隐式老版本，`SchemaVersion = 1`；
    /// 2. 没有 `"PreviewIntervalMigrated"` → `PreviewIntervalMs == 300` 时一次性提到 50，
    ///    并置 `PreviewIntervalMigrated = true`；
    /// 3. 没有 `"OcrEngineMigrated"` → 仍为历史默认 `RapidV6(0)` 时迁移为 `RustOcr`，
    ///    并置 `OcrEngineMigrated = true`；
    /// 4. 没有 `"MotionMode"` → `PageTransition == false` 时 `MotionMode = ForceOff`；
    /// 5. [`AppConfig::migrate_schema`]（v1→v2、v2→v3 均无结构变更，只升版本号）；
    /// 6. 老版本升级时：`Timing` 旧默认 1~10s 收紧为 1~4s，
    ///    `HidHide.HidePhysicalGamepad` 一律翻回 true；
    /// 7. `Pad` 后端归一化（无条件执行，未知值 → `Vigem`）。
    /// 8. 主题名归一化（无条件执行，见 [`canonical_theme_name`]）：中文旧名
    ///    → 规范英文名；未知取值原样保留。
    ///
    /// 迁移标记只认对应 JSON 层级，扩展字段内的同名键不算。
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        Self::from_json_with_migration(text).map(|(cfg, _)| cfg)
    }

    fn from_json_with_migration(text: &str) -> Result<(Self, bool), serde_json::Error> {
        // UTF-8 BOM：Windows 记事本默认带 BOM 保存；不去掉 serde_json 会报
        // "expected value"，整份配置被当成损坏。UTF-16 BOM 在 load_from 的
        // 字节层已转码，这里只处理已解码文本行首残留的 U+FEFF。
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        // 顶层 null：C# `Deserialize<AppConfig> ?? new AppConfig()` 返回默认配置。
        if text.trim() == "null" {
            return Ok((Self::default(), true));
        }
        let mut cfg: Self = serde_json::from_str(text)?;
        let source: Value = serde_json::from_str(text)?;
        let missing = |key| source.get(key).is_none();
        let missing_motion = source.get("Appearance").and_then(|a| a.get("MotionMode")).is_none();
        // 任务 8：主题名归一化（无条件执行，写盘只许用规范英文名）。
        cfg.theme = canonical_theme_name(&cfg.theme).to_string();
        if missing("SchemaVersion") {
            cfg.schema_version = 1;
        }
        let upgraded = cfg.schema_version < CURRENT_SCHEMA_VERSION;

        if missing("PreviewIntervalMigrated") {
            if cfg.preview_interval_ms == 300 {
                cfg.preview_interval_ms = 50;
            }
            cfg.preview_interval_migrated = true;
        }
        if missing("OcrEngineMigrated") {
            if cfg.ocr_engine == OcrEngineKind::RapidV6 {
                cfg.ocr_engine = OcrEngineKind::RustOcr;
            }
            cfg.ocr_engine_migrated = true;
        }
        if missing("OcrTierMigrated") {
            cfg.ocr_tier_migrated = true;
        }
        if missing_motion && !cfg.appearance.page_transition {
            cfg.appearance.motion_mode = MotionPreference::ForceOff;
        }

        cfg.migrate_schema();
        if upgraded {
            cfg.timing.migrate_idle_tap_defaults();
            cfg.hid_hide.migrate_defaults();
        }
        cfg.pad.migrate_defaults();
        let needs_save = upgraded || missing_motion ||
            ["PreviewIntervalMigrated", "OcrEngineMigrated", "OcrTierMigrated"]
                .into_iter().any(missing);
        Ok((cfg, needs_save))
    }

    /// 旧配置逐级升级到 [`CURRENT_SCHEMA_VERSION`]。
    /// 原则与 C# `Migrate` 相同：只做「结构性补全 + 已删除功能的等价替换」，
    /// 绝不重置用户已有取值。v1→v2 与 v2→v3 均无结构变更。
    pub fn migrate_schema(&mut self) {
        if self.schema_version >= CURRENT_SCHEMA_VERSION {
            return;
        }
        // v1 → v2：无结构变更。旧 OCR 编号和 HidHide 键名仍可读取。
        // v2 → v3：新增 DryRun / Notify / Monitor 段，默认值即正确行为，无需搬运数据。
        self.schema_version = CURRENT_SCHEMA_VERSION;
    }

    /// 序列化为 C# 写盘格式的 JSON（2 空格缩进、非 ASCII 直接写出）。
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

// ---------------------------------------------------------------------------
// 文件读写（对应 C# TryLoadFrom / LoadFrom / Save / UpdateOnDisk /
// SavePreservingCrossProcessFields）
// ---------------------------------------------------------------------------

/// 临时文件名的唯一后缀计数器（与进程 id 组合，避免并发 Save 互踩同一 .tmp）。
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl AppConfig {
    /// 从文件加载，对应 C# `LoadFrom(path, saveOnUpgrade)`。
    ///
    /// - 文件不存在 → 全新默认配置（`Ok`，干净重建，允许写新配置）；
    /// - JSON 损坏 → 坏文件改名 `<path>.bad` 留档（已有的 .bad 先删），返回
    ///   `Err(CorruptConfig)`；调用方应回退到干净默认配置（C# `LoadFrom` 在
    ///   `.bad` 改名后正是这样做的：文件已不在原路径，返回 `new AppConfig()`）；
    /// - 读取失败（被锁/无权限，3 次重试后仍失败）→ 返回 `load_failed = true`
    ///   的默认配置；这种实例 [`AppConfig::save_to`] 会拒绝写回，避免默认值
    ///   覆盖用户真实配置（对应 C# 的只读降级）；
    /// - 迁移过的配置且 `save_on_upgrade` 为 true → 升级结果立即回写同一路径
    ///   （回写失败不影响本次运行，对应 C# 的 `try { cfg.Save(path); } catch {}`）。
    pub fn load_from(path: &Path, save_on_upgrade: bool) -> Result<Self, CorruptConfig> {
        for attempt in 0..3 {
            match fs::read(path) {
                Ok(bytes) => {
                    // C# File.ReadAllText：非法 UTF-8 字节按替换字符处理，不抛错；
                    // 另处理 Windows 记事本写出的 UTF-8 / UTF-16 BOM（见 decode_json_bytes）。
                    let text = crate::decode_json_bytes(&bytes);
                    return match Self::from_json_with_migration(&text) {
                        Ok((cfg, needs_save)) => {
                            if save_on_upgrade && needs_save {
                                let _ = cfg.save_to(path);
                            }
                            Ok(cfg)
                        }
                        Err(e) => {
                            let bad = PathBuf::from(format!("{}.bad", path.display()));
                            let _ = fs::remove_file(&bad);
                            let _ = fs::rename(path, &bad);
                            Err(CorruptConfig {
                                path: path.to_path_buf(),
                                reason: e.to_string(),
                            })
                        }
                    };
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(Self::default());
                }
                Err(_) => {
                    // 瞬时文件锁：短暂重试，绝不误判为坏文件并改名留档。
                    if attempt < 2 {
                        thread::sleep(Duration::from_millis(50 * (attempt + 1) as u64));
                    }
                }
            }
        }
        Ok(Self {
            load_failed: true,
            ..Self::default()
        })
    }

    /// 保存配置，对应 C# `Save(path)`。
    ///
    /// - `load_failed` 的实例拒绝写回（返回 `Ok`，不碰文件）；
    /// - Windows 上先拿与 C# `WithConfigMutex` 同名的命名 Mutex（3s 超时，拿不到
    ///   返回 `Err(TimedOut)`，本次不写盘），再原子替换；Linux 上没有等价的
    ///   命名互斥体，不做跨进程加锁——同一路径的并发 Save 依赖原子 rename
    ///   不损坏文件，但后写者可能覆盖先写者的字段（调用方应避免多进程同时写）；
    /// - 原子替换：写进程唯一的临时文件后 rename 覆盖，失败重试 3 次，
    ///   临时文件残留会被清理；
    /// - 父目录不存在时自动创建。
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if self.load_failed {
            return Ok(());
        }
        with_config_mutex(path, || self.save_to_locked(path))
    }

    /// `save_to` 的锁内实现（`update_on_disk` / `save_preserving_*` 已持锁时
    /// 直接调这里，避免重复拿锁）。
    fn save_to_locked(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = tmp_path_for(path);
        let write_result = (|| -> io::Result<()> {
            fs::write(&tmp, text.as_bytes())?;
            for attempt in 0..3 {
                match fs::rename(&tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(_) if attempt < 2 => {
                        thread::sleep(Duration::from_millis(50 * (attempt + 1) as u64));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        let _ = fs::remove_file(&tmp);
        write_result
    }

    /// 「只改一小块配置」的安全写法，对应 C# `UpdateOnDisk`：
    /// 跨进程锁内重新读磁盘上的最新配置 → 改 → 写回，避免用旧快照整份覆盖
    /// 另一个进程刚写进去的字段。`load_failed` 或拿不到跨进程锁时跳过，
    /// 返回 `Ok(false)`。IO 错误与损坏用 [`ConfigError`] 区分。
    pub fn update_on_disk(
        path: &Path,
        mutate: impl FnOnce(&mut Self),
    ) -> Result<bool, ConfigError> {
        // 锁包住“重读→改→写回”全程（与 C# UpdateOnDisk 一致）；Windows 上
        // 同一线程重复拿同一命名 Mutex 是可重入的，内层的 save_to 不会死锁。
        #[cfg(windows)]
        let _lock = match ConfigMutexGuard::acquire(path) {
            Some(g) => g,
            None => return Ok(false),
        };
        let mut fresh = Self::load_from(path, false)?;
        if fresh.load_failed {
            return Ok(false);
        }
        mutate(&mut fresh);
        fresh.save_to(path)?;
        Ok(true)
    }

    /// 在写回前从磁盘重读跨进程共享字段（`HidHide.DisabledPadDevs` /
    /// `GamePaths`），对应 C# `SavePreservingCrossProcessFields`。
    /// 重读与写回在同一把跨进程锁内完成，消除锁外重读的 TOCTOU 竞态。
    pub fn save_preserving_cross_process_fields(&mut self, path: &Path) -> io::Result<()> {
        if self.load_failed {
            return Ok(());
        }
        with_config_mutex(path, || {
            if let Ok(fresh) = Self::load_from(path, false) {
                if !fresh.load_failed {
                    self.hid_hide.disabled_pad_devs = fresh.hid_hide.disabled_pad_devs;
                    self.game_paths = fresh.game_paths;
                }
            }
            self.save_to_locked(path)
        })
    }
}

// ---------------------------------------------------------------------------
// 跨进程配置写锁（Windows 命名 Mutex，C6）
// ---------------------------------------------------------------------------

/// 与 C# `AppConfig.WithConfigMutex` 同名的互斥体名。
/// `Local\EfootballBot-Intl-Config-Save`（`AppIdentity.ConfigSaveMutex`），多开时
/// 再拼 `-{profile}`；自定义路径按 C# `PathLockSuffix` 的思路用路径哈希派生后缀
///（哈希算法与 C# 不同：C# 用 SHA-256 前 4 字节，这里用 std 哈希——同一路径的
/// Rust 进程之间互斥；默认路径与 C# 同名，可与 C# 进程互斥）。
/// 父目录恰好叫 `data` 时按默认路径处理（标准布局 `data/config.json`）；
/// 其他父目录名（自定义路径）走哈希后缀。
#[cfg(windows)]
fn config_mutex_name(path: &Path) -> String {
    const BASE: &str = r"Local\EfootballBot-Intl-Config-Save";
    if let Some(parent) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        if let Some(profile) = parent.strip_prefix("profile-") {
            if !profile.is_empty() {
                return format!("{BASE}-{profile}");
            }
        }
        if parent != "data" {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let mut h = DefaultHasher::new();
            path.as_os_str().hash(&mut h);
            return format!("{BASE}-{:08X}", h.finish() as u32);
        }
    }
    BASE.to_string()
}

/// 持有的命名 Mutex 句柄；`Drop` 时释放并关闭（与 C# 的 `using var mutex` 一致）。
#[cfg(windows)]
struct ConfigMutexGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl ConfigMutexGuard {
    /// 3s 超时拿锁（与 C# `WithConfigMutex` 默认 3000ms 一致）；拿不到返回 `None`。
    /// 上个持有者崩溃（`WAIT_ABANDONED`）时锁已归我们，与 C# 的
    /// `AbandonedMutexException → owned` 一致。
    fn acquire(path: &Path) -> Option<Self> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let name = config_mutex_name(path);
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR::from_raw(wide.as_ptr())) }.ok()?;
        let waited = unsafe { WaitForSingleObject(handle, 3000) };
        if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
            Some(Self { handle })
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            None
        }
    }
}

#[cfg(windows)]
impl Drop for ConfigMutexGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// 在跨进程配置锁内执行写盘操作（Windows；Linux 上直接执行）。
/// 拿不到锁时返回 `Err(TimedOut)`，调用方按“本次未写盘”处理（与 C# 的
/// `LogMutexTimeout` 后跳过一致，只是 Rust 把跳过显式报给调用方）。
#[cfg(windows)]
fn with_config_mutex<T>(path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _guard = ConfigMutexGuard::acquire(path).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "等待跨进程配置锁超时（3s），本次未写盘",
        )
    })?;
    f()
}

#[cfg(not(windows))]
fn with_config_mutex<T>(_path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    f()
}

/// 进程唯一的临时文件名（pid+纳秒+计数器），供 config 与 daily-stats 共用。
pub(crate) fn tmp_path_for(target: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "{}.{}.{}.{}.tmp",
        target.display(),
        std::process::id(),
        nanos,
        n
    ))
}

// ---------------------------------------------------------------------------
// 路径（对应 C# AppPaths：exe 旁 data\，多开按 profile 隔离）
// ---------------------------------------------------------------------------

/// 实例档案名清洗，对应 `AppPaths.SetProfile`：
/// 只保留字母/数字/下划线/短横，长度上限 24；非法字符直接丢弃。
#[must_use]
pub fn sanitize_profile(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .take(24)
        .collect()
}

/// 可写数据目录：exe 旁 `data\`；多开时 `data\profile-{名}\`。
/// 对应 C# `AppPaths.DataDir`。
#[must_use]
pub fn data_dir(exe_dir: &Path, profile: &str) -> PathBuf {
    let profile = sanitize_profile(profile);
    if profile.is_empty() {
        exe_dir.join("data")
    } else {
        exe_dir.join("data").join(format!("profile-{profile}"))
    }
}

/// 默认配置文件路径：`{data_dir}\config.json`。对应 C# `AppConfig.ConfigPath`。
#[must_use]
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.json")
}

/// v2 独立的统计文件，避免同目录下 C# 和 Rust 并行写回彼此的旧快照。
#[must_use]
pub fn daily_stats_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daily-stats-v2.json")
}

/// v2 首次启动将旧版统计作为初始快照；不写旧文件，也不覆盖已存在的 v2 统计。
pub fn migrate_daily_stats(data_dir: &Path) -> io::Result<()> {
    use std::io::Write as _;

    let target = daily_stats_path(data_dir);
    if target.try_exists()? {
        return Ok(());
    }
    let legacy = match fs::read(data_dir.join("daily-stats.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut output = match fs::OpenOptions::new().write(true).create_new(true).open(&target) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    };
    let result = output.write_all(&legacy).and_then(|()| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(&target);
    }
    result
}

// 注意：配置段为 `null` 时的默认填充（C# `EnsureSectionsNonNull`）由各段字段的
// `deserialize_with = "null_as_default"` 落地，覆盖全部 24 个段：
// UnlimitedOcr / Timing / Inference / VisionSidecar / Yolo / OcrPerf / FrameDump /
// Learning / Appearance / Hotkey / Update / HidHide / Pad / MyLeague /
// PostMatchActivity / Weekly / AiLadder / StudTraining / GamePaths /
// BackgroundParking / VirtualDisplayPark / Schedule / Notify / Monitor / Audio。

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn retired_sidecar_keys_are_discarded_without_losing_in_process_settings() {
        let cfg = AppConfig::from_json(r#"{
            "CaptureMode": 1,
            "VisionSidecar": {
                "Enabled": true, "ExePath": "old-worker.exe", "Backend": "dxgi",
                "Fps": 90, "UseForCapture": true, "UseForYolo": true, "Verbose": true,
                "ModelsDir": "D:/custom-models", "Ep": "cpu", "FutureOption": {"Value": 7}
            }
        }"#).unwrap();
        assert_eq!(cfg.vision_runtime.models_dir, "D:/custom-models");
        assert_eq!(cfg.vision_runtime.ep, "cpu");
        assert_eq!(cfg.vision_runtime.ocr_ep, "auto");
        let saved = cfg.to_json_pretty().unwrap();
        let obj: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(obj["VisionSidecar"], serde_json::json!({
            "ModelsDir": "D:/custom-models", "Ep": "cpu", "OcrEp": "auto",
            "FutureOption": {"Value": 7}
        }));
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.vision_runtime, cfg.vision_runtime);
        assert_eq!(reloaded.capture_mode, cfg.capture_mode);
        assert_eq!(AppConfig::from_json(r#"{"VisionSidecar": null}"#).unwrap().vision_runtime,
                   VisionRuntimeConfig::default());
    }

    #[test]
    fn vision_runtime_round_trip_keeps_yolo_and_ocr_providers_independent() {
        let cfg = AppConfig::from_json(r#"{
            "VisionSidecar": {"Ep": "cpu", "OcrEp": "directml"}
        }"#).unwrap();
        assert_eq!(cfg.vision_runtime.ep, "cpu");
        assert_eq!(cfg.vision_runtime.ocr_ep, "directml");
        let saved = cfg.to_json_pretty().unwrap();
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.vision_runtime, cfg.vision_runtime);
    }


    #[test]
    fn daily_stats_migration_preserves_independent_writes() {
        let dir = temp_dir("daily-stats-v2");
        let legacy = dir.join("daily-stats.json");
        let current = daily_stats_path(&dir);
        migrate_daily_stats(&dir).unwrap();
        assert!(!current.exists());
        fs::write(&legacy, b"legacy").unwrap();
        migrate_daily_stats(&dir).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"legacy");
        fs::write(&current, b"v2 updated").unwrap();
        fs::write(&legacy, b"C# updated").unwrap();
        migrate_daily_stats(&dir).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"v2 updated");
        assert_eq!(fs::read(&legacy).unwrap(), b"C# updated");
        fs::remove_dir_all(dir).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "v2-core-config-{}-{}-{}",
            std::process::id(),
            tag,
            nanos
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// 按 C# 默认值构造的真实 config.json 样本（枚举为数字、中文原样写出）。
    const SAMPLE_DEFAULT_JSON: &str = r#"{
  "SchemaVersion": 3,
  "Theme": "Obsidian",
  "OcrEngine": 2,
  "UnlimitedOcr": {
    "Endpoint": "http://127.0.0.1:10000/v1/chat/completions",
    "Model": "Unlimited-OCR",
    "Prompt": "document parsing.",
    "TimeoutSeconds": 120
  },
  "AutoLaunchGame": false,
  "CaptureMode": 1,
  "Timing": {
    "TapHoldMs": 130,
    "TapGapMs": 220,
    "DpadHoldMs": 140,
    "OcrIntervalMs": 900,
    "HumanJitterMs": 90,
    "IdleTapMinMs": 1000,
    "IdleTapMaxMs": 4000,
    "HumanPacingEnabled": true
  },
  "Inference": { "PreferredProvider": "Auto" },
  "VisionSidecar": { "ModelsDir": "", "Ep": "auto" },
  "Yolo": {
    "Enabled": true,
    "ScoreThreshold": 0.25,
    "NmsIou": 0.45,
    "ClassifyScore": 0.45
  },
  "OcrPerf": { "DetLimitSideLength": 0, "LineReread": false },
  "FrameDump": { "Enabled": false, "IntervalMs": 10000 },
  "Learning": {
    "CollectSuspicious": false,
    "ThrottleSeconds": 60,
    "MaxFramesPerDay": 4000,
    "TeachingEnabled": false,
    "TeachingMode": "Off",
    "TeachingTraceName": "demo",
    "TeachingSimilarity": 0.72,
    "TeachingMaxMisses": 3
  },
  "AutoCloseWhenDone": false,
  "MinimizeToTrayOnDone": false,
  "PreviewIntervalMs": 50,
  "PreviewIntervalMigrated": true,
  "OcrEngineMigrated": true,
  "FileLogEnabled": true,
  "MaxLogFiles": 10,
  "LogRetentionDays": 7,
  "FileLogLevel": "Debug",
  "ShowRuntimeLog": true,
  "RuntimeLogFilter": "All",
  "HistoryLogFilter": "All",
  "Appearance": {
    "World": "Glass",
    "Backdrop": "Acrylic",
    "GlassTint": 50,
    "PageTransition": true,
    "MotionMode": 0,
    "RightPanelWidth": 0.0
  },
  "Hotkey": {
    "VirtualKey": 84,
    "IsMouse": false,
    "Modifiers": 2,
    "Enabled": true,
    "ResumeVirtualKey": 0,
    "ResumeIsMouse": false,
    "ResumeModifiers": 6
  },
  "Update": {
    "Repository": "",
    "PrimaryBaseUrl": "",
    "CheckOnStartup": true,
    "IncludePrerelease": false,
    "AutoDownloadInstall": false
  },
  "HidHide": { "HidePhysicalGamepad": true, "DisabledPadDevs": [] },
  "Pad": { "Backend": 1 },
  "MyLeague": {
    "BuyExpBoost": false,
    "ExpBoostLevel": "2x",
    "BuyCoachBoost": false,
    "BuyConditionBoost": false,
    "ConditionLevel": "普通+",
    "Difficulty": "新手",
    "AutoSwapMaxLevel": false,
    "AutoSwapEveryMatches": 5,
    "StopAfterMatches": 0,
    "StopAfterKeyMatches": 0,
    "OnlyKeyMatches": false,
    "SkipNormalMatchDelaySeconds": 60
  },
  "PostMatchActivity": { "AutoAdvanceWeeklyTasks": false },
  "Weekly": { "EventLevel": "传奇", "StopAfterMatches": 0, "AfterCompleteModule": "" },
  "AiLadder": { "StopAtDivision": 0, "StopAfterMatches": 0, "StopAtRating": 0 },
  "StudTraining": {
    "BuyGoalkeeperCount": 0,
    "BuyOutfieldCount": 1,
    "TrainGoalkeepers": false,
    "SkillCardCount": 0,
    "SkillCardAll": false
  },
  "GamePaths": { "IntlSettingsTool": "" },
  "BackgroundParking": { "Enabled": true, "WatchdogIntervalMs": 2500 },
  "VirtualDisplayPark": { "Enabled": false, "DesktopWidth": 1920, "DesktopHeight": 1080 },
  "Schedule": {
    "Enabled": false,
    "StartTime": "09:00",
    "EndTime": "23:30",
    "DailyCapHours": 6.0,
    "DriftMinutes": 20,
    "RestDayChancePercent": 0
  },
  "DryRun": false,
  "Notify": {
    "WebhookUrl": "",
    "OnStop": true,
    "OnError": true,
    "OnMatchDone": true,
    "OnMaxLevel": true,
    "OnWarnLog": true,
    "OnRunningSummary": false,
    "SummaryIntervalMinutes": 60,
    "DailySendLimit": 50,
    "MergeMinutes": 5,
    "InstanceName": "",
    "SystemNotifications": true
  },
  "Monitor": { "Enabled": false, "Port": 18321, "Token": "" },
  "Audio": { "MuteGame": true }
}"#;

    #[test]
    fn key_difficulty_is_independent_and_optional() {
        let mut cfg = AppConfig::from_json(r#"{"MyLeague":{"Difficulty":"传奇"}}"#).unwrap();
        assert!(cfg.my_league.key_match_difficulty.is_empty());
        cfg.my_league.key_match_difficulty = "超级球星".into();
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("KeyMatchDifficulty"));
        let restored = AppConfig::from_json(&json).unwrap();
        assert_eq!(restored.my_league.difficulty, "传奇");
        assert_eq!(restored.my_league.key_match_difficulty, "超级球星");
    }

    #[test]
    fn default_round_trip() {
        let cfg = AppConfig::default();
        let json = cfg.to_json_pretty().unwrap();
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(cfg, back);
        // 写盘格式：2 空格缩进、中文不转义、枚举是数字。
        assert!(json.contains("\"Theme\": \"Obsidian\""));
        assert!(json.contains("\"OcrEngine\": 5"));
        assert!(json.contains("\"ConditionLevel\": \"普通+\""));
        assert!(json.contains("\"EventLevel\": \"传奇\""));
        assert!(json.contains("\"Difficulty\": \"新手\""));
    }

    #[test]
    fn empty_json_is_default() {
        let cfg = AppConfig::from_json("{}").unwrap();
        // "{}" 里没有 SchemaVersion，C# 会先判为 v1 再升到当前版本；
        // 且缺少 PreviewIntervalMigrated / OcrTierMigrated 标记会触发一次性迁移，
        // 故两个标记为 true，其余全部等于默认。
        let expected = AppConfig {
            preview_interval_migrated: true,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        assert_eq!(cfg, expected);
    }

    #[test]
    fn realistic_sample_parses_to_default() {
        let cfg = AppConfig::from_json(SAMPLE_DEFAULT_JSON).unwrap();
        // 样本里 PreviewIntervalMigrated 已为 true（真实写盘文件总含该字段），
        // OcrTierMigrated 缺失则触发一次性迁移（档位已是 Small，只置标记），
        // 样本保留了历史引擎编号，V2 装配时统一使用 Rust OCR。
        let expected = AppConfig {
            ocr_engine: OcrEngineKind::SimdPaddle,
            preview_interval_migrated: true,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        assert_eq!(cfg, expected);
    }

    #[test]
    fn menu_input_pace_preserves_legacy_defaults_and_round_trips_stable() {
        let legacy = AppConfig::from_json(r#"{"Timing":{"TapGapMs":175}}"#).unwrap();
        assert_eq!(legacy.timing.menu_input_pace, MenuInputPace::Smooth);
        assert_eq!(legacy.timing.tap_gap_ms, 175);
        let stable = AppConfig::from_json(
            r#"{"Timing":{"MenuInputPace":"Stable","TapGapMs":175}}"#,
        ).unwrap();
        let saved = serde_json::to_string(&stable).unwrap();
        let reloaded = AppConfig::from_json(&saved).unwrap();
        assert_eq!(reloaded.timing.menu_input_pace, MenuInputPace::Stable);
        assert_eq!(reloaded.timing.tap_gap_ms, 175);
    }

    #[test]
    fn partial_json_fills_defaults_and_null_sections() {
        let cfg = AppConfig::from_json(
            r#"{"Theme": "Sky", "Timing": null, "Yolo": {"ScoreThreshold": 0.5},
                "HidHide": {"DisabledPadDevs": null}}"#,
        )
        .unwrap();
        assert_eq!(cfg.theme, "Sky");
        assert_eq!(cfg.timing, TimingConfig::default());
        assert_eq!(cfg.yolo.score_threshold, 0.5);
        assert!(cfg.yolo.enabled);
        assert!(cfg.hid_hide.disabled_pad_devs.is_empty());
        assert_eq!(cfg.capture_mode, CaptureMode::Wgc);
        assert_eq!(cfg.schema_version, CURRENT_SCHEMA_VERSION);
    }

    /// 任务 8：主题两种写法往返——中文旧名读入归一化为规范英文名，写出后
    /// 再读一致；英文规范名与未知取值原样往返，不丢数据。
    #[test]
    fn theme_names_normalize_and_round_trip() {
        // 六个中文旧名 → 规范英文名。
        for (zh, en) in [
            ("黑曜极夜", "Obsidian"),
            ("霜银流光", "Silver"),
            ("玄夜幻紫", "Violet"),
            ("翡翠绿茵", "Emerald"),
            ("绯焰流火", "Crimson"),
            ("天蓝晴空", "Sky"),
        ] {
            let cfg = AppConfig::from_json(&format!(r#"{{"Theme": "{zh}"}}"#)).unwrap();
            assert_eq!(cfg.theme, en, "中文旧名 {zh} 应归一化为 {en}");
            // 写出是规范英文名，再读一致。
            let json = cfg.to_json_pretty().unwrap();
            assert!(json.contains(&format!("\"Theme\": \"{en}\"")));
            let back = AppConfig::from_json(&json).unwrap();
            assert_eq!(back.theme, en);
        }
        // 英文规范名原样往返。
        for en in ["Obsidian", "Silver", "Violet", "Emerald", "Crimson", "Sky"] {
            let cfg = AppConfig::from_json(&format!(r#"{{"Theme": "{en}"}}"#)).unwrap();
            assert_eq!(cfg.theme, en);
            let back = AppConfig::from_json(&cfg.to_json_pretty().unwrap()).unwrap();
            assert_eq!(back.theme, en);
        }
        // 未知取值原样保留，不丢数据。
        let cfg = AppConfig::from_json(r#"{"Theme": "MyCustomTheme"}"#).unwrap();
        assert_eq!(cfg.theme, "MyCustomTheme");
        let back = AppConfig::from_json(&cfg.to_json_pretty().unwrap()).unwrap();
        assert_eq!(back.theme, "MyCustomTheme");
    }

    #[test]
    fn unknown_fields_preserved_round_trip() {
        let text = r#"{
            "Theme": "Sky",
            "FutureFeature": {"x": 1, "name": "zzz"},
            "Timing": {"TapHoldMs": 150, "Bogus": 123},
            "OcrEngine": 2
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.timing.tap_hold_ms, 150);
        let json = cfg.to_json_pretty().unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["FutureFeature"]["x"], 1);
        assert_eq!(v["FutureFeature"]["name"], "zzz");
        assert_eq!(v["Timing"]["Bogus"], 123);
        // 再解析一次，仍在。
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn unknown_enum_value_round_trips() {
        let cfg = AppConfig::from_json(r#"{"OcrEngine": 99, "Pad": {"Backend": 7}}"#).unwrap();
        // Pad.Backend 7 在加载时被 Normalize 归到 Vigem；OcrEngine 99 保留。
        assert_eq!(cfg.ocr_engine, OcrEngineKind::Unknown(99));
        assert_eq!(cfg.pad.backend, PadBackendKind::Vigem);
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("\"OcrEngine\": 99"));
        assert!(json.contains("\"Backend\": 0"));
    }

    #[test]
    fn migration_v1_full() {
        // 隐式 v1：无 SchemaVersion / PreviewIntervalMigrated / OcrEngineMigrated /
        // MotionMode；旧默认 300ms、RapidV6、1~10s、PageTransition=false、HidHide=false。
        let text = r#"{
            "Theme": "Obsidian",
            "OcrEngine": 0,
            "PreviewIntervalMs": 300,
            "Timing": {"IdleTapMinMs": 1000, "IdleTapMaxMs": 10000},
            "Appearance": {"PageTransition": false},
            "HidHide": {"HidePhysicalGamepad": false}
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.schema_version, 3);
        assert_eq!(cfg.preview_interval_ms, 50);
        assert!(cfg.preview_interval_migrated);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RustOcr);
        assert!(cfg.ocr_engine_migrated);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOff);
        assert_eq!(cfg.timing.idle_tap_min_ms, 1000);
        assert_eq!(cfg.timing.idle_tap_max_ms, 4000);
        assert!(cfg.hid_hide.hide_physical_gamepad);
    }

    #[test]
    fn migration_keeps_user_values() {
        // 用户手改过的值一律不动；已含迁移标记的字段不再二次迁移。
        let text = r#"{
            "SchemaVersion": 1,
            "PreviewIntervalMs": 100,
            "PreviewIntervalMigrated": true,
            "OcrEngine": 0,
            "OcrEngineMigrated": true,
            "Timing": {"IdleTapMinMs": 2000, "IdleTapMaxMs": 8000},
            "Appearance": {"PageTransition": false, "MotionMode": 1}
        }"#;
        let cfg = AppConfig::from_json(text).unwrap();
        assert_eq!(cfg.schema_version, 3);
        assert_eq!(cfg.preview_interval_ms, 100);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RapidV6);
        assert_eq!(cfg.timing.idle_tap_min_ms, 2000);
        assert_eq!(cfg.timing.idle_tap_max_ms, 8000);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOn);
    }

    #[test]
    fn migration_keys_are_read_only_at_their_expected_json_level() {
        let raw = r#"{
            "SchemaVersion":3, "PreviewIntervalMs":300,
            "Appearance":{"PageTransition":false},
            "Extension":{"PreviewIntervalMigrated":true,"MotionMode":0}
        }"#;
        let (cfg, needs_save) = AppConfig::from_json_with_migration(raw).unwrap();
        assert!(needs_save);
        assert_eq!(cfg.preview_interval_ms, 50);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOff);

        let raw = r#"{
            "SchemaVersion":3, "PreviewIntervalMs":300,
            "PreviewIntervalMigrated":true, "OcrEngineMigrated":true,
            "OcrTierMigrated":true, "Appearance":{"PageTransition":false,"MotionMode":1}
        }"#;
        let (cfg, needs_save) = AppConfig::from_json_with_migration(raw).unwrap();
        assert!(!needs_save);
        assert_eq!(cfg.preview_interval_ms, 300);
        assert_eq!(cfg.appearance.motion_mode, MotionPreference::ForceOn);
    }

    #[test]
    fn migration_v3_config_untouched() {
        // 已是 v3 且含全部标记：300ms 也不再动（C# 同样只看标记是否存在）。
        let cfg = AppConfig::from_json(
            r#"{"SchemaVersion": 3, "PreviewIntervalMs": 300, "PreviewIntervalMigrated": true,
                "OcrEngine": 0, "OcrEngineMigrated": true,
                "Timing": {"IdleTapMinMs": 1000, "IdleTapMaxMs": 10000},
                "HidHide": {"HidePhysicalGamepad": false}}"#,
        )
        .unwrap();
        assert_eq!(cfg.preview_interval_ms, 300);
        assert_eq!(cfg.ocr_engine, OcrEngineKind::RapidV6);
        assert_eq!(cfg.timing.idle_tap_max_ms, 10000);
        assert!(!cfg.hid_hide.hide_physical_gamepad);
    }

    #[test]
    fn duplicate_keys_currently_error_unlike_csharp_last_wins() {
        // 已知差异（C19，未修）：C# System.Text.Json 对重复键取最后一个值；
        // serde derive 遇到重复已知字段直接报错，文件会被改名 .bad。
        // 要 last-wins 需给全部 24 个配置段手写 Deserialize，改动过大，暂不修。
        let err = AppConfig::from_json(r#"{"Theme": "Sky", "Theme": "Violet"}"#).unwrap_err();
        assert!(err.to_string().contains("duplicate field"));
    }

    #[test]
    fn top_level_null_is_default_config() {
        // C# Deserialize<AppConfig> ?? new AppConfig()。
        let cfg = AppConfig::from_json("null").unwrap();
        assert_eq!(cfg, AppConfig::default());
        let cfg = AppConfig::from_json("  null  \n").unwrap();
        assert_eq!(cfg, AppConfig::default());
    }

    #[test]
    fn try_parse_seconds_accepts_surrounding_whitespace() {
        // C# double.TryParse 默认接受首尾空白。
        assert_eq!(
            TimingConfig::try_parse_seconds(" 1 ", "\t4\n"),
            Ok((1000, 4000))
        );
    }

    #[test]
    fn bom_config_loads_instead_of_going_bad() {
        let dir = temp_dir("bom");
        let path = dir.join("config.json");
        // UTF-8 BOM（Windows 记事本默认）：不得改名 .bad 跑默认。
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"SchemaVersion": 3, "Theme": "Sky"}"#);
        fs::write(&path, &bytes).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Sky");
        assert!(path.exists());
        assert!(!PathBuf::from(format!("{}.bad", path.display())).exists());

        // UTF-16 LE BOM：转码后解析。
        let text = r#"{"SchemaVersion": 3, "Theme": "Violet"}"#;
        let mut bytes16 = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes16.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(&path, &bytes16).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Violet");
        assert!(!PathBuf::from(format!("{}.bad", path.display())).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_v2_with_all_markers_still_writes_back_v3() {
        // C# AppConfig.cs:928：upgraded 分支——SchemaVersion:2 但四个标记齐全，
        // 也要回写升到 3；只看标记会漏掉，磁盘版本号永久滞后。
        let dir = temp_dir("schemav2");
        let path = dir.join("config.json");
        fs::write(
            &path,
            r#"{"SchemaVersion": 2, "PreviewIntervalMigrated": true,
                "OcrEngineMigrated": true, "Appearance": {"MotionMode": 0}}"#,
        )
        .unwrap();
        let cfg = AppConfig::load_from(&path, true).unwrap();
        assert_eq!(cfg.schema_version, 3);
        let on_disk = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(on_disk.schema_version, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    /// 只在 Linux 上跑：这个用例靠 `/proc` 不可写来制造 IO 错误。Windows 上
    /// `/proc` 会被当成当前盘的 `\proc` 目录**真的建出来**（C:\proc 污染），
    /// 而且建目录能成功，`unwrap_err()` 直接 panic——本机跑一直是红。
    /// Windows 侧的“写盘失败不误判为腐蚀”由 `save_to` 的 temp+rename 覆盖。
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn update_on_disk_io_error_is_not_corrupt() {
        // /proc 不可写：load 读不到文件 → 默认配置；save 建目录失败 → IO 错误，
        // 必须报 Io 而不是 CorruptConfig。
        let path = PathBuf::from(format!(
            "/proc/v2-core-io-err-{}/config.json",
            std::process::id()
        ));
        let err = AppConfig::update_on_disk(&path, |c| c.theme = "Sky".to_string()).unwrap_err();
        assert!(
            matches!(err, ConfigError::Io(_)),
            "应为 IO 错误，实际: {err:?}"
        );
    }

    #[test]
    fn try_parse_seconds_cases() {
        assert_eq!(TimingConfig::try_parse_seconds("1", "4"), Ok((1000, 4000)));
        assert_eq!(
            TimingConfig::try_parse_seconds("0.2", "30"),
            Ok((200, 30000))
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("0.1", "4"),
            Err("最小不能小于 0.2 秒")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("1", "31"),
            Err("最大不能大于 30 秒")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("5", "2"),
            Err("最小不能大于最大")
        );
        assert_eq!(
            TimingConfig::try_parse_seconds("abc", "4"),
            Err("请输入有效数字")
        );
        // round-half-to-even：2.5005s -> 2500.5ms -> 2500（偶数），与 C# Math.Round 一致。
        assert_eq!(
            TimingConfig::try_parse_seconds("2.5005", "4"),
            Ok((2500, 4000))
        );
    }

    #[test]
    fn hotkey_display_strings() {
        assert_eq!(HotkeyConfig::spec_display(0x54, 2, false), "Ctrl+T");
        assert_eq!(
            HotkeyConfig::spec_display(0x52, 2 | 4, false),
            "Ctrl+Shift+R"
        );
        assert_eq!(HotkeyConfig::spec_display(1, 0, true), "鼠标左键");
        assert_eq!(HotkeyConfig::spec_display(0x70, 0, false), "F1");
        assert_eq!(HotkeyConfig::spec_display(0x20, 8, false), "Win+空格");
        assert_eq!(HotkeyConfig::spec_display(0xAB, 0, false), "0xAB");
        assert_eq!(HotkeyConfig::default().display_string(), "Ctrl+T");
    }

    #[test]
    fn ocr_tier_default_small_and_one_time_migration() {
        // 默认 Tiny；缺字段的配置同样补 Tiny。
        assert_eq!(AppConfig::default().ocr_tier, OcrModelTier::Tiny);
        assert!(!AppConfig::default().ocr_tier_migrated);
        let cfg = AppConfig::from_json(r#"{"OcrTier": 1}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Small);

        // 旧配置：OcrTier=0 保持 Tiny，同时置位 OcrTierMigrated 标记。
        let cfg = AppConfig::from_json(r#"{"OcrTier": 0}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Tiny);
        assert!(cfg.ocr_tier_migrated);
        let cfg = AppConfig::from_json(r#"{"OcrTier": 0, "OcrTierMigrated": true}"#).unwrap();
        assert_eq!(cfg.ocr_tier, OcrModelTier::Tiny);
        assert!(cfg.ocr_tier_migrated);

        // 显式 Small / Tiny 写盘再读回不变（JSON 形状与 C# 一致：0=Tiny, 1=Small）。
        let cfg = AppConfig {
            ocr_tier: OcrModelTier::Small,
            ocr_tier_migrated: true,
            ..AppConfig::default()
        };
        let json = cfg.to_json_pretty().unwrap();
        assert!(json.contains("\"OcrTier\": 1"));
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(back.ocr_tier, OcrModelTier::Small);
    }

    #[test]
    fn appearance_animations_gate() {
        let mut a = AppearanceConfig::default();
        assert!(a.animations_enabled(false));
        assert!(!a.animations_enabled(true));
        a.motion_mode = MotionPreference::ForceOff;
        assert!(!a.animations_enabled(false));
        a.motion_mode = MotionPreference::ForceOn;
        assert!(a.animations_enabled(true));
        // 保存时回写 PageTransition 镜像（MainWindow.Settings.cs:500）。
        a.motion_mode = MotionPreference::ForceOff;
        a.refresh_page_transition_mirror(false);
        assert!(!a.page_transition);
    }

    #[test]
    fn ocr_perf_any_enabled() {
        assert!(!OcrPerfConfig::default().any_enabled());
        assert!(OcrPerfConfig::default().prefer_int8);
        let p = OcrPerfConfig {
            line_reread: true,
            ..OcrPerfConfig::default()
        };
        assert!(p.any_enabled());
        // int8 关掉也算一项非默认（设置页“仅显示已修改”要能看到它）。
        let p = OcrPerfConfig {
            prefer_int8: false,
            ..OcrPerfConfig::default()
        };
        assert!(p.any_enabled());
        // 旧配置文件里没有 PreferInt8 时按默认 true 补（与 C# 默认一致），
        // 显式 false 写盘再读回不变。
        let cfg = AppConfig::from_json(r#"{"OcrPerf": {"DetLimitSideLength": 0}}"#).unwrap();
        assert!(cfg.ocr_perf.prefer_int8);
        let cfg = AppConfig::from_json(r#"{"OcrPerf": {"PreferInt8": false, "DesktopSmoothMode": true}}"#).unwrap();
        assert!(!cfg.ocr_perf.prefer_int8);
        assert!(cfg.ocr_perf.desktop_smooth_mode);
        assert!(cfg.ocr_perf.any_enabled());
    }

    #[test]
    fn file_round_trip_and_migration_save() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("config.json");

        // 缺失文件 → 默认。
        let cfg = AppConfig::load_from(&path, true).unwrap();
        assert_eq!(cfg, AppConfig::default());

        // 写盘再读回，完全相等（含未知字段）。
        let mut cfg = AppConfig {
            theme: "Sky".to_string(),
            ..AppConfig::default()
        };
        cfg.extra
            .insert("FutureFeature".to_string(), serde_json::json!({"x": 1}));
        cfg.save_to(&path).unwrap();
        // 原子写盘不应残留 .tmp 文件。
        assert!(!fs::read_dir(&dir).unwrap().any(|e| e
            .map(|e| e.path().extension().is_some_and(|x| x == "tmp"))
            .unwrap_or(false)));
        let back = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg, back);

        // v1 文件 + save_on_upgrade=true → 读时迁移并回写，文件本身也被升级。
        let v1_path = dir.join("v1.json");
        fs::write(
            &v1_path,
            r#"{"OcrEngine": 0, "PreviewIntervalMs": 300, "Timing": {"IdleTapMaxMs": 10000}}"#,
        )
        .unwrap();
        let migrated = AppConfig::load_from(&v1_path, true).unwrap();
        assert_eq!(migrated.schema_version, 3);
        assert_eq!(migrated.preview_interval_ms, 50);
        let on_disk = AppConfig::load_from(&v1_path, false).unwrap();
        assert_eq!(on_disk, migrated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_renamed_to_bad() {
        let dir = temp_dir("corrupt");
        let path = dir.join("config.json");
        fs::write(&path, "{ not json").unwrap();
        let err = AppConfig::load_from(&path, false).unwrap_err();
        assert_eq!(err.path, path);
        assert!(!path.exists());
        assert!(PathBuf::from(format!("{}.bad", path.display())).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_failed_config_refuses_save() {
        let dir = temp_dir("loadfailed");
        let path = dir.join("config.json");
        fs::write(&path, "sentinel").unwrap();
        let cfg = AppConfig {
            load_failed: true,
            ..AppConfig::default()
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "sentinel");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_on_disk_and_preserve_cross_process_fields() {
        let dir = temp_dir("update");
        let path = dir.join("config.json");
        AppConfig::default().save_to(&path).unwrap();

        AppConfig::update_on_disk(&path, |c| c.theme = "Violet".to_string()).unwrap();
        let cfg = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(cfg.theme, "Violet");

        // 磁盘上的 DisabledPadDevs / GamePaths 在 SavePreserving 时不被内存旧值覆盖。
        let mut disk = AppConfig::load_from(&path, false).unwrap();
        disk.hid_hide.disabled_pad_devs = vec!["DEV\\X".to_string()];
        disk.game_paths.intl_settings_tool = "C:\\game\\Settings.exe".to_string();
        disk.save_to(&path).unwrap();
        let mut stale = AppConfig::load_from(&path, false).unwrap();
        stale.hid_hide.disabled_pad_devs = vec![];
        stale.game_paths.intl_settings_tool = String::new();
        stale.save_preserving_cross_process_fields(&path).unwrap();
        let back = AppConfig::load_from(&path, false).unwrap();
        assert_eq!(back.hid_hide.disabled_pad_devs, vec!["DEV\\X".to_string()]);
        assert_eq!(back.game_paths.intl_settings_tool, "C:\\game\\Settings.exe");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_helpers() {
        assert_eq!(sanitize_profile("A B!@#"), "AB");
        assert_eq!(sanitize_profile("a-b_c9"), "a-b_c9");
        assert_eq!(sanitize_profile("x".repeat(30).as_str()).len(), 24);
        // 注意：Path::join 用的是本机分隔符；这里用 POSIX 路径断言拼接逻辑，
        // Windows 上同一函数会拼出 `...\data\profile-A`。
        let exe = Path::new("/opt/bot");
        assert_eq!(data_dir(exe, ""), PathBuf::from("/opt/bot/data"));
        assert_eq!(data_dir(exe, "A"), PathBuf::from("/opt/bot/data/profile-A"));
        assert_eq!(
            config_path(&data_dir(exe, "")),
            PathBuf::from("/opt/bot/data/config.json")
        );
        assert_eq!(
            daily_stats_path(&data_dir(exe, "")),
            PathBuf::from("/opt/bot/data/daily-stats-v2.json")
        );
    }
}
