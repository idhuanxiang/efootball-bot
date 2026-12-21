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
pub(crate) use feedback::process_memory_mb;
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

/// 用系统默认方式打开文件/目录/URL（Windows 用 explorer，Linux 用 xdg-open）。
fn open_with_system(target: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开失败：{e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开失败（xdg-open 不可用？）：{e}"))?;
        Ok(())
    }
}

// HTTP 请求走进程内 ureq（`crate::http_client`）：原来这里调 `curl` 子进程，
// Windows 上没加 `CREATE_NO_WINDOW`，每次请求都闪一个空白 `curl.exe`
// 控制台窗口（真机截图实锤）。`curl_get` / `curl_post_json` / 下载
// 已分别由 `http_client::http_get` / `http_post_json` / `http_download`
// 接替；本文件只留 `download_with_progress` 的进度事件包装。

/// `a.b.c` 形式的版本号比较（缺段按 0；非数字段按 0）：-1/0/1。
fn compare_versions(a: &str, b: &str) -> i32 {
    fn split_ver(s: &str) -> (&str, Option<&str>) {
        let s = s.trim().trim_start_matches(['v', 'V']);
        match s.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (s, None),
        }
    }
    let parse_core = |core: &str| -> Vec<u64> {
        core.split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let ((ca, pa), (cb, pb)) = (split_ver(a), split_ver(b));
    let (va, vb) = (parse_core(ca), parse_core(cb));
    let n = va.len().max(vb.len());
    for i in 0..n {
        let (x, y) = (
            va.get(i).copied().unwrap_or(0),
            vb.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return if x > y { 1 } else { -1 };
        }
    }
    match (pa, pb) {
        (None, None) => 0,
        (None, Some(_)) => 1,
        (Some(_), None) => -1,
        (Some(sa), Some(sb)) => {
            let mut ia = sa.split('.');
            let mut ib = sb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return 0,
                    (None, Some(_)) => return -1,
                    (Some(_), None) => return 1,
                    (Some(xa), Some(xb)) => {
                        let cmp = match (xa.parse::<u64>(), xb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            _ => xa.cmp(xb),
                        };
                        if cmp != std::cmp::Ordering::Equal {
                            return if cmp == std::cmp::Ordering::Greater {
                                1
                            } else {
                                -1
                            };
                        }
                    }
                }
            }
        }
    }
}

/// 把 `CHANGELOG.md` 的 `## ...` 标题解析成 `(版本, 该节正文)` 列表。
/// 版本取标题里第一个 `v?数字.数字...` 形 token；无版本 token 的节跳过。
fn parse_changelog(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut cur: Option<(String, String)> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if let Some((v, body)) = cur.take() {
                out.push((v, body));
            }
            let version = title
                .split_whitespace()
                .find_map(|tok| {
                    let t = tok.trim_matches(|c| c == '[' || c == ']' || c == '(' || c == ')');
                    let t = t.trim_start_matches('v');
                    let ok = !t.is_empty()
                        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                        && t.contains('.')
                        && t.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
                    ok.then_some(t.to_string())
                })
                .unwrap_or_default();
            if version.is_empty() {
                cur = None;
            } else {
                cur = Some((version, String::new()));
            }
            continue;
        }
        if let Some((_, body)) = cur.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some((v, body)) = cur.take() {
        out.push((v, body));
    }
    out
}

/// 模型目录：进程内配置里的 `ModelsDir`（历史段名 `VisionSidecar`） 优先，否则 exe 旁 models
///（与 `worker_loop_windows` 的口径一致）。
#[cfg(not(target_os = "windows"))]
fn models_dir(host: &BotHost) -> PathBuf {
    let cfg = host.load_config();
    if !cfg.vision_runtime.models_dir.trim().is_empty() {
        return PathBuf::from(&cfg.vision_runtime.models_dir);
    }
    let data_dir = host.data_dir();
    data_dir
        .parent()
        .map(|p| p.join("models"))
        .unwrap_or_else(|| data_dir.join("models"))
}

/// `exe` 同级目录（代理 DLL 源、日志目录定位用）。
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

// ---------------------------------------------------------------------------
// 游戏路径定位（与 C# `GameSettingsLocator` 同链路，减去“运行中进程”一级：
// v2 不引 Win32 进程映像 API；进程级定位待 Windows 实机验证时再补）
// ---------------------------------------------------------------------------

/// 从 `start` 起向上逐级找游戏本体 exe，最多向上 6 级（C# `FindGameExeNear`）。
#[cfg(target_os = "windows")]
fn find_game_exe_near(start: &Path) -> Option<PathBuf> {
    const RELATIVES: &[&[&str]] = &[
        &["eFootball.exe"],
        &["Binaries", "Win64", "eFootball.exe"],
        &["eFootball", "Binaries", "Win64", "eFootball.exe"],
        &[
            "eFootball",
            "eFootball",
            "Binaries",
            "Win64",
            "eFootball.exe",
        ],
    ];
    let mut dir = Some(start.to_path_buf());
    for _depth in 0..6 {
        let Some(d) = dir else { break };
        for rel in RELATIVES {
            let mut cand = d.clone();
            for part in *rel {
                cand.push(part);
            }
            if cand.is_file() {
                return Some(cand);
            }
        }
        // 非常规嵌套：在“像游戏根目录”的一级做限深递归兜底。
        if d.file_name().is_some_and(|n| n == "eFootball")
            || d.join("LauncherPatcher.exe").is_file()
        {
            if let Some(found) = search_exe_bounded(&d, GAME_EXE, 5) {
                return Some(found);
            }
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    None
}

/// 限深广度搜索 exe（跳过 pak/cpk 资源目录；C# `SearchExeBounded`）。
#[cfg(target_os = "windows")]
fn search_exe_bounded(root: &Path, exe_name: &str, max_depth: usize) -> Option<PathBuf> {
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    while let Some((dir, depth)) = queue.pop_front() {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
        if depth >= max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_lowercase();
            if matches!(lower.as_str(), "pak" | "cpk" | "paks" | "content") {
                continue;
            }
            queue.push_back((entry.path(), depth + 1));
        }
    }
    None
}

/// 从 `start` 起向上逐级找设置工具（`Settings.exe` 或
/// `SettingTool\Settings.exe`，C# `FindSettingsNear`）。
#[cfg(target_os = "windows")]
fn find_settings_near(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start.to_path_buf());
    for _depth in 0..6 {
        let Some(d) = dir else { break };
        let plain = d.join(SETTINGS_EXE);
        if plain.is_file() {
            return Some(plain);
        }
        let sub = d.join("SettingTool").join(SETTINGS_EXE);
        if sub.is_file() {
            return Some(sub);
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    None
}

/// Steam 库目录：注册表 `HKCU\Software\Valve\Steam\SteamPath` + 解析
/// `libraryfolders.vdf`（Windows-only；Linux 返回空）。
/// 注册表直读（`RegOpenKeyExW` / `RegQueryValueExW`，范式见
/// `v2-input` 的 `vigem.rs`）：旧实现调 `reg.exe` 查询，启动期会被安全
/// 策略拦截，且要解析命令行文本输出；直读行为不变（只认 `REG_SZ`）。
#[cfg(target_os = "windows")]
fn steam_libraries() -> Vec<PathBuf> {
    let mut libs: Vec<PathBuf> = Vec::new();
    let Some(steam_dir) = read_steam_path() else {
        return libs;
    };
    libs.push(steam_dir.clone());
    let vdf = steam_dir.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(&vdf) {
        for line in text.lines() {
            if let Some(p) = parse_vdf_path_line(line) {
                let pb = PathBuf::from(p);
                if pb.is_dir() && !libs.contains(&pb) {
                    libs.push(pb);
                }
            }
        }
    }
    libs
}

/// 读 Steam 安装目录（`HKCU\Software\Valve\Steam\SteamPath`，`REG_SZ`）。
/// 键/值不存在、类型不是 `REG_SZ`、值为空时返回 `None`（调用方按“无 Steam
/// 库”处理，与旧 `reg query` 文本解析找不到 `REG_SZ` 行的口径一致）。
/// Steam 写的是正斜杠路径，这里与旧实现一样转成反斜杠。
#[cfg(target_os = "windows")]
fn read_steam_path() -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let subkey = wide(r"Software\Valve\Steam");
    let value_name = wide("SteamPath");
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut size_bytes = (buf.len() * 2) as u32;
    let mut value_type = REG_SZ;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size_bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status != ERROR_SUCCESS || value_type != REG_SZ {
        return None;
    }
    let n = ((size_bytes as usize) / 2).min(buf.len());
    decode_reg_sz(&buf[..n]).map(|v| PathBuf::from(v.replace('/', "\\")))
}

/// `&str` → NUL 结尾的 UTF-16（注册表 API 入参用；与 `vigem.rs` 的 `wide` 同款）。
#[cfg(target_os = "windows")]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 解码 `REG_SZ` 的 UTF-16 单元：首个 NUL 处截断、去首尾空白；空值返回 `None`。
/// 纯函数（Linux 单测可覆盖；Windows 上供 `read_steam_path` 用）。
#[cfg(any(test, target_os = "windows"))]
fn decode_reg_sz(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..end]);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// 游戏窗口未找到时的 note 文案（纯函数，可单测；`game_found` 改成“运行窗口”
/// 口径后，exe 在磁盘上但窗口没起来时不能再报“未定位到游戏本体”）：
/// - 窗口最小化 → 提示先还原；
/// - exe 已定位但窗口未运行 → 说明游戏可能未启动；
/// - exe 也没定位到 → 沿用旧文案“未定位到游戏本体”。
fn game_not_found_note(game_exe_found: bool, minimized: bool) -> &'static str {
    if minimized {
        "游戏窗口已最小化，请先还原窗口"
    } else if game_exe_found {
        "游戏已安装（eFootball.exe 已定位）但未找到运行中的游戏窗口（游戏可能未启动）"
    } else {
        "未定位到游戏本体（eFootball.exe）"
    }
}

/// 解析 `libraryfolders.vdf` 里 `"path" "D:\\SteamLibrary"` 的行（C# 同款）。
/// 按引号切分取第二个引号串，再反转义 `\\` / `\"`。
#[cfg(any(test, target_os = "windows"))]
fn parse_vdf_path_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.to_lowercase().starts_with("\"path\"") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('"').collect();
    // ["", "path", " ", "<value>", ...]
    let value = parts.get(3)?;
    if value.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('\\') => {
                    out.push('\\');
                    chars.next();
                }
                Some('"') => {
                    out.push('"');
                    chars.next();
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// 定位游戏本体 exe：① 配置里记的 Settings.exe 所在目录向上找；
/// ② Steam 库（注册表 + vdf）；③ Steam 默认路径。
/// Linux 返回 `None`（无 Steam 注册表/默认路径可扫）。
fn locate_game_exe(host: &BotHost) -> Option<PathBuf> {
    locate_game_exe_with_cfg(&host.load_config())
}

/// 按配置定位游戏本体（`locate_game_exe` 的配置版；重启流程里没有 `&BotHost`，
/// 直接用已读到的配置）。
fn locate_game_exe_with_cfg(cfg: &AppConfig) -> Option<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cfg;
        None
    }
    #[cfg(target_os = "windows")]
    {
        if !cfg.game_paths.intl_settings_tool.trim().is_empty() {
            let hint = PathBuf::from(&cfg.game_paths.intl_settings_tool);
            if let Some(dir) = hint.parent() {
                if let Some(found) = find_game_exe_near(dir) {
                    return Some(found);
                }
            }
        }
        for lib in steam_libraries() {
            let root = lib.join("steamapps").join("common").join("eFootball");
            if let Some(found) = find_game_exe_near(&root) {
                return Some(found);
            }
        }
        // Steam 默认安装路径：只认环境变量（系统盘不一定是 C 盘）；
        // 环境变量也读不到时诚实返回 None，不再硬编码 `C:\Program Files (x86)`（P2-24）。
        // 注册表 + libraryfolders.vdf 一级在上面 `steam_libraries()` 里已经查过，
        // 这里只是“默认路径”最后一级兜底。
        let Some(fallback) = std::env::var("ProgramFiles(x86)")
            .or_else(|_| std::env::var("ProgramFiles"))
            .ok()
            .map(PathBuf::from)
            .map(|pf| {
                pf.join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("eFootball")
            })
        else {
            return None;
        };
        find_game_exe_near(&fallback)
    }
}

/// 定位设置工具：① 配置里记的路径（文件还在就用）；② 游戏 exe 目录向上找。
#[cfg(target_os = "windows")]
fn locate_settings_exe(host: &BotHost) -> Option<PathBuf> {
    let cfg = host.load_config();
    let remembered = cfg.game_paths.intl_settings_tool.trim().to_string();
    if !remembered.is_empty() {
        let p = PathBuf::from(&remembered);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = locate_game_exe(host)?;
    let dir = exe.parent()?;
    find_settings_near(dir)
}

/// 游戏真正加载 DLL 的目录（exe 所在目录，即 `...\Binaries\Win64`）。
/// R1-①：启动门禁（bot_host `check_pad_backend_gate`）要读它，改为 `pub(crate)`。
pub(crate) fn locate_game_bin_dir(host: &BotHost) -> Option<PathBuf> {
    locate_game_exe(host)?.parent().map(|p| p.to_path_buf())
}

/// 校正已投放的 `xinput_proxy.ini` 里的目标进程名（旧版 v2 写的是
/// `TargetProcess=eFootball`，代理侧按 `GetModuleFileNameW` 得到的
/// `eFootball.exe` 精确比对，永远判"非目标"——DLL 加载了但从不接管，
/// 游戏里按键完全没有反应，日志表现为 `proxy_seen` 恒定陈旧）。
///
/// 返回 `Some(说明)` 表示这次确实改写了文件：代理只在 DLL 加载时判定一次
/// 目标进程，所以改完必须**完全退出游戏再启动**才生效，调用方要把这句话
/// 顶到状态栏，别让用户以为改完立刻生效。
#[cfg(target_os = "windows")]
pub(crate) fn ensure_proxy_ini(bin: &Path) -> Option<String> {
    let p = bin.join(PROXY_INI);
    let text = fs::read_to_string(&p).ok()?;
    if text.is_empty() {
        return None;
    }
    let mut fixed = String::with_capacity(text.len() + 8);
    let mut changed = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("TargetProcess=") {
            if rest.trim() != PROXY_TARGET_PROCESS {
                fixed.push_str("TargetProcess=");
                fixed.push_str(PROXY_TARGET_PROCESS);
                changed = true;
            } else {
                fixed.push_str(line);
            }
        } else {
            fixed.push_str(line);
        }
        fixed.push('\n');
    }
    if !changed {
        return None;
    }
    fs::write(&p, fixed).ok()?;
    Some(format!(
        "已修正游戏目录里代理配置的目标进程名（改为 {PROXY_TARGET_PROCESS}）：旧值会让代理永远判「非目标」、手柄按键完全无效。\
请完全退出游戏后重新启动一次，代理才会接管"
    ))
}

/// 代理 DLL 源：优先取随包 Resources（`xinput1_3.dll` / `xinput1_4.dll`
/// 由 `tauri.conf.json` 的 `resources` 打进安装包，落地在 resource_dir），
/// 再回退 exe 同级（绿色版/手工放入副本的场景）。
///
/// B1：v2 原先完全依赖"用户自己把 C# 版的 DLL 拷到程序目录"，干净安装点投放
/// 必然报"找不到可投放的代理 DLL"。随包附带后，安装完即可直接投放。
#[cfg(target_os = "windows")]
fn proxy_source(file_name: &str, app: Option<&AppHandle>) -> Option<PathBuf> {
    if let Some(app) = app {
        if let Ok(dir) = app.path().resource_dir() {
            let p = dir.join(file_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(dir) = crate::embedded_assets::extracted_dir() {
        let p = dir.join(file_name);
        if p.is_file() {
            return Some(p);
        }
    }
    let p = exe_dir()?.join(file_name);
    p.is_file().then_some(p)
}

/// 磁盘上的 DLL 是否为本程序投放的代理（含 `xinput_proxy.ini` 字面量，
/// 与 C# `PadProxyAssets.IsOwnProxyDll` 同款——防止二次投放时把自己备份成 .bak）。
#[cfg(target_os = "windows")]
fn is_own_proxy_dll(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return false;
    }
    bytes_contain_proxy_marker(&bytes)
}

#[cfg(any(test, target_os = "windows"))]
fn bytes_contain_ascii_or_utf16(bytes: &[u8], marker: &str) -> bool {
    if bytes
        .windows(marker.len())
        .any(|w| w == marker.as_bytes())
    {
        return true;
    }
    let marker_utf16: Vec<u8> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes
        .windows(marker_utf16.len())
        .any(|w| w == marker_utf16.as_slice())
}

/// 内容里是否含自家代理标记：ASCII 与 UTF-16LE 两种形式都认
///（C 侧写的是宽字符串，DLL 里通常只有 UTF-16 形式；只搜 ASCII 会把自家
/// 代理误判成游戏原版，导致二次投放时把代理备份成 .bak——
/// C# `PadProxyAssets.OwnDllMarkerUtf16` 同款）。
/// 纯函数，可单测（`PROXY_INI` 只在 Windows 下定义，这里用同值字面量）。
#[cfg(any(test, target_os = "windows"))]
fn bytes_contain_proxy_marker(bytes: &[u8]) -> bool {
    bytes_contain_ascii_or_utf16(bytes, "xinput_proxy.ini")
}

/// 识别早于 `.eb-installed` 收据机制投放的旧版自家代理 DLL（含 PE 头及
/// `xinput_proxy.ini` + 国际服/旧版共享内存标记），以便安全原地升级而不误覆盖 `.bak`。
#[cfg(any(test, target_os = "windows"))]
fn is_legacy_own_proxy_dll(path: &Path) -> bool {
    if !proxy_regular_file(path).unwrap_or(false) {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    !bytes.is_empty()
        && bytes.len() <= 2 * 1024 * 1024
        && bytes.starts_with(b"MZ")
        && bytes_contain_ascii_or_utf16(&bytes, "xinput_proxy.ini")
        && (bytes_contain_ascii_or_utf16(&bytes, "EfootballBot-Intl.Pad.v1")
            || bytes_contain_ascii_or_utf16(&bytes, "EfootballBot_Pad_v1"))
}

#[cfg(any(test, target_os = "windows"))]
fn file_is_own_proxy(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    !bytes.is_empty() && bytes.len() <= 2 * 1024 * 1024 && bytes_contain_proxy_marker(&bytes)
}

/// 比对游戏目录已投放的代理 DLL 与随包新版 SHA-256；非本程序代理不误报。
#[cfg(any(test, target_os = "windows"))]
fn check_proxy_outdated(
    bin: &Path,
    src13: Option<&Path>,
    src14: Option<&Path>,
) -> (bool, Option<String>) {
    let dst13 = bin.join(PROXY_DLLS[0]);
    if !dst13.is_file() || !file_is_own_proxy(&dst13) {
        return (false, None);
    }
    if let Some(s13) = src13 {
        if let (Ok(h_dst), Ok(h_src)) = (sha256_file(&dst13), sha256_file(s13)) {
            if h_dst != h_src {
                return (
                    true,
                    Some("游戏目录中的 xinput1_3.dll 为旧版代理，建议立即更新以启用可逆反 Steam Input Hook 与兼容回退".to_string()),
                );
            }
        }
    }
    if let Some(s14) = src14 {
        let dst14 = bin.join(PROXY_DLLS[1]);
        if !dst14.is_file() {
            return (
                true,
                Some("游戏目录缺少 xinput1_4.dll，建议立即更新代理文件".to_string()),
            );
        }
        if file_is_own_proxy(&dst14) {
            if let (Ok(h_dst), Ok(h_src)) = (sha256_file(&dst14), sha256_file(s14)) {
                if h_dst != h_src {
                    return (
                        true,
                        Some("游戏目录中的 xinput1_4.dll 为旧版代理，建议立即更新".to_string()),
                    );
                }
            }
        }
    }
    (false, None)
}

// ---------------------------------------------------------------------------
// 就绪检查 / 游戏启动类
// ---------------------------------------------------------------------------

/// 就绪检查（`get_readiness`）。
/// Windows 上做真实检测；Linux 上做不到的项返回 false，并在 note 中注明
/// “当前平台不支持检测”，不返回编造的 true。
const READINESS_TTL: Duration = Duration::from_secs(15);

/// 同进程只允许一次实际设备探测。15 秒缓存按配置和游戏窗口失效；
/// 手动检测绕过已有缓存，但可共享尚未完成的同条件探测。
type ReadinessKey = (PathBuf, Option<isize>, bool, String);
static READINESS_CACHE: readiness_probe::ProbeCache<ReadinessKey, Readiness> =
    readiness_probe::ProbeCache::new();

fn readiness_cached(
    host: &BotHost,
    app: Option<&AppHandle>,
    requested: Instant,
    force: bool,
) -> Readiness {
    READINESS_CACHE.get(requested, force, READINESS_TTL, || {
        let cfg = host.load_config();
        #[cfg(target_os = "windows")]
        let hwnd = find_game_window().map(|h| h.0 as isize);
        #[cfg(not(target_os = "windows"))]
        let hwnd = None;
        #[cfg(target_os = "windows")]
        let minimized = hwnd.is_none() && game_window_minimized();
        #[cfg(not(target_os = "windows"))]
        let minimized = false;
        let key = (
            host.data_dir().to_path_buf(), hwnd, minimized,
            serde_json::to_string(&cfg).unwrap_or_default(),
        );
        (key, (cfg, (hwnd, minimized)))
    }, |(cfg, window)| readiness_inner(host, app, &cfg, window))
}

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
        capture_ok: false,
        ocr_ok: false,
        game_found: false,
        schedule_summary: String::new(),
        note: format!("就绪检测失败：{e}"),
    })
}

/// `get_readiness` 的核心逻辑（无 State，可单测）。
///
/// `game_found` 的口径是**运行中的游戏窗口**（Windows 上
/// `find_game_window()` 是否找得到），不是磁盘上有没有 `eFootball.exe`：
/// 前端把这一位显示为“游戏窗口”（`StatusBar` / `HomePage` 的“未找到游戏
/// 窗口”文案也是这个语义）。磁盘 exe 只用于手柄代理 DLL 定位与
/// “游戏装没装”的区分（见 `game_not_found_note`）。
fn readiness_inner(
    host: &BotHost,
    app: Option<&AppHandle>,
    cfg: &AppConfig,
    window: (Option<isize>, bool),
) -> Readiness {
    let game_exe = locate_game_exe_with_cfg(cfg);
    #[cfg(target_os = "windows")]
    let (game_hwnd, minimized) = window;
    #[cfg(not(target_os = "windows"))]
    let _ = window;
    #[cfg(target_os = "windows")]
    let game_found = game_hwnd.is_some();
    #[cfg(not(target_os = "windows"))]
    let game_found = game_exe.is_some();
    let mut notes: Vec<String> = Vec::new();

    // 手柄：Vigem 看驱动是否安装；XInputProxy 看游戏目录里是否已有代理 DLL
    //（或程序目录有可投放的源）。Linux 无法检测。
    #[cfg(target_os = "windows")]
    let pad_ok = {
        use v2_core::config::PadBackendKind;
        match cfg.pad.backend {
            PadBackendKind::Vigem => v2_input::VigemPad::is_driver_installed(),
            PadBackendKind::XInputProxy => {
                // R1-①：只认“代理 DLL 已在游戏目录里”——程序目录旁边的源文件
                // 游戏加载不到，之前把它也算 OK 是复验 §六-1 里“手柄驱动绿点
                // 但无输入”的误报来源；未投放时在 note 里明说原因。
                let bin = game_exe.as_ref().and_then(|e| e.parent());
                let installed = bin.is_some_and(|d| d.join(PROXY_DLLS[0]).is_file());
                if !installed {
                    if bin.is_none() {
                        notes.push("未定位到游戏目录，无法确认代理 DLL 是否已投放".to_string());
                    } else if proxy_source(PROXY_DLLS[0], app).is_some() {
                        notes.push("代理 DLL 未投放（安装目录自带源文件，可一键投放）".to_string());
                    } else {
                        notes.push("代理 DLL 未投放：游戏目录里没有 xinput1_3.dll".to_string());
                    }
                }
                installed
            }
            _ => false,
        }
    };
    #[cfg(not(target_os = "windows"))]
    let pad_ok = {
        notes.push("手柄驱动检测当前平台不支持".to_string());
        false
    };

    // C# parity: this lamp reports Windows WGC support only. The game
    // window has its own indicator; real frame health belongs to the worker/preview.
    #[cfg(target_os = "windows")]
    let capture_ok = {
        let supported = v2_vision::wgc_is_supported();
        if !supported {
            notes.push("当前 Windows 环境不支持 WGC 后台捕获；实际取帧状态请在实时画面查看".to_string());
        }
        supported
    };
    #[cfg(not(target_os = "windows"))]
    let capture_ok = {
        notes.push("后台捕获支持检测仅适用于 Windows".to_string());
        false
    };

    // OCR：只查模型文件在不在（平台无关的文件检查，不跑推理）。
    #[cfg(target_os = "windows")]
    let models = crate::bot_host::resolve_models_dir(&cfg.vision_runtime.models_dir, host.data_dir());
    #[cfg(not(target_os = "windows"))]
    let models = models_dir(host);
    let yolo = models.join("yolo").join("yolo26n.onnx");
    let det_fp32 = models.join("v6").join("PP-OCRv6_det_small.onnx");
    let rec_fp32 = models.join("v6").join("PP-OCRv6_rec_small.onnx");
    let det_int8 = models.join("v6").join("int8").join("PP-OCRv6_det_small_int8.onnx");
    let rec_int8 = models.join("v6").join("int8").join("PP-OCRv6_rec_small_int8.onnx");
    let dict = models.join("v6").join("ppocrv6_small_dict.txt");
    let ocr_ok = yolo.is_file() && (det_fp32.is_file() || det_int8.is_file()) && (rec_fp32.is_file() || rec_int8.is_file()) && dict.is_file();
    if !ocr_ok {
        notes.push(format!("OCR 模型不完整（{} 缺失）", models.display()));
    }

    let schedule_summary = if cfg.schedule.enabled {
        format!(
            "作息调度已启用：{}–{}，每日上限 {} 小时",
            cfg.schedule.start_time, cfg.schedule.end_time, cfg.schedule.daily_cap_hours
        )
    } else {
        "作息调度未启用".to_string()
    };
    if !game_found {
        #[cfg(target_os = "windows")]
        let note = game_not_found_note(game_exe.is_some(), minimized);
        #[cfg(not(target_os = "windows"))]
        let note = game_not_found_note(game_exe.is_some(), false);
        notes.push(note.to_string());
    }

    Readiness {
        pad_ok,
        capture_ok,
        ocr_ok,
        game_found,
        schedule_summary,
        note: notes.join("；"),
    }
}

/// 拉起游戏（G11/G35 共用；C# `PreMatchTool.LaunchGame` 同款口径）：
/// Steam 链路优先，等进程出现；协议未注册时回退 exe 直启。
/// 两条路都走不通时返回 Err。`cfg` 由调用方传入（重启流程里没有 `&BotHost`）。
pub(crate) fn try_launch_game(cfg: &AppConfig) -> Result<String, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cfg;
        Err("启动游戏仅支持 Windows（Steam/游戏本体均不在当前平台）".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use crate::restart;
        if restart::is_game_running() {
            return Ok("游戏已在运行。".to_string());
        }

        use windows::core::{w, PCWSTR};
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

        let uri: Vec<u16> = format!("steam://rungameid/{STEAM_APP_ID}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let request = unsafe {
            let apartment = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let result = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(uri.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if apartment.is_ok() {
                CoUninitialize();
            }
            result
        };
        if request.0 as isize > 32 {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < deadline {
                if restart::is_game_running() {
                    return Ok("已通过 Steam 启动游戏。".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            return Ok("已请求 Steam 启动。若游戏窗口迟迟未出现，请查看 Steam 的登录或更新提示。".to_string());
        }

        let Some(exe) = locate_game_exe_with_cfg(cfg) else {
            return Err(
                "未定位到游戏本体（eFootball.exe），且 Steam 协议未注册：请确认已安装 Steam 版 eFootball"
                    .to_string(),
            );
        };
        Command::new(&exe)
            .current_dir(exe.parent().ok_or("游戏路径没有父目录")?)
            .spawn()
            .map_err(|e| format!("启动游戏失败：{e}"))?;
        Ok("已启动游戏，正在等待游戏窗口。".to_string())
    }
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

fn open_game_settings_inner(host: &BotHost) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = host;
        Err("打开游戏设置工具仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(settings) = locate_settings_exe(host) else {
            return Err(
                "未定位到游戏设置工具（Settings.exe）：请先启动一次游戏，或在设置里手动指定路径"
                    .to_string(),
            );
        };
        Command::new(&settings)
            .spawn()
            .map_err(|e| format!("打开设置工具失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: format!("已打开游戏设置工具：{}", settings.display()),
        })
    }
}

/// 打开游戏目录（`open_game_dir`）：定位不到游戏时返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub async fn open_game_dir(app: AppHandle) -> Result<OkMessage, String> {
    crate::bot_host::run_blocking(app, open_game_dir_inner).await?
}

fn open_game_dir_inner(host: &BotHost) -> Result<OkMessage, String> {
    let Some(exe) = locate_game_exe(host) else {
        return Err("未定位到游戏本体（eFootball.exe），打不开游戏目录".to_string());
    };
    let dir = exe.parent().ok_or("游戏路径没有父目录")?;
    open_with_system(&dir.to_string_lossy())?;
    Ok(OkMessage {
        ok: true,
        message: format!("已打开游戏目录：{}", dir.display()),
    })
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

/// 通用打开文件/文件夹（`open_path`）：`reveal=true` 时在文件管理器中
/// 定位文件（Windows 用 `explorer /select,`；Linux 退到打开父目录）。
#[cfg(any(target_os = "windows", test))]
fn normalize_explorer_path(path: &str) -> String {
    path.replace('/', "\\")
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

// ---------------------------------------------------------------------------
// 窗口操作（Windows-only Win32；Linux 返回 Err 说明不支持）
// ---------------------------------------------------------------------------

/// 游戏进程的可执行名（C# `GameFrameGrabber` / `BackgroundParker` 同款三别名，
/// 大小写不敏感；`efootballsteam` 是 Steam 版别名）。
#[cfg(any(test, target_os = "windows"))]
const GAME_PROCESS_NAMES: [&str; 3] = ["eFootball.exe", "eFootball2024.exe", "efootballsteam.exe"];

/// 排除已知非游戏窗口（如 C# 挂机助手、浏览器、资源管理器等标题含 `eFootball` 的窗口）。
#[cfg(any(test, target_os = "windows"))]
fn is_non_game_window(title: &str, exe: &str) -> bool {
    let exe = exe.trim();
    if !exe.is_empty() {
        return !GAME_PROCESS_NAMES.iter().any(|n| n.eq_ignore_ascii_case(exe));
    }
    let lower = title.to_ascii_lowercase();
    title.contains("挂机助手")
        || lower.contains("efootball-bot")
        || lower.contains("efootball bot")
}

/// 在全部顶层可见窗口里找游戏窗口句柄（`bot_host.rs` 的 worker 循环用它拿
/// 真实 hwnd 传给 `open_capturer`）。
///
/// 选取规则（多窗口时确定性取最优，不取枚举到的第一个）：
/// 1. 只认可见（`IsWindowVisible`）且未最小化（`IsIconic`）的窗口——最小化
///    窗口 WGC 抓不到，返回它只会让捕获器走陈旧重建 → 熔断停机；
/// 2. 标题含 `eFootball`（与 C# 侧一致，C# 同样无类名匹配，窗口类名不可靠，
///    不凭空编一个），且**不是自家窗口**：本程序主窗口标题就是 `eFootball Bot`
///    （含 `eFootball`，见 `tauri.conf.json`），自家进程名也不在
///    `GAME_PROCESS_NAMES` 里（`verified=false`）；游戏最小化时若不排除，
///    枚举里只剩自家窗口，回退规则会把它当游戏窗口返回，停靠逻辑还会把它
///    移出屏幕。按窗口所属进程 PID 与 `GetCurrentProcessId()` 对照排除，
///    不靠标题/进程名黑名单；
/// 3. 优先所属进程名在 `GAME_PROCESS_NAMES` 里的窗口（`parker` 的
///    `process_name_of_hwnd`，ToolHelp 快照），同类里取最大客户区
///    （`GetClientRect`，物理像素，与 PerMonitorV2 清单联动）；
/// 4. 无进程验证通过者时，标题匹配者（已排除自家窗口）里取最大客户区
///    （回退，不静默失败）。
///    游戏窗口全部最小化（或未启动）时返回 `None`——自家窗口不再计入候选，
///    该结论在修完 P0 后重新成立；调用方可用 `game_window_minimized()` 区分
///    “游戏未启动”与“窗口已最小化”。
#[cfg(target_os = "windows")]
pub(crate) fn find_game_window() -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible,
    };
    struct Candidate {
        hwnd: HWND,
        verified: bool,
        area: i64,
    }
    struct Found {
        candidates: Vec<Candidate>,
        own_pid: u32,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut Found) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL::from(true);
        }
        let mut buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len == 0 {
            return BOOL::from(true);
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if !title.contains("eFootball") {
            return BOOL::from(true);
        }
        // P0：自家窗口（标题 "eFootball Bot" 也含 eFootball）直接跳过，
        // 否则游戏最小化时枚举里只剩自己，回退规则会选中自己。
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != 0 && pid == found.own_pid {
            return BOOL::from(true);
        }
        let exe = crate::parker::process_name_of_hwnd(hwnd);
        if is_non_game_window(&title, &exe) {
            return BOOL::from(true);
        }
        let verified = GAME_PROCESS_NAMES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&exe));
        let mut rect = RECT::default();
        let area = if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
            (rect.right - rect.left).max(0) as i64 * (rect.bottom - rect.top).max(0) as i64
        } else {
            0
        };
        found.candidates.push(Candidate {
            hwnd,
            verified,
            area,
        });
        BOOL::from(true)
    }
    let mut found = Found {
        candidates: Vec::new(),
        own_pid: unsafe { GetCurrentProcessId() },
    };
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut Found as isize)) };
    found
        .candidates
        .into_iter()
        .max_by_key(|c| (c.verified, c.area))
        .map(|c| c.hwnd)
}

/// 是否只剩最小化的游戏窗口（`find_game_window` 返回 `None` 时的区分用：
/// 真时是“窗口已最小化”，假时是“游戏未启动或标题不匹配”）。
/// 最小化窗口 WGC 无法捕获，worker 应记明确 warn 而不是含糊的“未找到窗口”。
/// 自家窗口同样排除在外（与 `find_game_window` 的 P0 修法一致）：否则本程序
/// 主窗口（标题 "eFootball Bot"）最小化时会被误判为“游戏已最小化”。
#[cfg(target_os = "windows")]
pub(crate) fn game_window_minimized() -> bool {
    if find_game_window().is_some() {
        return false;
    }
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    struct Found {
        minimized: bool,
        own_pid: u32,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut Found) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || !unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL::from(true);
        }
        let mut buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title.contains("eFootball") {
                // 自家窗口最小化不是“游戏已最小化”，跳过。
                let mut pid: u32 = 0;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
                if pid != 0 && pid == found.own_pid {
                    return BOOL::from(true);
                }
                let exe = crate::parker::process_name_of_hwnd(hwnd);
                if is_non_game_window(&title, &exe) {
                    return BOOL::from(true);
                }
                found.minimized = true;
                return BOOL::from(false);
            }
        }
        BOOL::from(true)
    }
    let mut found = Found {
        minimized: false,
        own_pid: unsafe { GetCurrentProcessId() },
    };
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut Found as isize)) };
    found.minimized
}

/// 找回被停靠移出屏幕的游戏窗口（`rescue_game_window`，Windows-only）：
/// 窗口矩形完全落在虚拟屏幕外时，把它移回 (100, 100)；已在屏幕内时不做
/// 任何事；找不到窗口返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn rescue_game_window(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    rescue_game_window_inner(host.data_dir(), host.status().running)
}

pub(crate) fn rescue_game_window_inner(data_dir: &Path, running: bool) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (data_dir, running);
        Err("找回游戏窗口仅支持 Windows（Win32 窗口操作）".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowRect, IsIconic, SetWindowPos, ShowWindow, HWND_TOP,
            SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
        };
        if running {
            return Err("挂机运行中无法拉回窗口（会与后台停靠看门狗冲突），请先停止挂机".to_string());
        }
        match crate::parker::restore_from_record(data_dir) {
            crate::parker::RestoreOutcome::Restored(x, y) => {
                return Ok(OkMessage {
                    ok: true,
                    message: format!("已按停靠记录还原游戏窗口到 ({x}, {y})"),
                });
            }
            crate::parker::RestoreOutcome::Failed(e) => return Err(e),
            crate::parker::RestoreOutcome::NoRecord
            | crate::parker::RestoreOutcome::CorruptRecord
            | crate::parker::RestoreOutcome::GameClosed => {}
        }
        let Some(hwnd) = find_game_window() else {
            return Err("未找到游戏窗口（eFootball 未运行或窗口标题不匹配）".to_string());
        };
        if unsafe { IsIconic(hwnd) }.as_bool() {
            let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
        }
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|e| format!("读取窗口位置失败：{e}"))?;
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let off_screen =
            rect.right <= vx || rect.bottom <= vy || rect.left >= vx + vw || rect.top >= vy + vh;
        if !off_screen {
            return Ok(OkMessage {
                ok: true,
                message: "游戏窗口已在屏幕内，无需找回".to_string(),
            });
        }
        let w = (rect.right - rect.left).max(1);
        let h = (rect.bottom - rect.top).max(1);
        let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        let cx = ((sx - w) / 2).max(0);
        let cy = ((sy - h) / 2).max(0);
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                cx,
                cy,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| format!("移动窗口失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: format!("已把游戏窗口居中移回主屏幕 ({cx}, {cy})"),
        })
    }
}

/// 把游戏窗口切无边框窗口化（`fix_fullscreen`，Windows-only）：
/// 去掉标题栏/边框样式并把窗口铺到主显示器工作区（留任务栏）。
/// 找不到窗口返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn fix_fullscreen() -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        Err("无边框窗口化仅支持 Windows（Win32 窗口操作）".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos,
            SystemParametersInfoW, GWL_STYLE, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
            SWP_FRAMECHANGED, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
            WS_OVERLAPPEDWINDOW,
        };
        let Some(hwnd) = find_game_window() else {
            return Err("未找到游戏窗口（eFootball 未运行或窗口标题不匹配）".to_string());
        };
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
        let new_style = style & !(WS_OVERLAPPEDWINDOW.0 as isize);
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, new_style);
        }
        let mut work = RECT::default();
        let got = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut std::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        let (x, y, w, h) = if got.is_ok() && work.right > work.left && work.bottom > work.top {
            (
                work.left,
                work.top,
                work.right - work.left,
                work.bottom - work.top,
            )
        } else {
            (0, 0, unsafe { GetSystemMetrics(SM_CXSCREEN) }, unsafe {
                GetSystemMetrics(SM_CYSCREEN)
            })
        };
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                x,
                y,
                w,
                h,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            )
        }
        .map_err(|e| format!("调整窗口失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: "已把游戏窗口切为无边框窗口化".to_string(),
        })
    }
}

// ---------------------------------------------------------------------------
// 更新 / 更新日志
// ---------------------------------------------------------------------------


/// 模型包第二阶段：下载文件的 SHA-256 钉死值（仓库实测，2026-12-04）。
/// - OCR fp32 / int8 / 字典：`src/EfootballBot/models/v6/` 实测；
/// - YOLO：`src/EfootballBot/models/yolo/` 实测；
/// - ORT dll：NuGet `Microsoft.ML.OnnxRuntime 1.31.0` 的
///   `runtimes/win-x64/native/onnxruntime.dll`（与仓库 `v2/vendor/` 内
///   vendored 的 dll 同一构建，SHA 一致）；PyPI wheel
///   `onnxruntime-1.31.0-cp312-cp312-win_amd64.whl` 内的 dll 是另一构建，
///   两个都钉，下载源不同时各验各的。
const OCR_FP32_DET_SHA256: &str =
    "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f";
const OCR_FP32_REC_SHA256: &str =
    "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884";
const OCR_INT8_DET_SHA256: &str =
    "ed7beba493ea19d5f2c1cdbc5c8fe282036245783ff71931b4c10411edfe7ed1";
const OCR_INT8_REC_SHA256: &str =
    "f4c20460c54600b370f223a1284cd9313529cfe43af34fc749eb9556a86e5ac0";
const OCR_DICT_SHA256: &str = "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d";
const YOLO_ONNX_SHA256: &str = "d33feb5df7880c9412160d042ade0d22ec2aba95f178f587fbe02a1a74a68336";
const YOLO_CLASSES_SHA256: &str =
    "1b88b2c4b4d39527edcd48d8b85816eaff8db32afe29612d2c3762b8661fa7de";
#[cfg(target_os = "windows")]
const ORT_DLL_SHA256_NUGET: &str =
    "0c42dc4e278f0968fdf9ebf1b1e54a74c657a9942e70803e453c91993451cf4c";
#[cfg(target_os = "windows")]
const ORT_DLL_SHA256_PYPI: &str =
    "aa7737cc5c987286f09f6f12304fa786ea697b11b4ca7ab59a027ff4ce343a9c";
#[cfg(target_os = "windows")]
const ORT_WHEEL_SHA256: &str = "09d56445c1753e66e0912de69d3f0184016ad9a191dcd6925bf5dd570d2bfbe5";
#[cfg(target_os = "windows")]
const ORT_NUPKG_SHA256: &str = "7e35fdb4f5adb62f01e60798e2e5ed05108f5fbbe1cca03fbcc37903cf7c5e3b";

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
/// Release 资产；YOLO → R2 `{base}/models/yolo.zip` → GitHub 同版本资产
/// （**yolo.zip 资产尚未上传到任何 Release，当前一定下不到**——先按惯例拼
/// URL，上传后自动生效）；ORT → PyPI wheel（14.9MB）→ NuGet nupkg（159MB）。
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

fn ensure_model_pack_inner(app: AppHandle, host: &BotHost) -> Result<OkMessage, String> {
    let cfg = host.load_config();
    // 与工作循环同一套解析（exe 旁 / resources / 开发布局依次找）；
    // 旧版只认 `data_dir` 同级 `models`，数据目录兜底到 `%APPDATA%` 后
    // 会指到一个根本不存在的模型目录，误报缺模型。
    // Linux 上没有 `resolve_models_dir`（Windows-only），保留旧口径。
    #[cfg(target_os = "windows")]
    let models_dir =
        crate::bot_host::resolve_models_dir(&cfg.vision_runtime.models_dir, host.data_dir());
    #[cfg(not(target_os = "windows"))]
    let models_dir = if cfg.vision_runtime.models_dir.trim().is_empty() {
        host.data_dir()
            .parent()
            .map(|p| p.join("models"))
            .unwrap_or_else(|| host.data_dir().join("models"))
    } else {
        PathBuf::from(&cfg.vision_runtime.models_dir)
    };
    let yolo = models_dir.join("yolo").join("yolo26n.onnx");
    let yolo_classes = models_dir.join("yolo").join("classes.txt");
    // OCR 完整性：字典 + det/rec 任一一对完整即合格（int8 优先，fp32 兜底；
    // 与 v2-vision `select_ocr_model_paths` 的选型一致）。
    let dict = models_dir.join("v6").join("ppocrv6_small_dict.txt");
    let fp32_det = models_dir.join("v6").join("PP-OCRv6_det_small.onnx");
    let fp32_rec = models_dir.join("v6").join("PP-OCRv6_rec_small.onnx");
    let int8_det = models_dir
        .join("v6")
        .join("int8")
        .join("PP-OCRv6_det_small_int8.onnx");
    let int8_rec = models_dir
        .join("v6")
        .join("int8")
        .join("PP-OCRv6_rec_small_int8.onnx");
    let ocr_complete = dict.is_file()
        && ((int8_det.is_file() && int8_rec.is_file())
            || (fp32_det.is_file() && fp32_rec.is_file()));
    let mut notes: Vec<String> = Vec::new();
    if ocr_complete {
        let flavor = if int8_det.is_file() && int8_rec.is_file() {
            "int8"
        } else {
            "fp32"
        };
        notes.push(format!("OCR 模型包完整（det/rec/字典齐全，{flavor}）"));
    } else {
        // 下载 ppocr-v6.zip（R2 → GitHub 同版本 Release 资产），带进度事件。
        let base = update_base(&cfg);
        let tmp_zip = models_dir.join("ppocr-v6.zip.tmp");
        let _ = fs::create_dir_all(&models_dir);
        download_zip(
            &[
                format!("{base}/models/ppocr-v6.zip"),
                format!(
                    "https://github.com/{}/releases/download/v{}/ppocr-v6.zip",
                    update_repo(&cfg),
                    current_version()
                ),
            ],
            &tmp_zip,
            &app,
            "ppocr-v6.zip",
        )
        .map_err(|e| {
            format!("OCR 模型包下载失败（R2 与 GitHub 均不可达：{e}）；缺失 det/rec/字典")
        })?;
        // 解到临时目录 → 校验必需文件 → 覆盖写入。
        let stage = models_dir.join("ppocr-v6.stage");
        let _ = fs::remove_dir_all(&stage);
        fs::create_dir_all(&stage).map_err(|e| format!("创建暂存目录失败：{e}"))?;
        let extract = extract_zip(&tmp_zip, &stage);
        let _ = fs::remove_file(&tmp_zip);
        extract?;
        let staged = |name: &str| -> Option<PathBuf> {
            let direct = stage.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            // zip 里可能多一层目录：找一层。
            if let Ok(entries) = fs::read_dir(&stage) {
                for entry in entries.flatten() {
                    let p = entry.path().join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        };
        // 恢复缺失文件：zip 里只有 fp32（ppocr-v6.zip 是 C# 侧的包），int8
        // 缺失时靠 fp32 补齐——选型是逐文件回退（int8 在用 int8，不在用 fp32），
        // 所以 fp32 补齐后即合格；将来 zip 里若带 int8 也会优先恢复 int8。
        let mut restored = 0;
        for (want, name, want_sha) in [
            (
                &int8_det,
                "PP-OCRv6_det_small_int8.onnx",
                OCR_INT8_DET_SHA256,
            ),
            (
                &int8_rec,
                "PP-OCRv6_rec_small_int8.onnx",
                OCR_INT8_REC_SHA256,
            ),
            (&fp32_det, "PP-OCRv6_det_small.onnx", OCR_FP32_DET_SHA256),
            (&fp32_rec, "PP-OCRv6_rec_small.onnx", OCR_FP32_REC_SHA256),
            (&dict, "ppocrv6_small_dict.txt", OCR_DICT_SHA256),
        ] {
            if want.is_file() {
                continue;
            }
            let Some(src) = staged(name) else {
                continue;
            };
            // 先验包内文件，校验通过才写入目标位置。
            if let Err(e) = verify_sha256(&src, want_sha, name) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            if let Some(parent) = want.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::copy(&src, want).map_err(|e| format!("写入 {name} 失败：{e}"))?;
            restored += 1;
        }
        let _ = fs::remove_dir_all(&stage);
        let ocr_complete_now = dict.is_file()
            && ((int8_det.is_file() && int8_rec.is_file())
                || (fp32_det.is_file() && fp32_rec.is_file()));
        if !ocr_complete_now {
            return Err("OCR 模型包解压后仍不完整（det/rec/字典缺失），未达可用状态".to_string());
        }
        notes.push(format!("OCR 模型包已下载并恢复 {restored} 个文件"));
    }
    if yolo.is_file() && yolo_classes.is_file() {
        notes.push("YOLO 模型完整（yolo26n.onnx + classes.txt）".to_string());
    } else {
        // YOLO 是训练产物：R2 `{base}/models/yolo.zip` → GitHub 同版本资产。
        // 注意：截至 2026-12-04 没有任何 Release 含 yolo.zip 资产，R2 上也未见，
        // 所以当前这一步一定下不到——先按惯例拼 URL，资产上传后自动生效；
        // 下不到时返回明确错误，不冒充“已恢复”。
        let base = update_base(&cfg);
        let tmp_zip = models_dir.join("yolo.zip.tmp");
        let _ = fs::create_dir_all(&models_dir);
        download_zip(
            &[
                format!("{base}/models/yolo.zip"),
                format!(
                    "https://github.com/{}/releases/download/v{}/yolo.zip",
                    update_repo(&cfg),
                    current_version()
                ),
            ],
            &tmp_zip,
            &app,
            "yolo.zip",
        )
        .map_err(|e| {
            format!(
                "YOLO 模型下载失败（R2 与 GitHub 均不可达：{e}）；\
                 yolo.zip 资产尚未上传到 R2/Release 时会一直失败，\
                 可先从仓库 src/EfootballBot/models/yolo/ 手动复制"
            )
        })?;
        let stage = models_dir.join("yolo.stage");
        let _ = fs::remove_dir_all(&stage);
        fs::create_dir_all(&stage).map_err(|e| format!("创建暂存目录失败：{e}"))?;
        let extract = extract_zip(&tmp_zip, &stage);
        let _ = fs::remove_file(&tmp_zip);
        extract?;
        let staged_yolo = |name: &str| -> Option<PathBuf> {
            let direct = stage.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            if let Ok(entries) = fs::read_dir(&stage) {
                for entry in entries.flatten() {
                    let p = entry.path().join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        };
        let mut restored = 0;
        for (want, name, want_sha) in [
            (&yolo, "yolo26n.onnx", YOLO_ONNX_SHA256),
            (&yolo_classes, "classes.txt", YOLO_CLASSES_SHA256),
        ] {
            if want.is_file() {
                continue;
            }
            let Some(src) = staged_yolo(name) else {
                let _ = fs::remove_dir_all(&stage);
                return Err(format!("yolo.zip 解压后缺少 {name}（包不完整），未写入"));
            };
            if let Err(e) = verify_sha256(&src, want_sha, name) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            if let Some(parent) = want.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::copy(&src, want).map_err(|e| format!("写入 {name} 失败：{e}"))?;
            restored += 1;
        }
        let _ = fs::remove_dir_all(&stage);
        notes.push(format!("YOLO 模型已下载并恢复 {restored} 个文件"));
    }
    // ORT 动态库（仅 Windows）：第二阶段起不再随安装包带 dll，缺失时下载恢复。
    // Linux 用系统/ORT_DYLIB_PATH 的 .so，不走这条。
    #[cfg(target_os = "windows")]
    notes.push(ensure_ort_dll(&app)?);
    Ok(OkMessage {
        ok: true,
        message: notes.join("；"),
    })
}

/// 解压 zip 到目录（Linux 用 `unzip -o`，Windows 用 PowerShell `Expand-Archive`）。
fn extract_zip(zip: &Path, dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
            zip.to_string_lossy().replace('\'', "''"),
            dir.to_string_lossy().replace('\'', "''")
        );
        let mut cmd = Command::new("powershell");
        // powershell.exe 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
        v2_core::hide_console_window(&mut cmd);
        let status = cmd
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("PowerShell 不可用：{e}"))?;
        if !status.success() {
            return Err("Expand-Archive 解压失败".to_string());
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let status = Command::new("unzip")
            .args(["-o", "-q"])
            .arg(zip)
            .arg("-d")
            .arg(dir)
            .status()
            .map_err(|e| format!("unzip 命令不可用：{e}"))?;
        if !status.success() {
            return Err("unzip 解压失败".to_string());
        }
        Ok(())
    }
}

/// 模型包下载进度事件（`model-pack-progress`，前端监听后可显示进度条；
/// v2/ui 暂未接监听，事件契约先行）。`total` 为 None 时总大小未知，
/// 前端应显示不定进度。
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "snake_case")]
pub struct ModelPackProgress {
    pub file: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub done: bool,
    pub message: String,
}

fn emit_progress(app: &AppHandle, p: ModelPackProgress) {
    let _ = app.emit("model-pack-progress", p);
}

/// 带进度下载（进程内 ureq 流式读 + 每 250ms 发 `model-pack-progress`；
/// 总大小未知时 `total=None`）。失败时删掉临时文件，不留半截文件冒充成功。
/// 旧实现是 curl 子进程（`curl -L --max-time 300`）+ 轮询文件大小：
/// Windows 上弹空白控制台窗口且下载期间常驻；总大小还要另发一次
/// `curl -sI` HEAD 请求。现在总大小直接取 GET 响应的 Content-Length，
/// 少一次请求。超时口径不变（整个下载 300s）。
fn download_with_progress(
    url: &str,
    dst: &Path,
    app: &AppHandle,
    file_label: &str,
) -> Result<(), String> {
    emit_progress(
        app,
        ModelPackProgress {
            file: file_label.to_string(),
            downloaded: 0,
            total: None,
            done: false,
            message: format!("开始下载 {file_label}"),
        },
    );
    let total_seen = std::cell::Cell::new(None);
    let result = crate::http_client::http_download(url, dst, 300, |downloaded, total| {
        if total.is_some() {
            total_seen.set(total);
        }
        emit_progress(
            app,
            ModelPackProgress {
                file: file_label.to_string(),
                downloaded,
                total,
                done: false,
                message: format!("正在下载 {file_label}"),
            },
        );
    });
    match result {
        Ok(()) => {
            let downloaded = fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
            emit_progress(
                app,
                ModelPackProgress {
                    file: file_label.to_string(),
                    downloaded,
                    total: total_seen.get(),
                    done: true,
                    message: format!("{file_label} 下载完成"),
                },
            );
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(dst);
            Err(e)
        }
    }
}

/// 依次试多个 URL 下载同一个文件（R2 → GitHub），返回最后一次错误。
fn download_zip(urls: &[String], tmp: &Path, app: &AppHandle, label: &str) -> Result<(), String> {
    let mut last_err = String::new();
    for url in urls {
        match download_with_progress(url, tmp, app, label) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 文件的 SHA-256（小写 hex）。
pub(super) fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = fs::File::open(path).map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 校验文件 SHA-256；不符返回 Err（调用方负责丢弃该文件）。
fn verify_sha256(path: &Path, want: &str, what: &str) -> Result<(), String> {
    let got = sha256_file(path)?;
    if got.eq_ignore_ascii_case(want) {
        Ok(())
    } else {
        Err(format!(
            "{what} SHA-256 不符（期望 {want}，实际 {got}）：可能下载损坏或源被替换，已丢弃"
        ))
    }
}

/// 从 zip 里只解一个成员到 `dst`（ORT 下载用：wheel/nupkg 很大，不整包解；
/// 仅 Windows 调用——ORT 下载是 Windows-only）。
/// Linux 用 `unzip -p`；Windows 用 .NET `ZipFile` 单条目提取（PS 5.1+ 自带）。
#[cfg(target_os = "windows")]
fn extract_zip_member(zip: &Path, member: &str, dst: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.IO.Compression.FileSystem; \
             $z=[System.IO.Compression.ZipFile]::OpenRead('{0}'); \
             $e=$z.Entries | Where-Object {{ $_.FullName -eq '{1}' }} | Select-Object -First 1; \
             if (-not $e) {{ throw 'zip 内没有成员 {1}' }}; \
             [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, '{2}', $true); \
             $z.Dispose()",
            zip.to_string_lossy().replace('\'', "''"),
            member.replace('\'', "''"),
            dst.to_string_lossy().replace('\'', "''"),
        );
        let mut cmd = Command::new("powershell");
        // powershell.exe 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
        v2_core::hide_console_window(&mut cmd);
        let status = cmd
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("PowerShell 不可用：{e}"))?;
        if !status.success() {
            return Err(format!("zip 成员 {member} 解压失败"));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = Command::new("unzip")
            .args(["-p"])
            .arg(zip)
            .arg(member)
            .output()
            .map_err(|e| format!("unzip 命令不可用：{e}"))?;
        if !out.status.success() {
            return Err(format!("zip 成员 {member} 解压失败"));
        }
        fs::write(dst, out.stdout).map_err(|e| format!("写入 {member} 失败：{e}"))
    }
}

/// ORT 动态库自检/下载（仅 Windows，第二阶段）：
/// 已就位（`ORT_DYLIB_PATH` 指向存在的文件，或 exe 旁 / resources/ 下有
/// `onnxruntime.dll`）即返回说明，不下载；
/// 否则先下 PyPI wheel（14.9MB，验 wheel SHA 再验 dll SHA），失败再下
/// NuGet nupkg（159MB，验 nupkg SHA 再验 dll SHA），解出 dll 写到 exe 旁
/// （`setup_ort_dylib` 的第一候选），并立即把 `ORT_DYLIB_PATH` 指过去，
/// 让本次会话后续建 ort 会话直接用上。
/// exe 目录不可写时返回明确错误（请用管理员身份运行或手动复制 dll）。
#[cfg(target_os = "windows")]
fn ensure_ort_dll(app: &AppHandle) -> Result<String, String> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        if Path::new(&p).exists() {
            return Ok("ORT 动态库已就位（ORT_DYLIB_PATH）".to_string());
        }
    }
    let Some(exe) = exe_dir() else {
        return Err("无法定位 exe 目录，ORT 动态库下载无处可放".to_string());
    };
    if exe.join("onnxruntime.dll").is_file()
        || exe.join("resources").join("onnxruntime.dll").is_file()
        || crate::embedded_assets::extracted_dir()
            .is_some_and(|d| d.join("onnxruntime.dll").is_file())
    {
        return Ok("ORT 动态库已就位（onnxruntime.dll）".to_string());
    }
    let dl_dir = std::env::temp_dir().join("efootball-bot-model-pack");
    let _ = fs::create_dir_all(&dl_dir);
    let target = exe.join("onnxruntime.dll");
    // ① PyPI wheel（小）：验 wheel → 解 dll → 验 dll。
    let wheel = dl_dir.join("onnxruntime-1.31.0-cp312-cp312-win_amd64.whl");
    let wheel_url = "https://files.pythonhosted.org/packages/be/ed/b12cea136ccd7b03d924f46b8393faf7ceac21115c0c50e729faa248cf23/onnxruntime-1.31.0-cp312-cp312-win_amd64.whl";
    let wheel_ok = download_with_progress(
        wheel_url,
        &wheel,
        app,
        "onnxruntime-1.31.0-cp312-cp312-win_amd64.whl",
    )
    .and_then(|()| verify_sha256(&wheel, ORT_WHEEL_SHA256, "PyPI wheel"))
    .and_then(|()| {
        let staged = dl_dir.join("onnxruntime.dll.pypi");
        extract_zip_member(&wheel, "onnxruntime/capi/onnxruntime.dll", &staged)
            .and_then(|()| verify_sha256(&staged, ORT_DLL_SHA256_PYPI, "onnxruntime.dll（PyPI）"))
            .and_then(|()| {
                fs::copy(&staged, &target).map_err(|e| {
                    format!("写入 exe 旁 onnxruntime.dll 失败：{e}（安装目录不可写时请用管理员身份运行）")
                })?;
                let _ = fs::remove_file(&staged);
                Ok(())
            })
    });
    match wheel_ok {
        Ok(()) => {
            let _ = fs::remove_file(&wheel);
            std::env::set_var("ORT_DYLIB_PATH", &target);
            Ok("ORT 动态库已下载恢复（onnxruntime.dll 1.31.0，PyPI，SHA-256 已校验）".to_string())
        }
        Err(e) => {
            // ② NuGet nupkg（大，官方源兜底）：验 nupkg → 解 dll → 验 dll。
            let nupkg = dl_dir.join("microsoft.ml.onnxruntime.1.31.0.nupkg");
            let nupkg_url = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.0/microsoft.ml.onnxruntime.1.31.0.nupkg";
            let nupkg_ok = download_with_progress(
                nupkg_url,
                &nupkg,
                app,
                "microsoft.ml.onnxruntime.1.31.0.nupkg",
            )
            .and_then(|()| verify_sha256(&nupkg, ORT_NUPKG_SHA256, "NuGet nupkg"))
            .and_then(|()| {
                let staged = dl_dir.join("onnxruntime.dll.nuget");
                extract_zip_member(&nupkg, "runtimes/win-x64/native/onnxruntime.dll", &staged)
                    .and_then(|()| {
                        verify_sha256(&staged, ORT_DLL_SHA256_NUGET, "onnxruntime.dll（NuGet）")
                    })
                    .and_then(|()| {
                        fs::copy(&staged, &target).map_err(|e| {
                            format!("写入 exe 旁 onnxruntime.dll 失败：{e}（安装目录不可写时请用管理员身份运行）")
                        })?;
                        let _ = fs::remove_file(&staged);
                        Ok(())
                    })
            });
            match nupkg_ok {
                Ok(()) => {
                    let _ = fs::remove_file(&nupkg);
                    std::env::set_var("ORT_DYLIB_PATH", &target);
                    Ok(
                        "ORT 动态库已下载恢复（onnxruntime.dll 1.31.0，NuGet，SHA-256 已校验）"
                            .to_string(),
                    )
                }
                Err(e2) => Err(format!("ORT 动态库下载失败（PyPI：{e}；NuGet：{e2}）")),
            }
        }
    }
}

/// 读 `CHANGELOG.md`（`get_changelog`）：仓库根文件以 Tauri resource
/// 形式打包（`tauri.conf.json` 的 `bundle.resources`，相对 src-tauri 为
/// `../../CHANGELOG.md`），运行时从 `resource_dir` 读；读不到时返回 Err。
/// `version` 为空时取最新一节；`versions` 为全部解析到的版本号。
#[tauri::command(rename_all = "snake_case")]
pub fn get_changelog(app: AppHandle, version: Option<String>) -> Result<Changelog, String> {
    let candidates: Vec<PathBuf> = {
        let mut v = Vec::new();
        if let Ok(dir) = app.path().resource_dir() {
            v.push(dir.join("CHANGELOG.md"));
        }
        if let Some(dir) = crate::embedded_assets::extracted_dir() {
            v.push(dir.join("CHANGELOG.md"));
        }
        if let Some(exe) = exe_dir() {
            v.push(exe.join("..").join("..").join("CHANGELOG.md"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            v.push(cwd.join("..").join("CHANGELOG.md"));
            v.push(cwd.join("CHANGELOG.md"));
        }
        v
    };
    let mut text: Option<String> = None;
    for p in &candidates {
        if let Ok(t) = fs::read_to_string(p) {
            text = Some(t);
            break;
        }
    }
    let Some(text) = text else {
        return Err(
            "读不到 CHANGELOG.md（resource 未打包或路径不对，请检查 tauri.conf.json 的 resources）"
                .to_string(),
        );
    };
    let sections = parse_changelog(&text);
    if sections.is_empty() {
        return Err("CHANGELOG.md 里没有解析到任何版本节".to_string());
    }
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

// ---------------------------------------------------------------------------
// 手柄后端 / 代理 DLL
// ---------------------------------------------------------------------------

/// 手柄后端状态（`pad_backend_status`）：当前后端、代理 DLL 是否已投放、路径。
#[tauri::command(rename_all = "snake_case")]
pub async fn pad_backend_status(app: AppHandle) -> Result<PadBackendStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        pad_backend_status_inner(host.inner(), &app)
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))
}

fn inspect_game_window_mode() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetWindowLongW, IsIconic, GWL_STYLE, WS_CAPTION,
        };
        let Some(hwnd) = find_game_window() else {
            return game_window_minimized().then(|| "窗口已最小化".to_string());
        };
        unsafe {
            if IsIconic(hwnd).as_bool() {
                return Some("窗口已最小化".to_string());
            }
            let mut client = RECT::default();
            if GetClientRect(hwnd, &mut client).is_err() {
                return None;
            }
            let cw = client.right - client.left;
            let ch = client.bottom - client.top;
            if cw <= 0 || ch <= 0 {
                return None;
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if (style & WS_CAPTION.0) != 0 {
                return Some(format!("窗口模式 {cw}×{ch}"));
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let mon_w = mi.rcMonitor.right - mi.rcMonitor.left;
                let mon_h = mi.rcMonitor.bottom - mi.rcMonitor.top;
                if cw >= mon_w && ch >= mon_h {
                    return Some(format!(
                        "无边框 / 全屏 {cw}×{ch}（若为独占全屏请先改窗口模式）"
                    ));
                }
            }
            Some(format!("无边框窗口 {cw}×{ch}"))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn pad_backend_status_inner(host: &BotHost, app: &AppHandle) -> PadBackendStatus {
    let cfg = host.load_config();
    use v2_core::config::PadBackendKind;
    let backend = match cfg.pad.backend {
        PadBackendKind::Vigem => "Vigem".to_string(),
        PadBackendKind::XInputProxy => "XInputProxy".to_string(),
        _ => "Vigem".to_string(),
    };
    let bin = locate_game_bin_dir(host);
    let proxy_path = bin.as_ref().map(|d| d.join(PROXY_DLLS[0]));
    let proxy_installed = proxy_path.as_ref().is_some_and(|p| p.is_file());
    // 不用 unwrap：proxy_installed 与 bin 的关系只存在于代码阅读者脑中，
    // 分支重排即 panic（P2-10）。用 if-let 把“有路径且文件存在 / 有目录但无文件 /
    // 连目录都没有”三态直接写出来。
    // Windows 分支里 `message.push` 改它；Linux 上该分支编译掉，`mut` 看似多余。
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut message = if let Some(p) = proxy_path.as_ref().filter(|p| p.is_file()) {
        format!("代理 DLL 已投放：{}", p.display())
    } else if let Some(b) = bin.as_ref() {
        format!(
            "游戏目录里没有代理 DLL（{} 缺失）",
            b.join(PROXY_DLLS[0]).display()
        )
    } else {
        "未定位到游戏目录，无法确认代理是否已投放".to_string()
    };
    // 打开设置页就把旧 ini 的目标进程名修正掉（旧版写的 eFootball 缺 .exe，
    // 代理恒判“非目标”）。放在这里而不是只在启动门禁里：用户进设置页看
    // 手柄状态时就能修好，少一步“必须先点一次开始”。
    #[cfg(target_os = "windows")]
    if proxy_installed {
        if let Some(bin) = bin.as_ref() {
            if let Some(tip) = ensure_proxy_ini(bin) {
                message.push('\n');
                message.push_str(&tip);
            }
        }
    }
    // G1：4 行状态块（与 C# `MainWindow.Settings.cs` 的 `RefreshPadBackendState`
    // 同款文案；`backend_display` 用 `PadBackendInfo.DisplayName` 的原版展示名）。
    let backend_display = match cfg.pad.backend {
        PadBackendKind::XInputProxy => "进程内代理（不占设备）".to_string(),
        _ => "ViGEmBus 接管".to_string(),
    };
    let program_proxy = {
        #[cfg(target_os = "windows")]
        {
            match proxy_source(PROXY_DLLS[0], Some(app)) {
                Some(_) => "已就绪（随包自带的副本）".to_string(),
                None => "未找到（安装目录与程序目录都没有 xinput1_3.dll）".to_string(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            "仅 Windows 可用".to_string()
        }
    };
    let game_pids = v2_net::socket_map::game_pids();
    let game_running = !game_pids.is_empty();
    let proxy_loaded = {
        #[cfg(target_os = "windows")]
        {
            if backend == "XInputProxy" {
                game_pids
                    .first()
                    .and_then(|&pid| crate::bot_host::probe_proxy_module(pid).0)
            } else {
                None
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    };
    let game_window_mode = if game_running {
        inspect_game_window_mode()
    } else {
        None
    };
    let (proxy_outdated, proxy_outdated_reason) = {
        #[cfg(target_os = "windows")]
        {
            if proxy_installed {
                if let Some(b) = bin.as_ref() {
                    let s13 = proxy_source(PROXY_DLLS[0], Some(app));
                    let s14 = proxy_source(PROXY_DLLS[1], Some(app));
                    check_proxy_outdated(b, s13.as_deref(), s14.as_deref())
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            (false, None)
        }
    };
    PadBackendStatus {
        backend,
        proxy_installed,
        proxy_path: proxy_path.map(|p| p.to_string_lossy().into_owned()),
        message,
        backend_display,
        program_proxy,
        game_running,
        game_dir: bin.map(|d| d.to_string_lossy().into_owned()),
        proxy_outdated,
        proxy_outdated_reason,
        proxy_loaded,
        game_window_mode,
    }
}

#[cfg(any(test, target_os = "windows"))]
static PROXY_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A closed-file transaction in the destination volume. Keep the scratch directory
/// if recovery fails, so the error can name the original files' recovery location.
#[cfg(any(test, target_os = "windows"))]
struct ProxyFileTransaction {
    scratch: PathBuf,
    changes: Vec<(PathBuf, Option<PathBuf>)>,
    retain: bool,
}

#[cfg(any(test, target_os = "windows"))]
impl ProxyFileTransaction {
    fn new(bin: &Path) -> Result<Self, String> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|e| e.to_string())?.as_nanos();
        let scratch = bin.join(format!(".eb-proxy-{}-{nonce}", std::process::id()));
        fs::create_dir(&scratch).map_err(|e| format!("创建代理暂存目录失败：{e}"))?;
        Ok(Self { scratch, changes: vec![], retain: false })
    }

    fn backup_foreign(&mut self, bin: &Path, name: &str, force: bool) -> Result<PathBuf, String> {
        let dst = bin.join(name);
        let mut bak = bin.join(format!("{name}.bak"));
        if proxy_regular_file(&bak)? {
            if !force {
                return Err(format!("{name} 不属于当前代理且已有备份，请从更新弹窗选择备份并覆盖"));
            }
            let suffix = self.scratch.file_name().ok_or("缺少事务编号")?.to_string_lossy();
            bak = bin.join(format!("{name}{suffix}.bak"));
            if proxy_regular_file(&bak)? {
                return Err(format!("备份名称冲突：{}", bak.display()));
            }
        }
        let pending = self.scratch.join(format!("{name}.backup"));
        fs::copy(&dst, &pending).map_err(|e| format!("备份 {name} 失败：{e}"))?;
        verify_sha256(&pending, &sha256_file(&dst)?, name)?;
        self.replace(&bak, Some(&pending))?;
        Ok(bak)
    }

    /// `staged` has already been written/verified. Nothing is written directly
    /// to the destination, and the previous file survives until commit.
    fn replace(&mut self, dst: &Path, staged: Option<&Path>) -> Result<(), String> {
        let old = if proxy_regular_file(dst)? {
            let old = self.scratch.join(format!("previous-{}", self.changes.len()));
            fs::rename(dst, &old).map_err(|e| format!("移动原文件 {} 失败：{e}", dst.display()))?;
            Some(old)
        } else {
            None
        };
        self.changes.push((dst.to_path_buf(), old));
        if let Some(staged) = staged {
            fs::rename(staged, dst).map_err(|e| format!("写入 {} 失败：{e}", dst.display()))?;
        }
        Ok(())
    }

    fn finish(mut self, result: Result<(), String>) -> Result<(), String> {
        let Err(error) = result else { return Ok(()) };
        let mut failures = Vec::new();
        for (dst, old) in self.changes.iter().rev() {
            let restored = (|| -> Result<(), String> {
                if proxy_regular_file(dst)? {
                    fs::remove_file(dst).map_err(|e| e.to_string())?;
                }
                if let Some(old) = old {
                    fs::rename(old, dst).map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            if let Err(err) = restored {
                failures.push(format!("{}: {err}", dst.display()));
            }
        }
        if failures.is_empty() {
            Err(format!("{error}；未完成的代理操作已回滚"))
        } else {
            self.retain = true;
            Err(format!("{error}；部分文件无法回滚：{}；请保留恢复目录 {}", failures.join("；"), self.scratch.display()))
        }
    }
}

#[cfg(any(test, target_os = "windows"))]
impl Drop for ProxyFileTransaction {
    fn drop(&mut self) {
        if !self.retain {
            let _ = fs::remove_dir_all(&self.scratch);
        }
    }
}

#[cfg(any(test, target_os = "windows"))]
fn proxy_regular_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(format!("不是普通文件，未修改：{}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("检查 {} 失败：{e}", path.display())),
    }
}

#[cfg(any(test, target_os = "windows"))]
fn proxy_owned(path: &Path, receipt: &Path, bundled: Option<&Path>) -> Result<bool, String> {
    if !proxy_regular_file(path)? {
        return Ok(false);
    }
    let actual = sha256_file(path)?;
    if proxy_regular_file(receipt)? {
        let expected = fs::read(receipt).map_err(|e| format!("读取代理安装记录失败：{e}"))?;
        // Invalid bytes cannot establish ownership. The forced installer backs
        // this file up, while removal still requires proof of ownership.
        return Ok(std::str::from_utf8(&expected).is_ok_and(|s| s.trim() == actual));
    }
    // Compatibility: an older install without an ownership record is accepted
    // only if its bytes exactly match the current packaged proxy.
    Ok(bundled.and_then(|src| sha256_file(src).ok()).is_some_and(|digest| digest == actual))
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

fn proxy_install_inner(
    host: &BotHost,
    app: &AppHandle,
    game_dir: Option<&str>,
    force_backup: bool,
) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app, game_dir, force_backup);
        Err("投放代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let src13 = proxy_source(PROXY_DLLS[0], Some(app)).ok_or(
            "找不到可投放的代理 DLL：安装目录里没有 xinput1_3.dll。\
这通常意味着安装包不完整（resources 未解出），请重新安装；\
临时可用：把 C# 版程序目录下的 xinput1_3.dll / xinput1_4.dll 复制到本程序目录"
                .to_string(),
        )?;
        let src14 = proxy_source(PROXY_DLLS[1], Some(app));
        let bin = match game_dir {
            Some(dir) => {
                let dir = PathBuf::from(dir);
                if dir.join(GAME_EXE).is_file() {
                    dir
                } else if let Some(found) = find_game_exe_near(&dir) {
                    // parent() 只对根路径返回 None，实测到不了，但不要 unwrap。
                    found.parent().map(|p| p.to_path_buf()).ok_or_else(|| {
                        format!("定位到游戏 exe（{}）但无法取其父目录", found.display())
                    })?
                } else {
                    return Err(format!(
"指定目录里找不到 {GAME_EXE}（要选 Binaries\\Win64 本身或游戏根目录）：{dir}",
dir = dir.display()
));
                }
            }
            None => locate_game_bin_dir(host).ok_or(
                "未定位到游戏目录：请先启动一次游戏，或用 game_dir 手动指定 Binaries\\Win64 目录"
                    .to_string(),
            )?,
        };
        // xinput1_4 缺源时旧代码直接跳过、成功文案只字不提：只读
        // xinput1_4.dll 的启动方式下代理根本不生效，排查会被“已投放”带偏（P2-30）。
        let missing14 = src14.is_none();
        let mut sources = vec![(src13, PROXY_DLLS[0])];
        if let Some(s14) = src14 {
            sources.push((s14, PROXY_DLLS[1]));
        }
        let _guard = PROXY_FILE_LOCK.lock().map_err(|_| "代理文件锁异常")?;
        let mut txn = ProxyFileTransaction::new(&bin)?;
        let result = (|| -> Result<(), String> {
            for (src, name) in sources {
                let dst = bin.join(name);
                let receipt = bin.join(format!("{name}.eb-installed"));
                let staged = txn.scratch.join(name);
                fs::copy(&src, &staged).map_err(|e| format!("暂存 {name} 失败：{e}"))?;
                let digest = sha256_file(&src)?;
                verify_sha256(&staged, &digest, name)?;
                let owned_or_legacy =
                    proxy_owned(&dst, &receipt, Some(&src))? || is_legacy_own_proxy_dll(&dst);
                if proxy_regular_file(&dst)? && !owned_or_legacy {
                    txn.backup_foreign(&bin, name, force_backup)?;
                }
                let pending_receipt = txn.scratch.join(format!("{name}.receipt"));
                fs::write(&pending_receipt, digest).map_err(|e| format!("暂存代理安装记录失败：{e}"))?;
                txn.replace(&dst, Some(&staged))?;
                txn.replace(&receipt, Some(&pending_receipt))?;
            }
            let ini_path = bin.join(PROXY_INI);
            if !proxy_regular_file(&ini_path)? {
                let ini = format!(
                    "[proxy]\nTargetProcess={PROXY_TARGET_PROCESS}\nTargetId=1\nSharedName={PAD_SHARED_NAME}\nEnable=1\nLog=1\nCounterHook=1\nHeartbeatTimeoutMs=1500\n"
                );
                let staged = txn.scratch.join(PROXY_INI);
                fs::write(&staged, ini).map_err(|e| format!("暂存 {PROXY_INI} 失败：{e}"))?;
                txn.replace(&ini_path, Some(&staged))?;
            }
            Ok(())
        })();
        txn.finish(result)?;
        Ok(OkMessage {
            ok: true,
            message: format!(
                "已投放到游戏目录：{}（请完全退出游戏后重新启动）{}",
                bin.display(),
                if missing14 {
                    "；注意：未找到 xinput1_4.dll 源，只投放了 xinput1_3.dll——只读 xinput1_4.dll 的启动方式下代理不会生效，请补齐安装包/程序目录里的 xinput1_4.dll 后重新投放"
                } else {
                    ""
                }
            ),
        })
    }
}

/// 安装 ViGEmBus 驱动（P2-6：`v2-input::vigem::install_driver` 的 Tauri 接线）。
/// 安装包随包提供（仓库 `assets/ViGEmBusSetup.exe` → build.rs 暂存 →
/// `tauri.conf.json` resources）；调用前先按 `VIGEM_INSTALLER_SHA256` 校验
/// （`install_driver` 的文档要求调用方先校验，`v2-input` 自身无 sha2 依赖）。
/// 安装器需管理员授权时弹一次 UAC（由安装器自身提权），本进程不必提权；
/// 最长等 5 分钟（命令是同步阻塞调用，跑在 Tauri 的阻塞线程池上，UI 侧应转圈等待）。
/// 安装日志写 `data/tmp/vigembus_install.log`（C# `DriverInstaller` 同款位置）。
#[tauri::command(rename_all = "snake_case")]
pub async fn vigem_install_driver(app: AppHandle) -> Result<OkMessage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        vigem_install_driver_inner(host.inner(), &app)
    })
    .await
    .map_err(|e| format!("后台任务失败：{e}"))?
}

fn vigem_install_driver_inner(host: &BotHost, app: &AppHandle) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app);
        Err("安装 ViGEmBus 驱动仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use v2_input::vigem::{install_driver, DriverInstallResult, VIGEM_INSTALLER_SHA256};
        let payload = proxy_source("ViGEmBusSetup.exe", Some(app)).ok_or(
            "找不到 ViGEmBus 安装包：安装目录里没有 ViGEmBusSetup.exe。\
这通常意味着安装包不完整（resources 未解出），请重新安装；\
临时可用：从 https://github.com/nefarius/ViGEmBus/releases 下载安装包放到本程序目录"
                .to_string(),
        )?;
        verify_sha256(&payload, VIGEM_INSTALLER_SHA256, "ViGEmBusSetup.exe")?;
        let log_path = host.data_dir().join("tmp").join("vigembus_install.log");
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let result = install_driver(&payload, &log_path, &|msg| {
            eprintln!("[vigem-install] {msg}");
        });
        match result {
            DriverInstallResult::Failed(reason) => {
                Err(format!("ViGEmBus 驱动安装失败：{reason}"))
            }
            other => Ok(OkMessage {
                ok: true,
                message: other.message(),
            }),
        }
    }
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

fn proxy_remove_inner(host: &BotHost, app: &AppHandle) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app);
        Err("撤回代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(bin) = locate_game_bin_dir(host) else {
            return Err("未定位到游戏目录：请先启动一次游戏".to_string());
        };
        let _guard = PROXY_FILE_LOCK.lock().map_err(|_| "代理文件锁异常")?;
        let mut removed = Vec::new();
        let mut retained = Vec::new();
        let mut txn = ProxyFileTransaction::new(&bin)?;
        let result = (|| -> Result<(), String> {
            for name in PROXY_DLLS {
                let dst = bin.join(name);
                let bak = bin.join(format!("{name}.bak"));
                let receipt = bin.join(format!("{name}.eb-installed"));
                let source = proxy_source(name, Some(app));
                if !proxy_owned(&dst, &receipt, source.as_deref())? && !is_legacy_own_proxy_dll(&dst) {
                    if proxy_regular_file(&dst)? {
                        retained.push(name);
                    }
                    continue;
                }
                let pending_restore = if proxy_regular_file(&bak)? && !is_own_proxy_dll(&bak) {
                    let staged = txn.scratch.join(format!("{name}.restore"));
                    fs::copy(&bak, &staged).map_err(|e| format!("暂存 {name} 原始备份失败：{e}"))?;
                    verify_sha256(&staged, &sha256_file(&bak)?, name)?;
                    Some(staged)
                } else {
                    None
                };
                txn.replace(&dst, pending_restore.as_deref())?;
                if pending_restore.is_some() {
                    txn.replace(&bak, None)?;
                }
                txn.replace(&receipt, None)?;
                removed.push(name);
            }
            Ok(())
        })();
        txn.finish(result)?;
        // INI and log may have predated this installation; leave them intact.
        let retained_note = if retained.is_empty() { String::new() } else {
            format!("；未动无法确认归属的 {}", retained.join("、"))
        };
        if removed.is_empty() {
            Ok(OkMessage {
                ok: false,
                message: format!("没有可确认由本程序投放的代理 DLL{retained_note}"),
            })
        } else {
            Ok(OkMessage {
                ok: true,
                message: format!("已撤回代理：{}（{}）{retained_note}", removed.join("、"), bin.display()),
            })
        }
    }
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

// ---------------------------------------------------------------------------
// 反馈包 / 诊断包 / 日志文件
// ---------------------------------------------------------------------------

/// 报告目录：`data/reports/<stem>-<yyyymmdd-HHMMSS>/`。
fn report_dir(host: &BotHost, stem: &str) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S-%f");
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let root = host.data_dir().join("reports");
    fs::create_dir_all(&root).map_err(|e| format!("创建报告目录失败：{e}"))?;
    let dir = root.join(format!("{stem}-{ts}-{sequence}"));
    fs::create_dir(&dir).map_err(|e| format!("创建报告目录失败：{e}"))?;
    Ok(dir)
}

/// 反馈/诊断 ZIP 总体积上限（12 MB）：优先保留文本与 JSON 证据，超限时跳过多余旧截图/旧日志。
const MAX_FEEDBACK_ZIP_BYTES: u64 = 12 * 1024 * 1024;

/// 将报告文件流式写入 ZIP，返回归档的文件数。
fn zip_files(files: &[PathBuf], out: &Path) -> Result<usize, String> {
    if files.is_empty() {
        return Err("没有可打包的文件".to_string());
    }
    let output = fs::File::create_new(out).map_err(|e| format!("创建诊断 ZIP 失败：{e}"))?;
    let result = (|| -> Result<usize, String> {
        let mut archive = zip::ZipWriter::new(output);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        // 优先打包小文件（文字/JSON），再打包截图，确保核心证据不因体积上限被裁剪。
        let mut ordered: Vec<&PathBuf> = files.iter().collect();
        ordered.sort_by_key(|p| {
            let is_png = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
            (is_png, p.metadata().map(|m| m.len()).unwrap_or(0))
        });
        let mut added = 0usize;
        let mut total_raw = 0u64;
        for path in ordered {
            let name = path.file_name().ok_or("诊断文件缺少文件名")?.to_string_lossy();
            let size = path.metadata().map(|m| m.len()).unwrap_or(0);
            if added > 0 && total_raw.saturating_add(size) > MAX_FEEDBACK_ZIP_BYTES {
                continue;
            }
            let mut file = fs::File::open(path).map_err(|e| format!("读取 {name} 失败：{e}"))?;
            archive.start_file(name.as_ref(), options).map_err(|e| e.to_string())?;
            let copied = std::io::copy(&mut file, &mut archive).map_err(|e| e.to_string())?;
            total_raw = total_raw.saturating_add(copied);
            added += 1;
        }
        archive.finish().map_err(|e| e.to_string())?;
        Ok(added)
    })();
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

/// 写一份文本报告文件（失败返回 Err）。
fn write_text(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("写 {} 失败：{e}", path.display()))
}

/// 环境信息（诊断包用）：系统、版本、时间。
fn env_info() -> String {
    format!(
        "efootball-bot v2 {}\nOS: {}\n时间: {}\n",
        current_version(),
        std::env::consts::OS,
        chrono::Local::now().to_rfc3339()
    )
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

fn manual_stop_report_inner(host: &BotHost, note: Option<String>, include_screenshot: bool) -> Result<ManualStopReport, String> {
    let mut snapshot = feedback::Snapshot::capture(host);
    host.stop();
    let dir = report_dir(host, "manual-stop")?;
    struct ReportStage(PathBuf);
    impl Drop for ReportStage {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _stage = ReportStage(dir.clone());
    let redactor = diagnostics::Redactor::new(&host.config_json());
    let mut files: Vec<PathBuf> = Vec::new();
    let screenshot_count = snapshot.attach_images(&dir, &redactor, &mut files, include_screenshot)?;
    let has_screenshot = screenshot_count > 0;
    let summary = snapshot.write(&dir, &redactor, &mut files, "手动停止前", has_screenshot, note.as_deref())?;
    let note_path = dir.join("note.txt");
    write_text(&note_path, &redactor.text(note.as_deref().unwrap_or("（无备注）")))?;
    files.push(note_path);
    let env_path = dir.join("env.txt");
    write_text(&env_path, &env_info())?;
    files.push(env_path);
    let zip_path = dir.with_extension("zip");
    zip_files(&files, &zip_path)?;
    let message = if has_screenshot {
        format!("已停止并生成反馈包，附 {screenshot_count} 张游戏预览图。")
    } else if !include_screenshot {
        "已停止并生成反馈包（未选择附图）".to_string()
    } else {
        "已停止并生成反馈包；没有可用的预览截图".to_string()
    };
    Ok(ManualStopReport {
        summary,
        shot_path: String::new(),
        has_screenshot,
        zip_path: zip_path.to_string_lossy().into_owned(),
        message,
    })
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

pub(crate) fn generate_diag_report_inner(host: &BotHost, note: Option<String>) -> Result<DiagReport, String> {
    generate_local_report(host, note, false)
}

fn generate_local_report(host: &BotHost, note: Option<String>, include: bool) -> Result<DiagReport, String> {
    let dir = report_dir(host, "diag")?;
    let zip_path = dir.with_extension("zip");
    let result = write_diag_report(host, note, &dir, &zip_path, include);
    let _ = fs::remove_dir_all(&dir);
    // zip_files exclusively creates and cleans its own output. A collision
    // must never delete a pre-existing feedback package.
    result
}

fn write_diag_report(
    host: &BotHost,
    note: Option<String>,
    dir: &Path,
    zip_path: &Path,
    include: bool,
) -> Result<DiagReport, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let config = host.config_json();
    let redactor = diagnostics::Redactor::new(&config);
    let mut snapshot = feedback::Snapshot::capture(host);
    let screenshot_count = snapshot.attach_images(dir, &redactor, &mut files, include)?;
    let summary = snapshot.write(dir, &redactor, &mut files, "普通诊断", screenshot_count > 0, note.as_deref())?;
    let env_path = dir.join("env.txt");
    let mut env = env_info();
    if let Some(n) = note.as_deref() {
        env.push_str(&format!("备注: {n}\n"));
    }
    env.push_str(&diagnostics::windows_summary());
    write_text(&env_path, &redactor.text(&env))?;
    files.push(env_path);

    let cfg_path = dir.join("config.json");
    let config = serde_json::to_string_pretty(&redactor.config(config))
        .map_err(|err| format!("序列化诊断配置失败：{err}"))?;
    write_text(&cfg_path, &config)?;
    files.push(cfg_path);
    // 只导出近期应用日志的有限尾部，不复制统计、服务器表、其他日志或转储。
    files.extend(diagnostics::export_recent_logs(&host.logs_dir(), dir, &redactor));
    let count = zip_files(&files, zip_path)?;
    Ok(DiagReport {
        summary,
        zip_path: zip_path.to_string_lossy().into_owned(),
        file_count: count,
        screenshot_count,
        screenshot_requested: include,
    })
}

fn write_navigation_report(
    history: &[v2_bot::engine::NavigationEvent],
    dir: &Path,
    redactor: &diagnostics::Redactor,
) -> Result<PathBuf, String> {
    let navigation = serde_json::to_value(history)
        .map_err(|err| format!("序列化导航记录失败：{err}"))?;
    let path = dir.join("navigation.json");
    let text = serde_json::to_string_pretty(&redactor.config(navigation))
        .map_err(|err| format!("序列化导航记录失败：{err}"))?;
    write_text(&path, &text)?;
    Ok(path)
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

/// 校验 `path` 在日志目录内（拒绝目录穿越），返回规范化后的绝对路径。
fn resolve_log_path(host: &BotHost, path: &str) -> Result<PathBuf, String> {
    let logs_dir = host.logs_dir();
    let base = logs_dir
        .canonicalize()
        .map_err(|_| "日志目录不存在".to_string())?;
    let p = Path::new(path);
    let canon = p
        .canonicalize()
        .map_err(|_| format!("日志文件不存在：{path}"))?;
    if !canon.starts_with(&base) {
        return Err("拒绝访问日志目录外的文件".to_string());
    }
    if !canon.is_file() {
        return Err(format!("不是文件：{path}"));
    }
    Ok(canon)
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

/// 从文件尾部倒着读 `limit` 行，不把整份日志载进内存。
///
/// 之前是 `read_to_string` 全量读再切尾——单段上限 32MB，等于每次打开
/// 日志页都分配 32MB；开着日志页轮询时更明显（文件越大越慢）。
/// 现在按 64KB 块从尾部堆叠，够行数就停；读到文件头才从第一行开始，
/// 否则丢弃可能被截断的首行（UTF-8 多字节字符也不会有半个字上屏）。
fn read_tail_lines(path: &Path, limit: usize) -> std::io::Result<Vec<String>> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let mut f = fs::File::open(path)?;
    let mut pos = f.metadata()?.len();
    let mut buf: Vec<u8> = Vec::new();
    // 多读一行：判断是否从中间截断时要用到行数。
    let want_newlines = limit + 1;
    const CHUNK: u64 = 64 * 1024;
    // 单行超长（日志里有超长 JSON 行）时的兜底：最多读 8MB 尾部。
    const MAX_TAIL: usize = 8 * 1024 * 1024;
    while pos > 0 && buf.len() < MAX_TAIL {
        if buf.iter().filter(|b| **b == b'\n').count() >= want_newlines {
            break;
        }
        let read = CHUNK.min(pos);
        pos -= read;
        f.seek(SeekFrom::Start(pos))?;
        let mut tmp = vec![0u8; read as usize];
        f.read_exact(&mut tmp)?;
        tmp.extend_from_slice(&buf);
        buf = tmp;
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    // 没读到文件头：首行可能是半行（含半个 UTF-8 字符），直接丢掉。
    if pos > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let n = lines.len();
    let start = n.saturating_sub(limit);
    Ok(lines[start..].to_vec())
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
mod tests {
    use super::updates::{extract_update_zip, parse_r2_manifest, pick_v2_release};
    use super::*;

    #[test]
    fn compare_versions_orders_numerically() {
        assert_eq!(compare_versions("1.2.5", "1.2.4"), 1);
        assert_eq!(compare_versions("1.2.4", "1.2.5"), -1);
        assert_eq!(compare_versions("v2.0.0", "2.0.0"), 0);
        assert_eq!(compare_versions("2.0.0", "1.2.5"), 1);
        assert_eq!(compare_versions("1.10.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.2", "1.2.0"), 0);
        assert_eq!(compare_versions("2.0.0-alpha.3", "2.0.0-alpha.2"), 1);
        assert_eq!(compare_versions("2.0.0", "2.0.0-alpha.3"), 1);
        assert_eq!(compare_versions("2.0.0-alpha.10", "2.0.0-alpha.2"), 1);
    }

    /// 尾部倒读：行数够不多读、不够就整份、首行被截断要丢掉。
    #[test]
    fn read_tail_lines_returns_last_n_lines() {
        let dir = std::env::temp_dir().join(format!("eb-tail-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("t.log");

        // 1) 行数少于 limit：全给。
        fs::write(&path, "a\nb\nc\n").unwrap();
        assert_eq!(read_tail_lines(&path, 10).unwrap(), vec!["a", "b", "c"]);

        // 2) 行数多于 limit：只给最后 limit 行。
        let many: String = (0..500).map(|i| format!("line{i}\n")).collect();
        fs::write(&path, many).unwrap();
        let got = read_tail_lines(&path, 3).unwrap();
        assert_eq!(got, vec!["line497", "line498", "line499"]);

        // 3) 超长内容（跨多个 64KB 块）也能对上；首行不能是半行。
        let long: String = (0..2000)
            .map(|i| format!("{i:04}-{}\n", "x".repeat(60)))
            .collect();
        fs::write(&path, long).unwrap();
        let got = read_tail_lines(&path, 2).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[1].starts_with("1999-"), "最后一行要对：{}", got[1]);
        assert!(got[0].starts_with("1998-"), "倒数第二行要对：{}", got[0]);

        // 4) 空文件：返回空，不 panic。
        fs::write(&path, "").unwrap();
        assert!(read_tail_lines(&path, 5).unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_changelog_sections() {
        let text = "# 更新日志\n\n## v1.2.5 - 2026-12-04\n\n- 修了 xinput\n\n## v1.2.4\n\n- 旧版\n";
        let sections = parse_changelog(text);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].0, "1.2.5");
        assert!(sections[0].1.contains("修了 xinput"));
        assert_eq!(sections[1].0, "1.2.4");
    }

    #[test]
    fn proxy_marker_detects_ascii_and_utf16() {
        // UTF-16LE 形式的标记（C 侧宽字符串）：ASCII 搜不到，必须认 UTF-16（P2-1）。
        let marker_utf16: Vec<u8> = "xinput_proxy.ini"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut buf = b"MZ....".to_vec();
        buf.extend_from_slice(&marker_utf16);
        buf.extend_from_slice(b"....");
        assert!(
            bytes_contain_proxy_marker(&buf),
            "只含 UTF-16 标记的 DLL 也是自家代理"
        );
        // ASCII 标记仍认。
        assert!(bytes_contain_proxy_marker(b"xx xinput_proxy.ini yy"));
        // 两种都没有 → 不是自家代理。
        assert!(!bytes_contain_proxy_marker(b"MZ stock dll bytes"));
        assert!(!bytes_contain_proxy_marker(b""));
        // 形似但不完整（缺最后一个字节）不认。
        assert!(!bytes_contain_proxy_marker(
            &marker_utf16[..marker_utf16.len() - 1]
        ));
    }

    #[test]
    fn parse_vdf_path_line_unescapes() {
        assert_eq!(
            parse_vdf_path_line(r#"		"path"		"D:\\SteamLibrary""#).as_deref(),
            Some("D:\\SteamLibrary")
        );
        assert_eq!(parse_vdf_path_line(r#""content" "x""#), None);
        assert_eq!(parse_vdf_path_line("not a path line"), None);
    }

    #[test]
    fn open_url_rejects_non_http() {
        assert!(open_url("file:///etc/passwd".to_string()).is_err());
        assert!(open_url("steam://rungameid/1665460".to_string()).is_err());
        assert!(open_url("javascript:alert(1)".to_string()).is_err());
    }

    #[test]
    fn r2_manifest_and_v2_release_filter() {
        // R2 清单解析（含 size / sha256；缺失时为 None）。
        let (v, f, size, sha256) = parse_r2_manifest(
            r#"{"file":"EfootballBot-2.0.1.exe","version":"2.0.1","size":123,"sha256":"abc"}"#,
        )
        .unwrap();
        assert_eq!(v, "2.0.1");
        assert_eq!(f, "EfootballBot-2.0.1.exe");
        assert_eq!(size, Some(123));
        assert_eq!(sha256.as_deref(), Some("abc"));
        let (_, _, size2, sha2) =
            parse_r2_manifest(r#"{"file":"x.exe","version":"2.0.2"}"#).unwrap();
        assert_eq!(size2, None);
        assert_eq!(sha2, None);
        assert!(parse_r2_manifest(r#"{"version":""}"#).is_none());
        assert!(parse_r2_manifest("not json").is_none());
        // GitHub 列表：1.x tag 跳过，v2.* 取最新（列表按发布时间倒序）。
        let list = serde_json::json!([
            {"tag_name": "v1.2.5", "prerelease": false, "body": "old", "html_url": "u1"},
            {"tag_name": "v2.1.0", "prerelease": true, "body": "pre", "html_url": "u2"},
            {"tag_name": "v2.0.1", "prerelease": false, "body": "new", "html_url": "u3"}
        ]);
        let picked = pick_v2_release(&list, false).unwrap();
        assert_eq!(picked.0, "2.0.1");
        assert_eq!(picked.1, "new");
        assert!(!picked.3);
        // 勾选 pre-release 时取 v2.1.0。
        assert_eq!(pick_v2_release(&list, true).unwrap().0, "2.1.0");
        // 全是 1.x 时返回 None（调用方报“v2 线暂无发布”）。
        let only1x = serde_json::json!([
            {"tag_name": "v1.2.5", "prerelease": false, "body": "old", "html_url": "u1"}
        ]);
        assert!(pick_v2_release(&only1x, false).is_none());
    }

    #[test]
    fn update_zip_extract_finds_exe() {
        use std::io::Write;
        // B1：zip 解包 + 找 exe（离线；根目录优先，下一级兜底；`..` 穿越被拒）。
        let base = std::env::temp_dir().join(format!(
            "efootball-bot-update-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&base).unwrap();
        let zip_path = base.join("update.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("nested/efootball-bot.exe", opts).unwrap();
            w.write_all(b"MZ-fake").unwrap();
            w.start_file("../escape.txt", opts).unwrap();
            w.write_all(b"nope").unwrap();
            w.finish().unwrap();
        }
        let dest = base.join("extracted");
        let found = extract_update_zip(&zip_path, &dest).unwrap();
        assert_eq!(found.file_name().unwrap(), "efootball-bot.exe");
        assert!(!dest.join("escape.txt").exists());
        assert!(!base.join("escape.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ordinary_report_excludes_cached_pixels_and_protects_existing_zip() {
        let root = std::env::temp_dir().join(format!(
            "diag-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let preview = crate::frame_ring::LatestFrame::new(
            vec![12, 34, 56], 1, 1, false, std::time::SystemTime::now(),
        );
        let host = BotHost::with_report_test_frame(root.clone(), Some(std::sync::Arc::new(preview)));
        let report = generate_diag_report_inner(&host, Some("local-only".into())).unwrap();
        assert!(!report.summary.contains("local-only"));
        let zip = PathBuf::from(report.zip_path);
        let original = fs::read(&zip).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&original)).unwrap();
        assert_eq!(report.file_count, archive.len());
        for name in ["00-start-here.txt", "timeline.json", "navigation.json", "config.json", "env.txt"] {
            assert!(archive.by_name(name).is_ok(), "{name}");
        }
        assert!(archive.by_name("screenshot.png").is_err());
        assert_eq!(report.screenshot_count, 0);
        let local = generate_local_report(&host, None, true).unwrap();
        assert_eq!(local.screenshot_count, 1);
        let mut with_image = zip::ZipArchive::new(fs::File::open(local.zip_path).unwrap()).unwrap();
        assert!(with_image.by_name("screenshot.png").is_ok());
        let timeline: serde_json::Value =
            serde_json::from_reader(with_image.by_name("timeline.json").unwrap()).unwrap();
        assert_eq!(timeline["has_screenshot"], true);
        assert!(timeline["events"].as_array().unwrap().iter().any(|e| e["type"] == "preview_image"));
        drop(with_image);
        assert!(zip_files(std::slice::from_ref(&zip), &zip).is_err());
        assert_eq!(fs::read(&zip).unwrap(), original);
        drop(host);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn manual_stop_report_writes_cached_png_and_handles_no_frame() {
        use std::io::Read;
        use std::sync::Arc;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir()
            .join(format!("v2-stop-report-{}-{stamp}", std::process::id()));
        let frame = Arc::new(crate::frame_ring::LatestFrame::new(
            vec![12, 34, 56], 1, 1, false, std::time::SystemTime::now(),
        ));
        let expected = frame.png().unwrap().to_vec();

        for (label, shot, include) in [
            ("with-frame", Some(frame.clone()), true),
            ("opt-out", Some(frame), false),
            ("no-frame", None, true),
        ] {
            let path = base.join(label);
            let has_shot = include && shot.is_some();
            let host = BotHost::with_report_test_frame(path, shot);
            let report = manual_stop_report_inner(&host, Some("private-note".to_string()), include).unwrap();
            let mut archive = zip::ZipArchive::new(fs::File::open(report.zip_path).unwrap())
                .unwrap();
            assert!(report.shot_path.is_empty());
            assert!(!report.summary.contains("private-note"));
            assert!(report.summary.contains("手动停止前"));
            let mut guide = String::new();
            archive.by_name("00-start-here.txt").unwrap().read_to_string(&mut guide).unwrap();
            assert!(guide.contains("private-note"));
            assert!(guide.contains(&report.summary));
            assert!(archive.by_name("stall-summary.txt").is_ok());
            let timeline: serde_json::Value =
                serde_json::from_reader(archive.by_name("timeline.json").unwrap()).unwrap();
            assert_eq!(timeline["has_screenshot"], has_shot);
            assert!(timeline["events"].is_array());
            assert_eq!(has_shot, report.has_screenshot);
            let evidence: serde_json::Value =
                serde_json::from_reader(archive.by_name("evidence.json").unwrap()).unwrap();
            assert_eq!(evidence["screenshot_log_pairing_verified"], false);
            assert!(evidence["logs_read_at"].as_str().is_some());
            assert!(evidence["exported_at"].as_str().is_some());
            if has_shot {
                assert_eq!(evidence["screenshot"]["source"], "cached_preview");
                assert!(evidence["screenshot"]["preview_frame_at"].as_str().is_some());
            } else {
                assert!(evidence["screenshot"].is_null());
            }
            for name in ["runtime-log.txt", "navigation.json", "note.txt", "env.txt"] {
                assert!(archive.by_name(name).is_ok(), "{name}");
            }
            if has_shot {
                let mut bytes = Vec::new();
                archive.by_name("screenshot.png").unwrap().read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, expected);
            } else {
                assert!(archive.by_name("screenshot.png").is_err());
            }
        }

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn open_path_missing_errors() {
        assert!(open_path("/definitely/not/here-12345".to_string(), false).is_err());
    }

    #[test]
    fn normalize_explorer_path_replaces_forward_slashes() {
        assert_eq!(
            normalize_explorer_path("C:/Users/demo/data/captures"),
            r"C:\Users\demo\data\captures"
        );
    }

    #[test]
    fn decode_reg_sz_truncates_at_nul_and_rejects_empty() {
        // "C:\Steam" + NUL + 垃圾尾巴 → 截断到 NUL，取到路径。
        let units: Vec<u16> = "C:\\Steam"
            .encode_utf16()
            .chain([0, 'x' as u16, 'y' as u16])
            .collect();
        assert_eq!(decode_reg_sz(&units).as_deref(), Some("C:\\Steam"));
        // 无 NUL 也能解；全空 / 只有空白 → None。
        let plain: Vec<u16> = "D:\\Lib".encode_utf16().collect();
        assert_eq!(decode_reg_sz(&plain).as_deref(), Some("D:\\Lib"));
        assert_eq!(decode_reg_sz(&[0u16; 4]), None);
        assert_eq!(decode_reg_sz(&[]), None);
        let blank: Vec<u16> = "  ".encode_utf16().collect();
        assert_eq!(decode_reg_sz(&blank), None);
    }

    #[test]
    fn game_not_found_note_distinguishes_installed_from_missing() {
        assert_eq!(
            game_not_found_note(false, false),
            "未定位到游戏本体（eFootball.exe）"
        );
        assert_eq!(
            game_not_found_note(true, false),
            "游戏已安装（eFootball.exe 已定位）但未找到运行中的游戏窗口（游戏可能未启动）"
        );
        // 最小化优先于“已安装”：窗口在，只是缩起来了。
        assert_eq!(
            game_not_found_note(true, true),
            "游戏窗口已最小化，请先还原窗口"
        );
        assert_eq!(
            game_not_found_note(false, true),
            "游戏窗口已最小化，请先还原窗口"
        );
    }

    #[test]
    fn readiness_dto_is_snake_case() {
        let host = BotHost::new();
        let r = readiness_cached(&host, None, Instant::now(), true);
        // 这个用例的目的是**字段名口径**（DTO 必须 snake_case），不是探测结果：
        // 之前顺手断言了「手柄/捕获必为 false」，那只有 Linux 成立——Windows
        // 装了 ViGEm 就是 true，本机跑测试一直红。探测值按平台各说各的，
        // 这里只锁形状与不变的摘要字段。
        assert!(!r.note.is_empty());
        let json = serde_json::to_value(&r).unwrap();
        for key in ["pad_ok", "capture_ok", "ocr_ok", "game_found", "note"] {
            assert!(
                json.get(key).is_some(),
                "DTO 缺字段 {key}（字段名必须是 snake_case）"
            );
        }
        assert_eq!(json["schedule_summary"], "作息调度未启用");
    }

    #[test]
    fn parse_changelog_keeps_prerelease_versions() {
        let md = "## v2.0.0-alpha.4\n\n新版本内容\n\n## v1.3.0\n\n旧版本内容\n";
        let sections = parse_changelog(md);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].0, "2.0.0-alpha.4");
        assert_eq!(sections[1].0, "1.3.0");
    }

    #[test]
    fn non_game_window_filters_helpers_browsers_and_keeps_game() {
        assert!(!is_non_game_window("eFootball", "eFootball.exe"));
        assert!(!is_non_game_window("eFootball", ""));
        assert!(is_non_game_window("eFootball 挂机助手", "EfootballBot.exe"));
        assert!(is_non_game_window("eFootball - Google Chrome", "chrome.exe"));
        assert!(is_non_game_window("eFootball 挂机助手", ""));
        assert!(is_non_game_window("efootball-bot - VS Code", ""));
    }

    #[test]
    fn force_update_preserves_both_generations_and_rolls_back() {
        let dir = std::env::temp_dir().join(format!("eb-force-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let name = "xinput1_3.dll";
        let dll = dir.join(name);
        let old = dir.join(format!("{name}.bak"));
        fs::write(&old, b"original").unwrap();
        fs::write(&dll, b"foreign").unwrap();
        let receipt = dir.join(format!("{name}.eb-installed"));
        fs::write(&receipt, [0xff, 0xfe]).unwrap();
        assert!(!proxy_owned(&dll, &receipt, None).unwrap());
        for fail in [true, false] {
            let mut txn = ProxyFileTransaction::new(&dir).unwrap();
            assert!(txn.backup_foreign(&dir, name, false).is_err());
            let saved = txn.backup_foreign(&dir, name, true).unwrap();
            let staged = txn.scratch.join("new");
            fs::write(&staged, b"new").unwrap();
            txn.replace(&dll, Some(&staged)).unwrap();
            if fail {
                assert!(txn.finish(Err("second file".into())).is_err());
                assert_eq!(fs::read(&dll).unwrap(), b"foreign");
                assert!(!saved.exists());
            } else {
                txn.finish(Ok(())).unwrap();
                assert_eq!(fs::read(&dll).unwrap(), b"new");
                assert_eq!(fs::read(saved).unwrap(), b"foreign");
            }
            assert_eq!(fs::read(&old).unwrap(), b"original");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn proxy_transaction_restores_originals_when_later_replace_fails() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-rollback-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let first = dir.join("first.dll");
        let second = dir.join("second.dll");
        fs::write(&first, b"stock one").unwrap();
        fs::write(&second, b"stock two").unwrap();
        let mut txn = ProxyFileTransaction::new(&dir).unwrap();
        let staged = txn.scratch.join("pending");
        fs::write(&staged, b"new").unwrap();
        txn.replace(&first, Some(&staged)).unwrap();
        let result = txn.replace(&second, Some(&staged));
        assert!(result.is_err());
        assert!(txn.finish(result).unwrap_err().contains("已回滚"));
        assert_eq!(fs::read(&first).unwrap(), b"stock one");
        assert_eq!(fs::read(&second).unwrap(), b"stock two");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn proxy_ownership_checks_full_bytes_without_trusting_filename_or_marker() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-owner-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let installed = dir.join("xinput1_3.dll");
        let receipt = dir.join("receipt");
        let bundled = dir.join("bundled");
        fs::write(&installed, b"non-owned xinput_proxy.ini").unwrap();
        fs::write(&bundled, b"known version").unwrap();
        assert!(!proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::copy(&bundled, &installed).unwrap();
        assert!(proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::write(&receipt, sha256_file(&installed).unwrap()).unwrap();
        fs::write(&bundled, b"newer version").unwrap();
        assert!(proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::write(&installed, b"unknown bytes").unwrap();
        assert!(!proxy_owned(&installed, &receipt, Some(&bundled)).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn check_proxy_outdated_detects_legacy_own_dll_and_ignores_third_party() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-outdated-test-{}", std::process::id()));
        let bin = dir.join("bin");
        let src = dir.join("src");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&src).unwrap();

        let src13 = src.join("xinput1_3.dll");
        let src14 = src.join("xinput1_4.dll");
        fs::write(&src13, b"v2 xinput_proxy.ini").unwrap();
        fs::write(&src14, b"v2_14 xinput_proxy.ini").unwrap();

        // 1. 第三方 DLL 不误报旧版代理。
        fs::write(bin.join("xinput1_3.dll"), b"third-party-dll").unwrap();
        assert_eq!(check_proxy_outdated(&bin, Some(&src13), Some(&src14)), (false, None));

        // 2. 自家旧版 xinput1_3.dll 触发更新提示。
        fs::write(bin.join("xinput1_3.dll"), b"v1 xinput_proxy.ini").unwrap();
        let (outdated, reason) = check_proxy_outdated(&bin, Some(&src13), Some(&src14));
        assert!(outdated);
        assert!(reason.unwrap().contains("xinput1_3.dll"));

        // 3. xinput1_3.dll 已是最新但缺失 xinput1_4.dll 触发更新提示。
        fs::copy(&src13, bin.join("xinput1_3.dll")).unwrap();
        let (outdated, reason) = check_proxy_outdated(&bin, Some(&src13), Some(&src14));
        assert!(outdated);
        assert!(reason.unwrap().contains("xinput1_4.dll"));

        // 4. 两份均与随包新版一致时不再提示。
        fs::copy(&src14, bin.join("xinput1_4.dll")).unwrap();
        assert_eq!(check_proxy_outdated(&bin, Some(&src13), Some(&src14)), (false, None));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn is_legacy_own_proxy_dll_requires_pe_and_both_markers() {
        let dir = std::env::temp_dir().join(format!("eb-proxy-legacy-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let ascii = dir.join("ascii.dll");
        fs::write(&ascii, b"MZ\0xinput_proxy.ini\0Local\\EfootballBot_Pad_v1\0").unwrap();
        assert!(is_legacy_own_proxy_dll(&ascii));

        let mut utf16 = b"MZ\0".to_vec();
        utf16.extend("xinput_proxy.ini".encode_utf16().flat_map(u16::to_le_bytes));
        utf16.extend(
            "Local\\EfootballBot-Intl.Pad.v1"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let utf16_path = dir.join("utf16.dll");
        fs::write(&utf16_path, utf16).unwrap();
        assert!(is_legacy_own_proxy_dll(&utf16_path));

        let third_party = dir.join("third_party.dll");
        fs::write(&third_party, b"MZ\0xinput_proxy.ini\0unrelated").unwrap();
        assert!(!is_legacy_own_proxy_dll(&third_party));

        let non_pe = dir.join("non_pe.dll");
        fs::write(&non_pe, b"ELF\0xinput_proxy.ini\0EfootballBot_Pad_v1").unwrap();
        assert!(!is_legacy_own_proxy_dll(&non_pe));

        fs::remove_dir_all(dir).unwrap();
    }

}
