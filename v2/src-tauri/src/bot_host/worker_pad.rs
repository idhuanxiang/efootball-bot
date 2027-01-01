//! 手柄输出、Steam 账号守卫、物理手柄恢复与重建/代理诊断（从 `worker.rs` 拆出，v2.9.0）。

use super::*;
#[cfg(target_os = "windows")]
use super::worker::WindowsTickState;

/// R1-① XInputProxy 看门狗：首次检查与后续周期检查 `proxy_seen` 的间隔，以及“新鲜”的判定窗口。
#[cfg(target_os = "windows")]
pub(super) const PROXY_SEEN_FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
#[cfg(target_os = "windows")]
pub(super) const PROXY_SEEN_CHECK_DELAY: Duration = Duration::from_secs(30);
#[cfg(any(windows, test))]
pub(super) const PROXY_SEEN_FRESH_MS: u64 = 5_000;

/// Session-scoped timers. A wake must not evaluate an outstanding reclaim
/// against pre-suspend evidence or start polling a VIIPER device.
#[cfg(windows)]
#[derive(Default)]
pub(super) struct ProxyWatch {
    first: Option<Instant>,
    next: Option<Instant>,
    pending: Option<u64>,
    last_wait_log: Option<Instant>,
}

#[cfg(windows)]
impl ProxyWatch {
    pub(super) fn new(enabled: bool, now: Instant) -> Self {
        Self {
            first: if enabled { Some(now + PROXY_SEEN_FIRST_CHECK_DELAY) } else { None },
            ..Self::default()
        }
    }

    pub(super) fn first_due(&mut self, now: Instant) -> bool {
        if self.first.is_none_or(|deadline| now < deadline) { return false; }
        self.first = None;
        self.next = Some(now + PROXY_SEEN_CHECK_DELAY);
        true
    }

    pub(super) fn restarted(&mut self, now: Instant) {
        *self = Self::new(self.first.is_some() || self.next.is_some(), now);
    }

    pub(super) fn wake(&mut self, now: Instant) {
        if self.next.is_some() && self.pending.is_none() {
            self.next = Some(now);
        }
    }

    fn reclaim(&mut self, now: Instant, marker: u64) {
        self.first = None;
        self.pending = Some(marker);
        self.next = Some(now + Duration::from_millis(PROXY_SEEN_FRESH_MS + 500));
    }
}

#[cfg(all(windows, test))]
#[test]
fn wake_and_restart_respect_backend_and_pending_reclaim() {
    let now = Instant::now();
    let mut virtual_pad = ProxyWatch::new(false, now);
    virtual_pad.wake(now);
    assert!(virtual_pad.next.is_none() && !virtual_pad.first_due(now));
    let mut proxy = ProxyWatch::new(true, now);
    assert!(!proxy.first_due(now));
    let start = now + PROXY_SEEN_FIRST_CHECK_DELAY;
    assert!(proxy.first_due(start));
    proxy.wake(start);
    assert_eq!(proxy.next, Some(start));
    proxy.reclaim(start, 123);
    proxy.wake(start);
    assert!(proxy.next.unwrap() > start + Duration::from_millis(PROXY_SEEN_FRESH_MS));
    assert_eq!(proxy.pending, Some(123));
    proxy.restarted(start);
    assert!(!proxy.first_due(start));
    virtual_pad.restarted(start);
    assert!(virtual_pad.first.is_none());
    assert!(proxy.pending.is_none() && proxy.next.is_none());
}

/// 工作循环里的手柄输出（W3-B(b)）：按 `AppConfig.Pad.Backend` 二选一，
/// 引擎只认 `PadSink`，不知道具体后端。
#[cfg(target_os = "windows")]
pub(super) enum WorkerPad<'m> {
    /// XInputProxy：写共享内存，游戏目录里的代理 DLL 消费。
    Proxy(v2_input::PadWriter<'m>),
    /// VIIPER：直连虚拟手柄驱动。
    Viiper(ViiperPad),
}

/// Declared after the other cleanup guards so even an unwind releases input
/// before potentially slow restoration of the window, devices or statistics.
#[cfg(windows)]
pub(super) struct SessionInput<'a, 'm>(pub(super) &'a mut WorkerPad<'m>);

#[cfg(windows)]
impl Drop for SessionInput<'_, '_> {
    fn drop(&mut self) {
        self.0.release_session_proxy();
        // Disconnect submits neutral and frees the virtual slot before device restoration.
        if let WorkerPad::Viiper(pad) = self.0 {
            pad.disconnect();
        }
    }
}

/// A paused XInput mapping is a temporary handoff, not permission to
/// claim some other owner or a later control epoch.
#[cfg(windows)]
pub(super) struct PausePadLease {
    generation: u64,
    epoch: Option<u32>,
}

#[cfg(windows)]
impl WorkerPad<'_> {
    /// 停机取证前即交还输入。Drop 仍负责异常路径和最后复核，不重复提交已归中的状态。
    pub(super) fn release_session_proxy(&mut self) {
        if let Self::Proxy(w) = self {
            if w.owner_epoch(std::process::id()).is_some() && !w.release_confirmed() {
                w.panic_release();
            }
        }
    }

    pub(super) fn release_for_pause(&mut self, state: &Arc<Mutex<HostState>>) -> Result<PausePadLease, String> {
        let generation = lock(state).session_generation;
        match self {
            Self::Proxy(w) => {
                let pid = std::process::id();
                let epoch = w.owner_epoch(pid).ok_or("暂停时手柄映射已换主")?;
                w.panic_release();
                if w.owner_epoch(pid) != Some(epoch) || !w.release_confirmed() {
                    return Err("暂停手柄释放未核实".into());
                }
                Ok(PausePadLease { generation, epoch: Some(epoch) })
            }
            Self::Viiper(v) => {
                // Preserve the existing connected virtual-device lifecycle.
                // Neutral is not a guarantee that hidden physical devices
                // have been restored. Normal stop still runs full restore.
                v.panic_release();
                Ok(PausePadLease { generation, epoch: None })
            }
        }
    }

    pub(super) fn resume_after_pause(&mut self, lease: &PausePadLease,
        tick: &WindowsTickState, state: &Arc<Mutex<HostState>>, stop: &AtomicBool)
        -> Result<(), String> {
        let same_session = || {
            let st = lock(state);
            st.session_generation == lease.generation
                && std::ptr::eq(Arc::as_ptr(&st.stop), stop)
                && st.running && !st.stopping && !stop.load(Ordering::Acquire)
                && !st.pause_signal.load(Ordering::Acquire)
        };
        let allowed = || same_session() && tick.steam_input.as_ref().is_none_or(|s| s.verified());
        if !allowed() {
            return Err("恢复手柄时会话已停止或 Steam 账号已变化".into());
        }
        match (self, lease.epoch) {
            (Self::Proxy(w), Some(epoch)) => {
                let pid = std::process::id();
                if !w.reclaim_paused(pid, epoch, v2_input::pad::TARGET_GLOBAL) {
                    return Err("暂停释放后的手柄映射/总闸已变化，不自动重新接管".into());
                }
                if !allowed() {
                    if w.owner_epoch(pid).is_some() { w.panic_release(); }
                    return Err("恢复手柄时会话已停止或 Steam 账号已变化".into());
                }
                Ok(())
            }
            (Self::Viiper(_), None) => Ok(()),
            _ => Err("暂停期间手柄后端发生变化".into()),
        }
    }

    pub(super) fn unpark_release_confirmed(&self, lease: &PausePadLease, state: &Arc<Mutex<HostState>>) -> bool {
        matches!(self, Self::Proxy(w) if lease.epoch.is_some()
            && w.owner_epoch(std::process::id()) == lease.epoch && w.release_confirmed())
            && lock(state).session_generation == lease.generation
    }

    /// Reclaim only the original released session, then wait for a new
    /// neutral state read from the bound game before allowing any button.
    /// A read receipt confirms polling, not that the game consumed a press.
    pub(super) fn resume_after_unpark(&mut self, lease: &PausePadLease,
        tick: &WindowsTickState, state: &Arc<Mutex<HostState>>, stop: &AtomicBool,
        (hwnd, game_pid): (isize, u32)) -> Result<(), String> {
        let allowed = || {
            let same_session = {
                let st = lock(state);
                st.session_generation == lease.generation
                    && std::ptr::eq(Arc::as_ptr(&st.stop), stop)
                    && st.running && !st.stopping && !stop.load(Ordering::Acquire)
                    && !st.pause_signal.load(Ordering::Acquire)
            };
            same_session && hwnd == tick.hwnd && game_pid != 0 && game_pid == tick.capture_pid
                && crate::window720::window_pid(hwnd) == game_pid
                && !crate::window720::is_minimized(hwnd)
                && tick.steam_input.as_ref().is_none_or(|session| session.verified())
        };
        if !allowed() || !self.unpark_release_confirmed(lease, state) {
            return Err("解除停靠后原手柄会话或窗口已变化".into());
        }
        let epoch = lease.epoch.ok_or("解除停靠缺少 XInput 接管凭据")?;
        let before = self.timed_proxy_reply().ok_or("解除停靠未找到 XInput 回报")?.0.state_calls;
        self.resume_after_pause(lease, tick, state, stop)?;
        let Self::Proxy(w) = self else { return Err("解除停靠时手柄后端已变化".into()); };
        confirm_reclaimed_unpark(w, (std::process::id(), epoch),
            (game_pid, before), allowed, Duration::from_millis(PROXY_SEEN_FRESH_MS),
            |writer| sample_proxy_reply(|| writer.proxy_reply(), v2_input::shm::tick_ms))
    }

    pub(super) fn pause_is_native(&self) -> bool {
        matches!(self, Self::Proxy(_))
    }
}

/// Only a current read of the newly reclaimed neutral sequence may resume a
/// hot-unpark session. Timeout/cancellation always restores native passthrough.
#[cfg(windows)]
fn confirm_reclaimed_unpark(
    w: &mut v2_input::PadWriter<'_>,
    (owner, epoch): (u32, u32),
    (game_pid, before): (u32, u32),
    mut allowed: impl FnMut() -> bool,
    budget: Duration,
    mut sample: impl FnMut(&v2_input::PadWriter<'_>) -> (v2_input::pad::ProxyReply, u64),
) -> Result<(), String> {
    let seq = w.seq() as u32;
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline && allowed()
        && w.is_owned(owner) && w.owner_epoch(owner) == Some(epoch)
    {
        let (reply, now) = sample(w);
        if read_receipt(reply, now, seq, before, || Some(game_pid)) && Instant::now() < deadline && allowed()
            && w.is_owned(owner) && w.owner_epoch(owner) == Some(epoch)
        {
            return Ok(());
        }
        // Keep only the newly reclaimed neutral state alive, not a press.
        if !allowed() || !w.is_owned(owner) || w.owner_epoch(owner) != Some(epoch) { break; }
        w.heartbeat(now);
        std::thread::sleep(Duration::from_millis(50));
    }
    if w.owner_epoch(owner) == Some(epoch) {
        w.panic_release();
    }
    Err("等待新中性输入回报超时或会话已变化".into())
}

#[cfg(all(windows, test))]
#[test]
fn hot_unpark_neutral_read_gate_returns_native_on_stale_wrong_target_and_cancel() {
    use v2_input::{PadWriter, PadState};
    use v2_input::pad::{ProxyReply, TARGET_GLOBAL};
    let owner = std::process::id();
    for variant in 0..7 {
        let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
        let mut w = PadWriter::new(&mut bytes).unwrap();
        w.init(owner);
        w.set_active(true, false);
        w.publish(&PadState::neutral().with_button(1));
        let old = w.seq() as u32;
        let epoch = w.owner_epoch(owner).unwrap();
        w.panic_release();
        assert!(w.release_confirmed() && !w.is_owned(owner)); // Before window restore.
        assert!(w.reclaim_paused(owner, epoch, TARGET_GLOBAL)); // After verified render.
        let seq = w.seq();
        let mut checks = 0;
        let allowed = || { checks += 1; variant != 4 && (variant != 5 || checks < 2) };
        let lease_epoch = if variant == 6 { epoch.wrapping_add(1) } else { epoch };
        let result = confirm_reclaimed_unpark(&mut w, (owner, lease_epoch), (123, 11),
            allowed, Duration::from_millis(5), |_| (ProxyReply {
                seen_at_ms: Some(if variant == 3 { 1 } else { 6000 }),
                pid: if variant == 2 { 321 } else { 123 },
                state_calls: if variant == 1 { 11 } else { 12 },
                last_served_seq: if variant == 3 { old } else { seq as u32 },
                ..Default::default()
            }, 6001));
        if variant == 0 {
            assert!(result.is_ok() && w.is_owned(owner));
            assert_eq!(w.seq(), seq, "read gate must not submit a button");
        } else if variant == 6 {
            assert!(result.is_err() && w.is_owned(owner), "foreign epoch must not be modified");
            assert_eq!(w.seq(), seq);
        } else {
            assert!(result.is_err() && w.release_confirmed(), "variant {variant} must release");
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn sample_proxy_reply(
    read: impl FnOnce() -> v2_input::pad::ProxyReply,
    clock: impl FnOnce() -> u64,
) -> (v2_input::pad::ProxyReply, u64) {
    // A game poll may update the heartbeat during the read. Compare it
    // against a clock sample taken after that read, never against an older one.
    let reply = read();
    (reply, clock())
}

#[cfg(any(windows, test))]
fn read_receipt(
    reply: v2_input::pad::ProxyReply,
    now_ms: u64,
    seq: u32,
    before: u32,
    game_pid: impl FnOnce() -> Option<u32>,
) -> bool {
    seq != 0
        && reply.last_served_seq == seq
        && reply.state_calls != 0
        && reply.state_calls != before
        && reply.fresh(now_ms, PROXY_SEEN_FRESH_MS)
        && reply.pid != 0
        && game_pid() == Some(reply.pid)
}

#[cfg(test)]
mod proxy_heartbeat_sampling_tests {
    use super::{read_receipt, sample_proxy_reply};
    use std::cell::Cell;
    use v2_input::pad::ProxyReply;

    #[test]
    fn read_needs_fresh_state_call_from_bound_game_for_this_press() {
        let reply = ProxyReply {
            seen_at_ms: Some(100), pid: 123, state_calls: 22, last_served_seq: 6,
            ..Default::default()
        };
        assert!(read_receipt(reply, 101, 6, 21, || Some(123)));
        assert!(!read_receipt(reply, 101, 6, 21, || Some(321)));
        assert!(!read_receipt(reply, 101, 6, 21, || None));
        assert!(!read_receipt(reply, 101, 6, 22, || unreachable!()));
        assert!(!read_receipt(reply, 101, 8, 21, || unreachable!()));
        assert!(!read_receipt(reply, 99, 6, 21, || unreachable!()));
        assert!(!read_receipt(reply, 5101, 6, 21, || unreachable!()));
        let empty = ProxyReply { last_served_seq: 0, ..reply };
        assert!(!read_receipt(empty, 101, 0, 21, || unreachable!()));
    }

    #[test]
    fn concurrent_heartbeat_is_not_compared_to_an_older_clock() {
        let time = Cell::new(100);
        let (reply, checked_at) = sample_proxy_reply(
            || {
                time.set(101);
                ProxyReply {
                    seen_at_ms: Some(101),
                    pid: 21528,
                    calls: 103,
                    state_calls: 100,
                    query_calls: 2,
                    set_state_calls: 1,
                    last_served_seq: 12,
                    dll_read_seq: [12, 0],
                }
            },
            || time.get(),
        );
        assert_eq!(reply.age_ms(checked_at), Some(0));
        assert!(reply.fresh(checked_at, 5_000));
        assert!(reply.observed_after(100, checked_at));
        assert!(!reply.fresh(checked_at + 5_001, 5_000));
        assert!(!reply.fresh(100, 5_000));
        assert!(!ProxyReply::default().fresh(checked_at, 5_000));
    }
}

#[cfg(target_os = "windows")]
impl WorkerPad<'_> {
    pub(super) fn timed_proxy_reply(&self) -> Option<(v2_input::pad::ProxyReply, u64)> {
        match self {
            Self::Proxy(w) => Some(sample_proxy_reply(|| w.proxy_reply(), v2_input::shm::tick_ms)),
            Self::Viiper(_) => None,
        }
    }

    /// G32：取走本拍 VIIPER 提交失败次数（宿主按拍折叠成一次失败事件
    /// 喂给 `PadRebuildTracker`）；代理提交永不失败，恒 0。
    pub(super) fn take_pad_submit_failures(&mut self) -> u32 {
        match self {
            Self::Proxy(_) => 0,
            Self::Viiper(v) => v.take_submit_failures(),
        }
    }

    /// G32：最近一次提交失败的原文（日志行「连续第 N 次：…」用；
    /// 代理恒 `None`，日志改用 `proxy_seen` 陈旧说明）。
    pub(super) fn last_pad_submit_error(&self) -> Option<String> {
        match self {
            Self::Proxy(_) => None,
            Self::Viiper(v) => v.last_submit_error_text(),
        }
    }
}

// One observation per engine step. Read receipt is positive evidence only:
// the proxy can overwrite its last sequence before the next poll.
#[cfg(windows)]
pub(super) struct InputProbe<'a, 'm> {
    pad: &'a mut WorkerPad<'m>,
    hwnd: isize,
    expected_pid: u32,
    window_pid: fn(isize) -> u32,
    target_blocked: bool,
    pressed: Option<(u32, u32)>,
    last_seq: Option<u64>,
    pub(super) at: Option<i64>,
    pub(super) failed: bool,
    pub(super) read: Option<bool>,
}

#[cfg(windows)]
impl<'a, 'm> InputProbe<'a, 'm> {
    pub(super) fn new(pad: &'a mut WorkerPad<'m>, hwnd: isize, expected_pid: u32) -> Self {
        Self::with_pid_probe(pad, hwnd, expected_pid, crate::window720::window_pid)
    }

    fn with_pid_probe(pad: &'a mut WorkerPad<'m>, hwnd: isize, expected_pid: u32,
        window_pid: fn(isize) -> u32) -> Self {
        Self { pad, hwnd, expected_pid, window_pid, target_blocked: false,
            pressed: None, last_seq: None, at: None, failed: false, read: None }
    }

    fn target_valid(&self) -> bool {
        !self.target_blocked && self.expected_pid != 0 && (self.window_pid)(self.hwnd) == self.expected_pid
    }

    fn block_target(&mut self) {
        self.target_blocked = true;
        self.failed = true;
        self.read = None;
        self.pressed = None;
        self.last_seq = None;
        self.pad.publish(&v2_input::PadState::neutral());
    }

    pub(super) fn sample(&mut self) {
        if let Some((seq, before)) = self.pressed {
            if !self.target_valid() {
                self.block_target();
                return;
            }
            let Some((reply, now)) = self.pad.timed_proxy_reply() else { return };
            // A stale/missing receipt is unknown; a replacement PID can
            // never acknowledge input that belonged to the old window.
            if read_receipt(reply, now, seq, before, || {
                self.target_valid().then_some(self.expected_pid)
            }) {
                self.read = Some(true);
            }
        }
    }
}

#[cfg(all(windows, test))]
#[test]
fn proxy_publish_does_not_imply_a_game_read() {
    use v2_input::{PadWriter, PadState};
    #[repr(align(8))]
    struct Buffer([u8; v2_input::pad::STRUCT_SIZE]);
    let mut buf = Buffer([0; v2_input::pad::STRUCT_SIZE]);
    let mut writer = PadWriter::new(&mut buf.0).unwrap();
    writer.init(std::process::id());
    writer.set_active(true, false);
    let mut pad = WorkerPad::Proxy(writer);
    let mut probe = InputProbe::with_pid_probe(&mut pad, 0, 123, |_| 123);
    probe.publish(&PadState::neutral());
    assert!(probe.at.is_none());
    assert_eq!(probe.submission_evidence(), Some((false, None)));
    probe.publish(&PadState::neutral().with_button(1));
    probe.publish(&PadState::neutral());
    assert!(probe.at.is_some() && !probe.failed);
    assert_eq!(probe.read, None);
    // A receipt from an earlier active submission cannot be inherited by a
    // later one in the same engine step. Neutral release keeps the receipt.
    probe.read = Some(true);
    probe.publish(&PadState::neutral());
    assert_eq!(probe.read, Some(true));
    assert_eq!(probe.submission_evidence(), Some((true, Some(true))));
    probe.publish(&PadState::neutral().with_button(2));
    assert_eq!(probe.read, None);
    let submitted_seq = probe.last_pad_sequence();
    assert!(submitted_seq.is_some());
    probe.publish(&PadState::neutral());
    assert_eq!(probe.last_pad_sequence(), submitted_seq);
}

#[cfg(all(windows, test))]
#[test]
fn session_input_hands_back_on_stop_pause_and_unwind_without_touching_another_owner() {
    use v2_input::{PadWriter, PadState};
    let owner = std::process::id();
    for (pid, paused, fault) in [(owner, false, false), (owner, true, false),
        (owner, false, true), (owner.wrapping_add(1), false, true)]
    {
        let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
        let mut w = PadWriter::new(&mut bytes).unwrap();
        w.init(pid);
        w.set_active(true, false);
        w.publish(&PadState::neutral().with_button(1));
        if paused { w.panic_release(); }
        let seq = w.seq();
        let mut pad = WorkerPad::Proxy(w);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _session = SessionInput(&mut pad);
            assert!(!fault, "simulated worker unwind");
        }));
        assert_eq!(result.is_err(), fault);
        let WorkerPad::Proxy(w) = pad else { unreachable!() };
        if pid == owner { assert!(w.release_confirmed()); }
        else { assert!(w.is_owned(pid)); }
        if paused || pid != owner { assert_eq!(w.seq(), seq); }
    }
}

#[cfg(all(windows, test))]
#[test]
fn proxy_released_before_stop_evidence_and_drop_is_idempotent() {
    use v2_input::{PadWriter, PadState};
    let owner = std::process::id();
    for pid in [owner, owner.wrapping_add(1)] {
        let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
        let mut w = PadWriter::new(&mut bytes).unwrap();
        w.init(pid);
        w.set_active(true, false);
        w.publish(&PadState::neutral().with_button(1));
        let pressed = w.seq();
        let mut pad = WorkerPad::Proxy(w);
        let session = SessionInput(&mut pad);
        session.0.release_session_proxy();
        let WorkerPad::Proxy(w) = &*session.0 else { unreachable!() };
        if pid == owner { assert!(w.release_confirmed()); }
        else { assert!(w.is_owned(pid) && w.seq() == pressed); }
        let after = w.seq();
        drop(session);
        assert!(matches!(&pad, WorkerPad::Proxy(w) if w.seq() == after));
    }
}

#[cfg(all(windows, test))]
#[test]
fn paused_proxy_ignores_heartbeat_and_blocks_non_neutral_submission() {
    use v2_input::{PadWriter, PadState};
    let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
    let mut w = PadWriter::new(&mut bytes).unwrap();
    w.init(std::process::id());
    w.set_active(true, false);
    w.panic_release();
    let seq = w.seq();
    let mut pad = WorkerPad::Proxy(w);
    let mut probe = InputProbe::with_pid_probe(&mut pad, 0, 123, |_| 123);
    probe.heartbeat(500);
    probe.publish(&PadState::neutral());
    probe.publish(&PadState::neutral().with_button(1));
    assert_eq!(probe.submission_evidence(), Some((false, None)));
    assert!(matches!(&pad, WorkerPad::Proxy(w) if w.seq() == seq && w.release_confirmed()));
}

#[cfg(all(windows, test))]
#[test]
fn changed_capture_target_rejects_non_neutral_and_erases_receipt() {
    use v2_input::{PadWriter, PadState};
    let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
    let mut writer = PadWriter::new(&mut bytes).unwrap();
    writer.init(std::process::id());
    writer.set_active(true, false);
    let mut pad = WorkerPad::Proxy(writer);
    let mut probe = InputProbe::with_pid_probe(&mut pad, 0, 123, |_| 123);
    probe.publish(&PadState::neutral().with_button(1));
    assert!(probe.submission_evidence().unwrap().0);
    assert!(probe.last_pad_sequence().is_some());
    probe.window_pid = |_| 321; // Same HWND returned by the shell, but now a new process.
    probe.publish(&PadState::neutral().with_button(2));
    assert_eq!(probe.submission_evidence(), Some((false, None)));
    assert_eq!(probe.last_pad_sequence(), None);
    assert!(probe.failed && probe.target_blocked);
    probe.window_pid = |_| 123;
    probe.publish(&PadState::neutral().with_button(2));
    assert_eq!(probe.submission_evidence(), Some((false, None)));
    assert!(probe.target_blocked, "once invalid, the step cannot revive");
}

#[cfg(windows)]
impl PadSink for InputProbe<'_, '_> {
    fn submission_evidence(&self) -> Option<(bool, Option<bool>)> {
        Some((self.at.is_some() && !self.failed, self.read))
    }
    fn last_pad_sequence(&self) -> Option<u64> {
        self.last_seq
    }
    fn publish(&mut self, state: &v2_input::PadState) {
        self.sample();
        let active = *state != v2_input::PadState::neutral();
        if active && self.at.is_none() {
            self.at = Some(chrono::Utc::now().timestamp_millis());
        }
        // Check the capture-bound PID again immediately before non-neutral
        // input, not just before OCR/decision. On mismatch latch rejection
        // for the whole step and send only neutral to our own mapping.
        if active && !self.target_valid() {
            self.block_target();
            return;
        }
        match &mut *self.pad {
            WorkerPad::Proxy(w) => {
                // A paused or foreign mapping is physically released. Even
                // neutral output/telemetry must not overwrite another owner.
                if !w.is_owned(std::process::id()) {
                    if active {
                        self.failed = true;
                        self.read = None;
                        self.pressed = None;
                        self.last_seq = None;
                    }
                    return;
                }
                let before = active.then(|| w.proxy_reply().state_calls);
                let seq = w.publish(state);
                if active {
                    self.read = None; // A new key needs its own receipt.
                    self.last_seq = Some(u64::from(seq as u32));
                }
                self.pressed = before.map(|calls| (seq as u32, calls));
            }
            WorkerPad::Viiper(v) => {
                let before = v.pending_submit_failures();
                v.publish(state);
                self.failed |= v.pending_submit_failures() != before;
            }
        }
    }
    fn heartbeat(&mut self, now_ms: u64) { self.pad.heartbeat(now_ms); }
    fn panic_release(&mut self) {
        self.sample();
        self.pressed = None;
        self.pad.panic_release();
    }
}

#[cfg(target_os = "windows")]
impl PadSink for WorkerPad<'_> {
    fn publish(&mut self, state: &v2_input::PadState) {
        match self {
            Self::Proxy(w) => {
                if w.is_owned(std::process::id()) { let _ = w.publish(state); }
            }
            Self::Viiper(v) => v.publish(state),
        }
    }
    fn heartbeat(&mut self, now_ms: u64) {
        match self {
            Self::Proxy(w) => {
                if w.is_owned(std::process::id()) { w.heartbeat(now_ms); }
            }
            Self::Viiper(v) => v.heartbeat(now_ms),
        }
    }
    fn panic_release(&mut self) {
        match self {
            Self::Proxy(w) => {
                if w.owner_epoch(std::process::id()).is_some() { w.panic_release(); }
            }
            Self::Viiper(v) => v.panic_release(),
        }
    }
}

#[cfg(any(windows, test))]
pub(super) struct SteamGuardedPad<'a> {
    pub(super) inner: &'a mut dyn PadSink,
    pub(super) verified: &'a dyn Fn() -> bool,
    pub(super) stop: &'a AtomicBool,
    pub(super) blocked: bool,
}

#[cfg(any(windows, test))]
impl PadSink for SteamGuardedPad<'_> {
    fn submission_evidence(&self) -> Option<(bool, Option<bool>)> {
        if self.blocked { Some((false, None)) } else { self.inner.submission_evidence() }
    }
    fn last_pad_sequence(&self) -> Option<u64> {
        if self.blocked { None } else { self.inner.last_pad_sequence() }
    }
    fn publish(&mut self, pad: &v2_input::PadState) {
        if *pad == v2_input::PadState::neutral() {
            self.inner.publish(pad);
        } else if !self.blocked && !self.stop.load(Ordering::Acquire) {
            if (self.verified)() {
                self.inner.publish(pad);
            } else {
                self.blocked = true;
                self.stop.store(true, Ordering::Release);
                self.inner.panic_release();
            }
        }
    }
    fn heartbeat(&mut self, now_ms: u64) { self.inner.heartbeat(now_ms); }
    fn panic_release(&mut self) { self.inner.panic_release(); }
}

#[cfg(test)]
mod steam_input_gate_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn account_change_releases_controller_and_blocks_all_following_buttons() {
        #[derive(Default)]
        struct Pad(Vec<v2_input::PadState>);
        impl PadSink for Pad {
            fn publish(&mut self, state: &v2_input::PadState) { self.0.push(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) { self.0.push(v2_input::PadState::neutral()); }
        }
        let valid = Cell::new(true);
        let stop = AtomicBool::new(false);
        let mut pad = Pad::default();
        let down = v2_input::PadState::neutral().with_button(1);
        let verify = || valid.get();
        let mut gate = SteamGuardedPad { inner: &mut pad, verified: &verify, stop: &stop, blocked: false };
        gate.publish(&down);
        valid.set(false);
        gate.publish(&down);
        assert!(gate.blocked);
        assert_eq!(gate.submission_evidence(), Some((false, None)));
        assert!(stop.load(Ordering::Acquire));
        valid.set(true);
        gate.publish(&down);
        assert_eq!(pad.0, [down, v2_input::PadState::neutral()]);
    }
}

/// 恢复本助手持有的禁用记录并记日志；无记录不扫描已禁用设备，
/// 以免恢复用户手动禁用的手柄。读取异常视作待核验，不能假装没有记录。
/// 失联节点与无法确认的记录继续保留，供下次恢复重试。
#[cfg(target_os = "windows")]
pub(super) fn restore_pads_logged(state: &Arc<Mutex<HostState>>, data_dir: &Path, trigger: &str) {
    restore_pads_logged_if(state, data_dir, trigger, || true);
}

#[cfg(target_os = "windows")]
pub(super) fn restore_pads_logged_if(
    state: &Arc<Mutex<HostState>>, data_dir: &Path, trigger: &str, allowed: impl Fn() -> bool,
) {
    if !allowed() || !has_pending_restore(data_dir) {
        return;
    }
    lock(state).push_log(
        "info",
        format!("检测到本助手待恢复的手柄记录，正在核验（{trigger}）…"),
    );
    match v2_input::restore_physical_pads_if(data_dir, allowed) {
        Ok(None) => {}
        Ok(Some(r)) => {
            let level = if r.success || r.deferred_missing_devices { "info" } else { "warn" };
            lock(state).push_log(level, r.message);
        }
        Err(e) => lock(state).push_log(
            "warn",
            format!(
                "恢复真实手柄失败（{e}）：禁用记录已保留，请以管理员身份运行一次 eFootball Bot 后重试"
            ),
        ),
    }
}

/// G32：一次重建尝试的结果。VIIPER 当场可判（`IsConnected`）；代理
/// `reclaim` 无返回值，裁决延迟到下次 `proxy_seen` 周期检查。
#[cfg(target_os = "windows")]
enum PadRebuildOutcome {
    /// VIIPER 重建已出结果（`true` = 已重连且 `IsConnected`）。
    Rebuilt(bool),
    /// 代理夺回已发出，待下次 `proxy_seen` 检查裁决。
    VerdictPending,
}

/// G32：按 C# `BotEngine.ReconnectPadAsync`（`:1592`）重建手柄。
///
/// - VIIPER：`Disconnect` → 配了隐藏物理手柄则重藏一次（+300ms）
///   → 等 500ms → `Connect`，再做玩家 1 见证；重建期间不改变场景逻辑。
/// - 代理：`PadWriter::reclaim` 夺回映射（写头 + 发布中性状态），
///   返回 [`PadRebuildOutcome::VerdictPending`]。
#[cfg(target_os = "windows")]
fn rebuild_pad(pad: &mut WorkerPad, hide_physical: bool, data_dir: &Path,
    steam_input: Option<&crate::steam_rotation::SteamInputSession>, stop: &AtomicBool) -> PadRebuildOutcome {
    // A stop/account change may have arrived while inference or recovery
    // was running. Do not reacquire the mapping or reconnect a virtual pad
    // once that session is no longer authorized.
    if stop.load(Ordering::Acquire) || steam_input.is_some_and(|s| !s.verified()) {
        pad.panic_release();
        return PadRebuildOutcome::Rebuilt(false);
    }
    match pad {
        WorkerPad::Viiper(_) => {
            if let WorkerPad::Viiper(old) = pad {
                old.disconnect();
            }
            if hide_physical {
                if let Err(e) = v2_input::hide_physical_pads_cancellable(data_dir, || {
                    stop.load(Ordering::Acquire) || steam_input.is_some_and(|s| !s.verified())
                }) {
                    eprintln!("[v2-input] VIIPER 重建时重藏物理手柄失败：{e}");
                }
                if !v2_input::pad_takeover_quiescent(data_dir) {
                    return PadRebuildOutcome::Rebuilt(false);
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            std::thread::sleep(Duration::from_millis(500));
            if stop.load(Ordering::Acquire) || steam_input.is_some_and(|s| !s.verified()) {
                return PadRebuildOutcome::Rebuilt(false);
            }
            match ViiperPad::connect(bundled_viiper_path().as_deref()) {
                Ok(mut new_pad) => {
                    let allowed = || !stop.load(Ordering::Acquire) && steam_input.is_none_or(|s| s.verified());
                    let pad_ref = std::cell::RefCell::new(&mut new_pad);
                    let witness = v2_input::pad_probe::witness(
                        IDENTITY_CODE,
                        |lx, ly| {
                            if allowed() {
                                let mut state = v2_input::PadState::neutral();
                                state.thumb_lx = lx;
                                state.thumb_ly = ly;
                                let _ = pad_ref.borrow_mut().submit(&state);
                            }
                        },
                        || { let _ = pad_ref.borrow_mut().submit(&v2_input::PadState::neutral()); },
                        || v2_input::pad_probe::try_read_slot(0),
                    );
                    let ok = allowed() && new_pad.is_connected() && witness.virtual_in_slot0;
                    if !ok { new_pad.disconnect(); }
                    *pad = WorkerPad::Viiper(new_pad);
                    PadRebuildOutcome::Rebuilt(ok)
                }
                Err(e) => {
                    eprintln!("[v2-input] VIIPER 重建连接失败：{e}");
                    PadRebuildOutcome::Rebuilt(false)
                }
            }
        }
        WorkerPad::Proxy(w) => {
            w.reclaim(
                std::process::id(),
                v2_input::pad::TARGET_GLOBAL,
                &v2_input::PadState::neutral(),
            );
            PadRebuildOutcome::VerdictPending
        }
    }
}

#[cfg(all(windows, test))]
#[test]
fn stopped_session_cannot_reclaim_controller_during_rebuild() {
    let mut bytes = [0u8; v2_input::pad::STRUCT_SIZE];
    let mut writer = v2_input::pad::PadWriter::new(&mut bytes).unwrap();
    writer.init(std::process::id());
    writer.set_targets(v2_input::pad::TARGET_GLOBAL);
    writer.set_active(true, false);
    writer.publish(&v2_input::PadState::neutral().with_button(1));
    let mut pad = WorkerPad::Proxy(writer);
    let stopped = AtomicBool::new(true);
    let result = rebuild_pad(&mut pad, false, Path::new("."), None, &stopped);
    assert!(matches!(result, PadRebuildOutcome::Rebuilt(false)));
    assert!(matches!(&pad, WorkerPad::Proxy(writer) if writer.release_confirmed()));
}

#[cfg(target_os = "windows")]
pub(super) fn proxy_diagnostic(
    reply: v2_input::pad::ProxyReply,
    now_ms: u64,
    game_pid: Option<u32>,
    loaded: Option<bool>,
) -> String {
    let module = match (game_pid, loaded) {
        (_, Some(true)) => "已加载",
        (_, Some(false)) => "未加载",
        (None, None) => "未定位到游戏进程",
        (_, None) => "加载状态无法确认",
    };
    let age = match (reply.seen_at_ms, reply.age_ms(now_ms)) {
        (None, _) => "无回报".to_string(),
        (_, Some(age)) => format!("{age}ms"),
        _ => "时间戳无效".to_string(),
    };
    let game = game_pid.map_or_else(|| "未知".to_string(), |pid| pid.to_string());
    format!(
        "DLL={module} · 游戏PID={game} · 回报PID={} · 距上次回报={age} · 输入读取={} · 查询={} · 震动={} · 已读序号={}",
        reply.pid,
        reply.state_calls,
        reply.query_calls,
        reply.set_state_calls,
        reply.last_served_seq
    )
}

/// G32：每拍的手柄提交失败处理（C# 提交失败分支 `:929` 的宿主侧）。
///
/// 信号源：VIIPER 每拍取走的提交失败计数（已折叠成一拍一次事件）；
/// 代理每 30s 的 `proxy_seen` 周期检查（陈旧 = 一次失败事件，
/// fresh = 成功复位；待裁决的重建由本次检查判胜负）。
/// 返回 `true` = 重建连续失败 2 次，调用方应记错并停机。
#[cfg(target_os = "windows")]
pub(super) fn handle_pad_rebuild(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    pad: &mut WorkerPad,
    tick: &mut WindowsTickState,
    now: Instant,
    stop: &AtomicBool,
) -> bool {
    // No recovery work (especially a reclaim) should begin after stop.
    if stop.load(Ordering::Acquire) {
        pad.panic_release();
        return false;
    }
    let uses_proxy = matches!(pad, WorkerPad::Proxy(_));
    let give_up = |action: PadRebuildAction, state: &Arc<Mutex<HostState>>| -> bool {
        if action == PadRebuildAction::GiveUp {
            let message = if uses_proxy {
                "手柄代理重建失败，请查看最近的代理诊断后重试"
            } else {
                "虚拟手柄重建失败，请检查 VIIPER 驱动后重试"
            };
            lock(state).note_error(message.to_string());
            true
        } else {
            false
        }
    };

    let mut failures = pad.take_pad_submit_failures();
    let mut proxy_failure = None;
    // 代理周期性检查（每 30s）：待裁决的重建由本次检查判胜负；
    // 无待裁决时 fresh 复位、stale 按加载状态裁决（P1-5）。
    if let Some(next) = tick.proxy_watch.next {
        if now >= next {
            tick.proxy_watch.next = Some(now + PROXY_SEEN_CHECK_DELAY);
            let (reply, now_ms) = pad.timed_proxy_reply()
                .unwrap_or_else(|| (v2_input::pad::ProxyReply::default(), v2_input::shm::tick_ms()));
            let fresh = reply.fresh(now_ms, PROXY_SEEN_FRESH_MS);
            let pending = tick.proxy_watch.pending.take();
            // Normal heartbeat polls need no process enumeration. A failed or
            // post-rebuild check records the module verdict separately from the heartbeat.
            let (game_pid, loaded, deployed_after_start) = if !fresh || pending.is_some() {
                let pid = game_pid_from_window();
                let (loaded, deployed) = pid.map(probe_proxy_module).unwrap_or((None, false));
                (pid, loaded, deployed)
            } else {
                (None, None, false)
            };
            {
                let mut st = lock(state);
                let ph = &mut st.diagnostic_telemetry.pad_health;
                ph.backend = "XInputProxy".to_string();
                ph.record_proxy_reply(reply, now_ms, fresh, loaded);
            }
            if let Some(e) = lock(engine).as_mut() {
                e.note_proxy_heartbeat(fresh);
            }
            let verdict = v2_bot::pad_rebuild::classify_proxy_seen(fresh, loaded, deployed_after_start);
            // 游戏启动早于代理投放：运行中的进程永远不会加载新 DLL，
            // 立即失败并明说完全退出游戏重开，不进重建循环。
            if verdict == ProxySeenVerdict::FailDeployedAfterStart {
                let detail = proxy_diagnostic(reply, now_ms, game_pid, loaded);
                lock(state).note_error(format!(
                    "游戏启动早于手柄代理投放。请完全退出 eFootball，重启后再开始挂机。{STEAM_INPUT_HELP}（{detail}）"
                ));
                return true;
            }
            if let Some(marker) = pending {
                // Preserve the existing recovery policy, but do not claim a
                // successful input round-trip if only the module was observed.
                let ok = matches!(
                    verdict,
                    ProxySeenVerdict::Ok | ProxySeenVerdict::WaitLoadedNotPolling
                );
                let action = lock(engine)
                    .as_mut()
                    .map(|e| e.note_pad_rebuilt(ok))
                    .unwrap_or(PadRebuildAction::None);
                let detail = proxy_diagnostic(reply, now_ms, game_pid, loaded);
                lock(state).diagnostic_telemetry.record_recovery("pad_rebuild", ok, &detail);
                let response = if reply.observed_after(marker, now_ms) {
                    if game_pid == Some(reply.pid) {
                        "收到当前游戏进程的新回报"
                    } else {
                        "收到新回报，但未确认来自当前游戏进程"
                    }
                } else {
                    "未收到可确认的重建后新回报"
                };
                lock(state).push_log(
                    if ok { "info" } else { "warn" },
                    format!("[手柄代理] 重建复查：{response}（{detail}）"),
                );
                if give_up(action, state) {
                    return true;
                }
            } else {
                match verdict {
                    ProxySeenVerdict::Ok | ProxySeenVerdict::WaitLoadedNotPolling => {
                        if let Some(e) = lock(engine).as_mut() {
                            e.note_pad_submit_ok();
                        }
                    }
                    ProxySeenVerdict::Failure => {
                        failures += 1;
                        proxy_failure = Some(format!("[手柄代理] 未收到近期回报（{}）", proxy_diagnostic(reply, now_ms, game_pid, loaded)));
                    }
                    // 已在上面处理（直接停机）。
                    ProxySeenVerdict::FailDeployedAfterStart => unreachable!(),
                }
            }
            // 已加载未轮询：60s 节流记一条“继续等待”，不刷屏、不计失败。
            if verdict == ProxySeenVerdict::WaitLoadedNotPolling {
                let due = tick.proxy_watch.last_wait_log.is_none_or(|t| {
                    now.duration_since(t) >= Duration::from_secs(60)
                });
                if due {
                    tick.proxy_watch.last_wait_log = Some(now);
                    lock(state).push_log(
                        "info",
                        format!(
                            "[手柄代理] DLL 已加载，但未收到近期回报；继续等待，不计失败（{}）",
                            proxy_diagnostic(reply, now_ms, game_pid, loaded)
                        ),
                    );
                }
            }
        }
    }
    if failures == 0 {
        if matches!(pad, WorkerPad::Viiper(_)) {
            if let Some(e) = lock(engine).as_mut() {
                e.note_pad_submit_ok();
            }
        }
        return false;
    }
    let action = lock(engine)
        .as_mut()
        .map(|e| e.note_pad_submit_failure())
        .unwrap_or(PadRebuildAction::None);
    let streak = lock(engine)
        .as_ref()
        .map(|e| e.pad_fail_streak())
        .unwrap_or(0);
    let detail = pad
        .last_pad_submit_error()
        .or(proxy_failure)
        .unwrap_or_else(|| "手柄回报状态未知".to_string());
    lock(state).push_log(
        "warn",
        format!("虚拟手柄提交失败（连续第 {streak} 次）：{detail}"),
    );
    match action {
        PadRebuildAction::None => false,
        PadRebuildAction::Rebuild => {
            // 待裁决期间不再重建；2s 节流（C# 重建失败后等 2000ms）。
            if tick.proxy_watch.pending.is_some() {
                return false;
            }
            if let Some(last) = tick.pad_last_rebuild_attempt {
                if now.duration_since(last) < Duration::from_secs(2) {
                    return false;
                }
            }
            tick.pad_last_rebuild_attempt = Some(now);
            lock(state).push_log(
                "warn",
                "虚拟手柄提交连续失败或玩家 1 归属漂移，正在重建控制器自愈…",
            );
            match rebuild_pad(pad, tick.hide_physical, &tick.data_dir, tick.steam_input.as_ref(), stop) {
                PadRebuildOutcome::Rebuilt(ok) => {
                    let action = lock(engine)
                        .as_mut()
                        .map(|e| e.note_pad_rebuilt(ok))
                        .unwrap_or(PadRebuildAction::None);
                    lock(state).diagnostic_telemetry.record_recovery(
                        "pad_rebuild", ok, if ok { "虚拟手柄重建成功" } else { "虚拟手柄重建失败" },
                    );
                    if ok {
                        lock(state).push_log("info", "虚拟手柄已重建，挂机继续。");
                    }
                    give_up(action, state)
                }
                PadRebuildOutcome::VerdictPending => {
                    tick.proxy_watch.reclaim(Instant::now(), v2_input::shm::tick_ms());
                    false
                }
            }
        }
        PadRebuildAction::GiveUp => give_up(action, state),
    }
}
