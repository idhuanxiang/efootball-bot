//! Windows-only 捕获后端：把 vision-svc 的 `DxgiCapturer` / `WgcCapturer`
//! 包成统一的 [`crate::Capturer`] trait。本文件只在 Windows 上编译
//!（`#[cfg(windows)] mod capture`），Linux 上不存在。

use std::io;

use vision_svc::capture::{Capturer as SvcCapturer, GrabResult};
use vision_svc::capture_wgc::WgcCapturer as SvcWgc;

use crate::{Capturer, Frame};

fn to_frame(f: GrabResult) -> Frame {
    Frame {
        w: f.w,
        h: f.h,
        stride: f.stride,
        bgra: f.bgra,
        dbg: f.dbg,
    }
}

/// DXGI Desktop Duplication 捕获（整屏或窗口客户区裁剪）。
pub struct DxgiCapturer {
    inner: vision_svc::capture::DxgiCapturer,
}

impl DxgiCapturer {
    /// `hwnd = 0` 表示整块主屏，否则抓该窗口的客户区。
    pub fn new(hwnd: isize) -> io::Result<Self> {
        Ok(Self {
            inner: vision_svc::capture::DxgiCapturer::new(hwnd)?,
        })
    }
}

impl Capturer for DxgiCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        Ok(self.inner.next_frame(timeout_ms)?.map(to_frame))
    }

    fn backend_name(&self) -> &'static str {
        "dxgi"
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.inner.recycle(buf);
    }
}

/// Windows Graphics Capture（窗口级，被遮挡/后台也能出图）。
pub struct WgcCapturer {
    inner: SvcWgc,
}

impl WgcCapturer {
    /// 必须给窗口句柄（`hwnd = 0` 会报错，整屏请用 DXGI）。
    pub fn new(hwnd: isize) -> io::Result<Self> {
        Ok(Self {
            inner: SvcWgc::new(hwnd)?,
        })
    }
}

impl Capturer for WgcCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        Ok(self.inner.next_frame(timeout_ms)?.map(to_frame))
    }

    fn backend_name(&self) -> &'static str {
        "wgc"
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.inner.recycle(buf);
    }
}

/// 打开捕获器（vision-svc `Capturer::new` 的同语义薄封装）：
/// `"wgc"` / `"dxgi"` 走指定后端；其它（= auto）有窗口时优先 WGC，
/// 失败回退 DXGI，整屏走 DXGI。
pub fn create_capturer(backend: &str, hwnd: isize) -> io::Result<Box<dyn Capturer>> {
    Ok(Box::new(NativeCapturer {
        inner: SvcCapturer::new(backend, hwnd)?,
    }))
}

struct NativeCapturer {
    inner: SvcCapturer,
}

impl Capturer for NativeCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        Ok(self.inner.next_frame(timeout_ms)?.map(to_frame))
    }

    fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.inner.recycle(buf);
    }
}

/// 桌面所有输出里最大的那个尺寸（与 vision-svc 同口径，供帧环开槽）。
#[must_use]
pub fn desktop_size() -> Option<(u32, u32)> {
    vision_svc::capture::desktop_size()
}

/// 列出所有适配器/输出（诊断用）。
pub fn list_outputs() -> io::Result<Vec<String>> {
    vision_svc::capture::list_outputs()
}
