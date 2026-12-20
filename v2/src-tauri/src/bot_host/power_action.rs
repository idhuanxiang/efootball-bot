//! 电源动作（达标后关机/睡眠）单调令牌状态机（v3.6.4）。
//!
//! 将倒计时所有权与 `st.stop` 解耦，在 `HostState` 锁内同步完成
//! `Idle -> Scheduled(token) -> Executing(token) -> Idle`，杜绝：
//! 1. `spawn()` 后、`timer` 首次拿锁前调用 `stop()` 漏掉取消；
//! 2. 局域网 `ctl_stop()` 绕过取消逻辑；
//! 3. 连续调度两个倒计时互相覆盖/重复执行系统关机；
//! 4. 新会话 `start()` 启动失败后旧倒计时残留。
//!
//! 跨平台可编译可测（测试全部注入模拟 hook，不调用真实关机/睡眠）。

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PowerKind {
    Sleep,
    Shutdown,
}

impl PowerKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Sleep => "sleep",
            Self::Shutdown => "shutdown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum PowerState {
    #[default]
    Idle,
    Scheduled {
        token: u64,
        kind: PowerKind,
        auto_close: bool,
        remaining_secs: u64,
    },
    Executing {
        token: u64,
        kind: PowerKind,
    },
}

/// 挂在 `HostState` 上的电源动作控制器。
#[derive(Debug)]
pub(super) struct PowerActionController {
    next_token: u64,
    state: PowerState,
    wake_lock: Arc<Mutex<u64>>,
    wake_cv: Arc<Condvar>,
}

impl Default for PowerActionController {
    fn default() -> Self {
        Self {
            next_token: 0,
            state: PowerState::Idle,
            wake_lock: Arc::new(Mutex::new(0)),
            wake_cv: Arc::new(Condvar::new()),
        }
    }
}

impl PowerActionController {
    /// 同步登记新倒计时（在 spawn 线程之前调用），同时使任何旧令牌失效并唤醒旧线程。
    pub(super) fn schedule(
        &mut self,
        kind: PowerKind,
        total_secs: u64,
        auto_close: bool,
    ) -> u64 {
        self.next_token = self.next_token.wrapping_add(1).max(1);
        let token = self.next_token;
        self.state = PowerState::Scheduled {
            token,
            kind,
            auto_close,
            remaining_secs: total_secs,
        };
        self.notify_all();
        token
    }

    /// 取消当前待执行的倒计时。返回被取消的类型（供只记一次日志）。
    pub(super) fn cancel(&mut self) -> Option<PowerKind> {
        let cancelled = match self.state {
            PowerState::Scheduled { kind, .. } => Some(kind),
            PowerState::Idle | PowerState::Executing { .. } => None,
        };
        if cancelled.is_some() {
            self.state = PowerState::Idle;
            self.notify_all();
        }
        cancelled
    }

    /// 刷新剩余秒数；仅当 `token` 仍为当前 `Scheduled` 时返回 `true`。
    pub(super) fn update_remaining(&mut self, token: u64, remaining_secs: u64) -> bool {
        match &mut self.state {
            PowerState::Scheduled {
                token: cur,
                remaining_secs: rem,
                ..
            } if *cur == token => {
                *rem = remaining_secs;
                true
            }
            _ => false,
        }
    }

    /// 原子进入执行态；仅当 `token` 仍为当前 `Scheduled` 时返回 `true`。
    pub(super) fn begin_execute(&mut self, token: u64) -> bool {
        match self.state {
            PowerState::Scheduled { token: cur, kind, .. } if cur == token => {
                self.state = PowerState::Executing { token, kind };
                true
            }
            _ => false,
        }
    }

    /// 执行完成后归位 `Idle`；返回 `true` 表示令牌仍匹配且未被打断。
    pub(super) fn finish_execute(&mut self, token: u64) -> bool {
        match self.state {
            PowerState::Executing { token: cur, .. } if cur == token => {
                self.state = PowerState::Idle;
                true
            }
            _ => false,
        }
    }

    /// 若线程创建失败，撤销尚未启动的 `Scheduled` 令牌。
    pub(super) fn rollback_scheduled(&mut self, token: u64) {
        if matches!(self.state, PowerState::Scheduled { token: cur, .. } if cur == token) {
            self.state = PowerState::Idle;
            self.notify_all();
        }
    }

    pub(super) fn wait_handle(&self) -> (Arc<Mutex<u64>>, Arc<Condvar>) {
        (Arc::clone(&self.wake_lock), Arc::clone(&self.wake_cv))
    }

    pub(super) fn current_token(&self) -> u64 {
        self.next_token
    }

    pub(super) fn is_executing(&self, token: u64) -> bool {
        matches!(self.state, PowerState::Executing { token: cur, .. } if cur == token)
    }

    #[cfg(test)]
    pub(super) fn state(&self) -> PowerState {
        self.state
    }

    fn notify_all(&self) {
        if let Ok(mut epoch) = self.wake_lock.lock() {
            *epoch = epoch.wrapping_add(1);
            self.wake_cv.notify_all();
        }
    }
}

/// 可中断等待一小段时间（取消/新会话时通过 Condvar 立即唤醒，无需干等 1s）。
pub(super) fn wait_slice(
    wake_lock: &Mutex<u64>,
    wake_cv: &Condvar,
    expected_epoch: &mut u64,
    dur: Duration,
) {
    let Ok(guard) = wake_lock.lock() else {
        std::thread::sleep(dur);
        return;
    };
    if *guard != *expected_epoch {
        *expected_epoch = *guard;
        return;
    }
    let (next, _) = wake_cv.wait_timeout(guard, dur).unwrap_or_else(|e| e.into_inner());
    *expected_epoch = *next;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn cancel_invalidates_token_and_wakes_waiter_immediately() {
        let mut ctrl = PowerActionController::default();
        let token = ctrl.schedule(PowerKind::Shutdown, 60, false);
        let (wl, wcv) = ctrl.wait_handle();
        let mut epoch = *wl.lock().unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let c2 = Arc::clone(&cancelled);
        let h = thread::spawn(move || {
            let start = std::time::Instant::now();
            wait_slice(&wl, &wcv, &mut epoch, Duration::from_secs(5));
            assert!(start.elapsed() < Duration::from_secs(1), "cancel must wake immediately");
            c2.store(true, Ordering::Release);
        });
        thread::sleep(Duration::from_millis(20));
        assert_eq!(ctrl.cancel(), Some(PowerKind::Shutdown));
        assert!(!ctrl.begin_execute(token));
        assert_eq!(ctrl.state(), PowerState::Idle);
        h.join().unwrap();
        assert!(cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn double_schedule_allows_only_latest_token_to_execute() {
        let mut ctrl = PowerActionController::default();
        let t1 = ctrl.schedule(PowerKind::Sleep, 60, false);
        let t2 = ctrl.schedule(PowerKind::Shutdown, 60, true);
        assert_ne!(t1, t2);
        assert!(!ctrl.update_remaining(t1, 59));
        assert!(!ctrl.begin_execute(t1));
        assert!(ctrl.update_remaining(t2, 59));
        assert!(ctrl.begin_execute(t2));
        // Second execution attempt on same token must be rejected.
        assert!(!ctrl.begin_execute(t2));
        assert!(!ctrl.finish_execute(t1));
        assert!(ctrl.finish_execute(t2));
        assert_eq!(ctrl.state(), PowerState::Idle);
    }

    #[test]
    fn mocked_stop_before_timer_first_tick_prevents_power_call() {
        let called = Arc::new(AtomicUsize::new(0));
        let mut ctrl = PowerActionController::default();
        let token = ctrl.schedule(PowerKind::Shutdown, 2, false);
        // Simulate stop() arriving BEFORE the timer thread even executes its first instruction.
        assert_eq!(ctrl.cancel(), Some(PowerKind::Shutdown));
        if ctrl.begin_execute(token) {
            called.fetch_add(1, Ordering::Relaxed);
        }
        assert_eq!(called.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn rollback_only_clears_matching_token() {
        let mut ctrl = PowerActionController::default();
        let t1 = ctrl.schedule(PowerKind::Sleep, 60, false);
        let t2 = ctrl.schedule(PowerKind::Shutdown, 60, false);
        ctrl.rollback_scheduled(t1);
        assert!(matches!(ctrl.state(), PowerState::Scheduled { token, .. } if token == t2));
        ctrl.rollback_scheduled(t2);
        assert_eq!(ctrl.state(), PowerState::Idle);
    }
}
