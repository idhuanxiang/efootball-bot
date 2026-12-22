//! 手柄驱动/代理 DLL 进程探针与启动门禁（从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

/// 游戏窗口对应的进程 id（`find_game_window` + `GetWindowThreadProcessId`；
/// 窗口找不到/最小化时返回 `None`，调用方按“未知”处理，不阻断）。
#[cfg(target_os = "windows")]
pub(super) fn game_pid_from_window() -> Option<u32> {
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
///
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
                if written.is_none_or(|w| t > w) {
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
pub(super) fn check_pad_backend_gate(
    host: &BotHost,
    backend: PadBackendKind,
) -> Result<Option<String>, String> {
    match backend {
        PadBackendKind::Viiper => {
            v2_input::viiper::start_readiness(bundled_viiper_path().as_deref()).map_err(|issue| {
                format!("[VIIPER_SETUP:{}] {}", issue.code(), issue.message())
            })?;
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
