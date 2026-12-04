//! M3：Tauri 命令与 Bot 宿主。
//!
//! 前端（`v2/ui/`，另一个工人在写）通过这里的命令驱动挂机：
//! 模块清单 / 启动 / 停止 / 暂停 / 恢复 / 单步 / 切场景 / 状态 /
//! 每日统计 / 配置读写 / 运行日志 / 联网状态（M4：`NetMonitor` 真实数据）。
//!
//! 结构：
//! - `BotHost` 持有两把锁：`engine: Mutex<Option<BotEngine>>`（200ms 节拍
//!   由后台线程调 `run_step`，再调 `poll_side_channels` 处理 M2 遗留边信道）
//!   与 `state: Mutex<HostState>`（后台线程句柄 / 停止标志 / 日志环形缓冲 /
//!   `last_action` / `last_error` / `running`）。
//!   拆成两把锁是有意的：`run_step` 里的 `execute` 会睡（按键保持/间隔、
//!   `Wait` 最长 4000ms），若与停止标志共用一把锁，`bot_stop` 会被挡在
//!   `Wait` 后面；现在 `bot_stop` 只锁 `state`，总能立即置停止标志。
//!   两把锁从不同时嵌套持有（工作线程先放引擎锁再拿状态锁），无死锁环。
//!
//! Linux 降级（已知事实，不假装工作）：
//! 捕获（DXGI/WGC）与手柄共享内存都是 Windows-only，`open_capturer` 在
//! Linux 上直接报 `CaptureUnavailable`。工作线程装配外设失败后进入降级
//! 循环：每 200ms 只轮询 `poll_side_channels`（无观测时场景不会置位），
//! `last_error` 保持为装配失败的原因，`bot_status` 如实报 `running=true`
//! 但 `last_error` 非空。同一条错误只进一次环形缓冲，不每节拍刷屏。

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use chrono::Local;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use v2_bot::engine::{BotEngine, SideChannelOutcome};
use v2_bot::scenarios::{all_scenarios, find_module, MODULES};
use v2_core::config::{config_path, daily_stats_path, data_dir};
use v2_core::{AppConfig, CalDate, DailyStatsStore};
use v2_net::{measure, resolve_domain};
use v2_net::{
    MatchSummary, NetMonitor, ProbeMethod, ProbeTarget, TargetKind, TargetStore, STORE_VERSION,
};

#[cfg(target_os = "windows")]
use v2_input::PadSharedMapping;

/// 日志环形缓冲上限（条）。只记生命周期事件，不记每节拍。
const LOG_CAP: usize = 500;

/// 后台线程 200ms 节拍（与 `BotEngine::run_step` 的取帧超时同拍）。
const TICK_INTERVAL: Duration = Duration::from_millis(200);

/// `bot_stop` 等后台线程退出的最长等待；超时则放弃 join，但停机标记已落，
/// 线程靠停止标志自行退出，句柄留待下次 `bot_start` 时回收。
const STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);

/// 星期简称（`CalDate` 的 unix 天数 0 = 1970-01-01 周四）。
const WEEKDAY_LABELS: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// 数据目录解析：exe 所在目录/`data` 优先、回退 cwd/`data`。
/// - exe 路径能取到时，候选为 exe 旁 `data`（与 C# `AppPaths.DataDir` 同口径）；
/// - 两个候选都不存在时仍用 exe 旁 `data`（首次运行由写盘时创建），
///   exe 路径也取不到时才用 cwd/`data`；
/// - 开发期 `cargo run` 的 exe 在 `target/debug` 下，若 `data` 放在仓库根，
///   则走 cwd 候选。
fn resolve_data_dir() -> PathBuf {
    let exe_data = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| data_dir(d, "")));
    let cwd_data = std::env::current_dir().ok().map(|d| d.join("data"));
    let chosen = match (&exe_data, &cwd_data) {
        (Some(e), _) if e.exists() => e.clone(),
        (_, Some(c)) if c.exists() => c.clone(),
        (Some(e), _) => e.clone(),
        (_, Some(c)) => c.clone(),
        _ => PathBuf::from("data"),
    };
    // MSI 默认装进 Program Files（per-machine）：exe 旁不可写时退到
    // `%APPDATA%\eFootballBot\data`，否则配置/统计/目标表全都写不进去。
    ensure_writable_dir(chosen.clone())
        .or_else(appdata_data_dir)
        .unwrap_or(chosen)
}

/// 目录可写就返回它（不存在时先建），不可写返回 `None`。
fn ensure_writable_dir(dir: PathBuf) -> Option<PathBuf> {
    if fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let probe = dir.join(".write-probe");
    match fs::write(&probe, b"") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Some(dir)
        }
        Err(_) => None,
    }
}

/// `%APPDATA%\eFootballBot\data`（取不到 APPDATA 时为 `None`）。
fn appdata_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|p| PathBuf::from(p).join("eFootballBot").join("data"))
        .filter(|d| fs::create_dir_all(d).is_ok())
}

/// 模型目录解析：配置里有值就用配置值；否则按安装/开发两种布局依次找
/// `models/yolo/yolo26n.onnx` 存在的那一个。
///
/// - 安装包：`<安装目录>\models`（`bundle.resources` 映射到 `models`）；
///   资源若被放到 `resources\models` 也照样认；
/// - 开发：`cargo run` 的 exe 在 `v2\target\release`，模型在仓库根
///   `src\EfootballBot\models`（往上三级）；
/// - 兜底：数据目录同级 / 当前目录。
///
/// 一个都找不到时返回「exe 旁 models」——让装配阶段报出带完整路径的缺失错误，
/// 而不是悄悄用错目录。
fn resolve_models_dir(configured: &str, data_dir: &Path) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = &exe_dir {
        candidates.push(d.join("models"));
        candidates.push(d.join("resources").join("models"));
        candidates.push(d.join("..").join("..").join("..").join("src").join("EfootballBot").join("models"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models"));
        candidates.push(cwd.join("src").join("EfootballBot").join("models"));
        candidates.push(cwd.join("..").join("src").join("EfootballBot").join("models"));
    }
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("models"));
    }
    candidates.push(data_dir.join("models"));
    for c in &candidates {
        if c.join("yolo").join("yolo26n.onnx").exists() {
            return c.clone();
        }
    }
    exe_dir
        .map(|d| d.join("models"))
        .unwrap_or_else(|| data_dir.join("models"))
}

/// 给 `ort`（load-dynamic）指定 `onnxruntime.dll`：环境变量已设置就尊重现状，
/// 否则在 exe 旁 / 资源目录 / 当前目录里找第一个存在的，写进 `ORT_DYLIB_PATH`。
///
/// 安装包里 dll 与 exe 同级时 DLL 搜索本来就能命中，但资源被放到
/// `resources\` 子目录时只有显式指定路径才找得到。
#[cfg(target_os = "windows")]
fn setup_ort_dylib() -> Option<PathBuf> {
    if std::env::var_os("ORT_DYLIB_PATH").is_some() {
        return None;
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join("onnxruntime.dll"));
        candidates.push(dir.join("resources").join("onnxruntime.dll"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("onnxruntime.dll"));
        candidates.push(cwd.join("vendor").join("onnxruntime.dll"));
    }
    let found = candidates.into_iter().find(|p| p.exists())?;
    std::env::set_var("ORT_DYLIB_PATH", &found);
    Some(found)
}

/// 本地时区相对 UTC 的秒数（如东八区 28800），供每日统计的日期键换算。
/// v2-core 的 `DailyStatsStore` 默认用 UTC 键；这里按本机时区设置，
/// 否则跨午夜附近的天数归属会差一天。
fn local_utc_offset_secs() -> i64 {
    i64::from(Local::now().offset().local_minus_utc())
}

/// 锁失败时取回被毒化的内容（宿主命令不因一次 panic 永久停摆）。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// 对前端的 DTO（字段名 snake_case，与前端 api.ts 的约定一字不差）
// ---------------------------------------------------------------------------

/// 挂机状态（`bot_status` / `bot_start` / `bot_stop` 等的返回值）。
#[derive(Debug, Clone, Serialize)]
pub struct BotStatus {
    pub running: bool,
    pub paused: bool,
    pub stopped: bool,
    pub active_scenario: Option<String>,
    pub matches_done: u32,
    pub key_matches: u32,
    pub skipped_matches: u32,
    pub last_action: Option<String>,
    pub last_error: Option<String>,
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
}

/// 运行日志的一条（环形缓冲倒序取 `limit` 条）。
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    /// ISO 8601（如 `2026-12-04T03:55:18+08:00`）。
    pub ts: String,
    /// `info` / `warn` / `error`。
    pub level: String,
    pub message: String,
}

/// 后台线程之外的宿主状态（`state` 锁内）。
struct HostState {
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    logs: VecDeque<LogEntry>,
    last_action: Option<String>,
    last_error: Option<String>,
    running: bool,
    // ---- 引擎状态的缓存 ----
    // `bot_status` 只读这里，不去抢引擎锁：worker 在 `run_step` 期间会持锁
    // 整整一拍（取帧 + YOLO + OCR 加按键节奏，实测常 1 秒以上）。同步命令
    // 在窗口消息线程上执行，等这把锁就会让整个窗口「未响应」（真机实测：
    // 挂机一启动，标题栏就变灰，日志页点不动）。计数由 worker 每拍写回。
    matches_done: u32,
    key_matches: u32,
    skipped_matches: u32,
    active_scenario: Option<String>,
    paused: bool,
    engine_stopped: bool,
}

impl Default for HostState {
    fn default() -> Self {
        Self {
            worker: None,
            stop: Arc::new(AtomicBool::new(false)),
            logs: VecDeque::new(),
            last_action: None,
            last_error: None,
            running: false,
            matches_done: 0,
            key_matches: 0,
            skipped_matches: 0,
            active_scenario: None,
            paused: false,
            engine_stopped: false,
        }
    }
}

impl HostState {
    /// 记一条生命周期日志（启动/停止/暂停/恢复/切场景/错误/边信道动作）。
    /// 每节拍的动作不记，只在 `last_action` 里滚动更新。
    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        self.logs.push_back(LogEntry {
            ts: Local::now().to_rfc3339(),
            level: level.to_string(),
            message: message.into(),
        });
        while self.logs.len() > LOG_CAP {
            self.logs.pop_front();
        }
    }

    /// 记一次错误：更新 `last_error`；只有错误文本变化时才进环形缓冲，
    /// 同一条错误不每 200ms 刷屏。
    fn note_error(&mut self, message: String) {
        if self.last_error.as_deref() != Some(message.as_str()) {
            self.last_error = Some(message.clone());
            self.push_log("error", message);
        }
    }
}

/// Bot 宿主：引擎 + 状态 + 数据目录 + 网络层。由 `main.rs` 用 `tauri::Builder::manage` 注册。
pub struct BotHost {
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    data_dir: PathBuf,
    /// M4：实时监控器（`new` 只记 `data_dir`，不做 IO、不启动线程）。
    net: Arc<Mutex<NetMonitor>>,
    /// M4：目标表（懒加载：首次使用时 `TargetStore::open` 加载/播种并写盘）。
    net_targets: Arc<Mutex<Option<NetTargets>>>,
    /// M4：最近一次批量测速的逐目标结果（目标 id → 毫秒，失败记 -1）。
    /// 只放内存不写盘：v1 的 `servers.json` 里没有延迟字段，写进去会污染
    /// 存档格式（v1 读到未知字段虽会忽略，但没有必要改它的文件）。
    /// 监控跑起来时目标表改用监控的实时值，这份只在监控停着时兜底显示。
    net_last_ms: Arc<Mutex<HashMap<u32, i32>>>,
}

/// 网络目标表（内存态）：`TargetStore` 没有「按完整字段新增」API
///（`add` 只认一个输入串、其余字段写死），所以新增/删除/改 monitor 标志
/// 直接改这份内存表并经 `save_net_targets` 写盘；文件格式与 v2-net 的
/// `StoreFile { targets, next_id, version }` 一字不差，下次启动
/// `TargetStore::open` 能原样读回（version 3，无迁移）。
struct NetTargets {
    targets: Vec<ProbeTarget>,
    next_id: u32,
}

/// 目标表写盘（格式与 v2-net `StoreFile` 一致：version 3）。
fn save_net_targets(data_dir: &Path, targets: &NetTargets) -> Result<(), String> {
    #[derive(Serialize)]
    struct StoreFile<'a> {
        targets: &'a [ProbeTarget],
        next_id: u32,
        version: i32,
    }
    let path = data_dir.join("network").join("servers.json");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建网络数据目录失败：{e}"))?;
    }
    let doc = StoreFile {
        targets: &targets.targets,
        next_id: targets.next_id,
        version: STORE_VERSION,
    };
    let text = serde_json::to_string_pretty(&doc).map_err(|e| format!("目标表序列化失败：{e}"))?;
    fs::write(&path, text).map_err(|e| format!("目标表写盘失败：{e}"))?;
    Ok(())
}

impl Default for BotHost {
    fn default() -> Self {
        Self::new()
    }
}

impl BotHost {
    /// 新建宿主（只解析数据目录，不读配置、不启动线程、不碰目标表文件）。
    #[must_use]
    pub fn new() -> Self {
        let data_dir = resolve_data_dir();
        Self {
            engine: Arc::new(Mutex::new(None)),
            state: Arc::new(Mutex::new(HostState::default())),
            net: Arc::new(Mutex::new(NetMonitor::new(data_dir.clone()))),
            net_targets: Arc::new(Mutex::new(None)),
            net_last_ms: Arc::new(Mutex::new(HashMap::new())),
            data_dir,
        }
    }

    fn log(&self, level: &str, message: impl Into<String>) {
        lock(&self.state).push_log(level, message);
    }

    /// 当前状态快照。`stopped` 的口径：引擎自停，或已有会话但 `running`
    /// 已落（用户点了停止 / 边信道停机）；从未启动过则为 `false`。
    #[must_use]
    pub fn status(&self) -> BotStatus {
        // 只读缓存，不碰引擎锁（原因见 `HostState` 的字段注释）。
        let st = lock(&self.state);
        BotStatus {
            running: st.running,
            paused: st.paused,
            stopped: st.engine_stopped || (st.active_scenario.is_some() && !st.running),
            active_scenario: st.active_scenario.clone(),
            matches_done: st.matches_done,
            key_matches: st.key_matches,
            skipped_matches: st.skipped_matches,
            last_action: st.last_action.clone(),
            last_error: st.last_error.clone(),
        }
    }

    /// 启动：读 `data/config.json`（损坏时 `load_from` 已改名 `.bad` 留档，
    /// 本次用默认配置继续跑，不把启动挡死）→ 注册全部场景 →
    /// `set_active(scenario_id)` → `reset_session` → 起后台线程。
    /// 已在跑时返回当前状态，不重启。
    pub fn start(&self, scenario_id: &str) -> Result<BotStatus, String> {
        if find_module(scenario_id).is_none() {
            return Err(format!("未注册的场景 id：{scenario_id}"));
        }
        let already_running = lock(&self.state).running;
        if already_running {
            return Ok(self.status());
        }
        {
            let mut st = lock(&self.state);
            // 回收上一轮残留的已结束 worker；还在退出的直接报错，不并行起两个线程。
            if let Some(handle) = st.worker.take() {
                if handle.is_finished() {
                    let _ = handle.join();
                } else {
                    st.worker = Some(handle);
                    return Err("上一后台线程仍在退出，请稍后再试".to_string());
                }
            }
        }
        let cfg_path = config_path(&self.data_dir);
        let cfg = match AppConfig::load_from(&cfg_path, false) {
            Ok(c) => c,
            Err(e) => {
                self.log(
                    "warn",
                    format!("config.json 损坏，已改名 .bad 留档，本次用默认配置启动：{e}"),
                );
                AppConfig::default()
            }
        };
        if cfg.load_failed {
            self.log(
                "warn",
                "config.json 读取失败（可能被锁），本次用默认配置启动",
            );
        }
        let mut engine = BotEngine::new(cfg);
        for scenario in all_scenarios() {
            engine.register(scenario);
        }
        if !engine.set_active(scenario_id) {
            return Err(format!("场景 {scenario_id} 已注册但切换失败"));
        }
        engine.reset_session();
        *lock(&self.engine) = Some(engine);
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut st = lock(&self.state);
            st.stop = Arc::clone(&stop);
            st.running = true;
            st.paused = false;
            st.engine_stopped = false;
            st.active_scenario = Some(scenario_id.to_string());
            st.matches_done = 0;
            st.key_matches = 0;
            st.skipped_matches = 0;
            st.last_action = None;
            st.last_error = None;
            st.push_log("info", format!("启动场景 {scenario_id}"));
        }
        let engine = Arc::clone(&self.engine);
        let state = Arc::clone(&self.state);
        let data_dir = self.data_dir.clone();
        let handle = thread::spawn(move || worker_loop(engine, state, stop, data_dir));
        lock(&self.state).worker = Some(handle);
        Ok(self.status())
    }

    /// 停止：置停止标志 → 最多等 2 秒 join 线程（超时则放弃 join 但标记已停，
    /// 线程靠停止标志自行退出）。未在跑时直接返回当前状态。
    pub fn stop(&self) -> BotStatus {
        let running = lock(&self.state).running;
        if !running {
            return self.status();
        }
        let handle = {
            let mut st = lock(&self.state);
            st.stop.store(true, Ordering::Relaxed);
            st.worker.take()
        };
        if let Some(handle) = handle {
            let deadline = std::time::Instant::now() + STOP_JOIN_TIMEOUT;
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                let mut st = lock(&self.state);
                st.worker = Some(handle);
                st.push_log("warn", "后台线程 2 秒内未退出，已标记停止，线程将自行退出");
            }
        }
        {
            let mut st = lock(&self.state);
            st.running = false;
            st.push_log("info", "已停止");
        }
        self.status()
    }

    /// 暂停（仅运行中有效；未在跑时直接返回当前状态）。
    pub fn pause(&self) -> BotStatus {
        let running = lock(&self.state).running;
        if running {
            if let Some(e) = lock(&self.engine).as_mut() {
                e.set_paused(true);
            }
            lock(&self.state).paused = true;
            self.log("info", "已暂停");
        }
        self.status()
    }

    /// 恢复（仅运行中有效；未在跑时直接返回当前状态）。
    pub fn resume(&self) -> BotStatus {
        let running = lock(&self.state).running;
        if running {
            if let Some(e) = lock(&self.engine).as_mut() {
                e.set_paused(false);
            }
            lock(&self.state).paused = false;
            self.log("info", "已恢复");
        }
        self.status()
    }

    /// 单步：仅暂停中有效，下一轮 `tick` 跑一次决策后自动回到暂停
    ///（`BotEngine::request_step` 的语义；Linux 降级循环里无真帧可跑，
    /// 请求会被记下但无实际动作，不假装执行过）。
    pub fn step_once(&self) -> BotStatus {
        let running = lock(&self.state).running;
        if running {
            let paused = lock(&self.engine)
                .as_ref()
                .is_some_and(BotEngine::is_paused);
            if paused {
                if let Some(e) = lock(&self.engine).as_mut() {
                    e.request_step();
                }
                self.log("info", "单步执行");
            }
        }
        self.status()
    }

    /// 切场景（运行中或已停机但引擎还在时均可；未启动过则报错）。
    pub fn switch_scenario(&self, scenario_id: &str) -> Result<BotStatus, String> {
        if find_module(scenario_id).is_none() {
            return Err(format!("未注册的场景 id：{scenario_id}"));
        }
        let from = {
            let mut guard = lock(&self.engine);
            let Some(e) = guard.as_mut() else {
                return Err("尚未启动，请先启动".to_string());
            };
            let from = e.active_scenario_id().map(str::to_string);
            if !e.set_active(scenario_id) {
                return Err(format!("场景 {scenario_id} 已注册但切换失败"));
            }
            from
        };
        {
            // 切场景会重置会话计数，缓存跟着清，别让首页继续显示旧数字。
            let mut st = lock(&self.state);
            st.active_scenario = Some(scenario_id.to_string());
            st.matches_done = 0;
            st.key_matches = 0;
            st.skipped_matches = 0;
        }
        self.log(
            "info",
            format!(
                "切换场景：{} → {scenario_id}",
                from.as_deref().unwrap_or("无")
            ),
        );
        Ok(self.status())
    }

    /// 每日统计：读 `data/daily-stats.json`，文件缺失或损坏时
    /// `DailyStatsStore` 从零开始，返回全零 7 天，不报错。
    /// 日期键按本机时区取（见 `local_utc_offset_secs`）。
    #[must_use]
    pub fn daily_stats(&self) -> DailyStatsDto {
        let path = daily_stats_path(&self.data_dir);
        let offset = local_utc_offset_secs();
        let store = DailyStatsStore::new(&path).with_utc_offset(offset);
        let today = CalDate::from_system_time(SystemTime::now(), offset);
        let recent = store.get_recent(today, 7);
        let mut week_total_matches = 0;
        let mut week_total_seconds = 0.0;
        let days = recent
            .iter()
            .enumerate()
            .map(|(i, d)| {
                week_total_matches += d.matches;
                week_total_seconds += d.seconds;
                let date = today.add_days(i as i64 - 6);
                DayDto {
                    date: date.key(),
                    label: weekday_label(date).to_string(),
                    matches: d.matches,
                    key_matches: d.key_matches,
                    minutes: d.seconds / 60.0,
                }
            })
            .collect();
        DailyStatsDto {
            days,
            week_total_matches,
            week_total_minutes: week_total_seconds / 60.0,
            last_mode: store.last_mode().to_string(),
        }
    }

    /// 配置原样 JSON（PascalCase，与 `AppConfig` 的落盘形状一致）。
    /// 文件缺失返回默认配置；损坏时 `load_from` 已改名 `.bad` 留档，
    /// 返回默认配置（并记一条 warn 日志）。
    #[must_use]
    pub fn config_json(&self) -> serde_json::Value {
        let path = config_path(&self.data_dir);
        match AppConfig::load_from(&path, false) {
            Ok(cfg) => serde_json::to_value(cfg).unwrap_or(serde_json::Value::Null),
            Err(e) => {
                self.log(
                    "warn",
                    format!("config.json 损坏，已改名 .bad 留档，返回默认配置：{e}"),
                );
                serde_json::to_value(AppConfig::default()).unwrap_or(serde_json::Value::Null)
            }
        }
    }

    /// 写回配置：`AppConfig::from_json` 校验（含迁移）后写盘。
    /// 入参须是 `get_config` 返回的那种 PascalCase `AppConfig` JSON；
    /// 写坏旧文件前先备份为 `config.json.bak`。
    /// 注意：运行中的会话继续用启动时的旧配置，改配置后需重启挂机才生效。
    pub fn save_config(&self, config: serde_json::Value) -> Result<(), String> {
        let text = serde_json::to_string(&config).map_err(|e| format!("配置序列化失败：{e}"))?;
        let cfg = AppConfig::from_json(&text).map_err(|e| format!("配置校验失败：{e}"))?;
        let path = config_path(&self.data_dir);
        if path.exists() {
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            fs::copy(&path, &bak).map_err(|e| format!("备份旧配置失败：{e}"))?;
        }
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        self.log("info", "配置已保存");
        Ok(())
    }

    /// 运行日志：环形缓冲倒序取 `limit` 条（最新在前）。
    #[must_use]
    pub fn logs(&self, limit: usize) -> Vec<LogEntry> {
        lock(&self.state)
            .logs
            .iter()
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }

    // -- M4 网络 -----------------------------------------------------------

    /// 目标表懒加载（首次调用时 `TargetStore::open`：文件不存在则播种
    /// 155 条服务器 + 5 个验证域并写盘）。返回一份快照。
    fn ensure_net_targets(&self) -> Result<Vec<ProbeTarget>, String> {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        Ok(guard.as_ref().expect("刚填入的目标表").targets.clone())
    }

    /// 改目标表：先保证已加载，改完写盘，返回改动后的快照。
    fn update_net_targets<F>(&self, f: F) -> Result<Vec<ProbeTarget>, String>
    where
        F: FnOnce(&mut NetTargets) -> Result<(), String>,
    {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        let current = guard.as_mut().expect("刚填入的目标表");
        f(current)?;
        save_net_targets(&self.data_dir, current)?;
        Ok(current.targets.clone())
    }

    /// 批量测速：目标表全部目标分批并行（每批 16 个，超时 1500ms，
    /// 与 `NetMonitor` 的单目标口径一致），失败记 -1，不抛错。
    pub fn measure_all(&self) -> Result<Vec<TargetResult>, String> {
        let targets = self.ensure_net_targets()?;
        let results: Vec<TargetResult> = thread::scope(|s| {
            let mut out = Vec::with_capacity(targets.len());
            for chunk in targets.chunks(16) {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|t| {
                        s.spawn(|| TargetResult {
                            id: t.id,
                            ms: measure_target(t),
                        })
                    })
                    .collect();
                for (i, h) in handles.into_iter().enumerate() {
                    let id = chunk[i].id;
                    out.push(h.join().unwrap_or(TargetResult { id, ms: -1 }));
                }
            }
            out
        });
        // 结果留着给目标表显示：v1 的「最近延迟」列是一次测速后就地改行内存值，
        // 这里照样放内存，监控跑起来时由监控的实时值覆盖。
        {
            let mut map = lock(&self.net_last_ms);
            map.clear();
            for r in &results {
                map.insert(r.id, r.ms);
            }
        }
        Ok(results)
    }

    /// 目标表清单；`last_ms` 优先取监控实时值，监控停着时用最近一次批量测速
    /// 的结果，从没测过才是 -1。
    #[must_use]
    pub fn net_target_list(&self) -> Vec<TargetDto> {
        let targets = match self.ensure_net_targets() {
            Ok(t) => t,
            Err(e) => {
                // 目标表读不出来时不能装作「没有目标」：记一条日志，
                // 前端至少能在日志页看到原因。
                self.log("warn", format!("目标表读取失败：{e}"));
                return Vec::new();
            }
        };
        self.log("info", format!("目标表 {} 条", targets.len()));
        let measured = lock(&self.net_last_ms).clone();
        let net = lock(&self.net);
        let monitoring = net.monitoring();
        targets
            .iter()
            .map(|t| {
                let last_ms = if monitoring {
                    net.stats_for(t.id).current
                } else {
                    measured.get(&t.id).copied().unwrap_or(-1)
                };
                target_dto(t, last_ms)
            })
            .collect()
    }

    /// 新增目标并写盘。`label` 为空时用 `ip:port` 补；`kind` 非法时报错；
    /// `port` 为 0 时按类型补默认（game 5735，其余 443）。
    pub fn add_net_target(&self, input: NewTarget) -> Result<TargetDto, String> {
        let kind = match input.kind.as_str() {
            "game" => TargetKind::Game,
            "update" => TargetKind::Update,
            "candidate" => TargetKind::Candidate,
            "domain" => TargetKind::Domain,
            "manual" => TargetKind::Manual,
            other => {
                return Err(format!(
                    "未知的目标类型：{other}，应为 game/update/candidate/domain/manual"
                ));
            }
        };
        let host_part = input.ip.trim().to_string();
        if host_part.is_empty() {
            return Err("IP 或域名不能为空".to_string());
        }
        let port = if input.port == 0 {
            if kind == TargetKind::Game {
                5735
            } else {
                443
            }
        } else {
            input.port
        };
        // 域名目标：`domain` 记域名、`ip` 留空（与 `TargetStore::add` 的口径一致）；
        // 其余类型必须是合法 IP（域名请用 kind=domain）。
        let (domain, ip) = if kind == TargetKind::Domain {
            (Some(host_part.clone()), String::new())
        } else {
            if host_part.parse::<IpAddr>().is_err() {
                return Err(format!(
                    "IP 格式不正确：{host_part}（域名请用 kind=domain）"
                ));
            }
            (None, host_part.clone())
        };
        let label = if input.label.trim().is_empty() {
            format!("{host_part}:{port}")
        } else {
            input.label.trim().to_string()
        };
        let use_icmp = input.use_icmp;
        let mut added: Option<TargetDto> = None;
        self.update_net_targets(|store| {
            let t = ProbeTarget {
                id: store.next_id,
                label,
                kind,
                country: String::new(),
                region: String::new(),
                domain,
                ip,
                port,
                use_icmp,
                monitor: false,
            };
            store.next_id += 1;
            store.targets.push(t.clone());
            added = Some(target_dto(&t, -1));
            Ok(())
        })?;
        Ok(added.expect("刚加入的目标"))
    }

    /// 按 id 删除目标并写盘；不存在时报错。
    pub fn remove_net_target(&self, id: u32) -> Result<(), String> {
        self.update_net_targets(|store| {
            let before = store.targets.len();
            store.targets.retain(|t| t.id != id);
            if store.targets.len() == before {
                return Err(format!("目标不存在：{id}"));
            }
            Ok(())
        })?;
        Ok(())
    }

    /// 改目标的 monitor 标志并写盘；不存在时报错。
    pub fn set_net_monitor_flag(&self, id: u32, on: bool) -> Result<(), String> {
        self.update_net_targets(|store| {
            let Some(t) = store.targets.iter_mut().find(|t| t.id == id) else {
                return Err(format!("目标不存在：{id}"));
            };
            t.monitor = on;
            Ok(())
        })?;
        Ok(())
    }

    /// 启动实时监控（用目标表中 monitor=true 的目标；`NetMonitor::start`
    /// 内部再按 monitor 标志过滤一次）。已在运行时只记一条日志，不报错。
    pub fn start_net_monitor(&self, csv: bool) -> Result<(), String> {
        if lock(&self.net).monitoring() {
            self.log("info", "网络监控已在运行");
            return Ok(());
        }
        let targets = self.ensure_net_targets()?;
        lock(&self.net).start(targets, csv);
        self.log("info", "网络监控已启动");
        Ok(())
    }

    /// 停止实时监控（未在跑时也是 Ok，幂等）。
    pub fn stop_net_monitor(&self) -> Result<(), String> {
        lock(&self.net).stop();
        self.log("info", "网络监控已停止");
        Ok(())
    }

    /// 对局小结：`NetMonitor` 目前没有对局小结存储（小结需抓包驱动的
    /// 会话跟踪，Windows-only），返回空数组，不编造。
    #[must_use]
    pub fn recent_matches(&self) -> Vec<MatchSummaryDto> {
        Vec::new()
    }

    /// 强制 P2P 状态（实读规则，不读配置）。
    #[must_use]
    pub fn p2p_status(&self) -> P2pStatus {
        P2pStatus {
            enabled: v2_net::p2p_enabled(),
            tcp_enabled: v2_net::p2p_tcp_enabled(),
            diagnose: v2_net::p2p_diagnose(),
        }
    }

    /// 启用强制 P2P（Linux 上 v2-net 返回「仅 Windows」错误）。
    pub fn p2p_enable(&self, exe_path: &str, tcp_too: bool) -> Result<String, String> {
        v2_net::p2p_enable(exe_path, tcp_too).map_err(|e| e.to_string())
    }

    /// 关闭强制 P2P（Linux 上 v2-net 返回「仅 Windows」错误）。
    pub fn p2p_disable(&self) -> Result<String, String> {
        v2_net::p2p_disable().map_err(|e| e.to_string())
    }
}

/// 目标表懒加载的公共一步：空时 `TargetStore::open`（加载/播种/写盘）。
fn load_net_targets_if_needed(
    data_dir: &Path,
    guard: &mut MutexGuard<'_, Option<NetTargets>>,
) -> Result<(), String> {
    if guard.is_none() {
        let store = TargetStore::open(data_dir).map_err(|e| format!("目标表加载失败：{e}"))?;
        let next_id = store
            .targets()
            .iter()
            .map(|t| t.id)
            .max()
            .map_or(1, |m| m + 1);
        **guard = Some(NetTargets {
            targets: store.targets().to_vec(),
            next_id,
        });
    }
    Ok(())
}

/// 测一个目标（与 `NetMonitor` 的单目标口径一致：域名先解析逐 IP 测，
/// 取首个成功值；ICMP 目标走回显、其余走 TCP 建连；超时 1500ms；失败 -1）。
fn measure_target(t: &ProbeTarget) -> i32 {
    let method = if t.use_icmp {
        ProbeMethod::Icmp
    } else {
        ProbeMethod::Tcp(t.port)
    };
    let timeout = Duration::from_millis(1500);
    let ips: Vec<IpAddr> = match &t.domain {
        Some(d) => resolve_domain(d),
        None => {
            t.ip.parse::<IpAddr>()
                .map_or_else(|_| Vec::new(), |ip| vec![ip])
        }
    };
    for ip in &ips {
        let ms = measure(*ip, method, timeout);
        if ms >= 0 {
            return ms;
        }
    }
    -1
}

/// `ProbeTarget` → `TargetDto`（`kind` 转成前端约定的字符串）。
fn target_dto(t: &ProbeTarget, last_ms: i32) -> TargetDto {
    TargetDto {
        id: t.id,
        label: t.label.clone(),
        kind: t.kind.as_str().to_string(),
        country: t.country.clone(),
        region: t.region.clone(),
        ip: t.ip.clone(),
        port: t.port,
        use_icmp: t.use_icmp,
        monitor: t.monitor,
        last_ms,
    }
}

/// `net_status` 的核心逻辑（无 State，可单测）：目标表 + 监控快照 +
/// 已测计数拼成 `NetStatus`。诚实红线：未知一律 -1/空串/false，不造假。
fn net_status_inner(host: &BotHost) -> NetStatus {
    let targets = match host.ensure_net_targets() {
        Ok(t) => t,
        Err(e) => {
            return NetStatus {
                reason: e,
                ..NetStatus::default()
            };
        }
    };
    // 目标表总数只计服务器行：播种为 155 条服务器 + 5 个 GitHub 验证域
    //（`TargetStore::open` 的口径，见 v2-net `store.rs`），验证域不是服务器。
    let servers_total = targets
        .iter()
        .filter(|t| t.kind != TargetKind::Domain)
        .count() as u32;
    let (monitoring, snap, tested) = {
        let net = lock(&host.net);
        let monitoring = net.monitoring();
        let snap = net.latest_snapshot();
        // 已测数：批量测量记的数，与监控轮次里已出结果的目标数，取大者。
        let hit = targets
            .iter()
            .filter(|t| {
                let s = net.stats_for(t.id);
                s.ok + s.fail > 0
            })
            .count() as u32;
        (monitoring, snap, hit)
    };
    // 已测数只数服务器行：批量测速会把 5 个 GitHub 验证域一起测掉，
    // 若照结果条数报会出现「已测 160 / 共 155」这种自相矛盾的数。
    let measured_servers = {
        let map = lock(&host.net_last_ms);
        targets
            .iter()
            .filter(|t| t.kind != TargetKind::Domain && map.contains_key(&t.id))
            .count() as u32
    };
    let tested = tested.max(measured_servers);
    let connected = monitoring && (snap.delay_ms >= 0 || snap.server_rtt_ms >= 0);
    let reason = if connected {
        let remote = if snap.remote.is_empty() || snap.remote == "—" {
            snap.server_label.clone()
        } else {
            snap.remote.clone()
        };
        let region = if snap.region.is_empty() {
            "未知区域".to_string()
        } else {
            snap.region.clone()
        };
        if remote.is_empty() {
            "已连接".to_string()
        } else {
            format!("已连接：{remote}（{region}）")
        }
    } else if monitoring {
        "测量中".to_string()
    } else if tested > 0 {
        format!("监控未启动（最近一次测速已测 {tested} 个目标，游戏内抓包仅 Windows）")
    } else {
        "监控未启动".to_string()
    };
    NetStatus {
        connected,
        reason,
        servers_total,
        servers_tested: tested,
        monitoring,
        delay_ms: snap.delay_ms,
        delay_source: snap.delay_source.clone(),
        loss_pct: snap.loss_pct,
        remote: snap.remote.clone(),
        region: snap.region.clone(),
        mode: snap.mode.clone(),
        jitter_ms: snap.jitter_ms,
        up_pps: snap.up_pps,
        down_pps: snap.down_pps,
        up_kbps: snap.up_kbps,
        down_kbps: snap.down_kbps,
        peers: snap.peers,
        stun_rtt_ms: snap.stun_rtt_ms,
        via_relay: snap.via_relay,
        server_rtt_ms: snap.server_rtt_ms,
        server_label: snap.server_label.clone(),
        // 格数优先取实测延迟换算的 `bars_estimate`，没有再退到服务器 RTT 换算的 `est_bars`。
        bars: if snap.bars_estimate >= 0.0 {
            snap.bars_estimate
        } else {
            snap.est_bars
        },
        ping_status: snap.ping_status.clone(),
        tcping_ms: snap.tcping_ms,
        direction: snap.direction.clone(),
        speed_tests: snap.speed_tests.clone(),
        note: snap.note.clone(),
        curve: snap.curve.clone(),
        recent_matches: Vec::new(),
    }
}

/// 星期简称：`CalDate` 的 unix 天数 0 = 1970-01-01 周四。
fn weekday_label(date: CalDate) -> &'static str {
    let idx = (date.to_unix_days() + 4).rem_euclid(7);
    WEEKDAY_LABELS[idx as usize]
}

/// 把一次 `poll_side_channels` 的结果落到宿主状态（记日志 / 更新 `last_error`）。
fn apply_side_channel(st: &mut HostState, outcome: &SideChannelOutcome) {
    if outcome.stop_requested {
        st.push_log("info", "场景请求停止");
    }
    if let Some(id) = &outcome.handoff_switched {
        st.push_log("info", format!("接力：切换到场景 {id}"));
    }
    if let Some(id) = &outcome.handoff_unknown {
        st.note_error(format!("接力目标 {id} 未注册，已忽略"));
    }
    if outcome.restart_requested {
        // 真重启是 Windows 进程操作，v2 尚未接入：引擎已按失败回调场景，
        // 这里只如实记错误，不假装重启成功。
        #[cfg(target_os = "windows")]
        st.note_error("重启游戏尚未接入（v2 未实现进程重启），已按失败回调场景".to_string());
        #[cfg(not(target_os = "windows"))]
        st.note_error("重启游戏仅支持 Windows".to_string());
    }
}

/// 后台线程退出时的收尾：只有当前代的线程才能落 `running=false`
///（`stop` 的 Arc 身份区分新旧会话，防止已超时的旧线程把新会话的状态抹掉）。
fn finish_worker(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>) {
    let mut st = lock(state);
    if Arc::ptr_eq(&st.stop, stop) {
        st.running = false;
    }
}

/// 后台线程入口：Windows 走真机循环，Linux 走降级循环。
/// 降级循环本身不分平台（Windows 上外设装配失败时也退到它），
/// 只是失败原因不同：Linux 是捕获不可用，Windows 是装配中某步失败。
fn worker_loop(
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
) {
    // Linux 降级循环不需要模型目录（Windows 真机循环才用它找 models）。
    #[cfg(not(target_os = "windows"))]
    drop(data_dir);
    #[cfg(target_os = "windows")]
    return worker_loop_windows(engine, state, stop, data_dir);
    #[cfg(not(target_os = "windows"))]
    {
        // 先调一次 `open_capturer(0)` 拿到 Linux 上真实的失败原因。
        let reason = {
            let guard = lock(&engine);
            match guard.as_ref() {
                Some(e) => match e.open_capturer(0) {
                    Ok(_) => "捕获器意外可用，但本机无手柄/视觉管线，降级为空转".to_string(),
                    Err(err) => err.to_string(),
                },
                None => return,
            }
        };
        worker_loop_degraded(engine, state, stop, reason);
    }
}

/// 降级循环（Linux 常态；Windows 外设装配失败时的退路）：
/// 捕获/手柄不可用是已知事实，不伪造动作、不 panic。
/// `reason` 已记进 `last_error`；之后每 200ms 只轮询边信道
///（无观测时场景不会置位），`bot_status` 如实报 `running=true` 但
/// `last_error` 非空。
fn worker_loop_degraded(
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    reason: String,
) {
    lock(&state).note_error(reason);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let (outcome, stopped, paused) = {
            let mut guard = lock(&engine);
            let Some(e) = guard.as_mut() else {
                break;
            };
            let outcome = e.poll_side_channels();
            (outcome, e.is_stopped(), e.is_paused())
        };
        {
            let mut st = lock(&state);
            st.paused = paused;
            st.engine_stopped = stopped;
            apply_side_channel(&mut st, &outcome);
        }
        if stopped {
            break;
        }
        thread::sleep(TICK_INTERVAL);
    }
    finish_worker(&state, &stop);
}

/// Windows 真机循环：装配捕获器 + 视觉管线 + 手柄共享内存后，
/// 每轮调 `run_step`（200ms 节拍）再调 `poll_side_channels`。
/// 任一步装配失败 → 记错误后退到降级循环（与 Linux 同款空转，不崩）。
#[cfg(target_os = "windows")]
fn worker_loop_windows(
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
) {
    use v2_vision::{Capturer, Vision};

    // onnxruntime.dll 必须在第一次建 ort 会话前定好路径（load-dynamic）。
    let _ = setup_ort_dylib();

    // 模型目录：配置里 `VisionSidecar.ModelsDir` 优先，否则按安装/开发布局找。
    let (models_dir, ep) = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        let cfg = e.config();
        let models = resolve_models_dir(&cfg.vision_sidecar.models_dir, &data_dir);
        (models, cfg.vision_sidecar.ep.clone())
    };
    let mut capturer: Box<dyn Capturer> = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        match e.open_capturer(0) {
            Ok(c) => c,
            Err(err) => {
                let reason = err.to_string();
                drop(guard);
                return worker_loop_degraded(engine, state, stop, reason);
            }
        }
    };
    let mut vision: Vision = match BotEngine::load_vision(&models_dir, &ep) {
        Ok(v) => v,
        Err(err) => {
            return worker_loop_degraded(engine, state, stop, err.to_string());
        }
    };
    let mut mapping = match PadSharedMapping::create_or_open_default() {
        Ok(m) => m,
        Err(err) => {
            return worker_loop_degraded(
                engine,
                state,
                stop,
                format!("手柄共享内存打开失败：{err}"),
            );
        }
    };
    let mut pad = mapping.writer();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let (action_desc, error_desc, outcome, stopped, counters) = {
            let mut guard = lock(&engine);
            let Some(e) = guard.as_mut() else {
                break;
            };
            let (action_desc, error_desc) = match e.run_step(&mut *capturer, &mut vision, &mut pad)
            {
                Ok(action) => (Some(format!("{action:?}")), None),
                Err(err) => (None, Some(err.to_string())),
            };
            let outcome = e.poll_side_channels();
            // 计数在持锁时取一份，出了锁立刻写回 state，状态查询就不用再抢锁。
            let counters = (
                e.matches_done(),
                e.key_matches(),
                e.skipped_matches(),
                e.is_paused(),
                e.is_stopped(),
            );
            (action_desc, error_desc, outcome, e.is_stopped(), counters)
        };
        let had_error = error_desc.is_some();
        {
            let mut st = lock(&state);
            if let Some(action) = action_desc {
                st.last_action = Some(action);
                st.last_error = None;
            }
            if let Some(err) = error_desc {
                st.note_error(err);
            }
            st.matches_done = counters.0;
            st.key_matches = counters.1;
            st.skipped_matches = counters.2;
            st.paused = counters.3;
            st.engine_stopped = counters.4;
            apply_side_channel(&mut st, &outcome);
        }
        if stopped {
            break;
        }
        // 成功时 `run_step` 自带 200ms 取帧超时做节拍，不再补睡；
        // 报错时退避一拍再继续。
        if had_error {
            thread::sleep(TICK_INTERVAL);
        }
    }
    finish_worker(&state, &stop);
}

// ---------------------------------------------------------------------------
// Tauri 命令（命令名与参数名与前端约定一字不差；错误一律返回 String）
// ---------------------------------------------------------------------------

/// 模块清单（`id / display_name / summary / handoff_eligible`）。
#[tauri::command(rename_all = "snake_case")]
pub fn list_modules() -> Vec<ModuleDto> {
    MODULES
        .iter()
        .map(|m| ModuleDto {
            id: m.id,
            display_name: m.display_name,
            summary: m.summary,
            handoff_eligible: m.handoff_eligible,
        })
        .collect()
}

/// 启动指定场景；id 不在注册表返回 `Err`；已在跑返回当前状态。
///
/// 这几个命令改成 async + `spawn_blocking`：同步命令跑在窗口消息线程上，
/// 而 `start/stop/pause/resume/step_once/switch_scenario` 都要等引擎锁
///（`run_step` 持锁一整拍，常 1 秒以上，`stop` 还会 join 最多 2 秒），
/// 真机实测挂机一开窗口就「未响应」。丢到阻塞线程池后消息循环不再被挡。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_start(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.start(&scenario_id)).await
}

/// 停止挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_stop(app: AppHandle) -> BotStatus {
    run_blocking(app, BotHost::stop).await
}

/// 暂停挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_pause(app: AppHandle) -> BotStatus {
    run_blocking(app, BotHost::pause).await
}

/// 从暂停恢复。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_resume(app: AppHandle) -> BotStatus {
    run_blocking(app, BotHost::resume).await
}

/// 暂停中单步执行一拍。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_step_once(app: AppHandle) -> BotStatus {
    run_blocking(app, BotHost::step_once).await
}

/// 切换当前场景；id 不在注册表或尚未启动返回 `Err`。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_switch_scenario(
    app: AppHandle,
    scenario_id: String,
) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.switch_scenario(&scenario_id)).await
}

/// 在阻塞线程池里跑一段要等锁/等线程的宿主操作，避免挡住 webview 的消息循环。
async fn run_blocking<T, F>(app: AppHandle, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce(&BotHost) -> T + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        f(host.inner())
    })
    .await
    .expect("阻塞任务 panic")
}

/// 当前挂机状态。
#[tauri::command(rename_all = "snake_case")]
pub fn bot_status(host: State<'_, BotHost>) -> BotStatus {
    host.status()
}

/// 每日统计（最近 7 天；文件缺失或损坏返回全零 7 天，不报错）。
#[tauri::command(rename_all = "snake_case")]
pub fn get_daily_stats(host: State<'_, BotHost>) -> DailyStatsDto {
    host.daily_stats()
}

/// 配置原样 JSON（`AppConfig` PascalCase）。
#[tauri::command(rename_all = "snake_case")]
pub fn get_config(host: State<'_, BotHost>) -> serde_json::Value {
    host.config_json()
}

/// 写回配置（先校验、备份旧文件为 `config.json.bak` 再写盘）。
#[tauri::command(rename_all = "snake_case")]
pub fn set_config(host: State<'_, BotHost>, config: serde_json::Value) -> Result<(), String> {
    host.save_config(config)
}

/// 运行日志（环形缓冲倒序取 `limit` 条，最新在前）。
#[tauri::command(rename_all = "snake_case")]
pub fn get_logs(host: State<'_, BotHost>, limit: usize) -> Vec<LogEntry> {
    host.logs(limit)
}

/// 联网状态（M4：`NetMonitor` 真实快照，未知一律 -1/空串/false）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_status(host: State<'_, BotHost>) -> NetStatus {
    net_status_inner(&host)
}

/// 批量测速：目标表全部目标分批并行测一次，失败记 -1；测完更新已测计数。
/// async：160 个目标要跑十几秒，同步执行会把窗口卡死。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_measure_all(app: AppHandle) -> Result<Vec<TargetResult>, String> {
    run_blocking(app, BotHost::measure_all).await
}

/// 目标表清单（`last_ms` 只在监控运行时取实时统计，否则为 -1）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_targets(host: State<'_, BotHost>) -> Vec<TargetDto> {
    host.net_target_list()
}

/// 新增目标并写盘（`label` 为空时用 `ip:port` 补；`kind` 非法时返回中文错误）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_add_target(host: State<'_, BotHost>, input: NewTarget) -> Result<TargetDto, String> {
    host.add_net_target(input)
}

/// 按 id 删除目标并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub fn net_remove_target(host: State<'_, BotHost>, id: u32) -> Result<(), String> {
    host.remove_net_target(id)
}

/// 改目标的 monitor 标志并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub fn net_set_monitor(host: State<'_, BotHost>, id: u32, on: bool) -> Result<(), String> {
    host.set_net_monitor_flag(id, on)
}

/// 启动实时监控（用目标表中 monitor=true 的目标；已在运行时只记日志，不报错）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_start_monitor(host: State<'_, BotHost>, csv: bool) -> Result<(), String> {
    host.start_net_monitor(csv)
}

/// 停止实时监控（未在跑时也是 Ok，幂等）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_stop_monitor(host: State<'_, BotHost>) -> Result<(), String> {
    host.stop_net_monitor()
}

/// 对局小结：`NetMonitor` 目前没有对局小结存储，返回空数组（不编造）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_recent_matches(host: State<'_, BotHost>) -> Vec<MatchSummaryDto> {
    host.recent_matches()
}

/// 强制 P2P 状态（实读规则，不读配置）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_p2p_status(host: State<'_, BotHost>) -> P2pStatus {
    host.p2p_status()
}

/// 启用强制 P2P（Linux 上返回中文「仅 Windows」错误）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_p2p_enable(
    host: State<'_, BotHost>,
    exe_path: String,
    tcp_too: bool,
) -> Result<String, String> {
    host.p2p_enable(&exe_path, tcp_too)
}

/// 关闭强制 P2P（Linux 上返回中文「仅 Windows」错误）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_p2p_disable(host: State<'_, BotHost>) -> Result<String, String> {
    host.p2p_disable()
}

/// 游戏内覆盖层窗口（label `net-overlay`）的显示/隐藏；显示时鼠标穿透。
#[tauri::command(rename_all = "snake_case")]
pub fn net_overlay_set_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let Some(window) = app.get_webview_window("net-overlay") else {
        return Err("覆盖层窗口不存在（net-overlay 未创建）".to_string());
    };
    if visible {
        window.show().map_err(|e| format!("显示覆盖层失败：{e}"))?;
        let _ = window.set_ignore_cursor_events(true);
    } else {
        window.hide().map_err(|e| format!("隐藏覆盖层失败：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_modules_matches_registry() {
        let modules = list_modules();
        assert_eq!(modules.len(), 5);
        assert_eq!(modules[0].id, "intl");
        assert_eq!(modules[1].id, "intlweekly");
        assert_eq!(modules[2].id, "intlladder");
        assert_eq!(modules[3].id, "intlstudbuy");
        assert_eq!(modules[4].id, "intlstudtrain");
        assert!(modules[0].handoff_eligible);
        assert!(!modules[1].handoff_eligible);
        // snake_case 序列化：display_name / handoff_eligible（与前端一致）。
        let json = serde_json::to_value(modules[0]).unwrap();
        assert_eq!(json["display_name"], "我的联赛");
        assert_eq!(json["handoff_eligible"], true);
    }

    #[test]
    fn weekday_label_known_dates() {
        // 2026-12-04 是周五（与 v2-core 的 CalDate 单测同一基准）。
        let friday = CalDate {
            year: 2026,
            month: 12,
            day: 4,
        };
        assert_eq!(weekday_label(friday), "周五");
        assert_eq!(weekday_label(friday.add_days(-1)), "周四");
        assert_eq!(weekday_label(friday.add_days(2)), "周日");
        assert_eq!(
            weekday_label(CalDate {
                year: 1970,
                month: 1,
                day: 1
            }),
            "周四"
        );
    }

    #[test]
    fn bot_status_shape_is_snake_case() {
        let host = BotHost::new();
        let status = host.status();
        assert!(!status.running);
        assert!(!status.stopped);
        assert_eq!(status.active_scenario, None);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["active_scenario"], serde_json::Value::Null);
        assert_eq!(json["matches_done"], 0);
        assert_eq!(json["last_error"], serde_json::Value::Null);
    }

    #[test]
    fn start_stop_cycle_on_linux_is_degraded_but_honest() {
        let host = BotHost::new();
        // 未知 id 拒绝。
        assert!(host.start("nope").is_err());
        // 未启动时 pause/resume/stop 都是无操作，只返回当前状态。
        assert!(!host.pause().running);
        assert!(!host.resume().running);
        assert!(!host.stop().running);
        assert!(host.switch_scenario("intl").is_err());

        let started = host.start("intl").unwrap();
        assert!(started.running);
        assert!(!started.stopped);
        assert_eq!(started.active_scenario.as_deref(), Some("intl"));
        // Linux 上捕获不可用：running=true，但 last_error 如实非空。
        // 降级循环在后台线程里跑，等一拍（最多 2 秒）让它记下 last_error。
        let mut status = host.status();
        for _ in 0..40 {
            if status.last_error.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
            status = host.status();
        }
        assert!(status.running);
        assert!(
            status.last_error.is_some(),
            "Linux 降级循环应记下捕获不可用的 last_error"
        );
        // 已在跑时再次 start 返回当前状态，不重启。
        let again = host.start("intlladder").unwrap();
        assert!(again.running);
        assert_eq!(again.active_scenario.as_deref(), Some("intl"));
        // 切场景（运行中）走 set_active。
        let switched = host.switch_scenario("intlladder").unwrap();
        assert_eq!(switched.active_scenario.as_deref(), Some("intlladder"));
        // 暂停/恢复/单步不崩。
        assert!(host.pause().paused);
        assert!(host.step_once().paused);
        assert!(!host.resume().paused);
        // 停止后 stopped=true，计数保持。
        let stopped = host.stop();
        assert!(!stopped.running);
        assert!(stopped.stopped);
        // 日志里有启动/切场景/停止事件，且无每节拍刷屏。
        let logs = host.logs(500);
        let messages: Vec<&str> = logs.iter().map(|l| l.message.as_str()).collect();
        assert!(messages.iter().any(|m| m.contains("启动场景 intl")));
        assert!(messages.iter().any(|m| m.contains("切换场景")));
        assert!(messages.iter().any(|m| m.contains("已停止")));
        assert!(
            logs.len() < 50,
            "生命周期日志不应刷屏，实际 {} 条",
            logs.len()
        );
    }

    #[test]
    fn daily_stats_missing_file_is_all_zero_week() {
        let host = BotHost::new();
        let stats = host.daily_stats();
        assert_eq!(stats.days.len(), 7);
        assert_eq!(stats.week_total_matches, 0);
        assert_eq!(stats.week_total_minutes, 0.0);
        assert_eq!(stats.last_mode, "");
        // 日期连续 7 天、label 为星期简称。
        assert!(stats.days.iter().all(|d| d.label.starts_with('周')));
        assert!(stats.days.iter().all(|d| d.matches == 0));
    }

    /// 批量测速的结果要落到目标表上（真机踩到：测完「已测 160/155」但每行还显示 —），
    /// 且「已测节点」只数服务器行，5 个 GitHub 验证域不计入。
    #[test]
    fn measured_latency_shows_on_target_list_and_counts_servers_only() {
        let host = BotHost::new();
        let targets = host.ensure_net_targets().expect("目标表应能加载");
        let servers: Vec<ProbeTarget> = targets
            .iter()
            .filter(|t| t.kind != TargetKind::Domain)
            .take(2)
            .cloned()
            .collect();
        let domain = targets.iter().find(|t| t.kind == TargetKind::Domain).cloned();
        assert_eq!(servers.len(), 2, "播种后应有服务器行");
        {
            let mut map = lock(&host.net_last_ms);
            map.clear();
            map.insert(servers[0].id, 42);
            map.insert(servers[1].id, -1);
            if let Some(d) = &domain {
                map.insert(d.id, 300);
            }
        }
        let listed = host.net_target_list();
        assert_eq!(
            listed
                .iter()
                .find(|r| r.id == servers[0].id)
                .map(|r| r.last_ms),
            Some(42)
        );
        assert_eq!(
            listed
                .iter()
                .find(|r| r.id == servers[1].id)
                .map(|r| r.last_ms),
            Some(-1),
            "失败目标要如实回 -1，不能显示成 0"
        );
        let net = net_status_inner(&host);
        assert_eq!(net.servers_tested, 2, "验证域不计入已测服务器数");
        assert_eq!(net.servers_total, 155);
    }

    #[test]
    fn net_status_defaults_are_honest() {
        let host = BotHost::new();
        let net = net_status_inner(&host);
        assert!(!net.connected);
        assert!(!net.reason.is_empty());
        // 播种后目标表为 155 条服务器（+ 5 个验证域不计入 servers_total）。
        assert_eq!(net.servers_total, 155);
        assert_eq!(net.servers_tested, 0);
        assert!(!net.monitoring);
        assert_eq!(net.delay_ms, -1);
        assert_eq!(net.server_rtt_ms, -1);
        assert!(net.recent_matches.is_empty());
        // snake_case 序列化：前端按此契约消费。
        let json = serde_json::to_value(&net).unwrap();
        assert_eq!(json["servers_total"], 155);
        assert_eq!(json["delay_ms"], -1);
        assert_eq!(json["servers_tested"], 0);
        assert_eq!(json["monitoring"], false);
    }

    #[test]
    fn match_summary_dto_converts_from_v2_net() {
        let m = MatchSummary {
            started_at: "12:00".to_string(),
            mode: "服务器".to_string(),
            remote: "1.2.3.4:5735".to_string(),
            region: "日本 · 东京".to_string(),
            min_ms: 30,
            avg_ms: 42,
            max_ms: 80,
            p95_ms: 70,
            jitter_ms: 5,
            loss_pct: 0.0,
            samples: 120,
            duration_sec: 300,
            grade: "优秀".to_string(),
            curve: vec![30, 42],
            server_rtt_ms: 40,
            est_bars: 4.5,
            tcping_ms: 41,
        };
        let dto = MatchSummaryDto::from(&m);
        assert_eq!(dto.samples, 120);
        assert_eq!(dto.duration_sec, 300);
        assert_eq!(dto.bars, 4.5);
        assert_eq!(dto.tcping_ms, 41);
        assert_eq!(dto.grade, "优秀");
    }
}
