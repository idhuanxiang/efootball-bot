//! 后台停靠（G24，与 C# `BackgroundParker` + `ParkedBlindWatch` 同口径）。
//!
//! - 停靠点：虚拟屏幕右边界外 64px（C# `ParkedLeft = VirtualScreen.Right + 64`），
//!   只移不缩（除非游戏自己缩窗，见下）；虚拟显示器停靠（G-虚拟显示器）时
//!   目标为虚拟屏左上角（`ParkTarget::Virtual`，保持原尺寸）；
//! - 看门狗 2500ms 一拍（C# `WATCHDOG_MS`）：窗外漂移 → 移回去；
//!   游戏被移出后会自行缩窗到 70×39（原宽 ≥800 且当前宽 < 原宽一半即判缩窗）→ 原地恢复尺寸；
//! - 停靠记录落盘 `data/parked-window.json`（原矩形 + 进程名 + hwnd），崩溃后可还原；
//! - [`ParkedBlindWatch`]：连续 3 帧全黑（且每次观察间隔 ≥1s）→ 还原
//!   （停靠后 WGC 仍能拿到屏外窗口画面；DXGI 整屏捕获拿不到——
//!   与 G09 的捕获后端选择联动：停靠时若用 DXGI，盲视会误触发还原，
//!   因此停靠只在 WGC（进程内）捕获下才启用，见 `bot_host.rs` 的接入条件）；
//! - Windows-only；Linux 上 `Parker::start` 返回明确错误。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_HWND: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_PID: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_ORIG_EX: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_HAS_ORIG: AtomicBool = AtomicBool::new(false);

// The normal path verifies the journal and restores the complete geometry.
// A native exception leaves only time to request a move back to the desktop.
#[cfg(windows)]
#[derive(Clone, Copy)]
struct OffscreenOrigin { hwnd: isize, pid: u32, left: i32, top: i32 }

#[cfg(windows)]
static OFFSCREEN_ORIGIN: std::sync::Mutex<Option<OffscreenOrigin>> = std::sync::Mutex::new(None);

#[cfg(windows)]
fn disarm_origin(hwnd: isize, pid: u32) {
    let mut armed = OFFSCREEN_ORIGIN.lock().unwrap_or_else(|e| e.into_inner());
    if armed.is_some_and(|o| o.hwnd == hwnd && o.pid == pid) { *armed = None; }
}

#[cfg(windows)]
fn request_emergency_move(origin: OffscreenOrigin) {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{
        SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    }};
    if origin.pid != 0 && crate::window720::window_pid(origin.hwnd) == origin.pid {
        let _ = unsafe { SetWindowPos(HWND(origin.hwnd as _), None, origin.left, origin.top, 0, 0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER) };
    }
}

/// 看门狗间隔（C# `WATCHDOG_MS = 2500`）。
pub const WATCHDOG_INTERVAL: Duration = Duration::from_millis(2500);
/// 停靠点：虚拟屏幕右边界外 64px（C# `ParkedLeftOffset = 64`）。
pub const PARK_OFFSET_PX: i32 = 64;
/// 判缩窗：原宽 ≥800 且当前宽 < 原宽一半（C# `ShrinkDetectionWidth=800`、`ShrinkRatio=0.5`）。
pub const SHRINK_ORIG_MIN_W: i32 = 800;
/// 停靠坐标容差（C# `ParkCoordTolerancePx = 16`）：容忍 Win11 隐形边框与 DPI 取整偏差。
pub const PARK_COORD_TOLERANCE_PX: i32 = 16;
/// 盲视：连续 N 帧全黑即还原（C# `ParkedBlindWatch.N = 3`）。
pub const BLIND_FRAMES: u32 = 3;
/// 盲视观察的最短间隔（C# `MinObserveIntervalSeconds = 1.0`）。
pub const BLIND_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// 窗口恢复后允许短暂等待 Win32/DWM 完成位置提交，再进行核验。
const RESTORE_RETRY_ATTEMPTS: usize = 12;
const RESTORE_RETRY_DELAY: Duration = Duration::from_millis(25);

/// 停靠点 X = 虚拟屏幕右边界 + 64（纯函数，可单测）。
#[must_use]
pub fn park_x(virtual_screen_right: i32) -> i32 {
    virtual_screen_right + PARK_OFFSET_PX
}

/// 是否缩窗：原宽 ≥800 且当前宽不到原宽一半（纯函数，可单测）。
#[must_use]
pub fn is_shrunk(orig_w: i32, cur_w: i32) -> bool {
    orig_w >= SHRINK_ORIG_MIN_W && cur_w * 2 < orig_w
}

/// 停靠目标（G-虚拟显示器）：屏外停靠，或虚拟显示器左上角（保持原尺寸）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkTarget {
    /// 屏外停靠：虚拟屏幕右边界外 64px，Y 保持原位（C# 同款）。
    Offscreen,
    /// 零位移透明穿透停靠（实验性）：原地设为透明穿透并置于窗口底层。
    TransparentClickThrough,
}

impl ParkTarget {
    /// 停靠点（左上角）：屏外 =（虚拟屏幕右边界 + 64，原 top）。
    #[must_use]
    pub fn point(self, virtual_screen_right: i32, orig_top: i32) -> (i32, i32) {
        match self {
            Self::Offscreen => (park_x(virtual_screen_right), orig_top),
            Self::TransparentClickThrough => (0, orig_top),
        }
    }
}

/// 停靠记录（落盘 `data/parked-window.json`，崩溃后可还原）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParkRecord {
    pub process_name: String,
    pub hwnd: i64,
    #[serde(default)]
    pub owner_pid: Option<u32>,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub parked_at: String,
    #[serde(default)]
    pub transparent_click_through: bool,
    #[serde(default)]
    pub orig_ex_style: Option<isize>,
    #[serde(default)]
    pub restore_taskbar: bool,
    #[serde(default)]
    pub restore_minimize: bool,
}

#[cfg(windows)]
fn has_minimize_button(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, WS_CHILD, WS_MINIMIZEBOX};
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    style & (WS_CHILD | WS_MINIMIZEBOX).0 == WS_MINIMIZEBOX.0
}

#[cfg(windows)]
fn set_minimize_button(hwnd: windows::Win32::Foundation::HWND, pid: u32, enable: bool) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_STYLE, WS_CHILD, WS_MINIMIZEBOX,
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_NOMOVE, SWP_NOSIZE, SWP_FRAMECHANGED,
    };
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    if pid == 0 || crate::window720::window_pid(hwnd.0 as isize) != pid || style == 0 || style & WS_CHILD.0 != 0 {
        return Err("最小化按钮操作前无法核实原窗口".into());
    }
    let next = if enable { style | WS_MINIMIZEBOX.0 } else { style & !WS_MINIMIZEBOX.0 };
    if next != style {
        unsafe { SetWindowLongW(hwnd, GWL_STYLE, next as i32) };
        if crate::window720::window_pid(hwnd.0 as isize) != pid {
            return Err("最小化按钮操作期间窗口已改变".into());
        }
        unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED) }
            .map_err(|e| format!("更新最小化按钮失败：{e}"))?;
    }
    if has_minimize_button(hwnd) != enable { return Err("最小化按钮状态未生效".into()); }
    Ok(())
}

#[cfg(windows)]
fn restore_controls(hwnd: windows::Win32::Foundation::HWND, pid: u32, minimize: bool, taskbar: bool) -> Result<(), String> {
    let button = if minimize { set_minimize_button(hwnd, pid, true) } else { Ok(()) };
    if taskbar { set_taskbar_button(hwnd, pid, true)?; }
    button
}

// Avoid hiding the game window, which can interrupt WGC. Only change
// Shell's button for a visible top-level app window, never the game's input.
#[cfg(windows)]
fn has_app_button(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindow, GetWindowLongPtrW, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
        WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_NOACTIVATE,
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        IsWindowVisible(hwnd).as_bool() && (style & WS_EX_APPWINDOW.0 != 0 ||
            (style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0 && GetWindow(hwnd, GW_OWNER).is_err()))
    }
}

#[cfg(windows)]
fn set_taskbar_button(hwnd: windows::Win32::Foundation::HWND, pid: u32, show: bool) -> Result<(), String> {
    use windows::Win32::{
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
        UI::Shell::{ITaskbarList, TaskbarList},
    };
    let owner = || pid != 0 && crate::window720::window_pid(hwnd.0 as isize) == pid;
    if !owner() { return Err("任务栏操作前窗口身份已改变".into()); }
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = (|| -> Result<(), String> {
        // A capture worker may already be in the MTA. Use its apartment and
        // balance only a successful CoInitializeEx on this thread.
        let list: ITaskbarList = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("创建任务栏接口失败：{e}"))?;
        unsafe { list.HrInit() }.map_err(|e| format!("任务栏初始化失败：{e}"))?;
        if !owner() { return Err("任务栏窗口身份已改变".into()); }
        unsafe { if show { list.AddTab(hwnd) } else { list.DeleteTab(hwnd) } }
            .map_err(|e| format!("{}游戏任务栏按钮失败：{e}", if show { "恢复" } else { "收起" }))
    })();
    if initialized { unsafe { CoUninitialize() }; }
    result
}

pub fn park_record_path(data_dir: &Path) -> PathBuf {
    data_dir.join("parked-window.json")
}

pub fn save_park_record(data_dir: &Path, record: &ParkRecord) -> Result<(), String> {
    let path = park_record_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    let text =
        serde_json::to_string_pretty(record).map_err(|e| format!("停靠记录序列化失败：{e}"))?;
    if path.exists() {
        return Err("已有尚未解除的停靠恢复记录，不覆盖原位置".into());
    }
    use std::io::Write;
    let mut file = std::fs::File::create(&tmp).map_err(|e| format!("停靠记录写盘失败：{e}"))?;
    file.write_all(text.as_bytes()).and_then(|()| file.sync_all())
        .map_err(|e| format!("停靠记录持久化失败：{e}"))?;
    drop(file);
    std::fs::rename(&tmp, &path).map_err(|e| format!("停靠记录落盘失败：{e}"))?;
    Ok(())
}

pub fn load_park_record(data_dir: &Path) -> Option<ParkRecord> {
    let text = std::fs::read_to_string(park_record_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn clear_park_record(data_dir: &Path) {
    let _ = std::fs::remove_file(park_record_path(data_dir));
}

#[cfg(target_os = "windows")]
pub(crate) fn recovery_pending(data_dir: &Path) -> bool {
    match std::fs::metadata(park_record_path(data_dir)) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// 停靠后盲视看门狗（纯逻辑，跨平台可单测；C# `ParkedBlindWatch` 同款）。
/// - 未停靠 / 进程内捕获（WGC）/ 有画面 → 清零；
/// - 停靠中 + 非进程内捕获 + 连续 N 帧全黑（每次观察间隔 ≥1s）→ `true`（还原）。
#[derive(Debug, Default)]
pub struct ParkedBlindWatch {
    streak: u32,
    last_observe: Option<Instant>,
}

impl ParkedBlindWatch {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 观察一次。`now` 由调用方传入（单测可推时间）。
    /// 返回 `true` 表示应还原窗口。
    pub fn observe(
        &mut self,
        is_parked: bool,
        window_capture: bool,
        black: bool,
        now: Instant,
    ) -> bool {
        if !is_parked || window_capture || !black {
            self.streak = 0;
            self.last_observe = None;
            return false;
        }
        if let Some(last) = self.last_observe {
            if now.duration_since(last) < BLIND_MIN_INTERVAL {
                return false;
            }
        }
        self.last_observe = Some(now);
        self.streak += 1;
        if self.streak >= BLIND_FRAMES {
            self.streak = 0;
            self.last_observe = None;
            return true;
        }
        false
    }
}

/// Window placement follows the parking switch. Activation and input pause
/// are independent of placement and must never consume the recovery journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkingTransition { None, ShowDisabled, TryPark }

#[derive(Debug)]
pub(crate) struct ParkingLifecycle {
    enabled: bool,
    rearm: bool,
    blocked: bool,
    retry_on_toggle: bool,
    fallback_used: bool,
}
impl ParkingLifecycle {
    pub(crate) fn new(enabled: bool, rearm: bool) -> Self {
        Self { enabled, rearm, blocked: false, retry_on_toggle: false, fallback_used: false }
    }
    pub(crate) fn rearm(&mut self) {
        if !self.blocked && !self.retry_on_toggle { self.rearm = true; }
    }
    // The window has been restored. Suppress automatic retries until the user
    // explicitly switches parking off and on. Hard safety blocks stay latched.
    pub(crate) fn wait_for_toggle(&mut self) {
        self.retry_on_toggle = true;
        self.rearm = false;
    }
    // Called only after validating two fresh frames on the replacement stream.
    // One attempt per explicit enable, even if WGC and GDI keep alternating.
    pub(crate) fn verified_fallback(&mut self, same_window: bool, from: &str, to: &str) -> bool {
        if !self.enabled || self.blocked || !self.retry_on_toggle || self.fallback_used
            || !same_window || from != "wgc" || to != "gdi" { return false; }
        self.fallback_used = true;
        self.retry_on_toggle = false;
        self.rearm();
        true
    }
    pub(crate) fn complete(&mut self) { self.rearm = false; }
    pub(crate) fn block(&mut self) { self.blocked = true; self.rearm = false; }
    pub(crate) fn plan(&mut self, enabled: bool, parked: bool) -> ParkingTransition {
        if !enabled {
            self.enabled = false;
            self.rearm = false;
            self.retry_on_toggle = false;
            self.fallback_used = false;
            return if parked { ParkingTransition::ShowDisabled } else { ParkingTransition::None };
        }
        if !self.enabled { self.rearm(); }
        self.enabled = true;
        if !parked && self.rearm && !self.blocked {
            ParkingTransition::TryPark
        } else { ParkingTransition::None }
    }
}

// ---------------------------------------------------------------------------
// Windows 真实现（Win32）：停靠 + 看门狗线程。
// ---------------------------------------------------------------------------

/// 停靠器（Windows-only）。`start` 后看门狗线程每 2500ms 检查一次；
/// `stop` 还原窗口并清理记录；`stop_watchdog_only` 只停看门狗不还原
///（C# `StopWatchdogOnly`，重启流程里用）。
/// Persist the restoration journal before any style or geometry change;
/// a failed journal write leaves the user's window untouched.
#[cfg(target_os = "windows")]
pub struct Parker {
    hwnd: windows::Win32::Foundation::HWND,
    owner_pid: u32,
    orig_left: i32,
    orig_top: i32,
    orig_w: i32,
    orig_h: i32,
    transparent_click_through: bool,
    orig_ex_style: Option<isize>,
    restore_taskbar: bool,
    restore_minimize: bool,
    data_dir: PathBuf,
    parked: bool,
    restore_failed: bool,
    corrections: u32,
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "windows")]
impl Parker {
    /// 停靠游戏窗口：移出屏幕外 + 起看门狗 + 落盘记录。
    /// 失败返回明确原因（窗口不存在 / 已最小化 / UIPI 拒绝等）。
    pub fn start(hwnd: isize, data_dir: &Path) -> Result<Self, String> {
        Self::start_with_target(hwnd, data_dir, ParkTarget::Offscreen)
    }

    /// 停靠游戏窗口到指定目标（屏外，或虚拟显示器左上角；保持原尺寸）。
    /// 失败返回明确原因（窗口不存在 / 已最小化 / 最大化 / UIPI 拒绝等）。
    pub fn start_with_target(
        hwnd: isize,
        data_dir: &Path,
        target: ParkTarget,
    ) -> Result<Self, String> {
        Self::start_with_options(hwnd, data_dir, target, WATCHDOG_INTERVAL)
    }

    /// 停靠游戏窗口到指定目标，并指定看门狗巡检间隔（夹紧到 [500ms, 60_000ms]）。
    pub fn start_with_options(
        hwnd: isize,
        data_dir: &Path,
        target: ParkTarget,
        watchdog_interval: Duration,
    ) -> Result<Self, String> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowRect, IsIconic, IsWindow, IsZoomed, SetWindowPos, HWND_TOP,
            SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOZORDER,
        };

        let watchdog_interval = watchdog_interval.clamp(Duration::from_millis(500), Duration::from_secs(60));
        let h = HWND(hwnd as *mut core::ffi::c_void);
        if !unsafe { IsWindow(Some(h)).as_bool() } {
            return Err("停靠失败：游戏窗口句柄无效（窗口已关闭？）".to_string());
        }
        let owner_pid = crate::window720::window_pid(hwnd);
        if owner_pid == 0 {
            return Err("停靠失败：无法核实窗口所属进程".into());
        }
        if unsafe { IsIconic(h).as_bool() } {
            return Err("停靠失败：游戏窗口已最小化，请先还原".to_string());
        }
        if unsafe { IsZoomed(h).as_bool() } {
            return Err("停靠失败：游戏窗口当前处于最大化状态，请先还原为普通窗口".to_string());
        }
        let mut rect = windows::Win32::Foundation::RECT::default();
        unsafe { GetWindowRect(h, &mut rect) }
            .map_err(|e| format!("停靠失败：读窗口矩形失败：{e}"))?;
        if recovery_pending(data_dir) {
            return Err("存在未核实的停靠恢复记录，拒绝覆盖或再次停靠".into());
        }
        let process_name = process_name_of_hwnd(h);
        if process_name.is_empty() {
            return Err("无法核实窗口所属进程名，不启用停靠".into());
        }
        let (orig_left, orig_top, orig_w, orig_h) =
            (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top);
        if orig_w <= 0 || orig_h <= 0 {
            return Err("停靠失败：原窗口尺寸异常".into());
        }
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE};
        let transparent_click_through = target == ParkTarget::TransparentClickThrough;
        let orig_ex_style = transparent_click_through.then(|| unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) });
        if let Some(style) = orig_ex_style {
            use windows::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_TRANSPARENT};
            let mask = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
            if style & mask != 0 {
                // No pending journal was allowed above. An existing style
                // may be legitimate (including a zero-alpha game surface);
                // we cannot infer that it belongs to this Bot.
                return Err(format!("窗口已有 Layered/Transparent 样式（alpha={:?}），无法确认属于本助手，不启用透明停靠",
                    window_layered_alpha(h)));
            }
        }
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let (target_x, target_y) = if transparent_click_through {
            (orig_left, orig_top)
        } else {
            target.point(vx + vw, orig_top)
        };
        let restore_taskbar = !transparent_click_through && has_app_button(h);
        let restore_minimize = !transparent_click_through && has_minimize_button(h);
        let record = ParkRecord {
            process_name,
            hwnd: hwnd as i64,
            owner_pid: Some(owner_pid),
            left: orig_left,
            top: orig_top,
            width: orig_w,
            height: orig_h,
            parked_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            transparent_click_through,
            orig_ex_style,
            restore_taskbar,
            restore_minimize,
        };
        save_park_record(data_dir, &record)?;
        // The persisted journal is now the sole authority for rollback. If
        // anything fails, retain it unless the original placement/style can
        // actually be verified. Never continue with a half-applied parking.
        let applied = (|| -> Result<(), String> {
            if crate::window720::window_pid(hwnd) != owner_pid {
                return Err("停靠前窗口所属进程已改变".into());
            }
            if let Some(prev_ex) = orig_ex_style {
                use windows::Win32::Foundation::COLORREF;
                use windows::Win32::UI::WindowsAndMessaging::{
                    SetLayeredWindowAttributes, SetWindowLongPtrW, HWND_BOTTOM, LWA_ALPHA,
                    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
                };
                let mask = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
                let next_ex = prev_ex | mask;
                // The journal was synced. Arm emergency recovery before the
                // first style mutation, not only after the last succeeds.
                ACTIVE_TRANSPARENT_ORIG_EX.store(prev_ex, Ordering::Relaxed);
                ACTIVE_TRANSPARENT_HAS_ORIG.store(true, Ordering::Release);
                ACTIVE_TRANSPARENT_PID.store(owner_pid, Ordering::Release);
                ACTIVE_TRANSPARENT_HWND.store(hwnd, Ordering::Release);
                unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, next_ex) };
                if unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } & mask != mask {
                    return Err("透明穿透停靠样式未生效".into());
                }
                unsafe { SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA) }
                    .map_err(|e| format!("透明穿透停靠失败：{e}"))?;
                if window_layered_alpha(h) != Some(0) {
                    return Err("透明停靠 alpha=0 未实际生效".into());
                }
                unsafe { SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED) }
                    .map_err(|e| format!("透明穿透停靠失败：{e}"))?;
            } else {
                *OFFSCREEN_ORIGIN.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(OffscreenOrigin { hwnd, pid: owner_pid, left: orig_left, top: orig_top });
                let ok = unsafe { SetWindowPos(h, Some(HWND_TOP), target_x, target_y,
                    orig_w, orig_h, SWP_NOACTIVATE | SWP_NOZORDER) };
                if let Err(e) = ok {
                    let code = e.code().0;
                    if code == 5 || code == -2147024891 {
                        let hint = if crate::restart::is_elevated() {
                            "本程序已是管理员，仍被拒绝，请关闭后台停靠"
                        } else {
                            "游戏以管理员身份运行，请以管理员身份重启本程序，或关闭后台停靠"
                        };
                        return Err(format!("停靠失败：被 UIPI 拒绝（{hint}）"));
                    }
                    return Err(format!("停靠失败：SetWindowPos 错误码 {code}（0x{code:X}）"));
                }
                if !window_rect_matches_with_tolerance(
                    h, owner_pid, (target_x, target_y, orig_w, orig_h), PARK_COORD_TOLERANCE_PX, 2,
                ) {
                    return Err("停靠坐标或尺寸未实际生效".into());
                }
                if restore_taskbar { set_taskbar_button(h, owner_pid, false)?; }
                if restore_minimize { set_minimize_button(h, owner_pid, false)?; }
            }
            Ok(())
        })();
        if let Err(err) = applied {
            let restored = restore_record_window(h, owner_pid, &record);
            if restored {
                disarm_origin(hwnd, owner_pid);
                clear_park_record(data_dir);
                return Err(err);
            }
            return Err(format!("{err}；停靠恢复未核实，已保留恢复记录"));
        }
        // 看门狗：先 600ms 后首检（缩窗多发生在停靠后数百毫秒内），再按配置间隔一拍。
        // HWND（*mut c_void）不是 Send：线程边界只传 isize，到线程里再还原。
        let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag2 = std::sync::Arc::clone(&stop_flag);
        let check_y_drift = false;
        let check_x_drift = !transparent_click_through;
        let watchdog = std::thread::spawn(move || {
            let h = HWND(hwnd as *mut core::ffi::c_void);
            // 首检前 600ms 与每拍都按 100ms 切片睡、每片查停止信号：
            // stop_watchdog_only 的 join() 最多等一片 + 一拍，不再拖满整个间隔（P2-19）。
            let check = || parking_owner_active(hwnd, owner_pid, &flag2);
            if !sleep_guarded(Duration::from_millis(600), check) {
                return;
            }
            loop {
                if !check() { break; }
                watchdog_tick(
                    h, owner_pid, &flag2, orig_w, orig_h, target_y, target_x,
                    check_x_drift, check_y_drift,
                );
                if !sleep_guarded(watchdog_interval, check) { break; }
            }
        });
        Ok(Self {
            hwnd: h,
            owner_pid,
            orig_left,
            orig_top,
            orig_w,
            orig_h,
            transparent_click_through,
            orig_ex_style,
            restore_taskbar,
            restore_minimize,
            data_dir: data_dir.to_path_buf(),
            parked: true,
            restore_failed: false,
            corrections: 0,
            stop_flag,
            watchdog: Some(watchdog),
        })
    }

    /// 是否处于停靠状态。
    #[must_use]
    pub fn is_parked(&self) -> bool {
        self.parked
    }

    /// 看门狗纠正次数（诊断用：频繁纠正说明窗口在被外力移回）。
    #[must_use]
    pub fn corrections(&self) -> u32 {
        self.corrections
    }

    /// 只停看门狗，不还原也不清停靠记录（重启流程里杀进程前用；C# `StopWatchdogOnly`）。
    /// 若杀进程失败或被取消，后续 `Drop` 仍可凭 `parked == true` 与停靠记录把窗口还原。
    pub fn stop_watchdog_only(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(h) = self.watchdog.take() {
            let _ = h.join();
        }
    }

    /// 确认游戏进程已被杀掉后解除停靠状态并清记录，避免后续 `Drop` 对已死/复用句柄调 `SetWindowPos`。
    pub fn disarm_after_kill(&mut self) {
        self.stop_watchdog_only();
        // The restart coordinator may only disarm after independently
        // confirming the recorded owner exited. A gone HWND or failed process
        // inventory does not prove that the game stopped.
        match clear_record_after_owner_exit(&self.data_dir, Some(self.owner_pid), crate::restart::journal_owner_presence) {
            Ok(()) => {
                disarm_origin(self.hwnd.0 as isize, self.owner_pid);
                self.parked = false;
                self.restore_failed = false;
            }
            Err(e) => {
                self.restore_failed = true;
                crate::file_log::write("warn", &format!("原停靠进程未核实退出，保留恢复记录：{e}"));
            }
        }
    }

    /// 还原窗口到原位并清理记录（`SetWindowPos` 失败且窗口仍活着时保留记录，供下次启动兜底）。
    pub fn stop(&mut self) {
        self.stop_checked();
    }

    pub fn stop_checked(&mut self) -> bool {
        self.stop_checked_with_cancel(|| false).is_ok()
    }

    /// Keep a failed Parker alive until the terminal cleanup has had a chance
    /// to finish. Cancellation never clears a pending journal.
    pub(crate) fn stop_checked_with_cancel(&mut self, cancelled: impl Fn() -> bool) -> Result<(), String> {
        self.stop_watchdog_only();
        if !self.parked {
            return if self.restore_failed { Err("先前停靠恢复未核实".into()) } else { Ok(()) };
        }
        use windows::Win32::UI::WindowsAndMessaging::IsWindow;
        let geometry = (self.orig_left, self.orig_top, self.orig_w, self.orig_h);
        let result = retry_restore(|| {
            if !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                return clear_record_after_owner_exit(&self.data_dir, Some(self.owner_pid), crate::restart::journal_owner_presence);
            }
            if crate::window720::window_pid(self.hwnd.0 as isize) != self.owner_pid {
                return Err("原窗口 PID 已改变，拒绝修改新窗口".into());
            }
            if self.transparent_click_through {
                if !restore_click_through_window(self.hwnd, self.orig_ex_style) {
                    return Err("透明样式或 alpha 恢复未核实".into());
                }
            } else {
                let placement = restore_window_rect_checked(self.hwnd, self.owner_pid, geometry);
                restore_controls(self.hwnd, self.owner_pid, self.restore_minimize, self.restore_taskbar)?;
                placement?;
                disarm_origin(self.hwnd.0 as isize, self.owner_pid);
            }
            clear_verified_record(&self.data_dir)
        }, RESTORE_RETRY_ATTEMPTS, RESTORE_RETRY_DELAY, cancelled);
        if result.is_ok() {
            disarm_origin(self.hwnd.0 as isize, self.owner_pid);
            self.parked = false;
        }
        self.restore_failed = result.is_err();
        result
    }

}

#[cfg(target_os = "windows")]
impl Drop for Parker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 睡眠 `dur`，每 100ms 查一次停止信号；提前被叫停返回 `false`，
/// 睡满返回 `true`。看门狗循环用它代替整段 `sleep`，这样
/// `stop_watchdog_only` 的 `join()` 最多等一个 100ms 切片 + 一拍
/// `watchdog_tick`，而不是整整一个 2500ms 间隔（P2-19：旧实现 join
/// 最长阻塞一个节拍约 3.1s——首睡 600ms + 一拍 2500ms）。
/// 纯 std，可单测。
fn sleep_checked(flag: &std::sync::atomic::AtomicBool, dur: Duration) -> bool {
    sleep_guarded(dur, || !flag.load(std::sync::atomic::Ordering::SeqCst))
}

fn sleep_guarded(dur: Duration, mut allowed: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + dur;
    loop {
        if !allowed() {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(100)));
    }
}

#[cfg(target_os = "windows")]
fn parking_owner_active(hwnd: isize, owner_pid: u32, stop: &std::sync::atomic::AtomicBool) -> bool {
    !stop.load(Ordering::Acquire) && owner_pid != 0
        && crate::window720::window_pid(hwnd) == owner_pid
}

#[cfg(all(test, target_os = "windows"))]
fn window_rect_matches(
    hwnd: windows::Win32::Foundation::HWND, owner_pid: u32,
    (left, top, width, height): (i32, i32, i32, i32),
) -> bool {
    window_rect_matches_with_tolerance(hwnd, owner_pid, (left, top, width, height), 2, 2)
}

#[cfg(target_os = "windows")]
fn window_rect_matches_with_tolerance(
    hwnd: windows::Win32::Foundation::HWND, owner_pid: u32,
    (left, top, width, height): (i32, i32, i32, i32), position_tolerance: i32, size_tolerance: i32,
) -> bool {
    use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::GetWindowRect};
    let mut rect = RECT::default();
    owner_pid != 0 && crate::window720::window_pid(hwnd.0 as isize) == owner_pid
        && unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && geometry_matches(
            (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top),
            (left, top, width, height), position_tolerance, size_tolerance,
        )
}

#[cfg(any(test, target_os = "windows"))]
fn geometry_matches(actual: (i32, i32, i32, i32), expected: (i32, i32, i32, i32),
                    pos_tolerance: i32, size_tolerance: i32) -> bool {
    actual.0.abs_diff(expected.0) <= pos_tolerance as u32
        && actual.1.abs_diff(expected.1) <= pos_tolerance as u32
        && actual.2.abs_diff(expected.2) <= size_tolerance as u32
        && actual.3.abs_diff(expected.3) <= size_tolerance as u32
}

#[cfg(any(test, target_os = "windows"))]
fn retry_restore(mut restore: impl FnMut() -> Result<(), String>, attempts: usize, delay: Duration,
                 cancelled: impl Fn() -> bool) -> Result<(), String> {
    let mut last = "未尝试恢复".to_string();
    for attempt in 0..attempts {
        if cancelled() { return Err("用户停止，恢复交由停机清理".into()); }
        if attempt != 0 { std::thread::sleep(delay); }
        if cancelled() { return Err("用户停止，恢复交由停机清理".into()); }
        match restore() {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(format!("{attempts} 次恢复未核实：{last}"))
}

#[cfg(target_os = "windows")]
fn clear_verified_record(data_dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(park_record_path(data_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("窗口已恢复，但清理停靠记录失败：{e}")),
    }
}

#[cfg(target_os = "windows")]
fn read_window_geometry(hwnd: windows::Win32::Foundation::HWND, owner_pid: u32)
    -> Result<(i32, i32, i32, i32), String> {
    use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::GetWindowRect};
    if owner_pid == 0 || crate::window720::window_pid(hwnd.0 as isize) != owner_pid {
        return Err("窗口身份已改变".into());
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|e| format!("读取窗口矩形失败：{e}"))?;
    if crate::window720::window_pid(hwnd.0 as isize) != owner_pid {
        return Err("读取窗口后身份已改变".into());
    }
    Ok((rect.left, rect.top, rect.right.saturating_sub(rect.left), rect.bottom.saturating_sub(rect.top)))
}

/// If an old monitor was unplugged, place the same-sized original window
/// inside the nearest surviving working area instead of verifying an offscreen
/// coordinate that no longer makes the window reachable.
#[cfg(target_os = "windows")]
fn reachable_restore_geometry(geometry: (i32, i32, i32, i32), is_framed: bool) -> Result<(i32, i32, i32, i32), String> {
    use windows::Win32::{Foundation::RECT, Graphics::Gdi::{MonitorFromRect, GetMonitorInfoW,
        MONITOR_DEFAULTTONEAREST, MONITORINFO}};
    let (x,y,w,h) = geometry;
    if w <= 0 || h <= 0 { return Err("停靠恢复记录的窗口尺寸无效".into()); }
    let rect = RECT { left: x, top: y, right: x.saturating_add(w), bottom: y.saturating_add(h) };
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if monitor.0.is_null() || !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        return Err("无法核实可用显示器，保留停靠记录".into());
    }
    let bounds = if is_framed { info.rcWork } else { info.rcMonitor };
    let (rx, ry) = crate::window720::reachable_origin([x, y, w, h], bounds);
    Ok((rx, ry, w, h))
}

#[cfg(target_os = "windows")]
fn restore_window_rect(
    hwnd: windows::Win32::Foundation::HWND, owner_pid: u32,
    geometry: (i32, i32, i32, i32),
) -> bool {
    restore_window_rect_checked(hwnd, owner_pid, geometry).is_ok()
}

#[cfg(target_os = "windows")]
fn restore_window_rect_checked(
    hwnd: windows::Win32::Foundation::HWND, owner_pid: u32,
    geometry: (i32, i32, i32, i32),
) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, IsIconic,
        ShowWindowAsync, SW_RESTORE, SetWindowPos, HWND_TOP, SWP_NOACTIVATE,
        SWP_NOZORDER, WS_CAPTION};
    let actual = read_window_geometry(hwnd, owner_pid)?;
    if unsafe { IsIconic(hwnd).as_bool() } {
        let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
        return Err("窗口仍在最小化/唤回过渡中".into());
    }
    let is_framed = (unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32 & WS_CAPTION.0) != 0;
    let goal = reachable_restore_geometry(geometry, is_framed)?;
    let accepted = |actual| geometry_matches(actual, goal, 2, 2);
    if accepted(actual) { return Ok(()); }
    if crate::window720::window_pid(hwnd.0 as isize) != owner_pid { return Err("窗口身份已改变".into()); }
    let (left, top, width, height) = goal;
    unsafe { SetWindowPos(hwnd, Some(HWND_TOP), left, top, width, height, SWP_NOACTIVATE | SWP_NOZORDER) }
        .map_err(|e| format!("SetWindowPos 恢复失败：{e}；期望 {geometry:?}，之前 {actual:?}"))?;
    let actual = read_window_geometry(hwnd, owner_pid)?;
    if accepted(actual) { Ok(()) } else { Err(format!("恢复矩形不一致：期望 {geometry:?}，实际 {actual:?}")) }
}

#[cfg(target_os = "windows")]
fn restore_record_window(hwnd: windows::Win32::Foundation::HWND, owner_pid: u32, rec: &ParkRecord) -> bool {
    if owner_pid == 0 || crate::window720::window_pid(hwnd.0 as isize) != owner_pid { return false; }
    if rec.transparent_click_through {
        restore_click_through_window(hwnd, rec.orig_ex_style)
    } else {
        let placed = restore_window_rect(hwnd, owner_pid, (rec.left, rec.top, rec.width, rec.height));
        restore_controls(hwnd, owner_pid, rec.restore_minimize, rec.restore_taskbar).is_ok() && placed
    }
}

/// 看门狗一拍（Windows）：漂移 → 移回去；缩窗 → 原地恢复尺寸。
/// `target_x` / `target_y` 为停靠点（屏外：右边界外 64px + 原 top；
/// 虚拟屏：虚拟屏左上角）。
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn watchdog_tick(
    h: windows::Win32::Foundation::HWND,
    owner_pid: u32,
    stop: &std::sync::atomic::AtomicBool,
    orig_w: i32,
    orig_h: i32,
    target_y: i32,
    target_x: i32,
    check_drift: bool,
    check_y_drift: bool,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER,
    };
    if !parking_owner_active(h.0 as isize, owner_pid, stop)
        || !unsafe { IsWindow(Some(h)).as_bool() } || unsafe { IsIconic(h).as_bool() } {
        return; // 窗口已死或已被用户最小化：不与用户最小化动作对抗。
    }
    let mut rect = windows::Win32::Foundation::RECT::default();
    if unsafe { GetWindowRect(h, &mut rect) }.is_err() {
        return;
    }
    let (cur_w, cur_h) = (rect.right - rect.left, rect.bottom - rect.top);
    if is_shrunk(orig_w, cur_w) && parking_owner_active(h.0 as isize, owner_pid, stop) {
        // 游戏自行缩窗到 70×39：原地恢复到原尺寸（仍停在停靠点）。
        let _ = unsafe {
            SetWindowPos(
                h,
                Some(HWND_TOP),
                target_x,
                target_y,
                orig_w,
                orig_h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        return;
    }
    if !check_drift {
        return;
    }
    let x_drifted = (rect.left - target_x).abs() > PARK_COORD_TOLERANCE_PX;
    let y_drifted = check_y_drift && (rect.top - target_y).abs() > PARK_COORD_TOLERANCE_PX;
    if (x_drifted || y_drifted) && parking_owner_active(h.0 as isize, owner_pid, stop) {
        // 被外力移回来了（用户拖动/游戏自己）：移回去。
        let _ = unsafe {
            SetWindowPos(
                h,
                Some(HWND_TOP),
                target_x,
                target_y,
                cur_w,
                cur_h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
    }
}

/// 取窗口所属进程名（停靠记录用；失败返回空串，不阻塞停靠）。
/// `tools::find_game_window` 复用它做进程名验证（与 C# 三别名对照）。
#[cfg(target_os = "windows")]
pub(crate) fn process_name_of_hwnd(h: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == 0 {
        return String::new();
    }
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    struct SnapGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for SnapGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
    let _guard = SnapGuard(snap);
    let mut entry = PROCESSENTRY32 {
        dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32,
        ..Default::default()
    };
    let mut name = String::new();
    if unsafe { Process32First(snap, &mut entry) }.is_ok() {
        loop {
            if entry.th32ProcessID == pid {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                // PROCESSENTRY32 是 ANSI 版：szExeFile 为 [i8; 260]，按字节转 UTF-8。
                let name_bytes: Vec<u8> = entry.szExeFile[..end].iter().map(|&c| c as u8).collect();
                name = String::from_utf8_lossy(&name_bytes).into_owned();
                break;
            }
            if unsafe { Process32Next(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    name
}

/// 进程名比对：忽略 `.exe` 后缀与大小写。
///
/// v2 的记录由 `process_name_of_hwnd` 写入（带 `.exe`），C# 的记录来自
/// `Process.ProcessName`（不带后缀）；两边都可能留下旧文件，统一口径
/// 才不会把同一次停靠的窗口判成别人的。
#[must_use]
pub fn same_process_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().to_ascii_lowercase();
    let a = norm(a);
    let b = norm(b);
    a.strip_suffix(".exe").unwrap_or(&a) == b.strip_suffix(".exe").unwrap_or(&b)
}

/// 启动恢复结果（写日志用；消息都是可以直接给用户看的中文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// 按记录还原到了原坐标。
    Restored(i32, i32),
    /// 没有记录（上次正常退出已清）。
    NoRecord,
    /// 记录内容损坏，已清除。
    CorruptRecord,
    /// 游戏窗口已关闭，记录已清除。
    GameClosed,
    /// 还原失败，记录保留供下次重试。
    Failed(String),
}

impl RestoreOutcome {
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Restored(left, top) => format!("已按停靠记录把游戏窗口还原到（{left},{top}）"),
            Self::NoRecord => "没有停靠记录，无需还原".to_string(),
            Self::CorruptRecord => "停靠记录损坏，已清除".to_string(),
            Self::GameClosed => "游戏窗口已关闭，停靠记录已清除".to_string(),
            Self::Failed(msg) => format!("还原停靠记录失败（记录已保留）：{msg}"),
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn window_layered_alpha(hwnd: windows::Win32::Foundation::HWND) -> Option<u8> {
    use windows::Win32::UI::WindowsAndMessaging::{GetLayeredWindowAttributes, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA};
    let mut alpha = 0u8;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
    (unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }.is_ok()
        && flags.0 & LWA_ALPHA.0 != 0).then_some(alpha)
}

fn restore_owned_style_bits(current: isize, original: isize, mask: isize) -> isize {
    (current & !mask) | (original & mask)
}

#[cfg(target_os = "windows")]
fn restore_click_through_window(
    hwnd: windows::Win32::Foundation::HWND,
    orig_ex_style: Option<isize>,
) -> bool {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, IsWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        GWL_EXSTYLE, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOACTIVATE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } { return false; }
    // Without the original style there is no proof of which bits were ours.
    let Some(original) = orig_ex_style else { return false; };
    let cur = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let mask = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
    let next_ex = restore_owned_style_bits(cur, original, mask);
    // Restore opacity before removing the layer; do not rewrite unrelated
    // extended styles or force the window above other applications.
    if cur & WS_EX_LAYERED.0 as isize != 0 {
        let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
    }
    unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex) };
    let refreshed = unsafe {
        SetWindowPos(hwnd, None, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED)
    }.is_ok();
    let actual = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    if !refreshed || actual & mask != next_ex & mask
        || (actual & WS_EX_LAYERED.0 as isize != 0 && window_layered_alpha(hwnd) != Some(255))
    {
        return false;
    }
    if ACTIVE_TRANSPARENT_HWND.load(Ordering::Acquire) == hwnd.0 as isize {
        ACTIVE_TRANSPARENT_HWND.store(0, Ordering::Release);
        ACTIVE_TRANSPARENT_PID.store(0, Ordering::Release);
        ACTIVE_TRANSPARENT_HAS_ORIG.store(false, Ordering::Release);
    }
    true
}

/// 崩溃钩子紧急还原：把当前透明穿透停靠的游戏窗口摘掉透明属性并恢复可见。
#[cfg(target_os = "windows")]
pub fn emergency_restore_transparent_window() {
    use windows::Win32::Foundation::HWND;
    let h = ACTIVE_TRANSPARENT_HWND.swap(0, Ordering::AcqRel);
    if h == 0 {
        return;
    }
    let pid = ACTIVE_TRANSPARENT_PID.swap(0, Ordering::AcqRel);
    let has_orig = ACTIVE_TRANSPARENT_HAS_ORIG.swap(false, Ordering::AcqRel);
    let orig_ex = has_orig.then(|| ACTIVE_TRANSPARENT_ORIG_EX.load(Ordering::Acquire));
    if pid != 0 && crate::window720::window_pid(h) == pid {
        restore_click_through_window(HWND(h as _), orig_ex);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn emergency_restore_transparent_window() {}

#[cfg(target_os = "windows")]
extern "system" fn unhandled_exception_filter(_info: *const core::ffi::c_void) -> i32 {
    // Never wait for another thread, touch the journal or assume success
    // during an SEH crash. Startup will still verify the recorded placement.
    if let Ok(armed) = OFFSCREEN_ORIGIN.try_lock() {
        if let Some(origin) = *armed { request_emergency_move(origin); }
    }
    emergency_restore_transparent_window();
    0 // EXCEPTION_CONTINUE_SEARCH
}

/// 注册 Windows 原生未捕获异常过滤器（SEH/FFI 崩溃兜底还原透明穿透窗口）。
#[cfg(target_os = "windows")]
pub fn install_crash_rescue_filter() {
    extern "system" {
        fn SetUnhandledExceptionFilter(
            lp_top_level_exception_filter: Option<
                extern "system" fn(*const core::ffi::c_void) -> i32,
            >,
        ) -> *const core::ffi::c_void;
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    }
}

#[cfg(not(target_os = "windows"))]
pub fn install_crash_rescue_filter() {}

/// Clear an unresolved journal only after successful enumeration proves the
/// original owner gone. Test callers inject the inventory; real paths never
/// interpret an enumeration error as process exit.
#[cfg(target_os = "windows")]
fn clear_record_after_owner_exit(
    data_dir: &Path,
    owner: Option<u32>,
    presence: impl FnOnce(Option<u32>) -> Result<bool, String>,
) -> Result<(), String> {
    match presence(owner) {
        Ok(false) => clear_verified_record(data_dir),
        Ok(true) => Err("原游戏进程仍存在，保留停靠记录".into()),
        Err(e) => Err(format!("原游戏进程状态未核实，保留停靠记录：{e}")),
    }
}
/// Crash recovery only touches the recorded window/process identity. A
/// different game process must never inherit an old window's geometry or
/// transparency state. Legacy records without a PID cannot prove the owner
/// and are retained until the game is confirmed closed.
#[cfg(target_os = "windows")]
pub fn restore_from_record(data_dir: &Path) -> RestoreOutcome {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, ShowWindow, SW_RESTORE};

    let path = park_record_path(data_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RestoreOutcome::NoRecord,
        // 读不出来（占用/瞬时 IO）保留记录，下次启动还能再试。
        Err(e) => return RestoreOutcome::Failed(format!("读停靠记录失败：{e}")),
    };
    let rec: ParkRecord = match serde_json::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            return match crate::restart::game_presence() {
                Ok(false) => match clear_verified_record(data_dir) {
                    Ok(()) => RestoreOutcome::CorruptRecord,
                    Err(e) => RestoreOutcome::Failed(e),
                },
                Ok(true) => RestoreOutcome::Failed(format!("停靠记录损坏，游戏仍运行，拒绝猜测窗口：{e}")),
                Err(err) => RestoreOutcome::Failed(format!("停靠记录损坏且进程状态未知：{err}")),
            };
        }
    };

    // No name-only retarget: after a restart an old parked-window record
    // must not resize or change styles on a new game process.
    let hwnd = HWND(rec.hwnd as isize as *mut core::ffi::c_void);
    let owner_pid = crate::window720::window_pid(hwnd.0 as isize);
    let valid = !hwnd.0.is_null() && unsafe { IsWindow(Some(hwnd)).as_bool() }
        && owner_pid != 0 && rec.owner_pid == Some(owner_pid)
        && !rec.process_name.is_empty() && same_process_name(&process_name_of_hwnd(hwnd), &rec.process_name);
    if !valid {
        return match clear_record_after_owner_exit(data_dir, rec.owner_pid, crate::restart::journal_owner_presence) {
            Ok(()) => RestoreOutcome::GameClosed,
            Err(e) => RestoreOutcome::Failed(format!("无法核实原窗口及进程，拒绝修改当前游戏窗口：{e}")),
        };
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let restored = if rec.transparent_click_through {
        if restore_record_window(hwnd, owner_pid, &rec) { Ok(()) } else { Err("透明样式恢复未核实".into()) }
    } else {
        let placed = restore_window_rect_checked(hwnd, owner_pid, (rec.left, rec.top, rec.width, rec.height));
        restore_controls(hwnd, owner_pid, rec.restore_minimize, rec.restore_taskbar).and(placed)
    };
    if restored.is_ok() { disarm_origin(rec.hwnd as isize, owner_pid); }
    if let Err(e) = restored.and_then(|()| clear_verified_record(data_dir)) {
        RestoreOutcome::Failed(e)
    } else {
        let (left, top) = read_window_geometry(hwnd, owner_pid)
            .map(|(left, top, _, _)| (left, top)).unwrap_or((rec.left, rec.top));
        RestoreOutcome::Restored(left, top)
    }

}

/// 在窗口刚被用户激活或刚结束停靠时，允许 Win32/DWM 完成一次异步位置提交。
/// 每次尝试仍会重新核对 HWND、PID 和进程名，失败记录不会被盲目清除。
#[cfg(target_os = "windows")]
pub fn restore_from_record_with_retry(data_dir: &Path) -> RestoreOutcome {
    let mut outcome = restore_from_record(data_dir);
    for _ in 1..RESTORE_RETRY_ATTEMPTS {
        if !matches!(outcome, RestoreOutcome::Failed(_)) || !recovery_pending(data_dir) {
            break;
        }
        std::thread::sleep(RESTORE_RETRY_DELAY);
        outcome = restore_from_record(data_dir);
    }
    outcome
}

/// Linux 桩：停靠仅 Windows，返回明确错误（不假装成功）。
#[cfg(not(target_os = "windows"))]
pub struct Parker;

#[cfg(not(target_os = "windows"))]
impl Parker {
    pub fn start(_hwnd: isize, _data_dir: &Path) -> Result<Self, String> {
        Err("后台停靠仅支持 Windows（需移动游戏窗口）".to_string())
    }

    pub fn start_with_target(
        _hwnd: isize,
        _data_dir: &Path,
        _target: ParkTarget,
    ) -> Result<Self, String> {
        Err("后台停靠仅支持 Windows（需移动游戏窗口）".to_string())
    }

    #[must_use]
    pub fn is_parked(&self) -> bool {
        false
    }

    #[must_use]
    pub fn corrections(&self) -> u32 {
        0
    }

    pub fn stop_watchdog_only(&mut self) {}

    pub fn stop(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn park_target_points() {
        assert_eq!(
            ParkTarget::Offscreen.point(3840, 100),
            (3904, 100),
            "屏外停靠：右边界 +64，Y 保持原位"
        );
    }

    #[test]
    fn park_x_and_shrink_rules_match_csharp() {
        assert_eq!(park_x(3840), 3904);
        assert!(is_shrunk(1280, 70), "原宽 1280 缩到 70 应判缩窗");
        assert!(!is_shrunk(1280, 700), "700 ≥ 640 不判缩窗");
        assert!(!is_shrunk(640, 70), "原宽 <800 不判缩窗");
    }

    #[test]
    fn blind_watch_restores_after_3_black_frames() {
        let mut w = ParkedBlindWatch::new();
        let t0 = Instant::now();
        assert!(!w.observe(true, false, true, t0));
        assert!(
            !w.observe(true, false, true, t0 + Duration::from_millis(500)),
            "间隔 <1s 不计"
        );
        assert!(!w.observe(true, false, true, t0 + Duration::from_secs(1)));
        assert!(
            w.observe(true, false, true, t0 + Duration::from_secs(2)),
            "第 3 帧应触发还原"
        );
        // 有画面即清零；进程内捕获（WGC）不触发。
        let mut w2 = ParkedBlindWatch::new();
        assert!(!w2.observe(true, false, true, t0));
        assert!(
            !w2.observe(true, false, false, t0 + Duration::from_secs(1)),
            "有画面清零"
        );
        assert!(!w2.observe(true, false, true, t0 + Duration::from_secs(2)));
        assert!(
            !w2.observe(true, true, true, t0 + Duration::from_secs(3)),
            "WGC 捕获不触发"
        );
    }

    #[test]
    fn process_name_matching_ignores_exe_suffix_and_case() {
        // v2 记录写 "eFootball.exe"，C# 旧记录写 "eFootball"，
        // 进程枚举拿到的大小写也可能不同——都算同一个游戏。
        assert!(same_process_name("eFootball.exe", "eFootball"));
        assert!(same_process_name("EFOOTBALL.EXE", "efootball.exe"));
        assert!(same_process_name("eFootballOnline.exe", "eFootballOnline"));
        assert!(!same_process_name("eFootball.exe", "eFootballOnline"));
        assert!(!same_process_name("eFootball.exe", "explorer.exe"));
    }

    #[test]
    fn restore_outcome_messages_are_user_readable() {
        assert!(RestoreOutcome::Restored(120, 80).message().contains("120,80"));
        assert!(RestoreOutcome::NoRecord.message().contains("无需还原"));
        assert!(RestoreOutcome::GameClosed.message().contains("已关闭"));
        assert!(RestoreOutcome::Failed("测试".into())
            .message()
            .contains("记录已保留"));
    }

    #[test]
    fn sleep_checked_sleeps_full_and_returns_early() {
        // 信号未置位：睡满返回 true；信号已置位：立刻返回 false（P2-19）。
        let flag = std::sync::atomic::AtomicBool::new(false);
        let t0 = Instant::now();
        assert!(sleep_checked(&flag, Duration::from_millis(120)));
        assert!(t0.elapsed() >= Duration::from_millis(100));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        let t0 = Instant::now();
        assert!(!sleep_checked(&flag, Duration::from_secs(10)));
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "已叫停时 join 不应等满整个间隔，实测 {:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn park_record_roundtrip() {
        let dir = std::env::temp_dir().join(format!("v2-park-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = ParkRecord {
            process_name: "eFootball.exe".to_string(),
            hwnd: 12345,
            owner_pid: Some(42),
            left: 100,
            top: 200,
            width: 1280,
            height: 720,
            parked_at: "2026-12-04 12:00:00".to_string(),
            transparent_click_through: true,
            orig_ex_style: Some(0x0004_0000),
            restore_taskbar: false,
            restore_minimize: false,
        };
        save_park_record(&dir, &rec).unwrap();
        let back = load_park_record(&dir).unwrap();
        assert_eq!(back.hwnd, 12345);
        assert_eq!(back.owner_pid, Some(42));
        assert!(save_park_record(&dir, &rec).is_err(), "never overwrite unresolved journal");
        assert_eq!(load_park_record(&dir).unwrap().hwnd, 12345);
        assert_eq!(back.width, 1280);
        assert!(back.transparent_click_through);
        assert_eq!(back.orig_ex_style, Some(0x0004_0000));
        clear_park_record(&dir);
        assert!(load_park_record(&dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Windows desktop with the Shell taskbar"]
    fn shell_taskbar_round_trip_on_owned_offscreen_window() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW, WS_EX_APPWINDOW,
        };
        let dir = std::env::temp_dir().join(format!("efb-shell-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let h = unsafe { CreateWindowExW(WS_EX_APPWINDOW, w!("STATIC"), w!("eFB taskbar test"),
            WS_OVERLAPPEDWINDOW, 30000, 40, 880, 540, None, None, None, None) }.unwrap();
        let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
        assert!(has_app_button(h));
        let mut parked = Parker::start(h.0 as isize, &dir).unwrap();
        let rec = load_park_record(&dir).unwrap();
        assert!(rec.restore_minimize && rec.restore_taskbar);
        assert!(!has_minimize_button(h));
        assert!(parked.stop_checked_with_cancel(|| true).is_err());
        assert!(parked.is_parked() && recovery_pending(&dir));
        assert!(parked.stop_checked());
        assert!(has_minimize_button(h));
        assert!(has_app_button(h));
        assert!(!recovery_pending(&dir));
        unsafe { DestroyWindow(h).unwrap(); }
        std::fs::remove_dir(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn parked_minimize_and_taskbar_controls_respect_owner_and_original_style() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowLongW, GWL_STYLE, WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE,
        };
        let dir = std::env::temp_dir().join(format!("efb-button-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("parking controls test"),
            WS_OVERLAPPEDWINDOW, 30, 40, 880, 540, None, None, None, None) }.unwrap();
        let hwnd = h.0 as isize;
        let pid = crate::window720::window_pid(hwnd);
        let style = || unsafe { GetWindowLongW(h, GWL_STYLE) };
        let before = style();
        assert!(has_minimize_button(h));
        assert!(!has_app_button(h), "hidden windows have no button to restore");
        assert!(set_minimize_button(h, pid.wrapping_add(1), false).is_err());
        assert!(set_taskbar_button(h, pid.wrapping_add(1), false).is_err());
        assert_eq!(before, style());
        for _ in 0..3 {
            let mut parked = Parker::start(hwnd, &dir).unwrap();
            let rec = load_park_record(&dir).unwrap();
            assert!(rec.restore_minimize && !rec.restore_taskbar);
            assert!(!has_minimize_button(h));
            assert!(parked.stop_checked());
            assert_eq!(before, style());
        }
        // A stop arriving during hot unpark leaves the same owner for terminal cleanup.
        let mut parked = Parker::start(hwnd, &dir).unwrap();
        assert!(parked.stop_checked_with_cancel(|| true).is_err());
        assert!(parked.is_parked() && recovery_pending(&dir));
        drop(parked);
        assert!(!recovery_pending(&dir));
        assert_eq!(before, style());
        assert!(window_rect_matches(h, pid, (30, 40, 880, 540)));
        unsafe { DestroyWindow(h).unwrap(); }
        std::fs::remove_dir(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn vanished_parked_window_and_unconfirmed_exit_preserve_journal() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};
        let dir = std::env::temp_dir().join(format!("efb-park-owner-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("parked owner test"),
            WS_POPUP, 30, 40, 880, 540, None, None, None, None) }.unwrap();
        let mut parked = Parker::start(h.0 as isize, &dir).unwrap();
        let pid = parked.owner_pid;
        let journal = park_record_path(&dir);
        let before = std::fs::read(&journal).unwrap();
        unsafe { DestroyWindow(h) }.unwrap();
        // The dummy HWND is gone, but its owner is this still-running test process.
        assert!(crate::restart::journal_owner_presence(Some(pid)).unwrap());
        assert!(!parked.stop_checked());
        parked.disarm_after_kill();
        assert_eq!(std::fs::read(&journal).unwrap(), before);
        assert!(matches!(restore_from_record(&dir), RestoreOutcome::Failed(_)));
        drop(parked);
        assert!(clear_record_after_owner_exit(&dir, Some(pid), |owner| {
            assert_eq!(owner, Some(pid)); Err("enumeration failed".into())
        }).is_err());
        assert_eq!(std::fs::read(&journal).unwrap(), before);
        // Simulate authoritative absence without killing any real process.
        clear_record_after_owner_exit(&dir, Some(pid), |owner| {
            assert_eq!(owner, Some(pid)); Ok(false)
        }).unwrap();
        assert!(!recovery_pending(&dir));
        std::fs::remove_dir(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn real_dummy_parking_journal_identity_and_checked_restore() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};
        let dir = std::env::temp_dir().join(format!("efb-park-dummy-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("eFB parking test"),
            WS_POPUP, 30, 40, 880, 540, None, None, None, None) }.unwrap();
        let hwnd = h.0 as isize;
        let pid = crate::window720::window_pid(hwnd);
        assert_ne!(pid, 0);
        let geometry = (30, 40, 880, 540);
        assert!(window_rect_matches(h, pid, geometry));
        let rec = ParkRecord {
            process_name: process_name_of_hwnd(h),
            hwnd: hwnd as i64,
            owner_pid: Some(pid),
            left: 30, top: 40, width: 880, height: 540,
            parked_at: "test".into(), transparent_click_through: false, orig_ex_style: None,
            restore_taskbar: false,
            restore_minimize: false,
        };
        save_park_record(&dir, &rec).unwrap();
        assert!(Parker::start(hwnd, &dir).is_err());
        assert!(window_rect_matches(h, pid, geometry));
        clear_park_record(&dir);
        // A stale PID or stopped watchdog must never move even a valid HWND.
        let stop = std::sync::atomic::AtomicBool::new(false);
        watchdog_tick(h, pid.wrapping_add(1), &stop, 880, 540, 600, 900, true, true);
        assert!(window_rect_matches(h, pid, geometry));
        stop.store(true, Ordering::Release);
        watchdog_tick(h, pid, &stop, 880, 540, 600, 900, true, true);
        assert!(window_rect_matches(h, pid, geometry));
        stop.store(false, Ordering::Release);
        // A system move back onto the desktop must not disable correction.
        watchdog_tick(h, pid, &stop, 880, 540, 600, 900, true, true);
        assert!(window_rect_matches(h, pid, (900, 600, 880, 540)));
        let origin = OffscreenOrigin { hwnd, pid, left: geometry.0, top: geometry.1 };
        request_emergency_move(OffscreenOrigin { pid: pid.wrapping_add(1), ..origin });
        assert!(window_rect_matches(h, pid, (900, 600, 880, 540)));
        request_emergency_move(origin);
        assert!(window_rect_matches(h, pid, geometry));

        let mut parked = Parker::start(hwnd, &dir).unwrap();
        assert!(recovery_pending(&dir));
        assert!(parked.stop_checked());
        assert!(parked.stop_checked());
        assert!(window_rect_matches(h, pid, geometry));
        assert!(!recovery_pending(&dir));

        // Repeated park/show cycles never leave a stale owner or journal.
        for _ in 0..20 {
            let mut cycle = Parker::start(hwnd, &dir).unwrap();
            assert!(!window_rect_matches(h, pid, geometry), "park must actually move the window");
            assert!(cycle.stop_checked());
            assert!(window_rect_matches(h, pid, geometry));
            assert!(!recovery_pending(&dir));
        }
        // Deny deletion after the geometry succeeds. The same Parker must
        // still be retryable, rather than reporting success or becoming stuck.
        use std::os::windows::fs::OpenOptionsExt;
        let mut cycle = Parker::start(hwnd, &dir).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0)
            .open(park_record_path(&dir)).unwrap();
        assert!(!cycle.stop_checked());
        assert!(recovery_pending(&dir));
        assert!(window_rect_matches(h, pid, geometry));
        drop(held);
        assert!(cycle.stop_checked());
        assert!(!recovery_pending(&dir));
        drop(cycle);

        let recovery_record = ParkRecord {
            process_name: process_name_of_hwnd(h),
            hwnd: hwnd as i64,
            owner_pid: Some(pid),
            left: geometry.0,
            top: geometry.1,
            width: geometry.2,
            height: geometry.3,
            parked_at: "test-retry".into(),
            restore_taskbar: false,
            restore_minimize: false,
            transparent_click_through: false,
            orig_ex_style: None,
        };
        save_park_record(&dir, &recovery_record).unwrap();
        assert_eq!(restore_from_record_with_retry(&dir), RestoreOutcome::Restored(30, 40));
        assert!(!recovery_pending(&dir));

        let mut parked = Parker::start(hwnd, &dir).unwrap();
        parked.owner_pid = pid.wrapping_add(1);
        assert!(!parked.stop_checked());
        assert!(!parked.stop_checked(), "repeated failed restoration stays failed");
        assert!(recovery_pending(&dir));
        // A transient identity check failure must leave the Parker retryable.
        // Once the same window is verified again, the journal is cleared.
        parked.owner_pid = pid;
        assert!(parked.stop_checked());
        assert!(!recovery_pending(&dir));
        drop(parked);
        unsafe { DestroyWindow(h) }.unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn bounded_restore_accepts_late_success_and_stop_has_priority() {
        use std::cell::Cell;
        for failed in [1, 2, 4, 10] {
            let calls = Cell::new(0);
            assert!(retry_restore(|| {
                calls.set(calls.get() + 1);
                if calls.get() <= failed { Err("DWM late".into()) } else { Ok(()) }
            }, RESTORE_RETRY_ATTEMPTS, Duration::ZERO, || false).is_ok());
            assert_eq!(calls.get(), failed + 1);
        }
        let calls = Cell::new(0);
        let res = retry_restore(|| {
            calls.set(calls.get()+1);
            Err("geometry".into())
        }, RESTORE_RETRY_ATTEMPTS, Duration::ZERO, || calls.get() >= 3);
        assert!(res.unwrap_err().contains("用户停止"));
        assert_eq!(calls.get(), 3);
        let calls = Cell::new(0);
        assert!(retry_restore(|| {
            calls.set(calls.get()+1); Err("geometry".into())
        }, RESTORE_RETRY_ATTEMPTS, Duration::ZERO, || false).is_err());
        assert_eq!(calls.get(), RESTORE_RETRY_ATTEMPTS);
    }

    #[test]
    fn parking_position_tolerance_does_not_hide_bad_dimensions() {
        let target = (1920, -50, 1298, 767);
        assert!(geometry_matches((1936, -34, 1300, 765), target, 16, 2));
        for diff in [3, 16] {
            assert!(!geometry_matches((1936, -34, 1298 + diff, 767), target, 16, 2));
        }
        assert!(!geometry_matches((1937, -50, 1298, 767), target, 16, 2));
    }

    #[test]
    fn transparency_restore_only_reverts_our_style_bits() {
        let mask = 0b0011;
        assert_eq!(restore_owned_style_bits(0b1111, 0b0100, mask), 0b1100);
        assert_eq!(restore_owned_style_bits(0b1111, 0b0101, mask), 0b1101);
    }

    #[test]
    fn parking_persists_until_disabled_and_can_hot_toggle_repeatedly() {
        use ParkingTransition::*;
        let mut p = ParkingLifecycle::new(true, false);
        for _ in 0..20 {
            // Neither taskbar activation nor pause is a reason to unpark.
            for _ in 0..5 { assert_eq!(p.plan(true, true), None); }
            assert_eq!(p.plan(false, true), ShowDisabled);
            assert_eq!(p.plan(false, false), None);
            assert_eq!(p.plan(true, false), TryPark);
            p.complete();
            assert_eq!(p.plan(true, false), None);
        }
        p.block();
        assert_eq!(p.plan(true, false), None);
        assert_eq!(p.plan(false, false), None);
        assert_eq!(p.plan(true, false), None, "failed recovery does not blindly re-park");
    }

    #[test]
    fn recovered_parking_retries_once_and_only_explicit_toggle_reopens_budget() {
        use ParkingTransition::*;
        let mut p = ParkingLifecycle::new(true, false);
        p.wait_for_toggle();
        for _ in 0..20 {
            p.rearm();
            assert_eq!(p.plan(true, false), None);
        }
        assert!(!p.verified_fallback(false, "wgc", "gdi"));
        assert!(!p.verified_fallback(true, "wgc", "dxgi"));
        assert!(!p.verified_fallback(true, "gdi", "gdi"));
        assert!(p.verified_fallback(true, "wgc", "gdi"));
        assert_eq!(p.plan(true, false), TryPark);
        p.complete();
        p.wait_for_toggle();
        assert!(!p.verified_fallback(true, "wgc", "gdi"));
        assert_eq!(p.plan(true, false), None);
        assert_eq!(p.plan(false, false), None);
        assert_eq!(p.plan(true, false), TryPark);
        p.complete();
        assert_eq!(p.plan(true, true), None);
        p.wait_for_toggle();
        assert!(p.verified_fallback(true, "wgc", "gdi"));
        p.wait_for_toggle();
        p.block();
        assert_eq!(p.plan(false, false), None);
        assert_eq!(p.plan(true, false), None);
    }

    #[test]
    fn watchdog_sleep_still_interruptible_during_a_long_interval() {
        let mut checked = 0;
        let start = Instant::now();
        assert!(!sleep_guarded(Duration::from_secs(60), || {
            checked += 1;
            checked < 3
        }));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn linux_parker_errors_honestly() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(Parker::start(0, Path::new("/tmp")).is_err());
        }
    }
}
