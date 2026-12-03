//! 大脑决策的输出：一个节拍内要做的事。
//!
//! 所有大脑（MatchBrain / PopupBrain / 各场景）只返回 `BotAction`，不直接碰
//! 手柄；由 `BotEngine` 把动作翻译成 `PadState` 发布到 `PadSharedV1`
//!（C# 侧同款分工：决策与执行分离，`MatchActionExecutor` 只认动作）。

/// 一个节拍的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotAction {
    /// 按 A（确认 / 快跳过场与回放）。只发 A 不发 B 的约束由各大脑保证。
    Confirm,
    /// 按 B（返回 / 取消）。比赛回放与过场场景禁止用 B（B = 场内铲球）。
    Back,
    /// 方向键上。
    DpadUp,
    /// 方向键下。
    DpadDown,
    /// 方向键左。
    DpadLeft,
    /// 方向键右。
    DpadRight,
    /// 按 X。
    PressX,
    /// 按 Y。
    PressY,
    /// 按 Start。
    Start,
    /// 空等指定毫秒（不按键）。对应 C# 的 `Wait(ms)`。
    Wait(u64),
    /// 比赛内空闲轻点（保持 `MatchIdleTap` 节奏，不乱按 A）。
    IdleTap,
    /// 什么都不做（本节拍无动作）。
    Nothing,
}

impl BotAction {
    /// 是否为按 A。
    #[must_use]
    pub fn is_confirm(self) -> bool {
        matches!(self, Self::Confirm)
    }

    /// 是否为按 B。
    #[must_use]
    pub fn is_back(self) -> bool {
        matches!(self, Self::Back)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_and_back_predicates() {
        assert!(BotAction::Confirm.is_confirm());
        assert!(!BotAction::Back.is_confirm());
        assert!(BotAction::Back.is_back());
        assert!(!BotAction::Confirm.is_back());
        assert_eq!(BotAction::Wait(4000), BotAction::Wait(4000));
        assert_ne!(BotAction::Wait(4000), BotAction::Wait(3000));
    }
}
