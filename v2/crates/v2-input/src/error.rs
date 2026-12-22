//! `v2-input` 的错误类型。

use std::fmt;

/// 输入后端（共享内存手柄 / VIIPER / 全局热键）的失败原因。
#[derive(Debug)]
pub enum InputError {
    /// 底层 I/O 或 Win32 调用失败（命名共享内存创建/打开/映射等）。
    Io(std::io::Error),
    /// 当前平台不支持该操作（例如在 Linux 上调用 Windows-only 后端）。
    UnsupportedPlatform(&'static str),
    /// 全局热键未就绪：配置未启用、已有实例在跑，或钩子安装失败
    /// （WH_KEYBOARD_LL 低级钩子 + 消息泵线程，跟随 C# `SmartHotkey`，
    /// 不用 `RegisterHotKey`：后者做不到鼠标键，且后台时读不到修饰键状态）。
    /// 钩子本身已落地（见 `hotkey.rs`），不再是 M1 时代的占位。
    HotkeyNotReady,
    /// 需要管理员权限的操作（如禁用/恢复真实手柄设备节点），当前进程未提权。
    /// 调用方不得静默当作成功：应明确告诉用户，或走提权计划任务/提权子进程。
    /// `String` 而非 `&'static str`：提权助手（runas）失败时的具体原因
    ///（Win32 错误码、超时）必须原样带给用户，静态串装不下。
    NeedsElevation(String),
    /// XInput 玩家 1（slot 0）仍被真实手柄/其他设备占用，虚拟手柄落不到玩家 1。
    SlotZeroOccupied(String),
    /// 共享内存映射无效（如长度不是 104 字节、魔数不符）。
    InvalidMapping(&'static str),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O 失败: {e}"),
            Self::UnsupportedPlatform(what) => write!(f, "当前平台不支持: {what}"),
            Self::HotkeyNotReady => {
                write!(f, "全局热键未就绪（未启用、已被占用或钩子安装失败）")
            }
            Self::NeedsElevation(what) => {
                write!(f, "需要管理员权限：{what}")
            }
            Self::SlotZeroOccupied(msg) => {
                write!(f, "玩家 1（slot 0）仍被占用：{msg}")
            }
            Self::InvalidMapping(msg) => write!(f, "共享内存映射无效: {msg}"),
        }
    }
}

impl std::error::Error for InputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for InputError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
