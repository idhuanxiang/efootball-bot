//! 跨平台探测：TCP 建连测速、按方式分发、域名解析。
//!
//! 与 C# `NetworkProbe.TcpLatency` / `Measure` / `ResolveDomain` 同口径：
//! 失败或超时一律返回 -1，永不抛错。

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::icmp::icmp_ping;
use crate::servers::ProbeMethod;

/// TCP 建连延迟（毫秒）；失败/超时返回 -1，永不抛错。
#[must_use]
pub fn tcp_latency(ip: IpAddr, port: u16, timeout: Duration) -> i32 {
    let timeout = timeout.max(Duration::from_millis(1));
    let addr = SocketAddr::new(ip, port);
    let start = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => {
            drop(stream);
            i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX)
        }
        Err(_) => -1,
    }
}

/// 统一探测：ICMP 目标走回显、TCP 目标走端口建连；返回毫秒，失败 -1。
#[must_use]
pub fn measure(ip: IpAddr, method: ProbeMethod, timeout: Duration) -> i32 {
    measure_detailed(ip, method, timeout).0
}

/// 与 [`measure`] 相同，另附失败原因（ICMP 在 Linux 上返回 -1 时原因写明平台限制）。
#[must_use]
pub fn measure_detailed(ip: IpAddr, method: ProbeMethod, timeout: Duration) -> (i32, String) {
    match method {
        ProbeMethod::Icmp => match icmp_ping(ip, timeout) {
            Ok(ms) => (
                ms,
                if ms >= 0 {
                    String::new()
                } else {
                    "ICMP 超时或对端无回包".to_string()
                },
            ),
            Err(e) => (-1, e.to_string()),
        },
        ProbeMethod::Tcp(port) => {
            let ms = tcp_latency(ip, port, timeout);
            (
                ms,
                if ms >= 0 {
                    String::new()
                } else {
                    format!("TCP {port} 建连失败或超时")
                },
            )
        }
    }
}

/// 域名实时解析（只取 IPv4，最多 6 个）；失败返回空。
#[must_use]
pub fn resolve_domain(domain: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    if let Ok(addrs) = (domain, 0u16).to_socket_addrs() {
        for addr in addrs {
            if addr.is_ipv4() && out.len() < 6 {
                out.push(addr.ip());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn tcp_loopback_latency_is_non_negative() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("应能绑定回环端口");
        let port = listener.local_addr().expect("应有本地地址").port();
        let ms = tcp_latency(
            IpAddr::from([127, 0, 0, 1]),
            port,
            Duration::from_millis(1200),
        );
        assert!(ms >= 0, "回环 TCP 建连应成功，得到 {ms}");
    }

    #[test]
    fn tcp_refused_returns_minus_one() {
        // 先占一个端口再释放：该端口随后大概率无监听，建连应被拒绝。
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").expect("应能绑定回环端口");
            listener.local_addr().expect("应有本地地址").port()
        };
        let ms = tcp_latency(
            IpAddr::from([127, 0, 0, 1]),
            port,
            Duration::from_millis(500),
        );
        assert_eq!(ms, -1);
    }

    #[test]
    fn resolve_localhost_returns_ipv4() {
        let ips = resolve_domain("localhost");
        assert!(
            ips.contains(&IpAddr::from([127, 0, 0, 1])),
            "localhost 应解析出 127.0.0.1，得到 {ips:?}"
        );
        assert!(ips.len() <= 6);
    }

    #[test]
    #[cfg(not(windows))]
    fn measure_icmp_on_linux_degrades_to_minus_one_with_reason() {
        let (ms, reason) = measure_detailed(
            IpAddr::from([8, 8, 8, 8]),
            ProbeMethod::Icmp,
            Duration::from_millis(1500),
        );
        assert_eq!(ms, -1);
        assert!(
            reason.contains("仅 Windows"),
            "原因应写明平台限制，得到 {reason}"
        );
    }
}
