//! Windows-only 捕获后端：把 vision-core 的 `DxgiCapturer` / `WgcCapturer`
//! 包成统一的 [`crate::Capturer`] trait，另加 GDI PrintWindow 兜底后端
//!（[`GdiCapturer`]，C# `GdiWindowCapture` 的移植）。
//! 本文件只在 Windows 上编译（`#[cfg(windows)] mod capture`），Linux 上不存在。
//!
//! 后端选择（[`create_capturer`]）：
//! - `"wgc"` / `"dxgi"` / `"gdi"` 走指定后端；
//! - 其它（= auto）先读偏好文件（见 [`crate::backend_memory`]）：
//!   未过期的 GDI 判定直连 GDI，否则只尝试 WGC → GDI；
//! - GDI 首次出帧正常时把偏好落盘（[`crate::backend_memory::save`]），
//!   下次启动直连 GDI；偏好文件损坏即忽略，走完整探测链。

use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vision_core::capture::GrabResult;
use vision_core::capture_wgc::WgcCapturer as SvcWgc;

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
                let mut capture = vision_core::capture::DxgiCapturer::new(hwnd)?;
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
const DIB_RGB_COLORS: u32 = 0;
const BI_RGB: u32 = 0;
/// 抓帧最小间隔（与 C# `GdiWindowCapture` 的 33ms 一致）。
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// 客户区高度超过此值时等比降采样。
const MAX_UNSCALED_HEIGHT: i32 = 780;

type Hwnd = isize;
type Hdc = isize;
type Hbitmap = isize;
type Hgdiobj = isize;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }

// PrintWindow returns the entire window DIB, unlike the client-only
// recognition frame. Read both rectangles in the same coordinate system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClientCrop {
    outer: (i32, i32),
    origin: (i32, i32),
    size: (i32, i32),
}

impl ClientCrop {
    fn measure(hwnd: Hwnd) -> Result<Self, String> {
        let mut window = Rect::default();
        let mut client = Rect::default();
        let mut pt = Point::default();
        if unsafe { GetWindowRect(hwnd, &mut window) == 0 || GetClientRect(hwnd, &mut client) == 0
            || ClientToScreen(hwnd, &mut pt) == 0 } {
            return Err("无法核实 GDI 窗口客户区".into());
        }
        Self::checked(window, client, pt).ok_or_else(|| "GDI 客户区越界，等待窗口稳定".into())
    }

    fn checked(window: Rect, client: Rect, pt: Point) -> Option<Self> {
        let w = window.right.checked_sub(window.left)?;
        let h = window.bottom.checked_sub(window.top)?;
        let cw = client.right.checked_sub(client.left)?;
        let ch = client.bottom.checked_sub(client.top)?;
        let x = pt.x.checked_sub(window.left)?;
        let y = pt.y.checked_sub(window.top)?;
        if !(2..=8192).contains(&w) || !(2..=8192).contains(&h)
            || !(2..=w).contains(&cw) || !(2..=h).contains(&ch)
            || !(0..=w-cw).contains(&x) || !(0..=h-ch).contains(&y) { return None; }
        Some(Self { outer: (w, h), origin: (x, y), size: (cw, ch) })
    }

    fn copy(self, dib: &[u8], dst: &mut [u8]) {
        if self.size == self.outer {
            dst.copy_from_slice(dib);
            return;
        }
        let pitch = self.outer.0 as usize * 4;
        let width = self.size.0 as usize * 4;
        let offset = self.origin.1 as usize * pitch + self.origin.0 as usize * 4;
        for (row, out) in dst.chunks_exact_mut(width).enumerate() {
            let start = offset + row * pitch;
            out.copy_from_slice(&dib[start..start+width]);
        }
    }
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
    fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn ClientToScreen(hwnd: Hwnd, pt: *mut Point) -> i32;
    fn PrintWindow(hwnd: Hwnd, hdc_blt: Hdc, flags: u32) -> i32;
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

}

/// GDI 兜底捕获器（C# `GdiWindowCapture` 的移植）：
/// `PrintWindow(PW_RENDERFULLCONTENT)` 让目标窗口自行把内容渲染进内存 DIB，
/// 不建 D3D 设备/捕获会话，硬件 GPU 不可用（驱动挂起、虚拟显示、远程会话）
/// 时仍能拿到画面；窗口被遮挡/在后台同样可捕获。
/// 代价是整窗 CPU 拷贝、帧率低；挂机感知只需 ≤300ms 粒度，足够。
///
/// 与 C# 的差异：C# 用后台线程 + 最新帧缓存，本实现是同步抓帧
///（每次 `next_frame` 做一次 `PrintWindow`），调用方按 200ms 节拍取帧即可；
/// 黑帧不回退桌面；保留陈旧帧指纹（FNV-1a）与 ≤720 降采样。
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
    full_buf: Vec<u8>,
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
        let hdc_mem = unsafe { CreateCompatibleDC(0) };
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
            full_buf: Vec::new(),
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
        let crop = ClientCrop::measure(self.hwnd)?;
        let (w, h) = crop.outer;
        self.ensure_dib(w, h)?;
        let len = (w as usize) * (h as usize) * 4;
        // A partial PrintWindow draw must not retain pixels from the prior frame.
        unsafe { std::ptr::write_bytes(self.bits as *mut u8, 0, len) };
        if unsafe { PrintWindow(self.hwnd, self.hdc_mem, PW_RENDERFULLCONTENT) } == 0 {
            return Err("PrintWindow 无法读取游戏窗口，未回退到桌面".to_string());
        }
        if ClientCrop::measure(self.hwnd)? != crop {
            return Err("GDI 取帧期间窗口尺寸发生变化，丢弃过渡帧".into());
        }
        let (w, h) = crop.size;
        let mut full = self.take_full_buf((w * h * 4) as usize);
        // ensure_dib allocated the full top-down BGRA surface validated above.
        crop.copy(unsafe { std::slice::from_raw_parts(self.bits as *const u8, len) }, &mut full);
        if is_mostly_black(&full, w, h) {
            self.full_buf = full;
            return Err("PrintWindow 返回黑帧，等待游戏窗口出图（不读取桌面）".to_string());
        }
        let copied_at = Instant::now();
        self.update_frame_signature(&full);
        let (dw, dh) = cap_size(w, h);
        let (data, ow, oh) = if dw == w && dh == h {
            let mut out = self.take_buf(full.len());
            out.copy_from_slice(&full);
            self.full_buf = full;
            (out, w, h)
        } else {
            let moved = std::mem::take(&mut full);
            let (scaled, sw, sh) = downscale_if_needed(moved, w, h);
            (scaled, sw, sh)
        };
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
                    "GDI 窗口出帧正常（窗口捕获兜底）",
                );
            }
        }
        Ok(Frame {
            w: ow as u32,
            h: oh as u32,
            stride: (ow * 4) as u32,
            bgra: data,
            dbg: format!("backend=gdi frame={}x{} crop={w}x{h} origin={},{}",
                crop.outer.0, crop.outer.1, crop.origin.0, crop.origin.1),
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

    fn take_full_buf(&mut self, len: usize) -> Vec<u8> {
        if self.full_buf.len() == len {
            std::mem::take(&mut self.full_buf)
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

    fn input_evidence_at(&self) -> Option<Instant> {
        self.inner.input_evidence_at()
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

/// 打开捕获器（vision-core `Capturer::new` 的同语义薄封装 + GDI 链路）：
/// `"wgc"` / `"dxgi"` / `"gdi"` 走指定后端；其它（= auto）先读偏好文件，
/// 未过期的 GDI 判定直连 GDI，否则只尝试 WGC → GDI。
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
    if hwnd == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "自动窗口捕获需要游戏窗口；屏幕捕获必须显式选择 DXGI"));
    }
    // 偏好直连：未过期的 GDI 判定跳过 WGC/DXGI 探测（C# `CaptureBackendMemory` 同款）。
    if let Some(entry) = backend_memory::load(&data_dir) {
        if entry.kind == CaptureBackendKind::Gdi
            && !entry.should_reprobe(std::time::SystemTime::now())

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
    // Never sample the desktop as an implicit fallback for a game window.
    match WgcCapturer::new(hwnd) {
        Ok(c) => Ok(Box::new(c)),
        Err(e) => {
            eprintln!("[v2-vision] WGC 不可用（{e}），仅尝试 GDI 窗口捕获");
            Ok(Box::new(GdiWorker::open(hwnd, data_dir)?))
        }
    }
}

/// 桌面所有输出里最大的那个尺寸（与 vision-core 同口径，供帧环开槽）。
#[must_use]
pub fn desktop_size() -> Option<(u32, u32)> {
    vision_core::capture::desktop_size()
}

/// 列出所有适配器/输出（诊断用）。
pub fn list_outputs() -> io::Result<Vec<String>> {
    vision_core::capture::list_outputs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdi_keeps_every_client_pixel_and_excludes_white_frame() {
        let client = Rect { left: 0, top: 0, right: 1280, bottom: 720 };
        for (w,h,x,y) in [(1298,767,9,38), (1280,720,0,0), (1282,759,1,38)] {
            let window = Rect { left: -2200, top: 306, right: -2200+w, bottom: 306+h };
            let crop = ClientCrop::checked(window, client, Point { x: -2200+x, y: 306+y }).unwrap();
            let mut dib = vec![255; (w*h*4) as usize];
            for row in 0..720 {
                let start = (((row+y)*w+x)*4) as usize;
                dib[start..start+1280*4].fill((row % 251) as u8);
            }
            let mut pixels = vec![0; 1280*720*4];
            crop.copy(&dib, &mut pixels);
            for (row, data) in pixels.as_chunks::<{ 1280*4 }>().0.iter().enumerate() {
                assert!(data.iter().all(|&p| p == (row % 251) as u8));
            }
            assert!(ClientCrop::checked(window, client, Point { x: -2201, y: 306 }).is_none());
            assert!(ClientCrop::checked(window, client, Point { x: -2200, y: 306+h-719 }).is_none());
        }
    }

    #[test]
    fn window_errors_distinguish_missing_hung_and_capture_failure() {
        let missing = window_status_error(false, || panic!("invalid handle cannot be hung")).unwrap();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().contains("游戏窗口"));
        let hung = window_status_error(true, || true).unwrap();
        assert_eq!(hung.kind(), io::ErrorKind::TimedOut);
        assert!(hung.to_string().contains("无响应"));
        let capture_failure = window_status_error(true, || false)
            .unwrap_or_else(|| io::Error::other("PrintWindow 无法读取游戏窗口"));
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
