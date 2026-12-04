//! daily-stats.json 兼容验证：模拟一整天，对照 C# 原版行为。
//!
//! C# 参照（`main` 分支）：
//! - `src/EfootballBot/Core/System/DailyStatsStore.cs`
//! - `tests/EfootballBot.Tests/DailyStatsStoreTests.cs`
//! - 调用方：`src/EfootballBot/MainWindow.DailyStats.cs`（`Observe(DateTime.Now, …)`、
//!   `GetRecent(DateTime.Now.Date, 7)`、停止时 `EndSession(DateTime.Now)`）。
//!
//! 只读不写：本文件只新增测试，不断言 C# 以外的行为；与 C# 偏离的项在注释里标
//! `偏离：`，另见任务报告。
//!
//! 时间口径：C# 用本地时间（`DateTime.Now`）取日期键；v2 用 UTC 日期键 +
//! `with_utc_offset`（宿主在 `bot_host.rs` 两处构造时都传了本机偏移，
//! 见 `local_utc_offset_secs`）。本文件用东八区（28800）模拟用户机器。

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use v2_core::{CalDate, DailyStatsData, DailyStatsStore, DayStat};

/// 2026-12-04 00:00:00 UTC = 08:00 CST。
const T0: u64 = 1_796_342_400;
/// 东八区偏移（秒）。
const CST: i64 = 28_800;

fn sys(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

/// 2026-12-04 `hh:mm:ss`（CST）对应的时刻；`day` 为相对 12-04 的天数偏移。
fn cst(day: i64, hh: u64, mm: u64, ss: u64) -> SystemTime {
    let secs = T0 as i64 + day * 86_400 + (hh as i64 - 8) * 3_600 + mm as i64 * 60 + ss as i64;
    sys(secs as u64)
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let p = std::env::temp_dir().join(format!(
        "v2-core-stats-compat-{}-{}-{}",
        std::process::id(),
        tag,
        nanos
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn date(y: i32, m: u32, d: u32) -> CalDate {
    CalDate {
        year: y,
        month: m,
        day: d,
    }
}

/// C# 写盘形状的夹具：`Days` + `LastMode`，`Seconds` 用 C# 实际写法
///（`System.Text.Json` 把 900.0 写成 `900`），另带一个未知字段。
fn v1_fixture() -> String {
    r#"{"Days":{"2026-11-28":{"Matches":1,"KeyMatches":0,"PlayersMaxed":0,"Seconds":600},"2026-11-29":{"Matches":2,"KeyMatches":1,"PlayersMaxed":0,"Seconds":1200},"2026-11-30":{"Matches":3,"KeyMatches":0,"PlayersMaxed":1,"Seconds":1800},"2026-12-01":{"Matches":4,"KeyMatches":2,"PlayersMaxed":0,"Seconds":2400},"2026-12-02":{"Matches":5,"KeyMatches":1,"PlayersMaxed":0,"Seconds":3000},"2026-12-03":{"Matches":6,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5}},"LastMode":"intl","FutureField":1}"#.to_string()
}

/// 一整天：多次 observe 写入后读回，7 天曲线数据正确。
///
/// 对照 C# `Observe_AccumulatesDeltasNotTotals`（增量折算）与首页
/// `GetRecent(today, 7)`（从旧到新 7 天）。
#[test]
fn full_day_write_read_and_seven_day_curve() {
    let dir = temp_dir("full-day");
    let path = dir.join("daily-stats.json");
    fs::write(&path, v1_fixture()).unwrap();

    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let today = date(2026, 12, 4);
    let session = Some(cst(0, 9, 0, 0));

    // v1 夹具能被 v2 正确读出（未知字段不影响读数）。
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 6);
    assert!((store.get_day(date(2026, 12, 3)).seconds - 3600.5).abs() < f64::EPSILON);
    assert_eq!(store.last_mode(), "intl");

    // 白天多次 observe：场次累计是增量，不是每次快照相加。
    store.observe(cst(0, 9, 0, 0), session, 3, 1, 0, "intl");
    store.observe(cst(0, 12, 0, 0), session, 5, 1, 0, "intl");
    store.observe(cst(0, 18, 0, 0), session, 8, 2, 1, "intl");
    // 18:00 连续三拍（2s 间隔）：分钟数 += 2 + 2。
    store.observe(cst(0, 18, 0, 2), session, 8, 2, 1, "intl");
    store.observe(cst(0, 18, 0, 4), session, 8, 2, 1, "intl");
    store.observe(cst(0, 23, 0, 0), session, 10, 2, 1, "intl");
    store.end_session(cst(0, 23, 0, 1));

    // 重新打开读回：当天 10 场 / 2 关键 / 1 满级 / 4 秒。
    let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
    let day = reloaded.get_day(today);
    assert_eq!(day.matches, 10);
    assert_eq!(day.key_matches, 2);
    assert_eq!(day.players_maxed, 1);
    assert!((day.seconds - 4.0).abs() < f64::EPSILON);
    assert_eq!(reloaded.last_mode(), "intl");

    // 7 天曲线：从旧到新，含今天；旧天数据原样保留。
    let recent = reloaded.get_recent(today, 7);
    assert_eq!(
        recent.iter().map(|d| d.matches).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 10]
    );
    assert_eq!(
        recent.iter().map(|d| d.key_matches).collect::<Vec<_>>(),
        vec![0, 1, 0, 2, 1, 2, 2]
    );
    assert!((recent[6].seconds - 4.0).abs() < f64::EPSILON);
    assert!((recent[5].seconds - 3600.5).abs() < f64::EPSILON);
    let _ = fs::remove_dir_all(&dir);
}

/// 跨午夜：新的一天从零开始、旧的一天数据保留、日期切换不丢不混。
///
/// C# 口径：增量与秒数都记到 `Key(now)` 那一天；同一会话跨午夜不重置基线
///（`sessionStart` 不变），只换日期键。
#[test]
fn midnight_rollover_new_day_starts_at_zero_old_day_kept() {
    let dir = temp_dir("midnight");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let session = Some(cst(0, 23, 58, 0));
    let dec4 = date(2026, 12, 4);
    let dec5 = date(2026, 12, 5);

    // 午夜前：23:59:57 记 3 场，23:59:59 同计数、+2 秒。
    store.observe(cst(0, 23, 59, 57), session, 3, 1, 0, "intl");
    store.observe(cst(0, 23, 59, 59), session, 3, 1, 0, "intl");
    // 午夜后 1 秒：+1 场、+2 秒，全部记到 12-05（`Key(now)` 的那一天）。
    store.observe(cst(1, 0, 0, 1), session, 4, 1, 0, "intl");
    // 00:00:30 再 +1 场；12-04 不再变化。
    store.observe(cst(1, 0, 0, 30), session, 5, 2, 0, "intl");
    store.end_session(cst(1, 0, 0, 31));

    let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
    let old = reloaded.get_day(dec4);
    assert_eq!(old.matches, 3);
    assert_eq!(old.key_matches, 1);
    assert!((old.seconds - 2.0).abs() < f64::EPSILON);
    let new = reloaded.get_day(dec5);
    assert_eq!(new.matches, 2);
    assert_eq!(new.key_matches, 1);
    assert!((new.seconds - 2.0).abs() < f64::EPSILON);

    // 7 天曲线里两天都在、顺序从旧到新。
    let recent = reloaded.get_recent(dec5, 7);
    assert_eq!(
        recent.iter().map(|d| d.matches).collect::<Vec<_>>(),
        vec![0, 0, 0, 0, 0, 3, 2]
    );
    let _ = fs::remove_dir_all(&dir);
}

/// 午夜边界精确到秒：23:59:59 归旧天，00:00:00 归新天。
#[test]
fn midnight_boundary_is_exact_to_the_second() {
    let dir = temp_dir("midnight-exact");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let session = Some(cst(0, 23, 59, 59));
    store.observe(cst(0, 23, 59, 59), session, 1, 0, 0, "intl");
    store.observe(cst(1, 0, 0, 0), session, 2, 0, 0, "intl");
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 1);
    assert_eq!(store.get_day(date(2026, 12, 5)).matches, 1);
    let _ = fs::remove_dir_all(&dir);
}

/// 偏离：不设 `with_utc_offset` 时默认 UTC 日期键；C# 用本地时间。
///
/// 2026-12-04 00:30 CST（UTC 12-03 16:30）：C#（`DateTime.Now`）记到 12-04，
/// v2 默认记到 12-03。宿主在 `bot_host.rs` 两处构造时都传了本机偏移，
/// 生产路径不受影响；但直接 `DailyStatsStore::new` 的调用方会踩到。
#[test]
fn default_offset_is_utc_not_local_time() {
    let dir = temp_dir("default-offset");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path);
    let session = Some(cst(0, 0, 30, 0));
    store.observe(cst(0, 0, 30, 0), session, 1, 0, 0, "intl");
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 1);
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 0);

    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let session = Some(cst(0, 0, 30, 0));
    store.observe(cst(0, 0, 30, 0), session, 2, 0, 0, "intl");
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 2);
    let _ = fs::remove_dir_all(&dir);
}

/// 损坏恢复：坏 JSON、截断文件、空文件、尾部垃圾、类型错误都从零开始，
/// 与 C# `Load` 的 catch-all 一致；损坏文件不改名 `.bad`（与 config 不同）。
///
/// 每种损坏输入之后再写入一次，验证能正常重建（对照 C# `CorruptFile_IsIgnored`）。
#[test]
fn corrupt_inputs_restart_from_zero_like_csharp() {
    let cases: &[(&str, Vec<u8>)] = &[
        ("bad-json", b"{ broken".to_vec()),
        (
            "truncated",
            br#"{"Days":{"2026-12-03":{"Matches":5,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5}},"LastMode":"intl"}"#[..30]
                .to_vec(),
        ),
        ("empty", vec![]),
        ("whitespace", b"   \n".to_vec()),
        (
            "trailing-garbage",
            br#"{"Days":{},"LastMode":"intl"} garbage"#.to_vec(),
        ),
        ("top-level-null", b"null".to_vec()),
        ("top-level-array", b"[1,2]".to_vec()),
        ("days-wrong-type", br#"{"Days":[],"LastMode":"intl"}"#.to_vec()),
        (
            "last-mode-wrong-type",
            br#"{"Days":{},"LastMode":123}"#.to_vec(),
        ),
        (
            "day-stat-wrong-type",
            br#"{"Days":{"2026-12-03":5},"LastMode":"intl"}"#.to_vec(),
        ),
    ];
    for (tag, bytes) in cases {
        let dir = temp_dir(tag);
        let path = dir.join("daily-stats.json");
        fs::write(&path, bytes).unwrap();
        let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
        assert!(store.data().days.is_empty(), "{tag}: days 应为空");
        assert_eq!(store.last_mode(), "", "{tag}: LastMode 应为空");
        // 损坏后仍能正常写、重建、读回。
        let t = cst(0, 10, 0, 0);
        store.observe(t, Some(t), 1, 0, 0, "intl");
        store.end_session(t + Duration::from_secs(1));
        let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
        assert_eq!(
            reloaded.get_day(date(2026, 12, 4)).matches,
            1,
            "{tag}: 重建后应能读回"
        );
        // 损坏文件不改名 .bad。
        assert!(
            !PathBuf::from(format!("{}.bad", path.display())).exists(),
            "{tag}: 不应产生 .bad"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

/// 损坏恢复：`Days: null` 按空处理，但 `LastMode` 保留——与 C# 的
/// `_data.Days ??= new()` 同口径。
#[test]
fn days_null_is_empty_but_last_mode_kept() {
    let dir = temp_dir("days-null");
    let path = dir.join("daily-stats.json");
    fs::write(&path, br#"{"Days":null,"LastMode":"intl"}"#).unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert!(store.data().days.is_empty());
    assert_eq!(store.last_mode(), "intl");
    let _ = fs::remove_dir_all(&dir);
}

/// 偏离已闭合（2026-12-04）：某一天的值为 `null` 时只跳过那一天、其它天保留，
/// 与 C# 的“只坏那一天”同口径；旧行为是整份文件判损坏、全部历史丢失。
#[test]
fn null_day_value_keeps_other_days() {
    let dir = temp_dir("null-day");
    let path = dir.join("daily-stats.json");
    fs::write(
        &path,
        br#"{"Days":{"2026-12-03":{"Matches":5,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5},"2026-12-04":null},"LastMode":"intl"}"#,
    )
    .unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 5);
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 0);
    assert!(!store.data().days.contains_key("2026-12-04"));
    assert_eq!(store.last_mode(), "intl");
    // 下次落盘后 null 天不再出现（写回是干净的）。
    let t = cst(0, 10, 0, 0);
    let mut store = store;
    store.observe(t, Some(t), 1, 0, 0, "intl");
    store.end_session(t + Duration::from_secs(1));
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("null"), "写回不应再有 null 天");
    let _ = fs::remove_dir_all(&dir);
}

/// “跑满一天”等效验证：同一会话以 4s 步进连续观测整整 24 小时
///（00:00 CST → 次日 00:00 CST，21601 次 observe），跨午夜不断档：
/// 旧天数据完整、新天从零起步、两天场次之和等于全天总数、秒数之和等于 86400。
#[test]
fn full_day_dense_simulation_crosses_midnight_without_gap() {
    let dir = temp_dir("full-day-dense");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let start = cst(0, 0, 0, 0); // 2026-12-04 00:00:00 CST
    let session = Some(start);
    let dec4 = date(2026, 12, 4);
    let dec5 = date(2026, 12, 5);

    // 每 4s 一拍（≤5s gap，秒数全计）；每 2 小时 +1 场，全天 12 场。
    let mut matches = 0;
    for i in 0..=21_600 {
        if i > 0 && i % 1800 == 0 {
            matches += 1;
        }
        store.observe(
            start + Duration::from_secs(i * 4),
            session,
            matches,
            0,
            0,
            "intl",
        );
    }
    store.end_session(start + Duration::from_secs(21_600 * 4 + 1));

    // 内存态：旧天 11 场、新天 1 场，秒数 86396 + 4 = 86400。
    let old = store.get_day(dec4);
    let new = store.get_day(dec5);
    assert_eq!(old.matches, 11, "午夜前 11 场应全在 12-04");
    assert_eq!(new.matches, 1, "午夜整点 1 场应记到 12-05");
    assert_eq!(old.matches + new.matches, 12, "两天之和 = 全天总数");
    assert!(
        (old.seconds - 86_396.0).abs() < f64::EPSILON,
        "旧天秒数 = {}",
        old.seconds
    );
    assert!(
        (new.seconds - 4.0).abs() < f64::EPSILON,
        "新天秒数 = {}",
        new.seconds
    );
    assert!(
        ((old.seconds + new.seconds) - 86_400.0).abs() < f64::EPSILON,
        "两天秒数之和 = 86400"
    );

    // 落盘读回：两天都在，7 天曲线不断档。
    let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(reloaded.get_day(dec4).matches, 11);
    assert_eq!(reloaded.get_day(dec5).matches, 1);
    let recent = reloaded.get_recent(dec5, 7);
    assert_eq!(
        recent.iter().map(|d| d.matches).collect::<Vec<_>>(),
        vec![0, 0, 0, 0, 0, 11, 1]
    );
    assert_eq!(reloaded.last_mode(), "intl");
    let _ = fs::remove_dir_all(&dir);
}

/// BOM 前缀：UTF-8 BOM、UTF-16 LE/BE BOM 都能读出历史，与 C#
/// `File.ReadAllText`（按 BOM 探查编码）同口径；截断的 UTF-16 文件判损坏。
#[test]
fn bom_prefix_loads_history() {
    let dir = temp_dir("bom");
    let path = dir.join("daily-stats.json");
    let body = br#"{"Days":{"2026-12-03":{"Matches":5,"KeyMatches":2,"PlayersMaxed":1,"Seconds":3600.5}},"LastMode":"intl"}"#;

    // UTF-8 BOM。
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(body);
    fs::write(&path, &bytes).unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(store.last_mode(), "intl");
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 5);

    // UTF-16 LE BOM。
    let text = std::str::from_utf8(body).unwrap();
    let mut bytes16 = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        bytes16.extend_from_slice(&u.to_le_bytes());
    }
    fs::write(&path, &bytes16).unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(store.last_mode(), "intl");
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 5);

    // UTF-16 BE BOM。
    let mut bytes16be = vec![0xFE, 0xFF];
    for u in text.encode_utf16() {
        bytes16be.extend_from_slice(&u.to_be_bytes());
    }
    fs::write(&path, &bytes16be).unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(store.last_mode(), "intl");
    assert_eq!(store.get_day(date(2026, 12, 3)).matches, 5);

    // 截断的 UTF-16 文件：JSON 不完整，判损坏、从零开始。
    fs::write(&path, &bytes16[..bytes16.len() / 2]).unwrap();
    let store = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert!(store.data().days.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// v1 格式兼容：v1 形状夹具能读出；v2 写出的文件与 v1 一致
///（字段名 PascalCase、日期 `yyyy-MM-dd`、紧凑 JSON、无未知字段）。
///
/// 唯一字节级差异：C# `Dictionary` 写盘保持插入顺序，v2 `BTreeMap` 写盘按键
/// 排序——语义相同，字节顺序不同，故按解析后的 JSON 值断言，不比字节。
#[test]
fn v1_fixture_reads_and_v2_output_matches_v1_shape() {
    let dir = temp_dir("v1-shape");
    let path = dir.join("daily-stats.json");
    fs::write(&path, v1_fixture()).unwrap();
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);

    // v1 夹具读出：整数 `Seconds`（C# 把 900.0 写成 900）也能解析。
    let day = store.get_day(date(2026, 12, 3));
    assert_eq!(day.matches, 6);
    assert_eq!(day.key_matches, 2);
    assert_eq!(day.players_maxed, 1);
    assert!((day.seconds - 3600.5).abs() < f64::EPSILON);

    // 写一笔、落盘，读原始文本按 JSON 值断言形状。
    let t = cst(0, 10, 0, 0);
    store.observe(t, Some(t), 1, 0, 0, "intl");
    store.end_session(t + Duration::from_secs(1));
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains('\n'), "写盘应为紧凑 JSON");
    assert!(!text.contains("FutureField"), "未知字段写回时丢弃");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 2, "顶层只有 Days 与 LastMode");
    assert_eq!(obj["LastMode"], "intl");
    let days = obj["Days"].as_object().unwrap();
    assert!(days.contains_key("2026-12-03"));
    assert!(days.contains_key("2026-12-04"));
    for (key, day) in days {
        assert_eq!(key.len(), 10, "日期键为 yyyy-MM-dd");
        assert!(key.as_bytes()[4] == b'-' && key.as_bytes()[7] == b'-');
        let fields = day.as_object().unwrap();
        // B1：核心仍是 C# 的 4 个字段；Modes 是 v2 扩展（空时不写盘）——
        // v1 夹具读入的旧天没有分桶数据，保持 4 字段；新观测的 12-04
        // 跑过 intl，应多一个 Modes（{"intl": {"Matches", "Seconds"}}）。
        assert!(fields.contains_key("Matches"));
        assert!(fields.contains_key("KeyMatches"));
        assert!(fields.contains_key("PlayersMaxed"));
        assert!(fields.contains_key("Seconds"));
        if key == "2026-12-04" {
            assert_eq!(fields.len(), 5, "4 个核心字段 + Modes");
            let modes = fields["Modes"].as_object().unwrap();
            assert_eq!(modes.len(), 1, "只跑过 intl 一个模式");
            assert_eq!(modes["intl"]["Matches"], day["Matches"]);
        } else {
            assert_eq!(fields.len(), 4, "旧天无分桶数据，不写 Modes");
        }
    }

    // 写出的文件能被 `DailyStatsData::from_json` 原样读回。
    let data = DailyStatsData::from_json(&text).unwrap();
    assert_eq!(data.days["2026-12-03"].matches, 6);
    assert_eq!(data.days["2026-12-04"].matches, 1);
    assert_eq!(data.last_mode, "intl");
    let _ = fs::remove_dir_all(&dir);
}

/// 30s 刷盘节流：首次有变化的观测立即落盘，30s 内再有变化不写盘，
/// 满 30s 才写；无变化的 `end_session` 不重写文件。
///
/// 对照 C# `FlushInterval = 30s` 与 `Flush` 的 `if (!_dirty) return`。
#[test]
fn flush_interval_throttles_disk_writes() {
    let dir = temp_dir("flush-throttle");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let session = Some(cst(0, 10, 0, 0));
    let t = cst(0, 10, 0, 0);

    store.observe(t, session, 1, 0, 0, "intl");
    assert!(path.exists(), "首次有变化的观测应立即落盘");
    let bytes_after_first = fs::read(&path).unwrap();

    // +10s 再 +1 场：内存已变，磁盘未变（未满 30s）。
    store.observe(t + Duration::from_secs(10), session, 2, 0, 0, "intl");
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 2);
    assert_eq!(
        fs::read(&path).unwrap(),
        bytes_after_first,
        "30s 内不应写盘"
    );

    // +31s 再 +1 场：满 30s，落盘，磁盘内容更新。
    store.observe(t + Duration::from_secs(31), session, 3, 0, 0, "intl");
    let bytes_after_flush = fs::read(&path).unwrap();
    assert_ne!(bytes_after_flush, bytes_after_first);
    let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(reloaded.get_day(date(2026, 12, 4)).matches, 3);

    // 无变化的 end_session 不重写文件。
    let mut store2 = DailyStatsStore::new(&path).with_utc_offset(CST);
    store2.end_session(t + Duration::from_secs(40));
    assert_eq!(fs::read(&path).unwrap(), bytes_after_flush);
    let _ = fs::remove_dir_all(&dir);
}

/// 会话基线：与 C# `NewSession_ResetsBaseline` 逐项一致。
#[test]
fn session_baseline_reset_mirrors_csharp() {
    let dir = temp_dir("baseline");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let t0 = cst(0, 10, 0, 0);
    store.observe(t0 + Duration::from_secs(1), Some(t0), 5, 0, 0, "intl");
    store.end_session(t0 + Duration::from_secs(2));
    let start2 = t0 + Duration::from_secs(600);
    // 新会话计数器从 0 重新累计：5 + 2 = 7。
    store.observe(
        start2 + Duration::from_secs(1),
        Some(start2),
        2,
        0,
        0,
        "intlweekly",
    );
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 7);
    assert_eq!(store.last_mode(), "intlweekly");
    let _ = fs::remove_dir_all(&dir);
}

/// 秒数只计短间隔：与 C# `Seconds_CountsOnlyShortGaps` 逐项一致
///（0s、1s、2s 三拍计 2 秒，30 分钟后的大间隔不计）。
#[test]
fn seconds_only_short_gaps_mirrors_csharp() {
    let dir = temp_dir("seconds");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let t0 = cst(0, 10, 0, 0);
    store.observe(t0, Some(t0), 0, 0, 0, "intl");
    store.observe(t0 + Duration::from_secs(1), Some(t0), 0, 0, 0, "intl");
    store.observe(t0 + Duration::from_secs(2), Some(t0), 0, 0, 0, "intl");
    store.observe(t0 + Duration::from_secs(1800), Some(t0), 0, 0, 0, "intl");
    let seconds = store.get_day(date(2026, 12, 4)).seconds;
    assert!((seconds - 2.0).abs() < 0.1, "seconds = {seconds}");
    let _ = fs::remove_dir_all(&dir);
}

/// 增量折算：与 C# `Observe_AccumulatesDeltasNotTotals` 逐项一致；
/// 计数器回落时增量钳在 0，不倒扣。
#[test]
fn observe_deltas_not_totals_mirrors_csharp() {
    let dir = temp_dir("deltas");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let t0 = cst(0, 10, 0, 0);
    let session = Some(t0);
    store.observe(t0 + Duration::from_secs(1), session, 1, 0, 0, "intl");
    store.observe(t0 + Duration::from_secs(2), session, 3, 1, 0, "intl");
    store.observe(t0 + Duration::from_secs(3), session, 3, 1, 1, "intl");
    let day = store.get_day(date(2026, 12, 4));
    assert_eq!(day.matches, 3); // 不是 1+3+3
    assert_eq!(day.key_matches, 1);
    assert_eq!(day.players_maxed, 1);
    // Worker 重启后累计值变小：不倒扣。
    store.observe(t0 + Duration::from_secs(4), session, 2, 0, 0, "intl");
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 3);
    let _ = fs::remove_dir_all(&dir);
}

/// 最近 n 天 + 60 天剪枝：与 C# `GetRecent_ReturnsOldestFirst_AndPrunesOldDays`
/// 逐项一致（-61 天在落盘时清理，-60 天保留）。
#[test]
fn get_recent_and_prune_mirrors_csharp() {
    let dir = temp_dir("recent-prune");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let t0 = cst(0, 10, 0, 0);
    let two_days_ago = t0 - Duration::from_secs(2 * 86_400);
    store.observe(
        two_days_ago + Duration::from_secs(1),
        Some(two_days_ago),
        2,
        0,
        0,
        "intl",
    );
    store.end_session(two_days_ago + Duration::from_secs(2));
    store.observe(t0 + Duration::from_secs(1), Some(t0), 5, 0, 0, "intl");
    store.end_session(t0 + Duration::from_secs(2));
    let recent = store.get_recent(date(2026, 12, 4), 3);
    assert_eq!(
        recent.iter().map(|d| d.matches).collect::<Vec<_>>(),
        vec![2, 0, 5]
    );

    // 61 天后的一天落盘时，61 天前的数据被清理（今天的数据随之过期）。
    let plus61 = t0 + Duration::from_secs(61 * 86_400);
    store.observe(
        plus61 + Duration::from_secs(1),
        Some(plus61),
        1,
        0,
        0,
        "intl",
    );
    store.end_session(plus61 + Duration::from_secs(2));
    let reloaded = DailyStatsStore::new(&path).with_utc_offset(CST);
    assert_eq!(reloaded.get_day(date(2026, 12, 4)).matches, 0);

    // 边界：-60 天保留、-61 天清理（以落盘当天为准）。
    let dir2 = temp_dir("prune-boundary");
    let path2 = dir2.join("daily-stats.json");
    let mut data = DailyStatsData::default();
    data.days.insert(
        date(2026, 10, 4).key(),
        DayStat {
            matches: 9,
            ..Default::default()
        },
    ); // -61 天
    data.days.insert(
        date(2026, 10, 5).key(),
        DayStat {
            matches: 8,
            ..Default::default()
        },
    ); // -60 天
    fs::write(&path2, data.to_json().unwrap()).unwrap();
    let mut store = DailyStatsStore::new(&path2).with_utc_offset(CST);
    store.observe(t0, Some(t0), 1, 0, 0, "intl");
    store.end_session(t0);
    let reloaded = DailyStatsStore::new(&path2).with_utc_offset(CST);
    assert!(!reloaded.data().days.contains_key("2026-10-04"));
    assert!(reloaded.data().days.contains_key("2026-10-05"));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

/// 空模式不覆盖 `LastMode`；无变化的观测不建空天条目（与 C# 的 early return
/// 同口径）；只换模式的观测会写盘并更新 `LastMode`，不碰计数器。
#[test]
fn empty_mode_and_noop_observe() {
    let dir = temp_dir("noop");
    let path = dir.join("daily-stats.json");
    let mut store = DailyStatsStore::new(&path).with_utc_offset(CST);
    let t0 = cst(0, 10, 0, 0);
    let session = Some(t0);
    store.observe(t0, session, 2, 0, 0, "intl");
    // 空模式：LastMode 不变。
    store.observe(t0 + Duration::from_secs(1), session, 2, 0, 0, "");
    assert_eq!(store.last_mode(), "intl");
    // 无变化（同计数、同模式、间隔 > 5s 不计秒）：不建新天条目、不写脏。
    store.observe(t0 + Duration::from_secs(11), session, 2, 0, 0, "intl");
    assert_eq!(store.data().days.len(), 1);
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 2);
    // 只换模式：更新 LastMode，计数器不动。
    store.observe(t0 + Duration::from_secs(12), session, 2, 0, 0, "weekly");
    assert_eq!(store.last_mode(), "weekly");
    assert_eq!(store.get_day(date(2026, 12, 4)).matches, 2);
    let _ = fs::remove_dir_all(&dir);
}
