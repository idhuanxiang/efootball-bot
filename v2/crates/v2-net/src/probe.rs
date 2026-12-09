//! 跨平台探测：TCP 建连测速、按方式分发、域名解析。
//!
//! 与 C# `NetworkProbe.TcpLatency` / `Measure` / `ResolveDomain` 同口径：
//! 失败或超时一律返回 -1，永不抛错。

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::icmp::icmp_ping;
use crate::servers::ProbeMethod;
use crate::store::ProbeTarget;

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

/// 目标的测速方式：ICMP 目标走回显、其余走 TCP 建连。
#[must_use]
pub fn target_method(t: &ProbeTarget) -> ProbeMethod {
    if t.use_icmp {
        ProbeMethod::Icmp
    } else {
        ProbeMethod::Tcp(t.port)
    }
}

/// 目标的候选 IP：域名先解析（失败为空）、IP 直接解析。
///
/// O1：原来 `monitor.rs` 与 `bot_host.rs` 各写一份 `measure_target`，
/// 解析 + 逐 IP 测的逻辑一字不差——本函数是唯一实现。
#[must_use]
pub fn target_ips(t: &ProbeTarget) -> Vec<IpAddr> {
    match &t.domain {
        Some(d) => resolve_domain(d),
        None => {
            t.ip.parse::<IpAddr>()
                .map_or_else(|_| Vec::new(), |ip| vec![ip])
        }
    }
}

/// 带 DNS 缓存的 [`target_ips`]（监控 1Hz 轮次用；见 [`DnsCache`]）。
#[must_use]
pub fn target_ips_cached(t: &ProbeTarget, dns: &DnsCache) -> Vec<IpAddr> {
    match &t.domain {
        Some(d) => dns.ips_for(d, resolve_domain),
        None => {
            t.ip.parse::<IpAddr>()
                .map_or_else(|_| Vec::new(), |ip| vec![ip])
        }
    }
}

/// 逐 IP 测、取首个成功值；返回 `(毫秒, 用到的 IP)`，全失败时 `(-1, None)`。
#[must_use]
pub fn measure_first_success(
    ips: &[IpAddr],
    method: ProbeMethod,
    timeout: Duration,
) -> (i32, Option<IpAddr>) {
    for ip in ips {
        let ms = measure(*ip, method, timeout);
        if ms >= 0 {
            return (ms, Some(*ip));
        }
    }
    (-1, None)
}

/// 单目标测速（域名解析 + 逐 IP 取首个成功）：`monitor.rs` 与
/// `bot_host.rs::measure_all` 共用，替代两处重复的 `measure_target`。
#[must_use]
pub fn measure_target_ms(t: &ProbeTarget, timeout: Duration) -> i32 {
    measure_first_success(&target_ips(t), target_method(t), timeout).0
}

/// DNS 解析缓存（O1）：监控每轮 1Hz 都对域名目标调 `resolve_domain`
///（种子表含 5 个域名目标，每轮 5 次解析、每次走共享解析线程池 +
/// 最长等 1.5s；解析结果几乎不变）。按域名缓存结果，默认 TTL 300s——5 个域名目标
/// 的解析从每秒 5 次降到每 300 秒 5 次；空结果也缓存
///（死域名不值得每秒重查）。`Mutex` 保护，监控的并行测速线程共用一把。
pub struct DnsCache {
    ttl: Duration,
    map: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl DnsCache {
    /// 默认 TTL 300s。
    #[must_use]
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            map: Mutex::new(HashMap::new()),
        }
    }

    /// 取缓存的解析结果；未命中/过期时调 `resolve` 解析并缓存后返回。
    pub fn ips_for(&self, domain: &str, resolve: impl FnOnce(&str) -> Vec<IpAddr>) -> Vec<IpAddr> {
        if let Ok(map) = self.map.lock() {
            if let Some((ips, at)) = map.get(domain) {
                if at.elapsed() < self.ttl {
                    return ips.clone();
                }
            }
        }
        let ips = resolve(domain);
        if let Ok(mut map) = self.map.lock() {
            map.insert(domain.to_string(), (ips.clone(), Instant::now()));
        }
        ips
    }
}

impl Default for DnsCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(300))
    }
}

/// DNS 解析的一次结果：成功、失败、超时三态可区分（P2-13）。
/// 旧口径把超时与失败都折成空 vec，日志与调用方无法区分“解析慢”
/// 与“域名不存在”。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsOutcome {
    /// 解析成功（只取 IPv4，最多 6 个）。
    Resolved(Vec<IpAddr>),
    /// 解析已返回，但出错或无 IPv4 地址。
    Failed,
    /// 在 `timeout` 内未等到解析结果。
    TimedOut,
}

impl DnsOutcome {
    /// 兼容旧口径：成功取地址，其余为空。
    #[must_use]
    pub fn into_ips(self) -> Vec<IpAddr> {
        match self {
            Self::Resolved(ips) => ips,
            Self::Failed | Self::TimedOut => Vec::new(),
        }
    }
}

/// 共享 DNS 解析线程池的并行度（P2-20）：解析线程总数恒为该值，
/// 不再每次解析都 `spawn` 一个新线程；单个挂起的解析最多占一个
/// worker，其余域名仍可并行解析。
const DNS_WORKER_COUNT: usize = 4;

struct DnsRequest {
    domain: String,
    reply: std::sync::mpsc::Sender<Vec<IpAddr>>,
    /// 调用方超时后置真：worker 取到已取消的请求时直接跳过，
    /// 不再为一次没人等的解析阻塞。
    cancelled: Arc<AtomicBool>,
}

/// 共享解析线程池的任务通道（`OnceLock` 惰性建池）。
static DNS_RESOLVER: OnceLock<std::sync::mpsc::Sender<DnsRequest>> = OnceLock::new();

fn dns_resolver_sender() -> &'static std::sync::mpsc::Sender<DnsRequest> {
    DNS_RESOLVER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<DnsRequest>();
        // `Receiver` 非 `Sync`：一把锁串行取任务，各 worker 轮流接单。
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..DNS_WORKER_COUNT {
            let rx = Arc::clone(&rx);
            // 建池失败（资源耗尽）时少一个 worker，解析仍可用其余 worker；
            // 线程建不起来是进程级问题，这里不崩。
            let _ = std::thread::Builder::new()
                .name("v2-dns-resolver".to_string())
                .spawn(move || loop {
                    let req = {
                        let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok(req) = req else {
                        return;
                    };
                    if req.cancelled.load(Ordering::SeqCst) {
                        continue;
                    }
                    let mut out = Vec::new();
                    if let Ok(addrs) = (req.domain.as_str(), 0u16).to_socket_addrs() {
                        for addr in addrs {
                            if addr.is_ipv4() && out.len() < 6 {
                                out.push(addr.ip());
                            }
                        }
                    }
                    // 接收端已丢（调用方超时走了）：结果无人要，直接丢弃。
                    let _ = req.reply.send(out);
                });
        }
        tx
    })
}

/// 域名实时解析（只取 IPv4，最多 6 个）；失败返回空。
///
/// N1：`ToSocketAddrs` 没有超时，DNS 挂起时会卡住监控线程（进而拖住
/// `NetMonitor::stop` 的 join 与 `net_measure_all`）。解析跑在共享线程池
/// 里（见 [`resolve_domain_detailed`]），主调方只等 `DNS_TIMEOUT`；
/// 超时返回空（调用方按“解析失败”处理），挂起的解析最多占一个 worker。
#[must_use]
pub fn resolve_domain(domain: &str) -> Vec<IpAddr> {
    resolve_domain_timeout(domain, Duration::from_millis(1500))
}

/// 带显式超时的域名解析（`resolve_domain` 的可测形态），三态结果。
#[must_use]
pub fn resolve_domain_timeout(domain: &str, timeout: Duration) -> Vec<IpAddr> {
    resolve_domain_detailed(domain, timeout).into_ips()
}

/// 带显式超时的域名解析：成功 / 失败 / 超时三态可区分（P2-13），
/// 日志行直接写明是哪一种（P2-13 的“日志里无法区分”即指此处）。
///
/// P2-20：解析跑在共享线程池（`DNS_WORKER_COUNT` 个常驻 worker）里，
/// 不再每次调用都 `spawn`；超时只取消本次等待，worker 取到已取消的
/// 请求直接跳过，持续断网也不会累积解析线程。
#[must_use]
pub fn resolve_domain_detailed(domain: &str, timeout: Duration) -> DnsOutcome {
    // 超时为 0 = 根本不等：直接报超时，不入队（否则热池里的 worker
    // 可能在 `recv_timeout(0)` 求值前就把 localhost 这类快解析跑完，
    // 结果不再确定）。
    if timeout.is_zero() {
        return DnsOutcome::TimedOut;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let req = DnsRequest {
        domain: domain.to_string(),
        reply: tx,
        cancelled: Arc::clone(&cancelled),
    };
    if dns_resolver_sender().send(req).is_err() {
        // 任务通道已关闭（解析线程池全灭）：按解析失败处理。
        eprintln!("[v2-net] DNS 解析失败：{domain}（解析线程池不可用）");
        return DnsOutcome::Failed;
    }
    match rx.recv_timeout(timeout) {
        Ok(ips) => {
            if ips.is_empty() {
                eprintln!("[v2-net] DNS 解析失败：{domain}（无 IPv4 地址或域名不存在）");
                DnsOutcome::Failed
            } else {
                DnsOutcome::Resolved(ips)
            }
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::SeqCst);
            eprintln!("[v2-net] DNS 解析超时（{timeout:?} 未回）：{domain}");
            DnsOutcome::TimedOut
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            eprintln!("[v2-net] DNS 解析失败：{domain}（解析线程已退出）");
            DnsOutcome::Failed
        }
    }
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
    fn resolve_domain_timeout_bounds_a_dead_name() {
        // 不存在的域名：调用必须在超时内返回，不挂起调用方。
        // 注意：不 assert 结果为空——个别环境（通配 DNS/出口代理）会给
        // 任意域名返回地址，空与否不是本测试的性质。
        let start = std::time::Instant::now();
        let ips = resolve_domain_timeout("nonexistent.invalid", Duration::from_millis(1500));
        assert!(ips.len() <= 6);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "解析应在超时内返回，实际 {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn resolve_domain_timeout_zero_returns_empty_fast() {
        // 超时为 0 时立即返回空（不等待解析线程）。
        let start = std::time::Instant::now();
        let ips = resolve_domain_timeout("localhost", Duration::ZERO);
        assert!(ips.is_empty());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn resolve_domain_detailed_localhost_is_resolved() {
        let out = resolve_domain_detailed("localhost", Duration::from_millis(1500));
        match out {
            DnsOutcome::Resolved(ips) => {
                assert!(
                    ips.contains(&IpAddr::from([127, 0, 0, 1])),
                    "应含 127.0.0.1，得到 {ips:?}"
                );
                assert!(ips.len() <= 6);
            }
            other => panic!("localhost 应解析成功，得到 {other:?}"),
        }
    }

    #[test]
    fn resolve_domain_detailed_dead_name_is_failed_or_timed_out() {
        // 不存在的域名：调用必须在超时内返回，不挂起调用方。
        // 注意：不 assert 结果非成功——个别环境（通配 DNS/出口代理）会给
        // 任意域名返回地址（本机环境即如此），成功与否不是本测试的性质；
        // 只 assert 结果是合法三态、成功时地址数合规。
        let start = std::time::Instant::now();
        let out = resolve_domain_detailed("nonexistent.invalid", Duration::from_millis(1500));
        if let DnsOutcome::Resolved(ips) = &out {
            assert!(
                !ips.is_empty() && ips.len() <= 6,
                "成功时地址数应为 1..=6，得到 {ips:?}"
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "解析应在超时内返回，实际 {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn resolve_domain_detailed_zero_timeout_is_timed_out() {
        let start = std::time::Instant::now();
        let out = resolve_domain_detailed("localhost", Duration::ZERO);
        assert_eq!(out, DnsOutcome::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn dns_resolver_threads_stay_bounded() {
        // 预热建池（等一次真实解析走完，4 个 worker 都已起好）。
        let _ = resolve_domain_detailed("localhost", Duration::from_millis(1500));
        std::thread::sleep(Duration::from_millis(100));
        // 50 次立即超时的解析：每次都入队一个会被取消的请求。
        for _ in 0..50 {
            let _ = resolve_domain_detailed("localhost", Duration::ZERO);
        }
        std::thread::sleep(Duration::from_millis(100));
        // 解析线程数恒为池大小，不随调用次数增长（旧实现每次 spawn 一个）。
        let count = dns_resolver_thread_count();
        assert_eq!(
            count, DNS_WORKER_COUNT,
            "解析线程应恒为 {DNS_WORKER_COUNT} 个，实际 {count} 个"
        );
    }

    /// 统计当前进程里名为 `v2-dns-resolver` 的线程数（Linux `/proc` 口径）。
    #[cfg(target_os = "linux")]
    fn dns_resolver_thread_count() -> usize {
        let mut n = 0;
        if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
            for entry in tasks.flatten() {
                if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
                    if comm.trim() == "v2-dns-resolver" {
                        n += 1;
                    }
                }
            }
        }
        n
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

    #[test]
    fn dns_cache_hits_within_ttl_and_misses_after_expiry() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let cache = DnsCache::new(Duration::from_secs(300));
        let resolve = |_d: &str| {
            calls.fetch_add(1, Ordering::SeqCst);
            vec![IpAddr::from([127, 0, 0, 1])]
        };
        let first = cache.ips_for("example.com", resolve);
        let second = cache.ips_for("example.com", resolve);
        assert_eq!(first, second);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "TTL 内第二次应命中缓存，不再解析"
        );
        // TTL=0 时每次都过期：每次调用都重新解析。
        let nocache = DnsCache::new(Duration::ZERO);
        let _ = nocache.ips_for("example.com", resolve);
        let _ = nocache.ips_for("example.com", resolve);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn measure_first_success_picks_first_reachable_ip() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("应能绑定回环端口");
        let port = listener.local_addr().expect("应有本地地址").port();
        let dead = IpAddr::from([127, 0, 0, 2]);
        let live = IpAddr::from([127, 0, 0, 1]);
        let (ms, used) = measure_first_success(
            &[dead, live],
            ProbeMethod::Tcp(port),
            Duration::from_millis(1200),
        );
        assert!(ms >= 0, "第二个 IP 可达，应测出延迟");
        assert_eq!(used, Some(live));
        let (ms, used) =
            measure_first_success(&[dead], ProbeMethod::Tcp(port), Duration::from_millis(500));
        assert_eq!((ms, used), (-1, None));
    }
}
