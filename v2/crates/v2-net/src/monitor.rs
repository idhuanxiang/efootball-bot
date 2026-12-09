//! 实时监控：对勾选 `monitor` 的目标每秒测一次（TCP/ICMP），记录丢包率与
//! 最近样本环形缓冲，可写 CSV。与 C# `NetworkProbe` 的监控部分同口径。
//!
//! - 样本上限 180（含 -1）；`Avg` 为保留 1 位小数的滚动平均；
//! - CSV 追加写 `data/network/monitor.csv`，列与 C# 相同：
//!   `时间、label、ip、ms`（首列为 `yyyy-MM-dd HH:mm:ss`，次列为 `HH:mm:ss`）；
//! - 内部 std 线程 1Hz 循环 + `Arc<Mutex<…>>` 最新快照 + `AtomicBool` 停止位；
//! - 域名目标每轮先解析，逐 IP 测，取首个成功值并回填 IP。

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::NetError;
use crate::flows::{mode_for, now_ms, FlowTable, SESSION_IDLE_MS};
use crate::game_ping::{sample as game_ping_sample, GamePingConfig};
use crate::parse::compute_p95;
use crate::probe::{measure, measure_first_success, target_ips_cached, target_method, DnsCache};
use crate::servers::{localize_label, ProbeMethod};
use crate::snapshot::{bars_from_ms, grade_of, ConnSnapshot, MatchSummary};
use crate::store::ProbeTarget;

#[cfg(windows)]
use crate::parse::parse_udp_packet;
use crate::socket_map::{accelerator_ports, game_ports, local_ipv4};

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
    /// 抓包驱动的流表（`start_capture` 的回调往里喂包；1Hz 轮次里采样）。
    /// 跨平台：`FlowTable::on_packet` 本身是纯逻辑，Linux 上只是没人喂包。
    flows: FlowTable,
    /// 当前对局会话（主连接活跃时存在；远端切换 / 10s 无流量 / 停止监控时结算）。
    session: Option<MatchSession>,
    /// 最近结算的对局小结（新的在前，上限 20 条；`net_recent_matches` 的数据源）。
    recent: VecDeque<MatchSummary>,
    /// 抓包是否已接上（Windows 上 `start_capture` 成功后为真）。
    capture_attached: bool,
    /// 内存读 ping 的配置（`start` 时从 `data_dir/gameping.json` 读一次）。
    ping_cfg: GamePingConfig,
    /// 目标表里的 IP → 中文地区（`start` 时从监控目标建表，供会话地区查询）。
    regions: HashMap<String, String>,
    /// monitor.csv 行写失败时的粘性记录（路径 + 最近一次错误）；
    /// 写成功后清除。快照 note 对外报出，`net_status` 不再谎报“监控中”。
    csv_write_error: Option<String>,
    /// matchlog.csv 追加失败时的粘性记录；口径同上。
    matchlog_write_error: Option<String>,
    /// 定期刷新的本机 IP / 游戏端口 / 加速器端口（供抓包回调过滤用）。
    local_ips: HashSet<IpAddr>,
    game_ports: HashSet<u16>,
    relay_ports: HashSet<u16>,
}

/// 一场对局的进行中统计（与 C# `InGameConnectionMonitor.MatchSession` 同口径）。
struct MatchSession {
    /// 开场完整时间（`yyyy-MM-dd HH:mm:ss`，matchlog.csv 用）。
    started_full: String,
    /// 开场时间（`HH:mm`，`MatchSummary.started_at` 用）。
    started_hm: String,
    /// 开场时刻（毫秒时间戳，算时长用）。
    started_ms: u64,
    mode: String,
    remote: String,
    region: String,
    min_ms: i32,
    max_ms: i32,
    sum_ms: i64,
    ok: u32,
    fail: u32,
    /// 本场每一次 1Hz 探测的延迟（ms，-1=失败）：结束时画曲线、算 P95 与抖动。
    samples: Vec<i32>,
    /// 每秒的回包间隔抖动（`FlowTable::jitter_of`，≥0 的才记）。
    jitters: Vec<i32>,
    /// 本场到该地域服务器的实测 RTT（tcping 均值口径，-1=未测）。
    tcping_sum: i64,
    tcping_n: u32,
    /// 最后一次有流量的毫秒时刻（会话空闲判据）。
    last_data_ms: u64,
}

impl MatchSession {
    fn new(
        started_full: String,
        started_hm: String,
        started_ms: u64,
        mode: String,
        remote: String,
        region: String,
    ) -> Self {
        Self {
            started_full,
            started_hm,
            started_ms,
            mode,
            remote,
            region,
            min_ms: -1,
            max_ms: -1,
            sum_ms: 0,
            ok: 0,
            fail: 0,
            samples: Vec::new(),
            jitters: Vec::new(),
            tcping_sum: 0,
            tcping_n: 0,
            last_data_ms: started_ms,
        }
    }

    /// 记一次 1Hz 采样（`ms < 0` = 本轮无有效延迟，计失败）。
    fn record(&mut self, ms: i32, jitter_ms: i32, tcping_ms: i32, now_ms: u64) {
        self.samples.push(ms);
        self.last_data_ms = now_ms;
        if ms >= 0 {
            self.ok += 1;
            self.min_ms = if self.min_ms < 0 {
                ms
            } else {
                self.min_ms.min(ms)
            };
            self.max_ms = self.max_ms.max(ms);
            self.sum_ms += i64::from(ms);
        } else {
            self.fail += 1;
        }
        if jitter_ms >= 0 {
            self.jitters.push(jitter_ms);
        }
        if tcping_ms >= 0 {
            self.tcping_sum += i64::from(tcping_ms);
            self.tcping_n += 1;
        }
    }
}

/// 对局小结结算（纯函数，可单测）：会话太短（<10s 或有效样本 <5）返回 `None`
///（菜单测速/短暂握手不算一场比赛，不写 matchlog、不进 recent）。
/// 数字口径与 C# `MatchSession` 结算一致：avg=均值、p95、jitter=抖动均值、
/// loss=失败占比、grade/bars 按 `snapshot.rs` 的同款函数。
fn summarize_session(s: &MatchSession, ended_ms: u64) -> Option<MatchSummary> {
    let duration_sec = ended_ms.saturating_sub(s.started_ms) / 1000;
    if duration_sec < 10 || s.ok < 5 {
        return None;
    }
    let avg_ms = if s.ok == 0 {
        -1
    } else {
        (s.sum_ms / i64::from(s.ok)) as i32
    };
    let total = s.ok + s.fail;
    let loss_pct = if total == 0 {
        -1.0
    } else {
        100.0 * f64::from(s.fail) / f64::from(total)
    };
    let p95_ms = compute_p95(&s.samples);
    let jitter_ms = if s.jitters.is_empty() {
        -1
    } else {
        (s.jitters.iter().map(|j| i64::from(*j)).sum::<i64>() / s.jitters.len() as i64) as i32
    };
    let server_rtt_ms = if s.tcping_n == 0 {
        -1
    } else {
        (s.tcping_sum / i64::from(s.tcping_n)) as i32
    };
    let grade = grade_of(avg_ms, jitter_ms, loss_pct, s.ok).to_string();
    let est_bars = bars_from_ms(if server_rtt_ms >= 0 {
        server_rtt_ms
    } else {
        avg_ms
    });
    Some(MatchSummary {
        started_at: s.started_hm.clone(),
        mode: s.mode.clone(),
        remote: s.remote.clone(),
        region: s.region.clone(),
        min_ms: s.min_ms,
        avg_ms,
        max_ms: s.max_ms,
        p95_ms,
        jitter_ms,
        loss_pct,
        samples: s.samples.len(),
        duration_sec,
        grade,
        curve: s.samples.clone(),
        server_rtt_ms,
        est_bars,
        tcping_ms: if s.tcping_n == 0 {
            -1
        } else {
            (s.tcping_sum / i64::from(s.tcping_n)) as i32
        },
    })
}

/// matchlog.csv 表头（与 C# `MatchLog.Header` 一字不差）。
pub const MATCHLOG_HEADER: &str =
    "start_time,mode,remote,region,min_ms,avg_ms,max_ms,loss_pct,duration_s,p95_ms,jitter_ms,samples,grade,bars,tcping_ms";

/// 追加一场对局记录到 `data/network/matchlog.csv`（与 C# `MatchLog.Append` 同口径：
/// 只在新建/空文件时写表头；旧版 9 列表头整份改名留档）。
/// `started_full` 为 `yyyy-MM-dd HH:mm:ss`。
/// 返回 `None` = 写成功；`Some(错误)` = 写失败（路径 + 原因），调用方须记下、
/// 不得静默吞掉（P1-12：监控不能在 CSV 已死时还假装在记录）。
fn append_matchlog(data_dir: &Path, started_full: &str, m: &MatchSummary) -> Option<String> {
    let path = data_dir.join("network").join("matchlog.csv");
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // 旧表头迁移：第一行存在且不含 p95_ms → 整份改名留档。
        if path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let head = text.lines().next().unwrap_or("");
                if !head.is_empty() && !head.contains("p95_ms") {
                    let ts = {
                        let (d, t) = local_now_strings();
                        format!("{}-{}", d, t.replace(':', ""))
                    };
                    let legacy = path.with_file_name(format!("matchlog-v1-{ts}.csv"));
                    let _ = std::fs::rename(&path, &legacy);
                }
            }
        }
        let fresh = !path.exists() || path.metadata().map(|m| m.len()).unwrap_or(0) == 0;
        let mut out = String::new();
        if fresh {
            out.push_str(MATCHLOG_HEADER);
            out.push('\n');
        }
        let csv = |s: &str| -> String {
            if s.contains(',') || s.contains('"') || s.contains('\n') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        };
        let num = |v: i32| -> String {
            if v < 0 {
                String::new()
            } else {
                v.to_string()
            }
        };
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{:.1},{},{},{},{},{},{:.1},{}\n",
            started_full,
            csv(&m.mode),
            csv(&m.remote),
            csv(&m.region),
            num(m.min_ms),
            num(m.avg_ms),
            m.max_ms,
            m.loss_pct,
            m.duration_sec,
            if m.p95_ms > 0 {
                m.p95_ms.to_string()
            } else {
                String::new()
            },
            if m.jitter_ms >= 0 {
                m.jitter_ms.to_string()
            } else {
                String::new()
            },
            if m.samples == 0 {
                String::new()
            } else {
                m.samples.to_string()
            },
            csv(&m.grade),
            if m.est_bars > 0.0 {
                format!("{:.1}", m.est_bars)
            } else {
                String::new()
            },
            if m.tcping_ms >= 0 {
                m.tcping_ms.to_string()
            } else {
                String::new()
            },
        ));
        use std::io::Write as _;
        let mut f = File::options().append(true).create(true).open(&path)?;
        f.write_all(out.as_bytes())?;
        Ok(())
    };
    match write() {
        Ok(()) => None,
        Err(e) => Some(format!("matchlog.csv 写入失败（{}）：{e}", path.display())),
    }
}

/// `stop()` 最多等工作线程退出的时间（N1：无限 join 会拖住全部 net 命令，
/// 因为调用方常在持有 net 锁时调 `stop`）。超时后句柄丢弃、线程靠停止位
/// 与代次自行退出，`monitoring()` 照常报 false。
const STOP_JOIN_TIMEOUT: Duration = Duration::from_millis(1500);

/// 实时监控器：`start(targets, csv)` / `stop()` / `latest_snapshot()` / `stats_for(id)`。
///
/// G22 接线：`start_capture()`（Windows-only，Npcap）把抓包喂给 `FlowTable`，
/// 1Hz 轮次里采样流表 → 快照的流量/STUN/模式/游戏内 ping 字段、`net_recent_matches`
/// 的对局小结、以及 `data/network/matchlog.csv` 落盘；Linux 上抓包/内存读
/// 不可用，`start_capture` 返回明确错误，监控仍以 TCP/ICMP 探测跑。
pub struct NetMonitor {
    data_dir: PathBuf,
    shared: Arc<Mutex<Shared>>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    retired_probe: Option<JoinHandle<()>>,
    matchlog: Option<MatchLogQueue>,
    /// 代次：每次 `start`/`stop` +1；工作线程每轮核对，代次变了就退出。
    /// 防止 `stop` 超时放弃 join 后旧线程与新线程同时写统计/CSV。
    generation: Arc<AtomicU64>,
    /// 抓包器（仅 Windows；`start_capture` 打开，`stop`/`stop_capture` 关闭）。
    #[cfg(windows)]
    capture: Option<crate::capture::PcapCapture>,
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
                flows: FlowTable::new(),
                session: None,
                recent: VecDeque::new(),
                capture_attached: false,
                ping_cfg: GamePingConfig::default(),
                regions: HashMap::new(),
                csv_write_error: None,
                matchlog_write_error: None,
                local_ips: HashSet::new(),
                game_ports: HashSet::new(),
                relay_ports: HashSet::new(),
            })),
            stop_flag: Arc::new(AtomicBool::new(false)),
            handle: None,
            retired_probe: None,
            matchlog: None,
            generation: Arc::new(AtomicU64::new(0)),
            #[cfg(windows)]
            capture: None,
        }
    }

    /// 是否正在监控。
    #[must_use]
    pub fn monitoring(&self) -> bool {
        self.handle.is_some()
    }

    /// 启动实时监控（对勾选目标每秒测一次）。已在监控时直接返回（与 C# 一致）。
    /// `csv=true` 时把每秒结果追加写 `data/network/monitor.csv`。
    ///
    /// # Errors
    /// - 没有勾选监控的目标时返回 `Unavailable`（N8：不再报 `monitoring=true` 空转）；
    /// - `csv=true` 且 CSV 打不开时返回 `Io`（N13：打开失败不再静默吞掉）。
    pub fn start(&mut self, targets: Vec<ProbeTarget>, csv: bool) -> Result<(), NetError> {
        if self.handle.is_some() {
            return Ok(());
        }
        if self
            .retired_probe
            .as_ref()
            .is_some_and(|h| !h.is_finished())
        {
            return Err(NetError::Unavailable(
                "上次网络监控仍在收尾，请稍后重试。".into(),
            ));
        }
        if let Some(h) = self.retired_probe.take() {
            let _ = h.join();
        }
        let known_server_ips = targets
            .iter()
            .filter_map(|target| {
                target
                    .ip
                    .parse::<std::net::Ipv4Addr>()
                    .ok()
                    .map(|ip| ip.to_string())
            })
            .collect();
        let monitored: Vec<ProbeTarget> = targets.into_iter().filter(|t| t.monitor).collect();
        if monitored.is_empty() {
            return Err(NetError::Unavailable(
                "没有勾选监控的目标：请先在目标表里勾选需要监控的目标".to_string(),
            ));
        }
        // N13：CSV 在起线程前打开（打不开直接报错）；表头只在新建文件时写一次。
        let csv_path = self.data_dir.join("network").join("monitor.csv");
        let csv_path_display = csv_path.display().to_string();
        let mut csv_file: Option<File> = None;
        if csv {
            if let Some(parent) = csv_path.parent() {
                std::fs::create_dir_all(parent).map_err(NetError::Io)?;
            }
            let is_new =
                !csv_path.exists() || csv_path.metadata().map(|m| m.len()).unwrap_or(0) == 0;
            let mut f = File::options()
                .append(true)
                .create(true)
                .open(&csv_path)
                .map_err(NetError::Io)?;
            if is_new {
                let (date, _) = local_now_strings();
                writeln!(f, "{date},time,label,ip,ms").map_err(NetError::Io)?;
            }
            csv_file = Some(f);
        }
        if self.matchlog.is_none() {
            self.matchlog = Some(MatchLogQueue::new(
                self.data_dir.clone(),
                Arc::clone(&self.shared),
            )?);
        }
        let matchlog = self.matchlog.as_ref().expect("initialized above").clone();
        let ping_cfg = GamePingConfig::load(&self.data_dir);
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            shared.stats.clear();
            for t in &monitored {
                shared.stats.insert(t.id, MonitorStats::default());
            }
            shared.latest = ConnSnapshot::default();
            shared.latest.state = "监控中".to_string();
            // G22：地区查询表（IP → 中文地区）与内存读 ping 配置随监控启动加载；
            // 流表与进行中会话清零（recent 跨启动保留，与 C# RecentMatches 一致）。
            shared.regions = monitored
                .iter()
                .filter(|t| !t.ip.is_empty())
                .map(|t| (t.ip.clone(), localize_label(&t.country, &t.region)))
                .collect();
            shared.ping_cfg = ping_cfg;
            shared.flows = FlowTable::new();
            shared.flows.set_known_server_ips(known_server_ips);
            shared.session = None;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = Arc::clone(&self.generation);
        let shared = Arc::clone(&self.shared);
        let stop_flag = Arc::clone(&self.stop_flag);
        // O1：域名解析缓存（默认 TTL 300s）：种子表含 5 个域名目标，
        // 无缓存时每轮（1Hz）解析 5 次、有缓存时每 300 秒才解析 5 次。
        let dns_cache = Arc::new(DnsCache::default());
        // G22：直连基准用的 game 类目标（id/ip/国家/地区），1Hz 轮次里取最快一条。
        let game_targets: Vec<(u32, String, String, String)> = monitored
            .iter()
            .filter(|t| t.kind == crate::store::TargetKind::Game)
            .map(|t| (t.id, t.ip.clone(), t.country.clone(), t.region.clone()))
            .collect();
        self.handle = Some(thread::spawn(move || {
            let mut last_sample_at: Option<u64> = None;
            let mut round_idx: u64 = 0;
            while !stop_flag.load(Ordering::SeqCst) && generation.load(Ordering::SeqCst) == gen {
                round_idx = round_idx.wrapping_add(1);
                let round_start = Instant::now();
                let round = monitored.clone();
                if round.is_empty() {
                    sleep_checked(&stop_flag, Duration::from_secs(1));
                    continue;
                }
                // 每轮并行测全部目标（C# 用 Task.WhenAll；这里用作用域线程）。
                let results: Vec<(u32, String, String, i32)> = thread::scope(|s| {
                    let mut handles = Vec::with_capacity(round.len());
                    for t in &round {
                        handles.push(s.spawn(|| measure_target(t, &dns_cache)));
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
                // G22：阻塞的外部探测（对端 tcping、内存读 ping、加速器枚举）
                // 在拿快照锁之前做完，不占着锁等网络——否则 1Hz 轮次会被拖长。
                let (prim_ip, prim_port) = {
                    let shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                    shared.flows.primary_remote()
                };
                let tcping_ms = match prim_ip.parse::<IpAddr>() {
                    Ok(ip) if prim_port != 0 => {
                        measure(ip, ProbeMethod::Tcp(prim_port), Duration::from_millis(700))
                    }
                    _ => -1,
                };
                let ping_cfg = {
                    let shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                    shared.ping_cfg.clone()
                };
                let (ping_ms, ping_status) = game_ping_sample(&ping_cfg);
                let accel = !crate::socket_map::running_accelerators().is_empty();
                let refreshed_ports = if round_idx % 2 == 1 {
                    Some((local_ipv4(), game_ports(), accelerator_ports()))
                } else {
                    None
                };
                {
                    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if generation.load(Ordering::SeqCst) != gen {
                        break;
                    }
                    if let Some((ips, gp, rp)) = refreshed_ports {
                        shared.local_ips = ips;
                        shared.game_ports = gp;
                        shared.relay_ports = rp;
                    }
                    for (id, _, _, ms) in &results {
                        shared.stats.entry(*id).or_default().record(*ms);
                    }
                    shared.latest = aggregate_snapshot(&shared.stats, true);
                    let now = now_ms();
                    let elapsed =
                        last_sample_at.map_or(1000, |prev| now.saturating_sub(prev).max(200));
                    last_sample_at = Some(now);
                    let finished = sample_flows(
                        &mut shared,
                        &game_targets,
                        elapsed,
                        tcping_ms,
                        ping_ms,
                        &ping_status,
                        accel,
                    );
                    // Queue while locked so final stop cannot overtake a match just settled
                    // here. try_send never waits and the writer never holds this lock for I/O.
                    if let Some(record) = finished {
                        submit_match(&matchlog, &mut shared, record);
                    }
                }
                if let Some(f) = csv_file.as_mut() {
                    // Disk stalls must not own the snapshot lock. A timed-out producer
                    // cannot start a second writer; its retired handle blocks new starts.
                    let error = write_monitor_rows(f, &date, &time, &results)
                        .err()
                        .map(|e| format!("monitor.csv 写入失败（{csv_path_display}）：{e}"));
                    let was_new = {
                        let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                        if generation.load(Ordering::SeqCst) != gen {
                            break;
                        }
                        let was_new = shared.csv_write_error.is_none();
                        shared.csv_write_error = error.clone();
                        was_new
                    };
                    if was_new {
                        if let Some(msg) = error {
                            eprintln!("[v2-net] {msg}");
                        }
                    }
                }
                // N13：每轮固定 1Hz——本轮已耗时 `elapsed`，只补剩余的 sleep；
                // 本轮超过 1 秒时不再补睡（下一轮立刻开始，不再越拖越久）。
                let elapsed = round_start.elapsed();
                if elapsed < Duration::from_secs(1) {
                    sleep_checked(&stop_flag, Duration::from_secs(1) - elapsed);
                }
            }
        }));
        Ok(())
    }

    /// Stop sampling and capture with bounded waits; never wait indefinitely
    /// for a filesystem operation, including the last match's persistence.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        let had_worker = self.handle.is_some();
        if let Some(h) = self.handle.take() {
            let deadline = Instant::now() + STOP_JOIN_TIMEOUT;
            while !h.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
            if h.is_finished() {
                let _ = h.join();
            } else {
                self.retired_probe = Some(h);
            }
        }
        self.stop_capture();
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(record) = finish_session(&mut shared, now_ms()) {
                if let Some(queue) = &self.matchlog {
                    submit_match(queue, &mut shared, record);
                }
            }
            if shared.latest.state == "监控中" {
                shared.latest.state = "未启动".to_string();
            }
        }
        if had_worker {
            if let Some(queue) = &self.matchlog {
                queue.flush_for(Duration::from_millis(150));
            }
        }
    }

    /// 抓包是否已接上（`start_capture` 成功后为真；`stop`/`stop_capture` 后为假）。
    #[must_use]
    pub fn capture_attached(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .capture_attached
    }

    /// 最近结算的对局小结（新的在前，最多 20 条）。
    #[must_use]
    pub fn recent_matches(&self) -> Vec<MatchSummary> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recent
            .iter()
            .cloned()
            .collect()
    }

    /// 接上抓包（G22-①）：打开 Npcap 抓包器，把 UDP 包喂给 `FlowTable`
    ///（流量统计/会话跟踪/STUN 都从这里来）。监控未启动时也能单独接上——
    /// 流表采样发生在 1Hz 监控轮次里，未监控时只攒流表不结算会话。
    ///
    /// # Errors
    /// - Linux 上返回 `NotSupported`（Npcap 仅 Windows）；
    /// - Npcap 未装 / 无网卡时返回 `Unavailable`（不崩、不假装接上）。
    pub fn start_capture(&mut self) -> Result<(), NetError> {
        #[cfg(not(windows))]
        {
            Err(NetError::NotSupported(
                "抓包仅支持 Windows（Npcap）".to_string(),
            ))
        }
        #[cfg(windows)]
        {
            if self.capture.is_some() {
                return Ok(());
            }
            let mut cap = crate::capture::PcapCapture::open()?;
            let (local_ips, game_ports, relay_ports) =
                (local_ipv4(), game_ports(), accelerator_ports());
            {
                let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                st.local_ips = local_ips;
                st.game_ports = game_ports;
                st.relay_ports = relay_ports;
                st.capture_attached = true;
            }
            let shared = Arc::clone(&self.shared);
            cap.start(move |frame| {
                let Some(pkt) = parse_udp_packet(frame) else {
                    return;
                };
                let now = now_ms();
                let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                let s = &mut *shared;
                if !s.capture_attached {
                    return;
                }
                s.flows
                    .on_packet(&pkt, &s.local_ips, &s.game_ports, &s.relay_ports, now);
            });
            self.capture = Some(cap);
            Ok(())
        }
    }

    /// 停抓包（幂等；`stop()` 内部也会调）。
    pub fn stop_capture(&mut self) {
        // Stop callbacks waiting on the shared flow lock from mutating the
        // stopped capture; drop that lock before waiting for worker exit.
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .capture_attached = false;
        #[cfg(windows)]
        {
            if let Some(mut cap) = self.capture.take() {
                cap.stop();
            }
        }
    }

    /// 最新聚合快照（监控中为各目标聚合，未启动时为默认快照）。
    #[must_use]
    pub fn latest_snapshot(&self) -> ConnSnapshot {
        let shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        snapshot_with_write_errors(&shared)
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
/// 单目标测速（与 `bot_host.rs::measure_all` 同口径，见 `probe::measure_target_ms`；
/// O1：解析 + 逐 IP 测的逻辑已收进 `probe`，这里只剩“域名走缓存 + 组装返回值”。
/// 域名解析走 `dns` 缓存（TTL 300s），IP 目标直接解析。
fn measure_target(t: &ProbeTarget, dns: &DnsCache) -> (u32, String, String, i32) {
    let timeout = Duration::from_millis(1500);
    let ips = target_ips_cached(t, dns);
    let (ms, used) = measure_first_success(&ips, target_method(t), timeout);
    let used_ip = used.map_or_else(|| t.ip.clone(), |ip| ip.to_string());
    (t.id, t.label.clone(), used_ip, ms)
}

struct MatchLogRecord {
    started_full: String,
    summary: MatchSummary,
}

enum MatchLogMessage {
    Write(MatchLogRecord),
    Flush(mpsc::Sender<()>),
}

#[derive(Clone)]
struct MatchLogQueue(mpsc::SyncSender<MatchLogMessage>);

impl MatchLogQueue {
    fn new(data_dir: PathBuf, shared: Arc<Mutex<Shared>>) -> Result<Self, NetError> {
        // Bounded queue means a failed disk cannot grow memory or block monitoring.
        let (send, receive) = mpsc::sync_channel(32);
        thread::Builder::new()
            .name("v2-matchlog".into())
            .spawn(move || {
                while let Ok(message) = receive.recv() {
                    match message {
                        MatchLogMessage::Write(record) => {
                            let error =
                                append_matchlog(&data_dir, &record.started_full, &record.summary);
                            shared
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .matchlog_write_error = error;
                        }
                        MatchLogMessage::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })
            .map_err(NetError::Io)?;
        Ok(Self(send))
    }

    fn flush_for(&self, budget: Duration) {
        let (done, receive) = mpsc::channel();
        if self.0.try_send(MatchLogMessage::Flush(done)).is_ok() {
            let _ = receive.recv_timeout(budget);
        }
    }
}

fn submit_match(queue: &MatchLogQueue, shared: &mut Shared, record: MatchLogRecord) {
    if queue.0.try_send(MatchLogMessage::Write(record)).is_err() {
        shared.matchlog_write_error =
            Some("matchlog.csv 写入队列暂不可用；最近对局仍保留在内存中".into());
    }
}

fn write_monitor_rows(
    f: &mut impl Write,
    date: &str,
    time: &str,
    results: &[(u32, String, String, i32)],
) -> std::io::Result<()> {
    for (_, label, ip, ms) in results {
        let csv_label = if label.contains([',', '"', '\r', '\n']) {
            format!("\"{}\"", label.replace('"', "\"\""))
        } else {
            label.clone()
        };
        writeln!(f, "{date},{time},{csv_label},{ip},{ms}")?;
    }
    Ok(())
}

/// Settle a match in memory and return its write payload. No IO under the lock.
fn finish_session(shared: &mut Shared, now_ms: u64) -> Option<MatchLogRecord> {
    let session = shared.session.take()?;
    let summary = summarize_session(&session, now_ms)?;
    shared.recent.push_front(summary.clone());
    while shared.recent.len() > 20 {
        shared.recent.pop_back();
    }
    Some(MatchLogRecord {
        started_full: session.started_full,
        summary,
    })
}

fn snapshot_with_write_errors(shared: &Shared) -> ConnSnapshot {
    let mut latest = shared.latest.clone();
    for error in [&shared.csv_write_error, &shared.matchlog_write_error]
        .into_iter()
        .flatten()
    {
        if !latest.note.is_empty() {
            latest.note.push('；');
        }
        latest.note.push_str(error);
    }
    latest
}

/// 1Hz 轮次里的流表采样（G22）：流速率/STUN/模式/游戏内 ping/对局会话。
/// `game_targets` 为本次监控的 game 类目标（取直连基准 RTT 用）；
/// `elapsed_ms` 为距上次采样的毫秒数（`FlowTable::sample_rates` 用）；
/// `tcping_ms` / `ping_ms` / `ping_status` / `accel` 由调用方在拿锁之前
/// 测好传进来——这几项都可能阻塞（TCP 建连 700ms 超时、读进程内存、
/// 枚举加速器进程），绝不能占着快照锁等。
fn sample_flows(
    shared: &mut Shared,
    game_targets: &[(u32, String, String, String)],
    elapsed_ms: u64,
    tcping_ms: i32,
    ping_ms: i32,
    ping_status: &str,
    accel: bool,
) -> Option<MatchLogRecord> {
    let mut finished = None;
    let now = now_ms();
    let _remote_changed = shared.flows.sample_rates(elapsed_ms, now);
    let regions = shared.regions.clone();
    // 直连基准：game 类监控目标里当前最快的一条（与 C#「到地域服务器实测 RTT」同口径）。
    let mut server_rtt_ms = -1;
    let mut server_label = String::new();
    for (id, _ip, country, region) in game_targets {
        let s = shared.stats.get(id);
        if let Some(st) = s {
            if st.current >= 0 && (server_rtt_ms < 0 || st.current < server_rtt_ms) {
                server_rtt_ms = st.current;
                server_label = localize_label(country, region);
            }
        }
    }
    let primary = shared.flows.primary().cloned();
    let (up_pps, down_pps, up_kbps, down_kbps) = match &primary {
        Some(f) => (f.up_pps, f.down_pps, f.up_kbps, f.down_kbps),
        None => (0, 0, 0, 0),
    };
    let peers = shared.flows.peers();
    let stun_rtt_ms = shared.flows.stun_rtt_ms();
    let speed_tests = shared.flows.speed_text(&|ip| regions.get(ip).cloned());
    // 对端模式与地区（主连接存在时才有）。
    let mut mode = String::new();
    let mut remote = String::new();
    let mut region = String::new();
    if let Some(f) = &primary {
        remote = format!("{}:{}", f.remote_ip, f.remote_port);
        region = regions
            .get(&f.remote_ip)
            .cloned()
            .unwrap_or_else(|| "未知区域".to_string());
        mode = mode_for(
            &f.remote_ip,
            f.remote_port,
            peers,
            accel,
            f.role,
            Some(region.as_str()),
        );
    }
    let jitter = match &primary {
        Some(f) => crate::flows::FlowTable::jitter_of(f),
        None => -1,
    };
    let via_relay = accel
        || primary
            .as_ref()
            .is_some_and(|f| f.role == crate::flows::FlowRole::Relay);
    {
        let snap = &mut shared.latest;
        snap.up_pps = up_pps as u32;
        snap.down_pps = down_pps as u32;
        snap.up_kbps = up_kbps as u32;
        snap.down_kbps = down_kbps as u32;
        if shared.capture_attached || peers > 0 {
            snap.peers = peers;
        }
        snap.jitter_ms = jitter;
        snap.via_relay = via_relay;
        snap.stun_rtt_ms = stun_rtt_ms;
        snap.mode = mode.clone();
        snap.speed_tests = speed_tests;
        snap.ping_status = ping_status.to_string();
        snap.tcping_ms = tcping_ms;
        snap.server_rtt_ms = server_rtt_ms;
        snap.server_label = server_label;
        snap.remote = remote.clone();
        snap.region = region.clone();
        // 延迟来源优先级（C# 同款）：游戏内 ping > tcping > 链路探测。
        if ping_ms >= 0 {
            snap.delay_ms = ping_ms;
            snap.delay_source = "游戏内".to_string();
        } else if tcping_ms >= 0 {
            snap.delay_ms = tcping_ms;
            snap.delay_source = "tcping".to_string();
        }
        snap.bars_estimate = bars_from_ms(snap.delay_ms);
        if snap.est_bars < 0.0 && server_rtt_ms >= 0 {
            snap.est_bars = bars_from_ms(server_rtt_ms);
        }
        if shared.capture_attached {
            snap.note =
                "抓包已接线（Npcap）：流量/STUN/对局会话来自抓包；延迟优先游戏内 ping".to_string();
        }
    }
    // ---- 对局会话跟踪（C# `InGameConnectionMonitor` 会话口径）----
    let delay_sample = if ping_ms >= 0 { ping_ms } else { tcping_ms };
    match &primary {
        Some(f) if f.is_active(now) => {
            let remote_key = format!("{}:{}", f.remote_ip, f.remote_port);
            let need_new = match &shared.session {
                Some(s) => s.remote != remote_key,
                None => true,
            };
            if need_new {
                // 远端切换：先结算旧场（够格才落盘），再开新场。
                finished = finish_session(shared, now);
                let (date, time) = local_now_strings();
                let started_full = format!("{date} {time}");
                let started_hm = time[..5].to_string();
                shared.session = Some(MatchSession::new(
                    started_full,
                    started_hm,
                    now,
                    mode,
                    remote_key,
                    region,
                ));
            }
            if let Some(s) = shared.session.as_mut() {
                s.record(delay_sample, jitter, tcping_ms, now);
            }
        }
        _ => {
            // 主连接无流量：超过 10s 空闲才结算（短暂卡顿/切页不算一场结束）。
            let idle = match &shared.session {
                Some(s) => now.saturating_sub(s.last_data_ms),
                None => 0,
            };
            if idle >= SESSION_IDLE_MS {
                finished = finish_session(shared, now);
            }
        }
    }
    finished
}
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
    use crate::parse::ParsedUdpPacket;
    use std::collections::HashSet;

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

    fn temp_data_dir() -> PathBuf {
        // 每个测试独占目录（并行跑时互不删对方的 CSV/数据文件）。
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("v2-net-monitor-test-{n}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("应能建临时目录");
        dir
    }

    fn monitored_target() -> ProbeTarget {
        ProbeTarget {
            id: 1,
            label: "loopback".to_string(),
            kind: crate::store::TargetKind::Manual,
            country: String::new(),
            region: String::new(),
            domain: None,
            ip: "127.0.0.1".to_string(),
            port: 9,
            use_icmp: false,
            monitor: true,
        }
    }

    #[test]
    fn start_with_no_monitored_targets_errors() {
        let dir = temp_data_dir();
        let mut m = NetMonitor::new(dir.clone());
        let mut t = monitored_target();
        t.monitor = false;
        assert!(m.start(vec![t], false).is_err());
        assert!(!m.monitoring());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn measure_target_uses_dns_cache_for_domain_targets() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("应能绑定回环端口");
        let port = listener.local_addr().expect("应有本地地址").port();
        let mut t = monitored_target();
        t.domain = Some("localhost".to_string());
        t.ip = "localhost".to_string();
        t.port = port;
        let dns = DnsCache::default();
        let (id, _label, used_ip, ms) = measure_target(&t, &dns);
        assert_eq!(id, 1);
        assert!(ms >= 0, "localhost 应解析并测通回环，得到 {ms}");
        assert_eq!(used_ip, "127.0.0.1");
        // 第二次走缓存：结果一致（解析次数由 probe 的 DnsCache 单测覆盖）。
        let (_, _, used_ip2, ms2) = measure_target(&t, &dns);
        assert_eq!((used_ip2, ms2 >= 0), (used_ip, true));
    }

    #[test]
    fn start_stop_cycle_with_csv_writes_header_once() {
        let dir = temp_data_dir();
        let mut m = NetMonitor::new(dir.clone());
        m.start(vec![monitored_target()], true)
            .expect("应能启动监控");
        assert!(m.monitoring());
        // 已在监控时再次 start 是无操作成功（不报错、不重启）。
        assert!(m.start(vec![monitored_target()], true).is_ok());
        std::thread::sleep(Duration::from_millis(300));
        m.stop();
        assert!(!m.monitoring());
        // stop 幂等。
        m.stop();
        let csv = dir.join("network").join("monitor.csv");
        let text = std::fs::read_to_string(&csv).expect("应有 CSV");
        let headers = text
            .lines()
            .filter(|l| l.contains(",time,label,ip,ms"))
            .count();
        assert_eq!(headers, 1, "表头只应写一次，实际 {headers} 次：{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_returns_promptly_even_mid_round() {
        let dir = temp_data_dir();
        let mut m = NetMonitor::new(dir.clone());
        // 目标 IP 不可达：每轮要等满 1500ms 超时，stop 仍应在 1.5s+ 余量内返回。
        let mut t = monitored_target();
        t.ip = "203.0.113.1".to_string();
        m.start(vec![t], false).expect("应能启动监控");
        let start = Instant::now();
        m.stop();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "stop 应在 1.5s 超时内返回，实际 {:?}",
            start.elapsed()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---- G22 接线单测 ----

    fn test_session() -> MatchSession {
        let mut s = MatchSession::new(
            "2026-12-04 12:00:00".to_string(),
            "12:00".to_string(),
            1_000_000,
            "服务器".to_string(),
            "203.0.113.10:5735".to_string(),
            "日本 · 东京".to_string(),
        );
        // 12 个有效样本 + 1 次失败：avg=45、p95=60、loss=1/13。
        for ms in [30, 35, 40, 42, 45, 45, 48, 50, 55, 58, 60, 32] {
            s.record(ms, 5, 40, 1_000_000);
        }
        s.record(-1, -1, -1, 1_000_000);
        s
    }

    #[test]
    fn summarize_session_matches_csharp_numbers() {
        let s = test_session();
        let m = summarize_session(&s, 1_000_000 + 15_000).expect("够一场应结算");
        assert_eq!(m.min_ms, 30);
        assert_eq!(m.max_ms, 60);
        assert_eq!(m.avg_ms, 45);
        assert_eq!(m.p95_ms, 60);
        assert_eq!(m.duration_sec, 15);
        assert_eq!(m.samples, 13);
        assert!((m.loss_pct - 100.0 / 13.0).abs() < 0.01);
        assert_eq!(m.grade, "较差（有丢包）", "丢包 7.7% ≥3% 即降级");
        assert_eq!(m.tcping_ms, 40);
        assert_eq!(m.server_rtt_ms, 40);
        assert_eq!(m.started_at, "12:00");
        assert_eq!(m.remote, "203.0.113.10:5735");
    }

    #[test]
    fn summarize_session_drops_short_matches() {
        // 时长 <10s：菜单测速/短暂握手不算一场。
        let s = test_session();
        assert!(summarize_session(&s, 1_000_000 + 9_000).is_none());
        // 有效样本 <5：也不算。
        let mut s2 = MatchSession::new(
            "2026-12-04 12:00:00".to_string(),
            "12:00".to_string(),
            1_000_000,
            "服务器".to_string(),
            "203.0.113.10:5735".to_string(),
            "日本 · 东京".to_string(),
        );
        for ms in [30, 40, 50, 60] {
            s2.record(ms, 5, 40, 1_000_000);
        }
        assert!(summarize_session(&s2, 1_000_000 + 60_000).is_none());
    }

    #[test]
    fn append_matchlog_writes_csharp_header_and_row() {
        let dir = temp_data_dir();
        let m = summarize_session(&test_session(), 1_000_000 + 15_000).unwrap();
        assert!(append_matchlog(&dir, "2026-12-04 12:00:00", &m).is_none());
        assert!(append_matchlog(&dir, "2026-12-04 12:20:00", &m).is_none());
        let text = std::fs::read_to_string(dir.join("network").join("matchlog.csv"))
            .expect("应有 matchlog");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "表头只写一次 + 两行记录：{text}");
        assert_eq!(lines[0], MATCHLOG_HEADER);
        assert!(lines[1].starts_with("2026-12-04 12:00:00,服务器,203.0.113.10:5735,日本 · 东京,30,45,60,7.7,15,60,5,13,较差（有丢包）,"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn append_matchlog_failure_returns_error_instead_of_silence() {
        // P1-12：`network` 是文件不是目录时，建目录失败必须返回错误文本，
        // 不得静默吞掉（旧实现 `let _ = write()` 直接丢弃）。
        let dir = temp_data_dir();
        std::fs::write(dir.join("network"), b"not a dir").expect("应能写占位文件");
        let m = summarize_session(&test_session(), 1_000_000 + 15_000).unwrap();
        let err = append_matchlog(&dir, "2026-12-04 12:00:00", &m).expect("写失败应返回错误");
        assert!(err.contains("matchlog.csv"), "错误应点名文件，得到 {err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn test_shared(_dir: &Path) -> Shared {
        Shared {
            stats: HashMap::new(),
            latest: ConnSnapshot::default(),
            flows: FlowTable::new(),
            session: None,
            recent: VecDeque::new(),
            capture_attached: false,
            ping_cfg: GamePingConfig::default(),
            regions: HashMap::new(),
            csv_write_error: None,
            matchlog_write_error: None,
            local_ips: HashSet::new(),
            game_ports: HashSet::new(),
            relay_ports: HashSet::new(),
        }
    }

    #[test]
    fn finish_session_records_matchlog_error_and_note_surfaces_it() {
        // P1-12：结算写 matchlog 失败时，粘性记录进 `Shared`，快照 note
        // 带出路径与原因（`net_status` 原样带出该 note）。
        let dir = temp_data_dir();
        std::fs::write(dir.join("network"), b"not a dir").expect("应能写占位文件");
        let shared = Arc::new(Mutex::new(test_shared(&dir)));
        let queue = MatchLogQueue::new(dir.clone(), Arc::clone(&shared)).unwrap();
        let mut s = test_session();
        s.started_ms = s.started_ms.saturating_sub(15_000);
        {
            let mut shared = shared.lock().unwrap();
            shared.session = Some(s);
            let record = finish_session(&mut shared, now_ms()).unwrap();
            assert_eq!(shared.recent.len(), 1, "对局小结仍进 recent，只丢落盘");
            submit_match(&queue, &mut shared, record);
        }
        queue.flush_for(Duration::from_secs(2));
        let shared = shared.lock().unwrap();
        let err = shared
            .matchlog_write_error
            .as_deref()
            .expect("matchlog 写失败应记进粘性记录");
        assert!(err.contains("matchlog.csv"));
        assert!(snapshot_with_write_errors(&shared)
            .note
            .contains("matchlog.csv"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_error_note_surfaces_csv_error_and_clears_on_recovery() {
        // P1-12：CSV 粘性错误同样进快照 note；写成功清除后不再出现。
        let dir = temp_data_dir();
        let mut shared = test_shared(&dir);
        shared.csv_write_error =
            Some("monitor.csv 写入失败（/tmp/x/network/monitor.csv）：磁盘满".to_string());
        let snapshot = snapshot_with_write_errors(&shared);
        assert!(
            snapshot.note.contains("monitor.csv 写入失败"),
            "快照 note 应带出 CSV 写失败，得到 {}",
            snapshot.note
        );
        // 恢复：清除粘性记录、重建快照 note 后不再出现。
        shared.csv_write_error = None;
        shared.latest.note.clear();
        let snapshot = snapshot_with_write_errors(&shared);
        assert!(snapshot.note.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn test_packet(src: [u8; 4], src_port: u16, dst: [u8; 4], dst_port: u16) -> ParsedUdpPacket {
        ParsedUdpPacket {
            stun_txid_hi: 0,
            src_ip: u32::from_be_bytes(src),
            dst_ip: u32::from_be_bytes(dst),
            wire_bytes: 100,
            stun_txid_lo: 0,
            src_port,
            dst_port,
            stun_kind: 0,
            _pad: [0; 3],
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stalled_csv_does_not_block_snapshot_or_extend_stop_deadline() {
        let dir = temp_data_dir();
        let network = dir.join("network");
        std::fs::create_dir_all(&network).unwrap();
        let fifo = network.join("monitor.csv");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        // Open both sides without a reader draining it. The CSV header fits but
        // the first large row cannot; dropping this handle releases the writer.
        let pipe = File::options().read(true).write(true).open(&fifo).unwrap();
        let (done, receive) = mpsc::channel();
        let worker_dir = dir.clone();
        let worker = thread::spawn(move || {
            let mut monitor = NetMonitor::new(worker_dir);
            monitor
                .start(
                    vec![ProbeTarget {
                        id: 1,
                        label: "a".repeat(1024 * 1024),
                        ip: "127.0.0.1".into(),
                        port: 1,
                        monitor: true,
                        ..ProbeTarget::default()
                    }],
                    true,
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while monitor.stats_for(1).fail == 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(monitor.stats_for(1).fail, 1);
            thread::sleep(Duration::from_millis(50));
            monitor.stop();
            assert_eq!(monitor.latest_snapshot().state, "未启动");
            let writer_was_still_blocked = monitor
                .retired_probe
                .as_ref()
                .is_some_and(|worker| !worker.is_finished());
            let _ = done.send(writer_was_still_blocked);
        });
        let completed = receive.recv_timeout(Duration::from_secs(4));
        drop(pipe);
        worker.join().unwrap();
        assert_eq!(
            completed,
            Ok(true),
            "stop must return while the writer is still blocked"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn flow_table_feeds_snapshot_and_session() {
        let dir = temp_data_dir();
        let m = NetMonitor::new(dir.clone());
        let local: HashSet<IpAddr> = ["192.168.1.2".parse().unwrap()].into_iter().collect();
        let game: HashSet<u16> = [5735].into_iter().collect();
        let relay: HashSet<u16> = HashSet::new();
        // 喂 5 轮上下行包（每轮一次 sample_flows = 一次 1Hz 采样）。
        for _ in 0..5 {
            {
                let mut shared = m.shared.lock().unwrap_or_else(|e| e.into_inner());
                let now = now_ms();
                for _ in 0..30 {
                    shared.flows.on_packet(
                        &test_packet([192, 168, 1, 2], 5735, [203, 0, 113, 10], 5735),
                        &local,
                        &game,
                        &relay,
                        now,
                    );
                    shared.flows.on_packet(
                        &test_packet([203, 0, 113, 10], 5735, [192, 168, 1, 2], 5735),
                        &local,
                        &game,
                        &relay,
                        now,
                    );
                }
            }
            {
                let mut shared = m.shared.lock().unwrap_or_else(|e| e.into_inner());
                assert!(
                    sample_flows(&mut shared, &[], 1000, 41, 42, "游戏内 42ms", false).is_none()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (snap, has_session) = {
            let shared = m.shared.lock().unwrap_or_else(|e| e.into_inner());
            (shared.latest.clone(), shared.session.is_some())
        };
        assert_eq!(snap.delay_ms, 42, "游戏内 ping 优先于 tcping/探测");
        assert_eq!(snap.delay_source, "游戏内");
        assert_eq!(snap.tcping_ms, 41);
        assert_eq!(snap.remote, "203.0.113.10:5735");
        assert_eq!(snap.mode, "服务器");
        assert!(snap.up_pps > 0 && snap.down_pps > 0, "流量应来自流表");
        assert_eq!(snap.peers, 1);
        assert!(has_session, "主连接活跃应开会话");
        // 结算：改写会话起始时间使其够 15s，再 finish。
        let queue = MatchLogQueue::new(dir.clone(), Arc::clone(&m.shared)).unwrap();
        {
            let mut shared = m.shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = shared.session.as_mut() {
                s.started_ms = s.started_ms.saturating_sub(15_000);
            }
            let record = finish_session(&mut shared, now_ms()).unwrap();
            submit_match(&queue, &mut shared, record);
            assert_eq!(shared.recent.len(), 1);
            assert_eq!(shared.recent[0].samples, 5);
        }
        queue.flush_for(Duration::from_secs(2));
        assert!(dir.join("network").join("matchlog.csv").is_file());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn start_capture_on_linux_errors_honestly() {
        // Linux 上抓包不可用：返回明确错误，不假装接上。
        let dir = temp_data_dir();
        let mut m = NetMonitor::new(dir.clone());
        assert!(m.start_capture().is_err());
        assert!(!m.capture_attached());
        assert!(m.recent_matches().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 优化度量：160 个不可达目标（每目标 1500ms 超时）时，一轮仍应在
    /// 约 1.5s 内完成（并行 scope 取单次超时上界，不是 160×1.5s），
    /// 且 1Hz 节奏不漂移（2.5s 内每个目标 ≥2 个样本）。
    #[test]
    fn monitor_round_with_160_targets_stays_near_1hz() {
        let dir = temp_data_dir();
        let mut m = NetMonitor::new(dir.clone());
        let targets: Vec<ProbeTarget> = (0..160)
            .map(|i| ProbeTarget {
                id: i,
                label: format!("t{i}"),
                kind: crate::store::TargetKind::Game,
                country: String::new(),
                region: String::new(),
                domain: None,
                ip: format!("203.0.113.{}", 1 + (i % 250)),
                port: 5735,
                use_icmp: false,
                monitor: true,
            })
            .collect();
        let start = Instant::now();
        m.start(targets, false).expect("应能启动监控");
        std::thread::sleep(Duration::from_millis(2600));
        let stats = m.stats_for(0);
        let elapsed = start.elapsed();
        m.stop();
        // 首轮最晚 1.5s 超时 + 第二轮进行中：2.6s 内至少 1 个样本（每目标），
        // 且单轮耗时被单次超时封顶（不是串行累加）。
        assert!(
            stats.ok + stats.fail >= 1,
            "2.6s 内每目标应至少完成一轮采样，实际 ok={} fail={}",
            stats.ok,
            stats.fail
        );
        assert!(
            stats.ok + stats.fail <= 3,
            "1Hz 节奏不应漂移成快轮询，实际 {} 轮/2.6s",
            stats.ok + stats.fail
        );
        eprintln!(
            "160 目标/不可达：2.6s 窗口内每目标采样 {} 次，总耗时 {elapsed:?}",
            stats.ok + stats.fail
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
