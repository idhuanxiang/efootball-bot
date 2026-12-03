//! M3：Tauri 命令与 Bot 宿主。
//!
//! 前端（`v2/ui/`，另一个工人在写）通过这里的命令驱动挂机：
//! 模块清单 / 启动 / 停止 / 暂停 / 恢复 / 单步 / 切场景 / 状态 /
//! 每日统计 / 配置读写 / 运行日志 / 联网状态（M4 前为诚实 stub）。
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

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use chrono::Local;
use serde::Serialize;
use tauri::State;
use v2_bot::engine::{BotEngine, SideChannelOutcome};
use v2_bot::scenarios::{all_scenarios, find_module, MODULES};
use v2_core::config::{config_path, daily_stats_path, data_dir};
use v2_core::{AppConfig, CalDate, DailyStatsStore};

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
    match (&exe_data, &cwd_data) {
        (Some(e), _) if e.exists() => e.clone(),
        (_, Some(c)) if c.exists() => c.clone(),
        (Some(e), _) => e.clone(),
        (_, Some(c)) => c.clone(),
        _ => PathBuf::from("data"),
    }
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

/// 联网状态：M4 前为诚实 stub，不许造假数据。
#[derive(Debug, Clone, Serialize)]
pub struct NetStatus {
    pub connected: bool,
    pub reason: String,
    pub servers_total: u32,
    pub servers_tested: u32,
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

/// Bot 宿主：引擎 + 状态 + 数据目录。由 `main.rs` 用 `tauri::Builder::manage` 注册。
pub struct BotHost {
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    data_dir: PathBuf,
}

impl Default for BotHost {
    fn default() -> Self {
        Self::new()
    }
}

impl BotHost {
    /// 新建宿主（只解析数据目录，不读配置、不启动线程）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            engine: Arc::new(Mutex::new(None)),
            state: Arc::new(Mutex::new(HostState::default())),
            data_dir: resolve_data_dir(),
        }
    }

    fn log(&self, level: &str, message: impl Into<String>) {
        lock(&self.state).push_log(level, message);
    }

    /// 当前状态快照。`stopped` 的口径：引擎自停，或已有会话但 `running`
    /// 已落（用户点了停止 / 边信道停机）；从未启动过则为 `false`。
    #[must_use]
    pub fn status(&self) -> BotStatus {
        let (has_engine, paused, engine_stopped, active, matches, key, skipped) = {
            let guard = lock(&self.engine);
            match guard.as_ref() {
                Some(e) => (
                    true,
                    e.is_paused(),
                    e.is_stopped(),
                    e.active_scenario_id().map(str::to_string),
                    e.matches_done(),
                    e.key_matches(),
                    e.skipped_matches(),
                ),
                None => (false, false, false, None, 0, 0, 0),
            }
        };
        let st = lock(&self.state);
        BotStatus {
            running: st.running,
            paused,
            stopped: engine_stopped || (has_engine && !st.running),
            active_scenario: active,
            matches_done: matches,
            key_matches: key,
            skipped_matches: skipped,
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
            self.log("warn", "config.json 读取失败（可能被锁），本次用默认配置启动");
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
                serde_json::to_value(AppConfig::default())
                    .unwrap_or(serde_json::Value::Null)
            }
        }
    }

    /// 写回配置：`AppConfig::from_json` 校验（含迁移）后写盘。
    /// 入参须是 `get_config` 返回的那种 PascalCase `AppConfig` JSON；
    /// 写坏旧文件前先备份为 `config.json.bak`。
    /// 注意：运行中的会话继续用启动时的旧配置，改配置后需重启挂机才生效。
    pub fn save_config(&self, config: serde_json::Value) -> Result<(), String> {
        let text =
            serde_json::to_string(&config).map_err(|e| format!("配置序列化失败：{e}"))?;
        let cfg = AppConfig::from_json(&text).map_err(|e| format!("配置校验失败：{e}"))?;
        let path = config_path(&self.data_dir);
        if path.exists() {
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            fs::copy(&path, &bak).map_err(|e| format!("备份旧配置失败：{e}"))?;
        }
        cfg.save_to(&path).map_err(|e| format!("写回配置失败：{e}"))?;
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
        let (outcome, stopped) = {
            let mut guard = lock(&engine);
            let Some(e) = guard.as_mut() else {
                break;
            };
            let outcome = e.poll_side_channels();
            (outcome, e.is_stopped())
        };
        apply_side_channel(&mut lock(&state), &outcome);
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

    // 模型目录：配置里 `VisionSidecar.ModelsDir` 优先，否则 exe 旁 models。
    let (models_dir, ep) = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        let cfg = e.config();
        let models = if cfg.vision_sidecar.models_dir.trim().is_empty() {
            data_dir
                .parent()
                .map(|p| p.join("models"))
                .unwrap_or_else(|| data_dir.join("models"))
        } else {
            PathBuf::from(&cfg.vision_sidecar.models_dir)
        };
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
        let (action_desc, error_desc, outcome, stopped) = {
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
            (action_desc, error_desc, outcome, e.is_stopped())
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
#[tauri::command]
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
#[tauri::command]
pub fn bot_start(host: State<'_, BotHost>, scenario_id: String) -> Result<BotStatus, String> {
    host.start(&scenario_id)
}

/// 停止挂机。
#[tauri::command]
pub fn bot_stop(host: State<'_, BotHost>) -> BotStatus {
    host.stop()
}

/// 暂停挂机。
#[tauri::command]
pub fn bot_pause(host: State<'_, BotHost>) -> BotStatus {
    host.pause()
}

/// 从暂停恢复。
#[tauri::command]
pub fn bot_resume(host: State<'_, BotHost>) -> BotStatus {
    host.resume()
}

/// 暂停中单步执行一拍。
#[tauri::command]
pub fn bot_step_once(host: State<'_, BotHost>) -> BotStatus {
    host.step_once()
}

/// 切换当前场景；id 不在注册表或尚未启动返回 `Err`。
#[tauri::command]
pub fn bot_switch_scenario(
    host: State<'_, BotHost>,
    scenario_id: String,
) -> Result<BotStatus, String> {
    host.switch_scenario(&scenario_id)
}

/// 当前挂机状态。
#[tauri::command]
pub fn bot_status(host: State<'_, BotHost>) -> BotStatus {
    host.status()
}

/// 每日统计（最近 7 天；文件缺失或损坏返回全零 7 天，不报错）。
#[tauri::command]
pub fn get_daily_stats(host: State<'_, BotHost>) -> DailyStatsDto {
    host.daily_stats()
}

/// 配置原样 JSON（`AppConfig` PascalCase）。
#[tauri::command]
pub fn get_config(host: State<'_, BotHost>) -> serde_json::Value {
    host.config_json()
}

/// 写回配置（先校验、备份旧文件为 `config.json.bak` 再写盘）。
#[tauri::command]
pub fn set_config(host: State<'_, BotHost>, config: serde_json::Value) -> Result<(), String> {
    host.save_config(config)
}

/// 运行日志（环形缓冲倒序取 `limit` 条，最新在前）。
#[tauri::command]
pub fn get_logs(host: State<'_, BotHost>, limit: usize) -> Vec<LogEntry> {
    host.logs(limit)
}

/// 联网状态：M4 前为诚实 stub（`connected: false`，不造假数据）。
#[tauri::command]
pub fn net_status() -> NetStatus {
    NetStatus {
        connected: false,
        reason: "v2-net 未接入（M4）".to_string(),
        servers_total: 0,
        servers_tested: 0,
    }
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
        assert!(logs.len() < 50, "生命周期日志不应刷屏，实际 {} 条", logs.len());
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

    #[test]
    fn net_status_is_honest_stub() {
        let net = net_status();
        assert!(!net.connected);
        assert_eq!(net.reason, "v2-net 未接入（M4）");
        assert_eq!(net.servers_total, 0);
        assert_eq!(net.servers_tested, 0);
    }
}
