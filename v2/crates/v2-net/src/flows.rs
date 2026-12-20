//! 流表与主连接判定：核心逻辑跨平台，抓包回调只在 Windows 上接
//! （见 [`crate::capture`]，它把 [`crate::parse::ParsedUdpPacket`] 喂给这里）。
//!
//! 与 C# `InGameConnectionMonitor` 的对应部分同口径：
//! - 流按 `remote_ip|remote_port|local_port` 聚合，角色分 Game（游戏进程端口）
//!   与 Relay（加速器隧道端口）；
//! - 主连接：Game 流里 pps 最高者优先，无则 ≥30pps 的 Relay 流；
//! - 换远端即重置统计与曲线（调用方以 [`FlowTable::sample_rates`] 的返回值感知）；
//! - STUN 事务表：96-bit txid → 发出时刻，3 秒过期清理，最近 8 个 RTT 取中位数；
//! - 被动测速：已知服务器 IP 的出包→回包配对，最快 3 台拼成文本。

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::parse::{compute_jitter, ParsedUdpPacket};

/// 一个流超过这个时间没有包 → 不算活跃。
pub const FLOW_IDLE_MS: u64 = 2500;
/// 主连接超过这个时间没有包 → 清空远端，停止探测。
pub const REMOTE_STALE_MS: u64 = 5000;
/// 远端 10 秒无流量视为本场结束。
pub const SESSION_IDLE_MS: u64 = 10_000;
/// 丢包率 = 最近 30 次探测。
pub const PROBE_WINDOW: usize = 30;
/// 单次链路探测超时（ms）。
pub const PROBE_TIMEOUT_MS: u64 = 700;

/// 服务器模式端口（5735 为服务器 UDP 端口，5736 为 TCP 侧）。
pub const SERVER_PORTS: [u16; 2] = [5735, 5736];
/// 匹配前的测速端口（5521/10000/30000 只在「同时连 3 个以上对端」时才算测速）。
pub const SPEED_TEST_PORTS: [u16; 4] = [5521, 10000, 30000, 50000];
/// Relay 流计入主连接候选的最低速率（pps 上下行之和）。
pub const RELAY_MIN_PPS: i64 = 30;
/// STUN 事务过期（ms）。
pub const STUN_TX_TIMEOUT_MS: u64 = 3000;
/// STUN RTT 保留个数（取中位数）。
pub const STUN_RTT_KEEP: usize = 8;

/// 毫秒时间戳（UNIX 纪元，与 C# `TickCount64` 的相对用法等价：只做差值比较）。
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 流的角色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlowRole {
    /// 游戏进程的端口（直连）。
    #[default]
    Game,
    /// 加速器隧道端口。
    Relay,
}

/// 一条 UDP 流（按 `remote_ip|remote_port|local_port` 聚合）。
#[derive(Clone, Debug)]
pub struct Flow {
    pub remote_ip: String,
    pub local_port: u16,
    pub remote_port: u16,
    pub role: FlowRole,
    pub up_pkts: u64,
    pub down_pkts: u64,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub up_pps: i32,
    pub down_pps: i32,
    pub up_kbps: i32,
    pub down_kbps: i32,
    pub last_up_ms: u64,
    pub last_down_ms: u64,
    pub last_inbound_ms: u64,
    /// 对端回包间隔（ms），最多保留 16 个，用于算抖动。
    pub gaps: VecDeque<i32>,
    pub last_gap_ms: i32,
    prev_up_pkts: u64,
    prev_down_pkts: u64,
    prev_up_bytes: u64,
    prev_down_bytes: u64,
}

impl Flow {
    fn new(remote_ip: String, local_port: u16, remote_port: u16, role: FlowRole) -> Self {
        Self {
            remote_ip,
            local_port,
            remote_port,
            role,
            up_pkts: 0,
            down_pkts: 0,
            up_bytes: 0,
            down_bytes: 0,
            up_pps: 0,
            down_pps: 0,
            up_kbps: 0,
            down_kbps: 0,
            last_up_ms: 0,
            last_down_ms: 0,
            last_inbound_ms: 0,
            gaps: VecDeque::new(),
            last_gap_ms: -1,
            prev_up_pkts: 0,
            prev_down_pkts: 0,
            prev_up_bytes: 0,
            prev_down_bytes: 0,
        }
    }

    /// 最后一次有包的时刻（上下行取晚者）。
    #[must_use]
    pub fn last_seen_ms(&self) -> u64 {
        self.last_up_ms.max(self.last_down_ms)
    }

    /// 是否活跃（`now` 距最后包 < [`FLOW_IDLE_MS`]）。
    #[must_use]
    pub fn is_active(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_seen_ms()) < FLOW_IDLE_MS
    }
}

/// STUN 事务表：Binding Request 的 txid → 发出时刻；Success Response 配对算 RTT。
#[derive(Clone, Debug, Default)]
pub struct StunTable {
    pending: HashMap<(u64, u32), u64>,
    rtts: VecDeque<i32>,
    last_cleanup_ms: u64,
}

impl StunTable {
    /// `kind`：1=Binding Request，2=Binding Success Response（见 [`ParsedUdpPacket::stun_kind`]）。
    pub fn record(&mut self, kind: u8, hi: u64, lo: u32, now: u64) {
        if kind == 1 {
            self.pending.insert((hi, lo), now);
            if now.saturating_sub(self.last_cleanup_ms) > 5000 {
                self.last_cleanup_ms = now;
                self.pending
                    .retain(|_, sent| now.saturating_sub(*sent) <= STUN_TX_TIMEOUT_MS);
            }
            return;
        }
        if kind == 2 {
            if let Some(sent) = self.pending.remove(&(hi, lo)) {
                let rtt = now.saturating_sub(sent).min(3000) as i32;
                self.rtts.push_back(rtt);
                while self.rtts.len() > STUN_RTT_KEEP {
                    self.rtts.pop_front();
                }
            }
        }
    }

    /// 最近 8 个 RTT 的中位数；无数据返回 -1。
    #[must_use]
    pub fn median_rtt_ms(&self) -> i32 {
        if self.rtts.is_empty() {
            return -1;
        }
        let mut arr: Vec<i32> = self.rtts.iter().copied().collect();
        arr.sort_unstable();
        arr[arr.len() / 2]
    }

    /// 清空（换远端时调用）。
    pub fn clear(&mut self) {
        self.pending.clear();
        self.rtts.clear();
    }
}

/// 被动测速一条服务器的统计。
#[derive(Clone, Copy, Debug)]
pub struct SpeedStat {
    /// 发出包数。
    pub req: u32,
    /// 回包数。
    pub resp: u32,
    /// 最快 RTT（-1=无回包）。
    pub best: i32,
    /// RTT 总和（求平均用）。
    pub sum: i64,
    /// 计入平均的回包数。
    pub n: u32,
}

impl Default for SpeedStat {
    fn default() -> Self {
        Self {
            req: 0,
            resp: 0,
            best: -1,
            sum: 0,
            n: 0,
        }
    }
}

/// 被动测速：游戏自己向各城市服务器发探测包，把「发出 → 该 IP 的回包」配对，
///
/// 差就是这条路径的往返（最快/平均）。不认协议、不构造包，只认同一 IP 的
/// 出包与回包时间差，所以 Konami 改包格式也不用改代码。
#[derive(Clone, Debug, Default)]
pub struct SpeedProbe {
    known_server_ips: HashSet<String>,
    sent: HashMap<String, u64>,
    stats: HashMap<String, SpeedStat>,
}

impl SpeedProbe {
    /// 设置已知服务器 IP 集合（被动测速与直连基准都用它判「这是不是游戏服的包」）。
    pub fn set_known_server_ips(&mut self, ips: HashSet<String>) {
        self.known_server_ips = ips;
    }

    /// 出包：记发出时刻，请求数 +1。
    pub fn track_send(&mut self, ip: &str, now: u64) {
        if !self.known_server_ips.contains(ip) {
            return;
        }
        self.sent.insert(ip.to_string(), now);
        let st = self.stats.entry(ip.to_string()).or_default();
        st.req += 1;
    }

    /// 回包：与最近一次发出配对，RTT 在 1~1500ms 内才计入。
    pub fn track_reply(&mut self, ip: &str, now: u64) {
        if !self.known_server_ips.contains(ip) {
            return;
        }
        let Some(sent) = self.sent.remove(ip) else {
            return;
        };
        let rtt = now.saturating_sub(sent) as i64;
        if !(1..=1500).contains(&rtt) {
            return;
        }
        let st = self.stats.entry(ip.to_string()).or_default();
        st.resp += 1;
        if st.best < 0 || rtt < i64::from(st.best) {
            st.best = rtt as i32;
        }
        st.sum += rtt;
        st.n += 1;
    }

    /// 被动测速结果 → 一行文本（最快的三台），格式
    /// `城市 最快ms(最快/平均) 回包数/发包数`，两台之间两个空格。
    #[must_use]
    pub fn speed_text(&self, region_lookup: &dyn Fn(&str) -> Option<String>) -> String {
        let mut rows: Vec<(&String, &SpeedStat)> =
            self.stats.iter().filter(|(_, st)| st.resp > 0).collect();
        rows.sort_by_key(|(_, st)| if st.best < 0 { i32::MAX } else { st.best });
        rows.truncate(3);
        let parts: Vec<String> = rows
            .iter()
            .map(|(ip, st)| {
                let city = region_lookup(ip).unwrap_or_else(|| (*ip).clone());
                let avg = if st.n == 0 {
                    -1
                } else {
                    (st.sum as f64 / f64::from(st.n)).round() as i32
                };
                format!(
                    "{city} {}ms({}/{avg}) {}/{}",
                    st.best, st.best, st.resp, st.req
                )
            })
            .collect();
        parts.join("  ")
    }
}

/// 流表 + 主连接 + STUN + 被动测速的聚合状态。
#[derive(Debug, Default)]
pub struct FlowTable {
    flows: HashMap<String, Flow>,
    primary_key: String,
    primary_role: FlowRole,
    peers: u32,
    stun: StunTable,
    speed: SpeedProbe,
    last_cleanup_ms: u64,
}

impl FlowTable {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前主连接（`None` = 尚未锁定远端）。
    #[must_use]
    pub fn primary(&self) -> Option<&Flow> {
        if self.primary_key.is_empty() {
            None
        } else {
            self.flows.get(&self.primary_key)
        }
    }

    /// 主连接远端 `(ip, port)`；未锁定时 `("", 0)`。
    #[must_use]
    pub fn primary_remote(&self) -> (String, u16) {
        match self.primary() {
            Some(f) => (f.remote_ip.clone(), f.remote_port),
            None => (String::new(), 0),
        }
    }

    /// 主连接角色（未锁定时为 Game）。
    #[must_use]
    pub fn primary_role(&self) -> FlowRole {
        self.primary_role
    }

    /// 同时活跃的游戏 UDP 对端数。
    #[must_use]
    pub fn peers(&self) -> u32 {
        self.peers
    }

    /// STUN 中位数 RTT（-1=无数据）。
    #[must_use]
    pub fn stun_rtt_ms(&self) -> i32 {
        self.stun.median_rtt_ms()
    }

    /// 被动测速文本（见 [`SpeedProbe::speed_text`]）。
    #[must_use]
    pub fn speed_text(&self, region_lookup: &dyn Fn(&str) -> Option<String>) -> String {
        self.speed.speed_text(region_lookup)
    }

    /// 设置被动测速的已知服务器 IP 集合。
    pub fn set_known_server_ips(&mut self, ips: HashSet<String>) {
        self.speed.set_known_server_ips(ips);
    }

/// 抓包回调：喂一帧已解析的 UDP 包。
    ///
    /// 方向判定与 C# `OnPacket` 一致：先看哪一端是本机 IP，网卡地址不在
    /// 本机表里（加速器 TAP / NAT）时用「哪一端是游戏端口」判方向；
    /// 本地端口既不在游戏端口也不在加速器端口时丢弃。
    /// `now` 为毫秒时间戳（调用方用 [`now_ms`] 传入，便于测试）。
    pub fn on_packet(
        &mut self,
        pkt: &ParsedUdpPacket,
        local_ips: &HashSet<IpAddr>,
        game_ports: &HashSet<u16>,
        relay_ports: &HashSet<u16>,
        now: u64,
    ) {
        let src = IpAddr::from(pkt.src_ip.to_be_bytes());
        let dst = IpAddr::from(pkt.dst_ip.to_be_bytes());
        let src_local = local_ips.contains(&src);
        let dst_local = local_ips.contains(&dst);
        let (outbound, remote_ip, local_port, remote_port) = if src_local && !dst_local {
            (true, dst, pkt.src_port, pkt.dst_port)
        } else if dst_local && !src_local {
            (false, src, pkt.dst_port, pkt.src_port)
        } else if game_ports.contains(&pkt.src_port) {
            (true, dst, pkt.src_port, pkt.dst_port)
        } else if game_ports.contains(&pkt.dst_port) {
            (false, src, pkt.dst_port, pkt.src_port)
        } else {
            return;
        };
        let remote_ip_str = remote_ip.to_string();
        if remote_ip_str == "0.0.0.0" || remote_ip_str.starts_with("127.") {
            return;
        }
        if matches!(remote_port, 53 | 123 | 5353 | 1900) {
            return;
        }
        let role = if game_ports.contains(&local_port) {
            FlowRole::Game
        } else if relay_ports.contains(&local_port) {
            FlowRole::Relay
        } else {
            return;
        };
        if pkt.stun_kind != 0 {
            self.stun
                .record(pkt.stun_kind, pkt.stun_txid_hi, pkt.stun_txid_lo, now);
        }
        let key = format!("{remote_ip_str}|{remote_port}|{local_port}");
        let flow = self
            .flows
            .entry(key)
            .or_insert_with(|| Flow::new(remote_ip_str.clone(), local_port, remote_port, role));
        if outbound {
            flow.up_pkts += 1;
            flow.up_bytes += u64::from(pkt.wire_bytes.max(0) as u32);
            flow.last_up_ms = now;
            self.speed.track_send(&remote_ip_str, now);
        } else {
            flow.down_pkts += 1;
            flow.down_bytes += u64::from(pkt.wire_bytes.max(0) as u32);
            flow.last_down_ms = now;
            self.speed.track_reply(&remote_ip_str, now);
            // 抖动只看对端回包间隔（游戏 20~60Hz，间隔差就是网络抖动）。
            let prev = flow.last_inbound_ms;
            if prev > 0 {
                let gap = now.saturating_sub(prev).min(1000) as i32;
                if gap > 0 && gap < 500 {
                    flow.gaps.push_back(gap);
                    while flow.gaps.len() > 16 {
                        flow.gaps.pop_front();
                    }
                    flow.last_gap_ms = gap;
                }
            }
            flow.last_inbound_ms = now;
        }
    }

    /// 算每秒速率 + 抖动，挑主连接（游戏端口内的活跃流里包最多的一条）。
    /// 返回 `true` 表示主连接换了远端——调用方应随之重置统计与曲线
    /// （C# `SampleFlows` 里换对手时清空探测窗口、曲线与 STUN 表）。
    /// `elapsed_ms` 为距上次采样的毫秒数。
    pub fn sample_rates(&mut self, elapsed_ms: u64, now: u64) -> bool {
        let sec = (elapsed_ms as f64 / 1000.0).max(0.2);
        let mut best: Option<String> = None;
        let mut best_game: Option<String> = None;
        let mut best_score: i64 = -1;
        let mut best_game_score: i64 = -1;
        let mut peers: u32 = 0;

        for (key, f) in self.flows.iter_mut() {
            let up = f.up_pkts;
            let down = f.down_pkts;
            let up_b = f.up_bytes;
            let down_b = f.down_bytes;
            f.up_pps = ((up.saturating_sub(f.prev_up_pkts)) as f64 / sec).max(0.0) as i32;
            f.down_pps = ((down.saturating_sub(f.prev_down_pkts)) as f64 / sec).max(0.0) as i32;
            f.up_kbps = ((up_b.saturating_sub(f.prev_up_bytes)) as f64 * 8.0 / 1000.0 / sec)
                .max(0.0) as i32;
            f.down_kbps = ((down_b.saturating_sub(f.prev_down_bytes)) as f64 * 8.0 / 1000.0 / sec)
                .max(0.0) as i32;
            f.prev_up_pkts = up;
            f.prev_down_pkts = down;
            f.prev_up_bytes = up_b;
            f.prev_down_bytes = down_b;

            if !f.is_active(now) || f.up_pkts == 0 {
                continue;
            }
            let score = i64::from(f.up_pps) + i64::from(f.down_pps);
            if f.role == FlowRole::Game {
                peers += 1;
                if best_game.is_none() || score > best_game_score {
                    best_game = Some(key.clone());
                    best_game_score = score;
                }
            } else {
                // 隧道流：只有「对局量级」的才算（加速器的控制/心跳流只有几 pps）。
                if score < RELAY_MIN_PPS {
                    continue;
                }
                peers += 1;
                if best.is_none() || score > best_score {
                    best = Some(key.clone());
                    best_score = score;
                }
            }
        }
        // 直连的游戏流优先；没有直连流 → 用加速隧道。
        if let Some(g) = best_game {
            best = Some(g);
        }
        // 长时间没有活跃流：每 30s 清掉超过 60s 未活跃的流，避免越积越多。
        if now.saturating_sub(self.last_cleanup_ms) >= 30_000 {
            self.last_cleanup_ms = now;
            self.flows
                .retain(|_, f| now.saturating_sub(f.last_seen_ms()) <= 60_000);
        }
        self.peers = peers;
        let Some(key) = best else {
            if !self.primary_key.is_empty()
                && self.flows.get(&self.primary_key).is_none_or(|flow| {
                    now.saturating_sub(flow.last_seen_ms()) >= REMOTE_STALE_MS
                })
            {
                self.primary_key.clear();
                self.primary_role = FlowRole::default();
                self.stun.clear();
                return true;
            }
            return false;
        };
        if key != self.primary_key {
            let role = self.flows.get(&key).map_or(FlowRole::Game, |f| f.role);
            self.primary_key = key;
            self.primary_role = role;
            self.stun.clear();
            return true;
        }
        false
    }

    /// 某条流的抖动：回包间隔序列的平均绝对差，样本不足 4 个返回 -1。
    #[must_use]
    pub fn jitter_of(flow: &Flow) -> i32 {
        if flow.gaps.len() < 4 {
            return -1;
        }
        let gaps: Vec<i32> = flow.gaps.iter().copied().collect();
        compute_jitter(&gaps)
    }
}

/// 按「端口 + 已知服务器 IP + 是否经加速器」判对战模式（与 C# `ModeFor` 一致）。
///
/// - 端口 0 → `—`；Relay 流 → `加速隧道`；
/// - 5735/5736 → `服务器`；5521/10000/30000/50000 且对端 ≥3 → `测速中`；
/// - 其余按地区：`region` 能查到且不含「附近」→ `服务器`，否则 `P2P`；
/// - 有加速器在跑且不是测速中时后缀 `（经加速）`。
#[must_use]
pub fn mode_for(
    _ip: &str,
    port: u16,
    peers: u32,
    accel: bool,
    role: FlowRole,
    region: Option<&str>,
) -> String {
    if port == 0 {
        return "—".to_string();
    }
    if role == FlowRole::Relay {
        return "加速隧道".to_string();
    }
    let base: &str = if SERVER_PORTS.contains(&port) {
        "服务器"
    } else if SPEED_TEST_PORTS.contains(&port) && peers >= 3 {
        "测速中"
    } else if let Some(r) = region {
        if r.contains("附近") {
            "P2P"
        } else {
            "服务器"
        }
    } else {
        "P2P"
    };
    if accel && base != "测速中" {
        format!("{base}（经加速）")
    } else {
        base.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_udp_packet;

    fn build_frame(src: [u8; 4], dst: [u8; 4], sp: u16, dp: u16) -> Vec<u8> {
        let mut ip = vec![
            0x45, 0x00, 0x00, 0x1c, 0x00, 0x01, 0x00, 0x00, 64, 17, 0x00, 0x00, src[0], src[1],
            src[2], src[3], dst[0], dst[1], dst[2], dst[3],
        ];
        ip.extend_from_slice(&sp.to_be_bytes());
        ip.extend_from_slice(&dp.to_be_bytes());
        ip.extend_from_slice(&8u16.to_be_bytes());
        ip.extend_from_slice(&[0x00, 0x00]);
        let mut frame = vec![0u8; 14];
        frame[12] = 0x08;
        frame[13] = 0x00;
        frame.extend_from_slice(&ip);
        frame
    }

    #[test]
    fn primary_prefers_game_flow_over_relay() {
        let mut table = FlowTable::new();
        let local: HashSet<IpAddr> = [IpAddr::from([192, 168, 1, 10])].into();
        let game_ports: HashSet<u16> = [40000].into();
        let relay_ports: HashSet<u16> = [50000].into();
        // Relay 流：高 pps；Game 流：低 pps——主连接仍应选 Game 流。
        for i in 0..40 {
            let f = build_frame([10, 0, 0, 1], [192, 168, 1, 10], 50000, 50000);
            let pkt = parse_udp_packet(&f).unwrap();
            table.on_packet(&pkt, &local, &game_ports, &relay_ports, 1000 + i * 20);
            let f = build_frame([192, 168, 1, 10], [10, 0, 0, 1], 50000, 50000);
            let pkt = parse_udp_packet(&f).unwrap();
            table.on_packet(&pkt, &local, &game_ports, &relay_ports, 1000 + i * 20);
        }
        for i in 0..5 {
            let f = build_frame([10, 0, 0, 2], [192, 168, 1, 10], 5735, 40000);
            let pkt = parse_udp_packet(&f).unwrap();
            table.on_packet(&pkt, &local, &game_ports, &relay_ports, 1000 + i * 20);
            let f = build_frame([192, 168, 1, 10], [10, 0, 0, 2], 40000, 5735);
            let pkt = parse_udp_packet(&f).unwrap();
            table.on_packet(&pkt, &local, &game_ports, &relay_ports, 1000 + i * 20);
        }
        let changed = table.sample_rates(1000, 2000);
        assert!(changed, "首轮应锁定主连接");
        let (ip, port) = table.primary_remote();
        assert_eq!(ip, "10.0.0.2");
        assert_eq!(port, 5735);
        assert_eq!(table.primary_role(), FlowRole::Game);
        assert!(table.sample_rates(REMOTE_STALE_MS, 2000 + REMOTE_STALE_MS));
        assert!(table.primary().is_none());
        assert!(!table.sample_rates(1000, 3000 + REMOTE_STALE_MS));
    }

    #[test]
    fn stun_table_pairs_request_and_response() {
        let mut stun = StunTable::default();
        stun.record(1, 0x0102_0304_0506_0708, 0x090a_0b0c, 1000);
        stun.record(1, 0x1111_2222_3333_4444, 0x5555_6666, 1100);
        assert_eq!(stun.median_rtt_ms(), -1);
        stun.record(2, 0x0102_0304_0506_0708, 0x090a_0b0c, 1042);
        assert_eq!(stun.median_rtt_ms(), 42);
        // 过期清理：3 秒前的未配对事务在下次 Request 时被清掉。
        stun.record(1, 0x9999_8888_7777_6666, 0x1111_2222, 10_000);
        assert_eq!(stun.median_rtt_ms(), 42);
    }

    #[test]
    fn speed_probe_pairs_and_formats_top3() {
        let mut probe = SpeedProbe::default();
        probe.set_known_server_ips(["1.1.1.1".to_string(), "2.2.2.2".to_string()].into());
        probe.track_send("1.1.1.1", 1000);
        probe.track_reply("1.1.1.1", 1040);
        probe.track_send("1.1.1.1", 2000);
        probe.track_reply("1.1.1.1", 2050);
        probe.track_send("2.2.2.2", 1000);
        probe.track_reply("2.2.2.2", 1030);
        probe.track_send("9.9.9.9", 1000); // 不在已知集合里，不计入
        let text = probe.speed_text(&|ip| {
            if ip == "1.1.1.1" {
                Some("东京".to_string())
            } else {
                None
            }
        });
        assert!(text.contains("东京 40ms(40/45) 2/2"), "得到 {text}");
        assert!(text.contains("2.2.2.2 30ms(30/30) 1/1"), "得到 {text}");
    }

    #[test]
    fn mode_for_matches_csharp() {
        assert_eq!(mode_for("1.1.1.1", 0, 0, false, FlowRole::Game, None), "—");
        assert_eq!(
            mode_for("1.1.1.1", 5735, 1, false, FlowRole::Relay, None),
            "加速隧道"
        );
        assert_eq!(
            mode_for("1.1.1.1", 5735, 1, false, FlowRole::Game, None),
            "服务器"
        );
        assert_eq!(
            mode_for("1.1.1.1", 5521, 3, false, FlowRole::Game, None),
            "测速中"
        );
        assert_eq!(
            mode_for("1.1.1.1", 5521, 2, false, FlowRole::Game, None),
            "P2P"
        );
        assert_eq!(
            mode_for(
                "1.1.1.1",
                40000,
                1,
                false,
                FlowRole::Game,
                Some("日本 · 东京")
            ),
            "服务器"
        );
        assert_eq!(
            mode_for(
                "1.1.1.1",
                40000,
                1,
                false,
                FlowRole::Game,
                Some("日本 · 东京（附近）")
            ),
            "P2P"
        );
        assert_eq!(
            mode_for("1.1.1.1", 5735, 1, true, FlowRole::Game, None),
            "服务器（经加速）"
        );
        assert_eq!(
            mode_for("1.1.1.1", 5521, 3, true, FlowRole::Game, None),
            "测速中"
        );
    }

    #[test]
    fn tick_cleans_stale_flows_without_modulo_gate() {
        let mut table = FlowTable::new();
        let pkt = ParsedUdpPacket {
            src_ip: u32::from_be_bytes([192, 168, 1, 10]),
            dst_ip: u32::from_be_bytes([203, 0, 113, 5]),
            src_port: 50000,
            dst_port: 5735,
            wire_bytes: 120,
            stun_kind: 0,
            stun_txid_hi: 0,
            stun_txid_lo: 0,
            _pad: [0; 3],
        };
        let local_ips = HashSet::from([IpAddr::from([192, 168, 1, 10])]);
        let game_ports = HashSet::from([50000]);
        let relay_ports = HashSet::new();
        table.on_packet(&pkt, &local_ips, &game_ports, &relay_ports, 10_007);
        assert_eq!(table.flows.len(), 1);
        let _ = table.sample_rates(1000, 30_007);
        assert_eq!(table.flows.len(), 1, "not yet older than 60s");
        let _ = table.sample_rates(1000, 71_013);
        assert!(table.flows.is_empty(), "stale flow evicted even when now % 30 != 0");
    }
}
