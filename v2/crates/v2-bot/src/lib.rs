//! v2-bot: bot engine and state machine for efootball-bot v2.
//!
//! M2：`perception`（感知结果）+ `action`（决策动作）+ `scenario`
//!（场景接口）为共享契约；`match_brain` / `popup_brain` / `engine` /
//! `scenarios` 四个模块由 M2 子 agent 落地。

pub mod action;
pub mod perception;
pub mod scenario;

pub use action::BotAction;
pub use perception::{Detect, Observation, Word};
pub use scenario::Scenario;
pub mod engine;
pub mod match_brain;
pub mod popup_brain;
pub mod scenarios;
