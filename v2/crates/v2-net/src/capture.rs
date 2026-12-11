//! Npcap 抓包（仅 Windows；Linux 上整个模块不存在）。
//!
//! 不用 `pcap` crate 链接（开发机没有 Npcap SDK）：用 `windows` crate 的
//! `LoadLibraryW` / `GetProcAddress` 在运行时动态加载 `wpcap.dll`，
//! 找不到即返回 [`NetError::Unavailable`]（只显示、不崩）。
//! 手工绑定最少需要的 pcap 函数：`pcap_findalldevs` / `pcap_freealldevs` /
//! `pcap_open_live` / `pcap_compile` / `pcap_setfilter` / `pcap_next_ex` /
//! `pcap_setnonblock` / `pcap_close` / `pcap_geterr`。
//!
//! 职责与 C# `InGameConnectionMonitor::Start` 相同：选出口网卡（用 UDP
//! connect 探测 8.8.8.8 定出口 IP）+ TAP/TUN/WireGuard/Wintun/VPN 描述的
//! 网卡（最多 4 块）、混杂模式、snaplen 65535、过滤
//! `udp and not port 53 and not port 123 and not port 5353 and not port 1900
//! and not port 3702`，回调里调 [`crate::parse`] 模块。

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::net::{IpAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;

use crate::capture_shutdown::{join_until_finished, CapturePermit};
use crate::error::NetError;
use crate::parse::{parse_udp_packet, ParsedUdpPacket};

/// 抓包过滤表达式（与 C# 相同：系统噪音在驱动层就丢掉）。
pub const CAPTURE_FILTER: &str =
    "udp and not port 53 and not port 123 and not port 5353 and not port 1900 and not port 3702";
/// 抓包 snaplen（与 C# `DeviceConfiguration.Snaplen` 一致）。
pub const CAPTURE_SNAPLEN: c_int = 65535;
/// 最多同时抓的网卡数（出口网卡 + 虚拟网卡）。
pub const MAX_CAPTURE_DEVICES: usize = 4;
/// Npcap 缓冲超时，不作为停止的硬上限。
const READ_TIMEOUT_MS: c_int = 500;
const IDLE_DELAY: Duration = Duration::from_millis(10);
const CAPTURE_STOP_BUDGET: Duration = Duration::from_millis(300);
static CAPTURE_SLOT: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// 最小 pcap C 结构（只取用到的字段，布局与 wpcap 对齐）
// ---------------------------------------------------------------------------

#[repr(C)]
struct PcapIf {
    next: *mut PcapIf,
    name: *const c_char,
    description: *const c_char,
    addresses: *mut PcapAddr,
    flags: c_uint,
}

#[repr(C)]
struct PcapAddr {
    next: *mut PcapAddr,
    addr: *mut Sockaddr,
    netmask: *mut Sockaddr,
    broadaddr: *mut Sockaddr,
    dstaddr: *mut Sockaddr,
}

#[repr(C)]
struct Sockaddr {
    sa_family: u16,
    sa_data: [u8; 14],
}

#[repr(C)]
struct PcapPkthdr {
    ts_sec: i32,
    ts_usec: i32,
    caplen: u32,
    len: u32,
}

#[repr(C)]
struct BpfProgram {
    bf_len: c_uint,
    bf_insns: *mut c_void,
}

/// 不透明的 pcap 句柄类型：用 `u8` 作占位（从不解引用）。
type PcapT = u8;

/// Each native handle has exactly one owner; the DLL and restart permit
/// outlive pcap_close, even if a stuck worker has been detached.
struct PcapHandle {
    raw: *mut PcapT,
    lib: Arc<PcapLib>,
    _permit: Arc<CapturePermit>,
}

impl Drop for PcapHandle {
    fn drop(&mut self) {
        unsafe { (self.lib.close)(self.raw) };
    }
}

// SAFETY: Before start, this handle is configured on the caller; afterwards
// its one owner is the worker, which alone reads and closes it.
unsafe impl Send for PcapHandle {}

// ---------------------------------------------------------------------------
// 函数指针类型
// ---------------------------------------------------------------------------

type PcapFindalldevsFn = unsafe extern "C" fn(*mut *mut PcapIf, *mut c_char) -> c_int;
type PcapFreealldevsFn = unsafe extern "C" fn(*mut PcapIf);
type PcapOpenLiveFn =
    unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> *mut PcapT;
type PcapCompileFn =
    unsafe extern "C" fn(*mut PcapT, *mut BpfProgram, *const c_char, c_int, u32) -> c_int;
type PcapSetfilterFn = unsafe extern "C" fn(*mut PcapT, *mut BpfProgram) -> c_int;
type PcapFreecodeFn = unsafe extern "C" fn(*mut BpfProgram);
type PcapNextExFn = unsafe extern "C" fn(*mut PcapT, *mut *mut PcapPkthdr, *mut *const u8) -> c_int;
type PcapSetNonblockFn = unsafe extern "C" fn(*mut PcapT, c_int, *mut c_char) -> c_int;
type PcapCloseFn = unsafe extern "C" fn(*mut PcapT);
type PcapGeterrFn = unsafe extern "C" fn(*mut PcapT) -> *const c_char;

struct PcapLib {
    module: HMODULE,
    findalldevs: PcapFindalldevsFn,
    freealldevs: PcapFreealldevsFn,
    open_live: PcapOpenLiveFn,
    compile: PcapCompileFn,
    setfilter: PcapSetfilterFn,
    freecode: PcapFreecodeFn,
    next_ex: PcapNextExFn,
    setnonblock: PcapSetNonblockFn,
    close: PcapCloseFn,
    // pcap_geterr：加载时校验导出存在即可（错误文本走各函数的 errbuf），
    // 运行时不需要保存函数指针。
}

impl PcapLib {
    /// 动态加载 `wpcap.dll` 并校验所需的函数。
    fn load() -> Result<Self, NetError> {
        use windows::Win32::System::LibraryLoader::LoadLibraryW;
        let wide: Vec<u16> = "wpcap.dll\0".encode_utf16().collect();
        let module = unsafe { LoadLibraryW(PCWSTR::from_raw(wide.as_ptr())) }
            .map_err(|_| NetError::Unavailable("未找到 wpcap.dll（需安装 Npcap）".to_string()))?;
        struct ModuleGuard(Option<HMODULE>);
        impl Drop for ModuleGuard {
            fn drop(&mut self) {
                if let Some(m) = self.0 {
                    unsafe {
                        let _ = windows::Win32::Foundation::FreeLibrary(m);
                    }
                }
            }
        }
        let mut guard = ModuleGuard(Some(module));
        unsafe fn load_fn<F>(module: HMODULE, name: &[u8]) -> Option<F> {
            use windows::Win32::System::LibraryLoader::GetProcAddress;
            let proc = GetProcAddress(module, PCSTR::from_raw(name.as_ptr()));
            proc.map(|f| std::mem::transmute_copy(&f))
        }
        // SAFETY：函数名均为带 NUL 的静态字节串；transmute_copy 只在
        // FARPROC（8 字节函数指针）与目标函数指针类型之间转换。
        let findalldevs = unsafe { load_fn(module, b"pcap_findalldevs\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_findalldevs".to_string()))?;
        let freealldevs = unsafe { load_fn(module, b"pcap_freealldevs\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_freealldevs".to_string()))?;
        let open_live = unsafe { load_fn(module, b"pcap_open_live\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_open_live".to_string()))?;
        let compile = unsafe { load_fn(module, b"pcap_compile\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_compile".to_string()))?;
        let setfilter = unsafe { load_fn(module, b"pcap_setfilter\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_setfilter".to_string()))?;
        let freecode = unsafe { load_fn(module, b"pcap_freecode\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_freecode".to_string()))?;
        let next_ex = unsafe { load_fn(module, b"pcap_next_ex\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_next_ex".to_string()))?;
        let setnonblock = unsafe { load_fn(module, b"pcap_setnonblock\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_setnonblock".to_string()))?;
        let close = unsafe { load_fn(module, b"pcap_close\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_close".to_string()))?;
        // 校验 pcap_geterr 导出存在（运行时错误文本走 errbuf，不保存指针）。
        let _geterr: PcapGeterrFn = unsafe { load_fn(module, b"pcap_geterr\0") }
            .ok_or_else(|| NetError::Unavailable("wpcap.dll 缺少 pcap_geterr".to_string()))?;
        guard.0 = None;
        Ok(Self {
            module,
            findalldevs,
            freealldevs,
            open_live,
            compile,
            setfilter,
            freecode,
            next_ex,
            setnonblock,
            close,
        })
    }
}

impl Drop for PcapLib {
    fn drop(&mut self) {
        use windows::Win32::Foundation::FreeLibrary;
        let _ = unsafe { FreeLibrary(self.module) };
    }
}

// SAFETY：PcapLib 只含模块句柄（纯数值）与函数指针（代码地址），
// 跨线程共享只读访问是安全的；句柄本身只在抓包线程内使用。
unsafe impl Send for PcapLib {}
unsafe impl Sync for PcapLib {}

/// 出口 IP（= 走默认路由的那块网卡）。
/// 必须按路由问，不能拿「本机地址集合的第一个」：机器上同时有虚拟地址时，
/// 按集合顺序取会挑到虚拟网卡 → 抓包成功但一包都收不到。
#[must_use]
pub fn primary_local_ip() -> Option<IpAddr> {
    for probe in ["8.8.8.8", "223.5.5.5", "114.114.114.114"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if sock.connect(format!("{probe}:65530")).is_err() {
            continue;
        }
        if let Ok(local) = sock.local_addr() {
            let ip = local.ip();
            if !ip.is_loopback() && !ip.to_string().starts_with("169.254.") {
                return Some(ip);
            }
        }
    }
    None
}

struct DeviceInfo {
    name: String,
    description: String,
    has_ipv4: bool,
    has_local_ip: bool,
}

/// Npcap 抓包器：打开设备、起线程循环读包、回调解析。
///
/// `start` 后在后台线程里循环 `pcap_next_ex`，每帧经
/// [`parse_udp_packet`] 解析后交给回调；`stop` 后线程退出并关闭全部句柄。
pub struct PcapCapture {
    handles: Vec<PcapHandle>,
    devices: Vec<String>,
    stop_flag: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl PcapCapture {
    /// 枚举并打开网卡：出口网卡优先，另加 TAP/TUN/WireGuard/Wintun/VPN
    /// 描述的网卡（最多 4 块）；混杂模式、snaplen 65535、设好过滤表达式。
    /// 启动失败返回 [`NetError::Unavailable`]（只显示、不崩）。
    pub fn open() -> Result<Self, NetError> {
        let permit = CapturePermit::acquire(&CAPTURE_SLOT).ok_or_else(|| {
            NetError::Unavailable("上一次抓包仍在使用或停止中，请稍后重试".to_string())
        })?;
        let lib = Arc::new(PcapLib::load()?);
        let devices = Self::list_devices(&lib)?;
        if devices.is_empty() {
            return Err(NetError::Unavailable(
                "未找到任何抓包网卡（Npcap 未安装或未启动）".to_string(),
            ));
        }
        // 选出口网卡：承载本机出口 IP 的那块；没有则取第一块有 IPv4 的；再没有取第一块。
        let mut picked: Vec<&DeviceInfo> = Vec::new();
        let primary = devices
            .iter()
            .find(|d| d.has_local_ip)
            .or_else(|| devices.iter().find(|d| d.has_ipv4))
            .or_else(|| devices.first());
        if let Some(p) = primary {
            picked.push(p);
        }
        for d in &devices {
            if picked.len() >= MAX_CAPTURE_DEVICES {
                break;
            }
            if picked.iter().any(|p| std::ptr::eq(*p, d)) {
                continue;
            }
            let desc = format!("{} {}", d.description, d.name).to_lowercase();
            if desc.contains("tap")
                || desc.contains("tun")
                || desc.contains("wireguard")
                || desc.contains("wintun")
                || desc.contains("vpn")
            {
                picked.push(d);
            }
        }
        let mut handles = Vec::new();
        let mut names = Vec::new();
        for dev in picked {
            let cname = std::ffi::CString::new(dev.name.clone())
                .unwrap_or_else(|_| std::ffi::CString::new("").expect("空串无 NUL"));
            let mut errbuf = [0i8; 256];
            // SAFETY：cname 为合法 C 字符串；errbuf 为 256 字节可写缓冲。
            let handle = unsafe {
                (lib.open_live)(
                    cname.as_ptr(),
                    CAPTURE_SNAPLEN,
                    1,
                    READ_TIMEOUT_MS,
                    errbuf.as_mut_ptr(),
                )
            };
            if handle.is_null() {
                continue;
            }
            let filter = std::ffi::CString::new(CAPTURE_FILTER).expect("过滤表达式无 NUL");
            let mut prog = BpfProgram {
                bf_len: 0,
                bf_insns: std::ptr::null_mut(),
            };
            // SAFETY：handle 来自 open_live；prog 为栈上可写结构。
            // N11：过滤器编译失败时不再静默沿用无过滤器句柄——关闭句柄并跳过
            // 该网卡（全是噪音的句柄比没有更糟）；setfilter 失败同理。
            let rc = unsafe { (lib.compile)(handle, &mut prog, filter.as_ptr(), 1, 0) };
            if rc != 0 {
                unsafe { (lib.close)(handle) };
                continue;
            }
            let set_rc = unsafe { (lib.setfilter)(handle, &mut prog) };
            unsafe { (lib.freecode)(&mut prog) };
            if set_rc != 0 {
                unsafe { (lib.close)(handle) };
                continue;
            }
            // In nonblocking mode pcap_next_ex returns 0 when the adapter is idle.
            // Adapters that reject the mode retain the old read behavior; shutdown
            // still never waits beyond its worker budget for those adapters.
            let _ = unsafe { (lib.setnonblock)(handle, 1, errbuf.as_mut_ptr()) };
            handles.push(PcapHandle {
                raw: handle,
                lib: Arc::clone(&lib),
                _permit: Arc::clone(&permit),
            });
            names.push(dev.name.clone());
        }
        if handles.is_empty() {
            return Err(NetError::Unavailable(
                "抓包启动失败：Npcap 驱动打不开（需要管理员运行本程序）".to_string(),
            ));
        }
        Ok(Self {
            handles,
            devices: names,
            stop_flag: Arc::new(AtomicBool::new(false)),
            threads: Vec::new(),
        })
    }

    /// 已打开的网卡名。
    #[must_use]
    pub fn device_names(&self) -> &[String] {
        &self.devices
    }

    /// 每张网卡独立读取。有效帧串行调用 `on_packet`，回调应尽快返回。
    pub fn start<F>(&mut self, on_packet: F)
    where
        F: FnMut(&ParsedUdpPacket) + Send + 'static,
    {
        // A stopped capture has permanently handed off its handles. Do not
        // reset the stop bit and accidentally re-enable a detached old worker.
        if !self.threads.is_empty() || self.handles.is_empty() {
            return;
        }
        let callback = Arc::new(Mutex::new(on_packet));
        for handle in self.handles.drain(..) {
            let stop_flag = Arc::clone(&self.stop_flag);
            let callback = Arc::clone(&callback);
            self.threads.push(thread::spawn(move || {
                // 读取持续失败时只关闭当前网卡的读取线程。
                // Capture the whole RAII owner, not just its raw pointer.
                let owned = handle;
                let handle = owned.raw;
                let mut consecutive_errors: u32 = 0;
                while !stop_flag.load(Ordering::SeqCst) {
                    let mut header: *mut PcapPkthdr = std::ptr::null_mut();
                    let mut data: *const u8 = std::ptr::null();
                    // SAFETY：handle 来自 open_live；header/data 由 pcap_next_ex 回填。
                    let rc = unsafe { (owned.lib.next_ex)(handle, &mut header, &mut data) };
                    if stop_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    if rc == 0 {
                        consecutive_errors = 0;
                        thread::sleep(IDLE_DELAY);
                        continue;
                    }
                    if rc < 0 {
                        consecutive_errors += 1;
                        thread::sleep(Duration::from_millis(10));
                        if consecutive_errors >= 500 {
                            return;
                        }
                        continue;
                    }
                    consecutive_errors = 0;
                    if rc != 1 || header.is_null() || data.is_null() {
                        continue;
                    }
                    let caplen = unsafe { (*header).caplen } as usize;
                    if caplen == 0 {
                        continue;
                    }
                    // SAFETY：caplen 字节由 pcap 保证可读。
                    let frame = unsafe { std::slice::from_raw_parts(data, caplen) };
                    if let Some(packet) = parse_udp_packet(frame) {
                        // N11：回调 panic 不再静默杀死捕获线程——捕获后丢弃该帧继续读。
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let mut on_packet = callback.lock().unwrap_or_else(|e| e.into_inner());
                            if !stop_flag.load(Ordering::SeqCst) {
                                on_packet(&packet);
                            }
                        }));
                    }
                }
            }));
        }
    }

    /// 请求停止，再使用一次共享截止时间等待读取线程。
    /// 驱动仍阻塞时线程自行持有并最终关闭句柄，不阻塞退出或更新。
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(cleanup) = self.close_unstarted_in_background() {
            self.threads.push(cleanup);
        }
        if !join_until_finished(std::mem::take(&mut self.threads), CAPTURE_STOP_BUDGET) {
            eprintln!("[v2-net] 抓包驱动未及时返回，后台等待关闭；暂不允许重复抓包");
        }
    }

    /// Usually empty: NetMonitor starts immediately. Keep even the exceptional
    /// open-without-start path's pcap_close off exit/update's calling thread.
    fn close_unstarted_in_background(&mut self) -> Option<JoinHandle<()>> {
        if self.handles.is_empty() {
            return None;
        }
        let handles = std::mem::take(&mut self.handles);
        // Only hand over the owners after a thread exists, so even a spawn
        // failure cannot implicitly close them on the calling thread.
        let (send, recv) = std::sync::mpsc::channel::<Vec<PcapHandle>>();
        match thread::Builder::new()
            .name("npcap-cleanup".to_string())
            .spawn(move || drop(recv.recv()))
        {
            Ok(worker) => {
                if let Err(e) = send.send(handles) {
                    std::mem::forget(e.0);
                }
                Some(worker)
            }
            Err(e) => {
                eprintln!("[v2-net] 无法启动抓包清理线程，将在进程退出时回收: {e}");
                // Process exit will reclaim these handles. Keeping the permit
                // prevents reopening or unloading the DLL prematurely.
                std::mem::forget(handles);
                None
            }
        }
    }

    fn list_devices(lib: &PcapLib) -> Result<Vec<DeviceInfo>, NetError> {
        let local_ip = primary_local_ip();
        let mut errbuf = [0i8; 256];
        let mut all: *mut PcapIf = std::ptr::null_mut();
        // SAFETY：all/errbuf 为可写指针，pcap_findalldevs 回填链表。
        let rc = unsafe { (lib.findalldevs)(&mut all, errbuf.as_mut_ptr()) };
        if rc != 0 || all.is_null() {
            return Err(NetError::Unavailable(
                "未找到任何抓包网卡（Npcap 未安装或未启动）".to_string(),
            ));
        }
        let mut out = Vec::new();
        let mut cur = all;
        while !cur.is_null() {
            // SAFETY：cur 来自 pcap_findalldevs 的链表。
            let dev = unsafe { &*cur };
            let name = if dev.name.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(dev.name) }
                    .to_string_lossy()
                    .into_owned()
            };
            let description = if dev.description.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(dev.description) }
                    .to_string_lossy()
                    .into_owned()
            };
            let mut has_ipv4 = false;
            let mut has_local_ip = false;
            let mut addr = dev.addresses;
            while !addr.is_null() {
                // SAFETY：addr 来自 pcap_if 的地址链表。
                let a = unsafe { &*addr };
                if !a.addr.is_null() {
                    // SAFETY：sockaddr 至少 16 字节可读。
                    let sa = unsafe { &*a.addr };
                    if sa.sa_family == 2 {
                        has_ipv4 = true;
                        let octets = [sa.sa_data[2], sa.sa_data[3], sa.sa_data[4], sa.sa_data[5]];
                        if let Some(want) = local_ip {
                            if IpAddr::from(octets) == want {
                                has_local_ip = true;
                            }
                        }
                    }
                }
                addr = a.next;
            }
            out.push(DeviceInfo {
                name,
                description,
                has_ipv4,
                has_local_ip,
            });
            cur = dev.next;
        }
        unsafe { (lib.freealldevs)(all) };
        Ok(out)
    }
}

impl Drop for PcapCapture {
    fn drop(&mut self) {
        // Never wait in a destructor. Unfinished workers retain their own handles.
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.close_unstarted_in_background();
    }
}
