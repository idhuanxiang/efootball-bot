//! 命名共享内存映射（Windows-only）：`Local\EfootballBot-Intl.Pad.v1`。
//!
//! 写法复用 `历史 C 版侧车共享帧环实现` 的 `FrameRing` 模式：
//! `CreateFileMappingW(INVALID_HANDLE_VALUE, PAGE_READWRITE)` 建页文件映射 →
//! `MapViewOfFile(FILE_MAP_ALL_ACCESS)` 取视图 → 视图首地址即 104 字节
//! `PadSharedV1` 缓冲区，交给 [`PadWriter`](crate::pad::PadWriter) /
//! [`PadReader`](crate::pad::PadReader) 做 seqlock 读写。
//!
//! 心跳计时：调用方用 [`tick_ms`]（`GetTickCount64`，与 C# `Environment.TickCount64`
//! 同源）每 200 ms 调一次 [`PadWriter::heartbeat`](crate::pad::PadWriter::heartbeat)。

use std::io;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, FILE_MAP_READ,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::pad::{PadWriter, SHM_NAME, STRUCT_SIZE};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 当前 tick 计数（ms），与 C# `Environment.TickCount64` 同源，供心跳使用。
#[must_use]
pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// Inspect an existing mapping without creating it, taking ownership, or
/// invoking the writer's cleanup on drop. Intended for status/readiness only.
fn with_existing_reader<T>(name: &str, read: impl FnOnce(&crate::pad::PadReader<'_>) -> Option<T>) -> Option<T> {
    let n = wide(name);
    let handle = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(n.as_ptr())) }.ok()?;
    let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, STRUCT_SIZE) };
    let snapshot = if view.Value.is_null() {
        None
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(view.Value.cast::<u8>(), STRUCT_SIZE) };
        let reader = crate::pad::PadReader::new(bytes).ok();
        let result = reader.and_then(|r| read(&r));
        unsafe { let _ = UnmapViewOfFile(view); }
        result
    };
    unsafe { let _ = CloseHandle(handle); }
    snapshot
}

/// Use writer-seqlock only for ABI identity, and the independent
/// telemetry reader for PID/seen time. Two matching observations prevent
/// a concurrent change from being treated as a known handshake.
pub fn existing_proxy_reply(name: &str) -> Option<crate::pad::ProxyReply> {
    with_existing_reader(name, |reader| {
        let header = reader.read_snapshot()?;
        if !header.header_valid() || header.struct_size != STRUCT_SIZE as u32 {
            return None;
        }
        for _ in 0..3 {
            let first = reader.proxy_reply();
            let second = reader.proxy_reply();
            if first.pid == second.pid && first.seen_at_ms == second.seen_at_ms
                && first.state_calls > 0 && second.state_calls > 0 {
                let after = reader.read_snapshot()?;
                if after.header_valid() && after.struct_size == STRUCT_SIZE as u32
                    && after.writer_pid == header.writer_pid {
                    return Some(second);
                }
            }
        }
        None
    })
}

/// `PadSharedV1` 的命名共享内存映射（创建/打开 + 视图），RAII 释放。
pub struct PadSharedMapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    base: *mut u8,
}

// 单写者 + 进程外读者，内部只有句柄与裸指针，手动声明可跨线程传递
//（与 `FrameRing` 相同的做法）。
unsafe impl Send for PadSharedMapping {}

impl PadSharedMapping {
    /// 创建或打开同名映射（与 C# `MemoryMappedFile.CreateOrOpen(name, 104)` 一致）。
    ///
    /// # Errors
    /// 映射创建或视图映射失败时返回 Win32 错误。
    pub fn create_or_open(name: &str) -> io::Result<Self> {
        let n = wide(name);
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                STRUCT_SIZE as u32,
                PCWSTR(n.as_ptr()),
            )
        }
        .map_err(|e| io::Error::other(format!("CreateFileMappingW({name}) 失败: {e}")))?;
        Self::from_handle(handle, name)
    }

fn from_handle(handle: HANDLE, name: &str) -> io::Result<Self> {
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, STRUCT_SIZE) };
        if view.Value.is_null() {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(io::Error::other(format!("MapViewOfFile({name}) 失败")));
        }
        Ok(Self {
            handle,
            view,
            base: view.Value as *mut u8,
        })
    }

    /// 默认名 [`SHM_NAME`] 的创建或打开。
    ///
    /// # Errors
    /// 见 [`PadSharedMapping::create_or_open`]。
    pub fn create_or_open_default() -> io::Result<Self> {
        Self::create_or_open(SHM_NAME)
    }

    /// 写侧视图：独占这块 104 字节缓冲区做 seqlock 发布。
    pub fn writer(&mut self) -> PadWriter<'_> {
        let buf = unsafe { std::slice::from_raw_parts_mut(self.base, STRUCT_SIZE) };
        // 长度恒为 STRUCT_SIZE，`new` 不会失败。
        PadWriter::new(buf).expect("PadSharedMapping 视图长度恒为 104")
    }

}

impl Drop for PadSharedMapping {
    fn drop(&mut self) {
        if !self.base.is_null() && self.writer().is_owned(std::process::id()) {
            // This is the emergency path, after the original writer was
            // dropped. Continue the mapped sequence rather than starting
            // at 0, which could duplicate a previously served sequence.
            let buf = unsafe { std::slice::from_raw_parts_mut(self.base, STRUCT_SIZE) };
            if let Ok(mut w) = PadWriter::resume(buf) {
                w.panic_release();
            }
        }
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{buttons, PadReader, PadState, TARGET_GLOBAL};

    #[test]
    fn readonly_existing_snapshot_never_creates_or_releases_a_mapping() {
        let name = format!(r"Local\EfootballBot-Test.ReadOnly.{}.{}", std::process::id(), tick_ms());
        assert!(with_existing_reader(&name, |r| r.read_snapshot()).is_none());
        let mut mapping = PadSharedMapping::create_or_open(&name).unwrap();
        let mut w = mapping.writer();
        w.init(std::process::id());
        w.set_active(true, false);
        w.publish(&PadState::neutral().with_button(buttons::A));
        let before = w.seq();
        let snap = with_existing_reader(&name, |r| r.read_snapshot()).unwrap();
        assert!(snap.is_active());
        assert_eq!(snap.state(), PadState::neutral().with_button(buttons::A));
        assert!(w.is_owned(std::process::id()));
        assert_eq!(w.seq(), before);
        w.panic_release();
        assert!(!with_existing_reader(&name, |r| r.read_snapshot()).unwrap().is_active());
    }

    #[test]
    fn emergency_mapping_drop_finishes_existing_sequence() {
        // Separate, disposable name: never open the game's live mapping.
        let name = format!(r"Local\EfootballBot-Test.Drop.{}.{}", std::process::id(), tick_ms());
        let mut mapping = PadSharedMapping::create_or_open(&name).unwrap();
        let observer = PadSharedMapping::create_or_open(&name).unwrap();
        let previous = {
            let mut writer = mapping.writer();
            writer.init(std::process::id());
            writer.set_targets(TARGET_GLOBAL);
            writer.set_active(true, false);
            writer.heartbeat(tick_ms());
            writer.publish(&PadState::neutral());
            writer.publish(&PadState::neutral().with_button(buttons::A))
        };
        drop(mapping);
        let buf = unsafe { std::slice::from_raw_parts(observer.base, STRUCT_SIZE) };
        let snapshot = PadReader::new(buf).unwrap().read_snapshot().unwrap();
        let seq = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(snapshot.seq)) };
        assert_eq!(seq, previous.wrapping_add(2));
        assert!(!snapshot.is_active());
        assert_eq!(snapshot.state(), PadState::neutral());
    }
}
