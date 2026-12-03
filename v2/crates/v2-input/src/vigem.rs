//! ViGEmBus 兜底后端（Windows-only，M1 只落 API 形态）。
//!
//! 背景（与 C# `VigemPad` 的定案一致，v3.3.0 回退定案）：ViGEm 虚拟 Xbox 360 手柄是
//! 唯一后端——系统按 XInput 轮询，游戏窗口失焦/后台时输入持续生效；eFootball 对
//! Xbox 形态全通道消费。代价是虚拟手柄占用 XInput 玩家 1（slot0）：eFootball 只认
//! slot0，真实手柄须在挂机期间让位。
//!
//! M1 落地范围：
//! - [`VigemPad::is_driver_installed`]：真检查——读注册表
//!   `HKLM\SYSTEM\CurrentControlSet\Services\ViGEmBus`，与 C# 做法相同；
//! - [`VigemPad::connect`] / [`VigemPad::submit`]：签名与行为约定已定，
//!   但原生 ViGEmClient 绑定（`vigem_client.dll` 的 CreateTarget / Submit /
//!   Disconnect）是 M2 的事，M1 的 `connect` 在驱动存在时仍返回
//!   [`InputError::VigemClientNotBound`]，绝不谎报"已连接"；
//! - slot0 / 身份微码常量与 C# 侧一致（见 [`SLOT_ZERO_GRACE_MS`]、
//!   [`IDENTITY_CODE`]、[`slot_zero_occupied_message`]）。
//!
//! 调用方选择后端的约定：优先走共享内存代理（xinput-proxy）；代理不可用
//! （如游戏进程未加载代理 DLL）且驱动已安装时，才由 M2 的 ViGEm 实现接管。

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};

use crate::error::InputError;
use crate::pad::PadState;

/// ViGEmBus 驱动服务注册表路径（与 C# `VigemPad.IsDriverInstalled` 一致）。
pub const DRIVER_SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\ViGEmBus";

/// slot0 被占用时的宽限（ms）：等系统把上一个设备/进程占的槽位真正释放。
pub const SLOT_ZERO_GRACE_MS: u64 = 5000;

/// 身份微码：虚拟手柄用左摇杆打出的"指纹"值（见 C# `PadSlotWitness`）。
/// 两轴同取一个精确值、且在死区外：游戏不会把它当方向输入，真人也不可能恰好摇出
/// 这个组合，因此可以在 slot0 上读回来确认"0 号槽上跑的到底是不是我们的虚拟手柄"。
pub const IDENTITY_CODE: i16 = -31000;

/// eFootball 菜单只响应 XInput Player 1（slot 0）。
/// 连接前若真实手柄已占用 slot 0，虚拟手柄必然落到 slot 1+，输入被游戏忽略。
/// 返回 `None` 表示 slot 0 空闲。纯函数，与 C# `SlotZeroOccupiedMessage` 一致。
#[must_use]
pub fn slot_zero_occupied_message(slot0_connected: bool) -> Option<&'static str> {
    if slot0_connected {
        Some(
            "玩家 1（XInput slot 0）仍被占用：真实手柄还占着它，虚拟手柄只能落到玩家 2，游戏不会响应 bot 输入。\
             请关闭手柄电源或拔掉 USB 线后重试（有线手柄在设备管理器里禁用后仍可能被系统认作已连接）。",
        )
    } else {
        None
    }
}

/// ViGEm 虚拟 Xbox 360 手柄（兜底后端）。
pub struct VigemPad {
    connected: bool,
}

impl VigemPad {
    /// ViGEmBus 是内核驱动服务，检查服务注册项即可（与 C# 做法相同）。
    #[must_use]
    pub fn is_driver_installed() -> bool {
        let key = wide(DRIVER_SERVICE_KEY);
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return false;
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        true
    }

    /// 连接虚拟手柄。
    ///
    /// # Errors
    /// - 驱动未安装 → [`InputError::VigemDriverMissing`]（调用方应走驱动安装流程，
    ///   见 C# `DriverInstaller`，首次约 10–30 秒，需管理员授权）；
    /// - 驱动已安装 → [`InputError::VigemClientNotBound`]：M1 尚未绑定
    ///   `vigem_client.dll`，M2 落地 CreateTarget / Submit / Disconnect 后
    ///   此分支改为成功连接。
    pub fn connect() -> Result<Self, InputError> {
        if !Self::is_driver_installed() {
            return Err(InputError::VigemDriverMissing);
        }
        // M2：在此 LoadLibrary("ViGEmClient.dll") 并 CreateTarget(Xbox360)，
        // 连接前做 slot0 占用检查（宽限 SLOT_ZERO_GRACE_MS），连接后用 XInput
        // 轮询确认虚拟手柄落到的真实 slot，并打 IDENTITY_CODE 做槽位见证。
        Err(InputError::VigemClientNotBound)
    }

    /// 是否已连接。
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    /// 提交一次手柄状态。
    ///
    /// # Errors
    /// 未连接时返回 [`InputError::VigemClientNotBound`]。M2 实现后，未连接返回
    /// `VigemClientNotBound` 的约定不变，提交失败返回 `Io` 错误。
    pub fn submit(&mut self, _state: &PadState) -> Result<(), InputError> {
        if !self.connected {
            return Err(InputError::VigemClientNotBound);
        }
        Ok(())
    }

    /// 断开虚拟手柄并释放控制器（M2 实现后在此 Disconnect + 释放 client）。
    pub fn disconnect(&mut self) {
        self.connected = false;
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
