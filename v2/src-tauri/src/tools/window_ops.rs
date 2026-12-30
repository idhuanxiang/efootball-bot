use super::*;

// ---------------------------------------------------------------------------
// 窗口操作（Windows-only Win32；Linux 返回 Err 说明不支持）
// ---------------------------------------------------------------------------

/// 游戏进程的可执行名（C# `GameFrameGrabber` / `BackgroundParker` 同款三别名，
/// 大小写不敏感；`efootballsteam` 是 Steam 版别名）。
#[cfg(any(test, target_os = "windows"))]
pub(crate) const GAME_PROCESS_NAMES: [&str; 3] = ["eFootball.exe", "eFootball2024.exe", "efootballsteam.exe"];

/// 排除已知非游戏窗口（如 C# 挂机助手、浏览器、资源管理器等标题含 `eFootball` 的窗口）。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn is_non_game_window(title: &str, exe: &str) -> bool {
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
        match crate::parker::restore_from_record_with_retry(data_dir) {
            crate::parker::RestoreOutcome::Restored(x, y) => {
                crate::window720::recover_pending_windows(data_dir)?;
                return Ok(OkMessage {
                    ok: true,
                    message: format!("已核验停靠恢复 ({x}, {y}) 及原窗口恢复"),
                });
            }
            crate::parker::RestoreOutcome::Failed(e) => return Err(e),
            crate::parker::RestoreOutcome::NoRecord
            | crate::parker::RestoreOutcome::CorruptRecord
            | crate::parker::RestoreOutcome::GameClosed => {}
        }
        crate::window720::recover_pending_windows(data_dir)?;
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
pub(super) fn fix_fullscreen_inner() -> Result<OkMessage, String> {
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


pub(super) fn inspect_game_window_mode() -> Option<String> {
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

