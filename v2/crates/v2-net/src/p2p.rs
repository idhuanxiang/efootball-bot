//! 强制 P2P 匹配（移植自 xjbt forceP2P 的 PORT ONLY 模式，20260813 版默认模式）。
//!
//! 原理：屏蔽游戏到测速服务器的 UDP 目标端口（5521/10000/30000/50000），
//! 游戏判定无法服务器转发，只能给出点对点（P2P）对手。用 Windows 防火墙
//! 出站规则实现：不随包驱动、不触发杀软误报，规则绑定 eFootball.exe，删除即还原。
//! 可选 TCP 规则：出站 TCP 30000-35000,5736，压掉 TCP 对战模式，进一步逼向 P2P。
//! P2P 匹配等待会明显变长，务必可一键关闭。
//!
//! Windows 上经 `std::process::Command` 直接调 `netsh`（无 shell、3 秒超时）；
//! Linux 上提供同名空实现（`enable`/`disable` 返回 `NotSupported`）。

use crate::error::NetError;

/// UDP 规则名。
pub const UDP_RULE_NAME: &str = "efootball-bot-p2p-udp";
/// TCP 规则名。
pub const TCP_RULE_NAME: &str = "efootball-bot-p2p-tcp";
/// 测速/服务器转发端口（UDP 出站）。
pub const UDP_PORTS: &str = "5521,10000,30000,50000";
/// TCP 服务器模式端口段（可选，默认不加）。
pub const TCP_PORTS: &str = "30000-35000,5736";

/// UDP 规则是否已存在（实读 netsh，不读配置）。
#[cfg(windows)]
#[must_use]
pub fn is_enabled() -> bool {
    rule_exists(UDP_RULE_NAME)
}

/// TCP 规则是否已存在。
#[cfg(windows)]
#[must_use]
pub fn tcp_enabled() -> bool {
    rule_exists(TCP_RULE_NAME)
}

#[cfg(windows)]
fn rule_exists(name: &str) -> bool {
    matches!(query_owned_rules(), Ok(rules) if rules.contains(&name))
}

#[cfg(any(windows, test))]
fn parse_owned_rules(output: &str) -> Vec<&'static str> {
    [UDP_RULE_NAME, TCP_RULE_NAME]
        .into_iter()
        .filter(|name| {
            output.lines().any(|line| {
                line.split_once([':', '：'])
                    .is_some_and(|(_, value)| value.trim().eq_ignore_ascii_case(name))
            })
        })
        .collect()
}

#[cfg(windows)]
fn query_owned_rules() -> Result<Vec<&'static str>, NetError> {
    // Enumerating all rules returns success even when our rules don't exist;
    // a failed targeted lookup alone cannot distinguish absent from unknown.
    let (code, output) = run_netsh(&["advfirewall", "firewall", "show", "rule", "name=all"]);
    if code == 0 {
        Ok(parse_owned_rules(&output))
    } else {
        Err(NetError::Unavailable(format!(
            "无法核实防火墙规则状态：{}",
            trim_output(&output)
        )))
    }
}

/// 启用强制 P2P。返回成功说明。
///
/// 前置检查：管理员 + 加速器未运行（加速器在跑时屏蔽会把加速通道一起断掉，
/// 游戏会卡在「检查连接状态」转圈）。
///
/// N12：多次串行 `netsh` 调用最坏可阻塞调用线程约 20s（每调用 4s 超时）。
/// 这里把单次超时收紧到 3s，并把 `enable` 里的“删旧规则”走不校验版本
/// （`delete_rules`），省掉两次 `show rule` 校验调用；`disable` 公共入口
/// 仍保留删除后校验。调用方（Tauri 命令线程）本身不阻塞 UI 线程。
#[cfg(windows)]
pub fn enable(exe_path: &str, tcp_too: bool) -> Result<String, NetError> {
    if !is_administrator() {
        return Err(NetError::Permission(
            "需要管理员权限：请以管理员身份运行本程序。".to_string(),
        ));
    }
    if exe_path.trim().is_empty() || !std::path::Path::new(exe_path).exists() {
        return Err(NetError::InvalidConfig(
            "未定位到国际服游戏本体（eFootball.exe）。先启动一次游戏，或先点「打开设置工具」形成路径记忆。"
                .to_string(),
        ));
    }
    let accel = crate::socket_map::running_accelerators();
    if !accel.is_empty() {
        return Err(NetError::Unavailable(format!(
            "检测到加速器正在运行（{}）：强制 P2P 会把这些端口上的加速通道一起屏蔽，游戏会卡在「检查连接状态」。先在加速器里关闭加速（或退出加速器）再启用；要用加速器就别开强制 P2P。",
            accel.join("/")
        )));
    }
    // 先删旧规则（避免重复叠加），失败不影响后续 add；不做删除后校验。
    delete_rules();
    let (c1, o1) = run_netsh(&[
        "advfirewall",
        "firewall",
        "add",
        "rule",
        &format!("name={UDP_RULE_NAME}"),
        "dir=out",
        "action=block",
        &format!("program={exe_path}"),
        "protocol=UDP",
        &format!("remoteport={UDP_PORTS}"),
        "enable=yes",
    ]);
    if c1 != 0 {
        return Err(NetError::Unavailable(format!(
            "UDP 规则写入失败：{}",
            trim_output(&o1)
        )));
    }
    let mut msg = format!("已屏蔽测速/转发端口 UDP {UDP_PORTS}");
    if tcp_too {
        let (c2, o2) = run_netsh(&[
            "advfirewall",
            "firewall",
            "add",
            "rule",
            &format!("name={TCP_RULE_NAME}"),
            "dir=out",
            "action=block",
            &format!("program={exe_path}"),
            "protocol=TCP",
            &format!("remoteport={TCP_PORTS}"),
            "enable=yes",
        ]);
        if c2 != 0 {
            msg.push_str(&format!("，TCP 规则失败：{}", trim_output(&o2)));
        } else {
            msg.push_str(&format!("，并屏蔽 TCP {TCP_PORTS}"));
        }
    }
    Ok(msg)
}

/// 关闭：删除两条规则（不存在也视为成功）。
#[cfg(windows)]
pub fn disable() -> Result<String, NetError> {
    if !is_administrator() {
        return Err(NetError::Permission(
            "需要管理员权限：请以管理员身份运行本程序。".to_string(),
        ));
    }
    delete_rules();
    if !query_owned_rules()?.is_empty() {
        Err(NetError::Unavailable(
            "规则删除后仍检测到残留，请到防火墙高级设置手工删除。".to_string(),
        ))
    } else {
        Ok("已还原（规则已删除）。".to_string())
    }
}

/// 只删规则，不校验（`enable` 的前置清理用，省两次 `show rule` 调用）。
#[cfg(windows)]
fn delete_rules() {
    run_netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={UDP_RULE_NAME}"),
    ]);
    run_netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={TCP_RULE_NAME}"),
    ]);
}

/// 现场自检：规则是否生效、加速器在不在跑、游戏现在开没开 UDP 端口。
/// （规则绑定的 exe 路径无法从本模块定位，如游戏本体未运行会如实说明。）
#[cfg(windows)]
#[must_use]
pub fn diagnose() -> String {
    let mut s = String::new();
    let status = query_owned_rules();
    let on = matches!(&status, Ok(rules) if rules.contains(&UDP_RULE_NAME));
    if on {
        s.push_str(&format!(
            "强制 P2P 规则：已生效（UDP {UDP_PORTS} 出站已屏蔽）。"
        ));
    } else {
        match status {
            Ok(_) => s.push_str("强制 P2P 规则：未启用。"),
            Err(error) => s.push_str(&error.to_string()),
        }
    }
    let running = !crate::socket_map::game_pids().is_empty();
    if running {
        s.push_str("\n游戏本体：eFootball.exe（正在运行）。");
    } else {
        s.push_str("\n游戏本体：没定位到 eFootball.exe（先启动一次游戏）。");
    }
    let accel = crate::socket_map::running_accelerators();
    if accel.is_empty() {
        s.push_str("\n加速器：未检测到。");
    } else {
        s.push_str(&format!(
            "\n加速器：{} 正在运行——它会占用 UDP 通道，和强制 P2P 互相打架。",
            accel.join("/")
        ));
    }
    let ports = crate::socket_map::game_ports();
    if !running {
        s.push_str("\n游戏 UDP 端口：无（游戏没开）。");
    } else if ports.is_empty() {
        s.push_str("\n游戏 UDP 端口：游戏在跑但还没开端口（在检查连接状态/主菜单时会这样）。");
    } else {
        let mut sorted: Vec<u16> = ports.into_iter().collect();
        sorted.sort_unstable();
        let list: Vec<String> = sorted.iter().map(u16::to_string).collect();
        s.push_str(&format!("\n游戏 UDP 端口：{}", list.join(",")));
    }
    if on {
        s.push_str(
            "\n如果游戏卡在「检查连接状态」转圈：点「关闭强制 P2P」还原，规则删掉即可恢复。",
        );
    }
    s
}

/// 当前进程是否提权（管理员）：`OpenProcessToken` + `TokenElevation`。
#[cfg(windows)]
#[must_use]
pub fn is_administrator() -> bool {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        let elevated = ok.is_ok() && elevation.TokenIsElevated != 0;
        let _ = CloseHandle(token);
        elevated
    }
}

/// 调 `netsh`（无 shell），3 秒超时（N12：原来 4 秒，串行多次调用最坏
/// 约 20s；3 秒对本地防火墙规则操作已足够）；返回 `(退出码, 合并输出)`。
/// 超时返回 `(-1, "netsh 超时")`；启动失败返回 `(-1, 错误信息)`。
#[cfg(windows)]
fn run_netsh(args: &[&str]) -> (i32, String) {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut cmd = Command::new("netsh");
    // netsh 是控制台程序：不加 CREATE_NO_WINDOW，每次 P2P 规则操作
    //（启用/禁用/状态查询）都会闪一个黑窗口。
    v2_core::hide_console_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (-1, e.to_string()),
    };
    fn collect_pipe(mut pipe: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if pipe.read_to_end(&mut bytes).is_ok() {
                let _ = send.send(bytes);
            }
        });
        receive
    }
    let stdout = collect_pipe(child.stdout.take().expect("stdout configured as pipe"));
    let stderr = collect_pipe(child.stderr.take().expect("stderr configured as pipe"));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let collect = |pipe: std::sync::mpsc::Receiver<Vec<u8>>| {
                    pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                };
                let (Ok(stdout), Ok(stderr)) = (collect(stdout), collect(stderr)) else {
                    return (-1, "未能完整读取 netsh 输出".into());
                };
                let mut out = String::from_utf8_lossy(&stdout).into_owned();
                out.push_str(&String::from_utf8_lossy(&stderr));
                return (status.code().unwrap_or(-1), out);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (-1, "netsh 超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return (-1, e.to_string()),
        }
    }
}

#[cfg(windows)]
fn trim_output(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() <= 160 {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(160).collect::<String>())
    }
}

// ---------------------------------------------------------------------------
// Linux 空实现
// ---------------------------------------------------------------------------

/// UDP 规则是否已存在（Linux：恒 false）。
#[cfg(not(windows))]
#[must_use]
pub fn is_enabled() -> bool {
    false
}

/// TCP 规则是否已存在（Linux：恒 false）。
#[cfg(not(windows))]
#[must_use]
pub fn tcp_enabled() -> bool {
    false
}

/// 启用强制 P2P（Linux：不支持）。
#[cfg(not(windows))]
pub fn enable(_exe_path: &str, _tcp_too: bool) -> Result<String, NetError> {
    Err(NetError::NotSupported("仅 Windows".to_string()))
}

/// 关闭强制 P2P（Linux：不支持）。
#[cfg(not(windows))]
pub fn disable() -> Result<String, NetError> {
    Err(NetError::NotSupported("仅 Windows".to_string()))
}

/// 现场自检（Linux：仅说明平台限制）。
#[cfg(not(windows))]
#[must_use]
pub fn diagnose() -> String {
    "强制 P2P 仅 Windows（netsh 防火墙规则）。".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_exact_owned_rule_names_in_localized_output() {
        let output = "显示名称: unrelated rule
规则名称：efootball-bot-p2p-udp
Rule Name: efootball-bot-p2p-tcp-extra
";
        assert_eq!(parse_owned_rules(output), vec![UDP_RULE_NAME]);
    }
}
