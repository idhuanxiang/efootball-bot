//! `xinput_proxy` — Rust 版虚拟手柄「进程内代理」DLL（兼容 `pad_abi.rs` ABI v1）。
//! 与 `xinput1_3.def` / `xinput1_4.def` 导出序号完全一致；零第三方 crate 依赖。
//!
//! 与正式 C 代理的 ABI v1 与输入消费语义保持一致：ACTIVE 时中性状态也必须被
//! 游戏消费；仅 GetState(Ex) 写消费计数及快照序号，查询和震动单独计数。

#![allow(non_snake_case, non_camel_case_types, static_mut_refs)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{fence, AtomicI32, AtomicIsize, AtomicPtr, AtomicU32, AtomicU64, Ordering};

mod pad_abi;
pub use pad_abi::{
    PadSharedV1, MAGIC as PAD_SHM_MAGIC, VERSION as PAD_SHM_VERSION,
    FLAG_ACTIVE as PAD_FLAG_ACTIVE, FLAG_PANIC as PAD_FLAG_PANIC, TARGET_GLOBAL as PAD_TARGET_GLOBAL,
    HEARTBEAT_TIMEOUT_MS as PAD_HEARTBEAT_TIMEOUT_MS,
};
use pad_abi::{HEARTBEAT_TIMEOUT_MIN_MS as PAD_HEARTBEAT_TIMEOUT_MIN_MS,
    HEARTBEAT_TIMEOUT_MAX_MS as PAD_HEARTBEAT_TIMEOUT_MAX_MS};
pub const PAD_SHM_NAME_UTF16: &[u16] = &pad_abi::NAME_WIDE;

/// 供 `PadProxyAssets.IsOwnProxyDll` 识别自有代理 DLL 的 ASCII 字面量标记。
#[used]
static OWN_DLL_MARKER: [u8; 17] = *b"xinput_proxy.ini\0";

const ERROR_SUCCESS: u32 = 0;
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
const XI_ERROR_EMPTY: u32 = 1168;
const XINPUT_DEVTYPE_GAMEPAD: u8 = 0x01;
const XINPUT_DEVSUBTYPE_GAMEPAD: u8 = 0x01;
const BATTERY_TYPE_WIRED: u8 = 0x01;
const BATTERY_LEVEL_FULL: u8 = 0x03;


const PRODUCER_BYTES: usize = std::mem::offset_of!(PadSharedV1, proxy_seen_ms);
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<PadSharedV1>() == 104 && PRODUCER_BYTES == 52);
    assert!(offset_of!(PadSharedV1, seq) == 12);
    assert!(offset_of!(PadSharedV1, heartbeat_ms) == 20);
    assert!(offset_of!(PadSharedV1, buttons) == 40);
    assert!(offset_of!(PadSharedV1, proxy_pid) == 60);
    assert!(offset_of!(PadSharedV1, proxy_calls) == 64);
    assert!(offset_of!(PadSharedV1, proxy_flags) == 68);
    assert!(offset_of!(PadSharedV1, reserved) == 72);
    assert!(size_of::<XINPUT_GAMEPAD>() == 12 && size_of::<XINPUT_STATE>() == 16);
};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct XINPUT_GAMEPAD {
    pub wButtons: u16,
    pub bLeftTrigger: u8,
    pub bRightTrigger: u8,
    pub sThumbLX: i16,
    pub sThumbLY: i16,
    pub sThumbRX: i16,
    pub sThumbRY: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XINPUT_STATE {
    pub dwPacketNumber: u32,
    pub Gamepad: XINPUT_GAMEPAD,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XINPUT_VIBRATION {
    pub wLeftMotorSpeed: u16,
    pub wRightMotorSpeed: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XINPUT_CAPABILITIES {
    pub Type: u8,
    pub SubType: u8,
    pub Flags: u16,
    pub Gamepad: XINPUT_GAMEPAD,
    pub Vibration: XINPUT_VIBRATION,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XINPUT_BATTERY_INFORMATION {
    pub BatteryType: u8,
    pub BatteryLevel: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XINPUT_KEYSTROKE {
    pub VirtualKey: u16,
    pub Unicode: u16,
    pub Flags: u16,
    pub UserIndex: u8,
    pub HidCode: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GUID {
    pub Data1: u32,
    pub Data2: u16,
    pub Data3: u16,
    pub Data4: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SYSTEMTIME {
    wYear: u16,
    wMonth: u16,
    wDayOfWeek: u16,
    wDay: u16,
    wHour: u16,
    wMinute: u16,
    wSecond: u16,
    wMilliseconds: u16,
}

type PfnGetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
type PfnSetState = unsafe extern "system" fn(u32, *mut XINPUT_VIBRATION) -> u32;
type PfnGetCaps = unsafe extern "system" fn(u32, u32, *mut XINPUT_CAPABILITIES) -> u32;
type PfnEnable = unsafe extern "system" fn(i32);
type PfnGetBattery = unsafe extern "system" fn(u32, u8, *mut XINPUT_BATTERY_INFORMATION) -> u32;
type PfnGetKeystroke = unsafe extern "system" fn(u32, u32, *mut XINPUT_KEYSTROKE) -> u32;
type PfnGetGuids = unsafe extern "system" fn(u32, *mut GUID, *mut GUID) -> u32;
type PfnGetAudioIds = unsafe extern "system" fn(u32, *mut u16, *mut u32, *mut u16, *mut u32) -> u32;
type PfnRtlCapture = unsafe extern "system" fn(u32, u32, *mut *mut c_void, *mut u32) -> u16;
type PfnThreadStart = unsafe extern "system" fn(*mut c_void) -> u32;

const MAX_PATH: usize = 260;
const INVALID_HANDLE_VALUE: isize = -1;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const FILE_MAP_READ_WRITE: u32 = 0x0006;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_APPEND_DATA: u32 = 0x0000_0004;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const OPEN_ALWAYS: u32 = 4;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_BEGIN: u32 = 0;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;
const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x0000_0002;
const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_PROCESS_DETACH: u32 = 0;

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(hLibModule: *mut c_void) -> i32;
    fn GetModuleHandleExW(dwFlags: u32, lpModuleName: *const c_void, phModule: *mut *mut c_void) -> i32;
    fn GetModuleHandleW(lpModuleName: *const u16) -> *mut c_void;
    fn GetModuleFileNameW(hModule: *mut c_void, lpFilename: *mut u16, nSize: u32) -> u32;
    fn GetSystemDirectoryW(lpBuffer: *mut u16, uSize: u32) -> u32;
    fn LoadLibraryExW(lpLibFileName: *const u16, hFile: *mut c_void, dwFlags: u32) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const u8) -> *mut c_void;
    fn OpenFileMappingW(dwDesiredAccess: u32, bInheritHandle: i32, lpName: *const u16) -> isize;
    fn CreateFileMappingW(hFile: isize, lpAttrs: *const c_void, flProtect: u32, dwMaxHigh: u32, dwMaxLow: u32, lpName: *const u16) -> isize;
    fn MapViewOfFile(hFileMappingObject: isize, dwDesiredAccess: u32, dwOffHigh: u32, dwOffLow: u32, dwNumberOfBytesToMap: usize) -> *mut c_void;
    fn UnmapViewOfFile(lpBaseAddress: *const c_void) -> i32;
    fn CloseHandle(hObject: isize) -> i32;
    fn CreateFileW(lpFileName: *const u16, dwDesiredAccess: u32, dwShareMode: u32, lpSec: *const c_void, dwDisp: u32, dwFlags: u32, hTmpl: isize) -> isize;
    fn ReadFile(hFile: isize, lpBuffer: *mut u8, nNumberOfBytesToRead: u32, lpNumberOfBytesRead: *mut u32, lpOverlapped: *mut c_void) -> i32;
    fn WriteFile(hFile: isize, lpBuffer: *const u8, nNumberOfBytesToWrite: u32, lpNumberOfBytesWritten: *mut u32, lpOverlapped: *mut c_void) -> i32;
    fn GetFileSizeEx(hFile: isize, lpFileSize: *mut i64) -> i32;
    fn SetFilePointer(hFile: isize, lDistanceToMove: i32, lpDistanceToMoveHigh: *mut i32, dwMoveMethod: u32) -> u32;
    fn SetEndOfFile(hFile: isize) -> i32;
    fn GetPrivateProfileStringW(lpAppName: *const u16, lpKeyName: *const u16, lpDefault: *const u16, lpReturnedString: *mut u16, nSize: u32, lpFileName: *const u16) -> u32;
    fn GetPrivateProfileIntW(lpAppName: *const u16, lpKeyName: *const u16, nDefault: i32, lpFileName: *const u16) -> u32;
    fn GetTickCount64() -> u64;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentProcess() -> isize;
    fn VirtualProtect(lpAddress: *mut c_void, dwSize: usize, flNewProtect: u32, lpflOldProtect: *mut u32) -> i32;
    fn FlushInstructionCache(hProcess: isize, lpBaseAddress: *const c_void, dwSize: usize) -> i32;
    fn CreateThread(lpThreadAttributes: *const c_void, dwStackSize: usize, lpStartAddress: PfnThreadStart, lpParameter: *mut c_void, dwCreationFlags: u32, lpThreadId: *mut u32) -> isize;
    fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
    fn WideCharToMultiByte(codePage: u32, dwFlags: u32, lpWideCharStr: *const u16, cchWideChar: i32, lpMultiByteStr: *mut u8, cbMultiByte: i32, lpDefaultChar: *const u8, lpUsedDefaultChar: *mut i32) -> i32;
    fn Sleep(dwMilliseconds: u32);
}

static INIT_STATE: AtomicI32 = AtomicI32::new(0);
// Each loaded DLL has one synthetic slot-0 stream shared by
// GetState and GetStateEx. The packet number changes only when the
// complete returned gamepad state changes, not when the writer sequence
// changes or the game polls again. No native passthrough is remapped.
struct VirtualPacket {
    state: Option<XINPUT_GAMEPAD>,
    number: u32,
}

impl VirtualPacket {
    const fn new() -> Self {
        Self { state: None, number: 0 }
    }

    fn update(&mut self, pad: XINPUT_GAMEPAD) -> u32 {
        if self.state != Some(pad) {
            self.number = self.number.wrapping_add(1);
            self.state = Some(pad);
        }
        self.number
    }
}

// The lock protects the payload and counter together across simultaneous
// virtual calls. Never hold it during a native API call, caller-scope check,
// snapshot read or telemetry update.
static VIRTUAL_PACKET: Mutex<VirtualPacket> = Mutex::new(VirtualPacket::new());
static USER_ENABLED: AtomicI32 = AtomicI32::new(1);
static SHM_RETRY_BUSY: AtomicI32 = AtomicI32::new(0);
static LAST_SHM_RETRY: AtomicU64 = AtomicU64::new(0);
static LAST_SCOPE_LOG: AtomicU64 = AtomicU64::new(0);
static WATCHDOG_STOP: AtomicI32 = AtomicI32::new(0);
static WATCHDOG_THREAD: AtomicIsize = AtomicIsize::new(0);
static SHM_HANDLE: AtomicIsize = AtomicIsize::new(0);
static READ_SLOT: AtomicU32 = AtomicU32::new(0);
static SHM_PTR: AtomicPtr<PadSharedV1> = AtomicPtr::new(null_mut());

static SELF_MODULE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static mut CAPTURE_FN: Option<PfnRtlCapture> = None;
static mut DLL_DIR: [u16; MAX_PATH] = [0; MAX_PATH];
static mut DLL_DIR_LEN: usize = 0;
static mut INI_PATH: [u16; MAX_PATH] = [0; MAX_PATH];
static mut LOG_PATH: [u16; MAX_PATH] = [0; MAX_PATH];
static mut TARGETS: [[u16; 64]; 8] = [[0; 64]; 8];
static mut TARGET_COUNT: usize = 0;
static mut WHITELISTED: bool = false;
static mut PROXY_ENABLED: bool = true;
static mut LOG_ENABLED: bool = true;
static mut COUNTER_HOOK: bool = true;
static mut CALLER_SCOPE: bool = true;
static mut HEARTBEAT_TIMEOUT: u64 = PAD_HEARTBEAT_TIMEOUT_MS;

static mut REAL_GET_STATE: Option<PfnGetState> = None;
static mut REAL_GET_STATE_EX: Option<PfnGetState> = None;
static mut REAL_SET_STATE: Option<PfnSetState> = None;
static mut REAL_GET_CAPS: Option<PfnGetCaps> = None;
static mut REAL_ENABLE: Option<PfnEnable> = None;
static mut REAL_GET_BATTERY: Option<PfnGetBattery> = None;
static mut REAL_GET_KEYSTROKE: Option<PfnGetKeystroke> = None;
static mut REAL_GET_GUIDS: Option<PfnGetGuids> = None;
static mut REAL_GET_AUDIO_IDS: Option<PfnGetAudioIds> = None;

const fn wide_lit<const N: usize>(s: &[u8]) -> [u16; N] {
    let mut out = [0u16; N];
    let mut i = 0usize;
    while i < s.len() && i + 1 < N {
        out[i] = s[i] as u16;
        i += 1;
    }
    out
}

fn cstr16_len(buf: &[u16]) -> usize {
    buf.iter().position(|&c| c == 0).unwrap_or(buf.len())
}

fn eq_ignore_ascii_case_u16(a: &[u16], b: &[u16]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(&x, &y)| {
        let lx = if x <= 0x7F { (x as u8).to_ascii_lowercase() as u16 } else { x };
        let ly = if y <= 0x7F { (y as u8).to_ascii_lowercase() as u16 } else { y };
        lx == ly
    })
}

fn u16_slice_to_utf8(src: &[u16], buf: &mut [u8]) -> usize {
    if src.is_empty() || buf.is_empty() {
        return 0;
    }
    let n = unsafe {
        WideCharToMultiByte(
            65001,
            0,
            src.as_ptr(),
            src.len() as i32,
            buf.as_mut_ptr(),
            buf.len() as i32,
            null(),
            null_mut(),
        )
    };
    if n > 0 { n as usize } else { 0 }
}

unsafe fn log_utf8(msg: &str) {
    if !LOG_ENABLED || LOG_PATH[0] == 0 {
        return;
    }
    let f = CreateFileW(
        LOG_PATH.as_ptr(),
        FILE_APPEND_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        null(),
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        0,
    );
    if f == INVALID_HANDLE_VALUE || f == 0 {
        return;
    }
    let mut st = SYSTEMTIME::default();
    GetLocalTime(&mut st);
    let line = format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}] {}\r\n",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, msg
    );
    let mut wrote = 0u32;
    WriteFile(f, line.as_ptr(), line.len() as u32, &mut wrote, null_mut());
    CloseHandle(f);
}

pub fn strip_utf8_bom_slice(data: &[u8]) -> Option<&[u8]> {
    if data.len() >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF {
        Some(&data[3..])
    } else {
        None
    }
}

pub fn parse_targets_list(raw: &[u16], out: &mut [[u16; 64]; 8]) -> usize {
    let len = cstr16_len(raw);
    let mut count = 0usize;
    for part in raw[..len].split(|&c| c == b';' as u16 || c == b',' as u16) {
        if count >= 8 {
            break;
        }
        let mut s = 0usize;
        let mut e = part.len();
        while s < e && part[s] == b' ' as u16 {
            s += 1;
        }
        while e > s && part[e - 1] == b' ' as u16 {
            e -= 1;
        }
        if e > s {
            let n = (e - s).min(63);
            out[count] = [0; 64];
            out[count][..n].copy_from_slice(&part[s..s + n]);
            count += 1;
        }
    }
    count
}

unsafe fn build_path(dir: &[u16], dir_len: usize, name: &[u16], out: &mut [u16; MAX_PATH]) {
    *out = [0; MAX_PATH];
    let copy_dir = dir_len.min(MAX_PATH - 1);
    out[..copy_dir].copy_from_slice(&dir[..copy_dir]);
    let mut pos = copy_dir;
    if pos + 1 < MAX_PATH {
        out[pos] = b'\\' as u16;
        pos += 1;
    }
    let name_len = cstr16_len(name).min(MAX_PATH - 1 - pos);
    out[pos..pos + name_len].copy_from_slice(&name[..name_len]);
}

unsafe fn normalize_ini(ini_path: *const u16) {
    let f = CreateFileW(
        ini_path,
        GENERIC_READ | GENERIC_WRITE,
        FILE_SHARE_READ,
        null(),
        OPEN_EXISTING,
        0,
        0,
    );
    if f == INVALID_HANDLE_VALUE || f == 0 {
        return;
    }
    let mut head = [0u8; 3];
    let mut read = 0u32;
    if ReadFile(f, head.as_mut_ptr(), 3, &mut read, null_mut()) != 0
        && read == 3
        && head == [0xEF, 0xBB, 0xBF]
    {
        let mut size = 0i64;
        if GetFileSizeEx(f, &mut size) != 0 && (3..=1024 * 1024).contains(&size) {
            let rest = (size - 3) as usize;
            let mut buf = vec![0u8; rest.max(1)];
            let mut got = 0u32;
            SetFilePointer(f, 3, null_mut(), FILE_BEGIN);
            if rest == 0
                || (ReadFile(f, buf.as_mut_ptr(), rest as u32, &mut got, null_mut()) != 0
                    && got as usize == rest)
            {
                SetFilePointer(f, 0, null_mut(), FILE_BEGIN);
                let mut wrote = 0u32;
                if rest == 0
                    || (WriteFile(f, buf.as_ptr(), got, &mut wrote, null_mut()) != 0
                        && wrote == got)
                {
                    SetFilePointer(f, got as i32, null_mut(), FILE_BEGIN);
                    SetEndOfFile(f);
                }
            }
        }
    }
    CloseHandle(f);
}

unsafe fn open_shared() {
    let mut created_empty = false;
    let mut h = OpenFileMappingW(FILE_MAP_READ_WRITE, 0, PAD_SHM_NAME_UTF16.as_ptr());
    if h == 0 {
        h = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            null(),
            PAGE_READWRITE,
            0,
            std::mem::size_of::<PadSharedV1>() as u32,
            PAD_SHM_NAME_UTF16.as_ptr(),
        );
        created_empty = h != 0;
    }
    if h != 0 {
        let p = MapViewOfFile(h, FILE_MAP_READ_WRITE, 0, 0, std::mem::size_of::<PadSharedV1>());
        if !p.is_null() {
            SHM_HANDLE.store(h, Ordering::Release);
            SHM_PTR.store(p as *mut PadSharedV1, Ordering::Release);
            if created_empty {
                log_utf8("共享内存不存在，已自建空映射（Worker 未启动）");
            }
        } else {
            CloseHandle(h);
        }
    }
}

// Preserve the existing proxy's reversible entry lifecycle. Only modify exactly
// the bytes just inspected, and only at an aligned address. External changes
// are never overwritten on restoration.
unsafe fn replace_entry(at: *mut u8, expected: u64, desired: u64) -> bool {
    if (at as usize) & 7 != 0 { return false; }
    let mut protect = 0u32;
    if VirtualProtect(at.cast(), 8, PAGE_EXECUTE_READWRITE, &mut protect) == 0 {
        return false;
    }
    let slot = &*at.cast::<AtomicU64>();
    let ok = slot.compare_exchange(expected, desired, Ordering::AcqRel, Ordering::Acquire).is_ok();
    let mut ignored = 0u32;
    VirtualProtect(at.cast(), 8, protect, &mut ignored);
    if ok { FlushInstructionCache(GetCurrentProcess(), at.cast(), 8); }
    ok
}

unsafe extern "system" fn filter_get_state_hook(idx: u32, st: *mut XINPUT_STATE) -> u32 {
    filter_get_state(idx, st, false)
}

fn entry_target(entry: usize, bytes: u64) -> Option<usize> {
    let b = bytes.to_le_bytes();
    if b[0] != 0xE9 { return None; }
    let delta = i32::from_le_bytes(b[1..5].try_into().unwrap());
    entry.checked_add(5)?.checked_add_signed(delta as isize)
}

fn replacement_entry(entry: usize, target: usize, current: u64) -> Option<u64> {
    let end = entry.checked_add(5)?;
    let delta = i32::try_from((target as i128) - (end as i128)).ok()?;
    let mut b = current.to_le_bytes();
    b[0] = 0xE9;
    b[1..5].copy_from_slice(&delta.to_le_bytes());
    Some(u64::from_le_bytes(b))
}

unsafe fn bot_is_active_now() -> bool {
    if !PROXY_ENABLED || !WHITELISTED || USER_ENABLED.load(Ordering::Acquire) == 0 {
        return false;
    }
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    read_snapshot(&mut snap) && snap.flags & PAD_FLAG_PANIC == 0
        && validate_snapshot(&snap, GetTickCount64(), HEARTBEAT_TIMEOUT)
}

unsafe extern "system" fn hook_watchdog(_unused: *mut c_void) -> u32 {
    let entry = XInputGetState as *mut u8;
    if entry as usize & 7 != 0 {
        log_utf8("代理入口未满足原子写对齐要求，禁用可选入口同步");
        return 0;
    }
    let target = filter_get_state_hook as *const c_void as usize;
    let mut owned: Option<(u64, u64)> = None;
    while WATCHDOG_STOP.load(Ordering::Acquire) == 0 {
        Sleep(250);
        if WATCHDOG_STOP.load(Ordering::Acquire) != 0 { break; }
        if INIT_STATE.load(Ordering::Acquire) != 2 { continue; }
        let current = (&*entry.cast::<AtomicU64>()).load(Ordering::Acquire);
        if bot_is_active_now() {
            if let Some(previous) = entry_target(entry as usize, current) {
                if previous != target {
                    if let Some(desired) = replacement_entry(entry as usize, target, current) {
                        if replace_entry(entry, current, desired) {
                            owned = Some((current, desired));
                        }
                    }
                }
            }
        } else if let Some((original, ours)) = owned {
            if current != ours {
                owned = None; // changed externally; never restore over it
            } else if replace_entry(entry, ours, original) {
                owned = None;
            }
        }
    }
    0
}

#[inline]
unsafe fn init_once() {
    // Avoid a locked read-modify-write on every call once initialization completed.
    if INIT_STATE.load(Ordering::Acquire) == 2 { return; }
    init_slow();
}

#[cold]
#[inline(never)]
unsafe fn init_slow() {
    if INIT_STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        while INIT_STATE.load(Ordering::Acquire) != 2 {
            Sleep(1);
        }
        return;
    }

    let mut self_mod: *mut c_void = null_mut();
    GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        init_once as *const c_void,
        &mut self_mod,
    );
    SELF_MODULE.store(self_mod, Ordering::Release);

    let ntdll = wide_lit::<16>(b"ntdll.dll");
    let h_nt = GetModuleHandleW(ntdll.as_ptr());
    if !h_nt.is_null() {
        let proc = GetProcAddress(h_nt, b"RtlCaptureStackBackTrace\0".as_ptr());
        if !proc.is_null() {
            CAPTURE_FN = Some(std::mem::transmute::<*mut c_void, PfnRtlCapture>(proc));
        }
    }

    let mut self_path = [0u16; MAX_PATH];
    GetModuleFileNameW(self_mod, self_path.as_mut_ptr(), MAX_PATH as u32);
    let self_len = cstr16_len(&self_path);
    let slash_pos = self_path[..self_len].iter().rposition(|&c| c == b'\\' as u16).unwrap_or(0);
    DLL_DIR[..slash_pos].copy_from_slice(&self_path[..slash_pos]);
    DLL_DIR_LEN = slash_pos;
    let self_name = if slash_pos > 0 && slash_pos + 1 < self_len {
        &self_path[slash_pos + 1..self_len]
    } else {
        &wide_lit::<16>(b"xinput1_3.dll")[..13]
    };

    let ini_name = wide_lit::<20>(b"xinput_proxy.ini");
    let log_name = wide_lit::<20>(b"xinput_proxy.log");
    build_path(&DLL_DIR, DLL_DIR_LEN, &ini_name, &mut INI_PATH);
    build_path(&DLL_DIR, DLL_DIR_LEN, &log_name, &mut LOG_PATH);
    normalize_ini(INI_PATH.as_ptr());

    let sec = wide_lit::<8>(b"proxy");
    let k_tp = wide_lit::<16>(b"TargetProcess");
    let def_tp = wide_lit::<16>(b"eFootball.exe");
    let mut tmp = [0u16; 512];
    GetPrivateProfileStringW(sec.as_ptr(), k_tp.as_ptr(), def_tp.as_ptr(), tmp.as_mut_ptr(), 512, INI_PATH.as_ptr());
    TARGET_COUNT = parse_targets_list(&tmp, &mut TARGETS);

    let k_id = wide_lit::<12>(b"TargetId");
    let k_log = wide_lit::<8>(b"Log");
    let k_en = wide_lit::<8>(b"Enable");
    let k_ch = wide_lit::<16>(b"CounterHook");
    let k_cs = wide_lit::<16>(b"CallerScope");
    let k_hb = wide_lit::<24>(b"HeartbeatTimeoutMs");
    let k_sn = wide_lit::<16>(b"SharedName");

    let target_id = GetPrivateProfileIntW(sec.as_ptr(), k_id.as_ptr(), 1, INI_PATH.as_ptr());
    LOG_ENABLED = GetPrivateProfileIntW(sec.as_ptr(), k_log.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    PROXY_ENABLED = GetPrivateProfileIntW(sec.as_ptr(), k_en.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    COUNTER_HOOK = GetPrivateProfileIntW(sec.as_ptr(), k_ch.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    CALLER_SCOPE = GetPrivateProfileIntW(sec.as_ptr(), k_cs.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    HEARTBEAT_TIMEOUT = normalize_timeout(GetPrivateProfileIntW(sec.as_ptr(), k_hb.as_ptr(), PAD_HEARTBEAT_TIMEOUT_MS as i32, INI_PATH.as_ptr()) as i32);

    if target_id != 1 {
        log_utf8(&format!("xinput_proxy.ini 的 TargetId={} 已废弃，已按 TargetId=1 处理", target_id));
    }

    let mut ini_shm = [0u16; 256];
    GetPrivateProfileStringW(sec.as_ptr(), k_sn.as_ptr(), PAD_SHM_NAME_UTF16.as_ptr(), ini_shm.as_mut_ptr(), 256, INI_PATH.as_ptr());
    let ini_shm_len = cstr16_len(&ini_shm);
    if ini_shm_len > 0 && !eq_ignore_ascii_case_u16(&ini_shm[..ini_shm_len], &PAD_SHM_NAME_UTF16[..PAD_SHM_NAME_UTF16.len() - 1]) {
        let mut u8buf = [0u8; 512];
        let n = u16_slice_to_utf8(&ini_shm[..ini_shm_len], &mut u8buf);
        let s = std::str::from_utf8(&u8buf[..n]).unwrap_or("");
        log_utf8(&format!("ini 里的 SharedName={} 与内置名不一致，已忽略并按内置名连接", s));
    }

    let mut exe_path = [0u16; MAX_PATH];
    GetModuleFileNameW(null_mut(), exe_path.as_mut_ptr(), MAX_PATH as u32);
    let exe_len = cstr16_len(&exe_path);
    let exe_base = exe_path[..exe_len]
        .iter()
        .rposition(|&c| c == b'\\' as u16)
        .map(|p| &exe_path[p + 1..exe_len])
        .unwrap_or(&exe_path[..exe_len]);
    for i in 0..TARGET_COUNT {
        let tlen = cstr16_len(&TARGETS[i]);
        if eq_ignore_ascii_case_u16(exe_base, &TARGETS[i][..tlen]) {
            WHITELISTED = true;
            break;
        }
    }

    let mut sys = [0u16; MAX_PATH];
    let sys_len = GetSystemDirectoryW(sys.as_mut_ptr(), MAX_PATH as u32) as usize;
    let mut real_path = [0u16; MAX_PATH];
    let mut real = null_mut();
    let x14 = wide_lit::<16>(b"xinput1_4.dll");
    let x13 = wide_lit::<16>(b"xinput1_3.dll");
    let x91 = wide_lit::<16>(b"xinput9_1_0.dll");
    let candidates = [self_name, &x14[..cstr16_len(&x14)], &x13[..cstr16_len(&x13)], &x91[..cstr16_len(&x91)]];
    if sys_len > 0 && sys_len < MAX_PATH {
        for (i, candidate) in candidates.iter().enumerate() {
            if candidates[..i].iter().any(|prior| eq_ignore_ascii_case_u16(prior, candidate)) {
                continue;
            }
            build_path(&sys, sys_len, candidate, &mut real_path);
            real = LoadLibraryExW(real_path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
            if real.is_null() {
                real = LoadLibraryExW(real_path.as_ptr(), null_mut(), 0);
            }
            if !real.is_null() { break; }
        }
    }
    if !real.is_null() {
        macro_rules! load_proc {
            ($slot:ident, $name:expr, $ty:ty) => {
                let p = GetProcAddress(real, $name);
                if !p.is_null() {
                    $slot = Some(std::mem::transmute::<*mut c_void, $ty>(p));
                }
            };
        }
        load_proc!(REAL_GET_STATE, b"XInputGetState\0".as_ptr(), PfnGetState);
        load_proc!(REAL_GET_STATE_EX, 100usize as *const u8, PfnGetState);
        load_proc!(REAL_SET_STATE, b"XInputSetState\0".as_ptr(), PfnSetState);
        load_proc!(REAL_GET_CAPS, b"XInputGetCapabilities\0".as_ptr(), PfnGetCaps);
        load_proc!(REAL_ENABLE, b"XInputEnable\0".as_ptr(), PfnEnable);
        load_proc!(REAL_GET_BATTERY, b"XInputGetBatteryInformation\0".as_ptr(), PfnGetBattery);
        load_proc!(REAL_GET_KEYSTROKE, b"XInputGetKeystroke\0".as_ptr(), PfnGetKeystroke);
        load_proc!(REAL_GET_GUIDS, b"XInputGetDSoundAudioDeviceGuids\0".as_ptr(), PfnGetGuids);
        load_proc!(REAL_GET_AUDIO_IDS, b"XInputGetAudioDeviceIds\0".as_ptr(), PfnGetAudioIds);
    }

    if PROXY_ENABLED {
        open_shared();
    }

    let mut name_buf = [0u8; 64];
    let nlen = u16_slice_to_utf8(self_name, &mut name_buf);
    // Diagnostic only. Never infer a source from the fallback library name.
    let slot = match &name_buf[..nlen] {
        n if n.eq_ignore_ascii_case(b"xinput1_3.dll") => 5,
        n if n.eq_ignore_ascii_case(b"xinput1_4.dll") => 6,
        _ => 0,
    };
    READ_SLOT.store(slot, Ordering::Relaxed);
    let self_name_str = std::str::from_utf8(&name_buf[..nlen]).unwrap_or("xinput1_3.dll");
    log_utf8(&format!(
        "Rust 代理({}/EFOOTBALL_BOT_PROXY_V2/EFOOTBALL_BOT_PROXY_RUST_V2)已加载：Enable={} 白名单={} 心跳超时={}ms 共享内存={:p} 真身={:p}",
        self_name_str,
        PROXY_ENABLED as u8,
        WHITELISTED as u8,
        HEARTBEAT_TIMEOUT,
        SHM_PTR.load(Ordering::Acquire),
        real
    ));

    // A live watchdog must never execute from an unloaded DLL. Pin only the
    // enabled target process; if pinning fails, leave the optional watchdog off.
    if PROXY_ENABLED && WHITELISTED {
        let mut pinned = null_mut();
        let pin_ok = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            init_once as *const c_void, &mut pinned,
        ) != 0;
        if COUNTER_HOOK && pin_ok {
            let th = CreateThread(null(), 0, hook_watchdog, null_mut(), 0, null_mut());
            if th != 0 {
                WATCHDOG_THREAD.store(th, Ordering::Release);
            }
        }
    }

    INIT_STATE.store(2, Ordering::Release);
}

// A thread can call from both the game and the overlay. A cached verdict
// based only on thread and time leaks or suppresses input for the other caller.
// Keep the v4.5.0 per-call scope check until a caller-keyed optimization is proven.
unsafe fn caller_is_game_module() -> bool {
    if !CALLER_SCOPE {
        return true;
    }
    if DLL_DIR_LEN == 0 { return false; }
    let Some(capture) = CAPTURE_FN else {
        return true;
    };
    let mut frames: [*mut c_void; 16] = [null_mut(); 16];
    let n = capture(1, 16, frames.as_mut_ptr(), null_mut());
    for i in 0..(n as usize) {
        let mut m: *mut c_void = null_mut();
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            frames[i],
            &mut m,
        ) == 0
            || m.is_null()
        {
            continue;
        }
        if m == SELF_MODULE.load(Ordering::Acquire) {
            continue;
        }
        let mut path = [0u16; MAX_PATH];
        let plen = GetModuleFileNameW(m, path.as_mut_ptr(), MAX_PATH as u32) as usize;
        if plen == 0 || plen >= MAX_PATH || plen < DLL_DIR_LEN {
            return false;
        }
        let inside = eq_ignore_ascii_case_u16(&path[..DLL_DIR_LEN], &DLL_DIR[..DLL_DIR_LEN])
            && (plen == DLL_DIR_LEN || path[DLL_DIR_LEN] == b'\\' as u16);
        if !inside {
            let now = GetTickCount64();
            let prev = LAST_SCOPE_LOG.load(Ordering::Relaxed);
            if now.saturating_sub(prev) > 5000
                && LAST_SCOPE_LOG.compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed).is_ok()
            {
                let mut u8buf = [0u8; 512];
                let n = u16_slice_to_utf8(&path[..plen], &mut u8buf);
                let s = std::str::from_utf8(&u8buf[..n]).unwrap_or("");
                log_utf8(&format!("非游戏模块的 XInput 调用已透传（不喂合成状态）：{}", s));
            }
        }
        return inside;
    }
    false
}

fn normalize_timeout(raw: i32) -> u64 {
    if raw <= 0 { PAD_HEARTBEAT_TIMEOUT_MS }
    else { (raw as u64).clamp(PAD_HEARTBEAT_TIMEOUT_MIN_MS, PAD_HEARTBEAT_TIMEOUT_MAX_MS) }
}

pub fn validate_snapshot(snap: &PadSharedV1, now_ms: u64, timeout_ms: u64) -> bool {
    if snap.magic != PAD_SHM_MAGIC || snap.version != PAD_SHM_VERSION
        || snap.struct_size != std::mem::size_of::<PadSharedV1>() as u32 {
        return false;
    }
    if (snap.flags & PAD_FLAG_ACTIVE) == 0 {
        return false;
    }
    if (snap.target_mask & PAD_TARGET_GLOBAL) == 0 {
        return false;
    }
    if snap.heartbeat_ms <= 0 {
        return false;
    }
    let hb = snap.heartbeat_ms as u64;
    if hb > now_ms || now_ms - hb > timeout_ms {
        return false;
    }
    true
}

/// 从未对齐 packed 共享内存读取 seqlock 快照（零未对齐原子/易失 UB）。
pub unsafe fn read_packed_seqlock(shm: *const PadSharedV1, out: &mut PadSharedV1) -> bool {
    if shm.is_null() { return false; }
    let base = shm.cast::<u8>();
    let read_seq = || {
        if base as usize & 3 == 0 {
            let low = std::ptr::read_volatile(base.add(12).cast::<u32>());
            let high = std::ptr::read_volatile(base.add(16).cast::<u32>());
            ((high as u64) << 32 | low as u64) as i64
        } else {
            let mut bytes = [0u8; 8];
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = std::ptr::read_volatile(base.add(12 + i));
            }
            i64::from_le_bytes(bytes)
        }
    };
    for _ in 0..8 {
        let s1 = read_seq();
        if s1 & 1 != 0 { std::hint::spin_loop(); continue; }
        fence(Ordering::Acquire);
        let mut raw = [0u8; std::mem::size_of::<PadSharedV1>()];
        // Only read the producer-owned prefix; the other half is independently
        // updated by one or both DLLs and is not part of the seqlock snapshot.
        if base as usize & 3 == 0 {
            for i in 0..PRODUCER_BYTES / 4 {
                let word = std::ptr::read_volatile(base.cast::<u32>().add(i));
                raw[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
        } else {
            for (i, b) in raw[..PRODUCER_BYTES].iter_mut().enumerate() {
                *b = std::ptr::read_volatile(base.add(i));
            }
        }
        fence(Ordering::Acquire);
        if read_seq() == s1 {
            *out = std::ptr::read_unaligned(raw.as_ptr().cast::<PadSharedV1>());
            if out.seq == s1 { return true; }
        }
        std::hint::spin_loop();
    }
    false
}

unsafe fn read_snapshot(out: &mut PadSharedV1) -> bool {
    let mut shm = SHM_PTR.load(Ordering::Acquire);
    if shm.is_null() {
        let now = GetTickCount64();
        let last = LAST_SHM_RETRY.load(Ordering::Relaxed);
        if now.saturating_sub(last) > 1000
            && SHM_RETRY_BUSY.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok()
        {
            LAST_SHM_RETRY.store(now, Ordering::Relaxed);
            open_shared();
            SHM_RETRY_BUSY.store(0, Ordering::Release);
        }
        shm = SHM_PTR.load(Ordering::Acquire);
        if shm.is_null() {
            return false;
        }
    }
    read_packed_seqlock(shm, out)
}

unsafe fn bot_owns(idx: u32, snap: &mut PadSharedV1) -> bool {
    if !PROXY_ENABLED || !WHITELISTED || idx != 0 {
        return false;
    }
    if USER_ENABLED.load(Ordering::Acquire) == 0 {
        return false;
    }
    if !read_snapshot(snap) {
        return false;
    }
    validate_snapshot(snap, GetTickCount64(), HEARTBEAT_TIMEOUT) && caller_is_game_module()
}

#[derive(Clone, Copy)]
enum ProxyCall { State, Query, Vibration }

// ABI v1 reserves [1..4] for the distinct counters and last served sequence.
// A query or vibration is not evidence that the game consumed an input state.
#[inline]
unsafe fn note_proxy_use(kind: ProxyCall, seq: i64) {
    let shm = SHM_PTR.load(Ordering::Acquire);
    if shm.is_null() { return; }
    let pid = std::ptr::addr_of_mut!((*shm).proxy_pid) as *const AtomicU32;
    let flags = std::ptr::addr_of_mut!((*shm).proxy_flags) as *const AtomicU32;
    let calls = std::ptr::addr_of_mut!((*shm).proxy_calls) as *const AtomicI32;
    let reserved = std::ptr::addr_of_mut!((*shm).reserved).cast::<AtomicU32>();
    let process = GetCurrentProcessId();
    if (*pid).load(Ordering::Relaxed) != process {
        (*pid).store(process, Ordering::Relaxed);
    }
    // The flag is sticky until the host clears the mapping. Avoid a locked
    // write on every poll, but preserve other bits and reassert after reset.
    if (*flags).load(Ordering::Relaxed) & 1 == 0 {
        (*flags).fetch_or(1, Ordering::Relaxed);
    }
    match kind {
        ProxyCall::State => {
            let slot = READ_SLOT.load(Ordering::Relaxed);
            if slot != 0 && (*reserved.add(slot as usize)).load(Ordering::Relaxed) != seq as u32 {
                (*reserved.add(slot as usize)).store(seq as u32, Ordering::Relaxed);
            }
            let previous_reads = (*calls).fetch_add(1, Ordering::Relaxed);
            (*reserved.add(1)).fetch_add(1, Ordering::Relaxed);
            (*reserved.add(4)).store(seq as u32, Ordering::Release);
            // Sample the first read and every eighth read thereafter. Producer
            // sequence numbers can skip multiples of eight or stay unchanged.
            if previous_reads & 7 == 0 {
                let seen = std::ptr::addr_of_mut!((*shm).proxy_seen_ms).cast::<AtomicU32>();
                let now = GetTickCount64();
                (*seen.add(1)).store((now >> 32) as u32, Ordering::Relaxed);
                (*seen).store(now as u32, Ordering::Release);
            }
        }
        ProxyCall::Query => { (*reserved.add(2)).fetch_add(1, Ordering::Relaxed); }
        ProxyCall::Vibration => { (*reserved.add(3)).fetch_add(1, Ordering::Relaxed); }
    }
}

#[inline]
unsafe fn filter_get_state(idx: u32, st: *mut XINPUT_STATE, is_ex: bool) -> u32 {
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if !st.is_null() && bot_owns(idx, &mut snap) {
        let pad = if snap.flags & PAD_FLAG_PANIC != 0 {
            XINPUT_GAMEPAD::default()
        } else {
            XINPUT_GAMEPAD {
                wButtons: snap.buttons,
                bLeftTrigger: snap.left_trigger,
                bRightTrigger: snap.right_trigger,
                sThumbLX: snap.thumb_lx,
                sThumbLY: snap.thumb_ly,
                sThumbRX: snap.thumb_rx,
                sThumbRY: snap.thumb_ry,
            }
        };
        *st = XINPUT_STATE {
            dwPacketNumber: VIRTUAL_PACKET.lock().unwrap_or_else(|e| e.into_inner()).update(pad),
            Gamepad: pad,
        };
        note_proxy_use(ProxyCall::State, snap.seq);
        return ERROR_SUCCESS;
    }
    if is_ex {
        if let Some(f) = REAL_GET_STATE_EX {
            return f(idx, st);
        }
    }
    match REAL_GET_STATE {
        Some(f) => f(idx, st),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn ProxyOrdinal1() {}

#[no_mangle]
pub unsafe extern "system" fn XInputGetState(idx: u32, st: *mut XINPUT_STATE) -> u32 {
    init_once();
    filter_get_state(idx, st, false)
}

#[no_mangle]
unsafe extern "system" fn XInputGetStateEx(idx: u32, st: *mut XINPUT_STATE) -> u32 {
    init_once();
    filter_get_state(idx, st, true)
}

#[no_mangle]
unsafe extern "system" fn XInputSetState(idx: u32, vib: *mut XINPUT_VIBRATION) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        note_proxy_use(ProxyCall::Vibration, snap.seq);
        return ERROR_SUCCESS;
    }
    match REAL_SET_STATE {
        Some(f) => f(idx, vib),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputGetCapabilities(idx: u32, flags: u32, caps: *mut XINPUT_CAPABILITIES) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if !caps.is_null() && bot_owns(idx, &mut snap) {
        *caps = XINPUT_CAPABILITIES {
            Type: XINPUT_DEVTYPE_GAMEPAD,
            SubType: XINPUT_DEVSUBTYPE_GAMEPAD,
            Flags: 0,
            Gamepad: XINPUT_GAMEPAD {
                wButtons: 0xF3FF,
                bLeftTrigger: 0xFF,
                bRightTrigger: 0xFF,
                sThumbLX: -64,
                sThumbLY: -64,
                sThumbRX: -64,
                sThumbRY: -64,
            },
            Vibration: XINPUT_VIBRATION {
                wLeftMotorSpeed: 0xFF,
                wRightMotorSpeed: 0xFF,
            },
        };
        note_proxy_use(ProxyCall::Query, snap.seq);
        return ERROR_SUCCESS;
    }
    match REAL_GET_CAPS {
        Some(f) => f(idx, flags, caps),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputEnable(enable: i32) {
    init_once();
    USER_ENABLED.store(if enable != 0 { 1 } else { 0 }, Ordering::Release);
    if let Some(f) = REAL_ENABLE {
        f(enable);
    }
}

#[no_mangle]
unsafe extern "system" fn XInputGetBatteryInformation(idx: u32, dev_type: u8, b: *mut XINPUT_BATTERY_INFORMATION) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if !b.is_null() && bot_owns(idx, &mut snap) {
        (*b).BatteryType = BATTERY_TYPE_WIRED;
        (*b).BatteryLevel = BATTERY_LEVEL_FULL;
        note_proxy_use(ProxyCall::Query, snap.seq);
        return ERROR_SUCCESS;
    }
    match REAL_GET_BATTERY {
        Some(f) => f(idx, dev_type, b),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputGetKeystroke(idx: u32, reserved: u32, ks: *mut XINPUT_KEYSTROKE) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        note_proxy_use(ProxyCall::Query, snap.seq);
        return XI_ERROR_EMPTY;
    }
    match REAL_GET_KEYSTROKE {
        Some(f) => f(idx, reserved, ks),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputGetDSoundAudioDeviceGuids(idx: u32, render: *mut GUID, capture: *mut GUID) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        if !render.is_null() {
            *render = GUID::default();
        }
        if !capture.is_null() {
            *capture = GUID::default();
        }
        return ERROR_SUCCESS;
    }
    match REAL_GET_GUIDS {
        Some(f) => f(idx, render, capture),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputGetAudioDeviceIds(
    idx: u32,
    render: *mut u16,
    render_count: *mut u32,
    capture: *mut u16,
    capture_count: *mut u32,
) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        if !render.is_null() && !render_count.is_null() {
            *render_count = 0;
        }
        if !capture.is_null() && !capture_count.is_null() {
            *capture_count = 0;
        }
        note_proxy_use(ProxyCall::Query, snap.seq);
        return ERROR_SUCCESS;
    }
    match REAL_GET_AUDIO_IDS {
        Some(f) => f(idx, render, render_count, capture, capture_count),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
unsafe extern "system" fn XInputWaitForGuideButton(_idx: u32, _flags: u32, _p: *mut c_void) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
unsafe extern "system" fn XInputCancelGuideButtonWait(_idx: u32) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
unsafe extern "system" fn XInputPowerOffController(_idx: u32) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
unsafe extern "system" fn DllMain(inst: *mut c_void, reason: u32, reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        DisableThreadLibraryCalls(inst);
    } else if reason == DLL_PROCESS_DETACH {
        WATCHDOG_STOP.store(1, Ordering::Release);
        let th = WATCHDOG_THREAD.swap(0, Ordering::AcqRel);
        if th != 0 {
            CloseHandle(th);
        }
        if reserved.is_null() {
            let ptr = SHM_PTR.swap(null_mut(), Ordering::AcqRel);
            if !ptr.is_null() {
                UnmapViewOfFile(ptr as *const c_void);
            }
            let h = SHM_HANDLE.swap(0, Ordering::AcqRel);
            if h != 0 {
                CloseHandle(h);
            }
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn virtual_packet_changes_only_for_the_complete_state_and_wraps() {
        let mut seq = VirtualPacket::new();
        let neutral = XINPUT_GAMEPAD::default();
        assert_eq!(seq.update(neutral), 1);
        assert_eq!(seq.update(neutral), 1);
        for (i, pad) in [
            XINPUT_GAMEPAD { wButtons: 0x1000, ..neutral },
            XINPUT_GAMEPAD { bLeftTrigger: 1, ..neutral },
            XINPUT_GAMEPAD { bRightTrigger: 1, ..neutral },
            XINPUT_GAMEPAD { sThumbLX: 1, ..neutral },
            XINPUT_GAMEPAD { sThumbLY: -1, ..neutral },
            XINPUT_GAMEPAD { sThumbRX: 1, ..neutral },
            XINPUT_GAMEPAD { sThumbRY: -1, ..neutral },
            neutral,
        ].into_iter().enumerate() {
            let expected = i as u32 + 2;
            assert_eq!(seq.update(pad), expected);
            assert_eq!(seq.update(pad), expected);
        }
        seq.number = u32::MAX;
        assert_eq!(seq.update(neutral), u32::MAX);
        assert_eq!(seq.update(XINPUT_GAMEPAD { wButtons: 0x1000, ..neutral }), 0);
        assert_eq!(seq.update(XINPUT_GAMEPAD { wButtons: 0x1000, ..neutral }), 0);
    }

    #[test]
    fn concurrent_identical_virtual_polls_share_one_packet() {
        let stream = Mutex::new(VirtualPacket::new());
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let stream = &stream;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..128 {
                        let mut guard = stream.lock().unwrap();
                        assert_eq!(guard.update(XINPUT_GAMEPAD::default()), 1);
                    }
                });
            }
        });
    }

    #[test]
    fn pad_shared_v1_layout_matches_c_abi() {
        assert_eq!(std::mem::size_of::<PadSharedV1>(), 104);
        assert_eq!(offset_of!(PadSharedV1, seq), 12);
        assert_eq!(offset_of!(PadSharedV1, heartbeat_ms), 20);
        assert_eq!(offset_of!(PadSharedV1, buttons), 40);
        assert_eq!(offset_of!(PadSharedV1, proxy_seen_ms), 52);
        assert_eq!(offset_of!(PadSharedV1, reserved), 72);
        assert_eq!(&OWN_DLL_MARKER[..16], b"xinput_proxy.ini");
    }

    #[test]
    fn snapshots_do_not_copy_consumer_telemetry() {
        for start in 0..8 {
            let mut bytes = [0u8; 112];
            let data = &mut bytes[start..start+104];
            data[12..20].copy_from_slice(&42i64.to_le_bytes());
            data[40..42].copy_from_slice(&0x2000u16.to_le_bytes());
            data[52..].fill(0xff);
            unsafe {
                let mut out = std::mem::zeroed::<PadSharedV1>();
                assert!(read_packed_seqlock(data.as_ptr().cast(), &mut out));
                assert_eq!({out.buttons}, 0x2000);
                assert_eq!({out.proxy_seen_ms}, 0);
                assert_eq!({out.proxy_calls}, 0);
                data[12] = 43;
                assert!(!read_packed_seqlock(data.as_ptr().cast(), &mut out));
            }
        }
    }

    #[test]
    fn unaligned_seqlock_read_and_validate() {
        let mut src = unsafe { std::mem::zeroed::<PadSharedV1>() };
        src.magic = PAD_SHM_MAGIC;
        src.version = PAD_SHM_VERSION;
        src.struct_size = 104;
        src.seq = 4;
        src.flags = PAD_FLAG_ACTIVE;
        src.target_mask = PAD_TARGET_GLOBAL;
        src.heartbeat_ms = 5000;
        src.buttons = 0x1000;

        let mut out = unsafe { std::mem::zeroed::<PadSharedV1>() };
        assert!(unsafe { read_packed_seqlock(&src as *const PadSharedV1, &mut out) });
        let btn = out.buttons;
        assert_eq!(btn, 0x1000);
        assert!(validate_snapshot(&out, 5500, 1500));
        assert!(!validate_snapshot(&out, 7000, 1500));

        src.seq = 5; // odd seq -> writer in progress
        assert!(!unsafe { read_packed_seqlock(&src as *const PadSharedV1, &mut out) });
    }

    #[test]
    fn rejected_future_and_incompatible_snapshots_and_clamped_timeout() {
        let mut snap: PadSharedV1 = unsafe { std::mem::zeroed() };
        snap.magic = PAD_SHM_MAGIC;
        snap.version = PAD_SHM_VERSION;
        snap.struct_size = 104;
        snap.flags = PAD_FLAG_ACTIVE;
        snap.target_mask = PAD_TARGET_GLOBAL;
        snap.heartbeat_ms = 5000;
        assert!(!validate_snapshot(&snap, 4999, 1500));
        assert!(validate_snapshot(&snap, 6500, 1500));
        assert!(!validate_snapshot(&snap, 6501, 1500));
        snap.struct_size = 103;
        assert!(!validate_snapshot(&snap, 5000, 1500));
        assert_eq!(normalize_timeout(-1), 1500);
        assert_eq!(normalize_timeout(1), 250);
        assert_eq!(normalize_timeout(1500), 1500);
        assert_eq!(normalize_timeout(10001), 10000);
    }

    #[test]
    fn entry_encoding_preserves_tail_and_rejects_unreachable_target() {
        let original = u64::from_le_bytes([0xE9, 0, 0, 0, 0, 0x90, 0xCC, 0xCC]);
        let at = 0x2000usize;
        for target in [0x1100usize, 0x3000] {
            let next = replacement_entry(at, target, original).unwrap();
            assert_eq!(entry_target(at, next), Some(target));
            assert_eq!(&next.to_le_bytes()[5..], &original.to_le_bytes()[5..]);
        }
        assert!(entry_target(at, 0).is_none());
        assert!(replacement_entry(at, usize::MAX, original).is_none());
    }

    #[test]
    fn parse_targets_and_bom_strip() {
        assert_eq!(strip_utf8_bom_slice(&[0xEF, 0xBB, 0xBF, b'a']), Some(&b"a"[..]));
        assert_eq!(strip_utf8_bom_slice(b"[proxy]"), None);

        let raw = wide_lit::<64>(b" eFootball.exe ; game.exe , ");
        let mut out = [[0u16; 64]; 8];
        let count = parse_targets_list(&raw, &mut out);
        assert_eq!(count, 2);
        assert!(eq_ignore_ascii_case_u16(&out[0][..13], &wide_lit::<16>(b"efootball.exe")[..13]));
    }
}
