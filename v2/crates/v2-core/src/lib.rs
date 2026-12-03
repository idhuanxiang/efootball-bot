//! v2-core: shared types and utilities for efootball-bot v2.
//!
//! M1: `config`（与 C# 版 `AppConfig` 1:1 的 config.json 读写/迁移）与
//! `daily_stats`（与 `DailyStatsStore` 1:1 的 daily-stats.json 读写）。

use serde::Deserialize;

pub mod config;
pub mod daily_stats;

pub use config::AppConfig;
pub use daily_stats::{CalDate, DailyStatsData, DailyStatsStore, DayStat};

/// M0 placeholder — real core logic lands in M1+.
#[must_use]
pub fn placeholder() -> &'static str {
    "v2-core placeholder"
}

/// serde 辅助：显式 JSON `null` 按类型的默认值处理。
///
/// 对应 C# `EnsureSectionsNonNull`：配置段为 `null` 时按全新默认段处理，
/// 而不是整个文件报错。只用于嵌套配置段 / 集合字段；标量字段的 `null`
/// 在 C# 里对值类型会直接抛错（整份配置判损坏），因此不走这里。
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}
