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
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

/// 已注册的缩略图。`dest` 是我们自己的窗口，`src` 是游戏窗口。
struct Attached {
    dest: isize,
    src: isize,
    #[cfg(target_os = "windows")]
    thumb: isize,
}

static STATE: Mutex<Option<Attached>> = Mutex::new(None);

/// 预览框在目标窗口客户区里的矩形（物理像素）。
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
pub fn sync(_dest: isize, _rect: DwmRect) -> Result<String, String> {
    Err("实时画面（DWM 缩略图）仅支持 Windows".to_string())
}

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
                    Some(a.thumb)
                } else {
                    None
                }
            }
            _ => None,
        }
    };
    if let Some(thumb) = reuse {
        update(thumb, rect)?;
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
        props.rcDestination = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.w,
            bottom: rect.y + rect.h,
        };
        props.opacity = 255;
        props.fVisible = true.into();
        props.fSourceClientAreaOnly = false.into();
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
fn update(thumb: isize, rect: DwmRect) -> Result<(), String> {
    unsafe {
        let mut props = DWM_THUMBNAIL_PROPERTIES::default();
        props.dwFlags = DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY;
        props.rcDestination = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.w,
            bottom: rect.y + rect.h,
        };
        props.fVisible = true.into();
        props.fSourceClientAreaOnly = false.into();
        DwmUpdateThumbnailProperties(thumb, &props)
            .map_err(|e| format!("更新缩略图位置失败（{e}）"))
    }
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
