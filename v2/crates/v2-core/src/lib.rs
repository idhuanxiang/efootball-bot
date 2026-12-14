//! v2-core: shared types and utilities for efootball-bot v2.
//!
//! M1: `config`（与 C# 版 `AppConfig` 1:1 的 config.json 读写/迁移）与
//! `daily_stats`（与 `DailyStatsStore` 1:1 的 daily-stats.json 读写）。

use serde::Deserialize;

pub mod config;
pub mod daily_stats;
mod daily_stats_writer;
pub mod migration;

pub use config::AppConfig;
pub use daily_stats::{CalDate, DailyStatsData, DailyStatsStore, DayStat, ModeStat};
pub use daily_stats_writer::DailyStatsWriter;

/// M0 placeholder — real core logic lands in M1+.
/// 子进程统一用它起：Windows 上不带 `CREATE_NO_WINDOW` 的控制台程序
///（curl / powershell / taskkill / netsh / ipconfig 等）会闪出一个
///空白控制台窗口（复验截图：`C:\Windows\system32\curl.exe` 黑窗口
///常驻）。GUI 程序（explorer / 游戏本体）不受影响，加了也无害。
/// 非 Windows 上是空操作。
pub fn hide_console_window(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW = 0x08000000：不给子进程建控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

/// 解码一份 JSON 文本字节：处理 Windows 记事本默认写出的 BOM（C5）。
/// - UTF-8 BOM（EF BB BF）：去掉；
/// - UTF-16 LE/BE BOM（FF FE / FE FF）：转码为 UTF-8 后解析；
/// - 无 BOM：按 C# `File.ReadAllText` 的行为，非法 UTF-8 字节按替换字符处理。
///
/// 不做 BOM 处理时，`serde_json` 遇行首 U+FEFF 报 "expected value"，整个文件
/// 会被当成损坏（config 改名 `.bad` 跑默认、daily-stats 静默丢全部历史）。
pub(crate) fn decode_json_bytes(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest);
    }
    if bytes.len() >= 2 {
        let le = bytes[0] == 0xFF && bytes[1] == 0xFE;
        let be = bytes[0] == 0xFE && bytes[1] == 0xFF;
        if le || be {
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            return std::borrow::Cow::Owned(String::from_utf16_lossy(&units));
        }
    }
    String::from_utf8_lossy(bytes)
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
