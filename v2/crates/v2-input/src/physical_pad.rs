//! 真实手柄“玩家 1 释放”控制（C# `PhysicalPadControl` + `HidDeviceEnumerator` 的移植）。
//!
//! 为什么不用 HidHide 黑名单：HidHide 只过滤 HID 层打开请求，而 XInput
//!（xinput1_4 → XUSB/xinputhid IOCTL）不走该层——2026-10-12 实机验证：
//! 真实手柄已在黑名单且 Active=1，xinput1_4 slot0 仍报告连接。
//! 禁用设备节点对 XInput/DInput/RawInput 全部生效，是唯一可靠的释放手段。
//!
//! 禁用/启用需管理员权限，提权路径是计划任务（与 C# `PhysicalPadControl` /
//! `PadConfigJob` 同款）：首次启用手柄接管时提权助手重起一次（`runas` 弹 UAC，
//! `--pad-config tasks`）注册两个 `/RL HIGHEST` 任务
//!（`EfootballBotV2PadHide` / `EfootballBotV2PadRestore`，`/SC ONLOGON`），
//! 之后非提权启动只触发任务、不再提示——任务注册本身就是持久化的
//! “已授权一次”状态，不写 config、不动 v1 的 `data/config.json`。
//! 23711236 的旧实现只在“用户手动以管理员身份运行 GUI”时才注册，
//! asInvoker 下从未走通过（且失败被 `let _ =` 静默吞了），复验 3 证实
//! 系统里至今没有这两个任务；本轮改走首次启用时主动弹 UAC 的助手重起。
//! 任务名带 `V2` 后缀：与 C# 的 `EfootballBotIntlPadHide` 区分开，
//! 避免两版 exe 互相覆盖对方的任务（C# 注释里记过同名任务互踩的坑）。
//! 禁用清单持久化到 `{data_dir}/disabled-pads.txt`（一行一个实例路径，
//! 先记录后禁用，中途崩溃也能在下次启动时恢复；与 C# 的
//! `PadTakeoverConfig.DisabledPadDevs` 同义，文件形态不同而已）。
//!
//! 纯逻辑部分（实例路径匹配、虚拟总线判定之外的字符串规则）与平台无关，
//! 可在 Linux 上单测；设备枚举与 CM_* 调用是 Windows-only，
//! Linux 上返回 [`InputError::UnsupportedPlatform`]。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    /// 本次禁用是否交给了提权计划任务执行（首次授权后）：宿主据此静默，
    /// 不把“已触发提权任务”当警告反复推给用户；任务异步执行，
    /// `success` 以触发后 8s 内 slot0 是否释放为准。
    pub delegated: bool,
    /// 给用户的结论。
    pub message: String,
}

/// 恢复真实手柄的结果（与 C# `RestoreAll` 的 `(bool, string)` 一致）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreResult {
    /// 是否全部恢复成功（失败项已保留在记录里待重试）。
    pub success: bool,
    /// 恢复的节点数（本助手记录的节点）。
    pub restored: usize,
    /// 未能恢复的记录项（仍保留在记录文件里，下次再试）。
    pub failed: Vec<String>,
    /// 仅因设备节点暂不可用而延期，且重试记录完整。
    pub deferred_missing_devices: bool,
    /// 给用户的结论。
    pub message: String,
}

#[cfg(any(target_os = "windows", test))]
fn restore_deferred_missing_devices(
    failures: &[(String, &str, u32)],
    record_written: bool,
) -> bool {
    // cfgmgr32.h: CR_NO_SUCH_DEVNODE
    const CR_NO_SUCH_DEVNODE: u32 = 0x0D;
    record_written
        && !failures.is_empty()
        && failures.iter().all(|(_, op, code)| *op == "定位" && *code == CR_NO_SUCH_DEVNODE)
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

/// 读禁用记录（兼容只读展示；修改设备的路径必须使用严格读取）。
#[must_use]
pub fn read_disabled_record(data_dir: &Path) -> Vec<String> {
    read_disabled_record_checked(data_dir).unwrap_or_default()
}

fn read_disabled_record_checked(data_dir: &Path) -> std::io::Result<Vec<String>> {
    let text = match std::fs::read_to_string(disabled_pads_path(data_dir)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// 持久化后才能修改设备。读取、写入、同步、原子替换任一步失败均必须阻止接管。
#[cfg(any(windows, test))]
fn write_disabled_record(data_dir: &Path, paths: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(data_dir)?;
    let path = disabled_pads_path(data_dir);
    let tmp = path.with_extension("txt.tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(paths.join("\n").as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, &path)
}

#[cfg(any(windows, test))]
fn append_to_record(data_dir: &Path, paths: &[String]) -> std::io::Result<()> {
    let mut merged = read_disabled_record_checked(data_dir)?;
    for p in paths {
        if !merged.iter().any(|e| e.eq_ignore_ascii_case(p)) {
            merged.push(p.clone());
        }
    }
    write_disabled_record(data_dir, &merged)
}

/// 未知状态或原本禁用的设备从不记录，也从不改动。每次只为即将修改的节点写记录。
#[cfg(any(windows, test))]
fn disable_owned_node(
    data_dir: &Path,
    instance: &str,
    confirmed_enabled: impl FnOnce() -> bool,
    disable: impl FnOnce() -> Result<(), InputError>,
) -> Result<bool, InputError> {
    if !confirmed_enabled() {
        return Ok(false);
    }
    append_to_record(data_dir, &[instance.to_string()]).map_err(|e| {
        InputError::Io(std::io::Error::new(e.kind(), format!("禁用记录未持久化，拒绝接管：{e}")))
    })?;
    // 记录已经同步落盘。如果禁用调用失败或进程崩溃，保留该节点待核验。
    disable()?;
    Ok(true)
}

/// 存在未恢复的禁用记录；无法读取也必须视为待核验，而不是空记录。
#[must_use]
pub fn has_pending_restore(data_dir: &Path) -> bool {
    read_disabled_record_checked(data_dir).map_or(true, |record| !record.is_empty())
}

// ---------------- 提权计划任务（首次授权一次，之后静默触发） ----------------

/// 禁用真实手柄的提权计划任务名（与 C# `PadHideTaskName` 同款作用，
/// 名字带 V2 后缀，不与 v1 的 `EfootballBotIntlPadHide` 互踩）。
pub const PAD_HIDE_TASK_NAME: &str = "EfootballBotV2PadHide";
/// 恢复真实手柄的提权计划任务名（与 C# `PadRestoreTaskName` 同款作用）。
pub const PAD_RESTORE_TASK_NAME: &str = "EfootballBotV2PadRestore";
/// pad-hide 一次性请求凭证文件名（与 C# `HideRequestFileName` 同名，
/// 落 `{data_dir}/tmp/`，防 ONLOGON 触发器登录时误禁用）。
pub const HIDE_REQUEST_FILE_NAME: &str = "padhide.req";
/// 提权子进程写结论的日志文件名（与 C# `pad-control.log` 同名）。
pub const PAD_CONTROL_LOG_FILE: &str = "pad-control.log";

/// `schtasks /Create` 参数（纯函数，可单测；与 C# `RegisterTask` 同款）：
/// `/TR` 值整体加引号、内部路径引号用 `\"` 转义；`/RL HIGHEST` 提权，
/// `/SC ONLOGON` 让任务在登录时也能被触发（无凭证时跳过，见任务侧），
/// `/F` 覆盖已注册的旧任务（exe 搬家后重注册即修复指向）。
#[must_use]
pub fn build_register_task_args(task_name: &str, exe_path: &Path, mode: &str) -> Vec<String> {
    let action = format!("\"{}\" --pad-config {mode}", exe_path.display());
    vec![
        "/Create".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
        "/TR".to_string(),
        action,
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/RL".to_string(),
        "HIGHEST".to_string(),
        "/F".to_string(),
    ]
}

/// `schtasks /Query` 参数（纯函数）：退出码 0 = 任务已注册。
#[must_use]
pub fn build_query_task_args(task_name: &str) -> Vec<String> {
    vec![
        "/Query".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
    ]
}

/// `schtasks /Run` 参数（纯函数）：静默触发已注册的提权任务，无 UAC。
#[must_use]
pub fn build_run_task_args(task_name: &str) -> Vec<String> {
    vec!["/Run".to_string(), "/TN".to_string(), task_name.to_string()]
}

/// 跑一次 `schtasks`（Windows 上不闪控制台窗口；超时返回 false）。
/// `schtasks` 是本地系统工具，正常 <1s 返回；超时兜底杀进程，
/// 不拖住挂机启动（与 C# `WaitForExit(10000/15000)` 同款宽限）。
fn run_schtasks(args: &[String], timeout: Duration) -> bool {
    let mut cmd = std::process::Command::new("schtasks");
    cmd.args(args);
    v2_core::hide_console_window(&mut cmd);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return false, // 非 Windows 或 schtasks 不可用
    };
    wait_schtasks(child, timeout)
}

fn wait_schtasks(mut child: std::process::Child, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return false,
        }
    }
}

/// 指定提权任务是否已注册。非 Windows 上恒为 false（无 schtasks）。
#[must_use]
pub fn task_registered(task_name: &str) -> bool {
    #[cfg(target_os = "windows")]
    if let Some(mode) = match task_name {
        PAD_HIDE_TASK_NAME => Some("pad-hide"),
        PAD_RESTORE_TASK_NAME => Some("pad-restore"),
        _ => None,
    } {
        return std::env::current_exe().is_ok_and(|exe| registered_action_matches(task_name, &exe, mode));
    }
    run_schtasks(&build_query_task_args(task_name), Duration::from_secs(10))
}

#[cfg(target_os = "windows")]
fn registered_action_matches(task_name: &str, exe: &Path, mode: &str) -> bool {
    use std::io::Read;
    use std::process::Stdio;

    let mut cmd = std::process::Command::new("schtasks");
    cmd.args(["/Query", "/TN", task_name, "/XML"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    v2_core::hide_console_window(&mut cmd);
    let Ok(mut child) = cmd.spawn() else { return false; };
    let Some(mut stdout) = child.stdout.take() else { return false; };
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let success = wait_schtasks(child, Duration::from_secs(10));
    let Ok(Ok(bytes)) = reader.join() else { return false; };
    if !success { return false; }
    let xml = if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        String::from_utf16_lossy(&bytes.as_chunks::<2>().0.iter()
            .map(|b| u16::from_le_bytes(*b)).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    task_xml_matches(&xml, exe, mode)
}

#[cfg(any(windows, test))]
fn task_xml_matches(xml: &str, exe: &Path, mode: &str) -> bool {
    let field = |open, close| {
        xml.split_once(open)
            .and_then(|(_, tail)| tail.split_once(close))
            .map(|(value, _)| value.trim())
    };
    let Some(command) = field("<Command>", "</Command>") else { return false; };
    let expected = exe.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let command = command.trim_matches('"').trim_start_matches("&quot;").trim_end_matches("&quot;");
    xml.matches("<Command>").count() == 1
        && command.eq_ignore_ascii_case(&expected)
        && field("<Arguments>", "</Arguments>") == Some(format!("--pad-config {mode}").as_str())
}

/// 两个提权任务是否都已注册（任一缺失都按“未授权”处理，
/// 下次提权运行会补注册）。
#[must_use]
pub fn pad_takeover_tasks_registered() -> bool {
    task_registered(PAD_HIDE_TASK_NAME) && task_registered(PAD_RESTORE_TASK_NAME)
}

/// 注册提权计划任务（首次授权）。必须在提权进程里调，未提权直接返回 false；
/// 已注册时跳过，不重复调 `schtasks /Create`。
/// 失败返回 false（调用方不阻塞挂机，下次提权运行再试）。
pub fn ensure_pad_tasks_registered() -> bool {
    if !is_elevated() {
        return false;
    }
    if pad_takeover_tasks_registered() {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let hide_ok = run_schtasks(
        &build_register_task_args(PAD_HIDE_TASK_NAME, &exe, "pad-hide"),
        Duration::from_secs(15),
    );
    let restore_ok = run_schtasks(
        &build_register_task_args(PAD_RESTORE_TASK_NAME, &exe, "pad-restore"),
        Duration::from_secs(15),
    );
    hide_ok && restore_ok && pad_takeover_tasks_registered()
}

/// 提权助手（`--pad-config tasks`）的启动参数（纯函数，可单测）：
/// 提权助手只注册任务、不碰手柄，注册完就退出（见 `main.rs` 的任务模式）。
#[must_use]
pub fn build_register_tasks_args() -> Vec<String> {
    vec!["--pad-config".to_string(), "tasks".to_string()]
}

/// 等提权助手退出的上限（UAC 弹窗等人点；超时不杀助手——用户稍后点“是”
/// 仍可完成注册，下次启动核对时会发现任务已注册）。
pub const ELEVATED_REGISTRATION_WAIT_MS: u32 = 120_000;

/// 提权助手（`runas` 重起一次）注册提权计划任务的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElevatedRegistration {
    /// 助手已提权运行，两个提权任务均已注册。
    Registered,
    /// 用户在 UAC 弹窗点了“否”（或关闭了弹窗），助手未启动。
    Cancelled,
    /// 助手启动失败 / 超时 / 注册失败。`String` 是具体原因，
    /// 详情另见 `{data_dir}/pad-control.log`（助手侧已写一行）。
    Failed(String),
}

impl ElevatedRegistration {
    /// 注册未成的用户侧文案：明说失败原因，不许静默当成功。
    /// 调用方再按场景补处置（首次启用 / 恢复手柄的下一步不同）。
    #[must_use]
    pub fn failure_message(&self) -> String {
        match self {
            Self::Registered => "提权计划任务已注册".to_string(),
            Self::Cancelled => {
                "管理员授权已被取消（UAC 弹窗点了“否”），提权计划任务未注册".to_string()
            }
            Self::Failed(reason) => {
                format!("提权助手注册计划任务失败（{reason}），详见 pad-control.log")
            }
        }
    }
}

/// 提权助手重起一次注册提权计划任务（Windows-only，`runas` 弹 UAC）。
///
/// 背景（复验 3 任务 4 的根因）：v2 以 asInvoker 运行，`schtasks /Create`
///（`/RL HIGHEST`）必须提权，非提权进程里直接注册必然失败——23711236 的
/// “首次提权注册”只在用户手动以管理员身份运行 GUI 时才走得通，而用户
/// 从未这样运行过（系统里至今没有 `EfootballBotV2PadHide/Restore` 任务），
/// 且 `hide_physical_pads` 提权分支里 `let _ = ensure_pad_tasks_registered()`
/// 把失败静默吞了。首次启用手柄接管时改为这里主动弹一次 UAC：
/// 以管理员身份重起自身 `--pad-config tasks`（`main.rs` 的任务模式：
/// 注册两个任务、写 `pad-control.log` 后退出），等助手退出再核对任务
/// 是否真的注册上。UAC 本身就是用户授权点；拒绝/失败一律返回明确结果，
/// 调用方不得静默当成功。成功/失败都写进 `pad-control.log`
///（助手侧也写一行；UAC 被拒时助手根本没跑，只有这里的记录）。
/// 与 C# 原版“首次一次提权、之后静默触发”的设计一致，只是触发提权的
/// 动作从“用户手动右键以管理员身份运行”变成了“首次启用时弹一次 UAC”。
#[cfg(target_os = "windows")]
pub fn launch_elevated_task_registration(data_dir: &Path) -> ElevatedRegistration {
    use std::os::windows::ffi::OsStrExt;
    use win::*;
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            let outcome = ElevatedRegistration::Failed(format!("无法取得当前 exe 路径（{e}）"));
            append_pad_control_log(data_dir, "tasks", false, &outcome.failure_message());
            return outcome;
        }
    };
    let file: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let params: Vec<u16> = "--pad-config tasks"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut info = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE,
        hwnd: 0,
        lp_verb: verb.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: params.as_ptr(),
        lp_directory: std::ptr::null(),
        n_show: SW_SHOWNORMAL,
        h_inst_app: 0,
        lp_id_list: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: 0,
        dw_hot_key: 0,
        h_icon: 0,
        h_process: 0,
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let code = unsafe { GetLastError() };
        let outcome = if code == ERROR_CANCELLED {
            ElevatedRegistration::Cancelled
        } else {
            ElevatedRegistration::Failed(format!("提权助手启动失败（Win32 错误 {code}）"))
        };
        append_pad_control_log(data_dir, "tasks", false, &outcome.failure_message());
        return outcome;
    }
    let outcome = if info.h_process == 0 {
        // 未拿到进程句柄：无法等助手退出，改查任务是否已注册。
        if pad_takeover_tasks_registered() {
            ElevatedRegistration::Registered
        } else {
            ElevatedRegistration::Failed(
                "提权助手已启动但未返回进程句柄，无法确认注册结果".to_string(),
            )
        }
    } else {
        let h_process = info.h_process;
        let waited = unsafe { WaitForSingleObject(h_process, ELEVATED_REGISTRATION_WAIT_MS) };
        let mut exit_code = 0u32;
        let got_code = unsafe { GetExitCodeProcess(h_process, &mut exit_code) } != 0;
        unsafe { CloseHandle(h_process) };
        if waited == WAIT_OBJECT_0 && got_code && exit_code == 0 {
            if pad_takeover_tasks_registered() {
                ElevatedRegistration::Registered
            } else {
                ElevatedRegistration::Failed("提权助手退出码为 0，但任务查询仍未注册".to_string())
            }
        } else if waited == WAIT_TIMEOUT {
            ElevatedRegistration::Failed(
                "等待提权助手超时（120 秒内未退出；UAC 弹窗可能仍开着，稍后点“是”仍可完成注册）"
                    .to_string(),
            )
        } else {
            ElevatedRegistration::Failed(format!(
                "提权助手异常退出（退出码 {}）",
                if got_code {
                    exit_code.to_string()
                } else {
                    "未知".to_string()
                }
            ))
        }
    };
    append_pad_control_log(
        data_dir,
        "tasks",
        matches!(outcome, ElevatedRegistration::Registered),
        &match &outcome {
            ElevatedRegistration::Registered => {
                "提权助手注册成功：EfootballBotV2PadHide / EfootballBotV2PadRestore 已注册"
                    .to_string()
            }
            other => other.failure_message(),
        },
    );
    outcome
}

/// pad-hide 一次性请求凭证完整路径（`{data_dir}/tmp/padhide.req`）。
#[must_use]
pub fn hide_request_path(data_dir: &Path) -> PathBuf {
    data_dir.join("tmp").join(HIDE_REQUEST_FILE_NAME)
}

/// 提权子进程结论日志完整路径（`{data_dir}/pad-control.log`）。
#[must_use]
pub fn pad_control_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PAD_CONTROL_LOG_FILE)
}

/// 写一次性 pad-hide 请求凭证（与 C# `WriteHideRequest` 同款；写盘失败
/// 返回 false，调用方必须拒绝触发任务）。
/// 内容是不透明时间戳，凭证的有效性只看文件存在与否。
pub fn write_hide_request(data_dir: &Path) -> bool {
    let path = hide_request_path(data_dir);
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    std::fs::write(
        &path,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .to_string(),
    )
    .is_ok()
}

/// 消费请求凭证：存在则删除并返回 true；不存在＝登录触发等误调用，跳过
///（与 C# `ConsumeHideRequest` 同款）。
pub fn consume_hide_request(data_dir: &Path) -> bool {
    let path = hide_request_path(data_dir);
    if !path.exists() {
        return false;
    }
    std::fs::remove_file(&path).is_ok()
}

/// 往 `{data_dir}/pad-control.log` 追加一行手柄控制结论（提权子进程写、
/// 宿主侧排障时读；与 C# `AppendControlLog` 同款）。失败静默。
pub fn append_pad_control_log(data_dir: &Path, op: &str, ok: bool, msg: &str) {
    use std::io::Write as _;
    let line = format!(
        "[{op} {}] {}：{msg}\n",
        format_utc_timestamp(SystemTime::now()),
        if ok { "成功" } else { "失败" },
    );
    let path = pad_control_log_path(data_dir);
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// `SystemTime` → `YYYY-MM-DD HH:MM:SS`（UTC；std 没有本地时区格式化，
/// C# 的 `pad-control.log` 用本地时间，此处与 UTC 差 8h 只影响可读性，
/// 不影响结论判定）。
fn format_utc_timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// 天数（unix epoch 起）→ 年月日（Howard Hinnant 的 civil-from-days 算法）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 挂机启动前请求禁用真实手柄：写一次性请求凭证 + 静默触发提权任务
///（无 UAC；与 C# `RequestPadHide` 同款）。
pub fn request_pad_hide(data_dir: &Path) -> bool {
    if !write_hide_request(data_dir) {
        return false;
    }
    let launched = run_schtasks(
        &build_run_task_args(PAD_HIDE_TASK_NAME),
        Duration::from_secs(10),
    );
    if !launched {
        let _ = std::fs::remove_file(hide_request_path(data_dir));
    }
    launched
}

/// 停止挂机时请求恢复真实手柄：静默触发提权任务（与 C# `RestoreAsyncFireAndForget`
/// 的未提权分支同款；只等 `schtasks /Run` 返回，不等任务执行完，
/// 不拖慢停止流程）。
pub fn request_pad_restore() -> bool {
    run_schtasks(
        &build_run_task_args(PAD_RESTORE_TASK_NAME),
        Duration::from_secs(10),
    )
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
        pub fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        pub fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        pub fn GetLastError() -> u32;
    }

    /// `SHELLEXECUTEINFOW`（64 位布局 112 字节；`runas` 提权重起用）。
    /// 字段顺序按 MSDN 定义：`cbSize, fMask, hwnd, lpVerb, lpFile,
    /// lpParameters, lpDirectory, nShow, hInstApp, lpIDList, lpClass,
    /// hkeyClass, dwHotKey, hIcon/hMonitor（联合）, hProcess`。
    #[repr(C)]
    pub struct ShellExecuteInfoW {
        pub cb_size: u32,
        pub f_mask: u32,
        pub hwnd: isize,
        pub lp_verb: *const u16,
        pub lp_file: *const u16,
        pub lp_parameters: *const u16,
        pub lp_directory: *const u16,
        pub n_show: i32,
        pub h_inst_app: isize,
        pub lp_id_list: *mut c_void,
        pub lp_class: *const u16,
        pub hkey_class: isize,
        pub dw_hot_key: u32,
        pub h_icon: isize,
        pub h_process: isize,
    }

    /// `ShellExecuteExW` 的 `fMask`：返回进程句柄（等助手退出用）。
    pub const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    /// `ShellExecuteExW` 的 `fMask`：助手进程不闪控制台窗口。
    pub const SEE_MASK_NO_CONSOLE: u32 = 0x0000_8000;
    /// `nShow`：正常显示（UAC 弹窗要能出现，不能用 `SW_HIDE`）。
    pub const SW_SHOWNORMAL: i32 = 1;
    /// `WaitForSingleObject` 返回：对象已受信（进程已退出）。
    pub const WAIT_OBJECT_0: u32 = 0x0000_0000;
    /// `WaitForSingleObject` 返回：等待超时。
    pub const WAIT_TIMEOUT: u32 = 0x0000_0102;
    /// `GetLastError`：用户在 UAC 弹窗点了“否”（或关闭弹窗）。
    pub const ERROR_CANCELLED: u32 = 1223;

    #[link(name = "shell32")]
    extern "system" {
        pub fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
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

    pub fn disabled_status(dev_inst: u32) -> Result<bool, u32> {
        let mut status = 0u32;
        let mut problem = 0u32;
        let rc = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) };
        if rc != CR_SUCCESS {
            return Err(rc);
        }
        Ok((status & DN_HAS_PROBLEM) != 0 && problem == CM_PROB_DISABLED)
    }

    pub fn is_disabled(dev_inst: u32) -> bool {
        disabled_status(dev_inst) == Ok(true)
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
        for _ in 0..=12 {
            let Some(id) = device_id(cur) else {
                return true; // 节点查询失败：按虚拟兜底
            };
            let upper = id.to_ascii_uppercase();
            if upper.starts_with("VIGEMBUS") || upper.starts_with("ROOT\\SYSTEM\\") || upper.contains("USBIP_WIN2") || upper.contains("USBIP2_UDE") {
                return true;
            }
            match parent_of(cur) {
                Some(p) => cur = p,
                None => return false, // 到达树根：整链查清，非虚拟
            }
        }
        true // 深度用尽，祖先未查清：不要禁用不明设备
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
            if win::disabled_status(inst.dev_inst) != Ok(false) {
                continue;
            }
        }
        result.push(inst);
    }
    Ok(result)
}

/// 当前是否存在处于“已禁用”状态的物理手柄节点（仅只读探测，
/// 不能作为设备归属或自动恢复依据）。Linux 上返回 false。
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

/// 选出本次要禁用的叶子节点（与 C# `DisableAll` 开头的筛选同款）：
/// 只禁“真的连着”的手柄；无已连接节点但 slot0 确实被占时兜底禁全部已启用节点。
/// 空 = 没东西可禁，调用方无需提权、直接成功返回。
/// Windows-only；Linux 上无调用方。
#[cfg(target_os = "windows")]
fn select_leaves_to_disable() -> Result<Vec<HidInstance>, InputError> {
    let all_enabled = find_physical_gamepad_dev_nodes()?;
    let mut leaves: Vec<HidInstance> = all_enabled
        .iter()
        .filter(|n| win::is_connected(n.dev_inst))
        .cloned()
        .collect();
    if leaves.is_empty() && !all_enabled.is_empty() && pad_probe::is_slot_occupied(0) {
        leaves = all_enabled;
    }
    Ok(leaves)
}

/// 进程内禁用一批叶子节点（提权上下文专用）：先记录后禁用 → 轮询 slot0（8s）
/// → 仍被占用则升级禁用各集合的父设备（手柄自身的 USB 设备节点，
/// 永远不会是集线器）→ 再轮询 8s。
/// 节点已禁用但玩家 1 仍被占用时返回 `success: false`（XInput 形虚拟手柄软件
/// 常驻槽位，本程序虚拟手柄也是 Xbox 360 形态，必须有 slot0 才能被游戏消费）。
/// Windows-only；调用前必须已确认提权。
#[cfg(target_os = "windows")]
fn disable_nodes_in_process(
    data_dir: &Path,
    leaves: &[HidInstance],
) -> Result<HideResult, InputError> {
    // 确认设备身份与启用状态，逐节点先落盘再禁用。已禁用/未知节点不属于助手。
    let disable = |node: &HidInstance| {
        disable_owned_node(data_dir, &node.instance_path, || {
            win::device_id(node.dev_inst).is_some_and(|id| id.eq_ignore_ascii_case(&node.instance_path))
                && win::disabled_status(node.dev_inst) == Ok(false)
        }, || {
            let rc = unsafe { win::CM_Disable_DevNode(node.dev_inst, 0) };
            if rc == win::CR_SUCCESS {
                Ok(())
            } else {
                Err(InputError::Io(std::io::Error::other(format!("禁用手柄节点失败（Windows 配置管理器 0x{rc:02X}），已保留恢复记录"))))
            }
        })
    };
    let mut disabled = Vec::new();
    for leaf in leaves {
        if disable(leaf)? {
            disabled.push(leaf.instance_path.clone());
        }
    }
    if pad_probe::wait_slot0_free(8000).is_ok() {
        let message = format!("已禁用 {} 个手柄节点：{}", disabled.len(), disabled.join(";"));
        return Ok(HideResult {
            success: true,
            disabled,
            delegated: false,
            message,
        });
    }
    // 升级：禁用父设备（真实 360 手柄的 XInput 接口可能挂在父节点而非 HID 集合上）。
    let mut parents: Vec<HidInstance> = Vec::new();
    for leaf in leaves {
        if !disabled.iter().any(|id| id.eq_ignore_ascii_case(&leaf.instance_path)) {
            continue;
        }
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
        let mut disabled_parents = 0usize;
        for p in &parents {
            if !is_virtual_bus_child(p.dev_inst) && disable(p)? {
                disabled.push(p.instance_path.clone());
                disabled_parents += 1;
            }
        }
        if pad_probe::wait_slot0_free(8000).is_ok() {
            let message = format!(
                "已禁用手柄节点及父设备（{} 个父节点）：{}",
                disabled_parents,
                disabled.join(";")
            );
            return Ok(HideResult {
                success: true,
                disabled,
                delegated: false,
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
        delegated: false,
        message,
    })
}

/// 已注册的提权任务静默执行禁用：写一次性请求凭证 + `schtasks /Run` +
/// 等 slot0 释放（8s，与进程内禁用同宽限）。
/// `None` = 触发失败（`schtasks /Run` 未成功：任务损坏/被删），调用方改走
/// 提权助手重注册；`Some` 里 `success` 以 slot0 是否释放为准，
/// 任务异步执行、8s 内未释放就报失败，不谎报成功。
/// Windows-only；Linux 上无调用方。
#[cfg(target_os = "windows")]
fn try_delegated_hide(data_dir: &Path) -> Option<HideResult> {
    if !request_pad_hide(data_dir) {
        return None;
    }
    let freed = pad_probe::wait_slot0_free(8000).is_ok();
    let message = if freed {
        "已通过提权计划任务禁用真实手柄，玩家 1 已释放".to_string()
    } else {
        "已触发提权计划任务禁用真实手柄，但玩家 1 仍被占用（可能被非物理设备占据）".to_string()
    };
    Some(HideResult {
        success: freed,
        disabled: vec![],
        delegated: true,
        message,
    })
}

/// 禁用当前全部物理手柄设备节点以释放 XInput 玩家 1（与 C# `DisableAll` 同流程）。
///
/// 顺序是关键（复验 minor 的根因：之前先查提权再枚举，哪怕手柄已禁用/
/// 未连接，非提权启动也必报一次 `NeedsElevation`）：
/// 1. 先枚举：没东西可禁 → 直接成功，无需提权；
/// 2. 已提权 → 顺带注册提权计划任务（首次授权），进程内禁用；
///    注册失败写 `pad-control.log` 并在结论后附一句，不静默当成功；
/// 3. 未提权但任务已注册（授权过）→ 触发任务静默执行，等 slot0 释放（8s），
///    返回 `delegated: true`，宿主不再当警告推给用户；
/// 4. 未提权且任务未注册（或触发失败）→ 首次启用：提权助手重起一次
///    （`runas` 弹 UAC，`--pad-config tasks`）完成注册后退出，再走任务
///    静默执行；用户拒绝 / 注册失败才返回 [`InputError::NeedsElevation`]，
///    原因里带具体失败，不再只让用户“右键以管理员身份运行一次”。
///
/// # Errors
/// - 未提权且任务未注册（首次启用）→ [`InputError::NeedsElevation`]；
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
        let leaves = select_leaves_to_disable()?;
        if leaves.is_empty() {
            return Ok(HideResult {
                success: true,
                disabled: vec![],
                delegated: false,
                message: "未发现已启用的物理手柄（可能已禁用或未连接）".to_string(),
            });
        }
        if is_elevated() {
            // 首次提权运行顺带注册提权计划任务（授权一次）：之后非提权启动
            // 走任务静默执行，不再提示。已注册时跳过，不拖慢启动。
            // 注册失败不再 `let _ =` 静默吞：写 pad-control.log，并在本次
            // 结论后附一句（进程内禁用本身不受影响；下次非提权启动会改走
            // 提权助手重起注册，不会一直卡在这里）。
            let registered = ensure_pad_tasks_registered();
            if !registered {
                append_pad_control_log(
                    data_dir,
                    "tasks",
                    false,
                    "提权计划任务注册失败（schtasks /Create 未成功），下次非提权启动会弹 UAC 重试注册",
                );
            }
            let mut result = disable_nodes_in_process(data_dir, &leaves)?;
            if !registered {
                result.message.push_str(
                    "；提权计划任务注册失败（下次启动会弹 UAC 重试，详见 pad-control.log）",
                );
            }
            return Ok(result);
        }
        if task_registered(PAD_HIDE_TASK_NAME) {
            if let Some(result) = try_delegated_hide(data_dir) {
                return Ok(result);
            }
            // schtasks /Run 失败（任务损坏/被删）：继续走首次启用流程，
            // 提权助手重注册（/F 覆盖）后重试，不直接报错。
        }
        match launch_elevated_task_registration(data_dir) {
            ElevatedRegistration::Registered => {
                if let Some(result) = try_delegated_hide(data_dir) {
                    return Ok(result);
                }
                Err(InputError::NeedsElevation(
                    "提权计划任务已注册，但触发任务失败（schtasks /Run 未成功）：请以管理员身份运行一次 eFootball Bot 后重试，或在设置里关闭「挂机时禁用真实手柄」"
                        .to_string(),
                ))
            }
            other => Err(InputError::NeedsElevation(format!(
                "首次启用手柄接管需要管理员授权一次：{}；请重新启用并在 UAC 弹窗点“是”，或在设置里关闭「挂机时禁用真实手柄」",
                other.failure_message()
            ))),
        }
    }
}

/// Only the recorded device identities are eligible for recovery. Preserve
/// original disable order for retries (parent before leaf during restore).
#[cfg(any(windows, test))]
fn restore_owned_nodes(
    record: &[String],
    mut enable: impl FnMut(&str) -> Result<(), (&'static str, u32)>,
) -> (usize, Vec<(String, &'static str, u32)>) {
    let mut restored = 0;
    let mut failures = Vec::new();
    for instance in record.iter().rev() {
        match enable(instance) {
            Ok(()) => restored += 1,
            Err((op, code)) => failures.push((instance.clone(), op, code)),
        }
    }
    failures.reverse();
    (restored, failures)
}

#[cfg(windows)]
fn delegated_restore_result(data_dir: &Path) -> RestoreResult {
    match read_disabled_record_checked(data_dir) {
        Ok(record) => {
            let success = record.is_empty();
            RestoreResult {
                success,
                restored: 0,
                failed: record,
                deferred_missing_devices: false,
                message: if success {
                    "提权任务已清理本助手禁用记录".into()
                } else {
                    "已请求提权任务恢复真实手柄，尚未核实设备恢复（后台执行）".into()
                },
            }
        }
        Err(e) => RestoreResult {
            success: false, restored: 0, failed: vec![], deferred_missing_devices: false,
            message: format!("已请求提权任务恢复真实手柄，禁用记录读取失败，尚未核实：{e}"),
        },
    }
}

/// 恢复全部被禁用的手柄设备节点（与 C# `RestoreAll` 同流程）：
/// 按记录逆序启用（父设备先于叶子）并只清除真正恢复成功的记录；
/// 无记录不扫描/启用用户自行禁用的设备；损坏或不可读记录直接报错。
/// 幂等：记录中的已启用节点无需重复操作。
/// 未提权时：提权任务已注册（首次授权过）则触发任务静默恢复；
/// 任务未注册则走提权助手重起一次（`runas` 弹 UAC）注册后触发，
/// 拒绝/失败才返回 [`InputError::NeedsElevation`]，不假装已恢复
///（任务不存在时绝不返回 `success: true`：恢复记录保留待下次重试）。
///
/// # Errors
/// - 未提权且提权助手注册失败 → [`InputError::NeedsElevation`]；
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
        let record = read_disabled_record_checked(data_dir)?;
        if record.is_empty() {
            return Ok(RestoreResult {
                success: true, restored: 0, failed: vec![], deferred_missing_devices: false,
                message: "无需恢复（无本助手禁用记录；不修改用户自行禁用的设备）".into(),
            });
        }
        if !is_elevated() {
            // 未提权但提权任务已注册（首次授权过）：走任务静默恢复，不再提示。
            // 任务异步执行，调用方只确认“已触发”；失败项仍留在记录里，
            // 下次启动/停止时重试（记录不清 = 恢复未完成，绝不谎报成功）。
            if task_registered(PAD_RESTORE_TASK_NAME) && request_pad_restore() {
                return Ok(delegated_restore_result(data_dir));
            }
            // 任务未注册（或触发失败）：提权助手重起一次（runas 弹 UAC）
            // 注册，成功后走任务恢复；拒绝/失败则明说，不假装已恢复。
            return match launch_elevated_task_registration(data_dir) {
                ElevatedRegistration::Registered => {
                    if request_pad_restore() {
                        Ok(delegated_restore_result(data_dir))
                    } else {
                        Err(InputError::NeedsElevation(
                            "提权计划任务已注册，但触发恢复任务失败（schtasks /Run 未成功）：请以管理员身份运行一次 eFootball Bot 后重试"
                                .to_string(),
                        ))
                    }
                }
                other => Err(InputError::NeedsElevation(format!(
                    "恢复真实手柄需要管理员权限：{}；请以管理员身份运行一次 eFootball Bot 后重试",
                    other.failure_message()
                ))),
            };
        }
        let (restored, failures) = restore_owned_nodes(&record, |instance| {
            let path: Vec<u16> = instance.encode_utf16().chain(std::iter::once(0)).collect();
            let mut dev_inst = 0u32;
            let locate = unsafe { CM_Locate_DevNodeW(&mut dev_inst, path.as_ptr(), 0) };
            if locate != CR_SUCCESS {
                return Err(("定位", locate));
            }
            // If the record was written immediately before an interrupted disable,
            // the device may still be enabled. In that case don't write device state.
            match disabled_status(dev_inst) {
                Ok(false) => return Ok(()),
                Err(code) => return Err(("状态", code)),
                Ok(true) => {}
            }
            let enable = unsafe { CM_Enable_DevNode(dev_inst, 0) };
            if enable != CR_SUCCESS {
                return Err(("启用", enable));
            }
            // CM_SUCCESS means accepted, not necessarily that the node state has
            // settled. Only clear verified recovery; failures remain for retry.
            for _ in 0..3 {
                match disabled_status(dev_inst) {
                    Ok(false) => return Ok(()),
                    Ok(true) => std::thread::sleep(Duration::from_millis(30)),
                    Err(code) => return Err(("状态", code)),
                }
            }
            Err(("仍禁用", CM_PROB_DISABLED))
        });
        let failed: Vec<String> = failures.iter().map(|(instance, _, _)| instance.clone()).collect();
        let record_written = failed == record || write_disabled_record(data_dir, &failed).is_ok();
        let total = restored;
        let success = failed.is_empty() && record_written;
        let mut message = if total == 0 {
            if record.is_empty() {
                "无需恢复（无禁用记录）".to_string()
            } else {
                format!(
                    "恢复失败：{} 项禁用记录已保留，下次启动/插入时重试",
                    failed.len()
                )
            }
        } else {
            let mut m = format!("已核实本助手记录的 {total} 个手柄节点恢复");
            if !failed.is_empty() {
                m.push_str(&format!("；{} 项失败已保留待重试", failed.len()));
            }
            m
        };
        let deferred_missing_devices = restore_deferred_missing_devices(&failures, record_written);
        if !failures.is_empty() {
            // Report the underlying CONFIGRET without leaking device instance IDs.
            let mut causes = std::collections::BTreeMap::new();
            for (_, op, code) in failures {
                *causes.entry((op, code)).or_insert(0usize) += 1;
            }
            let causes = causes.into_iter().map(|((op, code), count)| {
                format!("{op} 0x{code:02X} ×{count}")
            }).collect::<Vec<_>>().join("，");
            message.push_str(&format!("（Windows 配置管理器：{causes}）"));
        }
        if !record_written {
            message.push_str("；禁用记录更新失败，原记录已保留");
        }
        Ok(RestoreResult {
            success,
            restored: total,
            failed,
            deferred_missing_devices,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_nodes_with_preserved_retry_records_are_routine() {
        let missing = ("pad".into(), "定位", 0x0D);
        let missing_only = std::slice::from_ref(&missing);
        assert!(restore_deferred_missing_devices(missing_only, true));
        assert!(!restore_deferred_missing_devices(missing_only, false));
        assert!(!restore_deferred_missing_devices(&[missing, ("pad2".into(), "启用", 0x0D)], true));
        assert!(!restore_deferred_missing_devices(&[("pad".into(), "定位", 0x33)], true));
        assert!(!restore_deferred_missing_devices(&[], true));
    }

    #[test]
    fn recovery_only_touches_owned_devices_and_keeps_original_order() {
        // B is manually disabled but was never part of the assistant journal.
        let record = vec!["child".to_string(), "mid".into(), "parent".into()];
        let mut attempted = Vec::new();
        let (restored, failures) = restore_owned_nodes(&record, |id| {
            attempted.push(id.to_string());
            if id == "mid" { Ok(()) } else { Err(("定位", 13)) }
        });
        assert_eq!(attempted, ["parent", "mid", "child"]);
        assert!(!attempted.iter().any(|id| id == "B"));
        assert_eq!(restored, 1);
        assert_eq!(failures, vec![("child".into(), "定位", 13), ("parent".into(), "定位", 13)]);
        let (_, empty_failures) = restore_owned_nodes(&[], |_| panic!("empty journal must not enable any device"));
        assert!(empty_failures.is_empty());
    }

    #[test]
    fn disable_requires_owned_enabled_device_and_durable_record() {
        let dir = temp_test_dir("owner-before-disable");
        std::fs::create_dir_all(&dir).unwrap();
        let calls = std::cell::Cell::new(0);
        let disable_a = || {
            assert_eq!(read_disabled_record(&dir), ["A"]);
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert!(disable_owned_node(&dir, "A", || true, disable_a).unwrap());
        assert!(!disable_owned_node(&dir, "B", || false, || panic!("user disabled device changed")).unwrap());
        assert_eq!(read_disabled_record(&dir), ["A"]);
        assert_eq!(calls.get(), 1);
        let tmp = disabled_pads_path(&dir).with_extension("txt.tmp");
        std::fs::create_dir(&tmp).unwrap(); // force atomic journal preparation to fail
        assert!(disable_owned_node(&dir, "C", || true, || panic!("unrecorded device disabled")).is_err());
        assert_eq!(read_disabled_record(&dir), ["A"]);
        std::fs::remove_dir(tmp).unwrap();
        std::fs::remove_file(disabled_pads_path(&dir)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn unreadable_journal_never_means_no_restore() {
        let dir = temp_test_dir("corrupt-disabled-record");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(disabled_pads_path(&dir), [0xff]).unwrap();
        assert!(has_pending_restore(&dir));
        assert!(disable_owned_node(&dir, "A", || true, || panic!("corrupt journal overwritten")).is_err());
        assert_eq!(std::fs::read(disabled_pads_path(&dir)).unwrap(), [0xff]);
        std::fs::remove_file(disabled_pads_path(&dir)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn delegated_restore_receipt_never_reports_pending_or_unknown_as_confirmed() {
        let dir = temp_test_dir("delegated-restore-receipt");
        std::fs::create_dir_all(&dir).unwrap();
        write_disabled_record(&dir, &["A".into(), "parent".into()]).unwrap();
        let pending = delegated_restore_result(&dir);
        assert!(!pending.success);
        assert_eq!(pending.failed, ["A", "parent"]);
        assert!(pending.message.contains("尚未核实"));
        std::fs::write(disabled_pads_path(&dir), [0xff]).unwrap();
        let unknown = delegated_restore_result(&dir);
        assert!(!unknown.success);
        assert!(unknown.message.contains("读取失败"));
        std::fs::remove_file(disabled_pads_path(&dir)).unwrap();
        assert!(delegated_restore_result(&dir).success);
        std::fs::remove_dir(dir).unwrap();
    }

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
        append_to_record(&dir, &["HID\\VID_045E&PID_028E&IG_00\\1".to_string()]).unwrap();
        append_to_record(&dir, &["hid\\vid_045e&pid_028e&ig_00\\1".to_string()]).unwrap();
        let rec = read_disabled_record(&dir);
        assert_eq!(rec.len(), 1, "大小写不同同一路径应去重");
        assert!(has_pending_restore(&dir));
        write_disabled_record(&dir, &[]).unwrap();
        assert!(!has_pending_restore(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "v2-input-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn pad_task_names_do_not_clobber_v1_tasks() {
        // v1 任务名是 EfootballBotIntlPadHide / EfootballBotIntlPadRestore：
        // v2 用不同名字，否则两版 exe 互相覆盖对方的任务（C# 注释记过同名互踩）。
        assert_ne!(PAD_HIDE_TASK_NAME, "EfootballBotIntlPadHide");
        assert_ne!(PAD_RESTORE_TASK_NAME, "EfootballBotIntlPadRestore");
        assert_ne!(PAD_HIDE_TASK_NAME, PAD_RESTORE_TASK_NAME);
    }

    #[test]
    fn register_task_args_keep_the_action_as_one_argument() {
        let args = build_register_task_args(
            PAD_HIDE_TASK_NAME,
            Path::new("C:\\Program Files\\eFootball Bot\\efootball-bot.exe"),
            "pad-hide",
        );
        assert_eq!(
            args,
            vec![
                "/Create",
                "/TN",
                "EfootballBotV2PadHide",
                "/TR",
                "\"C:\\Program Files\\eFootball Bot\\efootball-bot.exe\" --pad-config pad-hide",
                "/SC",
                "ONLOGON",
                "/RL",
                "HIGHEST",
                "/F",
            ]
        );
        let args = build_register_task_args(
            PAD_RESTORE_TASK_NAME,
            Path::new("D:\\x\\efootball-bot.exe"),
            "pad-restore",
        );
        assert_eq!(args[3], "/TR");
        assert_eq!(
            args[4],
            "\"D:\\x\\efootball-bot.exe\" --pad-config pad-restore"
        );
    }

    #[test]
    fn registered_task_rejects_the_malformed_action_and_old_program_paths() {
        let exe = Path::new(r"C:\Games & Tools\efootball-bot.exe");
        let valid = r#"<Exec><Command>"C:\Games &amp; Tools\efootball-bot.exe"</Command><Arguments>--pad-config pad-hide</Arguments></Exec>"#;
        let broken = r#"<Exec><Command>"\"</Command><Arguments>C:\Games &amp; Tools\efootball-bot.exe\" --pad-config pad-hide"</Arguments></Exec>"#;
        assert!(task_xml_matches(valid, exe, "pad-hide"));
        assert!(!task_xml_matches(valid, exe, "pad-restore"));
        assert!(!task_xml_matches(valid, Path::new(r"C:\Elsewhere\efootball-bot.exe"), "pad-hide"));
        assert!(!task_xml_matches(broken, exe, "pad-hide"));
    }

    #[test]
    fn register_tasks_args_are_pad_config_tasks() {
        // 提权助手入口与 main.rs 的 `--pad-config tasks` 模式必须同名，
        // 否则 runas 重起的助手进程会因模式未知直接退出（exit 2）。
        assert_eq!(
            build_register_tasks_args(),
            vec!["--pad-config".to_string(), "tasks".to_string()]
        );
    }

    #[test]
    fn elevated_registration_failure_messages_name_the_cause() {
        let cancelled = ElevatedRegistration::Cancelled.failure_message();
        assert!(cancelled.contains("UAC"), "{cancelled}");
        assert!(cancelled.contains("未注册"), "{cancelled}");
        let failed = ElevatedRegistration::Failed("提权助手启动失败（Win32 错误 5）".to_string())
            .failure_message();
        assert!(failed.contains("Win32 错误 5"), "{failed}");
        assert!(failed.contains("pad-control.log"), "{failed}");
        assert_eq!(
            ElevatedRegistration::Registered.failure_message(),
            "提权计划任务已注册"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn shell_execute_info_layout_matches_win32() {
        // 64 位 SHELLEXECUTEINFOW 是 112 字节，hProcess 在偏移 104；
        // 布局错一位，runas 调用的 hProcess 就读错位置，助手退出等不到。
        assert_eq!(std::mem::size_of::<win::ShellExecuteInfoW>(), 112);
        assert_eq!(std::mem::offset_of!(win::ShellExecuteInfoW, h_process), 104);
    }

    #[test]
    fn query_and_run_task_args_are_plain() {
        assert_eq!(
            build_query_task_args(PAD_HIDE_TASK_NAME),
            vec!["/Query", "/TN", "EfootballBotV2PadHide"]
        );
        assert_eq!(
            build_run_task_args(PAD_RESTORE_TASK_NAME),
            vec!["/Run", "/TN", "EfootballBotV2PadRestore"]
        );
    }

    #[test]
    fn hide_request_credential_roundtrip() {
        let dir = temp_test_dir("padhide");
        assert!(!consume_hide_request(&dir), "无凭证时消费返回 false");
        assert!(write_hide_request(&dir));
        assert!(hide_request_path(&dir).exists());
        assert!(consume_hide_request(&dir), "首次消费返回 true");
        assert!(!hide_request_path(&dir).exists(), "消费后凭证文件删除");
        assert!(!consume_hide_request(&dir), "重复消费返回 false");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pad_control_log_appends_lines() {
        let dir = temp_test_dir("padlog");
        append_pad_control_log(&dir, "pad-hide", true, "已禁用 1 个手柄节点：X");
        append_pad_control_log(&dir, "pad-restore", false, "失败示例");
        let text = std::fs::read_to_string(pad_control_log_path(&dir)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("[pad-hide "));
        assert!(lines[0].contains("成功：已禁用 1 个手柄节点：X"));
        assert!(lines[1].starts_with("[pad-restore "));
        assert!(lines[1].contains("失败：失败示例"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_timestamp_formats_known_epochs() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01 00:00:00");
        assert_eq!(
            format_utc_timestamp(UNIX_EPOCH + Duration::from_secs(1_764_880_000)),
            "2025-12-04 20:26:40"
        );
        assert_eq!(
            format_utc_timestamp(UNIX_EPOCH + Duration::from_secs(1_735_689_600)),
            "2025-01-01 00:00:00"
        );
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn pad_tasks_report_unregistered_off_windows() {
        // Linux 上无 schtasks：注册查询恒为 false，注册直接拒绝（不调外部命令）。
        assert!(!task_registered(PAD_HIDE_TASK_NAME));
        assert!(!pad_takeover_tasks_registered());
        assert!(!ensure_pad_tasks_registered());
        assert!(!request_pad_hide(&temp_test_dir("padhide-linux")));
        assert!(!request_pad_restore());
    }
}
