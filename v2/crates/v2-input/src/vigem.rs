//! ViGEmBus 兜底后端（Windows-only）。
//!
//! 背景（与 C# `VigemPad` 的定案一致，v3.3.0 回退定案）：ViGEm 虚拟 Xbox 360 手柄是
//! 唯一后端——系统按 XInput 轮询，游戏窗口失焦/后台时输入持续生效；eFootball 对
//! Xbox 形态全通道消费。代价是虚拟手柄占用 XInput 玩家 1（slot0）：eFootball 只认
//! slot0，真实手柄须在挂机期间让位。
//!
//! 实现方式：`vigem_client.dll` 动态加载（不硬链接——驱动未装的机器上
//! 静态链接会直接起不来），解析 `vigem_alloc/connect/target_x360_alloc/
//! target_add/target_x360_update/target_get_user_index/target_remove/
//! target_free/vigem_disconnect/vigem_free` 后走 C# 同款连接流程：
//! slot0 占用宽限（5s）→ 连接前快照已占用槽位 → 建虚拟手柄 → 轮询找新设备定真实 slot。
//! 驱动未装时返回 [`InputError::VigemDriverMissing`]；DLL 缺失/符号缺失/
//! 分配失败时返回 [`InputError::VigemClientNotBound`]，绝不谎报“已连接”。
//!
//! 调用方选择后端的约定：优先走共享内存代理（xinput-proxy）；代理不可用
//! （如游戏进程未加载代理 DLL）且驱动已安装时，才由 ViGEm 实现接管。
//! 回退链（代理 → ViGEm → 报错停机）由宿主侧接线：见 `VigemPad::connect`，
//! 宿主在 worker 循环里 pad 后端选择处调用（见报告“合入接线点”）。

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};

use crate::error::InputError;
use crate::pad::PadState;
use crate::pad_probe;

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

/// `XUSB_REPORT`（12 字节，与 ViGEm 的 `vigem_target_x360_update` 入参同布局）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct XusbReport {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

impl From<&PadState> for XusbReport {
    fn from(s: &PadState) -> Self {
        Self {
            buttons: s.buttons,
            left_trigger: s.left_trigger,
            right_trigger: s.right_trigger,
            thumb_lx: s.thumb_lx,
            thumb_ly: s.thumb_ly,
            thumb_rx: s.thumb_rx,
            thumb_ry: s.thumb_ry,
        }
    }
}

type VigemClient = *mut c_void;
type VigemTarget = *mut c_void;
type VigemError = u32;

const VIGEM_ERROR_NONE: VigemError = 0;

type PfnAlloc = unsafe extern "C" fn() -> VigemClient;
type PfnFree = unsafe extern "C" fn(VigemClient);
type PfnConnect = unsafe extern "C" fn(VigemClient) -> VigemError;
type PfnDisconnect = unsafe extern "C" fn(VigemClient);
type PfnTargetAlloc = unsafe extern "C" fn() -> VigemTarget;
type PfnTargetFree = unsafe extern "C" fn(VigemTarget);
type PfnTargetAdd = unsafe extern "C" fn(VigemClient, VigemTarget) -> VigemError;
type PfnTargetRemove = unsafe extern "C" fn(VigemClient, VigemTarget) -> VigemError;
type PfnTargetUpdate = unsafe extern "C" fn(VigemClient, VigemTarget, XusbReport) -> VigemError;
type PfnTargetUserIndex = unsafe extern "C" fn(VigemClient, VigemTarget, *mut u32) -> VigemError;

/// 从 `vigem_client.dll` 解析出的函数表（动态加载，不硬链接）。
struct VigemFuncs {
    alloc: PfnAlloc,
    free: PfnFree,
    connect: PfnConnect,
    disconnect: PfnDisconnect,
    target_alloc: PfnTargetAlloc,
    target_free: PfnTargetFree,
    target_add: PfnTargetAdd,
    target_remove: PfnTargetRemove,
    target_update: PfnTargetUpdate,
    target_user_index: PfnTargetUserIndex,
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> isize;
    fn GetProcAddress(h_module: isize, lp_proc_name: *const u8) -> *mut c_void;
    fn FreeLibrary(h_lib_module: isize) -> i32;
}

/// 从 `vigem_client.dll` 解析函数表。失败时返回具体原因（DLL 缺失还是
/// 哪个导出符号缺失），调用方原样放进 [`InputError::VigemClientNotBound`]，
/// 不得再笼统报“尚未实现”。
fn load_vigem_funcs() -> Result<(isize, VigemFuncs), String> {
    let name: Vec<u16> = "vigem_client.dll"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dll = unsafe { LoadLibraryW(name.as_ptr()) };
    if dll == 0 {
        return Err(
            "vigem_client.dll 加载失败（LoadLibraryW 返回 0：库文件缺失或不在搜索路径）"
                .to_string(),
        );
    }
    macro_rules! proc {
        ($name:literal) => {{
            // 在调用点的 `unsafe` 块内展开，故这里不再套 `unsafe`。
            let p = GetProcAddress(dll, concat!($name, "\0").as_ptr());
            if p.is_null() {
                FreeLibrary(dll);
                return Err(format!("vigem_client.dll 缺少导出符号 {}", $name));
            }
            p
        }};
    }
    // 函数指针转写：x86-64 Windows 上只有一种调用约定，transmute 安全。
    let funcs = unsafe {
        VigemFuncs {
            alloc: std::mem::transmute::<*mut c_void, PfnAlloc>(proc!("vigem_alloc")),
            free: std::mem::transmute::<*mut c_void, PfnFree>(proc!("vigem_free")),
            connect: std::mem::transmute::<*mut c_void, PfnConnect>(proc!("vigem_connect")),
            disconnect: std::mem::transmute::<*mut c_void, PfnDisconnect>(proc!(
                "vigem_disconnect"
            )),
            target_alloc: std::mem::transmute::<*mut c_void, PfnTargetAlloc>(proc!(
                "vigem_target_x360_alloc"
            )),
            target_free: std::mem::transmute::<*mut c_void, PfnTargetFree>(proc!(
                "vigem_target_free"
            )),
            target_add: std::mem::transmute::<*mut c_void, PfnTargetAdd>(proc!("vigem_target_add")),
            target_remove: std::mem::transmute::<*mut c_void, PfnTargetRemove>(proc!(
                "vigem_target_remove"
            )),
            target_update: std::mem::transmute::<*mut c_void, PfnTargetUpdate>(proc!(
                "vigem_target_x360_update"
            )),
            target_user_index: std::mem::transmute::<*mut c_void, PfnTargetUserIndex>(proc!(
                "vigem_target_get_user_index"
            )),
        }
    };
    Ok((dll, funcs))
}

/// ViGEm 虚拟 Xbox 360 手柄（兜底后端）。
pub struct VigemPad {
    connected: bool,
    client: VigemClient,
    target: VigemTarget,
    funcs: Option<VigemFuncs>,
    dll: isize,
    /// 手柄在系统中的序号（0–3），-1 表示尚未取得（与 C# `UserIndex` 一致）。
    user_index: i32,
    /// 最近一次提交失败的文本（去重日志用：同一错误只打一次，见 `PadSink`）。
    last_submit_error: Option<String>,
    /// 自上次取走以来 `submit` 失败的次数（G32：宿主每拍取走一次，
    /// 折叠成一拍一次失败事件喂给 `PadRebuildTracker`；`publish` 本身
    /// 仍不返回错误，不丢整拍）。
    submit_failures: u32,
}

// 原始指针只在拥有它的线程上经 `&mut self` 访问（提交串行化由 `&mut` 保证）；
// 宿主把 `VigemPad` 交给工作线程独占使用，故可 `Send`，不可 `Sync`。
unsafe impl Send for VigemPad {}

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

    /// 连接虚拟手柄（slot0 被占用时阻断，与 C# `Connect()` 一致）。
    ///
    /// # Errors
    /// - 驱动未安装 → [`InputError::VigemDriverMissing`]；
    /// - slot0 在 5s 宽限后仍被占用 → [`InputError::SlotZeroOccupied`]；
    /// - DLL/符号缺失、分配或连接失败 → [`InputError::VigemClientNotBound`]。
    pub fn connect() -> Result<Self, InputError> {
        Self::connect_with_options(false)
    }

    /// 连接虚拟手柄。
    /// `allow_slot0_occupied = true` 时跳过连接前的 slot0 阻断，由调用方在连接后
    /// 用 [`crate::pad_probe`] 判定归属并自行纠正（与 C# `Connect(bool)` 一致）。
    ///
    /// # Errors
    /// 同 [`VigemPad::connect`]。
    pub fn connect_with_options(allow_slot0_occupied: bool) -> Result<Self, InputError> {
        if !Self::is_driver_installed() {
            return Err(InputError::VigemDriverMissing);
        }
        if !allow_slot0_occupied {
            pad_probe::wait_slot0_free(SLOT_ZERO_GRACE_MS).map_err(|e| match e {
                InputError::SlotZeroOccupied(msg) => {
                    let prefix = slot_zero_occupied_message(true).unwrap_or("");
                    InputError::SlotZeroOccupied(format!("{prefix}\n（{msg}）"))
                }
                other => other,
            })?;
        }
        // 连接前快照已占用槽位，连接后用 XInput 轮询找到新设备，即虚拟手柄真实 slot。
        let mut before = [false; 4];
        for (slot, occupied) in before.iter_mut().enumerate() {
            *occupied = pad_probe::is_slot_occupied(slot as u32);
        }
        let (dll, funcs) = load_vigem_funcs().map_err(|reason| {
            eprintln!("[v2-input] {reason}");
            InputError::VigemClientNotBound(reason)
        })?;
        let mut pad = Self {
            connected: false,
            client: std::ptr::null_mut(),
            target: std::ptr::null_mut(),
            funcs: None,
            dll,
            user_index: -1,
            last_submit_error: None,
            submit_failures: 0,
        };
        let client = unsafe { (funcs.alloc)() };
        if client.is_null() {
            eprintln!("[v2-input] vigem_alloc 返回空指针");
            unsafe { FreeLibrary(dll) };
            return Err(InputError::VigemClientNotBound(
                "vigem_alloc 返回空指针".to_string(),
            ));
        }
        pad.client = client;
        pad.funcs = Some(funcs);
        let funcs = pad.funcs.as_ref().unwrap();
        let rc = unsafe { (funcs.connect)(client) };
        if rc != VIGEM_ERROR_NONE {
            eprintln!("[v2-input] vigem_connect 失败（0x{rc:08X}）");
            pad.teardown();
            // 失败原因按是否提权区分（见 `InputError::vigem_connect_failed`）：
            // 未提权时真实原因是打不开 \\.\ViGEmBus（权限），不是驱动没装。
            return Err(InputError::vigem_connect_failed(
                rc,
                crate::physical_pad::is_elevated(),
            ));
        }
        let target = unsafe { (funcs.target_alloc)() };
        if target.is_null() {
            eprintln!("[v2-input] vigem_target_x360_alloc 返回空指针");
            pad.teardown();
            return Err(InputError::VigemClientNotBound(
                "vigem_target_x360_alloc 返回空指针".to_string(),
            ));
        }
        pad.target = target;
        let rc = unsafe { (funcs.target_add)(client, target) };
        if rc != VIGEM_ERROR_NONE {
            eprintln!("[v2-input] vigem_target_add 失败（0x{rc:08X}）");
            pad.teardown();
            return Err(InputError::VigemClientNotBound(format!(
                "vigem_target_add 失败（0x{rc:08X}）"
            )));
        }
        pad.connected = true;
        // 库本身常回报 -1，主动探测真实 slot（最多等约 2.5 秒系统注册设备）。
        pad.user_index = pad.detect_user_index(&before);
        Ok(pad)
    }

    /// 是否已连接。
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    /// 手柄在系统中的序号（0–3），-1 表示尚未取得（与 C# `UserIndex` 一致）。
    #[must_use]
    pub const fn user_index(&self) -> i32 {
        self.user_index
    }

    /// 把身份微码打到左摇杆上（之后须用 [`VigemPad::clear_identity_code`] 打回中位）。
    /// 与 C# `StampIdentityCode` 一致，供 [`crate::pad_probe::witness_with_pad`] 用。
    pub fn stamp_identity_code(&mut self) -> Result<(), InputError> {
        let mut s = PadState::neutral();
        s.thumb_lx = IDENTITY_CODE;
        s.thumb_ly = IDENTITY_CODE;
        self.submit(&s)
    }

    /// 撤回身份微码（左摇杆回中）。与 C# `ClearIdentityCode` 一致。
    pub fn clear_identity_code(&mut self) -> Result<(), InputError> {
        self.submit(&PadState::neutral())
    }

    /// 提交一次手柄状态。
    ///
    /// # Errors
    /// 未连接时返回 [`InputError::VigemClientNotBound`]；提交失败返回 `Io` 错误。
    pub fn submit(&mut self, state: &PadState) -> Result<(), InputError> {
        if !self.connected {
            return Err(InputError::VigemClientNotBound(
                "虚拟手柄未连接（submit 前未调用 connect 或已断开）".to_string(),
            ));
        }
        let Some(funcs) = self.funcs.as_ref() else {
            return Err(InputError::VigemClientNotBound(
                "虚拟手柄未连接（函数表为空）".to_string(),
            ));
        };
        let report = XusbReport::from(state);
        let rc = unsafe { (funcs.target_update)(self.client, self.target, report) };
        if rc != VIGEM_ERROR_NONE {
            return Err(InputError::Io(std::io::Error::other(format!(
                "ViGEm 提交失败（0x{rc:08X}）"
            ))));
        }
        Ok(())
    }

    /// 断开虚拟手柄并释放控制器（幂等；`Drop` 也调它）。
    pub fn disconnect(&mut self) {
        self.teardown();
    }

    /// 取走自上次取走以来 `submit` 失败的次数（G32，消费一次）。
    #[must_use]
    pub fn take_submit_failures(&mut self) -> u32 {
        std::mem::take(&mut self.submit_failures)
    }

    /// 最近一次提交失败的文本（宿主日志行「连续第 N 次：…」用；
    /// `None` = 尚未失败过）。
    #[must_use]
    pub fn last_submit_error_text(&self) -> Option<String> {
        self.last_submit_error.clone()
    }

    /// 探测虚拟手柄落到的真实 slot：连接前未占用、连接后新占用的槽位。
    /// 最多等约 2.5 秒（12 次 × 100/200ms，与 C# 循环一致）；找不到返回 -1。
    fn detect_user_index(&self, before: &[bool; 4]) -> i32 {
        let Some(funcs) = self.funcs.as_ref() else {
            return -1;
        };
        // 先问库本身（常回报 -1，不可全信）。
        let mut idx: u32 = 0;
        if unsafe { (funcs.target_user_index)(self.client, self.target, &mut idx) }
            == VIGEM_ERROR_NONE
            && idx < 4
            && !before[idx as usize]
        {
            return idx as i32;
        }
        for attempt in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(if attempt == 0 {
                100
            } else {
                200
            }));
            for (slot, was_occupied) in before.iter().enumerate() {
                if !was_occupied && pad_probe::is_slot_occupied(slot as u32) {
                    return slot as i32;
                }
            }
        }
        -1
    }

    /// 释放全部原生资源（target_remove → target_free → disconnect → free → FreeLibrary）。
    /// 任何一步失败都不报错（析构路径不抛错）；重复调用安全。
    fn teardown(&mut self) {
        if let Some(funcs) = self.funcs.take() {
            if !self.target.is_null() {
                unsafe {
                    let _ = (funcs.target_remove)(self.client, self.target);
                    (funcs.target_free)(self.target);
                }
                self.target = std::ptr::null_mut();
            }
            if !self.client.is_null() {
                unsafe {
                    (funcs.disconnect)(self.client);
                    (funcs.free)(self.client);
                }
                self.client = std::ptr::null_mut();
            }
        }
        if self.dll != 0 {
            unsafe { FreeLibrary(self.dll) };
            self.dll = 0;
        }
        self.connected = false;
        self.user_index = -1;
    }
}

impl Drop for VigemPad {
    fn drop(&mut self) {
        self.teardown();
    }
}

impl crate::pad::PadSink for VigemPad {
    /// 直连提交：失败不返回（引擎侧不因单次提交失败丢整拍，与代理侧同口径），
    /// 但同一错误文本只打一次 `eprintln`，避免每 200ms 一拍刷屏。
    fn publish(&mut self, state: &PadState) {
        if let Err(e) = self.submit(state) {
            self.submit_failures += 1;
            let text = e.to_string();
            if self.last_submit_error.as_deref() != Some(text.as_str()) {
                self.last_submit_error = Some(text.clone());
                eprintln!("[v2-input] ViGEm 提交失败（{text}），本次按键未送达");
            }
        }
    }

    /// ViGEm 没有心跳概念：连接由驱动维持，不需要周期性写动作。
    fn heartbeat(&mut self, _now_ms: u64) {}

    /// 全松手：发一次中性状态，不用断开（断开由宿主在循环结束时调 `disconnect`）。
    fn panic_release(&mut self) {
        let _ = self.submit(&PadState::neutral());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
