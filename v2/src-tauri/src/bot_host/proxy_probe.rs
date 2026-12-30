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
    let mut complete = false;
    if unsafe { Module32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            if let Some(p) = wide_to_path(&entry.szExePath) {
                paths.push(p);
            }
            if let Err(err) = unsafe { Module32NextW(snap, &mut entry) } {
                complete = err.code() == windows::core::HRESULT::from_win32(windows::Win32::Foundation::ERROR_NO_MORE_FILES.0);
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
    (if loaded || complete { Some(loaded) } else { None }, deployed_after_start)
}

/// Only the selected live game process may lend evidence to its settings badge.
#[cfg(any(windows, test))]
fn select_status_pid(pids: &[u32], window_pid: Option<u32>) -> Option<u32> {
    window_pid.filter(|pid| pids.contains(pid))
        .or_else(|| (pids.len() == 1).then(|| pids[0]))
}

#[cfg(any(windows, test))]
fn read_belongs_to_process(
    expected_pid: u32, reported_pid: u32, calls: u32, seen_tick: i64,
    now_tick: u64, process_age_ms: u64,
) -> bool {
    expected_pid != 0 && expected_pid == reported_pid && calls > 0 && seen_tick > 0
        && now_tick.checked_sub(seen_tick as u64).is_some_and(|age| age <= process_age_ms)
}

/// A prior actual GetState read proves the selected process loaded the
/// proxy; it does not say the game is still polling or the writer is active.
/// Validate its timestamp against the live process creation time to reject
/// cached PID reuse. Read-only mapping access is the fallback when module
/// enumeration is denied (e.g. different process integrity levels).
#[cfg(windows)]
pub(crate) fn settings_proxy_module(pids: &[u32]) -> (Option<bool>, bool) {
    let Some(pid) = select_status_pid(pids, game_pid_from_window()) else { return (None, false); };
    let (loaded, deployed_after_start) = probe_proxy_module(pid);
    let started = process_start_time(pid);
    // Limited process-image query often succeeds even when ToolHelp fails.
    // Check this actual game's directory: a fresh replacement must not be
    // hidden by historic reads from the still-running, old loaded image.
    let changed = process_image_dir(pid).zip(started).is_some_and(|(dir, started)| {
        ["xinput1_3.dll", "xinput1_4.dll", "xinput_proxy.ini"].into_iter().any(|name| {
            std::fs::metadata(dir.join(name)).ok().and_then(|m| m.modified().ok())
                .is_some_and(|written| written > started + Duration::from_secs(1))
        })
    });
    let restart = deployed_after_start || changed;
    if loaded == Some(true) {
        return (loaded, restart);
    }
    let proven = (|| {
        let age = SystemTime::now().duration_since(started?).ok()?.as_millis().try_into().ok()?;
        let reply = v2_input::shm::existing_proxy_reply(v2_input::pad::SHM_NAME)?;
        let seen = i64::try_from(reply.seen_at_ms?).ok()?;
        let confirmed = read_belongs_to_process(
            pid, reply.pid, reply.state_calls, seen, v2_input::shm::tick_ms(), age,
        );
        confirmed.then_some(true)
    })();
    (proven.or(loaded), restart)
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

/// Read the live image path with query-only access, not a module snapshot.
#[cfg(windows)]
fn process_image_dir(pid: u32) -> Option<PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut chars = vec![0u16; 32768];
    let mut len = chars.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(chars.as_mut_ptr()), &mut len)
    }.is_ok();
    unsafe { let _ = CloseHandle(handle); }
    if !ok || len == 0 || len as usize > chars.len() { return None; }
    let image = PathBuf::from(String::from_utf16_lossy(&chars[..len as usize]));
    image.parent().map(Path::to_path_buf)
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

#[cfg(test)]
mod settings_status_tests {
    use super::*;
    #[test]
    fn selects_actual_window_or_only_live_game_without_guessing() {
        assert_eq!(select_status_pid(&[11, 22], Some(22)), Some(22));
        assert_eq!(select_status_pid(&[11, 22], None), None);
        assert_eq!(select_status_pid(&[11, 22], Some(33)), None);
        assert_eq!(select_status_pid(&[22], None), Some(22));
    }

    #[test]
    fn historic_reads_only_prove_the_same_current_process_loaded_proxy() {
        assert!(read_belongs_to_process(22, 22, 5, 10_000, 15_000, 8_000));
        assert!(!read_belongs_to_process(22, 23, 5, 10_000, 15_000, 8_000));
        assert!(!read_belongs_to_process(22, 22, 5, 10_000, 15_000, 3_000));
        assert!(!read_belongs_to_process(22, 22, 0, 10_000, 15_000, 8_000));
        assert!(!read_belongs_to_process(22, 22, 5, 16_000, 15_000, 8_000));
    }
}
