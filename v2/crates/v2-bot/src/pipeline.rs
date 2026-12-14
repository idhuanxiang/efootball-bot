//! V3.0.0 可替换感知/决策管线契约（保持现有 V2 引擎与场景注册兼容）。

use std::collections::VecDeque;

use crate::engine::{BotEngine, EngineError};
use crate::match_brain::PageKind;
use crate::{BotAction, Observation};

/// 决策策略的统一输出（页面分类、动作、停机状态与原因）。
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionOutput {
    pub page: PageKind,
    pub action: BotAction,
    pub stopped: bool,
    pub stop_reason: Option<String>,
}

/// 可替换的感知后端抽象（默认视觉管线或离线回放感知）。
pub trait PerceptionBackend {
    fn backend_name(&self) -> &'static str;
    fn observe_frame(&mut self, frame: &v2_vision::Frame) -> Result<Observation, EngineError>;
}

/// 可替换的决策策略抽象（默认包装 `BotEngine`，亦可接入新策略做零输入影子对照）。
pub trait DecisionPolicy {
    fn policy_name(&self) -> &'static str;
    fn evaluate(&mut self, obs: &Observation) -> DecisionOutput;
}

/// 确定性静态感知后端：按顺序回放预先录制的 `Observation`，用于离线影子对照与回放测试。
#[derive(Debug, Default)]
pub struct StaticPerceptionBackend {
    frames: VecDeque<Observation>,
}

impl StaticPerceptionBackend {
    #[must_use]
    pub fn from_observations(frames: impl IntoIterator<Item = Observation>) -> Self {
        Self {
            frames: frames.into_iter().collect(),
        }
    }
}

impl PerceptionBackend for StaticPerceptionBackend {
    fn backend_name(&self) -> &'static str {
        "static_replay"
    }

    fn observe_frame(&mut self, _frame: &v2_vision::Frame) -> Result<Observation, EngineError> {
        self.frames
            .pop_front()
            .ok_or_else(|| EngineError::Inference("静态感知回放队列已耗尽".to_string()))
    }
}

/// 基于现有 `BotEngine` + `MODULES` 场景的默认决策策略实现。
pub struct EngineDecisionPolicy {
    engine: BotEngine,
}

impl EngineDecisionPolicy {
    #[must_use]
    pub fn new(engine: BotEngine) -> Self {
        Self { engine }
    }

    #[must_use]
    pub fn engine(&self) -> &BotEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut BotEngine {
        &mut self.engine
    }
}

impl DecisionPolicy for EngineDecisionPolicy {
    fn policy_name(&self) -> &'static str {
        "v2_engine"
    }

    fn evaluate(&mut self, obs: &Observation) -> DecisionOutput {
        let action = self.engine.tick(obs);
        DecisionOutput {
            page: self.engine.last_page_kind(),
            action,
            stopped: self.engine.is_stopped(),
            stop_reason: self.engine.stop_note().map(str::to_string),
        }
    }
}
