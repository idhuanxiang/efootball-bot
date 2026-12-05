//! 重启游戏的进程/窗口助手（G11，C# `BotEngine.RestartGameAsync` 的分步口径）。
//!
//! 编排（停捕获 → 杀整棵进程树 → 拉起 → 等窗口 → 重绑）放在 `bot_host.rs` 的
//! worker 循环里（它持有捕获器/停靠器/引擎）；这里只放可单测的 Win32 助手：
//! - `kill_game_tree`：taskkill 杀整棵进程树，等 15s（C# `KILL_WAIT_MS`）；
//! - `wait_for_game_window`：等窗口 120s 且客户区 >100×100（C# `WINDOW_WAIT_MS`）；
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
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
    };
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(s) => s,
        Err(_) => return false,
    };
    let mut entry = PROCESSENTRY32 {
        dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32,
        ..Default::default()
    };
    if unsafe { Process32First(snap, &mut entry) }.is_err() {
        return false;
    }
    loop {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        // PROCESSENTRY32 是 ANSI 版：szExeFile 为 [i8; 260]，按字节转 UTF-8。
        let name_bytes: Vec<u8> = entry.szExeFile[..end].iter().map(|&c| c as u8).collect();
        if String::from_utf8_lossy(&name_bytes).eq_ignore_ascii_case(GAME_EXE) {
            return true;
        }
        if unsafe { Process32Next(snap, &mut entry) }.is_err() {
            break;
        }
    }
    false
}

#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn is_game_running() -> bool {
    false
}

/// 杀整棵进程树并等进程退出。
/// 返回 `(进程已退干净, 说明)`：未退干净时调用方应放弃重启并恢复停靠
///（C# `RestartGameAsync` 同款：`if (!stopped) { ResumeParkingWatchdogAfterRestartFailure(); return false; }`）。
#[cfg(target_os = "windows")]
pub fn kill_game_tree() -> (bool, String) {
    kill_game_tree_stop_aware(|| false)
}

/// 同 `kill_game_tree`，但等待进程退出期间每 300ms 查一次 `should_stop`。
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

#[cfg(not(target_os = "windows"))]
pub fn kill_game_tree() -> (bool, String) {
    (
        false,
        "重启游戏仅支持 Windows（需杀游戏进程树）".to_string(),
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

/// 等游戏窗口出现且客户区 >100×100（C# `WaitForGameWindowAsync` 同款）。
/// `find` 由调用方传入（宿主侧的 `find_game_window`），便于单测注入假窗口。
/// 返回 `(hwnd, 标题)`；超时返回 `None`。
pub fn wait_for_game_window(
    find: &dyn Fn() -> Option<(isize, String)>,
    client_size_of: &dyn Fn(isize) -> Option<(i32, i32)>,
    timeout: Duration,
) -> Option<(isize, String)> {
    let deadline = Instant::now() + timeout;
    loop {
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
        let found = wait_for_game_window(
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
            Duration::from_secs(10),
        );
        assert_eq!(found, Some((1234, "eFootball".to_string())));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn wait_times_out_honestly() {
        let start = Instant::now();
        let found = wait_for_game_window(&|| None, &|_| None, Duration::from_millis(1100));
        assert!(found.is_none());
        // 轮询 500ms：1100ms 超时约 2–3 拍，不应无限等。
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn linux_helpers_report_unsupported() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!is_game_running());
            assert!(!is_elevated());
            assert!(!kill_game_tree().0);
        }
    }
}
