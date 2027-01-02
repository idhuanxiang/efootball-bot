//! Capture bounded, cached evidence only. Encode PNGs and write files after requesting stop.
use super::{
    current_version, diagnostics::Redactor, stall_summary, write_navigation_report, write_text,
};
use crate::{
    bot_host::{BotHost, BotStatus, LogEntry},
    frame_ring::{LatestFrame, PreviousFailure},
};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use v2_bot::engine::NavigationEvent;

mod images;
mod process_metrics;
mod report;
mod triage;
#[cfg(test)]
mod tests;

use images::*;
pub(crate) use process_metrics::{process_counts, process_memory_mb};
use process_metrics::*;
pub(super) use report::Snapshot;
#[cfg(test)]
pub(crate) use report::window_recovery_history;
#[cfg(test)]
use report::*;
pub(super) use triage::screenshot_pairing;
use triage::*;

#[cfg(test)]
#[test]
fn window_history_does_not_count_non_starting_messages_as_attempts() {
    let msg = "[窗口恢复] 启动拦截：记录清理未核实";
    let logs = [
        ("info", None),
        ("warn", None),
        ("error", Some("stop")),
        ("error", Some("start_refused")),
        ("error", None),
    ].into_iter().enumerate().map(|(i, (level, action))| LogEntry {
        ts: format!("2026-12-30T07:52:0{i}+08:00"),
        level: level.into(), module: None, kind: None,
        action: action.map(str::to_string), session_id: None,
        match_id: None, message: msg.into(),
    }).collect::<Vec<_>>();
    let history = window_recovery_history(&logs);
    assert_eq!(history["blocked_start_count"], 2);
    assert_eq!(history["blocked_after_first_failure_count"], 0);
    assert!(history["first_observed_failure"].is_null());
}
