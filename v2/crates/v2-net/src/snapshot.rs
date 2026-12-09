//! 连接快照与对局小结：与 C# `ConnSnapshot` / `MatchSummary` 1:1。
//!
//! 口径：延迟类字段 `-1` 表示未知；`loss_pct: f64` 用 `-1.0` 表示不可测；
//! `est_bars` / `bars_estimate` 用 `-1.0` 表示未算出。

use serde::Serialize;

/// 游戏内连接监控的一次快照（每秒刷新），字段名 snake_case。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ConnSnapshot {
    /// 等待比赛 / 监控中 / 数据停止 / 未启动。
    pub state: String,
    /// -1=未知。
    pub delay_ms: i32,
    /// -1.0 = 不可测（对端不回 ICMP）。
    pub loss_pct: f64,
    /// `ip:port`，未知时 `—`。
    pub remote: String,
    /// 中文地区或「未知区域」。
    pub region: String,
    pub min_ms: i32,
    pub avg_ms: i32,
    pub max_ms: i32,
    /// 最近 60 个探测值（-1=失败）。
    pub curve: Vec<i32>,
    /// 服务器 / P2P / 加速中继 / 测速中。
    pub mode: String,
    /// 对端回包间隔抖动（抓包实测，与 ICMP 无关）。
    pub jitter_ms: i32,
    pub up_pps: u32,
    pub down_pps: u32,
    pub up_kbps: u32,
    pub down_kbps: u32,
    /// 同时活跃的游戏 UDP 对端数。
    pub peers: u32,
    /// 归属/口径提示（加速器、未锁定进程、对端不回 ICMP…）。
    pub note: String,
    /// STUN 事务往返（游戏自己路径上的实测 RTT，拿得到才显示）。
    pub stun_rtt_ms: i32,
    /// true = 对局流量走加速隧道（那么「延迟」只是你到节点的这一段）。
    pub via_relay: bool,
    /// 直连基准：到对局地域服务器的实测 RTT（不开加速时的口径）。
    pub server_rtt_ms: i32,
    /// 该地域的中文名。
    pub server_label: String,
    /// 由 ServerRttMs 换算的图表格数（1~5）。
    pub est_bars: f64,
    /// 游戏内延迟读取状态（未启用/未定位偏移/游戏内 42ms…）。
    pub ping_status: String,
    /// 服务器局：TCP 探测（xjbt 的 tcping 口径）。
    pub tcping_ms: i32,
    /// 最近 30 秒的双向探测史：`.`=上下行都有 `_`=只收到 `X`=只发出。
    pub direction: String,
    /// 由实测延迟估算的天线格数。
    pub bars_estimate: f64,
    /// 游戏自己测速包算出的各城市 RTT（`东京 42ms(38/46) 12/12`）。
    pub speed_tests: String,
    /// 这个延迟是哪来的：游戏内 / tcping / STUN / 链路ICMP。
    pub delay_source: String,
}

impl Default for ConnSnapshot {
    fn default() -> Self {
        Self {
            state: String::new(),
            delay_ms: -1,
            loss_pct: -1.0,
            remote: String::new(),
            region: String::new(),
            min_ms: -1,
            avg_ms: -1,
            max_ms: -1,
            curve: Vec::new(),
            mode: String::new(),
            jitter_ms: -1,
            up_pps: 0,
            down_pps: 0,
            up_kbps: 0,
            down_kbps: 0,
            peers: 0,
            note: String::new(),
            stun_rtt_ms: -1,
            via_relay: false,
            server_rtt_ms: -1,
            server_label: String::new(),
            est_bars: -1.0,
            ping_status: String::new(),
            tcping_ms: -1,
            direction: String::new(),
            bars_estimate: -1.0,
            speed_tests: String::new(),
            delay_source: String::new(),
        }
    }
}

/// 一场对局结束时的网络小结（比赛收尾/停止监控时产出）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct MatchSummary {
    /// 开场时间（`HH:mm`）。
    pub started_at: String,
    pub mode: String,
    /// `ip:port`。
    pub remote: String,
    pub region: String,
    pub min_ms: i32,
    pub avg_ms: i32,
    pub max_ms: i32,
    pub p95_ms: i32,
    pub jitter_ms: i32,
    pub loss_pct: f64,
    /// 探测样本数。
    pub samples: usize,
    /// 对局时长（秒）。
    pub duration_sec: u64,
    pub grade: String,
    /// 本场每一次探测的延迟（ms，-1=失败）。
    pub curve: Vec<i32>,
    /// 直连基准 RTT（-1=未测）。
    pub server_rtt_ms: i32,
    /// 由 ServerRttMs 换算的格数（-1=未算出）。
    pub est_bars: f64,
    /// 本场 tcping 均值（-1=未测）。
    pub tcping_ms: i32,
}

impl MatchSummary {
    /// 与 C# `MatchSummary.Line` 同格式的一行小结。
    #[must_use]
    pub fn line(&self) -> String {
        let mut s = format!(
            "{} {} {} {} · 延迟 {}/{}/{}ms",
            self.started_at,
            self.mode,
            self.remote,
            self.region,
            self.min_ms,
            self.avg_ms,
            self.max_ms
        );
        if self.p95_ms > 0 {
            s.push_str(&format!(" · P95 {}ms", self.p95_ms));
        }
        if self.jitter_ms >= 0 {
            s.push_str(&format!(" · 抖动 {}ms", self.jitter_ms));
        }
        if self.loss_pct >= 0.0 {
            s.push_str(&format!(" · 丢包 {:.1}%", self.loss_pct));
        } else {
            s.push_str(" · 丢包 —");
        }
        s.push_str(&format!(
            " · {} 样本/{}s · {}",
            self.samples, self.duration_sec, self.grade
        ));
        s
    }
}

/// 一句话评级：先看丢包，再看平均延迟，最后看抖动（与 C# `GradeOf` 一致）。
///
/// - `ok == 0` → `无有效样本`；`avg_ms < 0` → `无延迟数据`；
/// - 丢包 ≥10% → `很差（严重丢包）`；≥3% → `较差（有丢包）`；
/// - 抖动 ≥40 → `抖动大`；
/// - avg≤60 且 jitter≤10 → `优秀`；≤90/18 → `良好`；≤130 → `一般`；其余 → `较差`。
#[must_use]
pub fn grade_of(avg_ms: i32, jitter_ms: i32, loss_pct: f64, ok: u32) -> &'static str {
    if ok == 0 {
        return "无有效样本";
    }
    if loss_pct >= 10.0 {
        return "很差（严重丢包）";
    }
    if avg_ms < 0 {
        return "无延迟数据";
    }
    if loss_pct >= 3.0 {
        return "较差（有丢包）";
    }
    if jitter_ms >= 40 {
        return "抖动大";
    }
    if avg_ms <= 60 && jitter_ms <= 10 {
        return "优秀";
    }
    if avg_ms <= 90 && jitter_ms <= 18 {
        return "良好";
    }
    if avg_ms <= 130 {
        return "一般";
    }
    "较差"
}

/// 延迟 → 图表格数（与 C# `BarsFromMs` 一致；`ms < 0` → -1）。
#[must_use]
pub fn bars_from_ms(ms: i32) -> f64 {
    if ms < 0 {
        return -1.0;
    }
    match ms {
        0..=25 => 5.0,
        26..=40 => 4.8,
        41..=55 => 4.5,
        56..=70 => 4.0,
        71..=90 => 3.5,
        91..=110 => 3.0,
        111..=150 => 2.0,
        151..=220 => 1.5,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_snapshot_is_all_unknown_or_empty() {
        let s = ConnSnapshot::default();
        assert_eq!(s.delay_ms, -1);
        assert_eq!(s.loss_pct, -1.0);
        assert_eq!(s.min_ms, -1);
        assert_eq!(s.avg_ms, -1);
        assert_eq!(s.max_ms, -1);
        assert_eq!(s.jitter_ms, -1);
        assert_eq!(s.stun_rtt_ms, -1);
        assert_eq!(s.server_rtt_ms, -1);
        assert_eq!(s.tcping_ms, -1);
        assert_eq!(s.est_bars, -1.0);
        assert_eq!(s.bars_estimate, -1.0);
        assert!(s.state.is_empty());
        assert!(s.remote.is_empty());
        assert!(s.region.is_empty());
        assert!(s.mode.is_empty());
        assert!(s.note.is_empty());
        assert!(s.server_label.is_empty());
        assert!(s.ping_status.is_empty());
        assert!(s.direction.is_empty());
        assert!(s.speed_tests.is_empty());
        assert!(s.delay_source.is_empty());
        assert!(s.curve.is_empty());
        assert!(!s.via_relay);
        assert_eq!(s.up_pps, 0);
        assert_eq!(s.peers, 0);
    }

    #[test]
    fn bars_from_ms_segments_match_csharp() {
        assert_eq!(bars_from_ms(-1), -1.0);
        assert_eq!(bars_from_ms(0), 5.0);
        assert_eq!(bars_from_ms(25), 5.0);
        assert_eq!(bars_from_ms(26), 4.8);
        assert_eq!(bars_from_ms(40), 4.8);
        assert_eq!(bars_from_ms(41), 4.5);
        assert_eq!(bars_from_ms(55), 4.5);
        assert_eq!(bars_from_ms(56), 4.0);
        assert_eq!(bars_from_ms(70), 4.0);
        assert_eq!(bars_from_ms(71), 3.5);
        assert_eq!(bars_from_ms(90), 3.5);
        assert_eq!(bars_from_ms(91), 3.0);
        assert_eq!(bars_from_ms(110), 3.0);
        assert_eq!(bars_from_ms(111), 2.0);
        assert_eq!(bars_from_ms(150), 2.0);
        assert_eq!(bars_from_ms(151), 1.5);
        assert_eq!(bars_from_ms(220), 1.5);
        assert_eq!(bars_from_ms(221), 1.0);
        assert_eq!(bars_from_ms(9999), 1.0);
    }

    #[test]
    fn grade_of_matches_csharp() {
        assert_eq!(grade_of(50, 5, 0.0, 0), "无有效样本");
        assert_eq!(grade_of(50, 5, 12.0, 10), "很差（严重丢包）");
        assert_eq!(grade_of(50, 5, 10.0, 10), "很差（严重丢包）");
        assert_eq!(grade_of(-1, 5, 0.0, 10), "无延迟数据");
        assert_eq!(grade_of(50, 5, 5.0, 10), "较差（有丢包）");
        assert_eq!(grade_of(50, 5, 3.0, 10), "较差（有丢包）");
        assert_eq!(grade_of(50, 45, 0.0, 10), "抖动大");
        assert_eq!(grade_of(50, 40, 0.0, 10), "抖动大");
        assert_eq!(grade_of(60, 10, 0.0, 10), "优秀");
        assert_eq!(grade_of(61, 10, 0.0, 10), "良好");
        assert_eq!(grade_of(90, 18, 0.0, 10), "良好");
        assert_eq!(grade_of(91, 18, 0.0, 10), "一般");
        assert_eq!(grade_of(130, 0, 0.0, 10), "一般");
        assert_eq!(grade_of(131, 0, 0.0, 10), "较差");
    }
}
