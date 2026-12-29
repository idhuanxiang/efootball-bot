//! v2-bot: bot engine and state machine for efootball-bot v2.
//!
//! M2：`perception`（感知结果）+ `action`（决策动作）+ `scenario`
//!（场景接口）为共享契约；`match_brain` / `popup_brain` / `engine` /
//! `scenarios` 四个模块由 M2 子 agent 落地。
//! W3-A：`probes`（像素探针）+ `ocr_norm`（繁简归一/词典纠错）+
//! `post_match`（赛后活动任务页）+ `home_guide`（启动引导）+
//! `own_window_guard` + `scheduler`（作息调度）+ `title_grace` +
//! `human_pacer` + `hub_tiles` + `max_level`（满级读数）。

pub mod action;
pub mod contracts;
pub mod home_guide;
pub mod hub_tiles;
pub mod human_pacer;
pub mod max_level;
pub mod ocr_norm;
pub mod own_window_guard;
mod page_lite;
pub mod pad_rebuild;
pub mod perception;
mod visual_signals;
pub use visual_signals::footer_caption;
pub mod post_match;
pub mod probes;
pub mod scenario;
pub mod session_perf;
pub mod scheduler;
pub mod swap_controller;
pub(crate) mod screen_predicates;
pub mod title_grace;
pub mod ui_ocr;

pub use action::BotAction;
pub use contracts::{DecisionReason, InputReceipt, InputReceiptTracker, PopupButton};
pub use perception::{Detect, Observation, Word};
pub use scenario::Scenario;
pub mod engine;
pub mod match_brain;
mod match_numbers;
mod match_transition_ocr;
pub mod popup_brain;
pub mod scenarios;
mod step_metrics;
