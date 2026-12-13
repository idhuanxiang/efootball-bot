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
//! 平台无关的部分（配置、显示、状态机、按键匹配与去抖）在
//! 这里实现并可单测；Windows 钩子安装（WH_KEYBOARD_LL + 消息泵线程）
//! 在 [`GlobalHotkey`] 里实现（`#[cfg(windows)]`），Linux 上无钩子，
//! 调用方应按 `HotkeyNotReady` 向前端明示热键不可用。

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
    /// 与 C# `HotkeyConfig.SpecDisplay` 逐字一致：修饰键顺序 Win/Ctrl/Shift/Alt，
    /// 键名 `空格` / `0x..`（不是 `Space` / `VK_0x..`）；鼠标分支同样先写修饰键。
    #[must_use]
    pub fn display(&self) -> String {
        Self::spec_display(self.virtual_key, self.modifiers, self.is_mouse)
    }

    /// 从配置层（v2-core `HotkeyConfig` 的 i32 字段）转换。
    /// 任一值超出目标类型范围（虚拟键码超出 u16、修饰键超出 u8）时返回 `None`，
    /// 不静默回绕（`i32 as u16` 会截断高位，把非法键码变成另一个合法键）。
    /// 调用方应在转换失败时回退到 `HotkeyConfig::default()` 并记日志。
    /// 两份 `HotkeyConfig` 未合并为一份的原因：v2-core（i32，serde 序列化用）
    /// 与 v2-input（u16/u8，钩子层用）各有用途，合并要动序列化形状与钩子签名，
    /// 改动更大；这里用显式范围校验的转换函数兜底。
    #[must_use]
    pub fn from_config_values(
        virtual_key: i32,
        is_mouse: bool,
        modifiers: i32,
        enabled: bool,
        resume_virtual_key: i32,
        resume_is_mouse: bool,
        resume_modifiers: i32,
    ) -> Option<Self> {
        Some(Self {
            virtual_key: u16::try_from(virtual_key).ok()?,
            is_mouse,
            modifiers: u8::try_from(modifiers).ok()?,
            enabled,
            resume_virtual_key: u16::try_from(resume_virtual_key).ok()?,
            resume_is_mouse,
            resume_modifiers: u8::try_from(resume_modifiers).ok()?,
        })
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

    /// 与 C# `HotkeyConfig.SpecDisplay` / `KeyName` 逐字一致。
    /// 单一实现在 v2-core（[`v2_core::config::HotkeyConfig::spec_display`]），
    /// 这里只做 `u16`/`u8` → `i32` 的无损加宽转发，避免两份键名表漂移
    ///（P2-18）。结构体本身仍分两份：v2-core 的 `i32` 版走 serde，
    /// 这里的 `u16`/`u8` 版走 Windows 钩子，边界转换见
    /// [`Self::from_config_values`]。
    fn spec_display(code: u16, mods: u8, is_mouse: bool) -> String {
        v2_core::config::HotkeyConfig::spec_display(code as i32, mods as i32, is_mouse)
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

    /// 外部同步入口（C20）：GUI 按钮暂停/恢复时调用，让热键状态机与引擎的
    /// 暂停状态保持一致。现状：`BotEngine::set_paused` 不动 `HotkeyState`，
    /// GUI 恢复后下一次 Ctrl+T 会直接 Stop 而非 Pause；bot_host 侧应在
    /// GUI 暂停/恢复时调这里同步（`sync_paused(engine.is_paused())`）。
    /// 只改状态，不触发任何动作。
    pub fn sync_paused(&mut self, paused: bool) {
        self.paused = paused;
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

/// Windows 消息常量（钩子回调与单测共用）。
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;

/// 修饰键虚拟键码（`GetAsyncKeyState` 用）。
pub const VK_CONTROL: u16 = 0x11;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_MENU: u16 = 0x12;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;

/// 按键匹配（C# `SmartHotkey.MatchHotkey` 的移植，纯函数可单测）：
/// 主热键（键盘/鼠标须与配置的 `is_mouse` 一致、键码与修饰键全等）→
/// [`HotkeyAction::PauseStop`]；恢复热键 → [`HotkeyAction::Resume`]；否则 `None`。
#[must_use]
pub fn match_hotkey(
    cfg: &HotkeyConfig,
    code: u16,
    mods: u8,
    is_mouse: bool,
) -> Option<HotkeyAction> {
    if !cfg.enabled {
        return None;
    }
    if cfg.virtual_key != 0
        && cfg.is_mouse == is_mouse
        && code == cfg.virtual_key
        && mods == cfg.modifiers
    {
        return Some(HotkeyAction::PauseStop);
    }
    if cfg.resume_virtual_key != 0
        && cfg.resume_is_mouse == is_mouse
        && code == cfg.resume_virtual_key
        && mods == cfg.resume_modifiers
    {
        return Some(HotkeyAction::Resume);
    }
    None
}

/// 是否修饰键本身（按下修饰键不触发热键，C# `IsModifierVk` 同款）。
#[must_use]
pub const fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        VK_CONTROL
            | VK_SHIFT
            | VK_MENU
            | VK_LWIN
            | VK_RWIN
            | 0xA0
            | 0xA1
            | 0xA2
            | 0xA3
            | 0xA4
            | 0xA5
    )
}

/// 键盘按下是否应触发（C# `ShouldAcceptKeyDown` 的移植，纯函数可单测）：
/// 修饰键本身不触发；同一主键未松开前不重复触发（防自动连发导致
/// “按一次暂停变暂停+停止”）；丢过 WM_KEYUP 时按物理状态自愈清零。
pub fn should_accept_key_down(
    vk: u16,
    held_main_vk: &mut u16,
    is_key_physically_down: impl Fn(u16) -> bool,
) -> bool {
    if is_modifier_vk(vk) {
        return false;
    }
    if *held_main_vk != 0 && !is_key_physically_down(*held_main_vk) {
        *held_main_vk = 0;
    }
    if vk == *held_main_vk {
        return false;
    }
    *held_main_vk = vk;
    true
}

/// 鼠标按下是否应触发（C# `ShouldAcceptMouseDown` 的移植，纯函数可单测）：
/// 同一键未抬起前不重复触发；丢过 UP 消息时按物理状态自愈清零。
pub fn should_accept_mouse_down(
    button: u16,
    held_button: &mut u16,
    is_button_physically_down: impl Fn(u16) -> bool,
) -> bool {
    if button == 0 {
        return false;
    }
    if *held_button != 0 && !is_button_physically_down(*held_button) {
        *held_button = 0;
    }
    if button == *held_button {
        return false;
    }
    *held_button = button;
    true
}

/// 鼠标消息 → 按钮码（1=左 2=右 4=中 5=X1 6=X2，与 `HotkeyConfig` 的鼠标键码一致；
/// `WM_XBUTTONDOWN/UP` 时 `mouse_data` 高字 1→X1、2→X2；其他消息返回 0）。
/// C# `MouseProc` 的同款映射，纯函数可单测。
#[must_use]
pub const fn needs_keyboard_hook(cfg: &HotkeyConfig) -> bool {
    cfg.enabled
        && ((cfg.virtual_key != 0 && !cfg.is_mouse) || (cfg.has_resume() && !cfg.resume_is_mouse))
}

#[must_use]
pub const fn needs_mouse_hook(cfg: &HotkeyConfig) -> bool {
    cfg.enabled
        && ((cfg.virtual_key != 0 && cfg.is_mouse) || (cfg.has_resume() && cfg.resume_is_mouse))
}

#[must_use]
pub fn mouse_msg_to_button(msg: u32, mouse_data: u32) -> u16 {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => 1,
        WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
        WM_MBUTTONDOWN | WM_MBUTTONUP => 4,
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            if (mouse_data >> 16) == 1 {
                5
            } else if (mouse_data >> 16) == 2 {
                6
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// 热键触发后调用方应做的事（[`GlobalHotkey::poll_outcome`] 的返回值，
/// 已按 [`HotkeyState`] 折算过暂停/停止/恢复语义）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyOutcome {
    /// 运行中 → 暂停挂机。
    Pause,
    /// 已暂停 → 彻底停止。
    Stop,
    /// 暂停中 → 恢复运行。
    Resume,
}

/// 全局热键的 Windows 侧句柄（WH_KEYBOARD_LL / WH_MOUSE_LL 低级钩子 +
/// 专用消息泵线程，与 C# `SmartHotkey` 同款）。
///
/// 行为约定：
/// - 不用 `RegisterHotKey`：后者做不到鼠标键，且游戏在前台、助手在后台时
///   `GetKeyState` 读到的修饰键恒为 0，必须用 `GetAsyncKeyState` 读全局物理按键状态；
/// - 钩子在专用消息泵线程上安装（`PeekMessageW` 循环）；钩子回调只做
///   “识别按键 + 发事件”，不做 UI 操作；
/// - 同一主键未松开前不重复触发（防键盘自动连发导致“暂停变暂停+停止”）；
/// - 任一钩子安装失败时自动回滚已装的钩子，不泄漏；`Drop` 时反注册并停泵线程；
/// - 钩子只装需要的：主热键是键盘（或恢复热键是键盘）才装键盘钩子，
///   主热键是鼠标（或恢复热键是鼠标）才装鼠标钩子（与 C# `Register` 同款）。
///
/// 调用方用法：`register(cfg)` 后每拍调 [`GlobalHotkey::poll_outcome`]，
/// 返回 `Some(Pause/Stop/Resume)` 时执行对应动作；GUI 按钮暂停/恢复时调
/// [`GlobalHotkey::sync_paused`] 同步状态机（否则下一次主热键语义会错）。
/// 注意：钩子是全局的——热键按下时游戏也会收到该按键（与 C# 同款限制，
/// 需 Windows 真机验证是否与游戏抢键，见报告）。
#[cfg(target_os = "windows")]
pub struct GlobalHotkey {
    config: HotkeyConfig,
    receiver: std::sync::mpsc::Receiver<HotkeyAction>,
    state: HotkeyState,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread_id: std::sync::Arc<std::sync::atomic::AtomicU32>,
    pump: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::{Sender, SyncSender};
    use std::sync::{Arc, Mutex, OnceLock};

    pub const WH_KEYBOARD_LL: i32 = 13;
    pub const WH_MOUSE_LL: i32 = 14;
    pub const WM_QUIT: u32 = 0x0012;
    pub const WM_APP_RECONFIGURE: u32 = 0x8000 + 1;

    pub type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: HookProc,
            h_mod: isize,
            dw_thread_id: u32,
        ) -> isize;
        pub fn UnhookWindowsHookEx(hhk: isize) -> i32;
        pub fn CallNextHookEx(hhk: isize, n_code: i32, w_param: usize, l_param: isize) -> isize;
        pub fn GetAsyncKeyState(v_key: i32) -> i16;
        pub fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
        pub fn GetMessageW(
            lp_msg: *mut Msg,
            hwnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        pub fn PeekMessageW(
            lp_msg: *mut Msg,
            hwnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        pub fn PostThreadMessageW(
            id_thread: u32,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> i32;
        pub fn TranslateMessage(lp_msg: *const Msg) -> i32;
        pub fn DispatchMessageW(lp_msg: *const Msg) -> isize;
    }

    /// `MSG`（`HWND + UINT + WPARAM + LPARAM + DWORD + POINT`，x64 共 48 字节）。
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Msg {
        pub hwnd: isize,
        pub message: u32,
        pub _pad: u32,
        pub w_param: usize,
        pub l_param: isize,
        pub time: u32,
        pub pt_x: i32,
        pub pt_y: i32,
    }

    /// `KBDLLHOOKSTRUCT`（`vkCode` 在偏移 0 处）。
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Kbdllhookstruct {
        pub vk_code: u32,
        pub scan_code: u32,
        pub flags: u32,
        pub time: u32,
        pub dw_extra_info: usize,
    }

    /// `MSLLHOOKSTRUCT`（`mouseData` 在偏移 8 处）。
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Msllhookstruct {
        pub pt_x: i32,
        pub pt_y: i32,
        pub mouse_data: u32,
        pub flags: u32,
        pub time: u32,
        pub dw_extra_info: usize,
    }

    pub struct HookShared {
        pub config: HotkeyConfig,
        pub sender: SyncSender<HotkeyAction>,
        pub kb_hook: isize,
        pub ms_hook: isize,
        pub held_main_vk: u16,
        pub held_mouse_btn: u16,
    }

    pub fn hook_shared() -> &'static Mutex<Option<HookShared>> {
        static SHARED: OnceLock<Mutex<Option<HookShared>>> = OnceLock::new();
        SHARED.get_or_init(|| Mutex::new(None))
    }

    /// 物理按键是否正按下（`GetAsyncKeyState` 高位）。
    pub fn key_down(vk: u16) -> bool {
        (unsafe { GetAsyncKeyState(vk as i32) } & i16::MIN) != 0
    }

    /// 鼠标按钮是否正按下（按钮码 → 虚拟键码，C# `MouseButtonToVk` 同款）。
    pub fn mouse_button_down(button: u16) -> bool {
        let vk = match button {
            1 => 0x01,
            2 => 0x02,
            4 => 0x04,
            5 => 0x05,
            6 => 0x06,
            _ => return false,
        };
        key_down(vk)
    }

    /// 当前修饰键掩码（`GetAsyncKeyState` 读全局物理状态，与 C# `CurrentMods` 同款）。
    pub fn current_mods() -> u8 {
        let mut m = 0u8;
        if key_down(VK_CONTROL) {
            m |= modifiers::CTRL;
        }
        if key_down(VK_SHIFT) {
            m |= modifiers::SHIFT;
        }
        if key_down(VK_MENU) {
            m |= modifiers::ALT;
        }
        if key_down(VK_LWIN) || key_down(VK_RWIN) {
            m |= modifiers::WIN;
        }
        m
    }

    unsafe extern "system" fn keyboard_proc(n_code: i32, w_param: usize, l_param: isize) -> isize {
        let mut next_hook = 0isize;
        // P2-22：l_param 为空时不解引用，直接放行（Windows 保证 n_code >= 0 时有效，
        // 这里是防御性检查，消除最后一丝不确定）。
        if n_code >= 0 && l_param != 0 {
            let msg = w_param as u32;
            let vk = unsafe { *(l_param as *const Kbdllhookstruct) }.vk_code as u16;
            let mut guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(shared) = guard.as_mut() {
                next_hook = shared.kb_hook;
                if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                    if should_accept_key_down(vk, &mut shared.held_main_vk, key_down) {
                        if let Some(action) =
                            match_hotkey(&shared.config, vk, current_mods(), false)
                        {
                            let _ = shared.sender.try_send(action);
                        }
                    }
                } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP) && vk == shared.held_main_vk {
                    shared.held_main_vk = 0;
                }
            }
        }
        unsafe { CallNextHookEx(next_hook, n_code, w_param, l_param) }
    }

    unsafe extern "system" fn mouse_proc(n_code: i32, w_param: usize, l_param: isize) -> isize {
        let msg = w_param as u32;
        // Fast-path WM_MOUSEMOVE / WM_MOUSEWHEEL etc. without touching the mutex.
        if n_code < 0
            || l_param == 0
            || !matches!(
                msg,
                WM_LBUTTONDOWN
                    | WM_RBUTTONDOWN
                    | WM_MBUTTONDOWN
                    | WM_XBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONUP
                    | WM_MBUTTONUP
                    | WM_XBUTTONUP
            )
        {
            return unsafe { CallNextHookEx(0, n_code, w_param, l_param) };
        }
        let mut next_hook = 0isize;
        let mouse_data = unsafe { *(l_param as *const Msllhookstruct) }.mouse_data;
        let btn = mouse_msg_to_button(msg, mouse_data);
        {
            let mut guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(shared) = guard.as_mut() {
                next_hook = shared.ms_hook;
                match msg {
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                        if btn != 0
                            && should_accept_mouse_down(
                                btn,
                                &mut shared.held_mouse_btn,
                                mouse_button_down,
                            )
                        {
                            if let Some(action) =
                                match_hotkey(&shared.config, btn, current_mods(), true)
                            {
                                let _ = shared.sender.try_send(action);
                            }
                        }
                    }
                    WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP
                        if btn != 0 && btn == shared.held_mouse_btn =>
                    {
                        shared.held_mouse_btn = 0;
                    }
                    _ => {}
                }
            }
        }
        unsafe { CallNextHookEx(next_hook, n_code, w_param, l_param) }
    }

    fn sync_hooks_on_pump(module: isize) {
        let (want_kb, want_ms, cur_kb, cur_ms) = {
            let guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
            let Some(shared) = guard.as_ref() else {
                return;
            };
            (
                needs_keyboard_hook(&shared.config),
                needs_mouse_hook(&shared.config),
                shared.kb_hook,
                shared.ms_hook,
            )
        };
        let next_kb = match (want_kb, cur_kb) {
            (true, 0) => unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, keyboard_proc, module, 0) },
            (false, h) if h != 0 => {
                unsafe { UnhookWindowsHookEx(h) };
                0
            }
            _ => cur_kb,
        };
        let next_ms = match (want_ms, cur_ms) {
            (true, 0) => unsafe { SetWindowsHookExW(WH_MOUSE_LL, mouse_proc, module, 0) },
            (false, h) if h != 0 => {
                unsafe { UnhookWindowsHookEx(h) };
                0
            }
            _ => cur_ms,
        };
        let mut guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = guard.as_mut() {
            shared.kb_hook = next_kb;
            shared.ms_hook = next_ms;
        }
    }

    /// 消息泵线程：按需装钩子 → 发就绪信号 → 阻塞 `GetMessageW` 循环 → 退出时反注册。
    /// 钩子必须在带消息循环的线程上安装，低级钩子回调跑在该线程上。
    pub fn pump_loop(
        config: HotkeyConfig,
        sender: SyncSender<HotkeyAction>,
        ready: Sender<bool>,
        stop: Arc<AtomicBool>,
        thread_id: Arc<AtomicU32>,
    ) {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let mut msg = Msg::default();
        // Force creation of the thread message queue before publishing thread_id / ready.
        unsafe { PeekMessageW(&mut msg, 0, 0, 0, 0) };
        thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);

        let kb_hook = if needs_keyboard_hook(&config) {
            let h = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, keyboard_proc, module, 0) };
            if h == 0 {
                let _ = ready.send(false);
                return;
            }
            h
        } else {
            0
        };
        let ms_hook = if needs_mouse_hook(&config) {
            let h = unsafe { SetWindowsHookExW(WH_MOUSE_LL, mouse_proc, module, 0) };
            if h == 0 {
                if kb_hook != 0 {
                    unsafe { UnhookWindowsHookEx(kb_hook) };
                }
                let _ = ready.send(false);
                return;
            }
            h
        } else {
            0
        };
        {
            let mut guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(HookShared {
                config,
                sender,
                kb_hook,
                ms_hook,
                held_main_vk: 0,
                held_mouse_btn: 0,
            });
        }
        let _ = ready.send(true);
        while !stop.load(Ordering::Acquire) {
            let ret = unsafe { GetMessageW(&mut msg, 0, 0, 0) };
            if ret <= 0 || stop.load(Ordering::Acquire) {
                break;
            }
            if msg.message == WM_APP_RECONFIGURE {
                sync_hooks_on_pump(module);
                continue;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // 退出时反注册（任一失败不报错；`Drop` 里还有一道兜底）。
        let mut guard = hook_shared().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = guard.take() {
            if shared.kb_hook != 0 {
                unsafe { UnhookWindowsHookEx(shared.kb_hook) };
            }
            if shared.ms_hook != 0 {
                unsafe { UnhookWindowsHookEx(shared.ms_hook) };
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl GlobalHotkey {
    /// 注册全局热键（装 WH_KEYBOARD_LL / WH_MOUSE_LL 钩子并起消息泵线程）。
    ///
    /// # Errors
    /// - 配置未启用（`enabled == false`）时返回 [`InputError::HotkeyNotReady`]；
    /// - 已有一个热键实例在跑时返回 [`InputError::HotkeyNotReady`]
    ///   （低级钩子是进程全局的，不支持两个实例同时注册）；
    /// - 任一钩子安装失败时返回 [`InputError::HotkeyNotReady`]，已装的钩子已回滚。
    pub fn register(config: HotkeyConfig) -> Result<Self, InputError> {
        if !config.enabled {
            return Err(InputError::HotkeyNotReady);
        }
        // Hold the registration lock until the pump reports that its hooks are installed.
        static REGISTRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _registration = REGISTRATION.lock().unwrap_or_else(|e| e.into_inner());
        {
            let guard = win::hook_shared().lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_some() {
                return Err(InputError::HotkeyNotReady);
            }
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<HotkeyAction>(16);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_id = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let stop_clone = stop.clone();
        let thread_id_clone = thread_id.clone();
        let pump = std::thread::Builder::new()
            .name("v2-hotkey-pump".to_string())
            .spawn(move || win::pump_loop(config, tx, ready_tx, stop_clone, thread_id_clone))
            .map_err(|_| InputError::HotkeyNotReady)?;
        let installed = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap_or(false);
        if !installed {
            stop.store(true, std::sync::atomic::Ordering::Release);
            let tid = thread_id.load(std::sync::atomic::Ordering::Acquire);
            if tid != 0 {
                unsafe { win::PostThreadMessageW(tid, win::WM_QUIT, 0, 0) };
            }
            let _ = pump.join();
            return Err(InputError::HotkeyNotReady);
        }
        Ok(Self {
            config,
            receiver: rx,
            state: HotkeyState::new(),
            stop,
            thread_id,
            pump: Some(pump),
        })
    }

    /// 当前注册的配置。
    #[must_use]
    pub const fn config(&self) -> HotkeyConfig {
        self.config
    }

    /// Replace bindings while both hooks stay installed. Pending actions belong
    /// to the old bindings and are drained while hook callbacks are excluded.
    pub fn reconfigure(&mut self, config: HotkeyConfig) -> Result<(), InputError> {
        let mut guard = win::hook_shared().lock().unwrap_or_else(|e| e.into_inner());
        let shared = guard.as_mut().ok_or(InputError::HotkeyNotReady)?;
        while self.receiver.try_recv().is_ok() {}
        for (code, mouse) in [
            (config.virtual_key, config.is_mouse),
            (config.resume_virtual_key, config.resume_is_mouse),
        ] {
            if code != 0 && mouse && win::mouse_button_down(code) {
                shared.held_mouse_btn = code;
            } else if code != 0 && !mouse && win::key_down(code) {
                shared.held_main_vk = code;
            }
        }
        shared.config = config;
        self.config = config;
        drop(guard);
        let tid = self.thread_id.load(std::sync::atomic::Ordering::Acquire);
        if tid != 0 {
            unsafe { win::PostThreadMessageW(tid, win::WM_APP_RECONFIGURE, 0, 0) };
        }
        Ok(())
    }

    /// 是否处于暂停状态（热键状态机侧）。
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.state.is_paused()
    }

    /// 外部同步入口：GUI 按钮暂停/恢复时调用，让热键状态机与引擎的
    /// 暂停状态保持一致（与 [`HotkeyState::sync_paused`] 同语义）。
    pub fn sync_paused(&mut self, paused: bool) {
        self.state.sync_paused(paused);
    }

    /// 非阻塞取一个原始热键动作（调用方自己按 [`HotkeyState`] 折算语义）。
    /// 没有待处理动作时返回 `None`。
    pub fn try_recv_action(&mut self) -> Option<HotkeyAction> {
        self.receiver.try_recv().ok()
    }

    /// 取下一个已折算的热键结果：主热键按当前状态折算为暂停/停止，
    /// 恢复热键仅暂停中有效（运行中按下无动作，返回 `None`）。
    /// 宿主每拍调一次，有结果即执行对应动作。
    pub fn poll_outcome(&mut self) -> Option<HotkeyOutcome> {
        let action = self.try_recv_action()?;
        match action {
            HotkeyAction::PauseStop => Some(match self.state.on_main_press() {
                MainPressOutcome::Pause => HotkeyOutcome::Pause,
                MainPressOutcome::Stop => HotkeyOutcome::Stop,
            }),
            HotkeyAction::Resume => {
                if self.state.on_resume_press() {
                    Some(HotkeyOutcome::Resume)
                } else {
                    None
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let tid = self.thread_id.load(std::sync::atomic::Ordering::Acquire);
        if tid != 0 {
            unsafe { win::PostThreadMessageW(tid, win::WM_QUIT, 0, 0) };
        }
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
        // 兜底：泵线程已反注册并清空全局；若泵线程异常退出未清理，这里补拆。
        let mut guard = win::hook_shared().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = guard.take() {
            if shared.kb_hook != 0 {
                unsafe { win::UnhookWindowsHookEx(shared.kb_hook) };
            }
            if shared.ms_hook != 0 {
                unsafe { win::UnhookWindowsHookEx(shared.ms_hook) };
            }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod live_binding_tests {
    use super::*;

    #[test]
    fn rebind_drops_queued_input_and_preserves_paused_state() {
        let initial = HotkeyConfig::default();
        let (sender, receiver) = std::sync::mpsc::sync_channel(16);
        sender.try_send(HotkeyAction::PauseStop).unwrap();
        *win::hook_shared().lock().unwrap() = Some(win::HookShared {
            config: initial, sender, kb_hook: 0, ms_hook: 0,
            held_main_vk: 0, held_mouse_btn: 0,
        });
        let mut hook = GlobalHotkey {
            config: initial,
            receiver,
            state: HotkeyState::new(),
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            thread_id: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            pump: None,
        };
        hook.sync_paused(true);
        let updated = HotkeyConfig {
            virtual_key: 0x74,
            resume_virtual_key: 0x75,
            ..initial
        };
        hook.reconfigure(updated).unwrap();
        assert!(hook.poll_outcome().is_none());
        {
            let shared = win::hook_shared().lock().unwrap();
            let live = shared.as_ref().unwrap();
            assert!(match_hotkey(&live.config, initial.virtual_key, initial.modifiers, false).is_none());
            let action = match_hotkey(&live.config, updated.resume_virtual_key, updated.resume_modifiers, false).unwrap();
            live.sender.try_send(action).unwrap();
        }
        assert_eq!(hook.poll_outcome(), Some(HotkeyOutcome::Resume));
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
    fn spec_display_matches_csharp_order_and_names() {
        // 修饰键顺序 Win/Ctrl/Shift/Alt（旧实现是 Win/Ctrl/Alt/Shift）。
        assert_eq!(
            HotkeyConfig::spec_display(0x54, 8 | 2 | 4 | 1, false),
            "Win+Ctrl+Shift+Alt+T"
        );
        assert_eq!(HotkeyConfig::spec_display(0x20, 8, false), "Win+空格");
        assert_eq!(HotkeyConfig::spec_display(0xAB, 0, false), "0xAB");
        assert_eq!(HotkeyConfig::spec_display(0x70, 0, false), "F1");
        // 鼠标分支同样先写修饰键（旧实现直接返回键名，丢了修饰键）。
        assert_eq!(HotkeyConfig::spec_display(1, 2, true), "Ctrl+鼠标左键");
        assert_eq!(HotkeyConfig::spec_display(0x41, 0, false), "A");
        assert_eq!(HotkeyConfig::spec_display(0x30, 0, false), "0");
    }

    #[test]
    fn from_config_values_rejects_out_of_range_instead_of_wrapping() {
        // i32→u16 直接 as 会把 0x10054 截成 0x54（T）；这里必须拒绝。
        assert!(HotkeyConfig::from_config_values(0x10054, false, 2, true, 0, false, 6).is_none());
        assert!(HotkeyConfig::from_config_values(-1, false, 2, true, 0, false, 6).is_none());
        assert!(HotkeyConfig::from_config_values(0x54, false, 256, true, 0, false, 6).is_none());
        let cfg = HotkeyConfig::from_config_values(0x54, false, 2, true, 0x52, false, 6).unwrap();
        assert_eq!(
            cfg,
            HotkeyConfig {
                resume_virtual_key: 0x52,
                ..HotkeyConfig::default()
            }
        );
        assert_eq!(cfg.resume_display().as_deref(), Some("Ctrl+Shift+R"));
    }

    #[test]
    fn sync_paused_keeps_hotkey_state_consistent_with_gui() {
        // GUI 按钮暂停后同步：下一次主热键应为 Stop（已暂停），而不是 Pause。
        let mut st = HotkeyState::new();
        st.sync_paused(true);
        assert!(st.is_paused());
        assert_eq!(st.on_main_press(), MainPressOutcome::Stop);
        // GUI 按钮恢复后同步：下一次主热键应为 Pause，而不是 Stop。
        st.sync_paused(false);
        assert!(!st.is_paused());
        assert_eq!(st.on_main_press(), MainPressOutcome::Pause);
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

    #[test]
    fn match_hotkey_main_resume_and_mouse() {
        let cfg = HotkeyConfig::default();
        // 主热键 Ctrl+T：键码/修饰键/键盘三者全等才命中。
        assert_eq!(
            match_hotkey(&cfg, 0x54, modifiers::CTRL, false),
            Some(HotkeyAction::PauseStop)
        );
        assert_eq!(match_hotkey(&cfg, 0x54, 0, false), None);
        assert_eq!(match_hotkey(&cfg, 0x52, modifiers::CTRL, false), None);
        // 恢复热键默认未启用。
        assert_eq!(
            match_hotkey(&cfg, 0x52, modifiers::CTRL | modifiers::SHIFT, false),
            None
        );
        let cfg = HotkeyConfig {
            resume_virtual_key: 0x52,
            ..HotkeyConfig::default()
        };
        assert_eq!(
            match_hotkey(&cfg, 0x52, modifiers::CTRL | modifiers::SHIFT, false),
            Some(HotkeyAction::Resume)
        );
        // 恢复热键在运行中由状态机过滤，这里 match 本身仍命中。
        // 鼠标主热键：is_mouse 必须一致。
        let mouse = HotkeyConfig {
            virtual_key: 1,
            is_mouse: true,
            modifiers: 0,
            ..HotkeyConfig::default()
        };
        assert_eq!(
            match_hotkey(&mouse, 1, 0, true),
            Some(HotkeyAction::PauseStop)
        );
        assert_eq!(match_hotkey(&mouse, 1, 0, false), None);
        // 未启用时一律不命中。
        let off = HotkeyConfig {
            enabled: false,
            ..HotkeyConfig::default()
        };
        assert_eq!(match_hotkey(&off, 0x54, modifiers::CTRL, false), None);
    }

    #[test]
    fn key_down_debounce_and_self_heal() {
        let mut held = 0u16;
        // 首次按下接受。
        assert!(should_accept_key_down(0x54, &mut held, |_| true));
        // 按住不放的自动连发拒绝。
        assert!(!should_accept_key_down(0x54, &mut held, |_| true));
        // 丢过 KEYUP：物理已松开则自愈，下一按重新接受。
        assert!(should_accept_key_down(0x54, &mut held, |_| false));
        // 修饰键本身永不触发。
        assert!(!should_accept_key_down(VK_CONTROL, &mut held, |_| true));
    }

    #[test]
    fn mouse_down_debounce_and_xbutton_mapping() {
        let mut held = 0u16;
        assert!(should_accept_mouse_down(1, &mut held, |_| true));
        assert!(!should_accept_mouse_down(1, &mut held, |_| true));
        assert!(should_accept_mouse_down(1, &mut held, |_| false));
        assert!(!should_accept_mouse_down(0, &mut held, |_| true));
        assert_eq!(mouse_msg_to_button(WM_LBUTTONDOWN, 0), 1);
        assert_eq!(mouse_msg_to_button(WM_RBUTTONDOWN, 0), 2);
        assert_eq!(mouse_msg_to_button(WM_MBUTTONDOWN, 0), 4);
        assert_eq!(mouse_msg_to_button(WM_XBUTTONDOWN, 1 << 16), 5);
        assert_eq!(mouse_msg_to_button(WM_XBUTTONDOWN, 2 << 16), 6);
        assert_eq!(mouse_msg_to_button(WM_XBUTTONDOWN, 0), 0);
        assert_eq!(mouse_msg_to_button(WM_KEYDOWN, 0), 0);
    }

    #[test]
    fn hook_selection_skips_mouse_hook_for_keyboard_only_config() {
        let def = HotkeyConfig::default();
        assert!(needs_keyboard_hook(&def));
        assert!(!needs_mouse_hook(&def));

        let mouse_main = HotkeyConfig {
            virtual_key: 5,
            is_mouse: true,
            modifiers: 0,
            ..def
        };
        assert!(!needs_keyboard_hook(&mouse_main));
        assert!(needs_mouse_hook(&mouse_main));

        let mixed_resume = HotkeyConfig {
            resume_virtual_key: 6,
            resume_is_mouse: true,
            ..def
        };
        assert!(needs_keyboard_hook(&mixed_resume));
        assert!(needs_mouse_hook(&mixed_resume));

        let disabled = HotkeyConfig {
            enabled: false,
            ..mixed_resume
        };
        assert!(!needs_keyboard_hook(&disabled));
        assert!(!needs_mouse_hook(&disabled));
    }
}
