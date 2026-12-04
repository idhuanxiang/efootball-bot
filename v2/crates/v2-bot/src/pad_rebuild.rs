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
//!   （`StopWithError("虚拟手柄重建失败，请检查 ViGEmBus 驱动后重试")`）；
//! - 提交失败本身不走指数退避（那是通用异常分支的 1s→8s）；失败 <3 次
//!   时 C# 等 1000ms、重建失败后等 2000ms——v2 工作循环本身约 200ms
//!   一拍，重建节流（2s 内不重复重建）由宿主做，不进本模块。
//!
//! 本模块不知道手柄后端：信号（每拍至多一次失败事件）与重建动作
//! 都由宿主（`bot_host` 工作循环）提供；`VigemPad` 的提交失败计数
//! 见 `v2_input::VigemPad::take_submit_failures`，代理后端的信号是
//! `proxy_seen` 周期性陈旧。

/// `PadRebuildTracker::note_pad_submit_failure` /
/// `note_pad_rebuilt` 的决策结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadRebuildAction {
    /// 无动作（失败未满 3 次，或重建成功）。
    None,
    /// 连续失败满 3 次：宿主应重建手柄（ViGEm 断开重连 / 代理夺回映射）。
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
}
