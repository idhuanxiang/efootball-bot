//! 标题画面宽限：C# `MatchShared.TitleGrace` 的 Rust 移植（引擎/共享层统一逻辑）。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Match/MatchShared.cs`。
//! - 3 分钟内见过 InMatch / MatchStartPage / LeaguePage 才等；
//! - 赛后链（2 分钟内见过 FullTime）宽限 90s，其余 30s；
//! - 无近期流程立即按 X；非 X 动作时调用方清计时。
//!
//! 流程记忆由引擎提供（`MatchBrain::in_match_recently` 覆盖 InMatch 与
//! MatchStartPage 的 90s 窗口——C# 是 3 分钟，见下注；LeaguePage 与
//! FullTime 的时刻由引擎在 tick 里记录后传入）。
//!
//! 注：C# 的流程记忆窗口是 3 分钟，`MatchBrain::in_match_recently` 沿用
//! 既有 90s `MATCH_CONTEXT_WINDOW`（角区探针兜底的同一窗口，M2 口径）。
//! 宽限用 90s 仍比三场景旧的“固定 30s、无流程记忆”严格得多；
//! 要把窗口放宽到 3 分钟需另改 `MATCH_CONTEXT_WINDOW` 的共用语义，
//! 不在此批改动内（见最终报告）。
//!
//! # 标定状态
//!
//! 宽限档位（赛后 90s / 普通 30s）与记忆窗口（流程 180s / 赛后 120s）
//! 照搬 C# `MatchShared.cs`，**未在真机帧上标定**（宽限是时间逻辑
//! 而非像素阈值，但赛后链的等待是否足够仍需真机复验）。

use std::time::{Duration, Instant};

/// 赛后链宽限（FullTime 2 分钟内见过；C# 值，**未在真机帧上标定**）。
pub const POST_MATCH_GRACE: Duration = Duration::from_secs(90);
/// 普通宽限（C# 值，**未在真机帧上标定**）。
pub const NORMAL_GRACE: Duration = Duration::from_secs(30);
/// 流程记忆窗口：InMatch / MatchStartPage / LeaguePage
///（C# 值，**未在真机帧上标定**）。
pub const FLOW_MEMORY: Duration = Duration::from_secs(180);
/// 赛后链记忆窗口：FullTime（C# 值，**未在真机帧上标定**）。
pub const POST_MATCH_MEMORY: Duration = Duration::from_secs(120);

/// 标题画面宽限状态机（引擎持有，三场景 + Stud 共用）。
#[derive(Debug, Default)]
pub struct TitleGrace {
    title_since: Option<Instant>,
}

impl TitleGrace {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 复位（换局 / 重新开始时调用）。
    pub fn reset(&mut self) {
        self.title_since = None;
    }

    /// 是否处于标题画面宽限内。
    ///
    /// `recent_flow` = 3 分钟内见过 InMatch / MatchStartPage / LeaguePage；
    /// `post_match_chain` = 2 分钟内见过 FullTime。
    /// 返回 true = 本轮跳过（等 2000ms），false = 可按 X（并清计时）。
    pub fn should_wait(&mut self, recent_flow: bool, post_match_chain: bool) -> bool {
        let grace = if post_match_chain {
            POST_MATCH_GRACE
        } else {
            NORMAL_GRACE
        };
        let now = Instant::now();
        let since = *self.title_since.get_or_insert(now);
        if recent_flow && now.duration_since(since) < grace {
            return true;
        }
        self.title_since = None;
        false
    }

    /// 非 X 动作时清计时（调用方在返回非 PressX 动作时调）。
    pub fn clear(&mut self) {
        self.title_since = None;
    }

    /// 当前标题画面已持续多久（测试用）。
    #[must_use]
    pub fn title_since(&self) -> Option<Instant> {
        self.title_since
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_recent_flow_presses_x_immediately() {
        let mut g = TitleGrace::new();
        assert!(!g.should_wait(false, false));
        assert!(g.title_since().is_none());
    }

    #[test]
    fn recent_flow_waits_then_expires() {
        let mut g = TitleGrace::new();
        assert!(g.should_wait(true, false));
        // 把计时拨回 31 秒前：普通 30s 宽限已过。
        g.title_since = g.title_since.map(|t| t - Duration::from_secs(31));
        assert!(!g.should_wait(true, false));
        // 赛后链 90s 档：拨回 31 秒仍在宽限内，拨回 91 秒才过。
        let mut g2 = TitleGrace::new();
        assert!(g2.should_wait(true, true));
        g2.title_since = g2.title_since.map(|t| t - Duration::from_secs(31));
        assert!(g2.should_wait(true, true));
        g2.title_since = g2.title_since.map(|t| t - Duration::from_secs(61));
        assert!(!g2.should_wait(true, true));
    }

    #[test]
    fn clear_resets_timer() {
        let mut g = TitleGrace::new();
        assert!(g.should_wait(true, false));
        g.clear();
        assert!(g.title_since().is_none());
    }
}
