//! 更新检查与安装（从 `tools` 拆出，2026-12-05）。
//!
//! 这里是最容易出事的一段：清单解析、版本比较、下载、SHA-256 校验、
//! 差量补丁、换 exe 与回滚。单独成文件是为了让「更新为什么失败」能在
//! 一个文件里读完，而不是在 3500 行的命令集合里翻。
//!
//! 下载与安装分开：只有已经校验的文件才允许进入替换步骤。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::SystemTime;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use v2_core::AppConfig;

use crate::{bot_host::BotHost, update_handoff};
use super::{compare_versions, current_version, sha256_file, HTTP_TIMEOUT_SECS};

mod delta;
mod installer;
mod manifest;
#[cfg(test)]
mod tests;

use delta::*;
pub use installer::{apply_update, __cmd__apply_update, __tauri_command_name_apply_update};
use installer::*;
pub use manifest::{check_update, startup_update_check, UpdateInfo, __cmd__check_update, __cmd__startup_update_check, __tauri_command_name_check_update, __tauri_command_name_startup_update_check};
use manifest::*;
#[cfg(test)]
pub(super) use installer::extract_update_zip;
#[cfg(test)]
pub(super) use manifest::{parse_r2_manifest, pick_v2_release};
pub(super) use manifest::{update_base, update_repo};
