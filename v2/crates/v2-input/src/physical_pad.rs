//! 真实手柄“玩家 1 释放”控制（C# `PhysicalPadControl` + `HidDeviceEnumerator` 的移植）。
//!
//! 为什么不用 HidHide 黑名单：HidHide 只过滤 HID 层打开请求，而 XInput
//!（xinput1_4 → XUSB/xinputhid IOCTL）不走该层——2026-10-12 实机验证：
//! 真实手柄已在黑名单且 Active=1，xinput1_4 slot0 仍报告连接。
//! 禁用设备节点对 XInput/DInput/RawInput 全部生效，是唯一可靠的释放手段。
//!
//! 禁用/启用需管理员权限：未提权时函数返回 [`InputError::NeedsElevation`]，
//! 绝不静默成功；宿主侧可走提权计划任务/提权子进程（与 C# 的
//! `RequestPadHide` / `RunTaskSilently` 同款，见报告“合入接线点”）。
//! 禁用清单持久化到 `{data_dir}/disabled-pads.txt`（一行一个实例路径，
//! 先记录后禁用，中途崩溃也能在下次启动时恢复；与 C# 的
//! `PadTakeoverConfig.DisabledPadDevs` 同义，文件形态不同而已）。
//!
//! 纯逻辑部分（实例路径匹配、虚拟总线判定之外的字符串规则）与平台无关，
//! 可在 Linux 上单测；设备枚举与 CM_* 调用是 Windows-only，
//! Linux 上返回 [`InputError::UnsupportedPlatform`]。

use std::path::{Path, PathBuf};

use crate::error::InputError;
#[cfg(target_os = "windows")]
use crate::pad_probe;
#[cfg(target_os = "windows")]
use std::ffi::c_void;

/// 禁用记录文件名（数据目录下，一行一个设备实例路径）。
pub const DISABLED_PADS_FILE: &str = "disabled-pads.txt";

/// HID 设备实例（实例路径 + 设备节点句柄，父节点判定用；与 C# `HidInstance` 一致）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidInstance {
    pub instance_path: String,
    pub dev_inst: u32,
}

/// 禁用真实手柄的结果（与 C# `DisableAll` 的 `(bool, string)` 一致）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HideResult {
    /// slot0 是否已释放。
    pub success: bool,
    /// 本次禁用的设备实例路径（含升级禁用的父设备）。
    pub disabled: Vec<String>,
    /// 给用户的结论。
    pub message: String,
}

/// 恢复真实手柄的结果（与 C# `RestoreAll` 的 `(bool, string)` 一致）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreResult {
    /// 是否全部恢复成功（失败项已保留在记录里待重试）。
    pub success: bool,
    /// 恢复的节点数（记录 + 兜底扫描）。
    pub restored: usize,
    /// 未能恢复的记录项（仍保留在记录文件里，下次再试）。
    pub failed: Vec<String>,
    /// 给用户的结论。
    pub message: String,
}

/// XInput 可见手柄的 HID 集合实例路径特征：XUSB/xinputhid 子设备必带 `&IG_00…IG_03` 段
///（Xbox 360/One/兼容 pad 均如此）。仅凭路径判定、不需要打开设备
///（与 C# `IsXInputStyleInstance` 一致，纯函数）。
/// 口径：`^HID\\[^\\]+&IG_0[0-3]\\`——首段以 `&IG_0d`（d=0..3）结尾。
#[must_use]
pub fn is_xinput_style_instance(instance_path: &str) -> bool {
    let upper = instance_path.to_ascii_uppercase();
    let Some(rest) = upper.strip_prefix("HID\\") else {
        return false;
    };
    let first = rest.split('\\').next().unwrap_or("");
    let Some(tail) = first.strip_suffix(['0', '1', '2', '3']) else {
        return false;
    };
    tail.ends_with("&IG_0")
}

/// 真实 PlayStation 系手柄的硬件 ID 前缀（DS4 两代/DualSense/Edge，
/// 与 C# `PhysicalPlayStationPrefixes` 一致，纯函数）。
const PHYSICAL_PLAYSTATION_PREFIXES: [&str; 4] = [
    "HID\\VID_054C&PID_05C4",
    "HID\\VID_054C&PID_09CC",
    "HID\\VID_054C&PID_0CE6",
    "HID\\VID_054C&PID_0E5F",
];

/// 蓝牙 LE 连接的手柄：输入经 BTHLEDEVICE 的 GATT HID 服务（UUID 1812），
/// 不产生经典 `HID\VID…&IG_` 集合；按 VID 白名单限定手柄厂商
///（与 C# `IsBleGamepadInstance` 一致，纯函数）。
const BLE_GAMEPAD_VID_TAGS: [&str; 6] = [
    "_DEV_VID&02045E_",
    "_DEV_VID&02054C_",
    "_DEV_VID&02057E_",
    "_DEV_VID&020F0D_",
    "_DEV_VID&0220D6_",
    "_DEV_VID&022DC8_",
];

#[must_use]
pub fn is_ble_gamepad_instance(instance_path: &str) -> bool {
    let upper = instance_path.to_ascii_uppercase();
    upper.starts_with("BTHLEDEVICE\\{00001812-0000-1000-8000-00805F9B34FB}")
        && BLE_GAMEPAD_VID_TAGS.iter().any(|t| upper.contains(t))
}

/// 当前存在的物理手柄设备节点（与 C# `IsPhysicalGamepadInstance` 一致，纯函数）：
/// XInput 可见（`&IG_` 段特征）∥ PlayStation 系前缀 ∥ 蓝牙 LE 手柄。
#[must_use]
pub fn is_physical_gamepad_instance(instance_path: &str) -> bool {
    if is_xinput_style_instance(instance_path) || is_ble_gamepad_instance(instance_path) {
        return true;
    }
    let upper = instance_path.to_ascii_uppercase();
    PHYSICAL_PLAYSTATION_PREFIXES
        .iter()
        .any(|p| upper.starts_with(p))
}

/// 禁用记录文件完整路径。
#[must_use]
pub fn disabled_pads_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DISABLED_PADS_FILE)
}

/// 读禁用记录（文件缺失/损坏返回空；每行一个实例路径）。
#[must_use]
pub fn read_disabled_record(data_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(disabled_pads_path(data_dir))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// 写禁用记录（原子写：tmp + rename；失败静默返回 false）。
/// 只在 Windows 的恢复路径上用（`restore_physical_pads` 保留失败项时），
/// Linux 上无调用方（`#[allow(dead_code)]` 压住跨平台死代码警告）。
#[allow(dead_code)]
fn write_disabled_record(data_dir: &Path, paths: &[String]) -> bool {
    if std::fs::create_dir_all(data_dir).is_err() {
        return false;
    }
    let path = disabled_pads_path(data_dir);
    let text = paths.join("\n");
    let tmp = path.with_extension("txt.tmp");
    if std::fs::write(&tmp, text.as_bytes()).is_err() {
        return false;
    }
    std::fs::rename(&tmp, &path).is_ok()
}

/// 把一批实例路径并入禁用记录（大小写不敏感去重；失败静默）。
/// 只在 Windows 的禁用路径上用（`hide_physical_pads` 先记录后禁用），
/// Linux 上无调用方（`#[allow(dead_code)]` 压住跨平台死代码警告）。
#[allow(dead_code)]
fn append_to_record(data_dir: &Path, paths: &[String]) {
    let mut merged = read_disabled_record(data_dir);
    for p in paths {
        if !merged.iter().any(|e| e.eq_ignore_ascii_case(p)) {
            merged.push(p.clone());
        }
    }
    write_disabled_record(data_dir, &merged);
}

/// 是否存在未恢复的禁用记录（GUI 启动/退出时判断是否触发恢复；与 C# `HasPendingRestore` 一致）。
#[must_use]
pub fn has_pending_restore(data_dir: &Path) -> bool {
    !read_disabled_record(data_dir).is_empty()
}

// ---------------- Windows-only：设备枚举与 CM_* 调用 ----------------

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;

    pub const DIGCF_PRESENT: u32 = 0x0000_0002;
    pub const CR_SUCCESS: u32 = 0;
    pub const DN_HAS_PROBLEM: u32 = 0x0000_0400;
    pub const CM_PROB_DISABLED: u32 = 22;
    pub const TOKEN_QUERY: u32 = 0x0000_0008;
    pub const TOKEN_ELEVATION_CLASS: u32 = 20;
    pub const DEVPROP_TYPE_BOOLEAN: u32 = 0x0000_0011;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Guid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    pub const GUID_DEVCLASS_HIDCLASS: Guid = Guid {
        data1: 0x745A_17A0,
        data2: 0x74D3,
        data3: 0x11D0,
        data4: [0xB6, 0xFE, 0x00, 0xA0, 0xC9, 0x0F, 0x57, 0xDA],
    };

    /// `DEVPKEY_Device_IsConnected`（`{83DA6326-97A6-4088-9453-A1923F573B29}, 8`）。
    pub const DEVPKEY_DEVICE_IS_CONNECTED: Devpropkey = Devpropkey {
        fmtid: Guid {
            data1: 0x83DA_6326,
            data2: 0x97A6,
            data3: 0x4088,
            data4: [0x94, 0x53, 0xA1, 0x92, 0x3F, 0x57, 0x3B, 0x29],
        },
        pid: 8,
    };

    #[repr(C)]
    pub struct Devpropkey {
        pub fmtid: Guid,
        pub pid: u32,
    }

    #[repr(C)]
    pub struct SpDevinfoData {
        pub cb_size: u32,
        pub class_guid: Guid,
        pub dev_inst: u32,
        pub reserved: usize,
    }

    #[repr(C)]
    pub struct TokenElevation {
        pub token_is_elevated: u32,
    }

    #[link(name = "setupapi")]
    extern "system" {
        pub fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: isize,
            flags: u32,
        ) -> isize;
        pub fn SetupDiEnumDeviceInfo(
            device_info_set: isize,
            member_index: u32,
            device_info_data: *mut SpDevinfoData,
        ) -> i32;
        pub fn SetupDiDestroyDeviceInfoList(device_info_set: isize) -> i32;
        pub fn SetupDiGetDevicePropertyW(
            device_info_set: isize,
            device_info_data: *mut SpDevinfoData,
            property_key: *const Devpropkey,
            property_type: *mut u32,
            property_buffer: *mut u8,
            property_buffer_size: u32,
            required_size: *mut u32,
            flags: u32,
        ) -> i32;
    }

    #[link(name = "cfgmgr32")]
    extern "system" {
        pub fn CM_Get_Device_IDW(
            dn_dev_inst: u32,
            buffer: *mut u16,
            buffer_len: u32,
            ul_flags: u32,
        ) -> u32;
        pub fn CM_Get_Parent(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
        pub fn CM_Get_DevNode_Status(
            pul_status: *mut u32,
            pul_problem: *mut u32,
            dn_dev_inst: u32,
            ul_flags: u32,
        ) -> u32;
        pub fn CM_Disable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
        pub fn CM_Enable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
        pub fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> u32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub fn OpenProcessToken(
            process_handle: isize,
            desired_access: u32,
            token_handle: *mut isize,
        ) -> i32;
        pub fn GetTokenInformation(
            token_handle: isize,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetCurrentProcess() -> isize;
        pub fn CloseHandle(h_object: isize) -> i32;
    }

    pub fn device_id(dev_inst: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        let rc = unsafe { CM_Get_Device_IDW(dev_inst, buf.as_mut_ptr(), 512, 0) };
        if rc != CR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub fn parent_of(dev_inst: u32) -> Option<u32> {
        let mut parent = 0u32;
        if unsafe { CM_Get_Parent(&mut parent, dev_inst, 0) } != CR_SUCCESS {
            return None;
        }
        Some(parent)
    }

    pub fn is_disabled(dev_inst: u32) -> bool {
        let mut status = 0u32;
        let mut problem = 0u32;
        (unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) }) == CR_SUCCESS
            && (status & DN_HAS_PROBLEM) != 0
            && problem == CM_PROB_DISABLED
    }

    /// 读单个节点的 `DEVPKEY_Device_IsConnected`。`None` = 节点无此属性。
    fn query_is_connected(dev_inst: u32) -> Option<bool> {
        unsafe {
            let set =
                SetupDiGetClassDevsW(&GUID_DEVCLASS_HIDCLASS, std::ptr::null(), 0, DIGCF_PRESENT);
            if set == -1 {
                return None;
            }
            let mut result = None;
            let mut data = SpDevinfoData {
                cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
                class_guid: GUID_DEVCLASS_HIDCLASS,
                dev_inst: 0,
                reserved: 0,
            };
            let mut i = 0u32;
            while SetupDiEnumDeviceInfo(set, i, &mut data) != 0 {
                i += 1;
                if data.dev_inst != dev_inst {
                    continue;
                }
                let mut ptype = 0u32;
                let mut val = 0u8;
                let mut needed = 0u32;
                let ok = SetupDiGetDevicePropertyW(
                    set,
                    &mut data,
                    &DEVPKEY_DEVICE_IS_CONNECTED,
                    &mut ptype,
                    &mut val,
                    1,
                    &mut needed,
                    0,
                );
                if ok != 0 && ptype == DEVPROP_TYPE_BOOLEAN {
                    result = Some(val != 0);
                }
                break;
            }
            SetupDiDestroyDeviceInfoList(set);
            result
        }
    }

    /// 设备节点（含祖先链）是否“当前物理连接”（与 C# `IsDevNodeConnected` 一致）：
    /// 蓝牙栈在 BTHLE/BTHENUM 节点上维护该属性，是“配对”与“连接”的唯一可靠区分；
    /// 属性缺失或查询异常按已连接兜底（宁可多禁不漏禁）。
    pub fn is_connected(dev_inst: u32) -> bool {
        let mut cur = dev_inst;
        for _ in 0..=3 {
            if let Some(v) = query_is_connected(cur) {
                return v;
            }
            match parent_of(cur) {
                Some(p) => cur = p,
                None => return true, // 到达树根整链无该属性：按已连接兜底
            }
        }
        true
    }
}

/// 当前进程是否已提权（管理员）。Linux 上恒为 `false`。
#[must_use]
pub fn is_elevated() -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        unsafe {
            let mut token: isize = 0;
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token == 0 {
                return false;
            }
            let mut elevation = TokenElevation {
                token_is_elevated: 0,
            };
            let mut ret_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                &mut elevation as *mut TokenElevation as *mut c_void,
                std::mem::size_of::<TokenElevation>() as u32,
                &mut ret_len,
            );
            CloseHandle(token);
            ok != 0 && elevation.token_is_elevated != 0
        }
    }
}

/// 设备节点的祖先链（最多 4 级）里是否出现虚拟总线特征
///（与 C# `IsVirtualBusChild` 一致，真假手柄唯一可靠判据）：
/// ViGEm Xbox360 的 HID 集合父即 ViGEmBus 命名节点；ViGEm DS4 链上有
/// `ROOT\SYSTEM\` 根枚举节点；真实 USB/蓝牙设备挂在集线器/ACPI 下，永不撞。
/// 父节点链中途查询失败按虚拟兜底（保守：宁可多拉黑不漏黑名单）；
/// 走到树根查清则如实判定。Linux 上恒返回 `false`（无设备树可查）。
#[must_use]
pub fn is_virtual_bus_child(dev_inst: u32) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dev_inst;
        false
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        let mut cur = dev_inst;
        for _ in 0..=4 {
            let Some(id) = device_id(cur) else {
                return true; // 节点查询失败：按虚拟兜底
            };
            if id.starts_with("ViGEmBus") || id.to_ascii_uppercase().starts_with("ROOT\\SYSTEM\\") {
                return true;
            }
            match parent_of(cur) {
                Some(p) => cur = p,
                None => return false, // 到达树根：整链查清，非虚拟
            }
        }
        false // 深度用尽未见虚拟特征：按物理
    }
}

/// 设备节点的父节点（实例路径 + 句柄）；取不到返回 `None`。
/// Linux 上恒返回 `None`。
#[must_use]
pub fn get_parent(dev_inst: u32) -> Option<HidInstance> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dev_inst;
        None
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        let parent = parent_of(dev_inst)?;
        let path = device_id(parent)?;
        Some(HidInstance {
            instance_path: path,
            dev_inst: parent,
        })
    }
}

/// 当前系统中存在的全部 HID 设备实例（Present only；与 C# `EnumerateAllInstances` 一致）。
/// Linux 上返回 `UnsupportedPlatform`。
pub fn enumerate_all_instances() -> Result<Vec<HidInstance>, InputError> {
    #[cfg(not(target_os = "windows"))]
    {
        Err(InputError::UnsupportedPlatform(
            "HID 设备枚举仅支持 Windows",
        ))
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        unsafe {
            let set =
                SetupDiGetClassDevsW(&GUID_DEVCLASS_HIDCLASS, std::ptr::null(), 0, DIGCF_PRESENT);
            if set == -1 {
                return Err(InputError::Io(std::io::Error::other(
                    "SetupDiGetClassDevs 失败（HID 设备枚举）",
                )));
            }
            let mut list = Vec::new();
            let mut data = SpDevinfoData {
                cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
                class_guid: GUID_DEVCLASS_HIDCLASS,
                dev_inst: 0,
                reserved: 0,
            };
            let mut i = 0u32;
            while SetupDiEnumDeviceInfo(set, i, &mut data) != 0 {
                i += 1;
                if let Some(path) = device_id(data.dev_inst) {
                    list.push(HidInstance {
                        instance_path: path,
                        dev_inst: data.dev_inst,
                    });
                }
            }
            SetupDiDestroyDeviceInfoList(set);
            Ok(list)
        }
    }
}

/// 当前存在的物理手柄设备节点（仅统计已启用的——上次挂机禁用过的节点依然 PRESENT；
/// 与 C# `FindPhysicalGamepadDevNodes` 一致）。
pub fn find_physical_gamepad_dev_nodes() -> Result<Vec<HidInstance>, InputError> {
    let mut result = Vec::new();
    for inst in enumerate_all_instances()? {
        if !is_physical_gamepad_instance(&inst.instance_path) {
            continue;
        }
        if is_virtual_bus_child(inst.dev_inst) {
            continue;
        }
        #[cfg(target_os = "windows")]
        {
            if win::is_disabled(inst.dev_inst) {
                continue;
            }
        }
        result.push(inst);
    }
    Ok(result)
}

/// 当前是否存在处于“已禁用”状态的 XInput 手柄节点（记录丢失时的检测兜底；
/// 与 C# `HasDisabledGamepad` 一致）。Linux 上返回 `false`。
pub fn has_disabled_gamepad() -> Result<bool, InputError> {
    #[cfg(not(target_os = "windows"))]
    {
        Ok(false)
    }
    #[cfg(target_os = "windows")]
    {
        for node in enumerate_all_instances()? {
            if !is_physical_gamepad_instance(&node.instance_path) {
                continue;
            }
            if is_virtual_bus_child(node.dev_inst) {
                continue;
            }
            if win::is_disabled(node.dev_inst) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// 禁用当前全部物理手柄设备节点以释放 XInput 玩家 1（与 C# `DisableAll` 同流程）：
/// 只禁“真的连着”的手柄 → 先记录后禁用 → 轮询 slot0（8s）→ 仍被占用则升级
/// 禁用各集合的父设备（手柄自身的 USB 设备节点，永远不会是集线器）→ 再轮询 8s。
/// 节点已禁用但玩家 1 仍被占用时返回 `success: false`（XInput 形虚拟手柄软件
/// 常驻槽位，本程序虚拟手柄也是 Xbox 360 形态，必须有 slot0 才能被游戏消费）。
///
/// # Errors
/// - 未提权 → [`InputError::NeedsElevation`]（绝不静默成功）；
/// - 设备枚举失败 → `Io`。
pub fn hide_physical_pads(data_dir: &Path) -> Result<HideResult, InputError> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = data_dir;
        Err(InputError::UnsupportedPlatform(
            "禁用真实手柄仅支持 Windows",
        ))
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        if !is_elevated() {
            return Err(InputError::NeedsElevation(
                "禁用真实手柄设备节点需要管理员权限：请以管理员身份运行，或由宿主走提权计划任务",
            ));
        }
        let all_enabled = find_physical_gamepad_dev_nodes()?;
        let mut leaves: Vec<HidInstance> = all_enabled
            .iter()
            .filter(|n| is_connected(n.dev_inst))
            .cloned()
            .collect();
        if leaves.is_empty() && !all_enabled.is_empty() && pad_probe::is_slot_occupied(0) {
            leaves = all_enabled.clone();
        }
        if leaves.is_empty() {
            return Ok(HideResult {
                success: true,
                disabled: vec![],
                message: "未发现已启用的物理手柄（可能已禁用或未连接）".to_string(),
            });
        }
        // 先记录后禁用：进程中途崩溃时恢复逻辑仍能按清单启用。
        let leaf_paths: Vec<String> = leaves.iter().map(|l| l.instance_path.clone()).collect();
        append_to_record(data_dir, &leaf_paths);
        let mut disabled = leaf_paths.clone();
        for leaf in &leaves {
            unsafe { CM_Disable_DevNode(leaf.dev_inst, 0) };
        }
        if pad_probe::wait_slot0_free(8000).is_ok() {
            let message = format!("已禁用 {} 个手柄节点：{}", leaves.len(), disabled.join(";"));
            return Ok(HideResult {
                success: true,
                disabled,
                message,
            });
        }
        // 升级：禁用父设备（真实 360 手柄的 XInput 接口可能挂在父节点而非 HID 集合上）。
        let mut parents: Vec<HidInstance> = Vec::new();
        for leaf in &leaves {
            let Some(parent) = get_parent(leaf.dev_inst) else {
                continue;
            };
            if parent
                .instance_path
                .to_ascii_uppercase()
                .starts_with("USB\\ROOT_HUB")
            {
                continue;
            }
            if parents.iter().any(|p| p.dev_inst == parent.dev_inst) {
                continue;
            }
            parents.push(parent);
        }
        if !parents.is_empty() {
            let parent_paths: Vec<String> =
                parents.iter().map(|p| p.instance_path.clone()).collect();
            append_to_record(data_dir, &parent_paths);
            disabled.extend(parent_paths);
            for p in &parents {
                unsafe { CM_Disable_DevNode(p.dev_inst, 0) };
            }
            if pad_probe::wait_slot0_free(8000).is_ok() {
                let message = format!(
                    "已禁用手柄节点及父设备（{} 个父节点）：{}",
                    parents.len(),
                    disabled.join(";")
                );
                return Ok(HideResult {
                    success: true,
                    disabled,
                    message,
                });
            }
        }
        let message = format!(
            "已禁用 {} 个节点但玩家 1 仍被占用（可能被非物理设备占据）",
            disabled.len()
        );
        Ok(HideResult {
            success: false,
            disabled,
            message,
        })
    }
}

/// 恢复全部被禁用的手柄设备节点（与 C# `RestoreAll` 同流程）：
/// 按记录逆序启用（父设备先于叶子）并只清除真正恢复成功的记录；
/// 再兜底扫描所有处于“已禁用”状态的 XInput 手柄节点
///（记录被陈旧配置覆盖时仍能恢复）。幂等——启用已启用的设备是无害空操作。
///
/// # Errors
/// - 未提权 → [`InputError::NeedsElevation`]；
/// - 设备枚举失败 → `Io`。
pub fn restore_physical_pads(data_dir: &Path) -> Result<RestoreResult, InputError> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = data_dir;
        Err(InputError::UnsupportedPlatform(
            "恢复真实手柄仅支持 Windows",
        ))
    }
    #[cfg(target_os = "windows")]
    {
        use win::*;
        if !is_elevated() {
            return Err(InputError::NeedsElevation(
                "恢复真实手柄设备节点需要管理员权限：请以管理员身份运行，或由宿主走提权计划任务",
            ));
        }
        let record = read_disabled_record(data_dir);
        let mut restored = 0usize;
        let mut failed: Vec<String> = Vec::new();
        for i in (0..record.len()).rev() {
            let path: Vec<u16> = record[i].encode_utf16().chain(std::iter::once(0)).collect();
            let mut dev_inst = 0u32;
            let ok = unsafe { CM_Locate_DevNodeW(&mut dev_inst, path.as_ptr(), 0) } == CR_SUCCESS
                && unsafe { CM_Enable_DevNode(dev_inst, 0) } == CR_SUCCESS;
            if ok {
                restored += 1;
            } else {
                failed.push(record[i].clone());
            }
        }
        if !record.is_empty() {
            write_disabled_record(data_dir, &failed);
        }
        // 兜底扫描：记录之外的已禁用手柄节点。
        let mut swept = 0usize;
        for node in enumerate_all_instances()? {
            if !is_physical_gamepad_instance(&node.instance_path) {
                continue;
            }
            if is_virtual_bus_child(node.dev_inst) {
                continue;
            }
            if !is_disabled(node.dev_inst) {
                continue;
            }
            if unsafe { CM_Enable_DevNode(node.dev_inst, 0) } == CR_SUCCESS {
                swept += 1;
            }
        }
        let total = restored + swept;
        let success = failed.is_empty();
        let message = if total == 0 {
            if record.is_empty() {
                "无需恢复（无禁用记录）".to_string()
            } else {
                format!(
                    "恢复失败：{} 项禁用记录已保留，下次启动/插入时重试",
                    failed.len()
                )
            }
        } else {
            let mut m = format!("已恢复 {total} 个手柄节点（记录 {restored} + 扫描 {swept}）");
            if !failed.is_empty() {
                m.push_str(&format!("；{} 项失败已保留待重试", failed.len()));
            }
            m
        };
        Ok(RestoreResult {
            success,
            restored: total,
            failed,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xinput_style_instance_matches_ig_segments() {
        assert!(is_xinput_style_instance(
            "HID\\VID_045E&PID_028E&IG_00\\7&1a2b3c4d&0&0000"
        ));
        assert!(is_xinput_style_instance(
            "HID\\VID_045E&PID_02DD&IG_03\\6&12345678&0&0000"
        ));
        assert!(!is_xinput_style_instance(
            "HID\\VID_045E&PID_028E&IG_04\\7&1a2b3c4d&0&0000"
        ));
        assert!(!is_xinput_style_instance(
            "HID\\VID_045E&PID_028E\\7&1a2b3c4d"
        ));
        assert!(!is_xinput_style_instance(
            "USB\\VID_045E&PID_028E&IG_00\\7&1a2b3c4d"
        ));
    }

    #[test]
    fn physical_gamepad_instance_covers_ps_and_ble() {
        assert!(is_physical_gamepad_instance(
            "HID\\VID_054C&PID_05C4\\7&1a2b3c4d&0&0000"
        ));
        assert!(is_physical_gamepad_instance(
            "HID\\VID_054C&PID_0CE6\\7&1a2b3c4d&0&0000"
        ));
        assert!(is_physical_gamepad_instance(
            "BTHLEDEVICE\\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02045E_PID&0B22\\1&2"
        ));
        // BLE 但 VID 不在手柄白名单（键鼠也用 1812 服务）→ 不是手柄。
        assert!(!is_physical_gamepad_instance(
            "BTHLEDEVICE\\{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&02046D_PID&1234\\1&2"
        ));
        assert!(!is_physical_gamepad_instance(
            "HID\\VID_046D&PID_C52B\\7&1a2b3c4d&0&0000"
        ));
    }

    #[test]
    fn disabled_record_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "v2-input-disabled-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_pending_restore(&dir));
        append_to_record(&dir, &["HID\\VID_045E&PID_028E&IG_00\\1".to_string()]);
        append_to_record(&dir, &["hid\\vid_045e&pid_028e&ig_00\\1".to_string()]);
        let rec = read_disabled_record(&dir);
        assert_eq!(rec.len(), 1, "大小写不同同一路径应去重");
        assert!(has_pending_restore(&dir));
        write_disabled_record(&dir, &[]);
        assert!(!has_pending_restore(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
