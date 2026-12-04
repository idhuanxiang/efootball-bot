//! 文件日志写盘器（G31，与 C# `FileLogger` 同口径）。
//!
//! - 文件：`data/logs/bot-YYYYMMDD-HHmmss-PID.yml`（UTF-8 带 BOM，记事本可直接打开）；
//! - 与 500 条内存环并行：`HostState::push_log` 是唯一写入口，
//!   每次进环的同时写文件（`BotHost::log` 不再另写，避免双写）；
//! - 轮转：单段 32MB（与 C# `RotateAtBytes` 一致），超限滚到 `-r1/-r2…`；
//! - 保留：启动时按「保留天数 + 保留数量」双重清理（`MaxLogFiles` / `LogRetentionDays`）；
//! - 磁盘上限（用户在意长期 AFK 磁盘用量）：单段 32MB × 最多 10 段 = **≤320MB**，
//!   再加 7 天保留期兜底；宿主只记生命周期事件（不记每节拍），
//!   实际写入量远低于 C# 的 Debug 级全量日志（见单测量化）。
//! - 刷盘分级：warn/error 行与会话开始/结束行 fsync，普通行只 flush
//!   （进程崩溃不丢，断电可能丢最后几秒——与 C# 的 2s 定时刷盘不同，
//!   v2 日志量小两个数量级，逐行 flush 更简单且崩溃丢得更少）；
//! - 异步落盘：`write()` 只入队不做 IO，由 `v2-filelog` 写盘线程串行写盘
//!   （之前同步写，`push_log_full` 在 `state` 锁内调它，warn/error 行的
//!   fsync 会把 1s 轮询的 `bot_status` 一并卡住）；会话开始/结束行走
//!   `write_sync()`，等写盘线程回执后才返回，取证锚点不会丢。
//! - 会话锚点：会话开始/结束行（`SESSION_START_MARKER` / `SESSION_END_MARKER`）
//!   是“挂着挂着自己停了”的取证锚点；`detect_abnormal_exit` 在启动时
//!   扫描上一个会话是否缺终态行。
//! - 与 C# 的一点差异：C# 用 2s 定时刷盘，Warn/Error 立即刷盘；这里写盘线程
//!   逐行刷盘——宿主日志是低频生命周期事件（启动/停止/错误），逐行刷盘的
//!   IO 成本可忽略，且崩溃前最后一条一定在盘上。

use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// 单段上限 32MB（C# `RotateAtBytes`）。
pub const ROTATE_AT_BYTES: u64 = 32 * 1024 * 1024;

/// 会话开始行的标记（宿主 `start_inner` 写，`detect_abnormal_exit` 认）。
pub const SESSION_START_MARKER: &str = "=== 会话开始";
/// 会话结束行的标记（`finish_worker` / `BotHost::drop` 写）。
pub const SESSION_END_MARKER: &str = "=== 会话结束";

/// 本程序版本（`src-tauri` 的 `Cargo.toml`，写进会话头与会话开始行）。
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const LEVELS: [(&str, u8); 4] = [("debug", 0), ("info", 1), ("warn", 2), ("error", 3)];

fn level_rank(level: &str) -> u8 {
    let lower = level.to_ascii_lowercase();
    LEVELS
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(_, r)| *r)
        .unwrap_or(0)
}

/// 最小 YAML 转义（抄 C# `EscapeYamlScalar` 的策略，不自己发明）：
/// 换行/回车先压成空格（日志是行结构，换行必须消灭）；含前导/尾随空格、
/// `": "` / `" #"` / 引号 / 反斜杠 / 控制字符、或以 YAML 指示符开头时，
/// 用双引号包裹并转义内部双引号与反斜杠。
fn escape_yaml_scalar(message: &str) -> Cow<'_, str> {
    let flat: Cow<'_, str> = if message.contains(['\n', '\r']) {
        Cow::Owned(
            message
                .chars()
                .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                .collect(),
        )
    } else {
        Cow::Borrowed(message)
    };
    let needs_quote = flat.starts_with(' ')
        || flat.ends_with(' ')
        || flat.contains(": ")
        || flat.contains(" #")
        || flat.contains('"')
        || flat.contains('\\')
        || flat.chars().any(|c| c.is_control())
        || flat.starts_with(|c: char| {
            matches!(
                c,
                '-' | '?'
                    | ':'
                    | ','
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '&'
                    | '*'
                    | '#'
                    | '|'
                    | '<'
                    | '>'
                    | '='
                    | '!'
                    | '%'
                    | '@'
                    | '`'
            )
        });
    if !needs_quote {
        return flat;
    }
    let mut out = String::with_capacity(flat.len() + 2);
    out.push('"');
    for c in flat.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
    out.push('"');
    Cow::Owned(out)
}

fn session_base() -> String {
    let now = chrono::Local::now();
    format!("bot-{}-{}", now.format("%Y%m%d-%H%M%S"), std::process::id())
}

/// 会话前缀：文件名去掉 `-rN` 轮转后缀与扩展名（同会话的各段共用前缀）。
fn session_prefix(file_name: &str) -> &str {
    let stem = file_name.strip_suffix(".yml").unwrap_or(file_name);
    // `-r1` / `-r12` 后缀只出现在轮转段上。
    if let Some(idx) = stem.rfind("-r") {
        let suffix = &stem[idx + 2..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
            return &stem[..idx];
        }
    }
    stem
}

/// 轮转段序号：首段 0，`-r1` / `-r2`… 按数字排（不能直接按文件名排序：
/// `-`（0x2D）比 `.`（0x2E）小，`-r1.yml` 会排到 `.yml` 前面，终态行会
/// 被误判成在开始行之前）。
fn rotate_index(file_name: &str) -> u32 {
    let stem = file_name.strip_suffix(".yml").unwrap_or(file_name);
    if let Some(idx) = stem.rfind("-r") {
        let suffix = &stem[idx + 2..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
            return suffix.parse().unwrap_or(0);
        }
    }
    0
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
                // 会话头补环境自述（抄 C#：2026-10-13 收到的 logs.rar 全是空白会话，
                // 连版本都确认不了；v2 是单进程，不抄 C# 的 cmd 行——命令行可能含
                // 用户路径，脱敏成本高于收益）。
                if self.rotate_index == 0 {
                    let _ = f.write_all(&[0xEF, 0xBB, 0xBF]);
                    let exe = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .unwrap_or_else(|| "efootball-bot".to_string());
                    let header = format!(
                        "# eFootball Bot v2 运行日志（YAML / UTF-8）\nsession: \"{}\"\npid: {}\nstarted: \"{}\"\nversion: \"{}\"\nos: \"{} {}\"\nexe: \"{}\"\nlogs:\n",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        std::process::id(),
                        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                        APP_VERSION,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        exe,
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
    /// warn/error 行 fsync（崩溃前最后一条错误最可能是停机原因，值得一次
    /// fsync；错误行低频，成本可忽略）；普通行只 flush（进程崩溃不丢，
    /// 断电可能丢最后几秒，可接受）。
    pub fn write(&mut self, level: &str, message: &str) {
        let sync = matches!(level.to_ascii_lowercase().as_str(), "warn" | "error");
        self.write_inner(level, message, sync);
    }

    /// 写一行并 fsync（会话开始/结束行用：终态行是取证锚点，丢了它等于
    /// 丢了整个会话的结论；每会话只两次，成本为零）。
    pub fn write_sync(&mut self, level: &str, message: &str) {
        self.write_inner(level, message, true);
    }

    /// 把当前段刷到磁盘（`push_log` 写完会话行后由调用方补调一次，
    /// 与 `write_sync` 同效果；写盘器坏了时静默跳过）。
    pub fn sync(&mut self) {
        if let Some(w) = self.writer.as_mut() {
            let _ = w.flush();
            let _ = w.sync_all();
        }
    }

    fn write_inner(&mut self, level: &str, message: &str, sync: bool) {
        if !self.enabled || level_rank(level) < self.min_level {
            return;
        }
        let Some(w) = self.writer.as_mut() else {
            return;
        };
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = format!("- [{ts}] [{level}] {}\n", escape_yaml_scalar(message));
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
            if sync {
                let _ = w.sync_all();
            }
            self.bytes_written = bytes.len() as u64;
        } else {
            if w.write_all(bytes).is_err() {
                self.writer = None;
                return;
            }
            let _ = w.flush();
            if sync {
                let _ = w.sync_all();
            }
            self.bytes_written += bytes.len() as u64;
        }
        self.lines_written += 1;
    }

    /// 会话结束时的轻量清理：只删超保留天数的文件，不数文件数
    ///（避免“挂一个月不重启、日志一直攒”；数量上限仍只在启动时清）。
    pub fn cleanup_expired(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        if self.retention_days <= 0 {
            return;
        }
        for entry in entries.flatten() {
            let p = entry.path();
            if !is_bot_log_file(&p) {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let age = SystemTime::now().duration_since(mtime).unwrap_or_default();
            if age.as_secs() > (self.retention_days as u64) * 86_400 {
                let _ = fs::remove_file(&p);
            }
        }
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
            if !is_bot_log_file(&p) {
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

/// 本程序的日志文件（`bot-*.(yml/log/txt)`），清理与异常检测只动这些。
fn is_bot_log_file(p: &Path) -> bool {
    let name = p
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if !name.starts_with("bot-") {
        return false;
    }
    let ext_ok = matches!(
        p.extension().and_then(|e| e.to_str()),
        Some("yml") | Some("log") | Some("txt")
    );
    ext_ok && p.is_file()
}

/// 上次会话未正常结束的检测结果。
pub struct AbnormalExit {
    /// 上一个会话最后一条记录的时间戳（`YYYY-MM-DD HH:MM:SS`，无记录时为空串）。
    pub last_record: String,
    /// 上一个会话开始行的时间戳（无开始行时为空串）。
    pub started_at: String,
}

fn log_line_ts(line: &str) -> Option<&str> {
    // 行格式：`- [2026-12-04 10:15:22] [info] ...`
    let rest = line.strip_prefix("- [")?;
    let end = rest.find(']')?;
    Some(&rest[..end])
}

/// 检测上一个会话是否未正常结束（启动时调一次）：
/// 取最新一个会话（同前缀的各轮转段合起来看），有“会话开始”但其后没有
/// “会话结束”即异常。`current` 是本次刚建的新段，排除在外。
/// 进程被杀/崩溃/断电时终态行永远写不出来，这是唯一的取证手段。
#[must_use]
pub fn detect_abnormal_exit(dir: &Path, current: Option<&Path>) -> Option<AbnormalExit> {
    let current_name = current
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    // 最新一个会话：按会话前缀取最大者（文件名含日期时间，字典序即时间序）。
    let mut latest_prefix: Option<String> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !is_bot_log_file(&p) {
            continue;
        }
        let name = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if Some(&name) == current_name.as_ref() {
            continue;
        }
        let prefix = session_prefix(&name).to_string();
        if latest_prefix.as_deref() < Some(prefix.as_str()) {
            latest_prefix = Some(prefix);
        }
        files.push(p);
    }
    let prefix = latest_prefix?;
    let mut segments: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            session_prefix(&name) == prefix
        })
        .collect();
    // 按轮转序号排（首段 → -r1 → -r2…），不能按文件名排。
    segments.sort_by_key(|p| rotate_index(&p.file_name().unwrap_or_default().to_string_lossy()));
    let mut text = String::new();
    for seg in &segments {
        if let Ok(t) = fs::read_to_string(seg) {
            text.push_str(&t);
            text.push('\n');
        }
    }
    let start_pos = text.rfind(SESSION_START_MARKER)?;
    let end_pos = text.rfind(SESSION_END_MARKER);
    if end_pos.is_some_and(|e| e > start_pos) {
        return None; // 有配对的终态行，正常结束。
    }
    let started_at = text[..start_pos]
        .lines()
        .rev()
        .find_map(log_line_ts)
        .unwrap_or("")
        .to_string();
    let last_record = text
        .lines()
        .rev()
        .find_map(log_line_ts)
        .unwrap_or("")
        .to_string();
    Some(AbnormalExit {
        last_record,
        started_at,
    })
}

// ---------------------------------------------------------------------------
// 进程级写盘线程（与 C# `FileLogger.Instance` 同款单例语义，异步落盘）。
// ---------------------------------------------------------------------------
//
// 之前 `file_log::write` 是同步写（`write_all` + `flush`，warn/error 行
// 还 `fsync`），而 `HostState::push_log_full` 在 `state` 锁内调它：
// worker 每拍记日志时 UI 线程的 `bot_status`（1s 轮询）要等这把锁，
// 机械盘/杀毒软件过滤驱动下一次 fsync 就能把 UI 卡几十毫秒；
// 同步 Tauri 命令（如 `set_config`）同样在锁外等。
// 现在 `write()` 只把行推进无界 channel（不阻塞、不做 IO、不拿锁），
// 由写盘线程串行写文件；`write_sync()` / `sync()` 发带回执的消息并等
// 确认（会话开始/结束行是取证锚点，必须落盘后才返回）。
// 进程退出前一刻的普通行可能丢（窗口 <1ms），与原来"断电可能丢最后几秒"
// 的容忍口径一致；会话终态行走 `write_sync`，不会丢。

/// 写盘线程的消息（`Line` 普通行；`LineSync` 会话行，写完 fsync 后回执；
/// `Flush` 刷盘后回执；`CleanupExpired` 会话结束时的轻量清理）。
enum WriterMsg {
    Line {
        level: String,
        message: String,
    },
    LineSync {
        level: String,
        message: String,
        done: Sender<()>,
    },
    Flush {
        done: Sender<()>,
    },
    CleanupExpired,
}

/// 写盘线程句柄（`init_once` 置入一次；重复 `BotHost::new` 时以第一次为准）。
struct WriterHandle {
    tx: Sender<WriterMsg>,
    /// 当前段路径（写盘线程在建段/轮转后更新；`current_path()` 读它）。
    current_path: Arc<Mutex<Option<PathBuf>>>,
}

static WRITER: OnceLock<WriterHandle> = OnceLock::new();

/// 进程内初始化一次（`BotHost::new` 时调；重复调用忽略，以第一次为准）。
pub fn init_once(dir: &Path, enabled: bool, min_level: &str, max_files: i32, retention_days: i32) {
    if WRITER.get().is_some() {
        return;
    }
    let (tx, rx) = mpsc::channel::<WriterMsg>();
    let current_path = Arc::new(Mutex::new(None));
    let mut core = FileLoggerCore::new(
        dir,
        enabled,
        min_level,
        max_files,
        retention_days,
        ROTATE_AT_BYTES,
    );
    if let Some(p) = core.current_path() {
        *current_path.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    }
    let current_path2 = Arc::clone(&current_path);
    let spawned = std::thread::Builder::new()
        .name("v2-filelog".to_string())
        .spawn(move || {
            for msg in rx {
                match msg {
                    WriterMsg::Line { level, message } => {
                        core.write(&level, &message);
                        refresh_current_path(&core, &current_path2);
                    }
                    WriterMsg::LineSync {
                        level,
                        message,
                        done,
                    } => {
                        core.write_sync(&level, &message);
                        refresh_current_path(&core, &current_path2);
                        let _ = done.send(());
                    }
                    WriterMsg::Flush { done } => {
                        core.sync();
                        let _ = done.send(());
                    }
                    WriterMsg::CleanupExpired => core.cleanup_expired(),
                }
            }
        });
    if spawned.is_err() {
        // 线程起不来 → 不置入句柄，写日志静默跳过（与未初始化一致），
        // 绝不让日志问题炸掉进程。
        return;
    }
    let _ = WRITER.set(WriterHandle { tx, current_path });
}

/// 写盘线程内：建段/轮转后把当前段路径同步到共享槽（只在变化时写锁）。
fn refresh_current_path(core: &FileLoggerCore, slot: &Arc<Mutex<Option<PathBuf>>>) {
    let p = core.current_path();
    if let Ok(mut guard) = slot.lock() {
        if *guard != p {
            *guard = p;
        }
    }
}

/// 写一行文件日志（未初始化时静默跳过；只入队，不做 IO、不阻塞调用方）。
/// warn/error 行仍由写盘线程 fsync（见 `FileLoggerCore::write`）。
pub fn write(level: &str, message: &str) {
    if let Some(w) = WRITER.get() {
        let _ = w.tx.send(WriterMsg::Line {
            level: level.to_string(),
            message: message.to_string(),
        });
    }
}

/// 写一行并 fsync，等写盘线程确认后才返回（会话开始/结束行用）。
pub fn write_sync(level: &str, message: &str) {
    if let Some(w) = WRITER.get() {
        let (done_tx, done_rx) = mpsc::channel();
        let sent = w.tx.send(WriterMsg::LineSync {
            level: level.to_string(),
            message: message.to_string(),
            done: done_tx,
        });
        if sent.is_ok() {
            let _ = done_rx.recv();
        }
    }
}

/// 把已入队的行刷到磁盘（会话行经 `push_log` 写完后补调一次）。
pub fn sync() {
    if let Some(w) = WRITER.get() {
        let (done_tx, done_rx) = mpsc::channel();
        if w.tx.send(WriterMsg::Flush { done: done_tx }).is_ok() {
            let _ = done_rx.recv();
        }
    }
}

/// 会话结束时的轻量清理（只删超期文件；未初始化时什么都不做）。
pub fn cleanup_expired() {
    if let Some(w) = WRITER.get() {
        let _ = w.tx.send(WriterMsg::CleanupExpired);
    }
}

/// 当前正在写的日志文件（`delete_log_file` 用它做删除保护）。
#[must_use]
pub fn current_path() -> Option<PathBuf> {
    WRITER
        .get()
        .and_then(|w| w.current_path.lock().ok())
        .and_then(|guard| guard.clone())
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

    #[test]
    fn session_header_carries_version_os_exe() {
        let dir = temp_logs();
        let core = FileLoggerCore::new(&dir, true, "Debug", 10, 7, ROTATE_AT_BYTES);
        let path = core.current_path().expect("应有当前文件");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("version: \"2.0.0\""), "会话头应有版本");
        assert!(text.contains("os: \""), "会话头应有系统");
        assert!(text.contains("exe: \""), "会话头应有 exe 文件名");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn yaml_escape_keeps_lines_structured() {
        let dir = temp_logs();
        let mut core = FileLoggerCore::new(&dir, true, "Debug", 10, 7, ROTATE_AT_BYTES);
        core.write("error", "多行错误：第一行\n第二行: 含冒号 # 注释符");
        core.write("info", "普通消息不用引号");
        let path = core.current_path().expect("应有当前文件");
        let text = fs::read_to_string(&path).unwrap();
        // 换行被压成空格：含“第二行”的行只有一行（引号内的冒号是内容的一部分，
        // 不是结构破坏）；文件里不应多出一行以“第二行”开头的记录。
        assert_eq!(
            text.lines().filter(|l| l.contains("第二行")).count(),
            1,
            "换行应被压成空格，不应多出一行"
        );
        assert!(text.contains("第二行"), "内容应保留");
        assert!(text.contains("普通消息不用引号"));
        // 结构仍可按行解析：每行都以 "- [" 开头。
        let body = text.split("logs:\n").nth(1).unwrap();
        assert!(body.lines().all(|l| l.starts_with("- [")));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn abnormal_exit_detected_only_when_end_missing() {
        let dir = temp_logs();
        // 上一个会话：有开始、无结束（模拟被杀）。
        fs::write(
            dir.join("bot-20261204-060000-111.yml"),
            "session: \"bot-20261204-060000-111.yml\"\nlogs:\n- [2026-12-04 06:00:00] [info] === 会话开始：场景 intl · 版本 2.0.0 · pid 111 ===\n- [2026-12-04 06:30:00] [info] 心跳：仍在运行 · 场次 3 · 场景 intl · 最后动作：点击「跳过比赛」\n",
        )
        .unwrap();
        let ab = detect_abnormal_exit(&dir, None).expect("应检出异常退出");
        assert_eq!(ab.last_record, "2026-12-04 06:30:00");
        assert_eq!(ab.started_at, "2026-12-04 06:00:00");

        // 补上终态行后不再检出。
        fs::write(
            dir.join("bot-20261204-060000-111.yml"),
            "session: \"bot-20261204-060000-111.yml\"\nlogs:\n- [2026-12-04 06:00:00] [info] === 会话开始：场景 intl · 版本 2.0.0 · pid 111 ===\n- [2026-12-04 06:30:00] [info] === 会话结束：原因=用户停止 · 场次 3（关键 1）· 满级 0 · 运行时长 30m00s ===\n",
        )
        .unwrap();
        assert!(detect_abnormal_exit(&dir, None).is_none());

        // 轮转段同属一个会话：开始在首段、结束在 -r1 段，也算正常结束。
        fs::write(
            dir.join("bot-20261204-070000-222.yml"),
            "logs:\n- [2026-12-04 07:00:00] [info] === 会话开始：场景 intl · 版本 2.0.0 · pid 222 ===\n",
        )
        .unwrap();
        fs::write(
            dir.join("bot-20261204-070000-222-r1.yml"),
            "- [2026-12-04 07:30:00] [info] === 会话结束：原因=引擎自停 · 场次 1（关键 0）· 满级 0 · 运行时长 30m00s ===\n",
        )
        .unwrap();
        assert!(detect_abnormal_exit(&dir, None).is_none());

        // 本次刚建的新段要排除：目录里只有它（有开始、无结束）时不检出。
        let dir2 = temp_logs();
        fs::write(
            dir2.join("bot-20261204-080000-333.yml"),
            "logs:\n- [2026-12-04 08:00:00] [info] === 会话开始：场景 intl · 版本 2.0.0 · pid 333 ===\n",
        )
        .unwrap();
        assert!(
            detect_abnormal_exit(&dir2, Some(&dir2.join("bot-20261204-080000-333.yml"))).is_none(),
            "当前段应排除"
        );
        assert!(
            detect_abnormal_exit(&dir2, None).is_some(),
            "不排除时应检出"
        );
        fs::remove_dir_all(&dir2).ok();
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cleanup_expired_only_deletes_old_files() {
        let dir = temp_logs();
        for (name, days_old) in [
            ("bot-20200101-000000-1.yml", 100),
            ("bot-20260101-000000-1.yml", 0),
        ] {
            let p = dir.join(name);
            fs::write(&p, "x").unwrap();
            if days_old > 0 {
                let old = SystemTime::now() - std::time::Duration::from_secs(days_old * 86_400);
                filetime_set(&p, old);
            }
        }
        let core = FileLoggerCore::new(&dir, true, "Debug", 10, 7, ROTATE_AT_BYTES);
        // 再造一个超期文件（建段之后），轻量清理只删它，不动新段与新文件。
        let stale = dir.join("bot-20200102-000000-1.yml");
        fs::write(&stale, "x").unwrap();
        filetime_set(
            &stale,
            SystemTime::now() - std::time::Duration::from_secs(100 * 86_400),
        );
        core.cleanup_expired();
        assert!(!stale.exists(), "超期应删");
        assert!(dir.join("bot-20260101-000000-1.yml").exists(), "新的应留");
        assert!(core.current_path().is_some(), "当前段不受影响");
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
