//! 启动引导：C# `ReturnToHomeGuide` 的 Rust 移植（纯状态机 + B 收敛）。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Match/ReturnToHomeGuide.cs`。
//! 启动时若游戏停在其他模块页面（不是主菜单、也不是本模块界面），
//! 连续按 B 收敛回主菜单或共享比赛页 `MatchHub`（避免已退到比赛页磁贴行
//! 还要多退一步）；“本模块界面命中即跳过”保留半途启动直接续接。
//!
//! 四判定由调用方传入（本模块不引用任何场景类型，架构锁同款）：
//! `is_main_menu` / `is_own_module_page` / `is_other_module_page` /
//! `is_match_hub`。共用比赛流程界面（开赛准备/选难度/关键比赛/比赛
//! 中/弹窗推进/终场/站位）一旦出现，引导立即放行并清零——调用方在
//! 那些界面上不得把本引导的返回值当成“其他模块残留页”。

use crate::BotAction;

/// 启动引导状态机（每个场景各持一份）。
#[derive(Debug, Default)]
pub struct ReturnToHomeGuide {
    guiding: bool,
    escape_attempts: u32,
    total_escape_attempts: u32,
}

/// 连续 B 退的最大次数（C# 同款：超 6 次暂停 8s 后重试）。
pub const MAX_ESCAPE_ATTEMPTS: u32 = 6;
/// 单次未离开本引导链的总 B 退硬上限（防止 8s 暂停后无限复活）。
pub const MAX_TOTAL_ESCAPE_ATTEMPTS: u32 = 12;
/// 引导中每按一次 B 后的等待（C# `StepAsync` 返回 2400ms）。
pub const GUIDE_BACK_WAIT_MS: u64 = 2400;
/// 6 次未退出后的暂停时长（C# 同款 8000ms）。
pub const GUIDE_STUCK_WAIT_MS: u64 = 8000;

impl ReturnToHomeGuide {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 复位。
    pub fn reset(&mut self) {
        self.guiding = false;
        self.escape_attempts = 0;
        self.total_escape_attempts = 0;
    }

    /// 是否正在引导中（测试与日志用）。
    #[must_use]
    pub fn is_guiding(&self) -> bool {
        self.guiding
    }

    /// 已 B 退次数（测试用）。
    #[must_use]
    pub fn escape_attempts(&self) -> u32 {
        self.escape_attempts
    }

    /// 本轮引导累计 B 退总数（测试用）。
    #[must_use]
    pub fn total_escape_attempts(&self) -> u32 {
        self.total_escape_attempts
    }

    /// 每轮在场景 `step` 开头调用。
    ///
    /// 返回 `Some(action)` = 本轮由引导接管；`None` = 不接管，继续正常流程。
    /// `shared_match_flow` = 当前处于共用比赛流程界面时传 true（引导放行并清零）。
    pub fn step(
        &mut self,
        is_main_menu: bool,
        is_own_module_page: bool,
        is_other_module_page: bool,
        is_match_hub: bool,
        shared_match_flow: bool,
    ) -> Option<BotAction> {
        if shared_match_flow || is_main_menu || is_match_hub || is_own_module_page {
            self.reset();
            return None;
        }
        // Require fresh current-frame other-module evidence; never keep firing
        // blind B on unknown/fade/transition frames solely from a stale flag.
        if !is_other_module_page {
            self.guiding = false;
            return None;
        }
        if self.total_escape_attempts >= MAX_TOTAL_ESCAPE_ATTEMPTS {
            self.guiding = false;
            return None;
        }
        // 进入引导：连续 B 退，带单轮与总预算防死循环。
        self.guiding = true;
        self.escape_attempts += 1;
        if self.escape_attempts > MAX_ESCAPE_ATTEMPTS {
            self.escape_attempts = 0;
            return Some(BotAction::Wait(GUIDE_STUCK_WAIT_MS));
        }
        self.total_escape_attempts += 1;
        Some(BotAction::WaitAfter(
            Box::new(BotAction::Back),
            GUIDE_BACK_WAIT_MS,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_page_skips_and_main_menu_ends_guide() {
        let mut g = ReturnToHomeGuide::new();
        assert_eq!(g.step(false, true, false, false, false), None);
        assert_eq!(
            g.step(false, false, true, false, false),
            Some(BotAction::WaitAfter(
                Box::new(BotAction::Back),
                GUIDE_BACK_WAIT_MS
            ))
        );
        assert!(g.is_guiding());
        assert_eq!(g.step(true, false, false, false, false), None);
        assert!(!g.is_guiding());
        assert_eq!(g.escape_attempts(), 0);
    }

    #[test]
    fn match_hub_stops_without_extra_back() {
        let mut g = ReturnToHomeGuide::new();
        assert_eq!(
            g.step(false, false, true, false, false),
            Some(BotAction::WaitAfter(
                Box::new(BotAction::Back),
                GUIDE_BACK_WAIT_MS
            ))
        );
        assert_eq!(g.step(false, false, false, true, false), None);
        assert!(!g.is_guiding());
    }

    #[test]
    fn shared_match_flow_never_guided() {
        let mut g = ReturnToHomeGuide::new();
        assert_eq!(g.step(false, false, true, false, true), None);
        assert!(!g.is_guiding());
    }

    #[test]
    fn stuck_after_six_backs_waits_eight_seconds() {
        let mut g = ReturnToHomeGuide::new();
        for _ in 0..6 {
            let a = g.step(false, false, true, false, false);
            assert!(matches!(a, Some(BotAction::WaitAfter(_, _))));
        }
        assert_eq!(
            g.step(false, false, true, false, false),
            Some(BotAction::Wait(GUIDE_STUCK_WAIT_MS))
        );
    }

    #[test]
    fn unknown_page_without_prior_guide_is_ignored() {
        let mut g = ReturnToHomeGuide::new();
        // 既非主页也非残留页（如比赛中/加载页）：不接管。
        assert_eq!(g.step(false, false, false, false, false), None);
    }
}
