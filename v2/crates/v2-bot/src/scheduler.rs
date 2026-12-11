//! 作息调度器：C# `SessionScheduler` 的 Rust 移植（纯逻辑，可离线单测）。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/SessionScheduler.cs`。
//! - 每天只在活跃时段内运行（HH:mm，支持跨午夜；起止相等 = 全天）；
//! - 启停时间每日随机漂移 ±`DriftMinutes`；
//! - 每日累计挂机时长到 `DailyCapHours` 后休息到次日（0 = 不限）；
//! - 随机整日休息 `RestDayChancePercent`：按「日期 + 启动盐」确定性抽样，
//!   当天内多次判定结果一致，跨天重抽；
//! - 运行中 30~70 分钟后随机短暂离开 2~6 分钟（任务说 2–6 分钟，
//!   C# 源码是 `Next(2, 6)` 即 2~5 分钟——以源码为准）；
//! - 热更新必须原地换配置（[`SessionScheduler::apply_config`]），不 new——
//!   否则当日累计/休息日/短暂离开排程清零，等于续一天额度。
//!
//! 时间用 `chrono::Local`（本机时区）；单测用 [`SessionScheduler::should_run_now_at`]
//! 注入任意时刻。

use chrono::{DateTime, Datelike, Local, NaiveTime, Timelike};
use v2_core::config::ScheduleConfig;

/// 作息调度器（有状态：当日累计、漂移、休息日、短暂离开排程）。
#[derive(Debug)]
pub struct SessionScheduler {
    cfg: ScheduleConfig,
    start: NaiveTime,
    end: NaiveTime,
    last_date: Option<chrono::NaiveDate>,
    drift_minutes: i64,
    elapsed_today: chrono::Duration,
    last_tick: Option<DateTime<Local>>,
    running: bool,
    next_break_at: Option<DateTime<Local>>,
    break_until: Option<DateTime<Local>>,
    rest_day: bool,
    rest_salt: u32,
    /// 本次调用是否刚从运行转入休息（引擎借此复位手柄残留按键）。
    pause_just_began: bool,
    /// 当前状态摘要（供日志/统计展示）。
    note: String,
    rng_state: u64,
}

fn parse_time(text: &str, fallback: &str) -> NaiveTime {
    let parse = |s: &str| -> Option<NaiveTime> {
        let (h, m) = s.split_once(':')?;
        let h: u32 = h.parse().ok()?;
        let m: u32 = m.parse().ok()?;
        NaiveTime::from_hms_opt(h, m, 0)
    };
    parse(text)
        .filter(|_| text.len() == 5)
        .or_else(|| parse(fallback))
        .unwrap_or_else(|| NaiveTime::from_hms_opt(9, 0, 0).expect("09:00 valid"))
}

impl SessionScheduler {
    /// 新建（配置 + 可选固定种子；种子缺省时取系统时间）。
    #[must_use]
    pub fn new(cfg: ScheduleConfig) -> Self {
        Self::with_seed(cfg, None)
    }

    /// 新建（测试用固定种子：盐与随机序列可复现）。
    #[must_use]
    pub fn with_seed(cfg: ScheduleConfig, seed: Option<u64>) -> Self {
        let (start, end) = (
            parse_time(&cfg.start_time, "09:00"),
            parse_time(&cfg.end_time, "23:30"),
        );
        let seed = seed.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
        });
        Self {
            cfg,
            start,
            end,
            last_date: None,
            drift_minutes: 0,
            elapsed_today: chrono::Duration::zero(),
            last_tick: None,
            running: true,
            next_break_at: None,
            break_until: None,
            rest_day: false,
            rest_salt: (seed ^ (seed >> 32)) as u32,
            pause_just_began: false,
            note: String::new(),
            rng_state: seed | 1,
        }
    }

    /// 热更新作息配置：只换配置与解析后的窗口，保留当日累计时长、漂移、
    /// 休息日、短暂离开与下次离开排程（C# `ApplyConfig` 同款，禁止 new）。
    pub fn apply_config(&mut self, next: ScheduleConfig) {
        self.cfg = next;
        self.start = parse_time(&self.cfg.start_time, "09:00");
        self.end = parse_time(&self.cfg.end_time, "23:30");
    }

    /// 当前配置（测试与诊断用）。
    #[must_use]
    pub fn config(&self) -> &ScheduleConfig {
        &self.cfg
    }

    /// 今日是否为随机整日休息（测试用）。
    #[must_use]
    pub fn is_rest_day(&self) -> bool {
        self.rest_day
    }

    /// 今日已累计挂机秒数（测试用）。
    #[must_use]
    pub fn acc_secs(&self) -> i64 {
        self.elapsed_today.num_seconds()
    }

fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// [lo, hi) 均匀整数。
    fn next_range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % ((hi - lo) as u64)) as i64
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn roll_day_if_needed(&mut self, now: DateTime<Local>) {
        let date = now.date_naive();
        if self.last_date == Some(date) {
            return;
        }
        self.last_date = Some(date);
        self.elapsed_today = chrono::Duration::zero();
        self.break_until = None;
        self.next_break_at = None;
        let drift_cap = self.cfg.drift_minutes.clamp(0, 120);
        self.drift_minutes = ((self.next_f64() * 2.0 - 1.0) * f64::from(drift_cap)).round() as i64;
        // 随机整日休息：日期 + 启动盐确定性哈希（C# 同款 wang 哈希）。
        self.rest_day = false;
        let chance = self.cfg.rest_day_chance_percent.clamp(0, 100);
        if chance > 0 {
            let day_number = date.num_days_from_ce() as u32;
            let mut h = day_number.wrapping_mul(2_654_435_761) ^ self.rest_salt;
            h ^= h >> 13;
            h = h.wrapping_mul(0x5bd1_e995);
            h ^= h >> 15;
            self.rest_day = (h % 100) < chance as u32;
        }
    }

    fn cap_reached(&self) -> bool {
        self.cfg.daily_cap_hours > 0.0 && self.elapsed_today.as_seconds_f64() >= self.cfg.daily_cap_hours * 3600.0
    }

    fn normalize_minutes(mins: i64) -> i64 {
        mins.rem_euclid(24 * 60)
    }

    fn in_window(&self, now: DateTime<Local>) -> bool {
        let start_m = self.start.hour() as i64 * 60 + self.start.minute() as i64;
        let end_m = self.end.hour() as i64 * 60 + self.end.minute() as i64;
        if start_m == end_m {
            return true;
        }
        let s = Self::normalize_minutes(start_m + self.drift_minutes);
        let e = Self::normalize_minutes(end_m + self.drift_minutes);
        let t = now.hour() as i64 * 60 + now.minute() as i64;
        if s <= e {
            t >= s && t < e
        } else {
            t >= s || t < e
        }
    }

    fn window_label(&self) -> (String, String) {
        let fmt = |base: NaiveTime| {
            let mins = Self::normalize_minutes(
                base.hour() as i64 * 60 + base.minute() as i64 + self.drift_minutes,
            );
            format!("{:02}:{:02}", mins / 60, mins % 60)
        };
        (fmt(self.start), fmt(self.end))
    }

    /// 评估当前时刻是否应挂机运行（引擎主循环每轮调用）。
    /// 内部完成时长累计与状态转换；返回 false 时引擎应复位手柄并慢轮询。
    pub fn should_run_now(&mut self) -> bool {
        self.should_run_now_at(Local::now())
    }

    /// 同上，时刻可注入（单测用）。
    pub fn should_run_now_at(&mut self, now: DateTime<Local>) -> bool {
        if !self.cfg.enabled {
            self.last_tick = None;
            self.note = "作息调度未启用".to_string();
            return true;
        }
        self.roll_day_if_needed(now);
        // 活跃时间内的运行时长累计（时间跳变 >10 分钟不累计，并清短暂离开排程）。
        let time_jump = self
            .last_tick
            .is_some_and(|prev| now.signed_duration_since(prev).num_minutes() > 10);
        if self.running {
            if let Some(t) = self.last_tick {
                if now > t && !time_jump && t.date_naive() == now.date_naive() {
                    self.elapsed_today += now.signed_duration_since(t);
                }
            }
        }
        self.last_tick = Some(now);
        if time_jump {
            self.next_break_at = None;
        }

        let break_over = self.break_until.is_none_or(|until| now >= until);
        let mut should = !self.rest_day && self.in_window(now) && !self.cap_reached() && break_over;
        if should && self.next_break_at.is_none() {
            self.next_break_at = Some(now + chrono::Duration::minutes(self.next_range(30, 71)));
        } else if !should && break_over {
            self.next_break_at = None;
        }
        // 运行中偶尔短暂离开 2~5 分钟。
        if should {
            if let Some(next_break) = self.next_break_at {
                if now >= next_break {
                    let break_min = self.next_range(2, 6);
                    self.break_until = Some(now + chrono::Duration::minutes(break_min));
                    self.next_break_at =
                        Some(now + chrono::Duration::minutes(self.next_range(30, 71)));
                    should = false;
                }
            }
        }

        let (win_start, win_end) = self.window_label();
        if should != self.running {
            self.pause_just_began = !should;
            self.running = should;
            if should {
                self.next_break_at = Some(now + chrono::Duration::minutes(self.next_range(30, 71)));
                self.break_until = None;
            }
        } else {
            self.pause_just_began = false;
        }

        let hours = self.elapsed_today.as_seconds_f64() / 3600.0;
        self.note = if self.running {
            format!(
                "运行中（今日已挂机 {hours:.1}/{:.1}h）",
                self.cfg.daily_cap_hours
            )
        } else {
            format!("作息休息中（今日 {win_start}–{win_end}，已挂机 {hours:.1}h）")
        };
        should
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn cfg(
        enabled: bool,
        start: &str,
        end: &str,
        cap: f64,
        drift: i32,
        rest: i32,
    ) -> ScheduleConfig {
        ScheduleConfig {
            enabled,
            start_time: start.to_string(),
            end_time: end.to_string(),
            daily_cap_hours: cap,
            drift_minutes: drift,
            rest_day_chance_percent: rest,
            ..Default::default()
        }
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn disabled_always_runs() {
        let mut s = SessionScheduler::with_seed(cfg(false, "09:00", "23:30", 0.0, 0, 0), Some(1));
        assert!(s.should_run_now_at(at(2026, 12, 4, 3, 0)));
    }

    #[test]
    fn window_and_overnight_window() {
        let mut s = SessionScheduler::with_seed(cfg(true, "09:00", "23:30", 0.0, 0, 0), Some(2));
        assert!(s.should_run_now_at(at(2026, 12, 4, 12, 0)));
        assert!(!s.should_run_now_at(at(2026, 12, 4, 8, 59)));
        assert!(!s.should_run_now_at(at(2026, 12, 4, 23, 30)));
        // 跨午夜 22:00–02:00。
        let mut n = SessionScheduler::with_seed(cfg(true, "22:00", "02:00", 0.0, 0, 0), Some(3));
        assert!(n.should_run_now_at(at(2026, 12, 4, 23, 0)));
        assert!(n.should_run_now_at(at(2026, 12, 5, 1, 0)));
        assert!(!n.should_run_now_at(at(2026, 12, 5, 3, 0)));
        assert!(!n.should_run_now_at(at(2026, 12, 5, 12, 0)));
    }

    #[test]
    fn daily_cap_stops_after_cap_hours() {
        let mut s = SessionScheduler::with_seed(cfg(true, "00:00", "00:00", 1.0, 0, 0), Some(4));
        // 全天窗口：1 分钟步进累计（C# 同款：>10 分钟跳变不累计；
        // 短暂离开 2~5 分钟只暂停累计，结束后继续）。60 分钟运行累计满后停机。
        let base = at(2026, 12, 4, 0, 0);
        let mut capped = false;
        for m in 0..=150i64 {
            let t = base + chrono::Duration::minutes(m);
            let running = s.should_run_now_at(t);
            if s.acc_secs() >= 3600 {
                assert!(!running, "累计满 1h 后应停机（m={m}）");
                capped = true;
                break;
            }
        }
        assert!(capped, "150 分钟内累计应满 1h 上限");
        // 次日清零恢复。
        assert!(s.should_run_now_at(at(2026, 12, 5, 0, 0)));
    }

    #[test]
    fn daily_cap_preserves_subsecond_polling_intervals() {
        let mut s = SessionScheduler::with_seed(cfg(true, "00:00", "00:00", 0.001, 0, 0), Some(4));
        let base = at(2026, 12, 4, 0, 0);
        for step in 0..18 {
            assert!(s.should_run_now_at(base + chrono::Duration::milliseconds(200 * step)));
        }
        assert!(!s.should_run_now_at(base + chrono::Duration::milliseconds(3600)));
        assert_eq!(s.acc_secs(), 3);
    }

    #[test]
    fn disabled_interval_does_not_count_against_daily_cap() {
        let on = cfg(true, "00:00", "00:00", 1.0, 0, 0);
        let base = at(2026, 12, 4, 0, 0);
        let mut s = SessionScheduler::with_seed(on.clone(), Some(4));
        assert!(s.should_run_now_at(base));
        assert!(s.should_run_now_at(base + chrono::Duration::seconds(10)));
        s.apply_config(ScheduleConfig { enabled: false, ..on.clone() });
        assert!(s.should_run_now_at(base + chrono::Duration::seconds(11)));
        s.apply_config(on);
        assert!(s.should_run_now_at(base + chrono::Duration::seconds(30)));
        assert_eq!(s.acc_secs(), 10);
    }

    #[test]
    fn rest_day_is_deterministic_within_a_day() {
        // 100% 休息概率：当天必休，且多次判定一致。
        let mut s = SessionScheduler::with_seed(cfg(true, "09:00", "23:30", 0.0, 0, 100), Some(42));
        assert!(!s.should_run_now_at(at(2026, 12, 4, 12, 0)));
        assert!(s.is_rest_day());
        assert!(!s.should_run_now_at(at(2026, 12, 4, 13, 0)));
        // 0% 永不休。
        let mut s2 = SessionScheduler::with_seed(cfg(true, "09:00", "23:30", 0.0, 0, 0), Some(42));
        assert!(s2.should_run_now_at(at(2026, 12, 4, 12, 0)));
        assert!(!s2.is_rest_day());
    }

    #[test]
    fn apply_config_keeps_today_state() {
        let mut s = SessionScheduler::with_seed(cfg(true, "00:00", "00:00", 1.0, 0, 0), Some(9));
        // 2 分钟步进累计 20 分钟（全部 <30 分钟，短暂离开排程尚未触发）。
        let base = at(2026, 12, 4, 0, 0);
        for m in (0..=20i64).step_by(2) {
            assert!(s.should_run_now_at(base + chrono::Duration::minutes(m)));
        }
        assert_eq!(s.acc_secs(), 1200);
        // 热更新只改窗口：累计不清零。
        s.apply_config(cfg(true, "00:00", "00:00", 1.0, 0, 0));
        assert_eq!(s.acc_secs(), 1200);
        for m in (22..=28i64).step_by(2) {
            assert!(s.should_run_now_at(base + chrono::Duration::minutes(m)));
        }
        assert_eq!(s.acc_secs(), 1680);
    }
}
