//! `v2-input` 的错误类型。

use std::fmt;

/// 输入后端（共享内存手柄 / ViGEmBus / 全局热键）的失败原因。
#[derive(Debug)]
pub enum InputError {
    /// 底层 I/O 或 Win32 调用失败（命名共享内存创建/打开/映射等）。
    Io(std::io::Error),
    /// 当前平台不支持该操作（例如在 Linux 上调用 Windows-only 后端）。
    UnsupportedPlatform(&'static str),
    /// 未检测到 ViGEmBus 驱动（需先安装驱动，见 C# `DriverInstaller`）。
    VigemDriverMissing,
    /// ViGEmBus 驱动在，但原生 ViGEmClient 绑定尚未实现——M2 落地
    /// （`vigem_client.dll` 的 CreateTarget / Submit / Disconnect）。
    /// 在此之前 ViGEm 兜底不可用，不要静默降级为"假装已连接"。
    VigemClientNotBound,
    /// 全局热键 hook 尚未实现——M2 落地（WH_KEYBOARD_LL 低级钩子 + 消息泵线程，
    /// 跟随 C# `SmartHotkey`，不用 `RegisterHotKey`：后者做不到鼠标键，
    /// 且后台时读不到修饰键状态）。
    HotkeyNotReady,
    /// 需要管理员权限的操作（如禁用/恢复真实手柄设备节点），当前进程未提权。
    /// 调用方不得静默当作成功：应明确告诉用户，或走提权计划任务/提权子进程。
    NeedsElevation(&'static str),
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
            Self::VigemDriverMissing => {
                write!(f, "未检测到 ViGEmBus 驱动，需先安装驱动再连接虚拟手柄")
            }
            Self::VigemClientNotBound => write!(
                f,
                "ViGEmClient 原生绑定尚未实现（M2），ViGEm 兜底当前不可用"
            ),
            Self::HotkeyNotReady => {
                write!(f, "全局热键 hook 尚未实现（M2），热键当前不可用")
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
