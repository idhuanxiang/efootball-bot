//! 重启游戏的进程/窗口助手（G11，C# `BotEngine.RestartGameAsync` 的分步口径）。
//!
//! 编排（停捕获 → 杀整棵进程树 → 拉起 → 等窗口 → 重绑）放在 `bot_host.rs` 的
//! worker 循环里（它持有捕获器/停靠器/引擎）；这里只放可单测的 Win32 助手：
//! - `kill_game_tree_stop_aware`：taskkill 杀整棵进程树，等 15s（C# `KILL_WAIT_MS`）；
//! - `wait_for_game_window_stop_aware`：可取消地等窗口 120s 且客户区 >100×100（C# `WINDOW_WAIT_MS`）；
//! - `is_elevated`：是否提权（未提权时杀进程/移窗口可能被 UIPI 挡，报错要明说）。
//!
//! 超时取值的合理性（与 C# 对照）：杀进程等 15s——正常退出 1–2s，
//! 15s 是“写存档/等子进程”的宽限；等窗口 120s——C# 注释“实测 20–60s，
//! 留 120s 余量”（Steam 冷启 + 游戏自检 + 着色器编译都可能拖到一分钟以上），
//! 120s 内等不到再放弃才是对的，缩短会误杀正常启动。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 杀进程树后等进程退出的上限（C# `KILL_WAIT_MS = 15000`）。
pub const KILL_WAIT: Duration = Duration::from_secs(15);
/// 等游戏窗口出现的上限（C# `WINDOW_WAIT_MS = 120000`）。
pub const WINDOW_WAIT: Duration = Duration::from_secs(120);
/// 等窗口时轮询间隔。
pub const WINDOW_POLL: Duration = Duration::from_millis(500);
/// 窗口客户区最小边（C# `MinClientW/H = 100`）。
pub const MIN_CLIENT_SIZE: i32 = 100;

/// 游戏主进程名（C# `GameProcesses.GameExeName`）。
pub const GAME_EXE: &str = "eFootball.exe";

/// 游戏进程是否在跑（ToolHelp 快照按名查）。
#[cfg(target_os = "windows")]
#[must_use]
pub fn is_game_running() -> bool {
    game_presence().unwrap_or(false)
}

/// Recovery may erase a journal only when the process inventory was
/// successfully checked, never when enumeration failed.
#[cfg(target_os = "windows")]
pub(crate) fn game_presence() -> Result<bool, String> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::Foundation::ERROR_NO_MORE_FILES;
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|e| format!("进程快照失败：{e}"))?;
    struct SnapGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for SnapGuard {
        fn drop(&mut self) { unsafe { let _ = windows::Win32::Foundation::CloseHandle(self.0); } }
    }
    let _guard = SnapGuard(snap);
    let mut entry = PROCESSENTRY32 {
        dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32,
        ..Default::default()
    };
    let end_of_list = |e: &windows::core::Error| e.code() == windows::core::HRESULT::from_win32(ERROR_NO_MORE_FILES.0);
    if let Err(e) = unsafe { Process32First(snap, &mut entry) } {
        return if end_of_list(&e) { Ok(false) } else { Err(format!("枚举进程失败：{e}")) };
    }
    loop {
        let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        let name_bytes: Vec<u8> = entry.szExeFile[..end].iter().map(|&c| c as u8).collect();
        if crate::tools::GAME_PROCESS_NAMES.iter().any(|name| name.eq_ignore_ascii_case(&String::from_utf8_lossy(&name_bytes))) {
            return Ok(true);
        }
        if let Err(e) = unsafe { Process32Next(snap, &mut entry) } {
            return if end_of_list(&e) { Ok(false) } else { Err(format!("枚举进程中断：{e}")) };
        }
    }
}

#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn is_game_running() -> bool {
    false
}

/// 杀整棵进程树并等进程退出；等待期间每 300ms 检查一次 `should_stop`。
/// 用户点停止时立刻返回，不再把 worker 拖满 15s（G11 唯一不可中断的等待）。
/// 返回第二个元素以「已取消」开头时，调用方应直接放弃重启而不是当成失败。
#[cfg(target_os = "windows")]
pub fn kill_game_tree_stop_aware<F>(should_stop: F) -> (bool, String)
where
    F: Fn() -> bool,
{
    use std::process::Command;
    // taskkill 是控制台程序：不加 CREATE_NO_WINDOW 会闪一个黑窗口。
    // 游戏重启（G11）是挂机中途的常规操作，用户不应看到命令行闪现。
    let mut cmd = Command::new("taskkill");
    v2_core::hide_console_window(&mut cmd);
    let out = cmd.args(["/F", "/T", "/IM", GAME_EXE]).output();
    match out {
        Ok(o) if !o.status.success() => {
            // 128 = 找不到进程：本来就没在跑，算已退干净。
            let stderr = String::from_utf8_lossy(&o.stderr);
            if o.status.code() == Some(128)
                || stderr.contains("找不到")
                || stderr.contains("not found")
            {
                return (true, "游戏进程本来就不在跑".to_string());
            }
            // taskkill 失败仍继续等：可能进程正在自己退出。
        }
        Err(e) => return (false, format!("taskkill 启动失败：{e}")),
        _ => {}
    }
    let deadline = Instant::now() + KILL_WAIT;
    while Instant::now() < deadline {
        if !is_game_running() {
            return (true, "游戏进程已退出".to_string());
        }
        if should_stop() {
            return (false, "已取消（用户停止，不等游戏退出）".to_string());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    (
        false,
        "15s 内游戏进程未退干净（可能卡在写存档/子进程），放弃重启".to_string(),
    )
}

/// 当前进程是否已提权（管理员）。未提权时杀高权限游戏进程 / 移窗口
/// 可能被 UIPI 挡住，调用方应在报错里明说这一点。
#[cfg(target_os = "windows")]
#[must_use]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    let elevated = ok.is_ok() && elevation.TokenIsElevated != 0;
    let _ = unsafe { CloseHandle(token) };
    elevated
}

#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn is_elevated() -> bool {
    false
}

/// 指定进程是否已提权。`None` = 拿不到（pid 为 0、进程已退出，
/// 或被权限挡住打不开句柄）——调用方必须把它当“未知”，不能当 false。
///
/// 用途：判断游戏是不是以管理员启动。游戏提权 + 本程序未提权时，
/// UIPI 不允许本程序 `SetWindowPos` 移动游戏窗口（停靠必然失败）、
/// 也不允许结束它的进程（重启游戏必然失败），要在开跑前就提示，
/// 而不是等会话启动后在日志里报一句。
#[cfg(target_os = "windows")]
#[must_use]
pub fn is_process_elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut token = HANDLE::default();
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.is_ok();
    let _ = unsafe { CloseHandle(process) };
    if !opened {
        return None;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    let _ = unsafe { CloseHandle(token) };
    ok.ok().map(|_| elevation.TokenIsElevated != 0)
}

#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn is_process_elevated(_pid: u32) -> Option<bool> {
    None
}

/// 以管理员身份重启自身（`runas` verb，弹一次 UAC）。
///
/// 只负责把新实例拉起来，**不负责退出当前进程**——命令层会延时退出，
/// 让前端先收到返回值（否则前端等一个永远不会结算的 Promise）。
/// 不带额外参数：新实例是完整 GUI，不继承 `--pad-config` 之类的任务模式。
///
/// 用户点“否”返回明确 Err（UAC 取消不是成功）。
#[cfg(target_os = "windows")]
pub fn relaunch_elevated() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    let file: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let params: Vec<u16> = "--relaunch".encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        // ERROR_CANCELLED (1229) 经 HRESULT_FROM_WIN32 包成 0x800704C7。
        let code = e.code().0;
        if code == -2147023673 {
            "已取消提权（UAC 被拒绝）".to_string()
        } else {
            format!("提权重启失败（0x{:08X}）", code as u32)
        }
    })
}

#[cfg(not(target_os = "windows"))]
pub fn relaunch_elevated() -> Result<(), String> {
    Err("提权重启仅支持 Windows".to_string())
}

/// 等游戏窗口出现且客户区 >100×100（C# `WaitForGameWindowAsync` 同款）。
/// `find` 由调用方传入（宿主侧的 `find_game_window`），便于单测注入假窗口。
/// 返回 `(hwnd, 标题)`；超时或停止时返回 `None`。
pub(crate) fn wait_for_game_window_stop_aware(
    find: &dyn Fn() -> Option<(isize, String)>,
    client_size_of: &dyn Fn(isize) -> Option<(i32, i32)>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Option<(isize, String)> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Some((hwnd, title)) = find() {
            if let Some((w, h)) = client_size_of(hwnd) {
                if w > MIN_CLIENT_SIZE && h > MIN_CLIENT_SIZE {
                    return Some((hwnd, title));
                }
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(WINDOW_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn wait_returns_when_client_big_enough() {
        let calls = AtomicUsize::new(0);
        let found = wait_for_game_window_stop_aware(
            &|| Some((1234, "eFootball".to_string())),
            &|_| {
                // 前两次客户区太小（启动中），第三次达标。
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    Some((50, 50))
                } else {
                    Some((1280, 720))
                }
            },
            &AtomicBool::new(false),
            Duration::from_secs(10),
        );
        assert_eq!(found, Some((1234, "eFootball".to_string())));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn wait_times_out_honestly() {
        let start = Instant::now();
        let found = wait_for_game_window_stop_aware(
            &|| None,
            &|_| None,
            &AtomicBool::new(false),
            Duration::from_millis(1100),
        );
        assert!(found.is_none());
        // 轮询 500ms：1100ms 超时约 2–3 拍，不应无限等。
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn wait_cancels_before_reading_a_window() {
        let found = wait_for_game_window_stop_aware(
            &|| panic!("must not inspect the window after stop"),
            &|_| None,
            &AtomicBool::new(true),
            Duration::from_secs(120),
        );
        assert!(found.is_none());
    }

    #[test]
    fn linux_helpers_report_unsupported() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!is_game_running());
            assert!(!is_elevated());
        }
    }
}
