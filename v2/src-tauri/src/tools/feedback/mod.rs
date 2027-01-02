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
