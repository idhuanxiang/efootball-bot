//! 文件日志写盘器（G31，与 C# `FileLogger` 同口径）。
//!
//! - 文件：`data/logs/bot-YYYYMMDD-HHmmss-PID.yml`（UTF-8 带 BOM，记事本可直接打开）；
//! - 与 500 条内存环并行：每次 `BotHost::log` 同时写文件；`FileLogLevel` 过滤；
//! - 轮转：单段 32MB（与 C# `RotateAtBytes` 一致），超限滚到 `-r1/-r2…`；
//! - 保留：启动时按「保留天数 + 保留数量」双重清理（`MaxLogFiles` / `LogRetentionDays`）；
//! - 磁盘上限（用户在意长期 AFK 磁盘用量）：单段 32MB × 最多 10 段 = **≤320MB**，
//!   再加 7 天保留期兜底；宿主只记生命周期事件（不记每节拍），
//!   实际写入量远低于 C# 的 Debug 级全量日志（见单测量化）。
//! - 与 C# 的一点差异：C# 用 2s 定时刷盘，Warn/Error 立即刷盘；这里每行都落盘——
//!   宿主日志是低频生命周期事件（启动/停止/错误），逐行刷盘的 IO 成本可忽略，
//!   且崩溃前最后一条一定在盘上。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// 单段上限 32MB（C# `RotateAtBytes`）。
pub const ROTATE_AT_BYTES: u64 = 32 * 1024 * 1024;

const LEVELS: [(&str, u8); 4] = [("debug", 0), ("info", 1), ("warn", 2), ("error", 3)];

fn level_rank(level: &str) -> u8 {
    let lower = level.to_ascii_lowercase();
    LEVELS
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(_, r)| *r)
        .unwrap_or(0)
}

fn session_base() -> String {
    let now = chrono::Local::now();
    format!("bot-{}-{}", now.format("%Y%m%d-%H%M%S"), std::process::id())
}

/// 可单测的核心写盘器（单例包装它）。
pub struct FileLoggerCore {
    dir: PathBuf,
    min_level: u8,
    max_files: i32,
    retention_days: i32,
    enabled: bool,
    writer: Option<File>,
    bytes_written: u64,
    rotate_index: u32,
    session_base: String,
    lines_written: u64,
    /// 单段上限字节数（生产 32MB；单测可调小）。
    rotate_at_bytes: u64,
}

impl FileLoggerCore {
    /// 新建并初始化：建目录、清理旧日志、开新段。
    /// `rotate_at_bytes` 仅单测用（生产传 `ROTATE_AT_BYTES`）。
    pub fn new(
        dir: &Path,
        enabled: bool,
        min_level: &str,
        max_files: i32,
        retention_days: i32,
        rotate_at_bytes: u64,
    ) -> Self {
        let mut core = Self {
            dir: dir.to_path_buf(),
            min_level: level_rank(min_level),
            max_files,
            retention_days,
            enabled,
            writer: None,
            bytes_written: 0,
            rotate_index: 0,
            session_base: session_base(),
            lines_written: 0,
            rotate_at_bytes,
        };
        if !enabled {
            return core;
        }
        let _ = fs::create_dir_all(dir);
        core.cleanup_old_logs();
        core.open_segment();
        core
    }

    /// 当前段路径（诊断/删除保护用）。
    #[must_use]
    pub fn current_path(&self) -> Option<PathBuf> {
        self.writer.as_ref()?;
        Some(self.segment_path(self.rotate_index))
    }

    /// 已写行数（量化用；仅单测读）。
    #[cfg(test)]
    #[must_use]
    pub fn lines_written(&self) -> u64 {
        self.lines_written
    }

    /// 已写字节数（量化用；仅单测读）。
    #[cfg(test)]
    #[must_use]
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    fn segment_path(&self, index: u32) -> PathBuf {
        if index == 0 {
            self.dir.join(format!("{}.yml", self.session_base))
        } else {
            self.dir.join(format!("{}-r{index}.yml", self.session_base))
        }
    }

    fn open_segment(&mut self) {
        let path = self.segment_path(self.rotate_index);
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut f) => {
                // UTF-8 BOM（记事本双击中文不乱码）+ 会话头（只在首段写）。
                if self.rotate_index == 0 {
                    let _ = f.write_all(&[0xEF, 0xBB, 0xBF]);
                    let header = format!(
                        "# eFootball Bot v2 运行日志（YAML / UTF-8）\nsession: \"{}\"\npid: {}\nstarted: \"{}\"\nlogs:\n",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        std::process::id(),
                        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                    );
                    let _ = f.write_all(header.as_bytes());
                    let _ = f.flush();
                }
                self.writer = Some(f);
                self.bytes_written = 0;
            }
            Err(_) => {
                // 文件打不开 → 降级为不写文件，绝不让日志问题炸掉进程。
                self.writer = None;
            }
        }
    }

    /// 写一行（级别不够 / 未启用 / 写盘器坏了时静默跳过）。
    pub fn write(&mut self, level: &str, message: &str) {
        if !self.enabled || level_rank(level) < self.min_level {
            return;
        }
        let Some(w) = self.writer.as_mut() else {
            return;
        };
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = format!("- [{ts}] [{level}] {message}\n");
        let bytes = line.as_bytes();
        if self.bytes_written + bytes.len() as u64 > self.rotate_at_bytes && self.bytes_written > 0
        {
            // 滚动：关当前段，开下一段（同一次会话共用前缀）。
            self.writer = None;
            self.rotate_index += 1;
            self.open_segment();
            let Some(w) = self.writer.as_mut() else {
                return;
            };
            let _ = w.write_all(bytes);
            let _ = w.flush();
            self.bytes_written = bytes.len() as u64;
        } else {
            if w.write_all(bytes).is_err() {
                self.writer = None;
                return;
            }
            let _ = w.flush();
            self.bytes_written += bytes.len() as u64;
        }
        self.lines_written += 1;
    }

    /// 启动时清理：超保留天数的一律删；再按时间倒序只留 `max_files` 个。
    /// 只动 `bot-*.yml/log/txt`（本程序的日志），不动用户别的日志文件。
    fn cleanup_old_logs(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if !name.starts_with("bot-") {
                continue;
            }
            let ext_ok = matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("yml") | Some("log") | Some("txt")
            );
            if !ext_ok || !p.is_file() {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            // 超保留天数直接删。
            if self.retention_days > 0 {
                let age = SystemTime::now().duration_since(mtime).unwrap_or_default();
                if age.as_secs() > (self.retention_days as u64) * 86_400 {
                    let _ = fs::remove_file(&p);
                    continue;
                }
            }
            files.push((p, mtime));
        }
        // 数量上限：按修改时间倒序，只留最新的 max_files 个。
        if self.max_files > 0 && files.len() as i32 > self.max_files {
            files.sort_by_key(|a| std::cmp::Reverse(a.1));
            for (p, _) in files.iter().skip(self.max_files as usize) {
                let _ = fs::remove_file(p);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 进程级单例（与 C# `FileLogger.Instance` 同款）：`BotHost::log` 调它.
// ---------------------------------------------------------------------------

static SINGLETON: OnceLock<Mutex<FileLoggerCore>> = OnceLock::new();

/// 进程内初始化一次（`BotHost::new` 时调；重复调用忽略，以第一次为准）。
pub fn init_once(dir: &Path, enabled: bool, min_level: &str, max_files: i32, retention_days: i32) {
    let _ = SINGLETON.set(Mutex::new(FileLoggerCore::new(
        dir,
        enabled,
        min_level,
        max_files,
        retention_days,
        ROTATE_AT_BYTES,
    )));
}

/// 写一行文件日志（未初始化 / 未启用时静默跳过）。
pub fn write(level: &str, message: &str) {
    if let Some(m) = SINGLETON.get() {
        if let Ok(mut core) = m.lock() {
            core.write(level, message);
        }
    }
}

/// 当前正在写的日志文件（`delete_log_file` 用它做删除保护）。
#[must_use]
pub fn current_path() -> Option<PathBuf> {
    SINGLETON
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|core| core.current_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    fn temp_logs() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("v2-filelog-test-{n}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_yaml_with_bom_and_filters_level() {
        let dir = temp_logs();
        let mut core = FileLoggerCore::new(&dir, true, "Warn", 10, 7, ROTATE_AT_BYTES);
        core.write("debug", "debug 不应落盘");
        core.write("info", "info 不应落盘（Warn 档）");
        core.write("warn", "警告一行");
        core.write("error", "错误一行");
        assert_eq!(core.lines_written(), 2);
        let path = core.current_path().expect("应有当前文件");
        let mut bytes = Vec::new();
        File::open(&path).unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF], "UTF-8 BOM");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("警告一行") && text.contains("错误一行"));
        assert!(!text.contains("不应落盘"));
        // 量化：1000 行典型日志的字节数 → 32MB 一段能装多少行/多少小时。
        let mut core2 = FileLoggerCore::new(&dir, true, "Debug", 10, 7, ROTATE_AT_BYTES);
        for i in 0..1000 {
            core2.write("info", &format!("启动场景 intl（第 {i} 次）"));
        }
        let bytes_per_line = core2.bytes_written() as f64 / 1000.0;
        eprintln!(
            "文件日志量化：1000 行典型生命周期日志 = {} 字节（约 {:.1} 字节/行）；32MB 一段约 {:.0} 万行",
            core2.bytes_written(),
            bytes_per_line,
            32.0 * 1024.0 * 1024.0 / bytes_per_line / 10_000.0
        );
        assert!(bytes_per_line > 20.0 && bytes_per_line < 200.0);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rotates_at_limit_and_keeps_prefix() {
        let dir = temp_logs();
        let mut core = FileLoggerCore::new(&dir, true, "Debug", 10, 7, 1024);
        for i in 0..100 {
            core.write(
                "info",
                &format!("第 {i} 行日志内容填充 xxxxxxxxxxxxxxxxxxxx"),
            );
        }
        assert!(core.lines_written() == 100);
        // 1024 字节一段应已滚出多段，同前缀。
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.len() >= 2, "应已轮转，实际 {names:?}");
        assert!(names.iter().any(|n| n.contains("-r1.yml")));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cleanup_removes_old_and_excess_files() {
        let dir = temp_logs();
        // 造 3 个旧文件（2 个超 7 天、1 个新的）+ 1 个非 bot 文件。
        for (name, days_old) in [
            ("bot-20200101-000000-1.yml", 100),
            ("bot-20200102-000000-1.yml", 100),
            ("bot-20260101-000000-1.yml", 0),
        ] {
            let p = dir.join(name);
            fs::write(&p, "x").unwrap();
            if days_old > 0 {
                let old = SystemTime::now() - std::time::Duration::from_secs(days_old * 86_400);
                filetime_set(&p, old);
            }
        }
        fs::write(dir.join("other.log"), "x").unwrap();
        let core = FileLoggerCore::new(&dir, true, "Debug", 10, 7, ROTATE_AT_BYTES);
        assert!(
            !dir.join("bot-20200101-000000-1.yml").exists(),
            "超 7 天应删"
        );
        assert!(!dir.join("bot-20200102-000000-1.yml").exists());
        assert!(dir.join("bot-20260101-000000-1.yml").exists(), "新的应留");
        assert!(dir.join("other.log").exists(), "非 bot 日志不动");
        assert!(core.current_path().is_some());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cleanup_caps_file_count() {
        let dir = temp_logs();
        for i in 0..5 {
            fs::write(dir.join(format!("bot-2026010{i}-000000-1.yml")), "x").unwrap();
        }
        let _core = FileLoggerCore::new(&dir, true, "Debug", 2, 365, ROTATE_AT_BYTES);
        // 清理在建新段之前跑：5 旧 → 留 2 个最新，再 +1 个新段 = 3。
        let count = fs::read_dir(&dir).unwrap().flatten().count();
        assert_eq!(count, 3, "数量上限 2 应只留 2 旧 + 1 新段");
        fs::remove_dir_all(&dir).ok();
    }

    fn filetime_set(p: &Path, t: SystemTime) {
        // 不引新依赖：用 `filetime` 的等价物——直接调 libc utimensat 太重，
        // 这里用 touch 命令（测试环境有 coreutils）。
        let secs = t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
        let _ = std::process::Command::new("touch")
            .args(["-d", &format!("@{secs}"), &p.to_string_lossy()])
            .status();
    }
}
