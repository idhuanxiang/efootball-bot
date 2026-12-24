//! 权限自检、开跑前预检、提权重启（v2 以 asInvoker 运行）。
//!
//! 为什么需要这三条命令：游戏 `eFootball.exe` 是管理员启动的，而 v2 的
//! `app.manifest` 是 `asInvoker`（不强制每次启动弹 UAC，这是有意选择——
//! v2 主推的进程内代理根本不需要管理员）。但 Windows 的 UIPI 不允许低权限
//! 进程 `SetWindowPos` 移动高权限进程的窗口、也不允许结束它的进程，于是
//! 普通权限下这三件事必然失败：
//!
//! - 后台停靠（`SetWindowPos` → 0x80070005，日志「停靠失败（继续前台挂机）」）
//! - 重启游戏（`taskkill` 拒绝访问，等满 15s 超时）
//! - ViGEm（`CreateFile("\\.\ViGEmBus")` → err=5，`vigem_connect` 回 0x20000000）
//!
//! C# 原版是 `requireAdministrator`，所以它从来没有这些现象。处理方式不是
//! 把 v2 也强制提权（对只用前台挂机的人是倒退，还牵连自动更新），而是：
//! 设置页在「后台停靠」「ViGEm」这两处显示「需要管理员」+ 一键提权重启，
//! 开始挂机前再做一次预检，把「移不动窗口」这件事在开跑前说清楚。

use serde::Serialize;
use tauri::State;

use crate::bot_host::BotHost;
use crate::restart::{is_elevated, is_process_elevated};

/// 本进程与游戏进程的权限状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ElevationInfo {
    /// 本程序是否以管理员运行。
    pub elevated: bool,
    /// 是否找到游戏窗口（找不到时 `game_elevated` 恒为 null）。
    pub game_running: bool,
    /// 游戏是否提权：`null` = 未知（进程已退出或句柄打不开）。
    pub game_elevated: Option<bool>,
}

/// 开始挂机前的预检结果。`blocked = true` 表示开了后台停靠但移不动窗口，
/// 前端应弹自家对话框让用户三选一（继续前台 / 去提权 / 关掉停靠），
/// 而不是等会话启动后在日志里写一句 warn。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ParkPreflight {
    pub park_enabled: bool,
    pub elevated: bool,
    pub game_running: bool,
    pub game_elevated: Option<bool>,
    pub blocked: bool,
    /// 给用户看的一句话原因（blocked 时非空）。
    pub reason: String,
}

/// 游戏进程 pid（经游戏主窗口反查）。找不到窗口返回 None——
/// 此时无法判断游戏权限，按“未知”处理，不阻断。
#[cfg(target_os = "windows")]
fn game_pid() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let hwnd = crate::tools::find_game_window()?;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

#[cfg(not(target_os = "windows"))]
fn game_pid() -> Option<u32> {
    None
}

/// 可以确定「移不动游戏窗口」吗？
///
/// 两种成立的情况：
/// 1. 查到游戏确实提权（`Some(true)`）；
/// 2. 窗口在、但进程句柄打不开（`None`）——普通权限查提权进程用的是
///    `PROCESS_QUERY_LIMITED_INFORMATION`，微软设计上对高完整性进程也放行，
///    连它都被拒说明进程有更强的保护（eFootball 带反作弊），这种情况下
///    `SetWindowPos` 必然也被挡。窗口在 = 进程活着，排除“进程已退出”。
fn cannot_move_game_window(info: &ElevationInfo) -> bool {
    match info.game_elevated {
        Some(true) => true,
        None => info.game_running,
        Some(false) => false,
    }
}

fn collect() -> ElevationInfo {
    let elevated = is_elevated();
    match game_pid() {
        Some(pid) => ElevationInfo {
            elevated,
            game_running: true,
            game_elevated: is_process_elevated(pid),
        },
        None => ElevationInfo {
            elevated,
            game_running: false,
            game_elevated: None,
        },
    }
}

/// 本程序 / 游戏的提权状态（设置页显示提示用，也是「是否给出提权按钮」的依据）。
#[tauri::command(rename_all = "snake_case")]
pub fn get_elevation() -> ElevationInfo {
    collect()
}

/// 开始挂机前的停靠预检。
///
/// 判定只有一条：**开了后台停靠 + 本程序未提权 + 游戏已提权** → 移不动窗口。
/// 游戏没跑（找不到窗口）时不拦——那时候窗口还不存在，停靠要等会话里
/// 找到窗口才发生，届时再看（`park_preflight` 会在开始前被再调一次）。
#[tauri::command(rename_all = "snake_case")]
pub fn park_preflight(host: State<'_, BotHost>) -> ParkPreflight {
    preflight_for(&host)
}

/// 以管理员身份重启本程序（弹一次 UAC）。
///
/// 返回 Ok 后由本命令**延时退出当前进程**：runas 拉起新实例要 1~2 秒，
/// 立刻退出会让前端等一个永远不结算的 Promise（GitHub 页「检查中…」就是
/// 这个坑）。这里先回包，1.2 秒后走 `AppHandle::exit`，让 Tauri 正常清理
/// （停靠还原、手柄恢复这些 on_exit 逻辑都还在）。
#[tauri::command(rename_all = "snake_case")]
pub fn relaunch_elevated(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    crate::restart::relaunch_elevated()?;
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1200));
        if let Some(host) = handle.try_state::<crate::bot_host::BotHost>() {
            host.shutdown();
        }
        crate::audio::restore_game_audio_before_exit();
        handle.exit(0);
    });
    Ok(())
}

/// 供内部（非命令）调用的预检，避免 `State` 抽取在别处用不了。
pub fn preflight_for(host: &BotHost) -> ParkPreflight {
    let info = collect();
    let park_enabled = host.load_config().background_parking.enabled;
    let blocked = park_enabled && !info.elevated && cannot_move_game_window(&info);
    let reason = if !blocked {
        String::new()
    } else if info.game_elevated == Some(true) {
        "游戏以管理员身份运行，本程序不是管理员，无法把游戏窗口移出屏幕".to_string()
    } else {
        // 句柄打不开：查不到权限，但窗口确实在，普通权限同样移不动。
        "游戏以更高权限运行（进程受保护，查不到权限状态），本程序不是管理员，无法把游戏窗口移出屏幕".to_string()
    };
    ParkPreflight {
        park_enabled,
        elevated: info.elevated,
        game_running: info.game_running,
        game_elevated: info.game_elevated,
        blocked,
        reason,
    }
}
