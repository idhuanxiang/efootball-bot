//! 新增后端命令（UI 迁移必需，C 组）。
//!
//! 约定与既有 26 个命令一致：DTO 字段 snake_case；错误路径全——
//! 做不到的返回 `Err`（带可读中文原因），不编造假数据；平台限制
//! （Windows-only）在 Linux 上返回 `Err` 或 `false + note` 说明。
//!
//! 命令清单（注册见 `main.rs`；未实现的在文件末尾的 `NOT_IMPLEMENTED`
//! 注释与最终报告里写明）：
//! - `get_readiness` / `launch_game` / `open_game_settings` /
//!   `open_game_dir` / `detect_game_path` / `open_path` / `open_url` /
//!   `rescue_game_window` / `check_update` / `get_changelog` /
//!   `pad_backend_status` / `proxy_install` / `proxy_remove` / `pick_dir` /
//!   `notify_test` / `manual_stop_report` / `generate_diag_report` /
//!   `list_log_files` / `read_log_file` / `delete_log_file` /
//!   `fix_fullscreen` / `manual_sample_start` / `manual_sample_stop`。
//!
//! 未实现（本文件不提供，见报告）：`get_recent_events`（前端用
//! `get_logs` + 过滤实现）。
//!
//! G28/G29 已在本波落地：`fastgithub_*`（`fastgithub.rs`）、LAN 监控服务
//!（`lan_server.rs`，`lan_start/lan_stop/lan_status` 在 `bot_host.rs`）；
//! G25 手动采样已接线（`manual_sample_start/stop` 调宿主方法）；
//! 手动停止反馈包可附预览帧；普通诊断报告不默认收集截图。

#[cfg(target_os = "windows")]
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use v2_core::AppConfig;

mod diagnostics;
mod stall_summary;
mod feedback;
pub(crate) use feedback::{process_counts, process_memory_mb};
#[cfg(test)]
pub(crate) use feedback::window_recovery_history;
mod readiness_probe;
pub mod updates;

use updates::{update_base, update_repo};

use crate::bot_host::BotHost;
use crate::notifier;

// ---------------------------------------------------------------------------
// DTO
// ---------------------------------------------------------------------------

/// 通用 `{ok, message}` 返回（启动/打开类命令共用）。
#[derive(Debug, Clone, Serialize)]
pub struct OkMessage {
    pub ok: bool,
    pub message: String,
}

/// 就绪检查（`get_readiness`）。
#[derive(Debug, Clone, Serialize)]
pub struct Readiness {
    pub pad_ok: bool,
    pub pad_label: &'static str,
    pub pad_detail: Option<String>,
    pub capture_ok: bool,
    pub ocr_ok: bool,
    /// 运行中的游戏窗口是否已定位（Windows 上是 `find_game_window()` 的
    /// 结果；Linux 上恒为 false）。不是“磁盘上有没有 eFootball.exe”——
    /// 前端按“游戏窗口”显示这一位。
    pub game_found: bool,
    pub schedule_summary: String,
    /// 平台限制 / 检测失败原因（空 = 全部可检测且无额外说明）。
    pub note: String,
}

/// 游戏路径定位（`detect_game_path`）。
#[derive(Debug, Clone, Serialize)]
pub struct GamePath {
    pub found: bool,
    pub path: Option<String>,
    pub message: String,
}


/// 更新日志（`get_changelog`）。
#[derive(Debug, Clone, Serialize)]
pub struct Changelog {
    pub versions: Vec<String>,
    pub body: String,
}

/// 手柄后端状态（`pad_backend_status`）。
#[derive(Debug, Clone, Serialize)]
pub struct PadBackendStatus {
    pub backend: String,
    pub viiper_state: Option<&'static str>,
    pub proxy_installed: bool,
    pub proxy_path: Option<String>,
    pub message: String,
    /// 下拉展示名（与 C# `PadBackendInfo.DisplayName` 同款）。
    pub backend_display: String,
    /// 程序目录代理 DLL 状态文案（G1 第 2 行）。
    pub program_proxy: String,
    /// 游戏进程是否正在运行（`v2_net::socket_map::game_pids`，G1 第 3 行）。
    pub game_running: bool,
    /// 定位到的游戏 Binaries\Win64 目录（未定位到为 `None`，G1 第 4 行）。
    pub game_dir: Option<String>,
    /// 游戏目录中已投放的代理 DLL 是否旧于随包自带版本（或缺少 `xinput1_4.dll`）。
    pub proxy_outdated: bool,
    /// 旧版代理或缺失原因说明。
    pub proxy_outdated_reason: Option<String>,
    /// 游戏进程当前是否已实际加载代理 DLL（仅游戏运行时探测）。
    pub proxy_loaded: Option<bool>,
    /// Known deployment/config changes newer than the currently running game.
    pub proxy_restart_required: bool,
    /// 游戏当前窗口模式与尺寸（如「窗口模式 1280×720」「无边框 / 全屏 2560×1440」）。
    pub game_window_mode: Option<String>,
}

/// 选目录（`pick_dir`）。
#[derive(Debug, Clone, Serialize)]
pub struct PickDir {
    pub path: String,
}

/// 手动停止反馈包（`manual_stop_report`）。
#[derive(Debug, Clone, Serialize)]
pub struct ManualStopReport {
    pub summary: String,
    /// Legacy field: the screenshot exists only inside the feedback archive.
    pub shot_path: String,
    pub has_screenshot: bool,
    pub zip_path: String,
    pub message: String,
}

/// 诊断包（`generate_diag_report`）。
#[derive(Debug, Clone, Serialize)]
pub struct DiagReport {
    pub summary: String,
    pub zip_path: String,
    pub file_count: usize,
    pub screenshot_count: usize,
    pub screenshot_requested: bool,
}

/// 日志文件条目（`list_log_files`）。
#[derive(Debug, Clone, Serialize)]
pub struct LogFileEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
    /// RFC 3339（取不到创建时间时退到修改时间）。
    pub created_at: String,
}

/// 日志内容（`read_log_file`）。
#[derive(Debug, Clone, Serialize)]
pub struct LogLines {
    pub lines: Vec<String>,
}

// ---------------------------------------------------------------------------
// 常量
// ---------------------------------------------------------------------------

/// eFootball 国际服 Steam 应用 ID（与 C# `GameSettingsLocator` 一致）。
#[cfg(target_os = "windows")]
pub(crate) const STEAM_APP_ID: &str = "1665460";
/// 游戏本体 exe 名。
#[cfg(target_os = "windows")]
pub(crate) const GAME_EXE: &str = "eFootball.exe";
/// 设置工具 exe 名。
#[cfg(target_os = "windows")]
const SETTINGS_EXE: &str = "Settings.exe";
/// 代理 DLL（与 C# `PadProxyAssets` 一致）。
pub(crate) const PROXY_DLLS: [&str; 2] = ["xinput1_3.dll", "xinput1_4.dll"];
/// 代理配置文件名（与 C# `PadProxyAssets.IniName` 一致）。
#[cfg(target_os = "windows")]
const PROXY_INI: &str = "xinput_proxy.ini";
/// 代理共享内存名（与 C# `AppIdentity.PadSharedMemory` / v2 `PadSharedV1` 一致）。
#[cfg(target_os = "windows")]
const PAD_SHARED_NAME: &str = r"Local\EfootballBot-Intl.Pad.v1";
/// 代理的目标进程名（**必须带扩展名**：代理侧用 GetModuleFileNameW 的
/// 文件名做 _wcsicmp 精确比对，`eFootball` 与 `eFootball.exe` 不相等）。
#[cfg(target_os = "windows")]
pub(crate) const PROXY_TARGET_PROCESS: &str = "eFootball.exe";
/// 当前（正在写入的）运行日志文件名——v2 文件日志写盘器尚未接线，
/// 该名预留给它；`delete_log_file` 拒绝删除此文件。
const CURRENT_LOG_NAME: &str = "efootball-bot.log";
/// `check_update` 的 HTTP 超时（秒；进程内 ureq 的全局超时，口径与原来
/// `curl --max-time` 一致）。
const HTTP_TIMEOUT_SECS: u64 = 15;

/// 当前构建的发布版本（与界面、日志及在线更新一致）。
pub(crate) fn current_version() -> String {
    crate::app_version::current().to_owned()
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------


mod changelog;
mod game_paths;
mod logs_and_reports;
mod model_pack;
mod proxy;
mod readiness;
mod window_ops;

use changelog::compare_versions;
#[cfg(test)]
use changelog::parse_changelog;
pub(crate) use game_paths::{locate_game_bin_dir, try_launch_game};
use game_paths::{
    exe_dir, game_not_found_note, locate_game_exe, locate_game_exe_with_cfg,
    open_game_dir_inner, open_game_settings_inner, open_with_system,
};
#[cfg(not(target_os = "windows"))]
use game_paths::models_dir;
#[cfg(any(test, target_os = "windows"))]
use game_paths::normalize_explorer_path;
#[cfg(target_os = "windows")]
use game_paths::find_game_exe_near;
#[cfg(test)]
use game_paths::{decode_reg_sz, parse_vdf_path_line};

pub(crate) use logs_and_reports::generate_diag_report_inner;
use logs_and_reports::{
    generate_local_report, manual_stop_report_inner, read_tail_lines, resolve_log_path,
    write_navigation_report, write_text,
};
#[cfg(test)]
use logs_and_reports::zip_files;

use model_pack::{ensure_model_pack_inner, sha256_file};
#[cfg(any(test, target_os = "windows"))]
use model_pack::verify_sha256;

#[cfg(target_os = "windows")]
pub(crate) use proxy::ensure_proxy_ini;
#[cfg(target_os = "windows")]
use proxy::proxy_source;
use proxy::{
    pad_backend_status_inner, proxy_install_inner, proxy_remove_inner,
};
#[cfg(test)]
use proxy::{
    bytes_contain_proxy_marker, check_proxy_outdated, is_legacy_own_proxy_dll, proxy_owned,
    ProxyFileTransaction,
};

use readiness::readiness_cached;

#[cfg(target_os = "windows")]
pub(crate) use window_ops::{find_game_window, game_window_minimized, GAME_PROCESS_NAMES};
pub(crate) use window_ops::rescue_game_window_inner;
use window_ops::{fix_fullscreen_inner, inspect_game_window_mode};
#[cfg(test)]
use window_ops::is_non_game_window;

/// 环境查询仍走阻塞线程池，不在 UI 或捕获线程创建探测会话。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_readiness(app: AppHandle, force: Option<bool>) -> Readiness {
    let force = force.unwrap_or(false);
    let requested = Instant::now();
    let app2 = app.clone();
    // P1-7：`run_blocking` 改回 `Result`（阻塞任务 panic 变 Err，不再挂起 invoke）。
    // 本命令对外仍返回 `Readiness`（前端按结构体解析），Err 时给全 false +
    // note 写明原因，不编造“就绪”。
    crate::bot_host::run_blocking(app, move |host| {
        readiness_cached(host, Some(&app2), requested, force)
    })
    .await
    .unwrap_or_else(|e| Readiness {
        pad_ok: false,
        pad_label: "手柄",
        pad_detail: Some(format!("就绪检测失败：{e}")),
        capture_ok: false,
        ocr_ok: false,
        game_found: false,
        schedule_summary: String::new(),
        note: format!("就绪检测失败：{e}"),
    })
}


/// 启动游戏（`launch_game`）：优先 Steam 正规链路
/// `steam://rungameid/1665460`（不依赖安装位置），Steam 不在时回退 exe 直启；
/// 两条路都走不通时返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub async fn launch_game(app: AppHandle) -> Result<OkMessage, String> {
    crate::bot_host::run_blocking(app, |host| {
        try_launch_game(&host.load_config()).map(|message| OkMessage { ok: true, message })
    }).await?
}

/// 打开游戏设置工具（`open_game_settings`）：配置里记的 Settings.exe
/// 优先，否则在游戏目录附近找；找不到返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub async fn open_game_settings(app: AppHandle) -> Result<OkMessage, String> {
    crate::bot_host::run_blocking(app, open_game_settings_inner).await?
}


/// 打开游戏目录（`open_game_dir`）：定位不到游戏时返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub async fn open_game_dir(app: AppHandle) -> Result<OkMessage, String> {
    crate::bot_host::run_blocking(app, open_game_dir_inner).await?
}


/// G36：赛前设置流程（C# `PreMatchTool.ExecuteAsync` 同款三动作）：
/// `launch_game`（拉起游戏）/ `open_settings`（打开设置工具）/ `open_game_dir`（打开游戏目录）。
#[tauri::command(rename_all = "snake_case")]
pub async fn prematch(app: AppHandle, action: String) -> Result<OkMessage, String> {
    match action.as_str() {
        "launch_game" => launch_game(app).await,
        "open_settings" => open_game_settings(app).await,
        "open_game_dir" => open_game_dir(app).await,
        other => Err(format!(
            "未知的赛前动作：{other}（应为 launch_game/open_settings/open_game_dir）"
        )),
    }
}
/// 定位游戏路径（`detect_game_path`）：注册表/Steam 库/默认路径扫描
///（Windows）；Linux 返回 `found=false`。
#[tauri::command(rename_all = "snake_case")]
pub async fn detect_game_path(app: AppHandle) -> Result<GamePath, String> {
    crate::bot_host::run_blocking(app, |host| match locate_game_exe(host) {
        Some(exe) => GamePath {
            found: true,
            path: Some(exe.to_string_lossy().into_owned()),
            message: "已定位到游戏本体".to_string(),
        },
        None => GamePath {
            found: false,
            path: None,
            message: if cfg!(target_os = "windows") {
                "未定位到游戏本体：Steam 库与默认路径里都没找到 eFootball.exe".to_string()
            } else {
                "当前平台不支持检测游戏路径（仅 Windows）".to_string()
            },
        },
    }).await
}


#[tauri::command(rename_all = "snake_case")]
pub fn open_path(path: String, reveal: bool) -> Result<OkMessage, String> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("路径不存在：{path}"));
    }
    #[cfg(target_os = "windows")]
    {
        let normalized = normalize_explorer_path(&path);
        if reveal && p.is_file() {
            Command::new("explorer")
                .args(["/select,", &normalized])
                .spawn()
                .map_err(|e| format!("打开失败：{e}"))?;
        } else {
            open_with_system(&normalized)?;
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if reveal && p.is_file() {
            let parent = p.parent().ok_or("路径没有父目录")?;
            open_with_system(&parent.to_string_lossy())?;
        } else {
            open_with_system(&path)?;
        }
    }
    Ok(OkMessage {
        ok: true,
        message: format!("已打开：{path}"),
    })
}

/// 通用打开链接（`open_url`）：只接受 http(s)，其他 scheme 一律拒绝。
#[tauri::command(rename_all = "snake_case")]
pub fn open_url(url: String) -> Result<OkMessage, String> {
    let lower = url.trim().to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("拒绝打开非 http(s) 链接：{url}"));
    }
    open_with_system(url.trim())?;
    Ok(OkMessage {
        ok: true,
        message: format!("已打开链接：{}", url.trim()),
    })
}


/// 找回被停靠移出屏幕的游戏窗口（`rescue_game_window`，Windows-only）：
/// 窗口矩形完全落在虚拟屏幕外时，把它移回 (100, 100)；已在屏幕内时不做
/// 任何事；找不到窗口返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn rescue_game_window(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    host.rescue_window_checked()
}


/// 把游戏窗口切无边框窗口化（`fix_fullscreen`，Windows-only）。
#[tauri::command(rename_all = "snake_case")]
pub fn fix_fullscreen() -> Result<OkMessage, String> {
    fix_fullscreen_inner()
}


/// 模型包自检/下载（G21-③，C# `ModelPack.EnsureAsync` 同款；第二阶段补齐）：
/// 必需文件（v2 视觉管线口径）：
/// - OCR：字典 `v6/ppocrv6_small_dict.txt` + det/rec 二选一：int8
///   （`v6/int8/PP-OCRv6_{det,rec}_small_int8.onnx`，安装包内含，优先）
///   或 fp32（`v6/PP-OCRv6_{det,rec}_small.onnx`，旧包/下载恢复）；
///   只要其中一对完整即合格，不会因“fp32 不在包里”误触发 30MB 下载。
/// - YOLO：`yolo/yolo26n.onnx` + `yolo/classes.txt`。
/// - ORT 动态库（仅 Windows）：`onnxruntime.dll`（exe 旁 / resources /
///   `ORT_DYLIB_PATH` 任一就位即合格）。
/// 缺失时下载恢复：OCR → R2 `{base}/models/ppocr-v6.zip` → GitHub 同版本
/// Release 资产；YOLO → R2 按模型及类别 SHA-256 定址 → GitHub 固定模型首发版本
/// → 原 R2 版本路径；ORT → PyPI wheel（14.9MB）→ NuGet nupkg（159MB）。
/// 全部下载先落临时文件、SHA-256 校验通过才写入目标位置，校验失败丢弃并报错。
/// 进度经 `model-pack-progress` 事件推送（`ModelPackProgress`，snake_case；
/// v2/ui 暂未接监听，事件契约先行，前端接上即可显示进度条）。
/// async + `spawn_blocking`：单文件下载最长 300s、多源回退，全程不能占
/// UI 线程（与 `check_update` 同理；原来是同步命令 + curl 子进程）。
#[tauri::command(rename_all = "snake_case")]
pub async fn ensure_model_pack(app: AppHandle) -> Result<OkMessage, String> {
    // 同 check_update：JoinError 转 Err 传回前端，不二次 panic（否则模型包
    // 下载任务 panic 时前端 invoke 永不结算）。
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        ensure_model_pack_inner(app.clone(), host.inner())
    })
    .await
    .map_err(|e| format!("模型包检查任务异常终止：{e}"))?
}


/// Read the changelog belonging to the running executable. An unpacked
/// installation resource may be stale after a differential/portable update.
#[tauri::command(rename_all = "snake_case")]
pub fn get_changelog(app: AppHandle, version: Option<String>) -> Result<Changelog, String> {
    let embedded = crate::embedded_assets::extracted_dir();
    let resources = app.path().resource_dir().ok();
    let mut fallback = Vec::new();
    if let Some(exe) = exe_dir() {
        fallback.push(exe.join("..").join("..").join("CHANGELOG.md"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        fallback.push(cwd.join("..").join("CHANGELOG.md"));
        fallback.push(cwd.join("CHANGELOG.md"));
    }
    let sections = changelog::load_changelog_sections(
        embedded,
        resources.as_deref(),
        &fallback,
        crate::app_version::current(),
        |path| fs::read_to_string(path),
    )?;
    let versions: Vec<String> = sections.iter().map(|(v, _)| v.clone()).collect();
    let body = match version.as_deref() {
        Some(want) => {
            let want = want.trim().trim_start_matches('v');
            match sections.iter().find(|(v, _)| v == want) {
                Some((_, b)) => b.trim().to_string(),
                None => {
                    return Err(format!(
                        "CHANGELOG.md 里没有版本 {want}（已有：{}）",
                        versions.join("、")
                    ));
                }
            }
        }
        None => sections[0].1.trim().to_string(),
    };
    Ok(Changelog { versions, body })
}


/// 手柄后端状态（`pad_backend_status`）：当前后端、代理 DLL 是否已投放、路径。
#[tauri::command(rename_all = "snake_case")]
pub async fn pad_backend_status(app: AppHandle, backend: Option<String>) -> Result<PadBackendStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        pad_backend_status_inner(host.inner(), &app, backend.as_deref())
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))
}


/// 投放 xinput 代理 DLL（`proxy_install`）：源优先取随包 Resources
/// （`xinput1_3.dll` / `xinput1_4.dll`，安装完即可用），再回退 exe 同级；
/// 两处都没有时返回明确的 Err，不静默成功。
/// 目标目录：`game_dir`（须含 eFootball.exe 的 Binaries\Win64，或游戏根
/// 目录，自动向下找）或自动定位；原有非代理 DLL 先备份为 `.bak`，
/// 并写 `xinput_proxy.ini`（与 C# `DeployProxyTo` 同款）。
#[tauri::command(rename_all = "snake_case")]
pub async fn proxy_install(
    app: AppHandle,
    game_dir: Option<String>,
    force_backup: Option<bool>,
) -> Result<OkMessage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        proxy_install_inner(host.inner(), &app, game_dir.as_deref(), force_backup.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))?
}


/// 撤回 xinput 代理 DLL（`proxy_remove`）：只操作确认归属的 DLL；保留 INI 与日志。
/// 只有非本程序代理的原始 `.bak` 才还原（与 C# `BtnProxyRemove_Click` 同款）。
/// 目录里本来就没有代理时返回 ok=false 说明，不报错。
#[tauri::command(rename_all = "snake_case")]
pub async fn proxy_remove(app: AppHandle) -> Result<OkMessage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        proxy_remove_inner(host.inner(), &app)
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))?
}


/// 选目录（`pick_dir`）：系统选目录框（Tauri dialog 插件）。
/// async + `spawn_blocking`：`blocking_pick_folder` 会阻塞调用线程，
/// 不能跑在窗口消息线程上；用户取消返回 Err（前端不填路径）。
#[tauri::command(rename_all = "snake_case")]
pub async fn pick_dir(app: AppHandle, initial_dir: Option<String>) -> Result<PickDir, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let mut builder = app.dialog().file();
        if let Some(dir) = initial_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let p = Path::new(dir);
            if p.is_dir() {
                builder = builder.set_directory(p);
            }
        }
        let folder = builder.blocking_pick_folder();
        match folder {
            Some(p) => Ok(PickDir {
                path: p.to_string(),
            }),
            None => Err("未选择目录".to_string()),
        }
    })
    .await
    .map_err(|e| format!("选目录任务异常终止：{e}"))?
}

/// 向 Webhook URL 发一条测试通知（`notify_test`）：带草稿值测，不脏写配置；
/// 走 `notifier::send_now` 与正式通知同一发送路径（C# 口径：URL 占位符 GET /
/// 企微特殊格式 / 其余 POST JSON），超时 8s；失败返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub async fn notify_test(webhook_url: String, instance_name: String) -> Result<OkMessage, String> {
    let url = webhook_url.trim().to_string();
    if url.is_empty() {
        return Err("Webhook URL 为空".to_string());
    }
    let lower = url.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("Webhook URL 必须是 http(s)：{url}"));
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut cfg = AppConfig::default();
        cfg.notify.webhook_url = url;
        cfg.notify.instance_name = instance_name;
        let (ok, msg) = notifier::send_now(
            &cfg,
            notifier::NotifyKind::Test,
            "测试通知",
            "Webhook 已接通（eFootball Bot v2）",
        );
        if ok {
            Ok(OkMessage {
                ok: true,
                message: "测试通知已发送，请查看接收端".to_string(),
            })
        } else {
            Err(msg)
        }
    })
    .await
    .map_err(|e| format!("测试通知任务异常终止：{e}"))?
}

/// 系统通知测试（`system_notify_test`，B5）：总开关关时拒绝（与设置页
/// 通知配置联动，不绕过开关发）；开时发一条测试通知，成功/失败如实返回
///（Linux 无通知后端时 `show()` 返回 Err，不谎报已发）。
/// async + `spawn_blocking`：与 `notify_test` 同理，D-Bus 调用可能阻塞。
#[tauri::command(rename_all = "snake_case")]
pub async fn system_notify_test(app: AppHandle) -> Result<OkMessage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        if !host.load_config().notify.system_notifications {
            return Err("系统通知开关未开启（设置 → 通知与远程监控 → 系统通知）".to_string());
        }
        match crate::notification::show_system_notification(
            &app,
            "eFootball Bot 测试通知",
            "系统通知通道正常：挂机关键事件会以这种方式提醒。",
        ) {
            Ok(()) => Ok(OkMessage {
                ok: true,
                message: "系统通知已发送（系统已接受显示）".to_string(),
            }),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|e| format!("系统通知测试任务异常终止：{e}"))?
}


/// 手动停止并生成反馈包（`manual_stop_report`）：截图 + 停止 + 生成包合一。
/// 截图复用帧环中的快照；报告标明缓存帧的时间与日志导出时间，不把它们当成已配对回放。
#[tauri::command(rename_all = "snake_case")]
pub async fn manual_stop_report(app: AppHandle, note: Option<String>, include_screenshot: Option<bool>) -> Result<ManualStopReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        manual_stop_report_inner(host.inner(), note, include_screenshot.unwrap_or(true))
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))?
}


/// 生成诊断包（`generate_diag_report`）：日志、导航时间线、环境与配置。
/// 配置、日志、备注统一脱敏，普通诊断包不包含截图和原始内存转储。
#[tauri::command(rename_all = "snake_case")]
pub async fn generate_diag_report(app: AppHandle, note: Option<String>, include_screenshot: Option<bool>) -> Result<DiagReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        generate_local_report(host.inner(), note, include_screenshot.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))?
}


/// 日志目录里的文件清单（`list_log_files`）：目录不存在返回空数组，不报错。
#[tauri::command(rename_all = "snake_case")]
pub fn list_log_files(host: State<'_, BotHost>) -> Vec<LogFileEntry> {
    let logs_dir = host.logs_dir();
    let Ok(entries) = fs::read_dir(&logs_dir) else {
        return Vec::new();
    };
    let mut out: Vec<LogFileEntry> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let ts = meta
            .created()
            .or_else(|_| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let created_at = chrono::DateTime::<chrono::Local>::from(ts).to_rfc3339();
        out.push(LogFileEntry {
            name: p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: p.to_string_lossy().into_owned(),
            size: meta.len(),
            created_at,
        });
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    out
}


/// 读日志文件（`read_log_file`）：只读最后 `limit` 行（默认 200，上限 1000）。
#[tauri::command(rename_all = "snake_case")]
pub fn read_log_file(
    host: State<'_, BotHost>,
    path: String,
    limit: Option<usize>,
) -> Result<LogLines, String> {
    let canon = resolve_log_path(&host, &path)?;
    let limit = limit.unwrap_or(200).clamp(1, 1000);
    let lines = read_tail_lines(&canon, limit).map_err(|e| format!("读日志失败：{e}"))?;
    Ok(LogLines { lines })
}


/// 删除日志文件（`delete_log_file`）：目录穿越拒绝；当前正在写入的日志
/// 文件（G31 文件日志的当前段，`file_log::current_path()`）不可删。
#[tauri::command(rename_all = "snake_case")]
pub fn delete_log_file(host: State<'_, BotHost>, path: String) -> Result<OkMessage, String> {
    let canon = resolve_log_path(&host, &path)?;
    if let Some(current) = crate::file_log::current_path() {
        if let (Ok(a), Ok(b)) = (canon.canonicalize(), current.canonicalize()) {
            if a == b {
                return Err("当前正在写入的日志文件不可删".to_string());
            }
        } else if canon == current {
            return Err("当前正在写入的日志文件不可删".to_string());
        }
    }
    if canon.file_name().is_some_and(|n| n == CURRENT_LOG_NAME) {
        return Err(format!("当前正在写入的日志文件不可删：{CURRENT_LOG_NAME}"));
    }
    fs::remove_file(&canon).map_err(|e| format!("删除日志失败：{e}"))?;
    Ok(OkMessage {
        ok: true,
        message: format!("已删除日志：{}", canon.display()),
    })
}

// ---------------------------------------------------------------------------
// 手动采样（G25：接宿主采样状态；Linux 上无帧可采，返回明确错误）
// ---------------------------------------------------------------------------

/// 手动采样开始（`manual_sample_start`）：按 `FrameDump.IntervalMs` 把帧环
/// 里的最新帧存到 `data/captures/<日期>/`。
#[tauri::command(rename_all = "snake_case")]
pub fn manual_sample_start(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    host.manual_sample_start()
        .map(|message| OkMessage { ok: true, message })
}

/// 手动采样停止（`manual_sample_stop`）：返回今日已存帧数。
#[tauri::command(rename_all = "snake_case")]
pub fn manual_sample_stop(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    host.manual_sample_stop()
        .map(|message| OkMessage { ok: true, message })
}

#[tauri::command(rename_all = "snake_case")]
pub fn manual_sample_status(host: State<'_, BotHost>) -> crate::sampling::ManualSampleStatus {
    host.manual_sample_status()
}

/// 抓拍当前游戏窗口的 1 帧原始分辨率 PNG（最高 2560 宽）。
#[tauri::command(rename_all = "snake_case")]
pub async fn manual_sample_snap(app: tauri::AppHandle) -> Result<OkMessage, String> {
    crate::bot_host::run_blocking(app, |host| {
        host.manual_sample_snap()
            .map(|message| OkMessage { ok: true, message })
    })
    .await?
}

#[tauri::command(rename_all = "snake_case")]
pub fn open_sampling_dir(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    let captures_dir = host.data_dir().join("captures");
    fs::create_dir_all(&captures_dir)
        .map_err(|e| format!("创建采样目录失败（{}）：{e}", captures_dir.display()))?;
    let today = chrono::Local::now().format("%Y%m%d").to_string();
    let today_dir = captures_dir.join(today);
    let target = if today_dir.is_dir() {
        today_dir
    } else {
        captures_dir
    };
    open_path(target.to_string_lossy().into_owned(), false)
}

fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn remove_reparse_entry(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path).or_else(|_| fs::remove_dir(path))
}

fn remove_tree_contents(
    dir: &Path,
    removed_files: &mut usize,
    freed_bytes: &mut u64,
    errors: &mut Vec<String>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) => {
            errors.push(format!("{}：{e}", dir.display()));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("{}：{e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("{}：{e}", path.display()));
                continue;
            }
        };
        if is_reparse_or_symlink(&meta) {
            match remove_reparse_entry(&path) {
                Ok(()) => *removed_files += 1,
                Err(e) => errors.push(format!("{}：{e}", path.display())),
            }
        } else if meta.is_dir() {
            remove_tree_contents(&path, removed_files, freed_bytes, errors);
            if let Err(e) = fs::remove_dir(&path) {
                errors.push(format!("{}：{e}", path.display()));
            }
        } else {
            let len = meta.len();
            match fs::remove_file(&path) {
                Ok(()) => {
                    *removed_files += 1;
                    *freed_bytes = freed_bytes.saturating_add(len);
                }
                Err(e) => errors.push(format!("{}：{e}", path.display())),
            }
        }
    }
}

pub(crate) fn clear_training_samples_in(data_dir: &Path) -> Result<(usize, u64), String> {
    let diagnostics_dir = data_dir.join("diagnostics");
    let include_unpaired = match fs::symlink_metadata(&diagnostics_dir) {
        Ok(meta) => !is_reparse_or_symlink(&meta) && meta.is_dir(),
        Err(_) => false,
    };
    let mut targets = vec![
        data_dir.join("captures"),
        data_dir.join("suspicious"),
        data_dir.join("flow-captures"),
    ];
    if include_unpaired {
        targets.push(diagnostics_dir.join("unpaired-sampling"));
    }
    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;
    let mut errors = Vec::new();
    for dir in targets {
        match fs::symlink_metadata(&dir) {
            Ok(meta) => {
                if is_reparse_or_symlink(&meta) {
                    if let Err(e) = remove_reparse_entry(&dir) {
                        errors.push(format!("{}：{e}", dir.display()));
                    } else {
                        removed_files += 1;
                    }
                } else if meta.is_dir() {
                    remove_tree_contents(&dir, &mut removed_files, &mut freed_bytes, &mut errors);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => errors.push(format!("{}：{e}", dir.display())),
        }
    }
    if errors.is_empty() {
        Ok((removed_files, freed_bytes))
    } else {
        let preview = errors.iter().take(3).cloned().collect::<Vec<_>>().join("；");
        Err(format!(
            "部分样本清理失败（已清理 {removed_files} 个文件，{} 项失败）：{preview}",
            errors.len()
        ))
    }
}

/// 一键清理原始训练样本（`data/captures`、`data/suspicious`、`data/flow-captures`、`data/diagnostics/unpaired-sampling`）。
#[tauri::command(rename_all = "snake_case")]
pub async fn clear_training_samples(app: AppHandle) -> Result<OkMessage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        let sample_status = host.manual_sample_status();
        if sample_status.active {
            return Err("请先停止手动采样，再清理训练样本".to_string());
        }
        if sample_status.pending > 0 {
            return Err("手动采样正在落盘，请稍候完成后再清理".to_string());
        }
        if crate::bot_host::collection::is_collection_running(&host) {
            return Err("请先停止全流程采集，再清理训练样本".to_string());
        }
        if host.status().running {
            return Err("挂机运行中，请先停止挂机后再清理训练样本".to_string());
        }
        let (files, bytes) = clear_training_samples_in(host.data_dir())?;
        let message = if files == 0 {
            "训练样本目录已为空，无需清理".to_string()
        } else {
            format!(
                "已清理 {files} 个训练样本文件（释放 {}）",
                format_bytes_human(bytes)
            )
        };
        crate::file_log::write("info", &message);
        Ok(OkMessage { ok: true, message })
    })
    .await
    .map_err(|e| format!("清理训练样本任务异常终止：{e}"))?
}

/// 采样文件列表（`list_samples`，B6）：扫描 `data/captures/<日期>/` 与
/// `data/suspicious/`，按来源/kind/日期过滤，返回元数据（最新在前，
/// 默认 100 条、上限 1000）。只读目录与 `.meta.json`，不读图片字节；
/// 磁盘扫描放阻塞线程池，不占 UI 线程。
#[tauri::command(rename_all = "snake_case")]
pub async fn list_samples(
    app: AppHandle,
    source: Option<String>,
    kind: Option<String>,
    date: Option<String>,
    limit: Option<u32>,
) -> Result<crate::sampling::SampleList, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        let filter = crate::sampling::SampleFilter {
            source: source.unwrap_or_default(),
            kind: kind.unwrap_or_default(),
            date: date.unwrap_or_default(),
            limit: limit.unwrap_or(100) as usize,
        };
        let mut items = crate::sampling::list_samples(host.data_dir(), &filter);
        let total = items.len();
        let limit = filter.limit.clamp(1, 1000);
        items.truncate(limit);
        crate::sampling::SampleList { items, total }
    })
    .await
    .map_err(|e| format!("采样列表任务异常终止：{e}"))
}


#[cfg(test)]
mod tests;
