//! `xinput_proxy` — Rust 版虚拟手柄「进程内代理」DLL（兼容 `tools/xinput-proxy/pad_shared.h` ABI v1）。
//! 与 `xinput1_3.def` / `xinput1_4.def` 导出序号完全一致；零第三方 crate 依赖，仅链接 `kernel32.dll`。

#![allow(non_snake_case, non_camel_case_types, static_mut_refs)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{fence, AtomicI32, AtomicI64, AtomicU32, AtomicU64, Ordering};

pub const PAD_SHM_NAME_UTF16: &[u16] = &[
    b'L' as u16, b'o' as u16, b'c' as u16, b'a' as u16, b'l' as u16, b'\\' as u16,
    b'E' as u16, b'f' as u16, b'o' as u16, b'o' as u16, b't' as u16, b'b' as u16,
    b'a' as u16, b'l' as u16, b'l' as u16, b'B' as u16, b'o' as u16, b't' as u16,
    b'-' as u16, b'I' as u16, b'n' as u16, b't' as u16, b'l' as u16, b'.' as u16,
    b'P' as u16, b'a' as u16, b'd' as u16, b'.' as u16, b'v' as u16, b'1' as u16, 0,
];
pub const PAD_SHM_MAGIC: u32 = 0x4441_5045; // 'EPAD'
pub const PAD_SHM_VERSION: u32 = 1;
pub const PAD_FLAG_ACTIVE: u32 = 0x0001;
pub const PAD_FLAG_PANIC: u32 = 0x0004;
pub const PAD_TARGET_GLOBAL: u32 = 0x0001;
pub const PAD_HEARTBEAT_TIMEOUT_MS: u64 = 1500;

const ERROR_SUCCESS: u32 = 0;
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
const XI_ERROR_EMPTY: u32 = 1168;
const XINPUT_DEVTYPE_GAMEPAD: u8 = 0x01;
const XINPUT_DEVSUBTYPE_GAMEPAD: u8 = 0x01;
const BATTERY_TYPE_WIRED: u8 = 0x01;
const BATTERY_LEVEL_FULL: u8 = 0x03;

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct PadSharedV1 {
    pub magic: u32,
    pub version: u32,
    pub struct_size: u32,
    pub seq: i64,
    pub heartbeat_ms: i64,
    pub writer_pid: u32,
    pub flags: u32,
    pub target_mask: u32,
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
    pub proxy_seen_ms: i64,
    pub proxy_pid: u32,
    pub proxy_calls: i32,
    pub proxy_flags: u32,
    pub reserved: [u32; 8],
}

const _: () = assert!(std::mem::size_of::<PadSharedV1>() == 104);

#[repr(C)]
#[derive(Clone, Copy, Default)]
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

type PfnGetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
type PfnSetState = unsafe extern "system" fn(u32, *mut XINPUT_VIBRATION) -> u32;
type PfnGetCaps = unsafe extern "system" fn(u32, u32, *mut XINPUT_CAPABILITIES) -> u32;
type PfnEnable = unsafe extern "system" fn(i32);
type PfnGetBattery = unsafe extern "system" fn(u32, u8, *mut XINPUT_BATTERY_INFORMATION) -> u32;
type PfnGetKeystroke = unsafe extern "system" fn(u32, u32, *mut XINPUT_KEYSTROKE) -> u32;
type PfnGetGuids = unsafe extern "system" fn(u32, *mut GUID, *mut GUID) -> u32;
type PfnGetAudioIds = unsafe extern "system" fn(u32, *mut u16, *mut u32, *mut u16, *mut u32) -> u32;
type PfnRtlCapture = unsafe extern "system" fn(u32, u32, *mut *mut c_void, *mut u32) -> u16;

const MAX_PATH: usize = 260;
const INVALID_HANDLE_VALUE: isize = -1;
const PAGE_READWRITE: u32 = 0x04;
const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const OPEN_EXISTING: u32 = 3;
const FILE_BEGIN: u32 = 0;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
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
    fn Sleep(dwMilliseconds: u32);
}

static INIT_STATE: AtomicI32 = AtomicI32::new(0);
static PACKET_SEQ: AtomicI32 = AtomicI32::new(0);
static USER_ENABLED: AtomicI32 = AtomicI32::new(1);
static SHM_RETRY_BUSY: AtomicI32 = AtomicI32::new(0);
static LAST_SHM_RETRY: AtomicU64 = AtomicU64::new(0);

static mut SELF_MODULE: *mut c_void = null_mut();
static mut CAPTURE_FN: Option<PfnRtlCapture> = None;
static mut DLL_DIR: [u16; MAX_PATH] = [0; MAX_PATH];
static mut DLL_DIR_LEN: usize = 0;
static mut INI_PATH: [u16; MAX_PATH] = [0; MAX_PATH];
static mut TARGETS: [[u16; 64]; 8] = [[0; 64]; 8];
static mut TARGET_COUNT: usize = 0;
static mut WHITELISTED: bool = false;
static mut PROXY_ENABLED: bool = true;
static mut CALLER_SCOPE: bool = true;
static mut HEARTBEAT_TIMEOUT: u64 = PAD_HEARTBEAT_TIMEOUT_MS;

static mut SHM_HANDLE: isize = 0;
static mut SHM_PTR: *mut PadSharedV1 = null_mut();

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
        if GetFileSizeEx(f, &mut size) != 0 && size >= 3 {
            let rest = (size - 3) as usize;
            let mut buf = vec![0u8; rest.max(1)];
            let mut got = 0u32;
            SetFilePointer(f, 3, null_mut(), FILE_BEGIN);
            if rest == 0 || (ReadFile(f, buf.as_mut_ptr(), rest as u32, &mut got, null_mut()) != 0 && got as usize == rest) {
                SetFilePointer(f, 0, null_mut(), FILE_BEGIN);
                let mut wrote = 0u32;
                if rest == 0 || (WriteFile(f, buf.as_ptr(), got, &mut wrote, null_mut()) != 0 && wrote == got) {
                    SetFilePointer(f, got as i32, null_mut(), FILE_BEGIN);
                    SetEndOfFile(f);
                }
            }
        }
    }
    CloseHandle(f);
}

unsafe fn open_shared() {
    let mut h = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, PAD_SHM_NAME_UTF16.as_ptr());
    if h == 0 {
        h = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            null(),
            PAGE_READWRITE,
            0,
            std::mem::size_of::<PadSharedV1>() as u32,
            PAD_SHM_NAME_UTF16.as_ptr(),
        );
    }
    if h != 0 {
        let p = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, std::mem::size_of::<PadSharedV1>());
        if !p.is_null() {
            SHM_HANDLE = h;
            SHM_PTR = p as *mut PadSharedV1;
        } else {
            CloseHandle(h);
        }
    }
}

unsafe fn init_once() {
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
    SELF_MODULE = self_mod;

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
    build_path(&DLL_DIR, DLL_DIR_LEN, &ini_name, &mut INI_PATH);
    normalize_ini(INI_PATH.as_ptr());

    let sec = wide_lit::<8>(b"proxy");
    let k_tp = wide_lit::<16>(b"TargetProcess");
    let def_tp = wide_lit::<16>(b"eFootball.exe");
    let mut tmp = [0u16; 512];
    GetPrivateProfileStringW(sec.as_ptr(), k_tp.as_ptr(), def_tp.as_ptr(), tmp.as_mut_ptr(), 512, INI_PATH.as_ptr());
    TARGET_COUNT = parse_targets_list(&tmp, &mut TARGETS);

    let k_en = wide_lit::<8>(b"Enable");
    let k_cs = wide_lit::<16>(b"CallerScope");
    let k_hb = wide_lit::<24>(b"HeartbeatTimeoutMs");
    PROXY_ENABLED = GetPrivateProfileIntW(sec.as_ptr(), k_en.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    CALLER_SCOPE = GetPrivateProfileIntW(sec.as_ptr(), k_cs.as_ptr(), 1, INI_PATH.as_ptr()) != 0;
    HEARTBEAT_TIMEOUT = GetPrivateProfileIntW(sec.as_ptr(), k_hb.as_ptr(), PAD_HEARTBEAT_TIMEOUT_MS as i32, INI_PATH.as_ptr()) as u64;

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
    build_path(&sys, sys_len, self_name, &mut real_path);
    let mut real = LoadLibraryExW(real_path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if real.is_null() {
        real = LoadLibraryExW(real_path.as_ptr(), null_mut(), 0);
    }
    if real.is_null() {
        let fallback = wide_lit::<16>(b"xinput1_3.dll");
        build_path(&sys, sys_len, &fallback, &mut real_path);
        real = LoadLibraryExW(real_path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        if real.is_null() {
            real = LoadLibraryExW(real_path.as_ptr(), null_mut(), 0);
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

    INIT_STATE.store(2, Ordering::Release);
}

unsafe fn caller_is_game_module() -> bool {
    if !CALLER_SCOPE {
        return true;
    }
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
        if m == SELF_MODULE {
            continue;
        }
        let mut path = [0u16; MAX_PATH];
        let plen = GetModuleFileNameW(m, path.as_mut_ptr(), MAX_PATH as u32) as usize;
        if plen == 0 || plen < DLL_DIR_LEN {
            return false;
        }
        return eq_ignore_ascii_case_u16(&path[..DLL_DIR_LEN], &DLL_DIR[..DLL_DIR_LEN])
            && (plen == DLL_DIR_LEN || path[DLL_DIR_LEN] == b'\\' as u16);
    }
    false
}

pub fn validate_snapshot(snap: &PadSharedV1, now_ms: u64, timeout_ms: u64) -> bool {
    if snap.magic != PAD_SHM_MAGIC || snap.version != PAD_SHM_VERSION {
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
    if now_ms > hb && (now_ms - hb) > timeout_ms {
        return false;
    }
    true
}

unsafe fn read_snapshot(out: &mut PadSharedV1) -> bool {
    if SHM_PTR.is_null() {
        let now = GetTickCount64();
        let last = LAST_SHM_RETRY.load(Ordering::Relaxed);
        if now.saturating_sub(last) > 1000
            && SHM_RETRY_BUSY.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok()
        {
            LAST_SHM_RETRY.store(now, Ordering::Relaxed);
            open_shared();
            SHM_RETRY_BUSY.store(0, Ordering::Release);
        }
        if SHM_PTR.is_null() {
            return false;
        }
    }
    let seq_ptr = std::ptr::addr_of!((*SHM_PTR).seq) as *const AtomicI64;
    for _ in 0..8 {
        let s1 = (*seq_ptr).load(Ordering::Acquire);
        if (s1 & 1) != 0 {
            std::hint::spin_loop();
            continue;
        }
        fence(Ordering::Acquire);
        *out = std::ptr::read_volatile(SHM_PTR);
        fence(Ordering::Acquire);
        if (*seq_ptr).load(Ordering::Acquire) == s1 {
            return true;
        }
        std::hint::spin_loop();
    }
    false
}

unsafe fn bot_owns(idx: u32, snap: &mut PadSharedV1) -> bool {
    if !PROXY_ENABLED || !WHITELISTED || idx != 0 {
        return false;
    }
    if !caller_is_game_module() {
        return false;
    }
    if USER_ENABLED.load(Ordering::Acquire) == 0 {
        return false;
    }
    if !read_snapshot(snap) {
        return false;
    }
    validate_snapshot(snap, GetTickCount64(), HEARTBEAT_TIMEOUT)
}

unsafe fn note_proxy_use() {
    if SHM_PTR.is_null() {
        return;
    }
    let seen_ptr = std::ptr::addr_of_mut!((*SHM_PTR).proxy_seen_ms);
    let pid_ptr = std::ptr::addr_of_mut!((*SHM_PTR).proxy_pid);
    let calls_ptr = std::ptr::addr_of!((*SHM_PTR).proxy_calls) as *const AtomicI32;
    let flags_ptr = std::ptr::addr_of!((*SHM_PTR).proxy_flags) as *const AtomicU32;
    std::ptr::write_volatile(seen_ptr, GetTickCount64() as i64);
    std::ptr::write_volatile(pid_ptr, GetCurrentProcessId());
    (*calls_ptr).fetch_add(1, Ordering::Relaxed);
    (*flags_ptr).fetch_or(1, Ordering::Relaxed);
}

unsafe fn filter_get_state(idx: u32, st: *mut XINPUT_STATE, is_ex: bool) -> u32 {
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if !st.is_null() && bot_owns(idx, &mut snap) {
        *st = XINPUT_STATE::default();
        (*st).dwPacketNumber = (PACKET_SEQ.fetch_add(1, Ordering::Relaxed) + 1) as u32;
        if (snap.flags & PAD_FLAG_PANIC) != 0 {
            note_proxy_use();
            return ERROR_SUCCESS;
        }
        (*st).Gamepad.wButtons = snap.buttons;
        (*st).Gamepad.bLeftTrigger = snap.left_trigger;
        (*st).Gamepad.bRightTrigger = snap.right_trigger;
        (*st).Gamepad.sThumbLX = snap.thumb_lx;
        (*st).Gamepad.sThumbLY = snap.thumb_ly;
        (*st).Gamepad.sThumbRX = snap.thumb_rx;
        (*st).Gamepad.sThumbRY = snap.thumb_ry;
        note_proxy_use();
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
pub unsafe extern "system" fn ProxyOrdinal1() {}

#[no_mangle]
pub unsafe extern "system" fn XInputGetState(idx: u32, st: *mut XINPUT_STATE) -> u32 {
    init_once();
    filter_get_state(idx, st, false)
}

#[no_mangle]
pub unsafe extern "system" fn XInputGetStateEx(idx: u32, st: *mut XINPUT_STATE) -> u32 {
    init_once();
    filter_get_state(idx, st, true)
}

#[no_mangle]
pub unsafe extern "system" fn XInputSetState(idx: u32, vib: *mut XINPUT_VIBRATION) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        note_proxy_use();
        return ERROR_SUCCESS;
    }
    match REAL_SET_STATE {
        Some(f) => f(idx, vib),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputGetCapabilities(idx: u32, flags: u32, caps: *mut XINPUT_CAPABILITIES) -> u32 {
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
        note_proxy_use();
        return ERROR_SUCCESS;
    }
    match REAL_GET_CAPS {
        Some(f) => f(idx, flags, caps),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputEnable(enable: i32) {
    init_once();
    USER_ENABLED.store(if enable != 0 { 1 } else { 0 }, Ordering::Release);
    if let Some(f) = REAL_ENABLE {
        f(enable);
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputGetBatteryInformation(idx: u32, dev_type: u8, b: *mut XINPUT_BATTERY_INFORMATION) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if !b.is_null() && bot_owns(idx, &mut snap) {
        (*b).BatteryType = BATTERY_TYPE_WIRED;
        (*b).BatteryLevel = BATTERY_LEVEL_FULL;
        note_proxy_use();
        return ERROR_SUCCESS;
    }
    match REAL_GET_BATTERY {
        Some(f) => f(idx, dev_type, b),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputGetKeystroke(idx: u32, reserved: u32, ks: *mut XINPUT_KEYSTROKE) -> u32 {
    init_once();
    let mut snap = std::mem::zeroed::<PadSharedV1>();
    if bot_owns(idx, &mut snap) {
        note_proxy_use();
        return XI_ERROR_EMPTY;
    }
    match REAL_GET_KEYSTROKE {
        Some(f) => f(idx, reserved, ks),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputGetDSoundAudioDeviceGuids(idx: u32, render: *mut GUID, capture: *mut GUID) -> u32 {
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
pub unsafe extern "system" fn XInputGetAudioDeviceIds(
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
        note_proxy_use();
        return ERROR_SUCCESS;
    }
    match REAL_GET_AUDIO_IDS {
        Some(f) => f(idx, render, render_count, capture, capture_count),
        None => ERROR_DEVICE_NOT_CONNECTED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn XInputWaitForGuideButton(_idx: u32, _flags: u32, _p: *mut c_void) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
pub unsafe extern "system" fn XInputCancelGuideButtonWait(_idx: u32) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
pub unsafe extern "system" fn XInputPowerOffController(_idx: u32) -> u32 {
    ERROR_DEVICE_NOT_CONNECTED
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(inst: *mut c_void, reason: u32, reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        DisableThreadLibraryCalls(inst);
    } else if reason == DLL_PROCESS_DETACH && reserved.is_null() {
        if !SHM_PTR.is_null() {
            UnmapViewOfFile(SHM_PTR as *const c_void);
            SHM_PTR = null_mut();
        }
        if SHM_HANDLE != 0 {
            CloseHandle(SHM_HANDLE);
            SHM_HANDLE = 0;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn pad_shared_v1_layout_matches_c_abi() {
        assert_eq!(std::mem::size_of::<PadSharedV1>(), 104);
        assert_eq!(offset_of!(PadSharedV1, seq), 12);
        assert_eq!(offset_of!(PadSharedV1, heartbeat_ms), 20);
        assert_eq!(offset_of!(PadSharedV1, buttons), 40);
        assert_eq!(offset_of!(PadSharedV1, proxy_seen_ms), 52);
        assert_eq!(offset_of!(PadSharedV1, reserved), 72);
    }

    #[test]
    fn validate_snapshot_enforces_abi_and_heartbeat() {
        let mut snap = unsafe { std::mem::zeroed::<PadSharedV1>() };
        snap.magic = PAD_SHM_MAGIC;
        snap.version = PAD_SHM_VERSION;
        snap.struct_size = 104;
        snap.flags = PAD_FLAG_ACTIVE;
        snap.target_mask = PAD_TARGET_GLOBAL;
        snap.heartbeat_ms = 5000;

        assert!(validate_snapshot(&snap, 5500, 1500));
        assert!(!validate_snapshot(&snap, 7000, 1500));

        snap.magic = 0;
        assert!(!validate_snapshot(&snap, 5500, 1500));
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
