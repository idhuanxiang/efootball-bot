use super::*;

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
pub(super) const R2_DEFAULT_BASE: &str = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev";
/// GitHub 仓库（配置 `Update.Repository` 为空时的默认值）。
pub(super) const DEFAULT_REPO: &str = "idhuanxiang/efootball-bot";

pub(super) fn is_allowed_update_base(url: &str) -> bool {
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
pub(in crate::tools) fn update_base(cfg: &AppConfig) -> String {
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

pub(in crate::tools) fn update_repo(cfg: &AppConfig) -> String {
    if cfg.update.repository.trim().is_empty() {
        DEFAULT_REPO.to_string()
    } else {
        cfg.update.repository.trim().to_string()
    }
}

pub(super) type R2Manifest = (String, String, Option<u64>, Option<String>, Option<String>);

/// R2 清单解析（`latest.json` / `latest-pre.json`：`version` / `file` / `size` / `sha256` / 可选 `notes`）。
pub(in crate::tools) fn parse_r2_manifest(body: &str) -> Option<R2Manifest> {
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
pub(super) fn can_install_r2_update(available: bool, file: &str, sha256: Option<&str>) -> bool {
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
pub(super) fn published_v2_version(raw: &str) -> Option<(&str, bool)> {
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
pub(in crate::tools) fn pick_v2_release(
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

pub(super) fn startup_update_check_inner(host: &BotHost) -> Result<StartupUpdateCheck, String> {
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

pub(super) fn startup_update_result(info: UpdateInfo, auto_download_install: bool) -> StartupUpdateCheck {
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
pub(super) fn fastgithub_accelerated() -> (bool, usize) {
    let st = crate::fastgithub::status();
    (!st.is_empty(), st.len())
}

pub(super) fn enrich_r2_release_notes(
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

pub(super) fn check_update_inner(host: &BotHost) -> Result<UpdateInfo, String> {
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

pub(super) fn update_notes(current: &str, latest: &str, notes: String) -> String {
    if current.trim_start_matches('v').starts_with("3.") && latest.trim_start_matches('v').starts_with("2.") {
        return format!("当前为 3.x，已阻止自动降级。若需迁移至 2.x，请先退出程序并备份整个数据目录，另行安装后逐项核对设置，保留原版和备份以便恢复。\n{notes}");
    }
    notes
}

pub(super) fn check_update_sources(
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

