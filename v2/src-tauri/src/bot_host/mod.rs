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
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// 网络/局域网命令层（见 `net_cmds.rs`）。声明为 `pub`：`generate_handler!`
/// 要按 `bot_host::net_cmds::xxx` 找命令宏，glob 重新导出取不到宏。
pub mod net_cmds;

/// 工作循环（见 `worker.rs`）。
mod worker;
mod task_status;
mod lifecycle;
mod preview;
mod network;
pub(crate) use network::net_status_inner;
pub(crate) mod rotation;
mod diagnostic_queue;
mod diagnostics;
mod session_events;
use session_events::{heartbeat_line, session_terminal_line, NotifyWatcher, StopReason};
pub(crate) mod collection;
mod preview_lifecycle;
mod checkpoint;
#[cfg(any(windows, test))]
mod capture_recovery;
mod preview_read;
#[cfg(any(windows, test))]
mod match_archive;

use preview_lifecycle::StandalonePreview;

#[cfg(windows)]
const STEAM_INPUT_HELP: &str =
    "仍无效时，可在 Steam 库右键 eFootball → 属性 → 控制器 → 禁用 Steam 输入，再重启游戏。";

use worker::worker_loop;
#[cfg(target_os = "windows")]
use worker::restore_pads_logged;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use v2_bot::engine::{BotEngine, EnginePhaseProbe, HotApplyReport, NavigationEvent, SideChannelOutcome};
#[cfg(target_os = "windows")]
use v2_bot::pad_rebuild::{PadRebuildAction, ProxySeenVerdict};
use v2_bot::scenarios::{all_scenarios, find_module, MODULES};
#[cfg(target_os = "windows")]
use v2_core::config::PadBackendKind;
use v2_core::config::{config_path, daily_stats_path, data_dir, migrate_daily_stats};
use v2_core::{AppConfig, CalDate, DailyStatsStore, DailyStatsWriter};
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
// 右栏日志历史深度：500 条只够几分钟的挂机记录，翻两页就到底；
// 2000 条约 300KB，够回看一整场，也不至于让 IPC 克隆变成负担。
const LOG_CAP: usize = 2000;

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
        || daily_stats_path(&dir).exists()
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
    if let Some(d) = crate::embedded_assets::extracted_dir() {
        candidates.push(d.join("models"));
    }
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
    if let Some(dir) = crate::embedded_assets::extracted_dir() {
        candidates.push(dir.join("onnxruntime.dll"));
    }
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
        let mut tapping = frame_ring::TappingCapturer::preview(capturer, Arc::clone(&ring));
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
    pub resume_offer: Option<checkpoint::Offer>,
    pub steam_rotation_active: bool,
    pub running: bool,
    pub paused: bool,
    /// Requested mode is not confirmed until the worker reaches a tick boundary.
    pub pause_pending: Option<bool>,
    pub scenario_pending: Option<String>,
    pub stop_pending: bool,
    pub session_phase: &'static str,
    pub session_generation: u64,
    pub task_status: Option<task_status::TaskStatus>,
    pub hotkey_active: Option<String>,
    pub resume_hotkey_active: Option<String>,
    pub config_pending: bool,
    pub config_applied: Option<ConfigApplyStatus>,
    pub capture_active: Option<&'static str>,
    pub ocr_tier_active: Option<&'static str>,
    pub inference_backend_active: Option<&'static str>,
    pub inference_threads_active: Option<usize>,
    pub inference_fallback_cpu: bool,
    pub stopped: bool,
    pub active_scenario: Option<String>,
    pub matches_done: u32,
    pub key_matches: u32,
    pub skipped_matches: u32,
    pub last_action: Option<String>,
    pub current_screen: Option<String>,
    pub recent_issue: Option<LogEntry>,
    pub navigation: Option<NavigationEvent>,
    pub last_error: Option<String>,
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

/// 判断一条日志是否属于真正影响挂机、需要用户关注的「最近异常」。
/// 屏蔽不影响挂机主流程的辅助/兜底警告（如托盘最小化失败、静音失败、词典同步、
/// 虚拟显示器回退、对局归档/统计写盘警告、以及正在自愈中的过渡提示），并由
/// `latest_recent_issue` 限定在当前会话边界内，避免旧会话告警跨局残留。
pub(crate) fn is_actionable_recent_issue(entry: &LogEntry) -> bool {
    match entry.level.as_str() {
        "error" => true,
        "warn" => {
            let m = entry.message.as_str();
            const IGNORED_PATTERNS: &[&str] = &[
                "静音",
                "取消静音",
                "音频",
                "异常转储已保存",
                "诊断已跳过",
                "诊断写盘失败",
                "对局未归档",
                "每日统计",
                "对局归档",
                "清理场次记录",
                "保存场次记录",
                "旧版统计迁移",
                "最小化到托盘失败",
                "LAN 监控",
                "[词典]",
                "停机时虚拟手柄提交失败",
                "虚拟显示器不可用，已回退",
                "停靠失败（继续前台挂机）",
                "自动拉起游戏失败（挂机继续）",
                "重启放弃后重新停靠失败",
                "重启后重新停靠失败",
                "菜单停滞复核失败，保留原捕获会话",
                "等待首张可用画面",
                "本周巡回活动已完成",
                "已达到目标",
                "用户手动停止",
            ];
            !IGNORED_PATTERNS.iter().any(|pat| m.contains(pat))
        }
        _ => false,
    }
}

fn latest_recent_issue(logs: &VecDeque<LogEntry>) -> Option<LogEntry> {
    for entry in logs.iter().rev() {
        if entry.kind.as_deref() == Some("lifecycle") && entry.action.as_deref() == Some("start") {
            break;
        }
        if is_actionable_recent_issue(entry) {
            return Some(entry.clone());
        }
    }
    None
}

/// 状态快照的自由函数版（GUI 命令与 LAN 服务共用；见 `BotHost::status`）。
/// 只读缓存，不碰引擎锁——worker 每拍把计数/暂停/停机写回 `HostState`；
/// 合入修正：旧版这里读引擎锁，与 `bot_status` 缓存读的目标相悖
///（暂停/恢复/停止命令也会在 `run_step` 持锁期间被挡住）。
fn status_snapshot(state: &Arc<Mutex<HostState>>) -> BotStatus {
    let st = lock(state);
    BotStatus {
        resume_offer: st.resume_checkpoint.as_ref().map(checkpoint::Checkpoint::offer),
        steam_rotation_active: st.rotation_owner.is_some(),
        running: st.running || st.rotation_owner.is_some(),
        paused: st.paused,
        pause_pending: st.pending_pause,
        scenario_pending: st.pending_scenario.clone(),
        stop_pending: st.stop_pending(),
        session_phase: st.session_phase(),
        session_generation: st.session_generation,
        task_status: st.running.then_some(st.task_status),
        hotkey_active: st.hotkey_active.clone(),
        resume_hotkey_active: st.resume_hotkey_active.clone(),
        config_pending: st.config_pending,
        config_applied: st.config_applied.clone(),
        capture_active: st.capture_active,
        ocr_tier_active: st.ocr_tier_active,
        inference_backend_active: st.inference_backend_active,
        inference_threads_active: st.inference_threads_active,
        inference_fallback_cpu: st.inference_fallback_cpu,
        stopped: st.rotation_owner.is_none()
            && (st.engine_stopped || (st.active_scenario.is_some() && !st.running)),
        active_scenario: st.active_scenario.clone(),
        matches_done: st.matches_done,
        key_matches: st.key_matches,
        skipped_matches: st.skipped_matches,
        last_action: st.last_action.clone(),
        current_screen: st.last_screen.clone(),
        navigation: st.navigation.back().cloned(),
        recent_issue: latest_recent_issue(&st.logs),
        last_error: st.last_error.clone(),
        stop_reason: st.stop_reason.clone(),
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

/// GUI and LAN enqueue one latest pause state rather than waiting on native recognition.
fn request_pause_inner(state: &Arc<Mutex<HostState>>, paused: bool) -> BotStatus {
    {
        let mut st = lock(state);
        if st.running && !st.stopping && !st.stop.load(Ordering::Acquire) {
            st.pending_pause = (st.paused != paused).then_some(paused);
            st.pending_step = false;
            st.pause_signal.store(
                st.pending_pause == Some(true) || st.pending_scenario.is_some(),
                Ordering::Release,
            );
        }
    }
    status_snapshot(state)
}

/// One outstanding manual tick is enough; do not let repeated clicks queue a burst.
fn step_inner(state: &Arc<Mutex<HostState>>) -> BotStatus {
    {
        let mut st = lock(state);
        if st.running && !st.stopping && st.paused && st.pending_pause.is_none()
            && !st.stop.load(Ordering::Acquire)
        {
            st.pending_step = true;
        }
    }
    status_snapshot(state)
}

/// Only the worker calls this, while it owns the engine between ticks. No native
/// capture, OCR or config apply runs while the cached-status mutex is held.
fn apply_pending_controls(engine: &mut BotEngine, state: &Arc<Mutex<HostState>>) {
    let (cfg, scenario) = {
        let mut st = lock(state);
        if st.stop.load(Ordering::Acquire) {
            return;
        }
        if let Some(paused) = st.pending_pause.take() {
            engine.set_paused(paused);
            st.paused = paused;
            #[cfg(target_os = "windows")]
            if let Some(hk) = st.hotkey.as_mut() {
                hk.sync_paused(paused);
            }
            let session = st.active_scenario.clone();
            st.push_log_full(
                "info",
                LogFields {
                    module: Some("bot_host"),
                    kind: Some("lifecycle"),
                    action: Some(if paused { "pause" } else { "resume" }),
                    session_id: session,
                    ..Default::default()
                },
                if paused { "已暂停" } else { "已恢复" },
            );
        }
        if std::mem::take(&mut st.pending_step) && engine.is_paused() {
            engine.request_step();
            st.push_log("info", "单步执行");
        }
        (st.pending_hot_config.take(), st.pending_scenario.take())
    };
    if let Some(next) = scenario {
        let from = engine.active_scenario_id().map(str::to_string);
        let changed = engine.set_active(&next);
        let mut st = lock(state);
        if changed && !st.stop.load(Ordering::Acquire) {
            st.confirm_scenario_switch(&next, from.as_deref());
        }
    }
    if let Some(mut cfg) = cfg {
        // Legacy weekly-only handoff is no longer a user setting.
        cfg.weekly.after_complete_module.clear();
        let HotApplyReport { mut applied, mut needs_restart } = engine.apply_hot_config(&cfg);
        let error = if needs_restart.iter().any(|field| field == "hotkey") {
            needs_restart.retain(|field| field != "hotkey");
            match refresh_session_hotkey(state, &cfg.hotkey) {
                Ok(()) => {
                    engine.acknowledge_hotkey(cfg.hotkey);
                    applied.push("hotkey".into());
                    None
                }
                Err(error) => Some(error),
            }
        } else {
            None
        };
        let mut st = lock(state);
        if st.stop.load(Ordering::Acquire) {
            return;
        }
        if !applied.is_empty() {
            st.push_log("info", format!("热更新已应用：{}", applied.join("、")));
        }
        if !needs_restart.is_empty() {
            st.push_log(
                "info",
                format!("以下配置需重启挂机才生效：{}", needs_restart.join("、")),
            );
        }
        if let Some(error) = &error {
            st.push_log("warn", error.clone());
        }
        st.config_revision = st.config_revision.saturating_add(1);
        st.config_pending = st.pending_hot_config.is_some();
        st.config_applied = Some(ConfigApplyStatus {
            revision: st.config_revision, applied, needs_restart, error,
        });
    }
    let st = lock(state);
    st.pause_signal.store(
        st.pending_pause == Some(true) || st.pending_scenario.is_some(),
        Ordering::Release,
    );
}

fn startup_result(st: &HostState, stop: &Arc<AtomicBool>, collection_cancelled: bool) -> Result<(), String> {
    if st.rotation_owner.as_ref().is_some_and(|owner| owner.load(Ordering::Acquire)) {
        return Err("Steam 自动换号已取消".into());
    }
    if collection_cancelled {
        return Err("采集已取消。".into());
    }
    if !Arc::ptr_eq(&st.stop, stop) || stop.load(Ordering::Acquire) {
        return Err("启动已取消".into());
    }
    Ok(())
}

fn queue_hot_config(state: &Arc<Mutex<HostState>>, cfg: AppConfig) -> bool {
    let mut st = lock(state);
    if (st.starting || (st.running && !st.stop.load(Ordering::Acquire)))
        && !st.stopping && !st.updating
        && !st.collection.as_ref().is_some_and(|run| run.is_running())
    {
        st.pending_hot_config = Some(cfg);
        st.config_pending = true;
        true
    } else {
        false
    }
}

fn input_hotkey_config(
    cfg: &v2_core::config::HotkeyConfig,
) -> Result<v2_input::hotkey::HotkeyConfig, String> {
    let parsed = v2_input::hotkey::HotkeyConfig::from_config_values(
        cfg.virtual_key, cfg.is_mouse, cfg.modifiers, cfg.enabled,
        cfg.resume_virtual_key, cfg.resume_is_mouse, cfg.resume_modifiers,
    ).ok_or("热键键码或修饰键超出范围")?;
    let valid = |code: u16, mouse: bool| {
        if mouse { matches!(code, 1 | 2 | 4 | 5 | 6) } else { (1..=0xfe).contains(&code) }
    };
    if cfg.enabled && (!valid(parsed.virtual_key, parsed.is_mouse)
        || parsed.modifiers > 15 || parsed.resume_modifiers > 15
        || (parsed.has_resume() && !valid(parsed.resume_virtual_key, parsed.resume_is_mouse)))
    {
        return Err("主热键或恢复热键无效，当前绑定继续生效".into());
    }
    if parsed.has_resume() && (parsed.virtual_key, parsed.is_mouse, parsed.modifiers)
        == (parsed.resume_virtual_key, parsed.resume_is_mouse, parsed.resume_modifiers)
    {
        return Err("主热键和恢复热键不能相同，当前绑定继续生效".into());
    }
    Ok(parsed)
}

#[cfg(target_os = "windows")]
fn refresh_session_hotkey(
    state: &Arc<Mutex<HostState>>,
    cfg: &v2_core::config::HotkeyConfig,
) -> Result<(), String> {
    let binding = input_hotkey_config(cfg)?;
    let mut st = lock(state);
    if st.stopping || (!st.starting && st.stop.load(Ordering::Acquire)) {
        return Err("挂机正在退出，热键将于下次启动时重新读取".into());
    }
    if let Some(hook) = &mut st.hotkey {
        hook.reconfigure(binding).map_err(|_| "热键更新失败，当前绑定继续生效")?;
    } else if binding.enabled {
        drop(st);
        let mut hook = v2_input::hotkey::GlobalHotkey::register(binding)
            .map_err(|_| "全局热键注册失败，请使用界面按钮")?;
        st = lock(state);
        if st.stopping || (!st.starting && st.stop.load(Ordering::Acquire)) {
            drop(st);
            return Err("挂机正在退出，热键将于下次启动时重新读取".into());
        }
        hook.sync_paused(st.paused);
        st.hotkey = Some(hook);
    }
    st.hotkey_available = binding.enabled;
    st.hotkey_active = binding.enabled.then(|| binding.display());
    st.resume_hotkey_active = binding.resume_display();
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn refresh_session_hotkey(
    _state: &Arc<Mutex<HostState>>,
    cfg: &v2_core::config::HotkeyConfig,
) -> Result<(), String> {
    input_hotkey_config(cfg)?;
    if cfg.enabled { Err("当前系统不支持全局热键".into()) } else { Ok(()) }
}

/// 停止的自由函数版（GUI 命令与 LAN 服务共用；含通知会话结束 + 取消静音）。
/// 日志由 `push_log` 单入口负责（内存环 + 文件双写），这里只写内存环的说法
/// 已过期：现在 `push_log` 内已同时写文件，LAN 路径同样进文件。
fn stop_inner(
    state: &Arc<Mutex<HostState>>,
    notify: &Arc<Feed>,
) -> BotStatus {
    stop_inner_with_timeout(state, notify, STOP_JOIN_TIMEOUT)
}

fn stop_inner_with_timeout(
    state: &Arc<Mutex<HostState>>,
    notify: &Arc<Feed>,
    timeout: Duration,
) -> BotStatus {
    let mut st = lock(state);
    if let Some(cancel) = st.rotation_owner.as_ref() {
        cancel.store(true, Ordering::Release);
        st.stop.store(true, Ordering::Release);
    }
    if st.starting {
        // Startup owns rollback of anything it has already prepared. Latch a
        // stop for the admitted generation; do not wait on native startup work.
        st.stop.store(true, Ordering::Release);
        drop(st);
        return status_snapshot(state);
    }
    if !st.running || st.stopping {
        drop(st);
        return status_snapshot(state);
    }
    st.stopping = true;
    st.stop.store(true, Ordering::Release);
    st.hotkey_available = false;
    st.hotkey_active = None;
    st.resume_hotkey_active = None;
    st.pending_pause = None;
    st.pending_step = false;
    st.pending_hot_config = None;
    st.config_pending = false;
    st.pending_scenario = None;
    st.inference_backend_active = None;
    st.inference_threads_active = None;
    st.inference_fallback_cpu = false;
    st.pause_signal.store(false, Ordering::Release);
    let handle = st.worker.take();
    drop(st);
    // The worker owns hotkey teardown. Its join (including message-pump
    // shutdown) must remain behind the same timeout, never precede it.
    let mut timed_out = false;
    if let Some(handle) = handle {
        let deadline = std::time::Instant::now() + timeout;
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            thread::sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(20)));
        }
        if handle.is_finished() {
            if let Err(e) = handle.join() {
                lock(state).push_log(
                    "error",
                    format!("后台线程以 panic 结束：{}", panic_payload(&e)),
                );
            }
        } else {
            timed_out = true;
            let mut st = lock(state);
            st.worker = Some(handle);
            let stage = st.worker_phase.label().unwrap_or("原生调用或收尾");
            st.note_stop_reason(format!("停止请求已发送，但后台仍卡在{stage}；恢复前不会启动第二个会话"));
        }
    }
    let summary = {
        let mut st = lock(state);
        st.running = false;
        st.paused = false;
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
            if timed_out { "停止请求已发送，等待后台退出" } else { "已停止" },
        );
        session_events::NotifyWatcher::format_stop_notice(
            st.stop_reason.as_deref().or(Some("用户手动停止")),
            st.matches_done,
            st.key_matches,
            st.maxed_count,
        )
    };
    notify.stopped(&summary);
    notify.session_stop();
    if std::mem::take(&mut lock(state).game_muted_by_bot) {
        let (ok, msg) = audio::set_game_muted(false);
        lock(state).push_log(if ok { "info" } else { "warn" }, msg);
    }
    lock(state).stopping = false;
    status_snapshot(state)
}

const MEASURE_IDLE: u8 = 0;
const MEASURE_RUNNING: u8 = 1;
const MEASURE_CANCELLED: u8 = 2;

struct MeasureRun<'a>(&'a AtomicU8);

impl<'a> MeasureRun<'a> {
    fn begin(state: &'a AtomicU8) -> Result<Self, String> {
        state.compare_exchange(MEASURE_IDLE, MEASURE_RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self(state))
            .map_err(|_| "已有一轮批量测速正在进行，请等它结束或取消".into())
    }

    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == MEASURE_CANCELLED
    }

    fn cancel(state: &AtomicU8) {
        let _ = state.compare_exchange(MEASURE_RUNNING, MEASURE_CANCELLED,
                                       Ordering::AcqRel, Ordering::Acquire);
    }
}

impl Drop for MeasureRun<'_> {
    fn drop(&mut self) {
        self.0.store(MEASURE_IDLE, Ordering::Release);
    }
}

/// 日志的自由函数版（GUI 命令与 LAN 服务共用）。
fn logs_inner(state: &Arc<Mutex<HostState>>, limit: usize) -> Vec<LogEntry> {
    lock(state).logs.iter().rev().take(limit).cloned().collect()
}

/// LAN 服务调用的控制操作（与 GUI 命令同口径；`lan_server.rs` 用）。
pub(crate) fn ctl_pause(ctrl: &LanControl) -> BotStatus {
    request_pause_inner(&ctrl.state, true)
}

pub(crate) fn ctl_resume(ctrl: &LanControl) -> BotStatus {
    request_pause_inner(&ctrl.state, false)
}

pub(crate) fn ctl_stop(ctrl: &LanControl) -> BotStatus {
    if let Some(run) = lock(&ctrl.state).collection.as_ref().filter(|r| r.is_running()) {
        run.cancel();
    }
    stop_inner(&ctrl.state, &ctrl.notify)
}

pub(crate) fn ctl_step(ctrl: &LanControl) -> BotStatus {
    step_inner(&ctrl.state)
}

pub(crate) fn ctl_status(ctrl: &LanControl) -> BotStatus {
    status_snapshot(&ctrl.state)
}

pub(crate) fn ctl_logs(ctrl: &LanControl, limit: usize) -> Vec<LogEntry> {
    logs_inner(&ctrl.state, limit)
}

pub(crate) fn ctl_preview(ctrl: &LanControl) -> Result<PreviewFrameDto, String> {
    let screen = lock(&ctrl.state).last_screen.clone();
    let frame = ctrl
        .frame_ring
        .lock()
        .ok()
        .and_then(|ring| ring.latest.clone());
    match frame {
        Some(f) => Ok(PreviewFrameDto {
            png_base64: base64_encode(f.png().ok_or("预览帧编码失败")?),
            width: f.width,
            height: f.height,
            black: f.black,
            at: chrono::DateTime::<chrono::Utc>::from(f.at).to_rfc3339(),
            screen,
        }),
        None => Err("暂无预览帧（挂机未启动或尚未收到第一帧）".to_string()),
    }
}

pub(crate) fn ctl_diag_report(ctrl: &LanControl) -> Result<String, String> {
    let app = lock(&ctrl.state)
        .emitter
        .clone()
        .ok_or_else(|| "应用句柄未就绪，无法远程生成诊断包".to_string())?;
    let report = crate::tools::generate_diag_report_inner(
        app.state::<BotHost>().inner(),
        Some("LAN 远程触发".to_string()),
    )?;
    let name = Path::new(&report.zip_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&report.zip_path)
        .to_string();
    Ok(name)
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
    resume_checkpoint: Option<checkpoint::Checkpoint>,
    resume_account: Option<u32>,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    logs: VecDeque<LogEntry>,
    navigation: VecDeque<NavigationEvent>,
    last_action: Option<String>,
    /// 上次「动作」日志的时间（动作类型变化时记一条，1.2s 内不重复）。
    last_action_log_at: Option<Instant>,
    last_error: Option<String>,
    /// 本次停机的可读原因（「已完成 20 场…」「输入链路无响应…」）。
    /// 用户自己按停止时为空。随下一次 `bot_start` 清空。
    stop_reason: Option<String>,
    worker_phase: EnginePhaseProbe,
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
    pending_pause: Option<bool>,
    pause_signal: Arc<AtomicBool>,
    pending_step: bool,
    pending_hot_config: Option<AppConfig>,
    config_pending: bool,
    config_revision: u64,
    config_applied: Option<ConfigApplyStatus>,
    session_generation: u64,
    worker_activity: WorkerActivity,
    task_status: task_status::TaskStatus,
    capture_active: Option<&'static str>,
    ocr_tier_active: Option<&'static str>,
    inference_backend_active: Option<&'static str>,
    inference_threads_active: Option<usize>,
    inference_fallback_cpu: bool,
    pending_scenario: Option<String>,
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
    stopping: bool,
    updating: bool,
    collection: Option<Arc<collection::Collector>>,
    rotation_owner: Option<Arc<AtomicBool>>,
    #[cfg(windows)]
    rotation_game_account: Option<u32>,
    rotation_view: rotation::QueueView,
    #[cfg(windows)]
    rotation_completed: bool,
    /// N17：全局热键是否已注册成功（`GlobalHotkey::register` 的结果）。
    hotkey_available: bool,
    hotkey_active: Option<String>,
    resume_hotkey_active: Option<String>,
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
    /// G35：本次会话是否由助手主动静音了游戏（停机 / 自停 / 退出时据此恢复）。
    game_muted_by_bot: bool,
    /// G35：启动时缓存的警告（HDR/独显检测，Windows DXGI；检测不到为空）。
    warnings: Vec<String>,
    /// B2 事件流的发射端（`main.rs` 的 `setup` 里由 `BotHost::set_app_handle`
    /// 置入；未置入时（单测 / 无窗口）只写环形缓冲，不发事件）。
    /// 放在 `state` 锁内是刻意的：`push_log` 的全部调用方（工作线程、
    /// LAN 线程、命令）都只拿得到 `state`，放这里才能保证“进环必发事件”，
    /// 不会出现某条路只写环不发事件。`emit` 本身不阻塞、不重入本锁。
    emitter: Option<AppHandle>,
}

#[derive(Clone, Copy)]
enum WorkerActivity {
    Waiting,
    Running,
    Restarting,
    Degraded,
}

impl Default for HostState {
    fn default() -> Self {
        Self {
            resume_checkpoint: None,
            resume_account: None,
            worker: None,
            stop: Arc::new(AtomicBool::new(false)),
            logs: VecDeque::new(),
            navigation: VecDeque::new(),
            last_action: None,
            last_action_log_at: None,
            last_error: None,
            stop_reason: None,
            worker_phase: EnginePhaseProbe::default(),
            running: false,
            matches_done: 0,
            key_matches: 0,
            skipped_matches: 0,
            active_scenario: None,
            last_screen: None,
            paused: false,
            pending_pause: None,
            pause_signal: Arc::new(AtomicBool::new(false)),
            pending_step: false,
            pending_hot_config: None,
            config_pending: false,
            config_revision: 0,
            config_applied: None,
            session_generation: 0,
            worker_activity: WorkerActivity::Waiting,
            task_status: Default::default(),
            capture_active: None,
            ocr_tier_active: None,
            inference_backend_active: None,
            inference_threads_active: None,
            inference_fallback_cpu: false,
            pending_scenario: None,
            engine_stopped: false,
            game_muted_by_bot: false,
            maxed_count: 0,
            division: 0,
            rating: 0,
            current_match_id: None,
            recent_matches: VecDeque::new(),
            starting: false,
            stopping: false,
            updating: false,
            collection: None,
            rotation_owner: None,
            #[cfg(windows)]
            rotation_game_account: None,
            rotation_view: rotation::QueueView::default(),
            #[cfg(windows)]
            rotation_completed: false,
            hotkey_available: false,
            hotkey_active: None,
            resume_hotkey_active: None,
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

/// 运行栏只显示进度和异常。文件保留原始日志用于排查。
fn runtime_log_text<'a>(level: &str, message: &'a str) -> Option<&'a str> {
    if matches!(level, "debug" | "trace") {
        return None;
    }
    if level != "info" {
        return Some(message);
    }
    let (tag, body) = message.strip_prefix('[')
        .and_then(|text| text.split_once("] "))
        .unwrap_or(("", message));
    if matches!(
        tag,
        "OCR原文" | "决策" | "比赛页定位" | "性能" | "性能分布" | "PerfTrace" | "v2-vision"
            | "sidecar" | "sidecar 耗时"
    ) || body.starts_with("手柄 ")
        || (body.starts_with("等待 ") && body.ends_with("ms"))
        || body.starts_with("动作：")
        || body.starts_with("认不出的界面（")
        || (body.starts_with("界面=") && body.contains(" · 词"))
        || (tag == "周活动" && body.starts_with("界面：") && body.contains(" · 阶段="))
    {
        return None;
    }
    if message.starts_with("定位到游戏窗口 hwnd=") {
        return Some("已定位到游戏窗口");
    }
    if message.starts_with("界面：") {
        return Some(message.split("（OCR ").next().unwrap_or(message));
    }
    Some(message.split("（目标可见=").next().unwrap_or(message))
}

impl HostState {
    fn session_phase(&self) -> &'static str {
        if self.updating {
            "updating"
        } else if self.stop_pending() {
            "stopping"
        } else if self.starting {
            "starting"
        } else if self.running && self.paused {
            "paused"
        } else if self.running {
            match self.worker_activity {
                WorkerActivity::Waiting => "waiting_for_game",
                WorkerActivity::Running => "running",
                WorkerActivity::Restarting => "restarting",
                WorkerActivity::Degraded => "degraded",
            }
        } else if self.rotation_owner.is_some() {
            "restarting"
        } else if self.last_error.is_some() {
            "failed"
        } else {
            "idle"
        }
    }

    fn worker_live(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| !worker.is_finished())
    }

    fn stop_pending(&self) -> bool {
        self.stopping || (self.stop.load(Ordering::Acquire) && (self.starting || self.worker_live()))
            || self.rotation_owner.as_ref().is_some_and(|cancel| cancel.load(Ordering::Acquire))
    }

    fn confirm_scenario_switch(&mut self, next: &str, from: Option<&str>) {
        self.active_scenario = Some(next.to_string());
        self.task_status = Default::default();
        self.matches_done = 0;
        self.key_matches = 0;
        self.skipped_matches = 0;
        self.last_action = None;
        self.last_screen = None;
        self.current_match_id = None;
        self.navigation.clear();
        self.push_log_full(
            "info",
            LogFields {
                module: Some("bot_host"),
                kind: Some("lifecycle"),
                action: Some("switch_scenario"),
                session_id: Some(next.to_string()),
                ..Default::default()
            },
            format!("切换场景：{} → {next}", from.unwrap_or("无")),
        );
    }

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
        file_log::write(level, &message);
        let Some(message) = runtime_log_text(level, &message) else {
            return;
        };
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
            message: message.to_string(),
        });
        while self.logs.len() > LOG_CAP {
            self.logs.pop_front();
        }
        if let (Some(app), Some(entry)) = (&self.emitter, self.logs.back()) {
            let _ = app.emit("bot-event", entry);
        }
    }

    /// 记一次错误：更新 `last_error`；只有错误文本变化时才进环形缓冲，
    /// 同一条错误不每 200ms 刷屏。
    /// 停机原因留在运行日志和状态；正常完成是提醒，不进入「最近异常」。
    fn note_stop_reason(&mut self, message: String) {
        if self.stop_reason.as_deref() != Some(message.as_str()) {
            self.stop_reason = Some(message.clone());
            let level = if message == v2_bot::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON {
                "info"
            } else {
                "warn"
            };
            self.push_log(level, format!("停止挂机：{message}"));
        }
    }

    fn note_error(&mut self, message: String) {
        if self.last_error.as_deref() != Some(message.as_str()) {
            self.last_error = Some(message.clone());
            self.push_log("error", message);
        }
    }
}

/// Bot 宿主：引擎 + 状态 + 数据目录 + 网络层。由 `main.rs` 用 `tauri::Builder::manage` 注册。
pub struct BotHost {
    /// Retains the last engine only after its worker returns.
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
    /// 同一时刻只允许一轮批量测速，取消状态归属于当前运行。
    measure_state: AtomicU8,
    /// G30：预览帧环（最新 1 帧 PNG，worker 线程写、命令侧读）。
    frame_ring: FrameRing,
    /// 独立预览（表五“预览（用户已报）”）：不依赖挂机会话的取帧线程；
    /// 会话启动后 `start` 先停掉它，worker 复用同一帧环，不双开捕获器。
    preview: Arc<Mutex<Option<StandalonePreview>>>,
    preview_frame_read: preview_read::PreviewRead,
    preview_status_read: preview_read::PreviewRead,
    /// G23：通知推送层（合并节流 + 每日配额 + 运行摘要 + 生命周期）。
    notify: Arc<Feed>,
    /// G25：采样状态（手动采样开关/间隔/当日计数 + 可疑帧节流）。
    sampling: SharedSampling,
    diagnostics: std::sync::OnceLock<Arc<diagnostics::DiagnosticWriter>>,
    // Same writer and latest totals across every stop/start.
    stats_writer: std::sync::OnceLock<Option<DailyStatsWriter>>,
    #[cfg(windows)]
    match_archive: std::sync::OnceLock<Option<match_archive::MatchArchive>>,
    config_write: Mutex<()>,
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
        let (should_write, msg, restore_audio) = {
            let mut st = lock(&self.state);
            let restore_audio = std::mem::take(&mut st.game_muted_by_bot);
            if st.running && st.session_start.is_some() && !st.session_terminal_written {
                let (_, msg) = session_terminal_line(&st, StopReason::AppExit);
                (true, msg, restore_audio)
            } else {
                (false, String::new(), restore_audio)
            }
        };
        if restore_audio {
            let _ = audio::set_game_muted(false);
        }
        if should_write {
            file_log::write_sync("info", &msg);
        }
    }
}

/// While the updater's old process remains alive to watch the candidate, no
/// user action may create another capture/input worker after shutdown.
pub(crate) struct UpdateQuiesce<'a>(&'a BotHost);

impl Drop for UpdateQuiesce<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).updating = false;
    }
}

impl BotHost {
    /// 新建宿主（只解析数据目录，不读配置、不启动线程、不碰目标表文件）。
    /// 另初始化进程级文件日志（G31：`data/logs/`；配置损坏时仍用默认值
    /// 初始化，不让“配置坏了 = 没有日志”）。
    #[must_use]
    pub fn new() -> Self {
        Self::with_data_dir(resolve_data_dir())
    }

    fn with_data_dir(data_dir: PathBuf) -> Self {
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
        // P1-10：写盘线程起不来时如实记错（stderr），不再静默丢日志。
        if let Err(e) = file_log::init_once(
            &data_dir.join("logs"),
            log_enabled,
            &log_level,
            log_max_files,
            log_retention,
        ) {
            eprintln!("{e}");
        }
        let mut state = HostState::default();
        match v2_bot::ocr_norm::load_lexicon_overrides(&data_dir) {
            Ok(0) => {}
            Ok(n) => state.push_log("info", format!("[词典] 已加载外部词典覆盖规则：{n} 条")),
            Err(e) => state.push_log("warn", format!("[词典] {e}")),
        }
        if let Err(e) = migrate_daily_stats(&data_dir) {
            state.push_log("warn", format!("[统计] 旧版统计迁移失败，原文件未修改：{e}"));
        }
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
                crate::app_version::current(),
                os_version_string(),
                data_dir.join("logs").display()
            ),
        );
        file_log::sync();
        // A checkpoint is written only for an unfinished task and removed on
        // normal termination. File logging can be disabled or rotated.
        if data_dir.join("match-resume.json").is_file() {
            if let Ok(cfg) = AppConfig::load_from(&config_path(&data_dir), false) {
                state.resume_checkpoint = checkpoint::Checkpoint::load(&data_dir, &cfg);
            }
        }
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
            measure_state: AtomicU8::new(MEASURE_IDLE),
            frame_ring: frame_ring::new_frame_ring(),
            preview: Arc::new(Mutex::new(None)),
            preview_frame_read: preview_read::PreviewRead::default(),
            preview_status_read: preview_read::PreviewRead::default(),
            notify: Arc::new(Feed::new()),
            sampling: sampling::new_sampling(),
            diagnostics: std::sync::OnceLock::new(),
            stats_writer: std::sync::OnceLock::new(),
            #[cfg(windows)]
            match_archive: std::sync::OnceLock::new(),
            config_write: Mutex::new(()),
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
    #[cfg(test)]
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

    /// 若开启了「启动时静默同步词典补丁」，在后台线程拉取远端补丁，不阻塞启动、不弹窗。
    pub(crate) fn spawn_startup_lexicon_sync(&self) {
        if !self.load_config().ocr_perf.auto_sync_lexicon {
            return;
        }
        let data_dir = self.data_dir.clone();
        let state = Arc::clone(&self.state);
        let _ = thread::Builder::new()
            .name("lexicon-startup-sync".into())
            .spawn(move || {
                let urls = lexicon_sync_urls();
                match sync_lexicon_overrides_from_urls(&data_dir, &urls) {
                    Ok((count, _url, changed)) => {
                        let note = if changed {
                            format!("[词典] 启动静默同步成功：已加载 {count} 条规则")
                        } else {
                            format!("[词典] 启动静默同步：已是最新（{count} 条规则）")
                        };
                        lock(&state).push_log("info", note);
                    }
                    Err(e) => {
                        lock(&state).push_log("warn", format!("[词典] 启动静默同步跳过：{e}"));
                    }
                }
            });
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

    pub(crate) fn navigation_history(&self) -> Vec<NavigationEvent> {
        lock(&self.state).navigation.iter().cloned().collect()
    }

    /// LAN 服务用的控制句柄（`LanControl` 只带 Arc，不带 `&BotHost`；
    /// LAN 线程据此调同一套自由函数，与 GUI 命令同口径）。
    pub(crate) fn lan_control(&self) -> LanControl {
        LanControl {
            state: Arc::clone(&self.state),
            notify: Arc::clone(&self.notify),
            frame_ring: Arc::clone(&self.frame_ring),
        }
    }

    /// 启动 LAN 监控服务（`bot_start` 时若 `monitor.enabled` 自动调；
    /// 已在跑时返回当前地址，不重复启动）。
    pub fn ensure_lan_server(&self) -> Result<String, String> {
        let _write = lock(&self.config_write);
        let mut lan = lock(&self.lan);
        if let Some(server) = lan.as_ref() {
            return Ok(server.url().to_string());
        }
        let monitor = self.load_config().monitor;
        if !monitor.enabled {
            return Err("LAN 监控未启用（Monitor.Enabled）".to_string());
        }
        let port = Self::lan_port(&monitor);
        let server = LanServer::start(self.lan_control(), port, monitor.token)?;
        let url = server.url().to_string();
        *lan = Some(server);
        self.log("info", format!("LAN 监控已启动（端口 {port}）"));
        Ok(url)
    }

    fn lan_port(monitor: &v2_core::config::MonitorConfig) -> u16 {
        u16::try_from(monitor.port).ok().filter(|port| *port != 0)
            .unwrap_or(lan_server::DEFAULT_PORT)
    }

    /// Stop and credential/port changes share the configuration write lock.
    pub fn stop_lan_server(&self) -> Result<(), String> {
        let _write = lock(&self.config_write);
        let server = lock(&self.lan).take();
        if let Some(mut server) = server {
            server.stop();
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


    /// 每日统计：读 `data/daily-stats-v2.json`，文件缺失或损坏时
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
        let offset = local_utc_offset_secs();
        let store = match self.stats_writer.get() {
            Some(Some(writer)) => DailyStatsStore::from_writer(writer.clone()),
            _ => DailyStatsStore::new(&daily_stats_path(&self.data_dir)),
        }.with_utc_offset(offset);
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
    /// 写盘后，把可热更新的设置交给工作线程在拍与拍之间应用。
    pub fn save_config(&self, config: serde_json::Value) -> Result<SetConfigResult, String> {
        self.write_config(config, false)
    }

    fn write_config(&self, mut config: serde_json::Value, patch: bool) -> Result<SetConfigResult, String> {
        let _write = lock(&self.config_write);
        let path = config_path(&self.data_dir);
        let old = AppConfig::load_from(&path, false);
        if patch {
            let mut saved = serde_json::to_value(old.as_ref().map_err(|e| format!("读取现有配置失败：{e}"))?)
                .map_err(|e| format!("读取现有配置失败：{e}"))?;
            merge_config_fields(&mut saved, config);
            config = saved;
        }
        // 右栏宽由 `set_right_panel_width` 独占写入。设置页保存时前端拿到的
        // 是 getConfig 的旧值，若在这之间拖了右栏，整份回写会把刚拖好的宽度
        // 改回去。这里强制保留磁盘现值，与其余字段的编辑互不干扰。
        if let Ok(old) = &old {
            if let Some(obj) = config.as_object_mut() {
                let appearance = obj
                    .entry("Appearance")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(a) = appearance.as_object_mut() {
                    a.insert(
                        "RightPanelWidth".to_string(),
                        serde_json::json!(old.appearance.right_panel_width),
                    );
                }
            }
        }
        let text = serde_json::to_string(&config).map_err(|e| format!("配置序列化失败：{e}"))?;
        let cfg = AppConfig::from_json(&text).map_err(|e| format!("配置校验失败：{e}"))?;
        // N3：静音开关拨动即生效（原版 `MainWindow.Audio.cs` `ChkMuteGame_Toggled`）——
        // 拨动时前端已直接调 `set_config` 落盘；这里对比旧值，翻转才有动作。
        // 旧配置读不到时按默认配置比对（不因此报错）。
        let old = old.unwrap_or_default();
        #[cfg(windows)]
        if cfg.steam_rotation_enabled && !old.steam_rotation_enabled {
            let selected = crate::steam_rotation::account_order(&cfg.steam_rotation_accounts)?;
            crate::steam_rotation::validate_start_account_count(selected.len())?;
            let (eligible, _) = crate::steam_rotation::retain_remembered(
                selected,
                &crate::steam_rotation::remembered_ids()?,
            );
            crate::steam_rotation::validate_start_account_count(eligible.len())?;
        }
        if lock(&self.state).rotation_owner.is_some() && (
            cfg.steam_rotation_accounts != old.steam_rotation_accounts
            || cfg.task_queue_enabled != old.task_queue_enabled
            || cfg.steam_rotation_tasks != old.steam_rotation_tasks
            || cfg.steam_rotation_manual_order != old.steam_rotation_manual_order
            || cfg.weekly != old.weekly || cfg.my_league != old.my_league
            || cfg.ai_ladder != old.ai_ladder || cfg.stud_training != old.stud_training
            || cfg.dry_run != old.dry_run
        ) {
            return Err("队列运行中，请先停止再修改任务开关、参数或顺序".into());
        }
        if old.hotkey != cfg.hotkey {
            input_hotkey_config(&cfg.hotkey)?;
        }
        let old_mute = old.audio.mute_game;
        // Reserve a new port before publishing either the configuration or the
        // listener. config_write serializes LAN start/stop without holding the
        // LAN status lock across filesystem I/O.
        let desired_port = Self::lan_port(&cfg.monitor);
        let live_port = {
            let lan = lock(&self.lan);
            if let Some(live) = lan.as_ref() {
                if cfg.monitor.enabled && live.port() == desired_port
                    && !live.same_bind_scope(&cfg.monitor.token)
                {
                    // A wildcard and loopback socket cannot safely coexist on
                    // the same port. Don't drop the live socket to test a bind.
                    return Err("同端口切换本机/局域网模式，请先停止 LAN 监控；旧服务和配置未更改。".into());
                }
            }
            lan.as_ref().map(LanServer::port)
        };
        let replacement = if cfg.monitor.enabled
            && live_port.is_some_and(|port| port != desired_port)
        {
            Some(LanServer::prepare(
                self.lan_control(), desired_port, cfg.monitor.token.clone(),
            ).map_err(|e| format!("{e}；旧服务和配置未更改。"))?)
        } else {
            None
        };
        if path.exists() {
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            fs::copy(&path, &bak).map_err(|e| format!("备份旧配置失败：{e}"))?;
        }
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        let mut lan_message = None;
        let retired = {
            let mut lan = lock(&self.lan);
            if let Some(next) = replacement {
                if let Some(old) = lan.as_ref() {
                    old.request_stop();
                }
                next.activate();
                lan_message = Some(format!("LAN 监控已切换（端口 {desired_port}）"));
                lan.replace(next)
            } else if !cfg.monitor.enabled {
                if let Some(old) = lan.as_ref() {
                    old.request_stop();
                    lan_message = Some("LAN 监控已停止".into());
                }
                lan.take()
            } else {
                if let Some(live) = lan.as_mut() {
                    live.replace_token(cfg.monitor.token.clone());
                }
                None
            }
        };
        drop(retired);
        self.log("info", "配置已保存");
        if let Some(message) = lan_message {
            self.log("info", message);
        }
        if old_mute != cfg.audio.mute_game {
            if lock(&self.state).running {
                // 运行中拨动：立即静音/恢复（`apply_hot_config` 不同步 audio，
                // 这里直接调才有即时效果；Linux 无 Core Audio 时跳过，不刷 warn）。
                #[cfg(target_os = "windows")]
                {
                    let (ok, msg) = audio::set_game_muted(cfg.audio.mute_game);
                    {
                        let mut st = lock(&self.state);
                        if cfg.audio.mute_game {
                            if ok {
                                st.game_muted_by_bot = true;
                            }
                        } else {
                            st.game_muted_by_bot = false;
                        }
                    }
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
        let pending = queue_hot_config(&self.state, cfg);
        Ok(SetConfigResult {
            applied: Vec::new(),
            needs_restart: Vec::new(),
            pending,
            message: if pending {
                "配置已保存，等待挂机线程应用"
            } else {
                "配置已保存，下次启动挂机时生效"
            }.to_string(),
        })
    }

    /// 运行日志：环形缓冲倒序取 `limit` 条（最新在前）。
    #[must_use]
    pub fn logs(&self, limit: usize) -> Vec<LogEntry> {
        logs_inner(&self.state, limit)
    }

    pub(crate) fn performance_summary(&self) -> Option<String> {
        let performance = lock(&self.frame_ring).performance.clone()?;
        performance.render()
    }


}


/// 星期简称：`CalDate` 的 unix 天数 0 = 1970-01-01 周四。
fn weekday_label(date: CalDate) -> &'static str {
    let idx = (date.to_unix_days() + 4).rem_euclid(7);
    WEEKDAY_LABELS[idx as usize]
}

/// 把一次 `poll_side_channels` 的结果落到宿主状态（记日志 / 更新 `last_error`）。
fn apply_side_channel(st: &mut HostState, outcome: &SideChannelOutcome) {
    for event in &outcome.navigation {
        if st.navigation.back().is_some_and(|last| last.frame == event.frame) {
            st.navigation.pop_back();
        }
        st.navigation.push_back(event.clone());
        if st.navigation.len() > 64 {
            st.navigation.pop_front();
        }
    }
    // G15②：场景子流程攒下的日志行（满级换人巡逻逐人日志等）。
    for line in &outcome.logs {
        if line.starts_with("[进度告警]") || line.starts_with("[根因告警]") {
            st.push_log_full(
                "warn",
                LogFields {
                    module: Some("navigation"),
                    kind: Some("no_progress"),
                    ..LogFields::default()
                },
                line.clone(),
            );
        } else {
            st.push_log("info", line.clone());
        }
    }
    if outcome.stop_requested && st.stop_reason.is_none() {
        // 有具体停机原因时不再补一条笼统的「场景请求停止」（原因本身已入环）。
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
    st.paused = false;
    st.resume_account = None;
    st.pending_pause = None;
    st.pending_step = false;
    st.pending_hot_config = None;
    st.config_pending = false;
    st.pending_scenario = None;
    st.inference_backend_active = None;
    st.inference_threads_active = None;
    st.inference_fallback_cpu = false;
    st.pause_signal.store(false, Ordering::Release);
    // 热键随会话结束注销（引擎自停/panic 路径不走 `stop_inner`，旧实例
    // 留在这里会占着 `hook_shared`，挡下一次 `register_hotkey`）。
    #[cfg(target_os = "windows")]
    let hotkey = {
        st.hotkey_available = false;
        st.hotkey_active = None;
        st.resume_hotkey_active = None;
        st.hotkey.take()
    };
    let restore_audio = std::mem::take(&mut st.game_muted_by_bot);
    let terminal = st.session_start.is_some() && !st.session_terminal_written;
    if terminal {
        st.session_terminal_written = true;
        let (level, msg) = session_terminal_line(&st, reason);
        st.push_log(level, msg);
    }
    drop(st);
    #[cfg(target_os = "windows")]
    drop(hotkey);
    if restore_audio {
        let (ok, msg) = audio::set_game_muted(false);
        lock(state).push_log(if ok { "info" } else { "warn" }, msg);
    }
    if terminal {
        file_log::sync();
        file_log::cleanup_expired();
    }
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

/// 游戏窗口对应的进程 id（`find_game_window` + `GetWindowThreadProcessId`；
/// 窗口找不到/最小化时返回 `None`，调用方按“未知”处理，不阻断）。
#[cfg(target_os = "windows")]
fn game_pid_from_window() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let hwnd = crate::tools::find_game_window()?;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// ToolHelp 模块路径（UTF-16，NUL 结尾）→ `PathBuf`；空串返回 `None`。
#[cfg(target_os = "windows")]
fn wide_to_path(buf: &[u16]) -> Option<PathBuf> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..end]);
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// 游戏进程的代理 DLL 加载状态（P1-5，C# `IsProxyModuleLoaded` +
/// `ProxyDeployedAfterGameStart` 的 Rust 版）。
/// 返回 `(loaded, deployed_after_start)`：
/// - `loaded`：游戏目录的 `xinput1_3.dll` / `xinput1_4.dll` 是否已在进程
///   模块里（`None` = 快照/枚举失败，无法确定——调用方按旧口径处理，
///   不掩盖真故障）；比对完整路径（系统目录的同名 DLL 不算）；
/// - `deployed_after_start`：代理 DLL 写盘时间是否晚于游戏进程启动
///   （1s 余量，C# 同款；任一信息取不到时为 false）。
/// 游戏目录取进程主模块（exe）所在目录（C# `MainModule` 同款口径）。
#[cfg(target_os = "windows")]
pub(crate) fn probe_proxy_module(pid: u32) -> (Option<bool>, bool) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W,
        TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    };
    let snap = match unsafe {
        CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
    } {
        Ok(s) => s,
        Err(_) => return (None, false),
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Module32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            if let Some(p) = wide_to_path(&entry.szExePath) {
                paths.push(p);
            }
            if unsafe { Module32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    // 首条即主模块（exe 本身），其目录就是游戏目录。
    let Some(exe) = paths.first() else {
        return (None, false);
    };
    let Some(dir) = exe.parent() else {
        return (None, false);
    };
    let expected: Vec<String> = ["xinput1_3.dll", "xinput1_4.dll"]
        .iter()
        .map(|n| dir.join(n).to_string_lossy().to_lowercase())
        .collect();
    let loaded = paths
        .iter()
        .any(|p| expected.contains(&p.to_string_lossy().to_lowercase()));
    let deployed_after_start = proxy_deployed_after_game_start(pid, dir);
    (Some(loaded), deployed_after_start)
}

/// 代理 DLL 的写入时间是否晚于游戏进程启动时间（C# `ProxyDeployedAfterGameStart`）。
/// 任一信息取不到时返回 false（不做快速失败判定）。
#[cfg(target_os = "windows")]
fn proxy_deployed_after_game_start(pid: u32, game_dir: &Path) -> bool {
    let Some(started) = process_start_time(pid) else {
        return false;
    };
    let mut written: Option<SystemTime> = None;
    for name in ["xinput1_3.dll", "xinput1_4.dll"] {
        if let Ok(m) = std::fs::metadata(game_dir.join(name)) {
            if let Ok(t) = m.modified() {
                if written.map_or(true, |w| t > w) {
                    written = Some(t);
                }
            }
        }
    }
    // 留 1 秒余量：文件时间与进程启动时间在同一秒内时无法比较先后（C# 同款）。
    match written {
        Some(w) => w > started + Duration::from_secs(1),
        None => false,
    }
}

/// 进程启动时间（`OpenProcess` + `GetProcessTimes`；失败返回 `None`）。
#[cfg(target_os = "windows")]
fn process_start_time(pid: u32) -> Option<SystemTime> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok =
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }
            .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok {
        return None;
    }
    let ticks = ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
    // FILETIME：1601-01-01 起的 100ns 数；Unix 纪元偏移 116444736000000000。
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let micros = ticks.saturating_sub(EPOCH_DIFF_100NS) / 10;
    Some(SystemTime::UNIX_EPOCH + Duration::from_micros(micros))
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
                        // P1-5：游戏已在跑且代理投放晚于游戏启动时，运行中的
                        // 游戏进程永远不会加载新投放的 DLL——启动门禁直接拦下
                        // 并明说重开游戏，不让 worker 白等 30s 再进重建循环
                        //（C# ConnectPad 同款检查；游戏没跑/探查失败时不拦，
                        // 由 worker 的 proxy_seen 看门狗兜底）。
                        if let Some(pid) = game_pid_from_window() {
                            let (loaded, deployed_after_start) = probe_proxy_module(pid);
                            if loaded == Some(false) && deployed_after_start {
                                return Err(format!(
                                    "游戏启动早于手柄代理投放。请完全退出 eFootball，重新启动并进入主菜单后再开始挂机。{STEAM_INPUT_HELP}"
                                ));
                            }
                        }
                        // 代理已投放：顺手校一次 ini 里的目标进程名。旧版 v2 写成
                        // `eFootball`（缺 .exe），代理按 exe 全名精确比对 → 永远
                        // 判"非目标"、从不接管，游戏里按键没反应。
                        Ok(crate::tools::ensure_proxy_ini(&bin))
                    } else {
                        Err(format!(
                            "游戏目录缺少手柄代理（{}）。请先退出游戏，在「设置 → 手柄与输入」投放代理，再启动游戏。{STEAM_INPUT_HELP}",
                            crate::tools::PROXY_DLLS[0]
                        ))
                    }
                }
            }
        }
    }
}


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
/// Start, stop and scenario switching still run on the blocking pool;
/// pause/resume/step only enqueue a request for the worker.
/// G29：启动成功且 `monitor.enabled` 时自动起 LAN 监控服务（失败只记日志，不挡启动）。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_start(app: AppHandle, scenario_id: String, resume_checkpoint: Option<bool>) -> Result<BotStatus, String> {
    run_blocking(app, move |host| {
        let status = if resume_checkpoint == Some(true) {
            host.start_impl(&scenario_id, None, None, true)?
        } else {
            rotation::start_from_button(host, &scenario_id)?
        };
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
    .await?
}

/// 停止挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_stop(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::stop).await
}

/// 暂停挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_pause(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::pause).await
}

/// 从暂停恢复。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_resume(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::resume).await
}

/// 暂停中单步执行一拍。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_step_once(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::step_once).await
}

/// 切换当前场景；id 不在注册表或尚未启动返回 `Err`。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_switch_scenario(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.switch_scenario(&scenario_id)).await?
}

/// `spawn_blocking` 的 Join 结果 → `Result<T, String>`（P1-7：阻塞任务 panic
/// 也要变成 `Err`，让前端 `invoke()` 收到 reject，而不是 async 命令的
/// future 直接 panic 导致调用永久挂起）。
async fn join_blocking<T>(handle: tauri::async_runtime::JoinHandle<T>) -> Result<T, String> {
    handle
        .await
        .map_err(|e| format!("阻塞任务失败：{e}"))
}

/// 在阻塞线程池里跑一段要等锁/等线程的宿主操作，避免挡住 webview 的消息循环。
/// P1-7：返回 `Result`——阻塞任务 panic 时返回 `Err`（前端收到 reject），
/// 不再 `.expect` 让 future 直接 panic 导致 `invoke()` 永久挂起。
pub(crate) async fn run_blocking<T, F>(app: AppHandle, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&BotHost) -> T + Send + 'static,
{
    join_blocking(tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        f(host.inner())
    }))
    .await
}

/// 当前挂机状态。
#[tauri::command(rename_all = "snake_case")]
pub fn bot_status(host: State<'_, BotHost>) -> BotStatus {
    host.status()
}

/// 每日统计（B1：`days` 区间天数省略时默认 7，`mode` 模式 id 省略时
/// 默认全模式；文件缺失或损坏返回全零区间，不报错）。
/// async：每次调用都读盘 + 解析 `daily-stats-v2.json`，放阻塞线程池，
/// 不占 UI 线程（前端首页每 5s 轮询一次）。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_daily_stats(
    app: AppHandle,
    days: Option<u32>,
    mode: Option<String>,
) -> Result<DailyStatsDto, String> {
    let days = days.unwrap_or(7) as usize;
    let mode = mode.unwrap_or_default();
    run_blocking(app, move |host| host.daily_stats(days, &mode)).await
}

/// 配置原样 JSON（`AppConfig` PascalCase）。
/// async：每次调用都读盘 + 解析 `config.json`，放阻塞线程池。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_config(app: AppHandle) -> Result<serde_json::Value, String> {
    run_blocking(app, BotHost::config_json).await
}

/// 只改右栏宽度：与整份 `set_config` 分开，避免拖动宽度时把别处正在
/// 编辑的配置一起写回去。前端拖完调用，写盘前仍从磁盘读最新配置。
#[tauri::command(rename_all = "snake_case")]
pub async fn set_right_panel_width(
    app: AppHandle,
    width: f64,
) -> Result<crate::tools::OkMessage, String> {
    let width = width.clamp(280.0, 520.0);
    run_blocking(app, move |host| {
        let _write = lock(&host.config_write);
        let path = config_path(&host.data_dir);
        let mut cfg = AppConfig::load_from(&path, false)
            .map_err(|e| format!("读配置失败：{e}"))?;
        cfg.appearance.right_panel_width = width;
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        host.log("info", format!("右栏宽度已保存：{width:.0}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: format!("右栏宽度已保存：{width:.0}"),
        })
    })
    .await?
}

/// 写回配置（先校验、备份旧文件为 `config.json.bak` 再写盘）。
fn merge_config_fields(target: &mut serde_json::Value, patch: serde_json::Value) {
    match (target, patch) {
        (serde_json::Value::Object(target), serde_json::Value::Object(fields)) => {
            for (key, value) in fields {
                merge_config_fields(target.entry(key).or_insert(serde_json::Value::Null), value);
            }
        }
        (target, value) => *target = value,
    }
}

/// Configuration file IO runs on the blocking pool. Hot application never
/// waits for a worker that is processing native capture or inference.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_config(
    app: AppHandle,
    config: serde_json::Value,
    patch: Option<bool>,
) -> Result<SetConfigResult, String> {
    // Glass：World/Backdrop 变了要切窗口材质（Glass→Acrylic，Fluent→Mica），
    // 否则卡片换了世界、窗口底纹还停在旧材质。先读旧外观，保存成功后再比对。
    #[cfg(target_os = "windows")]
    let old_appearance = app.state::<BotHost>().load_config().appearance;
    let result = run_blocking(app.clone(), move |host| {
        if patch.unwrap_or(false) {
            host.write_config(config, true)
        } else {
            host.save_config(config)
        }
    }).await?;
    #[cfg(target_os = "windows")]
    if result.is_ok() {
        let new_appearance = app.state::<BotHost>().load_config().appearance;
        if old_appearance.world != new_appearance.world
            || old_appearance.backdrop != new_appearance.backdrop
        {
            if let Some(window) = app.get_webview_window("main") {
                crate::apply_appearance_vibrancy(
                    &window,
                    &new_appearance.world,
                    &new_appearance.backdrop,
                );
            }
        }
    }
    result
}

/// G30：预览帧（帧环里的最新 1 帧 PNG，base64；无帧返回 Err）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_frame(app: AppHandle) -> Result<PreviewFrameDto, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_frame_read.run(move || app.state::<BotHost>().preview_frame()).await?
}

/// 条件取帧：帧时间戳与前端带来的一致时返回 `None`，不编码、不传大对象。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_frame_if_new(
    app: AppHandle,
    last_at: Option<String>,
) -> Result<Option<PreviewFrameDto>, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_frame_read.run(move || {
        app.state::<BotHost>().preview_frame_if_new(last_at.as_deref())
    }).await
}

/// 独立预览：开启（不依赖挂机会话；会话在跑时复用会话帧环，只回提示）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_start(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::preview_start).await?
}

/// 独立预览：停止。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_stop(app: AppHandle) -> Result<(), String> {
    run_blocking(app, BotHost::preview_stop).await?
}

/// 独立预览：状态（在跑/最近错误/有无帧/黑帧/陈旧；面板分态显示的依据）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_status(app: AppHandle) -> Result<PreviewStatusDto, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_status_read.run(move || app.state::<BotHost>().preview_status()).await
}

/// G36：满级换人一次性测试（启动 `intlswaptest` 模块；未注册返回 Err）。
/// async：`start` 要等引擎锁（与 `bot_start` 同理），不能跑在 UI 线程上。
#[tauri::command(rename_all = "snake_case")]
pub async fn test_swap(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.start("intlswaptest")).await?
}

/// G29：启动 LAN 监控服务（已在跑时返回当前地址）。
#[tauri::command(rename_all = "snake_case")]
pub async fn lan_start(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::ensure_lan_server).await?
}

/// G29：停止 LAN 监控服务。
#[tauri::command(rename_all = "snake_case")]
pub async fn lan_stop(app: AppHandle) -> Result<(), String> {
    run_blocking(app, BotHost::stop_lan_server).await?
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

pub(crate) fn ensure_lexicon_override_template(data_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
    let path = data_dir.join("lexicon-overrides.json");
    if !path.exists() {
        let template = "{\n  \"phrase_aliases\": {},\n  \"extra_lexicon\": [],\n  \"never_rewrite\": []\n}\n";
        std::fs::write(&path, template).map_err(|e| format!("创建词典模板失败：{e}"))?;
    }
    Ok(path)
}

/// 打开外部词典覆盖文件（不存在时自动生成空模板）。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_open(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    let path = ensure_lexicon_override_template(&host.data_dir)?;
    let display = path.display().to_string();
    crate::tools::open_path(display.clone(), false)?;
    Ok(crate::tools::OkMessage {
        ok: true,
        message: format!("已打开词典覆盖文件：{display}"),
    })
}

const LEXICON_SYNC_URLS: &[&str] = &[
    "https://raw.githubusercontent.com/idhuanxiang/efootball-bot/main/v2/lexicon-overrides.json",
    "https://cdn.jsdelivr.net/gh/idhuanxiang/efootball-bot@main/v2/lexicon-overrides.json",
];
const LEXICON_SYNC_MAX_BYTES: u64 = 256 * 1024;

pub(crate) fn lexicon_sync_urls() -> Vec<String> {
    if let Some(custom) = std::env::var("EFOOTBALL_LEXICON_SYNC_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return vec![custom];
    }
    LEXICON_SYNC_URLS.iter().map(|s| (*s).to_string()).collect()
}

pub(crate) fn sync_lexicon_overrides_from_urls(
    data_dir: &Path,
    urls: &[String],
) -> Result<(usize, String, bool), String> {
    let mut errs = Vec::new();
    for url in urls {
        match crate::http_client::http_get_capped(url, 8, LEXICON_SYNC_MAX_BYTES) {
            Ok(body) => match save_and_reload_lexicon_overrides_checked(data_dir, &body) {
                Ok((count, changed)) => return Ok((count, url.clone(), changed)),
                Err(e) => errs.push(format!("{url}: {e}")),
            },
            Err(e) => errs.push(format!("{url}: {e}")),
        }
    }
    Err(format!(
        "拉取在线词典补丁失败（已尝试 {} 个源）：{}",
        urls.len(),
        errs.join("；")
    ))
}

pub(crate) fn save_and_reload_lexicon_overrides_checked(
    data_dir: &Path,
    raw: &str,
) -> Result<(usize, bool), String> {
    let _ = v2_bot::ocr_norm::validate_lexicon_overrides_json(raw)?;
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
    let dest = data_dir.join("lexicon-overrides.json");
    if let Ok(existing) = std::fs::read_to_string(&dest) {
        if existing.trim() == raw.trim() {
            let count = v2_bot::ocr_norm::load_lexicon_overrides(data_dir)?;
            return Ok((count, false));
        }
    }
    let tmp = data_dir.join("lexicon-overrides.json.tmp");
    std::fs::write(&tmp, raw).map_err(|e| format!("写入临时词典文件失败：{e}"))?;
    if let Err(rename_err) = std::fs::rename(&tmp, &dest) {
        if let Err(copy_err) = std::fs::copy(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "替换词典覆盖文件失败（rename: {rename_err}; copy: {copy_err}）"
            ));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let count = v2_bot::ocr_norm::load_lexicon_overrides(data_dir)?;
    Ok((count, true))
}

#[cfg(test)]
pub(crate) fn save_and_reload_lexicon_overrides(data_dir: &Path, raw: &str) -> Result<usize, String> {
    save_and_reload_lexicon_overrides_checked(data_dir, raw).map(|(count, _)| count)
}

/// 立即重载外部词典覆盖规则（无需重启）。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_reload(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    let count = v2_bot::ocr_norm::load_lexicon_overrides(&host.data_dir)?;
    let msg = if count == 0 {
        "词典覆盖规则已重载（当前 0 条，仅使用内置词典）".to_string()
    } else {
        format!("已重载外部词典覆盖规则：{count} 条")
    };
    host.log("info", format!("[词典] {msg}"));
    Ok(crate::tools::OkMessage {
        ok: true,
        message: msg,
    })
}

/// 从远端仓库拉取最新词典覆盖补丁，校验通过后原子替换本地文件并立即热重载。
#[tauri::command(rename_all = "snake_case")]
pub async fn lexicon_overrides_sync(app: AppHandle) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| {
        let urls = lexicon_sync_urls();
        let (count, _used_url, changed) = sync_lexicon_overrides_from_urls(&host.data_dir, &urls)?;
        let (_c, version, _updated_at) = v2_bot::ocr_norm::lexicon_override_meta();
        let ver_tag = if version > 0 { format!("v{version}，") } else { String::new() };
        let msg = if !changed {
            format!("已是最新词典补丁（{ver_tag}当前 {count} 条）")
        } else if count == 0 {
            "在线词典补丁已同步（当前 0 条，仅使用内置词典）".to_string()
        } else {
            format!("已同步并重载在线词典补丁：{count} 条")
        };
        host.log("info", format!("[词典] {msg}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: msg,
        })
    })
    .await?
}

/// 清空外部词典覆盖文件并恢复仅使用内置词典。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_reset(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    v2_bot::ocr_norm::reset_lexicon_overrides(&host.data_dir)?;
    let msg = "已恢复默认内置词典（外部覆盖已清空）".to_string();
    host.log("info", format!("[词典] {msg}"));
    Ok(crate::tools::OkMessage {
        ok: true,
        message: msg,
    })
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LexiconOverrideStatus {
    pub count: usize,
    pub version: u32,
    pub updated_at: Option<String>,
    pub preview: Vec<String>,
}

/// 返回当前生效的外部词典覆盖规则条数、版本元数据与预览列表。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_status() -> LexiconOverrideStatus {
    let (count, version, updated_at) = v2_bot::ocr_norm::lexicon_override_meta();
    LexiconOverrideStatus {
        count,
        version,
        updated_at,
        preview: v2_bot::ocr_norm::lexicon_override_preview(20),
    }
}

pub(crate) fn sanitize_config_json(raw: &str) -> Result<String, String> {
    let mut val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析配置 JSON 失败：{e}"))?;
    if let Some(notify) = val.get_mut("Notify").and_then(|v| v.as_object_mut()) {
        if notify.contains_key("WebhookUrl") {
            notify.insert("WebhookUrl".into(), serde_json::Value::String(String::new()));
        }
    }
    if let Some(monitor) = val.get_mut("Monitor").and_then(|v| v.as_object_mut()) {
        if monitor.contains_key("Token") {
            monitor.insert("Token".into(), serde_json::Value::String(String::new()));
        }
    }
    serde_json::to_string_pretty(&val).map_err(|e| format!("序列化脱敏配置失败：{e}"))
}

pub(crate) fn import_config_json(data_dir: &Path, raw: &str) -> Result<String, String> {
    let mut next = AppConfig::from_json(raw).map_err(|e| format!("配置文件格式无效：{e}"))?;
    let path = config_path(data_dir);
    if path.exists() {
        if let Ok(prev) = AppConfig::load_from(&path, false) {
            if next.notify.webhook_url.trim().is_empty() && !prev.notify.webhook_url.trim().is_empty() {
                next.notify.webhook_url = prev.notify.webhook_url;
            }
            if next.monitor.token.trim().is_empty() && !prev.monitor.token.trim().is_empty() {
                next.monitor.token = prev.monitor.token;
            }
        }
        let bak = path.with_extension("json.bak");
        let _ = std::fs::copy(&path, &bak);
    }
    next.save_to(&path).map_err(|e| format!("保存导入配置失败：{e}"))?;
    Ok("配置已导入并自动保留本机密钥（如有），部分设置将在下次启动挂机时生效".to_string())
}

/// 导出脱敏后的配置 JSON（清除 WebhookUrl 与 LAN 监控 Token）。
#[tauri::command(rename_all = "snake_case")]
pub async fn config_export_sanitized(app: AppHandle) -> Result<String, String> {
    run_blocking(app, move |host| {
        let val = host.config_json();
        let raw = serde_json::to_string_pretty(&val).map_err(|e| format!("序列化配置失败：{e}"))?;
        sanitize_config_json(&raw)
    })
    .await?
}

/// 导入配置 JSON（先校验 schema，自动备份旧配置并保留本机私密字段）。
#[tauri::command(rename_all = "snake_case")]
pub async fn config_import(app: AppHandle, raw_json: String) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| {
        let _write = lock(&host.config_write);
        let msg = import_config_json(&host.data_dir, &raw_json)?;
        host.log("info", format!("[配置] {msg}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: msg,
        })
    })
    .await?
}


#[cfg(test)]
mod tests;
