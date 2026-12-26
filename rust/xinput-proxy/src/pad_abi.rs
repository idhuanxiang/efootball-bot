//! Shared wire format. The writer, both DLLs and the standalone test include
//! this module directly. Keep all offsets frozen for existing installations.
#![allow(dead_code)]
use std::mem::{offset_of, size_of};

/// 共享内存名：必须与 C 侧 `PAD_SHM_NAME` 完全一致。
/// `-Intl` 后缀是刻意加的：与上游分叉版同进程名，若共用一块映射，一边写的按键会被
/// 另一边的代理读到。
pub const SHM_NAME: &str = r"Local\EfootballBot-Intl.Pad.v1";
/// `'EPAD'`。
pub const MAGIC: u32 = 0x4441_5045;
/// ABI 版本。
pub const VERSION: u32 = 1;
/// `sizeof(PadSharedV1)`。
pub const STRUCT_SIZE: usize = 104;

/// bot 接管 slot0；0 = 代理完全透传。
pub const FLAG_ACTIVE: u32 = 0x0001;
/// Worker 已完成初始化（供 UI/诊断）。
pub const FLAG_READY: u32 = 0x0002;
/// 紧急全松手（停止挂机/看门狗）。
pub const FLAG_PANIC: u32 = 0x0004;

/// `eFootball.exe`（当前唯一目标）。
pub const TARGET_GLOBAL: u32 = 0x0001;
/// 保留位：历史双目标 ABI，写侧已不再使用（勿复用）。
pub const TARGET_CN: u32 = 0x0002;
/// 全部目标。
pub const TARGET_ALL: u32 = 0xFFFF_FFFF;

/// 心跳超时（ms）：超过即视为 Worker 已死，代理立刻退回透传（fail-safe）。
pub const HEARTBEAT_TIMEOUT_MS: u64 = 1500;

pub const HEARTBEAT_TIMEOUT_MIN_MS: u64 = 250;
pub const HEARTBEAT_TIMEOUT_MAX_MS: u64 = 10000;

pub const NAME_WIDE: [u16; SHM_NAME.len() + 1] = {
    let mut name = [0; SHM_NAME.len() + 1];
    let mut i = 0;
    while i < SHM_NAME.len() {
        assert!(SHM_NAME.as_bytes()[i].is_ascii());
        name[i] = SHM_NAME.as_bytes()[i] as u16;
        i += 1;
    }
    name
};

/// 字段偏移（与 ABI v1 逐一核对）。
pub mod off {
    pub const MAGIC: usize = 0;
    pub const VERSION: usize = 4;
    pub const STRUCT_SIZE: usize = 8;
    pub const SEQ: usize = 12;
    pub const HEARTBEAT_MS: usize = 20;
    pub const WRITER_PID: usize = 28;
    pub const FLAGS: usize = 32;
    pub const TARGET_MASK: usize = 36;
    pub const BUTTONS: usize = 40;
    pub const LEFT_TRIGGER: usize = 42;
    pub const RIGHT_TRIGGER: usize = 43;
    pub const THUMB_LX: usize = 44;
    pub const THUMB_LY: usize = 46;
    pub const THUMB_RX: usize = 48;
    pub const THUMB_RY: usize = 50;
    /// 12 字节手柄状态载荷的起止：`[40, 52)`。注意 52..60 是代理回写的
    /// `proxy_seen_ms`，不属于载荷——将来按 `PAYLOAD` 整块拷贝的代码
    /// 绝不能越过 52，否则会覆盖 `proxy_seen_ms` 的低 4 字节。
    pub const PAYLOAD: std::ops::Range<usize> = 40..52;
    pub const PROXY_SEEN_MS: usize = 52;
    pub const PROXY_PID: usize = 60;
    pub const PROXY_CALLS: usize = 64;
    pub const PROXY_FLAGS: usize = 68;
    /// `reserved[0]`：手动总闸世代号（`PadPanicGate.Panic` 每次拉闸 +1）。
    pub const CONTROL_EPOCH: usize = 72;
    /// `reserved[1..=4]`：v3.6.4 分类遥测（ABI v1 大小仍为 104 字节，向后兼容）。
    pub const PROXY_STATE_CALLS: usize = 76;
    pub const PROXY_QUERY_CALLS: usize = 80;
    pub const PROXY_SET_STATE_CALLS: usize = 84;
    pub const PROXY_LAST_SERVED_SEQ: usize = 88;
    // reserved[5..=6], zero when unavailable. Never used to drive input.
    pub const READ_13: usize = 92;
    pub const READ_14: usize = 96;
    pub const RESERVED: usize = 72;
}

/// 与 ABI v1 逐字节对齐的 ABI 结构体。
///
/// `#[repr(C, packed)]`（即 `#pragma pack(1)`）：字段顺序与偏移与头文件一致，
/// 总大小 104 字节。packed 字段不可直接读写——一律经 `PadSharedV1::from_bytes` /
/// `PadSharedV1::to_bytes` 整块拷贝，或经 `addr_of!` + 非对齐读写。
#[repr(C, packed)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

// —— 编译期 ABI 断言：布局一变就必须升版本号（头文件同款 static_assert）。——
const _: () = assert!(size_of::<PadSharedV1>() == STRUCT_SIZE);
const _: () = assert!(offset_of!(PadSharedV1, magic) == off::MAGIC);
const _: () = assert!(offset_of!(PadSharedV1, version) == off::VERSION);
const _: () = assert!(offset_of!(PadSharedV1, struct_size) == off::STRUCT_SIZE);
const _: () = assert!(offset_of!(PadSharedV1, seq) == off::SEQ);
const _: () = assert!(offset_of!(PadSharedV1, heartbeat_ms) == off::HEARTBEAT_MS);
const _: () = assert!(offset_of!(PadSharedV1, writer_pid) == off::WRITER_PID);
const _: () = assert!(offset_of!(PadSharedV1, flags) == off::FLAGS);
const _: () = assert!(offset_of!(PadSharedV1, target_mask) == off::TARGET_MASK);
const _: () = assert!(offset_of!(PadSharedV1, buttons) == off::BUTTONS);
const _: () = assert!(offset_of!(PadSharedV1, left_trigger) == off::LEFT_TRIGGER);
const _: () = assert!(offset_of!(PadSharedV1, right_trigger) == off::RIGHT_TRIGGER);
const _: () = assert!(offset_of!(PadSharedV1, thumb_lx) == off::THUMB_LX);
const _: () = assert!(offset_of!(PadSharedV1, thumb_ly) == off::THUMB_LY);
const _: () = assert!(offset_of!(PadSharedV1, thumb_rx) == off::THUMB_RX);
const _: () = assert!(offset_of!(PadSharedV1, thumb_ry) == off::THUMB_RY);
const _: () = assert!(offset_of!(PadSharedV1, proxy_seen_ms) == off::PROXY_SEEN_MS);
const _: () = assert!(offset_of!(PadSharedV1, proxy_pid) == off::PROXY_PID);
const _: () = assert!(offset_of!(PadSharedV1, proxy_calls) == off::PROXY_CALLS);
const _: () = assert!(offset_of!(PadSharedV1, proxy_flags) == off::PROXY_FLAGS);
const _: () = assert!(offset_of!(PadSharedV1, reserved) == off::RESERVED);
