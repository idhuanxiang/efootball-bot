//! 虚拟手柄提交失败计数与重建决策（G32，C# `BotEngine` 主循环
//! `PadSubmitException` 分支 + `ReconnectPadAsync` 的纯逻辑部分）。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/BotEngine.cs:576`（`failStreak` /
//! `reconnectFails`）、`:929`（提交失败分支）、`:1592`（`ReconnectPadAsync`）。
//!
//! # C# 口径（照搬）
//!
//! - 每轮提交失败记一次（封顶 10 次）；成功一轮即清零 `fail_streak`
//!   （`reconnect_fails` 不清零——它只在重建成功时清零）；
//! - `fail_streak >= 3` → 重建；重建成功 → 两计数清零；
//!   重建失败 → `reconnect_fails + 1`，≥ 2 次 → 放弃挂机
//!   （`StopWithError("虚拟手柄重建失败，请检查 VIIPER 驱动后重试")`）；
//! - 提交失败本身不走指数退避（那是通用异常分支的 1s→8s）；失败 <3 次
//!   时 C# 等 1000ms、重建失败后等 2000ms——v2 工作循环本身约 200ms
//!   一拍，重建节流（2s 内不重复重建）由宿主做，不进本模块。
//!
//! 本模块不知道手柄后端：信号（每拍至多一次失败事件）与重建动作
//! 都由宿主（`bot_host` 工作循环）提供；`ViiperPad` 的提交失败计数
//! 见 `v2_input::ViiperPad::take_submit_failures`，代理后端的信号是
//! `proxy_seen` 周期性陈旧。

/// `PadRebuildTracker::note_pad_submit_failure` /
/// `note_pad_rebuilt` 的决策结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadRebuildAction {
    /// 无动作（失败未满 3 次，或重建成功）。
    None,
    /// 连续失败满 3 次：宿主应重建手柄（VIIPER 断开重连 / 代理夺回映射）。
    Rebuild,
    /// 重建连续失败 2 次：宿主应记错误并停机。
    GiveUp,
}

/// 虚拟手柄提交失败计数与重建决策（纯逻辑，可离线单测）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadRebuildTracker {
    /// 连续提交失败次数（封顶 10，与 C# `failStreak` 同口径）。
    fail_streak: u32,
    /// 连续重建失败次数（C# `reconnectFails`：只在重建成功时清零）。
    reconnect_fails: u32,
}

impl PadRebuildTracker {
    /// 新跟踪器（两计数均为 0）。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            fail_streak: 0,
            reconnect_fails: 0,
        }
    }

    /// 连续提交失败次数（日志行「连续第 N 次」用）。
    #[must_use]
    pub const fn fail_streak(&self) -> u32 {
        self.fail_streak
    }

    /// 连续重建失败次数。
    #[must_use]
    pub const fn reconnect_fails(&self) -> u32 {
        self.reconnect_fails
    }

    /// 一轮提交失败：`fail_streak + 1`（封顶 10）；满 3 次返回
    /// [`PadRebuildAction::Rebuild`]，否则 [`PadRebuildAction::None`]。
    pub fn note_pad_submit_failure(&mut self) -> PadRebuildAction {
        self.fail_streak = (self.fail_streak + 1).min(10);
        if self.fail_streak >= 3 {
            PadRebuildAction::Rebuild
        } else {
            PadRebuildAction::None
        }
    }

    /// 一轮提交成功：`fail_streak` 清零（`reconnect_fails` 不动，
    /// 与 C# 成功轮复位同口径）。
    pub fn note_pad_submit_ok(&mut self) {
        self.fail_streak = 0;
    }

    /// 重建结果：成功 → 两计数清零，返回 `None`；失败 →
    /// `reconnect_fails + 1`，满 2 次返回 [`PadRebuildAction::GiveUp`]，
    /// 否则 `None`（宿主 2s 节流后下一失败事件再触发重建）。
    pub fn note_pad_rebuilt(&mut self, ok: bool) -> PadRebuildAction {
        if ok {
            self.fail_streak = 0;
            self.reconnect_fails = 0;
            return PadRebuildAction::None;
        }
        self.reconnect_fails += 1;
        if self.reconnect_fails >= 2 {
            PadRebuildAction::GiveUp
        } else {
            PadRebuildAction::None
        }
    }
}

/// 代理 `proxy_seen` 陈旧时的裁决（P1-5 纯逻辑，可离线单测）。
///
/// 背景：`proxy_seen_ms` 陈旧 ≠ 代理没接管——游戏启动慢 / 长时间停标题画面时，
/// 代理 DLL 往往已加载，只是游戏尚未调用 `XInputGetState`；旧口径把陈旧
/// 直接计一次提交失败，约 2.5 分钟就烧掉重建熔断额度停机。反过来，游戏启动
/// 早于代理投放时，运行中的进程永远不会加载新 DLL，白等 30s 再进重建循环
/// 毫无意义，应立即失败并明说“完全退出游戏重开”（C# `IsProxyModuleLoaded` +
/// `ProxyDeployedAfterGameStart` 同款区分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxySeenVerdict {
    /// 共享内存在被读：正常。
    Ok,
    /// DLL 已加载、游戏尚未轮询：等，不烧熔断额度、不计失败。
    WaitLoadedNotPolling,
    /// DLL 未加载且投放晚于游戏启动：立即失败，提示完全退出游戏重开。
    FailDeployedAfterStart,
    /// DLL 未加载（且非投放晚于启动，或加载状态无法确定）：按旧口径计一次失败。
    Failure,
}

/// `proxy_seen` 陈旧时按加载状态裁决（P1-5）。
///
/// - `seen_fresh`：共享内存 `proxy_seen_ms` 新鲜；
/// - `loaded`：代理 DLL 是否已在游戏进程模块里（`None` = 模块枚举失败，
///   无法确定——按 [`ProxySeenVerdict::Failure`] 计失败，不掩盖真故障）；
/// - `deployed_after_start`：代理 DLL 写盘时间晚于游戏进程启动
///   （C# `ProxyDeployedAfterGameStart`，1s 余量由调用方算）。
#[must_use]
pub const fn classify_proxy_seen(
    seen_fresh: bool,
    loaded: Option<bool>,
    deployed_after_start: bool,
) -> ProxySeenVerdict {
    if seen_fresh {
        return ProxySeenVerdict::Ok;
    }
    match loaded {
        Some(true) => ProxySeenVerdict::WaitLoadedNotPolling,
        Some(false) if deployed_after_start => ProxySeenVerdict::FailDeployedAfterStart,
        _ => ProxySeenVerdict::Failure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_consecutive_failures_trigger_rebuild() {
        let mut t = PadRebuildTracker::new();
        assert_eq!(t.note_pad_submit_failure(), PadRebuildAction::None);
        assert_eq!(t.note_pad_submit_failure(), PadRebuildAction::None);
        assert_eq!(t.note_pad_submit_failure(), PadRebuildAction::Rebuild);
        assert_eq!(t.fail_streak(), 3);
        // 满 3 次后继续失败仍返回重建（宿主节流后重试）。
        assert_eq!(t.note_pad_submit_failure(), PadRebuildAction::Rebuild);
    }

    #[test]
    fn success_resets_fail_streak_but_not_reconnect_fails() {
        let mut t = PadRebuildTracker::new();
        for _ in 0..3 {
            let _ = t.note_pad_submit_failure();
        }
        assert_eq!(t.note_pad_rebuilt(false), PadRebuildAction::None);
        assert_eq!(t.reconnect_fails(), 1);
        // 提交成功：fail_streak 清零，reconnect_fails 保留（C# 口径）。
        t.note_pad_submit_ok();
        assert_eq!(t.fail_streak(), 0);
        assert_eq!(t.reconnect_fails(), 1);
        // 之后再连续失败满 3 次 → 重建；再失败一次 → 放弃。
        for _ in 0..3 {
            let _ = t.note_pad_submit_failure();
        }
        assert_eq!(t.note_pad_rebuilt(false), PadRebuildAction::GiveUp);
    }

    #[test]
    fn successful_rebuild_resets_both_counters() {
        let mut t = PadRebuildTracker::new();
        for _ in 0..3 {
            let _ = t.note_pad_submit_failure();
        }
        assert_eq!(t.note_pad_rebuilt(true), PadRebuildAction::None);
        assert_eq!(t.fail_streak(), 0);
        assert_eq!(t.reconnect_fails(), 0);
    }

    #[test]
    fn fail_streak_caps_at_ten() {
        let mut t = PadRebuildTracker::new();
        for _ in 0..15 {
            let _ = t.note_pad_submit_failure();
        }
        assert_eq!(t.fail_streak(), 10);
    }

    #[test]
    fn classify_proxy_seen_truth_table() {
        use ProxySeenVerdict::*;
        // 在读即正常，与加载状态无关。
        assert_eq!(classify_proxy_seen(true, Some(false), true), Ok);
        assert_eq!(classify_proxy_seen(true, None, false), Ok);
        // 陈旧 + 已加载：等，不烧熔断额度。
        assert_eq!(
            classify_proxy_seen(false, Some(true), false),
            WaitLoadedNotPolling
        );
        assert_eq!(
            classify_proxy_seen(false, Some(true), true),
            WaitLoadedNotPolling
        );
        // 陈旧 + 未加载 + 投放晚于游戏启动：立即失败（重开游戏）。
        assert_eq!(
            classify_proxy_seen(false, Some(false), true),
            FailDeployedAfterStart
        );
        // 陈旧 + 未加载 + 投放不晚于启动：旧口径计一次失败。
        assert_eq!(classify_proxy_seen(false, Some(false), false), Failure);
        // 陈旧 + 加载状态无法确定：不掩盖真故障，仍计失败。
        assert_eq!(classify_proxy_seen(false, None, true), Failure);
        assert_eq!(classify_proxy_seen(false, None, false), Failure);
    }
}
