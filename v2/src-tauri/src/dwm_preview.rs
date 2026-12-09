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

use std::sync::Mutex;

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
struct Attached {
    dest: isize,
    src: isize,
    #[cfg(target_os = "windows")]
    thumb: isize,
}

static STATE: Mutex<Option<Attached>> = Mutex::new(None);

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
pub fn detach() {
    let taken = {
        let mut guard = match STATE.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.take()
    };
    #[cfg(target_os = "windows")]
    if let Some(a) = taken {
        unsafe {
            let _ = DwmUnregisterThumbnail(a.thumb);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = taken;
}

/// 当前是否已经注册了缩略图（前端据此判断要不要走帧流）。
#[must_use]
pub fn attached() -> bool {
    match STATE.lock() {
        Ok(g) => g.is_some(),
        Err(p) => p.into_inner().is_some(),
    }
}

#[cfg(not(target_os = "windows"))]
// 与 Windows 实现对称的根本地；Linux 的 `preview_dwm_sync` 直接返回 Err，不走这里。
#[allow(dead_code)]
pub fn sync(_dest: isize, _rect: DwmRect) -> Result<String, String> {
    Err("实时画面（DWM 缩略图）仅支持 Windows".to_string())
}

/// 临时隐藏或恢复缩略图（不注销，用于拖动窗口或滚动越界时防飘移）。
#[cfg(target_os = "windows")]
pub fn set_visible(visible: bool) {
    let thumb = {
        let guard = match STATE.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.as_ref().map(|a| a.thumb)
    };
    let Some(thumb) = thumb else { return };
    unsafe {
        let mut props = DWM_THUMBNAIL_PROPERTIES::default();
        props.dwFlags = DWM_TNP_VISIBLE;
        props.fVisible = visible.into();
        let _ = DwmUpdateThumbnailProperties(thumb, &props);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_visible(_visible: bool) {}

/// 注册或更新缩略图，返回一句给前端显示的状态。
///
/// 同一窗口、同一游戏句柄时只更新目标矩形（DwmUpdateThumbnailProperties 很便宜，
/// 每 300ms 调一次没有开销）；窗口句柄变了（游戏重启）或游戏窗口已销毁时重新注册。
#[cfg(target_os = "windows")]
pub fn sync(dest: isize, rect: DwmRect) -> Result<String, String> {
    if dest == 0 || rect.w < 8 || rect.h < 8 {
        return Err("预览区域不可见".to_string());
    }

    // 已有注册：目标窗口没换、游戏窗口还活着 → 只更新矩形。
    let reuse = {
        let guard = match STATE.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        match guard.as_ref() {
            Some(a) if a.dest == dest => {
                let alive = unsafe { IsWindow(Some(HWND(a.src as _))) }.as_bool();
                if alive {
                    Some((a.thumb, a.src))
                } else {
                    None
                }
            }
            _ => None,
        }
    };
    if let Some((thumb, src)) = reuse {
        update(thumb, src, rect)?;
        return Ok("DWM 零拷贝缩略图".to_string());
    }

    detach();

    let src = crate::tools::find_game_window()
        .ok_or_else(|| "未找到游戏窗口（DWM 缩略图需要游戏在运行）".to_string())?;
    let src_hwnd = src.0 as isize;
    unsafe {
        let thumb = DwmRegisterThumbnail(HWND(dest as _), src)
            .map_err(|e| format!("DwmRegisterThumbnail 失败（{e}）"))?;
        let mut props = DWM_THUMBNAIL_PROPERTIES::default();
        props.dwFlags =
            DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY | DWM_TNP_OPACITY;
        // letterbox：只按源客户区等比缩放并居中（C# 版 UpdatePlacement 同口径）。
        props.rcDestination = dest_rect(thumb, src_hwnd, rect);
        props.opacity = 255;
        props.fVisible = true.into();
        // 关键：只取客户区。置 false 时 DWM 会把窗口边框/标题栏和外围阴影一起搬过来，
        // 阴影是半透明的，会透出目标窗口背后的桌面与其它应用——就是“读到外部应用”。
        props.fSourceClientAreaOnly = true.into();
        if let Err(e) = DwmUpdateThumbnailProperties(thumb, &props) {
            let _ = DwmUnregisterThumbnail(thumb);
            return Err(format!("DwmUpdateThumbnailProperties 失败（{e}）"));
        }
        let mut guard = match STATE.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        *guard = Some(Attached {
            dest,
            src: src_hwnd,
            thumb,
        });
    }
    Ok("DWM 零拷贝缩略图".to_string())
}

#[cfg(target_os = "windows")]
fn update(thumb: isize, src: isize, rect: DwmRect) -> Result<(), String> {
    unsafe {
        let mut props = DWM_THUMBNAIL_PROPERTIES::default();
        props.dwFlags = DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY;
        props.rcDestination = dest_rect(thumb, src, rect);
        props.fVisible = true.into();
        props.fSourceClientAreaOnly = true.into();
        DwmUpdateThumbnailProperties(thumb, &props)
            .map_err(|e| format!("更新缩略图位置失败（{e}）"))
    }
}

/// 缩略图的目标矩形（目标窗口客户区物理像素）。
///
/// DWM 自己会把源拉伸**填满**整个目标矩形、不保比例，所以比例得自己算：
/// 取源客户区宽高，按 `min(缩放比)` 等比缩到目标框内并居中（letterbox）。
/// 这样窗口化运行、预览框比画面更扁/更高时，画面不会被压扁或拉宽。
#[cfg(target_os = "windows")]
fn dest_rect(thumb: isize, src: isize, rect: DwmRect) -> RECT {
    let mut r = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    };
    let size = unsafe {
        let mut c = RECT::default();
        if GetClientRect(HWND(src as _), &mut c).is_ok() {
            Some((c.right - c.left, c.bottom - c.top))
        } else {
            DwmQueryThumbnailSourceSize(thumb)
                .ok()
                .map(|s| (s.cx, s.cy))
        }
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
pub fn source_healthy() -> bool {
    let guard = match STATE.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let Some(a) = guard.as_ref() else {
        return false;
    };
    unsafe {
        DwmQueryThumbnailSourceSize(a.thumb)
            .map(|s| s.cx > 0 && s.cy > 0)
            .unwrap_or(false)
    }
}

#[cfg(not(target_os = "windows"))]
#[must_use]
pub fn source_healthy() -> bool {
    false
}

// ---------------- 命令 ----------------

/// 注册/更新缩略图。`x/y/w/h` 是预览框在窗口客户区的物理像素矩形。
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn preview_dwm_sync(
    window: tauri::WebviewWindow,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<String, String> {
    let dest = window
        .hwnd()
        .map(|h| h.0 as isize)
        .map_err(|e| format!("取窗口句柄失败：{e}"))?;
    sync(dest, DwmRect { x, y, w, h })
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn preview_dwm_sync(
    window: tauri::WebviewWindow,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<String, String> {
    let _ = (window, x, y, w, h);
    Err("DWM 预览仅支持 Windows".to_string())
}

/// 注销缩略图（关预览 / 切页 / 退出时调用）。
#[tauri::command]
pub fn preview_dwm_detach() {
    detach();
}

/// 当前 DWM 那一路是否还健康（前端每秒问一次，不健康就回退帧流）。
#[tauri::command]
#[must_use]
pub fn preview_dwm_status() -> bool {
    attached() && source_healthy()
}

/// 临时隐藏/恢复 DWM 缩略图（拖动窗口或预览框滚出可视区时防飘移）。
#[tauri::command]
pub fn preview_dwm_set_visible(visible: bool) {
    set_visible(visible);
}
