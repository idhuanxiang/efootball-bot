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
use std::io;
use std::path::PathBuf;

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
    /// 虚拟手柄后端，保留历史配置数值：原 ViGEm 的 0 现在映射 VIIPER；XInputProxy = 1。
    PadBackendKind,
    XInputProxy,
    Viiper = 0,
    XInputProxy = 1,
);

impl PadBackendKind {
    /// 对应 `PadBackendInfo.Normalize`：未知值一律归 `Viiper`。
    #[must_use]
    pub fn normalize(kind: Self) -> Self {
        match kind {
            Self::Viiper | Self::XInputProxy => kind,
            Self::Unknown(_) => Self::Viiper,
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

mod storage;
mod sections;

pub use storage::{config_path, daily_stats_path, data_dir, migrate_daily_stats, sanitize_profile};
pub(crate) use storage::tmp_path_for;
pub use sections::*;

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
    /// 设置面板：结束行为——维护或持续断网被环境守卫停机后倒计时 60 秒进入睡眠（默认关）。
    #[serde(default)]
    pub sleep_on_outage: bool,
    /// 设置面板：挂机期间阻止系统自动休眠（允许正常息屏；停机或触发达标睡眠时自动释放）。
    pub prevent_sleep: bool,
    /// 赛前快捷设置：挂机时自动切换窗口模式与目标分辨率（仅调整运行中窗口，不改 settings.dat；默认开）。
    pub auto_window_mode: bool,
    /// 赛前快捷设置：挂机窗口分辨率（"1280x720" | "1600x900" | "1920x1080" | "2240x1260"）。
    pub bot_window_resolution: String,
    /// 赛前快捷设置：停止挂机或异常退出后恢复挂机前的窗口大小、位置与样式（默认开）。
    pub restore_window_on_stop: bool,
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
            sleep_on_outage: false,
            prevent_sleep: false,
            auto_window_mode: true,
            bot_window_resolution: "1280x720".into(),
            restore_window_on_stop: true,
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
    /// 7. `Pad` 后端归一化（无条件执行，未知值 → `Viiper`）。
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


#[cfg(test)]
mod tests;
