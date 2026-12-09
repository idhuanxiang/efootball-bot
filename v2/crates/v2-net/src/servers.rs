//! 种子服务器表。
//!
//! 来源：`src/EfootballBot/Core/System/efootball-servers.json`（C# 侧内嵌资源，
//! 来源为 ETK 本机实测清单），原样复制到 `v2/crates/v2-net/assets/`，
//! 用 [`include_str!`] 编译进二进制。
//!
//! 同步责任：服务器 IP 会过期（云厂商回收 / Konami 换区），需定期重测后
//! 更新 `assets/efootball-servers.json`，并同步回 C# 侧的同名内嵌资源，
//! 两边保持同一份清单。`data/network/servers.json` 里的用户目标表在
//! v3 迁移时会按 `ip|port` 丢弃旧种子行并用这里重灌（见 [`crate::store`]）。

use serde::{Deserialize, Serialize};

use crate::error::NetError;

/// 种子行类型：`game` 游戏服、`update` 更新服、`game-candidate` 候选服。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServerKind {
    /// 游戏服。
    #[serde(rename = "game")]
    Game,
    /// 更新服（CloudFront）。
    #[serde(rename = "update")]
    Update,
    /// 候选服（测速/转发候选）。
    #[serde(rename = "game-candidate")]
    Candidate,
}

/// 探测方式：ICMP 回显，或 TCP 建连到指定端口。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeMethod {
    /// ICMP 回显（iphlpapi，仅 Windows）。
    Icmp,
    /// TCP 建连到该端口。
    Tcp(u16),
}

impl ProbeMethod {
    /// 序列化为种子 JSON 里的 `method` 写法：`icmp` / `tcp:端口`。
    #[must_use]
    pub fn as_method_str(self) -> String {
        match self {
            Self::Icmp => "icmp".to_string(),
            Self::Tcp(port) => format!("tcp:{port}"),
        }
    }
}

impl Serialize for ProbeMethod {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_method_str())
    }
}

impl<'de> Deserialize<'de> for ProbeMethod {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(infer_method(&s, 0))
    }
}

/// 一条种子服务器。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedServer {
    /// IPv4 地址。
    pub ip: String,
    /// 端口（game 5735 / update 443）。
    pub port: u16,
    /// 服务器类型。
    #[serde(rename = "type")]
    pub kind: ServerKind,
    /// 国家代码（如 `JP`），任意播为空。
    pub country: String,
    /// 城市/地区（如 `Tokyo`）。
    pub region: String,
    /// 探测方式。
    pub method: ProbeMethod,
}

impl SeedServer {
    /// 中文显示名（`国家 · 城市`），与 C# `NetworkProbe.LocalizeLabel` 同口径；
    /// 更新服固定为 `CloudFront 更新`；无名时回退 IP。
    #[must_use]
    pub fn label(&self) -> String {
        if self.kind == ServerKind::Update {
            return "CloudFront 更新".to_string();
        }
        let label = localize_label(&self.country, &self.region);
        if label.is_empty() {
            self.ip.clone()
        } else {
            label
        }
    }
}

/// GitHub 直连验证域（配合「更新/加速」排查），与 C# `SeedDomains` 一致。
pub const SEED_DOMAINS: [&str; 5] = [
    "konami.net",
    "efootball.konami.net",
    "github.com",
    "api.github.com",
    "raw.githubusercontent.com",
];

/// 种子 JSON 里的原始行（字段名与文件一致，`type` 为保留字故映射）。
#[derive(Deserialize)]
struct SeedRow {
    #[serde(default)]
    ip: String,
    #[serde(default)]
    port: u16,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    country: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    method: String,
}

/// 按 C# `NetworkProbe.Seed` 的规则推断探测方式：
///
/// - `method` 为 `tcp:端口` → `Tcp(端口)`；
/// - `method` 为 `icmp` → `Icmp`；
/// - `method` 为空 → 端口 443/80 走 `Tcp(端口)`，其余走 `Icmp`。
#[must_use]
pub fn infer_method(method: &str, port: u16) -> ProbeMethod {
    let m = method.trim();
    if let Some(rest) = m.strip_prefix("tcp:") {
        if let Ok(p) = rest.trim().parse::<u16>() {
            return ProbeMethod::Tcp(p);
        }
        return ProbeMethod::Tcp(port);
    }
    if m.eq_ignore_ascii_case("icmp") {
        return ProbeMethod::Icmp;
    }
    if port == 443 || port == 80 {
        ProbeMethod::Tcp(port)
    } else {
        ProbeMethod::Icmp
    }
}

/// 加载内嵌种子表（155 条）。JSON 损坏时返回 [`NetError::Parse`]。
pub fn load_seed_servers() -> Result<Vec<SeedServer>, NetError> {
    let text = include_str!("../assets/efootball-servers.json");
    let rows: Vec<SeedRow> = serde_json::from_str(text)?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if r.ip.trim().is_empty() {
            continue;
        }
        let port = if r.port == 0 { 443 } else { r.port };
        let kind = match r.kind.as_str() {
            "update" => ServerKind::Update,
            "game-candidate" => ServerKind::Candidate,
            _ => ServerKind::Game,
        };
        out.push(SeedServer {
            ip: r.ip,
            port,
            kind,
            country: r.country,
            region: r.region,
            method: infer_method(&r.method, port),
        });
    }
    Ok(out)
}

/// 国家/城市中文化，与 C# `NetworkProbe.CountryZh` / `CityZh` 同表。
#[must_use]
pub fn localize_label(country: &str, region: &str) -> String {
    // 未收录的国家代码回退原文（与 C# TryGetValue 失败时取原值一致）。
    let c: &str = if country.is_empty() {
        ""
    } else {
        let zh = country_zh(country);
        if zh.is_empty() {
            country
        } else {
            zh
        }
    };
    if region.is_empty() {
        return c.to_string();
    }
    let r = city_zh(region);
    if c.is_empty() {
        r
    } else {
        format!("{c} · {r}")
    }
}

fn country_zh(code: &str) -> &'static str {
    match code {
        "AE" => "阿联酋",
        "AR" => "阿根廷",
        "AU" => "澳大利亚",
        "BE" => "比利时",
        "BR" => "巴西",
        "CA" => "加拿大",
        "CH" => "瑞士",
        "CL" => "智利",
        "DE" => "德国",
        "ES" => "西班牙",
        "FI" => "芬兰",
        "FR" => "法国",
        "GB" => "英国",
        "GR" => "希腊",
        "HK" => "中国香港",
        "ID" => "印度尼西亚",
        "IL" => "以色列",
        "IN" => "印度",
        "IT" => "意大利",
        "JP" => "日本",
        "KR" => "韩国",
        "MX" => "墨西哥",
        "MY" => "马来西亚",
        "NG" => "尼日利亚",
        "NL" => "荷兰",
        "OM" => "阿曼",
        "PE" => "秘鲁",
        "PL" => "波兰",
        "QA" => "卡塔尔",
        "SA" => "沙特",
        "SG" => "新加坡",
        "TH" => "泰国",
        "TR" => "土耳其",
        "TW" => "中国台湾",
        "US" => "美国",
        "ZA" => "南非",
        "UPDATE" => "仅更新",
        _ => "",
    }
}

fn city_zh(city: &str) -> String {
    let zh = match city {
        "Dubai" => "迪拜",
        "Buenos Aires" => "布宜诺斯艾利斯",
        "Melbourne" => "墨尔本",
        "Sydney" => "悉尼",
        "Brussels" => "布鲁塞尔",
        "Sao Paulo" => "圣保罗",
        "Montreal" => "蒙特利尔",
        "Toronto" => "多伦多",
        "Zurich" => "苏黎世",
        "Santiago" => "圣地亚哥",
        "Berlin" => "柏林",
        "Frankfurt am Main" => "法兰克福",
        "Hamburg" => "汉堡",
        "Madrid" => "马德里",
        "Helsinki" => "赫尔辛基",
        "Paris" => "巴黎",
        "London" => "伦敦",
        "Athens" => "雅典",
        "Hong Kong" => "香港",
        "Jakarta" => "雅加达",
        "Petah Tikva" => "佩塔提克瓦",
        "Tel Aviv" => "特拉维夫",
        "Delhi" => "德里",
        "Kolkata" => "加尔各答",
        "Mumbai" => "孟买",
        "Milan" => "米兰",
        "Torino" => "都灵",
        "Osaka" => "大阪",
        "Tokyo" => "东京",
        "Seoul" => "首尔",
        "Queretaro" => "克雷塔罗",
        "Kuala Lumpur" => "吉隆坡",
        "Lagos" => "拉各斯",
        "Amsterdam" => "阿姆斯特丹",
        "Muscat" => "马斯喀特",
        "Lima" => "利马",
        "Warsaw" => "华沙",
        "Doha" => "多哈",
        "Dammam" => "达曼",
        "Singapore" => "新加坡",
        "Bangkok" => "曼谷",
        "Istanbul" => "伊斯坦布尔",
        "Taipei" => "台北",
        "Ashburn" => "阿什本",
        "Columbus" => "哥伦布",
        "Council Bluffs" => "康瑟尔布拉夫斯",
        "Dallas" => "达拉斯",
        "Las Vegas" => "拉斯维加斯",
        "Los Angeles" => "洛杉矶",
        "Moncks Corner" => "蒙克斯科纳",
        "Salt Lake City" => "盐湖城",
        "The Dalles" => "达尔斯",
        "Johannesburg" => "约翰内斯堡",
        "Anycast" => "任意播",
        _ => return city.to_string(),
    };
    zh.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_table_counts_match_csharp() {
        let servers = load_seed_servers().expect("种子表应可解析");
        assert_eq!(servers.len(), 155);
        assert_eq!(
            servers
                .iter()
                .filter(|s| s.kind == ServerKind::Game)
                .count(),
            89
        );
        assert_eq!(
            servers
                .iter()
                .filter(|s| s.kind == ServerKind::Update)
                .count(),
            61
        );
        assert_eq!(
            servers
                .iter()
                .filter(|s| s.kind == ServerKind::Candidate)
                .count(),
            5
        );
    }

    #[test]
    fn method_inference_matches_csharp_rules() {
        // 空 method：443/80 走 TCP，其余走 ICMP。
        assert_eq!(infer_method("", 443), ProbeMethod::Tcp(443));
        assert_eq!(infer_method("", 80), ProbeMethod::Tcp(80));
        assert_eq!(infer_method("", 5735), ProbeMethod::Icmp);
        // 显式 method 原样采用；tcp:80 行（port 443）探 80 端口。
        assert_eq!(infer_method("tcp:5521", 5521), ProbeMethod::Tcp(5521));
        assert_eq!(infer_method("tcp:80", 443), ProbeMethod::Tcp(80));
        assert_eq!(infer_method("icmp", 5735), ProbeMethod::Icmp);
        // 种子里第一条是马德里游戏服 ICMP；空 method 的候选服（51.95.38.54:50000）
        // 按端口规则推断为 ICMP，tcp:5521 的候选服（75.45.131.224）为 Tcp(5521)。
        let servers = load_seed_servers().expect("种子表应可解析");
        assert_eq!(servers[0].method, ProbeMethod::Icmp);
        assert_eq!(servers[0].kind, ServerKind::Game);
        assert_eq!(servers[0].label(), "西班牙 · 马德里");
        let empty_cand = servers
            .iter()
            .find(|s| s.ip == "51.95.38.54")
            .expect("应有空 method 的候选服");
        assert_eq!(empty_cand.method, ProbeMethod::Icmp);
        let tcp_cand = servers
            .iter()
            .find(|s| s.ip == "75.45.131.224")
            .expect("应有 tcp:5521 的候选服");
        assert_eq!(tcp_cand.method, ProbeMethod::Tcp(5521));
    }
}
