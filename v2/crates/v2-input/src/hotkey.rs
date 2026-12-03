//! 全局热键：配置、按键语义与纯状态机。
//!
//! 与 C# `HotkeyConfig` / `SmartHotkey` 的约定一致：
//! - 默认主热键 **Ctrl+T**（`VK_T = 0x54`，修饰键掩码 `Ctrl = 2`）；
//! - 主热键语义：第一次按 = 暂停，暂停中再按 = 彻底停止；
//! - 恢复热键默认不启用（`resume_virtual_key = 0`；可在配置里设为 `0x52` 等启用，
//!   默认修饰键 Ctrl+Shift）；
//! - 修饰键位掩码：Alt=1 Ctrl=2 Shift=4 Win=8；
//! - 防连发：同一主键未松开前不重复触发（C# 侧 `_heldMainVk` 去抖），
//!   否则"按一次暂停"会变成"暂停 + 立即停止"。
//!
//! 平台无关的部分（配置、显示、状态机）在这里实现并可单测；
//! 真正的钩子安装（WH_KEYBOARD_LL + 消息泵线程）是 M2 的事，见 [`GlobalHotkey`]。

#[cfg(target_os = "windows")]
use crate::error::InputError;

/// 修饰键位掩码（与 C# `HotkeyConfig` 一致）。
pub mod modifiers {
    pub const ALT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const SHIFT: u8 = 4;
    pub const WIN: u8 = 8;
}

/// 默认主热键虚拟键码：`VK_T`。
pub const DEFAULT_VIRTUAL_KEY: u16 = 0x54;
/// 默认主热键修饰键：Ctrl。
pub const DEFAULT_MODIFIERS: u8 = modifiers::CTRL;
/// 默认恢复热键修饰键：Ctrl+Shift。
pub const DEFAULT_RESUME_MODIFIERS: u8 = modifiers::CTRL | modifiers::SHIFT;

/// 全局热键配置（与 C# `HotkeyConfig` 的字段一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyConfig {
    /// 主热键虚拟键码（VK）；鼠标键时为鼠标键码（1=左 2=右 4=中 5=X1 6=X2）。
    pub virtual_key: u16,
    /// 主热键是否为鼠标键。
    pub is_mouse: bool,
    /// 主热键修饰键位掩码（Alt=1 Ctrl=2 Shift=4 Win=8）。
    pub modifiers: u8,
    /// 是否启用全局热键。
    pub enabled: bool,
    /// 恢复热键虚拟键码，0 = 不启用隐藏恢复热键。
    pub resume_virtual_key: u16,
    /// 恢复热键是否为鼠标键。
    pub resume_is_mouse: bool,
    /// 恢复热键修饰键，默认 Ctrl+Shift。
    pub resume_modifiers: u8,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            virtual_key: DEFAULT_VIRTUAL_KEY,
            is_mouse: false,
            modifiers: DEFAULT_MODIFIERS,
            enabled: true,
            resume_virtual_key: 0,
            resume_is_mouse: false,
            resume_modifiers: DEFAULT_RESUME_MODIFIERS,
        }
    }
}

impl HotkeyConfig {
    /// 是否启用了恢复热键。
    #[must_use]
    pub const fn has_resume(&self) -> bool {
        self.enabled && self.resume_virtual_key != 0
    }

    /// 把一组键规格格式化为可读字符串，如 `Ctrl+T`、`Ctrl+Shift+R`、`鼠标左键`。
    /// 与 C# `HotkeyConfig.SpecDisplay` 的键盘分支一致。
    #[must_use]
    pub fn display(&self) -> String {
        Self::spec_display(self.virtual_key, self.modifiers, self.is_mouse)
    }

    /// 恢复热键的可读字符串；未启用时返回 `None`。
    #[must_use]
    pub fn resume_display(&self) -> Option<String> {
        if !self.has_resume() {
            return None;
        }
        Some(Self::spec_display(
            self.resume_virtual_key,
            self.resume_modifiers,
            self.resume_is_mouse,
        ))
    }

    fn spec_display(code: u16, mods: u8, is_mouse: bool) -> String {
        if is_mouse {
            let name = match code {
                1 => "鼠标左键",
                2 => "鼠标右键",
                4 => "鼠标中键",
                5 => "鼠标侧键1",
                6 => "鼠标侧键2",
                other => return format!("鼠标键{other}"),
            };
            return name.to_string();
        }
        let mut s = String::new();
        if mods & modifiers::WIN != 0 {
            s.push_str("Win+");
        }
        if mods & modifiers::CTRL != 0 {
            s.push_str("Ctrl+");
        }
        if mods & modifiers::ALT != 0 {
            s.push_str("Alt+");
        }
        if mods & modifiers::SHIFT != 0 {
            s.push_str("Shift+");
        }
        // 常见虚拟键码的可读名；未知键码直接写十六进制。
        let key = match code {
            0x54 => "T",
            0x52 => "R",
            0x51 => "Q",
            0x50 => "P",
            0x20 => "Space",
            0x1B => "Esc",
            other => return format!("{s}VK_{other:#04X}"),
        };
        s.push_str(key);
        s
    }
}

/// 热键触发的动作（与 C# `SmartHotkey.HotkeyAction` 一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// 主热键触发：暂停 / 停止由调用方按当前状态决定（见 [`HotkeyState`]）。
    PauseStop,
    /// 恢复热键触发：从暂停恢复。
    Resume,
}

/// 主热键按下后调用方应做的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainPressOutcome {
    /// 运行中 → 暂停挂机（手柄保持当前状态，等待恢复或停止）。
    Pause,
    /// 已暂停 → 彻底停止（拉总闸、全松手）。
    Stop,
}

/// 全局热键的纯状态机：不碰任何系统调用，可在 Linux 上单测。
///
/// 状态转移（与 C# `SmartHotkey` 注释的调用方语义一致）：
/// 运行中按主热键 → [`MainPressOutcome::Pause`]；暂停中按主热键 →
/// [`MainPressOutcome::Stop`]；暂停中按恢复热键 → 恢复运行。
/// 恢复热键在运行中按下时无动作（返回 `None`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HotkeyState {
    paused: bool,
}

impl HotkeyState {
    #[must_use]
    pub const fn new() -> Self {
        Self { paused: false }
    }

    /// 是否处于暂停状态。
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// 主热键按下（调用方须先做"同一主键未松开不重复触发"的去抖）。
    pub fn on_main_press(&mut self) -> MainPressOutcome {
        if self.paused {
            MainPressOutcome::Stop
        } else {
            self.paused = true;
            MainPressOutcome::Pause
        }
    }

    /// 恢复热键按下；仅暂停中有效，成功恢复返回 `true`。
    pub fn on_resume_press(&mut self) -> bool {
        if self.paused {
            self.paused = false;
            true
        } else {
            false
        }
    }
}

/// 全局热键的 Windows 侧句柄（M1 只落 API 形态，不装钩子）。
///
/// 行为约定（M2 实现时遵守）：
/// - 用 WH_KEYBOARD_LL + WH_MOUSE_LL 低级钩子（跟随 C# `SmartHotkey`），
///   不用 `RegisterHotKey`：后者做不到鼠标键，且游戏在前台、助手在后台时
///   `GetKeyState` 读到的修饰键恒为 0，必须用 `GetAsyncKeyState` 读全局物理按键状态；
/// - 钩子须在带消息循环的线程上安装（M2 起一个专用消息泵线程）；
/// - 钩子回调在系统线程上执行，只做"识别按键 + 发事件"，UI 操作须封送回主线程；
/// - 同一主键未松开前不重复触发（防键盘自动连发导致"暂停变暂停+停止"）；
/// - 任一钩子安装失败时自动回滚已装的钩子，不泄漏；`Drop` 时反注册。
/// - M1 的 [`GlobalHotkey::register`] 只做配置校验，随后返回
///   [`InputError::HotkeyNotReady`]，明确表示钩子尚未落地。
#[cfg(target_os = "windows")]
pub struct GlobalHotkey {
    config: HotkeyConfig,
}

#[cfg(target_os = "windows")]
impl GlobalHotkey {
    /// 注册全局热键。
    ///
    /// # Errors
    /// - 配置未启用（`enabled == false`）时返回 `HotkeyNotReady`；
    /// - M1 尚未安装钩子：配置合法时同样返回 [`InputError::HotkeyNotReady`]，
    ///   调用方据此得知热键当前不可用，不得静默认为"已注册"。
    pub fn register(config: HotkeyConfig) -> Result<Self, InputError> {
        if !config.enabled {
            return Err(InputError::HotkeyNotReady);
        }
        // M2：在此安装 WH_KEYBOARD_LL / WH_MOUSE_LL 钩子并起消息泵线程。
        let _ = config;
        Err(InputError::HotkeyNotReady)
    }

    /// 当前注册的配置。
    #[must_use]
    pub const fn config(&self) -> HotkeyConfig {
        self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_ctrl_t() {
        let cfg = HotkeyConfig::default();
        assert_eq!(cfg.virtual_key, 0x54);
        assert_eq!(cfg.modifiers, modifiers::CTRL);
        assert!(cfg.enabled);
        assert!(!cfg.is_mouse);
        assert_eq!(cfg.resume_virtual_key, 0);
        assert!(!cfg.has_resume());
        assert_eq!(cfg.display(), "Ctrl+T");
        assert_eq!(cfg.resume_display(), None);
    }

    #[test]
    fn resume_display_when_enabled() {
        let cfg = HotkeyConfig {
            resume_virtual_key: 0x52,
            ..HotkeyConfig::default()
        };
        assert!(cfg.has_resume());
        assert_eq!(cfg.resume_display().as_deref(), Some("Ctrl+Shift+R"));
    }

    #[test]
    fn state_machine_pause_then_stop() {
        let mut st = HotkeyState::new();
        assert!(!st.is_paused());
        assert_eq!(st.on_main_press(), MainPressOutcome::Pause);
        assert!(st.is_paused());
        // 暂停中再按主热键 = 彻底停止。
        assert_eq!(st.on_main_press(), MainPressOutcome::Stop);
        assert!(
            st.is_paused(),
            "Stop 由调用方收尾并复位状态机，状态机本身不擅自清暂停"
        );
    }

    #[test]
    fn state_machine_resume_only_when_paused() {
        let mut st = HotkeyState::new();
        assert!(!st.on_resume_press(), "运行中按恢复热键无动作");
        st.on_main_press();
        assert!(st.on_resume_press());
        assert!(!st.is_paused());
        assert!(!st.on_resume_press(), "恢复后再次按恢复热键无动作");
    }
}
