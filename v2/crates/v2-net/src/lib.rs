//! v2-net：efootball-bot v2 的网络层（M4）。
//!
//! - [`servers`]：种子服务器表（内嵌 `assets/efootball-servers.json`，155 条）；
//! - [`probe`] / [`icmp`]：TCP 建连测速、ICMP 回显（Windows iphlpapi）；
//! - [`store`]：目标表持久化（`data/network/servers.json`，version 3）；
//! - [`monitor`]：1Hz 实时监控（TCP/ICMP + CSV）；
//! - [`snapshot`]：连接快照 / 对局小结 / 评级 / 格数换算；
//! - [`parse`]：UDP / STUN 抓包解析（从 `rust/net-probe` 原样移入）；
//! - [`flows`]：流表、主连接判定、STUN 事务、被动测速、模式判定；
//! - [`capture`]（仅 Windows）：Npcap 抓包（运行时动态加载 `wpcap.dll`）；
//! - [`socket_map`]：UDP 端口 → 进程映射（Windows；Linux 空实现）；
//! - [`game_ping`]：读游戏内 ping（内存读，默认关闭；Linux 空实现）；
//! - [`p2p`]：强制 P2P 防火墙规则（netsh；Linux 空实现）；
//! - [`error`]：手写 `Display` + `Error` 的 [`NetError`]。
//!
//! 风格：std 线程 + 同步 API，不引入 tokio；错误类型手写，不引入
//! thiserror/anyhow；Windows-only 部分用 `cfg(windows)` 模块隔离。

pub mod error;
pub mod flows;
pub mod game_ping;
pub mod icmp;
pub mod monitor;
pub mod p2p;
pub mod parse;
pub mod probe;
pub mod servers;
pub mod snapshot;
pub mod socket_map;
pub mod store;

#[cfg(windows)]
pub mod capture;

#[cfg(windows)]
pub use capture::{PcapCapture, CAPTURE_FILTER, CAPTURE_SNAPLEN, MAX_CAPTURE_DEVICES};

pub use error::NetError;
pub use flows::{
    mode_for, now_ms, Flow, FlowRole, FlowTable, SpeedProbe, SpeedStat, StunTable, FLOW_IDLE_MS,
    PROBE_TIMEOUT_MS, PROBE_WINDOW, RELAY_MIN_PPS, REMOTE_STALE_MS, SERVER_PORTS, SESSION_IDLE_MS,
    SPEED_TEST_PORTS,
};
pub use game_ping::{sample as game_ping_sample, GamePingConfig, PingValueKind};
pub use icmp::icmp_ping;
pub use monitor::{MonitorStats, NetMonitor, MONITOR_SAMPLE_CAP};
pub use p2p::{
    diagnose as p2p_diagnose, disable as p2p_disable, enable as p2p_enable,
    is_enabled as p2p_enabled, tcp_enabled as p2p_tcp_enabled, TCP_PORTS, TCP_RULE_NAME, UDP_PORTS,
    UDP_RULE_NAME,
};
pub use parse::{compute_jitter, compute_p95, parse_udp_packet, ParsedUdpPacket};
pub use probe::{
    measure, measure_detailed, measure_first_success, measure_target_ms, resolve_domain,
    resolve_domain_timeout, target_ips, target_ips_cached, target_method, tcp_latency, DnsCache,
};
pub use servers::{
    infer_method, load_seed_servers, localize_label, ProbeMethod, SeedServer, ServerKind,
    SEED_DOMAINS,
};
pub use snapshot::{bars_from_ms, grade_of, ConnSnapshot, MatchSummary};
pub use socket_map::{
    accelerator_ports, game_pids, game_ports, local_ipv4, process_name_of_pid,
    running_accelerators, ACCELERATOR_PROCESS_NAMES, GAME_PROCESS_NAMES,
};
pub use store::{migrate_targets, ProbeTarget, TargetKind, TargetStore, STORE_VERSION};

/// crate 版本（与 `Cargo.toml` 一致）。
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
