//! 实时画面的 DWM 零拷贝缩略图（对齐 C# `DwmLivePreview`）。
//!
//! C# 版的右侧「实时画面」不是抓帧，而是 `DwmRegisterThumbnail(主窗口 ← 游戏窗口)`：
//! 注册之后每一帧由 DWM 在合成阶段直接搬运，不抓帧、不编码、不走 IPC，帧率等于
//! 显示器刷新率、CPU ≈ 0。v2 之前只有帧流（帧环 PNG → base64 → IPC → <img> 解码），
//! 640×360 一帧 100–300KB，500ms 一张，观感就是「卡」。
//!
//! 这里把同一套 API 搬到 Tauri 窗口上：前端把预览框的 CSS 矩形（× devicePixelRatio
//! 转物理像素）报过来，本模块负责注册/更新/注销。前端在 DWM 生效时停止帧流轮询，
//! DWM 不可用（找不到游戏窗口、DWM 拒绝注册、独占全屏）时立即回退帧流。

#[cfg(any(windows, test))]
use std::collections::BTreeMap;
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard};

#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{HWND, RECT};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindow};

/// 已注册的缩略图。`dest` 是我们自己的窗口，`src` 是游戏窗口。
#[cfg(windows)]
struct Attached {
    dest: isize,
    src: isize,
    thumb: isize,
}

#[cfg(any(windows, test))]
struct PreviewSlots<T>(BTreeMap<String, T>);

#[cfg(any(windows, test))]
impl<T> PreviewSlots<T> {
    const fn new() -> Self {
        Self(BTreeMap::new())
    }

    fn get(&self, window: &str) -> Option<&T> {
        self.0.get(window)
    }

    fn replace(&mut self, window: &str, thumbnail: T) -> Option<T> {
        self.0.insert(window.to_owned(), thumbnail)
    }

    fn take(&mut self, window: &str) -> Option<T> {
        self.0.remove(window)
    }
}

#[cfg(windows)]
static STATE: Mutex<PreviewSlots<Attached>> = Mutex::new(PreviewSlots::new());

#[cfg(windows)]
fn lock_state() -> MutexGuard<'static, PreviewSlots<Attached>> {
    STATE.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(windows)]
impl Drop for Attached {
    fn drop(&mut self) {
        // The native handle is owned by exactly one registration. Always
        // release outside the registry lock.
        unsafe { let _ = DwmUnregisterThumbnail(self.thumb); }
    }
}

/// 预览框在目标窗口客户区里的矩形（物理像素）。
// 只在 Windows 上构造（Windows 的 `preview_dwm_sync` 传入）；Linux 的根本地直接返回 Err。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default)]
pub struct DwmRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// 注销缩略图（幂等）。切页、关预览、会话结束都要调，否则缩略图会浮在原位置
/// 挡住界面——DWM 缩略图是直接合成在窗口表面之上的，不跟随 Web 层的显隐。
pub(crate) fn detach(window: &str) {
    #[cfg(windows)]
    {
        let taken = lock_state().take(window);
        drop(taken);
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// 临时隐藏或恢复缩略图（不注销，用于拖动窗口或滚动越界时防飘移）。
#[cfg(target_os = "windows")]
fn set_visible(window: &str, visible: bool) {
    let guard = lock_state();
    let Some(attached) = guard.get(window) else { return };
    unsafe {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE,
            fVisible: visible.into(),
            ..Default::default()
        };
        let _ = DwmUpdateThumbnailProperties(attached.thumb, &props);
    }
}

#[cfg(not(target_os = "windows"))]
fn set_visible(_window: &str, _visible: bool) {}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DwmSyncInfo {
    pub message: String,
    pub source_width: i32,
    pub source_height: i32,
}

#[cfg(target_os = "windows")]
fn source_size(thumb: isize, src: isize) -> Option<(i32, i32)> {
    unsafe {
        let mut c = RECT::default();
        if GetClientRect(HWND(src as _), &mut c).is_ok() {
            let sw = c.right - c.left;
            let sh = c.bottom - c.top;
            if sw > 0 && sh > 0 {
                return Some((sw, sh));
            }
        }
        DwmQueryThumbnailSourceSize(thumb)
            .ok()
            .filter(|s| s.cx > 0 && s.cy > 0)
            .map(|s| (s.cx, s.cy))
    }
}

/// 注册或更新缩略图，返回状态与源客户区尺寸。
///
/// 同一窗口、同一游戏句柄时只更新目标矩形（DwmUpdateThumbnailProperties 很便宜，
/// 每 300ms 调一次没有开销）；窗口句柄变了（游戏重启）或游戏窗口已销毁时重新注册。
#[cfg(target_os = "windows")]
fn sync(window: &str, dest: isize, rect: DwmRect) -> Result<DwmSyncInfo, String> {
    if dest == 0 || rect.w < 8 || rect.h < 8 {
        return Err("预览区域不可见".to_string());
    }

    // 已有注册：目标窗口没换、游戏窗口还活着 → 持锁更新矩形，避免与 detach 并发注销。
    {
        let guard = lock_state();
        if let Some(a) = guard.get(window).filter(|a| a.dest == dest) {
            if unsafe { IsWindow(Some(HWND(a.src as _))) }.as_bool() {
                let (sw, sh) = update(a.thumb, a.src, rect)?;
                return Ok(DwmSyncInfo {
                    message: "DWM 零拷贝缩略图".to_string(),
                    source_width: sw,
                    source_height: sh,
                });
            }
        }
    }

    detach(window);

    let src = crate::tools::find_game_window()
        .ok_or_else(|| "未找到游戏窗口（DWM 缩略图需要游戏在运行）".to_string())?;
    let src_hwnd = src.0 as isize;
    let (sw, sh) = unsafe {
        let thumb = DwmRegisterThumbnail(HWND(dest as _), src)
            .map_err(|e| format!("DwmRegisterThumbnail 失败（{e}）"))?;
        // letterbox：只按源客户区等比缩放并居中（C# 版 UpdatePlacement 同口径）。
        let size = source_size(thumb, src_hwnd);
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY
                | DWM_TNP_OPACITY,
            rcDestination: dest_rect(size, rect),
            opacity: 255,
            fVisible: true.into(),
            // 关键：只取客户区。置 false 时 DWM 会把窗口边框/标题栏和外围阴影一起搬过来，
            // 阴影是半透明的，会透出目标窗口背后的桌面与其它应用——就是“读到外部应用”。
            fSourceClientAreaOnly: true.into(),
            ..Default::default()
        };
        if let Err(e) = DwmUpdateThumbnailProperties(thumb, &props) {
            let _ = DwmUnregisterThumbnail(thumb);
            return Err(format!("DwmUpdateThumbnailProperties 失败（{e}）"));
        }
        let previous = lock_state().replace(window, Attached { dest, src: src_hwnd, thumb });
        drop(previous);
        size.unwrap_or((0, 0))
    };
    Ok(DwmSyncInfo {
        message: "DWM 零拷贝缩略图".to_string(),
        source_width: sw,
        source_height: sh,
    })
}

#[cfg(target_os = "windows")]
fn update(thumb: isize, src: isize, rect: DwmRect) -> Result<(i32, i32), String> {
    let size = source_size(thumb, src);
    unsafe {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: dest_rect(size, rect),
            fVisible: true.into(),
            fSourceClientAreaOnly: true.into(),
            ..Default::default()
        };
        DwmUpdateThumbnailProperties(thumb, &props)
            .map_err(|e| format!("更新缩略图位置失败（{e}）"))?;
    }
    Ok(size.unwrap_or((0, 0)))
}

/// 缩略图的目标矩形（目标窗口客户区物理像素）。
///
/// DWM 自己会把源拉伸**填满**整个目标矩形、不保比例，所以比例得自己算：
/// 取源客户区宽高，按 `min(缩放比)` 等比缩到目标框内并居中（letterbox）。
/// 这样窗口化运行、预览框比画面更扁/更高时，画面不会被压扁或拉宽。
#[cfg(target_os = "windows")]
fn dest_rect(size: Option<(i32, i32)>, rect: DwmRect) -> RECT {
    let mut r = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    if let Some((sw, sh)) = size {
        if sw > 0 && sh > 0 {
            let k = (rect.w as f32 / sw as f32).min(rect.h as f32 / sh as f32);
            let w = ((sw as f32 * k).round() as i32).max(1);
            let h = ((sh as f32 * k).round() as i32).max(1);
            r.left = rect.x + (rect.w - w) / 2;
            r.top = rect.y + (rect.h - h) / 2;
            r.right = r.left + w;
            r.bottom = r.top + h;
        }
    }
    r
}

/// 源窗口是否还有合成表面（`DwmQueryThumbnailSourceSize` 返回 0 表示没有）。
/// 停靠到屏幕外、独占全屏时会为 false，前端据此回退帧流。
#[cfg(target_os = "windows")]
#[must_use]
fn source_healthy(window: &str) -> bool {
    let guard = lock_state();
    let Some(a) = guard.get(window) else {
        return false;
    };
    if !unsafe { IsWindow(Some(HWND(a.src as _))) }.as_bool() {
        return false;
    }
    unsafe {
        DwmQueryThumbnailSourceSize(a.thumb)
            .map(|s| s.cx > 0 && s.cy > 0)
            .unwrap_or(false)
    }
}

#[cfg(not(target_os = "windows"))]
#[must_use]
fn source_healthy(_window: &str) -> bool {
    false
}

// ---------------- 命令 ----------------

/// 注册/更新缩略图。`x/y/w/h` 是预览框在窗口客户区的物理像素矩形。
#[cfg(target_os = "windows")]
#[tauri::command]
pub async fn preview_dwm_sync(
    window: tauri::WebviewWindow,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<DwmSyncInfo, String> {
    let label = window.label().to_owned();
    let dest = window
        .hwnd()
        .map(|h| h.0 as isize)
        .map_err(|e| format!("取窗口句柄失败：{e}"))?;
    tauri::async_runtime::spawn_blocking(move || sync(&label, dest, DwmRect { x, y, w, h }))
        .await
        .map_err(|e| format!("DWM 同步任务失败：{e}"))?
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub async fn preview_dwm_sync(
    window: tauri::WebviewWindow,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<DwmSyncInfo, String> {
    let _ = (window, x, y, w, h);
    Err("DWM 预览仅支持 Windows".to_string())
}

/// 注销缩略图（关预览 / 切页 / 退出时调用）。
#[tauri::command]
pub async fn preview_dwm_detach(window: tauri::WebviewWindow) -> Result<(), String> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || detach(&label))
        .await
        .map_err(|e| format!("DWM 注销任务失败：{e}"))
}

/// 当前 DWM 那一路是否还健康（前端每秒问一次，不健康就回退帧流）。
#[tauri::command]
pub async fn preview_dwm_status(window: tauri::WebviewWindow) -> Result<bool, String> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || source_healthy(&label))
        .await
        .map_err(|e| format!("DWM 状态查询失败：{e}"))
}

/// 临时隐藏/恢复 DWM 缩略图（拖动窗口或预览框滚出可视区时防飘移）。
#[tauri::command]
pub async fn preview_dwm_set_visible(window: tauri::WebviewWindow, visible: bool) -> Result<(), String> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || set_visible(&label, visible))
        .await
        .map_err(|e| format!("DWM 显隐更新失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_or_closing_a_window_leaves_other_previews_alone() {
        let mut previews = PreviewSlots::new();
        assert_eq!(previews.replace("main", 1), None);
        assert_eq!(previews.replace("preview-window", 2), None);
        assert_eq!(previews.replace("preview-window", 3), Some(2));
        assert_eq!(previews.get("main"), Some(&1));
        assert_eq!(previews.take("preview-window"), Some(3));
        assert_eq!(previews.take("preview-window"), None);
        assert_eq!(previews.get("main"), Some(&1));
    }
}
