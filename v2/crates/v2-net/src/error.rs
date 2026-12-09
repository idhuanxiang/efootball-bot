//! v2-net 的错误类型：手写 `Display` + `std::error::Error`，不引入
//! thiserror/anyhow（workspace 既有风格）。
//!
//! 约定：
//! - [`NetError::NotSupported`] 专用于 Linux 降级（ICMP、抓包、内存读、netsh）；
//! - [`NetError::Unavailable`] 专用于运行时缺失（Npcap 未装、未提权、游戏未运行）。

use std::error::Error;
use std::fmt;
use std::io;

/// v2-net 的全部可恢复错误。
#[derive(Debug)]
pub enum NetError {
    /// 底层 IO / 文件系统错误。
    Io(io::Error),
    /// 运行时缺失：Npcap 未装、未提权、游戏未运行等。
    Unavailable(String),
    /// 当前平台不支持该操作（主要是 Linux 上的 Windows-only 功能）。
    NotSupported(String),
    /// 权限不足（例如写防火墙规则需要管理员）。
    Permission(String),
    /// 配置非法（路径不存在、值不合理等）。
    InvalidConfig(String),
    /// 解析失败（JSON 损坏、地址非法等）。
    Parse(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "IO 错误：{e}"),
            Self::Unavailable(msg) => write!(f, "不可用：{msg}"),
            Self::NotSupported(msg) => write!(f, "当前平台不支持：{msg}"),
            Self::Permission(msg) => write!(f, "权限不足：{msg}"),
            Self::InvalidConfig(msg) => write!(f, "配置错误：{msg}"),
            Self::Parse(msg) => write!(f, "解析失败：{msg}"),
        }
    }
}

impl Error for NetError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for NetError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for NetError {
    fn from(e: serde_json::Error) -> Self {
        Self::Parse(e.to_string())
    }
}
