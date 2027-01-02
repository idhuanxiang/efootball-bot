//! Worker runtime guards & policy helpers extracted from `worker.rs`.
use super::*;

#[cfg(target_os = "windows")]
#[derive(Default)]
pub(super) struct SleepInhibitor {
    active: bool,
}

#[cfg(target_os = "windows")]
impl SleepInhibitor {
    pub(super) fn set_enabled(&mut self, enabled: bool, state: &Arc<Mutex<HostState>>) {
        if self.active == enabled {
            return;
        }
        use windows::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };
        let flags = if enabled {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: pure thread execution state flag call with no pointers or lifetimes.
        let prev = unsafe { SetThreadExecutionState(flags) };
        if prev.0 == 0 {
            lock(state).push_log(
                "warn",
                if enabled {
                    "启用挂机防休眠失败（SetThreadExecutionState 返回 0）"
                } else {
                    "释放挂机防休眠失败（SetThreadExecutionState 返回 0）"
                },
            );
            return;
        }
        self.active = enabled;
        lock(state).push_log(
            "info",
            if enabled {
                "已启用挂机防休眠（阻止系统自动休眠，允许正常息屏）"
            } else {
                "已释放挂机防休眠，恢复系统休眠策略"
            },
        );
    }
}

#[cfg(target_os = "windows")]
impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        if self.active {
            use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            // SAFETY: restore default thread execution state on worker exit/panic.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            self.active = false;
        }
    }
}

/// RAII toggle that lowers the worker/inference thread priority during smooth
/// mode or active matches so game frame pacing stays responsive on lower-core CPUs.
#[cfg(target_os = "windows")]
#[derive(Default)]
pub(super) struct WorkerPriorityGuard {
    below_normal: bool,
}

#[cfg(target_os = "windows")]
impl WorkerPriorityGuard {
    pub(super) fn set_below_normal(&mut self, enabled: bool) {
        if self.below_normal == enabled {
            return;
        }
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
            THREAD_PRIORITY_NORMAL,
        };
        let level = if enabled {
            THREAD_PRIORITY_BELOW_NORMAL
        } else {
            THREAD_PRIORITY_NORMAL
        };
        // SAFETY: pure thread priority toggle on the current worker thread.
        if unsafe { SetThreadPriority(GetCurrentThread(), level) }.is_ok() {
            self.below_normal = enabled;
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WorkerPriorityGuard {
    fn drop(&mut self) {
        if self.below_normal {
            use windows::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_NORMAL,
            };
            // SAFETY: restore normal thread priority on worker exit/panic.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) };
            self.below_normal = false;
        }
    }
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn should_hide_physical_pads(
    hide_physical: bool,
    pad_backend: v2_core::config::PadBackendKind,
) -> bool {
    hide_physical && matches!(pad_backend, v2_core::config::PadBackendKind::Viiper)
}

pub(super) fn error_backoff_ms(consecutive_errors: u32) -> u64 {
    match consecutive_errors {
        0..=2 => TICK_INTERVAL.as_millis() as u64,
        3 => 350,
        4 => 600,
        _ => 1_000,
    }
}

#[cfg(test)]
mod worker_stability_tests {
    use super::{error_backoff_ms, should_hide_physical_pads};
    use v2_core::config::PadBackendKind;

    #[test]
    fn progressive_error_backoff_caps_at_1000ms() {
        assert_eq!(error_backoff_ms(0), 200);
        assert_eq!(error_backoff_ms(1), 200);
        assert_eq!(error_backoff_ms(2), 200);
        assert_eq!(error_backoff_ms(3), 350);
        assert_eq!(error_backoff_ms(4), 600);
        assert_eq!(error_backoff_ms(5), 1_000);
        assert_eq!(error_backoff_ms(20), 1_000);
    }

    #[test]
    fn hide_physical_pads_only_runs_for_vigem_backend() {
        assert!(should_hide_physical_pads(true, PadBackendKind::Viiper));
        assert!(!should_hide_physical_pads(false, PadBackendKind::Viiper));
        assert!(!should_hide_physical_pads(true, PadBackendKind::XInputProxy));
        assert!(!should_hide_physical_pads(true, PadBackendKind::Unknown(99)));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn worker_priority_guard_toggles_idempotently_and_restores_on_drop() {
        let mut guard = super::WorkerPriorityGuard::default();
        assert!(!guard.below_normal);
        guard.set_below_normal(true);
        assert!(guard.below_normal);
        guard.set_below_normal(true);
        assert!(guard.below_normal);
        guard.set_below_normal(false);
        assert!(!guard.below_normal);
        guard.set_below_normal(true);
        drop(guard);
    }
}
