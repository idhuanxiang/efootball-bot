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

/// 更新检查（`check_update`）。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub available: bool,
    /// 只在 R2 有可安装文件和有效 SHA256 的新版时为 true。
    pub can_install: bool,
    /// 仅 GitHub 回退提供发布页，链接不能当作更新包。
    pub release_url: Option<String>,
    pub current_version: String,
    pub latest_version: String,
    pub notes: String,
    pub is_prerelease: bool,
    /// 更新通道：`v2`（只比较 v2 线，1.x 线不参与比较）。
    pub channel: String,
    /// 更新源：`R2（v2 清单）` / `GitHub（v2 tag）` / 空（v2 线暂无发布）。
    pub source: String,
    /// 下载地址（无发布时为空）。
    pub download_url: String,
    /// 清单里的文件大小（字节；R2 清单才有，GitHub 兜底为空）。
    pub size: Option<u64>,
    /// 清单里的 SHA256（R2 清单才有；缺失时 `apply_update` 拒绝安装）。
    pub expected_sha256: Option<String>,
    /// FastGithub 加速是否已应用（B7）：hosts 标记段非空即 true——
    /// GitHub API/下载请求走 OS 解析 = 加速后 IP；为空则直连。
    /// 只是“hosts 已写加速 IP”的事实标注，不是测速保证；
    /// 加速只影响 github 相关域名，R2 主源不受影响。
    pub accelerated: bool,
    /// 已加速的域名数（`accelerated` 为 true 时为标记段域名数，否则 0）。
    pub accelerated_domains: usize,
}


/// R2 主源内置基址（C# `Updater` 的 `DefaultBaseUrl` 同款）。
const R2_DEFAULT_BASE: &str = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev";
/// GitHub 仓库（配置 `Update.Repository` 为空时的默认值）。
const DEFAULT_REPO: &str = "idhuanxiang/efootball-bot";

fn is_allowed_update_base(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false; };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Reject userinfo and ambiguous authority syntax even if the parser would
    // normalize it. The parsed host, not a textual prefix, controls loopback.
    if authority.is_empty() || authority.contains('@') || url.contains('\\')
        || url.bytes().any(|b| b.is_ascii_control())
    {
        return false;
    }
    let Ok(parsed) = tauri::Url::parse(url) else { return false; };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    matches!(
        (parsed.scheme(), parsed.host_str()),
        ("https", Some(_)) | ("http", Some("localhost" | "127.0.0.1" | "[::1]"))
    )
}

/// 更新源基址（C# `Updater` 同款优先级：环境变量 → 配置 → 内置常量）。
/// 仅允许 `https://` 或回环地址 `http://`（供本地测试），其余回退默认源。
pub(super) fn update_base(cfg: &AppConfig) -> String {
    if let Ok(v) = std::env::var("EFOOTBALL_UPDATE_BASE") {
        let candidate = v.trim().trim_end_matches('/');
        if !candidate.is_empty() && is_allowed_update_base(candidate) {
            return candidate.to_string();
        }
    }
    let candidate = cfg.update.primary_base_url.trim().trim_end_matches('/');
    if !candidate.is_empty() && is_allowed_update_base(candidate) {
        return candidate.to_string();
    }
    R2_DEFAULT_BASE.to_string()
}

pub(super) fn update_repo(cfg: &AppConfig) -> String {
    if cfg.update.repository.trim().is_empty() {
        DEFAULT_REPO.to_string()
    } else {
        cfg.update.repository.trim().to_string()
    }
}

type R2Manifest = (String, String, Option<u64>, Option<String>, Option<String>);

/// R2 清单解析（`latest.json` / `latest-pre.json`：`version` / `file` / `size` / `sha256` / 可选 `notes`）。
pub(super) fn parse_r2_manifest(body: &str) -> Option<R2Manifest> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let (version, _) = published_v2_version(v["version"].as_str()?)?;
    let file = v["file"].as_str().unwrap_or("").to_string();
    let size = v["size"].as_u64();
    let sha256 = v["sha256"]
        .as_str()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let notes = v["notes"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Some((version.to_string(), file, size, sha256, notes))
}

/// 与安装器支持的包格式及 SHA256 要求保持一致。
fn can_install_r2_update(available: bool, file: &str, sha256: Option<&str>) -> bool {
    let filename = file
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    available
        && (filename.ends_with(".exe") || filename.ends_with(".zip"))
        && sha256.is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// 发布使用三段数字；可追加第四段数字或字母后缀表示预发布（支持 2.x 及以上主版本，排除 0.x / 1.x 旧版）。
fn published_v2_version(raw: &str) -> Option<(&str, bool)> {
    let raw = raw.trim();
    let version = raw.strip_prefix('v').unwrap_or(raw);
    let (core, pre) = version
        .split_once('-')
        .map_or((version, None), |(core, pre)| (core, Some(pre)));
    let mut parts = core.split('.');
    let numeric = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<u64>().is_ok()
    };
    let component = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part.len() == 1 || !part.starts_with('0'))
            && part.parse::<u64>().is_ok()
    };
    let major_ok = parts.next().is_some_and(|part| {
        component(part) && part.parse::<u64>().is_ok_and(|n| n >= 2)
    });
    if !major_ok
        || !parts.next().is_some_and(component)
        || !parts.next().is_some_and(component)
    {
        return None;
    }
    let build = parts.next();
    if build.is_some_and(|part| pre.is_some() || !numeric(part))
        || parts.next().is_some()
        || pre.is_some_and(|suffix| {
            suffix.split('.').any(|part| {
                part.is_empty()
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (part.len() > 1
                        && part.starts_with('0')
                        && part.bytes().all(|b| b.is_ascii_digit()))
            })
        })
    {
        return None;
    }
    Some((version, pre.is_some() || build.is_some()))
}

/// 取 GitHub 公共 v2 发布中版本最高的一项，而不是按重新发布的时间排序。
pub(super) fn pick_v2_release(
    releases: &serde_json::Value,
    include_prerelease: bool,
) -> Option<(String, String, String, bool)> {
    releases
        .as_array()?
        .iter()
        .filter_map(|r| {
            if r["draft"].as_bool() == Some(true) {
                return None;
            }
            let tag = r["tag_name"].as_str()?.strip_prefix('v')?;
            let (version, tag_is_pre) = published_v2_version(tag)?;
            let prerelease = tag_is_pre || r["prerelease"].as_bool() == Some(true);
            if prerelease && !include_prerelease {
                return None;
            }
            let notes = r["body"].as_str().unwrap_or("");
            let url = r["html_url"].as_str().unwrap_or("");
            Some((
                version.to_string(),
                notes.to_string(),
                url.to_string(),
                prerelease,
            ))
        })
        .max_by(|a, b| {
            compare_versions(&a.0, &b.0)
                .cmp(&0)
                .then_with(|| b.3.cmp(&a.3))
        })
}

/// 启动时更新检查的结果（`startup_update_check`，C# `AutoCheckUpdateOnStartupAsync`
/// 同款：启动时自动检查，发现新版且 `AutoDownloadInstall` 开时由调用方立即
/// 安装——不是“下次启动生效”，本次启动即执行）。
#[derive(Debug, Clone, Serialize)]
pub struct StartupUpdateCheck {
    /// 是否执行了检查（`CheckOnStartup` 关时为 false，不检查也不报错）。
    pub checked: bool,
    pub available: bool,
    pub can_install: bool,
    pub latest_version: String,
    /// 配置允许且本次来源提供可安装包时才为 true。
    pub auto_download_install: bool,
    pub message: String,
}

/// 启动时自动检查更新（`startup_update_check`，C# `AutoCheckUpdateOnStartupAsync`
/// 同款）。
/// - `CheckOnStartup` 关：不检查，返回 `checked=false`；
/// - 检查失败：不抛错（C# 同款：启动时自动检查失败不打扰用户），返回
///   `checked=false` + 失败原因写进 `update.log`；
/// - 发现新版：返回 `available=true`；仅可安装版本才允许自动下载，
///   安装本身由调用方（前端 Shell 挂载时）调 `apply_update` 执行，
///   这样“正在自动安装”的 toast 与失败提示都能正常展示。
/// async + `spawn_blocking`：与 `check_update` 同理，不能占 UI 线程。
#[tauri::command(rename_all = "snake_case")]
pub async fn startup_update_check(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<StartupUpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Called by StartupUpdateWatcher after React's main shell mounts. Native
        // setup alone is not readiness, since the WebView can still be blank.
        if update_handoff::startup_pending() {
            if window.label() != "main" {
                return Err("只允许主窗口确认更新已就绪".into());
            }
            update_handoff::acknowledge_startup()
                .map_err(|e| format!("确认新版窗口启动失败：{e}"))?;
            // No chained auto-update while the old process finalizes the handoff.
            return Ok(StartupUpdateCheck {
                checked: false,
                available: false,
                can_install: false,
                latest_version: String::new(),
                auto_download_install: false,
                message: "新版已完成启动确认".into(),
            });
        }
        let host = app.state::<BotHost>();
        startup_update_check_inner(host.inner())
    })
    .await
    .map_err(|e| format!("启动更新检查任务异常终止：{e}"))?
}

fn startup_update_check_inner(host: &BotHost) -> Result<StartupUpdateCheck, String> {
    let cfg = host.load_config();
    let data_dir = host.data_dir().to_path_buf();
    if !cfg.update.check_on_startup {
        return Ok(StartupUpdateCheck {
            checked: false,
            available: false,
            can_install: false,
            latest_version: String::new(),
            auto_download_install: false,
            message: "启动时自动检查更新未开启".to_string(),
        });
    }
    match check_update_inner(host) {
        Ok(info) => Ok(startup_update_result(info, cfg.update.auto_download_install)),
        Err(e) => {
            append_update_log(&data_dir, &format!("启动时自动检查更新失败（不打扰）：{e}"));
            Ok(StartupUpdateCheck {
                checked: false,
                available: false,
                can_install: false,
                latest_version: String::new(),
                auto_download_install: false,
                message: format!("启动检查失败：{e}"),
            })
        }
    }
}

fn startup_update_result(info: UpdateInfo, auto_download_install: bool) -> StartupUpdateCheck {
    StartupUpdateCheck {
        checked: true,
        available: info.available,
        can_install: info.can_install,
        auto_download_install: info.can_install && auto_download_install,
        message: if info.available {
            format!("发现新版本 {}", info.latest_version)
        } else if info.latest_version.is_empty() {
            info.notes
        } else {
            "已是最新版本".to_string()
        },
        latest_version: info.latest_version,
    }
}

/// 检查更新（`check_update`，G21）。
/// 版本口径是 v2 线（R2 的 `v2/latest.json` 主源 → GitHub 的 `v2.*` tag 兜底）：
/// v2 声明 2.0.0，绝不拿 1.x 线的 1.2.x 比较（旧实现永远报“无更新”就是这个 bug）。
/// v2 线尚无发布时返回 `available=false` + `latest_version=""` + notes 明说
/// “v2 线暂无发布”，而不是冒充“已是最新”。
/// 网络/解析失败时返回 Err，不返回 `available=false` 冒充“已是最新”。
/// async + `spawn_blocking`：原来是同步命令，R2 与 GitHub 请求
/// 全堵在 UI 线程上，更新页/GitHub 页的"检查中…"转个不停，连带
/// `get_changelog` 的"读取中…"也被堵住；还每次弹一个空白 curl.exe 窗口
///（现在请求走进程内 ureq、执行走阻塞线程池，两项都已消除）。
#[tauri::command(rename_all = "snake_case")]
pub async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> {
    // spawn_blocking 任务若 panic，JoinError 转 Err 传回前端：原来这里
    // `.expect("更新检查任务 panic")` 会把 JoinError 再 panic 一次，日志
    // 里成对出现两条"主线程 panic"（P0 次生问题）；命令 panic 时前端
    // invoke 既不 resolve 也不 reject，更新页/GitHub 页的"检查中…"永不复位。
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        check_update_inner(host.inner())
    })
    .await
    .map_err(|e| format!("更新检查任务异常终止：{e}"))?
}

/// FastGithub 加速状态（B7）：读 hosts 标记段——非空即已应用加速，
/// GitHub API/下载请求走 OS 解析 = 加速后 IP；为空则直连。
/// 只标注事实，不测速、不保证加速效果；R2 主源不受 hosts 影响。
fn fastgithub_accelerated() -> (bool, usize) {
    let st = crate::fastgithub::status();
    (!st.is_empty(), st.len())
}

fn enrich_r2_release_notes(
    info: &mut UpdateInfo,
    repo: &str,
    mut get: impl FnMut(&str, u64) -> Result<String, String>,
) {
    if !info.available || !info.source.starts_with("R2") {
        return;
    }
    let fallback_prefix = format!("v2 线最新版本 {}", info.latest_version);
    if !info.notes.trim().starts_with(&fallback_prefix) {
        return;
    }
    let tag_url = format!(
        "https://api.github.com/repos/{repo}/releases/tags/v{}",
        info.latest_version
    );
    if let Some(body) = get(&tag_url, 3)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| {
            v["body"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    {
        info.notes = update_notes(
            &info.current_version,
            &info.latest_version,
            body.chars().take(4000).collect(),
        );
    }
}

fn check_update_inner(host: &BotHost) -> Result<UpdateInfo, String> {
    let cfg = host.load_config();
    let current = current_version();
    let base = update_base(&cfg);
    let repo = update_repo(&cfg);
    // B7：加速状态以 `fastgithub_status`（hosts 标记段）为准，检查开始时
    // 取一次快照，随本次检查结果一起返回（三个返回点共用）。
    let (accelerated, accelerated_domains) = fastgithub_accelerated();
    let base_prefix = base.clone();
    let get_with_r2_retry = |url: &str, timeout: u64| -> Result<String, String> {
        let first = crate::http_client::http_get(url, timeout);
        if let Err(ref err) = first {
            if url.starts_with(&base_prefix) && !err.contains("404") {
                std::thread::sleep(std::time::Duration::from_millis(300));
                return crate::http_client::http_get(url, timeout.min(8));
            }
        }
        first
    };
    let mut info = check_update_sources(
        current,
        &base,
        &repo,
        cfg.update.include_prerelease,
        (accelerated, accelerated_domains),
        get_with_r2_retry,
    )?;
    enrich_r2_release_notes(&mut info, &repo, crate::http_client::http_get);
    Ok(info)
}

fn update_notes(current: &str, latest: &str, notes: String) -> String {
    if current.trim_start_matches('v').starts_with("3.") && latest.trim_start_matches('v').starts_with("2.") {
        return format!("当前为 3.x，已阻止自动降级。若需迁移至 2.x，请先退出程序并备份整个数据目录，另行安装后逐项核对设置，保留原版和备份以便恢复。\n{notes}");
    }
    notes
}

fn check_update_sources(
    current: String,
    base: &str,
    repo: &str,
    include_prerelease: bool,
    (accelerated, accelerated_domains): (bool, usize),
    mut get: impl FnMut(&str, u64) -> Result<String, String>,
) -> Result<UpdateInfo, String> {
    // 预发布用户同时看正式通道，避免正式指针已推进但测试指针仍旧时漏报。
    let want_pre = include_prerelease
        || published_v2_version(&current).map_or_else(|| current.contains('-'), |(_, pre)| pre);
    let mut read_manifest = |manifest_name: &str, allow_pre: bool, timeout: u64| {
        let url = format!("{base}/v2/{manifest_name}");
        match get(&url, timeout) {
            Ok(body) => parse_r2_manifest(&body)
                .and_then(|(latest, file, size, sha256, notes)| {
                    let (_, is_pre) = published_v2_version(&latest)?;
                    // A preview pointer may mirror a stable package, never the reverse.
                    let stem = format!("v2/EfootballBot-{latest}");
                    let portable = file.strip_prefix(&stem).is_some_and(|ext| {
                        ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".zip")
                    });
                    if (!allow_pre && is_pre)
                        || !portable
                        || !size.is_some_and(|n| n > 0 && n <= crate::http_client::MAX_DOWNLOAD_BYTES)
                        || !can_install_r2_update(true, &file, sha256.as_deref())
                    {
                        return None;
                    }
                    Some((latest, file, size, sha256, is_pre, notes))
                })
                .ok_or_else(|| (false, format!("R2 {manifest_name} 无效或不符合所选通道"))),
            Err(error) => {
                // Distinguish confirmed absence from a channel we could not verify.
                let missing = error == "请求失败：http status: 404"
                    || error == "请求失败（HTTP 404 Not Found）";
                Err((missing, format!("R2 {manifest_name}：{error}")))
            }
        }
    };
    let manifest = if want_pre {
        // Keep the combined R2 budget unchanged so GitHub fallback and its
        // optional second page still fit the existing UI timeout.
        const STABLE_CHECK_TIMEOUT_SECS: u64 = 5;
        let preview = read_manifest(
            "latest-pre.json",
            true,
            HTTP_TIMEOUT_SECS - STABLE_CHECK_TIMEOUT_SECS,
        );
        let stable = read_manifest("latest.json", false, STABLE_CHECK_TIMEOUT_SECS);
        match (preview, stable) {
            (Ok(pre), Ok(stable)) => {
                // Prefer the stable pointer on a version tie; its metadata is authoritative.
                Ok(if compare_versions(&pre.0, &stable.0) > 0 {
                    pre
                } else {
                    stable
                })
            }
            (Ok(candidate), Err(_)) | (Err(_), Ok(candidate)) => Ok(candidate),
            (Err((pre_missing, pre_error)), Err((stable_missing, stable_error))) => {
                Err((pre_missing && stable_missing, format!("{pre_error}；{stable_error}")))
            }
        }
    } else {
        read_manifest("latest.json", false, HTTP_TIMEOUT_SECS)
    };
    let (r2_missing, r2_error) = match manifest {
        Ok((latest, file, size, sha256, is_prerelease, r2_notes)) => {
            let available = compare_versions(&latest, &current) > 0;
            let raw_notes =
                r2_notes.unwrap_or_else(|| format!("v2 线最新版本 {latest}（{file}）"));
            return Ok(UpdateInfo {
                available,
                can_install: available,
                release_url: Some(format!("https://github.com/{repo}/releases/tag/v{latest}")),
                notes: update_notes(&current, &latest, raw_notes),
                current_version: current,
                latest_version: latest.clone(),
                is_prerelease,
                channel: "v2".to_string(),
                source: "R2（v2 清单）".to_string(),
                download_url: format!("{base}/{file}"),
                size,
                expected_sha256: sha256,
                accelerated,
                accelerated_domains,
            });
        }
        Err(error) => error,
    };

    // 正式用户不读预发布指针作兜底：它可能只是镜像，也可能尚未晋升。
    // 必须先实际查询 GitHub 正式发布，不能用测试清单宣布正式版不存在。
    let github_url = format!("https://api.github.com/repos/{repo}/releases?per_page=100");
    let mut get_releases = |url: &str, timeout| -> Result<Vec<serde_json::Value>, String> {
        let body = get(url, timeout)
            .map_err(|e| format!("无法确认 v2 更新（{r2_error}；GitHub：{e}）"))?;
        serde_json::from_str(&body)
            .map_err(|e| format!("GitHub Releases 响应解析失败：{e}（{r2_error}）"))
    };
    let mut releases = serde_json::Value::Array(get_releases(&github_url, HTTP_TIMEOUT_SECS)?);
    if releases.as_array().is_some_and(|items| items.len() >= 100)
        && pick_v2_release(&releases, want_pre).is_none()
    {
        // 一整页测试版可能挡住最后一个正式版；限制额外查询次数与时长。
        let next = get_releases(&format!("{github_url}&page=2"), 5)?;
        let reached_limit = next.len() >= 100;
        if let Some(items) = releases.as_array_mut() {
            items.extend(next);
        }
        if reached_limit && pick_v2_release(&releases, want_pre).is_none() {
            return Err(format!(
                "无法确认 v2 更新（{r2_error}；在 GitHub 前 200 条发布中未找到所选通道）"
            ));
        }
    }
    match pick_v2_release(&releases, want_pre) {
        Some((latest, notes, url, is_prerelease)) => {
            let available = compare_versions(&latest, &current) > 0;
            Ok(UpdateInfo {
                available,
                can_install: false,
                release_url: (!url.is_empty()).then_some(url),
                notes: update_notes(&current, &latest, notes.chars().take(2000).collect()),
                current_version: current,
                latest_version: latest,
                is_prerelease,
                channel: "v2".to_string(),
                source: "GitHub（v2 tag）".to_string(),
                download_url: String::new(),
                size: None,
                expected_sha256: None,
                accelerated,
                accelerated_domains,
            })
        }
        None => {
            if !r2_missing {
                return Err(format!(
                    "无法确认 v2 更新（{r2_error}；GitHub 未找到所选通道的 v2 发布）"
                ));
            }
            let notes = match pick_v2_release(&releases, true) {
                Some((pre_ver, _, _, true)) if !want_pre => format!(
                    "未找到 v2 正式版；GitHub 有预发布版 {pre_ver}。如需查看，请开启「包含测试版（pre-release）」"
                ),
                _ => "R2 与 GitHub 暂未找到所选通道的 v2 发布。".to_string(),
            };
            Ok(UpdateInfo {
                available: false,
                can_install: false,
                release_url: None,
                current_version: current,
                latest_version: String::new(),
                notes,
                is_prerelease: false,
                channel: "v2".to_string(),
                source: String::new(),
                download_url: String::new(),
                size: None,
                expected_sha256: None,
                accelerated,
                accelerated_domains,
            })
        }
    }
}

/// 更新进度事件（`update-progress`，前端监听展示阶段 + 字节数）。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub phase: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub version: String,
}

/// 应用更新（`apply_update`，B1，与 C# `UpdateApplier.cs` 同口径）。
/// 流程：重查更新 → 只认 R2 清单通道（GitHub 兜底只有发布页链接，没有
/// 可下载的文件包，拒绝）→ 清单缺 SHA256 时拒绝（宁可拒绝更新，不可装
/// 来源不明的包）→ 差量优先：有 `patch-<当前>-to-<新版>.bin` 时先打补丁
///（产物 SHA256 必须与整包一致，否则回落整包）→ 整包流式下载到
/// `data/tmp/update/<guid>/`（300s 超时，进度发 `update-progress`）
/// → 大小 + SHA256 校验 → `.exe` 直接换、`.zip` 解包后取根目录或下一级
/// 目录里的 exe（C# `FindExtractedExe` 同款）→ 原子换 exe（运行中 exe
/// 只改名不删除，换入失败回滚）→ 新实例带 `--updated` 启动 → 当前进程退出。
/// async + `spawn_blocking`：下载最长 300s，同步命令会堵死 UI 线程。
/// 注意：R2 清单的 `file` 必须指向便携 exe 或含 exe 的 zip，不能指向
/// NSIS 安装器（安装器无法这样换 exe，换上去应用会坏）。
#[tauri::command(rename_all = "snake_case")]
pub async fn apply_update(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        apply_update_inner(host.inner(), &app)
    })
    .await
    .map_err(|e| format!("更新任务异常终止：{e}"))?
}

fn append_update_log(data_dir: &Path, line: &str) {
    use std::io::Write as _;
    let ts = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("update.log"))
    {
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// zip 里找 exe：根目录优先，其次下一级目录（C# `FindExtractedExe` 同款）。
/// 同一目录内按优先级挑：当前进程同名 → 固定 `EfootballBot.exe` → 第一个。
/// 旧实现直接取“第一个 exe”：更新包里夹带 vc_redist、驱动安装器等其它 exe 时，
/// 会把安装器换到主程序路径上，更新后一启动就报错（P2-2）。
fn find_extracted_exe(dir: &Path) -> Option<PathBuf> {
    let current = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    pick_exe_in_dir(dir, current.as_deref()).or_else(|| {
        let Ok(root) = fs::read_dir(dir) else {
            return None;
        };
        root.flatten()
            .filter(|e| e.path().is_dir())
            .find_map(|e| pick_exe_in_dir(&e.path(), current.as_deref()))
    })
}

/// 在一个目录（仅顶层）里按优先级挑 exe：
/// 当前进程同名 → `EfootballBot.exe` → 第一个（C# `FindExtractedExe.Pick` 同款）。
/// 文件名比对忽略大小写（C# `OrdinalIgnoreCase`）。
/// `current_name` 单独传参：Linux 下测试进程本身没有 `.exe` 后缀，
/// 直接读 `current_exe()` 测不到“同名优先”分支。
fn pick_exe_in_dir(dir: &Path, current_name: Option<&str>) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    let mut exes: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
            exes.push(p);
        }
    }
    if exes.is_empty() {
        return None;
    }
    let same_name = |p: &PathBuf, name: &str| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
    };
    if let Some(cur) = current_name {
        if let Some(p) = exes.iter().find(|p| same_name(p, cur)) {
            return Some(p.clone());
        }
    }
    if let Some(p) = exes.iter().find(|p| same_name(p, "EfootballBot.exe")) {
        return Some(p.clone());
    }
    exes.into_iter().next()
}

const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;

/// 解 zip 到目标目录（拒绝绝对路径与 `..` 穿越；限制累计解压体积防 zip bomb）。
pub(super) fn extract_update_zip(zip_path: &Path, dest: &Path) -> Result<PathBuf, String> {
    extract_update_zip_capped(zip_path, dest, MAX_EXTRACT_BYTES)
}

fn extract_update_zip_capped(zip_path: &Path, dest: &Path, max_bytes: u64) -> Result<PathBuf, String> {
    use std::io::Read;
    let file = fs::File::open(zip_path).map_err(|e| format!("打开更新包失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("更新包不是有效的 zip：{e}"))?;
    fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败：{e}"))?;
    let mut total_written: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读更新包条目失败：{e}"))?;
        // `enclosed_name` 已过滤绝对路径与 `..` 穿越，None 的条目跳过。
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(&name);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("创建解包目录失败：{e}"))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建解包目录失败：{e}"))?;
            }
            let remaining = max_bytes.saturating_sub(total_written);
            let mut f = fs::File::create(&out).map_err(|e| format!("解包写文件失败：{e}"))?;
            let written = std::io::copy(&mut entry.take(remaining.saturating_add(1)), &mut f)
                .map_err(|e| format!("解包写文件失败：{e}"))?;
            total_written = total_written.saturating_add(written);
            if total_written > max_bytes {
                let _ = fs::remove_file(&out);
                return Err("更新包解压体积超出安全上限".to_string());
            }
        }
    }
    find_extracted_exe(dest)
        .ok_or_else(|| "更新包里找不到 exe（根目录或下一级目录里应有 .exe）".to_string())
}

/// 原子换 exe：当前 exe 改名 `.old`（运行中 exe 只改名不删除），新 exe
/// 移入原位；移入失败把 `.old` 改回来。返回 `.old` 备份路径。
fn swap_exe_at(new_exe: &Path, current: &Path) -> Result<PathBuf, String> {
    let expected = sha256_file(new_exe)?;
    let nonce = SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("读取更新时间失败：{e}"))?.as_nanos();
    let pending = current.with_extension(format!("update-{}-{nonce}.tmp", std::process::id()));
    // 写入目标卷并校验成功之前，当前程序仍保留在原路径。
    let mut staged = fs::OpenOptions::new().create_new(true).write(true).open(&pending)
        .map_err(|e| format!("创建更新暂存文件失败：{e}"))?;
    let result = (|| -> Result<(), String> {
        let mut source = fs::File::open(new_exe).map_err(|e| format!("读取新版程序失败：{e}"))?;
        std::io::copy(&mut source, &mut staged)
            .and_then(|_| staged.set_permissions(source.metadata()?.permissions()))
            .and_then(|_| staged.sync_all())
            .map_err(|e| format!("暂存新版程序失败：{e}"))
    })();
    drop(staged);
    let old = current.with_extension("old");
    let install = (|| -> Result<std::io::Result<()>, String> {
        result?;
        if sha256_file(&pending)? != expected {
            return Err("新版程序暂存校验失败".to_string());
        }
        match fs::remove_file(&old) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("无法清理上一笔更新备份，当前程序未替换：{err}")),
        }
        fs::rename(current, &old).map_err(|e| format!("重命名当前程序失败：{e}"))?;
        Ok(fs::rename(&pending, current))
    })();
    let _ = fs::remove_file(&pending);
    match install? {
        Ok(()) => Ok(old),
        Err(e) => {
            // 回滚：把 `.old` 改回原名。这一步失败就是**用户手里没有 exe 了**
            // （只剩 .old），必须把 .old 的绝对路径写进日志和错误文案，
            // 不能像以前那样 `let _ =` 吞掉——那等于把灾难静默掉。
            match fs::rename(&old, current) {
                Ok(()) => Err(format!("替换程序失败，已回滚到旧版：{e}")),
                Err(back) => {
                    crate::file_log::write(
                        "error",
                        &format!(
                            "更新回滚失败：{} 无法改回 {}（{back}）；旧版备份仍在，可手动改名",
                            old.display(),
                            current.display()
                        ),
                    );
                    Err(format!(
                        "替换程序失败且回滚失败（{back}）。旧版备份在 {}，把它改名为 {} 即可恢复，或到发布页重新下载安装包",
                        old.display(),
                        current
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "原程序名".to_string())
                    ))
                }
            }
        }
    }
}

/// 差量更新（C# `UpdateApplier.TryDeltaAsync` 同款，最小可用版：只支持
/// 「上一版 → 新版」一跳）。
///
/// 从同一发布源优先取 `patch-<当前版本>-to-<新版本>.ebdp2`（EBDP2），
/// 不可用时回退旧式 `patch-<当前版本>-to-<新版本>.bin`（EBDP1；两种发布约定都试：
/// ① R2 桶目录 `<dir>/patches/patch-xxx.bin`；
/// ② 与 exe 同目录的旧式资产 `<dir>/patch-xxx.bin`），对当前 exe 应用补丁，
/// 产出的文件必须与整包 SHA256 完全一致才返回。
///
/// 返回 `None` 表示「没有差量可用」——没配 SHA256、下载地址不是 exe、
/// 没有补丁、补丁下载/应用/校验任一失败。调用方在这种情况直接走整包，
/// 用户无感。差量只加速，不承担正确性。
/// R2 的标准路径先试；两个候选均无可用补丁时回落整包。
fn try_delta(
    info: &UpdateInfo,
    current_exe: &Path,
    data_dir: &Path,
    tmp_dir: &Path,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Option<PathBuf> {
    let expected_sha256 = info.expected_sha256.clone().filter(|s| !s.is_empty())?;
    if let Some(expected_size) = info.size {
        if expected_size >= 40 * 1024 * 1024 {
            let cur_size = fs::metadata(current_exe).map(|m| m.len()).unwrap_or(0);
            if cur_size > 0 && cur_size < expected_size / 2 {
                append_update_log(
                    data_dir,
                    &format!(
                        "当前为精简安装包程序（{}MB < 目标 {}MB 的一半），跳过便携版差量补丁，直接下载完整更新包",
                        cur_size / 1024 / 1024,
                        expected_size / 1024 / 1024
                    ),
                );
                return None;
            }
        }
    }
    let from = info.current_version.trim_start_matches('v').trim();
    let to = info.latest_version.trim_start_matches('v').trim();
    if from.is_empty() || to.is_empty() || from == to {
        return None;
    }
    if !info.download_url.to_lowercase().ends_with(".exe") {
        return None;
    }
    let slash = info.download_url.rfind('/')?;
    let dir = &info.download_url[..=slash];
    let patch_v2 = format!("patch-{from}-to-{to}.ebdp2");
    let patch_v1 = format!("patch-{from}-to-{to}.bin");
    let candidates = [
        (format!("{dir}patches/{patch_v2}"), patch_v2.as_str()),
        (format!("{dir}patches/{patch_v1}"), patch_v1.as_str()),
        (format!("{dir}{patch_v1}"), patch_v1.as_str()),
    ];
    let mut patch_path = tmp_dir.join(&patch_v2);
    let mut selected_name = patch_v2.as_str();
    let mut downloaded = false;
    for (url, name) in &candidates {
        let dest = tmp_dir.join(name);
        let phase = if name.ends_with(".ebdp2") {
            "下载增量补丁（EBDP2）"
        } else {
            "下载增量补丁"
        };
        emit(phase, 0, None);
        match crate::http_client::http_download(url, &dest, 60, |d, total| {
            emit(phase, d, total);
        }) {
            Ok(()) => {
                patch_path = dest;
                selected_name = name;
                downloaded = true;
                break;
            }
            Err(e) => {
                let _ = fs::remove_file(&dest);
                append_update_log(data_dir, &format!("差量候选 {url} 取不到：{e}"));
            }
        }
    }
    if !downloaded {
        append_update_log(
            data_dir,
            &format!("未取到差量补丁（{patch_v2} / {patch_v1}），改走整包下载"),
        );
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    append_update_log(data_dir, &format!("已下载差量补丁：{selected_name}"));
    let patch_size = fs::metadata(&patch_path).map(|m| m.len()).unwrap_or(0);
    if patch_size == 0 {
        append_update_log(data_dir, "差量补丁为空，改走整包下载");
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let out_exe = tmp_dir.join("delta_new.exe");
    emit("校验补丁并合成新版", 0, info.size);
    let started = std::time::Instant::now();
    if let Err(e) = crate::delta_patch::apply(current_exe, &patch_path, &out_exe) {
        append_update_log(data_dir, &format!("差量补丁应用失败，回退整包：{e}"));
        let _ = fs::remove_file(&out_exe);
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let new_size = fs::metadata(&out_exe).map(|m| m.len()).unwrap_or(0);
    match sha256_file(&out_exe) {
        Ok(actual) if actual.eq_ignore_ascii_case(&expected_sha256) => {}
        Ok(actual) => {
            append_update_log(
                data_dir,
                &format!(
                    "差量产物校验不符（{}…），回退整包",
                    &actual[..12.min(actual.len())]
                ),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
        Err(e) => {
            append_update_log(data_dir, &format!("差量产物校验失败，回退整包：{e}"));
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    if let Some(expected_size) = info.size {
        if new_size != expected_size {
            append_update_log(
                data_dir,
                &format!("差量产物大小不符（{new_size} != {expected_size}），回退整包"),
            );
            let _ = fs::remove_file(&out_exe);
            let _ = fs::remove_file(&patch_path);
            return None;
        }
    }
    append_update_log(
        data_dir,
        &format!(
            "差量补丁生效：{}，应用耗时 {}ms",
            crate::delta_patch::describe(patch_size, new_size),
            started.elapsed().as_millis()
        ),
    );
    let _ = fs::remove_file(&patch_path);
    Some(out_exe)
}

fn validate_apply_target(info: &UpdateInfo) -> Result<String, String> {
    if !info.available {
        return Err("当前已是最新版本，无需更新".to_string());
    }
    if !info.source.starts_with("R2") {
        return Err(
            "GitHub 兜底通道只提供发布页链接，没有可下载的文件包；更新需要 R2 清单提供文件 + SHA256"
                .to_string(),
        );
    }
    if !info.can_install {
        return Err("没有可安装的更新包：R2 清单必须提供支持的文件格式和有效 SHA256".to_string());
    }
    info.expected_sha256
        .clone()
        .ok_or_else(|| "清单缺 SHA256：宁可拒绝更新，不可装来源不明的包".to_string())
}

fn apply_update_inner(host: &BotHost, app: &AppHandle) -> Result<String, String> {
    if update_handoff::startup_pending() {
        return Err("上一次更新仍在确认启动，请稍后再试".into());
    }
    use std::sync::atomic::{AtomicBool, Ordering};
    static APPLYING: AtomicBool = AtomicBool::new(false);
    if APPLYING.swap(true, Ordering::SeqCst) {
        return Err("更新正在进行中，请勿重复点击".to_string());
    }
    struct ApplyGuard;
    impl Drop for ApplyGuard {
        fn drop(&mut self) {
            APPLYING.store(false, Ordering::SeqCst);
        }
    }
    let _apply_guard = ApplyGuard;
    let info = check_update_inner(host)?;
    let expected_sha256 = validate_apply_target(&info)?;
    let version = info.latest_version.clone();
    let data_dir = host.data_dir().to_path_buf();
    let guid = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_dir = data_dir.join("tmp").join("update").join(&guid);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建更新临时目录失败：{e}"))?;
    struct TempGuard(PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _tmp_guard = TempGuard(tmp_dir.clone());
    append_update_log(&data_dir, &format!("开始更新到 {version}（{guid}）"));
    let emit = |phase: &str, downloaded: u64, total: Option<u64>| {
        let _ = app.emit(
            "update-progress",
            UpdateProgress {
                phase: phase.to_string(),
                downloaded,
                total,
                version: version.clone(),
            },
        );
    };
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    let new_exe =
        prepare_verified_update(&info, &current, &data_dir, &tmp_dir, &expected_sha256, &emit)?;
    emit("安装中", 0, info.size);
    let handoff = update_handoff::Handoff::create(
        &current,
        &guid,
        version.trim().trim_start_matches(['v', 'V']),
    ).map_err(|e| format!("创建更新交接凭证失败：{e}"))?;
    if !crate::begin_update_watch() {
        return Err("程序正在关闭，本次未替换程序".into());
    }
    struct UpdateWatchGuard;
    impl Drop for UpdateWatchGuard {
        fn drop(&mut self) { crate::cancel_update_watch(); }
    }
    let _watch_guard = UpdateWatchGuard;

    // The old instance owns the local watchdog and the singleton mutex until
    // the candidate has responded. Quiesce the old host before starting it.
    let _host_quiesce = host.begin_update_quiesce()?;
    host.shutdown();
    if !host.quiesced_for_update() {
        return Err("旧版挂机或预览线程尚未退出，本次未替换程序".into());
    }
    if host.stats_write_pending() {
        return Err("每日统计或对局归档仍在写盘，本次未替换程序，请稍后重试".into());
    }
    let window = app.get_webview_window("main");
    if let Some(window) = &window {
        if let Err(err) = window.hide() {
            return Err(format!("无法隐藏旧窗口，本次未替换程序：{err}"));
        }
    }

    if let Err(message) = install_and_launch_update(&new_exe, &current, &data_dir, |installed| {
        let mut cmd = Command::new(installed);
        cmd.args([update_handoff::ARG, &guid]);
        v2_core::hide_console_window(&mut cmd);
        let mut child = cmd.spawn().map_err(LaunchFailure::Stopped)?;
        emit("等待新版窗口就绪", 0, info.size);
        watch_update_candidate(&handoff, &mut child, update_handoff::STARTUP_TIMEOUT)
    }) {
        append_update_log(&data_dir, &message);
        if let Some(window) = &window {
            let _ = window.show();
            let _ = window.set_focus();
        }
        return Err(message);
    }
    // A successful start no longer depends on a delay or on process creation
    // alone. Keep .old until the next update to cover failures after readiness.
    let _ = fs::remove_dir_all(&tmp_dir);
    emit("新版已就绪", 0, info.size);
    append_update_log(&data_dir, "新版主窗口已确认就绪，保留旧版备份，当前进程退出");
    drop(handoff);
    crate::audio::restore_game_audio_before_exit();
    std::process::exit(0)
}

fn prepare_verified_update(
    info: &UpdateInfo,
    current: &Path,
    data_dir: &Path,
    tmp_dir: &Path,
    expected_sha256: &str,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Result<PathBuf, String> {
    let raw_name = info
        .download_url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("update.bin");
    let file_name = raw_name.to_string();
    let tmp_file = tmp_dir.join(&file_name);
    emit("检查差量补丁", 0, info.size);
    // ①' 差量优先（C# `UpdateApplier.TryDeltaAsync` 同款）：从同一发布源取
    // `patch-<当前版本>-to-<新版本>.ebdp2/.bin`，打到当前 exe 上；产物必须与整包
    // SHA256 完全一致才算数，任何失败都静默回落整包下载（用户无感）。
    // 差量只加速，不承担正确性。
    let new_exe = match try_delta(info, current, data_dir, tmp_dir, emit) {
        Some(delta_exe) => {
            append_update_log(data_dir, "已用差量补丁生成新版本（本次未下载整包）");
            delta_exe
        }
        None => {
            emit("切换下载完整更新包", 0, info.size);
            // TempGuard deletes the per-attempt directory. Move only an interrupted
            // package to a digest-specific slot, never a verified executable.
            if expected_sha256.len() != 64 || !expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("更新包摘要无效".into());
            }
            let partial = data_dir.join("tmp").join(format!("update-{expected_sha256}.part"));
            if let Ok(meta) = fs::symlink_metadata(&partial) {
                if meta.is_file() && meta.len() > 0 && info.size.is_none_or(|n| meta.len() < n) {
                    let _ = fs::rename(&partial, &tmp_file);
                }
            }
            let download_result = crate::http_client::http_download_resumable(
                &info.download_url,
                &tmp_file,
                300,
                2,
                |downloaded, total| emit("下载完整更新包", downloaded, total.or(info.size)),
            );
            if let Err(e) = download_result {
                if fs::metadata(&tmp_file).is_ok_and(|m| m.len() > 0 && info.size.is_none_or(|n| m.len() < n)) {
                    let _ = fs::rename(&tmp_file, &partial);
                }
                append_update_log(data_dir, &format!("下载失败：{e}"));
                return Err(e);
            }
            // 大小校验（清单给了 size 才验）。
            if let Some(expected_size) = info.size {
                let actual = fs::metadata(&tmp_file).map(|m| m.len()).unwrap_or(u64::MAX);
                if actual != expected_size {
                    let msg = format!(
                        "下载文件大小不符（期望 {expected_size} 字节，实际 {actual} 字节）"
                    );
                    append_update_log(data_dir, &msg);
                    return Err(msg);
                }
            }
            emit("校验中", 0, info.size);
            let actual_sha256 = sha256_file(&tmp_file)?;
            if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
                let msg = "SHA256 校验失败：下载文件与清单不一致，拒绝安装".to_string();
                append_update_log(data_dir, &msg);
                return Err(msg);
            }
            append_update_log(data_dir, "下载 + SHA256 校验通过");
            // .exe 直接换；.zip 解包后取 exe；其它后缀拒绝。
            let lower = file_name.to_lowercase();
            if lower.ends_with(".zip") {
                emit("安装中", 0, info.size);
                let dest = tmp_dir.join("extracted");
                extract_update_zip(&tmp_file, &dest)?
            } else if lower.ends_with(".exe") {
                tmp_file.clone()
            } else {
                return Err(format!(
                    "不支持的更新文件格式：{file_name}（只支持 .exe 与 .zip）"
                ));
            }
        }
    };
    Ok(new_exe)
}

enum LaunchFailure {
    Stopped(std::io::Error),
    // If the OS could not confirm termination, never rename a running image.
    Unconfirmed(std::io::Error),
}

fn watch_update_candidate(
    handoff: &update_handoff::Handoff,
    child: &mut Child,
    startup_timeout: std::time::Duration,
) -> Result<(), LaunchFailure> {
    let failure = match handoff.wait_ready(child, startup_timeout) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    if child.try_wait().is_ok_and(|status| status.is_some()) {
        return Err(LaunchFailure::Stopped(failure));
    }
    let kill_error = child.kill().err();
    let started_waiting = std::time::Instant::now();
    loop {
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return Err(LaunchFailure::Stopped(failure));
        }
        if started_waiting.elapsed() >= std::time::Duration::from_secs(3) {
            let detail = kill_error.as_ref().map_or_else(
                || "操作系统未确认退出".into(),
                ToString::to_string,
            );
            return Err(LaunchFailure::Unconfirmed(std::io::Error::other(
                format!("{failure}；停止失败：{detail}"),
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn install_and_launch_update(
    new_exe: &Path,
    current: &Path,
    data_dir: &Path,
    launch: impl FnOnce(&Path) -> Result<(), LaunchFailure>,
) -> Result<(), String> {
    let old = swap_exe_at(new_exe, current)?;
    append_update_log(
        data_dir,
        &format!("已换 exe（旧版备份 {}），等待新版启动确认", old.display()),
    );
    match launch(current) {
        Ok(()) => Ok(()),
        Err(LaunchFailure::Stopped(e)) => {
            // The failed candidate has already stopped. Move its image out of
            // the original path before trying to restore an open Windows exe.
            let rejected = current.with_extension(format!("failed-{}", std::process::id()));
            let rollback = fs::rename(current, &rejected).and_then(|()| {
                match fs::rename(&old, current) {
                    Ok(()) => {
                        let _ = fs::remove_file(&rejected);
                        Ok(())
                    }
                    Err(back) => {
                        let _ = fs::rename(&rejected, current);
                        Err(back)
                    }
                }
            });
            match rollback {
                Ok(()) => Err(format!("启动新版本失败，已恢复旧版：{e}")),
                Err(back) => Err(format!(
                    "启动新版本失败（{e}），恢复旧版失败（{back}）。旧版备份在 {}",
                    old.display()
                )),
            }
        }
        Err(LaunchFailure::Unconfirmed(e)) => Err(format!(
            "无法确认新版已退出，未尝试覆盖运行中的程序（{e}）。旧版备份在 {}",
            old.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("v2-upd-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // Each expected request is served by a fresh local HTTP connection. Bound the
    // test server's wait so a missing fallback cannot hang a failing test.
    fn serve(
        responses: Vec<(&'static str, &'static str, Vec<u8>)>,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let task = std::thread::spawn(move || {
            for (path, status, body) in responses {
                let until = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < until =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("waiting for {path}: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.split_whitespace().nth(1), Some(path));
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        (base, task)
    }

    #[test]
    fn unavailable_r2_falls_back_to_manual_v2_release_without_auto_install() {
        let releases = br#"[
          {"tag_name":"v1.3.8","prerelease":false},
          {"tag_name":"v2.0.0-alpha.19","prerelease":true,
           "html_url":"https://github.com/example/project/releases/tag/v2.0.0-alpha.19"}
        ]"#;
        let (base, server) = serve(vec![
            ("/v2/latest-pre.json", "503 Service Unavailable", vec![]),
            ("/v2/latest.json", "404 Not Found", vec![]),
            (
                "/repos/example/project/releases?per_page=100",
                "200 OK",
                releases.to_vec(),
            ),
        ]);
        let info = check_update_sources(
            "2.0.0-alpha.18".into(),
            &base,
            "example/project",
            false,
            (false, 0),
            |url, _| {
                let url = url.replacen("https://api.github.com", &base, 1);
                crate::http_client::http_get(&url, 3)
            },
        )
        .unwrap();
        server.join().unwrap();
        assert!(info.available);
        assert_eq!(info.latest_version, "2.0.0-alpha.19");
        assert!(!info.can_install);
        assert!(info.release_url.is_some());
        assert!(info.download_url.is_empty());
        assert!(!startup_update_result(info, true).auto_download_install);
    }

    fn stable_check_with_fixture(
        r2: Result<&str, &str>,
        github: Result<&str, &str>,
    ) -> Result<UpdateInfo, String> {
        let mut calls = Vec::new();
        let result = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, _| {
                calls.push(url.to_string());
                match url {
                    "https://test.invalid/v2/latest.json" => {
                        r2.map(str::to_string).map_err(str::to_string)
                    }
                    "https://api.github.com/repos/example/project/releases?per_page=100" => {
                        github.map(str::to_string).map_err(str::to_string)
                    }
                    _ => panic!("stable check must not consult the preview manifest: {url}"),
                }
            },
        );
        assert_eq!(calls.len(), 2);
        assert!(calls[0].ends_with("/v2/latest.json"));
        assert!(calls[1].starts_with("https://api.github.com/"));
        result
    }

    #[test]
    fn stable_upgrade_matrix_preserves_version_and_source_guards() {
        for (current, available) in [("2.9.3", true), ("2.9.4", false), ("3.0.5", false)] {
            for fallback in [false, true] {
                let info = check_update_sources(
                    current.into(), "https://test.invalid", "example/project", false, (false, 0),
                    |url, _| {
                        if url.contains("api.github.com") {
                            Ok(r#"[{"tag_name":"v2.9.4","draft":false,"prerelease":false}]"#.into())
                        } else if fallback {
                            Err("503".to_string())
                        } else {
                            Ok(format!(r#"{{"version":"2.9.4","file":"v2/EfootballBot-2.9.4.exe","size":42,"sha256":"{}"}}"#, "a".repeat(64)))
                        }
                    },
                ).unwrap();
                assert_eq!(info.available, available);
                assert_eq!(info.can_install, available && !fallback);
                assert_eq!(info.notes.contains("阻止自动降级"), current == "3.0.5");
            }
        }
    }

    #[test]
    fn stable_fallback_uses_actual_v2_releases_after_invalid_or_failed_r2() {
        let releases = r#"[
            {"tag_name":"v2.9.0-rc.1","prerelease":false},
            {"tag_name":"v2.8.0","prerelease":false,"draft":true},
            {"tag_name":"v2.7.0","prerelease":true},
            {"tag_name":"v2.0.2-","prerelease":false},
            {"tag_name":"v2.0.4.1","prerelease":false},
            {"tag_name":"v2.0.2","prerelease":false},
            {"tag_name":"v2.0.3","prerelease":false,
             "html_url":"https://github.com/example/project/releases/tag/v2.0.3"}
        ]"#;
        let invalid_hash =
            r#"{"version":"2.0.9","file":"v2/EfootballBot-2.0.9.exe","size":42,"sha256":"abcd"}"#;
        let wrong_channel = format!(
            r#"{{"version":"2.0.9-rc.1","file":"v2/EfootballBot-2.0.9-rc.1.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let wrong_file = format!(
            r#"{{"version":"2.0.9","file":"v2/EfootballBot-2.0.8.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        for manifest in [
            Err("请求失败：http status: 404"),
            Err("请求失败：http status: 503"),
            Ok("broken-json"),
            Ok(invalid_hash),
            Ok(wrong_channel.as_str()),
            Ok(wrong_file.as_str()),
        ] {
            let info = stable_check_with_fixture(manifest, Ok(releases)).unwrap();
            assert_eq!(info.latest_version, "2.0.3");
            assert!(info.available);
            assert!(!info.is_prerelease);
            assert!(!info.can_install);
            assert!(info.download_url.is_empty());
            assert!(info.release_url.is_some());
            assert!(!startup_update_result(info, true).auto_download_install);
        }
    }

    #[test]
    fn stable_fallback_checks_one_extra_page_if_releases_are_all_previews() {
        let first = serde_json::Value::Array(
            (0..100)
                .map(
                    |n| serde_json::json!({"tag_name":format!("v2.1.0-rc.{n}"), "prerelease":true}),
                )
                .collect(),
        )
        .to_string();
        let info = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, timeout| match url {
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                "https://api.github.com/repos/example/project/releases?per_page=100" => {
                    Ok(first.clone())
                }
                "https://api.github.com/repos/example/project/releases?per_page=100&page=2" => {
                    assert_eq!(timeout, 5);
                    Ok(r#"[{"tag_name":"v2.0.2","prerelease":false}]"#.into())
                }
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && !info.is_prerelease && !info.can_install);
        assert_eq!(info.latest_version, "2.0.2");
    }

    #[test]
    fn stable_fallback_distinguishes_absent_from_unverified() {
        let preview_json = r#"[{"tag_name":"v2.1.0-alpha.1","prerelease":true}]"#;
        let missing = Err("请求失败：http status: 404");
        let info = stable_check_with_fixture(missing, Ok(preview_json)).unwrap();
        assert!(!info.is_prerelease && !info.available && !info.can_install);
        assert!(info.latest_version.is_empty());
        assert!(startup_update_result(info, true)
            .message
            .contains("未找到 v2 正式版"));

        let outage = Err("请求失败：http status: 503");
        for github in [
            Ok(preview_json),
            Err("请求失败：http status: 403"),
            Ok("{}"),
        ] {
            let error = stable_check_with_fixture(outage, github).unwrap_err();
            assert!(error.contains("503"));
            assert!(!error.contains("仅有预发布版"));
        }
    }

    #[test]
    fn actual_http_404_does_not_look_like_a_transient_failure() {
        let (base, server) = serve(vec![
            ("/v2/latest.json", "404 Not Found", vec![]),
            (
                "/repos/example/project/releases?per_page=100",
                "200 OK",
                b"[]".to_vec(),
            ),
        ]);
        let info = check_update_sources(
            "2.0.1".into(),
            &base,
            "example/project",
            false,
            (false, 0),
            |url, _| {
                let url = url.replacen("https://api.github.com", &base, 1);
                crate::http_client::http_get(&url, 3)
            },
        )
        .unwrap();
        server.join().unwrap();
        assert!(!info.available && !info.can_install);
        assert!(info.latest_version.is_empty());
    }

    #[test]
    fn preview_manifest_reports_real_channel_of_mirrored_stable_release() {
        let body = format!(
            r#"{{"version":"2.0.2","file":"v2/EfootballBot-2.0.2.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let info = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            true,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Ok(body.clone()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && info.can_install);
        assert!(!info.is_prerelease);
        assert_eq!(info.latest_version, "2.0.2");
    }

    #[test]
    fn legacy_numeric_preview_uses_preview_pointer_without_manual_opt_in() {
        let body = format!(
            r#"{{"version":"2.0.2.4","file":"v2/EfootballBot-2.0.2.4.exe","size":42,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let info = check_update_sources(
            "2.0.2.3".into(),
            "https://test.invalid",
            "example/project",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Ok(body.clone()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 404".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap();
        assert!(info.available && info.can_install && info.is_prerelease);
        assert_eq!(info.latest_version, "2.0.2.4");
    }

    #[test]
    fn preview_and_stable_choose_newest_valid_candidate_and_preserve_its_integrity() {
        let manifest = |version: &str, size: u64, byte: &str| {
            serde_json::json!({
                "version": version,
                "file": format!("v2/EfootballBot-{version}.exe"),
                "size": size,
                "sha256": byte.repeat(64),
            })
            .to_string()
        };
        let check = |preview: Result<String, String>, stable: Result<String, String>| {
            check_update_sources(
                "2.0.2-alpha.1".into(),
                "https://test.invalid",
                "example/project",
                true,
                (true, 2),
                |url, timeout| match url {
                    "https://test.invalid/v2/latest-pre.json" => {
                        assert_eq!(timeout, HTTP_TIMEOUT_SECS - 5);
                        preview.clone()
                    }
                    "https://test.invalid/v2/latest.json" => {
                        assert_eq!(timeout, 5);
                        stable.clone()
                    }
                    _ => panic!("GitHub is not needed with a usable R2 manifest: {url}"),
                },
            )
            .unwrap()
        };

        let newer_stable = check(
            Ok(manifest("2.0.2-alpha.1", 12, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(newer_stable.available && newer_stable.can_install && !newer_stable.is_prerelease);
        assert_eq!(newer_stable.latest_version, "2.0.2");
        assert_eq!(newer_stable.size, Some(24));
        assert_eq!(newer_stable.expected_sha256, Some("b".repeat(64)));
        assert!(newer_stable.download_url.ends_with("2.0.2.exe"));
        assert_eq!(newer_stable.accelerated_domains, 2);

        let newer_preview = check(
            Ok(manifest("2.0.3-alpha.1", 13, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(newer_preview.is_prerelease && newer_preview.can_install);
        assert_eq!(newer_preview.latest_version, "2.0.3-alpha.1");

        let same_version = check(
            Ok(manifest("2.0.2", 12, "a")),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert_eq!(same_version.expected_sha256, Some("b".repeat(64)));

        let invalid_stable = check(
            Ok(manifest("2.0.3-alpha.1", 13, "a")),
            Ok(manifest("2.0.9-alpha.1", 24, "b")),
        );
        assert_eq!(invalid_stable.latest_version, "2.0.3-alpha.1");

        let missing_preview = check(
            Err("请求失败：http status: 503".into()),
            Ok(manifest("2.0.2", 24, "b")),
        );
        assert!(!missing_preview.is_prerelease && missing_preview.can_install);
    }

    #[test]
    fn preview_fallback_does_not_treat_one_missing_manifest_as_both_absent() {
        let error = check_update_sources(
            "2.0.1".into(),
            "https://test.invalid",
            "example/project",
            true,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest-pre.json" => Err("请求失败：http status: 404".into()),
                "https://test.invalid/v2/latest.json" => Err("请求失败：http status: 503".into()),
                "https://api.github.com/repos/example/project/releases?per_page=100" => Ok("[]".into()),
                _ => panic!("unexpected request {url}"),
            },
        )
        .unwrap_err();
        assert!(error.contains("latest-pre.json") && error.contains("latest.json"));
        assert!(error.contains("503"));
    }

    fn local_exe_update(base: &str, expected_size: u64, expected: String) -> UpdateInfo {
        UpdateInfo {
            available: true,
            can_install: true,
            release_url: None,
            current_version: "2.0.0-alpha.18".into(),
            latest_version: "2.0.0-alpha.19".into(),
            notes: String::new(),
            is_prerelease: true,
            channel: "v2".into(),
            source: "R2".into(),
            download_url: format!("{base}/v2/new.exe"),
            size: Some(expected_size),
            expected_sha256: Some(expected),
            accelerated: false,
            accelerated_domains: 0,
        }
    }

    #[test]
    fn corrupt_r2_delta_falls_back_to_the_verified_whole_payload() {
        let dir = tmpdir("delta-fallback");
        let current = dir.join("old.exe");
        let input = dir.join("fixture.bin");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let payload = b"whole-payload";
        fs::write(&input, payload).unwrap();
        let hash = sha256_file(&input).unwrap();
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "200 OK",
                b"bad patch".to_vec(),
            ),
            ("/v2/new.exe", "200 OK", payload.to_vec()),
        ]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&staged).unwrap(), payload);
        assert_eq!(fs::read(&current).unwrap(), b"old");
        assert_eq!(
            fs::read_dir(&stage).unwrap().count(),
            1,
            "bad patch is removed"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn valid_r2_delta_uses_the_published_path_and_skips_whole_download() {
        use sha2::{Digest, Sha256};

        let dir = tmpdir("canonical-delta");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let payload = b"new payload";
        let digest = Sha256::digest(payload);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        // One INSERT op with the independently verified digest as its trailer.
        let mut patch = b"EBDP1\0".to_vec();
        patch.extend_from_slice(&(payload.len() as i64).to_le_bytes());
        patch.extend_from_slice(&1_i32.to_le_bytes());
        patch.push(2);
        patch.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        patch.extend_from_slice(payload);
        patch.extend_from_slice(&digest);
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "200 OK",
                patch,
            ),
        ]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(staged, stage.join("delta_new.exe"));
        assert_eq!(fs::read(staged).unwrap(), payload);
        assert_eq!(fs::read(&current).unwrap(), b"old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn valid_ebdp2_delta_is_preferred_over_legacy_bin() {
        use sha2::{Digest, Sha256};

        let dir = tmpdir("ebdp2-delta");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        let old = b"old binary bytes for ebdp2";
        fs::write(&current, old).unwrap();
        let payload = b"new binary bytes for ebdp2";
        let digest = Sha256::digest(payload);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let mut bsdiff_buf = Vec::new();
        qbsdiff::Bsdiff::new(old, payload)
            .compression_level(9)
            .compare(std::io::Cursor::new(&mut bsdiff_buf))
            .unwrap();
        let mut patch = b"EBDP2\0".to_vec();
        patch.extend_from_slice(&(payload.len() as i64).to_le_bytes());
        patch.extend_from_slice(&bsdiff_buf);
        patch.extend_from_slice(&digest);
        let (base, server) = serve(vec![(
            "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
            "200 OK",
            patch,
        )]);
        let info = local_exe_update(&base, payload.len() as u64, hash.clone());
        let staged =
            prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {}).unwrap();
        server.join().unwrap();
        assert_eq!(staged, stage.join("delta_new.exe"));
        assert_eq!(fs::read(staged).unwrap(), payload);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mismatched_whole_payload_does_not_touch_current_executable() {
        let dir = tmpdir("bad-package");
        let current = dir.join("old.exe");
        let stage = dir.join("staging");
        fs::create_dir_all(&stage).unwrap();
        fs::write(&current, b"old").unwrap();
        let config = dir.join("config.json");
        let stats = dir.join("daily-stats-v2.json");
        fs::write(&config, b"config fixture").unwrap();
        fs::write(&stats, b"stats fixture").unwrap();
        let (base, server) = serve(vec![
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.ebdp2",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patches/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "404 Not Found",
                vec![],
            ),
            (
                "/v2/patch-2.0.0-alpha.18-to-2.0.0-alpha.19.bin",
                "404 Not Found",
                vec![],
            ),
            ("/v2/new.exe", "200 OK", b"same size".to_vec()),
        ]);
        let hash = "a".repeat(64);
        let info = local_exe_update(&base, 9, hash.clone());
        let failure = prepare_verified_update(&info, &current, &dir, &stage, &hash, &|_, _, _| {})
            .unwrap_err();
        server.join().unwrap();
        assert!(failure.contains("SHA256 校验失败"));
        assert_eq!(fs::read(&current).unwrap(), b"old");
        assert!(!current.with_extension("old").exists());
        assert_eq!(fs::read(config).unwrap(), b"config fixture");
        assert_eq!(fs::read(stats).unwrap(), b"stats fixture");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn failed_launch_restores_a_launchable_previous_executable() {
        let dir = tmpdir("launch-rollback");
        let current = dir.join("current.exe");
        let new_exe = dir.join("new.exe");
        // Not a runnable format: force the actual OS spawn failure without
        // launching a real eFootball process or replacing the test executable.
        fs::write(&new_exe, b"not an executable format").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(&current, b"#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&current, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&new_exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        {
            let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe");
            fs::copy(cmd, &current).unwrap();
        }
        let before = sha256_file(&current).unwrap();
        let result = install_and_launch_update(&new_exe, &current, &dir, |installed| {
            Command::new(installed).spawn().map(|_| ()).map_err(LaunchFailure::Stopped)
        });
        assert!(result.unwrap_err().contains("已恢复旧版"));
        assert_eq!(sha256_file(&current).unwrap(), before);
        assert!(!current.with_extension("old").exists());
        let mut cmd = Command::new(&current);
        #[cfg(windows)]
        cmd.args(["/D", "/C", "exit", "0"]);
        assert!(cmd.status().unwrap().success());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_watchdog_test_child() {
        if std::env::var("EB_UPDATE_WATCHDOG_TEST").as_deref() == Ok("hang") {
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    }

    #[test]
    fn candidate_that_exits_or_hangs_before_ready_restores_previous_file() {
        use std::process::Stdio;
        use std::time::Duration;
        for (mode, timeout) in [
            ("exit", Duration::from_secs(4)),
            ("hang", Duration::from_millis(150)),
        ] {
            let dir = tmpdir(mode);
            let current = dir.join("current.exe");
            let new_exe = dir.join("new.exe");
            fs::write(&current, b"old file").unwrap();
            fs::write(&new_exe, b"new file").unwrap();
            let config = dir.join("config.json");
            let stats = dir.join("daily-stats-v2.json");
            fs::write(&config, b"config fixture").unwrap();
            fs::write(&stats, b"stats fixture").unwrap();
            let handoff = update_handoff::Handoff::create(&current, "123-456", "2.0.3").unwrap();
            let result = install_and_launch_update(&new_exe, &current, &dir, |installed| {
                assert_eq!(fs::read(installed).unwrap(), b"new file");
                assert_eq!(fs::read(current.with_extension("old")).unwrap(), b"old file");
                let mut child = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "tools::updates::tests::update_watchdog_test_child"])
                    .env("EB_UPDATE_WATCHDOG_TEST", mode)
                    .stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().unwrap();
                watch_update_candidate(&handoff, &mut child, timeout)
            });
            assert!(result.unwrap_err().contains("已恢复旧版"));
            assert_eq!(fs::read(&current).unwrap(), b"old file");
            assert!(!current.with_extension("old").exists());
            assert_eq!(fs::read(config).unwrap(), b"config fixture");
            assert_eq!(fs::read(stats).unwrap(), b"stats fixture");
            drop(handoff);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn update_stages_and_verifies_before_replacing_the_executable() {
        let dir = tmpdir("swap-staged");
        let current = dir.join("current.exe");
        let missing = dir.join("missing.exe");
        let update = dir.join("download.exe");
        fs::write(&current, b"current").unwrap();
        assert!(swap_exe_at(&missing, &current).is_err());
        assert_eq!(fs::read(&current).unwrap(), b"current");
        assert!(!current.with_extension("old").exists());
        fs::write(&update, b"updated").unwrap();
        let backup = swap_exe_at(&update, &current).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"current");
        assert_eq!(fs::read(&current).unwrap(), b"updated");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn find_extracted_exe_prefers_fixed_main_name_over_first() {
        // 更新包夹带其它 exe 时不能取“第一个”：固定主程序名优先（P2-2）。
        let dir = tmpdir("fixed-name");
        fs::write(dir.join("vc_redist.exe"), b"x").unwrap();
        fs::write(dir.join("EfootballBot.exe"), b"y").unwrap();
        fs::write(dir.join("driver-setup.exe"), b"z").unwrap();
        assert_eq!(
            find_extracted_exe(&dir).unwrap().file_name().unwrap(),
            "EfootballBot.exe"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn find_extracted_exe_prefers_current_process_name() {
        // 当前进程同名排第一（C# FindExtractedExe.Pick 同款）。
        // 直接测 pick_exe_in_dir：Linux 下测试进程本身没有 .exe 后缀，
        // 读 current_exe() 测不到这个分支。
        let dir = tmpdir("current-name");
        fs::write(dir.join("EfootballBot.exe"), b"y").unwrap();
        fs::write(dir.join("MyApp.exe"), b"z").unwrap();
        assert_eq!(
            pick_exe_in_dir(&dir, Some("MyApp.exe"))
                .unwrap()
                .file_name()
                .unwrap(),
            "MyApp.exe"
        );
        // 大小写不同也算同名（C# OrdinalIgnoreCase）。
        assert_eq!(
            pick_exe_in_dir(&dir, Some("myapp.EXE"))
                .unwrap()
                .file_name()
                .unwrap(),
            "MyApp.exe"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn find_extracted_exe_falls_back_to_first_and_subdir() {
        // 既无同名也无固定名时才取第一个；根目录没有时看下一级目录。
        let dir = tmpdir("fallback");
        fs::write(dir.join("something.exe"), b"x").unwrap();
        assert_eq!(
            find_extracted_exe(&dir).unwrap().file_name().unwrap(),
            "something.exe"
        );
        let dir2 = tmpdir("subdir");
        let sub = dir2.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("EfootballBot.exe"), b"y").unwrap();
        assert_eq!(
            find_extracted_exe(&dir2).unwrap().file_name().unwrap(),
            "EfootballBot.exe"
        );
        assert!(find_extracted_exe(&dir2.join("nope")).is_none());
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }
}

#[cfg(test)]
mod installability_tests {
    use super::*;

    fn available_update(can_install: bool, release_url: Option<&str>) -> UpdateInfo {
        UpdateInfo {
            available: true,
            can_install,
            release_url: release_url.map(str::to_string),
            current_version: "2.0.0-alpha.10".into(),
            latest_version: "2.0.0-alpha.11".into(),
            notes: String::new(),
            is_prerelease: true,
            channel: "v2".into(),
            source: String::new(),
            download_url: String::new(),
            size: None,
            expected_sha256: None,
            accelerated: false,
            accelerated_domains: 0,
        }
    }

    #[test]
    fn r2_auto_install_requires_a_newer_supported_file_and_valid_sha256() {
        let hash = "a".repeat(64);
        assert!(can_install_r2_update(true, "v2/new.EXE", Some(&hash)));
        assert!(can_install_r2_update(true, "v2/new.zip", Some(&hash)));
        assert!(!can_install_r2_update(false, "v2/new.exe", Some(&hash)));
        assert!(!can_install_r2_update(true, "v2/new.exe", None));
        assert!(!can_install_r2_update(true, "v2/new.exe", Some("abcd")));
        assert!(!can_install_r2_update(true, "v2/release-page", Some(&hash)));
    }

    #[test]
    fn startup_announces_manual_release_without_arming_auto_install() {
        let info = available_update(
            false,
            Some("https://github.com/example/project/releases/tag/v2.0.0-alpha.11"),
        );
        let result = startup_update_result(info, true);
        assert!(result.available);
        assert!(!result.can_install);
        assert!(!result.auto_download_install);
        assert_eq!(result.latest_version, "2.0.0-alpha.11");
    }

    #[test]
    fn startup_respects_auto_install_preference_for_installable_update() {
        let info = available_update(true, None);
        assert!(startup_update_result(info.clone(), true).auto_download_install);
        assert!(!startup_update_result(info, false).auto_download_install);
    }

    #[test]
    fn published_version_supports_v2_and_newer_majors_and_rejects_legacy() {
        assert_eq!(published_v2_version("2.8.1"), Some(("2.8.1", false)));
        assert_eq!(published_v2_version("v3.0.0"), Some(("3.0.0", false)));
        assert_eq!(published_v2_version("3.0.5"), Some(("3.0.5", false)));
        assert_eq!(
            published_v2_version("3.0.6-beta.1"),
            Some(("3.0.6-beta.1", true))
        );
        assert_eq!(published_v2_version("3.0.6.1"), Some(("3.0.6.1", true)));
        assert_eq!(published_v2_version("4.0.0"), Some(("4.0.0", false)));
        assert_eq!(
            published_v2_version("v4.0.0-beta.1"),
            Some(("4.0.0-beta.1", true))
        );
        assert_eq!(published_v2_version("10.0.0"), Some(("10.0.0", false)));
        assert_eq!(published_v2_version("0.9.0"), None);
        assert_eq!(published_v2_version("1.3.9"), None);
        assert_eq!(published_v2_version("02.0.0"), None);
        assert_eq!(published_v2_version("3.0"), None);
        assert_eq!(published_v2_version("3.01.0"), None);

        assert!(compare_versions("2.8.1", "3.0.0") < 0);
        assert!(compare_versions("3.0.5", "3.0.6") < 0);
        assert!(compare_versions("3.0.6-beta.1", "3.0.6") < 0);
        assert_eq!(compare_versions("3.0.5", "3.0.5"), 0);
        assert!(compare_versions("3.0.5", "2.8.1") > 0);
        assert!(compare_versions("3.9.4", "4.0.0") < 0);
        assert!(compare_versions("4.0.0", "10.0.0") < 0);
    }

    #[test]
    fn pick_release_accepts_v2_plus_and_respects_prerelease_filter() {
        let releases = serde_json::json!([
            { "tag_name": "v1.9.9", "draft": false, "prerelease": false, "body": "legacy", "html_url": "https://example.com/1.9.9" },
            { "tag_name": "v2.8.1", "draft": false, "prerelease": false, "body": "v2", "html_url": "https://example.com/2.8.1" },
            { "tag_name": "v3.0.5", "draft": false, "prerelease": false, "body": "v3", "html_url": "https://example.com/3.0.5" },
            { "tag_name": "v3.0.6-beta.1", "draft": false, "prerelease": true, "body": "v3-pre", "html_url": "https://example.com/3.0.6-beta.1" },
            { "tag_name": "v4.0.0", "draft": false, "prerelease": false, "body": "v4", "html_url": "https://example.com/4.0.0" },
            { "tag_name": "v4.0.1-beta.1", "draft": false, "prerelease": true, "body": "v4-pre", "html_url": "https://example.com/4.0.1-beta.1" }
        ]);
        let stable = pick_v2_release(&releases, false).expect("pick stable v4");
        assert_eq!(stable.0, "4.0.0");
        assert!(!stable.3);
        let pre = pick_v2_release(&releases, true).expect("pick pre v4");
        assert_eq!(pre.0, "4.0.1-beta.1");
        assert!(pre.3);
    }

    #[test]
    fn r2_manifest_uses_inline_notes_or_fetches_github_tag_body() {
        let with_notes = format!(
            "{{\"version\":\"4.2.0\",\"file\":\"v2/EfootballBot-4.2.0.exe\",\"size\":1234,\"sha256\":\"{}\",\"notes\":\"## 更新内容\\n- 改进更新页\"}}",
            "a".repeat(64)
        );
        let info = check_update_sources(
            "4.1.6".into(),
            "https://test.invalid",
            "owner/repo",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest.json" => Ok(with_notes.clone()),
                other => Err(format!("unexpected url: {other}")),
            },
        )
        .unwrap();
        assert!(info.notes.contains("改进更新页"));
        assert_eq!(
            info.release_url.as_deref(),
            Some("https://github.com/owner/repo/releases/tag/v4.2.0")
        );

        let without_notes = format!(
            r#"{{"version":"4.2.0","file":"v2/EfootballBot-4.2.0.exe","size":1234,"sha256":"{}"}}"#,
            "b".repeat(64)
        );
        let mut enriched = check_update_sources(
            "4.1.6".into(),
            "https://test.invalid",
            "owner/repo",
            false,
            (false, 0),
            |url, _| match url {
                "https://test.invalid/v2/latest.json" => Ok(without_notes.clone()),
                other => Err(format!("unexpected url: {other}")),
            },
        )
        .unwrap();
        enrich_r2_release_notes(&mut enriched, "owner/repo", |url, _| match url {
            "https://api.github.com/repos/owner/repo/releases/tags/v4.2.0" => {
                Ok("{\"body\":\"### 修复\\n- 维护守卫联动\"}".into())
            }
            other => Err(format!("unexpected url: {other}")),
        });
        assert!(enriched.notes.contains("维护守卫联动"));
    }

    #[test]
    fn update_base_rejects_authority_confusion() {
        for url in [
            "http://localhost:80@example.com/v2",
            "http://127.0.0.1:80@example.com/v2",
            "http://[::1]:80@example.com/v2",
            "https://user:secret@example.com/v2",
            "https://",
            "http://localhost:bogus/v2",
        ] {
            assert!(!is_allowed_update_base(url), "unexpected allowed update base: {url}");
        }
        for url in ["https://example.com/v2", "http://localhost:8080/v2", "http://127.0.0.1:8080", "http://[::1]:8080"] {
            assert!(is_allowed_update_base(url), "unexpected rejected update base: {url}");
        }
    }

    #[test]
    fn update_base_rejects_non_loopback_http_and_zip_cap_rejects_oversized_entry() {
        assert!(is_allowed_update_base("https://example.com/v2"));
        assert!(is_allowed_update_base("http://127.0.0.1:8080/v2"));
        assert!(is_allowed_update_base("http://localhost:9000"));
        assert!(is_allowed_update_base("http://[::1]:9000"));
        assert!(!is_allowed_update_base("http://attacker.example/v2"));
        assert!(!is_allowed_update_base("ftp://example.com/v2"));

        let dir = std::env::temp_dir().join(format!("v2-upd-zipcap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("small.zip");
        let out_dir = dir.join("out");
        {
            use std::io::Write;
            let file = fs::File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("payload.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&vec![0u8; 2048]).unwrap();
            writer.finish().unwrap();
        }
        let err = extract_update_zip_capped(&zip_path, &out_dir, 512).unwrap_err();
        assert!(err.contains("上限"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn r2_update_with_release_url_is_allowed_to_apply() {
        let sha = "a".repeat(64);
        let r2_info = UpdateInfo {
            available: true,
            can_install: true,
            release_url: Some("https://github.com/owner/repo/releases/tag/v4.2.5".into()),
            current_version: "4.2.1".into(),
            latest_version: "4.2.5".into(),
            is_prerelease: false,
            channel: "v2".into(),
            notes: "notes".into(),
            source: "R2（v2 清单）".into(),
            download_url: "https://example.invalid/v2/EfootballBot-4.2.5.exe".into(),
            size: Some(1234),
            expected_sha256: Some(sha.clone()),
            accelerated: false,
            accelerated_domains: 0,
        };
        assert_eq!(validate_apply_target(&r2_info).unwrap(), sha);

        let gh_fallback = UpdateInfo {
            can_install: false,
            source: "GitHub Releases（v2 兜底）".into(),
            download_url: String::new(),
            expected_sha256: None,
            ..r2_info
        };
        let err = validate_apply_target(&gh_fallback).unwrap_err();
        assert!(err.contains("GitHub 兜底通道"));
    }
}
