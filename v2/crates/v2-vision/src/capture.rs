//! Windows-only 捕获后端：把 vision-svc 的 `DxgiCapturer` / `WgcCapturer`
//! 包成统一的 [`crate::Capturer`] trait，另加 GDI PrintWindow 兜底后端
//!（[`GdiCapturer`]，C# `GdiWindowCapture` 的移植）。
//! 本文件只在 Windows 上编译（`#[cfg(windows)] mod capture`），Linux 上不存在。
//!
//! 后端选择（[`create_capturer`]）：
//! - `"wgc"` / `"dxgi"` / `"gdi"` 走指定后端；
//! - 其它（= auto）先读偏好文件（见 [`crate::backend_memory`]）：
//!   未过期的 GDI 判定直连 GDI，否则 WGC → DXGI → GDI 依次尝试；
//! - GDI 首次出帧正常时把偏好落盘（[`crate::backend_memory::save`]），
//!   下次启动直连 GDI；偏好文件损坏即忽略，走完整探测链。

use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vision_svc::capture::GrabResult;
use vision_svc::capture_wgc::WgcCapturer as SvcWgc;

use crate::backend_memory::{self, CaptureBackendKind};
use crate::capture_worker::CaptureWorker;
use crate::latest_capture::LatestCapture;
use crate::{Capturer, Frame, FrameCaptureSource, FrameCaptureStamp};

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
    inner: LatestCapture,
    last_capture_stamp: Option<FrameCaptureStamp>,
}

impl DxgiCapturer {
    /// `hwnd = 0` 表示整块主屏，否则抓该窗口的客户区。
    pub fn new(hwnd: isize) -> io::Result<Self> {
        Ok(Self {
            last_capture_stamp: None,
            inner: LatestCapture::open("dxgi", move || {
                let mut capture = vision_svc::capture::DxgiCapturer::new(hwnd)?;
                Ok(move |timeout, buffer| {
                    capture.recycle(buffer);
                    capture.next_frame(timeout)
                })
            })?,
        })
    }
}

impl Capturer for DxgiCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        self.last_capture_stamp = None;
        Ok(self.inner.next_frame(timeout_ms)?.map(|frame| {
            self.last_capture_stamp = frame.captured_at.map(|at| FrameCaptureStamp {
                at,
                source: FrameCaptureSource::Native,
            });
            to_frame(frame)
        }))
    }

    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.last_capture_stamp
    }

    fn discard_frames_before(&mut self, cutoff: Instant) {
        self.inner.discard_frames_before(cutoff);
    }

    fn set_min_frame_interval(&mut self, interval: Duration) {
        self.inner.set_min_frame_interval(interval);
    }

    fn set_readback_counter(&mut self, counter: std::sync::Arc<std::sync::atomic::AtomicU64>) -> bool {
        self.inner.set_readback_counter(counter);
        true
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
    inner: LatestCapture,
    last_capture_stamp: Option<FrameCaptureStamp>,
}

impl WgcCapturer {
    /// 必须给窗口句柄（`hwnd = 0` 会报错，整屏请用 DXGI）。
    pub fn new(hwnd: isize) -> io::Result<Self> {
        Ok(Self {
            last_capture_stamp: None,
            inner: LatestCapture::open_on_demand("wgc", move || {
                let mut capture = SvcWgc::new(hwnd)?;
                Ok(move |timeout, buffer, cutoff| {
                    capture.recycle(buffer);
                    capture.next_frame_after(timeout, cutoff)
                })
            })?,
        })
    }
}

impl Capturer for WgcCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        self.last_capture_stamp = None;
        Ok(self.inner.next_frame(timeout_ms)?.map(|frame| {
            self.last_capture_stamp = frame.captured_at.map(|at| FrameCaptureStamp {
                at,
                source: FrameCaptureSource::Native,
            });
            to_frame(frame)
        }))
    }

    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.last_capture_stamp
    }

    fn discard_frames_before(&mut self, cutoff: Instant) {
        self.inner.discard_frames_before(cutoff);
    }

    fn set_min_frame_interval(&mut self, interval: Duration) {
        self.inner.set_min_frame_interval(interval);
    }

    fn set_readback_counter(&mut self, counter: std::sync::Arc<std::sync::atomic::AtomicU64>) -> bool {
        self.inner.set_readback_counter(counter);
        true
    }

    fn backend_name(&self) -> &'static str {
        "wgc"
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.inner.recycle(buf);
    }
}

// ---------------- GDI PrintWindow 兜底后端 ----------------

const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
const SRCCOPY: u32 = 0x00CC_0020;
const DIB_RGB_COLORS: u32 = 0;
const BI_RGB: u32 = 0;
/// 抓帧最小间隔（与 C# `GdiWindowCapture` 的 33ms 一致）。
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// 高超过此值时等比降采样（与 C# `WindowCapture.MaxUnscaledHeight` 的 780 一致，保留 1282×759 窗口帧不缩放）。
const MAX_UNSCALED_HEIGHT: i32 = 780;

type Hwnd = isize;
type Hdc = isize;
type Hbitmap = isize;
type Hgdiobj = isize;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    bmi_header: BitmapInfoHeader,
    bmi_colors: [u32; 1],
}

#[link(name = "user32")]
extern "system" {
    fn IsWindow(hwnd: Hwnd) -> i32;
    fn IsHungAppWindow(hwnd: Hwnd) -> i32;
    fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn PrintWindow(hwnd: Hwnd, hdc_blt: Hdc, flags: u32) -> i32;
    fn GetDC(hwnd: Hwnd) -> Hdc;
    fn GetWindowDC(hwnd: Hwnd) -> Hdc;
    fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    fn CreateDIBSection(
        hdc: Hdc,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        hsection: isize,
        offset: u32,
    ) -> Hbitmap;
    fn SelectObject(hdc: Hdc, obj: Hgdiobj) -> Hgdiobj;
    fn DeleteObject(obj: Hgdiobj) -> i32;
    fn DeleteDC(hdc: Hdc) -> i32;
    fn BitBlt(
        hdc_dest: Hdc,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        hdc_src: Hdc,
        x1: i32,
        y1: i32,
        rop: u32,
    ) -> i32;
}

/// GDI 兜底捕获器（C# `GdiWindowCapture` 的移植）：
/// `PrintWindow(PW_RENDERFULLCONTENT)` 让目标窗口自行把内容渲染进内存 DIB，
/// 不建 D3D 设备/捕获会话，硬件 GPU 不可用（驱动挂起、虚拟显示、远程会话）
/// 时仍能拿到画面；窗口被遮挡/在后台同样可捕获。
/// 代价是整窗 CPU 拷贝、帧率低；挂机感知只需 ≤300ms 粒度，足够。
///
/// 与 C# 的差异：C# 用后台线程 + 最新帧缓存，本实现是同步抓帧
///（每次 `next_frame` 做一次 `PrintWindow`），调用方按 200ms 节拍取帧即可；
/// 黑帧兜底（屏幕区域 BitBlt）、陈旧帧指纹（FNV-1a）、≤720 降采样均与 C# 同口径。
pub struct GdiCapturer {
    hwnd: Hwnd,
    hdc_mem: Hdc,
    hbitmap: Hbitmap,
    hbitmap_old: Hgdiobj,
    bits: *mut c_void,
    bmp_w: i32,
    bmp_h: i32,
    last_produce: Option<Instant>,
    last_capture_stamp: Option<FrameCaptureStamp>,
    frame_count: u64,
    last_error: Option<String>,
    frame_sig: i64,
    same_sig_streak: u32,
    data_dir: Option<PathBuf>,
    pref_saved: bool,
    recycle_buf: Vec<u8>,
}

// GDI 句柄只在拥有它的线程上使用（`Capturer` 不是 `Send` 的既有约定外之物；
// 引擎的捕获器本就由工作线程独占）。显式声明 Send 以便宿主线程持有它，
// 实际跨线程使用由调用方保证一次只有一个线程在调 `next_frame`。
unsafe impl Send for GdiCapturer {}

impl GdiCapturer {
    /// 必须给窗口句柄（`hwnd = 0` 会报错；GDI 没有“整屏”模式）。
    /// 创建时做一次试抓：首帧失败即返回 `Err`（与 C# `StartAndWaitFirstFrame`
    /// 同语义——“报就绪但从未出帧”时调用方应走下一个后端，而不是静默空转）。
    pub fn new(hwnd: isize) -> io::Result<Self> {
        Self::with_data_dir(hwnd, None)
    }

    /// 同 [`GdiCapturer::new`]，另记 `data_dir`：首次出帧正常时把 GDI 偏好落盘。
    pub fn with_data_dir(hwnd: isize, data_dir: Option<PathBuf>) -> io::Result<Self> {
        if hwnd == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "GDI 捕获需要窗口句柄（hwnd=0 无窗口可抓）",
            ));
        }
        if let Some(err) = game_window_error(hwnd) {
            return Err(err);
        }
        let hdc_mem = unsafe {
            let screen = GetDC(0);
            let mem = if screen != 0 {
                CreateCompatibleDC(screen)
            } else {
                0
            };
            if screen != 0 {
                ReleaseDC(0, screen);
            }
            mem
        };
        if hdc_mem == 0 {
            return Err(io::Error::other(
                "CreateCompatibleDC 失败（GDI 内存 DC 建不出）",
            ));
        }
        let mut cap = Self {
            hwnd,
            hdc_mem,
            hbitmap: 0,
            hbitmap_old: 0,
            bits: std::ptr::null_mut(),
            bmp_w: 0,
            bmp_h: 0,
            last_produce: None,
            last_capture_stamp: None,
            frame_count: 0,
            last_error: None,
            frame_sig: 0,
            same_sig_streak: 0,
            data_dir,
            pref_saved: false,
            recycle_buf: Vec::new(),
        };
        // 首帧试抓：失败即建不出（调用方走下一个后端）。
        cap.capture_once()
            .map_err(|e| io::Error::other(format!("GDI 首帧抓取失败：{e}")))?;
        Ok(cap)
    }

    /// 累计成功帧数（首帧验证与“报就绪但从未出帧”的诊断用，与 C# 同名）。
    #[must_use]
    pub const fn frame_count(&self) -> u64 {
        self.frame_count
    }

/// 连续多少帧与上一帧像素完全一致（与 C# `StaleFrameStreak` 同名；
    /// PrintWindow 在部分全屏 D3D 场景会反复返回同一张旧画面）。
    #[must_use]
    pub const fn stale_streak(&self) -> u32 {
        self.same_sig_streak
    }

fn capture_once(&mut self) -> Result<Frame, String> {
        self.last_capture_stamp = None;
        // 节流：按最小帧间隔产出（与 C# 循环里的节流一致）。
        if let Some(last) = self.last_produce {
            let elapsed = last.elapsed();
            if elapsed < MIN_FRAME_INTERVAL {
                std::thread::sleep(MIN_FRAME_INTERVAL - elapsed);
            }
        }
        let mut rc = Rect::default();
        let ok = unsafe { GetWindowRect(self.hwnd, &mut rc) };
        if ok == 0 {
            return Err("GetWindowRect 失败（窗口句柄可能已失效）".to_string());
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
            return Err(format!("窗口尺寸异常 {w}×{h}"));
        }
        self.ensure_dib(w, h)?;
        let printed = unsafe { PrintWindow(self.hwnd, self.hdc_mem, PW_RENDERFULLCONTENT) };
        if printed == 0 {
            // 个别老窗口不支持 PrintWindow：仅前台可见时 BitBlt 兜底。
            let wdc = unsafe { GetWindowDC(self.hwnd) };
            let blitted = if wdc != 0 {
                let r = unsafe { BitBlt(self.hdc_mem, 0, 0, w, h, wdc, 0, 0, SRCCOPY) };
                unsafe { ReleaseDC(self.hwnd, wdc) };
                r
            } else {
                0
            };
            if blitted == 0 {
                return Err("PrintWindow 与 BitBlt 均失败".to_string());
            }
        }
        let mut full = self.take_buf((w as usize) * (h as usize) * 4);
        unsafe {
            std::ptr::copy_nonoverlapping(self.bits as *const u8, full.as_mut_ptr(), full.len());
        }
        let mut copied_at = Instant::now();
        // PrintWindow 黑帧（全屏 D3D 交换链下客户区全黑、仅标题栏可见）→
        // 退化为屏幕区域 BitBlt：窗口矩形所对的屏幕内容（全屏游戏即游戏画面）。
        if is_mostly_black(&full, w, h) {
            let sdc = unsafe { GetDC(0) };
            if sdc != 0 {
                let r = unsafe { BitBlt(self.hdc_mem, 0, 0, w, h, sdc, rc.left, rc.top, SRCCOPY) };
                unsafe { ReleaseDC(0, sdc) };
                if r != 0 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            self.bits as *const u8,
                            full.as_mut_ptr(),
                            full.len(),
                        );
                    }
                    copied_at = Instant::now();
                }
            }
        }
        self.update_frame_signature(&full);
        let (data, ow, oh) = downscale_if_needed(full, w, h);
        self.last_capture_stamp = Some(FrameCaptureStamp {
            at: copied_at,
            source: FrameCaptureSource::GdiCopyComplete,
        });
        self.last_produce = Some(Instant::now());
        self.last_error = None;
        self.frame_count += 1;
        if !self.pref_saved {
            self.pref_saved = true;
            if let Some(dir) = self.data_dir.clone() {
                backend_memory::save(
                    &dir,
                    CaptureBackendKind::Gdi,
                    "GDI 出帧正常（WGC/DXGI 链路走不通时的兜底）",
                );
            }
        }
        Ok(Frame {
            w: ow as u32,
            h: oh as u32,
            stride: (ow * 4) as u32,
            bgra: data,
            dbg: String::new(),
        })
    }

    fn ensure_dib(&mut self, w: i32, h: i32) -> Result<(), String> {
        if w == self.bmp_w && h == self.bmp_h && self.hbitmap != 0 {
            return Ok(());
        }
        if self.hbitmap_old != 0 {
            unsafe { SelectObject(self.hdc_mem, self.hbitmap_old) };
            self.hbitmap_old = 0;
        }
        if self.hbitmap != 0 {
            unsafe { DeleteObject(self.hbitmap) };
            self.hbitmap = 0;
        }
        self.bmp_w = 0;
        self.bmp_h = 0;
        self.bits = std::ptr::null_mut();
        // biHeight 取负 = top-down，与 WGC 输出行序一致。
        let bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: w,
                bi_height: -h,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = unsafe { CreateDIBSection(self.hdc_mem, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0) };
        if bmp == 0 || bits.is_null() {
            return Err(format!("CreateDIBSection 失败（{w}×{h}）"));
        }
        self.hbitmap_old = unsafe { SelectObject(self.hdc_mem, bmp) };
        self.hbitmap = bmp;
        self.bits = bits;
        self.bmp_w = w;
        self.bmp_h = h;
        Ok(())
    }

    /// 像素指纹（FNV-1a，质数步长采样，与 C# `UpdateFrameSignature` 同口径）。
    fn update_frame_signature(&mut self, bgra: &[u8]) {
        const STEP: usize = 4099;
        let mut sig: i64 = 1_469_598_103_934_665_603;
        let mut i = 0;
        while i < bgra.len() {
            sig ^= bgra[i] as i64;
            sig = sig.wrapping_mul(1_099_511_628_211);
            i += STEP;
        }
        if sig == self.frame_sig {
            self.same_sig_streak += 1;
        } else {
            self.frame_sig = sig;
            self.same_sig_streak = 0;
        }
    }

    fn take_buf(&mut self, len: usize) -> Vec<u8> {
        if self.recycle_buf.len() == len {
            std::mem::take(&mut self.recycle_buf)
        } else {
            vec![0u8; len]
        }
    }
}

impl Drop for GdiCapturer {
    fn drop(&mut self) {
        unsafe {
            if self.hbitmap_old != 0 {
                SelectObject(self.hdc_mem, self.hbitmap_old);
            }
            if self.hbitmap != 0 {
                DeleteObject(self.hbitmap);
            }
            if self.hdc_mem != 0 {
                DeleteDC(self.hdc_mem);
            }
        }
    }
}

impl Capturer for GdiCapturer {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        match self.capture_once() {
            Ok(f) => Ok(Some(f)),
            Err(e) => {
                // 单次失败先按 C# 的做法稍后重试一次（窗口最小化/渲染抖动），
                // 仍失败才把原因交给调用方（由引擎走重建/降级链路）。
                self.last_error = Some(e);
                let wait = (timeout_ms.min(100)) as u64;
                if wait > 0 {
                    std::thread::sleep(Duration::from_millis(wait));
                }
                match self.capture_once() {
                    Ok(f) => Ok(Some(f)),
                    Err(e2) => {
                        self.last_error = Some(e2.clone());
                        Err(io::Error::other(format!("GDI 抓帧失败：{e2}")))
                    }
                }
            }
        }
    }

    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.last_capture_stamp
    }

    fn backend_name(&self) -> &'static str {
        "gdi"
    }

    fn recycle(&mut self, buf: Vec<u8>) {
        self.recycle_buf = buf;
    }
}

// IsHungAppWindow is a non-blocking Windows heuristic. Test whether the
// handle still names a window first; a missing window is not a GPU failure.
fn game_window_error(hwnd: isize) -> Option<io::Error> {
    if hwnd == 0 {
        return None; // DXGI explicitly supports full desktop capture.
    }
    window_status_error(
        unsafe { IsWindow(hwnd) } != 0,
        || unsafe { IsHungAppWindow(hwnd) } != 0,
    )
}

fn window_status_error(is_window: bool, is_hung: impl FnOnce() -> bool) -> Option<io::Error> {
    if !is_window {
        Some(io::Error::new(io::ErrorKind::NotFound, "游戏窗口未绑定或句柄已失效"))
    } else if is_hung() {
        Some(io::Error::new(io::ErrorKind::TimedOut, "Windows 检测到游戏窗口无响应"))
    } else {
        None
    }
}

/// PrintWindow is synchronous. Keep its DC and native calls on one capture
/// thread so a blocked game window cannot also block the decision loop.
struct GdiWorker {
    hwnd: isize,
    inner: CaptureWorker,
}

const GDI_STARTUP_TIMEOUT: Duration = Duration::from_millis(1500);

impl GdiWorker {
    fn open(hwnd: isize, data_dir: PathBuf) -> io::Result<Self> {
        let inner = CaptureWorker::open(GDI_STARTUP_TIMEOUT, move || {
            let capturer = GdiCapturer::with_data_dir(hwnd, Some(data_dir))?;
            Ok(Box::new(capturer))
        })
        .map_err(|capture_error| game_window_error(hwnd).unwrap_or(capture_error))?;
        Ok(Self { hwnd, inner })
    }
}

impl Capturer for GdiWorker {
    fn next_frame(&mut self, timeout_ms: u32) -> io::Result<Option<Frame>> {
        match self.inner.next_frame(timeout_ms) {
            Ok(None) if self.inner.pending_for(GDI_STARTUP_TIMEOUT) => {
                // Ordinary short timeouts are still idle frames. Only escalate
                // a confirmed invalid / unresponsive window, not a slow GPU.
                game_window_error(self.hwnd).map_or(Ok(None), Err)
            }
            Err(err) => Err(game_window_error(self.hwnd).unwrap_or(err)),
            result => result,
        }
    }

    fn last_capture_stamp(&self) -> Option<FrameCaptureStamp> {
        self.inner.last_capture_stamp()
    }

    fn discard_frames_before(&mut self, cutoff: Instant) {
        self.inner.discard_frames_before(cutoff);
    }

    fn backend_name(&self) -> &'static str {
        "gdi"
    }

    fn recycle(&mut self, buffer: Vec<u8>) {
        self.inner.recycle(buffer);
    }
}

/// 粗黑帧判定（与 C# `IsMostlyBlackLocal` 同口径）：跳过标题栏，
/// 从 1/4 高度起隔行采样，全部 RGB 和 < 24 即黑。
fn is_mostly_black(bgra: &[u8], w: i32, h: i32) -> bool {
    let mut y = (4).max(h / 4);
    while y < h - 4 {
        let mut x = 4;
        while x < w - 4 {
            let i = ((y * w + x) * 4) as usize;
            if i + 2 < bgra.len()
                && (bgra[i] as u32 + bgra[i + 1] as u32 + bgra[i + 2] as u32) >= 24
            {
                return false;
            }
            x += 8;
        }
        y += 8;
    }
    true
}

/// CPU 侧最近邻等比降采样到高 ≤720；未超上限时原样返回（与 C# 同口径）。
/// 纯函数，可在 Linux 上单测（`#[cfg(test)]` 里有覆盖）。
fn downscale_if_needed(src: Vec<u8>, sw: i32, sh: i32) -> (Vec<u8>, i32, i32) {
    let (dw, dh) = cap_size(sw, sh);
    if dw == sw && dh == sh {
        return (src, dw, dh);
    }
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for y in 0..dh {
        let srow = ((y * sh / dh) * sw * 4) as usize;
        let drow = (y * dw * 4) as usize;
        for x in 0..dw {
            let si = srow + ((x * sw / dw) * 4) as usize;
            let di = drow + (x * 4) as usize;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    (dst, dw, dh)
}

fn cap_size(width: i32, height: i32) -> (i32, i32) {
    let width = width.max(2);
    let height = height.max(2);
    if height <= MAX_UNSCALED_HEIGHT {
        return (width, height);
    }
    let scale = 720.0 / height as f64;
    let w = ((width as f64 * scale).round() as i32).max(2);
    (w, 720)
}

/// 默认数据目录：exe 旁 `data\`（与 v2-core `data_dir(exe_dir, "")` 同口径）；
/// `EFOOTBALL_BOT_DATA_DIR` 环境变量可覆盖（测试/宿主注入用）。
fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("EFOOTBALL_BOT_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.join("data")))
        .unwrap_or_else(|| PathBuf::from("data"))
}

/// 打开捕获器（vision-svc `Capturer::new` 的同语义薄封装 + GDI 链路）：
/// `"wgc"` / `"dxgi"` / `"gdi"` 走指定后端；其它（= auto）先读偏好文件，
/// 未过期的 GDI 判定直连 GDI，否则 WGC → DXGI → GDI 依次尝试。
pub fn create_capturer(backend: &str, hwnd: isize) -> io::Result<Box<dyn Capturer>> {
    create_capturer_with_data_dir(backend, hwnd, default_data_dir())
}

/// 同 [`create_capturer`]，数据目录由调用方显式给（宿主侧用
/// `BotHost::data_dir()`；偏好文件的读写都落在这个目录下）。
pub fn create_capturer_with_data_dir(
    backend: &str,
    hwnd: isize,
    data_dir: PathBuf,
) -> io::Result<Box<dyn Capturer>> {
    if let Some(err) = game_window_error(hwnd) {
        return Err(err);
    }
    match backend {
        "wgc" => Ok(Box::new(WgcCapturer::new(hwnd)?)),
        "dxgi" => Ok(Box::new(DxgiCapturer::new(hwnd)?)),
        "gdi" => Ok(Box::new(GdiWorker::open(hwnd, data_dir)?)),
        _ => create_auto(hwnd, data_dir),
    }
}

fn create_auto(hwnd: isize, data_dir: PathBuf) -> io::Result<Box<dyn Capturer>> {
    // 偏好直连：未过期的 GDI 判定跳过 WGC/DXGI 探测（C# `CaptureBackendMemory` 同款）。
    if let Some(entry) = backend_memory::load(&data_dir) {
        if entry.kind == CaptureBackendKind::Gdi
            && !entry.should_reprobe(std::time::SystemTime::now())
            && hwnd != 0
        {
            match GdiWorker::open(hwnd, data_dir.clone()) {
                Ok(cap) => {
                    backend_memory::note_hit(&data_dir);
                    return Ok(Box::new(cap));
                }
                Err(e) => {
                    eprintln!("[v2-vision] 偏好后端 GDI 打不开（{e}），走完整探测链");
                }
            }
        }
    }
    // 完整探测链：WGC → DXGI → GDI（与 C# 熔断降级链同顺序）。
    if hwnd != 0 {
        match WgcCapturer::new(hwnd) {
            Ok(c) => return Ok(Box::new(c)),
            Err(e) => eprintln!("[v2-vision] WGC 不可用（{e}），回退 DXGI"),
        }
    }
    match DxgiCapturer::new(hwnd) {
        Ok(c) => Ok(Box::new(c)),
        Err(e) => {
            eprintln!("[v2-vision] DXGI 不可用（{e}），回退 GDI");
            if hwnd == 0 {
                return Err(io::Error::other(format!(
                    "DXGI 不可用（{e}）；GDI 需要窗口句柄，整屏无兜底后端"
                )));
            }
            Ok(Box::new(GdiWorker::open(hwnd, data_dir)?))
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_errors_distinguish_missing_hung_and_capture_failure() {
        let missing = window_status_error(false, || panic!("invalid handle cannot be hung")).unwrap();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().contains("游戏窗口"));
        let hung = window_status_error(true, || true).unwrap();
        assert_eq!(hung.kind(), io::ErrorKind::TimedOut);
        assert!(hung.to_string().contains("无响应"));
        let capture_failure = window_status_error(true, || false)
            .unwrap_or_else(|| io::Error::other("PrintWindow 与 BitBlt 均失败"));
        assert_eq!(capture_failure.kind(), io::ErrorKind::Other);
        assert!(capture_failure.to_string().contains("PrintWindow"));
    }

    #[test]
    fn actual_windows_factory_never_reports_ready_on_invalid_window() {
        // A nonzero bogus HWND must be rejected before backend probing. No
        // desktop session or GPU is needed to exercise this Windows API path.
        let dir = std::env::temp_dir();
        for backend in ["gdi", "wgc", "dxgi", "auto"] {
            let failed = create_capturer_with_data_dir(backend, -1, dir.clone())
                .err()
                .expect("invalid HWND cannot report capture readiness");
            assert_eq!(failed.kind(), io::ErrorKind::NotFound);
            assert!(failed.to_string().contains("句柄已失效"));
        }
        let no_window = create_capturer_with_data_dir("gdi", 0, dir)
            .err()
            .expect("GDI cannot capture without a target");
        assert_eq!(no_window.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn downscale_keeps_small_frames_and_caps_tall_ones() {
        // 1280×720 不超限：原样返回。
        let src = vec![7u8; 1280 * 720 * 4];
        let (out, w, h) = downscale_if_needed(src, 1280, 720);
        assert_eq!((w, h), (1280, 720));
        assert_eq!(out.len(), 1280 * 720 * 4);
        // 1920×1080 → 高 720、宽 1280。
        let src = vec![0u8; 1920 * 1080 * 4];
        let (out, w, h) = downscale_if_needed(src, 1920, 1080);
        assert_eq!((w, h), (1280, 720));
        assert_eq!(out.len(), 1280 * 720 * 4);
    }

    #[test]
    fn mostly_black_ignores_title_bar_and_spots_content() {
        // 全黑 100×100 → 黑。
        let black = vec![0u8; 100 * 100 * 4];
        assert!(is_mostly_black(&black, 100, 100));
        // 标题栏区域（y < 25）亮像素被忽略 → 仍判黑。
        let mut title_only = vec![0u8; 100 * 100 * 4];
        let ti = (4 * 100 + 4) * 4;
        title_only[ti] = 200;
        assert!(is_mostly_black(&title_only, 100, 100));
        // 下半区采样网格点（x=52, y=49）一个亮点 → 不黑。
        let mut lit = vec![0u8; 100 * 100 * 4];
        let i = (49 * 100 + 52) * 4;
        lit[i] = 30;
        assert!(!is_mostly_black(&lit, 100, 100));
    }

    #[test]
    fn cap_size_matches_csharp() {
        assert_eq!(cap_size(1920, 1080), (1280, 720));
        assert_eq!(cap_size(1280, 720), (1280, 720));
        assert_eq!(cap_size(800, 600), (800, 600));
    }
}
