//! 目标表持久化：`data/network/servers.json`（version 3），对齐 C# `NetworkProbe`。
//!
//! - 路径取 `v2_core::config::data_dir(exe_dir, profile)`（对应 C# `AppPaths.DataDir`，
//!   即 exe 旁 `data\`，多开为 `data\profile-{名}\`）；
//! - 缺少端口时补 443/5735；有域名的旧 Manual 项修正为 Domain，保留已有探测方式；
//! - v1 存档丢弃无 IP 的旧域名种子行；v2→v3 替换匹配旧种子的行；
//! - 只对首次创建或旧版迁移播种。保留用户删减后的列表和无法读取的原始文件。

use std::collections::HashSet;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::NetError;
use crate::servers::{load_seed_servers, ServerKind, SEED_DOMAINS};

/// 当前目标表结构版本（与 C# `Store.Version = 3` 一致）。
pub const STORE_VERSION: i32 = 3;

/// 目标类型：与 C# `ProbeTarget.Kind` 字符串一一对应。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    /// 游戏服。
    Game,
    /// 更新服。
    Update,
    /// 候选服。
    #[serde(rename = "candidate")]
    Candidate,
    /// 域名目标（测时先解析）。
    Domain,
    /// 用户手填的 IP 目标。
    #[default]
    Manual,
}

impl TargetKind {
    /// C# 侧的字符串写法。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Update => "update",
            Self::Candidate => "candidate",
            Self::Domain => "domain",
            Self::Manual => "manual",
        }
    }

    /// 从 C# 字符串还原；未知值按有无域名推断在调用方处理，这里回退 `Manual`。
    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "game" => Self::Game,
            "update" => Self::Update,
            "candidate" => Self::Candidate,
            "domain" => Self::Domain,
            _ => Self::Manual,
        }
    }
}

/// 一个探测目标（serde snake_case），与 C# `ProbeTarget` 字段一一对应。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct ProbeTarget {
    pub id: u32,
    pub label: String,
    pub kind: TargetKind,
    pub country: String,
    pub region: String,
    pub domain: Option<String>,
    pub ip: String,
    /// 端口（game=5735 走 ICMP 不通端口；update=443 走 TCP）。
    #[serde(default)]
    pub port: u16,
    pub use_icmp: bool,
    pub monitor: bool,
}

impl Default for ProbeTarget {
    fn default() -> Self {
        Self {
            id: 0,
            label: String::new(),
            kind: TargetKind::Manual,
            country: String::new(),
            region: String::new(),
            domain: None,
            ip: String::new(),
            port: 443,
            use_icmp: false,
            monitor: false,
        }
    }
}

/// 存盘文件结构。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
struct StoreFile {
    targets: Vec<ProbeTarget>,
    next_id: u32,
    version: i32,
}

impl Default for StoreFile {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            next_id: 1,
            version: 0,
        }
    }
}

/// 目标表：持有 `data_dir`，负责加载 / 迁移 / 播种 / 保存。
pub struct TargetStore {
    data_dir: PathBuf,
    targets: Vec<ProbeTarget>,
    next_id: u32,
}

impl TargetStore {
    /// 从 `data_dir/network/servers.json` 加载（不存在则新建并播种）。
    /// 仅在首次播种或迁移后写回；读取失败时保留原文件并返回错误。
    pub fn open(data_dir: &Path) -> Result<Self, NetError> {
        let mut store = Self {
            data_dir: data_dir.to_path_buf(),
            targets: Vec::new(),
            next_id: 1,
        };
        let need_reseed = store.load_file()?;
        let migrated = migrate_targets(&mut store.targets);
        if need_reseed {
            store.seed()?;
        }
        if need_reseed || migrated {
            store.save()?;
        }
        Ok(store)
    }

    /// 与 [`TargetStore::open`] 相同，但 `data_dir` 按 C# `AppPaths.DataDir`
    /// 从 exe 目录与多开 profile 推导（见 `v2_core::config::data_dir`）。
    pub fn load(exe_dir: &Path, profile: &str) -> Result<Self, NetError> {
        let dir = v2_core::config::data_dir(exe_dir, profile);
        Self::open(&dir)
    }

    /// 存盘路径：`{data_dir}/network/servers.json`。
    #[must_use]
    pub fn store_path(&self) -> PathBuf {
        self.data_dir.join("network").join("servers.json")
    }

    /// 全部目标（快照）。
    #[must_use]
    pub fn targets(&self) -> &[ProbeTarget] {
        &self.targets
    }

    /// 写盘（N6：tmp + rename 原子写，写一半崩溃不至于丢整张表）。
    /// 失败返回 Err 供调用方知晓。
    pub fn save(&self) -> Result<(), NetError> {
        let path = self.store_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let doc = StoreFile {
            targets: self.targets.clone(),
            next_id: self.next_id,
            version: STORE_VERSION,
        };
        let text = serde_json::to_string_pretty(&doc)?;
        write_atomically(&path, text.as_bytes())?;
        Ok(())
    }

    /// 新增一个目标：含 `.` 且不是纯 IP 的输入按域名处理，否则按 IP。
    /// 与 C# `Add` 一致：域名目标 `port=443`、`use_icmp=false`。
    pub fn add(&mut self, input: &str, monitor: bool) -> Result<ProbeTarget, NetError> {
        let input = input.trim();
        let is_domain = input.contains('.')
            && input.parse::<IpAddr>().is_err()
            && input.chars().any(|c| c.is_ascii_alphabetic());
        let t = ProbeTarget {
            id: self.next_id,
            label: input.to_string(),
            kind: if is_domain {
                TargetKind::Domain
            } else {
                TargetKind::Manual
            },
            country: String::new(),
            region: String::new(),
            domain: if is_domain {
                Some(input.to_string())
            } else {
                None
            },
            ip: if is_domain {
                String::new()
            } else {
                input.to_string()
            },
            port: 443,
            use_icmp: false,
            monitor,
        };
        let next = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| NetError::InvalidConfig("网络目标编号已用尽".into()))?;
        self.targets.push(t.clone());
        let old_next = std::mem::replace(&mut self.next_id, next);
        if let Err(error) = self.save() {
            self.targets.pop();
            self.next_id = old_next;
            return Err(error);
        }
        Ok(t)
    }

    /// 按 id 删除；不存在返回 false。
    pub fn remove(&mut self, id: u32) -> Result<bool, NetError> {
        let before = self.targets.clone();
        self.targets.retain(|t| t.id != id);
        if self.targets.len() == before.len() {
            return Ok(false);
        }
        if let Err(error) = self.save() {
            self.targets = before;
            return Err(error);
        }
        Ok(true)
    }

    /// 勾选 / 取消勾选实时监控；不存在时静默忽略。
    pub fn set_monitor(&mut self, id: u32, on: bool) -> Result<(), NetError> {
        if let Some(index) = self.targets.iter().position(|t| t.id == id) {
            let previous = self.targets[index].monitor;
            if previous != on {
                self.targets[index].monitor = on;
                if let Err(error) = self.save() {
                    self.targets[index].monitor = previous;
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// 按 IP 反查中文地区：先精确匹配种子表，再退到同 /24 前缀的种子
    /// （AWS 同区域大段相邻；C# 用 `/16` 前缀写法取到最后一个点前，
    /// 即前三个 octet，这里同义）。
    #[must_use]
    pub fn region_for(&self, ip: &str) -> Option<String> {
        if let Some(t) = self
            .targets
            .iter()
            .find(|t| t.ip == ip && t.kind != TargetKind::Domain)
        {
            return Some(t.label.clone());
        }
        let dot = ip.rfind('.')?;
        if dot == 0 {
            return None;
        }
        let prefix = &ip[..dot];
        let near = self.targets.iter().find(|t| {
            t.kind != TargetKind::Domain
                && t.ip.len() > prefix.len()
                && t.ip.starts_with(prefix)
                && t.ip.as_bytes().get(prefix.len()) == Some(&b'.')
        })?;
        Some(format!("{}（附近）", near.label))
    }

    /// Read and migrate only an actual legacy file. Read/parse errors preserve it.
    fn load_file(&mut self) -> Result<bool, NetError> {
        let path = self.store_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        let doc: StoreFile = serde_json::from_str(text.strip_prefix('\u{FEFF}').unwrap_or(&text))?;
        if doc.version > STORE_VERSION {
            return Err(NetError::InvalidConfig(
                "目标表由更新版本写入，未改动原文件".into(),
            ));
        }
        self.targets = doc.targets;
        if doc.version < 2 {
            self.targets.retain(|t| !t.ip.is_empty());
        }
        if doc.version < STORE_VERSION {
            self.drop_old_seed_rows();
        }
        let min_next = self
            .targets
            .iter()
            .map(|t| t.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| NetError::InvalidConfig("网络目标编号已用尽".into()))?;
        self.next_id = doc.next_id.max(min_next);
        Ok(doc.version < STORE_VERSION)
    }

    /// v3 迁移：把旧存档里的种子行（按 IP+端口精确匹配）丢掉重灌。
    fn drop_old_seed_rows(&mut self) {
        let Ok(seeds) = load_seed_servers() else {
            return;
        };
        let keys: HashSet<(String, u16)> = seeds
            .iter()
            .filter(|r| !r.ip.trim().is_empty())
            .map(|r| (r.ip.clone(), if r.port == 0 { 443 } else { r.port }))
            .collect();
        if keys.is_empty() {
            return;
        }
        self.targets
            .retain(|t| t.domain.is_some() || !keys.contains(&(t.ip.clone(), t.port)));
    }

    /// 重灌种子：155 条服务器（按 ip|port 去重）+ 5 个 GitHub 验证域。
    fn seed(&mut self) -> Result<(), NetError> {
        if let Ok(rows) = load_seed_servers() {
            for r in rows {
                if r.ip.trim().is_empty() {
                    continue;
                }
                let port = match r.method {
                    crate::servers::ProbeMethod::Tcp(port) if port != 0 => port,
                    _ => {
                        if r.port == 0 {
                            443
                        } else {
                            r.port
                        }
                    }
                };
                if self.targets.iter().any(|t| t.ip == r.ip && t.port == port) {
                    continue;
                }
                let kind = match r.kind {
                    ServerKind::Game => TargetKind::Game,
                    ServerKind::Update => TargetKind::Update,
                    ServerKind::Candidate => TargetKind::Candidate,
                };
                let use_icmp = matches!(r.method, crate::servers::ProbeMethod::Icmp);
                let label = r.label();
                self.targets.push(ProbeTarget {
                    id: self.next_id,
                    label,
                    kind,
                    country: r.country,
                    region: r.region,
                    domain: None,
                    ip: r.ip,
                    port,
                    use_icmp,
                    monitor: false,
                });
                self.next_id = self
                    .next_id
                    .checked_add(1)
                    .ok_or_else(|| NetError::InvalidConfig("网络目标编号已用尽".into()))?;
            }
        }
        for d in SEED_DOMAINS {
            if self.targets.iter().any(|t| t.domain.as_deref() == Some(d)) {
                continue;
            }
            self.targets.push(ProbeTarget {
                id: self.next_id,
                label: d.to_string(),
                kind: TargetKind::Domain,
                domain: Some(d.to_string()),
                port: 443,
                use_icmp: false,
                monitor: false,
                ..ProbeTarget::default()
            });
            self.next_id = self
                .next_id
                .checked_add(1)
                .ok_or_else(|| NetError::InvalidConfig("网络目标编号已用尽".into()))?;
        }
        Ok(())
    }
}

/// 原子写文件：先写同目录 tmp 文件再 rename 覆盖（N6）。
/// 写一半崩溃时旧文件仍完整；rename 本身是原子操作。
/// tmp 名带进程号 + 单调计数，避免多进程/多线程并发写盘时互相抢同一个 tmp。
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), NetError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = path.with_extension(format!("json.tmp.{}-{n}", std::process::id()));
    let result = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(NetError::from)
}

/// 补齐缺失端口和旧域名类型，不覆盖已经选择的探测方式。
#[must_use]
pub fn migrate_targets(targets: &mut [ProbeTarget]) -> bool {
    let mut touched = false;
    for t in targets.iter_mut() {
        if t.port == 0 {
            t.port = if t.kind == TargetKind::Game {
                5735
            } else {
                443
            };
            touched = true;
        }
        if t.kind == TargetKind::Manual && t.domain.is_some() {
            t.kind = TargetKind::Domain;
            touched = true;
        }
    }
    touched
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_data_dir() -> PathBuf {
        let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("v2-net-store-test-{n}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("应能建临时目录");
        dir
    }

    #[test]
    fn fresh_store_seeds_155_servers_plus_5_domains() {
        let dir = temp_data_dir();
        let store = TargetStore::open(&dir).expect("新建目标表应成功");
        // 155 条服务器 + 5 个验证域。
        assert_eq!(store.targets().len(), 160);
        assert_eq!(
            store
                .targets()
                .iter()
                .filter(|t| t.kind == TargetKind::Game)
                .count(),
            89
        );
        assert_eq!(
            store
                .targets()
                .iter()
                .filter(|t| t.kind == TargetKind::Update)
                .count(),
            61
        );
        assert_eq!(
            store
                .targets()
                .iter()
                .filter(|t| t.kind == TargetKind::Candidate)
                .count(),
            5
        );
        assert_eq!(
            store
                .targets()
                .iter()
                .filter(|t| t.kind == TargetKind::Domain)
                .count(),
            5
        );
        // 存盘文件为 version 3。
        let text = fs::read_to_string(store.store_path()).expect("应有存盘文件");
        let doc: serde_json::Value = serde_json::from_str(&text).expect("存盘应为合法 JSON");
        assert_eq!(doc["version"], 3);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn add_remove_set_monitor_roundtrip() {
        let dir = temp_data_dir();
        let mut store = TargetStore::open(&dir).expect("新建目标表应成功");
        let t = store.add("example.com", true).unwrap();
        assert_eq!(t.kind, TargetKind::Domain);
        assert_eq!(t.domain.as_deref(), Some("example.com"));
        assert!(t.monitor);
        let ip = store.add("1.2.3.4", false).unwrap();
        assert_eq!(ip.kind, TargetKind::Manual);
        assert_eq!(ip.ip, "1.2.3.4");
        store.set_monitor(ip.id, true).unwrap();
        assert!(
            store
                .targets()
                .iter()
                .find(|x| x.id == ip.id)
                .unwrap()
                .monitor
        );
        assert!(store.remove(t.id).unwrap());
        assert!(!store.remove(t.id).unwrap());
        // 重载后手填目标保留。
        let reloaded = TargetStore::open(&dir).expect("重载应成功");
        assert!(reloaded.targets().iter().any(|x| x.id == ip.id));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migrate_does_not_flip_user_added_targets() {
        // 保留已有 TCP/ICMP 设置，不论目标是否匹配种子；仍补齐缺端口和旧域名类型。
        let seeds = load_seed_servers().expect("应能读种子表");
        let seed_row = seeds
            .iter()
            .find(|r| {
                let p = if r.port == 0 { 443 } else { r.port };
                p != 443 && p != 80
            })
            .expect("应有非标端口种子行");
        let mut rows = vec![
            ProbeTarget {
                id: 1,
                label: "用户自加".to_string(),
                kind: TargetKind::Manual,
                ip: "203.0.113.9".to_string(),
                port: 5735,
                use_icmp: false,
                ..ProbeTarget::default()
            },
            ProbeTarget {
                id: 2,
                label: "种子行".to_string(),
                kind: TargetKind::Game,
                ip: seed_row.ip.clone(),
                port: if seed_row.port == 0 {
                    443
                } else {
                    seed_row.port
                },
                use_icmp: false,
                ..ProbeTarget::default()
            },
            ProbeTarget {
                id: 3,
                label: "缺端口".to_string(),
                kind: TargetKind::Manual,
                ip: "203.0.113.10".to_string(),
                port: 0,
                use_icmp: false,
                ..ProbeTarget::default()
            },
            ProbeTarget {
                id: 4,
                label: "域名标 manual".to_string(),
                kind: TargetKind::Manual,
                domain: Some("example.com".to_string()),
                ..ProbeTarget::default()
            },
        ];
        assert!(migrate_targets(&mut rows));
        assert!(!rows[0].use_icmp, "用户自加行不应被翻转 use_icmp");
        assert!(!rows[1].use_icmp, "现有种子行的探测方式也不应被覆盖");
        assert_eq!(rows[2].port, 443);
        assert_eq!(rows[3].kind, TargetKind::Domain);
        // 再次迁移是幂等的（不再改动）。
        assert!(!migrate_targets(&mut rows));
    }

    #[test]
    fn invalid_file_is_preserved_instead_of_reseeded() {
        let dir = temp_data_dir();
        let path = dir.join("network").join("servers.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"invalid JSON").unwrap();
        assert!(TargetStore::open(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid JSON");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_save_rolls_back_mutations() {
        let dir = temp_data_dir();
        let mut store = TargetStore::open(&dir).unwrap();
        let network = dir.join("network");
        fs::remove_dir_all(&network).unwrap();
        fs::write(&network, b"not a directory").unwrap();
        let before = store.targets().to_vec();
        let id = before[0].id;
        let next_id = store.next_id;
        assert!(store.add("127.0.0.1", false).is_err());
        assert!(store.remove(id).is_err());
        assert!(store.set_monitor(id, !before[0].monitor).is_err());
        assert_eq!(before, store.targets());
        assert_eq!(store.next_id, next_id);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tcp_presets_stay_tcp_and_explicit_probe_port_is_used() {
        let dir = temp_data_dir();
        let store = TargetStore::open(&dir).unwrap();
        let first = store.targets().to_vec();
        let restarted = TargetStore::open(&dir).unwrap();
        assert_eq!(first, restarted.targets());
        for seed in load_seed_servers().unwrap() {
            if let crate::servers::ProbeMethod::Tcp(port) = seed.method {
                assert!(first
                    .iter()
                    .any(|t| t.ip == seed.ip && t.port == port && !t.use_icmp));
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn absent_game_port_is_migrated_without_changing_transport() {
        let dir = temp_data_dir();
        let path = dir.join("network").join("servers.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, br#"{"version":3,"targets":[{"id":1,"kind":"game","ip":"127.0.0.1","use_icmp":false}]}"#).unwrap();
        let store = TargetStore::open(&dir).unwrap();
        assert_eq!(store.targets().len(), 1);
        assert_eq!(store.targets()[0].port, 5735);
        assert!(!store.targets()[0].use_icmp);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn region_for_exact_and_nearby() {
        let dir = temp_data_dir();
        let store = TargetStore::open(&dir).expect("新建目标表应成功");
        // 种子第一条：34.175.145.144 马德里。
        assert_eq!(
            store.region_for("34.175.145.144").as_deref(),
            Some("西班牙 · 马德里")
        );
        let near = store.region_for("34.175.145.200");
        assert!(
            near.is_some_and(|s| s.contains("附近")),
            "同 /24 前缀应返回附近地区"
        );
        assert!(store.region_for("203.0.113.1").is_none());
        fs::remove_dir_all(&dir).ok();
    }
}
