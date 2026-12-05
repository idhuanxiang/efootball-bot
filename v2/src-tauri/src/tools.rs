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
//! G30 预览帧已接线（`manual_stop_report`/`generate_diag_report` 从帧环取图）。

#[cfg(target_os = "windows")]
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use v2_core::AppConfig;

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

/// 更新检查（`check_update`）。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub notes: String,
    pub is_prerelease: bool,
    /// 更新通道：`v2`（只比较 v2 线，1.x 线不参与比较）。
    pub channel: String,
    /// 更新源：`R2（v2 清单）` / `GitHub（v2 tag）` / 空（v2 线暂无发布）。
    pub source: String,
    /// 下载地址（无发布时为空）。
    pub download_url: String,
    /// 清单里的文件大小（字节；R2 清单才有，GitHub 兜底为空）。
    pub size: Option<u64>,
    /// 清单里的 SHA256（R2 清单才有；缺失时 `apply_update` 拒绝安装）。
    pub expected_sha256: Option<String>,
    /// FastGithub 加速是否已应用（B7）：hosts 标记段非空即 true——
    /// GitHub API/下载请求走 OS 解析 = 加速后 IP；为空则直连。
    /// 只是“hosts 已写加速 IP”的事实标注，不是测速保证；
    /// 加速只影响 github 相关域名，R2 主源不受影响。
    pub accelerated: bool,
    /// 已加速的域名数（`accelerated` 为 true 时为标记段域名数，否则 0）。
    pub accelerated_domains: usize,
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
}

/// 选目录（`pick_dir`）。
#[derive(Debug, Clone, Serialize)]
pub struct PickDir {
    pub path: String,
}

/// 手动停止反馈包（`manual_stop_report`）。
#[derive(Debug, Clone, Serialize)]
pub struct ManualStopReport {
    /// 截图路径；无可用画面帧时为空字符串（见 `message`）。
    pub shot_path: String,
    pub zip_path: String,
    pub message: String,
}

/// 诊断包（`generate_diag_report`）。
#[derive(Debug, Clone, Serialize)]
pub struct DiagReport {
    pub zip_path: String,
    pub file_count: usize,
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
const STEAM_APP_ID: &str = "1665460";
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

/// 当前包版本（`src-tauri/Cargo.toml`，与 `check_update` 的口径一致）。
fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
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
    let parse = |s: &str| {
        s.trim()
            .trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    let (a, b) = (parse(a), parse(b));
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return if x > y { 1 } else { -1 };
        }
    }
    0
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
                        && t.chars().all(|c| c.is_ascii_digit() || c == '.');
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

/// 模型目录：配置里 `VisionSidecar.ModelsDir` 优先，否则 exe 旁 models
///（与 `worker_loop_windows` 的口径一致）。
fn models_dir(host: &BotHost) -> PathBuf {
    let cfg = host.load_config();
    if !cfg.vision_sidecar.models_dir.trim().is_empty() {
        return PathBuf::from(&cfg.vision_sidecar.models_dir);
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
        let fallback = std::env::var("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(r"C:\Program Files (x86)"))
            .join("Steam")
            .join("steamapps")
            .join("common")
            .join("eFootball");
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
    bytes
        .windows(PROXY_INI.len())
        .any(|w| w == PROXY_INI.as_bytes())
}

// ---------------------------------------------------------------------------
// 就绪检查 / 游戏启动类
// ---------------------------------------------------------------------------

/// 就绪检查（`get_readiness`）。
/// Windows 上做真实检测；Linux 上做不到的项返回 false，并在 note 中注明
/// “当前平台不支持检测”，不返回编造的 true。
#[tauri::command(rename_all = "snake_case")]
pub fn get_readiness(host: State<'_, BotHost>, app: AppHandle) -> Readiness {
    readiness_inner(&host, Some(&app))
}

/// `get_readiness` 的核心逻辑（无 State，可单测）。
///
/// `game_found` 的口径是**运行中的游戏窗口**（Windows 上
/// `find_game_window()` 是否找得到），不是磁盘上有没有 `eFootball.exe`：
/// 前端把这一位显示为“游戏窗口”（`StatusBar` / `HomePage` 的“未找到游戏
/// 窗口”文案也是这个语义）。磁盘 exe 只用于手柄代理 DLL 定位与
/// “游戏装没装”的区分（见 `game_not_found_note`）。
fn readiness_inner(host: &BotHost, app: Option<&AppHandle>) -> Readiness {
    let cfg = host.load_config();
    let game_exe = locate_game_exe(host);
    // Windows：运行窗口为准；Linux：`find_game_window` 不存在，沿用 exe
    // 定位（恒为 `None` → `false`，与旧行为一致）。
    #[cfg(target_os = "windows")]
    let game_hwnd = find_game_window().map(|h| h.0 as isize);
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
        let _ = &cfg;
        notes.push("手柄驱动检测当前平台不支持".to_string());
        false
    };

    // 捕获：与工作线程同款真实 hwnd 实测（Windows-only）。
    // 旧实现传 `hwnd=0`：WGC 要求非零窗口句柄（`WgcCapturer::new` 明确
    // “hwnd = 0 会报错”），GDI 同样要求 hwnd，`hwnd=0` 下只有 DXGI 能测
    // （整屏）；WGC 配置的用户因此永远拿到“捕获后端检测失败（hwnd=0）”，
    // 与工作线程“`wgc（hwnd=1838356）` 正常跑”自相矛盾。
    // 无窗口时不测后端、不报“检测失败”，只记“未定位到游戏窗口”。
    // Linux 上 `open_capturer` 恒返回 CaptureUnavailable。
    #[cfg(target_os = "windows")]
    let capture_ok = {
        let backend = if cfg.capture_mode.as_i32() == 1 {
            "wgc"
        } else {
            "dxgi"
        };
        match game_hwnd {
            None => {
                // 最小化时不推这句通用的：下面 `game_not_found_note` 已会推
                // "游戏窗口已最小化，请先还原窗口"，两句拼在一起是同一件事说两遍
                //（状态栏曾显示"未定位到游戏窗口，未检测捕获后端；游戏窗口已最小化，请先还原窗口"）。
                if !game_window_minimized() {
                    notes.push("未定位到游戏窗口，未检测捕获后端".to_string());
                }
                false
            }
            Some(hwnd) => match v2_vision::open_capturer(backend, hwnd) {
                Ok(_) => true,
                Err(e) => {
                    notes.push(format!("捕获后端检测失败：{e}"));
                    false
                }
            },
        }
    };
    #[cfg(not(target_os = "windows"))]
    let capture_ok = {
        notes.push("屏幕捕获检测当前平台不支持（DXGI/WGC 仅 Windows）".to_string());
        false
    };

    // OCR：只查模型文件在不在（平台无关的文件检查，不跑推理）。
    let models = models_dir(host);
    let yolo = models.join("yolo").join("yolo26n.onnx");
    let det = models.join("v6").join("PP-OCRv6_det_small.onnx");
    let rec = models.join("v6").join("PP-OCRv6_rec_small.onnx");
    let ocr_ok = yolo.is_file() && det.is_file() && rec.is_file();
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
        let note = game_not_found_note(game_exe.is_some(), game_window_minimized());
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
/// Steam 链路优先，等 8s 见进程才报成功，否则回退 exe 直启；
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
        // Steam 链路：explorer 能打开 steam:// 协议即代表 Steam 已装；
        // 等 8s 见进程才算成功（C# `PreMatchTool` 同款：不等就报假成功）。
        let steam = Command::new("explorer")
            .arg(format!("steam://rungameid/{STEAM_APP_ID}"))
            .spawn();
        if steam.is_ok() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < deadline {
                if restart::is_game_running() {
                    return Ok("已通过 Steam 启动游戏（eFootball），进程已出现".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            // Steam 链路 8s 未见进程：回退 exe 直启（不直接报错）。
        }
        let Some(exe) = locate_game_exe_with_cfg(cfg) else {
            return Err(
                "未定位到游戏本体（eFootball.exe），且 Steam 协议未注册：请确认已安装 Steam 版 eFootball"
                    .to_string(),
            );
        };
        Command::new(&exe)
            .spawn()
            .map_err(|e| format!("启动游戏失败：{e}"))?;
        Ok(format!("已直接启动游戏：{}", exe.display()))
    }
}

/// 启动游戏（`launch_game`）：优先 Steam 正规链路
/// `steam://rungameid/1665460`（不依赖安装位置），Steam 不在时回退 exe 直启；
/// 两条路都走不通时返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn launch_game(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    let cfg = host.load_config();
    match try_launch_game(&cfg) {
        Ok(message) => Ok(OkMessage { ok: true, message }),
        Err(e) => Err(e),
    }
}

/// 打开游戏设置工具（`open_game_settings`）：配置里记的 Settings.exe
/// 优先，否则在游戏目录附近找；找不到返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn open_game_settings(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = host;
        Err("打开游戏设置工具仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(settings) = locate_settings_exe(&host) else {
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
pub fn open_game_dir(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    let Some(exe) = locate_game_exe(&host) else {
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
pub fn prematch(host: State<'_, BotHost>, action: String) -> Result<OkMessage, String> {
    match action.as_str() {
        "launch_game" => launch_game(host),
        "open_settings" => open_game_settings(host),
        "open_game_dir" => open_game_dir(host),
        other => Err(format!(
            "未知的赛前动作：{other}（应为 launch_game/open_settings/open_game_dir）"
        )),
    }
}
/// 定位游戏路径（`detect_game_path`）：注册表/Steam 库/默认路径扫描
///（Windows）；Linux 返回 `found=false`。
#[tauri::command(rename_all = "snake_case")]
pub fn detect_game_path(host: State<'_, BotHost>) -> GamePath {
    match locate_game_exe(&host) {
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
    }
}

/// 通用打开文件/文件夹（`open_path`）：`reveal=true` 时在文件管理器中
/// 定位文件（Windows 用 `explorer /select,`；Linux 退到打开父目录）。
#[tauri::command(rename_all = "snake_case")]
pub fn open_path(path: String, reveal: bool) -> Result<OkMessage, String> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("路径不存在：{path}"));
    }
    #[cfg(target_os = "windows")]
    {
        if reveal && p.is_file() {
            Command::new("explorer")
                .args(["/select,", &path])
                .spawn()
                .map_err(|e| format!("打开失败：{e}"))?;
        } else {
            open_with_system(&path)?;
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
#[cfg(target_os = "windows")]
const GAME_PROCESS_NAMES: [&str; 3] = ["eFootball.exe", "eFootball2024.exe", "efootballsteam.exe"];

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
        if len > 0 && String::from_utf16_lossy(&buf[..len as usize]).contains("eFootball") {
            // 自家窗口最小化不是“游戏已最小化”，跳过。
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid != 0 && pid == found.own_pid {
                return BOOL::from(true);
            }
            found.minimized = true;
            return BOOL::from(false);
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

/// 游戏窗口客户区在屏幕上的矩形（物理像素，`GetClientRect` + `ClientToScreen`），
/// 覆盖层对齐用（R1-②）：`GetWindowRect` 的外框含标题栏，浮层贴外框左上角会压到
/// 标题栏上；客户区左上角才是游戏画面内。找不到窗口返回 `None`。
#[cfg(target_os = "windows")]
pub(crate) fn game_window_client_rect() -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let hwnd = find_game_window()?;
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    let mut origin = POINT {
        x: rect.left,
        y: rect.top,
    };
    // 注意：`ClientToScreen` 返回 `BOOL` 不是 `Result`（与 `GetClientRect` 不同），
    // 用 `.as_bool()` 判断（同文件 `find_game_window` 里的 `IsWindowVisible` 写法）。
    if !unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool() {
        return None;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    Some((origin.x, origin.y, origin.x + w, origin.y + h))
}

/// 找回被停靠移出屏幕的游戏窗口（`rescue_game_window`，Windows-only）：
/// 窗口矩形完全落在虚拟屏幕外时，把它移回 (100, 100)；已在屏幕内时不做
/// 任何事；找不到窗口返回 Err。
#[tauri::command(rename_all = "snake_case")]
pub fn rescue_game_window() -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        Err("找回游戏窗口仅支持 Windows（Win32 窗口操作）".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowRect, SetWindowPos, HWND_TOP, SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOSIZE,
            SWP_NOZORDER,
        };
        let Some(hwnd) = find_game_window() else {
            return Err("未找到游戏窗口（eFootball 未运行或窗口标题不匹配）".to_string());
        };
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
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                100,
                100,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| format!("移动窗口失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: "已把游戏窗口移回屏幕内（100, 100）".to_string(),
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

/// R2 主源内置基址（C# `Updater` 的 `DefaultBaseUrl` 同款）。
const R2_DEFAULT_BASE: &str = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev";
/// GitHub 仓库（配置 `Update.Repository` 为空时的默认值）。
const DEFAULT_REPO: &str = "idhuanxiang/efootball-bot";

/// 更新源基址（C# `Updater` 同款优先级：环境变量 → 配置 → 内置常量）。
fn update_base(cfg: &AppConfig) -> String {
    if let Ok(v) = std::env::var("EFOOTBALL_UPDATE_BASE") {
        if !v.trim().is_empty() {
            return v.trim().trim_end_matches('/').to_string();
        }
    }
    if !cfg.update.primary_base_url.trim().is_empty() {
        return cfg
            .update
            .primary_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
    }
    R2_DEFAULT_BASE.to_string()
}

fn update_repo(cfg: &AppConfig) -> String {
    if cfg.update.repository.trim().is_empty() {
        DEFAULT_REPO.to_string()
    } else {
        cfg.update.repository.trim().to_string()
    }
}

/// R2 清单解析（`latest.json` / `latest-pre.json`：`version` / `file` / `size` / `sha256`）。
fn parse_r2_manifest(body: &str) -> Option<(String, String, Option<u64>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = v["version"]
        .as_str()?
        .trim()
        .trim_start_matches('v')
        .to_string();
    let file = v["file"].as_str().unwrap_or("").to_string();
    if version.is_empty() {
        return None;
    }
    let size = v["size"].as_u64();
    let sha256 = v["sha256"]
        .as_str()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    Some((version, file, size, sha256))
}

/// GitHub Releases 列表里挑 v2 线的最新一条（`tag_name` 以 `v2.` 开头；
/// 未勾选 pre-release 时跳过 `prerelease=true` 的条目）。
fn pick_v2_release(
    releases: &serde_json::Value,
    include_prerelease: bool,
) -> Option<(String, String, String, bool)> {
    let list = releases.as_array()?;
    for r in list {
        let tag = r["tag_name"].as_str().unwrap_or("");
        if !tag.starts_with("v2.") {
            continue;
        }
        let prerelease = r["prerelease"].as_bool().unwrap_or(false);
        if prerelease && !include_prerelease {
            continue;
        }
        let version = tag.trim_start_matches('v').to_string();
        let notes = r["body"].as_str().unwrap_or("").to_string();
        let url = r["html_url"].as_str().unwrap_or("").to_string();
        return Some((version, notes, url, prerelease));
    }
    None
}

/// 启动时更新检查的结果（`startup_update_check`，C# `AutoCheckUpdateOnStartupAsync`
/// 同款：启动时自动检查，发现新版且 `AutoDownloadInstall` 开时由调用方立即
/// 安装——不是“下次启动生效”，本次启动即执行）。
#[derive(Debug, Clone, Serialize)]
pub struct StartupUpdateCheck {
    /// 是否执行了检查（`CheckOnStartup` 关时为 false，不检查也不报错）。
    pub checked: bool,
    pub available: bool,
    pub latest_version: String,
    /// `AutoDownloadInstall` 开关当前值（调用方据此决定是否立即安装）。
    pub auto_download_install: bool,
    pub message: String,
}

/// 启动时自动检查更新（`startup_update_check`，C# `AutoCheckUpdateOnStartupAsync`
/// 同款）。
/// - `CheckOnStartup` 关：不检查，返回 `checked=false`；
/// - 检查失败：不抛错（C# 同款：启动时自动检查失败不打扰用户），返回
///   `checked=false` + 失败原因写进 `update.log`；
/// - 发现新版：返回 `available=true` + `auto_download_install` 开关值，
///   安装本身由调用方（前端 Shell 挂载时）调 `apply_update` 执行，
///   这样“正在自动安装”的 toast 与失败提示都能正常展示。
/// async + `spawn_blocking`：与 `check_update` 同理，不能占 UI 线程。
#[tauri::command(rename_all = "snake_case")]
pub async fn startup_update_check(app: AppHandle) -> Result<StartupUpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        startup_update_check_inner(host.inner())
    })
    .await
    .map_err(|e| format!("启动更新检查任务异常终止：{e}"))?
}

fn startup_update_check_inner(host: &BotHost) -> Result<StartupUpdateCheck, String> {
    let cfg = host.load_config();
    let data_dir = host.data_dir().to_path_buf();
    if !cfg.update.check_on_startup {
        return Ok(StartupUpdateCheck {
            checked: false,
            available: false,
            latest_version: String::new(),
            auto_download_install: cfg.update.auto_download_install,
            message: "启动时自动检查更新未开启".to_string(),
        });
    }
    match check_update_inner(host) {
        Ok(info) => Ok(StartupUpdateCheck {
            checked: true,
            available: info.available,
            latest_version: info.latest_version.clone(),
            auto_download_install: cfg.update.auto_download_install,
            message: if info.available {
                format!("发现新版本 {}", info.latest_version)
            } else {
                "已是最新版本".to_string()
            },
        }),
        Err(e) => {
            append_update_log(&data_dir, &format!("启动时自动检查更新失败（不打扰）：{e}"));
            Ok(StartupUpdateCheck {
                checked: false,
                available: false,
                latest_version: String::new(),
                auto_download_install: cfg.update.auto_download_install,
                message: format!("启动检查失败：{e}"),
            })
        }
    }
}

/// 检查更新（`check_update`，G21）。
/// 版本口径是 v2 线（R2 的 `v2/latest.json` 主源 → GitHub 的 `v2.*` tag 兜底）：
/// v2 声明 2.0.0，绝不拿 1.x 线的 1.2.x 比较（旧实现永远报“无更新”就是这个 bug）。
/// v2 线尚无发布时返回 `available=false` + `latest_version=""` + notes 明说
/// “v2 线暂无发布”，而不是冒充“已是最新”。
/// 网络/解析失败时返回 Err，不返回 `available=false` 冒充“已是最新”。
/// async + `spawn_blocking`：原来是同步命令，R2 与 GitHub 两次请求最长
/// 30s 全堵在 UI 线程上，更新页/GitHub 页的"检查中…"转个不停，连带
/// `get_changelog` 的"读取中…"也被堵住；还每次弹一个空白 curl.exe 窗口
///（现在请求走进程内 ureq、执行走阻塞线程池，两项都已消除）。
#[tauri::command(rename_all = "snake_case")]
pub async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> {
    // spawn_blocking 任务若 panic，JoinError 转 Err 传回前端：原来这里
    // `.expect("更新检查任务 panic")` 会把 JoinError 再 panic 一次，日志
    // 里成对出现两条"主线程 panic"（P0 次生问题）；命令 panic 时前端
    // invoke 既不 resolve 也不 reject，更新页/GitHub 页的"检查中…"永不复位。
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        check_update_inner(host.inner())
    })
    .await
    .map_err(|e| format!("更新检查任务异常终止：{e}"))?
}

/// FastGithub 加速状态（B7）：读 hosts 标记段——非空即已应用加速，
/// GitHub API/下载请求走 OS 解析 = 加速后 IP；为空则直连。
/// 只标注事实，不测速、不保证加速效果；R2 主源不受 hosts 影响。
fn fastgithub_accelerated() -> (bool, usize) {
    let st = crate::fastgithub::status();
    (!st.is_empty(), st.len())
}

fn check_update_inner(host: &BotHost) -> Result<UpdateInfo, String> {
    let cfg = host.load_config();
    let current = current_version();
    let base = update_base(&cfg);
    let repo = update_repo(&cfg);
    // B7：加速状态以 `fastgithub_status`（hosts 标记段）为准，检查开始时
    // 取一次快照，随本次检查结果一起返回（三个返回点共用）。
    let (accelerated, accelerated_domains) = fastgithub_accelerated();
    // ① R2 主源：v2 清单（pre-release 勾选时读 latest-pre.json）。
    let manifest_name = if cfg.update.include_prerelease {
        "latest-pre.json"
    } else {
        "latest.json"
    };
    if let Ok(body) =
        crate::http_client::http_get(&format!("{base}/v2/{manifest_name}"), HTTP_TIMEOUT_SECS)
    {
        if let Some((latest, file, size, sha256)) = parse_r2_manifest(&body) {
            let available = compare_versions(&latest, &current) > 0;
            return Ok(UpdateInfo {
                available,
                current_version: current,
                latest_version: latest.clone(),
                notes: format!("v2 线最新版本 {latest}（{file}）"),
                is_prerelease: cfg.update.include_prerelease,
                channel: "v2".to_string(),
                source: "R2（v2 清单）".to_string(),
                download_url: if file.is_empty() {
                    String::new()
                } else {
                    format!("{base}/{file}")
                },
                size,
                expected_sha256: sha256,
                accelerated,
                accelerated_domains,
            });
        }
    }
    // ② GitHub 兜底：Releases 列表里找 v2.* tag。
    let list_body = crate::http_client::http_get(
        &format!("https://api.github.com/repos/{repo}/releases?per_page=20"),
        HTTP_TIMEOUT_SECS,
    )
    .map_err(|e| format!("更新检查失败（R2 与 GitHub 均不可达）：{e}"))?;
    let releases: serde_json::Value = serde_json::from_str(&list_body)
        .map_err(|e| format!("GitHub Releases 响应解析失败：{e}"))?;
    match pick_v2_release(&releases, cfg.update.include_prerelease) {
        Some((latest, notes, url, is_prerelease)) => {
            let available = compare_versions(&latest, &current) > 0;
            Ok(UpdateInfo {
                available,
                current_version: current,
                latest_version: latest,
                notes: notes.chars().take(2000).collect(),
                is_prerelease,
                channel: "v2".to_string(),
                source: "GitHub（v2 tag）".to_string(),
                download_url: url,
                size: None,
                expected_sha256: None,
                accelerated,
                accelerated_domains,
            })
        }
        None => Ok(UpdateInfo {
            available: false,
            current_version: current,
            latest_version: String::new(),
            notes: "v2 线暂无发布（R2 的 v2 清单与 GitHub 的 v2 tag 均未找到；当前 2.0.0 是开发版，1.x 线的 1.2.x 不参与比较）"
                .to_string(),
            is_prerelease: false,
            channel: "v2".to_string(),
            source: String::new(),
            download_url: String::new(),
            size: None,
            expected_sha256: None,
            accelerated,
            accelerated_domains,
        }),
    }
}

/// 更新进度事件（`update-progress`，前端监听展示阶段 + 字节数）。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub phase: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub version: String,
}

/// 应用更新（`apply_update`，B1，与 C# `UpdateApplier.cs` 同口径）。
/// 流程：重查更新 → 只认 R2 清单通道（GitHub 兜底只有发布页链接，没有
/// 可下载的文件包，拒绝）→ 清单缺 SHA256 时拒绝（宁可拒绝更新，不可装
/// 来源不明的包）→ 差量优先：有 `patch-<当前>-to-<新版>.bin` 时先打补丁
///（产物 SHA256 必须与整包一致，否则回落整包）→ 整包流式下载到
/// `data/tmp/update/<guid>/`（300s 超时，进度发 `update-progress`）
/// → 大小 + SHA256 校验 → `.exe` 直接换、`.zip` 解包后取根目录或下一级
/// 目录里的 exe（C# `FindExtractedExe` 同款）→ 原子换 exe（运行中 exe
/// 只改名不删除，换入失败回滚）→ 新实例带 `--updated` 启动 → 当前进程退出。
/// async + `spawn_blocking`：下载最长 300s，同步命令会堵死 UI 线程。
/// 注意：R2 清单的 `file` 必须指向便携 exe 或含 exe 的 zip，不能指向
/// NSIS 安装器（安装器无法这样换 exe，换上去应用会坏）。
#[tauri::command(rename_all = "snake_case")]
pub async fn apply_update(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        apply_update_inner(host.inner(), &app)
    })
    .await
    .map_err(|e| format!("更新任务异常终止：{e}"))?
}

fn append_update_log(data_dir: &Path, line: &str) {
    use std::io::Write as _;
    let ts = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("update.log"))
    {
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// zip 里找 exe：根目录优先，其次下一级目录（C# `FindExtractedExe` 同款）。
fn find_extracted_exe(dir: &Path) -> Option<PathBuf> {
    let root = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in root.flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
            return Some(p);
        }
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    for sub in subdirs {
        if let Ok(entries) = fs::read_dir(&sub) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// 解 zip 到目标目录（拒绝绝对路径与 `..` 穿越；只解 deflate/store）。
fn extract_update_zip(zip_path: &Path, dest: &Path) -> Result<PathBuf, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("打开更新包失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("更新包不是有效的 zip：{e}"))?;
    fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败：{e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读更新包条目失败：{e}"))?;
        // `enclosed_name` 已过滤绝对路径与 `..` 穿越，None 的条目跳过。
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(&name);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("创建解包目录失败：{e}"))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建解包目录失败：{e}"))?;
            }
            let mut f = fs::File::create(&out).map_err(|e| format!("解包写文件失败：{e}"))?;
            std::io::copy(&mut entry, &mut f).map_err(|e| format!("解包写文件失败：{e}"))?;
        }
    }
    find_extracted_exe(dest)
        .ok_or_else(|| "更新包里找不到 exe（根目录或下一级目录里应有 .exe）".to_string())
}

/// 原子换 exe：当前 exe 改名 `.old`（运行中 exe 只改名不删除），新 exe
/// 移入原位；移入失败把 `.old` 改回来。返回 `.old` 备份路径。
fn swap_exe(new_exe: &Path) -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    let old = current.with_extension("old");
    // 上次更新的 .old 还在（上次 --updated 清理失败），先删掉，避免改名冲突。
    let _ = fs::remove_file(&old);
    fs::rename(&current, &old).map_err(|e| format!("重命名当前程序失败：{e}"))?;
    match fs::rename(new_exe, &current) {
        Ok(()) => Ok(old),
        Err(e) => {
            let _ = fs::rename(&old, &current);
            Err(format!("替换程序失败，已回滚：{e}"))
        }
    }
}

/// 差量更新（C# `UpdateApplier.TryDeltaAsync` 同款，最小可用版：只支持
/// 「上一版 → 新版」一跳）。
///
/// 从同一发布源取 `patch-<当前版本>-to-<新版本>.bin`（两种发布约定都试：
/// ① 与 exe 同目录的独立资产 `<dir>/patch-xxx.bin`；
/// ② R2 桶目录 `<dir>/patches/patch-xxx.bin`），对当前 exe 应用补丁，
/// 产出的文件必须与整包 SHA256 完全一致才返回。
///
/// 返回 `None` 表示「没有差量可用」——没配 SHA256、下载地址不是 exe、
/// 没有补丁、补丁下载/应用/校验任一失败。调用方在这种情况直接走整包，
/// 用户无感。差量只加速，不承担正确性。
/// 主源 R2 明确返回 404 时直接回落整包，不再遍历其余候选白耗时间。
fn try_delta(
    info: &UpdateInfo,
    data_dir: &Path,
    tmp_dir: &Path,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Option<PathBuf> {
    let expected_sha256 = info.expected_sha256.clone().filter(|s| !s.is_empty())?;
    let from = current_version();
    let to = info.latest_version.trim_start_matches('v').trim();
    if from.is_empty() || to.is_empty() || from == to {
        return None;
    }
    if !info.download_url.to_lowercase().ends_with(".exe") {
        return None;
    }
    let slash = info.download_url.rfind('/')?;
    let dir = &info.download_url[..=slash];
    let patch_name = format!("patch-{from}-to-{to}.bin");
    let urls = [
        format!("{dir}{patch_name}"),
        format!("{dir}patches/{patch_name}"),
    ];
    let patch_path = tmp_dir.join(&patch_name);
    let mut downloaded = false;
    for url in &urls {
        emit("差量下载中", 0, info.size);
        match crate::http_client::http_download(url, &patch_path, 60, |d, total| {
            emit("差量下载中", d, total.or(info.size));
        }) {
            Ok(()) => {
                downloaded = true;
                break;
            }
            Err(e) => {
                // 主源 R2 明确 404 = 本次跨版本跳升未生成差量包，直接回落整包。
                if url.contains(".r2.dev") && e.contains("HTTP 404") {
                    append_update_log(
                        data_dir,
                        &format!("主源无此版本差量补丁（{patch_name} 404），直接走整包下载"),
                    );
                    let _ = fs::remove_file(&patch_path);
                    return None;
                }
                append_update_log(data_dir, &format!("差量候选 {url} 取不到：{e}"));
            }
        }
    }
    if !downloaded {
        append_update_log(
            data_dir,
            &format!("未取到差量补丁（{patch_name}），改走整包下载"),
        );
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let patch_size = fs::metadata(&patch_path).map(|m| m.len()).unwrap_or(0);
    if patch_size == 0 {
        append_update_log(data_dir, "差量补丁为空，改走整包下载");
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let exe_path = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            append_update_log(data_dir, &format!("取当前程序路径失败，差量不可用：{e}"));
            return None;
        }
    };
    let out_exe = tmp_dir.join("delta_new.exe");
    emit("打补丁中", 0, info.size);
    let started = std::time::Instant::now();
    if let Err(e) = crate::delta_patch::apply(&exe_path, &patch_path, &out_exe) {
        append_update_log(data_dir, &format!("差量补丁应用失败，回退整包：{e}"));
        let _ = fs::remove_file(&out_exe);
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let new_size = fs::metadata(&out_exe).map(|m| m.len()).unwrap_or(0);
    match sha256_file(&out_exe) {
        Ok(actual) if actual.eq_ignore_ascii_case(&expected_sha256) => {}
        Ok(actual) => {
            append_update_log(
                data_dir,
                &format!(
                    "差量产物校验不符（{}…），回退整包",
                    &actual[..12.min(actual.len())]
                ),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
        Err(e) => {
            append_update_log(data_dir, &format!("差量产物校验失败，回退整包：{e}"));
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    if let Some(expected_size) = info.size {
        if new_size != expected_size {
            append_update_log(
                data_dir,
                &format!("差量产物大小不符（{new_size} != {expected_size}），回退整包"),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    append_update_log(
        data_dir,
        &format!(
            "差量补丁生效：{}，应用耗时 {}ms",
            crate::delta_patch::describe(patch_size, new_size),
            started.elapsed().as_millis()
        ),
    );
    let _ = fs::remove_file(&patch_path);
    Some(out_exe)
}

fn apply_update_inner(host: &BotHost, app: &AppHandle) -> Result<String, String> {
    let info = check_update_inner(host)?;
    if !info.available {
        return Err("当前已是最新版本，无需更新".to_string());
    }
    if info.source.starts_with("GitHub") {
        return Err(
            "GitHub 兜底通道只提供发布页链接，没有可下载的文件包；更新需要 R2 清单提供文件 + SHA256"
                .to_string(),
        );
    }
    if info.download_url.is_empty() {
        return Err("更新清单里没有下载地址".to_string());
    }
    let Some(expected_sha256) = info.expected_sha256.clone().filter(|s| !s.is_empty()) else {
        return Err("清单缺 SHA256：宁可拒绝更新，不可装来源不明的包".to_string());
    };
    let version = info.latest_version.clone();
    let data_dir = host.data_dir().to_path_buf();
    let guid = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_dir = data_dir.join("tmp").join("update").join(&guid);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建更新临时目录失败：{e}"))?;
    append_update_log(&data_dir, &format!("开始更新到 {version}（{guid}）"));
    let file_name = info
        .download_url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("update.bin")
        .to_string();
    let tmp_file = tmp_dir.join(&file_name);
    let emit = |phase: &str, downloaded: u64, total: Option<u64>| {
        let _ = app.emit(
            "update-progress",
            UpdateProgress {
                phase: phase.to_string(),
                downloaded,
                total,
                version: version.clone(),
            },
        );
    };
    emit("下载中", 0, info.size);
    // ①' 差量优先（C# `UpdateApplier.TryDeltaAsync` 同款）：从同一发布源取
    // `patch-<当前版本>-to-<新版本>.bin`，打到当前 exe 上；产物必须与整包
    // SHA256 完全一致才算数，任何失败都静默回落整包下载（用户无感）。
    // 差量只加速，不承担正确性。
    let new_exe = match try_delta(&info, &data_dir, &tmp_dir, &emit) {
        Some(delta_exe) => {
            append_update_log(&data_dir, "已用差量补丁生成新版本（本次未下载整包）");
            delta_exe
        }
        None => {
            let download_result = crate::http_client::http_download(
                &info.download_url,
                &tmp_file,
                300,
                |downloaded, total| emit("下载中", downloaded, total.or(info.size)),
            );
            if let Err(e) = download_result {
                let _ = fs::remove_dir_all(&tmp_dir);
                append_update_log(&data_dir, &format!("下载失败：{e}"));
                return Err(e);
            }
            // 大小校验（清单给了 size 才验）。
            if let Some(expected_size) = info.size {
                let actual = fs::metadata(&tmp_file).map(|m| m.len()).unwrap_or(u64::MAX);
                if actual != expected_size {
                    let _ = fs::remove_dir_all(&tmp_dir);
                    let msg = format!(
                        "下载文件大小不符（期望 {expected_size} 字节，实际 {actual} 字节）"
                    );
                    append_update_log(&data_dir, &msg);
                    return Err(msg);
                }
            }
            emit("校验中", 0, info.size);
            let actual_sha256 = sha256_file(&tmp_file)?;
            if actual_sha256 != expected_sha256 {
                let _ = fs::remove_dir_all(&tmp_dir);
                let msg = "SHA256 校验失败：下载文件与清单不一致，拒绝安装".to_string();
                append_update_log(&data_dir, &msg);
                return Err(msg);
            }
            append_update_log(&data_dir, "下载 + SHA256 校验通过");
            // .exe 直接换；.zip 解包后取 exe；其它后缀拒绝。
            let lower = file_name.to_lowercase();
            if lower.ends_with(".zip") {
                emit("安装中", 0, info.size);
                let dest = tmp_dir.join("extracted");
                extract_update_zip(&tmp_file, &dest)?
            } else if lower.ends_with(".exe") {
                tmp_file.clone()
            } else {
                let _ = fs::remove_dir_all(&tmp_dir);
                return Err(format!(
                    "不支持的更新文件格式：{file_name}（只支持 .exe 与 .zip）"
                ));
            }
        }
    };
    emit("安装中", 0, info.size);
    let old = swap_exe(&new_exe)?;
    append_update_log(
        &data_dir,
        &format!("已换 exe（旧版备份 {}），启动新实例", old.display()),
    );
    let _ = fs::remove_dir_all(&tmp_dir);
    // 新实例带 --updated 启动（10 秒后删 .old 备份，见 main.rs）；
    // 当前进程退出。子进程不继承控制台窗口。
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    let mut cmd = Command::new(&current);
    cmd.arg("--updated");
    v2_core::hide_console_window(&mut cmd);
    cmd.spawn().map_err(|e| {
        format!(
            "启动新版本失败（旧版备份在 {}，可手动恢复）：{e}",
            old.display()
        )
    })?;
    emit("重启中", 0, info.size);
    append_update_log(&data_dir, "新实例已启动，当前进程退出");
    std::process::exit(0)
}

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
const YOLO_ONNX_SHA256: &str = "5c9f6662c3daf69ca41d4d2b5726135709d42055d1cfd101068251a24ae43f89";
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
        crate::bot_host::resolve_models_dir(&cfg.vision_sidecar.models_dir, host.data_dir());
    #[cfg(not(target_os = "windows"))]
    let models_dir = if cfg.vision_sidecar.models_dir.trim().is_empty() {
        host.data_dir()
            .parent()
            .map(|p| p.join("models"))
            .unwrap_or_else(|| host.data_dir().join("models"))
    } else {
        PathBuf::from(&cfg.vision_sidecar.models_dir)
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
fn sha256_file(path: &Path) -> Result<String, String> {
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
pub fn pad_backend_status(host: State<'_, BotHost>, app: AppHandle) -> PadBackendStatus {
    let cfg = host.load_config();
    use v2_core::config::PadBackendKind;
    let backend = match cfg.pad.backend {
        PadBackendKind::Vigem => "Vigem".to_string(),
        PadBackendKind::XInputProxy => "XInputProxy".to_string(),
        _ => "Vigem".to_string(),
    };
    let bin = locate_game_bin_dir(&host);
    let proxy_path = bin.as_ref().map(|d| d.join(PROXY_DLLS[0]));
    let proxy_installed = proxy_path.as_ref().is_some_and(|p| p.is_file());
    let mut message = if proxy_installed {
        format!(
            "代理 DLL 已投放：{}",
            proxy_path.as_ref().unwrap().display()
        )
    } else if bin.is_none() {
        "未定位到游戏目录，无法确认代理是否已投放".to_string()
    } else {
        format!(
            "游戏目录里没有代理 DLL（{} 缺失）",
            bin.as_ref().unwrap().join(PROXY_DLLS[0]).display()
        )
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
            match proxy_source(PROXY_DLLS[0], Some(&app)) {
                Some(_) => "已就绪（随包自带的副本）".to_string(),
                None => "未找到（安装目录与程序目录都没有 xinput1_3.dll）".to_string(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            "仅 Windows 可用".to_string()
        }
    };
    let game_running = !v2_net::socket_map::game_pids().is_empty();
    PadBackendStatus {
        backend,
        proxy_installed,
        proxy_path: proxy_path.map(|p| p.to_string_lossy().into_owned()),
        message,
        backend_display,
        program_proxy,
        game_running,
        game_dir: bin.map(|d| d.to_string_lossy().into_owned()),
    }
}

/// 投放 xinput 代理 DLL（`proxy_install`）：源优先取随包 Resources
/// （`xinput1_3.dll` / `xinput1_4.dll`，安装完即可用），再回退 exe 同级；
/// 两处都没有时返回明确的 Err，不静默成功。
/// 目标目录：`game_dir`（须含 eFootball.exe 的 Binaries\Win64，或游戏根
/// 目录，自动向下找）或自动定位；原有非代理 DLL 先备份为 `.bak`，
/// 并写 `xinput_proxy.ini`（与 C# `DeployProxyTo` 同款）。
#[tauri::command(rename_all = "snake_case")]
pub fn proxy_install(
    host: State<'_, BotHost>,
    app: AppHandle,
    game_dir: Option<String>,
) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app, game_dir);
        Err("投放代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let src13 = proxy_source(PROXY_DLLS[0], Some(&app)).ok_or(
            "找不到可投放的代理 DLL：安装目录里没有 xinput1_3.dll。\
这通常意味着安装包不完整（resources 未解出），请重新安装；\
临时可用：把 C# 版程序目录下的 xinput1_3.dll / xinput1_4.dll 复制到本程序目录"
                .to_string(),
        )?;
        let src14 = proxy_source(PROXY_DLLS[1], Some(&app));
        let bin = match game_dir.as_deref() {
            Some(dir) => {
                let dir = PathBuf::from(dir);
                if dir.join(GAME_EXE).is_file() {
                    dir
                } else if let Some(found) = find_game_exe_near(&dir) {
                    found.parent().unwrap().to_path_buf()
                } else {
                    return Err(format!(
"指定目录里找不到 {GAME_EXE}（要选 Binaries\\Win64 本身或游戏根目录）：{dir}",
dir = dir.display()
));
                }
            }
            None => locate_game_bin_dir(&host).ok_or(
                "未定位到游戏目录：请先启动一次游戏，或用 game_dir 手动指定 Binaries\\Win64 目录"
                    .to_string(),
            )?,
        };
        let mut sources = vec![(src13, PROXY_DLLS[0])];
        if let Some(s14) = src14 {
            sources.push((s14, PROXY_DLLS[1]));
        }
        for (src, name) in sources {
            let dst = bin.join(name);
            let bak = PathBuf::from(format!("{}.bak", dst.display()));
            if dst.is_file() && !bak.exists() && !is_own_proxy_dll(&dst) {
                fs::copy(&dst, &bak).map_err(|e| format!("备份原 {name} 失败：{e}"))?;
            }
            if let Err(e) = fs::copy(&src, &dst) {
                // 游戏正在运行时 DLL 被映射，直接覆盖会失败：改名让位再写。
                if dst.is_file() {
                    let moved = if bak.exists() || is_own_proxy_dll(&dst) {
                        bin.join(format!(
                            "{}.old.{}",
                            name,
                            SystemTime::now()
                                .duration_since(SystemTime::UNIX_EPOCH)
                                .map_or(0, |d| d.as_secs())
                        ))
                    } else {
                        bak
                    };
                    fs::rename(&dst, &moved).map_err(|e2| {
                        format!("投放 {name} 失败（原文件让位失败：{e2}，复制错误：{e}）")
                    })?;
                    fs::copy(&src, &dst).map_err(|e2| format!("投放 {name} 失败：{e2}"))?;
                } else {
                    return Err(format!("投放 {name} 失败：{e}"));
                }
            }
        }
        // 必须带 .exe：代理侧 `ProcessIsTarget` 用 GetModuleFileNameW 取到的
        // 文件名（含扩展名）做 _wcsicmp 精确比对，写成 "eFootball" 永远不相等，
        // 表现为「DLL 已加载但进程=非目标」：不接管、不写心跳，游戏里按键全无反应。
        // C# 版这里写的是 "eFootball.exe"（MainWindow.Settings.cs 的 exeName）。
        let ini = format!(
"[proxy]\nTargetProcess={PROXY_TARGET_PROCESS}\nTargetId=1\nSharedName={PAD_SHARED_NAME}\nEnable=1\nLog=1\nCounterHook=1\nHeartbeatTimeoutMs=1500\n"
);
        fs::write(bin.join(PROXY_INI), ini).map_err(|e| format!("写 {PROXY_INI} 失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: format!(
                "已投放到游戏目录：{}（请完全退出游戏后重新启动）",
                bin.display()
            ),
        })
    }
}

/// 撤回 xinput 代理 DLL（`proxy_remove`）：删代理 DLL + ini + 日志；
/// 只有非本程序代理的原始 `.bak` 才还原（与 C# `BtnProxyRemove_Click` 同款）。
/// 目录里本来就没有代理时返回 ok=false 说明，不报错。
#[tauri::command(rename_all = "snake_case")]
pub fn proxy_remove(host: State<'_, BotHost>) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = host;
        Err("撤回代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(bin) = locate_game_bin_dir(&host) else {
            return Err("未定位到游戏目录：请先启动一次游戏".to_string());
        };
        let mut removed = Vec::new();
        for name in [PROXY_DLLS[0], PROXY_DLLS[1], PROXY_INI, "xinput_proxy.log"] {
            let p = bin.join(name);
            if p.is_file() {
                fs::remove_file(&p).map_err(|e| format!("删除 {name} 失败：{e}"))?;
                removed.push(name);
            }
        }
        // 还原原始.bak（只还原“非本程序代理”的备份；本程序自己的.bak 不存在，
        // 因为投放时 IsOwnProxyDll 的文件不会被备份）。
        for name in PROXY_DLLS {
            let dll = bin.join(name);
            let bak = PathBuf::from(format!("{}.bak", dll.display()));
            if !dll.exists() && bak.is_file() && !is_own_proxy_dll(&bak) {
                fs::rename(&bak, &dll).map_err(|e| format!("还原 {name}.bak 失败：{e}"))?;
                removed.push("(已还原原始 DLL)");
            }
        }
        if removed.is_empty() {
            Ok(OkMessage {
                ok: false,
                message: "游戏目录里没有代理 DLL，无需撤回".to_string(),
            })
        } else {
            Ok(OkMessage {
                ok: true,
                message: format!("已撤回代理：{}（{}）", removed.join("、"), bin.display()),
            })
        }
    }
}

/// 选目录（`pick_dir`）：系统选目录框（Tauri dialog 插件）。
/// async + `spawn_blocking`：`blocking_pick_folder` 会阻塞调用线程，
/// 不能跑在窗口消息线程上；用户取消返回 Err（前端不填路径）。
#[tauri::command(rename_all = "snake_case")]
pub async fn pick_dir(app: AppHandle) -> Result<PickDir, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let folder = app.dialog().file().blocking_pick_folder();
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
pub fn notify_test(webhook_url: String, instance_name: String) -> Result<OkMessage, String> {
    let url = webhook_url.trim().to_string();
    if url.is_empty() {
        return Err("Webhook URL 为空".to_string());
    }
    let lower = url.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("Webhook URL 必须是 http(s)：{url}"));
    }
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
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = host.data_dir().join("reports").join(format!("{stem}-{ts}"));
    fs::create_dir_all(&dir).map_err(|e| format!("创建报告目录失败：{e}"))?;
    Ok(dir)
}

/// 把 `files` 打成 zip（Linux 用 `zip -j`，Windows 用 PowerShell
/// `Compress-Archive`；工具缺失时返回 Err）。返回打进包的文件数。
fn zip_files(files: &[PathBuf], out: &Path) -> Result<usize, String> {
    if files.is_empty() {
        return Err("没有可打包的文件".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let list = files
            .iter()
            .map(|p| format!("'{}'", p.to_string_lossy().replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(",");
        let script = format!(
            "Compress-Archive -Path {list} -DestinationPath '{}' -Force",
            out.to_string_lossy().replace('\'', "''")
        );
        let mut cmd = Command::new("powershell");
        // powershell.exe 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
        v2_core::hide_console_window(&mut cmd);
        let status = cmd
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("PowerShell 不可用：{e}"))?;
        if !status.success() {
            return Err("Compress-Archive 打包失败".to_string());
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = Command::new("zip");
        cmd.args(["-j", "-q"]).arg(out);
        for f in files {
            cmd.arg(f);
        }
        let status = cmd.status().map_err(|e| format!("zip 命令不可用：{e}"))?;
        if !status.success() {
            return Err("zip 打包失败".to_string());
        }
    }
    Ok(files.len())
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
/// G30：截图从帧环取最新帧（挂机未启动 / 尚未收到帧时 `shot_path` 为空并注明）。
#[tauri::command(rename_all = "snake_case")]
pub fn manual_stop_report(
    host: State<'_, BotHost>,
    note: Option<String>,
) -> Result<ManualStopReport, String> {
    // 先取帧（停止前取，停机后帧环不再更新）。
    let shot = host.preview_frame().ok();
    host.stop();
    let dir = report_dir(&host, "manual-stop")?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut shot_path = String::new();
    if let Some(frame) = shot {
        let bytes = base64_decode(&frame.png_base64);
        let path = dir.join("screenshot.png");
        if !bytes.is_empty() && fs::write(&path, &bytes).is_ok() {
            shot_path = path.to_string_lossy().into_owned();
            files.push(path);
        }
    }
    let logs = host.logs(500);
    let log_text = logs
        .iter()
        .map(|l| format!("[{}] [{}] {}", l.ts, l.level, l.message))
        .collect::<Vec<_>>()
        .join("\n");
    let log_path = dir.join("runtime-log.txt");
    write_text(&log_path, &log_text)?;
    files.push(log_path);
    let note_path = dir.join("note.txt");
    write_text(&note_path, note.as_deref().unwrap_or("（无备注）"))?;
    files.push(note_path);
    let env_path = dir.join("env.txt");
    write_text(&env_path, &env_info())?;
    files.push(env_path);
    let zip_path = dir.with_extension("zip");
    zip_files(&files, &zip_path)?;
    let _ = fs::remove_dir_all(&dir);
    let message = if shot_path.is_empty() {
        "已停止并生成反馈包；无可用画面帧（挂机未启动或尚未收到第一帧），未附截图".to_string()
    } else {
        "已停止并生成反馈包（已附最新帧截图）".to_string()
    };
    Ok(ManualStopReport {
        shot_path,
        zip_path: zip_path.to_string_lossy().into_owned(),
        message,
    })
}

/// 生成诊断包（`generate_diag_report`）：日志 + 环境 + 崩溃记录 zip。
/// 配置里的 Webhook URL 会打码（不把带 token 的 URL 写进诊断包）。
/// G30：有最新帧时附 `screenshot.png`。
#[tauri::command(rename_all = "snake_case")]
pub fn generate_diag_report(
    host: State<'_, BotHost>,
    note: Option<String>,
) -> Result<DiagReport, String> {
    let dir = report_dir(&host, "diag")?;
    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(frame) = host.preview_frame() {
        let bytes = base64_decode(&frame.png_base64);
        let path = dir.join("screenshot.png");
        if !bytes.is_empty() && fs::write(&path, &bytes).is_ok() {
            files.push(path);
        }
    }
    let logs = host.logs(500);
    let log_text = logs
        .iter()
        .map(|l| format!("[{}] [{}] {}", l.ts, l.level, l.message))
        .collect::<Vec<_>>()
        .join("\n");
    let log_path = dir.join("runtime-log.txt");
    write_text(&log_path, &log_text)?;
    files.push(log_path);
    let env_path = dir.join("env.txt");
    let mut env = env_info();
    if let Some(n) = note.as_deref() {
        env.push_str(&format!("备注: {n}\n"));
    }
    write_text(&env_path, &env)?;
    files.push(env_path);
    // 配置（Webhook URL 打码）。
    let mut cfg_json = host.config_json();
    if let Some(notify) = cfg_json.get_mut("Notify") {
        if let Some(url) = notify.get_mut("WebhookUrl") {
            if url.as_str().is_some_and(|u| !u.is_empty()) {
                *url = serde_json::Value::String("[已隐藏]".to_string());
            }
        }
    }
    let cfg_path = dir.join("config.json");
    write_text(
        &cfg_path,
        &serde_json::to_string_pretty(&cfg_json).unwrap_or_default(),
    )?;
    files.push(cfg_path);
    // data 下的现成文件：每日统计、目标表、日志目录里的文件。
    for rel in ["daily-stats.json", "network/servers.json"] {
        let src = host.data_dir().join(rel);
        if src.is_file() {
            let dst = dir.join(rel.replace('/', "_"));
            if fs::copy(&src, &dst).is_ok() {
                files.push(dst);
            }
        }
    }
    let logs_dir = host.logs_dir();
    if let Ok(entries) = fs::read_dir(&logs_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let dst = dir.join(format!(
                    "logs_{}",
                    p.file_name().unwrap_or_default().to_string_lossy()
                ));
                if fs::copy(&p, &dst).is_ok() {
                    files.push(dst);
                }
            }
        }
    }
    let zip_path = dir.with_extension("zip");
    let count = zip_files(&files, &zip_path)?;
    let _ = fs::remove_dir_all(&dir);
    Ok(DiagReport {
        zip_path: zip_path.to_string_lossy().into_owned(),
        file_count: count,
    })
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
    let text = fs::read_to_string(&canon).map_err(|e| format!("读日志失败：{e}"))?;
    let limit = limit.unwrap_or(200).clamp(1, 1000);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let n = lines.len();
    let start = n.saturating_sub(limit);
    Ok(LogLines {
        lines: lines[start..].to_vec(),
    })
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

/// 最小 base64 解码（`preview_frame` 的 PNG base64 还原成字节；非法字符忽略）。
fn base64_decode(s: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s
        .bytes()
        .filter(|&c| val(c).is_some() || c == b'=')
        .collect();
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks(4) {
        if chunk.len() < 4 {
            break;
        }
        let mut n: u32 = 0;
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            if c == b'=' {
                pad += 1;
            } else {
                n |= (val(c).unwrap_or(0) as u32) << (18 - 6 * i);
            }
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_versions_orders_numerically() {
        assert_eq!(compare_versions("1.2.5", "1.2.4"), 1);
        assert_eq!(compare_versions("1.2.4", "1.2.5"), -1);
        assert_eq!(compare_versions("v2.0.0", "2.0.0"), 0);
        assert_eq!(compare_versions("2.0.0", "1.2.5"), 1);
        assert_eq!(compare_versions("1.10.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.2", "1.2.0"), 0);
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
    fn base64_roundtrip() {
        let bytes = b"\x89PNG\r\n\x1a\nhello";
        let encoded = crate::bot_host::base64_encode(bytes);
        let decoded = base64_decode(&encoded);
        assert_eq!(decoded, bytes);
    }

    #[test]
    fn open_path_missing_errors() {
        assert!(open_path("/definitely/not/here-12345".to_string(), false).is_err());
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
        let r = readiness_inner(&host, None);
        // Linux 上：手柄/捕获/游戏定位都不可检测，OCR 看模型文件（本机无模型 → false）。
        assert!(!r.pad_ok);
        assert!(!r.capture_ok);
        assert!(!r.game_found);
        assert!(!r.ocr_ok);
        assert!(!r.note.is_empty());
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["pad_ok"], false);
        assert_eq!(json["game_found"], false);
        assert_eq!(json["schedule_summary"], "作息调度未启用");
    }
}
