//! UDP 端口 → 拥有者进程的映射（与 C# `UdpSocketMap` 同口径）。
//!
//! 为什么需要它：Npcap 抓包拿到的是「网卡上的所有 UDP 流量」，和进程没有
//! 绑定关系。用这张表把抓到的流按「本地端口是否属于 eFootball.exe」过一次，
//! 剩下来的才是游戏的连接；加速器隧道端口另认（UU/迅游的流量全挂在
//! accservice 这类服务进程的端口上）。
//!
//! Windows 上用 iphlpapi `GetExtendedUdpTable`（OwnerPid，非管理员可用）与
//! Toolhelp 进程枚举；Linux 上提供同名空实现（返回空集合）。

use std::collections::HashSet;
use std::net::IpAddr;

#[cfg(windows)]
use std::collections::HashMap;

/// 游戏进程名（国际服主程序 eFootball.exe；其余为各渠道/旧版命名）。
pub const GAME_PROCESS_NAMES: [&str; 3] = ["eFootball", "eFootballSteam", "eFootball2024"];

/// 加速器 / 代理类进程：它们自己和加速节点之间的 UDP 流不是对局流量。
/// 与 C# `UdpSocketMap.AcceleratorProcessNames` 逐项一致（24 个）。
pub const ACCELERATOR_PROCESS_NAMES: [&str; 24] = [
    "uu",
    "accservice",
    "uu_launcher",
    "uu_ball",
    "uu_cloudsyn",
    "uu_repair",
    "xlacc",
    "xunyou",
    "xyclient",
    "xyplatform",
    "xydaemon",
    "netch",
    "clash",
    "Clash for Windows",
    "v2ray",
    "v2rayN",
    "sing-box",
    "wireguard",
    "SSTap",
    "Netch",
    "Speedify",
    "ExitLag",
    "wtfast",
    "booster",
];

/// 游戏进程当前打开的本地 UDP 端口集合（抓包过滤用）。
#[cfg(windows)]
pub fn game_ports() -> HashSet<u16> {
    let (game, _) = cached_ports();
    game
}

/// 加速器「隧道」端口集合。
#[cfg(windows)]
pub fn accelerator_ports() -> HashSet<u16> {
    let (_, relay) = cached_ports();
    relay
}

/// 当前在跑的游戏 PID 列表（0 个 = 游戏没开）。
#[cfg(windows)]
pub fn game_pids() -> Vec<u32> {
    let snapshot = process_snapshot();
    GAME_PROCESS_NAMES
        .into_iter()
        .flat_map(|name| matching_pids(&snapshot, name))
        .collect()
}

/// 正在运行的加速器/代理进程名（空 = 没有）。命中 5 秒缓存。
#[cfg(windows)]
pub fn running_accelerators() -> Vec<String> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let now = Instant::now();
    if let Ok(guard) = CACHE.lock() {
        if let Some((at, names)) = guard.as_ref() {
            if now.duration_since(*at) < Duration::from_secs(5) {
                return names.clone();
            }
        }
    }
    let snapshot = process_snapshot();
    // Preserve configured display ordering and aliases.
    let hit: Vec<String> = ACCELERATOR_PROCESS_NAMES
        .into_iter()
        .filter(|name| matching_pids(&snapshot, name).next().is_some())
        .map(str::to_string)
        .collect();
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((now, hit.clone()));
    }
    hit
}

/// 本机 IPv4 地址集合（判断抓到的包是发出去还是收进来的）。
#[cfg(windows)]
pub fn local_ipv4() -> HashSet<IpAddr> {
    use std::net::UdpSocket;
    let mut set: HashSet<IpAddr> = [IpAddr::from([127, 0, 0, 1])].into();
    for ip in adapter_ipv4_addrs() {
        set.insert(ip);
    }
    // UDP connect 定出口 IP（与 capture::primary_local_ip 同口径）。
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:65530").is_ok() {
            if let Ok(local) = sock.local_addr() {
                set.insert(local.ip());
            }
        }
    }
    set
}

/// 给定 PID 返回进程名（找不到返回 `None`）。
#[cfg(windows)]
pub fn process_name_of_pid(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        let mut found = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == pid {
                    found = Some(wide_to_string(&entry.szExeFile));
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// 按进程名（不含 `.exe`，大小写不敏感）查 PID 列表。`game_ping` 也用它。
#[cfg(windows)]
pub(crate) fn process_ids_by_name(name: &str) -> Vec<u32> {
    matching_pids(&process_snapshot(), name).collect()
}

#[cfg(any(windows, test))]
fn matching_pids<'a>(snapshot: &'a [(u32, String)], name: &str) -> impl Iterator<Item = u32> + 'a {
    let want = name.strip_suffix(".exe").unwrap_or(name).to_lowercase();
    snapshot
        .iter()
        .filter_map(move |(pid, base)| (base == &want).then_some(*pid))
}

#[cfg(windows)]
fn process_snapshot() -> Vec<(u32, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let exe = wide_to_string(&entry.szExeFile);
                let base = exe
                    .strip_suffix(".exe")
                    .or_else(|| exe.strip_suffix(".EXE"))
                    .unwrap_or(&exe)
                    .to_lowercase();
                out.push((entry.th32ProcessID, base));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// 某进程主模块（exe 自身）的基址；`game_ping` 的 `module_offset` 相对它计算。
#[cfg(windows)]
pub(crate) fn process_base_address(pid: u32) -> Option<usize> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) else {
            return None;
        };
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..MODULEENTRY32W::default()
        };
        let base = if Module32FirstW(snap, &mut entry).is_ok() {
            Some(entry.modBaseAddr as usize)
        } else {
            None
        };
        let _ = CloseHandle(snap);
        base
    }
}

/// 端口表 2 秒节流：游戏/加速器端口一起刷、一起缓存。
#[cfg(windows)]
fn cached_ports() -> (HashSet<u16>, HashSet<u16>) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type PortsCache = Option<(Instant, HashSet<u16>, HashSet<u16>)>;
    static CACHE: Mutex<PortsCache> = Mutex::new(None);
    let now = Instant::now();
    if let Ok(guard) = CACHE.lock() {
        if let Some((at, game, relay)) = guard.as_ref() {
            if now.duration_since(*at) < Duration::from_secs(2) {
                return (game.clone(), relay.clone());
            }
        }
    }
    let port_to_pid = port_to_pid();
    let snapshot = process_snapshot();
    let game_pids: HashSet<u32> = GAME_PROCESS_NAMES
        .iter()
        .flat_map(|n| matching_pids(&snapshot, n))
        .collect();
    let accel_pids: HashSet<u32> = ACCELERATOR_PROCESS_NAMES
        .iter()
        .flat_map(|n| matching_pids(&snapshot, n))
        .collect();
    let mut game = HashSet::new();
    let mut relay = HashSet::new();
    for (port, pid) in &port_to_pid {
        if game_pids.contains(pid) {
            game.insert(*port);
        }
        if accel_pids.contains(pid) {
            relay.insert(*port);
        }
    }
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((now, game.clone(), relay.clone()));
    }
    (game, relay)
}

/// 本地 UDP 端口 → PID（IPv4）。失败返回空表（调用方按「未绑定进程」降级处理）。
#[cfg(windows)]
fn port_to_pid() -> HashMap<u16, u32> {
    use windows::Win32::NetworkManagement::IpHelper::{GetExtendedUdpTable, UDP_TABLE_OWNER_PID};
    use windows::Win32::Networking::WinSock::AF_INET;
    let mut map = HashMap::new();
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut size: u32 = 0;
    for _ in 0..4 {
        if size == 0 {
            let probe = unsafe {
                GetExtendedUdpTable(
                    None,
                    &mut size,
                    false,
                    AF_INET.0 as u32,
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            };
            if (probe != ERROR_INSUFFICIENT_BUFFER && probe != 0) || size <= 4 {
                return map;
            }
        }
        let mut buf = vec![0u8; size as usize];
        let rc = unsafe {
            GetExtendedUdpTable(
                Some(buf.as_mut_ptr().cast::<std::ffi::c_void>()),
                &mut size,
                false,
                AF_INET.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            )
        };
        if rc == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if rc != 0 {
            return map;
        }
        if buf.len() < 4 {
            return map;
        }
        let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        for i in 0..count {
            let off = 4 + i * 12;
            if off + 12 > buf.len() {
                break;
            }
            // MIB_UDPROW_OWNER_PID：dwLocalAddr(4) + dwLocalPort(4) + dwOwningPid(4)。
            // dwLocalPort：低 16 位是网络字节序的端口号（与 C# 的换字节一致）。
            let port_raw =
                u32::from_le_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
            let port = (((port_raw & 0xFF) << 8) | ((port_raw >> 8) & 0xFF)) as u16;
            let pid =
                u32::from_le_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]);
            if port != 0 {
                map.insert(port, pid);
            }
        }
        return map;
    }
    map
}

/// 网卡单播 IPv4 地址（`GetAdaptersAddresses`）。
#[cfg(windows)]
fn adapter_ipv4_addrs() -> Vec<IpAddr> {
    use std::mem::{size_of, MaybeUninit};
    use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GET_ADAPTERS_ADDRESSES_FLAGS, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::Networking::WinSock::AF_INET;
    let mut out = Vec::new();
    let mut size: u32 = 0;
    let rc = unsafe {
        GetAdaptersAddresses(
            AF_INET.0 as u32,
            GET_ADAPTERS_ADDRESSES_FLAGS(0),
            None,
            None,
            &mut size,
        )
    };
    if rc != ERROR_BUFFER_OVERFLOW.0 || size == 0 {
        return out;
    }
    let capacity = (size as usize).div_ceil(size_of::<IP_ADAPTER_ADDRESSES_LH>());
    let mut buf = Vec::<MaybeUninit<IP_ADAPTER_ADDRESSES_LH>>::with_capacity(capacity);
    let rc = unsafe {
        GetAdaptersAddresses(
            AF_INET.0 as u32,
            GET_ADAPTERS_ADDRESSES_FLAGS(0),
            None,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
        )
    };
    if rc != 0 {
        return out;
    }
    // SAFETY：buf 即 IP_ADAPTER_ADDRESSES_LH 链表首节点；链表由系统分配，字段按
    // windows crate 的布局读取，只读 FirstUnicastAddress/Next 与 sockaddr。
    unsafe {
        let mut cur =
            buf.as_ptr()
                .cast::<windows::Win32::NetworkManagement::IpHelper::IP_ADAPTER_ADDRESSES_LH>();
        while !cur.is_null() {
            let adapter = &*cur;
            let mut uni = adapter.FirstUnicastAddress;
            while !uni.is_null() {
                let u = &*uni;
                let sa = u.Address.lpSockaddr;
                if !sa.is_null() && (*sa).sa_family == AF_INET {
                    let d = (*sa).sa_data;
                    // SOCKADDR.sa_data 为 [CHAR; 14]（i8），地址字节在 [2..6]。
                    out.push(IpAddr::from([
                        d[2] as u8, d[3] as u8, d[4] as u8, d[5] as u8,
                    ]));
                }
                uni = u.Next;
            }
            cur = adapter.Next;
        }
    }
    out
}

#[cfg(windows)]
fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

// ---------------------------------------------------------------------------
// Linux 空实现：同名函数，返回空集合（抓包/端口映射只在 Windows 上有意义）。
// ---------------------------------------------------------------------------

/// 游戏进程当前打开的本地 UDP 端口集合（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn game_ports() -> HashSet<u16> {
    HashSet::new()
}

/// 加速器「隧道」端口集合（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn accelerator_ports() -> HashSet<u16> {
    HashSet::new()
}

/// 当前在跑的游戏 PID 列表（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn game_pids() -> Vec<u32> {
    Vec::new()
}

/// 正在运行的加速器/代理进程名（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn running_accelerators() -> Vec<String> {
    Vec::new()
}

/// 本机 IPv4 地址集合（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn local_ipv4() -> HashSet<IpAddr> {
    HashSet::new()
}

/// 给定 PID 返回进程名（Linux：空）。
#[cfg(not(windows))]
#[must_use]
pub fn process_name_of_pid(_pid: u32) -> Option<String> {
    None
}

#[cfg(test)]
mod process_snapshot_tests {
    use super::*;

    #[test]
    fn matching_preserves_order_and_case_insensitive_aliases() {
        let snapshot = vec![
            (2, "uu".to_string()),
            (5, "netch".to_string()),
            (7, "uu".to_string()),
        ];
        assert_eq!(
            matching_pids(&snapshot, "UU.exe").collect::<Vec<_>>(),
            vec![2, 7]
        );
        assert_eq!(
            matching_pids(&snapshot, "Netch").collect::<Vec<_>>(),
            vec![5]
        );
        assert!(matching_pids(&snapshot, "unlisted").next().is_none());
    }
}
