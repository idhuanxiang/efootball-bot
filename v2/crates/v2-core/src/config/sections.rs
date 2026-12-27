use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::null_as_default;

use super::{MotionPreference, PadBackendKind};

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

/// 比赛中空闲点按节奏模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdleTapMode {
    /// 智能（默认）：稳态比赛中减少无效点按，过场动画/画面切换后自动收紧响应间隔。
    #[default]
    Smart,
    /// 自定义：按 `idle_tap_min_ms` ~ `idle_tap_max_ms` 区间随机点按。
    Custom,
}

/// 按键/识别时序，对应 C# `TimingConfig`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TimingConfig {
    pub menu_input_pace: MenuInputPace,
    pub idle_tap_mode: IdleTapMode,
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
            idle_tap_mode: IdleTapMode::default(),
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
    /// 连续存帧间隔（毫秒），运行时最短 800ms；默认 10000ms。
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
    pub auto_skip_division: bool,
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
            auto_skip_division: false,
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
    /// 是否启用胚子购买（`None` 时按历史数量字段兼容推断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buy_enabled: Option<bool>,
    /// 是否启用技巧培训（`None` 时按历史卡数配置兼容推断）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub train_enabled: Option<bool>,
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
            buy_enabled: None,
            train_enabled: None,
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

