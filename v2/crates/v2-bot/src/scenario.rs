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
///
/// `Send` 界是 M3 宿主的要求：引擎要进 `Mutex<BotEngine>` 交给后台线程，
/// 场景随引擎一起跨线程，故场景结构体只许放可跨线程的字段。
pub trait Scenario: Send {
    /// 场景 id（与 C# `ModuleIds` 常量同名，如 `"myleague"`）。
    fn id(&self) -> &'static str;

    /// 复位到初始状态（对应 C# `IModuleLifecycle.Reset`）。
    fn reset(&mut self);

    /// 一个节拍的决策：只读感知结果与配置，返回本节拍的动作。
    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction;

    // ---- M2 遗留边信道（M3 接线，全部带默认实现 = 无动作）----
    //
    // 引擎每轮 `run_step` 后调 `BotEngine::poll_side_channels` 读这些钩子，
    // 再由宿主记日志/更新状态；`check_match_stop` 则在每场结束后由引擎
    // 在 `note_match_done` 里调一次。场景里已有的同名方法在这里委托，
    // 不要在 trait 方法里直接调同名方法（会递归）——各场景实现里用
    // `Self::方法(self)` 的形式调固有方法。

    /// 是否请求停机（买完/训完/刷完/熔断/场次达标）。
    fn should_stop(&self) -> bool {
        false
    }

    /// 取走接力目标（周活动刷完后的 `AfterCompleteModule`），消费一次。
    fn take_handoff(&mut self) -> Option<String> {
        None
    }

    /// 取走重启游戏请求（只打关键比赛时跳过普通比赛），消费一次。
    fn take_restart_request(&mut self) -> bool {
        false
    }

    /// 重启游戏执行完后的回调（`success` 为是否真的重启成功）。
    fn on_restarted(&mut self, _success: bool) {}

    /// 场次停止判定（纯判定，记账在引擎）：总场次 / 关键场次任一达标
    /// 即返回 `true`，引擎随后停机。
    fn check_match_stop(
        &mut self,
        _matches_done: i32,
        _key_matches_done: i32,
        _cfg: &AppConfig,
    ) -> bool {
        false
    }
}
