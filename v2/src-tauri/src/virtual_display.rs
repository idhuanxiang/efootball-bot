//! 虚拟显示器停靠（G-虚拟显示器，C# `VirtualDisplayManager.cs` 的 Rust 移植）。
//!
//! 给系统接一块已签名的虚拟显示器（Amyuni usbmmIdd，Microsoft 硬件兼容性
//! 签名，免测试模式），挂机时把游戏窗口停靠到这块“看不见的屏幕”上。
//! 游戏跑在控制台会话（非 RDP，eFootball 不拒绝远程会话），渲染走真实
//! 显示路径（无停靠缩窗问题）、WGC 照常捕获、ViGEm 照常生效。
//!
//! # 与 C# 的差异（诚实记录）
//!
//! - 适配器探测：C# 用 WMI `Win32_VideoController`；Rust 侧无 WMI 依赖，
//!   改用 `EnumDisplayDevicesW` 查适配器 `DeviceString` 是否含关键字
//!   （同一信息源，Win32 显示设备枚举）；
//! - 驱动载荷不在仓库里（`build_local/virtualdisplay` 不存在）：
//!   `drivers/virtualdisplay/` 下缺 `deviceinstaller64.exe` /
//!   `usbmmidd.inf` 时诚实报错并回退屏外停靠，不假装成功；
//!   P2-26 评估（2026-12-06）：两个文件全仓任何地方都没有、也进不了安装包
//!   （C# 正式版同样不带，只有 beta 构建拷 payload），所以不做打包改动，
//!   只把报错精确到缺了哪几个文件、放哪、去哪找（见 `ensure_enabled`）；
//! - 停用时的设备实例 ID：C# 用 WMI `Win32_PnPEntity`；Rust 侧用
//!   SetupDi（显示类设备枚举 + 设备描述匹配关键字），不解析本地化
//!   的 `pnputil` 输出；
//! - 写默认分辨率失败只告警不阻断（C# 同款）；安装/激活需管理员权限，
//!   失败返回 `None`，调用方回退屏外停靠。
//!
//! 注意：本模块的公开面只在 Windows 运行时（+ 单测）可达，Linux 构建不走
//! 这些路径——`dead_code` 是预期内的，`allow` 在此是有意的。
#![allow(dead_code)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::path::Path;

/// 适配器名关键字（C# `AdapterKeyword`）。
pub const ADAPTER_KEYWORD: &str = "USB Mobile Monitor Virtual Display";

const INF_NAME: &str = "usbmmidd.inf";
const INSTALLER_NAME: &str = "deviceinstaller64.exe";

/// 默认分辨率注册表路径（C# `MonitorsRegPath`）。
const MONITORS_REG_PATH: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\usbmmIdd\Parameters\Monitors";

/// 虚拟显示器的矩形（虚拟屏幕左上角 + 尺寸）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualScreen {
    /// 左上角 x（虚拟屏幕坐标）。
    pub x: i32,
    /// 左上角 y（虚拟屏幕坐标）。
    pub y: i32,
    /// 宽。
    pub width: i32,
    /// 高。
    pub height: i32,
}

/// 驱动载荷目录：exe 旁 `drivers/virtualdisplay/`（C# `PayloadDir` 同款）。
#[must_use]
pub fn payload_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("drivers").join("virtualdisplay")))
        .unwrap_or_default()
}

/// 适配器设备是否已安装（不看显示器是否激活；C# `IsAdapterInstalled`）。
/// Linux 桩恒为 false。
#[must_use]
#[cfg(target_os = "windows")]
pub fn is_adapter_installed() -> bool {
    enumerate_display_adapters()
        .iter()
        .any(|s| s.to_lowercase().contains(&ADAPTER_KEYWORD.to_lowercase()))
}

/// 适配器设备是否已安装（Linux 桩）。
#[must_use]
#[cfg(not(target_os = "windows"))]
pub fn is_adapter_installed() -> bool {
    false
}

/// 虚拟显示器当前是否作为活动屏幕存在；是则返回其矩形
///（C# `FindVirtualScreen`）。
#[must_use]
#[cfg(target_os = "windows")]
pub fn find_virtual_screen() -> Option<VirtualScreen> {
    for (device_name, rect) in enumerate_monitors() {
        let adapter = adapter_name_of_display(&device_name);
        if adapter
            .to_lowercase()
            .contains(&ADAPTER_KEYWORD.to_lowercase())
        {
            return Some(VirtualScreen {
                x: rect.left,
                y: rect.top,
                width: rect.right - rect.left,
                height: rect.bottom - rect.top,
            });
        }
    }
    None
}

/// 虚拟显示器当前是否作为活动屏幕存在（Linux 桩恒为 `None`）。
#[must_use]
#[cfg(not(target_os = "windows"))]
pub fn find_virtual_screen() -> Option<VirtualScreen> {
    None
}

/// 确保虚拟显示器可用（C# `EnsureEnabled`）：已激活 → 直接返回；
/// 未装驱动则从载荷目录静默安装（等适配器出现 ≤20s）→ 写默认分辨率
///（非阻断）→ `enableidd 1`（等虚拟屏出现 ≤15s）。
/// 成功返回虚拟屏矩形，失败返回 `None`（调用方回退屏外停靠）。
/// `log` 为 `(level, message)`（`info` / `warn` / `error`），由宿主记日志环。
#[cfg(target_os = "windows")]
pub fn ensure_enabled(
    width: i32,
    height: i32,
    log: &mut dyn FnMut(&str, &str),
) -> Option<VirtualScreen> {
    if let Some(active) = find_virtual_screen() {
        log(
            "info",
            &format!(
                "虚拟显示器已在运行（{}×{}，位于 {},{}）",
                active.width, active.height, active.x, active.y
            ),
        );
        return Some(active);
    }

    if !is_adapter_installed() {
        let dir = payload_dir();
        let installer = dir.join(INSTALLER_NAME);
        let inf = dir.join(INF_NAME);
        if !installer.is_file() || !inf.is_file() {
            // P2-26：驱动载荷不在仓库里、也不进安装包（全仓无 deviceinstaller64.exe /
            // usbmmidd.inf；C# 正式版同样不带，只有 beta 构建拷 payload），所以这里
            // 只能诚实报错。报错要精确到缺了哪几个文件、放哪、去哪找，而不是一句
            // 含糊的“驱动缺失”——用户按这条就能自己补齐。
            let mut missing: Vec<&str> = Vec::new();
            if !installer.is_file() {
                missing.push(INSTALLER_NAME);
            }
            if !inf.is_file() {
                missing.push(INF_NAME);
            }
            log(
                "error",
                &format!(
                    "虚拟显示器驱动载荷缺失（{} 不在 {} 里）：请把 build_local\\virtualdisplay\\usbmmidd_v2 整个目录拷到该位置（驱动为 WHQL 签名，来源 amyuni.com 官方 usbmmIdd 驱动包，含 deviceinstaller64.exe 与 usbmmidd.inf 两个文件）；缺文件时只能回退屏外停靠",
                    missing.join("、"),
                    dir.display()
                ),
            );
            return None;
        }
        log(
            "info",
            "虚拟显示器驱动未安装，正在静默安装（WHQL 签名驱动）…",
        );
        match run_hidden(
            &installer,
            &["install", &inf.display().to_string(), "usbmmidd"],
            Duration::from_secs(30),
        ) {
            Ok(0) => {}
            Ok(code) => {
                log(
                    "error",
                    &format!("虚拟显示器驱动安装失败（退出码 {code}）：需要管理员权限"),
                );
                return None;
            }
            Err(e) => {
                log(
                    "error",
                    &format!("虚拟显示器驱动安装失败（{e}）：需要管理员权限"),
                );
                return None;
            }
        }
        if !wait_for(is_adapter_installed, Duration::from_secs(20)) {
            log("error", "驱动已下发安装但 20s 内未出现适配器");
            return None;
        }
        log("info", "虚拟显示器驱动已安装");
    }

    // 默认分辨率：注册表 (Default) 值，须在显示器激活前写入才对新生效。
    write_default_resolution(width, height, log);

    match run_hidden(
        &payload_dir().join(INSTALLER_NAME),
        &["enableidd", "1"],
        Duration::from_secs(30),
    ) {
        Ok(0) => {}
        Ok(code) => {
            log(
                "error",
                &format!("激活虚拟显示器失败（退出码 {code}）：需要管理员权限"),
            );
            return None;
        }
        Err(e) => {
            log(
                "error",
                &format!("激活虚拟显示器失败（{e}）：需要管理员权限"),
            );
            return None;
        }
    }

    if !wait_for(|| find_virtual_screen().is_some(), Duration::from_secs(15)) {
        log("error", "虚拟显示器已激活但 15s 内未出现在屏幕拓扑里");
        return None;
    }

    let rect = find_virtual_screen()?;
    log(
        "info",
        &format!(
            "虚拟显示器已就绪（{}×{}，位于 {},{}）",
            rect.width, rect.height, rect.x, rect.y
        ),
    );
    Some(rect)
}

/// 确保虚拟显示器可用（Linux 桩恒为 `None`，并记一条原因）。
#[cfg(not(target_os = "windows"))]
pub fn ensure_enabled(
    _width: i32,
    _height: i32,
    log: &mut dyn FnMut(&str, &str),
) -> Option<VirtualScreen> {
    log("warn", "虚拟显示器停靠仅支持 Windows，已回退到屏外停靠");
    None
}

/// 停用虚拟显示器（挂机结束时调用，可选；C# `TryDisable`）：
/// `pnputil /disable-device <instanceId>`，失败只告警不阻塞停止流程。
#[cfg(target_os = "windows")]
pub fn try_disable(log: &mut dyn FnMut(&str, &str)) {
    let Some(instance_id) = find_adapter_instance_id() else {
        return;
    };
    match run_hidden(
        Path::new("pnputil"),
        &["/disable-device", &instance_id],
        Duration::from_secs(15),
    ) {
        Ok(0) => log("info", "虚拟显示器已停用（下次挂机会自动重新激活）"),
        Ok(code) => log(
            "warn",
            &format!("停用虚拟显示器失败（退出码 {code}，不影响挂机）"),
        ),
        Err(e) => log("warn", &format!("停用虚拟显示器失败（{e}，不影响挂机）")),
    }
}

/// 停用虚拟显示器（Linux 桩：无操作）。
#[cfg(not(target_os = "windows"))]
pub fn try_disable(_log: &mut dyn FnMut(&str, &str)) {}

/// 条件成立即返回，否则每 250ms 重试直至超时（C# `WaitFor`）。
fn wait_for(condition: impl Fn() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// 隐藏窗口运行一个程序并等它退出（30s 超时后杀掉；C# `RunHidden`）。
/// 返回退出码（`Ok(0)` = 成功）；`CREATE_NO_WINDOW` 不闪控制台窗口。
#[cfg(target_os = "windows")]
fn run_hidden(exe: &Path, args: &[&str], timeout: Duration) -> Result<i32, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("启动失败：{e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code().unwrap_or(-1)),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("等待超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("等待失败：{e}")),
        }
    }
}

/// 把默认分辨率写入驱动注册表（`(Default)="w,h"`；C# `WriteDefaultResolution`）。
/// 需要管理员；失败仅告警不阻断（用驱动默认分辨率也能挂）。
#[cfg(target_os = "windows")]
fn write_default_resolution(width: i32, height: i32, log: &mut dyn FnMut(&str, &str)) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY_LOCAL_MACHINE,
        KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };

    let value = format!("{width},{height}");
    unsafe {
        let mut hkey = Default::default();
        let path = HSTRING::from(MONITORS_REG_PATH);
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &path,
            None,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            log(
                "warn",
                &format!("写分辨率配置失败：打不开注册表 {MONITORS_REG_PATH}（需要管理员）"),
            );
            return;
        }
        // 已是目标值就不重写（与 C# 的比较后写同口径）。
        let mut buf = [0u16; 64];
        let mut len = (buf.len() * 2) as u32;
        let mut ty = REG_SZ;
        let cur = if RegQueryValueExW(
            hkey,
            PCWSTR::null(),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        ) == ERROR_SUCCESS
        {
            wide_to_string(&buf)
        } else {
            String::new()
        };
        if cur != value {
            let mut wide: Vec<u16> = value.encode_utf16().collect();
            wide.push(0);
            let bytes: &[u8] = std::slice::from_raw_parts(wide.as_ptr().cast(), wide.len() * 2);
            if RegSetValueExW(hkey, PCWSTR::null(), None, REG_SZ, Some(bytes)) != ERROR_SUCCESS {
                log(
                    "warn",
                    &format!("写分辨率配置失败（用驱动默认分辨率继续）：{value}"),
                );
            } else {
                log(
                    "info",
                    &format!("虚拟显示器默认分辨率已设为 {width}×{height}"),
                );
            }
        }
        let _ = RegCloseKey(hkey);
    }
}

/// 全部显示适配器的 `DeviceString`（`EnumDisplayDevicesW` 枚举）。
#[cfg(target_os = "windows")]
fn enumerate_display_adapters() -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};

    let mut out = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dd = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let ok = unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0) };
        if !ok.as_bool() {
            break;
        }
        out.push(wide_to_string(&dd.DeviceString));
        i += 1;
    }
    out
}

/// 全部活动显示器（`EnumDisplayMonitors` + `GetMonitorInfoW`）：
/// 返回（显示设备名 `\\.\DISPLAYn`，显示器矩形）。
#[cfg(target_os = "windows")]
fn enumerate_monitors() -> Vec<(String, windows::Win32::Foundation::RECT)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORENUMPROC, MONITORINFOEXW,
    };

    // 回调里收：HWND 不是 Send，线程边界不跨——回调与收集同线程，无此问题；
    // 收集容器经 LPARAM 传裸指针（回调内即用即还，不跨调用）。
    // 注意 windows 0.62 的 `GetMonitorInfoW` 取 `*mut MONITORINFO`：
    // 传 `MONITORINFOEXW`（首字段即 `MONITORINFO`）并按 EX 尺寸填 `cbSize`。
    extern "system" fn collect(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<(String, RECT)>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let ok = unsafe { GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut _) }
            .as_bool();
        if ok {
            list.push((wide_to_string(&info.szDevice), info.monitorInfo.rcMonitor));
        }
        BOOL::from(true)
    }

    let mut list: Vec<(String, RECT)> = Vec::new();
    let lparam = LPARAM(&mut list as *mut Vec<(String, RECT)> as isize);
    let proc: MONITORENUMPROC = Some(collect);
    let _ = unsafe { EnumDisplayMonitors(None, None, proc, lparam) };
    list
}

/// 显示设备（`\\.\DISPLAYn`）对应的适配器名（`EnumDisplayDevicesW`）。
#[cfg(target_os = "windows")]
fn adapter_name_of_display(device_name: &str) -> String {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};

    let name = HSTRING::from(device_name);
    let mut dd = DISPLAY_DEVICEW {
        cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR::from_raw(name.as_ptr()), 0, &mut dd, 0) };
    if ok.as_bool() {
        wide_to_string(&dd.DeviceString)
    } else {
        String::new()
    }
}

/// 找 usbmmidd 适配器的设备实例 ID（SetupDi 显示类枚举 + 设备描述匹配关键字；
/// C# 的 WMI `Win32_PnPEntity` 替代实现，不解析本地化的 `pnputil` 输出）。
#[cfg(target_os = "windows")]
fn find_adapter_instance_id() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW, DIGCF_PRESENT,
        GUID_DEVCLASS_DISPLAY, SPDRP_DEVICEDESC, SP_DEVINFO_DATA,
    };

    unsafe {
        let Ok(hdev) = SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_DISPLAY),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        ) else {
            return None;
        };
        let mut found = None;
        let mut idx = 0u32;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(hdev, idx, &mut info).is_err() {
                break;
            }
            idx += 1;
            // 设备描述含关键字即 usbmmidd 适配器。
            let mut desc = [0u16; 256];
            let desc_bytes =
                std::slice::from_raw_parts_mut(desc.as_mut_ptr().cast::<u8>(), desc.len() * 2);
            let desc_ok = SetupDiGetDeviceRegistryPropertyW(
                hdev,
                &info,
                SPDRP_DEVICEDESC,
                None,
                Some(desc_bytes),
                None,
            )
            .is_ok();
            if !desc_ok {
                continue;
            }
            let desc_str = wide_to_string(&desc);
            if !desc_str
                .to_lowercase()
                .contains(&ADAPTER_KEYWORD.to_lowercase())
            {
                continue;
            }
            let mut id = [0u16; 256];
            if SetupDiGetDeviceInstanceIdW(hdev, &info, Some(&mut id), None).is_ok() {
                found = Some(wide_to_string(&id));
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(hdev);
        found
    }
}

/// UTF-16（NUL 结尾）→ String。
#[cfg(target_os = "windows")]
fn wide_to_string(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_stubs_report_unavailable() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!is_adapter_installed());
            assert_eq!(find_virtual_screen(), None);
            let mut lines = Vec::new();
            let mut log = |level: &str, msg: &str| lines.push((level.to_string(), msg.to_string()));
            assert_eq!(ensure_enabled(1920, 1080, &mut log), None);
            assert!(!lines.is_empty(), "桩应记一条原因");
        }
    }

    #[test]
    fn payload_dir_is_under_exe_dir() {
        // current_exe 可用时载荷目录为 exe 旁 drivers/virtualdisplay。
        let dir = payload_dir();
        if !dir.as_os_str().is_empty() {
            assert!(dir.ends_with("virtualdisplay"));
            assert!(dir.parent().is_some_and(|p| p.ends_with("drivers")));
        }
    }
}
