//! ICMP 回显（Windows iphlpapi；Linux 上直接返回 [`NetError::NotSupported`]）。
//!
//! 与 C# `NetworkProbe.IcmpPing` 同口径：32 字节 payload、默认超时 1500ms、
//! RTT 取回包偏移 8 处的 `RoundTripTime`，先校验偏移 4 处的 `Status` 为 0。
//! Linux 上不用原始套接字（需 root），也不调外部 `ping` 命令。

use std::net::IpAddr;
use std::time::Duration;

use crate::error::NetError;

/// ICMP 回显延迟（毫秒）。
///
/// - 成功返回 RTT（≥0）；
/// - 超时 / 无回包 / 对端拒回返回 `Ok(-1)`（与 C# 一致，调用方按失败计）；
/// - 仅在平台不支持（Linux）或地址不是 IPv4 时返回 `Err`。
#[cfg(windows)]
pub fn icmp_ping(ip: IpAddr, timeout: Duration) -> Result<i32, NetError> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::NetworkManagement::IpHelper::{
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    };

    let IpAddr::V4(v4) = ip else {
        return Err(NetError::NotSupported("ICMP 仅支持 IPv4".to_string()));
    };
    // C#：BitConverter.ToUInt32(地址字节, 0)，小端机上即地址字节的 LE 解释。
    let dest = u32::from_le_bytes(v4.octets());
    let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);

    let handle: HANDLE = unsafe { IcmpCreateFile() }
        .map_err(|_| NetError::Unavailable("IcmpCreateFile 失败".to_string()))?;
    let payload = [0u8; 32];
    let mut reply = [0u8; 128];
    let n = unsafe {
        IcmpSendEcho(
            handle,
            dest,
            payload.as_ptr().cast::<c_void>(),
            payload.len() as u16,
            None,
            reply.as_mut_ptr().cast::<c_void>(),
            reply.len() as u32,
            timeout_ms,
        )
    };
    let rtt = if n == 0 {
        -1
    } else {
        // ICMP_ECHO_REPLY：Address(0-3) + Status(4-7) + RoundTripTime(8-11)。
        let status = u32::from_le_bytes([reply[4], reply[5], reply[6], reply[7]]);
        if status != 0 {
            -1
        } else {
            u32::from_le_bytes([reply[8], reply[9], reply[10], reply[11]]) as i32
        }
    };
    let _ = unsafe { IcmpCloseHandle(handle) };
    Ok(rtt)
}

/// Linux 上 ICMP 不可用：不走原始套接字（需 root），也不调外部 `ping` 命令。
#[cfg(not(windows))]
pub fn icmp_ping(_ip: IpAddr, _timeout: Duration) -> Result<i32, NetError> {
    Err(NetError::NotSupported(
        "ICMP 仅 Windows（iphlpapi）".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(not(windows))]
    fn linux_icmp_returns_not_supported() {
        use super::*;
        let err = icmp_ping(IpAddr::from([8, 8, 8, 8]), Duration::from_millis(1500))
            .expect_err("Linux 上 ICMP 应返回 NotSupported");
        assert!(matches!(err, NetError::NotSupported(_)));
        assert!(err.to_string().contains("仅 Windows"));
    }
}
