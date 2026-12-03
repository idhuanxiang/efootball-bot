//! 读游戏客户端自己算出来的 ping（UE4 NetDriver/PlayerState 里的那个值）。
//!
//! 与 C# `GamePingReader` 同设计：配置驱动（`data/network/gameping.json`），
//! 偏移在配置里，定位一次就能沿用；每次调用都开句柄 → 读 → 立刻关，
//! 不常驻句柄；找不到/读失败一律返回 -1（附带原因）。
//!
//! 注意：偏移量仓库里没有，只能把读取器搭好，默认未启用
//! （`enabled=false`，`module_offset=0` 且 `absolute_address=0` → `未定位偏移`）。
//! Linux 上提供同名空实现（返回 `(-1, "仅 Windows")`）。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::NetError;

/// 读到的原始值的类型：`float` / `int32` / `uint8`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PingValueKind {
    /// 32 位浮点（UE4 常见 AvgLag 是秒，需 ×1000）。
    #[default]
    Float,
    /// 32 位整型。
    #[serde(rename = "int32")]
    Int32,
    /// 8 位无符号整型。
    #[serde(rename = "uint8")]
    Uint8,
}

/// `gameping.json` 的结构（与 C# `GamePingReader.Config` 字段一一对应）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct GamePingConfig {
    /// true = 启用内存读取（默认关闭，避免误读崩进程）。
    pub enabled: bool,
    /// 进程名（eFootball）。
    pub process: String,
    /// 值的类型。
    #[serde(rename = "type")]
    pub kind: PingValueKind,
    /// 模块内偏移（相对 exe 映射基址）；0 表示用绝对地址 `absolute_address`。
    pub module_offset: i64,
    /// 绝对地址（调试用；重启游戏就失效）。
    pub absolute_address: i64,
    /// 指针链：从 module_offset 处读出指针，再逐级加 offset。
    pub pointer_chain: Vec<i64>,
    /// 读到的原始值 → 毫秒的换算（UE4 常见 AvgLag 是秒，需 ×1000）。
    pub scale_ms: f64,
    /// 合理性区间：超出就当读取失败（防止偏移错位后把垃圾值当延迟）。
    pub min_ms: i32,
    /// 合理性区间上限。
    pub max_ms: i32,
}

impl Default for GamePingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            process: "eFootball".to_string(),
            kind: PingValueKind::Float,
            module_offset: 0,
            absolute_address: 0,
            pointer_chain: Vec::new(),
            scale_ms: 1000.0,
            min_ms: 1,
            max_ms: 900,
        }
    }
}

impl GamePingConfig {
    /// 配置路径：`{data_dir}/network/gameping.json`。
    #[must_use]
    pub fn config_path(data_dir: &Path) -> PathBuf {
        data_dir.join("network").join("gameping.json")
    }

    /// 加载配置；文件不存在或解析失败时返回默认配置（未启用）。
    #[must_use]
    pub fn load(data_dir: &Path) -> Self {
        let Ok(text) = fs::read_to_string(Self::config_path(data_dir)) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// 保存配置。
    pub fn save(&self, data_dir: &Path) -> Result<(), NetError> {
        let path = Self::config_path(data_dir);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        fs::write(&path, text)?;
        Ok(())
    }
}

/// 读一次。返回 `(毫秒, 状态说明)`，失败返回 `(-1, 原因)`；句柄即开即关。
#[cfg(windows)]
pub fn sample(config: &GamePingConfig) -> (i32, String) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    };

    if !config.enabled {
        return (-1, "未启用（gameping.json enabled=false）".to_string());
    }
    if config.module_offset == 0 && config.absolute_address == 0 {
        return (-1, "未定位偏移".to_string());
    }
    let proc_name = config
        .process
        .strip_suffix(".exe")
        .unwrap_or(&config.process);
    let pids = crate::socket_map::process_ids_by_name(proc_name);
    let Some(pid) = pids.first().copied() else {
        return (-1, format!("未找到进程 {}", config.process));
    };
    let handle =
        match unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) } {
            Ok(h) => h,
            Err(_) => {
                return (-1, "打不开游戏进程（需要用管理员运行本程序）".to_string());
            }
        };
    let result = sample_with_handle(config, handle, pid);
    let _ = unsafe { CloseHandle(handle) };
    result
}

#[cfg(windows)]
fn sample_with_handle(
    config: &GamePingConfig,
    handle: windows::Win32::Foundation::HANDLE,
    pid: u32,
) -> (i32, String) {
    let mut addr: i64 = if config.absolute_address != 0 {
        config.absolute_address
    } else {
        let Some(base) = crate::socket_map::process_base_address(pid) else {
            return (-1, "读不到游戏模块基址".to_string());
        };
        (base as i64).saturating_add(config.module_offset)
    };
    for off in &config.pointer_chain {
        let Some(ptr_bytes) = read_bytes(handle, addr, 8) else {
            return (-1, "指针链读取失败".to_string());
        };
        let ptr = i64::from_le_bytes(ptr_bytes.try_into().expect("8 字节"));
        if ptr == 0 {
            return (-1, "指针链为空".to_string());
        }
        addr = ptr.saturating_add(*off);
    }
    let size = match config.kind {
        PingValueKind::Float | PingValueKind::Int32 => 4,
        PingValueKind::Uint8 => 1,
    };
    let Some(raw) = read_bytes(handle, addr, size) else {
        return (-1, "读值失败".to_string());
    };
    let value = match config.kind {
        PingValueKind::Float => f64::from(f32::from_le_bytes(raw.try_into().expect("4 字节"))),
        PingValueKind::Uint8 => f64::from(raw[0]),
        PingValueKind::Int32 => f64::from(i32::from_le_bytes(raw.try_into().expect("4 字节"))),
    };
    let ms = (value * config.scale_ms).round() as i32;
    if ms < config.min_ms || ms > config.max_ms {
        return (
            -1,
            format!("值不合理（{value:.3} → {ms}ms），偏移可能已失效"),
        );
    }
    (ms, format!("游戏内 {ms}ms"))
}

#[cfg(windows)]
fn read_bytes(
    handle: windows::Win32::Foundation::HANDLE,
    addr: i64,
    size: usize,
) -> Option<Vec<u8>> {
    use std::ffi::c_void;
    use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    if addr <= 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let mut read: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            handle,
            addr as *const c_void,
            buf.as_mut_ptr().cast::<c_void>(),
            size,
            Some(&mut read),
        )
    };
    if ok.is_err() || read != size {
        return None;
    }
    Some(buf)
}

/// Linux 上内存读不可用。
#[cfg(not(windows))]
pub fn sample(_config: &GamePingConfig) -> (i32, String) {
    (-1, "仅 Windows".to_string())
}
