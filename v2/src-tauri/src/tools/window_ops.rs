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
    // Normal capture still excludes iconic windows and retains the existing
    // title fallback. Manual rescue uses a stricter independent entry point.
    find_window_candidate(false, false).ok().flatten().map(|(hwnd, _)| hwnd)
}

#[cfg(any(test, target_os = "windows"))]
fn candidate_policy(visible: bool, iconic: bool, verified: bool, allow_minimized: bool, require_verified: bool) -> bool {
    visible && (!iconic || allow_minimized) && (verified || !require_verified)
}
#[cfg(target_os = "windows")]
fn find_window_candidate(
    allow_minimized: bool,
    require_verified: bool,
) -> Result<Option<(windows::Win32::Foundation::HWND, u32)>, String> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible,
    };
    struct Candidate {
        hwnd: HWND,
        pid: u32,
        verified: bool,
        iconic: bool,
        area: i64,
    }
    struct Found {
        candidates: Vec<Candidate>,
        own_pid: u32,
        allow_minimized: bool,
        require_verified: bool,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut Found) };
        let iconic = unsafe { IsIconic(hwnd) }.as_bool();
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || (!found.allow_minimized && iconic) {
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
        if pid == 0 || pid == found.own_pid {
            return BOOL::from(true);
        }
        let exe = crate::parker::process_name_of_hwnd(hwnd);
        if is_non_game_window(&title, &exe) {
            return BOOL::from(true);
        }
        let verified = GAME_PROCESS_NAMES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&exe));
        if !candidate_policy(true, iconic, verified, found.allow_minimized, found.require_verified) {
            return BOOL::from(true);
        }
        let mut rect = RECT::default();
        let area = if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
            (rect.right - rect.left).max(0) as i64 * (rect.bottom - rect.top).max(0) as i64
        } else {
            0
        };
        found.candidates.push(Candidate {
            hwnd,
            pid,
            verified,
            iconic,
            area,
        });
        BOOL::from(true)
    }
    let mut found = Found {
        candidates: Vec::new(),
        own_pid: unsafe { GetCurrentProcessId() },
        allow_minimized,
        require_verified,
    };
    unsafe { EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut Found as isize)) }
        .map_err(|e| format!("游戏窗口枚举失败：{e}"))?;
    Ok(found
        .candidates
        .into_iter()
        .max_by_key(|c| (c.verified, !c.iconic, c.area))
        .map(|c| (c.hwnd, c.pid)))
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
                if pid == 0 || pid == found.own_pid {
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
        if running {
            return Err("挂机运行中无法拉回窗口（会与后台停靠看门狗冲突），请先停止挂机".into());
        }
        let park = crate::parker::restore_from_record_with_retry(data_dir);
        let park_restored = match park {
            crate::parker::RestoreOutcome::Restored(_, _) => true,
            crate::parker::RestoreOutcome::Failed(e) => return Err(e),
            crate::parker::RestoreOutcome::NoRecord
            | crate::parker::RestoreOutcome::CorruptRecord
            | crate::parker::RestoreOutcome::GameClosed => false,
        };
        crate::window720::recover_pending_windows(data_dir)?;
        // Do not use the capture finder here: it rejects minimized windows
        // and can return a title-only match when process verification fails.
        let (hwnd, owner_pid) = find_window_candidate(true, true)?
            .ok_or("未找到身份已核实的游戏窗口（游戏可能未运行或进程无法读取）")?;
        let visible = restore_visible_window(hwnd, owner_pid, || {
            let exe = crate::parker::process_name_of_hwnd(hwnd);
            GAME_PROCESS_NAMES.iter().any(|name| name.eq_ignore_ascii_case(&exe))
        })?;
        Ok(OkMessage {
            ok: true,
            message: if park_restored {
                format!("已核验停靠恢复、原窗口恢复及可见状态；{visible}")
            } else {
                visible
            },
        })
    }
}

/// Only manual rescue may restore an iconic window. Verify the actual window
/// identity before every mutation and success; success of ShowWindow/SetWindowPos
/// alone is not evidence that the game window is visible.
#[cfg(target_os = "windows")]
fn restore_visible_window(
    hwnd: windows::Win32::Foundation::HWND,
    owner_pid: u32,
    verified_process: impl Fn() -> bool,
) -> Result<String, String> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, SetWindowPos,
        ShowWindowAsync, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
    };
    let same = || owner_pid != 0 && unsafe { IsWindow(Some(hwnd)) }.as_bool()
        && crate::window720::window_pid(hwnd.0 as isize) == owner_pid && verified_process()
        && crate::window720::window_pid(hwnd.0 as isize) == owner_pid;
    let read_visible_rect = || -> Result<(RECT, bool), String> {
        if !same() { return Err("恢复过程中原游戏窗口身份已改变".into()); }
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|e| format!("读取窗口位置失败：{e}"))?;
        let on_monitor = rect.right > rect.left && rect.bottom > rect.top
            && !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.0.is_null();
        if crate::parker::window_layered_alpha(hwnd) == Some(0) {
            return Err("游戏窗口仍完全透明，缺少可核实的可见状态；未修改未知透明样式".into());
        }
        Ok((rect, on_monitor && unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }))
    };
    if !same() { return Err("无法核实原游戏窗口身份，拒绝找回".into()); }
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    if minimized {
        if !unsafe { ShowWindowAsync(hwnd, SW_RESTORE) }.as_bool() {
            return Err("无法请求还原最小化游戏窗口".into());
        }
        for _ in 0..12 {
            if !same() { return Err("还原最小化窗口时游戏身份已改变".into()); }
            if !unsafe { IsIconic(hwnd) }.as_bool() { break; }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    let (rect, visible) = read_visible_rect()?;
    if visible {
        return Ok(if minimized { "已核验游戏窗口退出最小化并可见".into() }
            else { "游戏窗口已在屏幕内，无需找回".into() });
    }
    if !unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() } {
        return Err("游戏窗口尚未还原到可见状态，请检查游戏后重试".into());
    }
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let cx = ((sx - w) / 2).max(0);
    let cy = ((sy - h) / 2).max(0);
    if !same() { return Err("移动前原游戏窗口身份已改变".into()); }
    unsafe { SetWindowPos(hwnd, None, cx, cy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }
        .map_err(|e| format!("移动窗口失败：{e}"))?;
    for _ in 0..12 {
        let (actual, visible) = read_visible_rect()?;
        if visible { return Ok(format!("已核验游戏窗口移回可见屏幕 ({}, {})", actual.left, actual.top)); }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Err("移回游戏窗口后可见状态未核实，请重试".into())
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


#[cfg(test)]
mod rescue_tests {
    use super::*;

    #[test]
    fn manual_rescue_admits_minimized_without_title_only_fallback() {
        assert!(!candidate_policy(true, true, true, false, false), "capture excludes minimized");
        assert!(candidate_policy(true, true, true, true, true), "manual rescue admits minimized");
        assert!(!candidate_policy(true, true, false, true, true), "title only is not a verified target");
        assert!(!candidate_policy(false, true, true, true, true), "hidden window is not a verified target");
        assert!(candidate_policy(true, false, false, false, false), "normal capture fallback unchanged");
    }

    #[cfg(windows)]
    #[test]
    fn rescue_minimized_dummy_rejects_wrong_owner_then_verifies_visible() {
        use windows::core::w;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, IsIconic, IsWindowVisible, PeekMessageW,
            ShowWindow, TranslateMessage, MSG, PM_REMOVE, WINDOW_EX_STYLE, WS_POPUP, WS_VISIBLE,
            SW_SHOWMINNOACTIVE,
        };
        // The real game or another app owns a separate message loop. Test
        // ShowWindowAsync against a pumping dummy window rather than the
        // test harness's idle thread (which cannot process the posted restore).
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_worker = stop.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let pump = std::thread::spawn(move || {
            let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("manual rescue fixture"),
                WS_POPUP | WS_VISIBLE, 30, 40, 640, 360, None, None, None, None) }.unwrap();
            let _ = unsafe { ShowWindow(h, SW_SHOWMINNOACTIVE) };
            tx.send(h.0 as isize).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut msg = MSG::default();
            while !stop_worker.load(std::sync::atomic::Ordering::Acquire) && std::time::Instant::now() < deadline {
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    let _ = unsafe { TranslateMessage(&msg) };
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            unsafe { DestroyWindow(h) }.unwrap();
        });
        let h = HWND(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap() as _);
        let pid = std::process::id();
        let result = || {
            assert!(unsafe { IsIconic(h) }.as_bool());
            assert!(restore_visible_window(h, pid.wrapping_add(1), || true).is_err());
            assert!(restore_visible_window(h, pid, || false).is_err());
            assert!(unsafe { IsIconic(h) }.as_bool(), "wrong HWND/process must remain untouched");
            restore_visible_window(h, pid, || true).unwrap();
            assert!(unsafe { IsWindowVisible(h) }.as_bool());
            assert!(!unsafe { IsIconic(h) }.as_bool());
        };
        let result = std::panic::catch_unwind(result);
        stop.store(true, std::sync::atomic::Ordering::Release);
        pump.join().unwrap();
        result.unwrap();
        assert!(restore_visible_window(h, pid, || true).is_err());
    }
}