//! 游戏静音（G35 `GameAudioMute`，C# `AudioPolicy.MuteGame` 同口径）。
//!
//! Windows Core Audio：按进程名找到 eFootball 进程 → 枚举音频会话 →
//! 匹配到该进程的会话 → `ISimpleAudioVolume::SetMute(true)`。
//! Linux：返回明确说明（无 Core Audio 等价物），不假装静音.

/// 静音/取消静音游戏进程。返回 `(是否真的改了至少一个会话, 说明)`。
/// 找不到游戏进程 / 无音频会话时返回 `(false, 说明)`——调用方记 warn 即可，
/// 不应因此阻塞挂机启动。
#[cfg(target_os = "windows")]
pub fn set_game_muted(mute: bool) -> (bool, String) {
    use crate::restart::GAME_EXE;
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
    };

    // 1. 取游戏 PID（可能多个同名进程：全取）。
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(s) => s,
        Err(e) => return (false, format!("静音失败：进程快照打不开：{e}")),
    };
    struct SnapGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for SnapGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
    let _guard = SnapGuard(snap);
    let mut pids: Vec<u32> = Vec::new();
    let mut entry = PROCESSENTRY32 {
        dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32,
        ..Default::default()
    };
    if unsafe { Process32First(snap, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            // PROCESSENTRY32 是 ANSI 版：szExeFile 为 [i8; 260]，按字节转 UTF-8。
            let name_bytes: Vec<u8> = entry.szExeFile[..end].iter().map(|&c| c as u8).collect();
            if String::from_utf8_lossy(&name_bytes).eq_ignore_ascii_case(GAME_EXE) {
                pids.push(entry.th32ProcessID);
            }
            if unsafe { Process32Next(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    if pids.is_empty() {
        return (false, "游戏进程未运行，跳过静音".to_string());
    }
    // 2. COM + 音频会话枚举。
    let _com = ComGuard::init();
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(e) => e,
            Err(e) => return (false, format!("静音失败：音频设备枚举器打不开：{e}")),
        };
    let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
        Ok(d) => d,
        Err(e) => return (false, format!("静音失败：默认播放设备打不开：{e}")),
    };
    let manager: IAudioSessionManager2 = match unsafe { device.Activate(CLSCTX_ALL, None) } {
        Ok(m) => m,
        Err(e) => return (false, format!("静音失败：音频会话管理器打不开：{e}")),
    };
    let sessions = match unsafe { manager.GetSessionEnumerator() } {
        Ok(s) => s,
        Err(e) => return (false, format!("静音失败：音频会话枚举失败：{e}")),
    };
    let count = match unsafe { sessions.GetCount() } {
        Ok(c) => c,
        Err(e) => return (false, format!("静音失败：会话计数失败：{e}")),
    };
    let mut changed = 0;
    for i in 0..count {
        let Ok(control) = (unsafe { sessions.GetSession(i) }) else {
            continue;
        };
        let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let Ok(pid) = (unsafe { control2.GetProcessId() }) else {
            continue;
        };
        if !pids.contains(&pid) {
            continue;
        }
        let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
            continue;
        };
        // 静音时记下原音量？C# 只做 SetMute，不记原音量——取消静音只是 Unmute，
        // 不碰音量值，避免“取消静音后音量被改”的意外。
        if unsafe { volume.SetMute(mute, &windows::core::GUID::zeroed()) }.is_ok() {
            changed += 1;
        }
    }
    if changed > 0 {
        (
            true,
            if mute {
                format!("已静音游戏（{changed} 个音频会话）")
            } else {
                format!("已取消游戏静音（{changed} 个音频会话）")
            },
        )
    } else {
        (
            false,
            "游戏进程在跑，但没找到它的音频会话（可能还没出声）".to_string(),
        )
    }
}

/// RAII 的 COM 初始化（`CoInitializeEx` + `CoUninitialize`）。
#[cfg(target_os = "windows")]
struct ComGuard {
    should_uninit: bool,
}

#[cfg(target_os = "windows")]
impl ComGuard {
    fn init() -> Self {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let should_uninit = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self { should_uninit }
    }
}

#[cfg(target_os = "windows")]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            use windows::Win32::System::Com::CoUninitialize;
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_game_muted(_mute: bool) -> (bool, String) {
    (false, "游戏静音仅支持 Windows（Core Audio）".to_string())
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "windows"))]
    use super::*;

    #[test]
    fn linux_mute_reports_unsupported() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!set_game_muted(true).0);
            assert!(set_game_muted(true).1.contains("仅支持 Windows"));
        }
    }
}
