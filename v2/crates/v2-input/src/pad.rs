//! `PadSharedV1` seqlock 写侧 / 读侧：与 `rust/xinput-proxy/src/pad_abi.rs` 的 ABI 逐字节对应。
//!
//! 布局（`#pragma pack(push, 1)`，小端，共 104 字节；偏移与 `rust/xinput-proxy/src/pad_abi.rs` 完全一致）：
//! ```text
//! off  0  u32 magic        0x44415045 'EPAD'
//! off  4  u32 version      1
//! off  8  u32 struct_size  104
//! off 12  i64 seq          seqlock：奇数 = 正在写，偶数 = 稳定
//! off 20  i64 heartbeat_ms Worker 的 GetTickCount64()
//! off 28  u32 writer_pid
//! off 32  u32 flags        PAD_FLAG_*
//! off 36  u32 target_mask  PAD_TARGET_*
//! off 40  u16 buttons      XINPUT_GAMEPAD_* 位掩码
//! off 42  u8  left_trigger
//! off 43  u8  right_trigger
//! off 44  i16 thumb_lx
//! off 46  i16 thumb_ly
//! off 48  i16 thumb_rx
//! off 50  i16 thumb_ry
//! off 52  i64 proxy_seen_ms 代理回写：最后一次消费本状态的时刻
//! off 60  u32 proxy_pid
//! off 64  i32 proxy_calls
//! off 68  u32 proxy_flags  bit0 = 本进程已加载并接管
//! off 72  u32 reserved[8]  reserved[0] = 手动总闸世代号（见 PadPanicGate）
//! ```
//!
//! 写协议（与 Rust 代理及备用 C 代理的读取协议配对）：
//! 写侧 `seq +1`（变奇数）→ 全 fence → 写 12 字节载荷（off 40..52）→ 全 fence →
//! `seq +1`（变偶数）。读侧最多重试 8 次：读 `s1`，奇数则跳过；拷贝整块后复核 `seq == s1`
//! 才算一次无撕裂快照；另由调用方校验 `magic` / `version` / `ACTIVE` / 心跳新鲜度
//! （1500 ms 超时，见 [`HEARTBEAT_TIMEOUT_MS`]）。
//!
//! 对齐说明：头文件是 `#pragma pack(1)`，`seq` 落在偏移 12（仅 4 字节对齐），
//! 因此 `i64` 字段不能用原子类型直接寻址；本模块一律用非对齐读写（`read_unaligned` /
//! `write_unaligned`）配合 `SeqCst` fence。x86-64 上 12..20 不跨缓存行，单次 8 字节非对齐访问在实践中是原子的，
//! 但协议本身不依赖这一点——读侧只认"首尾 seq 相等且为偶数"的快照。

#[cfg(test)]
use std::mem::{offset_of, size_of};
use std::sync::atomic::{fence, Ordering};

#[path = "../../../../rust/xinput-proxy/src/pad_abi.rs"]
mod abi;
pub use abi::{off, PadSharedV1, SHM_NAME, MAGIC, VERSION, STRUCT_SIZE, FLAG_ACTIVE, FLAG_READY,
    FLAG_PANIC, TARGET_GLOBAL, TARGET_CN, TARGET_ALL, HEARTBEAT_TIMEOUT_MS};

/// 读侧单次快照最多重试次数（与 `xinput1_3.c` 的 `ReadSnapshot` 一致）。
pub const READ_RETRIES: usize = 8;

/// XInput 手柄按键位（与 C# `PadButton` 的值一致，即标准 `XINPUT_GAMEPAD_*`）。
pub mod buttons {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

impl PadSharedV1 {
    /// 从 104 字节小端原始内容解析（不做魔数校验，校验由调用方做）。
    #[must_use]
    pub fn from_bytes(bytes: &[u8; STRUCT_SIZE]) -> Self {
        // SAFETY：`PadSharedV1` 是纯数据 packed 结构，任意字节序列都是合法值。
        unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<Self>()) }
    }

    /// 序列化为 104 字节小端原始内容。
    #[must_use]
    pub fn to_bytes(self) -> [u8; STRUCT_SIZE] {
        let mut out = [0u8; STRUCT_SIZE];
        // SAFETY：目标缓冲区与结构体等长且对齐要求为 1。
        unsafe { std::ptr::write_unaligned(out.as_mut_ptr().cast::<Self>(), self) };
        out
    }
}

/// seqlock 保护的 12 字节手柄状态快照（off 40..52）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl PadState {
    /// 全松手 / 摇杆回中。
    #[must_use]
    pub const fn neutral() -> Self {
        Self {
            buttons: 0,
            left_trigger: 0,
            right_trigger: 0,
            thumb_lx: 0,
            thumb_ly: 0,
            thumb_rx: 0,
            thumb_ry: 0,
        }
    }

    #[must_use]
    pub const fn with_button(mut self, button: u16) -> Self {
        self.buttons |= button;
        self
    }
}

// —— 底层非对齐读写（`seq` / `heartbeat_ms` / `proxy_seen_ms` 落在 4 字节对齐偏移上，
//    不能用原子类型直接寻址；fence 由调用方按协议放置，与 C# 的 Volatile + MemoryBarrier 对应）。——
#[inline]
unsafe fn read_i64(base: *const u8, off: usize) -> i64 {
    std::ptr::read_unaligned(base.add(off).cast::<i64>())
}
#[inline]
unsafe fn write_i64(base: *mut u8, off: usize, v: i64) {
    std::ptr::write_unaligned(base.add(off).cast::<i64>(), v);
}
#[inline]
unsafe fn read_u32(base: *const u8, off: usize) -> u32 {
    std::ptr::read_unaligned(base.add(off).cast::<u32>())
}
#[inline]
unsafe fn write_u32(base: *mut u8, off: usize, v: u32) {
    std::ptr::write_unaligned(base.add(off).cast::<u32>(), v);
}

/// 手柄输出的统一写口（W3-B(b)）：引擎只认这个 trait，不认具体后端。
/// 代理后端（`PadWriter`）写共享内存，游戏目录里的 xinput 代理 DLL 消费；
/// VIIPER 后端（`ViiperPad`）直连虚拟手柄驱动。
/// 两个后端语义相同：`publish` 发一次完整状态，`heartbeat` 保活，
/// `panic_release` 全松手（停机/异常收尾时调用一次）。
/// `publish` 不返回错误：代理写内存不会失败；VIIPER 提交失败时由实现方
/// 记一次去重日志，引擎侧不因单次提交失败丢整拍（与代理侧同口径）。
pub trait PadSink {
    /// Per-step evidence for the last active input. Unknown is not a failed read.
    /// The second field indicates a matching proxy sequence, never game acceptance.
    fn submission_evidence(&self) -> Option<(bool, Option<bool>)> { None }
    /// Sequence number of the last non-neutral submission on a proxy writer, if tracked.
    fn last_pad_sequence(&self) -> Option<u64> { None }
    /// 发布一次完整手柄状态。
    fn publish(&mut self, state: &PadState);
    /// 写心跳（代理后端用；VIIPER 无心跳概念，实现为空操作）。
    fn heartbeat(&mut self, now_ms: u64);
    /// 紧急全松手：发布一次中性状态（VIIPER 不断开，只松手）。
    fn panic_release(&mut self);
}

impl PadSink for PadWriter<'_> {
    fn last_pad_sequence(&self) -> Option<u64> {
        (self.seq > 0).then_some(self.seq as u64)
    }
    fn publish(&mut self, state: &PadState) {
        let _ = self.publish(state);
    }
    fn heartbeat(&mut self, now_ms: u64) {
        self.heartbeat(now_ms);
    }
    fn panic_release(&mut self) {
        self.panic_release();
    }
}

/// 写侧：独占一块 104 字节共享内存，按 seqlock 协议发布手柄状态。
///
/// 单写者假设：同一时刻只有一个写者调用
/// [`PadWriter::publish`]；多写者会互相撕裂序列号。读侧见 [`PadReader`]。
pub struct PadWriter<'a> {
    buf: &'a mut [u8],
    seq: i64,
}

impl<'a> PadWriter<'a> {
    /// 接管一块 104 字节缓冲区。长度不对返回 `Err(实际长度)`。
    pub fn new(buf: &'a mut [u8]) -> Result<Self, usize> {
        if buf.len() != STRUCT_SIZE {
            return Err(buf.len());
        }
        Ok(Self { buf, seq: 0 })
    }

    /// 从已有映射恢复写者（不改头部）：从内存读当前 `seq`（奇数则扶正为偶数，
    /// 与 [`PadWriter::init`] 的处理一致）。用于写者对象重建后继续发布。
    pub fn resume(buf: &'a mut [u8]) -> Result<Self, usize> {
        if buf.len() != STRUCT_SIZE {
            return Err(buf.len());
        }
        let existing = unsafe { read_i64(buf.as_ptr(), off::SEQ) };
        let seq = if existing % 2 == 0 {
            existing
        } else {
            // wrapping_add：共享内存被破坏成 i64::MAX 时 +1 在 debug 构建会 panic、
            // release 会回绕；这里钳到偶数即可，扶正后 publish 仍可继续。
            existing.wrapping_add(1)
        };
        if existing % 2 != 0 {
            unsafe { write_i64(buf.as_mut_ptr(), off::SEQ, seq) };
        }
        Ok(Self { buf, seq })
    }

    /// 初始化头部（新建映射或接管已有映射时调用一次）。
    ///
    /// 与 C# 构造器一致：写 magic/version/struct_size/writer_pid，清 flags/target，
    /// 清空上一轮遗留的代理遥测（避免重启 3s 内 `proxy_seen` 误判代理仍在线），
    /// 若既有 `seq` 为奇数（上一任写者死在写一半），把它扶正为偶数。
    pub fn init(&mut self, writer_pid: u32) {
        let base = self.buf.as_mut_ptr();
        unsafe {
            write_u32(base, off::MAGIC, MAGIC);
            write_u32(base, off::VERSION, VERSION);
            write_u32(base, off::STRUCT_SIZE, STRUCT_SIZE as u32);
            write_u32(base, off::WRITER_PID, writer_pid);
            write_u32(base, off::FLAGS, 0);
            write_u32(base, off::TARGET_MASK, 0);
            write_i64(base, off::HEARTBEAT_MS, 0);
            std::ptr::write_bytes(base.add(off::PAYLOAD.start), 0, off::PAYLOAD.len());
            write_i64(base, off::PROXY_SEEN_MS, 0);
            write_u32(base, off::PROXY_PID, 0);
            write_u32(base, off::PROXY_CALLS, 0);
            write_u32(base, off::PROXY_FLAGS, 0);
            write_u32(base, off::PROXY_STATE_CALLS, 0);
            write_u32(base, off::PROXY_QUERY_CALLS, 0);
            write_u32(base, off::PROXY_SET_STATE_CALLS, 0);
            write_u32(base, off::PROXY_LAST_SERVED_SEQ, 0);
            write_u32(base, off::READ_13, 0);
            write_u32(base, off::READ_14, 0);
            let existing = read_i64(base, off::SEQ);
            self.seq = if existing % 2 == 0 {
                existing
            } else {
                existing.wrapping_add(1)
            };
            if existing % 2 != 0 {
                write_i64(base, off::SEQ, self.seq);
            }
        }
    }

    /// 当前本地序列号（最后一次成功发布后的偶数值；`init` 前为 0）。
    #[must_use]
    pub fn seq(&self) -> i64 {
        self.seq
    }

    /// 一次完整状态发布：`seq` 奇数 → fence → 写 12 字节载荷 → fence → `seq` 偶数。
    /// 返回发布后的偶数序列号。
    pub fn publish(&mut self, state: &PadState) -> i64 {
        let base = self.buf.as_mut_ptr();
        unsafe {
            // wrapping_add：seq 被破坏成 i64::MAX 时 +1 在 debug 构建会 panic。
            self.seq = self.seq.wrapping_add(1); // 奇数：正在写
            write_i64(base, off::SEQ, self.seq);
            fence(Ordering::SeqCst);
            let payload = self.buf.as_mut_ptr().add(off::PAYLOAD.start);
            std::ptr::write_unaligned(payload.cast::<u16>(), state.buttons);
            *payload.add(2) = state.left_trigger;
            *payload.add(3) = state.right_trigger;
            std::ptr::write_unaligned(payload.add(4).cast::<i16>(), state.thumb_lx);
            std::ptr::write_unaligned(payload.add(6).cast::<i16>(), state.thumb_ly);
            std::ptr::write_unaligned(payload.add(8).cast::<i16>(), state.thumb_rx);
            std::ptr::write_unaligned(payload.add(10).cast::<i16>(), state.thumb_ry);
            fence(Ordering::SeqCst);
            self.seq = self.seq.wrapping_add(1); // 偶数：稳定
            write_i64(base, off::SEQ, self.seq);
            self.seq
        }
    }

    /// 接管开关：`ACTIVE` 时目标游戏看到的是本程序的手柄；否则代理完全透传。
    /// `panic = true` 时同时置 `PANIC`（紧急全松手）。
    pub fn set_active(&mut self, active: bool, panic: bool) {
        let base = self.buf.as_mut_ptr();
        unsafe {
            let mut f = read_u32(base, off::FLAGS);
            if active {
                f |= FLAG_ACTIVE;
            } else {
                f &= !FLAG_ACTIVE;
            }
            if panic {
                f |= FLAG_PANIC;
            } else {
                f &= !FLAG_PANIC;
            }
            write_u32(base, off::FLAGS, f);
            fence(Ordering::SeqCst);
        }
    }

    /// 设置目标掩码（默认只喂 `TARGET_GLOBAL`）。
    pub fn set_targets(&mut self, mask: u32) {
        let base = self.buf.as_mut_ptr();
        unsafe {
            write_u32(base, off::TARGET_MASK, mask);
            fence(Ordering::SeqCst);
        }
    }

    /// 写心跳（调用方以 `GetTickCount64()` 计时；C# 侧为 200 ms 定时器）。
    pub fn heartbeat(&mut self, now_ms: u64) {
        #[cfg(all(windows, not(test)))]
        let now_ms = if now_ms > 1_000_000_000_000 {
            crate::shm::tick_ms()
        } else {
            now_ms
        };
        let base = self.buf.as_mut_ptr();
        unsafe {
            write_i64(base, off::HEARTBEAT_MS, now_ms as i64);
        }
    }

    /// 紧急全松手：清 `ACTIVE`、置 `PANIC`、发布一次中性状态。
    /// 与 C# `Dispose` 的收尾顺序一致（先拉闸再释放映射）。
    pub fn panic_release(&mut self) {
        self.set_active(false, true);
        self.publish(&PadState::neutral());
    }

    /// Read the owner and manual-control epoch before releasing a session.
    /// Unlike is_owned, this also recognizes an already-released mapping.
    pub fn owner_epoch(&self, pid: u32) -> Option<u32> {
        let base = self.buf.as_ptr();
        unsafe {
            (read_u32(base, off::MAGIC) == MAGIC
                && read_u32(base, off::VERSION) == VERSION
                && read_u32(base, off::STRUCT_SIZE) == STRUCT_SIZE as u32
                && read_u32(base, off::WRITER_PID) == pid)
                .then(|| read_u32(base, off::CONTROL_EPOCH))
        }
    }

    /// Reclaim only the same inactive, neutral owner/epoch left by pause.
    /// The host also must verify the current session, account and stop signal.
    pub fn reclaim_paused(&mut self, pid: u32, epoch: u32, target_mask: u32) -> bool {
        if self.owner_epoch(pid) != Some(epoch) || !self.release_confirmed() {
            return false;
        }
        self.reclaim(pid, target_mask, &PadState::neutral());
        if self.owner_epoch(pid) != Some(epoch) {
            // Another control epoch won. Do not overwrite a foreign owner.
            if self.owner_epoch(pid).is_some() {
                self.panic_release();
            }
            return false;
        }
        true
    }

    /// Confirms the shared state only, not hardware or game consumption.
    pub fn release_confirmed(&self) -> bool {
        PadReader::new(self.buf).ok().and_then(|r| r.read_snapshot())
            .is_some_and(|s| s.header_valid() && !s.is_active() && s.seq == self.seq
                && s.state() == PadState::neutral())
    }

    /// 夺回被别的进程改写的映射：恢复 writer_pid / `ACTIVE | READY` / 目标位，清 `PANIC`，
    /// 再发布一次当前状态。只在总闸世代未变时调用。
    pub fn reclaim(&mut self, writer_pid: u32, target_mask: u32, state: &PadState) {
        // The previous payload may contain a held button. Never make it
        // eligible again merely by refreshing the expired heartbeat. Keep
        // passthrough active until the new state and heartbeat are published.
        self.set_active(false, true);
        let base = self.buf.as_mut_ptr();
        unsafe {
            write_u32(base, off::WRITER_PID, writer_pid);
            write_u32(base, off::TARGET_MASK, target_mask);
        }
        self.publish(state);
        #[cfg(windows)]
        self.heartbeat(crate::shm::tick_ms());
        unsafe {
            fence(Ordering::SeqCst);
            write_u32(base, off::FLAGS, FLAG_ACTIVE | FLAG_READY);
            fence(Ordering::SeqCst);
        }
    }

/// 这块映射是否仍由本进程持有且处于接管状态。
    #[must_use]
    pub fn is_owned(&self, pid: u32) -> bool {
        unsafe {
            read_u32(self.buf.as_ptr(), off::WRITER_PID) == pid
                && (read_u32(self.buf.as_ptr(), off::FLAGS) & FLAG_ACTIVE) != 0
        }
    }

    /// 游戏进程是否真的在读我们的状态（`proxy_seen_ms > 0` 且新鲜）。
    #[must_use]
    pub fn proxy_seen(&self, now_ms: u64, within_ms: u64) -> bool {
        self.proxy_reply().fresh(now_ms, within_ms)
    }

    /// Reads diagnostic fields without altering the input payload or the ABI.
    #[must_use]
    pub fn proxy_reply(&self) -> ProxyReply {
        read_proxy_reply(self.buf)
    }
}

fn read_proxy_reply(buf: &[u8]) -> ProxyReply {
    let base = buf.as_ptr();
    unsafe {
        // ABI v1 places proxy_seen_ms at a 4-byte aligned offset written as two u32s.
        // Use Acquire atomic loads when 4-byte aligned; on unaligned slices (e.g.
        // arbitrary test buffers), assemble each u32 from byte-wise volatile reads so
        // no misaligned pointer dereference occurs.
        let seen_ptr = base.add(off::PROXY_SEEN_MS);
        let load_u32 = |byte_off: usize| -> u32 {
            let raw = seen_ptr.add(byte_off);
            if (raw as usize).is_multiple_of(std::mem::align_of::<std::sync::atomic::AtomicU32>()) {
                (*raw.cast::<std::sync::atomic::AtomicU32>()).load(Ordering::Acquire)
            } else {
                u32::from_le_bytes([
                    std::ptr::read_volatile(raw),
                    std::ptr::read_volatile(raw.add(1)),
                    std::ptr::read_volatile(raw.add(2)),
                    std::ptr::read_volatile(raw.add(3)),
                ])
            }
        };
        let mut seen = 0i64;
        for _ in 0..4 {
            let hi1 = load_u32(4);
            let lo = load_u32(0);
            let hi2 = load_u32(4);
            seen = ((u64::from(hi2) << 32) | u64::from(lo)) as i64;
            if hi1 == hi2 {
                break;
            }
        }
        fence(Ordering::Acquire);
        ProxyReply {
            seen_at_ms: (seen > 0).then_some(seen as u64),
            pid: load_u32(off::PROXY_PID - off::PROXY_SEEN_MS),
            calls: load_u32(off::PROXY_CALLS - off::PROXY_SEEN_MS),
            state_calls: load_u32(off::PROXY_STATE_CALLS - off::PROXY_SEEN_MS),
            query_calls: load_u32(off::PROXY_QUERY_CALLS - off::PROXY_SEEN_MS),
            set_state_calls: load_u32(off::PROXY_SET_STATE_CALLS - off::PROXY_SEEN_MS),
            last_served_seq: load_u32(off::PROXY_LAST_SERVED_SEQ - off::PROXY_SEEN_MS),
            dll_read_seq: [load_u32(off::READ_13 - off::PROXY_SEEN_MS), load_u32(off::READ_14 - off::PROXY_SEEN_MS)],
        }
    }
}

/// Best-effort diagnostic snapshot of the proxy's existing ABI fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProxyReply {
    pub seen_at_ms: Option<u64>,
    pub pid: u32,
    pub calls: u32,
    pub state_calls: u32,
    pub query_calls: u32,
    pub set_state_calls: u32,
    pub last_served_seq: u32,
    pub dll_read_seq: [u32; 2],
}

impl ProxyReply {
    pub fn age_ms(self, now_ms: u64) -> Option<u64> {
        now_ms.checked_sub(self.seen_at_ms?)
    }

    pub fn fresh(self, now_ms: u64, within_ms: u64) -> bool {
        self.age_ms(now_ms).is_some_and(|age| age <= within_ms)
    }

    pub fn observed_after(self, marker: u64, now_ms: u64) -> bool {
        self.seen_at_ms.is_some_and(|seen| marker < seen && seen <= now_ms)
    }
}

/// 读侧：从一块 104 字节共享内存读无撕裂快照（代理 `ReadSnapshot` 的 Rust 版）。
pub struct PadReader<'a> {
    buf: &'a [u8],
}

impl<'a> PadReader<'a> {
    /// 接管一块 104 字节缓冲区（只读视图）。长度不对返回 `Err(实际长度)`。
    pub fn new(buf: &'a [u8]) -> Result<Self, usize> {
        if buf.len() != STRUCT_SIZE {
            return Err(buf.len());
        }
        Ok(Self { buf })
    }

    /// DLL telemetry is not part of the writer's seqlock. Read it using
    /// the same aligned Acquire/hi-lo-hi contract as the live writer.
    pub fn proxy_reply(&self) -> ProxyReply {
        read_proxy_reply(self.buf)
    }

    /// 读一次无撕裂快照：最多重试 [`READ_RETRIES`] 次；写侧正在写（奇数 `seq`）
    /// 或首尾 `seq` 不一致时返回 `None`。
    #[must_use]
    pub fn read_snapshot(&self) -> Option<PadSharedV1> {
        let base = self.buf.as_ptr();
        for _ in 0..READ_RETRIES {
            // SAFETY：缓冲区长 104 字节，所有偏移均在其内；非对齐读。
            unsafe {
                let s1 = read_i64(base, off::SEQ);
                if s1 % 2 != 0 {
                    std::hint::spin_loop();
                    continue;
                }
                fence(Ordering::Acquire);
                let mut raw = [0u8; STRUCT_SIZE];
                std::ptr::copy_nonoverlapping(base, raw.as_mut_ptr(), STRUCT_SIZE);
                fence(Ordering::Acquire);
                if read_i64(base, off::SEQ) == s1 {
                    return Some(PadSharedV1::from_bytes(&raw));
                }
                std::hint::spin_loop();
            }
        }
        None
    }
}

impl PadSharedV1 {
    /// 头部魔数 / 版本是否与本 ABI 一致（代理 `BotOwns` 的第一道校验）。
    #[must_use]
    pub fn header_valid(&self) -> bool {
        // SAFETY：仅通过 `addr_of!` 读 packed 字段，不产生非对齐引用。
        let (magic, version) = unsafe {
            (
                std::ptr::read_unaligned(std::ptr::addr_of!(self.magic)),
                std::ptr::read_unaligned(std::ptr::addr_of!(self.version)),
            )
        };
        magic == MAGIC && version == VERSION
    }

    /// 是否处于接管状态（`ACTIVE` 置位）。
    #[must_use]
    pub fn is_active(&self) -> bool {
        let flags = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(self.flags)) };
        flags & FLAG_ACTIVE != 0
    }

    /// 心跳是否新鲜（`now_ms - heartbeat_ms <= timeout_ms`；心跳为 0 视为未初始化）。
    /// 与代理 `BotOwns` 的判活条件一致：超时即视为 Worker 已死，退回透传。
    #[must_use]
    pub fn heartbeat_fresh(&self, now_ms: u64, timeout_ms: u64) -> bool {
        let hb = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(self.heartbeat_ms)) };
        if hb <= 0 {
            return false;
        }
        let hb_u = hb as u64;
        now_ms >= hb_u && (now_ms - hb_u) <= timeout_ms
    }

    /// 快照里的 12 字节手柄状态。
    #[must_use]
    pub fn state(&self) -> PadState {
        unsafe {
            PadState {
                buttons: std::ptr::read_unaligned(std::ptr::addr_of!(self.buttons)),
                left_trigger: std::ptr::read_unaligned(std::ptr::addr_of!(self.left_trigger)),
                right_trigger: std::ptr::read_unaligned(std::ptr::addr_of!(self.right_trigger)),
                thumb_lx: std::ptr::read_unaligned(std::ptr::addr_of!(self.thumb_lx)),
                thumb_ly: std::ptr::read_unaligned(std::ptr::addr_of!(self.thumb_ly)),
                thumb_rx: std::ptr::read_unaligned(std::ptr::addr_of!(self.thumb_rx)),
                thumb_ry: std::ptr::read_unaligned(std::ptr::addr_of!(self.thumb_ry)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_buffer() -> [u8; STRUCT_SIZE] {
        [0u8; STRUCT_SIZE]
    }

    #[test]
    fn proxy_reply_age_and_post_rebuild_evidence() {
        let mut bytes = [0u8; STRUCT_SIZE];
        PadWriter::new(&mut bytes).unwrap().init(7);
        let empty = PadWriter::new(&mut bytes).unwrap().proxy_reply();
        assert!(!empty.fresh(10_000, 5_000));
        assert!(!empty.observed_after(9_000, 10_000));

        bytes[off::PROXY_SEEN_MS..off::PROXY_SEEN_MS + 8].copy_from_slice(&9_001i64.to_le_bytes());
        bytes[off::PROXY_PID..off::PROXY_PID + 4].copy_from_slice(&99u32.to_le_bytes());
        bytes[off::PROXY_CALLS..off::PROXY_CALLS + 4].copy_from_slice(&4u32.to_le_bytes());
        let reply = PadWriter::new(&mut bytes).unwrap().proxy_reply();
        assert_eq!((reply.pid, reply.calls), (99, 4));
        assert_eq!(reply.age_ms(10_000), Some(999));
        assert!(reply.fresh(10_000, 5_000));
        assert!(reply.observed_after(9_000, 10_000));
        assert!(!reply.observed_after(9_001, 10_000));
        assert!(!reply.fresh(8_999, 5_000));
        assert!(!reply.fresh(14_002, 5_000));
    }

    #[test]
    fn layout_matches_header() {
        assert_eq!(size_of::<PadSharedV1>(), 104);
        assert_eq!(offset_of!(PadSharedV1, magic), 0);
        assert_eq!(offset_of!(PadSharedV1, version), 4);
        assert_eq!(offset_of!(PadSharedV1, struct_size), 8);
        assert_eq!(offset_of!(PadSharedV1, seq), 12);
        assert_eq!(offset_of!(PadSharedV1, heartbeat_ms), 20);
        assert_eq!(offset_of!(PadSharedV1, writer_pid), 28);
        assert_eq!(offset_of!(PadSharedV1, flags), 32);
        assert_eq!(offset_of!(PadSharedV1, target_mask), 36);
        assert_eq!(offset_of!(PadSharedV1, buttons), 40);
        assert_eq!(offset_of!(PadSharedV1, left_trigger), 42);
        assert_eq!(offset_of!(PadSharedV1, right_trigger), 43);
        assert_eq!(offset_of!(PadSharedV1, thumb_lx), 44);
        assert_eq!(offset_of!(PadSharedV1, thumb_ly), 46);
        assert_eq!(offset_of!(PadSharedV1, thumb_rx), 48);
        assert_eq!(offset_of!(PadSharedV1, thumb_ry), 50);
        assert_eq!(offset_of!(PadSharedV1, proxy_seen_ms), 52);
        assert_eq!(offset_of!(PadSharedV1, proxy_pid), 60);
        assert_eq!(offset_of!(PadSharedV1, proxy_calls), 64);
        assert_eq!(offset_of!(PadSharedV1, proxy_flags), 68);
        assert_eq!(offset_of!(PadSharedV1, reserved), 72);
        // reserved[8] 正好填满 104 字节。
        assert_eq!(off::RESERVED + size_of::<[u32; 8]>(), STRUCT_SIZE);
    }

    #[test]
    fn roundtrip_struct_bytes() {
        let mut v = PadSharedV1::default();
        // packed 字段只能经非对齐写赋值。
        unsafe {
            std::ptr::write_unaligned(std::ptr::addr_of_mut!(v.magic), MAGIC);
            std::ptr::write_unaligned(std::ptr::addr_of_mut!(v.version), VERSION);
            std::ptr::write_unaligned(std::ptr::addr_of_mut!(v.seq), 42);
            std::ptr::write_unaligned(std::ptr::addr_of_mut!(v.buttons), buttons::A);
        }
        let bytes = v.to_bytes();
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), MAGIC);
        assert_eq!(i64::from_le_bytes(bytes[12..20].try_into().unwrap()), 42);
        assert_eq!(
            u16::from_le_bytes(bytes[40..42].try_into().unwrap()),
            buttons::A
        );
        let back = PadSharedV1::from_bytes(&bytes);
        assert!(back.header_valid());
        assert_eq!(back.state().buttons, buttons::A);
    }

    #[test]
    fn seqlock_publish_read_roundtrip() {
        let mut buf = fresh_buffer();
        let s1 = PadState {
            buttons: buttons::A | buttons::DPAD_UP,
            left_trigger: 255,
            right_trigger: 0,
            thumb_lx: -31000,
            thumb_ly: 1234,
            thumb_rx: 0,
            thumb_ry: -999,
        };
        let seq = {
            let mut w = PadWriter::new(&mut buf).unwrap();
            w.init(1234);
            w.set_targets(TARGET_GLOBAL);
            w.set_active(true, false);
            w.heartbeat(10_000);
            w.publish(&s1)
        };
        assert_eq!(seq, 2, "第一次发布应从 0 → 1（奇）→ 2（偶）");
        assert_eq!(seq % 2, 0);

        {
            let r = PadReader::new(&buf).unwrap();
            let snap = r.read_snapshot().expect("稳定期应读到快照");
            assert!(snap.header_valid());
            assert!(snap.is_active());
            assert!(snap.heartbeat_fresh(10_500, HEARTBEAT_TIMEOUT_MS));
            assert!(!snap.heartbeat_fresh(12_000, HEARTBEAT_TIMEOUT_MS));
            assert_eq!(snap.state(), s1);
        }

        // 第二次发布：序列号 +2，状态更新，旧快照不再出现。
        // 写者重建用 resume（不重置头部），验证 seq 从内存正确恢复。
        let s2 = PadState::neutral().with_button(buttons::B);
        let seq2 = {
            let mut w = PadWriter::resume(&mut buf).unwrap();
            assert_eq!(w.seq(), 2);
            w.publish(&s2)
        };
        assert_eq!(seq2, 4);
        {
            let r = PadReader::new(&buf).unwrap();
            let snap2 = r.read_snapshot().unwrap();
            assert_eq!(snap2.state(), s2);
        }
        assert_eq!(i64::from_le_bytes(buf[12..20].try_into().unwrap()), 4);
    }

    #[test]
    fn reader_rejects_torn_write() {
        let mut buf = fresh_buffer();
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(7);
        let good = PadState::neutral().with_button(buttons::X);
        w.publish(&good);

        // 模拟写侧死在写一半：seq 为奇数、载荷已被部分改写。
        buf[12..20].copy_from_slice(&3i64.to_le_bytes());
        buf[40..42].copy_from_slice(&buttons::Y.to_le_bytes());
        let torn = {
            let r = PadReader::new(&buf).unwrap();
            r.read_snapshot().is_none()
        };
        assert!(torn, "奇数 seq 必须拒绝快照");

        // 写侧完成：seq 扶正为偶数后，读到的必须是新状态而非撕裂混合。
        buf[12..20].copy_from_slice(&4i64.to_le_bytes());
        let snap = {
            let r = PadReader::new(&buf).unwrap();
            r.read_snapshot().unwrap()
        };
        assert_eq!(snap.state().buttons, buttons::Y);
    }

    #[test]
    fn init_normalizes_odd_seq() {
        let mut buf = fresh_buffer();
        // 上一任写者死在写一半，留下奇数 seq。
        buf[12..20].copy_from_slice(&5i64.to_le_bytes());
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(9);
        assert_eq!(w.seq(), 6);
        assert_eq!(i64::from_le_bytes(buf[12..20].try_into().unwrap()), 6);
        // 偶数 seq 不动。
        let mut buf2 = fresh_buffer();
        buf2[12..20].copy_from_slice(&8i64.to_le_bytes());
        let mut w2 = PadWriter::new(&mut buf2).unwrap();
        w2.init(9);
        assert_eq!(w2.seq(), 8);
    }

    #[test]
    fn init_clears_stale_proxy_telemetry() {
        let mut buf = fresh_buffer();
        buf[52..60].copy_from_slice(&9999i64.to_le_bytes()); // 旧 proxy_seen_ms
        buf[60..64].copy_from_slice(&4242u32.to_le_bytes()); // 旧 proxy_pid
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(1);
        assert!(
            !w.proxy_seen(10_000, 3000),
            "重启后旧遥测必须清零，不得误判代理在线"
        );
        assert_eq!(i64::from_le_bytes(buf[52..60].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(buf[60..64].try_into().unwrap()), 0);
    }

    #[test]
    fn panic_release_clears_active_and_neutralizes() {
        let mut buf = fresh_buffer();
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(1);
        w.set_active(true, false);
        w.publish(&PadState::neutral().with_button(buttons::A));
        assert!(w.is_owned(1));

        assert!(!w.release_confirmed());
        w.panic_release();
        assert!(w.release_confirmed());
        assert!(!w.is_owned(1));
        let flags = u32::from_le_bytes(buf[32..36].try_into().unwrap());
        assert_eq!(flags & FLAG_ACTIVE, 0);
        assert_ne!(flags & FLAG_PANIC, 0);
        let r = PadReader::new(&buf).unwrap();
        assert_eq!(r.read_snapshot().unwrap().state(), PadState::neutral());
    }

    #[test]
    fn paused_reclaim_requires_matching_inactive_neutral_owner_and_epoch() {
        let mut buf = fresh_buffer();
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(7);
        w.set_targets(TARGET_GLOBAL);
        w.set_active(true, false);
        assert!(!w.reclaim_paused(7, 0, TARGET_GLOBAL));
        w.panic_release();
        let epoch = w.owner_epoch(7).unwrap();
        assert!(!w.reclaim_paused(8, epoch, TARGET_GLOBAL));
        assert!(!w.reclaim_paused(7, epoch.wrapping_add(1), TARGET_GLOBAL));
        assert!(w.release_confirmed());
        assert!(w.reclaim_paused(7, epoch, TARGET_GLOBAL));
        assert!(w.is_owned(7));
        w.panic_release();
        assert!(w.release_confirmed());
    }

    #[test]
    fn panic_release_remains_inactive_even_if_heartbeat_or_payload_is_written() {
        let mut buf = fresh_buffer();
        let mut w = PadWriter::new(&mut buf).unwrap();
        w.init(7);
        w.set_targets(TARGET_GLOBAL);
        w.set_active(true, false);
        w.heartbeat(5_000);
        w.publish(&PadState::neutral().with_button(buttons::A));
        w.panic_release();
        w.heartbeat(5_200);
        w.publish(&PadState::neutral());
        assert!(w.release_confirmed());
        assert!(!w.is_owned(7));
        let seq = w.seq();
        w.reclaim(7, TARGET_GLOBAL, &PadState::neutral());
        assert!(w.is_owned(7));
        assert_eq!(w.seq(), seq.wrapping_add(2));
        let snapshot = PadReader::new(&buf).unwrap().read_snapshot().unwrap();
        assert_eq!(snapshot.state(), PadState::neutral());
        let flags = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(snapshot.flags)) };
        assert_eq!(flags, FLAG_ACTIVE | FLAG_READY);
    }

    #[test]
    fn payload_range_is_12_bytes_not_16() {
        // 载荷只有 12 字节（40..52）；52..60 是代理回写的 proxy_seen_ms，
        // 按 PAYLOAD 整块拷贝绝不能越过 52。
        assert_eq!(off::PAYLOAD, 40..52);
        assert_eq!(off::PAYLOAD.len(), 12);
        assert_eq!(off::PROXY_SEEN_MS, off::PAYLOAD.end);
    }

    #[test]
    fn seq_wrapping_at_i64_max_does_not_panic() {
        let mut buf = fresh_buffer();
        buf[12..20].copy_from_slice(&i64::MAX.to_le_bytes());
        let mut w = PadWriter::resume(&mut buf).unwrap();
        // i64::MAX 是奇数，扶正为 wrapping_add 后得 i64::MIN（偶数），不 panic。
        assert_eq!(w.seq(), i64::MIN);
        // publish 两次 wrapping_add 也不 panic。
        w.publish(&PadState::neutral());
        assert_eq!(w.seq(), i64::MIN.wrapping_add(2));
    }

    #[test]
    fn writer_rejects_wrong_size() {
        let mut small = [0u8; 103];
        assert!(matches!(PadWriter::new(&mut small), Err(103)));
        let big = [0u8; 105];
        assert!(matches!(PadReader::new(&big), Err(105)));
    }

    #[test]
    fn heartbeat_fresh_rejects_future_timestamp() {
        let mut buf = fresh_buffer();
        {
            let mut w = PadWriter::new(&mut buf).unwrap();
            w.init(1);
            w.set_active(true, false);
            w.heartbeat(5_000);
        }
        let r = PadReader::new(&buf).unwrap();
        let snap = r.read_snapshot().unwrap();
        assert!(!snap.heartbeat_fresh(4_999, 1_500));
        assert!(snap.heartbeat_fresh(5_000, 1_500));
        assert!(snap.heartbeat_fresh(6_500, 1_500));
        assert!(!snap.heartbeat_fresh(6_501, 1_500));
    }

    #[test]
    fn init_clears_stale_payload_and_panic_release_clears_active() {
        let mut buf = fresh_buffer();
        // Simulate stale non-neutral payload + typed counters left by a crash.
        buf[off::PAYLOAD.start..off::PAYLOAD.end].fill(0xAA);
        buf[off::PROXY_STATE_CALLS..off::PROXY_STATE_CALLS + 4].copy_from_slice(&42u32.to_le_bytes());
        buf[off::PROXY_QUERY_CALLS..off::PROXY_QUERY_CALLS + 4].copy_from_slice(&9u32.to_le_bytes());
        buf[off::PROXY_SET_STATE_CALLS..off::PROXY_SET_STATE_CALLS + 4].copy_from_slice(&3u32.to_le_bytes());
        buf[off::PROXY_LAST_SERVED_SEQ..off::PROXY_LAST_SERVED_SEQ + 4].copy_from_slice(&88u32.to_le_bytes());
        {
            let mut w = PadWriter::new(&mut buf).unwrap();
            w.init(8);
            let reply = w.proxy_reply();
            assert_eq!(reply.state_calls, 0);
            assert_eq!(reply.query_calls, 0);
            assert_eq!(reply.set_state_calls, 0);
            assert_eq!(reply.last_served_seq, 0);
            w.set_active(true, false);
            w.publish(&PadState::neutral().with_button(buttons::A));
            w.panic_release();
        }
        let flags_after = u32::from_le_bytes(buf[off::FLAGS..off::FLAGS + 4].try_into().unwrap());
        assert_eq!(flags_after & FLAG_ACTIVE, 0);
        assert_ne!(flags_after & FLAG_PANIC, 0);
        let r = PadReader::new(&buf).unwrap();
        assert_eq!(r.read_snapshot().unwrap().state(), PadState::neutral());
    }

    #[test]
    fn proxy_reply_reads_u64_seen_ms_across_49d_rollover_and_rejects_future() {
        let mut buf = fresh_buffer();
        let expected: u64 = 0x0000_0001_0000_0042;
        buf[off::PROXY_SEEN_MS..off::PROXY_SEEN_MS + 4]
            .copy_from_slice(&(expected as u32).to_le_bytes());
        buf[off::PROXY_SEEN_MS + 4..off::PROXY_SEEN_MS + 8]
            .copy_from_slice(&((expected >> 32) as u32).to_le_bytes());
        let reply = PadWriter::new(&mut buf).unwrap().proxy_reply();
        assert_eq!(reply.seen_at_ms, Some(expected));
        assert_eq!(reply.age_ms(expected - 1), None);
        assert!(!reply.fresh(expected - 1, 1500));
        assert!(!reply.observed_after(expected - 10, expected - 1));
        assert_eq!(reply.age_ms(expected + 100), Some(100));
        assert!(reply.fresh(expected + 100, 1500));
    }

    #[test]
    fn proxy_reply_handles_unaligned_slices_at_offsets_1_2_3() {
        #[repr(align(4))]
        struct AlignedBuf([u8; STRUCT_SIZE + 4]);
        let expected: u64 = 0x0000_0001_0000_0042;
        for rem in 0..4usize {
            let mut backing = AlignedBuf([0u8; STRUCT_SIZE + 4]);
            let slice = &mut backing.0[rem..rem + STRUCT_SIZE];
            assert_eq!((slice.as_ptr() as usize) % 4, rem);
            slice[off::PROXY_SEEN_MS..off::PROXY_SEEN_MS + 4]
                .copy_from_slice(&(expected as u32).to_le_bytes());
            slice[off::PROXY_SEEN_MS + 4..off::PROXY_SEEN_MS + 8]
                .copy_from_slice(&((expected >> 32) as u32).to_le_bytes());
            slice[off::PROXY_PID..off::PROXY_PID + 4].copy_from_slice(&777u32.to_le_bytes());
            slice[off::PROXY_CALLS..off::PROXY_CALLS + 4].copy_from_slice(&99u32.to_le_bytes());
            let reply = PadWriter::new(slice).unwrap().proxy_reply();
            assert_eq!(reply.seen_at_ms, Some(expected), "rem={rem}");
            assert_eq!(reply.pid, 777, "rem={rem}");
            assert_eq!(reply.calls, 99, "rem={rem}");
        }
    }
}
