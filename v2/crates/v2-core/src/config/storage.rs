use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use super::{AppConfig, ConfigError, CorruptConfig};

// ---------------------------------------------------------------------------
// 文件读写（对应 C# TryLoadFrom / LoadFrom / Save / UpdateOnDisk /
// SavePreservingCrossProcessFields）
// ---------------------------------------------------------------------------

/// 临时文件名的唯一后缀计数器（与进程 id 组合，避免并发 Save 互踩同一 .tmp）。
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl AppConfig {
    /// A new profile has explicit task preferences. Keep serde defaults
    /// separate so older partial configs never opt into new spending.
    pub(super) fn new_profile() -> Self {
        let mut cfg = Self::default();
        cfg.hotkey.resume_virtual_key = 84; // Ctrl+Shift+T
        cfg.my_league.buy_exp_boost = true;
        cfg.my_league.exp_boost_level = "4x".into();
        cfg.my_league.difficulty = "传奇".into();
        cfg.my_league.key_match_difficulty = "超级球星".into();
        cfg.stud_training.buy_enabled = Some(true);
        cfg.stud_training.train_enabled = Some(true);
        cfg.stud_training.skill_card_all = true;
        cfg.steam_rotation_tasks = vec!["intlweekly".into(), "intl".into()];
        cfg
    }

    /// 从文件加载，对应 C# `LoadFrom(path, saveOnUpgrade)`。
    ///
    /// - 文件不存在 → 全新默认配置（`Ok`，干净重建，允许写新配置）；
    /// - JSON 损坏 → 坏文件改名 `<path>.bad` 留档（已有的 .bad 先删），返回
    ///   `Err(CorruptConfig)`；调用方应回退到干净默认配置（C# `LoadFrom` 在
    ///   `.bad` 改名后正是这样做的：文件已不在原路径，返回 `new AppConfig()`）；
    /// - 读取失败（被锁/无权限，3 次重试后仍失败）→ 返回 `load_failed = true`
    ///   的默认配置；这种实例 [`AppConfig::save_to`] 会拒绝写回，避免默认值
    ///   覆盖用户真实配置（对应 C# 的只读降级）；
    /// - 迁移过的配置且 `save_on_upgrade` 为 true → 升级结果立即回写同一路径
    ///   （回写失败不影响本次运行，对应 C# 的 `try { cfg.Save(path); } catch {}`）。
    pub fn load_from(path: &Path, save_on_upgrade: bool) -> Result<Self, CorruptConfig> {
        for attempt in 0..3 {
            match fs::read(path) {
                Ok(bytes) => {
                    // C# File.ReadAllText：非法 UTF-8 字节按替换字符处理，不抛错；
                    // 另处理 Windows 记事本写出的 UTF-8 / UTF-16 BOM（见 decode_json_bytes）。
                    let text = crate::decode_json_bytes(&bytes);
                    return match Self::from_json_with_migration(&text) {
                        Ok((cfg, needs_save)) => {
                            if save_on_upgrade && needs_save {
                                let _ = cfg.save_to(path);
                            }
                            Ok(cfg)
                        }
                        Err(e) => {
                            let bad = PathBuf::from(format!("{}.bad", path.display()));
                            let _ = fs::remove_file(&bad);
                            let _ = fs::rename(path, &bad);
                            Err(CorruptConfig {
                                path: path.to_path_buf(),
                                reason: e.to_string(),
                            })
                        }
                    };
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(Self::new_profile());
                }
                Err(_) => {
                    // 瞬时文件锁：短暂重试，绝不误判为坏文件并改名留档。
                    if attempt < 2 {
                        thread::sleep(Duration::from_millis(50 * (attempt + 1) as u64));
                    }
                }
            }
        }
        Ok(Self {
            load_failed: true,
            ..Self::default()
        })
    }

    /// 保存配置，对应 C# `Save(path)`。
    ///
    /// - `load_failed` 的实例拒绝写回（返回 `Ok`，不碰文件）；
    /// - Windows 上先拿与 C# `WithConfigMutex` 同名的命名 Mutex（3s 超时，拿不到
    ///   返回 `Err(TimedOut)`，本次不写盘），再原子替换；Linux 上没有等价的
    ///   命名互斥体，不做跨进程加锁——同一路径的并发 Save 依赖原子 rename
    ///   不损坏文件，但后写者可能覆盖先写者的字段（调用方应避免多进程同时写）；
    /// - 原子替换：写进程唯一的临时文件后 rename 覆盖，失败重试 3 次，
    ///   临时文件残留会被清理；
    /// - 父目录不存在时自动创建。
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if self.load_failed {
            return Ok(());
        }
        with_config_mutex(path, || self.save_to_locked(path))
    }

    /// `save_to` 的锁内实现（`update_on_disk` / `save_preserving_*` 已持锁时
    /// 直接调这里，避免重复拿锁）。
    fn save_to_locked(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = tmp_path_for(path);
        let write_result = (|| -> io::Result<()> {
            fs::write(&tmp, text.as_bytes())?;
            for attempt in 0..3 {
                match fs::rename(&tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(_) if attempt < 2 => {
                        thread::sleep(Duration::from_millis(50 * (attempt + 1) as u64));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })();
        let _ = fs::remove_file(&tmp);
        write_result
    }

    /// 「只改一小块配置」的安全写法，对应 C# `UpdateOnDisk`：
    /// 跨进程锁内重新读磁盘上的最新配置 → 改 → 写回，避免用旧快照整份覆盖
    /// 另一个进程刚写进去的字段。`load_failed` 或拿不到跨进程锁时跳过，
    /// 返回 `Ok(false)`。IO 错误与损坏用 [`ConfigError`] 区分。
    pub fn update_on_disk(
        path: &Path,
        mutate: impl FnOnce(&mut Self),
    ) -> Result<bool, ConfigError> {
        // 锁包住“重读→改→写回”全程（与 C# UpdateOnDisk 一致）；Windows 上
        // 同一线程重复拿同一命名 Mutex 是可重入的，内层的 save_to 不会死锁。
        #[cfg(windows)]
        let _lock = match ConfigMutexGuard::acquire(path) {
            Some(g) => g,
            None => return Ok(false),
        };
        let mut fresh = Self::load_from(path, false)?;
        if fresh.load_failed {
            return Ok(false);
        }
        mutate(&mut fresh);
        fresh.save_to(path)?;
        Ok(true)
    }

    /// 在写回前从磁盘重读跨进程共享字段（`HidHide.DisabledPadDevs` /
    /// `GamePaths`），对应 C# `SavePreservingCrossProcessFields`。
    /// 重读与写回在同一把跨进程锁内完成，消除锁外重读的 TOCTOU 竞态。
    pub fn save_preserving_cross_process_fields(&mut self, path: &Path) -> io::Result<()> {
        if self.load_failed {
            return Ok(());
        }
        with_config_mutex(path, || {
            if let Ok(fresh) = Self::load_from(path, false) {
                if !fresh.load_failed {
                    self.hid_hide.disabled_pad_devs = fresh.hid_hide.disabled_pad_devs;
                    self.game_paths = fresh.game_paths;
                }
            }
            self.save_to_locked(path)
        })
    }
}

// ---------------------------------------------------------------------------
// 跨进程配置写锁（Windows 命名 Mutex，C6）
// ---------------------------------------------------------------------------

/// 与 C# `AppConfig.WithConfigMutex` 同名的互斥体名。
/// `Local\EfootballBot-Intl-Config-Save`（`AppIdentity.ConfigSaveMutex`），多开时
/// 再拼 `-{profile}`；自定义路径按 C# `PathLockSuffix` 的思路用路径哈希派生后缀
///（哈希算法与 C# 不同：C# 用 SHA-256 前 4 字节，这里用 std 哈希——同一路径的
/// Rust 进程之间互斥；默认路径与 C# 同名，可与 C# 进程互斥）。
/// 父目录恰好叫 `data` 时按默认路径处理（标准布局 `data/config.json`）；
/// 其他父目录名（自定义路径）走哈希后缀。
#[cfg(windows)]
fn config_mutex_name(path: &Path) -> String {
    const BASE: &str = r"Local\EfootballBot-Intl-Config-Save";
    if let Some(parent) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        if let Some(profile) = parent.strip_prefix("profile-") {
            if !profile.is_empty() {
                return format!("{BASE}-{profile}");
            }
        }
        if parent != "data" {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let mut h = DefaultHasher::new();
            path.as_os_str().hash(&mut h);
            return format!("{BASE}-{:08X}", h.finish() as u32);
        }
    }
    BASE.to_string()
}

/// 持有的命名 Mutex 句柄；`Drop` 时释放并关闭（与 C# 的 `using var mutex` 一致）。
#[cfg(windows)]
struct ConfigMutexGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl ConfigMutexGuard {
    /// 3s 超时拿锁（与 C# `WithConfigMutex` 默认 3000ms 一致）；拿不到返回 `None`。
    /// 上个持有者崩溃（`WAIT_ABANDONED`）时锁已归我们，与 C# 的
    /// `AbandonedMutexException → owned` 一致。
    fn acquire(path: &Path) -> Option<Self> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let name = config_mutex_name(path);
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(None, false, PCWSTR::from_raw(wide.as_ptr())) }.ok()?;
        let waited = unsafe { WaitForSingleObject(handle, 3000) };
        if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
            Some(Self { handle })
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            None
        }
    }
}

#[cfg(windows)]
impl Drop for ConfigMutexGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// 在跨进程配置锁内执行写盘操作（Windows；Linux 上直接执行）。
/// 拿不到锁时返回 `Err(TimedOut)`，调用方按“本次未写盘”处理（与 C# 的
/// `LogMutexTimeout` 后跳过一致，只是 Rust 把跳过显式报给调用方）。
#[cfg(windows)]
fn with_config_mutex<T>(path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _guard = ConfigMutexGuard::acquire(path).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "等待跨进程配置锁超时（3s），本次未写盘",
        )
    })?;
    f()
}

#[cfg(not(windows))]
fn with_config_mutex<T>(_path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    f()
}

/// 进程唯一的临时文件名（pid+纳秒+计数器），供 config 与 daily-stats 共用。
pub(crate) fn tmp_path_for(target: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "{}.{}.{}.{}.tmp",
        target.display(),
        std::process::id(),
        nanos,
        n
    ))
}

// ---------------------------------------------------------------------------
// 路径（对应 C# AppPaths：exe 旁 data\，多开按 profile 隔离）
// ---------------------------------------------------------------------------

/// 实例档案名清洗，对应 `AppPaths.SetProfile`：
/// 只保留字母/数字/下划线/短横，长度上限 24；非法字符直接丢弃。
#[must_use]
pub fn sanitize_profile(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .take(24)
        .collect()
}

/// 可写数据目录：exe 旁 `data\`；多开时 `data\profile-{名}\`。
/// 对应 C# `AppPaths.DataDir`。
#[must_use]
pub fn data_dir(exe_dir: &Path, profile: &str) -> PathBuf {
    let profile = sanitize_profile(profile);
    if profile.is_empty() {
        exe_dir.join("data")
    } else {
        exe_dir.join("data").join(format!("profile-{profile}"))
    }
}

/// 默认配置文件路径：`{data_dir}\config.json`。对应 C# `AppConfig.ConfigPath`。
#[must_use]
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.json")
}

/// v2 独立的统计文件，避免同目录下 C# 和 Rust 并行写回彼此的旧快照。
#[must_use]
pub fn daily_stats_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daily-stats-v2.json")
}

/// v2 首次启动将旧版统计作为初始快照；不写旧文件，也不覆盖已存在的 v2 统计。
pub fn migrate_daily_stats(data_dir: &Path) -> io::Result<()> {
    use std::io::Write as _;

    let target = daily_stats_path(data_dir);
    if target.try_exists()? {
        return Ok(());
    }
    let legacy = match fs::read(data_dir.join("daily-stats.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut output = match fs::OpenOptions::new().write(true).create_new(true).open(&target) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    };
    let result = output.write_all(&legacy).and_then(|()| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(&target);
    }
    result
}

// 注意：配置段为 `null` 时的默认填充（C# `EnsureSectionsNonNull`）由各段字段的
// `deserialize_with = "null_as_default"` 落地，覆盖全部 24 个段：
// UnlimitedOcr / Timing / Inference / VisionSidecar / Yolo / OcrPerf / FrameDump /
// Learning / Appearance / Hotkey / Update / HidHide / Pad / MyLeague /
// PostMatchActivity / Weekly / AiLadder / StudTraining / GamePaths /
// BackgroundParking / VirtualDisplayPark / Schedule / Notify / Monitor / Audio。

