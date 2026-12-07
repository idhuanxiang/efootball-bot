//! 更新检查与安装（从 `tools` 拆出，2026-12-05）。
//!
//! 这里是最容易出事的一段：清单解析、版本比较、下载、SHA-256 校验、
//! 差量补丁、换 exe 与回滚。单独成文件是为了让「更新为什么失败」能在
//! 一个文件里读完，而不是在 3500 行的命令集合里翻。
//!
//! 行为未变：全是搬运。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use v2_core::AppConfig;

use crate::bot_host::BotHost;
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

/// 更新源基址（C# `Updater` 同款优先级：环境变量 → 配置 → 内置常量）。
pub(super) fn update_base(cfg: &AppConfig) -> String {
    if let Ok(v) = std::env::var("EFOOTBALL_UPDATE_BASE") {
        if !v.trim().is_empty() {
            return v.trim().trim_end_matches('/').to_string();
        }
    }
    if !cfg.update.primary_base_url.trim().is_empty() {
        return cfg
            .update
            .primary_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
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

/// R2 清单解析（`latest.json` / `latest-pre.json`：`version` / `file` / `size` / `sha256`）。
pub(super) fn parse_r2_manifest(body: &str) -> Option<(String, String, Option<u64>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = v["version"]
        .as_str()?
        .trim()
        .trim_start_matches('v')
        .to_string();
    let file = v["file"].as_str().unwrap_or("").to_string();
    if version.is_empty() {
        return None;
    }
    let size = v["size"].as_u64();
    let sha256 = v["sha256"]
        .as_str()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    Some((version, file, size, sha256))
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

/// GitHub Releases 列表里挑 v2 线的最新一条（`tag_name` 以 `v2.` 开头；
/// 未勾选 pre-release 时跳过 `prerelease=true` 的条目）。
pub(super) fn pick_v2_release(
    releases: &serde_json::Value,
    include_prerelease: bool,
) -> Option<(String, String, String, bool)> {
    let list = releases.as_array()?;
    for r in list {
        let tag = r["tag_name"].as_str().unwrap_or("");
        if !tag.starts_with("v2.") {
            continue;
        }
        let prerelease = r["prerelease"].as_bool().unwrap_or(false);
        if prerelease && !include_prerelease {
            continue;
        }
        let version = tag.trim_start_matches('v').to_string();
        let notes = r["body"].as_str().unwrap_or("").to_string();
        let url = r["html_url"].as_str().unwrap_or("").to_string();
        return Some((version, notes, url, prerelease));
    }
    None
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
pub async fn startup_update_check(app: AppHandle) -> Result<StartupUpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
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
/// async + `spawn_blocking`：原来是同步命令，R2 与 GitHub 两次请求最长
/// 30s 全堵在 UI 线程上，更新页/GitHub 页的"检查中…"转个不停，连带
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

fn check_update_inner(host: &BotHost) -> Result<UpdateInfo, String> {
    let cfg = host.load_config();
    let current = current_version();
    let base = update_base(&cfg);
    let repo = update_repo(&cfg);
    // B7：加速状态以 `fastgithub_status`（hosts 标记段）为准，检查开始时
    // 取一次快照，随本次检查结果一起返回（三个返回点共用）。
    let (accelerated, accelerated_domains) = fastgithub_accelerated();
    // ① R2 主源：v2 清单（pre-release 勾选或当前本身是预发布版时读 latest-pre.json）。
    let want_pre = cfg.update.include_prerelease || current.contains('-');
    let manifest_name = if want_pre {
        "latest-pre.json"
    } else {
        "latest.json"
    };
    if let Ok(body) =
        crate::http_client::http_get(&format!("{base}/v2/{manifest_name}"), HTTP_TIMEOUT_SECS)
    {
        if let Some((latest, file, size, sha256)) = parse_r2_manifest(&body) {
            let available = compare_versions(&latest, &current) > 0;
            return Ok(UpdateInfo {
                available,
                can_install: can_install_r2_update(available, &file, sha256.as_deref()),
                release_url: None,
                current_version: current,
                latest_version: latest.clone(),
                notes: format!("v2 线最新版本 {latest}（{file}）"),
                is_prerelease: want_pre,
                channel: "v2".to_string(),
                source: "R2（v2 清单）".to_string(),
                download_url: if file.is_empty() {
                    String::new()
                } else {
                    format!("{base}/{file}")
                },
                size,
                expected_sha256: sha256,
                accelerated,
                accelerated_domains,
            });
        }
    }
    // ①-b 尚未发正式版时，R2 的 v2/latest.json 会 404；先探测 v2/latest-pre.json，
    // 避免直接打到未认证的 GitHub API 触发 HTTP 403 限流。
    if !want_pre {
        if let Ok(pre_body) =
            crate::http_client::http_get(&format!("{base}/v2/latest-pre.json"), HTTP_TIMEOUT_SECS)
        {
            if let Some((pre_ver, _, _, _)) = parse_r2_manifest(&pre_body) {
                return Ok(UpdateInfo {
                    available: false,
                    can_install: false,
                    release_url: None,
                    current_version: current,
                    latest_version: pre_ver.clone(),
                    notes: format!(
                        "v2 线目前仅有预发布版 {pre_ver}；开启上方「包含测试版（pre-release）」即可检查并更新"
                    ),
                    is_prerelease: true,
                    channel: "v2".to_string(),
                    source: "R2（v2 预发布清单）".to_string(),
                    download_url: String::new(),
                    size: None,
                    expected_sha256: None,
                    accelerated,
                    accelerated_domains,
                });
            }
        }
    }
    // ② GitHub 兜底：Releases 列表里找 v2.* tag。
    let list_body = crate::http_client::http_get(
        &format!("https://api.github.com/repos/{repo}/releases?per_page=20"),
        HTTP_TIMEOUT_SECS,
    )
    .map_err(|e| {
        if e.contains("403") {
            "GitHub API 触发频率限制（HTTP 403），请稍后再试或开启「包含测试版」走 R2 通道"
                .to_string()
        } else {
            format!("更新检查失败（R2 与 GitHub 均不可达）：{e}")
        }
    })?;
    let releases: serde_json::Value = serde_json::from_str(&list_body)
        .map_err(|e| format!("GitHub Releases 响应解析失败：{e}"))?;
    match pick_v2_release(&releases, want_pre) {
        Some((latest, notes, url, is_prerelease)) => {
            let available = compare_versions(&latest, &current) > 0;
            Ok(UpdateInfo {
                available,
                can_install: false,
                release_url: (!url.is_empty()).then_some(url),
                current_version: current,
                latest_version: latest,
                notes: notes.chars().take(2000).collect(),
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
            let notes = if !want_pre {
                if let Some((pre_ver, _, _, _)) = pick_v2_release(&releases, true) {
                    format!(
                        "v2 线目前仅有预发布版 {pre_ver}；勾选上方「包含测试版（pre-release）」即可检查并更新"
                    )
                } else {
                    "v2 线暂无发布（R2 的 v2 清单与 GitHub 的 v2 tag 均未找到；当前 2.0.0 是开发版，1.x 线的 1.2.x 不参与比较）"
                        .to_string()
                }
            } else {
                "v2 线暂无发布（R2 的 v2 清单与 GitHub 的 v2 tag 均未找到；当前 2.0.0 是开发版，1.x 线的 1.2.x 不参与比较）"
                    .to_string()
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

/// 解 zip 到目标目录（拒绝绝对路径与 `..` 穿越；只解 deflate/store）。
pub(super) fn extract_update_zip(zip_path: &Path, dest: &Path) -> Result<PathBuf, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("打开更新包失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("更新包不是有效的 zip：{e}"))?;
    fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败：{e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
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
            let mut f = fs::File::create(&out).map_err(|e| format!("解包写文件失败：{e}"))?;
            std::io::copy(&mut entry, &mut f).map_err(|e| format!("解包写文件失败：{e}"))?;
        }
    }
    find_extracted_exe(dest)
        .ok_or_else(|| "更新包里找不到 exe（根目录或下一级目录里应有 .exe）".to_string())
}

/// 原子换 exe：当前 exe 改名 `.old`（运行中 exe 只改名不删除），新 exe
/// 移入原位；移入失败把 `.old` 改回来。返回 `.old` 备份路径。
fn swap_exe(new_exe: &Path) -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    swap_exe_at(new_exe, &current)
}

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
        let _ = fs::remove_file(&old);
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
/// 从同一发布源取 `patch-<当前版本>-to-<新版本>.bin`（两种发布约定都试：
/// ① 与 exe 同目录的独立资产 `<dir>/patch-xxx.bin`；
/// ② R2 桶目录 `<dir>/patches/patch-xxx.bin`），对当前 exe 应用补丁，
/// 产出的文件必须与整包 SHA256 完全一致才返回。
///
/// 返回 `None` 表示「没有差量可用」——没配 SHA256、下载地址不是 exe、
/// 没有补丁、补丁下载/应用/校验任一失败。调用方在这种情况直接走整包，
/// 用户无感。差量只加速，不承担正确性。
/// 主源 R2 明确返回 404 时直接回落整包，不再遍历其余候选白耗时间。
fn try_delta(
    info: &UpdateInfo,
    data_dir: &Path,
    tmp_dir: &Path,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Option<PathBuf> {
    let expected_sha256 = info.expected_sha256.clone().filter(|s| !s.is_empty())?;
    let from = current_version();
    let to = info.latest_version.trim_start_matches('v').trim();
    if from.is_empty() || to.is_empty() || from == to {
        return None;
    }
    if !info.download_url.to_lowercase().ends_with(".exe") {
        return None;
    }
    let slash = info.download_url.rfind('/')?;
    let dir = &info.download_url[..=slash];
    let patch_name = format!("patch-{from}-to-{to}.bin");
    let urls = [
        format!("{dir}{patch_name}"),
        format!("{dir}patches/{patch_name}"),
    ];
    let patch_path = tmp_dir.join(&patch_name);
    let mut downloaded = false;
    for url in &urls {
        emit("差量下载中", 0, info.size);
        match crate::http_client::http_download(url, &patch_path, 60, |d, total| {
            emit("差量下载中", d, total.or(info.size));
        }) {
            Ok(()) => {
                downloaded = true;
                break;
            }
            Err(e) => {
                // 主源 R2 明确 404 = 本次跨版本跳升未生成差量包，直接回落整包。
                if url.contains(".r2.dev") && e.contains("HTTP 404") {
                    append_update_log(
                        data_dir,
                        &format!("主源无此版本差量补丁（{patch_name} 404），直接走整包下载"),
                    );
                    let _ = fs::remove_file(&patch_path);
                    return None;
                }
                append_update_log(data_dir, &format!("差量候选 {url} 取不到：{e}"));
            }
        }
    }
    if !downloaded {
        append_update_log(
            data_dir,
            &format!("未取到差量补丁（{patch_name}），改走整包下载"),
        );
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let patch_size = fs::metadata(&patch_path).map(|m| m.len()).unwrap_or(0);
    if patch_size == 0 {
        append_update_log(data_dir, "差量补丁为空，改走整包下载");
        let _ = fs::remove_file(&patch_path);
        return None;
    }
    let exe_path = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            append_update_log(data_dir, &format!("取当前程序路径失败，差量不可用：{e}"));
            return None;
        }
    };
    let out_exe = tmp_dir.join("delta_new.exe");
    emit("打补丁中", 0, info.size);
    let started = std::time::Instant::now();
    if let Err(e) = crate::delta_patch::apply(&exe_path, &patch_path, &out_exe) {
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

fn apply_update_inner(host: &BotHost, app: &AppHandle) -> Result<String, String> {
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
    if !info.available {
        return Err("当前已是最新版本，无需更新".to_string());
    }
    if info.release_url.is_some() {
        return Err(
            "GitHub 兜底通道只提供发布页链接，没有可下载的文件包；更新需要 R2 清单提供文件 + SHA256"
                .to_string(),
        );
    }
    if !info.can_install {
        return Err("没有可安装的更新包：R2 清单必须提供支持的文件格式和有效 SHA256".to_string());
    }
    let Some(expected_sha256) = info.expected_sha256.clone() else {
        return Err("清单缺 SHA256：宁可拒绝更新，不可装来源不明的包".to_string());
    };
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
    append_update_log(&data_dir, &format!("开始更新到 {version}（{guid}）"));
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
    emit("下载中", 0, info.size);
    // ①' 差量优先（C# `UpdateApplier.TryDeltaAsync` 同款）：从同一发布源取
    // `patch-<当前版本>-to-<新版本>.bin`，打到当前 exe 上；产物必须与整包
    // SHA256 完全一致才算数，任何失败都静默回落整包下载（用户无感）。
    // 差量只加速，不承担正确性。
    let new_exe = match try_delta(&info, &data_dir, &tmp_dir, &emit) {
        Some(delta_exe) => {
            append_update_log(&data_dir, "已用差量补丁生成新版本（本次未下载整包）");
            delta_exe
        }
        None => {
            let download_result = crate::http_client::http_download(
                &info.download_url,
                &tmp_file,
                300,
                |downloaded, total| emit("下载中", downloaded, total.or(info.size)),
            );
            if let Err(e) = download_result {
                let _ = fs::remove_dir_all(&tmp_dir);
                append_update_log(&data_dir, &format!("下载失败：{e}"));
                return Err(e);
            }
            // 大小校验（清单给了 size 才验）。
            if let Some(expected_size) = info.size {
                let actual = fs::metadata(&tmp_file).map(|m| m.len()).unwrap_or(u64::MAX);
                if actual != expected_size {
                    let _ = fs::remove_dir_all(&tmp_dir);
                    let msg = format!(
                        "下载文件大小不符（期望 {expected_size} 字节，实际 {actual} 字节）"
                    );
                    append_update_log(&data_dir, &msg);
                    return Err(msg);
                }
            }
            emit("校验中", 0, info.size);
            let actual_sha256 = sha256_file(&tmp_file)?;
            if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
                let _ = fs::remove_dir_all(&tmp_dir);
                let msg = "SHA256 校验失败：下载文件与清单不一致，拒绝安装".to_string();
                append_update_log(&data_dir, &msg);
                return Err(msg);
            }
            append_update_log(&data_dir, "下载 + SHA256 校验通过");
            // .exe 直接换；.zip 解包后取 exe；其它后缀拒绝。
            let lower = file_name.to_lowercase();
            if lower.ends_with(".zip") {
                emit("安装中", 0, info.size);
                let dest = tmp_dir.join("extracted");
                extract_update_zip(&tmp_file, &dest)?
            } else if lower.ends_with(".exe") {
                tmp_file.clone()
            } else {
                let _ = fs::remove_dir_all(&tmp_dir);
                return Err(format!(
                    "不支持的更新文件格式：{file_name}（只支持 .exe 与 .zip）"
                ));
            }
        }
    };
    emit("安装中", 0, info.size);
    let old = swap_exe(&new_exe)?;
    append_update_log(
        &data_dir,
        &format!("已换 exe（旧版备份 {}），启动新实例", old.display()),
    );
    let _ = fs::remove_dir_all(&tmp_dir);
    // 新实例带 --updated 启动（10 秒后删 .old 备份，见 main.rs）；
    // 当前进程退出。子进程不继承控制台窗口。
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    let mut cmd = Command::new(&current);
    cmd.arg("--updated");
    v2_core::hide_console_window(&mut cmd);
    if let Err(e) = cmd.spawn() {
        let message = match fs::rename(&old, &current) {
            Ok(()) => format!("启动新版本失败，已恢复旧版：{e}"),
            Err(rollback) => format!(
                "启动新版本失败（{e}），恢复旧版失败（{rollback}）。旧版备份在 {}",
                old.display()
            ),
        };
        append_update_log(&data_dir, &message);
        return Err(message);
    }
    emit("重启中", 0, info.size);
    append_update_log(&data_dir, "新实例已启动，当前进程退出");
    host.shutdown();
    std::process::exit(0)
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
}
