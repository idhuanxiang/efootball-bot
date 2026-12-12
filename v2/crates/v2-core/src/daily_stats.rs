//! daily-stats.json：与 C# `DailyStatsStore`
//!（`src/EfootballBot/Core/System/DailyStatsStore.cs`）1:1。
//!
//! 对齐要点：
//! - 落盘结构：`{"Days": {"yyyy-MM-dd": {"Matches","KeyMatches","PlayersMaxed","Seconds"[,"Modes"]}},
//!   "LastMode": "..."}`；写盘用紧凑 JSON（C# `JsonSerializer.Serialize` 默认不缩进）；
//!   `Modes` 是 B1 的 v2 扩展（模式 id → 当天该模式的场次/时长）：空时不写盘，
//!   旧文件没有该字段时按空处理；C# 读到未知字段会丢弃、写回时不写出——
//!   所以模式分桶只在跑 v2 期间累积，中间跑一次 v1 写盘会丢掉 Modes
//!   （四项合计不受影响，仍由两侧共同维护）；
//! - 文件损坏时忽略并重建，绝不影响挂机（C# `Load` 的 catch-all；注意与 config.json
//!   不同：损坏的 daily-stats.json **不**改名 `.bad`，直接丢弃）；
//! - 只保留最近 60 天；每秒的统计快照经 `observe` 折算成增量累加，
//!   两次观测间隔超过 5 秒视为休眠/卡顿，不计入运行时长；
//! - `flush` 每 30 秒最多一次，会话结束立即落盘。
//!
//! 与 C# 的已知差异：C# 用**本地时间**取日期键；这里用 UTC 日期键再加一个可配置的
//! `utc_offset_secs`（调用方传入系统本地时区偏移，见 [`DailyStatsStore::with_utc_offset`]）。
//! 默认偏移 0（UTC），Tauri 侧应按本机时区设置，否则跨午夜附近的天数归属会差一天。
//! 另外 C# `Days` 写盘保持插入顺序，serde_json 默认 `Map`（BTreeMap）写盘按键排序，
//! 语义相同，字节顺序不同。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use crate::DailyStatsWriter;

/// 只保留最近这么多天，对应 `DailyStatsStore.KeepDays = 60`。
pub const KEEP_DAYS: i64 = 60;

/// 两次落盘的最短间隔，对应 `DailyStatsStore.FlushInterval = 30s`。
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(30);

/// 两次观测间隔超过它视为休眠/卡顿，不计入运行时长（C# `MaxGap = 5s`）。
const MAX_GAP: Duration = Duration::from_secs(5);

/// 某一天里某一个模式的累计（B1：按模式分桶；只记场次与时长——
/// 关键场次/满级人数不按模式拆，过滤视图里这两项为 0）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ModeStat {
    pub matches: i32,
    pub seconds: f64,
}

/// 某一天的累计挂机数据，对应 C# `DayStat`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DayStat {
    pub matches: i32,
    pub key_matches: i32,
    pub players_maxed: i32,
    pub seconds: f64,
    /// 按模式分桶（B1，v2 扩展，见模块文档）：模式 id → 当天该模式的
    /// 场次/时长。空时不写盘（旧文件 / C# 写盘的文件读回即空）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<String, ModeStat>,
}

/// 落盘结构：按 yyyy-MM-dd 分天 + 最近一次运行的模块 id，对应 C# `DailyStatsData`。
///
/// 注意：与 `AppConfig` 不同，这里**不**保留未知字段——C# 的
/// `JsonSerializer.Deserialize<DailyStatsData>` 同样会丢弃未知字段，写回时也不写出。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DailyStatsData {
    #[serde(default, deserialize_with = "days_null_tolerant")]
    pub days: BTreeMap<String, DayStat>,
    pub last_mode: String,
}

/// `Days` 反序列化：整个 `Days` 为 null → 空；某天的值为 null → 只跳过那一天、
/// 其它天保留（与 C# 的“只坏那一天”同口径；旧行为是整份文件判损坏、全部历史丢失）。
/// 其它类型错误（如某天是数字）仍判损坏、整份从零开始（与 C# catch-all 同口径）。
fn days_null_tolerant<'de, D>(deserializer: D) -> Result<BTreeMap<String, DayStat>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let map =
        Option::<BTreeMap<String, Option<DayStat>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(map
        .into_iter()
        .filter_map(|(k, v)| v.map(|day| (k, day)))
        .collect())
}

impl DailyStatsData {
    /// 从 JSON 文本解析（损坏返回 `Err`，调用方按“从零开始”处理）。
    /// 行首 UTF-8 BOM 先去掉（Windows 记事本默认带 BOM 保存，否则整份历史静默丢失）。
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text.strip_prefix('\u{FEFF}').unwrap_or(text))
    }

    /// 序列化为紧凑 JSON（与 C# 写盘格式一致）。
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// 民用日期（年/月/日），不依赖 chrono：天数换算用 Howard Hinnant 的 civil 算法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CalDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl CalDate {
    /// 从 Unix 纪元起的天数换算（1970-01-01 = 0，可为负）。
    #[must_use]
    pub fn from_unix_days(z: i64) -> Self {
        let z = z + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = if m <= 2 { y + 1 } else { y } as i32;
        Self {
            year: y,
            month: m,
            day: d,
        }
    }

    /// 换算为 Unix 纪元起的天数。
    #[must_use]
    pub fn to_unix_days(self) -> i64 {
        let y = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        } as i64;
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = if self.month > 2 {
            self.month - 3
        } else {
            self.month + 9
        } as i64;
        let doy = (153 * mp + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// 加减天数（可为负）。
    #[must_use]
    pub fn add_days(self, n: i64) -> Self {
        Self::from_unix_days(self.to_unix_days() + n)
    }

    /// C# `Key(DateTime)`：`yyyy-MM-dd`（年补足 4 位）。
    #[must_use]
    pub fn key(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// 从系统时间换算日期；`utc_offset_secs` 为本地时区相对 UTC 的秒数
    ///（如东八区为 28800；为 0 时即 UTC 日期）。
    #[must_use]
    pub fn from_system_time(now: SystemTime, utc_offset_secs: i64) -> Self {
        let secs = now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_else(|e| -(e.duration().as_secs() as i64));
        Self::from_unix_days((secs + utc_offset_secs).div_euclid(86_400))
    }
}

/// 每日汇总存储，对应 C# `DailyStatsStore`。
///
/// 纯逻辑、可单测：时间由调用方传入。
pub struct DailyStatsStore {
    persistence: Persistence,
    data: DailyStatsData,
    dirty: bool,
    last_flush: Option<SystemTime>,
    // 会话基线
    session_start: Option<SystemTime>,
    base_matches: i32,
    base_key: i32,
    base_maxed: i32,
    last_observe: Option<SystemTime>,
    /// 本地时区相对 UTC 的秒数（见模块文档）。
    utc_offset_secs: i64,
}

enum Persistence {
    Disk(PathBuf),
    Background(DailyStatsWriter),
}

impl DailyStatsStore {
    /// 打开（或新建）指定路径的统计文件。文件不存在或损坏都从零开始，不抛错。
    #[must_use]
    pub fn new(path: &Path) -> Self {
        let data = fs::read(path).ok().and_then(|bytes| {
            DailyStatsData::from_json(&crate::decode_json_bytes(&bytes)).ok()
        }).unwrap_or_default();
        Self::from_data(Persistence::Disk(path.to_path_buf()), data)
    }

    /// Resume totals from the writer's latest accepted snapshot, including a
    /// previous session's final snapshot that may still be waiting for disk.
    #[must_use]
    pub fn from_writer(writer: DailyStatsWriter) -> Self {
        let data = (*writer.snapshot()).clone();
        Self::from_data(Persistence::Background(writer), data)
    }

    #[must_use]
    pub fn background_writer(&self) -> Option<DailyStatsWriter> {
        match &self.persistence {
            Persistence::Disk(_) => None,
            Persistence::Background(writer) => Some(writer.clone()),
        }
    }

    fn from_data(persistence: Persistence, data: DailyStatsData) -> Self {
        Self {
            persistence,
            data,
            dirty: false,
            last_flush: None,
            session_start: None,
            base_matches: 0,
            base_key: 0,
            base_maxed: 0,
            last_observe: None,
            utc_offset_secs: 0,
        }
    }

    /// 设置本地时区偏移（秒，如东八区 28800），用于日期键的换算。
    /// 必须在 `observe`/`flush` 之前设置。
    #[must_use]
    pub fn with_utc_offset(mut self, secs: i64) -> Self {
        self.utc_offset_secs = secs;
        self
    }

    /// 最近一次运行的模块 id（对应 C# `LastMode`）。
    #[must_use]
    pub fn last_mode(&self) -> &str {
        &self.data.last_mode
    }

    /// 当前内存数据的只读视图（测试 / 看板用）。
    #[must_use]
    pub fn data(&self) -> &DailyStatsData {
        &self.data
    }

    /// 是否有未落盘的改动。
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn date_of(&self, now: SystemTime) -> CalDate {
        CalDate::from_system_time(now, self.utc_offset_secs)
    }

    /// 取某一天的统计（没有则返回全零的 `DayStat`），对应 C# `GetDay`。
    #[must_use]
    pub fn get_day(&self, day: CalDate) -> DayStat {
        self.data.days.get(&day.key()).cloned().unwrap_or_default()
    }

    /// 最近 n 天（含今天），按时间从旧到新，对应 C# `GetRecent`。
    #[must_use]
    pub fn get_recent(&self, today: CalDate, n: usize) -> Vec<DayStat> {
        (0..n)
            .map(|i| self.get_day(today.add_days(i as i64 - (n as i64 - 1))))
            .collect()
    }

    /// 最近 n 天（含今天）按模式过滤后的每日统计（B1），按时间从旧到新。
    /// `mode` 为空或 `"all"` 时返回全模式合计（与 `get_recent` 相同）；
    /// 否则只返回该模式分桶的场次/时长（该模式当天无分桶时为 0；
    /// 关键场次/满级人数不按模式拆，过滤视图里这两项恒为 0）。
    #[must_use]
    pub fn get_recent_filtered(&self, today: CalDate, n: usize, mode: &str) -> Vec<DayStat> {
        if mode.is_empty() || mode == "all" {
            return self.get_recent(today, n);
        }
        (0..n)
            .map(|i| {
                let day = self.get_day(today.add_days(i as i64 - (n as i64 - 1)));
                match day.modes.get(mode) {
                    Some(m) => DayStat {
                        matches: m.matches,
                        key_matches: 0,
                        players_maxed: 0,
                        seconds: m.seconds,
                        modes: BTreeMap::new(),
                    },
                    None => DayStat::default(),
                }
            })
            .collect()
    }

    /// 喂入当前会话的统计快照（Worker 回报的累计值）。对应 C# `Observe`。
    ///
    /// `session_start` 变化 = 新会话：基线清零，避免把整段累计再算一遍。
    pub fn observe(
        &mut self,
        now: SystemTime,
        session_start: Option<SystemTime>,
        matches: i32,
        key_matches: i32,
        players_maxed: i32,
        mode: &str,
    ) {
        if session_start != self.session_start {
            self.session_start = session_start;
            self.base_matches = 0;
            self.base_key = 0;
            self.base_maxed = 0;
            self.last_observe = None;
        }

        let dm = (matches - self.base_matches).max(0);
        let dk = (key_matches - self.base_key).max(0);
        let dx = (players_maxed - self.base_maxed).max(0);
        self.base_matches = self.base_matches.max(matches);
        self.base_key = self.base_key.max(key_matches);
        self.base_maxed = self.base_maxed.max(players_maxed);

        let mut sec = 0.0;
        if let Some(last) = self.last_observe {
            if let Ok(gap) = now.duration_since(last) {
                if !gap.is_zero() && gap <= MAX_GAP {
                    sec = gap.as_secs_f64();
                }
            }
        }
        self.last_observe = Some(now);

        if dm == 0
            && dk == 0
            && dx == 0
            && sec <= 0.0
            && (mode.is_empty() || mode == self.data.last_mode)
        {
            return;
        }

        let key = self.date_of(now).key();
        let day = self.data.days.entry(key).or_default();
        day.matches += dm;
        day.key_matches += dk;
        day.players_maxed += dx;
        day.seconds += sec;
        if !mode.is_empty() {
            self.data.last_mode = mode.to_string();
            // B1：有实际增量时才进分桶——只换模式不跑场时不建空桶。
            if dm > 0 || sec > 0.0 {
                let m = day.modes.entry(mode.to_string()).or_default();
                m.matches += dm;
                m.seconds += sec;
            }
        }
        self.dirty = true;

        let due = match self.last_flush {
            None => true,
            Some(last) => now.duration_since(last).is_ok_and(|d| d >= FLUSH_INTERVAL),
        };
        // At a match boundary publish the new total before the host records
        // progress. Background writers never wait for disk on the engine thread.
        if due || ((dm > 0 || dk > 0) && matches!(self.persistence, Persistence::Background(_))) {
            self.flush(now);
        }
    }

    /// 会话结束：落盘并清空基线（下次运行从新基线开始）。对应 C# `EndSession`。
    pub fn end_session(&mut self, now: SystemTime) {
        self.session_start = None;
        self.base_matches = 0;
        self.base_key = 0;
        self.base_maxed = 0;
        self.last_observe = None;
        self.flush(now);
    }

    /// 落盘。没改动时直接返回；写盘失败只丢汇总，不影响挂机（下次继续尝试）。
    /// 对应 C# `Flush`：先剪掉 60 天前的天，再经 `.tmp` 原子替换。
    pub fn flush(&mut self, now: SystemTime) {
        if !self.dirty {
            return;
        }
        let cutoff = self.date_of(now).add_days(-KEEP_DAYS).key();
        self.data.days.retain(|k, _| k.as_str() >= cutoff.as_str());
        let ok = match &self.persistence {
            Persistence::Disk(path) => write_snapshot(path, &self.data).is_ok(),
            Persistence::Background(writer) => {
                writer.offer(self.data.clone());
                true
            }
        };
        if ok {
            self.dirty = false;
            self.last_flush = Some(now);
        }
        // 写盘失败：保持 dirty，下次继续尝试（C# catch-all 同款）。
    }
}

pub(crate) fn write_snapshot(path: &Path, data: &DailyStatsData) -> std::io::Result<()> {
    let text = data.to_json().map_err(std::io::Error::other)?;
    let tmp = crate::config::tmp_path_for(path);
    let result = (|| {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        fs::write(&tmp, text.as_bytes())?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "v2-core-stats-{}-{}-{}",
            std::process::id(),
            tag,
            nanos
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn sys(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn cal_date_round_trips() {
        // 1970-01-01 = day 0；含闰年、世纪闰年、纪元前一天。
        for (y, m, d, days) in [
            (1970, 1, 1, 0),
            (1969, 12, 31, -1),
            (2026, 12, 4, 20_791),
            (2000, 2, 29, 11_016),
            (2024, 2, 29, 19_782),
            (1900, 3, 1, -25_508),
        ] {
            let date = CalDate {
                year: y,
                month: m,
                day: d,
            };
            assert_eq!(date.to_unix_days(), days, "{y}-{m}-{d}");
            assert_eq!(CalDate::from_unix_days(days), date);
            assert_eq!(date.add_days(0), date);
        }
        assert_eq!(CalDate::from_unix_days(20_791).key(), "2026-12-04");
        assert_eq!(
            CalDate {
                year: 2026,
                month: 12,
                day: 4
            }
            .add_days(-60)
            .key(),
            "2026-10-05"
        );
        // UTC+8：2026-12-04 00:30（UTC 12-03 16:30）仍算 12-04。
        assert_eq!(
            CalDate::from_system_time(sys(1_796_315_400), 28_800).key(),
            "2026-12-04"
        );
        assert_eq!(
            CalDate::from_system_time(sys(1_796_315_400), 0).key(),
            "2026-12-03"
        );
    }

    #[test]
    fn sample_daily_stats_parses() {
        let data = DailyStatsData::from_json(
            r#"{"Days":{"2026-12-03":{"Matches":5,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5},
                        "2026-12-04":{"Matches":3,"KeyMatches":0,"PlayersMaxed":0,"Seconds":900.0}},
                "LastMode":"intl"}"#,
        )
        .unwrap();
        assert_eq!(data.days["2026-12-03"].matches, 5);
        assert_eq!(data.days["2026-12-03"].key_matches, 2);
        assert_eq!(data.days["2026-12-03"].players_maxed, 1);
        assert!((data.days["2026-12-03"].seconds - 3600.5).abs() < f64::EPSILON);
        assert_eq!(data.last_mode, "intl");
        // 写回是紧凑 JSON，且未知字段按 C# 行为丢弃。
        let out = data.to_json().unwrap();
        assert!(!out.contains('\n'));
        let data2 =
            DailyStatsData::from_json(r#"{"Days":{},"LastMode":"","FutureField":1}"#).unwrap();
        assert!(!data2.to_json().unwrap().contains("FutureField"));
    }

    #[test]
    fn observe_accumulates_deltas_and_seconds() {
        let dir = temp_dir("observe");
        let path = dir.join("daily-stats.json");
        let mut store = DailyStatsStore::new(&path);
        let t0 = sys(1_796_342_400); // 2026-12-04 00:00:00 UTC
        let session = Some(t0);

        // 第一次观测：基线 0，+3 场；无上一观测，不计秒。
        store.observe(t0, session, 3, 1, 0, "intl");
        let day = store.get_day(CalDate::from_system_time(t0, 0));
        assert_eq!(day.matches, 3);
        assert_eq!(day.key_matches, 1);
        assert_eq!(day.seconds, 0.0);
        assert_eq!(store.last_mode(), "intl");

        // +3 秒后累计到 5 场：增量 +2，秒 +3。
        store.observe(t0 + Duration::from_secs(3), session, 5, 1, 1, "intl");
        let day = store.get_day(CalDate::from_system_time(t0, 0));
        assert_eq!(day.matches, 5);
        assert_eq!(day.players_maxed, 1);
        assert!((day.seconds - 3.0).abs() < f64::EPSILON);

        // 间隔 10 秒（> MaxGap 5s）：场次不变，不计秒；且因无变化、不换模式，不写内存。
        store.observe(t0 + Duration::from_secs(13), session, 5, 1, 1, "intl");
        let day = store.get_day(CalDate::from_system_time(t0, 0));
        assert!((day.seconds - 3.0).abs() < f64::EPSILON);

        // 会话计数器回落（Worker 重启后累计值变小）：增量钳在 0，不倒扣。
        store.observe(t0 + Duration::from_secs(14), session, 2, 0, 0, "intl");
        let day = store.get_day(CalDate::from_system_time(t0, 0));
        assert_eq!(day.matches, 5);

        // 新会话：基线清零，累计 1 场只加 1。
        let t1 = t0 + Duration::from_secs(100);
        store.observe(t1, Some(t1), 1, 0, 0, "intlladder");
        let day = store.get_day(CalDate::from_system_time(t0, 0));
        assert_eq!(day.matches, 6);
        assert_eq!(store.last_mode(), "intlladder");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn end_session_flushes_and_reload_reads_back() {
        let dir = temp_dir("flush");
        let path = dir.join("daily-stats.json");
        let mut store = DailyStatsStore::new(&path);
        let t0 = sys(1_796_342_400); // 2026-12-04 00:00:00 UTC
        store.observe(t0, Some(t0), 2, 1, 0, "intl");
        // 首次有变化的观测会立即 flush（last_flush 初始为“很久以前”）。
        assert!(path.exists());
        store.observe(t0 + Duration::from_secs(1), Some(t0), 4, 1, 0, "intl");
        store.end_session(t0 + Duration::from_secs(2));
        assert!(!store.is_dirty());

        let store2 = DailyStatsStore::new(&path);
        let day = store2.get_day(CalDate::from_system_time(t0, 0));
        assert_eq!(day.matches, 4);
        assert_eq!(day.key_matches, 1);
        assert_eq!(store2.last_mode(), "intl");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn flush_prunes_days_older_than_60() {
        let dir = temp_dir("prune");
        let path = dir.join("daily-stats.json");
        let today = CalDate {
            year: 2026,
            month: 12,
            day: 4,
        };
        let mut data = DailyStatsData::default();
        data.days.insert(
            today.add_days(-61).key(),
            DayStat {
                matches: 9,
                ..Default::default()
            },
        );
        data.days.insert(
            today.add_days(-60).key(),
            DayStat {
                matches: 8,
                ..Default::default()
            },
        );
        data.days.insert(
            today.add_days(-59).key(),
            DayStat {
                matches: 7,
                ..Default::default()
            },
        );
        fs::write(&path, data.to_json().unwrap()).unwrap();
        let mut store = DailyStatsStore::new(&path);
        // 制造一次改动以触发 flush：今天 +1 场。
        let t0 = sys(1_796_342_400); // 2026-12-04 00:00:00 UTC
        store.observe(t0, Some(t0), 1, 0, 0, "intl");
        store.end_session(t0);
        let reloaded = DailyStatsStore::new(&path);
        assert!(!reloaded.data.days.contains_key(&today.add_days(-61).key()));
        assert!(reloaded.data.days.contains_key(&today.add_days(-60).key()));
        assert!(reloaded.data.days.contains_key(&today.add_days(-59).key()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bom_file_loads_instead_of_dropping_history() {
        let dir = temp_dir("bom");
        let path = dir.join("daily-stats.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            br#"{"Days":{"2026-12-03":{"Matches":5,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5}},"LastMode":"intl"}"#,
        );
        fs::write(&path, &bytes).unwrap();
        let store = DailyStatsStore::new(&path);
        assert_eq!(store.last_mode(), "intl");
        assert_eq!(
            store
                .get_day(CalDate {
                    year: 2026,
                    month: 12,
                    day: 3
                })
                .matches,
            5
        );

        // UTF-16 LE BOM 同样要读出来。
        let text = r#"{"Days":{},"LastMode":"weekly"}"#;
        let mut bytes16 = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes16.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(&path, &bytes16).unwrap();
        let store = DailyStatsStore::new(&path);
        assert_eq!(store.last_mode(), "weekly");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_restarts_from_zero() {
        let dir = temp_dir("corrupt");
        let path = dir.join("daily-stats.json");
        fs::write(&path, "{ broken").unwrap();
        let store = DailyStatsStore::new(&path);
        assert_eq!(store.last_mode(), "");
        assert!(store.data.days.is_empty());
        // 与 config.json 不同：不改名 .bad。
        assert!(path.exists());
        assert!(!PathBuf::from(format!("{}.bad", path.display())).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_buckets_by_mode_and_filtered_query() {
        let dir = temp_dir("modes");
        let path = dir.join("daily-stats.json");
        let mut store = DailyStatsStore::new(&path);
        // intl 累计 5 场（3+2，+3s），切 intlladder 新会话累计 4 场（2+2，+2s）。
        let t0 = sys(1_796_342_400); // 2026-12-04 00:00:00 UTC
        let s1 = Some(t0);
        store.observe(t0, s1, 3, 1, 0, "intl");
        store.observe(t0 + Duration::from_secs(3), s1, 5, 1, 0, "intl");
        let s2 = Some(t0 + Duration::from_secs(100));
        store.observe(t0 + Duration::from_secs(100), s2, 2, 0, 0, "intlladder");
        store.observe(t0 + Duration::from_secs(102), s2, 4, 0, 0, "intlladder");
        store.end_session(t0 + Duration::from_secs(103));

        let today = CalDate::from_system_time(t0, 0);
        // 合计：9 场（5+4）。
        let day = store.get_day(today);
        assert_eq!(day.matches, 9);
        assert_eq!(day.modes["intl"].matches, 5);
        assert_eq!(day.modes["intlladder"].matches, 4);
        assert!((day.modes["intl"].seconds - 3.0).abs() < f64::EPSILON);
        assert!((day.modes["intlladder"].seconds - 2.0).abs() < f64::EPSILON);

        // 过滤查询：只看 intl → 当天 5 场；只看 intlweekly（没跑过）→ 0 场。
        let filtered = store.get_recent_filtered(today, 1, "intl");
        assert_eq!(filtered[0].matches, 5);
        assert!((filtered[0].seconds - 3.0).abs() < f64::EPSILON);
        assert_eq!(filtered[0].key_matches, 0, "关键场次不按模式拆");
        let none = store.get_recent_filtered(today, 1, "intlweekly");
        assert_eq!(none[0].matches, 0);
        assert_eq!(none[0].seconds, 0.0);
        // "all" 与空与 get_recent 相同。
        assert_eq!(store.get_recent_filtered(today, 1, "all")[0].matches, 9);
        assert_eq!(store.get_recent_filtered(today, 1, "")[0].matches, 9);

        // 落盘往返：Modes 写进去了，重读还在；旧文件（无 Modes）读回为空桶。
        let store2 = DailyStatsStore::new(&path);
        assert_eq!(store2.get_day(today).modes["intl"].matches, 5);
        let old = DailyStatsData::from_json(
            r#"{"Days":{"2026-12-04":{"Matches":3,"KeyMatches":0,"PlayersMaxed":0,"Seconds":900.0}},"LastMode":"intl"}"#,
        )
        .unwrap();
        assert!(old.days["2026-12-04"].modes.is_empty());
        assert!(!old.to_json().unwrap().contains("Modes"), "空桶不写盘");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_recent_is_oldest_first() {
        let dir = temp_dir("recent");
        let path = dir.join("daily-stats.json");
        let mut store = DailyStatsStore::new(&path);
        let today = CalDate {
            year: 2026,
            month: 12,
            day: 4,
        };
        // 在 12-02 记 2 场、12-04 记 5 场（用不同日期的 observe）。
        let t2 = sys(1_796_169_600); // 2026-12-02 00:00:00 UTC
        store.observe(t2, Some(t2), 2, 0, 0, "intl");
        let t4 = sys(1_796_342_400); // 2026-12-04 00:00:00 UTC
        store.observe(t4, Some(t4), 5, 0, 0, "intl");
        let recent = store.get_recent(today, 3);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].matches, 2); // 12-02
        assert_eq!(recent[1].matches, 0); // 12-03（空）
        assert_eq!(recent[2].matches, 5); // 12-04
        let _ = fs::remove_dir_all(&dir);
    }
}
