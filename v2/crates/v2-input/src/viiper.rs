//! VIIPER v0.10.1 local TCP protocol adapter. The GPL server and signed USB/IP
//! driver are separate upstream projects. The unmodified server may be bundled;
//! the driver is always installed separately.
//! Only our own ephemeral bus is removed. No remote addresses are accepted.
use crate::{InputError, PadSink, PadState};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const IDENTITY_CODE: i16 = -31000;
const ENDPOINT: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 3242);
const CONTROL_TIMEOUT: Duration = Duration::from_millis(1200);
const REPORT_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_RESPONSE: u64 = 16 * 1024;

fn failure(message: impl Into<String>) -> InputError {
    InputError::Io(io::Error::other(format!("VIIPER：{}", message.into())))
}

fn socket(addr: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

fn request(addr: SocketAddr, path: &str) -> Result<Value, InputError> {
    let timeout = if path.contains("/add ") {
        Duration::from_secs(4)
    } else {
        CONTROL_TIMEOUT
    };
    let mut stream = socket(addr, timeout)?;
    stream.write_all(path.as_bytes())?;
    stream.write_all(&[0])?;
    let mut response = Vec::new();
    stream.take(MAX_RESPONSE + 1).read_to_end(&mut response)?;
    if response.len() as u64 > MAX_RESPONSE {
        return Err(failure("管理响应过大"));
    }
    let value: Value =
        serde_json::from_slice(&response).map_err(|e| failure(format!("管理响应无效：{e}")))?;
    if let Some(status) = value.get("status") {
        return Err(failure(format!("请求失败 {status}：{}", value["title"])));
    }
    Ok(value)
}

fn check_server(addr: SocketAddr) -> Result<(), InputError> {
    let response = request(addr, "ping")?;
    if response["server"] != "VIIPER"
        || !matches!(response["version"].as_str(), Some("0.10.1" | "v0.10.1"))
    {
        return Err(failure("本地服务并非已验证协议版本 VIIPER 0.10.1"));
    }
    Ok(())
}

#[cfg(windows)]
fn driver_present() -> bool {
    // usbip-win2 host-controller device interface, as used by VIIPER 0.10.1.
    use windows::core::GUID;
    const HOST: GUID = GUID::from_u128(0xb4030c06_dc5f_4fcc_87eb_e5515a0935c0);
    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Get_Device_Interface_List_SizeW(
            size: *mut u32,
            class: *const GUID,
            device: *const u16,
            flags: u32,
        ) -> u32;
    }
    let mut chars = 0;
    unsafe {
        CM_Get_Device_Interface_List_SizeW(&mut chars, &HOST, std::ptr::null(), 0) == 0 && chars > 1
    }
}

/// Missing prerequisites are distinguished so the frontend can present the
/// right remediation without telling an already-installed user to reinstall.
#[derive(Debug)]
pub enum SetupIssue {
    DriverMissing,
    BundledMissing,
    ServiceUnavailable(InputError),
}

impl SetupIssue {
    pub fn code(&self) -> &'static str {
        match self {
            Self::DriverMissing => "driver",
            Self::BundledMissing | Self::ServiceUnavailable(_) => "service",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::DriverMissing =>
                "未发现 USB/IP 虚拟主控制器；请安装或检查 usbip-win2 正式签名驱动。".into(),
            Self::BundledMissing =>
                "USB/IP 驱动已检测到，但未找到内置 VIIPER，也没有正在监听的本地服务。请检查是否使用了完整正式版；无需重装驱动。".into(),
            Self::ServiceUnavailable(e) =>
                format!("USB/IP 驱动已检测到；VIIPER 0.10.1 本地服务未就绪。已安装时只需启动服务，不需要重新安装驱动。详细原因：{e}"),
        }
    }
}

#[cfg(any(not(windows), test))]
fn check_setup(
    driver: bool,
    service: impl FnOnce() -> Result<(), InputError>,
) -> Result<(), SetupIssue> {
    if !driver {
        return Err(SetupIssue::DriverMissing);
    }
    service().map_err(SetupIssue::ServiceUnavailable)
}

pub fn setup_readiness() -> Result<(), SetupIssue> {
    #[cfg(windows)]
    {
        service_readiness(None).map(|_| ())
    }
    #[cfg(not(windows))]
    {
        // Only unit-test builds call this on Linux.
        check_setup(true, || check_server(ENDPOINT))
    }
}

pub fn readiness() -> Result<(), InputError> {
    setup_readiness().map_err(|issue| failure(issue.message()))
}

/// The only approved executable for the bundled local server.
pub const BUNDLED_SHA256: &str = "813509c17016934e0ed9349c4ff03ab1ad8ba23503aa8c3a9c1b4120f4abdd7f";

/// A settings/preflight check never starts a process or takes a gamepad slot.
#[derive(Debug, PartialEq, Eq)]
pub enum ServiceReadiness {
    Ready,
    OnDemand,
}

/// IPv4 TCP listener table (MIB_TCPTABLE): count followed by 5-DWORD rows.
/// Only a wildcard or loopback listener can occupy these loopback endpoints.
#[cfg(any(windows, test))]
fn loopback_listeners(table: &[u32]) -> (bool, bool) {
    let count = table.first().copied().unwrap_or_default() as usize;
    let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
    let mut api = false;
    let mut usb = false;
    let (rows, _) = table.get(1..).unwrap_or_default().as_chunks::<5>();
    for row in rows.iter().take(count) {
        if row[0] != 2 || (row[1] != 0 && row[1] != loopback) {
            continue; // MIB_TCP_STATE_LISTEN
        }
        match u16::from_be((row[2] & 0xffff) as u16) {
            3242 => api = true,
            3241 => usb = true,
            _ => {}
        }
    }
    (api, usb)
}

// MIB_TCP6ROW has a DWORD state, two 16-byte IN6_ADDRs and four DWORDs.
// The largest field alignment is 4 bytes, so the first row follows the count.
#[cfg(any(windows, test))]
fn loopback_v6_listeners(table: &[u32]) -> [(bool, bool); 2] {
    // Per port: possible dual stack (wildcard or mapped address), IPv6-only (::1).
    let count = table.first().copied().unwrap_or_default() as usize;
    let mut result = [(false, false); 2];
    let (rows, _) = table.get(1..).unwrap_or_default().as_chunks::<13>();
    for row in rows.iter().take(count) {
        if row[0] != 2 {
            continue;
        }
        let i = match u16::from_be((row[6] & 0xffff) as u16) {
            3242 => 0,
            3241 => 1,
            _ => continue,
        };
        if row[1..5] == [0, 0, 0, 0]
            || row[1..5]
                == [
                    0,
                    0,
                    u32::from_ne_bytes([0, 0, 255, 255]),
                    u32::from_ne_bytes([127, 0, 0, 1]),
                ]
        {
            result[i].0 = true;
        } else if row[1..5] == [0, 0, 0, u32::from_ne_bytes([0, 0, 0, 1])] {
            result[i].1 = true;
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(windows, test))]
enum EndpointListener {
    Absent,
    Ipv4,
    Ipv6Only,
}

#[cfg(any(windows, test))]
fn endpoint_listener(
    ipv4: bool,
    ipv6: (bool, bool),
    ipv4_probe: impl FnOnce() -> bool,
) -> EndpointListener {
    if ipv4 || (ipv6.0 && ipv4_probe()) {
        EndpointListener::Ipv4
    } else if ipv6.0 || ipv6.1 {
        EndpointListener::Ipv6Only
    } else {
        EndpointListener::Absent
    }
}

#[cfg(windows)]
fn local_listeners() -> Result<(EndpointListener, EndpointListener), InputError> {
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetTcpTable(table: *mut u32, size: *mut u32, order: i32) -> u32;
        fn GetTcp6Table(table: *mut u32, size: *mut u32, order: i32) -> u32;
    }
    fn read_table(
        get: unsafe extern "system" fn(*mut u32, *mut u32, i32) -> u32,
        family: &str,
    ) -> Result<Vec<u32>, InputError> {
        let mut table = vec![0_u32; 1024];
        for _ in 0..3 {
            let mut bytes = (table.len() * 4) as u32;
            // SAFETY: the DWORD-aligned buffer has bytes writable bytes, and size is in/out.
            match unsafe { get(table.as_mut_ptr(), &mut bytes, 0) } {
                0 if (4..=(table.len() * 4) as u32).contains(&bytes) => {
                    table.truncate((bytes / 4) as usize);
                    return Ok(table);
                }
                122 if bytes <= 16 * 1024 * 1024 => table.resize(bytes.div_ceil(4) as usize, 0),
                // On a system with the IPv6 stack disabled there are no IPv6 listeners.
                50 if family == "IPv6" => return Ok(Vec::new()),
                error => {
                    return Err(failure(format!(
                        "无法读取 Windows {family} TCP 状态（错误 {error}）"
                    )))
                }
            }
        }
        Err(failure(format!("无法取得稳定的 Windows {family} TCP 状态")))
    }
    let (api, usb) = loopback_listeners(&read_table(GetTcpTable, "IPv4")?);
    let [api6, usb6] = loopback_v6_listeners(&read_table(GetTcp6Table, "IPv6")?);
    // A wildcard IPv6 row does not expose IPV6_V6ONLY. Verify IPv4 reachability
    // only for that ambiguity, never probe when the endpoint is idle.
    let ipv4_probe = |port| {
        TcpStream::connect_timeout(
            &SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            Duration::from_millis(150),
        )
        .is_ok()
    };
    Ok((
        endpoint_listener(api, api6, || ipv4_probe(3242)),
        endpoint_listener(usb, usb6, || ipv4_probe(3241)),
    ))
}

#[cfg(any(windows, test))]
fn listeners_issue(api: EndpointListener, usb: EndpointListener) -> String {
    let describe = |listener| match listener {
        EndpointListener::Absent => "未监听",
        EndpointListener::Ipv4 => "已监听",
        EndpointListener::Ipv6Only => "检测到 IPv6 监听，但 IPv4 不可达",
    };
    format!(
        "管理端口 3242{}；USB/IP 端口 3241{}",
        describe(api),
        describe(usb)
    )
}

#[cfg(any(windows, test))]
fn observe_service(
    driver: bool,
    bundled: bool,
    listeners: impl FnOnce() -> Result<(EndpointListener, EndpointListener), InputError>,
    ping: impl FnOnce() -> Result<(), InputError>,
) -> Result<ServiceReadiness, SetupIssue> {
    if !driver {
        return Err(SetupIssue::DriverMissing);
    }
    let (api, usb) = listeners().map_err(SetupIssue::ServiceUnavailable)?;
    use EndpointListener::{Absent, Ipv4};
    if api == Ipv4 && usb == Ipv4 {
        // Probe only an actual listener; Windows may time out (rather than
        // return ConnectionRefused) if the idle loopback port is unbound.
        return ping()
            .map(|()| ServiceReadiness::Ready)
            .map_err(SetupIssue::ServiceUnavailable);
    }
    if api != Absent || usb != Absent {
        return Err(SetupIssue::ServiceUnavailable(failure(format!(
            "{}；请检查 VIIPER 配置或占用端口的程序",
            listeners_issue(api, usb),
        ))));
    }
    if bundled {
        return Ok(ServiceReadiness::OnDemand);
    }
    Err(SetupIssue::BundledMissing)
}

#[cfg(windows)]
pub fn service_readiness(path: Option<&std::path::Path>) -> Result<ServiceReadiness, SetupIssue> {
    observe_service(
        driver_present(),
        path.is_some_and(|p| p.is_file()),
        local_listeners,
        || check_server(ENDPOINT),
    )
}

/// Observe prerequisites without launching a process during settings polling.
#[cfg(windows)]
pub fn start_readiness(path: Option<&std::path::Path>) -> Result<bool, SetupIssue> {
    service_readiness(path).map(|state| state == ServiceReadiness::OnDemand)
}

#[cfg(windows)]
struct OwnedServer {
    child: std::process::Child,
    job: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl Drop for OwnedServer {
    fn drop(&mut self) {
        // Job close also terminates the service if the host process crashes.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.job);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn launch_bundled(path: &std::path::Path) -> Result<OwnedServer, InputError> {
    use sha2::{Digest, Sha256};
    use std::{
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
        process::{Command, Stdio},
    };
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::{CloseHandle, HANDLE},
            System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
        },
    };
    // Never run an executable from PATH or a user's arbitrary config. Verify
    // the actual staged bytes even if an earlier release bundle was tampered with.
    let mut executable = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)?;
    let mut bytes = Vec::new();
    executable.read_to_end(&mut bytes)?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != BUNDLED_SHA256 {
        return Err(failure("内置 VIIPER 的 SHA-256 校验失败，请重新下载助手"));
    }
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|e| failure(format!("创建 VIIPER 进程保护失败：{e}")))?;
    if let Err(e) = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    } {
        unsafe {
            let _ = CloseHandle(job);
        }
        return Err(failure(format!("配置 VIIPER 进程保护失败：{e}")));
    }
    let child = Command::new(path)
        .args([
            "server",
            "--no-tray",
            "--api.addr=127.0.0.1:3242",
            "--usb.addr=127.0.0.1:3241",
            "--api.auto-attach-local-client=true",
            "--api.require-localhost-auth=false",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            unsafe {
                let _ = CloseHandle(job);
            }
            return Err(e.into());
        }
    };
    if let Err(e) = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) } {
        let _ = child.kill();
        let _ = child.wait();
        unsafe {
            let _ = CloseHandle(job);
        }
        return Err(failure(format!("VIIPER 进程保护绑定失败：{e}")));
    }
    let mut owned = OwnedServer { child, job };
    // Startup only on the user's explicitly selected VIIPER route. Never kill
    // a process that we didn't create; occupied ports are refused by preflight.
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    let mut last_detail = None;
    while std::time::Instant::now() < deadline {
        if let Some(status) = owned.child.try_wait()? {
            return Err(failure(format!(
                "内置 VIIPER 启动失败：{status}（检查本机端口与驱动）"
            )));
        }
        match local_listeners() {
            Ok((EndpointListener::Ipv4, EndpointListener::Ipv4)) => match check_server(ENDPOINT) {
                Ok(()) => {
                    // Ensure the child did not exit while a different server started.
                    thread::sleep(Duration::from_millis(50));
                    if owned.child.try_wait()?.is_none() {
                        return Ok(owned);
                    }
                }
                Err(err) => last_detail = Some(err.to_string()),
            },
            Ok((api, usb)) => last_detail = Some(listeners_issue(api, usb)),
            Err(err) => last_detail = Some(err.to_string()),
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(failure(format!(
        "内置 VIIPER 未能开启本地服务：{}（检查端口 3241/3242 与 USB/IP 驱动）",
        last_detail
            .as_deref()
            .unwrap_or("管理端口 3242 与 USB/IP 端口 3241 未就绪"),
    )))
}

// The report is 20 bytes, not the 12-byte ViGEm XUSB_REPORT.
fn report(state: &PadState) -> [u8; 20] {
    let mut out = [0u8; 20];
    out[..4].copy_from_slice(&u32::from(state.buttons).to_le_bytes());
    out[4] = state.left_trigger;
    out[5] = state.right_trigger;
    let (axes, _) = out[6..14].as_chunks_mut::<2>();
    let values = [state.thumb_lx, state.thumb_ly, state.thumb_rx, state.thumb_ry];
    for (dst, value) in axes.iter_mut().zip(values) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    out
}

pub struct ViiperPad {
    addr: SocketAddr,
    bus: Option<u32>,
    stream: Option<TcpStream>,
    feedback: Option<JoinHandle<()>>,
    connected: Arc<AtomicBool>,
    submit_failures: u32,
    last_submit_ok: Option<bool>,
    last_submit_error: Option<String>,
    #[cfg(windows)]
    last_slot_check: Option<std::time::Instant>,
    #[cfg(windows)]
    owned_server: Option<OwnedServer>,
}

impl ViiperPad {
    #[cfg(windows)]
    pub fn connect(bundled: Option<&std::path::Path>) -> Result<Self, InputError> {
        let needs_server = start_readiness(bundled).map_err(|issue| failure(issue.message()))?;
        crate::pad_probe::wait_slot0_free(5000)?;
        let owned = if needs_server {
            Some(launch_bundled(
                bundled.ok_or_else(|| failure("内置 VIIPER 文件缺失"))?,
            )?)
        } else {
            None
        };
        let mut pad = Self::connect_at(ENDPOINT)?;
        pad.owned_server = owned;
        // Auto-attach success is not proved by a TCP handshake. Wait for XInput
        // registration; the host must then perform its existing identity witness.
        for _ in 0..30 {
            if !pad.is_connected() {
                break;
            }
            if crate::pad_probe::is_slot_occupied(0) {
                return Ok(pad);
            }
            thread::sleep(Duration::from_millis(100));
        }
        pad.disconnect();
        Err(failure(
            "USB/IP 未能在玩家 1 注册虚拟手柄，请检查签名驱动和本地服务",
        ))
    }

    fn connect_at(addr: SocketAddr) -> Result<Self, InputError> {
        if !addr.ip().is_loopback() {
            return Err(failure("仅允许本机服务"));
        }
        check_server(addr)?;
        let bus = request(addr, "bus/create")?["busId"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n != 0)
            .ok_or_else(|| failure("总线编号无效"))?;
        let mut pad = Self {
            addr,
            bus: Some(bus),
            stream: None,
            feedback: None,
            connected: Arc::new(AtomicBool::new(false)),
            submit_failures: 0,
            last_submit_ok: None,
            last_submit_error: None,
            #[cfg(windows)]
            last_slot_check: None,
            #[cfg(windows)]
            owned_server: None,
        };
        let device = request(addr, &format!("bus/{bus}/add {{\"type\":\"xbox360\"}}"))?;
        let id = device["devId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| failure("设备编号无效"))?;
        if device["busId"].as_u64() != Some(u64::from(bus)) || device["type"] != "xbox360" {
            return Err(failure("设备身份不匹配"));
        }
        let mut stream = socket(addr, CONTROL_TIMEOUT)?;
        stream.write_all(format!("bus/{bus}/{id}\0").as_bytes())?;
        stream.set_write_timeout(Some(REPORT_TIMEOUT))?;
        let mut reader = stream.try_clone()?;
        reader.set_read_timeout(Some(Duration::from_millis(250)))?;
        pad.stream = Some(stream);
        pad.connected.store(true, Ordering::Release);
        let alive = Arc::clone(&pad.connected);
        pad.feedback = Some(
            thread::Builder::new()
                .name("viiper-feedback".into())
                .spawn(move || {
                    let mut buf = [0u8; 256];
                    while alive.load(Ordering::Acquire) {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(_) => (),
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    io::ErrorKind::TimedOut
                                        | io::ErrorKind::WouldBlock
                                        | io::ErrorKind::Interrupted
                                ) =>
                            {}
                            Err(_) => break,
                        }
                    }
                    alive.store(false, Ordering::Release);
                })?,
        );
        pad.submit(&PadState::neutral())?;
        Ok(pad)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }
    pub fn submit(&mut self, state: &PadState) -> Result<(), InputError> {
        if !self.is_connected() {
            return Err(failure("设备连接已经断开"));
        }
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| failure("设备连接不存在"))?;
        if let Err(e) = stream.write_all(&report(state)) {
            // A partial packet must never be followed by another packet.
            self.connected.store(false, Ordering::Release);
        self.last_submit_ok = None;
            let _ = stream.shutdown(Shutdown::Both);
            return Err(failure(format!("状态发送失败：{e}")));
        }
        Ok(())
    }
    pub fn disconnect(&mut self) {
        if self.is_connected() {
            let _ = self.submit(&PadState::neutral());
        }
        self.connected.store(false, Ordering::Release);
        self.last_submit_ok = None;
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(handle) = self.feedback.take() {
            let _ = handle.join();
        }
        if let Some(bus) = self.bus.take() {
            if let Err(e) = request(self.addr, &format!("bus/remove {bus}")) {
                eprintln!("[VIIPER] 清理自有总线 {bus} 失败：{e}；设备由服务断线超时回收");
            }
        }
        #[cfg(windows)]
        drop(self.owned_server.take());
    }
    pub fn pending_submit_failures(&self) -> u32 {
        self.submit_failures
    }
    pub fn take_submit_failures(&mut self) -> u32 {
        std::mem::take(&mut self.submit_failures)
    }
    pub fn last_submit_error_text(&self) -> Option<String> {
        self.last_submit_error.clone()
    }
    fn record_failure(&mut self, e: InputError) {
        self.submit_failures = self.submit_failures.saturating_add(1);
        let text = e.to_string();
        if self.last_submit_error.as_deref() != Some(&text) {
            eprintln!("[VIIPER] {text}");
            self.last_submit_error = Some(text);
        }
    }
}

impl Drop for ViiperPad {
    fn drop(&mut self) {
        self.disconnect();
    }
}
impl PadSink for ViiperPad {
    fn submission_evidence(&self) -> Option<(bool, Option<bool>)> {
        self.last_submit_ok.map(|ok| (ok, None))
    }
    fn publish(&mut self, state: &PadState) {
        let active = *state != PadState::neutral();
        match self.submit(state) {
            Ok(()) => {
                if active {
                    self.last_submit_ok = Some(true);
                }
            }
            Err(e) => {
                if active {
                    self.last_submit_ok = Some(false);
                }
                self.record_failure(e);
            }
        }
    }
    fn heartbeat(&mut self, _now_ms: u64) {
        #[cfg(windows)]
        if self.is_connected()
            && self
                .last_slot_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.last_slot_check = Some(std::time::Instant::now());
            if !crate::pad_probe::is_slot_occupied(0) {
                let _ = self.submit(&PadState::neutral());
                self.connected.store(false, Ordering::Release);
        self.last_submit_ok = None;
                if let Some(stream) = self.stream.as_ref() {
                    let _ = stream.shutdown(Shutdown::Both);
                }
            }
        }
        if !self.is_connected() {
            self.record_failure(failure("设备流已断开"));
        }
    }
    fn panic_release(&mut self) {
        self.publish(&PadState::neutral());
        self.last_submit_ok = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

    #[test]
    fn disconnected_viiper_pad_records_failed_submission_and_neutral_release_is_safe() {
        let mut pad = ViiperPad {
            addr: SocketAddr::from(([127, 0, 0, 1], 3241)),
            bus: None,
            stream: None,
            feedback: None,
            connected: Arc::new(AtomicBool::new(false)),
            submit_failures: 0,
            last_submit_ok: None,
            last_submit_error: None,
            #[cfg(windows)]
            last_slot_check: None,
            #[cfg(windows)]
            owned_server: None,
        };
        assert_eq!(pad.submission_evidence(), None);
        pad.publish(&PadState::neutral().with_button(crate::pad::buttons::A));
        assert_eq!(pad.submission_evidence(), Some((false, None)));
        assert!(pad.pending_submit_failures() >= 1);
        pad.panic_release();
        assert_eq!(pad.last_pad_sequence(), None);
    }

    #[test]
    fn xbox360_report_layout() {
        let state = PadState {
            buttons: 0x9001,
            left_trigger: 34,
            right_trigger: 255,
            thumb_lx: -32768,
            thumb_ly: 32767,
            thumb_rx: -1,
            thumb_ry: 1234,
        };
        assert_eq!(
            report(&state),
            [1, 144, 0, 0, 34, 255, 0, 128, 255, 127, 255, 255, 210, 4, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(report(&PadState::neutral()), [0; 20]);
    }

    #[test]
    fn local_transport_lifecycle_and_neutral_cleanup() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for (expected, reply) in [
                ("ping", r#"{"server":"VIIPER","version":"v0.10.1"}"#),
                ("bus/create", r#"{"busId":71}"#),
                (
                    "bus/71/add {\"type\":\"xbox360\"}",
                    r#"{"busId":71,"devId":"1","type":"xbox360"}"#,
                ),
            ] {
                let (mut s, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                std::io::BufReader::new(&mut s)
                    .read_until(0, &mut data)
                    .unwrap();
                assert_eq!(&data[..data.len() - 1], expected.as_bytes());
                s.write_all(reply.as_bytes()).unwrap();
            }
            let (mut s, _) = listener.accept().unwrap();
            let mut handshake = vec![0; 9];
            s.read_exact(&mut handshake).unwrap();
            assert_eq!(handshake, b"bus/71/1\0");
            for expected in [
                [0; 20],
                report(&PadState::neutral().with_button(0x1000)),
                [0; 20],
            ] {
                let mut data = [0; 20];
                s.read_exact(&mut data).unwrap();
                assert_eq!(data, expected);
            }
            assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
            let (mut s, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            std::io::BufReader::new(&mut s)
                .read_until(0, &mut data)
                .unwrap();
            assert_eq!(data, b"bus/remove 71\0");
            s.write_all(br#"{"busId":71}"#).unwrap();
        });
        let mut pad = ViiperPad::connect_at(addr).unwrap();
        pad.submit(&PadState::neutral().with_button(0x1000))
            .unwrap();
        pad.disconnect();
        assert!(!pad.is_connected());
        server.join().unwrap();
    }

    #[test]
    fn failed_attach_removes_only_allocated_bus() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for (expected, reply) in [
                ("ping", r#"{"server":"VIIPER","version":"0.10.1"}"#),
                ("bus/create", r#"{"busId":32}"#),
                (
                    "bus/32/add {\"type\":\"xbox360\"}",
                    r#"{"status":409,"title":"driver unavailable"}"#,
                ),
                ("bus/remove 32", r#"{"busId":32}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                std::io::BufReader::new(&mut socket)
                    .read_until(0, &mut data)
                    .unwrap();
                assert_eq!(&data[..data.len() - 1], expected.as_bytes());
                socket.write_all(reply.as_bytes()).unwrap();
            }
        });
        assert!(ViiperPad::connect_at(addr).is_err());
        server.join().unwrap();
    }

    #[test]
    fn unexpected_server_never_creates_a_device() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            std::io::BufReader::new(&mut socket)
                .read_until(0, &mut data)
                .unwrap();
            assert_eq!(data, b"ping\0");
            socket
                .write_all(br#"{"server":"VIIPER","version":"0.9.0"}"#)
                .unwrap();
        });
        assert!(ViiperPad::connect_at(addr).is_err());
        server.join().unwrap();
    }

    /// Run explicitly against a real VIIPER server started on an isolated
    /// loopback port with USB auto-attach disabled (no actual device driver).
    #[test]
    #[ignore = "requires an independently started VIIPER 0.10.1 test server"]
    fn upstream_protocol_smoke() {
        let port: u16 = std::env::var("VIIPER_SMOKE_PORT").unwrap().parse().unwrap();
        let addr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        let before = request(addr, "bus/list").unwrap();
        let mut pad = ViiperPad::connect_at(addr).unwrap();
        let bus = pad.bus.unwrap();
        let devices = request(addr, &format!("bus/{bus}/list")).unwrap();
        assert_eq!(devices["devices"][0]["type"], "xbox360");
        pad.submit(&PadState::neutral().with_button(0x1000))
            .unwrap();
        pad.submit(&PadState::neutral()).unwrap();
        pad.disconnect();
        assert_eq!(request(addr, "bus/list").unwrap(), before);
    }

    #[test]
    fn setup_reminder_only_when_a_prerequisite_is_missing() {
        let missing =
            check_setup(false, || panic!("Must not probe service without driver")).unwrap_err();
        assert_eq!(missing.code(), "driver");
        let missing = check_setup(true, || Err(failure("connection refused"))).unwrap_err();
        assert_eq!(missing.code(), "service");
        assert!(missing.message().contains("不需要重新安装驱动"));
        assert!(check_setup(true, || Ok(())).is_ok());
    }
    #[test]
    fn idle_service_does_not_ping_and_known_listener_never_launches_another() {
        use EndpointListener::{Absent, Ipv4, Ipv6Only};
        let nobody = || Ok((Absent, Absent));
        let no_probe = || panic!("idle ports must not be connected to");
        assert_eq!(
            observe_service(true, true, nobody, no_probe).unwrap(),
            ServiceReadiness::OnDemand
        );
        assert!(matches!(
            observe_service(true, false, nobody, no_probe),
            Err(SetupIssue::BundledMissing)
        ));
        assert!(matches!(
            observe_service(false, true, || panic!("no driver"), no_probe),
            Err(SetupIssue::DriverMissing)
        ));
        assert!(matches!(
            observe_service(true, true, || Ok((Absent, Ipv4)), no_probe),
            Err(SetupIssue::ServiceUnavailable(_))
        ));
        assert_eq!(
            observe_service(true, false, || Ok((Ipv4, Ipv4)), || Ok(())).unwrap(),
            ServiceReadiness::Ready
        );
        let error = observe_service(
            true,
            true,
            || Ok((Ipv4, Ipv4)),
            || Err(failure("ping timed out")),
        )
        .unwrap_err();
        assert!(error.message().contains("ping timed out"));
        let api_only = observe_service(true, true, || Ok((Ipv4, Absent)), no_probe).unwrap_err();
        assert!(api_only.message().contains("3241未监听"));
        let ipv6_only = observe_service(true, true, || Ok((Ipv4, Ipv6Only)), no_probe).unwrap_err();
        assert!(ipv6_only.message().contains("IPv4 不可达"));
        assert!(
            observe_service(true, true, || Err(failure("table unavailable")), no_probe).is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_listener_probe_reads_windows_tcp_table_without_starting_service() {
        assert!(
            local_listeners().is_ok(),
            "Windows TCP table should be readable"
        );
    }

    #[test]
    fn listener_table_matches_only_ipv4_loopback_or_wildcard_listeners() {
        let ip = |octets| u32::from_ne_bytes(octets);
        let port = |p: u16| u32::from(p.to_be());
        let table = [
            4, // count
            5,
            ip([127, 0, 0, 1]),
            port(3241),
            0,
            0, // established
            2,
            ip([192, 168, 1, 2]),
            port(3241),
            0,
            0, // different IP
            2,
            0,
            port(3242),
            0,
            0, // wildcard listener
            2,
            ip([127, 0, 0, 1]),
            port(3241),
            0,
            0,
        ];
        assert_eq!(loopback_listeners(&table[..16]), (true, false));
        // Even when the state, address and port are present, ignore a truncated row.
        assert_eq!(loopback_listeners(&table[..20]), (true, false));
        assert_eq!(loopback_listeners(&table), (true, true));
        assert_eq!(loopback_listeners(&[]), (false, false));
        let mut limited = table;
        limited[0] = 3;
        assert_eq!(loopback_listeners(&limited), (true, false));
    }
    #[test]
    fn ipv6_listener_requires_verified_ipv4_reachability() {
        let port = |p: u16| u32::from(p.to_be());
        let mut table = vec![2_u32];
        table.extend([2, 0, 0, 0, 0, 0, port(3242), 0, 0, 0, 0, 0, 0]);
        table.extend([
            2,
            0,
            0,
            0,
            u32::from_ne_bytes([0, 0, 0, 1]),
            0,
            port(3241),
            0,
            0,
            0,
            0,
            0,
            0,
        ]);
        let partial = loopback_v6_listeners(&table[..table.len() - 1]);
        assert_eq!(partial, [(true, false), (false, false)]);
        let [api, usb] = loopback_v6_listeners(&table);
        table[0] = 1;
        assert_eq!(loopback_v6_listeners(&table), partial);
        assert_eq!(api, (true, false));
        assert_eq!(usb, (false, true));
        assert_eq!(
            endpoint_listener(false, api, || true),
            EndpointListener::Ipv4
        );
        assert_eq!(
            endpoint_listener(false, api, || false),
            EndpointListener::Ipv6Only
        );
        assert_eq!(
            endpoint_listener(false, usb, || panic!("::1 cannot accept IPv4")),
            EndpointListener::Ipv6Only
        );
        assert_eq!(
            endpoint_listener(false, (false, false), || panic!("idle")),
            EndpointListener::Absent
        );
    }
}
