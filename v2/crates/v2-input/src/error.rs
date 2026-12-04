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
    /// ViGEmBus 驱动已装，但原生 ViGEmClient 绑定失败：`vigem_client.dll`
    /// 缺失/导出符号缺失，或 `vigem_alloc` / `vigem_connect` /
    /// `vigem_target_add` 返回错误。绑定自 `77c6526` 起已真实落地
    /// （动态加载 + 上游同款连接流程），不再是 M1 时代的占位；
    /// `String` 里是具体失败步骤（含 Win32/ViGEm 返回码，见 `vigem.rs`），
    /// 文案不得再写“尚未实现”——复验机上正是这个旧文案把一次真实的
    /// 加载/连接失败谎报成了“桩”。
    VigemClientNotBound(String),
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
            Self::VigemDriverMissing => {
                write!(f, "未检测到 ViGEmBus 驱动，需先安装驱动再连接虚拟手柄")
            }
            Self::VigemClientNotBound(reason) => {
                write!(f, "ViGEm 客户端绑定失败（{reason}），ViGEm 兜底当前不可用")
            }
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

impl InputError {
    /// `vigem_connect` 失败的原因串（`VigemClientNotBound` 的具体内容）。
    ///
    /// 关键区分（复验 3 的根因）：`\\.\ViGEmBus` 只有管理员才能打开，
    /// 普通权限打开会被拒绝——此时失败的真实原因是权限，不是驱动没装
    ///（驱动本身可能好好的，服务 Running、设备 OK）。未提权时必须明说
    /// 权限 + 处置（以管理员身份运行，或切回 XInputProxy），不得让用户
    /// 以为驱动没装而去重装驱动；已提权时才是“驱动未运行或已被占用”。
    #[must_use]
    pub fn vigem_connect_failed(rc: u32, elevated: bool) -> Self {
        let reason = if elevated {
            format!("vigem_connect 失败（0x{rc:08X}：总线驱动未运行或已被占用）")
        } else {
            format!(
                "vigem_connect 失败（0x{rc:08X}）：当前进程未以管理员身份运行，\
                 ViGEmBus 设备（\\\\.\\ViGEmBus）只有管理员才能打开，普通权限打开会被拒绝——\
                 这不是驱动没装。请以管理员身份运行本程序，或把手柄后端切回 XInputProxy"
            )
        };
        Self::VigemClientNotBound(reason)
    }
}

impl From<std::io::Error> for InputError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vigem_client_not_bound_display_names_real_cause_not_stub() {
        // 复验回归：旧文案“尚未实现（M2）”把真实的加载/连接失败谎报成桩。
        // 新文案必须带具体失败步骤，且不得出现“尚未实现”。
        for reason in [
            "vigem_client.dll 加载失败（LoadLibraryW 返回 0）",
            "vigem_client.dll 缺少导出符号 vigem_target_add",
            "vigem_connect 失败（0xE0000201）",
        ] {
            let s = InputError::VigemClientNotBound(reason.to_string()).to_string();
            assert!(!s.contains("尚未实现"), "文案不得再谎称未实现：{s}");
            assert!(s.contains(reason), "文案必须带具体失败步骤：{s}");
            assert!(s.contains("ViGEm 兜底当前不可用"), "{s}");
        }
    }

    #[test]
    fn vigem_driver_missing_display_unchanged() {
        assert_eq!(
            InputError::VigemDriverMissing.to_string(),
            "未检测到 ViGEmBus 驱动，需先安装驱动再连接虚拟手柄"
        );
    }

    #[test]
    fn vigem_connect_failed_names_permission_when_not_elevated() {
        // 复验 3：asInvoker 下 vigem_connect 返回 0x20000000，
        // 真实原因是没权限打开 \\.\ViGEmBus，不是驱动没装。
        let s = InputError::vigem_connect_failed(0x2000_0000, false).to_string();
        assert!(s.contains("0x20000000"), "{s}");
        assert!(s.contains("管理员"), "{s}");
        assert!(s.contains("这不是驱动没装"), "{s}");
        assert!(!s.contains("未检测到 ViGEmBus 驱动"), "{s}");
        assert!(s.contains("切回 XInputProxy"), "{s}");
    }

    #[test]
    fn vigem_connect_failed_names_bus_when_elevated() {
        let s = InputError::vigem_connect_failed(0xE000_0200, true).to_string();
        assert!(s.contains("0xE0000200"), "{s}");
        assert!(s.contains("总线驱动未运行或已被占用"), "{s}");
        assert!(!s.contains("未以管理员身份运行"), "{s}");
    }
}
