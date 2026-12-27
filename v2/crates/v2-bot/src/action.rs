//! 大脑决策的输出：一个节拍内要做的事。
//!
//! 所有大脑（MatchBrain / PopupBrain / 各场景）只返回 `BotAction`，不直接碰
//! 手柄；由 `BotEngine` 把动作翻译成 `PadState` 发布到 `PadSharedV1`
//!（C# 侧同款分工：决策与执行分离，`MatchActionExecutor` 只认动作）。
//!
//! G03：C# 每个动作自带等待毫秒（快跳 200–600ms、慢等待 1200–5000ms、
//! Up+Confirm 间 250ms 延时），Rust 原先只有独立的 `Wait(u64)`、
//! 无“按键+等待”复合字段，节奏被压平到约 550ms/拍。
//! [`BotAction::WaitAfter`] 就是该复合字段：按键发出后按 `wait_ms`
//! 等待（`engine.execute()` 执行，可被 `stop_flag` 中断）；
//! [`BotAction::with_wait`] 是各分支按 C# 毫秒填等待的构造口。

/// 一个节拍的动作。
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// 按左肩键 LB（教学复现用；C# `PadButton.LB`）。
    PressLb,
    /// 按右肩键 RB（教学复现用）。
    PressRb,
    /// 扣右扳机 RT（教学复现用；`PadState.right_trigger = 255`）。
    PressRt,
    /// 空等指定毫秒（不按键）。对应 C# 的 `Wait(ms)`。
    Wait(u64),
    /// 比赛内空闲轻点（保持 `MatchIdleTap` 节奏，不乱按 A）。
    IdleTap,
    /// 什么都不做（本节拍无动作）。
    Nothing,
    /// 按键 + 等待（G03，C# `MatchAction{Kind, WaitMs}` 的复合字段）：
    /// 先执行内层按键动作，再等 `wait_ms` 毫秒（可被停机信号中断）。
    /// 嵌套的 `WaitAfter` 不允许（构造时拍平）。
    WaitAfter(Box<BotAction>, u64),
    /// 右摇杆向左拨动（G17，C# `Pad.RsFlick(PadDir.Left)`：160ms 拨动 + 200ms 间隔）。
    RsFlickLeft,
    /// 右摇杆向右拨动（G17，C# `Pad.RsFlick(PadDir.Right)`）。
    RsFlickRight,
}

impl BotAction {
    /// 是否为按 A（`WaitAfter` 看内层动作）。
    #[must_use]
    pub fn is_confirm(&self) -> bool {
        match self {
            Self::Confirm => true,
            Self::WaitAfter(inner, _) => inner.is_confirm(),
            _ => false,
        }
    }

    /// 是否为按 B（`WaitAfter` 看内层动作）。
    #[must_use]
    pub fn is_back(&self) -> bool {
        match self {
            Self::Back => true,
            Self::WaitAfter(inner, _) => inner.is_back(),
            _ => false,
        }
    }

    /// 稳定的动作类型码（剥离外层 `WaitAfter`，供前端结构化渲染使用）。
    #[must_use]
    pub fn kind_code(&self) -> &'static str {
        match self.inner() {
            Self::Confirm => "Confirm",
            Self::Back => "Back",
            Self::DpadUp => "DpadUp",
            Self::DpadDown => "DpadDown",
            Self::DpadLeft => "DpadLeft",
            Self::DpadRight => "DpadRight",
            Self::PressX => "PressX",
            Self::PressY => "PressY",
            Self::Start => "Start",
            Self::PressLb => "PressLb",
            Self::PressRb => "PressRb",
            Self::PressRt => "PressRt",
            Self::Wait(_) => "Wait",
            Self::IdleTap => "IdleTap",
            Self::Nothing => "Nothing",
            Self::WaitAfter(inner, _) => inner.kind_code(),
            Self::RsFlickLeft => "RsFlickLeft",
            Self::RsFlickRight => "RsFlickRight",
        }
    }

    /// 给一个按键动作附加“按完等待”毫秒（G03）。
    ///
    /// `Nothing` / `Wait` / `IdleTap` 不附加（原样返回）；
    /// 已是 `WaitAfter` 的复写等待时长；等待 0 毫秒原样返回。
    #[must_use]
    pub fn with_wait(self, wait_ms: u64) -> Self {
        if wait_ms == 0 {
            return self;
        }
        match self {
            Self::Nothing | Self::Wait(_) | Self::IdleTap => self,
            Self::WaitAfter(inner, _) => Self::WaitAfter(inner, wait_ms),
            other => Self::WaitAfter(Box::new(other), wait_ms),
        }
    }

    /// 本动作按完后的等待毫秒（`WaitAfter` 的等待；`Wait(ms)` 本身就是等待）。
    #[must_use]
    pub fn wait_ms(&self) -> u64 {
        match self {
            Self::Wait(ms) => *ms,
            Self::WaitAfter(_, ms) => *ms,
            _ => 0,
        }
    }

    /// `WaitAfter` 的内层按键动作；非 `WaitAfter` 返回自身。
    #[must_use]
    pub fn inner(&self) -> &BotAction {
        match self {
            Self::WaitAfter(inner, _) => inner,
            other => other,
        }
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

    #[test]
    fn with_wait_wraps_and_flattens() {
        assert_eq!(
            BotAction::Confirm.with_wait(200),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 200)
        );
        assert_eq!(BotAction::Confirm.with_wait(200).wait_ms(), 200);
        assert!(BotAction::Confirm.with_wait(200).is_confirm());
        assert!(BotAction::Back.with_wait(2600).is_back());
        // 复写不嵌套。
        assert_eq!(
            BotAction::Confirm.with_wait(200).with_wait(500),
            BotAction::WaitAfter(Box::new(BotAction::Confirm), 500)
        );
        // Nothing / Wait / IdleTap 不附加；0 毫秒原样返回。
        assert_eq!(BotAction::Nothing.with_wait(200), BotAction::Nothing);
        assert_eq!(BotAction::Wait(100).with_wait(200), BotAction::Wait(100));
        assert_eq!(BotAction::IdleTap.with_wait(200), BotAction::IdleTap);
        assert_eq!(BotAction::Confirm.with_wait(0), BotAction::Confirm);
        assert_eq!(BotAction::Wait(4000).wait_ms(), 4000);
        assert_eq!(BotAction::Confirm.wait_ms(), 0);
    }
}
