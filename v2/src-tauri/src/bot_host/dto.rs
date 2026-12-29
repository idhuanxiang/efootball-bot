//! 对前端的 DTO 定义（字段名 snake_case，与前端 `api.ts` 契约一致；从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

/// 一场已结束的对局（G-match_id：`bot_status.recent_matches` 与
/// `data/matches.jsonl` 共用同一结构；`started_at` 为 RFC3339）。
#[derive(Debug, Clone, Serialize)]
pub struct MatchRecord {
    pub match_id: String,
    pub scenario: String,
    pub started_at: String,
    pub duration_secs: u64,
    pub key_match: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionInfoDto {
    pub kind: &'static str,
    pub wait_ms: Option<u64>,
}

/// 挂机状态（`bot_status` / `bot_start` / `bot_stop` 等的返回值）。
#[derive(Debug, Clone, Serialize)]
pub struct BotStatus {
    pub decision: Option<host_state::LiveDecision>,
    pub recent_input: Option<host_state::InputTimelineEntry>,
    pub resume_offer: Option<checkpoint::Offer>,
    pub steam_rotation_active: bool,
    pub next_task_label: Option<String>,
    pub running: bool,
    pub paused: bool,
    /// Requested mode is not confirmed until the worker reaches a tick boundary.
    pub pause_pending: Option<bool>,
    pub scenario_pending: Option<String>,
    pub stop_pending: bool,
    pub finish_current_pending: bool,
    pub session_phase: &'static str,
    pub session_generation: u64,
    pub stud_progress: Option<v2_bot::scenario::StudProgress>,
    pub task_status: Option<task_status::TaskStatus>,
    pub hotkey_active: Option<String>,
    pub resume_hotkey_active: Option<String>,
    pub config_pending: bool,
    pub config_applied: Option<ConfigApplyStatus>,
    pub capture_active: Option<&'static str>,
    pub ocr_tier_active: Option<&'static str>,
    pub inference_backend_active: Option<&'static str>,
    pub inference_device_summary: Option<String>,
    pub yolo_inference_ms: Option<f64>,
    pub ocr_inference_ms: Option<f64>,
    pub inference_threads_active: Option<usize>,
    pub inference_fallback_cpu: bool,
    pub stopped: bool,
    pub active_scenario: Option<String>,
    pub matches_done: u32,
    pub key_matches: u32,
    pub skipped_matches: u32,
    pub last_action: Option<String>,
    pub last_action_info: Option<ActionInfoDto>,
    pub current_screen: Option<String>,
    pub page_kind: Option<&'static str>,
    pub recent_issue: Option<LogEntry>,
    pub navigation: Option<NavigationEvent>,
    pub last_error: Option<String>,
    pub last_fault_hint: Option<String>,
    /// 本次停机的可读原因（用户自己按停止时为 `None`）。
    pub stop_reason: Option<String>,
    /// 当前对局 id（对局进行中才有；`None` = 不在比赛中）。
    pub match_id: Option<String>,
    /// 最近对局（上限 20，新的在前；G-match_id）。
    pub recent_matches: Vec<MatchRecord>,
    /// 全局热键（默认 Ctrl+T）是否已注册；注册失败时为 false，
    /// 前端据此显示“热键不可用，请用界面按钮暂停/停止”提示芯片。
    pub hotkey_available: bool,
    /// 满级球员检出数（worker 每拍从引擎写回缓存）。
    pub maxed_count: u32,
    /// AI 天梯当前组别（worker 每拍从引擎写回；引擎给 String，前端要
    /// number，解析不出填 0，前端 0 显示为 —）。
    pub division: i32,
    /// AI 天梯当前实力评分（worker 每拍从引擎写回缓存）。
    pub rating: i32,
    /// 警告列表（如 HDR 开启/独显检测，启动时由 DXGI 检测写回）。
    pub warnings: Vec<String>,
    /// 本次会话启动时刻（Unix 毫秒，仅运行中才有；前端据此算运行时长 hh:mm:ss）。
    pub started_at_ms: Option<i64>,
    /// 达标后应用内可取消电源动作（`"shutdown"` / `"sleep"`）及剩余秒数。
    pub pending_power_action: Option<&'static str>,
    pub pending_power_remaining_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigApplyStatus {
    pub revision: u64,
    pub applied: Vec<String>,
    pub needs_restart: Vec<String>,
    pub error: Option<String>,
}

/// Durable-save receipt. A running worker reports its later application in logs.
#[derive(Debug, Clone, Serialize)]
pub struct SetConfigResult {
    /// 已热更新的配置段（引擎在跑时才有）。
    pub applied: Vec<String>,
    /// 改了但需重启挂机才生效的配置段。
    pub needs_restart: Vec<String>,
    pub pending: bool,
    pub message: String,
}

/// `preview_status` 的返回值：面板按无帧原因分态显示，不要只有一行
/// “暂无预览帧”。
#[derive(Debug, Clone, Serialize)]
pub struct PreviewStatusDto {
    /// 独立预览线程在跑，或挂机会话在跑（会话帧环同样喂预览）。
    pub running: bool,
    /// 独立预览最近一次捕获错误（会话运行时为空——会话的错误走 bot_status）。
    pub error: Option<String>,
    /// 帧环里是否有帧。
    pub has_frame: bool,
    /// 最新帧是否基本全黑。
    pub black: bool,
    /// 最新帧是否陈旧（>10s 无新帧，`STALE_AFTER` 同口径）。
    pub stale: bool,
}

/// G30：`preview_frame` 的返回值（PNG base64 + 元信息）。
#[derive(Debug, Clone, Serialize)]
pub struct PreviewFrameDto {
    /// PNG 字节的 base64（≤640 宽）。
    pub png_base64: String,
    pub width: u32,
    pub height: u32,
    pub black: bool,
    /// 帧时间戳（RFC3339）。
    pub at: String,
    /// 引擎最近一次分类出的游戏画面中文名（H5 预览芯片；未分类过为 None）。
    pub screen: Option<String>,
}

/// G29：`lan_status` 的返回值。
#[derive(Debug, Clone, Serialize)]
pub struct LanStatus {
    pub running: bool,
    pub url: String,
    pub port: u16,
}

/// G29：LAN 服务的控制句柄（只带 Arc；与 GUI 命令共用同一套自由函数）。
#[derive(Clone)]
pub(crate) struct LanControl {
    pub state: Arc<Mutex<HostState>>,
    pub notify: Arc<Feed>,
    pub frame_ring: frame_ring::FrameRing,
}

/// 模块清单条目（直接取 `v2_bot::scenarios::MODULES`）。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ModuleDto {
    pub id: &'static str,
    pub display_name: &'static str,
    pub summary: &'static str,
    pub handoff_eligible: bool,
}

/// 每日统计的一天。
#[derive(Debug, Clone, Serialize)]
pub struct DayDto {
    /// 日期键 `yyyy-MM-dd`。
    pub date: String,
    /// 星期简称，如“周一”。
    pub label: String,
    pub matches: i32,
    pub key_matches: i32,
    /// 当日挂机分钟数（`Seconds / 60`）。
    pub minutes: f64,
}

/// 每日统计（最近 7 天，含今天，从旧到新）。
#[derive(Debug, Clone, Serialize)]
pub struct DailyStatsDto {
    pub days: Vec<DayDto>,
    pub week_total_matches: i32,
    pub week_total_minutes: f64,
    pub last_mode: String,
}

/// 联网状态（M4：取 `NetMonitor` 的真实快照；未知一律 -1/空串/false，不造假）。
/// 字段名、类型、顺序按与前端的契约，前 4 个字段与 M3 的 stub 保持原样做兼容。
#[derive(Debug, Clone, Serialize)]
pub struct NetStatus {
    pub connected: bool,
    pub reason: String,
    pub servers_total: u32,
    pub servers_tested: u32,
    pub monitoring: bool,
    pub delay_ms: i32,
    pub delay_source: String,
    pub loss_pct: f64,
    pub remote: String,
    pub region: String,
    pub mode: String,
    pub jitter_ms: i32,
    pub up_pps: u32,
    pub down_pps: u32,
    pub up_kbps: u32,
    pub down_kbps: u32,
    pub peers: u32,
    pub stun_rtt_ms: i32,
    pub via_relay: bool,
    pub server_rtt_ms: i32,
    pub server_label: String,
    pub bars: f64,
    pub ping_status: String,
    pub tcping_ms: i32,
    pub direction: String,
    pub speed_tests: String,
    pub note: String,
    pub curve: Vec<i32>,
    pub recent_matches: Vec<MatchSummaryDto>,
    /// 游戏服通道状态（监控统计推导）：`ok` / `down` / `unknown`。
    pub game_channel: String,
    /// GitHub 通道状态（`github.com` 等验证域的监控统计推导）：同上。
    pub github_channel: String,
    /// 更新服通道状态（update 类目标的监控统计推导）：同上。
    pub update_source_channel: String,
}

impl Default for NetStatus {
    /// 全未知状态（监控未启动时 `net_status` 的返回值）。
    fn default() -> Self {
        Self {
            connected: false,
            reason: String::new(),
            servers_total: 0,
            servers_tested: 0,
            monitoring: false,
            delay_ms: -1,
            delay_source: String::new(),
            loss_pct: -1.0,
            remote: String::new(),
            region: String::new(),
            mode: String::new(),
            jitter_ms: -1,
            up_pps: 0,
            down_pps: 0,
            up_kbps: 0,
            down_kbps: 0,
            peers: 0,
            stun_rtt_ms: -1,
            via_relay: false,
            server_rtt_ms: -1,
            server_label: String::new(),
            bars: -1.0,
            ping_status: String::new(),
            tcping_ms: -1,
            direction: String::new(),
            speed_tests: String::new(),
            note: String::new(),
            curve: Vec::new(),
            recent_matches: Vec::new(),
            game_channel: "unknown".to_string(),
            github_channel: "unknown".to_string(),
            update_source_channel: "unknown".to_string(),
        }
    }
}

/// 一场对局的网络小结（前端按此契约消费）。
/// 注意：v2-net 的 `MatchSummary` 不能直接用——它的 `samples` 是 `usize`、
/// `duration_sec` 是 `u64`，还多了 `curve` / `server_rtt_ms` 字段；
/// 这里按契约转成 `u32`，`bars` 取 `est_bars`。
#[derive(Debug, Clone, Serialize)]
pub struct MatchSummaryDto {
    pub started_at: String,
    pub mode: String,
    pub remote: String,
    pub region: String,
    pub min_ms: i32,
    pub avg_ms: i32,
    pub max_ms: i32,
    pub p95_ms: i32,
    pub jitter_ms: i32,
    pub loss_pct: f64,
    pub samples: u32,
    pub duration_sec: u32,
    pub grade: String,
    pub bars: f64,
    pub tcping_ms: i32,
}

impl From<&MatchSummary> for MatchSummaryDto {
    fn from(m: &MatchSummary) -> Self {
        Self {
            started_at: m.started_at.clone(),
            mode: m.mode.clone(),
            remote: m.remote.clone(),
            region: m.region.clone(),
            min_ms: m.min_ms,
            avg_ms: m.avg_ms,
            max_ms: m.max_ms,
            p95_ms: m.p95_ms,
            jitter_ms: m.jitter_ms,
            loss_pct: m.loss_pct,
            samples: u32::try_from(m.samples).unwrap_or(u32::MAX),
            duration_sec: u32::try_from(m.duration_sec).unwrap_or(u32::MAX),
            grade: m.grade.clone(),
            bars: m.est_bars,
            tcping_ms: m.tcping_ms,
        }
    }
}

/// 一次批量测速里一个目标的结果（失败记 -1，不抛错）。
#[derive(Debug, Clone, Serialize)]
pub struct TargetResult {
    pub id: u32,
    pub ms: i32,
}

/// 目标表里的一行（前端按此契约消费）。
#[derive(Debug, Clone, Serialize)]
pub struct TargetDto {
    pub id: u32,
    pub label: String,
    pub kind: String,
    pub country: String,
    pub region: String,
    pub ip: String,
    pub port: u16,
    pub use_icmp: bool,
    pub monitor: bool,
    pub last_ms: i32,
}

/// 前端新建目标的入参（`kind` 为 game/update/candidate/domain/manual 字符串）。
#[derive(Debug, Clone, Deserialize)]
pub struct NewTarget {
    pub label: String,
    pub kind: String,
    pub ip: String,
    pub port: u16,
    pub use_icmp: bool,
}

/// 强制 P2P 状态（`net_p2p_status` 的返回值）。
#[derive(Debug, Clone, Serialize)]
pub struct P2pStatus {
    pub enabled: bool,
    pub tcp_enabled: bool,
    pub diagnose: String,
    /// 定位到的 eFootball.exe 完整路径（未定位到为 `None`；W6 游戏本体行用）。
    pub exe_path: Option<String>,
}

/// 运行日志的一条（环形缓冲倒序取 `limit` 条）。
/// B2 事件流：每条日志同时以 `bot-event` 事件发给前端（`HostState::emitter`），
/// 载荷就是本结构体的 JSON；`get_logs` 仍是同一份环形缓冲的拉取口，两边同源。
/// 新增字段全是 `Option` 且序列化时跳过 `None`——旧前端只读
/// `ts / level / message`，收到的 JSON 与原来一字不差，保持兼容。
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    /// ISO 8601（如 `2026-12-04T03:55:18+08:00`）。
    pub ts: String,
    /// `info` / `warn` / `error`。
    pub level: String,
    /// 产生日志的模块（如 `bot_host` / `pad` / `capture`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// 事件类别（如 `lifecycle` / `takeover` / `witness` / `capture`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// 动作（如 `start` / `stop` / `pause` / `hide` / `restore`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// 本次挂机会话（场景 id，如 `my_league`；生命周期事件用它关联）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// 关联的场次 id（G-match_id：对局期间日志默认带当前 `match_id`；
    /// 调用方显式传了则以调用方为准）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LexiconOverrideStatus {
    pub count: usize,
    pub version: u32,
    pub updated_at: Option<String>,
    pub preview: Vec<String>,
}
