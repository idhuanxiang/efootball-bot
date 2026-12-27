//! 路径解析、运行环境探针与通用小型辅助函数（从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

const WEEKDAY_LABELS: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// 系统版本自述（N14 启动行用；与 C# `Environment.OSVersion.VersionString`
/// 同口径）。Windows 上用 `RtlGetVersion` 拿真实版本号（`GetVersionEx` 会被
/// 兼容性垫片谎报为 6.2；`.NET` 的 `OSVersion` 内部同样走 `RtlGetVersion`）；
/// 拿不到时退到 `os arch`，绝不在此 panic。
#[cfg(target_os = "windows")]
pub(crate) fn windows_build_number() -> Option<u32> {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    unsafe {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if RtlGetVersion(&mut info).is_ok() {
            return Some(info.dwBuildNumber);
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub(super) fn os_version_string() -> String {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    unsafe {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if RtlGetVersion(&mut info).is_ok() {
            return format!(
                "Microsoft Windows NT {}.{}.{}.0",
                info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
            );
        }
    }
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// 系统版本自述（N14 启动行用；非 Windows 构建取 `os arch`）。
#[cfg(not(target_os = "windows"))]
pub(super) fn os_version_string() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn resolve_data_dir() -> PathBuf {
    let exe_data = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| data_dir(d, "")));
    let cwd_data = std::env::current_dir().ok().map(|d| d.join("data"));
    let chosen = match (&exe_data, &cwd_data) {
        (Some(e), _) if e.exists() => e.clone(),
        (_, Some(c)) if c.exists() => c.clone(),
        (Some(e), _) => e.clone(),
        (_, Some(c)) => c.clone(),
        _ => PathBuf::from("data"),
    };
    // MSI 默认装进 Program Files（per-machine）：exe 旁不可写时退到
    // `%LOCALAPPDATA%\efootball-bot\data`（不漫游，避免漫游同步大文件；
    // 设计要求，见 v2-log-to-disk-design.md §2.2）。若老版本已在
    // `%APPDATA%\eFootballBot\data` 落过数据（config/统计），沿用它，
    // 不让已有机用户一夜之间丢配置；LOCALAPPDATA 也不可用时再退 APPDATA。
    ensure_writable_dir(chosen.clone())
        .or_else(legacy_appdata_data_dir)
        .or_else(localappdata_data_dir)
        .or_else(appdata_data_dir)
        .unwrap_or(chosen)
}

/// `%LOCALAPPDATA%\efootball-bot\data`（取不到 LOCALAPPDATA 或建目录/写探测失败时为 `None`）。
fn localappdata_data_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("efootball-bot").join("data"))?;
    ensure_writable_dir(dir)
}

/// 老版本回退目录里已有数据时才沿用（config 或统计文件存在即算）：
/// 否则新回退一律走 LOCALAPPDATA，不在漫游目录里另起一套数据。
fn legacy_appdata_data_dir() -> Option<PathBuf> {
    let dir =
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("eFootballBot").join("data"))?;
    let has_data = dir.join("config.json").exists()
        || dir.join("daily-stats.json").exists()
        || daily_stats_path(&dir).exists()
        || dir.join("logs").exists();
    if !has_data {
        return None;
    }
    ensure_writable_dir(dir)
}

/// 目录可写就返回它（不存在时先建），不可写返回 `None`。
fn ensure_writable_dir(dir: PathBuf) -> Option<PathBuf> {
    if fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let probe = dir.join(".write-probe");
    match fs::write(&probe, b"") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Some(dir)
        }
        Err(_) => None,
    }
}

/// `%APPDATA%\eFootballBot\data`（取不到 APPDATA 或建目录/写探测失败时为 `None`）。
/// 只建目录不够：`create_dir_all` 在只读挂载上也可能“成功”返回，必须像主路径
/// 一样过一遍写探测，否则兜底目录本身不可写时配置照样写不进去。
fn appdata_data_dir() -> Option<PathBuf> {
    let dir =
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("eFootballBot").join("data"))?;
    ensure_writable_dir(dir)
}

/// 模型目录解析：配置里有值就用配置值；否则按安装/开发两种布局依次找
/// `models/yolo/yolo26n.onnx` 存在的那一个。
///
/// - 安装包：`<安装目录>\models`（`bundle.resources` 映射到 `models`）；
///   资源若被放到 `resources\models` 也照样认；
/// - 开发：`cargo run` 的 exe 在 `v2\target\release`，模型在仓库根
///   `src\EfootballBot\models`（往上三级）；
/// - 兜底：数据目录同级 / 当前目录。
///
/// 一个都找不到时返回「exe 旁 models」——让装配阶段报出带完整路径的缺失错误，
/// 而不是悄悄用错目录。
/// 仅 Windows：唯一调用方是 `worker_loop_windows`（`#[cfg(windows)]`）与
/// `tools.rs` 的 `ensure_model_pack`（Windows 分支），与下面的
/// `setup_ort_dylib` 同口径；Linux 下不编译，避免死代码警告。
/// `pub(crate)`：`tools.rs` 的模型包检查复用同一套候选顺序，不再各写一份
///（旧版它只认 `data_dir` 同级 `models`，数据目录兜底到 `%APPDATA%` 后
/// 会指到一个根本不存在的模型目录）。
#[cfg(target_os = "windows")]
pub(crate) fn resolve_models_dir(configured: &str, data_dir: &Path) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = crate::embedded_assets::extracted_dir() {
        candidates.push(d.join("models"));
    }
    if let Some(d) = &exe_dir {
        candidates.push(d.join("models"));
        candidates.push(d.join("resources").join("models"));
        candidates.push(
            d.join("..")
                .join("..")
                .join("..")
                .join("src")
                .join("EfootballBot")
                .join("models"),
        );
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models"));
        candidates.push(cwd.join("src").join("EfootballBot").join("models"));
        candidates.push(
            cwd.join("..")
                .join("src")
                .join("EfootballBot")
                .join("models"),
        );
    }
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("models"));
    }
    candidates.push(data_dir.join("models"));
    // 接受条件：YOLO 齐全，或 OCR 三件套（det/rec/字典）齐全——
    // 视觉管线允许 YOLO 缺失只跑 OCR（`Vision` 里 YOLO 是 `Option`），
    // 旧版只认 YOLO 会把一个 OCR 完好的目录判成“没有模型”而继续往下找，
    // 最后落到 exe 旁 models 报缺 YOLO，误导排查方向。
    for c in &candidates {
        let yolo_ok = c.join("yolo").join("yolo26n.onnx").exists();
        let ocr_ok = c.join("v6").join("PP-OCRv6_det_small.onnx").exists()
            && c.join("v6").join("PP-OCRv6_rec_small.onnx").exists();
        if yolo_ok || ocr_ok {
            return c.clone();
        }
    }
    exe_dir
        .map(|d| d.join("models"))
        .unwrap_or_else(|| data_dir.join("models"))
}

/// 只在随包库实际存在时覆盖系统目录的旧 ORT。显式自定义文件优先，
/// 正式包不从启动工作目录查找 DLL，避免快捷方式或其他软件改变加载结果。
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OrtSource {
    Bundled,
    Custom,
    System,
    Missing,
}

#[cfg(any(windows, test))]
fn select_ort(
    configured: Option<&Path>,
    candidates: &[PathBuf],
    windows_dir: Option<&Path>,
) -> (OrtSource, Option<PathBuf>) {
    let current = configured.filter(|path| path.is_file());
    let bundled = candidates.iter().find(|path| path.is_file());
    if let Some(path) = current {
        if bundled.is_some_and(|dll| dll == path) {
            return (OrtSource::Bundled, Some(path.to_owned()));
        }
        let system = windows_dir.zip(path.parent()).is_some_and(|(root, parent)| {
            ["System32", "SysWOW64"].iter().any(|dir| {
                parent.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(
                    &root.join(dir).to_string_lossy().replace('\\', "/"),
                )
            })
        });
        if !system {
            return (OrtSource::Custom, Some(path.to_owned()));
        }
        if bundled.is_none() {
            return (OrtSource::System, Some(path.to_owned()));
        }
    }
    match bundled {
        Some(path) => (OrtSource::Bundled, Some(path.clone())),
        None => (OrtSource::Missing, None),
    }
}

#[cfg(windows)]
pub(crate) fn setup_ort_dylib() -> OrtSource {
    let configured = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from);
    let windows = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from);
    let mut candidates = Vec::new();
    if let Some(dir) = crate::embedded_assets::extracted_dir() {
        candidates.push(dir.join("onnxruntime.dll"));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join("onnxruntime.dll"));
        candidates.push(dir.join("resources").join("onnxruntime.dll"));
    }
    #[cfg(debug_assertions)]
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../vendor/onnxruntime.dll"));
    let (source, selected) = select_ort(configured.as_deref(), &candidates, windows.as_deref());
    if selected != configured {
        match selected {
            Some(path) => std::env::set_var("ORT_DYLIB_PATH", path),
            None => std::env::remove_var("ORT_DYLIB_PATH"),
        }
    }
    source
}

#[cfg(test)]
mod ort_tests {
    use super::*;

    #[test]
    fn bundled_ort_is_preferred_to_system_only_and_selection_is_idempotent() {
        let root = std::env::temp_dir().join(format!("efb-ort-policy-{}", std::process::id()));
        let windows = root.join("Windows");
        let dll = |folder: &Path| {
            fs::create_dir_all(folder).unwrap();
            let path = folder.join("onnxruntime.dll");
            fs::write(&path, b"fixture").unwrap();
            path
        };
        let bundle = dll(&root.join("app"));
        let custom = dll(&root.join("custom/Windows/System32"));
        let cases = [root.clone(), bundle.clone(), custom.clone()];
        let resolve = |current: Option<&Path>| select_ort(current, &cases, Some(&windows));
        for dir in ["System32", "SysWOW64"] {
            let system = dll(&windows.join(dir));
            assert_eq!(resolve(Some(&system)), (OrtSource::Bundled, Some(bundle.clone())));
            assert_eq!(select_ort(Some(&system), &[], Some(&windows)).0, OrtSource::System);
        }
        assert_eq!(resolve(Some(&custom)), (OrtSource::Custom, Some(custom.clone())));
        for path in [None, Some(root.as_path()), Some(bundle.as_path()), Some(root.join("absent").as_path())] {
            assert_eq!(resolve(path), (OrtSource::Bundled, Some(bundle.clone())));
        }
        assert_eq!(select_ort(Some(&root), &[], None), (OrtSource::Missing, None));
        fs::remove_dir_all(root).unwrap();
    }
}

/// 本地时区相对 UTC 的秒数（如东八区 28800），供每日统计的日期键换算。
/// v2-core 的 `DailyStatsStore` 默认用 UTC 键；这里按本机时区设置，
/// 否则跨午夜附近的天数归属会差一天。
pub(super) fn local_utc_offset_secs() -> i64 {
    i64::from(Local::now().offset().local_minus_utc())
}

/// 独立预览线程记最近一次捕获错误（状态命令读它；成功开捕获器后清掉）。
#[cfg(target_os = "windows")]
pub(super) fn set_preview_error(last_error: &Arc<Mutex<Option<String>>>, msg: String) {
    *lock(last_error) = Some(msg);
}

/// 可中断的睡眠：每 100ms 查一次停止标志（独立预览线程的 2s 等待用）。
#[cfg(target_os = "windows")]
pub(super) fn sleep_or_stop(stop: &AtomicBool, dur: Duration) {
    let start = Instant::now();
    while start.elapsed() < dur {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// 线程 join 失败时 panic 负载的可读文本（`&str` / `String` 常见两种）。
pub(super) fn panic_payload(err: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = err.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = err.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知 panic".to_string()
    }
}

/// 最小 base64 编码（标准字母表；`preview_frame` 用，不引新依赖）。
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// 星期简称：`CalDate` 的 unix 天数 0 = 1970-01-01 周四。
pub(super) fn weekday_label(date: CalDate) -> &'static str {
    let idx = (date.to_unix_days() + 4).rem_euclid(7);
    WEEKDAY_LABELS[idx as usize]
}

#[cfg(windows)]
pub(crate) fn bundled_viiper_path() -> Option<PathBuf> {
    if let Some(dir) = crate::embedded_assets::extracted_dir() {
        let path = dir.join("viiper.exe");
        if path.is_file() { return Some(path); }
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join("viiper.exe"), dir.join("resources").join("viiper.exe")]
        .into_iter().find(|path| path.is_file())
}
