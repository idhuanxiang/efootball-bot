use super::*;

impl BotHost {
    // -- M4 网络 -----------------------------------------------------------

    /// 目标表懒加载（首次调用时 `TargetStore::open`：文件不存在则播种
    /// 155 条服务器 + 5 个验证域并写盘）。返回一份快照。
    pub(super) fn ensure_net_targets(&self) -> Result<Vec<ProbeTarget>, String> {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        // P2-15：不用 expect；加载后仍为空是内部不一致，返回 Err 而不是 panic。
        debug_assert!(guard.is_some(), "目标表加载成功后应已填入");
        let store = guard
            .as_ref()
            .ok_or_else(|| "目标表加载成功后仍为空（内部不一致）".to_string())?;
        Ok(store.targets.clone())
    }

    /// 改目标表：先保证已加载，在副本上改，写盘成功后再提交进内存
    ///（N6：写盘失败时内存保持原样，UI 不会显示“已改、重启后丢失”的列表）。
    pub(super) fn update_net_targets<F>(&self, f: F) -> Result<Vec<ProbeTarget>, String>
    where
        F: FnOnce(&mut NetTargets) -> Result<(), String>,
    {
        let mut guard = lock(&self.net_targets);
        load_net_targets_if_needed(&self.data_dir, &mut guard)?;
        // P2-15：同上，不用 expect。
        debug_assert!(guard.is_some(), "目标表加载成功后应已填入");
        let current = guard
            .as_mut()
            .ok_or_else(|| "目标表加载成功后仍为空（内部不一致）".to_string())?;
        let mut next = NetTargets {
            targets: current.targets.clone(),
            next_id: current.next_id,
        };
        f(&mut next)?;
        save_net_targets(&self.data_dir, &next)?;
        *current = next;
        Ok(current.targets.clone())
    }

    /// 批量测速：目标表全部目标分批并行（每批 16 个，超时 1500ms，
    /// 与 `NetMonitor` 的单目标口径一致），失败记 -1，不抛错。
    /// 每批开始前检查 `net_measure_cancel` 的取消标志，置位即提前返回
    /// 已测部分（`net_measure_cancel` 命令置位）。
    pub fn measure_all(&self) -> Result<Vec<TargetResult>, String> {
        let run = MeasureRun::begin(&self.measure_state)?;
        let targets = self.ensure_net_targets()?;
        let mut results: Vec<TargetResult> = Vec::with_capacity(targets.len());
        thread::scope(|s| {
            for chunk in targets.chunks(16) {
                if run.cancelled() {
                    break;
                }
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|t| {
                        s.spawn(|| TargetResult {
                            id: t.id,
                            // O1：单目标测速走 v2-net 共用实现（与监控轮次同口径；
                            // 原来这里有一份与 monitor.rs 一字不差的 `measure_target`）。
                            ms: v2_net::measure_target_ms(t, Duration::from_millis(1500)),
                        })
                    })
                    .collect();
                for (i, h) in handles.into_iter().enumerate() {
                    let id = chunk[i].id;
                    results.push(h.join().unwrap_or(TargetResult { id, ms: -1 }));
                }
            }
        });
        // 结果留着给目标表显示：v1 的「最近延迟」列是一次测速后就地改行内存值，
        // 这里照样放内存，监控跑起来时由监控的实时值覆盖。
        {
            let mut map = lock(&self.net_last_ms);
            map.clear();
            for r in &results {
                map.insert(r.id, r.ms);
            }
        }
        Ok(results)
    }

    /// 取消正在进行的批量测速（无测速在跑时也是 Ok，幂等）。
    pub fn cancel_measure(&self) {
        MeasureRun::cancel(&self.measure_state);
    }

    /// 目标表清单；`last_ms` 优先取监控实时值，监控停着时用最近一次批量测速
    /// 的结果，从没测过才是 -1。
    /// N7：加载失败时返回 Err（不再吞掉错误返回空数组——“确实没有目标”
    /// 与“加载失败”必须能区分，前端据此显示错误态）。
    pub fn net_target_list(&self) -> Result<Vec<TargetDto>, String> {
        let targets = self.ensure_net_targets()?;
        let measured = lock(&self.net_last_ms).clone();
        let net = lock(&self.net);
        let monitoring = net.monitoring();
        Ok(targets
            .iter()
            .map(|t| {
                let last_ms = if monitoring {
                    net.stats_for(t.id).current
                } else {
                    measured.get(&t.id).copied().unwrap_or(-1)
                };
                target_dto(t, last_ms)
            })
            .collect())
    }

    /// 新增目标并写盘。`label` 为空时用 `ip:port` 补；`kind` 非法时报错；
    /// `port` 为 0 时按类型补默认（game 5735，其余 443）。
    pub fn add_net_target(&self, input: NewTarget) -> Result<TargetDto, String> {
        let kind = match input.kind.as_str() {
            "game" => TargetKind::Game,
            "update" => TargetKind::Update,
            "candidate" => TargetKind::Candidate,
            "domain" => TargetKind::Domain,
            "manual" => TargetKind::Manual,
            other => {
                return Err(format!(
                    "未知的目标类型：{other}，应为 game/update/candidate/domain/manual"
                ));
            }
        };
        let host_part = input.ip.trim().to_string();
        if host_part.is_empty() {
            return Err("IP 或域名不能为空".to_string());
        }
        let port = if input.port == 0 {
            if kind == TargetKind::Game {
                5735
            } else {
                443
            }
        } else {
            input.port
        };
        // 域名目标：`domain` 记域名、`ip` 留空（与 `TargetStore::add` 的口径一致）；
        // 其余类型必须是合法 IP（域名请用 kind=domain）。
        let (domain, ip) = if kind == TargetKind::Domain {
            (Some(host_part.clone()), String::new())
        } else {
            if host_part.parse::<IpAddr>().is_err() {
                return Err(format!(
                    "IP 格式不正确：{host_part}（域名请用 kind=domain）"
                ));
            }
            (None, host_part.clone())
        };
        let label = if input.label.trim().is_empty() {
            format!("{host_part}:{port}")
        } else {
            input.label.trim().to_string()
        };
        let use_icmp = input.use_icmp;
        let mut added: Option<TargetDto> = None;
        self.update_net_targets(|store| {
            let t = ProbeTarget {
                id: store.next_id,
                label,
                kind,
                country: String::new(),
                region: String::new(),
                domain,
                ip,
                port,
                use_icmp,
                monitor: false,
            };
            store.next_id += 1;
            store.targets.push(t.clone());
            added = Some(target_dto(&t, -1));
            Ok(())
        })?;
        // P2-15：不用 expect；未取到回显返回 Err。
        debug_assert!(added.is_some(), "目标已加入列表，回显应已填入");
        Ok(added.ok_or_else(|| "目标加入后未取到回显（内部不一致）".to_string())?)
    }

    /// 按 id 删除目标并写盘；不存在时报错。
    pub fn remove_net_target(&self, id: u32) -> Result<(), String> {
        self.update_net_targets(|store| {
            let before = store.targets.len();
            store.targets.retain(|t| t.id != id);
            if store.targets.len() == before {
                return Err(format!("目标不存在：{id}"));
            }
            Ok(())
        })?;
        Ok(())
    }

    /// 改目标的 monitor 标志并写盘；不存在时报错。
    pub fn set_net_monitor_flag(&self, id: u32, on: bool) -> Result<(), String> {
        self.update_net_targets(|store| {
            let Some(t) = store.targets.iter_mut().find(|t| t.id == id) else {
                return Err(format!("目标不存在：{id}"));
            };
            t.monitor = on;
            Ok(())
        })?;
        Ok(())
    }

    /// 启动实时监控（用目标表中 monitor=true 的目标；`NetMonitor::start`
    /// 内部再按 monitor 标志过滤一次）。已在运行时只记一条日志，不报错。
    /// N8：一个监控目标都没勾选时报错（不再报 `monitoring=true` 空转）；
    /// CSV 打不开时把 `NetMonitor::start` 的错误原样返回。
    pub fn start_net_monitor(&self, csv: bool) -> Result<(), String> {
        if lock(&self.net).monitoring() {
            self.log("info", "网络监控已在运行");
            return Ok(());
        }
        let targets = self.ensure_net_targets()?;
        if !targets.iter().any(|t| t.monitor) {
            return Err("没有勾选监控的目标：请先在目标表里勾选需要监控的目标".to_string());
        }
        lock(&self.net)
            .start(targets, csv)
            .map_err(|e| e.to_string())?;
        // G22：监控启动后顺手接抓包（Windows Npcap；失败只记 warn，
        // 监控仍以 TCP/ICMP 探测跑，不挡启动）。
        match lock(&self.net).start_capture() {
            Ok(()) => self.log("info", "网络抓包已接线（Npcap）"),
            Err(e) => self.log(
                "warn",
                format!("网络抓包未接上（{e}），监控以 TCP/ICMP 探测跑"),
            ),
        }
        self.log("info", "网络监控已启动");
        Ok(())
    }

    /// 停止实时监控（未在跑时也是 Ok，幂等）。
    pub fn stop_net_monitor(&self) -> Result<(), String> {
        lock(&self.net).stop();
        self.log("info", "网络监控已停止");
        Ok(())
    }

    /// 对局小结（G22）：`NetMonitor` 的会话跟踪结算后进 recent（新的在前，
    /// 最多 20 条）；未监控 / 未结算时为空数组，不编造。
    #[must_use]
    pub fn recent_matches(&self) -> Vec<MatchSummaryDto> {
        lock(&self.net)
            .recent_matches()
            .iter()
            .map(MatchSummaryDto::from)
            .collect()
    }

    /// 强制 P2P 状态（实读规则，不读配置）。
    #[must_use]
    pub fn p2p_status(&self) -> P2pStatus {
        P2pStatus {
            enabled: v2_net::p2p_enabled(),
            tcp_enabled: v2_net::p2p_tcp_enabled(),
            diagnose: v2_net::p2p_diagnose(),
            exe_path: {
                #[cfg(target_os = "windows")]
                {
                    crate::tools::locate_game_bin_dir(self).map(|d| {
                        d.join(crate::tools::GAME_EXE)
                            .to_string_lossy()
                            .into_owned()
                    })
                }
                #[cfg(not(target_os = "windows"))]
                {
                    None
                }
            },
        }
    }

    /// 启用强制 P2P（Linux 上 v2-net 返回「仅 Windows」错误）。
    pub fn p2p_enable(&self, exe_path: &str, tcp_too: bool) -> Result<String, String> {
        v2_net::p2p_enable(exe_path, tcp_too).map_err(|e| e.to_string())
    }

    /// 关闭强制 P2P（Linux 上 v2-net 返回「仅 Windows」错误）。
    pub fn p2p_disable(&self) -> Result<String, String> {
        v2_net::p2p_disable().map_err(|e| e.to_string())
    }
}

/// 目标表懒加载的公共一步：空时 `TargetStore::open`（加载/播种/写盘）。
fn load_net_targets_if_needed(
    data_dir: &Path,
    guard: &mut MutexGuard<'_, Option<NetTargets>>,
) -> Result<(), String> {
    if guard.is_none() {
        let store = TargetStore::open(data_dir).map_err(|e| format!("目标表加载失败：{e}"))?;
        let next_id = store
            .targets()
            .iter()
            .map(|t| t.id)
            .max()
            .map_or(1, |m| m + 1);
        **guard = Some(NetTargets {
            targets: store.targets().to_vec(),
            next_id,
        });
    }
    Ok(())
}

/// `ProbeTarget` → `TargetDto`（`kind` 转成前端约定的字符串）。
fn target_dto(t: &ProbeTarget, last_ms: i32) -> TargetDto {
    TargetDto {
        id: t.id,
        label: t.label.clone(),
        kind: t.kind.as_str().to_string(),
        country: t.country.clone(),
        region: t.region.clone(),
        ip: t.ip.clone(),
        port: t.port,
        use_icmp: t.use_icmp,
        monitor: t.monitor,
        last_ms,
    }
}

/// `net_status` 的核心逻辑（无 State，可单测）：目标表 + 监控快照 +
/// 已测计数拼成 `NetStatus`。诚实红线：未知一律 -1/空串/false，不造假。
/// 不克隆 160 条目标表：锁内直接对目标表切片算计数（网络页与覆盖层
/// 每秒各调一次，之前每次全量克隆 160 个 `ProbeTarget` 再逐个查统计）。
/// 锁顺序：net_targets → net_last_ms → net，与 `net_target_list` 的
/// 相对顺序一致；没有代码在持 net / net_last_ms 时再拿 net_targets，
/// 不引入新的嵌套环。
pub(crate) fn net_status_inner(host: &BotHost) -> NetStatus {
    let mut guard = lock(&host.net_targets);
    if let Err(e) = load_net_targets_if_needed(&host.data_dir, &mut guard) {
        return NetStatus {
            reason: format!("目标表加载失败：{e}"),
            ..NetStatus::default()
        };
    }
    // P2-15：不用 expect；同上面加载失败分支一样返回带 reason 的 NetStatus。
    debug_assert!(guard.is_some(), "目标表加载成功后应已填入");
    let Some(store) = guard.as_ref() else {
        return NetStatus {
            reason: "目标表加载成功后仍为空（内部不一致）".to_string(),
            ..NetStatus::default()
        };
    };
    let targets = store.targets.as_slice();
    // 目标表总数只计服务器行：播种为 155 条服务器 + 5 个 GitHub 验证域
    //（`TargetStore::open` 的口径，见 v2-net `store.rs`），验证域不是服务器。
    let servers_total = targets
        .iter()
        .filter(|t| t.kind != TargetKind::Domain)
        .count() as u32;
    let (monitoring, snap, tested) = {
        let net = lock(&host.net);
        let monitoring = net.monitoring();
        let snap = net.latest_snapshot();
        // 已测数：批量测量记的数，与监控轮次里已出结果的目标数，取大者。
        let hit = targets
            .iter()
            .filter(|t| {
                let s = net.stats_for(t.id);
                s.ok + s.fail > 0
            })
            .count() as u32;
        (monitoring, snap, hit)
    };
    // 已测数只数服务器行：批量测速会把 5 个 GitHub 验证域一起测掉，
    // 若照结果条数报会出现「已测 160 / 共 155」这种自相矛盾的数。
    let measured_servers = {
        let map = lock(&host.net_last_ms);
        targets
            .iter()
            .filter(|t| t.kind != TargetKind::Domain && map.contains_key(&t.id))
            .count() as u32
    };
    let tested = tested.max(measured_servers);
    let connected = monitoring && (snap.delay_ms >= 0 || snap.server_rtt_ms >= 0);
    // 三个通道状态：从监控统计里推导（有成功样本 → ok；只有失败样本 → down；
    // 无样本/未监控 → unknown，不编造）。
    let net = lock(&host.net);
    let channel = |pred: &dyn Fn(&ProbeTarget) -> bool| -> String {
        let mut any = false;
        let mut any_ok = false;
        for t in targets.iter().filter(|t| pred(t)) {
            let s = net.stats_for(t.id);
            if s.ok + s.fail > 0 {
                any = true;
                if s.ok > 0 {
                    any_ok = true;
                }
            }
        }
        if any_ok {
            "ok".to_string()
        } else if any {
            "down".to_string()
        } else {
            "unknown".to_string()
        }
    };
    let game_channel = channel(&|t| t.kind == TargetKind::Game);
    let update_source_channel = channel(&|t| t.kind == TargetKind::Update);
    let github_channel = channel(&|t| {
        t.domain.as_deref().is_some_and(|d| {
            d == "github.com" || d == "api.github.com" || d == "raw.githubusercontent.com"
        })
    });
    drop(net);
    // G22：抓包/STUN/内存读已接线时（`capture_attached`），快照 note 里
    // 已写“抓包已接线”，不再追加未接线标注；未接线时才如实标注
    //（监控仍以 TCP/ICMP 探测跑，延迟非游戏内实测）。
    let mut note = snap.note.clone();
    let capture_attached = {
        let net = lock(&host.net);
        net.capture_attached()
    };
    if monitoring && !capture_attached && !note.contains("未接线") {
        if !note.is_empty() {
            note.push('；');
        }
        note.push_str(
            "抓包/STUN/内存读未接线：延迟为 TCP/ICMP 探测值，非游戏内实测；\
             对局流量、STUN、游戏内 ping 暂无数据",
        );
    }
    let reason = if connected {
        let remote = if snap.remote.is_empty() || snap.remote == "—" {
            snap.server_label.clone()
        } else {
            snap.remote.clone()
        };
        let region = if snap.region.is_empty() {
            "未知区域".to_string()
        } else {
            snap.region.clone()
        };
        if remote.is_empty() {
            "已连接".to_string()
        } else {
            format!("已连接：{remote}（{region}）")
        }
    } else if monitoring {
        "测量中".to_string()
    } else if tested > 0 {
        format!("监控未启动（最近一次测速已测 {tested} 个目标，游戏内抓包仅 Windows）")
    } else {
        "监控未启动".to_string()
    };
    NetStatus {
        connected,
        reason,
        servers_total,
        servers_tested: tested,
        monitoring,
        delay_ms: snap.delay_ms,
        delay_source: snap.delay_source.clone(),
        loss_pct: snap.loss_pct,
        remote: snap.remote.clone(),
        region: snap.region.clone(),
        mode: snap.mode.clone(),
        jitter_ms: snap.jitter_ms,
        up_pps: snap.up_pps,
        down_pps: snap.down_pps,
        up_kbps: snap.up_kbps,
        down_kbps: snap.down_kbps,
        peers: snap.peers,
        stun_rtt_ms: snap.stun_rtt_ms,
        via_relay: snap.via_relay,
        server_rtt_ms: snap.server_rtt_ms,
        server_label: snap.server_label.clone(),
        // 格数优先取实测延迟换算的 `bars_estimate`，没有再退到服务器 RTT 换算的 `est_bars`。
        bars: if snap.bars_estimate >= 0.0 {
            snap.bars_estimate
        } else {
            snap.est_bars
        },
        ping_status: snap.ping_status.clone(),
        tcping_ms: snap.tcping_ms,
        direction: snap.direction.clone(),
        speed_tests: snap.speed_tests.clone(),
        note,
        curve: snap.curve.clone(),
        recent_matches: host.recent_matches(),
        game_channel,
        github_channel,
        update_source_channel,
    }
}
