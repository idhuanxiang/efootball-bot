use super::*;

/// 校正已投放的 `xinput_proxy.ini` 里的目标进程名（旧版 v2 写的是
/// `TargetProcess=eFootball`，代理侧按 `GetModuleFileNameW` 得到的
/// `eFootball.exe` 精确比对，永远判"非目标"——DLL 加载了但从不接管，
/// 游戏里按键完全没有反应，日志表现为 `proxy_seen` 恒定陈旧）。
///
/// 返回 `Some(说明)` 表示这次确实改写了文件：代理只在 DLL 加载时判定一次
/// 目标进程，所以改完必须**完全退出游戏再启动**才生效，调用方要把这句话
/// 顶到状态栏，别让用户以为改完立刻生效。
#[cfg(target_os = "windows")]
pub(crate) fn ensure_proxy_ini(bin: &Path) -> Option<String> {
    let p = bin.join(PROXY_INI);
    let text = fs::read_to_string(&p).ok()?;
    if text.is_empty() {
        return None;
    }
    let mut fixed = String::with_capacity(text.len() + 8);
    let mut changed = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("TargetProcess=") {
            if rest.trim() != PROXY_TARGET_PROCESS {
                fixed.push_str("TargetProcess=");
                fixed.push_str(PROXY_TARGET_PROCESS);
                changed = true;
            } else {
                fixed.push_str(line);
            }
        } else {
            fixed.push_str(line);
        }
        fixed.push('\n');
    }
    if !changed {
        return None;
    }
    fs::write(&p, fixed).ok()?;
    Some(format!(
        "已修正游戏目录里代理配置的目标进程名（改为 {PROXY_TARGET_PROCESS}）：旧值会让代理永远判「非目标」、手柄按键完全无效。\
请完全退出游戏后重新启动一次，代理才会接管"
    ))
}

/// 代理 DLL 源：优先取随包 Resources（`xinput1_3.dll` / `xinput1_4.dll`
/// 由 `tauri.conf.json` 的 `resources` 打进安装包，落地在 resource_dir），
/// 再回退 exe 同级（绿色版/手工放入副本的场景）。
///
/// B1：v2 原先完全依赖"用户自己把 C# 版的 DLL 拷到程序目录"，干净安装点投放
/// 必然报"找不到可投放的代理 DLL"。随包附带后，安装完即可直接投放。
#[cfg(target_os = "windows")]
pub(super) fn proxy_source(file_name: &str, app: Option<&AppHandle>) -> Option<PathBuf> {
    if let Some(dir) = crate::embedded_assets::extracted_dir() {
        let p = dir.join(file_name);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(app) = app {
        if let Ok(dir) = app.path().resource_dir() {
            let p = dir.join(file_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let p = exe_dir()?.join(file_name);
    p.is_file().then_some(p)
}

/// 磁盘上的 DLL 是否为本程序投放的代理（含 `xinput_proxy.ini` 字面量，
/// 与 C# `PadProxyAssets.IsOwnProxyDll` 同款——防止二次投放时把自己备份成 .bak）。
#[cfg(target_os = "windows")]
pub(super) fn is_own_proxy_dll(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return false;
    }
    bytes_contain_proxy_marker(&bytes)
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn bytes_contain_ascii_or_utf16(bytes: &[u8], marker: &str) -> bool {
    if bytes
        .windows(marker.len())
        .any(|w| w == marker.as_bytes())
    {
        return true;
    }
    let marker_utf16: Vec<u8> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes
        .windows(marker_utf16.len())
        .any(|w| w == marker_utf16.as_slice())
}

/// 内容里是否含自家代理标记：ASCII 与 UTF-16LE 两种形式都认
///（C 侧写的是宽字符串，DLL 里通常只有 UTF-16 形式；只搜 ASCII 会把自家
/// 代理误判成游戏原版，导致二次投放时把代理备份成 .bak——
/// C# `PadProxyAssets.OwnDllMarkerUtf16` 同款）。
/// 纯函数，可单测（`PROXY_INI` 只在 Windows 下定义，这里用同值字面量）。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn bytes_contain_proxy_marker(bytes: &[u8]) -> bool {
    bytes_contain_ascii_or_utf16(bytes, "xinput_proxy.ini")
}

/// 识别早于 `.eb-installed` 收据机制投放的旧版自家代理 DLL（含 PE 头及
/// `xinput_proxy.ini` + 国际服/旧版共享内存标记），以便安全原地升级而不误覆盖 `.bak`。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn is_legacy_own_proxy_dll(path: &Path) -> bool {
    if !proxy_regular_file(path).unwrap_or(false) {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    !bytes.is_empty()
        && bytes.len() <= 2 * 1024 * 1024
        && bytes.starts_with(b"MZ")
        && bytes_contain_ascii_or_utf16(&bytes, "xinput_proxy.ini")
        && (bytes_contain_ascii_or_utf16(&bytes, "EfootballBot-Intl.Pad.v1")
            || bytes_contain_ascii_or_utf16(&bytes, "EfootballBot_Pad_v1"))
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn file_is_own_proxy(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    !bytes.is_empty() && bytes.len() <= 2 * 1024 * 1024 && bytes_contain_proxy_marker(&bytes)
}

/// 比对游戏目录已投放的代理 DLL 与随包新版 SHA-256；非本程序代理不误报。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn check_proxy_outdated(
    bin: &Path,
    src13: Option<&Path>,
    src14: Option<&Path>,
) -> (bool, Option<String>) {
    let dst13 = bin.join(PROXY_DLLS[0]);
    if !dst13.is_file() || !file_is_own_proxy(&dst13) {
        return (false, None);
    }
    if let Some(s13) = src13 {
        if let (Ok(h_dst), Ok(h_src)) = (sha256_file(&dst13), sha256_file(s13)) {
            if h_dst != h_src {
                return (
                    true,
                    Some("游戏目录中的 xinput1_3.dll 为旧版代理，建议立即更新以启用可逆反 Steam Input Hook 与兼容回退".to_string()),
                );
            }
        }
    }
    if let Some(s14) = src14 {
        let dst14 = bin.join(PROXY_DLLS[1]);
        if !dst14.is_file() {
            return (
                true,
                Some("游戏目录缺少 xinput1_4.dll，建议立即更新代理文件".to_string()),
            );
        }
        if file_is_own_proxy(&dst14) {
            if let (Ok(h_dst), Ok(h_src)) = (sha256_file(&dst14), sha256_file(s14)) {
                if h_dst != h_src {
                    return (
                        true,
                        Some("游戏目录中的 xinput1_4.dll 为旧版代理，建议立即更新".to_string()),
                    );
                }
            }
        }
    }
    (false, None)
}


pub(super) fn pad_backend_status_inner(host: &BotHost, app: &AppHandle, requested: Option<&str>) -> PadBackendStatus {
    let cfg = host.load_config();
    use v2_core::config::PadBackendKind;
    let selected = match requested {
        Some("Viiper") => PadBackendKind::Viiper,
        Some("XInputProxy") => PadBackendKind::XInputProxy,
        _ => cfg.pad.backend,
    };
    let backend = match selected {
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => "XInputProxy".to_string(),
        _ => "Viiper".to_string(),
    };
    let bin = locate_game_bin_dir(host);
    let proxy_path = bin.as_ref().map(|d| d.join(PROXY_DLLS[0]));
    let proxy_installed = proxy_path.as_ref().is_some_and(|p| p.is_file());
    // 不用 unwrap：proxy_installed 与 bin 的关系只存在于代码阅读者脑中，
    // 分支重排即 panic（P2-10）。用 if-let 把“有路径且文件存在 / 有目录但无文件 /
    // 连目录都没有”三态直接写出来。
    // Windows 分支里 `message.push` 改它；Linux 上该分支编译掉，`mut` 看似多余。
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut message = if let Some(p) = proxy_path.as_ref().filter(|p| p.is_file()) {
        format!("代理 DLL 已投放：{}", p.display())
    } else if let Some(b) = bin.as_ref() {
        format!(
            "游戏目录里没有代理 DLL（{} 缺失）",
            b.join(PROXY_DLLS[0]).display()
        )
    } else {
        "未定位到游戏目录，无法确认代理是否已投放".to_string()
    };
    // 打开设置页就把旧 ini 的目标进程名修正掉（旧版写的 eFootball 缺 .exe，
    // 代理恒判“非目标”）。放在这里而不是只在启动门禁里：用户进设置页看
    // 手柄状态时就能修好，少一步“必须先点一次开始”。
    #[cfg(target_os = "windows")]
    let mut ini_repaired = false;
    #[cfg(target_os = "windows")]
    if proxy_installed && backend == "XInputProxy" {
        if let Some(bin) = bin.as_ref() {
            if let Some(tip) = ensure_proxy_ini(bin) {
                ini_repaired = true;
                message.push('\n');
                message.push_str(&tip);
            }
        }
    }
    #[cfg(windows)]
    let viiper_state = if backend == "Viiper" {
        use v2_input::viiper::{service_readiness, ServiceReadiness, SetupIssue};
        let (state, detail) = match service_readiness(crate::bot_host::bundled_viiper_path().as_deref()) {
            Ok(ServiceReadiness::Ready) => ("ready", "本地服务已响应。开始挂机时仍会核对虚拟手柄是否占用玩家 1。".into()),
            Ok(ServiceReadiness::OnDemand) => ("on_demand", "USB/IP 驱动已就绪。当前无需运行服务，开始挂机时自动启动。".into()),
            Err(issue) => (match &issue {
                SetupIssue::DriverMissing => "driver_missing",
                SetupIssue::BundledMissing => "bundle_missing",
                SetupIssue::ServiceUnavailable(_) => "service_error",
            }, issue.message()),
        };
        message = detail;
        Some(state)
    } else {
        None
    };
    #[cfg(not(windows))]
    let viiper_state = (backend == "Viiper").then_some("unsupported");
    // G1：4 行状态块（与 C# `MainWindow.Settings.cs` 的 `RefreshPadBackendState`
    // 同款文案；`backend_display` 用 `PadBackendInfo.DisplayName` 的原版展示名）。
    let backend_display = match selected {
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => "进程内代理（不占设备）".to_string(),
        _ => "VIIPER 虚拟手柄".to_string(),
    };
    let program_proxy = {
        #[cfg(target_os = "windows")]
        {
            match proxy_source(PROXY_DLLS[0], Some(app)) {
                Some(_) => "已就绪（随包自带的副本）".to_string(),
                None => "未找到（安装目录与程序目录都没有 xinput1_3.dll）".to_string(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            "仅 Windows 可用".to_string()
        }
    };
    let game_pids = v2_net::socket_map::game_pids();
    let game_running = !game_pids.is_empty();
    let (proxy_loaded, proxy_restart_required) = {
        #[cfg(target_os = "windows")]
        {
            if backend == "XInputProxy" {
                let (loaded, deployed_after_start) = crate::bot_host::settings_proxy_module(&game_pids);
                (loaded, game_running && (ini_repaired || deployed_after_start))
            } else {
                (None, false)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            (None, false)
        }
    };
    let game_window_mode = if game_running {
        inspect_game_window_mode()
    } else {
        None
    };
    let (proxy_outdated, proxy_outdated_reason) = {
        #[cfg(target_os = "windows")]
        {
            if proxy_installed {
                if let Some(b) = bin.as_ref() {
                    let s13 = proxy_source(PROXY_DLLS[0], Some(app));
                    let s14 = proxy_source(PROXY_DLLS[1], Some(app));
                    check_proxy_outdated(b, s13.as_deref(), s14.as_deref())
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            (false, None)
        }
    };
    PadBackendStatus {
        backend,
        viiper_state,
        proxy_installed,
        proxy_path: proxy_path.map(|p| p.to_string_lossy().into_owned()),
        message,
        backend_display,
        program_proxy,
        game_running,
        game_dir: bin.map(|d| d.to_string_lossy().into_owned()),
        proxy_outdated,
        proxy_outdated_reason,
        proxy_loaded,
        proxy_restart_required,
        game_window_mode,
    }
}

#[cfg(any(test, target_os = "windows"))]
pub(super) static PROXY_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A closed-file transaction in the destination volume. Keep the scratch directory
/// if recovery fails, so the error can name the original files' recovery location.
#[cfg(any(test, target_os = "windows"))]
pub(super) struct ProxyFileTransaction {
    pub(super) scratch: PathBuf,
    changes: Vec<(PathBuf, Option<PathBuf>)>,
    retain: bool,
}

#[cfg(any(test, target_os = "windows"))]
impl ProxyFileTransaction {
    pub(super) fn new(bin: &Path) -> Result<Self, String> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|e| e.to_string())?.as_nanos();
        let scratch = bin.join(format!(".eb-proxy-{}-{nonce}", std::process::id()));
        fs::create_dir(&scratch).map_err(|e| format!("创建代理暂存目录失败：{e}"))?;
        Ok(Self { scratch, changes: vec![], retain: false })
    }

    pub(super) fn backup_foreign(&mut self, bin: &Path, name: &str, force: bool) -> Result<PathBuf, String> {
        let dst = bin.join(name);
        let mut bak = bin.join(format!("{name}.bak"));
        if proxy_regular_file(&bak)? {
            if !force {
                return Err(format!("{name} 不属于当前代理且已有备份，请从更新弹窗选择备份并覆盖"));
            }
            let suffix = self.scratch.file_name().ok_or("缺少事务编号")?.to_string_lossy();
            bak = bin.join(format!("{name}{suffix}.bak"));
            if proxy_regular_file(&bak)? {
                return Err(format!("备份名称冲突：{}", bak.display()));
            }
        }
        let pending = self.scratch.join(format!("{name}.backup"));
        fs::copy(&dst, &pending).map_err(|e| format!("备份 {name} 失败：{e}"))?;
        verify_sha256(&pending, &sha256_file(&dst)?, name)?;
        self.replace(&bak, Some(&pending))?;
        Ok(bak)
    }

    /// `staged` has already been written/verified. Nothing is written directly
    /// to the destination, and the previous file survives until commit.
    pub(super) fn replace(&mut self, dst: &Path, staged: Option<&Path>) -> Result<(), String> {
        let old = if proxy_regular_file(dst)? {
            let old = self.scratch.join(format!("previous-{}", self.changes.len()));
            fs::rename(dst, &old).map_err(|e| format!("移动原文件 {} 失败：{e}", dst.display()))?;
            Some(old)
        } else {
            None
        };
        self.changes.push((dst.to_path_buf(), old));
        if let Some(staged) = staged {
            fs::rename(staged, dst).map_err(|e| format!("写入 {} 失败：{e}", dst.display()))?;
        }
        Ok(())
    }

    pub(super) fn finish(mut self, result: Result<(), String>) -> Result<(), String> {
        let Err(error) = result else { return Ok(()) };
        let mut failures = Vec::new();
        for (dst, old) in self.changes.iter().rev() {
            let restored = (|| -> Result<(), String> {
                if proxy_regular_file(dst)? {
                    fs::remove_file(dst).map_err(|e| e.to_string())?;
                }
                if let Some(old) = old {
                    fs::rename(old, dst).map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            if let Err(err) = restored {
                failures.push(format!("{}: {err}", dst.display()));
            }
        }
        if failures.is_empty() {
            Err(format!("{error}；未完成的代理操作已回滚"))
        } else {
            self.retain = true;
            Err(format!("{error}；部分文件无法回滚：{}；请保留恢复目录 {}", failures.join("；"), self.scratch.display()))
        }
    }
}

#[cfg(any(test, target_os = "windows"))]
impl Drop for ProxyFileTransaction {
    fn drop(&mut self) {
        if !self.retain {
            let _ = fs::remove_dir_all(&self.scratch);
        }
    }
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn proxy_regular_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(format!("不是普通文件，未修改：{}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("检查 {} 失败：{e}", path.display())),
    }
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn proxy_owned(path: &Path, receipt: &Path, bundled: Option<&Path>) -> Result<bool, String> {
    if !proxy_regular_file(path)? {
        return Ok(false);
    }
    let actual = sha256_file(path)?;
    if proxy_regular_file(receipt)? {
        let expected = fs::read(receipt).map_err(|e| format!("读取代理安装记录失败：{e}"))?;
        // Invalid bytes cannot establish ownership. The forced installer backs
        // this file up, while removal still requires proof of ownership.
        return Ok(std::str::from_utf8(&expected).is_ok_and(|s| s.trim() == actual));
    }
    // Compatibility: an older install without an ownership record is accepted
    // only if its bytes exactly match the current packaged proxy.
    Ok(bundled.and_then(|src| sha256_file(src).ok()).is_some_and(|digest| digest == actual))
}


// Only validate the assistant's bundled sources. Legacy game files still
// follow the existing backup and rollback rules.
fn check_proxy_pair(expected: [Option<&str>; 2], actual: [&str; 2]) -> Result<(), String> {
    if expected != [Some(actual[0]), Some(actual[1])] || actual[0] == actual[1] {
        return Err("手柄代理文件缺失或版本不匹配，请修复安装包。游戏目录未更改。".into());
    }
    Ok(())
}

#[test]
fn proxy_pair_requires_both_original_variants() {
    let pair = [Some("13"), Some("14")];
    assert!(check_proxy_pair(pair, ["13", "14"]).is_ok());
    assert!(check_proxy_pair(pair, ["14", "13"]).is_err());
    assert!(check_proxy_pair(pair, ["13", "old"]).is_err());
    assert!(check_proxy_pair([Some("13"), None], ["13", "14"]).is_err());
    assert!(check_proxy_pair([Some("13"); 2], ["13"; 2]).is_err());
}

pub(super) fn proxy_install_inner(
    host: &BotHost,
    app: &AppHandle,
    game_dir: Option<&str>,
    force_backup: bool,
) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app, game_dir, force_backup);
        Err("投放代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let src13 = proxy_source(PROXY_DLLS[0], Some(app))
            .ok_or("缺少 xinput1_3.dll，请修复安装包。游戏目录未更改。")?;
        let src14 = proxy_source(PROXY_DLLS[1], Some(app));
        let bundled = [option_env!("PAD13_SHA"), option_env!("PAD14_SHA")];
        let verify_pair = !cfg!(debug_assertions) || cfg!(feature = "embed-resources") || bundled.iter().any(Option::is_some);
        if verify_pair {
            let other = src14.as_deref().ok_or("缺少 xinput1_4.dll，请修复安装包。游戏目录未更改。")?;
            check_proxy_pair(bundled, [&sha256_file(&src13)?, &sha256_file(other)?])?;
        }
        let bin = match game_dir {
            Some(dir) => {
                let dir = PathBuf::from(dir);
                if dir.join(GAME_EXE).is_file() {
                    dir
                } else if let Some(found) = find_game_exe_near(&dir) {
                    // parent() 只对根路径返回 None，实测到不了，但不要 unwrap。
                    found.parent().map(|p| p.to_path_buf()).ok_or_else(|| {
                        format!("定位到游戏 exe（{}）但无法取其父目录", found.display())
                    })?
                } else {
                    return Err(format!(
"指定目录里找不到 {GAME_EXE}（要选 Binaries\\Win64 本身或游戏根目录）：{dir}",
dir = dir.display()
));
                }
            }
            None => locate_game_bin_dir(host).ok_or(
                "未定位到游戏目录：请先启动一次游戏，或用 game_dir 手动指定 Binaries\\Win64 目录"
                    .to_string(),
            )?,
        };
        // xinput1_4 缺源时旧代码直接跳过、成功文案只字不提：只读
        // xinput1_4.dll 的启动方式下代理根本不生效，排查会被“已投放”带偏（P2-30）。
        let missing14 = src14.is_none();
        let mut sources = vec![(src13, PROXY_DLLS[0])];
        if let Some(s14) = src14 {
            sources.push((s14, PROXY_DLLS[1]));
        }
        let _guard = PROXY_FILE_LOCK.lock().map_err(|_| "代理文件锁异常")?;
        let mut txn = ProxyFileTransaction::new(&bin)?;
        let result = (|| -> Result<(), String> {
            for (src, name) in sources {
                let dst = bin.join(name);
                let receipt = bin.join(format!("{name}.eb-installed"));
                let staged = txn.scratch.join(name);
                fs::copy(&src, &staged).map_err(|e| format!("暂存 {name} 失败：{e}"))?;
                let digest = sha256_file(&src)?;
                verify_sha256(&staged, &digest, name)?;
                if verify_pair && bundled[usize::from(name == PROXY_DLLS[1])] != Some(digest.as_str()) {
                    return Err(format!("{name} 在安装期间发生变化，已中止安装"));
                }
                let owned_or_legacy =
                    proxy_owned(&dst, &receipt, Some(&src))? || is_legacy_own_proxy_dll(&dst);
                if proxy_regular_file(&dst)? && !owned_or_legacy {
                    txn.backup_foreign(&bin, name, force_backup)?;
                }
                let pending_receipt = txn.scratch.join(format!("{name}.receipt"));
                fs::write(&pending_receipt, digest).map_err(|e| format!("暂存代理安装记录失败：{e}"))?;
                txn.replace(&dst, Some(&staged))?;
                txn.replace(&receipt, Some(&pending_receipt))?;
            }
            let ini_path = bin.join(PROXY_INI);
            if !proxy_regular_file(&ini_path)? {
                let ini = format!(
                    "[proxy]\nTargetProcess={PROXY_TARGET_PROCESS}\nTargetId=1\nSharedName={PAD_SHARED_NAME}\nEnable=1\nLog=1\nCounterHook=1\nHeartbeatTimeoutMs=1500\n"
                );
                let staged = txn.scratch.join(PROXY_INI);
                fs::write(&staged, ini).map_err(|e| format!("暂存 {PROXY_INI} 失败：{e}"))?;
                txn.replace(&ini_path, Some(&staged))?;
            }
            Ok(())
        })();
        txn.finish(result)?;
        Ok(OkMessage {
            ok: true,
            message: format!(
                "已投放到游戏目录：{}（请完全退出游戏后重新启动）{}",
                bin.display(),
                if missing14 {
                    "；注意：未找到 xinput1_4.dll 源，只投放了 xinput1_3.dll——只读 xinput1_4.dll 的启动方式下代理不会生效，请补齐安装包/程序目录里的 xinput1_4.dll 后重新投放"
                } else {
                    ""
                }
            ),
        })
    }
}


pub(super) fn proxy_remove_inner(host: &BotHost, app: &AppHandle) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (host, app);
        Err("撤回代理 DLL 仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(bin) = locate_game_bin_dir(host) else {
            return Err("未定位到游戏目录：请先启动一次游戏".to_string());
        };
        let _guard = PROXY_FILE_LOCK.lock().map_err(|_| "代理文件锁异常")?;
        let mut removed = Vec::new();
        let mut retained = Vec::new();
        let mut txn = ProxyFileTransaction::new(&bin)?;
        let result = (|| -> Result<(), String> {
            for name in PROXY_DLLS {
                let dst = bin.join(name);
                let bak = bin.join(format!("{name}.bak"));
                let receipt = bin.join(format!("{name}.eb-installed"));
                let source = proxy_source(name, Some(app));
                if !proxy_owned(&dst, &receipt, source.as_deref())? && !is_legacy_own_proxy_dll(&dst) {
                    if proxy_regular_file(&dst)? {
                        retained.push(name);
                    }
                    continue;
                }
                let pending_restore = if proxy_regular_file(&bak)? && !is_own_proxy_dll(&bak) {
                    let staged = txn.scratch.join(format!("{name}.restore"));
                    fs::copy(&bak, &staged).map_err(|e| format!("暂存 {name} 原始备份失败：{e}"))?;
                    verify_sha256(&staged, &sha256_file(&bak)?, name)?;
                    Some(staged)
                } else {
                    None
                };
                txn.replace(&dst, pending_restore.as_deref())?;
                if pending_restore.is_some() {
                    txn.replace(&bak, None)?;
                }
                txn.replace(&receipt, None)?;
                removed.push(name);
            }
            Ok(())
        })();
        txn.finish(result)?;
        // INI and log may have predated this installation; leave them intact.
        let retained_note = if retained.is_empty() { String::new() } else {
            format!("；未动无法确认归属的 {}", retained.join("、"))
        };
        if removed.is_empty() {
            Ok(OkMessage {
                ok: false,
                message: format!("没有可确认由本程序投放的代理 DLL{retained_note}"),
            })
        } else {
            Ok(OkMessage {
                ok: true,
                message: format!("已撤回代理：{}（{}）{retained_note}", removed.join("、"), bin.display()),
            })
        }
    }
}

