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
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_HWND: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_ORIG_EX: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static ACTIVE_TRANSPARENT_HAS_ORIG: AtomicBool = AtomicBool::new(false);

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
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub parked_at: String,
    #[serde(default)]
    pub transparent_click_through: bool,
    #[serde(default)]
    pub orig_ex_style: Option<isize>,
}

pub fn park_record_path(data_dir: &Path) -> PathBuf {
    data_dir.join("parked-window.json")
}

pub fn save_park_record(data_dir: &Path, record: &ParkRecord) -> Result<(), String> {
    let path = park_record_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    let text =
        serde_json::to_string_pretty(record).map_err(|e| format!("停靠记录序列化失败：{e}"))?;
    std::fs::write(&tmp, text).map_err(|e| format!("停靠记录写盘失败（{}）：{e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        // Windows 上目标已存在时 rename 可能失败，回退删旧再改名。
        let _ = std::fs::remove_file(&path);
        if let Err(e2) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("停靠记录替换失败（{}）：{e} / {e2}", path.display()));
        }
    }
    Ok(())
}

pub fn load_park_record(data_dir: &Path) -> Option<ParkRecord> {
    let text = std::fs::read_to_string(park_record_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn clear_park_record(data_dir: &Path) {
    let _ = std::fs::remove_file(park_record_path(data_dir));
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

// ---------------------------------------------------------------------------
// Windows 真实现（Win32）：停靠 + 看门狗线程。
// ---------------------------------------------------------------------------

/// 停靠器（Windows-only）。`start` 后看门狗线程每 2500ms 检查一次；
/// `stop` 还原窗口并清理记录；`stop_watchdog_only` 只停看门狗不还原
///（C# `StopWatchdogOnly`，重启流程里用）。
/// 停靠记录落盘失败时 `start` 不回滚（窗口已移走），错误记在
/// [`Parker::record_save_error`] 里，调用方应取到后记 error 日志（P2-14）。
#[cfg(target_os = "windows")]
pub struct Parker {
    hwnd: windows::Win32::Foundation::HWND,
    orig_left: i32,
    orig_top: i32,
    orig_w: i32,
    orig_h: i32,
    transparent_click_through: bool,
    orig_ex_style: Option<isize>,
    data_dir: PathBuf,
    parked: bool,
    corrections: u32,
    /// 停靠记录落盘失败时的错误（`None` = 已落盘；P2-14）。
    record_save_error: Option<String>,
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
            SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
            SWP_NOACTIVATE, SWP_NOZORDER,
        };

        let watchdog_interval = watchdog_interval.clamp(Duration::from_millis(500), Duration::from_secs(60));
        let h = HWND(hwnd as *mut core::ffi::c_void);
        if !unsafe { IsWindow(Some(h)).as_bool() } {
            return Err("停靠失败：游戏窗口句柄无效（窗口已关闭？）".to_string());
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
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let process_name = process_name_of_hwnd(h);
        // 若已有同句柄或同进程的停靠记录且原矩形在屏幕内，沿用原坐标，避免二次停靠把屏外坐标当原位写覆盖。
        let (orig_left, orig_top, orig_w, orig_h) = match load_park_record(data_dir) {
            Some(prev)
                if (prev.hwnd == hwnd as i64 || same_process_name(&prev.process_name, &process_name))
                    && prev.width >= 200
                    && prev.height >= 150
                    && prev.left + prev.width > vx
                    && prev.top + prev.height > vy
                    && prev.left < vx + vw
                    && prev.top < vy + vh =>
            {
                (prev.left, prev.top, prev.width, prev.height)
            }
            _ => (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ),
        };
        if orig_w <= 0 || orig_h <= 0 {
            return Err("停靠失败：窗口尺寸异常".to_string());
        }
        let (target_x, target_y, transparent_click_through, orig_ex_style) =
            if matches!(target, ParkTarget::TransparentClickThrough) {
                use windows::Win32::Foundation::COLORREF;
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW,
                    GWL_EXSTYLE, HWND_BOTTOM, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOMOVE,
                    SWP_NOSIZE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
                };
                let prev_ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
                let next_ex = prev_ex | (WS_EX_LAYERED.0 as isize) | (WS_EX_TRANSPARENT.0 as isize);
                unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, next_ex) };
                if let Err(e) = unsafe { SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA) } {
                    unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, prev_ex) };
                    return Err(format!("透明穿透停靠失败（SetLayeredWindowAttributes）：{e}"));
                }
                let ok = unsafe {
                    SetWindowPos(
                        h,
                        Some(HWND_BOTTOM),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    )
                };
                if let Err(e) = ok {
                    let _ = unsafe { SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA) };
                    unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, prev_ex) };
                    return Err(format!("透明穿透停靠失败（SetWindowPos）：{e}"));
                }
                ACTIVE_TRANSPARENT_ORIG_EX.store(prev_ex, Ordering::Relaxed);
                ACTIVE_TRANSPARENT_HAS_ORIG.store(true, Ordering::Release);
                ACTIVE_TRANSPARENT_HWND.store(hwnd, Ordering::Release);
                (orig_left, orig_top, true, Some(prev_ex))
            } else {
                // 停靠点：屏外 = 虚拟屏幕右边界外 64px，Y 保持原位（C# 同款）；
                // 虚拟屏 = 虚拟屏左上角。
                let (tx, ty) = target.point(vx + vw, orig_top);
                let ok = unsafe {
                    SetWindowPos(
                        h,
                        Some(HWND_TOP),
                        tx,
                        ty,
                        orig_w,
                        orig_h,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                };
                if let Err(e) = ok {
                    let code = e.code().0;
                    // B7：这里原来只比 `code == 5`，但 `windows` crate 交回来的是 HRESULT
                    //（`HRESULT_FROM_WIN32(ERROR_ACCESS_DENIED)` = 0x80070005 = -2147024891），
                    // 永远不等于 5，于是真实的 UIPI 拒绝被降级成“错误码 -2147024891”这种
                    // 看不懂的提示。两个值都认，并按是否已提权给出可执行的处置。
                    if code == 5 || code == -2147024891 {
                        let hint = if crate::restart::is_elevated() {
                            "本程序已是管理员，仍被拒绝——游戏窗口受反作弊保护，无法从外部移动，请关闭「后台停靠」"
                        } else {
                            "游戏以管理员身份运行，本程序不是管理员，无法移动该窗口；请以管理员身份重启本程序，或在设置里关闭「后台停靠」"
                        };
                        return Err(format!("停靠失败：被 UIPI 拒绝（{hint}）"));
                    }
                    return Err(format!("停靠失败：SetWindowPos 错误码 {code}（0x{code:X}）"));
                }
                (tx, ty, false, None)
            };
        let record = ParkRecord {
            process_name,
            hwnd: hwnd as i64,
            left: orig_left,
            top: orig_top,
            width: orig_w,
            height: orig_h,
            parked_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            transparent_click_through,
            orig_ex_style,
        };
        // 停靠记录落盘失败不能吞（P2-14）：窗口已经被移走，记录没了崩溃后就
        // 无法还原。这里不因此让 start 失败（回滚反而更乱），错误记在结构里，
        // 调用方用 `record_save_error()` 取到后记 error 日志/报给用户。
        let record_save_error = save_park_record(data_dir, &record).err();
        // 看门狗：先 600ms 后首检（缩窗多发生在停靠后数百毫秒内），再按配置间隔一拍。
        // HWND（*mut c_void）不是 Send：线程边界只传 isize，到线程里再还原。
        let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag2 = std::sync::Arc::clone(&stop_flag);
        let data_dir2 = data_dir.to_path_buf();
        let check_y_drift = false;
        let check_x_drift = !transparent_click_through;
        let watchdog = std::thread::spawn(move || {
            let h = HWND(hwnd as *mut core::ffi::c_void);
            // 首检前 600ms 与每拍都按 100ms 切片睡、每片查停止信号：
            // stop_watchdog_only 的 join() 最多等一片 + 一拍，不再拖满整个间隔（P2-19）。
            if !sleep_checked(&flag2, Duration::from_millis(600)) {
                return;
            }
            let mut first = true;
            loop {
                watchdog_tick(
                    h,
                    orig_w,
                    orig_h,
                    orig_left,
                    target_y,
                    target_x,
                    !first && check_x_drift,
                    check_y_drift,
                    &data_dir2,
                );
                first = false;
                if !sleep_checked(&flag2, watchdog_interval) {
                    break;
                }
            }
        });
        Ok(Self {
            hwnd: h,
            orig_left,
            orig_top,
            orig_w,
            orig_h,
            transparent_click_through,
            orig_ex_style,
            data_dir: data_dir.to_path_buf(),
            parked: true,
            corrections: 0,
            record_save_error,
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

    /// 停靠记录落盘失败时的错误（`None` = 已落盘；P2-14）。
    /// 调用方在 `start_with_target` 返回 `Ok` 后应检查一次：失败意味着
    /// 崩溃后无法按记录还原窗口，要记 error 日志并报给用户。
    #[must_use]
    pub fn record_save_error(&self) -> Option<&str> {
        self.record_save_error.as_deref()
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
        self.parked = false;
        clear_park_record(&self.data_dir);
    }

    /// 还原窗口到原位并清理记录（`SetWindowPos` 失败且窗口仍活着时保留记录，供下次启动兜底）。
    pub fn stop(&mut self) {
        self.stop_checked();
    }

    pub fn stop_checked(&mut self) -> bool {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(h) = self.watchdog.take() {
            let _ = h.join();
        }
        if !self.parked {
            return true;
        }
        self.parked = false;
        if self.transparent_click_through {
            let restored = restore_click_through_window(self.hwnd, self.orig_ex_style);
            if restored {
                clear_park_record(&self.data_dir);
            }
            return restored;
        }
        use windows::Win32::UI::WindowsAndMessaging::{
            IsWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER,
        };
        let res = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                self.orig_left,
                self.orig_top,
                self.orig_w,
                self.orig_h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        if res.is_ok() || !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            clear_park_record(&self.data_dir);
        }
        res.is_ok()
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
    let deadline = Instant::now() + dur;
    loop {
        if flag.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(100)));
    }
}

/// 看门狗一拍（Windows）：漂移 → 移回去；缩窗 → 原地恢复尺寸。
/// `target_x` / `target_y` 为停靠点（屏外：右边界外 64px + 原 top；
/// 虚拟屏：虚拟屏左上角）。
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn watchdog_tick(
    h: windows::Win32::Foundation::HWND,
    orig_w: i32,
    orig_h: i32,
    _orig_left: i32,
    target_y: i32,
    target_x: i32,
    check_drift: bool,
    check_y_drift: bool,
    _data_dir: &Path,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER,
    };
    if !unsafe { IsWindow(Some(h)).as_bool() } || unsafe { IsIconic(h).as_bool() } {
        return; // 窗口已死或已被用户最小化：不与用户最小化动作对抗。
    }
    let mut rect = windows::Win32::Foundation::RECT::default();
    if unsafe { GetWindowRect(h, &mut rect) }.is_err() {
        return;
    }
    let (cur_w, cur_h) = (rect.right - rect.left, rect.bottom - rect.top);
    if is_shrunk(orig_w, cur_w) {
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
    if x_drifted || y_drifted {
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
fn restore_click_through_window(
    hwnd: windows::Win32::Foundation::HWND,
    orig_ex_style: Option<isize>,
) -> bool {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, IsWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        GWL_EXSTYLE, HWND_TOP, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOACTIVATE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let opaque = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) }.is_ok();
    let next_ex = orig_ex_style.unwrap_or_else(|| {
        let cur = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        cur & !(WS_EX_LAYERED.0 as isize) & !(WS_EX_TRANSPARENT.0 as isize)
    });
    unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex) };
    let refreshed = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
    }.is_ok();
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let mask = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
    if !refreshed || (style & mask) != (next_ex & mask)
        || (style & WS_EX_LAYERED.0 as isize != 0 && !opaque)
    {
        return false;
    }
    if ACTIVE_TRANSPARENT_HWND.load(Ordering::Acquire) == hwnd.0 as isize {
        ACTIVE_TRANSPARENT_HWND.store(0, Ordering::Release);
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
    let has_orig = ACTIVE_TRANSPARENT_HAS_ORIG.swap(false, Ordering::AcqRel);
    let orig_ex = has_orig.then(|| ACTIVE_TRANSPARENT_ORIG_EX.load(Ordering::Acquire));
    restore_click_through_window(HWND(h as _), orig_ex);
}

#[cfg(not(target_os = "windows"))]
pub fn emergency_restore_transparent_window() {}

#[cfg(target_os = "windows")]
extern "system" fn unhandled_exception_filter(_info: *const core::ffi::c_void) -> i32 {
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

/// 启动看门狗：检查游戏窗口是否残留透明穿透属性（上次崩溃/强杀遗留），有则立即还原。
#[cfg(target_os = "windows")]
pub fn rescue_ghost_game_window() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    let Some(hwnd) = crate::tools::find_game_window() else {
        return false;
    };
    let cur = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let has_layered = (cur & (WS_EX_LAYERED.0 as isize)) != 0;
    let has_transparent = (cur & (WS_EX_TRANSPARENT.0 as isize)) != 0;
    if has_layered && has_transparent {
        return restore_click_through_window(hwnd, None);
    }
    false
}

#[cfg(not(target_os = "windows"))]
pub fn rescue_ghost_game_window() -> bool {
    false
}

/// 启动兜底：按停靠记录把游戏窗口还原到原位置（C# `TryRestoreFromRecord`）。
///
/// 正常退出走 `Parker::stop()` 自己还原并清记录；这个入口只在上次是崩溃、
/// 强杀或更新中断时才有用。两道保护不能省：
/// 1. HWND 仍有效 **且属主进程名与记录一致**——游戏退出后 Windows 会把
///    同一个 HWND 值复用给别的窗口，只查 `IsWindow` 会把无关窗口挪走还
///    报告“已还原”；
/// 2. 进程重启后 HWND 必然失效，按记录里的进程名重新找可见主窗口。
///
/// 找不到就当游戏已关、清记录；`SetWindowPos` 被拒则保留记录下次再试
/// （瞬时权限/焦点问题不该让窗口永远停在屏外）。
#[cfg(target_os = "windows")]
pub fn restore_from_record(data_dir: &Path) -> RestoreOutcome {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, IsIconic, IsWindow, IsWindowVisible, SetWindowPos, ShowWindow, HWND_TOP,
        SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE,
    };
    use windows::core::BOOL;

    let path = park_record_path(data_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RestoreOutcome::NoRecord,
        // 读不出来（占用/瞬时 IO）保留记录，下次启动还能再试。
        Err(e) => return RestoreOutcome::Failed(format!("读停靠记录失败：{e}")),
    };
    let rec: ParkRecord = match serde_json::from_str(&text) {
        Ok(r) => r,
        Err(_) => {
            clear_park_record(data_dir);
            return RestoreOutcome::CorruptRecord;
        }
    };

    // 按进程名找主窗口（进程重启后旧 HWND 必然失效）。
    struct FindCtx {
        name: String,
        found: Option<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut FindCtx) };
        // 最小化的窗口 IsWindowVisible 仍为 true，不能排除——找到后下面会
        // ShowWindow(SW_RESTORE)，这正是 C# 的口径。
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        if same_process_name(&process_name_of_hwnd(hwnd), &ctx.name) {
            ctx.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut hwnd = HWND(rec.hwnd as isize as *mut core::ffi::c_void);
    if hwnd.0.is_null()
        || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || (rec.process_name.is_empty()
            || !same_process_name(&process_name_of_hwnd(hwnd), &rec.process_name))
    {
        let mut ctx = FindCtx {
            name: rec.process_name.clone(),
            found: None,
        };
        unsafe {
            let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut FindCtx as isize));
        }
        match ctx.found {
            Some(h) => hwnd = h,
            None => {
                clear_park_record(data_dir);
                return RestoreOutcome::GameClosed;
            }
        }
    }

    if unsafe { IsIconic(hwnd) }.as_bool() {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    if rec.transparent_click_through {
        if !restore_click_through_window(hwnd, rec.orig_ex_style) {
            return RestoreOutcome::Failed("未能确认透明停靠窗口已还原，已保留恢复记录。".into());
        }
        clear_park_record(data_dir);
        return RestoreOutcome::Restored(rec.left, rec.top);
    }
    // 让开当前焦点（停靠时窗口本来就不该抢前台），并保留尺寸。
    let ok = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            rec.left,
            rec.top,
            rec.width,
            rec.height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    };
    if ok.is_err() {
        return RestoreOutcome::Failed(format!(
            "SetWindowPos 被拒绝（窗口受保护或权限不足），{}",
            if crate::restart::is_elevated() {
                "本程序已是管理员，请关闭后台停靠"
            } else {
                "请以管理员身份重启本程序"
            }
        ));
    }
    clear_park_record(data_dir);
    RestoreOutcome::Restored(rec.left, rec.top)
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

    /// 停靠记录落盘失败时的错误（Linux 桩：无停靠，恒为 `None`）。
    #[must_use]
    pub fn record_save_error(&self) -> Option<&str> {
        None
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
            left: 100,
            top: 200,
            width: 1280,
            height: 720,
            parked_at: "2026-12-04 12:00:00".to_string(),
            transparent_click_through: true,
            orig_ex_style: Some(0x0004_0000),
        };
        save_park_record(&dir, &rec).unwrap();
        let back = load_park_record(&dir).unwrap();
        assert_eq!(back.hwnd, 12345);
        assert_eq!(back.width, 1280);
        assert!(back.transparent_click_through);
        assert_eq!(back.orig_ex_style, Some(0x0004_0000));
        clear_park_record(&dir);
        assert!(load_park_record(&dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn linux_parker_errors_honestly() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(Parker::start(0, Path::new("/tmp")).is_err());
        }
    }
}
