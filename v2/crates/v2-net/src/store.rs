//! 目标表持久化：`data/network/servers.json`（version 3），对齐 C# `NetworkProbe`。
//!
//! - 路径取 `v2_core::config::data_dir(exe_dir, profile)`（对应 C# `AppPaths.DataDir`，
//!   即 exe 旁 `data\`，多开为 `data\profile-{名}\`）；
//! - 迁移规则（C# `Migrate` + `Load`）：缺 port 补 443/5735、缺 kind 按有无域名推断、
//!   非 443/80 端口且无域名时补 ICMP 标记；v1 存档丢弃无 IP 的旧域名种子行；
//!   v2→v3 丢弃旧种子行（按 `ip|port` 精确匹配）后重灌，手填目标保留；
//! - 目标数 < 10 或刚做过 v3 迁移时重灌种子（含 155 条服务器 + 5 个验证域）。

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
    /// 内部先做迁移，再按需重灌种子，最后保存。
    pub fn open(data_dir: &Path) -> Result<Self, NetError> {
        let mut store = Self {
            data_dir: data_dir.to_path_buf(),
            targets: Vec::new(),
            next_id: 1,
        };
        let need_reseed = store.load_file();
        store.migrate();
        if need_reseed || store.targets.len() < 10 {
            store.seed();
        }
        store.save()?;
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

    /// 写盘（失败静默吞掉，与 C# `Save` 的 try/catch 一致：返回 Err 供调用方知晓，
    /// 但 [`TargetStore::open`] 之外的调用点可忽略）。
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
        fs::write(&path, text)?;
        Ok(())
    }

    /// 新增一个目标：含 `.` 且不是纯 IP 的输入按域名处理，否则按 IP。
    /// 与 C# `Add` 一致：域名目标 `port=443`、`use_icmp=false`。
    pub fn add(&mut self, input: &str, monitor: bool) -> ProbeTarget {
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
        self.next_id += 1;
        self.targets.push(t.clone());
        let _ = self.save();
        t
    }

    /// 按 id 删除；不存在返回 false。
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.targets.len();
        self.targets.retain(|t| t.id != id);
        let removed = self.targets.len() < before;
        if removed {
            let _ = self.save();
        }
        removed
    }

    /// 勾选 / 取消勾选实时监控；不存在时静默忽略。
    pub fn set_monitor(&mut self, id: u32, on: bool) {
        if let Some(t) = self.targets.iter_mut().find(|t| t.id == id) {
            t.monitor = on;
            let _ = self.save();
        }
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

    /// 读盘并做版本相关的行级处理。返回「是否需要重灌种子」。
    /// 文件不存在或损坏 → 空表（损坏时按 C# 行为视为全新表，由播种补齐）。
    fn load_file(&mut self) -> bool {
        let path = self.store_path();
        let Ok(text) = fs::read_to_string(&path) else {
            return false;
        };
        let Ok(doc) = serde_json::from_str::<StoreFile>(&text) else {
            self.targets = Vec::new();
            return false;
        };
        self.targets = doc.targets;
        // v1 存档（只有域名种子、缺 Kind/Port/ICMP 字段）：丢旧域名种子、保留用户手填 IP。
        if doc.version < 2 {
            self.targets.retain(|t| !t.ip.is_empty());
        }
        // v2 → v3：种子表改为中文名，旧种子行丢弃后由 Seed() 重灌（手填目标保留）。
        let need_reseed = doc.version < STORE_VERSION;
        if need_reseed {
            self.drop_old_seed_rows();
        }
        self.next_id = self.targets.iter().map(|t| t.id).max().map_or(1, |m| m + 1);
        need_reseed
    }

    /// 旧格式迁移：Port 缺省补 443（game 补 5735）、Kind 缺省按有无域名推断、
    /// 非 443/80 端口且无域名时补 ICMP 标记。
    ///
    /// 注：缺失的 `kind` 在反序列化时落为默认 `Manual`，无法与用户手填的
    /// manual 区分；这里只把「有域名却标 manual」的行纠为 `Domain`
    /// （C# 侧 `Kind` 为空时按有无域名推断的等价实现）。
    fn migrate(&mut self) {
        let mut touched = false;
        for t in &mut self.targets {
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
            if !t.use_icmp && t.port != 443 && t.port != 80 && t.domain.is_none() {
                t.use_icmp = true;
                touched = true;
            }
        }
        if touched {
            let _ = self.save();
        }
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
    fn seed(&mut self) {
        if let Ok(rows) = load_seed_servers() {
            for r in rows {
                if r.ip.trim().is_empty() {
                    continue;
                }
                let port = if r.port == 0 { 443 } else { r.port };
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
                self.next_id += 1;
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
            self.next_id += 1;
        }
        let _ = self.save();
    }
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
        let t = store.add("example.com", true);
        assert_eq!(t.kind, TargetKind::Domain);
        assert_eq!(t.domain.as_deref(), Some("example.com"));
        assert!(t.monitor);
        let ip = store.add("1.2.3.4", false);
        assert_eq!(ip.kind, TargetKind::Manual);
        assert_eq!(ip.ip, "1.2.3.4");
        store.set_monitor(ip.id, true);
        assert!(
            store
                .targets()
                .iter()
                .find(|x| x.id == ip.id)
                .unwrap()
                .monitor
        );
        assert!(store.remove(t.id));
        assert!(!store.remove(t.id));
        // 重载后手填目标保留。
        let reloaded = TargetStore::open(&dir).expect("重载应成功");
        assert!(reloaded.targets().iter().any(|x| x.id == ip.id));
        fs::remove_dir_all(&dir).ok();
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
