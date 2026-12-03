//! 实时监控：对勾选 `monitor` 的目标每秒测一次（TCP/ICMP），记录丢包率与
//! 最近样本环形缓冲，可写 CSV。与 C# `NetworkProbe` 的监控部分同口径。
//!
//! - 样本上限 180（含 -1）；`Avg` 为保留 1 位小数的滚动平均；
//! - CSV 追加写 `data/network/monitor.csv`，列与 C# 相同：
//!   `时间、label、ip、ms`（首列为 `yyyy-MM-dd HH:mm:ss`，次列为 `HH:mm:ss`）；
//! - 内部 std 线程 1Hz 循环 + `Arc<Mutex<…>>` 最新快照 + `AtomicBool` 停止位；
//! - 域名目标每轮先解析，逐 IP 测，取首个成功值并回填 IP。

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[cfg(not(windows))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::probe::{measure, resolve_domain};
use crate::servers::ProbeMethod;
use crate::snapshot::ConnSnapshot;
use crate::store::ProbeTarget;

/// 样本环形缓冲上限（与 C# `MonitorStats.Samples` 一致）。
pub const MONITOR_SAMPLE_CAP: usize = 180;

/// 单个目标的实时监控统计。
#[derive(Clone, Debug)]
pub struct MonitorStats {
    /// 最近一次延迟（-1=失败）。
    pub current: i32,
    /// 最近样本（含 -1），上限 180。
    pub samples: VecDeque<i32>,
    pub ok: u32,
    pub fail: u32,
    pub min_ms: i32,
    pub max_ms: i32,
    /// 滚动平均（保留 1 位小数），无成功样本时 -1。
    pub avg_ms: f64,
}

impl Default for MonitorStats {
    fn default() -> Self {
        Self {
            current: -1,
            samples: VecDeque::new(),
            ok: 0,
            fail: 0,
            min_ms: -1,
            max_ms: -1,
            avg_ms: -1.0,
        }
    }
}

impl MonitorStats {
    /// 丢包率（%）；无样本时 0。
    #[must_use]
    pub fn loss_pct(&self) -> f64 {
        let total = self.ok + self.fail;
        if total == 0 {
            0.0
        } else {
            100.0 * f64::from(self.fail) / f64::from(total)
        }
    }

    /// 记一次测量结果（与 C# `Record` 同口径）。
    fn record(&mut self, ms: i32) {
        self.current = ms;
        self.samples.push_back(ms);
        while self.samples.len() > MONITOR_SAMPLE_CAP {
            self.samples.pop_front();
        }
        if ms >= 0 {
            self.ok += 1;
            self.min_ms = if self.min_ms < 0 {
                ms
            } else {
                self.min_ms.min(ms)
            };
            self.max_ms = self.max_ms.max(ms);
            self.avg_ms = if self.ok == 1 {
                f64::from(ms)
            } else {
                ((self.avg_ms * f64::from(self.ok - 1) + f64::from(ms)) / f64::from(self.ok) * 10.0)
                    .round()
                    / 10.0
            };
        } else {
            self.fail += 1;
        }
    }
}

struct Shared {
    stats: HashMap<u32, MonitorStats>,
    latest: ConnSnapshot,
}

/// 实时监控器：`start(targets, csv)` / `stop()` / `latest_snapshot()` / `stats_for(id)`。
pub struct NetMonitor {
    data_dir: PathBuf,
    shared: Arc<Mutex<Shared>>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl NetMonitor {
    /// 新建监控器；CSV 与快照都以 `data_dir` 为根（`data/network/monitor.csv`）。
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            shared: Arc::new(Mutex::new(Shared {
                stats: HashMap::new(),
                latest: ConnSnapshot::default(),
            })),
            stop_flag: Arc::new(AtomicBool::new(false)),
            handle: None,
        }
    }

    /// 是否正在监控。
    #[must_use]
    pub fn monitoring(&self) -> bool {
        self.handle.is_some()
    }

    /// 启动实时监控（对勾选目标每秒测一次）。已在监控时直接返回（与 C# 一致）。
    /// `csv=true` 时把每秒结果追加写 `data/network/monitor.csv`。
    pub fn start(&mut self, targets: Vec<ProbeTarget>, csv: bool) {
        if self.handle.is_some() {
            return;
        }
        let monitored: Vec<ProbeTarget> = targets.into_iter().filter(|t| t.monitor).collect();
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            shared.stats.clear();
            for t in &monitored {
                shared.stats.insert(t.id, MonitorStats::default());
            }
            shared.latest = ConnSnapshot::default();
            shared.latest.state = "监控中".to_string();
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let shared = Arc::clone(&self.shared);
        let stop_flag = Arc::clone(&self.stop_flag);
        let csv_path = self.data_dir.join("network").join("monitor.csv");
        self.handle = Some(thread::spawn(move || {
            let mut csv_file: Option<File> = None;
            if csv {
                if let Some(parent) = csv_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(mut f) = File::options().append(true).create(true).open(&csv_path) {
                    let (date, _) = local_now_strings();
                    let _ = writeln!(f, "{date},time,label,ip,ms");
                    csv_file = Some(f);
                }
            }
            while !stop_flag.load(Ordering::SeqCst) {
                let round = monitored.clone();
                if round.is_empty() {
                    sleep_checked(&stop_flag, Duration::from_secs(1));
                    continue;
                }
                // 每轮并行测全部目标（C# 用 Task.WhenAll；这里用作用域线程）。
                let results: Vec<(u32, String, String, i32)> = thread::scope(|s| {
                    let mut handles = Vec::with_capacity(round.len());
                    for t in &round {
                        handles.push(s.spawn(|| measure_target(t)));
                    }
                    handles
                        .into_iter()
                        .enumerate()
                        .map(|(i, h)| {
                            h.join().unwrap_or_else(|_| {
                                let t = &round[i];
                                (t.id, t.label.clone(), t.ip.clone(), -1)
                            })
                        })
                        .collect()
                });
                let (date, time) = local_now_strings();
                {
                    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                    for (id, label, ip, ms) in &results {
                        let stats = shared.stats.entry(*id).or_default();
                        stats.record(*ms);
                        if let Some(f) = csv_file.as_mut() {
                            let _ = writeln!(f, "{date},{time},{label},{ip},{ms}");
                        }
                    }
                    shared.latest = aggregate_snapshot(&shared.stats, true);
                }
                sleep_checked(&stop_flag, Duration::from_secs(1));
            }
        }));
    }

    /// 停止监控（等待工作线程退出）。
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if shared.latest.state == "监控中" {
            shared.latest.state = "未启动".to_string();
        }
    }

    /// 最新聚合快照（监控中为各目标聚合，未启动时为默认快照）。
    #[must_use]
    pub fn latest_snapshot(&self) -> ConnSnapshot {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .latest
            .clone()
    }

    /// 某个目标的统计（不存在时返回空统计）。
    #[must_use]
    pub fn stats_for(&self, id: u32) -> MonitorStats {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stats
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }
}

impl Drop for NetMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 测一个目标：域名先解析，逐 IP 测，取首个成功值；全部失败返回 -1。
/// 返回 `(id, label, 实际 IP, ms)`。
fn measure_target(t: &ProbeTarget) -> (u32, String, String, i32) {
    let method = if t.use_icmp {
        ProbeMethod::Icmp
    } else {
        ProbeMethod::Tcp(t.port)
    };
    let timeout = Duration::from_millis(1500);
    let ips: Vec<IpAddr> = match &t.domain {
        Some(d) => resolve_domain(d),
        None => {
            t.ip.parse::<IpAddr>()
                .map_or_else(|_| Vec::new(), |ip| vec![ip])
        }
    };
    let mut ms = -1;
    let mut used_ip = t.ip.clone();
    for ip in &ips {
        ms = measure(*ip, method, timeout);
        if ms >= 0 {
            used_ip = ip.to_string();
            break;
        }
    }
    if ips.is_empty() {
        used_ip = t.ip.clone();
    }
    (t.id, t.label.clone(), used_ip, ms)
}

/// 把各目标统计聚合成一份快照：延迟取各目标当前值里最小的成功值，
/// min/avg/max 跨目标聚合，曲线取最快目标的最近 60 个样本。
fn aggregate_snapshot(stats: &HashMap<u32, MonitorStats>, running: bool) -> ConnSnapshot {
    let mut snap = ConnSnapshot {
        state: if running { "监控中" } else { "未启动" }.to_string(),
        ..ConnSnapshot::default()
    };
    if stats.is_empty() {
        return snap;
    }
    let mut total_ok: u32 = 0;
    let mut total_fail: u32 = 0;
    let mut avg_sum = 0.0;
    let mut avg_n = 0u32;
    let mut best_id: Option<u32> = None;
    let mut best_ms = i32::MAX;
    for (id, s) in stats {
        total_ok += s.ok;
        total_fail += s.fail;
        if s.min_ms >= 0 {
            snap.min_ms = if snap.min_ms < 0 {
                s.min_ms
            } else {
                snap.min_ms.min(s.min_ms)
            };
        }
        if s.max_ms >= 0 {
            snap.max_ms = snap.max_ms.max(s.max_ms);
        }
        if s.ok > 0 && s.avg_ms >= 0.0 {
            avg_sum += s.avg_ms;
            avg_n += 1;
        }
        if s.current >= 0 && s.current < best_ms {
            best_ms = s.current;
            best_id = Some(*id);
        }
    }
    snap.delay_ms = if best_ms == i32::MAX { -1 } else { best_ms };
    snap.avg_ms = if avg_n == 0 {
        -1
    } else {
        (avg_sum / f64::from(avg_n)).round() as i32
    };
    let total = total_ok + total_fail;
    snap.loss_pct = if total == 0 {
        -1.0
    } else {
        100.0 * f64::from(total_fail) / f64::from(total)
    };
    if let Some(id) = best_id {
        if let Some(s) = stats.get(&id) {
            let n = s.samples.len();
            let start = n.saturating_sub(60);
            snap.curve = s.samples.iter().skip(start).copied().collect();
        }
    }
    snap.peers = stats.values().filter(|s| s.current >= 0).count() as u32;
    snap
}

/// 分段睡眠，每 100ms 检查一次停止位（停止时尽快退出）。
fn sleep_checked(stop_flag: &AtomicBool, total: Duration) {
    let step = Duration::from_millis(100);
    let mut slept = Duration::ZERO;
    while slept < total {
        if stop_flag.load(Ordering::SeqCst) {
            return;
        }
        thread::sleep(step.min(total - slept));
        slept += step.min(total - slept);
    }
}

/// 本地时间 `（yyyy-MM-dd, HH:mm:ss）`。
/// Windows 上用 `GetLocalTime`（与 C# `DateTime.Now` 一致）；
/// Linux 上用 UTC（std 无本地时区 API），CSV 仅作诊断用。
#[cfg(windows)]
fn local_now_strings() -> (String, String) {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    (
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay),
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond),
    )
}

#[cfg(not(windows))]
fn local_now_strings() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{:02}:{:02}:{:02}", tod / 3600, (tod / 60) % 60, tod % 60),
    )
}

/// Howard Hinnant 的 days → y/m/d 算法（UTC）。
#[cfg(not(windows))]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_record_and_loss() {
        let mut s = MonitorStats::default();
        assert_eq!(s.loss_pct(), 0.0);
        s.record(20);
        s.record(40);
        s.record(-1);
        assert_eq!(s.current, -1);
        assert_eq!(s.ok, 2);
        assert_eq!(s.fail, 1);
        assert_eq!(s.min_ms, 20);
        assert_eq!(s.max_ms, 40);
        assert_eq!(s.avg_ms, 30.0);
        assert!((s.loss_pct() - 100.0 / 3.0).abs() < 0.01);
        assert_eq!(s.samples.len(), 3);
    }

    #[test]
    fn stats_samples_cap_at_180() {
        let mut s = MonitorStats::default();
        for i in 0..200 {
            s.record(i);
        }
        assert_eq!(s.samples.len(), MONITOR_SAMPLE_CAP);
        assert_eq!(s.samples.front().copied(), Some(20));
    }
}
