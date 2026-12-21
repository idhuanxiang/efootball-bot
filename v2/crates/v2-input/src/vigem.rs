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
//!
//! 驱动安装（P2-6）：`install_driver` 跑 C# `DriverInstaller` 同款流程
//! （提权静默安装 + 复测 + 补跑一次），安装器是仓库 `assets/ViGEmBusSetup.exe`；
//! 驱动缺失时 `driver_missing_guidance` 给出准确指引（装什么、去哪下），
//! 不只说“切回 XInputProxy”。

use std::ffi::c_void;
use std::path::Path;
use std::time::Duration;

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

/// ViGEmBus 驱动安装器文件名（C# `DriverInstaller.SetupExeName` 同款）。
pub const VIGEM_INSTALLER_FILE: &str = "ViGEmBusSetup.exe";
/// 仓库 `assets/ViGEmBusSetup.exe` 当前的字节数：安装前先核对大小，
/// 对不上直接报，不跑来路不明的安装器。资产更新时同步改此处与
/// `VIGEM_INSTALLER_SHA256`。
pub const VIGEM_INSTALLER_SIZE: u64 = 6_278_576;
/// 仓库 `assets/ViGEmBusSetup.exe` 的 SHA-256（C# `DriverPayload.ExpectedSha256`）。
/// `v2-input` 无 sha2 依赖（不改 Cargo.toml），运行时只核对大小；
/// 完整 SHA-256 校验由打包方在把安装器暂存进安装包时做。
pub const VIGEM_INSTALLER_SHA256: &str =
    "89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A";
/// 官方安装器下载页（C# `DriverInstaller.FallbackUrl` 同款）。
pub const VIGEM_DOWNLOAD_URL: &str = "https://github.com/nefarius/ViGEmBus/releases";
/// 单次安装的最长等待（C# `InstallTimeout` 5 分钟；首次安装约 10–30 秒）。
pub const VIGEM_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// 驱动缺失时给用户的准确指引（P2-6）：说什么、去哪下，不只说“切回 XInputProxy”。
/// 调用方应把这段原样展示（启动门禁报错、`VigemDriverMissing` 的补充说明）。
#[must_use]
pub fn driver_missing_guidance() -> String {
    format!(
        "未检测到 ViGEmBus 驱动，虚拟手柄（ViGEm 后端）无法连接。\n\
         请安装 ViGEmBus 驱动（安装时需管理员授权，首次约 10–30 秒；装完若仍提示未安装，请重启电脑后再试）：\n\
         官方安装器下载页：{VIGEM_DOWNLOAD_URL}\n\
         （安装包若自带 {VIGEM_INSTALLER_FILE}，可用一键安装；否则请手动下载安装。）\n\
         临时替代方案：切回 XInputProxy 后端（需重启游戏）。"
    )
}

/// 一次驱动安装尝试的结果（C# `DriverSetupResult` 同款口径）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverInstallResult {
    /// 安装完成且复测驱动已就绪。
    Installed,
    /// 调用前驱动已装，无需安装。
    AlreadyInstalled,
    /// 安装器已跑完但驱动暂未生效，需重启电脑。
    RebootRequired,
    /// 用户在 UAC 弹窗点了“否”（或关闭弹窗），安装器未启动。
    UserCancelled,
    /// 5 分钟内安装器未退出。
    TimedOut,
    /// 失败（安装包缺失/损坏、安装器启动失败/非零退出等）。`String` 是具体原因。
    Failed(String),
}

impl DriverInstallResult {
    /// 驱动是否已可用（安装完成或本来就装着）。
    #[must_use]
    pub const fn ready(&self) -> bool {
        matches!(self, Self::Installed | Self::AlreadyInstalled)
    }

    /// 给用户看的完整说明。
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Installed => "ViGEmBus 驱动安装完成".to_string(),
            Self::AlreadyInstalled => "ViGEmBus 驱动已安装，无需重复安装".to_string(),
            Self::RebootRequired => {
                "安装器已完成，但驱动暂未生效，请重启电脑后再打开本程序。".to_string()
            }
            Self::UserCancelled => {
                "管理员授权已被取消（UAC 弹窗点了“否”），驱动未安装。".to_string()
            }
            Self::TimedOut => format!(
                "驱动安装超时（5 分钟内安装器未退出）。请检查安装器窗口，或手动下载安装：{VIGEM_DOWNLOAD_URL}"
            ),
            Self::Failed(reason) => format!("ViGEmBus 驱动安装失败：{reason}"),
        }
    }
}

/// 构造安装器的静默安装参数（C# `DriverInstaller.BuildArguments` 同款：
/// Advanced Installer 专有开关在前；`/qn` 全静默、`/norestart` 不重启、
/// `/exelog` 写安装日志）。
#[must_use]
pub fn build_installer_args(log_path: &Path) -> String {
    format!("/exenoui /qn /norestart /exelog \"{}\"", log_path.display())
}

/// 安装 ViGEmBus 驱动（C# `DriverInstaller.InstallAsync` 同款流程，同步版；
/// 需管理员授权时弹一次 UAC，由安装器自身提权——调用方进程本身不必提权）。
///
/// `payload_path`：安装器 `ViGEmBusSetup.exe` 的完整路径（调用方负责定位：
/// 打包时须把仓库 `assets/ViGEmBusSetup.exe` 随安装包提供、按
/// `VIGEM_INSTALLER_SHA256` 校验后传进来；当前 v2 打包尚未暂存该文件，
/// 文件不在时返回 `Failed` 并指明手动下载地址，绝不静默当成功）。
/// `log_path`：安装日志写哪里（C# 放 `data\tmp\vigembus_install.log`）。
/// `progress`：进度回调（“正在安装…”/“复测…”等，与 C# `_log` 同款）。
///
/// 流程：已装则直接返回 → 核对安装包存在与大小 → 提权静默跑安装器
/// （最长 5 分钟）→ 复测注册表；未就绪时按官方说明自动补跑第二次 →
/// 仍未就绪且安装器已成功则判需重启。安装失败绝不谎报已装。
pub fn install_driver(
    payload_path: &Path,
    log_path: &Path,
    progress: &dyn Fn(&str),
) -> DriverInstallResult {
    if VigemPad::is_driver_installed() {
        return DriverInstallResult::AlreadyInstalled;
    }
    progress("正在准备驱动安装包…");
    match std::fs::metadata(payload_path) {
        Ok(m) => {
            if m.len() != VIGEM_INSTALLER_SIZE {
                return DriverInstallResult::Failed(format!(
                    "安装包大小不符（{} 字节，应为 {VIGEM_INSTALLER_SIZE} 字节），可能已损坏；请手动下载官方安装器：{VIGEM_DOWNLOAD_URL}",
                    m.len()
                ));
            }
        }
        Err(e) => {
            return DriverInstallResult::Failed(format!(
                "安装包缺失（{} 不存在：{e}）。请手动下载官方安装器：{VIGEM_DOWNLOAD_URL}",
                payload_path.display()
            ));
        }
    }
    progress("正在安装 ViGEmBus 驱动（首次约 10–30 秒，需管理员授权）…");
    match run_installer_once(payload_path, log_path) {
        InstallerRun::UserCancelled => return DriverInstallResult::UserCancelled,
        InstallerRun::TimedOut => return DriverInstallResult::TimedOut,
        InstallerRun::Failed(reason) => return DriverInstallResult::Failed(reason),
        InstallerRun::Finished => {}
    }
    if VigemPad::is_driver_installed() {
        progress("驱动安装完成");
        return DriverInstallResult::Installed;
    }
    progress("驱动尚未就绪（常见于旧版就地升级），按官方说明自动补跑第二次安装…");
    match run_installer_once(payload_path, log_path) {
        InstallerRun::UserCancelled => return DriverInstallResult::UserCancelled,
        InstallerRun::TimedOut => return DriverInstallResult::TimedOut,
        InstallerRun::Failed(reason) => return DriverInstallResult::Failed(reason),
        InstallerRun::Finished => {}
    }
    if VigemPad::is_driver_installed() {
        progress("驱动安装完成");
        DriverInstallResult::Installed
    } else {
        DriverInstallResult::RebootRequired
    }
}

/// 提权跑一次安装器的内部结果（`Finished` 只表示安装器退出码为 0，
/// 驱动是否就绪由调用方复测注册表判定）。
enum InstallerRun {
    Finished,
    UserCancelled,
    TimedOut,
    Failed(String),
}

/// 提权跑一次安装器（`runas` 弹 UAC + 静默参数 + 最长等 5 分钟）。
fn run_installer_once(payload_path: &Path, log_path: &Path) -> InstallerRun {
    use crate::vigem::install_win::*;
    use std::os::windows::ffi::OsStrExt;
    let file: Vec<u16> = payload_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let params: Vec<u16> = build_installer_args(log_path)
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
        return if code == ERROR_CANCELLED {
            InstallerRun::UserCancelled
        } else {
            InstallerRun::Failed(format!("安装器启动失败（Win32 错误 {code}）"))
        };
    }
    if info.h_process == 0 {
        return InstallerRun::Failed("安装器已启动但未返回进程句柄，无法确认安装结果".to_string());
    }
    let waited = unsafe {
        WaitForSingleObject(
            info.h_process,
            u32::try_from(VIGEM_INSTALL_TIMEOUT.as_millis()).unwrap_or(u32::MAX),
        )
    };
    let mut exit_code = 0u32;
    let got_code = unsafe { GetExitCodeProcess(info.h_process, &mut exit_code) } != 0;
    unsafe { CloseHandle(info.h_process) };
    if waited == WAIT_TIMEOUT {
        return InstallerRun::TimedOut;
    }
    if waited != WAIT_OBJECT_0 || !got_code {
        return InstallerRun::Failed("等待安装器退出失败".to_string());
    }
    if exit_code != 0 {
        return InstallerRun::Failed(format!(
            "安装器退出码为 {exit_code}（非 0），详见安装日志 {}",
            log_path.display()
        ));
    }
    InstallerRun::Finished
}

/// `runas` 提权跑安装器用的最小 Win32 声明（与 `physical_pad.rs` 的
/// `win` 模块同款手写声明，不引 `windows` 的 `Win32_UI_Shell` 特性）。
mod install_win {
    use std::ffi::c_void;

    /// `SHELLEXECUTEINFOW`（64 位布局 112 字节；`runas` 提权用）。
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

    /// `ShellExecuteExW` 的 `fMask`：返回进程句柄（等安装器退出用）。
    pub const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    /// `ShellExecuteExW` 的 `fMask`：安装器进程不闪控制台窗口。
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

    #[link(name = "kernel32")]
    extern "system" {
        pub fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        pub fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        pub fn CloseHandle(h_object: isize) -> i32;
        pub fn GetLastError() -> u32;
    }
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
            // P2-6：只报“驱动未装”不够——日志里同时给出准确指引
            //（装什么、去哪下、临时替代方案）；错误本身仍是 `VigemDriverMissing`。
            eprintln!("[v2-input] {}", driver_missing_guidance());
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

    /// Observe failures without consuming the watchdog's counters.
    #[must_use]
    pub fn pending_submit_failures(&self) -> u32 {
        self.submit_failures
    }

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
        if self.connected {
            self.publish(&PadState::neutral());
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_release_failure_is_available_to_host_diagnostics() {
        let mut pad = VigemPad {
            connected: true,
            client: std::ptr::null_mut(),
            target: std::ptr::null_mut(),
            funcs: None,
            dll: 0,
            user_index: -1,
            last_submit_error: None,
            submit_failures: 0,
        };
        crate::pad::PadSink::panic_release(&mut pad);
        assert_eq!(pad.take_submit_failures(), 1);
        assert!(pad.last_submit_error_text().is_some());
        pad.disconnect();
        crate::pad::PadSink::panic_release(&mut pad);
        assert_eq!(pad.take_submit_failures(), 0);
    }

    #[test]
    fn driver_missing_guidance_names_what_and_where() {
        // P2-6：指引必须点名要装什么、去哪下、临时替代方案，
        // 不能只说“切回 XInputProxy”。
        let g = driver_missing_guidance();
        assert!(g.contains("ViGEmBus"), "应点名要装什么：{g}");
        assert!(g.contains(VIGEM_DOWNLOAD_URL), "应给官方下载地址：{g}");
        assert!(g.contains("XInputProxy"), "应给临时替代方案：{g}");
    }

    #[test]
    fn installer_args_match_csharp_build_arguments() {
        // C# `DriverInstaller.BuildArguments` 同款：专有开关在前。
        let args = build_installer_args(Path::new(r"C:\data\tmp\vigembus_install.log"));
        assert_eq!(
            args,
            "/exenoui /qn /norestart /exelog \"C:\\data\\tmp\\vigembus_install.log\""
        );
    }

    #[test]
    fn install_result_ready_and_messages_are_honest() {
        assert!(DriverInstallResult::Installed.ready());
        assert!(DriverInstallResult::AlreadyInstalled.ready());
        assert!(!DriverInstallResult::RebootRequired.ready());
        assert!(!DriverInstallResult::UserCancelled.ready());
        assert!(!DriverInstallResult::TimedOut.ready());
        assert!(!DriverInstallResult::Failed("x".to_string()).ready());
        assert!(DriverInstallResult::Failed("安装包缺失".to_string())
            .message()
            .contains("安装包缺失"));
        assert!(DriverInstallResult::TimedOut
            .message()
            .contains(VIGEM_DOWNLOAD_URL));
    }
}
