//! 捕获后端偏好记录（C# `CaptureBackendMemory` 的 v2 版）。
//!
//! 文件：`{data_dir}/capture-backend.json`，内容与 C# 同形：
//! `{"kind":"gdi","reason":"...","at":"2026-12-04T09:00:00Z","hits":0}`。
//! 用途：GDI 出帧正常时把判定落盘，下次启动直接走已验证的后端，
//! 不用每次都把 WGC → DXGI → GDI 的探测链完整撞一遍。
//! 衰减规则与 C# 一致：GDI 判定 7 天过期或复用满 20 次后强制重探；
//! WGC/WARP 是已验证能出帧的后端，不衰减。
//! 读写全部容错：文件缺失/损坏/内容非法一律当作“无偏好”，走完整探测链；
//! 写盘失败静默——记忆只是加速，不是正确性依赖。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 偏好文件相对数据目录的文件名（与 C# `capture-backend.json` 同名）。
pub const BACKEND_MEMORY_FILE: &str = "capture-backend.json";
/// GDI 判定的有效期（与 C# `CaptureBackendMemory.ReprobeAfter` 一致）。
pub const REPROBE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);
/// 同一个 GDI 判定最多直接复用次数（与 C# `CaptureBackendMemory.MaxHits` 一致）。
pub const MAX_HITS: u32 = 20;

/// 捕获后端种类（与 C# `CaptureBackendKind` 对应；v2 没有 WARP 后端，
/// 读到 `"warp"` 时按 WGC 处理，由调用方走 WGC → DXGI → GDI 链）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureBackendKind {
    Wgc,
    Warp,
    Gdi,
}

impl CaptureBackendKind {
    /// 文件里的 kind 字符串（与 C# 的 `"wgc"` / `"warp"` / `"gdi"` 一致）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wgc => "wgc",
            Self::Warp => "warp",
            Self::Gdi => "gdi",
        }
    }

    /// 解析 kind 字符串；非法值返回 `None`（调用方当作无偏好）。
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wgc" => Some(Self::Wgc),
            "warp" => Some(Self::Warp),
            "gdi" => Some(Self::Gdi),
            _ => None,
        }
    }
}

/// 一条偏好记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendMemoryEntry {
    pub kind: CaptureBackendKind,
    pub reason: Option<String>,
    pub at: SystemTime,
    pub hits: u32,
}

impl BackendMemoryEntry {
    /// 这条判定是否该作废重探。只对 GDI 生效（与 C# `ShouldReprobe` 一致）。
    #[must_use]
    pub fn should_reprobe(&self, now: SystemTime) -> bool {
        if self.kind != CaptureBackendKind::Gdi {
            return false;
        }
        if self.hits >= MAX_HITS {
            return true;
        }
        match now.duration_since(self.at) {
            Ok(age) => age > REPROBE_AFTER,
            Err(_) => false, // 记录时间在未来：时钟回拨，当作未过期
        }
    }
}

/// 偏好文件完整路径。
#[must_use]
pub fn memory_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKEND_MEMORY_FILE)
}

/// 读取上次判定。文件缺失/损坏/内容非法返回 `None`（走完整探测链）。
#[must_use]
pub fn load(data_dir: &Path) -> Option<BackendMemoryEntry> {
    let text = std::fs::read_to_string(memory_path(data_dir)).ok()?;
    parse_entry(&text)
}

/// 写入判定（原子写：tmp + rename；失败静默）。
/// 同一后端的再次确认不刷新判定时间与命中数（与 C# `Save` 一致：
/// 判定时间代表“这个后端是唯一可用结论”第一次成立的时刻，那才是该过期的东西）。
pub fn save(data_dir: &Path, kind: CaptureBackendKind, reason: &str) {
    let now = SystemTime::now();
    let prev = load(data_dir);
    let (at, hits) = match prev {
        Some(p) if p.kind == kind && !p.should_reprobe(now) => (p.at, p.hits),
        _ => (now, 0),
    };
    save_state(data_dir, kind, reason, at, hits);
}

/// 消费一次记忆（仅 GDI 计数；写回失败静默）。
pub fn note_hit(data_dir: &Path) {
    let Some(entry) = load(data_dir) else {
        return;
    };
    if entry.kind != CaptureBackendKind::Gdi {
        return;
    }
    save_state(
        data_dir,
        CaptureBackendKind::Gdi,
        entry.reason.as_deref().unwrap_or(""),
        entry.at,
        entry.hits.saturating_add(1),
    );
}

fn save_state(data_dir: &Path, kind: CaptureBackendKind, reason: &str, at: SystemTime, hits: u32) {
    let Ok(()) = std::fs::create_dir_all(data_dir) else {
        return;
    };
    let path = memory_path(data_dir);
    let text = format_entry(kind, reason, at, hits);
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text.as_bytes()).is_err() {
        return;
    }
    let _ = std::fs::rename(&tmp, &path);
}

fn format_entry(kind: CaptureBackendKind, reason: &str, at: SystemTime, hits: u32) -> String {
    let mut s = String::from("{\"kind\":\"");
    s.push_str(kind.as_str());
    s.push_str("\",\"reason\":\"");
    s.push_str(&json_escape(reason));
    s.push_str("\",\"at\":\"");
    s.push_str(&format_iso8601_utc(at));
    s.push_str("\",\"hits\":");
    s.push_str(&hits.to_string());
    s.push('}');
    s
}

/// 最小 JSON 解析：只取 `kind` / `reason` / `at` / `hits` 四个字段；
/// 任意字段缺失或非法（除 reason 外）即返回 `None`。
/// `at` 接受 ISO 8601（`2026-12-04T09:00:00Z`，C# 写法）或纯 epoch 秒数。
fn parse_entry(text: &str) -> Option<BackendMemoryEntry> {
    let kind = json_string_field(text, "kind").and_then(|k| CaptureBackendKind::parse(&k))?;
    let reason = json_string_field(text, "reason");
    let at_raw = json_string_field(text, "at")
        .or_else(|| json_number_field(text, "at").map(|n| n.to_string()));
    let at = at_raw.and_then(|a| parse_time(&a))?;
    let hits = json_number_field(text, "hits").unwrap_or(0);
    Some(BackendMemoryEntry {
        kind,
        reason,
        at,
        hits,
    })
}

fn parse_time(s: &str) -> Option<SystemTime> {
    if let Ok(secs) = s.parse::<u64>() {
        return SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs));
    }
    parse_iso8601_utc(s)
}

/// 解析 `YYYY-MM-DDTHH:MM:SSZ`（允许 `+00:00` 后缀与小数秒，统一按 UTC 计）。
fn parse_iso8601_utc(s: &str) -> Option<SystemTime> {
    let s = s.strip_suffix('Z').unwrap_or(s);
    let s = s.split(['+', '.']).next()?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day) = (
        d.next()?.parse::<u64>().ok()?,
        d.next()?.parse::<u64>().ok()?,
        d.next()?.parse::<u64>().ok()?,
    );
    let mut t = time.split(':');
    let (hh, mm, ss) = (
        t.next()?.parse::<u64>().ok()?,
        t.next()?.parse::<u64>().ok()?,
        t.next()?.parse::<u64>().ok()?,
    );
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || day == 0
        || day > 31
        || hh > 23
        || mm > 59
        || ss > 60
    {
        return None;
    }
    let days = days_from_civil(y, m, day)?;
    let secs = days
        .checked_mul(86400)?
        .checked_add(hh * 3600 + mm * 60 + ss)?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

/// Howard Hinnant 的 days-from-civil（1970-01-01 起算天数），无 chrono 也能算 UTC 日期。
fn days_from_civil(y: u64, m: u64, d: u64) -> Option<u64> {
    let y = if m <= 2 { y.checked_sub(1)? } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    u64::try_from(era * 146097 + doe - 719468).ok()
}

/// `SystemTime` → `YYYY-MM-DDTHH:MM:SSZ`（UTC）。
fn format_iso8601_utc(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86400;
    let rem = secs % 86400;
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil-from-days（Howard Hinnant）。
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// 取 `"key":"value"` 里的 value（支持 `\"` / `\\` / `\n` 等转义）。
fn json_string_field(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut rest = text;
    loop {
        let i = rest.find(&pat)?;
        let after = &rest[i + pat.len()..];
        let after = after.trim_start();
        let after = after.strip_prefix(':')?.trim_start();
        if !after.starts_with('"') {
            let ch = after.chars().next()?;
            rest = &after[ch.len_utf8()..];
            continue;
        }
        let mut out = String::new();
        let mut chars = after[1..].chars();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code)?);
                    }
                    _ => return None,
                },
                c => out.push(c),
            }
        }
    }
}

/// 取 `"key":123` 里的数字（无符号整数）。
fn json_number_field(text: &str, key: &str) -> Option<u32> {
    let pat = format!("\"{key}\"");
    let mut rest = text;
    loop {
        let i = rest.find(&pat)?;
        let after = &rest[i + pat.len()..];
        let after = after.trim_start();
        let after = after.strip_prefix(':')?.trim_start();
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            let ch = after.chars().next()?;
            rest = &after[ch.len_utf8()..];
            continue;
        }
        return digits.parse().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "v2-vision-backendmem-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_save_load_and_note_hit() {
        let dir = tmp_dir("rt");
        assert_eq!(load(&dir), None);
        save(&dir, CaptureBackendKind::Gdi, "WGC 无帧，GDI 出帧");
        let e = load(&dir).expect("应读回刚保存的偏好");
        assert_eq!(e.kind, CaptureBackendKind::Gdi);
        assert_eq!(e.reason.as_deref(), Some("WGC 无帧，GDI 出帧"));
        assert_eq!(e.hits, 0);
        assert!(!e.should_reprobe(SystemTime::now()));
        note_hit(&dir);
        assert_eq!(load(&dir).unwrap().hits, 1);
        // 同一后端再次 Save 不刷新时间与命中数。
        save(&dir, CaptureBackendKind::Gdi, "再次确认");
        assert_eq!(load(&dir).unwrap().hits, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_ignored_not_fatal() {
        let dir = tmp_dir("corrupt");
        std::fs::write(dir.join(BACKEND_MEMORY_FILE), "{kind: gdi, broken").unwrap();
        assert_eq!(load(&dir), None);
        std::fs::write(
            dir.join(BACKEND_MEMORY_FILE),
            "{\"kind\":\"nope\",\"at\":0}",
        )
        .unwrap();
        assert_eq!(load(&dir), None);
        assert_eq!(json_string_field(r#"{"kind": "#, "kind"), None);
        assert_eq!(json_number_field(r#"{"hits": "#, "hits"), None);
        // A non-ASCII value immediately after the colon must not panic on a char boundary.
        std::fs::write(dir.join(BACKEND_MEMORY_FILE), "{\"kind\": 测试}").unwrap();
        assert_eq!(load(&dir), None);
        std::fs::write(
            dir.join(BACKEND_MEMORY_FILE),
            "{\"kind\":\"gdi\",\"at\":\"2026-12-04T09:00:00Z\",\"hits\":测试}",
        )
        .unwrap();
        assert_eq!(load(&dir).map(|e| e.hits), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gdi_entry_expires_after_7d_or_20_hits() {
        let old = BackendMemoryEntry {
            kind: CaptureBackendKind::Gdi,
            reason: None,
            at: SystemTime::now() - Duration::from_secs(8 * 24 * 3600),
            hits: 0,
        };
        assert!(old.should_reprobe(SystemTime::now()));
        let many = BackendMemoryEntry {
            kind: CaptureBackendKind::Gdi,
            reason: None,
            at: SystemTime::now(),
            hits: 20,
        };
        assert!(many.should_reprobe(SystemTime::now()));
        let wgc = BackendMemoryEntry {
            kind: CaptureBackendKind::Wgc,
            reason: None,
            at: SystemTime::now() - Duration::from_secs(30 * 24 * 3600),
            hits: 99,
        };
        assert!(!wgc.should_reprobe(SystemTime::now()), "WGC 不衰减");
        let _ = std::fs::remove_dir_all(tmp_dir("unused"));
    }

    #[test]
    fn iso8601_roundtrip() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000);
        let s = format_iso8601_utc(t);
        assert_eq!(parse_iso8601_utc(&s), Some(t));
        assert_eq!(parse_time("1765000000"), Some(t));
    }
}
