use super::*;

// ---------------------------------------------------------------------------
// 反馈包 / 诊断包 / 日志文件
// ---------------------------------------------------------------------------

/// 报告目录：`data/reports/<stem>-<yyyymmdd-HHMMSS>/`。
pub(super) fn report_dir(host: &BotHost, stem: &str) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S-%f");
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let root = host.data_dir().join("reports");
    fs::create_dir_all(&root).map_err(|e| format!("创建报告目录失败：{e}"))?;
    let dir = root.join(format!("{stem}-{ts}-{sequence}"));
    fs::create_dir(&dir).map_err(|e| format!("创建报告目录失败：{e}"))?;
    Ok(dir)
}

/// 反馈/诊断 ZIP 原始成员总字节上限（12 MiB）：核心成员一致，超限仅跳过额外旧日志。
pub(super) const MAX_FEEDBACK_ZIP_BYTES: u64 = 12 * 1024 * 1024;

/// 将报告文件流式写入 ZIP，返回归档的文件数。
pub(super) fn zip_files(files: &[PathBuf], out: &Path) -> Result<usize, String> {
    zip_files_with_limit(files, out, MAX_FEEDBACK_ZIP_BYTES)
}

fn zip_files_with_limit(files: &[PathBuf], out: &Path, max_raw_bytes: u64) -> Result<usize, String> {
    if files.is_empty() {
        return Err("没有可打包的文件".to_string());
    }
    let output = fs::File::create_new(out).map_err(|e| format!("创建诊断 ZIP 失败：{e}"))?;
    let result = (|| -> Result<usize, String> {
        let mut archive = zip::ZipWriter::new(output);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        // The report's core files (including screenshot names referenced by
        // evidence.json and timeline.json) are a consistent set. Only the
        // separately exported file-log tails are optional; never silently
        // produce a success report whose referenced files are missing.
        let optional_log = |p: &Path| p.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("logs_"));
        let mut ordered: Vec<&PathBuf> = files.iter().collect();
        ordered.sort_by_key(|p| (optional_log(p), p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))));
        let mut added = 0usize;
        let mut total_raw = 0u64;
        for path in ordered {
            let name = path.file_name().ok_or("诊断文件缺少文件名")?.to_string_lossy();
            let size = path.metadata().map_err(|e| format!("读取 {name} 大小失败：{e}"))?.len();
            if total_raw.saturating_add(size) > max_raw_bytes {
                if optional_log(path) { continue; }
                return Err("诊断核心文件超出体积上限，未生成不完整反馈包。可尝试仅生成文字报告。".into());
            }
            let mut file = fs::File::open(path).map_err(|e| format!("读取 {name} 失败：{e}"))?;
            archive.start_file(name.as_ref(), options).map_err(|e| e.to_string())?;
            // Bound the read even if a staging file changes after metadata.
            let copied = std::io::copy(&mut std::io::Read::take(&mut file, size), &mut archive)
                .map_err(|e| e.to_string())?;
            if copied != size { return Err(format!("诊断文件 {name} 在打包时发生变化")); }
            total_raw += copied;
            added += 1;
        }
        archive.finish().map_err(|e| e.to_string())?;
        Ok(added)
    })();
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

#[cfg(test)]
mod archive_budget_tests {
    use super::*;

    #[test]
    fn archive_does_not_silently_discard_advertised_evidence() {
        let dir = std::env::temp_dir().join(format!("feedback-budget-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let evidence = dir.join("evidence.json");
        let image = dir.join("screenshot.png");
        let extra = dir.join("logs_runtime.log");
        let archive = dir.join("report.zip");
        fs::write(&evidence, b"meta").unwrap();
        fs::write(&image, b"image").unwrap();
        fs::write(&extra, b"log").unwrap();
        let files = [extra, image, evidence];
        // One optional log tail cannot displace the image named in evidence.
        assert_eq!(zip_files_with_limit(&files, &archive, 9).unwrap(), 2);
        let mut zipped = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        assert!(zipped.by_name("evidence.json").is_ok());
        assert!(zipped.by_name("screenshot.png").is_ok());
        assert!(zipped.by_name("logs_runtime.log").is_err());
        drop(zipped);
        let exact = fs::read(&archive).unwrap();
        assert!(zip_files_with_limit(&files, &archive, 8).is_err());
        assert_eq!(fs::read(&archive).unwrap(), exact); // existing ZIP is untouched
        let rejected = dir.join("rejected.zip");
        assert!(zip_files_with_limit(&files, &rejected, 8).is_err());
        assert!(!rejected.exists()); // no dangling partial archive
        fs::remove_dir_all(dir).unwrap();
    }
}

/// 写一份文本报告文件（失败返回 Err）。
pub(super) fn write_text(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("写 {} 失败：{e}", path.display()))
}

/// 环境信息（诊断包用）：系统、版本、时间。
pub(super) fn env_info() -> String {
    format!(
        "efootball-bot v2 {}\nOS: {}\n时间: {}\n",
        current_version(),
        std::env::consts::OS,
        chrono::Local::now().to_rfc3339()
    )
}


pub(super) fn manual_stop_report_inner(host: &BotHost, note: Option<String>, include_screenshot: bool) -> Result<ManualStopReport, String> {
    let mut snapshot = feedback::Snapshot::capture(host);
    host.stop();
    let dir = report_dir(host, "manual-stop")?;
    struct ReportStage(PathBuf);
    impl Drop for ReportStage {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _stage = ReportStage(dir.clone());
    let redactor = diagnostics::Redactor::new(&host.config_json());
    let mut files: Vec<PathBuf> = Vec::new();
    let screenshot_count = snapshot.attach_images(&dir, &redactor, &mut files, include_screenshot)?;
    let has_screenshot = screenshot_count > 0;
    let summary = snapshot.write(&dir, &redactor, &mut files, "手动停止前", has_screenshot, note.as_deref())?;
    let note_path = dir.join("note.txt");
    write_text(&note_path, &redactor.text(note.as_deref().unwrap_or("（无备注）")))?;
    files.push(note_path);
    let env_path = dir.join("env.txt");
    write_text(&env_path, &env_info())?;
    files.push(env_path);
    let zip_path = dir.with_extension("zip");
    zip_files(&files, &zip_path)?;
    let message = if has_screenshot {
        format!("已停止并生成反馈包，附 {screenshot_count} 张游戏预览图。")
    } else if !include_screenshot {
        "已停止并生成反馈包（未选择附图）".to_string()
    } else {
        "已停止并生成反馈包；没有可用的预览截图".to_string()
    };
    Ok(ManualStopReport {
        summary,
        shot_path: String::new(),
        has_screenshot,
        zip_path: zip_path.to_string_lossy().into_owned(),
        message,
    })
}


pub(crate) fn generate_diag_report_inner(host: &BotHost, note: Option<String>) -> Result<DiagReport, String> {
    generate_local_report(host, note, false)
}

pub(super) fn generate_local_report(host: &BotHost, note: Option<String>, include: bool) -> Result<DiagReport, String> {
    let dir = report_dir(host, "diag")?;
    let zip_path = dir.with_extension("zip");
    let result = write_diag_report(host, note, &dir, &zip_path, include);
    let _ = fs::remove_dir_all(&dir);
    // zip_files exclusively creates and cleans its own output. A collision
    // must never delete a pre-existing feedback package.
    result
}

pub(super) fn write_diag_report(
    host: &BotHost,
    note: Option<String>,
    dir: &Path,
    zip_path: &Path,
    include: bool,
) -> Result<DiagReport, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let config = host.config_json();
    let redactor = diagnostics::Redactor::new(&config);
    let mut snapshot = feedback::Snapshot::capture(host);
    let screenshot_count = snapshot.attach_images(dir, &redactor, &mut files, include)?;
    let summary = snapshot.write(dir, &redactor, &mut files, "普通诊断", screenshot_count > 0, note.as_deref())?;
    let env_path = dir.join("env.txt");
    let mut env = env_info();
    if let Some(n) = note.as_deref() {
        env.push_str(&format!("备注: {n}\n"));
    }
    env.push_str(&diagnostics::windows_summary());
    write_text(&env_path, &redactor.text(&env))?;
    files.push(env_path);

    let cfg_path = dir.join("config.json");
    let config = serde_json::to_string_pretty(&redactor.config(config))
        .map_err(|err| format!("序列化诊断配置失败：{err}"))?;
    write_text(&cfg_path, &config)?;
    files.push(cfg_path);
    // 只导出近期应用日志的有限尾部，不复制统计、服务器表、其他日志或转储。
    let (recent_logs, skipped_logs) =
        diagnostics::export_recent_logs_with_skipped(&host.logs_dir(), dir, &redactor);
    if !skipped_logs.is_empty() {
        let skipped_path = dir.join("logs_skipped.txt");
        if write_text(&skipped_path, &format!("已跳过日志:\n{}\n", skipped_logs.join("\n"))).is_ok() {
            files.push(skipped_path);
        }
    }
    files.extend(recent_logs);
    let count = zip_files(&files, zip_path)?;
    Ok(DiagReport {
        summary,
        zip_path: zip_path.to_string_lossy().into_owned(),
        file_count: count,
        screenshot_count,
        screenshot_requested: include,
    })
}

pub(super) fn write_navigation_report(
    history: &[v2_bot::engine::NavigationEvent],
    dir: &Path,
    redactor: &diagnostics::Redactor,
) -> Result<PathBuf, String> {
    let navigation = serde_json::to_value(history)
        .map_err(|err| format!("序列化导航记录失败：{err}"))?;
    let path = dir.join("navigation.json");
    let text = serde_json::to_string_pretty(&redactor.config(navigation))
        .map_err(|err| format!("序列化导航记录失败：{err}"))?;
    write_text(&path, &text)?;
    Ok(path)
}


/// 校验 `path` 在日志目录内（拒绝目录穿越），返回规范化后的绝对路径。
pub(super) fn resolve_log_path(host: &BotHost, path: &str) -> Result<PathBuf, String> {
    let logs_dir = host.logs_dir();
    let base = logs_dir
        .canonicalize()
        .map_err(|_| "日志目录不存在".to_string())?;
    let p = Path::new(path);
    let canon = p
        .canonicalize()
        .map_err(|_| format!("日志文件不存在：{path}"))?;
    if !canon.starts_with(&base) {
        return Err("拒绝访问日志目录外的文件".to_string());
    }
    if !canon.is_file() {
        return Err(format!("不是文件：{path}"));
    }
    Ok(canon)
}


/// 从文件尾部倒着读 `limit` 行，不把整份日志载进内存。
///
/// 之前是 `read_to_string` 全量读再切尾——单段上限 32MB，等于每次打开
/// 日志页都分配 32MB；开着日志页轮询时更明显（文件越大越慢）。
/// 现在按 64KB 块从尾部堆叠，够行数就停；读到文件头才从第一行开始，
/// 否则丢弃可能被截断的首行（UTF-8 多字节字符也不会有半个字上屏）。
pub(super) fn read_tail_lines(path: &Path, limit: usize) -> std::io::Result<Vec<String>> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let mut f = fs::File::open(path)?;
    if limit == 0 { return Ok(Vec::new()); }
    let mut pos = f.metadata()?.len();
    let mut chunks = Vec::new();
    let mut buffered = 0usize;
    let mut newlines = 0usize;
    // 多读一行：判断是否从中间截断时要用到行数。
    let want_newlines = limit.saturating_add(1);
    const CHUNK: u64 = 64 * 1024;
    // 单行超长（日志里有超长 JSON 行）时的兜底：最多读 8MB 尾部。
    const MAX_TAIL: usize = 8 * 1024 * 1024;
    while pos > 0 && buffered < MAX_TAIL && newlines < want_newlines {
        let read = CHUNK.min(pos).min((MAX_TAIL - buffered) as u64);
        pos -= read;
        f.seek(SeekFrom::Start(pos))?;
        let mut tmp = vec![0u8; read as usize];
        f.read_exact(&mut tmp)?;
        newlines += tmp.iter().filter(|b| **b == b'\n').count();
        buffered += tmp.len();
        // Count only newly read bytes; avoid copying and rescanning the
        // accumulated tail for every 64 KiB block when a line is very long.
        chunks.push(tmp);
    }
    let buf = if chunks.len() <= 1 {
        chunks.pop().unwrap_or_default()
    } else {
        let mut tail = Vec::with_capacity(buffered);
        for chunk in chunks.into_iter().rev() { tail.extend_from_slice(&chunk); }
        tail
    };
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    // 没读到文件头：首行可能是半行（含半个 UTF-8 字符），直接丢掉。
    if pos > 0 { lines.next(); }
    let mut result: Vec<_> = lines.rev().take(limit).map(str::to_string).collect();
    result.reverse();
    Ok(result)
}

#[cfg(test)]
mod tail_budget_tests {
    use super::*;

    #[test]
    fn tail_read_keeps_utf8_and_discards_truncated_oversized_first_line() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("feedback-tail-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut file = fs::File::create(&path).unwrap();
        // A long first line larger than the bounded tail; do not construct a
        // giant returned String just to discard it as a partial first line.
        let block = "缺".repeat(32 * 1024);
        for _ in 0..100 { file.write_all(block.as_bytes()).unwrap(); }
        file.write_all("\n上一行\r\n末行".as_bytes()).unwrap();
        drop(file);
        assert_eq!(read_tail_lines(&path, 5).unwrap(), ["上一行", "末行"]);
        assert_eq!(read_tail_lines(&path, 1).unwrap(), ["末行"]);
        assert!(read_tail_lines(&path, 0).unwrap().is_empty());
        fs::remove_file(path).unwrap();
    }
}
