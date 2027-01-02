//! LAN 监控服务（G29，C# `MonitorServer` 的轻量移植）。
//!
//! - std `TcpListener` 手写最小 HTTP（不引重型框架，与任务要求一致）；
//! - 默认 18321 端口（C# `MonitorServer.DefaultPort`），Token 鉴权；
//! - 绑定规则与 C# 相同：配了 Token → 绑 `0.0.0.0`（局域网可看）；
//!   未配 Token → 只绑 `127.0.0.1`（本机）；
//! - 读权限：本机直连可读；非本机读需 Token（C# `AllowRead` 同款）；
//!   操作（暂停/继续/停止/单步）一律需 Token（未配 Token 时只允许查看，C# 同款）；
//! - 路由：`GET /`（状态页）、`GET /api/status`、`GET /api/log?limit=N`、
//!   `POST /api/command {"action":"pause|resume|stop|step"}`；
//! - 服务随应用启停（`BotHost` 持有；`bot_start` 时若 `monitor.enabled` 自动起，
//!   `lan_stop` 可手动停）；端口占用返回明确错误。

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::bot_host::{
    ctl_diag_report, ctl_logs, ctl_pause, ctl_preview, ctl_resume, ctl_status, ctl_step,
    ctl_stop, LanControl,
};

/// 默认端口（C# `MonitorServer.DefaultPort = 18321`）。
pub const DEFAULT_PORT: u16 = 18321;

/// LAN 服务句柄（`stop` 后线程退出；`Drop` 时也停）。
#[derive(Debug)]
pub struct LanServer {
    handle: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    token: Arc<RwLock<String>>,
    ip_host: Option<std::net::IpAddr>,
    port: u16,
    url: String,
}

impl LanServer {
    /// 启动服务。`token` 为空 → 只绑本机；非空 → 绑 0.0.0.0 并要求鉴权。
    /// `ctrl` 是宿主的控制句柄（与 GUI 命令共用同一套自由函数）。
    pub fn start(ctrl: LanControl, port: u16, token: String) -> Result<Self, String> {
        let server = Self::prepare(ctrl, port, token)?;
        server.activate();
        Ok(server)
    }

    /// Reserve the new address without serving requests until the configuration
    /// is durable. Dropping an uncommitted listener releases its socket.
    pub(crate) fn prepare(ctrl: LanControl, port: u16, token: String) -> Result<Self, String> {
        let ip = if token.trim().is_empty() { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let bind_addr = SocketAddrV4::new(ip, port);
        let listener = bind_listener(bind_addr).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("LAN 监控端口 {port} 已被占用（换个端口或关掉占用的程序）")
            } else if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied {
                // Windows can return WSAEACCES for a conflicting exclusive
                // bind as well as for a reserved or restricted port.
                format!("LAN 监控端口 {port} 无法独占（可能已被占用、保留或受限）：{e}")
            } else {
                format!("LAN 监控启动失败（{bind_addr}）：{e}")
            }
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("LAN 监控启动失败：{e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?;
        let actual_port = local.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::clone(&stop);
        let active = Arc::new(AtomicBool::new(false));
        let active2 = Arc::clone(&active);
        let ip_host = if token.trim().is_empty() { None } else { lan_ipv4() };
        let url = server_url(actual_port, ip_host, &token);
        let token = Arc::new(RwLock::new(token));
        let token2 = Arc::clone(&token);
        let ctrl = Arc::new(ctrl);
        let handle = thread::Builder::new()
            .name("lan-listener".into())
            .spawn(move || accept_loop(listener, ctrl, token2, stop2, active2))
            .map_err(|e| format!("LAN 监控启动失败：{e}"))?;
        Ok(Self {
            handle: Some(handle),
            stop,
            active,
            token,
            ip_host,
            port: actual_port,
            url,
        })
    }

    pub(crate) fn activate(&self) {
        self.active.store(true, Ordering::Release);
    }

    pub(crate) fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub(crate) fn same_bind_scope(&self, token: &str) -> bool {
        self.token.read().unwrap_or_else(|e| e.into_inner()).trim().is_empty()
            == token.trim().is_empty()
    }

    /// Called only after verifying that the socket does not need to be rebound.
    pub(crate) fn replace_token(&mut self, token: String) {
        debug_assert!(self.same_bind_scope(&token));
        self.url = server_url(self.port, self.ip_host, &token);
        *self.token.write().unwrap_or_else(|e| e.into_inner()) = token;
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn stop(&mut self) {
        self.request_stop();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LanServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(windows))]
fn bind_listener(address: SocketAddrV4) -> std::io::Result<TcpListener> {
    TcpListener::bind(address)
}

#[cfg(windows)]
fn bind_listener(address: SocketAddrV4) -> std::io::Result<TcpListener> {
    use std::io;
    use std::os::windows::io::FromRawSocket;
    use std::sync::OnceLock;
    use windows::Win32::Networking::WinSock::{
        bind, listen, setsockopt, AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_TCP, SOCKADDR,
        SOCKADDR_IN, SOCKET_ERROR, SOCK_STREAM, SOL_SOCKET, SOMAXCONN, SO_EXCLUSIVEADDRUSE,
        WSADATA, WSAGetLastError, WSASocketW, WSAStartup, WSA_FLAG_NO_HANDLE_INHERIT,
        WSA_FLAG_OVERLAPPED,
    };

    // Keep a Winsock reference for the process lifetime, independent of when
    // Rust's own network API initializes it.
    static STARTUP: OnceLock<i32> = OnceLock::new();
    let result = *STARTUP.get_or_init(|| {
        let mut data = WSADATA::default();
        // SAFETY: data is valid, writable storage for the Winsock 2.2 result.
        unsafe { WSAStartup(0x0202, &mut data) }
    });
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    let last_error = || {
        // SAFETY: WSAGetLastError retrieves this thread's last Winsock error.
        io::Error::from_raw_os_error(unsafe { WSAGetLastError() }.0)
    };
    // SAFETY: IPv4 TCP with no protocol-info pointer and valid creation flags.
    let socket = unsafe {
        WSASocketW(
            i32::from(AF_INET.0),
            SOCK_STREAM.0,
            IPPROTO_TCP.0,
            None,
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    }
    .map_err(|_| last_error())?;
    // SAFETY: the fresh socket's ownership transfers once to the listener;
    // it will close on all following errors.
    let listener = unsafe { TcpListener::from_raw_socket(socket.0 as _) };
    let raw_address = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: address.port().to_be(),
        sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(address.ip().octets()) } },
        sin_zero: [0; 8],
    };
    // SAFETY: live socket, four-byte Winsock BOOL, and initialized IPv4 address
    // whose size and alignment match the concrete address passed to bind.
    unsafe {
        if setsockopt(socket, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&1i32.to_ne_bytes()))
            == SOCKET_ERROR
            || bind(socket, (&raw_address as *const SOCKADDR_IN).cast::<SOCKADDR>(),
                    std::mem::size_of::<SOCKADDR_IN>() as i32) == SOCKET_ERROR
            || listen(socket, SOMAXCONN as i32) == SOCKET_ERROR
        {
            return Err(last_error());
        }
    }
    Ok(listener)
}

fn server_url(port: u16, ip_host: Option<std::net::IpAddr>, token: &str) -> String {
    let mut url = tauri::Url::parse(&format!("http://127.0.0.1:{port}/"))
        .expect("fixed loopback URL with a u16 port");
    if !token.trim().is_empty() {
        if let Some(ip) = ip_host {
            url.set_ip_host(ip).expect("IPv4 host for an HTTP URL");
        }
    }
    url.into()
}

const MAX_ACTIVE_CONNECTIONS: usize = 16;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// The listener never starts more workers than it can keep track of. The slot
/// returns on every exit path, including an unsuccessful thread spawn.
struct ConnectionSlot(Arc<AtomicUsize>);

impl ConnectionSlot {
    fn acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        active.try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            (count < MAX_ACTIVE_CONNECTIONS).then_some(count + 1)
        }).ok()?;
        Some(Self(Arc::clone(active)))
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

fn accept_loop(
    listener: TcpListener,
    ctrl: Arc<LanControl>,
    token: Arc<RwLock<String>>,
    stop: Arc<AtomicBool>,
    serving: Arc<AtomicBool>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if !serving.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let Some(slot) = ConnectionSlot::acquire(&active) else {
                    // Drop promptly without writing or blocking the listener.
                    continue;
                };
                let ctrl = Arc::clone(&ctrl);
                let token = token.clone();
                let stop = Arc::clone(&stop);
                let _ = thread::Builder::new().name("lan-request".into()).spawn(move || {
                    let _slot = slot;
                    handle_connection(stream, &ctrl, &token, &stop);
                });
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// 最小 HTTP 请求解析（只读到 `\r\n\r\n` + 按 Content-Length 读 body；上限 64KB）。
struct Request {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
    peer_loopback: bool,
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    stream.set_nonblocking(false).ok()?;
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_len: usize = 0;
    loop {
        if let Some(hend) = header_end {
            if buf.len() >= hend + content_len {
                break;
            }
        }
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if remaining.is_zero() {
            return None;
        }
        stream.set_read_timeout(Some(remaining)).ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 65536 {
                    return None;
                }
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hend = pos + 4;
                        header_end = Some(hend);
                        let head_str = String::from_utf8_lossy(&buf[..pos]);
                        for line in head_str.lines().skip(1) {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    let parsed = v.trim().parse::<usize>().ok()?;
                                    if hend.saturating_add(parsed) > 65536 {
                                        return None;
                                    }
                                    content_len = parsed;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Err(_) => return None,
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b.to_string()),
        None => (text.as_str(), String::new()),
    };
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let peer_loopback = stream
        .peer_addr()
        .map(|a| a.ip().is_loopback())
        .unwrap_or(false);
    Some(Request {
        method,
        path,
        query,
        headers,
        body,
        peer_loopback,
    })
}

fn respond(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "OK",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn lan_ipv4() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:65530").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

fn token_of(req: &Request) -> String {
    // 浏览器用转义头支持中文等字符；不再从 URL 取控制令牌。
    for (k, v) in &req.headers {
        if k == "x-token" {
            return v.clone();
        }
        if k == "x-token-encoded" {
            let mut url = tauri::Url::parse("http://localhost/").expect("fixed HTTP URL");
            url.set_query(Some(&format!("token={v}")));
            if let Some((_, value)) = url.query_pairs().find(|(key, _)| key == "token") {
                return value.into_owned();
            };
        }
    }
    String::new()
}

/// 鉴权：读操作本机直连可读、非本机需 Token；写操作一律需 Token
///（未配 Token 时只允许查看）。返回 `None` 表示通过，否则为错误码+说明。
fn authorize(req: &Request, token: &str, write: bool) -> Option<(u16, String)> {
    if token.trim().is_empty() {
        if write {
            return Some((
                403,
                "未配置监控 Token，只允许查看（在设置里配置 Token 后可操作）".to_string(),
            ));
        }
        if !req.peer_loopback {
            return Some((403, "未配置 Token，局域网不可访问".to_string()));
        }
        return None;
    }
    if token_of(req) == token {
        return None;
    }
    if !write && req.peer_loopback {
        // C# 规则：本机读不需要 Token（即使配了 Token）。
        return None;
    }
    Some((401, "Token 不正确".to_string()))
}

fn handle_connection(
    mut stream: TcpStream,
    ctrl: &Arc<LanControl>,
    current_token: &RwLock<String>,
    stop: &AtomicBool,
) {
    if stream.set_write_timeout(Some(REQUEST_TIMEOUT)).is_err() {
        return;
    }
    let Some(req) = read_request(&mut stream) else {
        return;
    };
    if stop.load(Ordering::SeqCst) {
        return;
    }
    // Read after the request arrives, so a connection waiting on bytes
    // cannot retain the credentials from before a hot rotation.
    let token = current_token.read().unwrap_or_else(|e| e.into_inner()).clone();
    let token = token.as_str();
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            // Only a static login/control shell is public; every status, log and
            // command request still passes its existing authorization gate.
            respond(&mut stream, 200, "text/html", status_page());
        }
        ("GET", "/api/status") => {
            if let Some((code, msg)) = authorize(&req, token, false) {
                respond(&mut stream, code, "application/json", &json_err(&msg));
                return;
            }
            let body =
                serde_json::to_string(&ctl_status(ctrl)).unwrap_or_else(|_| "{}".to_string());
            respond(&mut stream, 200, "application/json", &body);
        }
        ("GET", "/api/log") => {
            if let Some((code, msg)) = authorize(&req, token, false) {
                respond(&mut stream, code, "application/json", &json_err(&msg));
                return;
            }
            let limit = req
                .query
                .split('&')
                .find_map(|p| p.strip_prefix("limit="))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50)
                .min(500);
            let logs = ctl_logs(ctrl, limit);
            let body = serde_json::to_string(&logs).unwrap_or_else(|_| "[]".to_string());
            respond(&mut stream, 200, "application/json", &body);
        }
        ("GET", "/api/preview") => {
            if let Some((code, msg)) = authorize(&req, token, false) {
                respond(&mut stream, code, "application/json", &json_err(&msg));
                return;
            }
            match ctl_preview(ctrl) {
                Ok(dto) => {
                    let body = serde_json::to_string(&dto).unwrap_or_else(|_| "{}".to_string());
                    respond(&mut stream, 200, "application/json", &body);
                }
                Err(msg) => respond(&mut stream, 404, "application/json", &json_err(&msg)),
            }
        }
        ("POST", "/api/command") => {
            if let Some((code, msg)) = authorize(&req, token, true) {
                respond(&mut stream, code, "application/json", &json_err(&msg));
                return;
            }
            let action = serde_json::from_str::<serde_json::Value>(&req.body)
                .ok()
                .and_then(|v| v.get("action").and_then(|a| a.as_str()).map(str::to_string))
                .unwrap_or_default();
            let status = match action.as_str() {
                "pause" => ctl_pause(ctrl),
                "resume" => ctl_resume(ctrl),
                "stop" => ctl_stop(ctrl),
                "step" => ctl_step(ctrl),
                "diag" => {
                    match ctl_diag_report(ctrl) {
                        Ok(name) => {
                            let body = serde_json::json!({
                                "ok": true,
                                "message": format!("已生成诊断包：{name}")
                            })
                            .to_string();
                            respond(&mut stream, 200, "application/json", &body);
                        }
                        Err(msg) => respond(&mut stream, 500, "application/json", &json_err(&msg)),
                    }
                    return;
                }
                _ => {
                    respond(
                        &mut stream,
                        400,
                        "application/json",
                        &json_err("action 只能是 pause/resume/stop/step/diag"),
                    );
                    return;
                }
            };
            let body = serde_json::to_string(&status).unwrap_or_else(|_| "{}".to_string());
            respond(&mut stream, 200, "application/json", &body);
        }
        _ => respond(&mut stream, 404, "text/plain", "Not Found"),
    }
}

fn json_err(msg: &str) -> String {
    serde_json::json!({ "error": msg }).to_string()
}

fn status_page() -> &'static str {
    include_str!("lan_status.html")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot_host::BotHost;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn get(port: u16, path: &str, token: Option<&str>) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let header = token.map(|value| format!("X-Token-Encoded: {value}\r\n")).unwrap_or_default();
        let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{header}Connection: close\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let code: u16 = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("").to_string();
        (code, body)
    }

    fn post(port: u16, action: &str, token: Option<&str>) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let header = token.map(|value| format!("X-Token-Encoded: {value}\r\n")).unwrap_or_default();
        let body = format!(r#"{{"action":"{action}"}}"#);
        let req = format!(
            "POST /api/command HTTP/1.1\r\nHost: 127.0.0.1\r\n{header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let code: u16 = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("").to_string();
        (code, body)
    }

    #[test]
    fn exclusive_wildcard_rejects_an_occupied_specific_port() {
        let specific = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = specific.local_addr().unwrap().port();
        assert!(bind_listener(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).is_err());
        drop(specific);
        let wildcard = bind_listener(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).unwrap();
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err());
        drop(wildcard);
    }

    #[test]
    fn connection_slots_are_bounded_and_released() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut slots = Vec::new();
        for _ in 0..MAX_ACTIVE_CONNECTIONS {
            slots.push(ConnectionSlot::acquire(&active).unwrap());
        }
        assert!(ConnectionSlot::acquire(&active).is_none());
        drop(slots.pop());
        slots.push(ConnectionSlot::acquire(&active).unwrap());
        drop(slots);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn lan_status_readable_locally_and_command_needs_token() {
        let host = BotHost::new();
        let mut srv = LanServer::start(host.lan_control(), 0, "secret".to_string())
            .expect("应能起 LAN 服务（端口 0 自动分配）");
        let port = srv.port();
        // 本机读不需要 Token。
        let (code, body) = get(port, "/api/status", None);
        assert_eq!(code, 200, "本机读应放行：{body}");
        assert!(body.contains("running"), "状态 JSON 应含 running：{body}");
        // 操作无 Token → 401。
        let (code, _) = post(port, "pause", None);
        assert_eq!(code, 401);
        // 操作带错 Token → 401；带对 Token → 200（未运行也返回当前状态）。
        let (code, _) = post(port, "pause", Some("wrong"));
        assert_eq!(code, 401);
        let (code, body) = post(port, "pause", Some("secret"));
        assert_eq!(code, 200, "{body}");
        srv.stop();
    }

    #[test]
    fn lan_share_url_is_credential_free_and_header_handles_reserved_characters() {
        let host = BotHost::new();
        let server = LanServer::start(host.lan_control(), 0, " a+b&?# 汉 ".into()).unwrap();
        let url = tauri::Url::parse(server.url()).unwrap();
        assert!(url.query().is_none() && url.fragment().is_none());
        let (_, landing) = get(server.port(), "/", None);
        assert!(landing.contains("监控令牌") && !landing.contains("汉"));
        assert_eq!(post(server.port(), "pause", Some("%20a%2Bb%26%3F%23%20%E6%B1%89%20")).0, 200);
    }

    #[test]
    fn whitespace_token_allows_local_reads_only() {
        let host = BotHost::new();
        let server = LanServer::start(host.lan_control(), 0, "  ".into()).unwrap();
        assert!(tauri::Url::parse(server.url()).unwrap().query().is_none());
        assert_eq!(get(server.port(), "/api/status", None).0, 200);
        assert_eq!(post(server.port(), "pause", None).0, 403);
    }

    #[test]
    fn lan_port_conflict_errors_honestly() {
        let host = BotHost::new();
        let mut srv1 =
            LanServer::start(host.lan_control(), 0, String::new()).expect("第一个应能起");
        let port = srv1.port();
        let err = LanServer::start(host.lan_control(), port, String::new()).unwrap_err();
        assert!(err.contains("已被占用"), "端口占用应明说：{err}");
        srv1.stop();
    }

    #[test]
    fn lan_post_split_across_tcp_writes_reads_full_body() {
        let host = BotHost::new();
        let mut srv = LanServer::start(host.lan_control(), 0, "secret".to_string())
            .expect("应能起 LAN 服务");
        let port = srv.port();
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let body = r#"{"action":"pause"}"#;
        let head = format!(
            "POST /api/command HTTP/1.1\r\nX-Token: secret\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.flush().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        s.write_all(body.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let code: u16 = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        assert_eq!(code, 200, "拆包 POST body 应被完整读取：{out}");
        srv.stop();
    }

    #[test]
    fn lan_landing_shell_contains_step_issue_and_log_sections() {
        let host = BotHost::new();
        let ctrl = host.lan_control();
        let mut srv = LanServer::start(ctrl.clone(), 0, "SecretToken99".to_string())
            .expect("应能起 LAN 服务");
        let (code, html) = get(srv.port(), "/", None);
        assert_eq!(code, 200);
        assert!(html.contains("监控令牌"));
        assert!(html.contains("状态与当前步骤"));
        assert!(html.contains("最近异常"));
        assert!(html.contains("最近日志"));
        assert!(html.contains("fault-hint-wrap"));
        assert!(html.contains("preview-auto"));
        assert!(!html.contains("SecretToken99"));

        let (log_code, log_body) = get(srv.port(), "/api/log?limit=10", None);
        assert_eq!(log_code, 200);
        assert!(log_body.trim_start().starts_with('['));

        let (prev_empty_code, prev_empty_body) = get(srv.port(), "/api/preview", None);
        assert_eq!(prev_empty_code, 404);
        assert!(prev_empty_body.contains("暂无预览帧"));

        let frame = crate::frame_ring::LatestFrame::new(
            vec![255, 255, 255],
            1,
            1,
            false,
            std::time::SystemTime::now(),
        );
        ctrl.frame_ring.lock().unwrap().latest = Some(std::sync::Arc::new(frame));
        let (prev_code, prev_body) = get(srv.port(), "/api/preview", None);
        assert_eq!(prev_code, 200);
        assert!(prev_body.contains("png_base64"));
        srv.stop();
    }
}
