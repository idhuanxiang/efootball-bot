//! 手柄驱动/代理 DLL 进程探针与启动门禁（从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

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
