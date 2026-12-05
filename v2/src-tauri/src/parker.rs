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
use std::time::{Duration, Instant};

/// 看门狗间隔（C# `WATCHDOG_MS = 2500`）。
pub const WATCHDOG_INTERVAL: Duration = Duration::from_millis(2500);
/// 停靠点：虚拟屏幕右边界外 64px（C# `ParkedLeftOffset = 64`）。
pub const PARK_OFFSET_PX: i32 = 64;
/// 判缩窗：原宽 ≥800 且当前宽 < 原宽一半（C# `ShrinkDetectionWidth=800`、`ShrinkRatio=0.5`）。
pub const SHRINK_ORIG_MIN_W: i32 = 800;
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
    /// 虚拟显示器停靠：窗口左上角落虚拟屏左上角，保持原尺寸。
    Virtual {
        /// 虚拟屏左上角 x。
        x: i32,
        /// 虚拟屏左上角 y。
        y: i32,
    },
}

impl ParkTarget {
    /// 停靠点（左上角）：屏外 =（虚拟屏幕右边界 + 64，原 top）；
    /// 虚拟屏 =（虚拟屏左上角）。
    #[must_use]
    pub fn point(self, virtual_screen_right: i32, orig_top: i32) -> (i32, i32) {
        match self {
            Self::Offscreen => (park_x(virtual_screen_right), orig_top),
            Self::Virtual { x, y } => (x, y),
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
}

pub fn park_record_path(data_dir: &Path) -> PathBuf {
    data_dir.join("parked-window.json")
}

pub fn save_park_record(data_dir: &Path, record: &ParkRecord) -> Result<(), String> {
    let path = park_record_path(data_dir);
    let text =
        serde_json::to_string_pretty(record).map_err(|e| format!("停靠记录序列化失败：{e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("停靠记录写盘失败（{}）：{e}", path.display()))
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
#[cfg(target_os = "windows")]
pub struct Parker {
    hwnd: windows::Win32::Foundation::HWND,
    orig_left: i32,
    orig_top: i32,
    orig_w: i32,
    orig_h: i32,
    data_dir: PathBuf,
    parked: bool,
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
    /// 失败返回明确原因（窗口不存在 / 已最小化 / UIPI 拒绝等）。
    pub fn start_with_target(
        hwnd: isize,
        data_dir: &Path,
        target: ParkTarget,
    ) -> Result<Self, String> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowRect, IsIconic, IsWindow, SetWindowPos, HWND_TOP,
            SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOZORDER,
        };

        let h = HWND(hwnd as *mut core::ffi::c_void);
        if !unsafe { IsWindow(Some(h)).as_bool() } {
            return Err("停靠失败：游戏窗口句柄无效（窗口已关闭？）".to_string());
        }
        if unsafe { IsIconic(h).as_bool() } {
            return Err("停靠失败：游戏窗口已最小化，请先还原".to_string());
        }
        let mut rect = windows::Win32::Foundation::RECT::default();
        unsafe { GetWindowRect(h, &mut rect) }
            .map_err(|e| format!("停靠失败：读窗口矩形失败：{e}"))?;
        let (orig_left, orig_top) = (rect.left, rect.top);
        let (orig_w, orig_h) = (rect.right - rect.left, rect.bottom - rect.top);
        if orig_w <= 0 || orig_h <= 0 {
            return Err("停靠失败：窗口尺寸异常".to_string());
        }
        // 停靠点：屏外 = 虚拟屏幕右边界外 64px，Y 保持原位（C# 同款）；
        // 虚拟屏 = 虚拟屏左上角。
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let (target_x, target_y) = target.point(vx + vw, orig_top);
        let ok = unsafe {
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
        let process_name = process_name_of_hwnd(h);
        let record = ParkRecord {
            process_name,
            hwnd: hwnd as i64,
            left: orig_left,
            top: orig_top,
            width: orig_w,
            height: orig_h,
            parked_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        };
        let _ = save_park_record(data_dir, &record);
        // 看门狗：先 600ms 后首检（缩窗多发生在停靠后数百毫秒内），再 2500ms 一拍。
        // HWND（*mut c_void）不是 Send：线程边界只传 isize，到线程里再还原。
        let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag2 = std::sync::Arc::clone(&stop_flag);
        let data_dir2 = data_dir.to_path_buf();
        let watchdog = std::thread::spawn(move || {
            let h = HWND(hwnd as *mut core::ffi::c_void);
            std::thread::sleep(Duration::from_millis(600));
            loop {
                if flag2.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                watchdog_tick(h, orig_w, orig_h, orig_left, target_y, target_x, &data_dir2);
                std::thread::sleep(WATCHDOG_INTERVAL);
            }
        });
        Ok(Self {
            hwnd: h,
            orig_left,
            orig_top,
            orig_w,
            orig_h,
            data_dir: data_dir.to_path_buf(),
            parked: true,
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

    /// 只停看门狗，不还原（重启流程里用；C# `StopWatchdogOnly`）。
    pub fn stop_watchdog_only(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(h) = self.watchdog.take() {
            let _ = h.join();
        }
    }

    /// 还原窗口到原位并清理记录。
    pub fn stop(&mut self) {
        self.stop_watchdog_only();
        if !self.parked {
            return;
        }
        self.parked = false;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER,
        };
        let _ = unsafe {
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
        clear_park_record(&self.data_dir);
    }
}

#[cfg(target_os = "windows")]
impl Drop for Parker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 看门狗一拍（Windows）：漂移 → 移回去；缩窗 → 原地恢复尺寸。
/// `target_x` / `target_y` 为停靠点（屏外：右边界外 64px + 原 top；
/// 虚拟屏：虚拟屏左上角）。
#[cfg(target_os = "windows")]
fn watchdog_tick(
    h: windows::Win32::Foundation::HWND,
    orig_w: i32,
    orig_h: i32,
    _orig_left: i32,
    target_y: i32,
    target_x: i32,
    _data_dir: &Path,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER,
    };
    if !unsafe { IsWindow(Some(h)).as_bool() } {
        return; // 窗口已死：看门狗静默退出（宿主侧的重启流程会接管）。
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
    if rect.left != target_x || rect.top != target_y {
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
        assert_eq!(
            ParkTarget::Virtual { x: 3840, y: 0 }.point(3840, 100),
            (3840, 0),
            "虚拟屏停靠：虚拟屏左上角"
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
        };
        save_park_record(&dir, &rec).unwrap();
        let back = load_park_record(&dir).unwrap();
        assert_eq!(back.hwnd, 12345);
        assert_eq!(back.width, 1280);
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
