//! 场景（模块）的统一接口。
//!
//! 对应 C# 侧 `Core/Bot/Scenarios` 的各 `*Scenario` + 注册表
//! `BotModuleCatalog`：引擎只认这个 trait，不认具体场景类型
//!（C# `ARCH-ENGINE-KNOWLEDGE` 同款约束）。
//!
//! 场景必须是自包含的：`step` 只拿感知结果与配置，内部状态自己持有；
//! 场景之间不许互相引用（C# `ARCH-SCENARIO-CROSS` 同款约束）；
//! 场景里不做场次记账，比赛相关记账只走引擎（C# `ARCH-MATCHPLAY-OWNED`
//! 同款约束）。

use v2_core::AppConfig;

use crate::{BotAction, Observation};

/// 一个可挂机场景。
pub trait Scenario {
    /// 场景 id（与 C# `ModuleIds` 常量同名，如 `"myleague"`）。
    fn id(&self) -> &'static str;

    /// 复位到初始状态（对应 C# `IModuleLifecycle.Reset`）。
    fn reset(&mut self);

    /// 一个节拍的决策：只读感知结果与配置，返回本节拍的动作。
    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction;
}
