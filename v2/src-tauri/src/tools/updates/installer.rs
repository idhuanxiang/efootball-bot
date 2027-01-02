use super::*;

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

pub(super) fn append_update_log(data_dir: &Path, line: &str) {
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
pub(super) fn find_extracted_exe(dir: &Path) -> Option<PathBuf> {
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
pub(super) fn pick_exe_in_dir(dir: &Path, current_name: Option<&str>) -> Option<PathBuf> {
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

pub(super) const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;

/// 解 zip 到目标目录（拒绝绝对路径与 `..` 穿越；限制累计解压体积防 zip bomb）。
pub(in crate::tools) fn extract_update_zip(zip_path: &Path, dest: &Path) -> Result<PathBuf, String> {
    extract_update_zip_capped(zip_path, dest, MAX_EXTRACT_BYTES)
}

pub(super) fn extract_update_zip_capped(zip_path: &Path, dest: &Path, max_bytes: u64) -> Result<PathBuf, String> {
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
pub(super) fn swap_exe_at(new_exe: &Path, current: &Path) -> Result<PathBuf, String> {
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


pub(super) fn validate_apply_target(info: &UpdateInfo) -> Result<String, String> {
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

pub(super) fn apply_update_inner(host: &BotHost, app: &AppHandle) -> Result<String, String> {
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

pub(super) fn prepare_verified_update(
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

pub(super) enum LaunchFailure {
    Stopped(std::io::Error),
    // If the OS could not confirm termination, never rename a running image.
    Unconfirmed(std::io::Error),
}

pub(super) fn watch_update_candidate(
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

pub(super) fn install_and_launch_update(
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

