use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use windows::{
    core::w,
    Win32::{
        Foundation::{HANDLE, HWND, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::WindowsAndMessaging::*,
    },
};

const MARK: windows::core::PCWSTR = w!("eFootballBot.Window720.v1");
const TARGET: (i32, i32) = (1280, 720);

/// 解析挂机窗口分辨率配置（游戏原生四档 16:9 窗口分辨率）。
pub fn parse_resolution(spec: &str) -> (i32, i32) {
    match spec.trim() {
        "1280x720" => (1280, 720),
        "1600x900" => (1600, 900),
        "1920x1080" => (1920, 1080),
        "2240x1260" => (2240, 1260),
        _ => TARGET,
    }
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    hwnd: isize,
    pid: u32,
    style: i32,
    show: u32,
    flags: u32,
    normal: [i32; 4],
    min: [i32; 2],
    max: [i32; 2],
    #[serde(default)]
    outer: Option<[i32; 4]>,
    #[serde(default)]
    client: Option<[i32; 2]>,
}
fn placement() -> WINDOWPLACEMENT {
    WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    }
}
fn pid(h: HWND) -> u32 {
    let mut p = 0;
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut p));
    }
    p
}
fn size(h: HWND) -> Result<(i32, i32), String> {
    let mut r = RECT::default();
    unsafe { GetClientRect(h, &mut r) }.map_err(|e| e.to_string())?;
    Ok((r.right - r.left, r.bottom - r.top))
}
fn corrected(outer: (i32, i32), client: (i32, i32), target: (i32, i32)) -> Result<(i32, i32), String> {
    let dx = outer.0.saturating_sub(client.0);
    let dy = outer.1.saturating_sub(client.1);
    if !(0..=512).contains(&dx) || !(0..=512).contains(&dy) || client.0 <= 0 || client.1 <= 0 {
        return Err("窗口边框尺寸异常".into());
    }
    match (target.0.checked_add(dx), target.1.checked_add(dy)) {
        (Some(w), Some(h)) if target.0 > 0 && target.1 > 0 => Ok((w, h)),
        _ => Err("恢复目标窗口尺寸异常".into()),
    }
}
// Preserve intentional placement unless the title / top of the client is
// unreachable (e.g. an external display was unplugged while parked).
pub(crate) fn reachable_origin([x, y, w, h]: [i32; 4], work: RECT) -> (i32, i32) {
    if x.saturating_add(w) >= work.left + 48 && x <= work.right - 48
        && y >= work.top && y <= work.bottom - 32 {
        return (x, y);
    }
    (work.left + (work.right - work.left - w).max(0) / 2,
     work.top + (work.bottom - work.top - h).max(0) / 2)
}

fn path(dir: &Path) -> PathBuf {
    dir.join("window-720-v1.json")
}

pub(crate) fn recovery_pending(dir: &Path) -> bool {
    match std::fs::metadata(path(dir)) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
pub(crate) fn verified_capture_window(raw: isize) -> Option<HWND> {
    let h = HWND(raw as _);
    if raw == 0 || !game(h) || unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(h).as_bool() } {
        return None;
    }
    size(h).ok().filter(|&(w, height)| w > 100 && height > 100).map(|_| h)
}

fn plain_popup(style: u32) -> bool {
    style & (WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_CHILD).0 == WS_POPUP.0
}

/// The render gate may accept a frameless window only while this resize
/// owns its recovery marker. An arbitrary fullscreen popup is not ready.
pub(crate) fn is_prepared_window(raw: isize) -> bool {
    let h = HWND(raw as _);
    raw != 0 && unsafe {
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        if style & (WS_CAPTION | WS_POPUP | WS_MINIMIZE | WS_MAXIMIZE).0 == WS_CAPTION.0 {
            return true;
        }
        let owner = GetPropW(h, MARK).0 as usize;
        owner != 0 && plain_popup(style) && style & (WS_MINIMIZE | WS_MAXIMIZE).0 == 0
            && owner == pid(h) as usize
    }
}

pub(crate) fn window_pid(raw: isize) -> u32 {
    if raw == 0 {
        return 0;
    }
    pid(HWND(raw as _))
}

pub(crate) fn monitor_bounds_of(raw: isize) -> Option<((i32, i32), (i32, i32))> {
    let h = HWND(raw as _);
    if raw == 0 {
        return None;
    }
    let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool().then(|| {
        (
            (
                mi.rcMonitor.right - mi.rcMonitor.left,
                mi.rcMonitor.bottom - mi.rcMonitor.top,
            ),
            (
                mi.rcWork.right - mi.rcWork.left,
                mi.rcWork.bottom - mi.rcWork.top,
            ),
        )
    })
}

pub(crate) fn is_minimized(raw: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    raw != 0 && unsafe { IsIconic(HWND(raw as _)).as_bool() }
}

pub(crate) fn is_window_hung(raw: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    raw != 0 && unsafe { IsHungAppWindow(HWND(raw as _)).as_bool() }
}

pub(crate) fn restore_minimized_game(raw: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindowAsync, SW_SHOWNOACTIVATE};
    let h = HWND(raw as _);
    game(h) && unsafe { IsIconic(h).as_bool() && ShowWindowAsync(h, SW_SHOWNOACTIVATE).as_bool() }
}

fn game(h: HWND) -> bool {
    #[cfg(test)]
    {
        pid(h) == std::process::id()
    }
    #[cfg(not(test))]
    {
        let name = crate::parker::process_name_of_hwnd(h);
        crate::tools::GAME_PROCESS_NAMES.iter().any(|candidate| candidate.eq_ignore_ascii_case(&name))
    }
}
fn protect_fullscreen(foreground: bool, framed: bool, fullscreen: Option<bool>) -> bool {
    foreground && !framed && fullscreen != Some(false)
}

fn repaint_client(h: HWND) {
    use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RDW_NOERASE};
    // Request a fresh client without painting the class's white background
    // over the swap chain or waiting for the game's message pump.
    let _ = unsafe { RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_FRAME | RDW_NOERASE | RDW_ALLCHILDREN) };
}

fn apply(h: HWND, style: i32, target: (i32, i32)) -> Result<(), String> {
    use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    unsafe {
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        // Adding WS_CAPTION to a native UE popup also adds a white dialog
        // frame around its swapchain. Preserve the game's frameless style.
        let base = style as u32 & !(WS_MAXIMIZE | WS_MINIMIZE).0;
        let resized = if plain_popup(base) {
            base
        } else {
            (base & !WS_POPUP.0) | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0
        };
        // Apply the non-client style and target size together. A style-only
        // FRAMECHANGED first shrinks the old client, leaving copied edges.
        let mut outer = RECT { right: target.0, bottom: target.1, ..Default::default() };
        let ex_style = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let dpi = GetDpiForWindow(h);
        if dpi == 0 { return Err("无法核实游戏窗口 DPI".into()); }
        AdjustWindowRectExForDpi(&mut outer, WINDOW_STYLE(resized), !GetMenu(h).is_invalid(), ex_style, dpi)
            .map_err(|e| format!("计算游戏客户区尺寸失败：{e}"))?;
        let first = (outer.right - outer.left, outer.bottom - outer.top);
        if resized != style as u32 {
            SetWindowLongW(h, GWL_STYLE, resized as i32);
        }
        let base_flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOCOPYBITS;
        for attempt in 0..5 {
            let mut r = RECT::default();
            GetWindowRect(h, &mut r).map_err(|e| e.to_string())?;
            let (width, height) = if attempt == 0 { first } else {
                corrected((r.right - r.left, r.bottom - r.top), size(h)?, target)?
            };
            let mut x = r.left;
            let mut y = r.top;
            let mut flags = base_flags | SWP_NOMOVE;
            let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let work = mi.rcWork;
                let work_w = work.right - work.left;
                let work_h = work.bottom - work.top;
                x = work.left + ((work_w - width) / 2).max(0);
                y = work.top + ((work_h - height) / 2).max(0);
                flags = base_flags;
            }
            SetWindowPos(h, None, x, y, width, height, flags).map_err(|e| e.to_string())?;
            repaint_client(h);
            thread::sleep(Duration::from_millis(100));
            let mask = (WS_CAPTION | WS_POPUP | WS_THICKFRAME | WS_MINIMIZE | WS_MAXIMIZE).0;
            if size(h)? == target
                && GetWindowLongW(h, GWL_STYLE) as u32 & mask == resized & mask
            {
                return Ok(());
            }
        }
    }
    let actual = size(h)?;
    Err(format!(
        "游戏未接受 {}×{}，实际客户区 {}×{}。请检查窗口模式和桌面分辨率",
        target.0, target.1, actual.0, actual.1
    ))
}

/// A deleted marker with a surviving journal may be the result of a successful
/// native restore followed by an IO failure. Verify the original snapshot
/// instead of treating an absent property as automatic success.
fn observed_original(h: HWND, s: &Snapshot) -> bool {
    let mask = (WS_CAPTION | WS_SYSMENU | WS_POPUP | WS_MINIMIZEBOX).0 as i32;
    unsafe {
        if (GetWindowLongW(h, GWL_STYLE) & mask) != (s.style & mask) { return false; }
        if s.show == SW_SHOWMINIMIZED.0 as u32 { return IsIconic(h).as_bool(); }
        if s.show == SW_HIDE.0 as u32 { return !IsWindowVisible(h).as_bool(); }
        if s.show == SW_SHOWMAXIMIZED.0 as u32 { return IsZoomed(h).as_bool(); }
        if let Some([w, ht]) = s.client {
            if !size(h).is_ok_and(|(aw, ah)| aw.abs_diff(w) <= 2 && ah.abs_diff(ht) <= 2) { return false; }
        } else {
            let mut place = placement();
            if GetWindowPlacement(h, &mut place).is_err() { return false; }
            let r = place.rcNormalPosition;
            if [r.left, r.top, r.right, r.bottom].iter().zip(s.normal)
                .any(|(actual, expected)| actual.abs_diff(expected) > 2) { return false; }
        }
        true
    }
}

pub fn recover(dir: &Path) -> Result<(), String> {
    recover_with_inventory(dir, crate::restart::journal_owner_presence)
}

/// The process inventory is a mandatory exit proof when the snapshot is
/// unusable. Inject it for tests; never equate an absent HWND with exit.
fn recover_with_inventory(
    dir: &Path,
    presence: impl Fn(Option<u32>) -> Result<bool, String>,
) -> Result<(), String> {
    let file = path(dir);
    let raw = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        other => other.map_err(|e| e.to_string())?,
    };
    // The park snapshot describes the adjusted window, while this snapshot
    // describes the original window. Never restore the outer snapshot first.
    // This guard also covers Drop, bind, and crash recovery entry points.
    if crate::parker::recovery_pending(dir) {
        return Err("停靠记录尚未恢复，原窗口恢复延后".into());
    }
    let s: Snapshot = match serde_json::from_slice(&raw) {
        Ok(snapshot) => snapshot,
        Err(e) => return match presence(None) {
            Ok(false) => std::fs::remove_file(file).map_err(|e| e.to_string()),
            Ok(true) => Err(format!("原窗口恢复记录损坏，游戏仍运行，保留记录：{e}")),
            Err(err) => Err(format!("原窗口恢复记录损坏，游戏状态未知，保留记录：{err}")),
        },
    };
    let h = HWND(s.hwnd as _);
    let same_window = || s.hwnd != 0 && s.pid != 0 && unsafe { IsWindow(Some(h)) }.as_bool() && pid(h) == s.pid;
    if !same_window() {
        return match presence(Some(s.pid)) {
            Ok(false) => std::fs::remove_file(file).map_err(|e| e.to_string()),
            Ok(true) => Err("原窗口身份失效，但原进程仍存在，保留恢复记录".into()),
            Err(e) => Err(format!("原窗口身份失效，原进程退出未核实，保留恢复记录：{e}")),
        };
    }
    unsafe {
        if same_window() {
            if !game(h) {
                return Err("无法确认原游戏进程，保留恢复记录".into());
            }
            if GetPropW(h, MARK).0 as usize == s.pid as usize {
                let mut p = placement();
                p.showCmd = s.show;
                p.flags = WINDOWPLACEMENT_FLAGS(s.flags);
                [
                    p.rcNormalPosition.left,
                    p.rcNormalPosition.top,
                    p.rcNormalPosition.right,
                    p.rcNormalPosition.bottom,
                ] = s.normal;
                [p.ptMinPosition.x, p.ptMinPosition.y] = s.min;
                [p.ptMaxPosition.x, p.ptMaxPosition.y] = s.max;
                let mask = (WS_CAPTION | WS_SYSMENU | WS_POPUP | WS_MINIMIZEBOX).0 as i32;
                let is_min_or_hidden =
                    s.show == SW_SHOWMINIMIZED.0 as u32 || s.show == SW_HIDE.0 as u32;
                let is_max = s.show == SW_SHOWMAXIMIZED.0 as u32;
                let direct_outer = (!is_min_or_hidden && !is_max)
                    .then_some(s.outer)
                    .flatten()
                    .filter(|&[l, t, r, b]| r > l && b > t);
                let mut style_ok = false;
                let mut size_ok = false;
                let mut last_size = None;
                let mut corrected_outer = None;
                for attempt in 0..5 {
                    if !same_window() || !game(h) || GetPropW(h, MARK).0 as usize != s.pid as usize {
                        return Err("恢复过程中窗口身份失效，保留原记录".into());
                    }
                    if let Some([l, t, r, b]) = direct_outer {
                        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
                            let _ = ShowWindow(h, SW_RESTORE);
                        }
                        let style = (GetWindowLongW(h, GWL_STYLE) & !mask) | (s.style & mask);
                        SetWindowLongW(h, GWL_STYLE, style);
                        let (width, height) = corrected_outer.unwrap_or((r - l, b - t));
                        let rect = RECT { left: l, top: t, right: r, bottom: b };
                        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                        let mut info = MONITORINFO {
                            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        let (x, y) = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                            let area = if s.style as u32 & WS_CAPTION.0 == 0 {
                                info.rcMonitor
                            } else { info.rcWork };
                            reachable_origin([l, t, width, height], area)
                        } else { (l, t) };
                        SetWindowPos(
                            h,
                            None,
                            x,
                            y,
                            width,
                            height,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOCOPYBITS,
                        )
                        .map_err(|e| e.to_string())?;
                    } else {
                        if !is_min_or_hidden && IsIconic(h).as_bool() {
                            let _ = ShowWindow(h, SW_RESTORE);
                        }
                        let style = (GetWindowLongW(h, GWL_STYLE) & !mask) | (s.style & mask);
                        SetWindowLongW(h, GWL_STYLE, style);
                        SetWindowPlacement(h, &p).map_err(|e| e.to_string())?;
                        SetWindowPos(
                            h,
                            None,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
                        )
                        .map_err(|e| e.to_string())?;
                    }
                    style_ok = (GetWindowLongW(h, GWL_STYLE) & mask) == (s.style & mask);
                    size_ok = if is_min_or_hidden {
                        true
                    } else if let Some([cw, ch]) = s.client {
                        match size(h) {
                            Ok((aw, ah)) => {
                                last_size = Some((aw, ah));
                                if is_max {
                                    // The maximized client follows the current monitor, not the old DPI.
                                    IsZoomed(h).as_bool() && aw > 0 && ah > 0
                                } else {
                                    let ok = (aw - cw).abs() <= 2 && (ah - ch).abs() <= 2;
                                    if !ok && s.outer.is_some() {
                                        let mut actual = RECT::default();
                                        if GetWindowRect(h, &mut actual).is_ok() {
                                            corrected_outer = corrected(
                                                (actual.right - actual.left, actual.bottom - actual.top),
                                                (aw, ah), (cw, ch),
                                            ).ok();
                                        }
                                    }
                                    ok
                                }
                            }
                            Err(_) => false,
                        }
                    } else {
                        true
                    };
                    if style_ok && size_ok {
                        repaint_client(h);
                        break;
                    }
                    if attempt < 4 {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                if !style_ok {
                    return Err("窗口样式恢复失败".into());
                }
                if !size_ok {
                    let [cw, ch] = s.client.unwrap_or([0, 0]);
                    let (aw, ah) = last_size.unwrap_or((0, 0));
                    return Err(format!(
                        "窗口尺寸恢复未生效（期望 {cw}×{ch}，实际 {aw}×{ah}）"
                    ));
                }
                if !same_window() || !game(h) || GetPropW(h, MARK).0 as usize != s.pid as usize {
                    return Err("恢复完成前窗口身份失效，保留原记录".into());
                }
                RemovePropW(h, MARK).map_err(|e| e.to_string())?;
            } else if !observed_original(h, &s) {
                return Err("原窗口恢复标记不存在且当前样式或尺寸与原记录不符，保留恢复记录".into());
            }
        } else {
            return Err("原窗口在恢复前已消失，保留记录待核实".into());
        }
    }
    if !same_window() || !game(h) {
        return Err("原窗口在删除记录前身份失效，保留记录待核实".into());
    }
    std::fs::remove_file(file).map_err(|e| e.to_string())
}

/// Force DXGI/UE4 to recreate its swapchain without minimizing the window.
/// Used only after post-restore frame inspection confirms a top-left crop.
pub(crate) fn nudge_borderless_swapchain(raw: isize, expected_pid: u32) -> Result<(), String> {
    if raw == 0 || expected_pid == 0 {
        return Err("窗口或进程信息无效".into());
    }
    let h = HWND(raw as _);
    let same_alive = || unsafe { IsWindow(Some(h)).as_bool() } && pid(h) == expected_pid && game(h);
    if !same_alive() {
        return Err("窗口已关闭或进程身份已变化".into());
    }
    if unsafe { IsIconic(h).as_bool() || IsZoomed(h).as_bool() } {
        return Err("窗口处于最小化或最大化状态，跳过尺寸刷新".into());
    }
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) }.map_err(|e| format!("读取窗口矩形失败：{e}"))?;
    let (x, y, w, height) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
    if w <= 100 || height <= 100 {
        return Err("窗口尺寸异常，跳过尺寸刷新".into());
    }
    unsafe {
        SetWindowPos(
            h,
            None,
            x,
            y,
            w - 2,
            height - 2,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOCOPYBITS,
        )
        .map_err(|e| format!("触发窗口刷新失败：{e}"))?;
    }
    repaint_client(h);
    thread::sleep(Duration::from_millis(120));
    if !same_alive() {
        return Err("刷新期间窗口已关闭或进程身份已变化".into());
    }
    unsafe {
        SetWindowPos(
            h,
            None,
            x,
            y,
            w,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOCOPYBITS,
        )
        .map_err(|e| format!("恢复窗口尺寸失败：{e}"))?;
    }
    repaint_client(h);
    Ok(())
}

/// Use the same order at application startup, worker admission and rescue.
pub(crate) fn recover_pending_windows(dir: &Path) -> Result<(), String> {
    if crate::parker::recovery_pending(dir) {
        let outcome = crate::parker::restore_from_record_with_retry(dir);
        if let crate::parker::RestoreOutcome::Failed(detail) = outcome {
            return Err(format!("停靠恢复失败：{detail}"));
        }
        if crate::parker::recovery_pending(dir) {
            return Err(format!("停靠记录仍未清理：{}", outcome.message()));
        }
        crate::file_log::write("info", &outcome.message());
    }
    recover(dir).map_err(|e| format!("原游戏窗口恢复失败：{e}"))
}

// Never let a second worker restore an active session through the crash journal.
static SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub struct Window720 {
    lease: Option<std::sync::MutexGuard<'static, ()>>,
    dir: PathBuf,
    owned: bool,
    enabled: bool,
    target: (i32, i32),
    restore_on_stop: bool,
    bound_hwnd: Option<isize>,
}
impl Window720 {
    pub fn new(dir: &Path) -> Self {
        Self {
            lease: None,
            dir: dir.into(),
            owned: false,
            enabled: true,
            target: TARGET,
            restore_on_stop: true,
            bound_hwnd: None,
        }
    }
    #[allow(dead_code)]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    pub fn configure(&mut self, enabled: bool, target: (i32, i32), restore_on_stop: bool) {
        self.enabled = enabled;
        self.target = target;
        self.restore_on_stop = restore_on_stop;
    }
    pub fn bind(&mut self, hwnd: isize) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let h = HWND(hwnd as _);
        if !game(h) {
            return Err("未确认 eFootball 游戏窗口".into());
        }
        if self.lease.is_none() {
            self.lease = Some(match SESSION.try_lock() {
                Ok(g) => g,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                Err(_) => return Err("上一会话仍在恢复窗口".into()),
            });
        }
        recover(&self.dir)?;
        self.owned = false;
        self.bound_hwnd = None;

        let mut p = placement();
        unsafe { GetWindowPlacement(h, &mut p) }.map_err(|e| e.to_string())?;
        let style = unsafe { GetWindowLongW(h, GWL_STYLE) };
        if style == 0 {
            return Err("读取窗口样式失败".into());
        }
        // The shell signal is global. Another foreground app may be fullscreen.
        use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
        let fullscreen = unsafe { SHQueryUserNotificationState() }
            .ok()
            .map(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN);
        if protect_fullscreen(
            unsafe { GetForegroundWindow() == h },
            style as u32 & WS_CAPTION.0 != 0,
            fullscreen,
        ) {
            return Err("可能处于独占全屏，已保留原窗口，请先切换到窗口模式".into());
        }
        let (cw, ch) = size(h)?;
        if (cw, ch) == self.target
            && style as u32 & (WS_CAPTION | WS_POPUP | WS_MINIMIZE | WS_MAXIMIZE).0 == WS_CAPTION.0
        {
            return Ok(());
        }
        let mut wr = RECT::default();
        let outer = unsafe { GetWindowRect(h, &mut wr) }
            .ok()
            .filter(|_| wr.right > wr.left && wr.bottom > wr.top)
            .map(|_| [wr.left, wr.top, wr.right, wr.bottom]);
        let r = p.rcNormalPosition;
        let s = Snapshot {
            hwnd,
            pid: pid(h),
            style,
            show: if style as u32 & WS_VISIBLE.0 == 0 {
                SW_HIDE.0 as u32
            } else {
                p.showCmd
            },
            flags: p.flags.0,
            normal: [r.left, r.top, r.right, r.bottom],
            min: [p.ptMinPosition.x, p.ptMinPosition.y],
            max: [p.ptMaxPosition.x, p.ptMaxPosition.y],
            outer,
            client: Some([cw, ch]),
        };
        let dest = path(&self.dir);
        let tmp = dest.with_extension("tmp");
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut f, &s).map_err(|e| e.to_string())?;
        f.flush()
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        drop(f);
        std::fs::rename(tmp, &dest).map_err(|e| e.to_string())?;
        if let Err(e) = unsafe { SetPropW(h, MARK, Some(HANDLE(s.pid as usize as _))) } {
            let _ = std::fs::remove_file(&dest);
            return Err(e.to_string());
        }
        self.owned = true;
        if let Err(e) = apply(h, style, self.target) {
            return match self.rollback_and_release() {
                Ok(()) => Err(e),
                Err(restore) => Err(format!("{e}；窗口恢复未核实：{restore}")),
            };
        }
        // Only a verified resize may opt out of rollback on normal stop.
        self.bound_hwnd = Some(hwnd);
        Ok(())
    }
    pub(crate) fn rollback_and_release(&mut self) -> Result<(), String> {
        if !self.owned {
            // An old recovery failure may have prevented a new bind before
            // this guard became owner. Do not call that a successful rollback.
            if self.lease.is_some() && recovery_pending(&self.dir) {
                return Err("仍有未恢复的窗口记录".into());
            }
            return Ok(());
        }
        // Clear bound_hwnd before recover so a transient failure keeps the
        // recovery journal even when restore_on_stop is false.
        self.bound_hwnd = None;
        recover(&self.dir)?;
        self.owned = false;
        Ok(())
    }

    /// Explicit restoration result for worker terminal cleanup. Normal stops
    /// respect the user's keep-window preference; faults never preserve an
    /// unverified or potentially broken window adjustment.
    pub(crate) fn restore_for_session_end(&mut self, faulted: bool) -> Option<Result<(), String>> {
        if self.owned && (faulted || self.restore_on_stop || self.bound_hwnd.is_none()) {
            Some(self.rollback_and_release())
        } else {
            None
        }
    }

    fn restore_now(&mut self) {
        if self.owned {
            match recover(&self.dir) {
                Ok(()) => {
                    self.owned = false;
                    self.bound_hwnd = None;
                }
                Err(e) => {
                    crate::file_log::write("warn", &format!("恢复游戏窗口失败，下次启动重试：{e}"))
                }
            }
        }
    }
    fn clear_without_restore(&mut self) {
        if !self.owned {
            return;
        }
        let file = path(&self.dir);
        // Even an intentional keep-size stop may only clear the exact
        // successfully adjusted window's record; a disappeared/reused HWND
        // must go through the same exit/restore proof as a fault.
        let snapshot = std::fs::read(&file).ok()
            .and_then(|raw| serde_json::from_slice::<Snapshot>(&raw).ok());
        if let Some(snapshot) = snapshot.filter(|s| Some(s.hwnd) == self.bound_hwnd) {
            let h = HWND(snapshot.hwnd as _);
            if snapshot.pid != 0 && pid(h) == snapshot.pid && game(h) && unsafe {
                IsWindow(Some(h)).as_bool() && GetPropW(h, MARK).0 as usize == snapshot.pid as usize
            } {
                match std::fs::remove_file(file) {
                    Err(e) => crate::file_log::write("warn", &format!("保持窗口尺寸后记录未能清理：{e}")),
                    Ok(()) => {
                        if pid(h) == snapshot.pid && game(h) {
                            let _ = unsafe { RemovePropW(h, MARK) };
                        }
                        self.owned = false;
                        self.bound_hwnd = None;
                    }
                }
                return;
            }
        }
        self.restore_now();
    }
}
impl Drop for Window720 {
    fn drop(&mut self) {
        if self.owned && crate::parker::recovery_pending(&self.dir) {
            // The newer park journal remains authoritative. Preserve the
            // original snapshot even for keep-size mode after an uncertain
            // restore; otherwise a later retry could resurrect the small window.
            crate::file_log::write("warn", "停靠恢复仍待核验，保留原窗口记录等待顺序恢复");
            return;
        }
        if self.restore_on_stop || self.bound_hwnd.is_none() || thread::panicking() {
            self.restore_now();
        } else {
            self.clear_without_restore();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fullscreen_guard_checks_foreground_and_style() {
        assert!(protect_fullscreen(true, false, Some(true)));
        assert!(protect_fullscreen(true, false, None));
        assert!(!protect_fullscreen(false, false, Some(true)));
        assert!(!protect_fullscreen(true, false, Some(false)));
        assert!(!protect_fullscreen(true, true, Some(true)));
    }

    #[test]
    fn failed_rollback_keeps_journal_when_normal_restore_disabled() {
        let dir = std::env::temp_dir().join(format!("efb-rollback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let journal = path(&dir);
        std::fs::write(&journal, b"incomplete").unwrap();
        // Use a deterministic read failure: corrupt data alone can now
        // be cleared safely after confirmed game exit.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&journal).unwrap();
        let mut guard = Window720::new(&dir);
        guard.configure(true, TARGET, false);
        guard.owned = true;
        guard.restore_now();
        assert!(guard.owned);
        drop(guard);
        drop(held);
        assert_eq!(std::fs::read(&journal).unwrap(), b"incomplete");
        std::fs::remove_file(journal).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn corrupt_original_record_clears_only_on_verified_game_exit() {
        let dir = std::env::temp_dir().join(format!("efb-corrupt-window-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let journal = path(&dir);
        std::fs::write(&journal, b"incomplete").unwrap();
        for result in [Ok(true), Err("enumeration failed".into())] {
            assert!(recover_with_inventory(&dir, |owner| {
                assert_eq!(owner, None);
                result.clone()
            }).is_err());
            assert_eq!(std::fs::read(&journal).unwrap(), b"incomplete");
        }
        recover_with_inventory(&dir, |owner| {
            assert_eq!(owner, None);
            Ok(false)
        }).unwrap();
        assert!(!recovery_pending(&dir));
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn stale_window_record_tracks_exact_original_owner() {
        let dir = std::env::temp_dir().join(format!("efb-stale-window-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let journal = path(&dir);
        let owner = std::process::id();
        let snapshot = Snapshot {
            hwnd: 0, pid: owner, style: 1, show: 1, flags: 0,
            normal: [0, 0, 800, 600], min: [0, 0], max: [0, 0], outer: None, client: None,
        };
        let stored = serde_json::to_vec(&snapshot).unwrap();
        std::fs::write(&journal, &stored).unwrap();
        assert!(recover(&dir).is_err(), "the original process still runs although HWND is invalid");
        assert_eq!(std::fs::read(&journal).unwrap(), stored);
        assert!(recover_with_inventory(&dir, |current| {
            assert_eq!(current, Some(owner));
            Err("inventory unavailable".into())
        }).is_err());
        assert_eq!(std::fs::read(&journal).unwrap(), stored);
        recover_with_inventory(&dir, |current| {
            assert_eq!(current, Some(owner));
            Ok(false)
        }).unwrap();
        assert!(!recovery_pending(&dir));
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn later_parking_journal_blocks_older_window_recovery_and_drop() {
        let dir = std::env::temp_dir().join(format!("efb-ordered-restore-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let original = path(&dir);
        let park = crate::parker::park_record_path(&dir);
        // A readable but unverified outer snapshot must never be removed if
        // the more recent parking snapshot is still pending.
        std::fs::write(&original, br#"{"hwnd":1,"pid":2,"style":1,"show":1,"flags":0,"normal":[0,0,800,600],"min":[0,0],"max":[0,0]}"#).unwrap();
        std::fs::write(&park, b"pending").unwrap();
        let outer_before = std::fs::read(&original).unwrap();
        assert!(recover(&dir).unwrap_err().contains("停靠记录"));
        let mut guard = Window720::new(&dir);
        guard.configure(true, TARGET, false);
        guard.owned = true;
        guard.bound_hwnd = Some(1);
        drop(guard);
        assert_eq!(std::fs::read(&original).unwrap(), outer_before);
        assert_eq!(std::fs::read(&park).unwrap(), b"pending");
        std::fs::remove_file(park).unwrap();
        recover_with_inventory(&dir, |_| Ok(false)).unwrap();
        assert!(!recovery_pending(&dir));
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn parse_resolution_supports_native_four_tiers() {
        assert_eq!(parse_resolution("1280x720"), (1280, 720));
        assert_eq!(parse_resolution("1600x900"), (1600, 900));
        assert_eq!(parse_resolution("1920x1080"), (1920, 1080));
        assert_eq!(parse_resolution("2240x1260"), (2240, 1260));
        assert_eq!(parse_resolution("unknown"), (1280, 720));
    }
    #[test]
    fn client_pixels_ignore_frame_and_scale() {
        assert!(corrected((1288, 752), (1280, 720), (i32::MAX, 720)).is_err());
        assert!(corrected((1288, 752), (1280, 720), (1280, 0)).is_err());
        for (x, y) in [(0, 0), (2, 44), (16, 48), (32, 96)] {
            assert_eq!(
                corrected((1920 + x, 1080 + y), (1920, 1080), (1280, 720)).unwrap(),
                (1280 + x, 720 + y)
            );
            assert_eq!(
                corrected((1920 + x, 1080 + y), (1920, 1080), (1600, 900)).unwrap(),
                (1600 + x, 900 + y)
            );
        }
        assert!(corrected((100, 100), (0, 0), (1280, 720)).is_err());
    }
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn real_window_normal_stop_and_crash_recovery() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static INTERMEDIATE_FRAME: AtomicBool = AtomicBool::new(false);
        static FRESH_SURFACE: AtomicBool = AtomicBool::new(false);
        let _test_guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        // Model a resizable game and a game with a hard size cap. Default
        // tracking limits depend on the virtual desktop of the CI runner.
        unsafe extern "system" fn test_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if msg == WM_WINDOWPOSCHANGING && lp.0 != 0 {
                let flags = unsafe { (*(lp.0 as *const WINDOWPOS)).flags };
                // Plain non-resizable popups can skip WM_GETMINMAXINFO.
                // Model a game that enforces its cap in the resize itself.
                if !flags.contains(SWP_NOSIZE) && unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } != 0
                    && plain_popup(unsafe { GetWindowLongW(h, GWL_STYLE) } as u32)
                {
                    let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
                    pos.cx = pos.cx.min(1000);
                    pos.cy = pos.cy.min(650);
                }
                if flags.contains(SWP_FRAMECHANGED) {
                    if flags.contains(SWP_NOSIZE) { INTERMEDIATE_FRAME.store(true, Ordering::Relaxed); }
                    if flags.contains(SWP_NOCOPYBITS) { FRESH_SURFACE.store(true, Ordering::Relaxed); }
                }
            }
            if msg == WM_GETMINMAXINFO {
                let limits = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                let capped = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } != 0;
                limits.ptMaxTrackSize.x = if capped { 1000 } else { 4096 };
                limits.ptMaxTrackSize.y = if capped { 650 } else { 4096 };
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(h, msg, wp, lp) }
        }
        let dir = std::env::temp_dir().join(format!("efb-window-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        unsafe {
            for original in [WS_POPUP, WS_OVERLAPPEDWINDOW] {
                let h = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("Window720 test"),
                    original,
                    30,
                    40,
                    880,
                    540,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let original_proc =
                    SetWindowLongPtrW(h, GWLP_WNDPROC, test_proc as *const () as isize);
                assert_ne!(original_proc, 0);
                let old = size(h).unwrap();
                let style = GetWindowLongW(h, GWL_STYLE);
                for crash in [false, true] {
                    let mut guard = Window720::new(&dir);
                    INTERMEDIATE_FRAME.store(false, Ordering::Relaxed);
                    FRESH_SURFACE.store(false, Ordering::Relaxed);
                    guard.bind(h.0 as isize).unwrap();
                    assert_eq!(size(h).unwrap(), TARGET);
                    assert!(is_prepared_window(h.0 as isize));
                    if original == WS_POPUP {
                        let mut bounds = RECT::default();
                        GetWindowRect(h, &mut bounds).unwrap();
                        assert_eq!((bounds.right - bounds.left, bounds.bottom - bounds.top), TARGET);
                        assert!(plain_popup(GetWindowLongW(h, GWL_STYLE) as u32));
                    } else {
                        assert_eq!(GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0, WS_CAPTION.0);
                    }
                    assert!(!INTERMEDIATE_FRAME.load(Ordering::Relaxed), "style-only resize exposes an intermediate client");
                    assert!(FRESH_SURFACE.load(Ordering::Relaxed), "do not copy the old client perimeter");
                    assert!(path(&dir).exists());
                    let mut second = Window720::new(&dir);
                    assert!(second.bind(h.0 as isize).is_err());
                    drop(second);
                    assert_eq!(size(h).unwrap(), TARGET);
                    if crash {
                        guard.owned = false;
                        recover(&dir).unwrap();
                    }
                    drop(guard);
                    assert_eq!(size(h).unwrap(), old);
                    assert_eq!(GetWindowLongW(h, GWL_STYLE), style);
                    if original == WS_POPUP { assert!(!is_prepared_window(h.0 as isize)); }
                    assert!(!path(&dir).exists());
                }
                // The native restore succeeds but Windows refuses to delete
                // a file opened without delete sharing. The subsequent retry
                // must verify the old snapshot, even after the marker is gone.
                use std::os::windows::fs::OpenOptionsExt;
                let mut retry = Window720::new(&dir);
                retry.bind(h.0 as isize).unwrap();
                let held = std::fs::OpenOptions::new().read(true).share_mode(3)
                    .open(path(&dir)).unwrap();
                assert!(retry.rollback_and_release().is_err());
                assert!(path(&dir).exists());
                assert_eq!(size(h).unwrap(), old);
                drop(held);
                retry.rollback_and_release().unwrap();
                assert!(!path(&dir).exists());
                drop(retry);
                SetWindowLongPtrW(h, GWLP_USERDATA, 1);
                let mut capped = Window720::new(&dir);
                assert!(capped.bind(h.0 as isize).is_err());
                assert_eq!(size(h).unwrap(), old);
                assert_eq!(GetWindowLongW(h, GWL_STYLE), style);
                assert!(!path(&dir).exists());
                drop(capped);
                SetWindowLongPtrW(h, GWLP_USERDATA, 0);
                // restore_on_stop = false keeps the target size and clears journal.
                let mut keep = Window720::new(&dir);
                keep.configure(true, TARGET, false);
                keep.bind(h.0 as isize).unwrap();
                assert_eq!(size(h).unwrap(), TARGET);
                drop(keep);
                assert_eq!(size(h).unwrap(), TARGET);
                assert!(!path(&dir).exists());
                SetWindowLongPtrW(h, GWLP_WNDPROC, original_proc);
                DestroyWindow(h).unwrap();
            }
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn disconnected_monitor_and_changed_frame_metrics_recover() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert_eq!(reachable_origin([2150, 12, 1280, 720], work), (320, 180));
        assert_eq!(reachable_origin([-2000, -300, 2560, 1440], work), (0, 0));
        assert_eq!(reachable_origin([22, 43, 1280, 720], work), (22, 43));
        let left = RECT { left: -1920, right: 0, ..work };
        assert_eq!(reachable_origin([-1750, 55, 1280, 720], left), (-1750, 55));
        assert_eq!(corrected((1296, 759), (1272, 700), (1280, 720)).unwrap(), (1304, 779));
    }

    #[test]
    fn legacy_snapshot_deserializes_without_outer_or_client() {
        let json = r#"{"hwnd":123,"pid":456,"style":1,"show":1,"flags":0,"normal":[0,0,800,600],"min":[0,0],"max":[0,0]}"#;
        let s: Snapshot = serde_json::from_str(json).unwrap();
        assert_eq!(s.outer, None);
        assert_eq!(s.client, None);
    }

    #[test]
    fn borderless_popup_window_restores_style_and_rect() {
        let _test_guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        unsafe extern "system" fn test_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if msg == WM_GETMINMAXINFO {
                let limits = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                limits.ptMaxTrackSize.x = 4096;
                limits.ptMaxTrackSize.y = 4096;
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(h, msg, wp, lp) }
        }
        let dir = std::env::temp_dir().join(format!(
            "efb-popup-restore-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Window720 popup restore"),
                WS_POPUP | WS_VISIBLE,
                20,
                30,
                960,
                540,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let original_proc =
                SetWindowLongPtrW(h, GWLP_WNDPROC, test_proc as *const () as isize);
            let mut orig_rect = RECT::default();
            GetWindowRect(h, &mut orig_rect).unwrap();
            let orig_size = size(h).unwrap();
            let orig_style = GetWindowLongW(h, GWL_STYLE);

            let mut guard = Window720::new(&dir);
            guard.configure(true, (640, 360), true);
            guard.bind(h.0 as isize).unwrap();
            assert_eq!(size(h).unwrap(), (640, 360));
            drop(guard);

            let mut restored_rect = RECT::default();
            GetWindowRect(h, &mut restored_rect).unwrap();
            assert_eq!(size(h).unwrap(), orig_size);
            assert_eq!(GetWindowLongW(h, GWL_STYLE) & WS_POPUP.0 as i32, orig_style & WS_POPUP.0 as i32);
            assert_eq!(
                (restored_rect.left, restored_rect.top, restored_rect.right, restored_rect.bottom),
                (orig_rect.left, orig_rect.top, orig_rect.right, orig_rect.bottom)
            );
            assert!(!path(&dir).exists());

            SetWindowLongPtrW(h, GWLP_WNDPROC, original_proc);
            DestroyWindow(h).unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn borderless_restore_uses_single_resize_and_nudge_checks_pid() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static RESIZE_EVENTS: AtomicUsize = AtomicUsize::new(0);
        let _test_guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        unsafe extern "system" fn test_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if msg == WM_SIZE {
                RESIZE_EVENTS.fetch_add(1, Ordering::Relaxed);
            }
            if msg == WM_GETMINMAXINFO {
                let limits = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                limits.ptMaxTrackSize.x = 4096;
                limits.ptMaxTrackSize.y = 4096;
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(h, msg, wp, lp) }
        }
        let dir = std::env::temp_dir().join(format!(
            "efb-nudge-restore-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Window720 nudge"),
                WS_POPUP | WS_VISIBLE,
                20,
                30,
                960,
                540,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let original_proc =
                SetWindowLongPtrW(h, GWLP_WNDPROC, test_proc as *const () as isize);
            let mut orig_rect = RECT::default();
            GetWindowRect(h, &mut orig_rect).unwrap();
            let orig_size = size(h).unwrap();

            let mut guard = Window720::new(&dir);
            guard.configure(true, (640, 360), true);
            guard.bind(h.0 as isize).unwrap();
            assert_eq!(size(h).unwrap(), (640, 360));

            RESIZE_EVENTS.store(0, Ordering::Relaxed);
            guard.rollback_and_release().unwrap();
            assert_eq!(RESIZE_EVENTS.load(Ordering::Relaxed), 1, "direct_outer restore must emit one resize");
            assert_eq!(size(h).unwrap(), orig_size);

            let owner = std::process::id();
            assert!(nudge_borderless_swapchain(h.0 as isize, owner.wrapping_add(1)).is_err());
            RESIZE_EVENTS.store(0, Ordering::Relaxed);
            nudge_borderless_swapchain(h.0 as isize, owner).unwrap();
            assert!(RESIZE_EVENTS.load(Ordering::Relaxed) >= 2, "nudge must shrink then restore");
            assert!(!IsIconic(h).as_bool(), "nudge must never minimize");
            let mut after = RECT::default();
            GetWindowRect(h, &mut after).unwrap();
            assert_eq!(
                (after.left, after.top, after.right, after.bottom),
                (orig_rect.left, orig_rect.top, orig_rect.right, orig_rect.bottom)
            );
            assert_eq!(size(h).unwrap(), orig_size);

            SetWindowLongPtrW(h, GWLP_WNDPROC, original_proc);
            DestroyWindow(h).unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
