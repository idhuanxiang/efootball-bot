//! UDP / STUN 抓包解析：从 `rust/net-probe` 原样移入（不要跨 workspace
//! path 依赖 `rust/net-probe`，那个 crate 供 C# 经 C-ABI 调用）。
//!
//! 链路层 Ethernet 14 / VLAN 18 / TUN 4 / RAW 24 / 裸 IPv4 0 → IPv4
//! （仅协议 17=UDP）→ UDP 端口 → STUN（魔数 `0x21 0x12 0xA4 0x42`，
//! Request `0x0001`/`0x0003`、Success `0x0101`，96-bit txid）。零分配。

/// 解析出的 UDP 包（32 字节，`#[repr(C)]`，与 C# `NativeNetProbe` 的封送布局一致）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParsedUdpPacket {
    /// STUN 事务 ID 高 64 位（网络字节序还原）。
    pub stun_txid_hi: u64,
    /// 源 IPv4（网络字节序还原为 u32）。
    pub src_ip: u32,
    /// 目的 IPv4。
    pub dst_ip: u32,
    /// 线上字节数（IP 总长口径换算）。
    pub wire_bytes: i32,
    /// STUN 事务 ID 低 32 位。
    pub stun_txid_lo: u32,
    /// 源端口。
    pub src_port: u16,
    /// 目的端口。
    pub dst_port: u16,
    /// STUN 类型：0=非 STUN，1=Binding Request，2=Binding Success Response。
    pub stun_kind: u8,
    pub _pad: [u8; 3],
}

const _: () = assert!(std::mem::size_of::<ParsedUdpPacket>() == 32);

#[inline]
fn link_header_offset(s: &[u8]) -> Option<usize> {
    // An IPv4 source address can start with bytes that also encode an EtherType.
    if s.len() >= 28 && s[0] >> 4 == 4 && s[9] == 17 {
        let header_len = usize::from(s[0] & 0x0f) * 4;
        let total_len = usize::from(u16::from_be_bytes([s[2], s[3]]));
        if header_len >= 20 && total_len >= header_len + 8 && total_len == s.len() {
            return Some(0);
        }
    }
    if s.len() >= 18 && u16::from_be_bytes([s[12], s[13]]) == 0x8100 {
        return if u16::from_be_bytes([s[16], s[17]]) == 0x0800 {
            Some(18)
        } else {
            None
        };
    }
    if s.len() >= 14 && u16::from_be_bytes([s[12], s[13]]) == 0x0800 {
        return Some(14);
    }
    if s.len() >= 4 && s[0] == 2 {
        return Some(4);
    }
    if s.len() >= 24 && u16::from_be_bytes([s[21], s[22]]) == 0x0800 {
        return Some(24);
    }
    if !s.is_empty() && (s[0] >> 4) == 4 {
        return Some(0);
    }
    None
}

/// 解析一帧抓包数据；非 IPv4/UDP 或过短返回 `None`。零分配。
#[must_use]
pub fn parse_udp_packet(s: &[u8]) -> Option<ParsedUdpPacket> {
    let off = link_header_offset(s)?;
    if s.len() < off + 28 {
        return None;
    }
    if (s[off] >> 4) != 4 {
        return None;
    }
    let ihl = ((s[off] & 0x0F) as usize) * 4;
    if ihl < 20 || s.len() < off + ihl + 8 {
        return None;
    }
    if s[off + 9] != 17 {
        return None;
    }

    let ip_total = u16::from_be_bytes([s[off + 2], s[off + 3]]) as i32;
    let mut payload = ip_total - (ihl as i32) - 8;
    if payload <= 0 {
        payload = 8;
    }

    let u = off + ihl;
    let src_ip = u32::from_be_bytes([s[off + 12], s[off + 13], s[off + 14], s[off + 15]]);
    let dst_ip = u32::from_be_bytes([s[off + 16], s[off + 17], s[off + 18], s[off + 19]]);
    let src_port = u16::from_be_bytes([s[u], s[u + 1]]);
    let dst_port = u16::from_be_bytes([s[u + 2], s[u + 3]]);

    let mut stun_kind = 0u8;
    let mut stun_txid_hi = 0u64;
    let mut stun_txid_lo = 0u32;

    let udp_payload = &s[u + 8..];
    if udp_payload.len() >= 20 && payload >= 20 && udp_payload[4..8] == [0x21, 0x12, 0xA4, 0x42] {
        let msg_type = u16::from_be_bytes([udp_payload[0], udp_payload[1]]);
        if msg_type == 0x0001 || msg_type == 0x0003 {
            stun_kind = 1;
        } else if msg_type == 0x0101 {
            stun_kind = 2;
        }
        if stun_kind != 0 {
            stun_txid_hi = u64::from_be_bytes([
                udp_payload[8],
                udp_payload[9],
                udp_payload[10],
                udp_payload[11],
                udp_payload[12],
                udp_payload[13],
                udp_payload[14],
                udp_payload[15],
            ]);
            stun_txid_lo = u32::from_be_bytes([
                udp_payload[16],
                udp_payload[17],
                udp_payload[18],
                udp_payload[19],
            ]);
        }
    }

    Some(ParsedUdpPacket {
        src_ip,
        dst_ip,
        src_port,
        dst_port,
        wire_bytes: payload + 28,
        stun_kind,
        _pad: [0; 3],
        stun_txid_hi,
        stun_txid_lo,
    })
}

/// 计算间隔序列的平均绝对差抖动（ms），样本不足返回 -1。
#[must_use]
pub fn compute_jitter(gaps: &[i32]) -> i32 {
    if gaps.len() < 2 {
        return -1;
    }
    let mut sum: i64 = 0;
    for w in gaps.windows(2) {
        sum += (w[1] as i64 - w[0] as i64).abs();
    }
    ((sum as f64) / ((gaps.len() - 1) as f64)).round() as i32
}

/// 计算有效样本（>=0）的 P95 延迟（ms），无有效样本返回 -1。
#[must_use]
pub fn compute_p95(samples: &[i32]) -> i32 {
    let mut valid: Vec<i32> = samples.iter().copied().filter(|&v| v >= 0).collect();
    if valid.is_empty() {
        return -1;
    }
    valid.sort_unstable();
    let idx = (((valid.len() as f64) * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(valid.len() - 1);
    valid[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ipv4_udp(src: [u8; 4], dst: [u8; 4], sp: u16, dp: u16, payload: &[u8]) -> Vec<u8> {
        let total_len = (20 + 8 + payload.len()) as u16;
        let mut ip = vec![
            0x45,
            0x00,
            (total_len >> 8) as u8,
            total_len as u8,
            0x00,
            0x01,
            0x00,
            0x00,
            64,
            17,
            0x00,
            0x00,
            src[0],
            src[1],
            src[2],
            src[3],
            dst[0],
            dst[1],
            dst[2],
            dst[3],
        ];
        ip.extend_from_slice(&sp.to_be_bytes());
        ip.extend_from_slice(&dp.to_be_bytes());
        let udp_len = (8 + payload.len()) as u16;
        ip.extend_from_slice(&udp_len.to_be_bytes());
        ip.extend_from_slice(&[0x00, 0x00]);
        ip.extend_from_slice(payload);
        ip
    }

    #[test]
    fn parses_ethernet_ipv4_udp_and_stun() {
        let mut stun = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
        stun.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let ip = build_ipv4_udp([192, 168, 1, 10], [1, 2, 3, 4], 51234, 3478, &stun);
        let mut frame = vec![0u8; 14];
        frame[12] = 0x08;
        frame[13] = 0x00;
        frame.extend_from_slice(&ip);

        let pkt = parse_udp_packet(&frame).expect("should parse ethernet IPv4 UDP");
        assert_eq!(pkt.src_ip, u32::from_be_bytes([192, 168, 1, 10]));
        assert_eq!(pkt.dst_ip, u32::from_be_bytes([1, 2, 3, 4]));
        assert_eq!(pkt.src_port, 51234);
        assert_eq!(pkt.dst_port, 3478);
        assert_eq!(pkt.wire_bytes, 20 + 28);
        assert_eq!(pkt.stun_kind, 1);
        assert_eq!(
            pkt.stun_txid_hi,
            u64::from_be_bytes([1, 2, 3, 4, 5, 6, 7, 8])
        );
        assert_eq!(pkt.stun_txid_lo, u32::from_be_bytes([9, 10, 11, 12]));
    }

    #[test]
    fn parses_vlan_and_raw_tun_and_rejects_tcp() {
        let ip = build_ipv4_udp([10, 0, 0, 2], [8, 8, 8, 8], 5555, 5735, &[0xAA; 12]);
        let mut vlan = vec![0u8; 18];
        vlan[12] = 0x81;
        vlan[13] = 0x00;
        vlan[16] = 0x08;
        vlan[17] = 0x00;
        vlan.extend_from_slice(&ip);
        assert_eq!(parse_udp_packet(&vlan).unwrap().dst_port, 5735);
        assert_eq!(parse_udp_packet(&ip).unwrap().src_port, 5555);

        let mut tcp = ip.clone();
        tcp[9] = 6;
        assert!(parse_udp_packet(&tcp).is_none());
    }

    #[test]
    fn raw_ipv4_with_ether_type_in_source_address() {
        let packet = build_ipv4_udp([8, 0, 1, 2], [10, 0, 0, 2], 5555, 5735, &[0xAA; 12]);
        assert_eq!(parse_udp_packet(&packet).unwrap().src_ip, u32::from_be_bytes([8, 0, 1, 2]));
    }

    #[test]
    fn jitter_and_p95_match_expected() {
        assert_eq!(compute_jitter(&[16, 20, 14, 18]), 5);
        assert_eq!(compute_jitter(&[16]), -1);
        assert_eq!(compute_p95(&[-1, 10, 20, 30, 40, 50]), 50);
        assert_eq!(compute_p95(&[-1, -1]), -1);
    }
}
