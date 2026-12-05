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
//! 例外：Windows 上 ViGEm 绑定硬失败不退降级循环，直接结束会话
//!（`StopReason::PadBindFailed`）——降级空转会谎称“运行中”。

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use v2_bot::engine::{BotEngine, HotApplyReport, SideChannelOutcome};
#[cfg(target_os = "windows")]
use v2_bot::pad_rebuild::PadRebuildAction;
use v2_bot::scenarios::{all_scenarios, find_module, MODULES};
#[cfg(target_os = "windows")]
use v2_core::config::PadBackendKind;
use v2_core::config::{config_path, daily_stats_path, data_dir};
use v2_core::{AppConfig, CalDate, DailyStatsStore};
use v2_net::{MatchSummary, NetMonitor, ProbeTarget, TargetKind, TargetStore, STORE_VERSION};

use crate::audio;
use crate::file_log;
use crate::frame_ring::{self, FrameRing};
use crate::gpu;
use crate::lan_server::{self, LanServer};
use crate::notifier::Feed;
use crate::sampling::{self, SharedSampling};

#[cfg(target_os = "windows")]
use crate::frame_ring::StaleTracker;
#[cfg(target_os = "windows")]
use crate::parker;
#[cfg(target_os = "windows")]
use crate::restart;
#[cfg(target_os = "windows")]
use crate::virtual_display;

#[cfg(target_os = "windows")]
use v2_input::pad_probe::{describe_slot, witness_with_pad};
#[cfg(target_os = "windows")]
use v2_input::physical_pad::{
    has_disabled_gamepad, has_pending_restore, hide_physical_pads, is_elevated,
    restore_physical_pads,
};
#[cfg(target_os = "windows")]
use v2_input::vigem::{VigemPad, IDENTITY_CODE};
#[cfg(target_os = "windows")]
use v2_input::PadSharedMapping;
#[cfg(target_os = "windows")]
use v2_input::PadSink;

/// 日志环形缓冲上限（条）。只记生命周期事件，不记每节拍。
const LOG_CAP: usize = 500;

/// 后台线程 200ms 节拍（与 `BotEngine::run_step` 的取帧超时同拍）。
const TICK_INTERVAL: Duration = Duration::from_millis(200);

/// `bot_stop` 等后台线程退出的最长等待；超时则放弃 join，但停机标记已落，
/// 线程靠停止标志自行退出，句柄留待下次 `bot_start` 时回收。
/// 5s 的依据（P1-5 实测）：一拍合法耗时 = 取帧 ≤200ms + OCR 约 771ms
///（真机实测）+ YOLO 检测 + 按键保持 ≈ 1.3–2s，2s 余量为零，CPU 争抢下
/// 一拍就能越线；重启编排已改为可打断（见 `do_restart_game`），join 不用
/// 再为它兜底，5s 盖住一拍最坏情况即可。
const STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

/// 星期简称（`CalDate` 的 unix 天数 0 = 1970-01-01 周四）。
const WEEKDAY_LABELS: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// 数据目录解析：exe 所在目录/`data` 优先、回退 cwd/`data`。
/// - exe 路径能取到时，候选为 exe 旁 `data`（与 C# `AppPaths.DataDir` 同口径）；
/// - 两个候选都不存在时仍用 exe 旁 `data`（首次运行由写盘时创建），
///   exe 路径也取不到时才用 cwd/`data`；
/// - 开发期 `cargo run` 的 exe 在 `target/debug` 下，若 `data` 放在仓库根，
///   则走 cwd 候选。
///
/// `--pad-config` 任务模式复用同一份解析（`main.rs`），保证提权子进程
/// 与主进程读写同一份禁用记录/凭证/控制日志。
/// 系统版本自述（N14 启动行用；与 C# `Environment.OSVersion.VersionString`
/// 同口径）。Windows 上用 `RtlGetVersion` 拿真实版本号（`GetVersionEx` 会被
/// 兼容性垫片谎报为 6.2；`.NET` 的 `OSVersion` 内部同样走 `RtlGetVersion`）；
/// 拿不到时退到 `os arch`，绝不在此 panic。
#[cfg(target_os = "windows")]
fn os_version_string() -> String {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    unsafe {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if RtlGetVersion(&mut info).is_ok() {
            return format!(
                "Microsoft Windows NT {}.{}.{}.0",
                info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
            );
        }
    }
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// 系统版本自述（N14 启动行用；非 Windows 构建取 `os arch`）。
#[cfg(not(target_os = "windows"))]
fn os_version_string() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn resolve_data_dir() -> PathBuf {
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
    // `%LOCALAPPDATA%\efootball-bot\data`（不漫游，避免漫游同步大文件；
    // 设计要求，见 v2-log-to-disk-design.md §2.2）。若老版本已在
    // `%APPDATA%\eFootballBot\data` 落过数据（config/统计），沿用它，
    // 不让已有机用户一夜之间丢配置；LOCALAPPDATA 也不可用时再退 APPDATA。
    ensure_writable_dir(chosen.clone())
        .or_else(legacy_appdata_data_dir)
        .or_else(localappdata_data_dir)
        .or_else(appdata_data_dir)
        .unwrap_or(chosen)
}

/// `%LOCALAPPDATA%\efootball-bot\data`（取不到 LOCALAPPDATA 或建目录/写探测失败时为 `None`）。
fn localappdata_data_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("efootball-bot").join("data"))?;
    ensure_writable_dir(dir)
}

/// 老版本回退目录里已有数据时才沿用（config 或统计文件存在即算）：
/// 否则新回退一律走 LOCALAPPDATA，不在漫游目录里另起一套数据。
fn legacy_appdata_data_dir() -> Option<PathBuf> {
    let dir =
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("eFootballBot").join("data"))?;
    let has_data = dir.join("config.json").exists()
        || dir.join("daily-stats.json").exists()
        || dir.join("logs").exists();
    if !has_data {
        return None;
    }
    ensure_writable_dir(dir)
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

/// `%APPDATA%\eFootballBot\data`（取不到 APPDATA 或建目录/写探测失败时为 `None`）。
/// 只建目录不够：`create_dir_all` 在只读挂载上也可能“成功”返回，必须像主路径
/// 一样过一遍写探测，否则兜底目录本身不可写时配置照样写不进去。
fn appdata_data_dir() -> Option<PathBuf> {
    let dir =
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("eFootballBot").join("data"))?;
    ensure_writable_dir(dir)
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
/// 仅 Windows：唯一调用方是 `worker_loop_windows`（`#[cfg(windows)]`）与
/// `tools.rs` 的 `ensure_model_pack`（Windows 分支），与下面的
/// `setup_ort_dylib` 同口径；Linux 下不编译，避免死代码警告。
/// `pub(crate)`：`tools.rs` 的模型包检查复用同一套候选顺序，不再各写一份
///（旧版它只认 `data_dir` 同级 `models`，数据目录兜底到 `%APPDATA%` 后
/// 会指到一个根本不存在的模型目录）。
#[cfg(target_os = "windows")]
pub(crate) fn resolve_models_dir(configured: &str, data_dir: &Path) -> PathBuf {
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
        candidates.push(
            d.join("..")
                .join("..")
                .join("..")
                .join("src")
                .join("EfootballBot")
                .join("models"),
        );
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models"));
        candidates.push(cwd.join("src").join("EfootballBot").join("models"));
        candidates.push(
            cwd.join("..")
                .join("src")
                .join("EfootballBot")
                .join("models"),
        );
    }
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("models"));
    }
    candidates.push(data_dir.join("models"));
    // 接受条件：YOLO 齐全，或 OCR 三件套（det/rec/字典）齐全——
    // 视觉管线允许 YOLO 缺失只跑 OCR（`Vision` 里 YOLO 是 `Option`），
    // 旧版只认 YOLO 会把一个 OCR 完好的目录判成“没有模型”而继续往下找，
    // 最后落到 exe 旁 models 报缺 YOLO，误导排查方向。
    for c in &candidates {
        let yolo_ok = c.join("yolo").join("yolo26n.onnx").exists();
        let ocr_ok = c.join("v6").join("PP-OCRv6_det_small.onnx").exists()
            && c.join("v6").join("PP-OCRv6_rec_small.onnx").exists();
        if yolo_ok || ocr_ok {
            return c.clone();
        }
    }
    exe_dir
        .map(|d| d.join("models"))
        .unwrap_or_else(|| data_dir.join("models"))
}

/// 给 `ort`（load-dynamic）指定 `onnxruntime.dll`：环境变量已设置且指向
/// 真实存在的文件就尊重现状，否则在 exe 旁 / 资源目录 / 当前目录里找第一个
/// 存在的，写进 `ORT_DYLIB_PATH`。
///
/// 安装包里 dll 与 exe 同级时 DLL 搜索本来就能命中，但资源被放到
/// `resources\` 子目录时只有显式指定路径才找得到。
/// `pub(crate)`：`main.rs` 的 `setup` 里先调一次（建任何 ort 会话之前），
/// 工作循环开头再调一次兜底——两次调用都幂等（环境变量已设即返回）。
/// 环境变量指向不存在的文件时不当作“已设置”：直接沿用会让 ort 报
/// “找不到 DLL”而启动失败，正确做法是当作未设置、继续往下找。
#[cfg(target_os = "windows")]
pub(crate) fn setup_ort_dylib() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        if Path::new(&p).exists() {
            return None;
        }
        std::env::remove_var("ORT_DYLIB_PATH");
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

/// 配置 + 窗口句柄 → `v2-vision` 的后端名（与 `BotEngine::capture_backend_name`
/// 同款映射：WGC 有真实窗口走 `wgc`，无窗口走 `auto` 探测链）。
#[cfg(target_os = "windows")]
fn capture_backend_name(mode: v2_core::config::CaptureMode, hwnd: isize) -> &'static str {
    use v2_core::config::CaptureMode;
    match mode {
        CaptureMode::Wgc if hwnd != 0 => "wgc",
        CaptureMode::Wgc => "auto",
        CaptureMode::Dxgi => "dxgi",
        CaptureMode::Unknown(_) => "auto",
    }
}

/// 独立预览线程（表五“预览（用户已报）”）：不依赖挂机会话，按游戏窗口
/// 开捕获器取帧进同一帧环（`TappingCapturer` 包一层，与 worker 同款）。
///
/// - 找不到窗口：记“未找到游戏窗口，请先启动游戏”，每 2s 重试
///   （窗口可能稍后才启动）；
/// - 首选后端打不开：走一次 `auto` 探测链（与 worker 同款），再失败
///   记错、2s 后重开；
/// - 取帧连续 5 次出错：丢掉捕获器重开（窗口可能换了/最小化了）；
/// - 停止标志每拍都查：`next_frame(500)` 超时 + 2s 等待都是切片睡，
///   正常 1s 内退出。
#[cfg(target_os = "windows")]
fn standalone_preview_loop(
    stop: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    ring: FrameRing,
    data_dir: PathBuf,
    mode: v2_core::config::CaptureMode,
) {
    // `TappingCapturer::next_frame` 是 trait 方法（与 worker 循环同款就地引）。
    use v2_vision::Capturer;
    while !stop.load(Ordering::Relaxed) {
        let Some(hwnd) = crate::tools::find_game_window() else {
            set_preview_error(&last_error, "未找到游戏窗口，请先启动游戏".to_string());
            sleep_or_stop(&stop, Duration::from_secs(2));
            continue;
        };
        let hwnd_isize = hwnd.0 as isize;
        let backend = capture_backend_name(mode, hwnd_isize);
        let capturer =
            match v2_vision::open_capturer_with_data_dir(backend, hwnd_isize, data_dir.clone()) {
                Ok(c) => c,
                Err(first_err) => {
                    match v2_vision::open_capturer_with_data_dir(
                        "auto",
                        hwnd_isize,
                        data_dir.clone(),
                    ) {
                        Ok(c) => c,
                        Err(auto_err) => {
                            set_preview_error(
                                &last_error,
                                format!(
                                "捕获器打开失败（首选 {backend}：{first_err}；auto：{auto_err}）"
                            ),
                            );
                            sleep_or_stop(&stop, Duration::from_secs(2));
                            continue;
                        }
                    }
                }
            };
        *lock(&last_error) = None;
        let mut tapping = frame_ring::TappingCapturer::new(capturer, Arc::clone(&ring));
        let mut consecutive_errors = 0u32;
        while !stop.load(Ordering::Relaxed) {
            match tapping.next_frame(500) {
                Ok(_) => consecutive_errors = 0,
                Err(e) => {
                    consecutive_errors += 1;
                    set_preview_error(&last_error, format!("取帧失败（{e}）"));
                    if consecutive_errors >= 5 {
                        break;
                    }
                }
            }
        }
    }
}

/// 独立预览线程记最近一次捕获错误（状态命令读它；成功开捕获器后清掉）。
#[cfg(target_os = "windows")]
fn set_preview_error(last_error: &Arc<Mutex<Option<String>>>, msg: String) {
    *lock(last_error) = Some(msg);
}

/// 可中断的睡眠：每 100ms 查一次停止标志（独立预览线程的 2s 等待用）。
#[cfg(target_os = "windows")]
fn sleep_or_stop(stop: &AtomicBool, dur: Duration) {
    let start = Instant::now();
    while start.elapsed() < dur {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// 线程 join 失败时 panic 负载的可读文本（`&str` / `String` 常见两种）。
fn panic_payload(err: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = err.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = err.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知 panic".to_string()
    }
}

/// 最小 base64 编码（标准字母表；`preview_frame` 用，不引新依赖）。
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------
// 对前端的 DTO（字段名 snake_case，与前端 api.ts 的约定一字不差）
// ---------------------------------------------------------------------------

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
}

/// G20：`set_config` 的回执（契约 1 `apply_hot_config` 的结果）。
/// 前端暂不展示，先记日志 + 返回数据（第四波改 `api.ts` 的 `call<void>` 类型）。
#[derive(Debug, Clone, Serialize)]
pub struct SetConfigResult {
    /// 已热更新的配置段（引擎在跑时才有）。
    pub applied: Vec<String>,
    /// 改了但需重启挂机才生效的配置段。
    pub needs_restart: Vec<String>,
    pub message: String,
}

/// 独立预览线程的状态（表五“预览（用户已报）”）：点“开启预览”即按游戏
/// 窗口开 WGC/DXGI 取帧进同一帧环，不依赖挂机会话；会话启动后 `start`
/// 先停掉它，worker 复用同一帧环，不双开捕获器。
struct StandalonePreview {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    last_error: Arc<Mutex<Option<String>>>,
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
pub(crate) struct LanControl {
    pub engine: Arc<Mutex<Option<BotEngine>>>,
    pub state: Arc<Mutex<HostState>>,
    pub notify: Arc<Feed>,
}

/// 状态快照的自由函数版（GUI 命令与 LAN 服务共用；见 `BotHost::status`）。
/// 只读缓存，不碰引擎锁——worker 每拍把计数/暂停/停机写回 `HostState`；
/// 合入修正：旧版这里读引擎锁，与 `bot_status` 缓存读的目标相悖
///（暂停/恢复/停止命令也会在 `run_step` 持锁期间被挡住）。
fn status_snapshot(state: &Arc<Mutex<HostState>>) -> BotStatus {
    let st = lock(state);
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
        match_id: st.current_match_id.clone(),
        recent_matches: st.recent_matches.iter().cloned().collect(),
        hotkey_available: st.hotkey_available,
        maxed_count: st.maxed_count,
        division: st.division,
        rating: st.rating,
        warnings: st.warnings.clone(),
        started_at_ms: if st.running {
            st.session_start
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
        } else {
            None
        },
    }
}

/// 暂停的自由函数版（GUI 命令与 LAN 服务共用）。
fn pause_inner(engine: &Arc<Mutex<Option<BotEngine>>>, state: &Arc<Mutex<HostState>>) -> BotStatus {
    let running = lock(state).running;
    if running {
        if let Some(e) = lock(engine).as_mut() {
            e.set_paused(true);
        }
        // 合入修正：`bot_status` 只读缓存（见 `HostState` 字段注释），
        // 这里必须同步置 `st.paused`，否则前端轮询的状态永远显示未暂停。
        let mut st = lock(state);
        st.paused = true;
        // N17/C20：GUI/LAN 暂停也要同步热键状态机，否则下一次 Ctrl+T
        // 会按“运行中”折算成 Pause 而不是 Stop（与引擎侧 `set_paused`
        // 内的同步同理；热键路径本身由 `poll_outcome` 推进，这里重复
        // 同步是幂等的）。
        #[cfg(target_os = "windows")]
        if let Some(hk) = st.hotkey.as_mut() {
            hk.sync_paused(true);
        }
        let session = st.active_scenario.clone();
        st.push_log_full(
            "info",
            LogFields {
                module: Some("bot_host"),
                kind: Some("lifecycle"),
                action: Some("pause"),
                session_id: session,
                ..Default::default()
            },
            "已暂停",
        );
    }
    status_snapshot(state)
}

/// 恢复的自由函数版（GUI 命令与 LAN 服务共用）。
fn resume_inner(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
) -> BotStatus {
    let running = lock(state).running;
    if running {
        if let Some(e) = lock(engine).as_mut() {
            e.set_paused(false);
        }
        // 合入修正：同 `pause_inner`，缓存 `paused` 必须同步回落。
        let mut st = lock(state);
        st.paused = false;
        // N17/C20：同 `pause_inner`，恢复时把热键状态机同步回运行中，
        // 否则下一次 Ctrl+T 会直接 Stop 而非 Pause。
        #[cfg(target_os = "windows")]
        if let Some(hk) = st.hotkey.as_mut() {
            hk.sync_paused(false);
        }
        let session = st.active_scenario.clone();
        st.push_log_full(
            "info",
            LogFields {
                module: Some("bot_host"),
                kind: Some("lifecycle"),
                action: Some("resume"),
                session_id: session,
                ..Default::default()
            },
            "已恢复",
        );
    }
    status_snapshot(state)
}

/// 单步的自由函数版（GUI 命令与 LAN 服务共用）。
fn step_inner(engine: &Arc<Mutex<Option<BotEngine>>>, state: &Arc<Mutex<HostState>>) -> BotStatus {
    let running = lock(state).running;
    if running {
        let paused = lock(engine).as_ref().is_some_and(BotEngine::is_paused);
        if paused {
            if let Some(e) = lock(engine).as_mut() {
                e.request_step();
            }
            lock(state).push_log("info", "单步执行");
        }
    }
    status_snapshot(state)
}

/// 停止的自由函数版（GUI 命令与 LAN 服务共用；含通知会话结束 + 取消静音）。
/// 日志由 `push_log` 单入口负责（内存环 + 文件双写），这里只写内存环的说法
/// 已过期：现在 `push_log` 内已同时写文件，LAN 路径同样进文件。
fn stop_inner(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    notify: &Arc<Feed>,
) -> BotStatus {
    let running = lock(state).running;
    if !running {
        return status_snapshot(state);
    }
    let handle = {
        let mut st = lock(state);
        st.stop.store(true, Ordering::Relaxed);
        // 热键随停机注销：实例 drop 即反注册并停泵线程（见 `register_hotkey`）；
        // `hotkey_available` 同步回落，否则面板会谎称热键可用。
        #[cfg(target_os = "windows")]
        {
            st.hotkey.take();
            st.hotkey_available = false;
        }
        st.worker.take()
    };
    if let Some(handle) = handle {
        let deadline = std::time::Instant::now() + STOP_JOIN_TIMEOUT;
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        if handle.is_finished() {
            if let Err(e) = handle.join() {
                lock(state).push_log(
                    "error",
                    format!("后台线程以 panic 结束：{}", panic_payload(&e)),
                );
            }
        } else {
            let mut st = lock(state);
            st.worker = Some(handle);
            st.push_log(
                "warn",
                format!(
                    "后台线程 {} 秒内未退出，已标记停止，线程将自行退出",
                    STOP_JOIN_TIMEOUT.as_secs()
                ),
            );
        }
    }
    {
        let mut st = lock(state);
        st.running = false;
        let session = st.active_scenario.clone();
        st.push_log_full(
            "info",
            LogFields {
                module: Some("bot_host"),
                kind: Some("lifecycle"),
                action: Some("stop"),
                session_id: session,
                ..Default::default()
            },
            "已停止",
        );
    }
    let summary = {
        let (matches, key, maxed) = {
            let guard = lock(engine);
            match guard.as_ref() {
                Some(e) => (e.matches_done(), e.key_matches_done(), e.maxed_count()),
                None => (0, 0, 0),
            }
        };
        format!("场次 {matches}（关键 {key}）· 满级 {maxed}")
    };
    notify.stopped(&summary);
    notify.session_stop();
    let (ok, msg) = audio::set_game_muted(false);
    if !ok {
        lock(state).push_log("info", msg);
    }
    status_snapshot(state)
}

/// 日志的自由函数版（GUI 命令与 LAN 服务共用）。
fn logs_inner(state: &Arc<Mutex<HostState>>, limit: usize) -> Vec<LogEntry> {
    lock(state).logs.iter().rev().take(limit).cloned().collect()
}

/// LAN 服务调用的控制操作（与 GUI 命令同口径；`lan_server.rs` 用）。
pub(crate) fn ctl_pause(ctrl: &LanControl) -> BotStatus {
    pause_inner(&ctrl.engine, &ctrl.state)
}

pub(crate) fn ctl_resume(ctrl: &LanControl) -> BotStatus {
    resume_inner(&ctrl.engine, &ctrl.state)
}

pub(crate) fn ctl_stop(ctrl: &LanControl) -> BotStatus {
    stop_inner(&ctrl.engine, &ctrl.state, &ctrl.notify)
}

pub(crate) fn ctl_step(ctrl: &LanControl) -> BotStatus {
    step_inner(&ctrl.engine, &ctrl.state)
}

pub(crate) fn ctl_status(ctrl: &LanControl) -> BotStatus {
    status_snapshot(&ctrl.state)
}

pub(crate) fn ctl_logs(ctrl: &LanControl, limit: usize) -> Vec<LogEntry> {
    logs_inner(&ctrl.state, limit)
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

/// 后台线程之外的宿主状态（`state` 锁内）。
/// `pub(crate)`：`LanControl` 的 `state` 字段需要它（LAN 线程共用同一套自由函数）。
pub(crate) struct HostState {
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
    /// H5：引擎最近一次分类出的游戏画面中文名（worker 每拍写回）。
    last_screen: Option<String>,
    paused: bool,
    engine_stopped: bool,
    /// G15/G23：满级检出数、AI 天梯组别与评分的缓存（worker 每拍写回，
    /// 与上面计数同口径；`division`/`rating` 是前端要的 number 形态）。
    maxed_count: u32,
    division: i32,
    rating: i32,
    /// G-match_id：当前对局 id（worker 每拍从引擎写回；无对局为 `None`）。
    current_match_id: Option<String>,
    /// G-match_id：最近对局（上限 20，新的在前；关场时追加）。
    recent_matches: VecDeque<MatchRecord>,
    /// N2：正在启动中（check→spawn 未完成）。`start` 在同一把锁内
    /// 置起它，第二次并发 `start` 看到它就直接返回当前状态，不会起
    /// 第二个 worker 线程。
    starting: bool,
    /// N17：全局热键是否已注册成功（`GlobalHotkey::register` 的结果）。
    hotkey_available: bool,
    /// N17：全局热键实例（仅 Windows）。钩子随实例存活——注册完就丢弃
    /// 实例会立刻反注册（P1-6 根因），所以必须留在这里随会话存活，
    /// 由 worker 循环每拍 `poll_hotkey` 消费；停机/会话结束时取走即注销。
    /// Linux 上无钩子实现，字段不存在。
    #[cfg(target_os = "windows")]
    hotkey: Option<v2_input::hotkey::GlobalHotkey>,
    /// G31：本次挂机会话的开始时刻（`start_inner` 置起；终态行算运行时长用）。
    session_start: Option<SystemTime>,
    /// G31：本次会话的终态行是否已写（`finish_worker` / `Drop` 二者只写一次；
    /// `start_inner` 每次启动时复位）。
    session_terminal_written: bool,
    /// G35：启动时缓存的警告（HDR/独显检测，Windows DXGI；检测不到为空）。
    warnings: Vec<String>,
    /// B2 事件流的发射端（`main.rs` 的 `setup` 里由 `BotHost::set_app_handle`
    /// 置入；未置入时（单测 / 无窗口）只写环形缓冲，不发事件）。
    /// 放在 `state` 锁内是刻意的：`push_log` 的全部调用方（工作线程、
    /// LAN 线程、命令）都只拿得到 `state`，放这里才能保证“进环必发事件”，
    /// 不会出现某条路只写环不发事件。`emit` 本身不阻塞、不重入本锁。
    emitter: Option<AppHandle>,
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
            last_screen: None,
            paused: false,
            engine_stopped: false,
            maxed_count: 0,
            division: 0,
            rating: 0,
            current_match_id: None,
            recent_matches: VecDeque::new(),
            starting: false,
            hotkey_available: false,
            #[cfg(target_os = "windows")]
            hotkey: None,
            session_start: None,
            session_terminal_written: false,
            warnings: Vec::new(),
            emitter: None,
        }
    }
}

/// B2 结构化日志字段（`push_log_full` 的入参包；直接传 7 个参数会触发
/// clippy `too_many_arguments`）。未填的字段序列化时跳过。
#[derive(Default)]
struct LogFields<'a> {
    module: Option<&'a str>,
    kind: Option<&'a str>,
    action: Option<&'a str>,
    session_id: Option<String>,
    match_id: Option<String>,
}

impl HostState {
    /// 记一条生命周期日志（启动/停止/暂停/恢复/切场景/错误/边信道动作）。
    /// 每节拍的动作不记，只在 `last_action` 里滚动更新。
    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        self.push_log_full(level, LogFields::default(), message);
    }

    /// 带结构化字段的日志：进环形缓冲的同时以 `bot-event` 事件发给前端
    ///（`emitter` 已置入时；事件发不出去静默丢弃——`get_logs` 仍是兜底口），
    /// 并写一份进文件日志（G31 单入口原则：`push_log` / `note_error` 的
    /// 全部调用点自动双写，不再需要调用方各自补 `file_log::write`）。
    /// 前端契约：事件名 `bot-event`，载荷 = `LogEntry` 的 JSON；
    /// 未填的 `Option` 字段不出现在 JSON 里，旧前端按原来三个字段消费即可。
    fn push_log_full(&mut self, level: &str, fields: LogFields<'_>, message: impl Into<String>) {
        let message = message.into();
        // G-match_id：调用方没填 match_id 时，默认取当前对局 id——
        // 对局期间的日志全带 match_id；对局外为 None。
        let match_id = fields.match_id.or_else(|| self.current_match_id.clone());
        self.logs.push_back(LogEntry {
            ts: Local::now().to_rfc3339(),
            level: level.to_string(),
            module: fields.module.map(str::to_string),
            kind: fields.kind.map(str::to_string),
            action: fields.action.map(str::to_string),
            session_id: fields.session_id,
            match_id,
            message: message.clone(),
        });
        while self.logs.len() > LOG_CAP {
            self.logs.pop_front();
        }
        if let (Some(app), Some(entry)) = (&self.emitter, self.logs.back()) {
            let _ = app.emit("bot-event", entry);
        }
        // 文件与内存环在此分叉。写盘是异步的：`file_log::write` 只入队，
        // 不做 IO、不拿锁（之前同步写 + warn/error 行 fsync，`state` 锁内
        // 的一次 fsync 会把 1s 轮询的 `bot_status` 一并卡住）；`emit` 仍在
        // 锁内——Tauri `emit` 只是小结构序列化 + 通道发送，约微秒级。
        file_log::write(level, &message);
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
    /// 监控跑起来时目标表改用监控的实时值，这份只在监控停着时兜底显示；
    /// `net_status_inner` 也用它现算“已测服务器数”（与监控统计取大者）。
    net_last_ms: Arc<Mutex<HashMap<u32, i32>>>,
    /// 批量测速的取消标志（`net_measure_cancel` 置位；`measure_all` 每批
    /// 开始前检查，置位即提前返回已测部分）。
    measure_cancel: Arc<AtomicBool>,
    /// G30：预览帧环（最新 1 帧 PNG，worker 线程写、命令侧读）。
    frame_ring: FrameRing,
    /// 独立预览（表五“预览（用户已报）”）：不依赖挂机会话的取帧线程；
    /// 会话启动后 `start` 先停掉它，worker 复用同一帧环，不双开捕获器。
    preview: Arc<Mutex<Option<StandalonePreview>>>,
    /// G23：通知推送层（合并节流 + 每日配额 + 运行摘要 + 生命周期）。
    notify: Arc<Feed>,
    /// G25：采样状态（手动采样开关/间隔/当日计数 + 可疑帧节流）。
    sampling: SharedSampling,
    /// G29：LAN 监控服务（随应用启停；`bot_stop` 不停它）。
    lan: Arc<Mutex<Option<LanServer>>>,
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
/// N6：tmp + rename 原子写；N9：写盘前先跑 `migrate_targets`（只动缺失
/// 字段与种子行，不动用户已有的行），与 `TargetStore::open` 的迁移口径一致。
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
    let mut rows: Vec<ProbeTarget> = targets.targets.clone();
    let _ = v2_net::migrate_targets(&mut rows);
    let doc = StoreFile {
        targets: &rows,
        next_id: targets.next_id,
        version: STORE_VERSION,
    };
    let text = serde_json::to_string_pretty(&doc).map_err(|e| format!("目标表序列化失败：{e}"))?;
    // tmp 名带进程号 + 单调计数，避免并发写盘时互相抢同一个 tmp 文件。
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = path.with_extension(format!("json.tmp.{}-{n}", std::process::id()));
    fs::write(&tmp, &text).map_err(|e| format!("目标表写盘失败：{e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("目标表写盘失败：{e}")
    })?;
    Ok(())
}

impl Default for BotHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BotHost {
    /// 应用退出：若挂机仍在跑，写一条应用退出终态行（原因=应用退出）。
    /// 只写文件，不碰 worker 线程与 `state` 之外的任何锁；终态行已由
    /// `finish_worker` 写过时这里跳过（`session_terminal_written`）。
    /// 注意：`std::process::exit` 会跳过 `Drop`（AutoCloseWhenDone 路径
    /// 已由 `finish_worker` 写过终态行，不依赖这里）。
    fn drop(&mut self) {
        let (should_write, msg) = {
            let st = lock(&self.state);
            if st.running && st.session_start.is_some() && !st.session_terminal_written {
                let (_, msg) = session_terminal_line(&st, StopReason::AppExit);
                (true, msg)
            } else {
                (false, String::new())
            }
        };
        if should_write {
            file_log::write_sync("info", &msg);
        }
    }
}

impl BotHost {
    /// 新建宿主（只解析数据目录，不读配置、不启动线程、不碰目标表文件）。
    /// 另初始化进程级文件日志（G31：`data/logs/`；配置损坏时仍用默认值
    /// 初始化，不让“配置坏了 = 没有日志”）。
    #[must_use]
    pub fn new() -> Self {
        let data_dir = resolve_data_dir();
        // 文件日志进程内只初始化一次（重复 `BotHost::new` 时以第一次为准）。
        // 配置读出来就用配置值，读不出来（损坏/被锁）就用默认值先初始化——
        // `init_once` 必须在 `if let Ok(cfg)` 之外，否则配置损坏时全程无文件日志。
        let (log_enabled, log_level, log_max_files, log_retention) =
            match AppConfig::load_from(&config_path(&data_dir), false) {
                Ok(cfg) => (
                    cfg.file_log_enabled,
                    cfg.file_log_level,
                    cfg.max_log_files,
                    cfg.log_retention_days,
                ),
                Err(_) => {
                    let d = AppConfig::default();
                    (
                        d.file_log_enabled,
                        d.file_log_level,
                        d.max_log_files,
                        d.log_retention_days,
                    )
                }
            };
        file_log::init_once(
            &data_dir.join("logs"),
            log_enabled,
            &log_level,
            log_max_files,
            log_retention,
        );
        let mut state = HostState::default();
        // 应用会话起始行（启动零日志的缺口）：G31 的“会话开始”行只在用户
        // 点“启动挂机”时写；只打开应用、不启动挂机时文件里原来只有会话头、
        // 零条目，无法证明日志系统在工作。应用启动时写一行，不刷屏；
        // 随后 fsync（会话锚点不能丢）。行文刻意不含 `SESSION_START_MARKER`
        //（`=== 会话开始` 是挂机会话的标记），不干扰“上次会话未正常结束”检测。
        // N14：行文与原版启动行同款（`MainWindow.xaml.cs:122`）——版本 +
        // 系统 + 日志目录；“主界面就绪”并入此行，不另起一行。
        state.push_log(
            "info",
            format!(
                "[启动] 应用已就绪：V{}（{}）· 日志目录：{}",
                env!("CARGO_PKG_VERSION"),
                os_version_string(),
                data_dir.join("logs").display()
            ),
        );
        file_log::sync();
        // 上次会话未正常结束（进程被杀/崩溃/断电）：写一行 warn，同时进内存环
        //（前端启动后第一眼就能看到）与文件（本次新段首行），不要只躺在文件里。
        if let Some(ab) = file_log::detect_abnormal_exit(
            &data_dir.join("logs"),
            file_log::current_path().as_deref(),
        ) {
            state.push_log(
                "warn",
                format!(
                    "上次会话未正常结束（开始于 {}，最后记录：{}，原因未知，疑似进程被杀/崩溃/断电）",
                    ab.started_at,
                    ab.last_record
                ),
            );
        }
        Self {
            engine: Arc::new(Mutex::new(None)),
            state: Arc::new(Mutex::new(state)),
            net: Arc::new(Mutex::new(NetMonitor::new(data_dir.clone()))),
            net_targets: Arc::new(Mutex::new(None)),
            net_last_ms: Arc::new(Mutex::new(HashMap::new())),
            measure_cancel: Arc::new(AtomicBool::new(false)),
            frame_ring: frame_ring::new_frame_ring(),
            preview: Arc::new(Mutex::new(None)),
            notify: Arc::new(Feed::new()),
            sampling: sampling::new_sampling(),
            lan: Arc::new(Mutex::new(None)),
            data_dir,
        }
    }

    /// 数据目录（供 `tools.rs` 的新命令用：日志/诊断包/游戏路径定位）。
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 日志目录：`data/logs/`（文件日志写盘器已接线，见 `file_log.rs`；
    /// 目录不存在 = 尚未写过日志，调用方按“无日志文件”处理，不报错）。
    pub(crate) fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    /// 读配置（损坏时用默认配置；失败记一条 warn 日志，不抛错）。
    /// 供 `tools.rs` 的就绪检查 / 游戏路径定位等命令用。
    pub(crate) fn load_config(&self) -> AppConfig {
        let path = config_path(&self.data_dir);
        match AppConfig::load_from(&path, false) {
            Ok(cfg) => {
                if cfg.load_failed {
                    self.log("warn", "config.json 读取失败（可能被锁），本次用默认配置");
                }
                cfg
            }
            Err(e) => {
                self.log(
                    "warn",
                    format!("config.json 损坏，已改名 .bad 留档，本次用默认配置：{e}"),
                );
                AppConfig::default()
            }
        }
    }

    fn log(&self, level: &str, message: impl Into<String>) {
        // G31 单入口：`push_log` 内已同时写文件，这里不再另写（避免双写）。
        lock(&self.state).push_log(level, message);
    }

    /// 带结构化字段的日志（B2 事件流：进环 + 发 `bot-event` + 写文件日志，
    /// 文件写盘由 `push_log_full` 内部完成）。
    fn log_full(
        &self,
        level: &str,
        module: &str,
        kind: &str,
        action: &str,
        session_id: Option<String>,
        message: impl Into<String>,
    ) {
        lock(&self.state).push_log_full(
            level,
            LogFields {
                module: Some(module),
                kind: Some(kind),
                action: Some(action),
                session_id,
                ..Default::default()
            },
            message,
        );
    }

    /// 置入 B2 事件流的发射端（`main.rs` 的 `setup` 里调一次；重复调则覆盖）。
    pub(crate) fn set_app_handle(&self, app: AppHandle) {
        lock(&self.state).emitter = Some(app);
    }

    /// B5：注入系统通知钩子（`main.rs` 的 `setup` 里调一次；委托给
    /// `Feed::set_system_hook`，闭包里调 Tauri notification 插件）。
    pub(crate) fn set_system_hook(
        &self,
        hook: std::sync::Arc<dyn Fn(crate::notifier::NotifyKind, String, String) + Send + Sync>,
    ) {
        self.notify.set_system_hook(hook);
    }

    /// B5：直发一条系统通知（“开始”事件用：用户主动操作、每会话一次，
    /// 不走 Feed 的合并/配额；只受 `NotifyConfig.SystemNotifications`
    /// 总开关管辖）。无 emitter（单测/无窗口）或开关关时静默跳过；
    /// 发送失败只记日志，不谎报已发。
    pub(crate) fn notify_system(&self, title: &str, body: &str) {
        if !self.load_config().notify.system_notifications {
            return;
        }
        if let Some(app) = lock(&self.state).emitter.clone() {
            crate::notification::show_system_notification_logged(&app, title, body);
        }
    }

    /// 恢复上次崩溃/未正常退出时留下的真实手柄禁用记录（G10-③）。
    /// 调用点：应用启动（`main.rs` 的 `setup`，触发点“启动时”）、挂机停止后
    /// （`BotHost::stop`，触发点“停止后”）、工作循环结束时。触发点文案与
    /// 原版 `RestoreDisabledPadsIfNeeded(trigger)` 一致。
    /// 无记录且无已禁用节点时直接返回，不做任何事；未提权时恢复会失败，记录保留、记一条
    /// warn 给出提权方案，下次以管理员身份运行时再恢复——绝不静默丢弃记录。
    pub(crate) fn restore_pending_pads(&self, trigger: &str) {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (self, trigger);
        }
        #[cfg(target_os = "windows")]
        restore_pads_logged(&self.state, &self.data_dir, trigger);
    }

    /// 当前状态快照。`stopped` 的口径：引擎自停，或已有会话但 `running`
    /// 已落（用户点了停止 / 边信道停机）；从未启动过则为 `false`。
    #[must_use]
    pub fn status(&self) -> BotStatus {
        // 只读缓存，不碰引擎锁（原因见 `HostState` 的字段注释）。
        // 与 `status_snapshot` 同一份实现，不再各写一份快照逻辑
        //（两份实现曾经 diverge 过一次：合入修正才把 `status()` 改回缓存读）。
        status_snapshot(&self.state)
    }

    /// LAN 服务用的控制句柄（`LanControl` 只带 Arc，不带 `&BotHost`；
    /// LAN 线程据此调同一套自由函数，与 GUI 命令同口径）。
    pub(crate) fn lan_control(&self) -> LanControl {
        LanControl {
            engine: Arc::clone(&self.engine),
            state: Arc::clone(&self.state),
            notify: Arc::clone(&self.notify),
        }
    }

    /// 启动 LAN 监控服务（`bot_start` 时若 `monitor.enabled` 自动调；
    /// 已在跑时返回当前地址，不重复启动）。
    pub fn ensure_lan_server(&self) -> Result<String, String> {
        if let Some(s) = lock(&self.lan).as_ref() {
            return Ok(s.url().to_string());
        }
        let cfg = self.load_config();
        if !cfg.monitor.enabled {
            return Err("LAN 监控未启用（Monitor.Enabled）".to_string());
        }
        let port = if cfg.monitor.port > 0 {
            cfg.monitor.port as u16
        } else {
            lan_server::DEFAULT_PORT
        };
        let server = LanServer::start(self.lan_control(), port, cfg.monitor.token.clone())?;
        let url = server.url().to_string();
        *lock(&self.lan) = Some(server);
        self.log("info", format!("LAN 监控已启动：{url}"));
        Ok(url)
    }

    /// 停止 LAN 监控服务（应用退出时由 `Drop` 兜底；`bot_stop` 不停它）。
    pub fn stop_lan_server(&self) -> Result<(), String> {
        if let Some(mut s) = lock(&self.lan).take() {
            s.stop();
            self.log("info", "LAN 监控已停止");
        }
        Ok(())
    }

    /// LAN 服务状态（未启动时 `running=false`）。
    #[must_use]
    pub fn lan_status(&self) -> LanStatus {
        match lock(&self.lan).as_ref() {
            Some(s) => LanStatus {
                running: true,
                url: s.url().to_string(),
                port: s.port(),
            },
            None => LanStatus {
                running: false,
                url: String::new(),
                port: 0,
            },
        }
    }

    /// 启动：读 `data/config.json`（损坏时 `load_from` 已改名 `.bad` 留档，
    /// 本次用默认配置继续跑，不把启动挡死）→ 注册全部场景 →
    /// `set_active(scenario_id)` → `reset_session` → 起后台线程。
    /// 已在跑时返回当前状态，不重启。
    ///
    /// N2：check→spawn 在同一把 `state` 锁内用 `starting` 标志原子化——
    /// 两次并发 `start` 只有第一次能置起 `starting` 并继续，第二
    /// 次直接返回当前状态，不会起两个 worker 线程跑同一个 engine。
    pub fn start(&self, scenario_id: &str) -> Result<BotStatus, String> {
        if find_module(scenario_id).is_none() {
            return Err(format!("未注册的场景 id：{scenario_id}"));
        }
        {
            let mut st = lock(&self.state);
            if st.running || st.starting {
                // 注意：先放锁再调 `status()`（它也要拿 `state` 锁）。
                drop(st);
                return Ok(self.status());
            }
            // 回收上一轮残留的已结束 worker；还在退出的直接报错，不并行起两个线程。
            if let Some(handle) = st.worker.take() {
                if handle.is_finished() {
                    // N3：不要静默丢弃 join 错误——线程 panic 过就记一条日志。
                    if let Err(e) = handle.join() {
                        let msg = format!("上一后台线程以 panic 结束：{}", panic_payload(&e));
                        st.push_log("error", msg);
                    }
                } else {
                    st.worker = Some(handle);
                    return Err("上一后台线程仍在退出，请稍后再试".to_string());
                }
            }
            st.starting = true;
        }
        // 下面任何提前返回都要先落 `starting`，否则下次 start 永远被挡。
        let outcome = self.start_inner(scenario_id);
        if outcome.is_err() {
            lock(&self.state).starting = false;
        } else {
            // 会话起来了：独立预览让位，worker 独占捕获器（同帧环不断流）；
            // 启动失败时不动它，预览继续跑。
            self.stop_standalone_preview();
        }
        outcome
    }

    /// R1 启动门禁拒绝：原因同时写进日志与 `last_error`（前端挂机页/首页
    /// 以“最近错误”展示），再随 `Err` 返回给前端（启动按钮处显示“启动失败：…”）。
    /// 只写一次：`note_error` 本身已进环（并写文件、发事件），再补一句
    /// `self.log("error", …)` 会让同一句话在日志里出现两行、前端弹两个
    /// 一样的 toast（复验 §四-3）。只在 `start_inner` 开头、引擎/工作线程
    /// 建出来之前调——拒绝后无半启动状态。
    /// Windows-only（门禁本身只在 Windows 编译），Linux 上无调用方。
    #[cfg(target_os = "windows")]
    fn refuse_start(&self, msg: &str) -> String {
        lock(&self.state).note_error(msg.to_string());
        msg.to_string()
    }

    /// `start` 的后半段（`starting` 已置起）：建引擎 → 注册热键 →
    /// 起 worker 线程。成功时在 `state` 锁内落 `running=true` 并清
    /// `starting`；失败时由调用方清 `starting`。
    ///
    /// R1 启动门禁（Windows）：最小化拒绝 + 手柄后端可用性校验都落在这里、
    /// 引擎与工作线程建出来之前——拒绝后无半启动状态，`running` 仍为 false。
    fn start_inner(&self, scenario_id: &str) -> Result<BotStatus, String> {
        let cfg = self.load_config();
        // R1 启动门禁（Windows）：最小化拒绝 + 手柄后端可用性校验。
        #[cfg(target_os = "windows")]
        {
            // ① 游戏窗口已最小化：WGC 抓不到最小化窗口，带 hwnd=0 启动
            // 只会 20s 一次重建失败、运行条却显示“运行中”空转（复验报告 §二附注）。
            // 游戏根本没启动时不拦（hwnd=0 + auto 探测链是既有容忍行为，
            // 用户可先启动挂机再拉起游戏）；只拦“已判定最小化”这一态。
            if crate::tools::game_window_minimized() {
                return Err(self.refuse_start(
                    "游戏窗口已最小化（WGC 无法捕获最小化窗口），请先还原窗口再启动挂机",
                ));
            }
        }
        // ② 手柄后端可用性（见 `check_pad_backend_gate` 的核实注释）：
        // `Err` = 不可用，直接拦启动；`Ok(Some(warn))` = 无法核实（如定位不到
        // 游戏目录），放行但把警告顶到状态栏（下面与 GPU 警告合并进 `st.warnings`）。
        #[cfg(target_os = "windows")]
        let pad_gate_warning = match check_pad_backend_gate(self, cfg.pad.backend) {
            Ok(warn) => warn,
            Err(msg) => return Err(self.refuse_start(&msg)),
        };
        // G-虚拟显示器：确保显示器在工作循环（后台线程）里做，不在
        // start_inner（UI 线程）里做——安装/激活最长等 35s+，不能卡界面。
        // 工作循环的 G24 停靠块里按配置决定虚拟屏还是屏外停靠。
        // G35：AutoLaunchGame——启动时自动拉起游戏（失败只记 warn，不挡启动）。
        if cfg.auto_launch_game {
            match crate::tools::try_launch_game(&cfg) {
                Ok(msg) => self.log("info", format!("自动拉起游戏：{msg}")),
                Err(e) => self.log("warn", format!("自动拉起游戏失败（挂机继续）：{e}")),
            }
        }
        let mut engine = BotEngine::new(cfg);
        for scenario in all_scenarios() {
            engine.register(scenario);
        }
        if !engine.set_active(scenario_id) {
            return Err(format!("场景 {scenario_id} 已注册但切换失败"));
        }
        engine.reset_session();
        // G12：每日统计交给引擎（与 `daily_stats()` 同款路径 + 本机时区偏移）；
        // 停止时由引擎内部 `end_session` 落盘，宿主只保证 setter 被调用。
        let stats_path = daily_stats_path(&self.data_dir);
        let stats_store =
            DailyStatsStore::new(&stats_path).with_utc_offset(local_utc_offset_secs());
        engine.set_daily_stats_store(stats_store);
        // N17：热键注册。Windows 上调 `GlobalHotkey::register`
        //（WH_KEYBOARD_LL + 消息泵线程）；实例留在 `state.hotkey` 里随
        // 会话存活，worker 循环每拍 `poll_hotkey` 消费；失败记 Warn 日志
        // 并 `hotkey_available=false` 供前端显示提示芯片。
        // Linux 上没有全局热键钩子，同样 false。
        let hotkey_available = self.register_hotkey(&engine);
        // G35：HDR/独显检测（Windows DXGI，一次；检测不到保持空数组并注明）。
        // G35：GameAudioMute（挂机静音游戏；失败只记 warn，不挡启动）。
        let (warnings, gpu_note) = {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            gpu::detect_warnings(&exe)
        };
        if !gpu_note.is_empty() {
            self.log("info", gpu_note);
        }
        // R1-①：门禁无法核实游戏目录时的警告也顶到状态栏（与 GPU 警告同口径；
        // `mut` 只在 Windows 用得上，写成 cfg 块内 shadowing，避免 Linux 下 unused-mut）。
        #[cfg(target_os = "windows")]
        let warnings = match pad_gate_warning {
            Some(w) => {
                let mut warnings = warnings;
                warnings.push(w);
                warnings
            }
            None => warnings,
        };
        for w in &warnings {
            self.log("warn", w.clone());
        }
        if engine.config().audio.mute_game {
            let (ok, msg) = audio::set_game_muted(true);
            self.log(if ok { "info" } else { "warn" }, msg);
        }
        // N5：与 v2-bot 约定的接口已落地——把 `execute` 里的长 Wait
        // 切成 ≤50ms 小片检查同一份 stop flag：`bot_stop` 置位后，
        // 当前动作最晚 50ms 内中断并先发中性状态，线程不再被最长 4s
        // 的 Wait 拖住；worker 循环的退出条件也用同一份 flag。
        let stop = Arc::new(AtomicBool::new(false));
        engine.set_stop_flag(Arc::clone(&stop));
        // 任务 7：PerfTrace 接线——引擎每 60s 的分段耗时经宿主日志通道
        // 进内存环（UI 日志页可见）+ 文件日志。锁序与现有代码一致
        //（引擎 → state，`apply_hot_config` 处同序嵌套）；`push_log` 内
        // 只做入环 + 事件发射 + 写盘入队，不阻塞 worker 线程。
        let perf_state = Arc::clone(&self.state);
        engine.set_perf_trace_sink(Box::new(move |line: &str| {
            lock(&perf_state).push_log("info", line);
        }));
        *lock(&self.engine) = Some(engine);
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
            st.maxed_count = 0;
            st.division = 0;
            st.rating = 0;
            st.hotkey_available = hotkey_available;
            st.last_action = None;
            st.last_error = None;
            st.starting = false;
            st.warnings = warnings;
            st.session_start = Some(SystemTime::now());
            st.session_terminal_written = false;
            st.push_log_full(
                "info",
                LogFields {
                    module: Some("bot_host"),
                    kind: Some("lifecycle"),
                    action: Some("start"),
                    session_id: Some(scenario_id.to_string()),
                    ..Default::default()
                },
                format!("启动场景 {scenario_id}"),
            );
            // G31 会话开始行（与终态行配对，检测非正常退出用）：
            // 进环 + 发事件 + 写文件，随后 fsync（终态锚点不能丢）。
            st.push_log_full(
                "info",
                LogFields {
                    module: Some("bot_host"),
                    kind: Some("lifecycle"),
                    action: Some("start"),
                    session_id: Some(scenario_id.to_string()),
                    ..Default::default()
                },
                format!(
                    "{}：场景 {scenario_id} · 版本 {} · pid {} ===",
                    file_log::SESSION_START_MARKER,
                    env!("CARGO_PKG_VERSION"),
                    std::process::id()
                ),
            );
            file_log::sync();
        }
        // G23：通知会话开始（摘要正文由宿主拼：当前状态快照）。
        let cfg_for_notify = self.load_config();
        let engine_for_summary = Arc::clone(&self.engine);
        let state_for_summary = Arc::clone(&self.state);
        self.notify.session_start(
            cfg_for_notify,
            Arc::new(move || {
                let (matches, key, maxed) = {
                    let guard = lock(&engine_for_summary);
                    match guard.as_ref() {
                        Some(e) => (e.matches_done(), e.key_matches_done(), e.maxed_count()),
                        None => (0, 0, 0),
                    }
                };
                let running = lock(&state_for_summary).running;
                format!(
                    "状态：{} · 场次 {}（关键 {}）· 满级 {}",
                    if running { "运行中" } else { "已停" },
                    matches,
                    key,
                    maxed
                )
            }),
            Arc::new(|level, msg| {
                // 推送层的 warn 回落到运行日志（不递归进 Feed）。
                file_log::write(level, msg);
            }),
        );
        self.notify
            .session_started(&format!("场景 {scenario_id} 已启动"));
        // B5：开始事件直发一条系统通知（用户主动操作、每会话一次，
        // 不走 Feed 的合并/配额；只受 SystemNotifications 总开关管辖）。
        self.notify_system("▶ 挂机已启动", &format!("场景 {scenario_id} 已启动"));
        let engine = Arc::clone(&self.engine);
        let state = Arc::clone(&self.state);
        let data_dir = self.data_dir.clone();
        let ring = Arc::clone(&self.frame_ring);
        let notify = Arc::clone(&self.notify);
        let sampling = Arc::clone(&self.sampling);
        let handle = thread::spawn(move || {
            worker_loop(engine, state, stop, data_dir, ring, notify, sampling)
        });
        lock(&self.state).worker = Some(handle);
        Ok(self.status())
    }

    /// 注册全局热键（N17）：成功返回 true 并把实例留在 `state.hotkey` 里
    /// 随会话存活，每拍由 worker 循环 `poll_hotkey` 消费；失败记 Warn
    /// 日志并返回 false。Linux 上恒 false（无钩子实现）。
    ///
    /// P1-6 根因：旧实现 `match GlobalHotkey::register(..) { Ok(_) => true }`
    /// 把实例当场丢弃——`Drop` 立即反注册并停泵线程，钩子只活了注册调用
    /// 这一瞬间，`hotkey_available` 纵使为 true，Ctrl+T 也永远触发不了；
    /// 且全仓没有任何一处调 `poll_outcome`，即便实例留住了按键也没人消费。
    fn register_hotkey(&self, engine: &BotEngine) -> bool {
        #[cfg(target_os = "windows")]
        {
            use v2_input::hotkey::{GlobalHotkey, HotkeyConfig as InputHotkeyConfig};
            // 旧实例先注销（上次会话结束时 `stop_inner` / `finish_worker`
            // 已取走，这里再取一次兜底——否则 `hook_shared` 仍被占着，
            // 注册必报“已有实例”。
            lock(&self.state).hotkey.take();
            // 注意：`engine.config().hotkey` 是 v2-core 的 `HotkeyConfig`
            //（i32 字段），与 v2-input 的 `HotkeyConfig`（u16/u8 字段）
            // 是两个同名不同类型，需转换后才能注册。
            let cfg = engine.config().hotkey.clone();
            // 越界值拒绝并回退默认（`from_config_values` 的契约），不用
            // clamp+as：clamp 会把 0x10054 静默截成 0xFFFF——一个永远
            // 匹配不到的键码，热键无声失效且无日志。
            let input_cfg = match InputHotkeyConfig::from_config_values(
                cfg.virtual_key,
                cfg.is_mouse,
                cfg.modifiers,
                cfg.enabled,
                cfg.resume_virtual_key,
                cfg.resume_is_mouse,
                cfg.resume_modifiers,
            ) {
                Some(c) => c,
                None => {
                    self.log(
                        "warn",
                        format!(
                            "全局热键配置越界（VirtualKey={} Modifiers={}），已回退默认 Ctrl+T",
                            cfg.virtual_key, cfg.modifiers
                        ),
                    );
                    InputHotkeyConfig::default()
                }
            };
            if !input_cfg.enabled {
                self.log(
                    "warn",
                    "全局热键已关闭（配置 Hotkey.Enabled=false），Ctrl+T 不可用，请用界面按钮暂停/停止",
                );
                return false;
            }
            match GlobalHotkey::register(input_cfg) {
                Ok(hk) => {
                    lock(&self.state).hotkey = Some(hk);
                    self.log(
                        "info",
                        format!("全局热键已注册：{}（暂停/再按停止）", input_cfg.display()),
                    );
                    true
                }
                Err(_) => {
                    // `InputError::HotkeyNotReady` 的文案还是 M1 时代的
                    // “尚未实现”，这里不原样引用；走到这里只剩两种可能：
                    // 钩子安装失败，或 5s 内泵线程未就绪（已有实例已在
                    // 上面取走，不会是它）。
                    self.log(
                        "warn",
                        "全局热键注册失败（钩子安装失败或泵线程未就绪），Ctrl+T 不可用，请用界面按钮暂停/停止",
                    );
                    false
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = engine;
            self.log(
                "warn",
                "全局热键未注册（当前平台不支持），Ctrl+T 不可用，请用界面按钮暂停/停止",
            );
            false
        }
    }

    /// 停止：置停止标志 → 最多等 `STOP_JOIN_TIMEOUT` join 线程（超时则放弃
    /// join 但标记已停，线程靠停止标志自行退出——N5：`set_stop_flag` 已接线，
    /// `execute` 里的长 Wait 切成 ≤50ms 小片检查同一份 flag，置位后最晚
    /// 50ms 内中断；`run_step` 的感知段（OCR+YOLO）在取帧后/执行前各有
    /// 一次停标志检查，不会刚置位又花一拍才退出；`do_restart_game` 的
    /// 等窗 120s 也已改为可打断，join 不用再为重启兜底；超时仍未退出的
    /// 线程靠 flag 自行退出，句柄留待下次 `bot_start` 时回收）。
    /// 未在跑时直接返回当前状态。另推停机通知 + 结束通知会话 + 取消游戏静音。
    pub fn stop(&self) -> BotStatus {
        let status = stop_inner(&self.engine, &self.state, &self.notify);
        // R1-②：停机即藏覆盖层（不只靠前端轮询边沿）。
        hide_net_overlay(&self.state);
        // 终态行由 `finish_worker` 按原因写，这里不再事后补孤零零的“已停止”。
        // G10-③：工作循环结束时也会恢复一次（引擎自停路径）；这里再调一次
        // 是幂等的（无记录直接返回），覆盖降级循环 / 循环已提前退出的路径。
        self.restore_pending_pads("停止后");
        status
    }

    /// 关闭应用前的完整收尾（主窗口关闭时由 `main.rs` 调用）。
    ///
    /// 之前点关闭后进程还留在任务管理器里：`net-overlay` 是启动时就建的第二
    /// 窗口，关掉主窗口不会关它，"最后一个窗口关闭即退出"因此永远不触发，
    /// 进程连同后台线程（工作循环 / 独立预览 / LAN 服务 / 网络监控）一起
    /// 挂在那里，下次安装还会被它占住 exe。这里把该停的都停掉、把停靠在
    /// 屏外的游戏窗口拉回来，再由调用方 `app.exit(0)` 结束进程。
    pub fn shutdown(&self) {
        // 工作循环：置停止位并等它收尾（停靠还原在 worker 退出路径里做，
        // 单次最长等 5s，超时只记日志不卡死）。
        let _ = self.stop();
        // 独立预览线程自己持着捕获器，不停会一直抓帧。
        self.stop_standalone_preview();
        // LAN 监控服务 + 网络监控线程。
        let _ = self.stop_lan_server();
        let _ = self.stop_net_monitor();
        // 手柄：把临时禁用的物理手柄恢复回去（未运行过也调一次，幂等）。
        self.restore_pending_pads("关闭应用时");
        // 兜底：worker 若在 join 超时内没退，停靠的窗口可能还停在屏外。
        #[cfg(target_os = "windows")]
        {
            let _ = crate::tools::rescue_game_window();
        }
        hide_net_overlay(&self.state);
    }

    /// 暂停（仅运行中有效；未在跑时直接返回当前状态）。
    ///
    /// 热键状态机同步（N17/C20，已落地，无待办）：引擎侧 `BotEngine::set_paused`
    /// 已调 `self.hotkey.sync_paused(on)`（v2-bot `engine.rs:472`），宿主侧
    /// `pause_inner` / `resume_inner` 也同步了 `GlobalHotkey` 自身的状态机；
    /// 旧 TODO 称“引擎侧未同步”已过时。2026-12-04 复验 P1-6（注入 Ctrl+T 无反应）
    /// 已按链路逐项核实——注册实例留存、泵线程 + 低级钩子、每拍 `poll_hotkey`
    /// 消费、`apply_hotkey_outcome` 执行、两侧 `sync_paused` 均无错；注入不生效
    /// 最可能是注入方式本身（如直接 PostMessage 发 WM_KEYDOWN 根本不进低级钩子），
    /// 留待用户人工按一次定性，不要为此改没问题的代码。
    pub fn pause(&self) -> BotStatus {
        pause_inner(&self.engine, &self.state)
    }

    /// 恢复（仅运行中有效；未在跑时直接返回当前状态）。
    /// 热键状态机同步见 `pause()` 上的说明。
    pub fn resume(&self) -> BotStatus {
        resume_inner(&self.engine, &self.state)
    }

    /// 单步：仅暂停中有效，下一轮 `tick` 跑一次决策后自动回到暂停
    ///（`BotEngine::request_step` 的语义；Linux 降级循环里无真帧可跑，
    /// 请求会被记下但无实际动作，不假装执行过）。
    pub fn step_once(&self) -> BotStatus {
        step_inner(&self.engine, &self.state)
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
        self.log_full(
            "info",
            "bot_host",
            "lifecycle",
            "switch_scenario",
            Some(scenario_id.to_string()),
            format!(
                "切换场景：{} → {scenario_id}",
                from.as_deref().unwrap_or("无")
            ),
        );
        Ok(self.status())
    }

    /// 每日统计：读 `data/daily-stats.json`，文件缺失或损坏时
    /// `DailyStatsStore` 从零开始，返回全零区间，不报错。
    /// 日期键按本机时区取（见 `local_utc_offset_secs`）。
    /// B1：`days` 为区间天数（1..=60，超界钳制；默认 7），`mode` 为模式
    /// id（空或 `"all"` = 全模式；否则只取该模式分桶的场次/时长，
    /// 关键场次/满级人数不按模式拆，过滤视图里为 0）。
    /// `week_total_*` 是区间合计（默认 7 天时即周合计；days=30 时为
    /// 30 天合计——字段名沿用旧契约，避免前端与 LAN 侧改名）。
    #[must_use]
    pub fn daily_stats(&self, n_days: usize, mode: &str) -> DailyStatsDto {
        let n_days = n_days.clamp(1, 60);
        let path = daily_stats_path(&self.data_dir);
        let offset = local_utc_offset_secs();
        let store = DailyStatsStore::new(&path).with_utc_offset(offset);
        let today = CalDate::from_system_time(SystemTime::now(), offset);
        let recent = store.get_recent_filtered(today, n_days, mode);
        let mut week_total_matches = 0;
        let mut week_total_seconds = 0.0;
        let days = recent
            .iter()
            .enumerate()
            .map(|(i, d)| {
                week_total_matches += d.matches;
                week_total_seconds += d.seconds;
                let date = today.add_days(i as i64 - (n_days as i64 - 1));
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
    /// G20：写盘后若引擎在跑，调契约 1 `apply_hot_config` 并返回回执
    ///（`applied` 已热更新的段 / `needs_restart` 需重启才生效的段）；
    /// 未在跑时回执为空并说明下次启动生效。
    pub fn save_config(&self, config: serde_json::Value) -> Result<SetConfigResult, String> {
        let text = serde_json::to_string(&config).map_err(|e| format!("配置序列化失败：{e}"))?;
        let cfg = AppConfig::from_json(&text).map_err(|e| format!("配置校验失败：{e}"))?;
        let path = config_path(&self.data_dir);
        // N3：静音开关拨动即生效（原版 `MainWindow.Audio.cs` `ChkMuteGame_Toggled`）——
        // 拨动时前端已直接调 `set_config` 落盘；这里对比旧值，翻转才有动作。
        // 旧配置读不到时按默认配置比对（不因此报错）。
        let old_mute = AppConfig::load_from(&path, false)
            .map(|c| c.audio.mute_game)
            .unwrap_or_else(|_| AppConfig::default().audio.mute_game);
        if path.exists() {
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            fs::copy(&path, &bak).map_err(|e| format!("备份旧配置失败：{e}"))?;
        }
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        self.log("info", "配置已保存");
        if old_mute != cfg.audio.mute_game {
            if lock(&self.state).running {
                // 运行中拨动：立即静音/恢复（`apply_hot_config` 不同步 audio，
                // 这里直接调才有即时效果；Linux 无 Core Audio 时跳过，不刷 warn）。
                #[cfg(target_os = "windows")]
                {
                    let (ok, msg) = audio::set_game_muted(cfg.audio.mute_game);
                    self.log(if ok { "info" } else { "warn" }, msg);
                }
            } else if cfg.audio.mute_game {
                // 未运行时拨开：只记原版日志行，开始挂机后自动生效。
                self.log(
                    "info",
                    "[设置] 挂机时静音游戏：已开启（开始挂机后自动生效）",
                );
            }
        }
        let report = match lock(&self.engine).as_mut() {
            Some(e) if lock(&self.state).running => Some(e.apply_hot_config(&cfg)),
            _ => None,
        };
        Ok(match report {
            Some(HotApplyReport {
                applied,
                needs_restart,
            }) => {
                if !applied.is_empty() {
                    self.log("info", format!("热更新已应用：{}", applied.join("、")));
                }
                if !needs_restart.is_empty() {
                    self.log(
                        "info",
                        format!("以下配置需重启挂机才生效：{}", needs_restart.join("、")),
                    );
                }
                SetConfigResult {
                    applied,
                    needs_restart,
                    message: "配置已保存".to_string(),
                }
            }
            None => SetConfigResult {
                applied: Vec::new(),
                needs_restart: Vec::new(),
                message: "配置已保存，下次启动挂机时生效".to_string(),
            },
        })
    }

    /// 运行日志：环形缓冲倒序取 `limit` 条（最新在前）。
    #[must_use]
    pub fn logs(&self, limit: usize) -> Vec<LogEntry> {
        logs_inner(&self.state, limit)
    }

    /// G30：预览帧（帧环里的最新 1 帧 PNG，base64）。无帧时返回 Err，
    /// 不返回旧帧/空白图。
    pub fn preview_frame(&self) -> Result<PreviewFrameDto, String> {
        let screen = lock(&self.state).last_screen.clone();
        let frame = self.frame_ring.lock().ok().and_then(|g| g.clone());
        match frame {
            Some(f) => Ok(PreviewFrameDto {
                png_base64: base64_encode(&f.png),
                width: f.width,
                height: f.height,
                black: f.black,
                at: chrono::DateTime::<chrono::Utc>::from(f.at).to_rfc3339(),
                screen,
            }),
            None => Err("暂无预览帧（挂机未启动或尚未收到第一帧）".to_string()),
        }
    }

    /// 独立预览：开启（表五“预览（用户已报）”）。
    ///
    /// 会话在跑时不另开线程，复用会话帧环，只回提示；已在跑时直接回提示，
    /// 不重复起线程；线程意外退出过（panic）时先回收再重起。成功返回一句
    /// 提示（前端当 transient 消息显示）；Linux 上捕获本身不支持，返回 Err。
    pub fn preview_start(&self) -> Result<String, String> {
        #[cfg(not(target_os = "windows"))]
        {
            Err("独立预览仅支持 Windows（屏幕捕获 DXGI/WGC 是 Windows API）".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            if lock(&self.state).running {
                return Ok("会话运行中，预览复用会话帧环".to_string());
            }
            // 线程意外退出过：回收句柄（join 掉 panic）再重起，否则
            // entry 永远占着 Some，preview_start 会一直谎称“已在运行”。
            let dead = lock(&self.preview)
                .as_ref()
                .map(|e| {
                    e.handle
                        .as_ref()
                        .map(JoinHandle::is_finished)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if dead {
                if let Some(mut entry) = lock(&self.preview).take() {
                    if let Some(handle) = entry.handle.take() {
                        let _ = handle.join();
                    }
                }
            } else if lock(&self.preview).is_some() {
                return Ok("预览已在运行".to_string());
            }
            let mode = self.load_config().capture_mode;
            let stop = Arc::new(AtomicBool::new(false));
            let last_error = Arc::new(Mutex::new(None));
            let ring = Arc::clone(&self.frame_ring);
            let data_dir = self.data_dir.clone();
            let handle = thread::Builder::new()
                .name("standalone-preview".to_string())
                .spawn({
                    let stop = Arc::clone(&stop);
                    let last_error = Arc::clone(&last_error);
                    move || {
                        standalone_preview_loop(stop, last_error, ring, data_dir, mode);
                    }
                })
                .map_err(|e| format!("独立预览线程启动失败：{e}"))?;
            *lock(&self.preview) = Some(StandalonePreview {
                stop,
                handle: Some(handle),
                last_error,
            });
            self.log("info", "独立预览已开启（未启动挂机，按游戏窗口取帧）");
            Ok("独立预览已开启".to_string())
        }
    }

    /// 独立预览：停止（置停止标志并 join 线程；`next_frame` 超时 500ms，
    /// 正常情况下 1s 内退出）。
    pub fn preview_stop(&self) {
        self.stop_standalone_preview();
    }

    /// 停掉独立预览线程（无线程时为空操作）。`start` 成功后也调它，
    /// 让会话 worker 独占捕获器。
    fn stop_standalone_preview(&self) {
        let entry = lock(&self.preview).take();
        if let Some(mut entry) = entry {
            entry.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = entry.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// 独立预览：状态（面板按无帧原因分态显示的依据）。
    #[must_use]
    pub fn preview_status(&self) -> PreviewStatusDto {
        let error_handle = lock(&self.preview)
            .as_ref()
            .map(|e| Arc::clone(&e.last_error));
        let standalone_running = lock(&self.preview)
            .as_ref()
            .map(|e| e.handle.as_ref().map(|h| !h.is_finished()).unwrap_or(false))
            .unwrap_or(false);
        let (has_frame, black, stale) = match self.frame_ring.lock().ok().and_then(|g| g.clone()) {
            Some(f) => (
                true,
                f.black,
                f.at.elapsed()
                    .map(|d| d >= frame_ring::STALE_AFTER)
                    .unwrap_or(false),
            ),
            None => (false, false, false),
        };
        PreviewStatusDto {
            running: standalone_running || lock(&self.state).running,
            error: error_handle.and_then(|e| lock(&e).clone()),
            has_frame,
            black,
            stale,
        }
    }

    /// G25：开始手动采样（按 `FrameDump.IntervalMs` 落盘到 `captures/<日期>/`）。
    /// Linux 上无帧可采，返回明确错误。
    pub fn manual_sample_start(&self) -> Result<String, String> {
        #[cfg(not(target_os = "windows"))]
        {
            Err("手动采样仅支持 Windows（Linux 上没有游戏画面可采）".to_string())
        }
        #[cfg(target_os = "windows")]
        {
            let cfg = self.load_config();
            let mut s = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
            s.active = true;
            s.interval_ms = cfg.frame_dump.interval_ms.max(2000) as i64;
            s.last_saved = None;
            Ok(format!(
                "手动采样已开始（每 {}ms 存一帧 → data/captures/<日期>/）",
                s.interval_ms
            ))
        }
    }

    /// G25：停止手动采样，返回本次已存帧数。
    pub fn manual_sample_stop(&self) -> Result<String, String> {
        let mut s = self.sampling.lock().unwrap_or_else(|e| e.into_inner());
        let n = s.saved_today;
        s.active = false;
        Ok(format!("手动采样已停止（今日已存 {n} 帧）"))
    }

    // -- M4 网络 -----------------------------------------------------------

    /// 目标表懒加载（首次调用时 `TargetStore::open`：文件不存在则播种
    /// 155 条服务器 + 5 个验证域并写盘）。返回一份快照。
    fn ensure_net_targets(&self) -> Result<Vec<ProbeTarget>, String> {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        Ok(guard.as_ref().expect("刚填入的目标表").targets.clone())
    }

    /// 改目标表：先保证已加载，在副本上改，写盘成功后再提交进内存
    ///（N6：写盘失败时内存保持原样，UI 不会显示“已改、重启后丢失”的列表）。
    fn update_net_targets<F>(&self, f: F) -> Result<Vec<ProbeTarget>, String>
    where
        F: FnOnce(&mut NetTargets) -> Result<(), String>,
    {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        let current = guard.as_mut().expect("刚填入的目标表");
        let mut next = NetTargets {
            targets: current.targets.clone(),
            next_id: current.next_id,
        };
        f(&mut next)?;
        save_net_targets(&self.data_dir, &next)?;
        *current = next;
        Ok(current.targets.clone())
    }

    /// 批量测速：目标表全部目标分批并行（每批 16 个，超时 1500ms，
    /// 与 `NetMonitor` 的单目标口径一致），失败记 -1，不抛错。
    /// 每批开始前检查 `net_measure_cancel` 的取消标志，置位即提前返回
    /// 已测部分（`net_measure_cancel` 命令置位）。
    pub fn measure_all(&self) -> Result<Vec<TargetResult>, String> {
        let targets = self.ensure_net_targets()?;
        self.measure_cancel.store(false, Ordering::Relaxed);
        let mut results: Vec<TargetResult> = Vec::with_capacity(targets.len());
        thread::scope(|s| {
            for chunk in targets.chunks(16) {
                if self.measure_cancel.load(Ordering::Relaxed) {
                    break;
                }
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|t| {
                        s.spawn(|| TargetResult {
                            id: t.id,
                            // O1：单目标测速走 v2-net 共用实现（与监控轮次同口径；
                            // 原来这里有一份与 monitor.rs 一字不差的 `measure_target`）。
                            ms: v2_net::measure_target_ms(t, Duration::from_millis(1500)),
                        })
                    })
                    .collect();
                for (i, h) in handles.into_iter().enumerate() {
                    let id = chunk[i].id;
                    results.push(h.join().unwrap_or(TargetResult { id, ms: -1 }));
                }
            }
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

    /// 取消正在进行的批量测速（无测速在跑时也是 Ok，幂等）。
    pub fn cancel_measure(&self) {
        self.measure_cancel.store(true, Ordering::Relaxed);
    }

    /// 目标表清单；`last_ms` 优先取监控实时值，监控停着时用最近一次批量测速
    /// 的结果，从没测过才是 -1。
    /// N7：加载失败时返回 Err（不再吞掉错误返回空数组——“确实没有目标”
    /// 与“加载失败”必须能区分，前端据此显示错误态）。
    pub fn net_target_list(&self) -> Result<Vec<TargetDto>, String> {
        let targets = self.ensure_net_targets()?;
        let measured = lock(&self.net_last_ms).clone();
        let net = lock(&self.net);
        let monitoring = net.monitoring();
        Ok(targets
            .iter()
            .map(|t| {
                let last_ms = if monitoring {
                    net.stats_for(t.id).current
                } else {
                    measured.get(&t.id).copied().unwrap_or(-1)
                };
                target_dto(t, last_ms)
            })
            .collect())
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
    /// N8：一个监控目标都没勾选时报错（不再报 `monitoring=true` 空转）；
    /// CSV 打不开时把 `NetMonitor::start` 的错误原样返回。
    pub fn start_net_monitor(&self, csv: bool) -> Result<(), String> {
        if lock(&self.net).monitoring() {
            self.log("info", "网络监控已在运行");
            return Ok(());
        }
        let targets = self.ensure_net_targets()?;
        if !targets.iter().any(|t| t.monitor) {
            return Err("没有勾选监控的目标：请先在目标表里勾选需要监控的目标".to_string());
        }
        lock(&self.net)
            .start(targets, csv)
            .map_err(|e| e.to_string())?;
        // G22：监控启动后顺手接抓包（Windows Npcap；失败只记 warn，
        // 监控仍以 TCP/ICMP 探测跑，不挡启动）。
        match lock(&self.net).start_capture() {
            Ok(()) => self.log("info", "网络抓包已接线（Npcap）"),
            Err(e) => self.log(
                "warn",
                format!("网络抓包未接上（{e}），监控以 TCP/ICMP 探测跑"),
            ),
        }
        self.log("info", "网络监控已启动");
        Ok(())
    }

    /// 停止实时监控（未在跑时也是 Ok，幂等）。
    pub fn stop_net_monitor(&self) -> Result<(), String> {
        lock(&self.net).stop();
        self.log("info", "网络监控已停止");
        Ok(())
    }

    /// 对局小结（G22）：`NetMonitor` 的会话跟踪结算后进 recent（新的在前，
    /// 最多 20 条）；未监控 / 未结算时为空数组，不编造。
    #[must_use]
    pub fn recent_matches(&self) -> Vec<MatchSummaryDto> {
        lock(&self.net)
            .recent_matches()
            .iter()
            .map(MatchSummaryDto::from)
            .collect()
    }

    /// 强制 P2P 状态（实读规则，不读配置）。
    #[must_use]
    pub fn p2p_status(&self) -> P2pStatus {
        P2pStatus {
            enabled: v2_net::p2p_enabled(),
            tcp_enabled: v2_net::p2p_tcp_enabled(),
            diagnose: v2_net::p2p_diagnose(),
            exe_path: {
                #[cfg(target_os = "windows")]
                {
                    crate::tools::locate_game_bin_dir(self).map(|d| {
                        d.join(crate::tools::GAME_EXE)
                            .to_string_lossy()
                            .into_owned()
                    })
                }
                #[cfg(not(target_os = "windows"))]
                {
                    None
                }
            },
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
/// 不克隆 160 条目标表：锁内直接对目标表切片算计数（网络页与覆盖层
/// 每秒各调一次，之前每次全量克隆 160 个 `ProbeTarget` 再逐个查统计）。
/// 锁顺序：net_targets → net_last_ms → net，与 `net_target_list` 的
/// 相对顺序一致；没有代码在持 net / net_last_ms 时再拿 net_targets，
/// 不引入新的嵌套环。
fn net_status_inner(host: &BotHost) -> NetStatus {
    let mut guard = lock(&host.net_targets);
    if let Err(e) = load_net_targets_if_needed(&host.data_dir, &mut guard) {
        return NetStatus {
            reason: format!("目标表加载失败：{e}"),
            ..NetStatus::default()
        };
    }
    let targets = guard.as_ref().expect("刚填入的目标表").targets.as_slice();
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
    // 三个通道状态：从监控统计里推导（有成功样本 → ok；只有失败样本 → down；
    // 无样本/未监控 → unknown，不编造）。
    let net = lock(&host.net);
    let channel = |pred: &dyn Fn(&ProbeTarget) -> bool| -> String {
        let mut any = false;
        let mut any_ok = false;
        for t in targets.iter().filter(|t| pred(t)) {
            let s = net.stats_for(t.id);
            if s.ok + s.fail > 0 {
                any = true;
                if s.ok > 0 {
                    any_ok = true;
                }
            }
        }
        if any_ok {
            "ok".to_string()
        } else if any {
            "down".to_string()
        } else {
            "unknown".to_string()
        }
    };
    let game_channel = channel(&|t| t.kind == TargetKind::Game);
    let update_source_channel = channel(&|t| t.kind == TargetKind::Update);
    let github_channel = channel(&|t| {
        t.domain.as_deref().is_some_and(|d| {
            d == "github.com" || d == "api.github.com" || d == "raw.githubusercontent.com"
        })
    });
    drop(net);
    // G22：抓包/STUN/内存读已接线时（`capture_attached`），快照 note 里
    // 已写“抓包已接线”，不再追加未接线标注；未接线时才如实标注
    //（监控仍以 TCP/ICMP 探测跑，延迟非游戏内实测）。
    let mut note = snap.note.clone();
    let capture_attached = {
        let net = lock(&host.net);
        net.capture_attached()
    };
    if monitoring && !capture_attached && !note.contains("未接线") {
        if !note.is_empty() {
            note.push('；');
        }
        note.push_str(
            "抓包/STUN/内存读未接线：延迟为 TCP/ICMP 探测值，非游戏内实测；\
             对局流量、STUN、游戏内 ping 暂无数据",
        );
    }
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
        note,
        curve: snap.curve.clone(),
        recent_matches: host.recent_matches(),
        game_channel,
        github_channel,
        update_source_channel,
    }
}

/// 星期简称：`CalDate` 的 unix 天数 0 = 1970-01-01 周四。
fn weekday_label(date: CalDate) -> &'static str {
    let idx = (date.to_unix_days() + 4).rem_euclid(7);
    WEEKDAY_LABELS[idx as usize]
}

/// 把一次 `poll_side_channels` 的结果落到宿主状态（记日志 / 更新 `last_error`）。
fn apply_side_channel(st: &mut HostState, outcome: &SideChannelOutcome) {
    // G15②：场景子流程攒下的日志行（满级换人巡逻逐人日志等）。
    for line in &outcome.logs {
        st.push_log("info", line.clone());
    }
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
        // 真重启由 Windows worker 循环内的 `do_restart_game` 执行；
        // 这里只记一条日志（降级循环里由调用方另记“无法执行”的错误）。
        st.push_log("info", "场景请求重启游戏");
    }
}

/// G23：通知事件观测器（宿主可观测的状态变迁 → Feed 事件）。
/// 每拍读契约 6 的 getter：场次/关键场次/满级上涨、停机、last_error 变化。
/// 只记“上次看到的值”，不存引擎内部状态；观测本身 <1ms，不占节拍预算。
struct NotifyWatcher {
    prev_matches: u32,
    prev_key: u32,
    prev_maxed: u32,
    prev_error: Option<String>,
    stopped_sent: bool,
}

impl NotifyWatcher {
    fn new() -> Self {
        Self {
            prev_matches: 0,
            prev_key: 0,
            prev_maxed: 0,
            prev_error: None,
            stopped_sent: false,
        }
    }

    /// 观测一拍。`stopped` 为引擎自停标志；`error` 为本拍的 last_error。
    fn observe(
        &mut self,
        feed: &Feed,
        matches: u32,
        key: u32,
        maxed: u32,
        stopped: bool,
        error: Option<&str>,
    ) {
        if matches > self.prev_matches || key > self.prev_key {
            let key_match = key > self.prev_key;
            feed.match_done("", key_match, matches, key);
        }
        if maxed > self.prev_maxed {
            feed.max_level("检出满级球员", maxed);
        }
        self.prev_matches = matches;
        self.prev_key = key;
        self.prev_maxed = maxed;
        if let Some(e) = error {
            if self.prev_error.as_deref() != Some(e) {
                self.prev_error = Some(e.to_string());
                feed.error(e);
            }
        }
        if stopped && !self.stopped_sent {
            self.stopped_sent = true;
            feed.stopped(&format!("场次 {matches}（关键 {key}）· 满级 {maxed}"));
        }
    }
}

/// G39：异常升级转储（契约 5 触发时）：最新帧 + 状态快照 + 最近日志打包落盘
/// `data/dumps/<yyyyMMdd-HHmmss>/`（frame.png / status.json / logs.txt）。
/// 帧环里没帧时只落 status + logs，不报错。
fn save_failure_dump(data_dir: &Path, ring: &FrameRing, state: &Arc<Mutex<HostState>>) -> String {
    let now = Local::now();
    let dir = data_dir
        .join("dumps")
        .join(now.format("%Y%m%d-%H%M%S").to_string());
    if fs::create_dir_all(&dir).is_err() {
        return "转储失败：创建目录失败".to_string();
    }
    let mut saved = Vec::new();
    if let Some(frame) = ring.lock().ok().and_then(|g| g.clone()) {
        if fs::write(dir.join("frame.png"), &frame.png).is_ok() {
            saved.push("frame.png");
        }
    }
    let (logs, last_error) = {
        let st = lock(state);
        (
            st.logs
                .iter()
                .map(|l| format!("[{}] [{}] {}", l.ts, l.level, l.message))
                .collect::<Vec<_>>()
                .join("\n"),
            st.last_error.clone(),
        )
    };
    let status = serde_json::json!({
        "at": now.format("%Y-%m-%d %H:%M:%S").to_string(),
        "last_error": last_error,
    });
    if fs::write(dir.join("status.json"), status.to_string()).is_ok() {
        saved.push("status.json");
    }
    if fs::write(dir.join("logs.txt"), logs).is_ok() {
        saved.push("logs.txt");
    }
    format!("异常转储已保存：{}（{}）", dir.display(), saved.join("、"))
}

/// 会话终态原因（G31：停机原因是一等公民，禁止用自由文本）。
/// 原因必须在退出路径上产生，不能靠事后推断——各循环在 `break` 处定原因，
/// `finish_worker` 只负责把它写出来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopReason {
    /// 用户点停止（GUI / LAN / 热键）。
    UserStop,
    /// 引擎自停（`is_stopped`，含熔断、场景完成）。
    EngineStop,
    /// worker 线程 panic（已被 `catch_unwind` 捕获）。
    WorkerPanic,
    /// 装配失败降级后退出（降级循环因 stop 标志退出，但 `last_error` 非空）。
    DegradedExit,
    /// 手柄绑定硬失败（ViGEm 连接失败）：不再退降级循环空转，
    /// 直接结束会话（复验 3 任务 3：`running=true` 空转到用户手动停，
    /// 状态栏与日志都不一致）。
    /// 只在 Windows 上构造（`worker_loop_windows`）；Linux 上无调用方，
    /// `#[allow(dead_code)]` 压住跨平台死代码警告。
    #[allow(dead_code)]
    PadBindFailed,
    /// 应用退出（`BotHost::drop`，挂机仍在跑时）。
    AppExit,
}

impl StopReason {
    fn label(self) -> &'static str {
        match self {
            Self::UserStop => "用户停止",
            Self::EngineStop => "引擎自停",
            Self::WorkerPanic => "后台线程 panic（已捕获）",
            Self::DegradedExit => "降级退出",
            Self::PadBindFailed => "手柄绑定失败",
            Self::AppExit => "应用退出",
        }
    }

    /// 终态行级别：熔断自停为 warn（`last_error` 含“熔断”时），其余按原因。
    fn level(self, st: &HostState) -> &'static str {
        match self {
            Self::WorkerPanic | Self::PadBindFailed => "error",
            Self::DegradedExit => "warn",
            Self::EngineStop if st.last_error.as_deref().is_some_and(|e| e.contains("熔断")) => {
                "warn"
            }
            _ => "info",
        }
    }
}

/// 运行时长：≥1h 记 `3h42m`，≥1m 记 `42m07s`，否则记 `15s`。
fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// 会话终态行（固定格式，便于 grep 取证）：
/// `=== 会话结束：原因=用户停止 · 场次 12（关键 3）· 满级 1 · 运行时长 3h42m ===`
/// panic / 降级退出 / 手柄绑定失败时附最后一条错误。
fn session_terminal_line(st: &HostState, reason: StopReason) -> (&'static str, String) {
    let runtime = st
        .session_start
        .map(|t| {
            format_duration(
                SystemTime::now()
                    .duration_since(t)
                    .unwrap_or_default()
                    .as_secs(),
            )
        })
        .unwrap_or_else(|| "-".to_string());
    let mut msg = format!(
        "{}：原因={} · 场次 {}（关键 {}）· 满级 {} · 运行时长 {} ===",
        file_log::SESSION_END_MARKER,
        reason.label(),
        st.matches_done,
        st.key_matches,
        st.maxed_count,
        runtime
    );
    if matches!(
        reason,
        StopReason::WorkerPanic | StopReason::DegradedExit | StopReason::PadBindFailed
    ) {
        if let Some(e) = &st.last_error {
            msg.push_str(&format!(" · 最后错误：{e}"));
        }
    }
    (reason.level(st), msg)
}

/// 心跳行（只写文件，不进内存环，避免刷屏）：定位死亡时间的 30 分钟窗口。
fn heartbeat_line(st: &HostState) -> String {
    format!(
        "心跳：仍在运行 · 场次 {} · 场景 {} · 最后动作：{}",
        st.matches_done,
        st.active_scenario.as_deref().unwrap_or("-"),
        st.last_action.as_deref().unwrap_or("无")
    )
}

/// 后台线程退出时的收尾：只有当前代的线程才能落 `running=false`
///（`stop` 的 Arc 身份区分新旧会话，防止已超时的旧线程把新会话的状态抹掉）。
/// 同时写会话终态行（原因由调用方在退出路径上定）；终态行每个会话只写一次
///（`session_terminal_written`），`stop_inner` 先置 `running=false` 也不影响。
fn finish_worker(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>, reason: StopReason) {
    let mut st = lock(state);
    if !Arc::ptr_eq(&st.stop, stop) {
        return;
    }
    st.running = false;
    // 热键随会话结束注销（引擎自停/panic 路径不走 `stop_inner`，旧实例
    // 留在这里会占着 `hook_shared`，挡下一次 `register_hotkey`）。
    #[cfg(target_os = "windows")]
    {
        st.hotkey.take();
        st.hotkey_available = false;
    }
    if st.session_start.is_some() && !st.session_terminal_written {
        st.session_terminal_written = true;
        let (level, msg) = session_terminal_line(&st, reason);
        // 进环 + 发事件 + 写文件，随后 fsync（终态行是取证锚点）。
        st.push_log(level, msg);
        file_log::sync();
        // 会话结束时轻量清理：只删超期文件（不数文件数）。
        file_log::cleanup_expired();
    }
    drop(st);
    // R1-②：会话结束（引擎自停 / 降级退出 / panic）也藏覆盖层——
    // 这条路不走 `BotHost::stop`，前端轮询边沿是唯一的另一条路。
    hide_net_overlay(state);
}

/// R1-① 手柄后端启动门禁（Windows）：`Err` = 不可用，直接拦启动；
/// `Ok(Some(warn))` = 无法核实，放行但把警告顶到状态栏。
///
/// 核实（先对源码核实再改，不要盲目跟单）：
/// - 校验的是“代理 DLL 已投放”，不是“有几台实体手柄”：XInputProxy 的唯一
///   读者是游戏目录里的代理 DLL，它喂合成状态并不需要实体手柄——
///   `rust/xinput-proxy` 的 `bot_owns` 只校验共享内存快照（magic / ACTIVE /
///   心跳新鲜），快照非空闲时直接回填合成状态并返回成功，全程不调真实
///   XInput；空闲时才透传真实手柄（无实体手柄时真实侧返回未连接，但空闲
///   本来就是“无输入”，行为正确）。所以实体手柄数为 0 是合法的纯 AFK 配置，
///   拿设备数拦启动会误伤；复验报告 §五“XInputProxy 需要真实手柄”的推断
///   与代理源码不符，真正的原因是游戏目录里没有代理 DLL——用户 2026-12-04
///   为修实体手柄故障把游戏目录的代理 DLL 撤掉了（恢复 .bak），此后 bot
///   写共享内存无人读，游戏收不到任何输入，只能靠“场次一直是 0”发现。
/// - ViGEm 校验两项（复验 3 任务 3）：驱动是否已装（`is_driver_installed`，
///   读注册表服务项）+ 当前进程是否已提权。`\\.\ViGEmBus` 只有管理员才能
///   打开，asInvoker 下 `vigem_connect` 必然因拒绝访问失败（实机观测
///   0x20000000），驱动本身可能是好的——未提权必须在启动前直接拦下并明说
///   “以管理员身份运行”，不得放行后让工作循环去撞 0x20000000 再降级空转。
///   门禁里不重复连一次（将来 worker 里再连一次会造成虚拟手柄闪断重建；
///   真正的连接失败由工作循环直接结束会话，不再退降级循环，见下）。
/// - 游戏目录定位不到时不硬拦：游戏可能装在自定义位置，门禁无法核实；
///   此时只警告，启动后另有工作循环里的 `proxy_seen` 看门狗兜底。
/// ViGEmBus 服务是否真的在运行（`is_driver_installed` 只查注册表键）。
/// 用 `sc query`：输出是本地代码页，但状态词 "RUNNING" 是 ASCII，直接匹配即可；
/// 查不到（sc 不在/被裁剪）时按"在运行"处理，避免误拦。
#[cfg(target_os = "windows")]
fn vigem_bus_running() -> bool {
    std::process::Command::new("sc")
        .args(["query", "ViGEmBus"])
        .output()
        .map(|o| {
            let out = String::from_utf8_lossy(&o.stdout);
            out.contains("RUNNING")
        })
        .unwrap_or(true)
}

#[cfg(target_os = "windows")]
fn check_pad_backend_gate(
    host: &BotHost,
    backend: PadBackendKind,
) -> Result<Option<String>, String> {
    match backend {
        PadBackendKind::Vigem => {
            if !VigemPad::is_driver_installed() {
                return Err("手柄后端 ViGEm 不可用：未检测到 ViGEmBus 驱动，请安装 ViGEmBus，或把手柄后端切回 XInputProxy"
                    .to_string());
            }
            // is_driver_installed 只查注册表键（驱动"装过"），不代表驱动正在运行。
            // 服务停着时连接必然返回 0x20000000，旧版放行后工作循环才失败，
            // 用户只看到"手柄绑定失败"一句话，根本不知道该 sc start。
            if !vigem_bus_running() {
                return Err("手柄后端 ViGEm 不可用：ViGEmBus 驱动已安装但服务没在运行（连接会返回 0x20000000）。\
请重启电脑让它自动启动，或用管理员命令 `sc start ViGEmBus`；也可以把手柄后端切回 XInputProxy（代理 DLL 无需驱动）"
                    .to_string());
            }
            // ViGEmBus 设备只有管理员才能打开：asInvoker 下连接必然失败，
            // 驱动装没装与此无关（实机上表现为 vigem_connect 返回 0x20000000）。
            // 启动前直接拦下，别放行后空转。
            if !is_elevated() {
                return Err("手柄后端 ViGEm 需要管理员权限：ViGEmBus 设备（\\\\.\\ViGEmBus）只有管理员才能打开，当前以普通权限运行，连接会失败（0x20000000）——这不是驱动没装。请以管理员身份运行本程序，或把手柄后端切回 XInputProxy"
                    .to_string());
            }
            Ok(None)
        }
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
            match crate::tools::locate_game_bin_dir(host) {
                None => Ok(Some(
                    "未定位到游戏目录，无法确认代理 DLL 是否已投放（手柄输入可能无效）：请确认游戏已安装，或在设置里指定游戏路径"
                        .to_string(),
                )),
                Some(bin) => {
                    let dll = bin.join(crate::tools::PROXY_DLLS[0]);
                    if dll.is_file() {
                        // 代理已投放：顺手校一次 ini 里的目标进程名。旧版 v2 写成
                        // `eFootball`（缺 .exe），代理按 exe 全名精确比对 → 永远
                        // 判"非目标"、从不接管，游戏里按键没反应。
                        Ok(crate::tools::ensure_proxy_ini(&bin))
                    } else {
                        Err(format!(
                            "手柄后端 XInputProxy 不可用：游戏目录里没有代理 DLL（{} 缺失），游戏收不到 bot 的手柄输入；请先用「工具 → 投放代理 DLL」投放并完全重启游戏，或把手柄后端切到 ViGEm",
                            dll.display()
                        ))
                    }
                }
            }
        }
    }
}

/// R1-② 停机时藏起覆盖层（尽力而为，失败静默）：覆盖层窗口随应用创建、
/// 生命周期与会话无关，只靠前端轮询边沿同步显隐会漏掉引擎自停 / LAN 停机
/// 等路径；宿主侧在 `stop()` 与 `finish_worker()` 里各藏一次兜底。
/// 进程内只有一个 net-overlay（main.rs setup 里建一次），不存在“每次启动
/// 又建一个”的泄漏；复验见到的多余隐藏窗口是跨进程残留（旧进程未退出），
/// 进程内关不掉别人的窗口，不跨进程清理。
fn hide_net_overlay(state: &Arc<Mutex<HostState>>) {
    let app = lock(state).emitter.clone();
    if let Some(app) = app {
        if let Some(window) = app.get_webview_window("net-overlay") {
            let _ = window.hide();
        }
    }
}

/// 每拍轮询一次全局热键（仅 Windows；Linux 上无钩子）。
/// 钩子回调只把动作发进 channel，这里消费并按 `HotkeyState` 折算语义；
/// 未注册 / 无待处理动作时返回 `None`。每拍最多消费一个动作（连按
/// 两下暂停+停止会分两拍执行，天然防抖）。
#[cfg(target_os = "windows")]
fn poll_hotkey(state: &Arc<Mutex<HostState>>) -> Option<v2_input::hotkey::HotkeyOutcome> {
    lock(state).hotkey.as_mut()?.poll_outcome()
}

/// 执行一次热键动作（worker 循环顶调用）。`Pause` / `Resume` 走与 GUI
/// 按钮同口径的 `pause_inner` / `resume_inner`（含引擎 `HotkeyState`
/// 同步）；`Stop` 只置 worker 的 stop 标志，循环顶随即以 `UserStop`
/// 退出——终态原因保持“用户停止”，不走引擎自停。
/// 返回 `true` 表示调用方应立即 `continue`（Stop 已置位，直接回循环顶退出）。
#[cfg(target_os = "windows")]
fn apply_hotkey_outcome(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    outcome: v2_input::hotkey::HotkeyOutcome,
) -> bool {
    use v2_input::hotkey::HotkeyOutcome;
    match outcome {
        HotkeyOutcome::Pause => {
            pause_inner(engine, state);
            false
        }
        HotkeyOutcome::Resume => {
            resume_inner(engine, state);
            false
        }
        HotkeyOutcome::Stop => {
            stop.store(true, Ordering::Relaxed);
            lock(state).push_log("info", "热键 Ctrl+T：已停止");
            true
        }
    }
}

/// worker 循环的共享依赖（打包成结构，避免参数过多；Windows 真机循环
/// 与降级循环共用同一份）。
struct LoopDeps {
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
}

/// 后台线程入口：Windows 走真机循环，Linux 走降级循环。
/// 降级循环本身不分平台（Windows 上外设装配失败时也退到它），
/// 只是失败原因不同：Linux 是捕获不可用，Windows 是装配中某步失败。
fn worker_loop(
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
) {
    let deps = LoopDeps {
        engine,
        state,
        stop,
        data_dir,
        ring,
        notify,
        sampling,
    };
    // Linux 降级循环不需要模型目录（Windows 真机循环才用它找 models），
    // 但转储（G39）仍需真 data_dir，所以不丢弃，直接传下去。
    #[cfg(target_os = "windows")]
    return worker_loop_windows(deps);
    #[cfg(not(target_os = "windows"))]
    {
        // 先调一次 `open_capturer(0)` 拿到 Linux 上真实的失败原因。
        let reason = {
            let guard = lock(&deps.engine);
            match guard.as_ref() {
                Some(e) => match e.open_capturer(0) {
                    Ok(_) => "捕获器意外可用，但本机无手柄/视觉管线，降级为空转".to_string(),
                    Err(err) => err.to_string(),
                },
                None => return,
            }
        };
        worker_loop_degraded(deps, reason);
    }
}

/// 降级循环（Linux 常态；Windows 外设装配失败时的退路）：
/// 捕获/手柄不可用是已知事实，不伪造动作、不 panic。
/// `reason` 已记进 `last_error`；之后每 200ms 只轮询边信道
///（无观测时场景不会置位），`bot_status` 如实报 `running=true` 但
/// `last_error` 非空。
///
/// N3：每拍包 `catch_unwind`——`poll_side_channels` 一旦 panic，线程不再
/// 静默死亡：记 error 日志、调 `finish_worker` 清理状态后退出，
/// UI 不会一直显示“运行中但 bot 已死”，且可以重新启动。
fn worker_loop_degraded(deps: LoopDeps, reason: String) {
    let LoopDeps {
        engine,
        state,
        stop,
        data_dir,
        ring,
        notify,
        sampling: _sampling,
    } = deps;
    lock(&state).note_error(reason);
    let mut watcher = NotifyWatcher::new();
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let stop_reason = loop {
        if stop.load(Ordering::Relaxed) {
            // 降级循环因 stop 标志退出：`last_error` 非空（装配失败的原因）
            // 即降级退出，否则是用户停止。
            break if lock(&state).last_error.is_some() {
                StopReason::DegradedExit
            } else {
                StopReason::UserStop
            };
        }
        // N17：热键每拍轮询一次（仅 Windows；Linux 上无钩子，整段编译掉）。
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(&state) {
            if apply_hotkey_outcome(&engine, &state, &stop, outcome) {
                continue;
            }
        }
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(&state));
            file_log::write("info", &line);
        }
        // 每拍的 panic 边界：闭包只借 engine/state 的 Arc，不跨 panic 持锁。
        let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (outcome, stopped, counters, dump) = {
                let mut guard = lock(&engine);
                let e = guard.as_mut()?;
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    // O1：直接取数值版组别；旧写法 `e.division()` 是
                    // `"Division 8"` 展示串，`parse::<i32>()` 恒失败，
                    // `BotStatus.division` 恒为 0。
                    e.division_number(),
                    e.rating(),
                    e.last_page_label().to_string(),
                );
                let dump = e.take_failure_dump_request();
                (outcome, stopped, counters, dump)
            };
            // 缓存写回（合入 HEAD 的 `bot_status` 缓存读）：`bot_status` 不抢
            // 引擎锁，只读这里；worker 每拍把计数/暂停/停机写回。
            {
                let mut st = lock(&state);
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.paused = counters.4;
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32; // O1: counters.6 已是数值版组别
                st.rating = counters.7 as i32;
                st.last_screen = Some(counters.8.clone());
                st.engine_stopped = stopped;
            }
            apply_side_channel(&mut lock(&state), &outcome);
            // 降级循环（Linux / 装配失败）执行不了真重启：如实记错误，
            // 引擎侧已按失败回调场景、熔断 3 次后停用。
            if outcome.restart_requested {
                lock(&state)
                    .note_error("重启游戏仅支持 Windows（降级循环无法执行重启）".to_string());
            }
            watcher.observe(
                &notify,
                counters.0,
                counters.1,
                counters.3,
                stopped,
                lock(&state).last_error.as_deref(),
            );
            if dump {
                let msg = save_failure_dump(&data_dir, &ring, &state);
                lock(&state).push_log("warn", msg);
            }
            Some(stopped)
        }));
        match tick {
            Ok(Some(true)) | Ok(None) => break StopReason::EngineStop,
            Ok(Some(false)) => {}
            Err(e) => {
                lock(&state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
        thread::sleep(TICK_INTERVAL);
    };
    finish_worker(&state, &stop, stop_reason);
}

/// Windows 真机循环的每拍状态（G09/G11/G24/G25/G30 共用的可变状态）。
#[cfg(target_os = "windows")]
struct WindowsTickState {
    capturer: frame_ring::TappingCapturer,
    stale: Arc<Mutex<StaleTracker>>,
    /// 上次尝试重建捕获器的时刻（节流：失败后 5s 内不重复尝试，避免每拍重建）。
    last_rebuild_attempt: Option<Instant>,
    /// 上次提示「重建时找不到游戏窗口」的时刻（每 60s 一条，不刷屏）。
    last_hwnd_gone: Option<Instant>,
    parker: Option<parker::Parker>,
    /// G-虚拟显示器：本次会话的停靠目标（重停靠时沿用；默认屏外）。
    park_target: parker::ParkTarget,
    /// G-虚拟显示器：本次会话是否用了虚拟屏停靠（结束时 `try_disable` 用）。
    virtual_parked: bool,
    blind: parker::ParkedBlindWatch,
    last_blind: Instant,
    /// 盲视触发过还原后，本会话不再重新停靠（避免“停靠→黑帧→还原→停靠”死循环）。
    blind_unparked: bool,
    watcher: NotifyWatcher,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
    data_dir: PathBuf,
    hwnd: isize,
    /// 捕获后端是否为进程内 WGC（停靠后仍能取到屏外窗口画面；DXGI 整屏不行）。
    backend_wgc: bool,
    /// R1-① XInputProxy 看门狗：会话开始 30s 后查一次 `proxy_seen`（游戏进程
    /// 是否真的在读共享内存）；`None` = 非代理后端，不查。查过一次后置 `None`。
    proxy_seen_deadline: Option<Instant>,
    /// 看门狗已查过（只报一次，不每拍刷屏）。
    proxy_seen_checked: bool,
    /// G32：上次尝试重建手柄的时刻（重建失败后 2s 内不重复重建；
    /// C# 重建失败后等 2000ms 才下一轮，v2 节拍约 200ms，不节流会每拍重建）。
    pad_last_rebuild_attempt: Option<Instant>,
    /// G32：代理 `proxy_seen` 下次周期检查时刻（首次检查后每 30s 查一次；
    /// `None` = 非代理后端，不查）。
    proxy_seen_next_check: Option<Instant>,
    /// G32：代理重建已发出、待下次 `proxy_seen` 检查裁决（`reclaim` 无返回值，
    /// verdict 必须延迟到下次检查：fresh → 重建成，stale → 重建失败）。
    proxy_rebuild_pending_verdict: bool,
    /// G32：会话是否配了隐藏物理手柄（ViGEm 重建时按 C# 口径重藏一次）。
    hide_physical: bool,
}

/// R1-① XInputProxy 看门狗：会话开始后多久查一次 `proxy_seen`，以及“新鲜”的判定窗口。
#[cfg(target_os = "windows")]
const PROXY_SEEN_CHECK_DELAY: Duration = Duration::from_secs(30);
#[cfg(target_os = "windows")]
const PROXY_SEEN_FRESH_MS: u64 = 5_000;

/// 工作循环里的手柄输出（W3-B(b)）：按 `AppConfig.Pad.Backend` 二选一，
/// 引擎只认 `PadSink`，不知道具体后端。
#[cfg(target_os = "windows")]
enum WorkerPad<'m> {
    /// XInputProxy：写共享内存，游戏目录里的代理 DLL 消费。
    Proxy(v2_input::PadWriter<'m>),
    /// ViGEmBus：直连虚拟手柄驱动。
    Vigem(VigemPad),
}

#[cfg(target_os = "windows")]
impl WorkerPad<'_> {
    /// R1-①：XInputProxy 下游戏进程是否真的在读共享内存
    ///（`proxy_seen_ms` 新鲜，代理每次消费/透传都会回写）；ViGEm 不走共享内存，恒 true。
    fn proxy_seen(&self, now_ms: u64, within_ms: u64) -> bool {
        match self {
            Self::Proxy(w) => w.proxy_seen(now_ms, within_ms),
            Self::Vigem(_) => true,
        }
    }

    /// G32：取走本拍 ViGEm 提交失败次数（宿主按拍折叠成一次失败事件
    /// 喂给 `PadRebuildTracker`）；代理提交永不失败，恒 0。
    fn take_pad_submit_failures(&mut self) -> u32 {
        match self {
            Self::Proxy(_) => 0,
            Self::Vigem(v) => v.take_submit_failures(),
        }
    }

    /// G32：最近一次提交失败的原文（日志行「连续第 N 次：…」用；
    /// 代理恒 `None`，日志改用 `proxy_seen` 陈旧说明）。
    fn last_pad_submit_error(&self) -> Option<String> {
        match self {
            Self::Proxy(_) => None,
            Self::Vigem(v) => v.last_submit_error_text(),
        }
    }
}

#[cfg(target_os = "windows")]
impl PadSink for WorkerPad<'_> {
    fn publish(&mut self, state: &v2_input::PadState) {
        match self {
            Self::Proxy(w) => {
                let _ = w.publish(state);
            }
            Self::Vigem(v) => v.publish(state),
        }
    }
    fn heartbeat(&mut self, now_ms: u64) {
        match self {
            Self::Proxy(w) => w.heartbeat(now_ms),
            Self::Vigem(v) => v.heartbeat(now_ms),
        }
    }
    fn panic_release(&mut self) {
        match self {
            Self::Proxy(w) => w.panic_release(),
            Self::Vigem(v) => v.panic_release(),
        }
    }
}

/// 恢复真实手柄禁用记录并记日志（G10-③；`BotHost::restore_pending_pads`
/// 与工作循环共用同一份实现）。触发条件与原版一致（`MainWindow.Navigation.cs`
/// `EnsurePadEnvironmentAsync` / `MainWindow.xaml.cs:566`
/// `RestoreDisabledPadsIfNeeded`）：禁用记录 **或** 实机扫描到已禁用手柄
/// 任一成立即恢复——记录丢失时扫描兜底（`has_disabled_gamepad`）。
/// 恢复前先推原版检测行（触发点文案与原版一致：启动时 / 停止后 /
/// Worker 断开时）。无记录且无已禁用节点时直接返回；恢复失败时记录保留、
/// 记 warn 给出提权方案，绝不静默丢弃。
#[cfg(target_os = "windows")]
fn restore_pads_logged(state: &Arc<Mutex<HostState>>, data_dir: &Path, trigger: &str) {
    if !has_pending_restore(data_dir) && !has_disabled_gamepad().unwrap_or(false) {
        return;
    }
    lock(state).push_log(
        "info",
        format!("检测到仍被禁用的真实手柄，正在恢复（{trigger}）…"),
    );
    match restore_physical_pads(data_dir) {
        Ok(r) => lock(state).push_log(if r.success { "info" } else { "warn" }, r.message),
        Err(e) => lock(state).push_log(
            "warn",
            format!(
                "恢复真实手柄失败（{e}）：禁用记录已保留，请以管理员身份运行一次 eFootball Bot 后重试"
            ),
        ),
    }
}

/// Windows 真机循环：装配捕获器 + 视觉管线 + 手柄共享内存后，
/// 每轮调 `run_step`（200ms 节拍）再调 `poll_side_channels`。
/// 任一步装配失败 → 记错误后退到降级循环（与 Linux 同款空转，不崩）；
/// 唯一例外是 ViGEm 绑定硬失败：直接结束会话（`PadBindFailed`），
/// 不降级空转（见该分支注释）。
#[cfg(target_os = "windows")]
fn worker_loop_windows(deps: LoopDeps) {
    use v2_vision::{Capturer, Vision, VisionOptions};

    let LoopDeps {
        engine,
        state,
        stop,
        data_dir,
        ring,
        notify,
        sampling,
    } = deps;
    // 降级回退时重建依赖（Arc/PathBuf 都是廉价克隆）。
    let deps_for_degraded = || LoopDeps {
        engine: Arc::clone(&engine),
        state: Arc::clone(&state),
        stop: Arc::clone(&stop),
        data_dir: data_dir.clone(),
        ring: Arc::clone(&ring),
        notify: Arc::clone(&notify),
        sampling: Arc::clone(&sampling),
    };

    // onnxruntime.dll 必须在第一次建 ort 会话前定好路径（load-dynamic）。
    // `main.rs` 的 `setup` 里已调过一次，这里再调一次兜底（幂等）；
    // 找不到时明说（不找 dll 就会回退到 System32 的 1.17.1，而 ort 2.0
    // 要求 ≥1.31.x，视觉装配会在下一步报缺失错误）。
    match setup_ort_dylib() {
        Some(p) => lock(&state).push_log(
            "info",
            format!("onnxruntime.dll 已定位：{}", p.display()),
        ),
        None if std::env::var_os("ORT_DYLIB_PATH").is_some() => lock(&state).push_log(
            "info",
            "ORT_DYLIB_PATH 已设置，沿用现值",
        ),
        None => lock(&state).push_log(
            "warn",
            "未找到 onnxruntime.dll（exe 旁 / resources / 当前目录均无）：将回退系统 DLL，可能因版本过低导致视觉装配失败",
        ),
    }

    // 模型目录：配置里 `VisionSidecar.ModelsDir` 优先，否则按安装/开发布局找。
    // 视觉选项一并从 `AppConfig.ocr_perf` 取（C12 接线）；手柄后端与接管开关
    // 也在这里一次读出（W3-B(b)(c)(d)）。
    let (
        models_dir,
        ep,
        vision_options,
        backend_wgc,
        pad_backend,
        hide_physical,
        ocr_engine,
        unlimited_ocr,
    ) = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        let cfg = e.config();
        let models = resolve_models_dir(&cfg.vision_sidecar.models_dir, &data_dir);
        let options = VisionOptions {
            det_limit: cfg.ocr_perf.det_limit_side_length.max(0) as u32,
            line_reread: cfg.ocr_perf.line_reread,
            max_lines: 12,
            // W3-B(d)：不再硬编码 true，从 `AppConfig.OcrPerf.PreferInt8`
            // 取（默认 true，与 C# `RapidV6OcrBackend(preferInt8 = true)` 一致；
            // 缺失自动回退 fp32，`VisionOptions::default()` 也是 true）。
            prefer_int8: cfg.ocr_perf.prefer_int8,
            // G34：OCR 引擎字段由 `load_vision_with_engine` 从下面
            // 的 `ocr_engine` / `unlimited_ocr` 写进 options。
            ..VisionOptions::default()
        };
        let wgc = cfg.capture_mode == v2_core::config::CaptureMode::Wgc;
        (
            models,
            cfg.vision_sidecar.ep.clone(),
            options,
            wgc,
            cfg.pad.backend,
            cfg.hid_hide.hide_physical_gamepad,
            cfg.ocr_engine,
            cfg.unlimited_ocr.clone(),
        )
    };
    // G09-①：把真实游戏窗口句柄传给 open_capturer（原先传 0）；
    // 找不到时记日志并继续用 0（不挡启动）。
    let hwnd = match crate::tools::find_game_window() {
        Some(h) => {
            let v = h.0 as isize;
            lock(&state).push_log("info", format!("定位到游戏窗口 hwnd={v}"));
            v
        }
        None => {
            // 最小化窗口 WGC 抓不到：明确告诉用户先还原窗口，而不是含糊的
            // “未找到窗口”（`find_game_window` 已跳过最小化窗口）。
            if crate::tools::game_window_minimized() {
                lock(&state).push_log(
                    "warn",
                    "游戏窗口已最小化（WGC 无法捕获最小化窗口），请先还原窗口；捕获器用 hwnd=0 启动",
                );
            } else {
                lock(&state).push_log(
                    "warn",
                    "未定位到游戏窗口（游戏可能未启动），捕获器用 hwnd=0 启动",
                );
            }
            0
        }
    };
    // W3-B(a)：按配置 + 真实 hwnd 开捕获器（`open_capturer_with_data_dir`，
    // 偏好文件落真实数据目录）；首选后端打不开时走一次 `"auto"` 完整探测链
    //（WGC → DXGI → GDI，与 C# 熔断降级链同顺序），再失败才退降级循环——
    // 旧版首选失败就直接降级，WGC 偶发失败（如窗口最小化）会让整轮挂机空转。
    // 注意：引擎锁与状态锁不嵌套（见文件头注释），先放引擎锁再记日志。
    let mut via_auto = false;
    let capturer: Box<dyn Capturer> = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        match e.open_capturer_with_data_dir(hwnd, &data_dir) {
            Ok(c) => c,
            Err(first_err) => {
                let first_err = first_err.to_string();
                drop(guard);
                lock(&state).push_log(
                    "warn",
                    format!("首选捕获后端打开失败（{first_err}），走 auto 探测链重试"),
                );
                match v2_vision::open_capturer_with_data_dir("auto", hwnd, data_dir.clone()) {
                    Ok(c) => {
                        via_auto = true;
                        c
                    }
                    Err(auto_err) => {
                        return worker_loop_degraded(
                            deps_for_degraded(),
                            format!("捕获器打开失败（首选：{first_err}；auto：{auto_err}）"),
                        );
                    }
                }
            }
        }
    };
    lock(&state).push_log(
        "info",
        format!(
            "捕获后端{}：{}（hwnd={hwnd}）",
            if via_auto { "（auto 兜底）" } else { "" },
            capturer.backend_name()
        ),
    );
    let mut vision: Vision = match BotEngine::load_vision_with_engine(
        &models_dir,
        &ep,
        vision_options,
        ocr_engine,
        &unlimited_ocr,
    ) {
        Ok(v) => v,
        Err(err) => {
            return worker_loop_degraded(deps_for_degraded(), err.to_string());
        }
    };
    // R2：推理后端诊断行同时进文件日志与 UI 日志页（`push_log` 单入口双写，
    // 与 stdout 行同一份字符串，见 `Vision::ep_diagnostic`；旧版只进 stdout）。
    lock(&state).push_log("info", vision.ep_diagnostic());
    // G34：OCR 引擎诊断行同款进日志（请求/实际/回退说明）。
    lock(&state).push_log("info", vision.ocr_engine_line());
    // G10-②③：启动前禁用真实手柄（配置 `HidHide.HidePhysicalGamepad` 开启时），
    // 把 XInput 玩家 1 让给虚拟手柄。放在视觉装配成功之后、手柄连接之前：
    // 视觉失败就走降级循环（无输入），没必要先把用户的手柄禁掉。
    // 提权只在首次启用时要一次：首次启用弹一次 UAC（提权助手重起注册
    // 提权计划任务），之后非提权启动走任务静默执行（`HideResult.delegated`），
    // 不再进 `warnings`；只有 UAC 被拒 / 注册失败才报 `NeedsElevation`。
    // 无手柄可禁时 `hide_physical_pads` 直接成功，不查提权、不报任何提示。
    let session = lock(&state).active_scenario.clone();
    if hide_physical {
        match hide_physical_pads(&data_dir) {
            Ok(r) => {
                let level = if r.success { "info" } else { "warn" };
                // 任务代办（首次授权后）不是故障：只记日志，不进 warnings；
                // 只有进程内禁用失败才进 warnings（slot0 真被占了）。
                if !r.success && !r.delegated {
                    lock(&state).warnings.push(r.message.clone());
                }
                lock(&state).push_log_full(
                    level,
                    LogFields {
                        module: Some("pad"),
                        kind: Some("takeover"),
                        action: Some("hide"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    r.message,
                );
            }
            Err(e) => {
                let msg = if matches!(e, v2_input::InputError::NeedsElevation(_)) {
                    // 首次启用才到这里：提权助手重起注册已被拒绝或失败，
                    // v2-input 的原因里已带具体失败（UAC 被拒 / Win32 错误 /
                    // 超时）与处置，原样展示，不再用“右键以管理员身份运行”
                    // 的旧文案覆盖（助手已经试过弹 UAC 了）。
                    e.to_string()
                } else {
                    format!("禁用真实手柄失败（{e}）：虚拟手柄可能抢不到玩家 1")
                };
                // 非管理员时这是必然结果，不是故障：warn 级别（之前是 error，
                // 每次启动必报一条 error，容易被当成故障；复验 §四-4）。
                let mut st = lock(&state);
                st.warnings.push(msg.clone());
                st.push_log_full(
                    "warn",
                    LogFields {
                        module: Some("pad"),
                        kind: Some("takeover"),
                        action: Some("hide"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    msg,
                );
            }
        }
    }
    // W3-B(b)：按 `AppConfig.Pad.Backend` 选手柄后端（旧版无视配置、永远走代理
    // 共享内存，配了 ViGEm 也白配）。装配失败时先把刚禁的手柄恢复了再降级，
    // 否则用户连手动玩都玩不了。
    // 代理后端先建映射（ViGEm 不走共享内存）：映射必须比 writer 活得久，
    // 所以它单独一个绑定，不能塞进下面那个返回 `WorkerPad` 的 match 里。
    let mut mapping = match pad_backend {
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
            match PadSharedMapping::create_or_open_default() {
                Ok(m) => Some(m),
                Err(err) => {
                    restore_pads_logged(&state, &data_dir, "Worker 断开时");
                    return worker_loop_degraded(
                        deps_for_degraded(),
                        format!("手柄共享内存打开失败：{err}"),
                    );
                }
            }
        }
        PadBackendKind::Vigem => None,
    };
    let mut pad: WorkerPad = match pad_backend {
        PadBackendKind::Vigem => match VigemPad::connect() {
            Ok(mut vigem_pad) => {
                // G10-②：连接后立刻做微码见证：虚拟手柄落在 slot0，游戏才会响应。
                let witness = witness_with_pad(&mut vigem_pad, IDENTITY_CODE);
                let desc = describe_slot(
                    witness.slot0_occupied,
                    witness.virtual_in_slot0,
                    vigem_pad.is_connected(),
                );
                lock(&state).push_log_full(
                    "info",
                    LogFields {
                        module: Some("pad"),
                        kind: Some("witness"),
                        action: Some("witness"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    format!(
                        "手柄归属探测：{desc}（{}）",
                        v2_input::describe_witness(&witness, IDENTITY_CODE)
                    ),
                );
                if !witness.virtual_in_slot0 {
                    lock(&state)
                        .note_error(format!("虚拟手柄未落在玩家 1：{desc}，游戏不响应 bot 输入"));
                }
                WorkerPad::Vigem(vigem_pad)
            }
            Err(err) => {
                // 复验 3 任务 3：ViGEm 绑定硬失败不再退降级循环空转——
                // 降级循环要等用户手动停才退出，期间状态栏显示“运行中”，
                // 与“手柄根本没连上”的事实不符。先把刚禁的手柄恢复了，
                // 再记错误、直接结束会话（`finish_worker` 落 `running=false`
                // + 终态行“原因=手柄绑定失败 · 最后错误：…”）。
                restore_pads_logged(&state, &data_dir, "Worker 断开时");
                let msg = format!(
                    "虚拟手柄（ViGEm）连接失败：{err}；请按上述原因处理，或把手柄后端切回 XInputProxy"
                );
                lock(&state).note_error(msg);
                finish_worker(&state, &stop, StopReason::PadBindFailed);
                return;
            }
        },
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
            let mut w = mapping.as_mut().expect("代理后端已建好映射").writer();
            // B2（复验 4 根因）：**必须初始化共享内存头再接管**。
            // 之前只做 `writer()`（= `PadWriter::new`，不碰头部），magic/version/
            // targetMask 一直是 0，代理 `BotOwns()` 第一关
            //（`snap->magic != PAD_SHM_MAGIC`）就返回 FALSE，于是它把 slot0 原样
            // 透传给真实手柄，也**永远不写 proxy_seen_ms**——v2 的看门狗因此恒定
            // 报“代理 DLL 未被游戏加载（proxy_seen 陈旧）”，实际是 Worker 侧的
            // 协议头没写，跟投放、路径、游戏重启时机都无关。
            // `init` 同时清掉上一轮遗留的代理遥测（与 C# 构造器同口径）。
            w.init(std::process::id());
            w.set_targets(v2_input::pad::TARGET_GLOBAL);
            w.set_active(true, false);
            WorkerPad::Proxy(w)
        }
    };
    // G30：包一层 TappingCapturer（帧环 + 陈旧跟踪），决策路径不受影响。
    let tapping = frame_ring::TappingCapturer::new(capturer, Arc::clone(&ring));
    let stale = tapping.stale();
    // G24：停靠（只在 WGC 捕获下启用——DXGI 整屏拿不到屏外窗口画面，
    // 盲视会误触发还原；配置开了但后端是 DXGI 时记 warn 并跳过停靠）。
    // G-虚拟显示器：配置开启时先确保虚拟显示器（安装/激活最长等 35s+，
    // 在后台线程做），成功则停到虚拟屏左上角，失败记 warn 回退屏外停靠。
    let mut parker = None;
    let mut park_target = parker::ParkTarget::Offscreen;
    let mut virtual_parked = false;
    {
        let (cfg_enabled, vpark) = lock(&engine)
            .as_ref()
            .map(|e| {
                (
                    e.config().background_parking.enabled,
                    e.config().virtual_display_park.clone(),
                )
            })
            .unwrap_or((false, Default::default()));
        if cfg_enabled && hwnd != 0 {
            if backend_wgc {
                if vpark.enabled {
                    // 分辨率非法（≤0）时用 1920×1080 兜底并记 warn。
                    let (w, h) = if vpark.desktop_width > 0 && vpark.desktop_height > 0 {
                        (vpark.desktop_width, vpark.desktop_height)
                    } else {
                        lock(&state).push_log(
                            "warn",
                            format!(
                                "虚拟显示器分辨率非法（{}×{}），用 1920×1080",
                                vpark.desktop_width, vpark.desktop_height
                            ),
                        );
                        (1920, 1080)
                    };
                    let state_ref = &state;
                    let mut log = |level: &str, msg: &str| {
                        lock(state_ref).push_log(level, msg.to_string());
                    };
                    if let Some(screen) = virtual_display::ensure_enabled(w, h, &mut log) {
                        park_target = parker::ParkTarget::Virtual {
                            x: screen.x,
                            y: screen.y,
                        };
                    } else {
                        lock(&state).push_log("warn", "虚拟显示器不可用，已回退到屏外停靠");
                    }
                }
                match parker::Parker::start_with_target(hwnd, &data_dir, park_target) {
                    Ok(p) => {
                        if matches!(park_target, parker::ParkTarget::Virtual { .. }) {
                            lock(&state).push_log("info", "游戏窗口已停靠到虚拟显示器");
                            virtual_parked = true;
                        } else {
                            lock(&state).push_log("info", "游戏窗口已停靠到屏幕外");
                        }
                        parker = Some(p);
                    }
                    Err(e) => {
                        lock(&state).push_log("warn", format!("停靠失败（继续前台挂机）：{e}"))
                    }
                }
            } else {
                lock(&state).push_log(
                    "warn",
                    "后台停靠已跳过：当前捕获后端是 DXGI 整屏，拿不到屏外窗口画面（请切 WGC 捕获再启用停靠）",
                );
            }
        }
    }
    let mut tick_state = WindowsTickState {
        capturer: tapping,
        stale,
        last_rebuild_attempt: None,
        last_hwnd_gone: None,
        parker,
        park_target,
        virtual_parked,
        blind: parker::ParkedBlindWatch::new(),
        last_blind: Instant::now(),
        blind_unparked: false,
        watcher: NotifyWatcher::new(),
        ring: Arc::clone(&ring),
        notify: Arc::clone(&notify),
        sampling: Arc::clone(&sampling),
        data_dir: data_dir.clone(),
        hwnd,
        backend_wgc,
        proxy_seen_deadline: if matches!(
            pad_backend,
            PadBackendKind::XInputProxy | PadBackendKind::Unknown(_)
        ) {
            Some(Instant::now() + PROXY_SEEN_CHECK_DELAY)
        } else {
            None
        },
        proxy_seen_checked: false,
        pad_last_rebuild_attempt: None,
        proxy_seen_next_check: None,
        proxy_rebuild_pending_verdict: false,
        hide_physical,
    };
    // G-教学：轨迹落 `data/traces/`（C# `data\traces\` 同款）。
    if let Some(e) = lock(&engine).as_mut() {
        e.set_teaching_data_dir(&data_dir.join("traces"));
    }
    // N15：pad 的所有权在工作循环内——无论正常停机、panic 捕获后
    // 还是 stop 超时后线程自行退出，循环结束时都调 `panic_release()`
    //（代理：拉 PANIC 总闸 + 发布一次中性状态；ViGEm：发一次中性状态），
    // 不让手柄停在半按状态。
    // N3：每拍包 `catch_unwind`，panic 后记日志并退出循环（不再静默死亡）。
    let engine_stopped = worker_loop_windows_tick(
        &engine,
        &state,
        &stop,
        &mut tick_state,
        &mut vision,
        &mut pad,
    );
    // G-教学：循环结束落盘脏轨迹（C# BotEngine 停机时 Flush 同款）。
    if let Some(e) = lock(&engine).as_mut() {
        e.flush_teaching();
    }
    pad.panic_release();
    // G10-③：循环结束就恢复真实手柄（`WorkerPad::Vigem` 的 `Drop` 随后断开
    // 虚拟手柄；`BotHost::stop` 里还会再调一次恢复，是幂等的）。
    restore_pads_logged(&state, &data_dir, "Worker 断开时");
    // 停靠器在 tick_state 里：先显式 drop（还原窗口），再判断自动关闭——
    // 否则 process::exit 会跳过 drop，窗口留在屏外。
    // G-虚拟显示器：窗口已还原回原位后，再停用本次会话用的虚拟显示器
    //（C# 挂机结束时 TryDisable 同款；下次挂机自动重新激活）。
    let virtual_parked = tick_state.virtual_parked;
    drop(tick_state);
    if virtual_parked {
        let state_ref = &state;
        let mut log = |level: &str, msg: &str| {
            lock(state_ref).push_log(level, msg.to_string());
        };
        virtual_display::try_disable(&mut log);
    }
    // G35：AutoCloseWhenDone——引擎自停（非用户点停止）且配置开启时，
    // 停靠已还原（Parker::drop），通知已推，退出应用。
    if engine_stopped && !stop.load(Ordering::Relaxed) {
        let auto_close = lock(&engine)
            .as_ref()
            .map(|e| e.config().auto_close_when_done)
            .unwrap_or(false);
        if auto_close {
            lock(&state).push_log("info", "打完场次，自动关闭应用（AutoCloseWhenDone）");
            std::process::exit(0);
        }
        // H3：MinimizeToTrayOnDone——自动关闭未开启时，引擎自停且配置开启，
        // 藏进托盘而不是关闭（点托盘图标恢复）；托盘创建失败时记日志，
        // 窗口保持显示，不静默丢状态。
        // 只在 Windows 编译（钩子在 Windows 真机循环里；Linux 是降级循环，
        // 引擎不会自停到这里）。
        #[cfg(target_os = "windows")]
        {
            let minimize_to_tray = lock(&engine)
                .as_ref()
                .map(|e| e.config().minimize_to_tray_on_done)
                .unwrap_or(false);
            if minimize_to_tray {
                // 先把 AppHandle 克隆出来再 match（match  scrutinee 里的临时
                // 锁守卫会活到整个 match 结束，臂内再 lock(&state) 会死锁）。
                let app_handle = lock(&state).emitter.clone();
                match app_handle {
                    Some(app) => match crate::tray::minimize_to_tray(&app) {
                        Ok(()) => {
                            lock(&state)
                                .push_log("info", "打完场次，已最小化到托盘（点托盘图标恢复）");
                        }
                        Err(e) => {
                            lock(&state)
                                .push_log("warn", format!("最小化到托盘失败（窗口保持显示）：{e}"));
                        }
                    },
                    None => {
                        lock(&state).push_log(
                            "warn",
                            "最小化到托盘失败：宿主未拿到 AppHandle（窗口保持显示）",
                        );
                    }
                }
            }
        }
    }
}

/// 等游戏窗口出现且客户区 >100×100（`restart::wait_for_game_window` 的
/// 可打断版）。P1-5：原版在重启编排里等满 120s，期间不看 stop 标志——
/// 用户在重启中点停止，worker 最长被拖 120s+，必报“2 秒内未退出”。
/// 这里每 500ms（`restart::WINDOW_POLL` 同拍）检查一次 `stop`，置位
/// 立即放弃。`restart.rs` 不在本组可改范围，停标志检查只能落在这里。
/// 返回 `Some((hwnd, 标题))`；超时与被 `stop` 打断都返回 `None`，
/// 调用方以 `stop` 是否置位区分两种 `None`。
#[cfg(target_os = "windows")]
fn wait_for_game_window_stop_aware(
    find: &dyn Fn() -> Option<(isize, String)>,
    client_size_of: &dyn Fn(isize) -> Option<(i32, i32)>,
    stop: &Arc<AtomicBool>,
    timeout: Duration,
) -> Option<(isize, String)> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Some((hwnd, title)) = find() {
            if let Some((w, h)) = client_size_of(hwnd) {
                if w > restart::MIN_CLIENT_SIZE && h > restart::MIN_CLIENT_SIZE {
                    return Some((hwnd, title));
                }
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(restart::WINDOW_POLL);
    }
}

/// G11：重启游戏编排（C# `BotEngine.RestartGameAsync` 分步口径）。
/// 顺序：停停靠看门狗（不还原）→ 杀整棵进程树等 15s → 拉起（Steam→等 8s→exe）
/// → 等窗口 120s（客户区>100×100）→ 重绑捕获/停靠 → 契约 3 回调。
/// 返回 `(成功, 新 hwnd)`；失败时已调 `note_restart_result(false)`，
/// 调用方按 C# 口径决定是否停机（拉起/等窗失败 → 停机；杀不干净 → 不停机，继续跑）。
/// P1-5：编排全程可打断——每步之间查 `stop`，等窗 120s 走
/// `wait_for_game_window_stop_aware`；用户点停止时立即放弃重启回循环顶
/// 退出，不再把 worker 拖到 120s+。唯一残留：`kill_game_tree` 内部的
/// 15s 等待在 `restart.rs` 里（不在本组可改范围），停机信号若恰好落在
/// 这 15s 内，需等它自然返回（游戏通常 1–2s 即退出，很少等满）。
#[cfg(target_os = "windows")]
fn do_restart_game(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    tick: &mut WindowsTickState,
    stop: &Arc<AtomicBool>,
) -> (bool, isize) {
    let log = |state: &Arc<Mutex<HostState>>, level: &str, msg: String| {
        lock(state).push_log(level, msg);
    };
    // 停机信号已置位：直接放弃重启（调用方 `continue` 回循环顶即退出）。
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ① 停停靠看门狗（不还原；C# `StopWatchdogOnly`）。
    if let Some(p) = tick.parker.as_mut() {
        p.stop_watchdog_only();
    }
    // ② 杀整棵进程树，等 15s。
    let (killed, kill_msg) = restart::kill_game_tree_stop_aware(|| stop.load(Ordering::Relaxed));
    log(state, "info", format!("重启游戏：{kill_msg}"));
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    if !killed {
        // 未退干净：放弃重启，恢复停靠（C# 同款），场景保持请求标记，
        // 熔断在引擎侧（契约 3 传 false 即烧一次额度）。
        if !restart::is_elevated() {
            log(
                state,
                "warn",
                "重启失败：游戏进程 15s 内未退干净，且本程序未提权（可能被 UIPI 挡住），请以管理员身份运行后重试"
                    .to_string(),
            );
        }
        if let Some(p) = tick.parker.take() {
            drop(p); // 还原窗口（Parker::drop → stop）。
        }
        // 旧窗口还在：重新停靠（尽力而为；沿用本次会话的停靠目标）。
        if tick.hwnd != 0 && tick.backend_wgc {
            match parker::Parker::start_with_target(tick.hwnd, &tick.data_dir, tick.park_target) {
                Ok(p) => tick.parker = Some(p),
                Err(e) => log(state, "warn", format!("重启放弃后重新停靠失败：{e}")),
            }
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ③ 拉起：Steam 链路优先，等 8s 见进程才报成功，否则回退 exe 直启。
    let launch_cfg = AppConfig::load_from(&config_path(&tick.data_dir), false).unwrap_or_default();
    match crate::tools::try_launch_game(&launch_cfg) {
        Ok(msg) => log(state, "info", format!("重启游戏：{msg}")),
        Err(e) => {
            log(state, "error", format!("重启游戏拉起失败：{e}"));
            note_restart(engine, false);
            return (false, tick.hwnd);
        }
    }
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ④ 等窗口 120s（客户区>100×100），可打断版（见上）。
    let found = wait_for_game_window_stop_aware(
        &|| crate::tools::find_game_window().map(|h| (h.0 as isize, String::new())),
        &|hwnd| client_size_of(hwnd),
        stop,
        restart::WINDOW_WAIT,
    );
    let Some((new_hwnd, _)) = found else {
        if stop.load(Ordering::Relaxed) {
            log(state, "info", "重启游戏已取消（用户停止）".to_string());
        } else {
            log(
                state,
                "error",
                "重启游戏：120s 内未等到游戏窗口，停机".to_string(),
            );
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    };
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ⑤ 重绑捕获/停靠（偏好文件落真实数据目录，与首选打开同口径）。
    let rebuilt = {
        let guard = lock(engine);
        match guard.as_ref() {
            Some(e) => e.open_capturer_with_data_dir(new_hwnd, &tick.data_dir),
            None => {
                note_restart(engine, false);
                return (false, tick.hwnd);
            }
        }
    };
    match rebuilt {
        Ok(c) => {
            tick.capturer = frame_ring::TappingCapturer::new(c, Arc::clone(&tick.ring));
            tick.stale = tick.capturer.stale();
            tick.last_rebuild_attempt = None;
            tick.last_hwnd_gone = None;
            tick.hwnd = new_hwnd;
        }
        Err(e) => {
            // C# 口径：捕获重绑失败仍返回 true（主循环自动重建）。
            log(
                state,
                "warn",
                format!("重启后捕获重绑失败（主循环将自动重建）：{e}"),
            );
        }
    }
    if tick.backend_wgc && !tick.blind_unparked {
        match parker::Parker::start_with_target(new_hwnd, &tick.data_dir, tick.park_target) {
            Ok(p) => tick.parker = Some(p),
            Err(e) => log(state, "warn", format!("重启后重新停靠失败：{e}")),
        }
    }
    note_restart(engine, true);
    log(state, "info", "重启游戏成功，继续挂机".to_string());
    (true, new_hwnd)
}

/// 契约 3 回调（引擎侧消费：失败时场景保持请求标记、熔断 3 次停用）。
#[cfg(target_os = "windows")]
fn note_restart(engine: &Arc<Mutex<Option<BotEngine>>>, restarted: bool) {
    if let Some(e) = lock(engine).as_mut() {
        e.note_restart_result(restarted);
    }
}

/// 取窗口客户区尺寸（等窗口 120s 时用；失败返回 None）。
#[cfg(target_os = "windows")]
fn client_size_of(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let mut rect = RECT::default();
    unsafe { GetClientRect(h, &mut rect) }.ok()?;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

/// G32：一次重建尝试的结果。ViGEm 当场可判（`IsConnected`）；代理
/// `reclaim` 无返回值，裁决延迟到下次 `proxy_seen` 周期检查。
#[cfg(target_os = "windows")]
enum PadRebuildOutcome {
    /// ViGEm 重建已出结果（`true` = 已重连且 `IsConnected`）。
    Rebuilt(bool),
    /// 代理夺回已发出，待下次 `proxy_seen` 检查裁决。
    VerdictPending,
}

/// G32：按 C# `BotEngine.ReconnectPadAsync`（`:1592`）重建手柄。
///
/// - ViGEm：`Disconnect` → 配了隐藏物理手柄则重藏一次（+300ms）
///   → 等 500ms → `Connect`，`IsConnected` 真即成功；
///   （C# 只判 `IsConnected`，不重做 slot0 见证——与原版同口径；
///   阻塞约 500–800ms，节拍顺延一拍，C# 异步等待同理。）
/// - 代理：`PadWriter::reclaim` 夺回映射（写头 + 发布中性状态），
///   返回 [`PadRebuildOutcome::VerdictPending`]。
#[cfg(target_os = "windows")]
fn rebuild_pad(pad: &mut WorkerPad, hide_physical: bool, data_dir: &Path) -> PadRebuildOutcome {
    match pad {
        WorkerPad::Vigem(_) => {
            if let WorkerPad::Vigem(old) = pad {
                old.disconnect();
            }
            if hide_physical {
                if let Err(e) = hide_physical_pads(data_dir) {
                    eprintln!("[v2-input] ViGEm 重建时重藏物理手柄失败：{e}");
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            std::thread::sleep(Duration::from_millis(500));
            match VigemPad::connect() {
                Ok(new_pad) => {
                    let ok = new_pad.is_connected();
                    *pad = WorkerPad::Vigem(new_pad);
                    PadRebuildOutcome::Rebuilt(ok)
                }
                Err(e) => {
                    eprintln!("[v2-input] ViGEm 重建连接失败：{e}");
                    PadRebuildOutcome::Rebuilt(false)
                }
            }
        }
        WorkerPad::Proxy(w) => {
            w.reclaim(
                std::process::id(),
                v2_input::pad::TARGET_GLOBAL,
                &v2_input::PadState::neutral(),
            );
            PadRebuildOutcome::VerdictPending
        }
    }
}

/// G-教学：游戏窗口是否前台（教学录制门：C# 只在游戏窗口前台时录制；
/// `hwnd == 0` = 未定位到游戏窗口，算非前台）。
#[cfg(target_os = "windows")]
fn is_game_foreground(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    if hwnd == 0 {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    fg.0 as isize == hwnd
}

/// G-match_id：排出引擎刚可信关场的对局记录 → 最近对局（上限 20，
/// 新的在前）+ `data/matches.jsonl` 归档 + 对局结束日志行（带 match_id）。
/// 无记录时什么都不做；归档失败只记 warn，不中断循环。
#[cfg(target_os = "windows")]
fn apply_finished_match(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    data_dir: &Path,
) {
    let Some(finished) = lock(engine).as_mut().and_then(|e| e.take_finished_match()) else {
        return;
    };
    let record = MatchRecord {
        match_id: finished.match_id.clone(),
        scenario: finished.scenario.clone(),
        started_at: chrono::DateTime::<Local>::from(finished.started_at).to_rfc3339(),
        duration_secs: finished.duration_secs,
        key_match: finished.key_match,
    };
    if let Ok(line) = serde_json::to_string(&record) {
        use std::io::Write as _;
        let path = data_dir.join("matches.jsonl");
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{line}");
            }
            Err(e) => {
                lock(state).push_log("warn", format!("对局归档失败（{}）：{e}", path.display()));
            }
        }
    }
    let scenario = if record.scenario.is_empty() {
        "未知场景"
    } else {
        record.scenario.as_str()
    };
    let kind = if record.key_match {
        "关键场"
    } else {
        "普通场"
    };
    // 先拼好日志行再移交 record（`scenario` 借了 `record.scenario`）。
    let message = format!(
        "对局结束：{}（{}，{}分{:02}秒，{}）",
        finished.match_id,
        scenario,
        finished.duration_secs / 60,
        finished.duration_secs % 60,
        kind
    );
    let mut st = lock(state);
    st.recent_matches.push_front(record);
    while st.recent_matches.len() > 20 {
        st.recent_matches.pop_back();
    }
    st.push_log_full(
        "info",
        LogFields {
            match_id: Some(finished.match_id.clone()),
            ..Default::default()
        },
        message,
    );
}

/// G32：每拍的手柄提交失败处理（C# 提交失败分支 `:929` 的宿主侧）。
///
/// 信号源：ViGEm 每拍取走的提交失败计数（已折叠成一拍一次事件）；
/// 代理每 30s 的 `proxy_seen` 周期检查（陈旧 = 一次失败事件，
/// fresh = 成功复位；待裁决的重建由本次检查判胜负）。
/// 返回 `true` = 重建连续失败 2 次，调用方应记错并停机。
#[cfg(target_os = "windows")]
fn handle_pad_rebuild(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    pad: &mut WorkerPad,
    tick: &mut WindowsTickState,
    now: Instant,
) -> bool {
    let give_up = |action: PadRebuildAction, state: &Arc<Mutex<HostState>>| -> bool {
        if action == PadRebuildAction::GiveUp {
            lock(state).note_error("虚拟手柄重建失败，请检查 ViGEmBus 驱动后重试".to_string());
            true
        } else {
            false
        }
    };

    let mut failures = pad.take_pad_submit_failures();
    // 代理周期性检查（每 30s）：待裁决的重建由本次检查判胜负；
    // 无待裁决时 fresh 复位、stale 计一次失败事件。
    if let Some(next) = tick.proxy_seen_next_check {
        if now >= next {
            tick.proxy_seen_next_check = Some(now + PROXY_SEEN_CHECK_DELAY);
            let fresh = pad.proxy_seen(v2_input::shm::tick_ms(), PROXY_SEEN_FRESH_MS);
            if tick.proxy_rebuild_pending_verdict {
                tick.proxy_rebuild_pending_verdict = false;
                let action = lock(engine)
                    .as_mut()
                    .map(|e| e.note_pad_rebuilt(fresh))
                    .unwrap_or(PadRebuildAction::None);
                if fresh {
                    lock(state).push_log("info", "虚拟手柄已重建，挂机继续。");
                }
                if give_up(action, state) {
                    return true;
                }
            } else if fresh {
                if let Some(e) = lock(engine).as_mut() {
                    e.note_pad_submit_ok();
                }
            } else {
                failures += 1;
            }
        }
    }
    if failures == 0 {
        if let Some(e) = lock(engine).as_mut() {
            e.note_pad_submit_ok();
        }
        return false;
    }
    let action = lock(engine)
        .as_mut()
        .map(|e| e.note_pad_submit_failure())
        .unwrap_or(PadRebuildAction::None);
    let streak = lock(engine)
        .as_ref()
        .map(|e| e.pad_fail_streak())
        .unwrap_or(0);
    let detail = pad
        .last_pad_submit_error()
        .unwrap_or_else(|| "代理 DLL 未被游戏加载（proxy_seen 陈旧）".to_string());
    lock(state).push_log(
        "warn",
        format!("虚拟手柄提交失败（连续第 {streak} 次）：{detail}"),
    );
    match action {
        PadRebuildAction::None => false,
        PadRebuildAction::Rebuild => {
            // 待裁决期间不再重建；2s 节流（C# 重建失败后等 2000ms）。
            if tick.proxy_rebuild_pending_verdict {
                return false;
            }
            if let Some(last) = tick.pad_last_rebuild_attempt {
                if now.duration_since(last) < Duration::from_secs(2) {
                    return false;
                }
            }
            tick.pad_last_rebuild_attempt = Some(now);
            lock(state).push_log(
                "warn",
                "虚拟手柄提交连续失败或玩家 1 归属漂移，正在重建控制器自愈…",
            );
            match rebuild_pad(pad, tick.hide_physical, &tick.data_dir) {
                PadRebuildOutcome::Rebuilt(ok) => {
                    let action = lock(engine)
                        .as_mut()
                        .map(|e| e.note_pad_rebuilt(ok))
                        .unwrap_or(PadRebuildAction::None);
                    if ok {
                        lock(state).push_log("info", "虚拟手柄已重建，挂机继续。");
                    }
                    give_up(action, state)
                }
                PadRebuildOutcome::VerdictPending => {
                    tick.proxy_rebuild_pending_verdict = true;
                    false
                }
            }
        }
        PadRebuildAction::GiveUp => give_up(action, state),
    }
}

/// Windows 真机循环的每拍部分（`worker_loop_windows` 的循环体抽出，
/// 以便调用方在循环结束后统一做 `panic_release`）。
/// 返回 `true` 表示引擎自停（`is_stopped`），调用方据此判断 AutoCloseWhenDone。
#[cfg(target_os = "windows")]
fn worker_loop_windows_tick(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    tick: &mut WindowsTickState,
    vision: &mut v2_vision::Vision,
    // R1-①：取具体类型 `WorkerPad` 而不是 `dyn PadSink`——看门狗要调
    // `WorkerPad::proxy_seen`（`PadSink` trait 里没有这个方法，pad.rs 不在本组可改范围）。
    // 传给引擎 `run_step` 时仍按 `&mut dyn PadSink` 走（自动强转）。
    pad: &mut WorkerPad,
) -> bool {
    let mut engine_stopped = false;
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let reason = loop {
        if stop.load(Ordering::Relaxed) {
            break StopReason::UserStop;
        }
        // N17：热键每拍轮询一次（见 `poll_hotkey`）。
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(state) {
            if apply_hotkey_outcome(engine, state, stop, outcome) {
                continue;
            }
        }
        // R1-① XInputProxy 看门狗（只查一次）：启动门禁只拦得住“DLL 不在盘上”，
        // 拦不住“DLL 在盘上、但游戏在投放前就已启动”（运行中的游戏不会重载 DLL，
        // 共享内存照写无人读）。会话开始 30s 后查一次 `proxy_seen`：游戏在跑
        // 但从未读过 → 记 error + `last_error`（运行条/状态栏“最近错误”可见），
        // 不停机（完全退出游戏重开即恢复）；游戏根本没起来时不报（捕获侧自会处理）。
        if !tick.proxy_seen_checked {
            if let Some(deadline) = tick.proxy_seen_deadline {
                if Instant::now() >= deadline {
                    tick.proxy_seen_checked = true;
                    tick.proxy_seen_deadline = None;
                    // G32：首次检查后每 30s 复查一次 `proxy_seen`（周期性信号：
                    // 游戏中途关闭 / 代理 DLL 掉线时，陈旧即一次失败事件）。
                    tick.proxy_seen_next_check = Some(Instant::now() + PROXY_SEEN_CHECK_DELAY);
                    if crate::tools::find_game_window().is_some()
                        && !pad.proxy_seen(v2_input::shm::tick_ms(), PROXY_SEEN_FRESH_MS)
                    {
                        lock(state).note_error(
                            "代理 DLL 未被游戏加载：游戏进程没有读手柄共享内存（可能在投放代理 DLL 之前就已启动游戏）；请完全退出游戏后重新启动，挂机本身继续运行"
                                .to_string(),
                        );
                    }
                }
            }
        }
        let now = Instant::now();
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(state));
            file_log::write("info", &line);
        }
        // G09-①：陈旧帧检测——超 10s 无新帧即重建捕获器（5s 节流），
        // 重建 3 次失败 / 3 分钟内重建 3 次 → 熔断停机。
        if tick.stale.lock().map(|s| s.is_stale(now)).unwrap_or(false)
            && tick
                .last_rebuild_attempt
                .map(|t| now.duration_since(t) >= Duration::from_secs(5))
                .unwrap_or(true)
        {
            tick.last_rebuild_attempt = Some(now);
            // W3-B(a)：重建也走真实数据目录的偏好文件（与首选打开同口径），
            // GDI 兜底同样如此——旧版两处都调默认目录版，AppData 兜底后
            // 偏好文件会在两处目录各写一份、互相看不见。
            let data_dir = tick.data_dir.clone();
            // 先按进程重新定位窗口：游戏重启/重开后缓存的 `tick.hwnd` 已失效，
            // 拿旧句柄重建只会连失败 3 次直接熔断停机（旧版即如此，15s 后停手，
            // 日志表现为 `GetWindowRect 失败（窗口句柄可能已失效）`×3）。
            // 找不到窗口时**不算失败**（不烧熔断额度、不刷屏）：游戏可能正在重启，
            // 本拍照常走引擎逻辑（游戏退出/重启由引擎侧处理），5s 后再试。
            let rebuilt = match crate::tools::find_game_window() {
                Some(h) => {
                    let hwnd = h.0 as isize;
                    if hwnd != tick.hwnd {
                        tick.hwnd = hwnd;
                        tick.last_hwnd_gone = None;
                        lock(state).push_log(
                            "info",
                            "捕获重建：游戏窗口已更换句柄，按新窗口重建捕获器".to_string(),
                        );
                    }
                    let opened = {
                        let guard = lock(engine);
                        match guard.as_ref() {
                            Some(e) => e.open_capturer_with_data_dir(hwnd, &data_dir),
                            None => break StopReason::EngineStop,
                        }
                    };
                    Some(match opened {
                        Ok(c) => Ok(c),
                        // 回退链：GDI 后端（v2-vision agent 实现；失败时原样返回 Err）。
                        Err(_) => v2_vision::open_capturer_with_data_dir("gdi", hwnd, data_dir),
                    })
                }
                None => {
                    // 60s 一次提示（每 5s 一条会刷屏），继续等窗口回来。
                    if tick
                        .last_hwnd_gone
                        .map(|t| now.duration_since(t) >= Duration::from_secs(60))
                        .unwrap_or(true)
                    {
                        tick.last_hwnd_gone = Some(now);
                        lock(state).push_log(
                            "warn",
                            "捕获重建：未找到游戏窗口（游戏可能正在重启），本次不重建，继续等待窗口"
                                .to_string(),
                        );
                    }
                    // 不重建也不判失败：本拍照常走引擎逻辑，游戏真的退出时由引擎
                    // 侧的错误处理接管（请求重启/熔断），不会把这里等成死循环。
                    None
                }
            };
            let outcome = match rebuilt {
                Some(Ok(c)) => {
                    tick.capturer = frame_ring::TappingCapturer::new(c, Arc::clone(&tick.ring));
                    tick.stale = tick.capturer.stale();
                    tick.stale
                        .lock()
                        .map(|mut s| s.note_rebuild(true, now))
                        .unwrap_or(frame_ring::RebuildOutcome::Ok)
                }
                Some(Err(e)) => {
                    lock(state).push_log("warn", format!("捕获重建失败：{e}"));
                    tick.stale
                        .lock()
                        .map(|mut s| s.note_rebuild(false, now))
                        .unwrap_or(frame_ring::RebuildOutcome::Ok)
                }
                None => frame_ring::RebuildOutcome::Ok,
            };
            if let frame_ring::RebuildOutcome::Fuse(reason) = outcome {
                lock(state).note_error(reason.to_string());
                break StopReason::EngineStop;
            }
        }
        let tick_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (action_desc, error_desc, outcome, stopped, counters, park_restore, dump) = {
                let mut guard = lock(engine);
                let e = guard.as_mut()?;
                // G-教学：每拍同步游戏窗口是否前台（录制门）。
                e.set_teaching_foreground(is_game_foreground(tick.hwnd));
                let (action_desc, error_desc) = match e.run_step(&mut tick.capturer, vision, pad) {
                    Ok(action) => (Some(format!("{action:?}")), None),
                    Err(err) => (None, Some(err.to_string())),
                };
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    // O1：数值版组别（见降级循环同处注释）。
                    e.division_number(),
                    e.rating(),
                    // G-match_id：当前对局 id（无对局为 `None`）。
                    e.current_match_id().map(str::to_string),
                );
                let park_restore = e.take_park_restore_request();
                let dump = e.take_failure_dump_request();
                (
                    action_desc,
                    error_desc,
                    outcome,
                    stopped,
                    counters,
                    park_restore,
                    dump,
                )
            };
            let had_error = error_desc.is_some();
            {
                let mut st = lock(state);
                if let Some(action) = action_desc {
                    st.last_action = Some(action);
                    st.last_error = None;
                }
                if let Some(err) = error_desc.clone() {
                    st.note_error(err);
                }
                // 缓存写回（合入 HEAD 的 `bot_status` 缓存读）：与降级循环同口径。
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.paused = counters.4;
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32; // O1: counters.6 已是数值版组别
                st.rating = counters.7 as i32;
                st.current_match_id = counters.8;
                st.engine_stopped = stopped;
                apply_side_channel(&mut st, &outcome);
            }
            // G23：观测状态变迁（场次/满级/停机/错误）。
            tick.watcher.observe(
                &tick.notify,
                counters.0,
                counters.1,
                counters.3,
                stopped,
                error_desc.as_deref(),
            );
            // G24：契约 4 触发 → 还原停靠（盲视/黑帧），本会话不再重停靠。
            if park_restore {
                if let Some(p) = tick.parker.take() {
                    drop(p);
                    tick.blind_unparked = true;
                    lock(state).push_log("info", "停靠盲视：已还原游戏窗口（本会话不再停靠）");
                }
            }
            // G39：异常升级转储。
            if dump {
                let msg = save_failure_dump(&tick.data_dir, &tick.ring, state);
                lock(state).push_log("warn", msg);
            }
            // G25-②：可疑帧自动收集（出错时按 kind 节流落盘）。
            if had_error {
                let cfg = lock(engine).as_ref().map(|e| e.config().learning.clone());
                if let Some(lc) = cfg {
                    if lc.collect_suspicious {
                        let due = {
                            let mut s = tick.sampling.lock().unwrap_or_else(|e| e.into_inner());
                            s.suspicious_due(
                                "error",
                                Instant::now(),
                                lc.throttle_seconds.max(1) as u64,
                                lc.max_frames_per_day.max(1) as u32,
                            )
                        };
                        if due {
                            // G-YOLO.txt：可疑帧同写 YOLO 标注（整帧丢弃时返回
                            // `None`，不记保存、不记日志）。
                            let (detects, words, screen) = lock(engine)
                                .as_ref()
                                .map(|e| {
                                    (
                                        e.last_detects().to_vec(),
                                        e.last_words().to_vec(),
                                        e.last_page_kind(),
                                    )
                                })
                                .unwrap_or_else(|| {
                                    (
                                        Vec::new(),
                                        Vec::new(),
                                        v2_bot::match_brain::PageKind::Unknown,
                                    )
                                });
                            if let Some(p) = sampling::save_latest_frame_with_labels(
                                &tick.data_dir,
                                &tick.ring,
                                "error",
                                &error_desc.clone().unwrap_or_default(),
                                &detects,
                                &words,
                                screen,
                            ) {
                                lock(state)
                                    .push_log("info", format!("可疑帧已保存：{}", p.display()));
                                tick.sampling
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .note_saved(Instant::now());
                            }
                        }
                    }
                }
            }
            // G25-①：手动采样（按间隔落盘）。`active` 只由
            // `manual_sample_start/stop` 命令改；这里只读配置里的间隔
            //（改配置后下一拍即生效，不用等重启）。
            {
                let cfg = lock(engine).as_ref().map(|e| {
                    (
                        e.config().frame_dump.interval_ms,
                        e.config().learning.max_frames_per_day,
                    )
                });
                if let Some((interval_ms, max_per_day)) = cfg {
                    let due = {
                        let mut s = tick.sampling.lock().unwrap_or_else(|e| e.into_inner());
                        s.interval_ms = interval_ms as i64;
                        s.manual_due(Instant::now(), max_per_day.max(1) as u32)
                    };
                    if due {
                        // G-YOLO.txt：手动采样同写 YOLO 标注。
                        let (detects, words, screen) = lock(engine)
                            .as_ref()
                            .map(|e| {
                                (
                                    e.last_detects().to_vec(),
                                    e.last_words().to_vec(),
                                    e.last_page_kind(),
                                )
                            })
                            .unwrap_or_else(|| {
                                (
                                    Vec::new(),
                                    Vec::new(),
                                    v2_bot::match_brain::PageKind::Unknown,
                                )
                            });
                        if sampling::save_latest_frame_with_labels(
                            &tick.data_dir,
                            &tick.ring,
                            "manual",
                            "手动采样",
                            &detects,
                            &words,
                            screen,
                        )
                        .is_some()
                        {
                            tick.sampling
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .note_saved(Instant::now());
                        }
                    }
                }
            }
            Some((stopped, had_error, outcome.restart_requested))
        }));
        match tick_result {
            Ok(None) => break StopReason::EngineStop,
            Ok(Some((stopped, had_error, restart_requested))) => {
                if stopped {
                    engine_stopped = true;
                    break StopReason::EngineStop;
                }
                // G32：虚拟手柄提交失败计数与重建（3 次失败重建，
                // 2 次重建失败记错停机；返回 true = 已放弃）。
                if handle_pad_rebuild(engine, state, pad, tick, now) {
                    break StopReason::EngineStop;
                }
                // G-match_id：排出刚关场的对局记录（最近对局 + 归档 + 结束日志）。
                apply_finished_match(engine, state, &tick.data_dir);
                // G11：场景请求重启 → 在 worker 循环内执行重启编排。
                if restart_requested {
                    let (ok, _) = do_restart_game(engine, state, tick, stop);
                    if !ok {
                        // 杀不干净时继续跑（C# 口径：不因重启失败停机，
                        // 场景保持请求标记、熔断 3 次后停用）；
                        // 拉起/等窗失败时 do_restart 已记 error，引擎侧熔断后
                        // 会自停，这里只记一条日志并继续循环。
                        lock(state).push_log("info", "重启游戏未成功（原因见上条日志），继续挂机");
                    }
                    // 重启后（无论成败）不补睡，直接进下一拍。
                    continue;
                }
                // G24：停靠盲视看门狗（每拍检查，间隔 ≥1s 才计一次）。
                if tick.parker.is_some() && !tick.backend_wgc && !tick.blind_unparked {
                    let black = tick
                        .ring
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().map(|f| f.black))
                        .unwrap_or(false);
                    if black && now.duration_since(tick.last_blind) >= parker::BLIND_MIN_INTERVAL {
                        tick.last_blind = now;
                        if tick.blind.observe(true, false, true, now) {
                            if let Some(p) = tick.parker.take() {
                                drop(p);
                                tick.blind_unparked = true;
                                lock(state).push_log(
                                    "info",
                                    "停靠盲视：连续 3 帧全黑，已还原游戏窗口（本会话不再停靠）",
                                );
                            }
                        }
                    }
                }
                // 成功时 `run_step` 自带 200ms 取帧超时做节拍，不再补睡；
                // 报错时退避一拍再继续。
                if had_error {
                    thread::sleep(TICK_INTERVAL);
                }
            }
            Err(e) => {
                lock(state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
    };
    finish_worker(state, stop, reason);
    engine_stopped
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
///（`run_step` 持锁一整拍，常 1 秒以上，`stop` 还会 join 最多 5 秒），
/// 真机实测挂机一开窗口就「未响应」。丢到阻塞线程池后消息循环不再被挡。
/// G29：启动成功且 `monitor.enabled` 时自动起 LAN 监控服务（失败只记日志，不挡启动）。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_start(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
    run_blocking(app, move |host| {
        let status = host.start(&scenario_id)?;
        if status.running {
            if let Err(e) = host.ensure_lan_server() {
                // 未启用 LAN 时 `ensure_lan_server` 返回 Err 是正常情况，不记日志。
                if !e.contains("未启用") {
                    file_log::write("warn", &format!("LAN 监控自动启动失败：{e}"));
                }
            }
        }
        Ok(status)
    })
    .await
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
pub async fn bot_switch_scenario(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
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

/// 每日统计（B1：`days` 区间天数省略时默认 7，`mode` 模式 id 省略时
/// 默认全模式；文件缺失或损坏返回全零区间，不报错）。
/// async：每次调用都读盘 + 解析 `daily-stats.json`，放阻塞线程池，
/// 不占 UI 线程（前端首页每 5s 轮询一次）。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_daily_stats(
    app: AppHandle,
    days: Option<u32>,
    mode: Option<String>,
) -> DailyStatsDto {
    let days = days.unwrap_or(7) as usize;
    let mode = mode.unwrap_or_default();
    run_blocking(app, move |host| host.daily_stats(days, &mode)).await
}

/// 配置原样 JSON（`AppConfig` PascalCase）。
/// async：每次调用都读盘 + 解析 `config.json`，放阻塞线程池。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_config(app: AppHandle) -> serde_json::Value {
    run_blocking(app, BotHost::config_json).await
}

/// 写回配置（先校验、备份旧文件为 `config.json.bak` 再写盘）。
/// G20：返回热更新回执（`applied` / `needs_restart` / `message`）。
/// async + `spawn_blocking`：原来是同步命令，`apply_hot_config` 要等
/// 引擎锁（`run_step` 持锁整整一拍，常 785ms 以上），外加备份 + 全量
/// 写盘都跑在 UI 线程上，保存配置时会把窗口卡住约 1s。
#[tauri::command(rename_all = "snake_case")]
pub async fn set_config(
    app: AppHandle,
    config: serde_json::Value,
) -> Result<SetConfigResult, String> {
    // Glass：World/Backdrop 变了要切窗口材质（Glass→Acrylic，Fluent→Mica），
    // 否则卡片换了世界、窗口底纹还停在旧材质。先读旧外观，保存成功后再比对。
    #[cfg(target_os = "windows")]
    let old_appearance = app.state::<BotHost>().load_config().appearance;
    let result = run_blocking(app.clone(), move |host| host.save_config(config)).await;
    #[cfg(target_os = "windows")]
    if result.is_ok() {
        let new_appearance = app.state::<BotHost>().load_config().appearance;
        if old_appearance.world != new_appearance.world
            || old_appearance.backdrop != new_appearance.backdrop
        {
            if let Some(window) = app.get_webview_window("main") {
                crate::apply_appearance_vibrancy(&window, &new_appearance.world);
            }
        }
    }
    result
}

/// G30：预览帧（帧环里的最新 1 帧 PNG，base64；无帧返回 Err）。
#[tauri::command(rename_all = "snake_case")]
pub fn preview_frame(host: State<'_, BotHost>) -> Result<PreviewFrameDto, String> {
    host.preview_frame()
}

/// 独立预览：开启（不依赖挂机会话；会话在跑时复用会话帧环，只回提示）。
#[tauri::command(rename_all = "snake_case")]
pub fn preview_start(host: State<'_, BotHost>) -> Result<String, String> {
    host.preview_start()
}

/// 独立预览：停止。
#[tauri::command(rename_all = "snake_case")]
pub fn preview_stop(host: State<'_, BotHost>) {
    host.preview_stop()
}

/// 独立预览：状态（在跑/最近错误/有无帧/黑帧/陈旧；面板分态显示的依据）。
#[tauri::command(rename_all = "snake_case")]
pub fn preview_status(host: State<'_, BotHost>) -> PreviewStatusDto {
    host.preview_status()
}

/// G36：满级换人一次性测试（启动 `intlswaptest` 模块；未注册返回 Err）。
/// async：`start` 要等引擎锁（与 `bot_start` 同理），不能跑在 UI 线程上。
#[tauri::command(rename_all = "snake_case")]
pub async fn test_swap(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.start("intlswaptest")).await
}

/// G29：启动 LAN 监控服务（已在跑时返回当前地址）。
#[tauri::command(rename_all = "snake_case")]
pub fn lan_start(host: State<'_, BotHost>) -> Result<String, String> {
    host.ensure_lan_server()
}

/// G29：停止 LAN 监控服务。
#[tauri::command(rename_all = "snake_case")]
pub fn lan_stop(host: State<'_, BotHost>) -> Result<(), String> {
    host.stop_lan_server()
}

/// G29：LAN 监控服务状态。
#[tauri::command(rename_all = "snake_case")]
pub fn lan_status(host: State<'_, BotHost>) -> LanStatus {
    host.lan_status()
}

/// 运行日志（环形缓冲倒序取 `limit` 条，最新在前）。
#[tauri::command(rename_all = "snake_case")]
pub fn get_logs(host: State<'_, BotHost>, limit: usize) -> Vec<LogEntry> {
    host.logs(limit)
}

/// 联网状态（M4：`NetMonitor` 真实快照，未知一律 -1/空串/false）。
/// async：每次调用都克隆 160 条目标表 + 逐目标查监控统计，网络页与覆盖层
/// 每秒各调一次，放阻塞线程池（`net_status_inner` 本身也已改成不克隆整表）。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_status(app: AppHandle) -> NetStatus {
    run_blocking(app, net_status_inner).await
}

/// 批量测速：目标表全部目标分批并行测一次，失败记 -1；测完更新已测计数。
/// async：160 个目标要跑十几秒，同步执行会把窗口卡死。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_measure_all(app: AppHandle) -> Result<Vec<TargetResult>, String> {
    run_blocking(app, BotHost::measure_all).await
}

/// 取消正在进行的批量测速（无测速在跑时也是 Ok，幂等）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_measure_cancel(host: State<'_, BotHost>) -> Result<(), String> {
    host.cancel_measure();
    Ok(())
}

/// 目标表清单；`last_ms` 优先取监控实时值，监控停着时用最近一次批量测速
/// 的结果，从没测过才是 -1。
/// 加载失败返回 Err（N7），不再吞掉错误返回空数组。
/// async + `spawn_blocking`：返回 160 行 DTO 的全量序列化 + 首次调用时
/// `TargetStore::open` 的读盘/播种/写盘都跑在 UI 线程上；目标表写操作
///（增/删/改 monitor 标志）还要全量克隆 + 全量写盘，同样移出 UI 线程。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_targets(app: AppHandle) -> Result<Vec<TargetDto>, String> {
    run_blocking(app, BotHost::net_target_list).await
}

/// 新增目标并写盘（`label` 为空时用 `ip:port` 补；`kind` 非法时返回中文错误）。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_add_target(app: AppHandle, input: NewTarget) -> Result<TargetDto, String> {
    run_blocking(app, move |host| host.add_net_target(input)).await
}

/// 按 id 删除目标并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_remove_target(app: AppHandle, id: u32) -> Result<(), String> {
    run_blocking(app, move |host| host.remove_net_target(id)).await
}

/// 改目标的 monitor 标志并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_set_monitor(app: AppHandle, id: u32, on: bool) -> Result<(), String> {
    run_blocking(app, move |host| host.set_net_monitor_flag(id, on)).await
}

/// 启动实时监控（用目标表中 monitor=true 的目标；已在运行时只记日志，不报错）。
/// async：首次调用要读目标表文件，`NetMonitor::start` 还要起监控线程 + 抓包。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_start_monitor(app: AppHandle, csv: bool) -> Result<(), String> {
    run_blocking(app, move |host| host.start_net_monitor(csv)).await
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
/// async：`show rule` 是 2 次 netsh 子进程调用（每次最长 3s），
/// 不能跑在 UI 线程上。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_status(app: AppHandle) -> P2pStatus {
    run_blocking(app, BotHost::p2p_status).await
}

/// 启用强制 P2P（Linux 上返回中文「仅 Windows」错误）。
/// async：删旧规则 + 加规则 + 校验是多次 netsh 串行调用，最坏约 20s。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_enable(
    app: AppHandle,
    exe_path: String,
    tcp_too: bool,
) -> Result<String, String> {
    run_blocking(app, move |host| host.p2p_enable(&exe_path, tcp_too)).await
}

/// 关闭强制 P2P（Linux 上返回中文「仅 Windows」错误）。
/// async：同上，多次 netsh 串行调用。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_disable(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::p2p_disable).await
}

/// R1-② 覆盖层贴游戏窗口的内边距（物理像素）：贴在游戏客户区左上角，
/// 留一点边，不压住游戏画面边缘。
#[cfg(target_os = "windows")]
const OVERLAY_INSET_PX: i32 = 16;

/// 游戏内覆盖层窗口（label `net-overlay`）的显示/隐藏；显示时鼠标穿透。
#[tauri::command(rename_all = "snake_case")]
pub fn net_overlay_set_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let Some(window) = app.get_webview_window("net-overlay") else {
        return Err("覆盖层窗口不存在（net-overlay 未创建）".to_string());
    };
    if visible {
        // R1-② 显示时按游戏窗口客户区定位（物理像素，先定位再显示，避免
        // 在旧位置闪一下）：之前固定在默认位置（复验实测 288~320），压在自家
        // 主窗口左上角而非游戏画面里。找不到游戏窗口（未启动/最小化）时
        // 不动位置，只显示。游戏窗口移动后不自动跟随——下次显示时重新对齐。
        #[cfg(target_os = "windows")]
        if let Some((left, top, _right, _bottom)) = crate::tools::game_window_client_rect() {
            let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition {
                x: left + OVERLAY_INSET_PX,
                y: top + OVERLAY_INSET_PX,
            }));
        }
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
        // W3-A 注册了 intlswaptest / intlmanualsample 后总数为 7：
        // 5 个核心 id 在位 + 总数 ≥5（不要锁死总数，注册表是唯一来源）。
        assert!(modules.len() >= 5, "模块总数应 ≥5，实际 {}", modules.len());
        let ids: Vec<&str> = modules.iter().map(|m| m.id).collect();
        for core in [
            "intl",
            "intlweekly",
            "intlladder",
            "intlstudbuy",
            "intlstudtrain",
        ] {
            assert!(ids.contains(&core), "核心模块 {core} 应在注册表");
        }
        assert!(
            ids.contains(&"intlswaptest"),
            "intlswaptest 应已注册（G36）"
        );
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
    fn set_config_returns_hot_apply_receipt() {
        // 未在跑时：写盘成功，回执 applied/needs_restart 为空，并说明下次启动生效。
        let host = BotHost::new();
        let cfg = host.config_json();
        let result = host.save_config(cfg).expect("写盘应成功");
        assert!(result.applied.is_empty());
        assert!(result.needs_restart.is_empty());
        assert!(result.message.contains("下次启动"));
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["applied"], serde_json::Value::Array(vec![]));
        assert_eq!(json["needs_restart"], serde_json::Value::Array(vec![]));
    }

    #[test]
    fn preview_frame_errors_without_frame() {
        let host = BotHost::new();
        assert!(host.preview_frame().is_err());
    }

    /// 独立预览：闲置时状态如实报未运行、无帧、无错误。
    #[test]
    fn preview_status_idle_reports_not_running() {
        let host = BotHost::new();
        let s = host.preview_status();
        assert!(!s.running);
        assert!(!s.has_frame);
        assert!(!s.black);
        assert!(!s.stale);
        assert!(s.error.is_none());
    }

    /// 独立预览：Linux 上捕获本身不支持，开启即明确拒绝（不是静默无帧）。
    #[test]
    #[cfg(not(target_os = "windows"))]
    fn preview_start_rejected_on_linux() {
        let host = BotHost::new();
        let err = host
            .preview_start()
            .expect_err("Linux 上应拒绝开启独立预览");
        assert!(err.contains("仅支持 Windows"), "实际：{err}");
    }

    /// 独立预览：停止是幂等的（没开过也安全）。
    #[test]
    fn preview_stop_is_idempotent() {
        let host = BotHost::new();
        host.preview_stop();
        host.preview_stop();
        assert!(!host.preview_status().running);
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
    fn log_entry_json_keeps_old_shape_and_carries_structured_fields() {
        // B2：未填结构化字段时 JSON 与原来一字不差（旧前端只读 ts/level/message）。
        // 注意：`BotHost::new` 会先写一行“应用启动”进环，这里按 message
        // 找条目，不锁死环内总数。
        let host = BotHost::new();
        host.log("info", "hello");
        let logs = host.logs(10);
        let hello = logs
            .iter()
            .find(|l| l.message == "hello")
            .expect("hello 应进环");
        let json = serde_json::to_value(hello).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "ts": hello.ts,
                "level": "info",
                "message": "hello",
            })
        );
        // 填了结构化字段时同样进环，`get_logs` 与 `bot-event` 同源。
        host.log_full(
            "info",
            "bot_host",
            "lifecycle",
            "start",
            Some("intl".to_string()),
            "启动场景 intl",
        );
        let logs = host.logs(10);
        let started = logs
            .iter()
            .find(|l| l.message == "启动场景 intl")
            .expect("启动场景 intl 应进环");
        let json = serde_json::to_value(started).unwrap();
        assert_eq!(json["module"], "bot_host");
        assert_eq!(json["kind"], "lifecycle");
        assert_eq!(json["action"], "start");
        assert_eq!(json["session_id"], "intl");
        assert_eq!(json["message"], "启动场景 intl");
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
        // N17 / BotStatus 扩展：新字段 snake_case、无数据时填 false/0/空数组。
        assert_eq!(json["hotkey_available"], false);
        assert_eq!(json["maxed_count"], 0);
        assert_eq!(json["division"], 0);
        assert_eq!(json["rating"], 0);
        assert_eq!(json["warnings"], serde_json::Value::Array(vec![]));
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

    /// G31：一次启停在文件里留下配对的会话开始/终态行（Linux 走降级循环，
    /// 终态原因=降级退出）；会话头带版本/系统/exe。
    #[test]
    fn file_log_session_lines_on_start_stop() {
        let host = BotHost::new();
        let started = host.start("intl").expect("启动应成功");
        assert!(started.running);
        // 等降级循环记下 last_error（装配失败的原因），再停。
        let mut status = host.status();
        for _ in 0..40 {
            if status.last_error.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
            status = host.status();
        }
        assert!(status.last_error.is_some());
        let stopped = host.stop();
        assert!(!stopped.running);
        // 终态行由 worker 线程的 finish_worker 写：最多等 2 秒让它落环。
        let mut terminal = None;
        for _ in 0..40 {
            let logs = host.logs(500);
            if let Some(l) = logs.iter().find(|l| l.message.contains("=== 会话结束")) {
                terminal = Some(l.message.clone());
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let terminal = terminal.expect("终态行应进内存环");
        assert!(
            terminal.contains("原因=降级退出"),
            "Linux 降级循环停机原因应为降级退出，实际：{terminal}"
        );
        assert!(terminal.contains("场次 0"), "终态行应含场次汇总");
        assert!(terminal.contains("运行时长"), "终态行应含运行时长");
        // 文件里有配对的会话开始/终态行（当前段；同一进程内各测试共用一段）。
        let path = file_log::current_path().expect("文件日志应已初始化");
        let text = fs::read_to_string(&path).expect("日志文件应可读");
        assert!(text.contains("=== 会话开始"), "文件应有会话开始行");
        assert!(text.contains("=== 会话结束"), "文件应有会话结束行");
        assert!(text.contains("version: \"2.0.0\""), "会话头应有版本");
        assert!(text.contains("os: \""), "会话头应有系统");
    }

    /// 启动零日志：`BotHost::new`（应用启动）即写一行应用会话起始行；
    /// 只打开应用、不启动挂机时文件里也不再只有会话头。
    /// 行文刻意不含“=== 会话开始”（那是挂机会话的标记），不干扰
    /// “上次会话未正常结束”检测。
    #[test]
    fn app_start_writes_session_start_line() {
        let _host = BotHost::new();
        let path = file_log::current_path().expect("文件日志应已初始化");
        let text = fs::read_to_string(&path).expect("日志文件应可读");
        let line = text
            .lines()
            .find(|l| l.contains("应用已就绪"))
            .expect("文件应有应用启动行");
        assert!(
            !line.contains(file_log::SESSION_START_MARKER),
            "应用启动行不应含挂机会话开始标记，实际：{line}"
        );
        // N14：启动行与原版同款——版本 + 系统 + 日志目录三要素齐全。
        assert!(
            line.contains(&format!("V{}", env!("CARGO_PKG_VERSION")))
                && line.contains("日志目录："),
            "启动行应含版本与日志目录，实际：{line}"
        );
    }

    /// G31：`finish_worker` 按传入原因写终态行，每个会话只写一次。
    #[test]
    fn finish_worker_writes_terminal_line_once() {
        let state = Arc::new(Mutex::new(HostState::default()));
        let stop = lock(&state).stop.clone();
        {
            let mut st = lock(&state);
            st.session_start = Some(SystemTime::now());
            st.matches_done = 12;
            st.key_matches = 3;
            st.maxed_count = 1;
            st.running = true;
        }
        finish_worker(&state, &stop, StopReason::UserStop);
        assert!(!lock(&state).running);
        let logs = logs_inner(&state, 10);
        assert_eq!(logs.len(), 1);
        assert!(
            logs[0].message.contains("=== 会话结束：原因=用户停止"),
            "终态行原因应为用户停止，实际：{}",
            logs[0].message
        );
        assert!(logs[0].message.contains("场次 12（关键 3）"));
        assert!(logs[0].message.contains("满级 1"));
        assert!(logs[0].message.contains("运行时长"));
        // 再调一次不重复写。
        finish_worker(&state, &stop, StopReason::UserStop);
        assert_eq!(logs_inner(&state, 10).len(), 1);
        // 旧代线程的 finish_worker 不动新会话的状态。
        let other_stop = Arc::new(AtomicBool::new(false));
        finish_worker(&state, &other_stop, StopReason::EngineStop);
        assert_eq!(logs_inner(&state, 10).len(), 1);
    }

    /// P1-5：重启等窗 120s 可打断——stop 置位时立即放弃，不等满超时；
    /// 未置位时窗口立即可见即返回；无窗口时等满短超时才返回 None。
    /// Windows-only（`wait_for_game_window_stop_aware` 只在 Windows 编译）。
    #[test]
    #[cfg(target_os = "windows")]
    fn restart_window_wait_aborts_on_stop() {
        // stop 已置位：即使窗口立即可见也立即放弃。
        let stop = Arc::new(AtomicBool::new(true));
        let found = wait_for_game_window_stop_aware(
            &|| Some((123, "eFootball".to_string())),
            &|_| Some((1280, 720)),
            &stop,
            Duration::from_secs(120),
        );
        assert!(found.is_none(), "stop 已置位时应立即放弃等窗口");
        // 未置位：窗口立即可见 → 立即返回。
        let stop = Arc::new(AtomicBool::new(false));
        let found = wait_for_game_window_stop_aware(
            &|| Some((123, "eFootball".to_string())),
            &|_| Some((1280, 720)),
            &stop,
            Duration::from_secs(120),
        );
        assert_eq!(found, Some((123, "eFootball".to_string())));
        // 无窗口：等满短超时才返回 None（不等 120s）。
        let stop = Arc::new(AtomicBool::new(false));
        let start = Instant::now();
        let found =
            wait_for_game_window_stop_aware(&|| None, &|_| None, &stop, Duration::from_millis(600));
        assert!(found.is_none());
        assert!(start.elapsed() < Duration::from_secs(5), "短超时应快速返回");
    }

    #[test]
    fn daily_stats_missing_file_is_all_zero_week() {
        let host = BotHost::new();
        let stats = host.daily_stats(7, "all");
        assert_eq!(stats.days.len(), 7);
        assert_eq!(stats.week_total_matches, 0);
        assert_eq!(stats.week_total_minutes, 0.0);
        assert_eq!(stats.last_mode, "");
        // 日期连续 7 天、label 为星期简称。
        assert!(stats.days.iter().all(|d| d.label.starts_with('周')));
        assert!(stats.days.iter().all(|d| d.matches == 0));
        // 区间参数：30 天返回 30 条；超界钳制到 60 天。
        assert_eq!(host.daily_stats(30, "all").days.len(), 30);
        assert_eq!(host.daily_stats(0, "all").days.len(), 1);
        assert_eq!(host.daily_stats(999, "all").days.len(), 60);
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
        let domain = targets
            .iter()
            .find(|t| t.kind == TargetKind::Domain)
            .cloned();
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
        let listed = host.net_target_list().expect("目标表应能加载");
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
        // 通道状态：未监控时一律 unknown，不编造。
        assert_eq!(json["game_channel"], "unknown");
        assert_eq!(json["github_channel"], "unknown");
        assert_eq!(json["update_source_channel"], "unknown");
    }

    #[test]
    fn net_target_list_returns_result() {
        // N7：加载成功时 Ok；目标表播种后应有 160 行。
        let host = BotHost::new();
        let targets = host.net_target_list().expect("目标表应能加载");
        assert_eq!(targets.len(), 160);
    }

    #[test]
    fn start_net_monitor_with_monitored_target_reports_monitoring() {
        let host = BotHost::new();
        let targets = host.net_target_list().unwrap();
        let first = targets[0].id;
        host.set_net_monitor_flag(first, true).unwrap();
        host.start_net_monitor(false).expect("应能启动监控");
        assert!(net_status_inner(&host).monitoring);
        // note 里如实标注未接线的抓包/STUN/内存读（N4）。
        assert!(
            net_status_inner(&host).note.contains("未接线"),
            "监控中 note 应标注未接线字段"
        );
        host.stop_net_monitor().unwrap();
        assert!(!net_status_inner(&host).monitoring);
        // 清理：把 monitor 标志复位，不影响其他单测（共享 data 目录）。
        host.set_net_monitor_flag(first, false).unwrap();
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
