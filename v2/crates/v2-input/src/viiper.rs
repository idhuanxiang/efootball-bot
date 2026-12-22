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
    ServiceUnavailable(InputError),
}

impl SetupIssue {
    pub fn code(&self) -> &'static str {
        match self {
            Self::DriverMissing => "driver",
            Self::ServiceUnavailable(_) => "service",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::DriverMissing =>
                "未发现 USB/IP 虚拟主控制器；请安装或检查 usbip-win2 正式签名驱动。".into(),
            Self::ServiceUnavailable(e) =>
                format!("USB/IP 驱动已检测到；VIIPER 0.10.1 本地服务未就绪。已安装时只需启动服务，不需要重新安装驱动。详细原因：{e}"),
        }
    }
}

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
    let driver = driver_present();
    #[cfg(not(windows))]
    let driver = true; // Only unit-test builds call this on Linux.
    check_setup(driver, || check_server(ENDPOINT))
}

pub fn readiness() -> Result<(), InputError> {
    setup_readiness().map_err(|issue| failure(issue.message()))
}

/// The only approved executable for the bundled local server.
pub const BUNDLED_SHA256: &str = "813509c17016934e0ed9349c4ff03ab1ad8ba23503aa8c3a9c1b4120f4abdd7f";

#[cfg(windows)]
pub fn can_start_bundled(path: Option<&std::path::Path>) -> bool {
    path.is_some_and(|p| p.is_file())
        && matches!(TcpStream::connect_timeout(&ENDPOINT, Duration::from_millis(150)), Err(e) if e.kind() == io::ErrorKind::ConnectionRefused)
}

fn classify_start(
    readiness: Result<(), SetupIssue>,
    can_bundle: impl FnOnce() -> bool,
) -> Result<bool, SetupIssue> {
    match readiness {
        Ok(()) => Ok(false),
        Err(SetupIssue::ServiceUnavailable(_)) if can_bundle() => Ok(true),
        Err(issue) => Err(issue),
    }
}

/// Observe prerequisites without launching a process during settings polling.
#[cfg(windows)]
pub fn start_readiness(path: Option<&std::path::Path>) -> Result<bool, SetupIssue> {
    classify_start(setup_readiness(), || can_start_bundled(path))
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
    while std::time::Instant::now() < deadline {
        if let Some(status) = owned.child.try_wait()? {
            return Err(failure(format!(
                "内置 VIIPER 启动失败：{status}（检查本机端口与驱动）"
            )));
        }
        if check_server(ENDPOINT).is_ok() {
            // Ensure process is still running, not an external listener that
            // won the port race while the child was dying.
            thread::sleep(Duration::from_millis(50));
            if owned.child.try_wait()?.is_none() {
                return Ok(owned);
            }
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(failure(
        "内置 VIIPER 未能开启本地服务（检查端口与 USB/IP 驱动）",
    ))
}

// The report is 20 bytes, not the 12-byte ViGEm XUSB_REPORT.
fn report(state: &PadState) -> [u8; 20] {
    let mut out = [0u8; 20];
    out[..4].copy_from_slice(&u32::from(state.buttons).to_le_bytes());
    out[4] = state.left_trigger;
    out[5] = state.right_trigger;
    for (dst, value) in out[6..14].chunks_exact_mut(2).zip([
        state.thumb_lx,
        state.thumb_ly,
        state.thumb_rx,
        state.thumb_ry,
    ]) {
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
                            {
                                ()
                            }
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
    fn publish(&mut self, state: &PadState) {
        if let Err(e) = self.submit(state) {
            self.record_failure(e);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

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
    fn bundled_server_is_never_required_for_ready_or_missing_driver() {
        assert!(!classify_start(Ok(()), || panic!("no new server needed")).unwrap());
        assert!(matches!(
            classify_start(Err(SetupIssue::DriverMissing), || panic!(
                "no driver means no launch"
            )),
            Err(SetupIssue::DriverMissing)
        ));
        assert!(classify_start(
            Err(SetupIssue::ServiceUnavailable(failure("not running"))),
            || true
        )
        .unwrap());
        assert!(classify_start(
            Err(SetupIssue::ServiceUnavailable(failure("port occupied"))),
            || false
        )
        .is_err());
    }
}
