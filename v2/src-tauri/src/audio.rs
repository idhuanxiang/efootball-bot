//! 游戏静音（G35 `GameAudioMute`，C# `AudioPolicy.MuteGame` 同口径）。
//!
//! Windows Core Audio：按进程名找到 eFootball 进程 → 枚举音频会话 →
//! 仅记录“原本未静音且由本工具静音”的 `(pid, session_instance_id)` 会话 →
//! 运行中仅接管未静音的会话；关闭静音开关、正常停机和退出时按用户要求解除全部游戏会话静音。
//! Linux：返回明确说明（无 Core Audio 等价物），不假装静音.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Default)]
pub(crate) struct AudioMuteTracker {
    muted_by_bot: HashSet<(u32, String)>,
    // A final process exit cannot race with a late startup/restart mute.
    closing: bool,
}

impl AudioMuteTracker {
    /// 静音前检查当前会话状态；仅当 `current_muted == Some(false)` 时调用 `apply_mute(true)` 并记录。
    pub(crate) fn mute_session<F>(&mut self, key: (u32, String), current_muted: Option<bool>, apply_mute: F) -> bool
    where
        F: FnOnce() -> bool,
    {
        if self.closing {
            return false;
        }
        match current_muted {
            Some(false) => {
                if apply_mute() {
                    self.muted_by_bot.insert(key);
                    true
                } else {
                    false
                }
            }
            // 已静音或无法可靠读取当前状态时，不改动且不纳入接管列表。
            Some(true) | None => false,
        }
    }

    /// 恢复阶段：仅对“本工具曾静音”的会话检查当前状态；若仍为 `Some(true)` 才取消静音。
    /// 若用户中途已手动取消静音（`Some(false)`）或会话已消失，则清理记录不再重复操作。
    pub(crate) fn restore_session<F>(
        &mut self,
        key: &(u32, String),
        current_muted: Option<bool>,
        apply_unmute: F,
    ) -> bool
    where
        F: FnOnce() -> bool,
    {
        if !self.muted_by_bot.contains(key) {
            return false;
        }
        match current_muted {
            Some(true) => {
                if apply_unmute() {
                    self.muted_by_bot.remove(key);
                    true
                } else {
                    false
                }
            }
            Some(false) => {
                self.muted_by_bot.remove(key);
                false
            }
            // 读取当前状态失败时不假定可安全修改，保留安全跳过。
            None => false,
        }
    }

    /// 清理已退出 PID 的陈旧记录，避免重复停止或旧 PID 残留。
    pub(crate) fn retain_live_pids(&mut self, live_pids: &[u32]) {
        self.muted_by_bot.retain(|(pid, _)| live_pids.contains(pid));
    }

    fn has_pending(&self) -> bool {
        !self.muted_by_bot.is_empty()
    }

    fn begin_exit(&mut self) -> bool {
        let first = !self.closing;
        self.closing = true;
        first
    }

    #[cfg(test)]
    pub(crate) fn tracked_len(&self) -> usize {
        self.muted_by_bot.len()
    }
}

#[cfg(target_os = "windows")]
fn mute_tracker() -> &'static Mutex<AudioMuteTracker> {
    static TRACKER: OnceLock<Mutex<AudioMuteTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(AudioMuteTracker::default()))
}

#[cfg(target_os = "windows")]
fn session_instance_key(
    control2: &windows::Win32::Media::Audio::IAudioSessionControl2,
) -> Option<String> {
    // Enumeration indices can change after switching devices or sessions.
    // Never claim ownership of a session without a stable identity.
    let pwstr = unsafe { control2.GetSessionInstanceIdentifier() }.ok()?;
    let s = unsafe { pwstr.to_string() }.ok();
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as _)) };
    s.filter(|s| !s.is_empty())
}

#[cfg(target_os = "windows")]
fn has_pending_restore() -> bool {
    mute_tracker().lock().unwrap_or_else(|e| e.into_inner()).has_pending()
}

/// Retry only while the tracker still owns a muted session. Never change
/// volume or touch anything already muted by the user.
#[cfg(target_os = "windows")]
pub(crate) fn restore_pending_game_audio() -> Option<(bool, String)> {
    restore_with_retry(
        has_pending_restore,
        || set_game_muted(false).1,
        || std::thread::sleep(std::time::Duration::from_millis(100)),
    )
}

#[cfg(any(target_os = "windows", test))]
fn restore_with_retry(
    pending: impl Fn() -> bool,
    mut attempt: impl FnMut() -> String,
    wait: impl FnOnce(),
) -> Option<(bool, String)> {
    if !pending() {
        return None;
    }
    let mut message = attempt();
    if pending() {
        wait();
        message = attempt();
    }
    if pending() {
        Some((false, format!("仍有游戏音频会话未能恢复：{message}")))
    } else {
        Some((true, message))
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn restore_pending_game_audio() -> Option<(bool, String)> {
    None
}

/// Invoke only once the process is definitely exiting, including the
/// AutoCloseWhenDone and successful update routes that skip Drop.
pub(crate) fn restore_game_audio_before_exit() {
    #[cfg(target_os = "windows")]
    {
        let first = mute_tracker().lock().unwrap_or_else(|e| e.into_inner()).begin_exit();
        if first {
            let (ok, message) = restore_all_game_audio();
            crate::file_log::write_sync(if ok { "info" } else { "warn" }, &message);
        }
    }
}

/// 静音/恢复游戏进程。返回 `(是否真的改了至少一个会话, 说明)`。
/// 找不到游戏进程 / 无音频会话时返回 `(false, 说明)`——调用方记 warn 即可，
/// 不应因此阻塞挂机启动。
#[cfg(target_os = "windows")]
pub fn set_game_muted(mute: bool) -> (bool, String) {
    set_game_muted_if(mute, || true)
}

/// A background maintenance scan may have been queued before stop or a hot
/// config change. Recheck the session policy immediately before modifying
/// any audio session, while holding the ownership tracker.
#[cfg(target_os = "windows")]
pub(crate) fn set_game_muted_if(mute: bool, eligible: impl Fn() -> bool) -> (bool, String) {
    if cfg!(test) { return (false, "测试：不修改真实音频会话".into()); }
    set_game_audio(mute, eligible, false)
}

/// Explicit stop/normal exit restores eFootball sound regardless of prior
/// mute ownership. No other process or volume value is modified.
#[cfg(windows)]
pub(crate) fn restore_all_game_audio() -> (bool, String) {
    if cfg!(test) { return (true, "测试：恢复全部游戏音频会话（模拟）".into()); }
    let (ok, message) = set_game_audio(false, || true, true);
    if ok { return (ok, message); }
    std::thread::sleep(std::time::Duration::from_millis(100));
    set_game_audio(false, || true, true)
}

#[cfg(not(windows))]
pub(crate) fn restore_all_game_audio() -> (bool, String) {
    if cfg!(test) { return (true, "测试：恢复全部游戏音频会话（模拟）".into()); }
    (true, "无 Windows 游戏音频会话".into())
}

/// Idempotent for an already unmuted game session. For a confirmed game PID,
/// a failed read does not prohibit requesting unmute on explicit stop/exit.
fn restore_current_session<F: FnOnce() -> bool>(current: Option<bool>, apply: F) -> (bool, bool) {
    if current == Some(false) { (false, true) } else { let ok = apply(); (ok, ok) }
}

#[cfg(windows)]
fn set_game_audio(mute: bool, eligible: impl Fn() -> bool, restore_all: bool) -> (bool, String) {
    if mute && !eligible() { return (false, "本次静音维护已失效".into()); }
    use crate::restart::GAME_EXE;
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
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
    if let Err(e) = unsafe { Process32First(snap, &mut entry) } {
        return (false, format!("读取游戏进程失败：{e}"));
    }
    {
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
        if mute && !eligible() { return (false, "本次静音维护已失效".into()); }
        if let Ok(mut tracker) = mute_tracker().lock() {
            if !mute || eligible() { tracker.retain_live_pids(&[]); }
        }
        return (restore_all, if restore_all { "游戏进程未运行，无需恢复音频".into() } else { "游戏进程未运行，跳过静音".into() });
    }
    // 2. COM + 音频会话枚举。
    let _com = ComGuard::init();
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(e) => e,
            Err(e) => return (false, format!("静音失败：音频设备枚举器打不开：{e}")),
        };
    // The game can recreate its session on another output device after a
    // match. Both mute and restore enumerate active render endpoints; PID
    // and the stable session instance ID still constrain every modification.
    let devices = match unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) } {
        Ok(collection) => match unsafe { collection.GetCount() } {
            Ok(count) => (0..count).filter_map(|i| unsafe { collection.Item(i) }.ok()).collect::<Vec<_>>(),
            Err(e) => return (false, format!("游戏音频：播放设备计数失败：{e}")),
        },
        Err(_) if mute => match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
            Ok(device) => vec![device],
            Err(e) => return (false, format!("静音失败：默认播放设备打不开：{e}")),
        },
        Err(e) => return (false, format!("恢复游戏音频失败：播放设备枚举失败：{e}")),
    };
    let mut tracker = mute_tracker().lock().unwrap_or_else(|e| e.into_inner());
    if mute && (tracker.closing || !eligible()) {
        return (false, "本次静音维护已失效".to_string());
    }
    tracker.retain_live_pids(&pids);
    let mut matched = 0usize;
    let mut changed = 0usize;
    let mut restore_failures = 0usize;
    for device in devices {
        let Ok(manager): windows::core::Result<IAudioSessionManager2> =
            (unsafe { device.Activate(CLSCTX_ALL, None) }) else { continue };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else { continue };
        let Ok(count) = (unsafe { sessions.GetCount() }) else { continue };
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
            matched += 1;
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                if restore_all { restore_failures += 1; }
                continue;
            };
            let current_muted = unsafe { volume.GetMute() }.ok().map(|b| b.as_bool());
            if restore_all {
                let (did_change, ok) = restore_current_session(current_muted, || {
                    unsafe { volume.SetMute(false, &windows::core::GUID::zeroed()) }.is_ok()
                });
                if did_change { changed += 1; }
                if ok {
                    if let Some(id) = session_instance_key(&control2) { tracker.muted_by_bot.remove(&(pid, id)); }
                } else { restore_failures += 1; }
                continue;
            }
            let Some(instance) = session_instance_key(&control2) else { continue };
            let key = (pid, instance);
            if mute {
                if !eligible() { break; }
                if tracker.mute_session(key, current_muted, || {
                    if !eligible() { return false; }
                    unsafe { volume.SetMute(true, &windows::core::GUID::zeroed()) }.is_ok()
                }) {
                    changed += 1;
                }
            } else if tracker.restore_session(&key, current_muted, || {
                unsafe { volume.SetMute(false, &windows::core::GUID::zeroed()) }.is_ok()
            }) {
                changed += 1;
            }
        }
    }
    if restore_all {
        return if matched == 0 {
            (false, "游戏正在运行，但未找到可恢复的游戏音频会话".into())
        } else if restore_failures == 0 {
            (true, format!("已恢复游戏声音（解除 {changed} 个会话静音，检查 {matched} 个游戏会话）"))
        } else {
            (false, format!("已解除 {changed} 个游戏会话静音，仍有 {restore_failures} 个未恢复"))
        };
    }
    if !mute && tracker.has_pending() {
        return (changed > 0, format!("已恢复 {changed} 个游戏音频会话，仍有未恢复的会话"));
    }
    if changed > 0 {
        (
            true,
            if mute {
                format!("已静音游戏（{changed} 个音频会话）")
            } else {
                format!("已恢复游戏音频状态（取消静音 {changed} 个会话）")
            },
        )
    } else if matched > 0 {
        (
            false,
            if mute {
                "游戏音频会话原本已静音或状态不可读，未改动".to_string()
            } else {
                "无需取消静音（未改动原本已静音的会话）".to_string()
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
    use super::*;

    #[test]
    fn linux_mute_reports_unsupported() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!set_game_muted(true).0);
            assert!(set_game_muted(true).1.contains("仅支持 Windows"));
        }
    }

    #[test]
    fn tracker_preserves_already_muted_and_unreadable_sessions() {
        let mut tracker = AudioMuteTracker::default();
        let pre_muted = (100, "sess-1".into());
        let unreadable = (100, "sess-2".into());
        let unmuted = (100, "sess-3".into());

        assert!(!tracker.mute_session(pre_muted.clone(), Some(true), || panic!("must not touch pre-muted")));
        assert!(!tracker.mute_session(unreadable.clone(), None, || panic!("must not assume unmuted")));
        assert!(tracker.mute_session(unmuted.clone(), Some(false), || true));
        assert_eq!(tracker.tracked_len(), 1);

        // Stop must never unmute pre-muted or unreadable sessions, only unmuted.
        assert!(!tracker.restore_session(&pre_muted, Some(true), || panic!("must not unmute pre-muted")));
        assert!(!tracker.restore_session(&unreadable, Some(true), || panic!("must not unmute unreadable")));
        assert!(tracker.restore_session(&unmuted, Some(true), || true));
        assert_eq!(tracker.tracked_len(), 0);

        // Duplicate stop is idempotent.
        assert!(!tracker.restore_session(&unmuted, Some(true), || panic!("duplicate stop")));
    }

    #[test]
    fn exit_retry_is_bounded_and_only_runs_for_pending_ownership() {
        use std::cell::Cell;
        for (initial, clear_after, expected_calls, expected_ok) in [
            (false, 0, 0, None),
            (true, 1, 1, Some(true)),
            (true, 2, 2, Some(true)),
            (true, 3, 2, Some(false)),
        ] {
            let pending = Cell::new(initial);
            let calls = Cell::new(0);
            let waits = Cell::new(0);
            let result = restore_with_retry(
                || pending.get(),
                || {
                    calls.set(calls.get() + 1);
                    if calls.get() == clear_after {
                        pending.set(false);
                    }
                    "mock result".into()
                },
                || waits.set(waits.get() + 1),
            );
            assert_eq!(result.map(|(ok, _)| ok), expected_ok);
            assert_eq!(calls.get(), expected_calls);
            assert_eq!(waits.get(), u8::from(expected_calls == 2));
        }
    }

    #[test]
    fn final_exit_retries_owned_sessions_and_rejects_late_mutes() {
        let owned = (200, "owned".into());
        let manual = (200, "manual".into());
        let late = (200, "late".into());
        let mut tracker = AudioMuteTracker::default();
        assert!(tracker.mute_session(owned.clone(), Some(false), || true));
        assert!(!tracker.mute_session(manual.clone(), Some(true), || panic!("manual mute")));
        assert!(!tracker.restore_session(&owned, Some(true), || false));
        assert!(tracker.has_pending());
        tracker.begin_exit();
        assert!(!tracker.mute_session(late.clone(), Some(false), || panic!("late mute")));
        assert!(!tracker.restore_session(&manual, Some(true), || panic!("unowned")));
        assert!(!tracker.restore_session(&owned, None, || panic!("unreadable")));
        assert!(tracker.has_pending());
        assert!(tracker.restore_session(&owned, Some(true), || true));
        assert!(!tracker.has_pending());
        assert!(!tracker.restore_session(&owned, Some(true), || panic!("duplicate")));
    }

    #[test]
    fn tracker_respects_mid_session_user_changes_failures_and_new_pids() {
        let mut tracker = AudioMuteTracker::default();
        let sess_a = (200, "sess-a".into());
        let sess_b = (200, "sess-b".into());

        // Set failure must not record.
        assert!(!tracker.mute_session(sess_a.clone(), Some(false), || false));
        assert_eq!(tracker.tracked_len(), 0);

        // Both muted by bot.
        assert!(tracker.mute_session(sess_a.clone(), Some(false), || true));
        assert!(tracker.mute_session(sess_b.clone(), Some(false), || true));
        assert_eq!(tracker.tracked_len(), 2);

        // User manually unmuted sess_a mid-session -> restore skips SetMute and clears record.
        assert!(!tracker.restore_session(&sess_a, Some(false), || panic!("already unmuted by user")));
        assert_eq!(tracker.tracked_len(), 1);

        // Game restarted with new PID 300 -> old PID 200 record is pruned.
        tracker.retain_live_pids(&[300]);
        assert_eq!(tracker.tracked_len(), 0);
        assert!(!tracker.restore_session(&sess_b, Some(true), || panic!("stale pid pruned")));
    }
}


#[test]
fn audio_maintenance_new_session_tracks_only_owned_mutes() {
    let mut t = AudioMuteTracker::default();
    let manual = (42, "manual".into());
    let old = (42, "old".into());
    let new = (42, "new-after-match".into());
    assert!(!t.mute_session(manual.clone(), Some(true), || panic!("manual mute must never be claimed")));
    assert!(t.mute_session(old.clone(), Some(false), || true));
    assert!(t.mute_session(new.clone(), Some(false), || true));
    assert_eq!(t.tracked_len(), 2);
    assert!(!t.mute_session((42, "late".into()), Some(false), || false));
    assert!(!t.restore_session(&manual, Some(true), || panic!("manual mute must not be restored")));
    assert!(t.restore_session(&new, Some(true), || true));
    assert!(t.restore_session(&old, Some(true), || true));
    assert_eq!(t.tracked_len(), 0);
}

#[cfg(windows)]
#[test]
fn audio_maintenance_disabled_scan_never_opens_core_audio() {
    let (changed, _) = set_game_muted_if(true, || false);
    assert!(!changed);
}


#[test]
fn normal_stop_restores_even_manual_mute_and_unreadable_state() {
    let mut calls = 0;
    assert_eq!(restore_current_session(Some(true), || {calls += 1; true}), (true, true));
    assert_eq!(restore_current_session(Some(false), || panic!("already audible")), (false, true));
    assert_eq!(restore_current_session(None, || {calls += 1; true}), (true, true));
    assert_eq!(restore_current_session(Some(true), || false), (false, false));
    assert_eq!(calls, 2);
}
