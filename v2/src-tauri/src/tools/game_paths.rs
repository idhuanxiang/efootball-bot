use super::*;

/// 用系统默认方式打开文件/目录/URL（Windows 用 explorer，Linux 用 xdg-open）。
pub(super) fn open_with_system(target: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开失败：{e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开失败（xdg-open 不可用？）：{e}"))?;
        Ok(())
    }
}

// HTTP 请求走进程内 ureq（`crate::http_client`）：原来这里调 `curl` 子进程，
// Windows 上没加 `CREATE_NO_WINDOW`，每次请求都闪一个空白 `curl.exe`
// 控制台窗口（真机截图实锤）。`curl_get` / `curl_post_json` / 下载
// 已分别由 `http_client::http_get` / `http_post_json` / `http_download`
// 接替；本文件只留 `download_with_progress` 的进度事件包装。


/// 模型目录：进程内配置里的 `ModelsDir`（历史段名 `VisionSidecar`） 优先，否则 exe 旁 models
///（与 `worker_loop_windows` 的口径一致）。
#[cfg(not(target_os = "windows"))]
pub(super) fn models_dir(host: &BotHost) -> PathBuf {
    let cfg = host.load_config();
    if !cfg.vision_runtime.models_dir.trim().is_empty() {
        return PathBuf::from(&cfg.vision_runtime.models_dir);
    }
    let data_dir = host.data_dir();
    data_dir
        .parent()
        .map(|p| p.join("models"))
        .unwrap_or_else(|| data_dir.join("models"))
}

/// `exe` 同级目录（代理 DLL 源、日志目录定位用）。
pub(super) fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

// ---------------------------------------------------------------------------
// 游戏路径定位（与 C# `GameSettingsLocator` 同链路，减去“运行中进程”一级：
// v2 不引 Win32 进程映像 API；进程级定位待 Windows 实机验证时再补）
// ---------------------------------------------------------------------------

/// 从 `start` 起向上逐级找游戏本体 exe，最多向上 6 级（C# `FindGameExeNear`）。
#[cfg(target_os = "windows")]
pub(super) fn find_game_exe_near(start: &Path) -> Option<PathBuf> {
    const RELATIVES: &[&[&str]] = &[
        &["eFootball.exe"],
        &["Binaries", "Win64", "eFootball.exe"],
        &["eFootball", "Binaries", "Win64", "eFootball.exe"],
        &[
            "eFootball",
            "eFootball",
            "Binaries",
            "Win64",
            "eFootball.exe",
        ],
    ];
    let mut dir = Some(start.to_path_buf());
    for _depth in 0..6 {
        let Some(d) = dir else { break };
        for rel in RELATIVES {
            let mut cand = d.clone();
            for part in *rel {
                cand.push(part);
            }
            if cand.is_file() {
                return Some(cand);
            }
        }
        // 非常规嵌套：在“像游戏根目录”的一级做限深递归兜底。
        if d.file_name().is_some_and(|n| n == "eFootball")
            || d.join("LauncherPatcher.exe").is_file()
        {
            if let Some(found) = search_exe_bounded(&d, GAME_EXE, 5) {
                return Some(found);
            }
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    None
}

/// 限深广度搜索 exe（跳过 pak/cpk 资源目录；C# `SearchExeBounded`）。
#[cfg(target_os = "windows")]
pub(super) fn search_exe_bounded(root: &Path, exe_name: &str, max_depth: usize) -> Option<PathBuf> {
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    while let Some((dir, depth)) = queue.pop_front() {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
        if depth >= max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_lowercase();
            if matches!(lower.as_str(), "pak" | "cpk" | "paks" | "content") {
                continue;
            }
            queue.push_back((entry.path(), depth + 1));
        }
    }
    None
}

/// 从 `start` 起向上逐级找设置工具（`Settings.exe` 或
/// `SettingTool\Settings.exe`，C# `FindSettingsNear`）。
#[cfg(target_os = "windows")]
pub(super) fn find_settings_near(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start.to_path_buf());
    for _depth in 0..6 {
        let Some(d) = dir else { break };
        let plain = d.join(SETTINGS_EXE);
        if plain.is_file() {
            return Some(plain);
        }
        let sub = d.join("SettingTool").join(SETTINGS_EXE);
        if sub.is_file() {
            return Some(sub);
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    None
}

/// Steam 库目录：注册表 `HKCU\Software\Valve\Steam\SteamPath` + 解析
/// `libraryfolders.vdf`（Windows-only；Linux 返回空）。
/// 注册表直读（`RegOpenKeyExW` / `RegQueryValueExW`，范式见
/// `v2-input` 的 `vigem.rs`）：旧实现调 `reg.exe` 查询，启动期会被安全
/// 策略拦截，且要解析命令行文本输出；直读行为不变（只认 `REG_SZ`）。
#[cfg(target_os = "windows")]
pub(super) fn steam_libraries() -> Vec<PathBuf> {
    let mut libs: Vec<PathBuf> = Vec::new();
    let Some(steam_dir) = read_steam_path() else {
        return libs;
    };
    libs.push(steam_dir.clone());
    let vdf = steam_dir.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(&vdf) {
        for line in text.lines() {
            if let Some(p) = parse_vdf_path_line(line) {
                let pb = PathBuf::from(p);
                if pb.is_dir() && !libs.contains(&pb) {
                    libs.push(pb);
                }
            }
        }
    }
    libs
}

/// 读 Steam 安装目录（`HKCU\Software\Valve\Steam\SteamPath`，`REG_SZ`）。
/// 键/值不存在、类型不是 `REG_SZ`、值为空时返回 `None`（调用方按“无 Steam
/// 库”处理，与旧 `reg query` 文本解析找不到 `REG_SZ` 行的口径一致）。
/// Steam 写的是正斜杠路径，这里与旧实现一样转成反斜杠。
#[cfg(target_os = "windows")]
pub(super) fn read_steam_path() -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let subkey = wide(r"Software\Valve\Steam");
    let value_name = wide("SteamPath");
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut size_bytes = (buf.len() * 2) as u32;
    let mut value_type = REG_SZ;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size_bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status != ERROR_SUCCESS || value_type != REG_SZ {
        return None;
    }
    let n = ((size_bytes as usize) / 2).min(buf.len());
    decode_reg_sz(&buf[..n]).map(|v| PathBuf::from(v.replace('/', "\\")))
}

/// `&str` → NUL 结尾的 UTF-16（注册表 API 入参用；与 `vigem.rs` 的 `wide` 同款）。
#[cfg(target_os = "windows")]
pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 解码 `REG_SZ` 的 UTF-16 单元：首个 NUL 处截断、去首尾空白；空值返回 `None`。
/// 纯函数（Linux 单测可覆盖；Windows 上供 `read_steam_path` 用）。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn decode_reg_sz(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..end]);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// 游戏窗口未找到时的 note 文案（纯函数，可单测；`game_found` 改成“运行窗口”
/// 口径后，exe 在磁盘上但窗口没起来时不能再报“未定位到游戏本体”）：
/// - 窗口最小化 → 提示先还原；
/// - exe 已定位但窗口未运行 → 说明游戏可能未启动；
/// - exe 也没定位到 → 沿用旧文案“未定位到游戏本体”。
pub(super) fn game_not_found_note(game_exe_found: bool, minimized: bool) -> &'static str {
    if minimized {
        "游戏窗口已最小化，请先还原窗口"
    } else if game_exe_found {
        "游戏已安装（eFootball.exe 已定位）但未找到运行中的游戏窗口（游戏可能未启动）"
    } else {
        "未定位到游戏本体（eFootball.exe）"
    }
}

/// 解析 `libraryfolders.vdf` 里 `"path" "D:\\SteamLibrary"` 的行（C# 同款）。
/// 按引号切分取第二个引号串，再反转义 `\\` / `\"`。
#[cfg(any(test, target_os = "windows"))]
pub(super) fn parse_vdf_path_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.to_lowercase().starts_with("\"path\"") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('"').collect();
    // ["", "path", " ", "<value>", ...]
    let value = parts.get(3)?;
    if value.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('\\') => {
                    out.push('\\');
                    chars.next();
                }
                Some('"') => {
                    out.push('"');
                    chars.next();
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// 定位游戏本体 exe：① 配置里记的 Settings.exe 所在目录向上找；
/// ② Steam 库（注册表 + vdf）；③ Steam 默认路径。
/// Linux 返回 `None`（无 Steam 注册表/默认路径可扫）。
pub(super) fn locate_game_exe(host: &BotHost) -> Option<PathBuf> {
    locate_game_exe_with_cfg(&host.load_config())
}

/// 按配置定位游戏本体（`locate_game_exe` 的配置版；重启流程里没有 `&BotHost`，
/// 直接用已读到的配置）。
pub(super) fn locate_game_exe_with_cfg(cfg: &AppConfig) -> Option<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cfg;
        None
    }
    #[cfg(target_os = "windows")]
    {
        if !cfg.game_paths.intl_settings_tool.trim().is_empty() {
            let hint = PathBuf::from(&cfg.game_paths.intl_settings_tool);
            if let Some(dir) = hint.parent() {
                if let Some(found) = find_game_exe_near(dir) {
                    return Some(found);
                }
            }
        }
        for lib in steam_libraries() {
            let root = lib.join("steamapps").join("common").join("eFootball");
            if let Some(found) = find_game_exe_near(&root) {
                return Some(found);
            }
        }
        // Steam 默认安装路径：只认环境变量（系统盘不一定是 C 盘）；
        // 环境变量也读不到时诚实返回 None，不再硬编码 `C:\Program Files (x86)`（P2-24）。
        // 注册表 + libraryfolders.vdf 一级在上面 `steam_libraries()` 里已经查过，
        // 这里只是“默认路径”最后一级兜底。
        let fallback = std::env::var("ProgramFiles(x86)")
            .or_else(|_| std::env::var("ProgramFiles"))
            .ok()
            .map(PathBuf::from)
            .map(|pf| {
                pf.join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("eFootball")
            })?;
        find_game_exe_near(&fallback)
    }
}

/// 定位设置工具：① 配置里记的路径（文件还在就用）；② 游戏 exe 目录向上找。
#[cfg(target_os = "windows")]
pub(super) fn locate_settings_exe(host: &BotHost) -> Option<PathBuf> {
    let cfg = host.load_config();
    let remembered = cfg.game_paths.intl_settings_tool.trim().to_string();
    if !remembered.is_empty() {
        let p = PathBuf::from(&remembered);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = locate_game_exe(host)?;
    let dir = exe.parent()?;
    find_settings_near(dir)
}

/// 游戏真正加载 DLL 的目录（exe 所在目录，即 `...\Binaries\Win64`）。
/// R1-①：启动门禁（bot_host `check_pad_backend_gate`）要读它，改为 `pub(crate)`。
pub(crate) fn locate_game_bin_dir(host: &BotHost) -> Option<PathBuf> {
    locate_game_exe(host)?.parent().map(|p| p.to_path_buf())
}


/// 拉起游戏（G11/G35 共用；C# `PreMatchTool.LaunchGame` 同款口径）：
/// Steam 链路优先，等进程出现；协议未注册时回退 exe 直启。
/// 两条路都走不通时返回 Err。`cfg` 由调用方传入（重启流程里没有 `&BotHost`）。
pub(crate) fn try_launch_game(cfg: &AppConfig) -> Result<String, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cfg;
        Err("启动游戏仅支持 Windows（Steam/游戏本体均不在当前平台）".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use crate::restart;
        if restart::is_game_running() {
            return Ok("游戏已在运行。".to_string());
        }

        use windows::core::{w, PCWSTR};
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

        let uri: Vec<u16> = format!("steam://rungameid/{STEAM_APP_ID}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let request = unsafe {
            let apartment = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let result = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(uri.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if apartment.is_ok() {
                CoUninitialize();
            }
            result
        };
        if request.0 as isize > 32 {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < deadline {
                if restart::is_game_running() {
                    return Ok("已通过 Steam 启动游戏。".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            return Ok("已请求 Steam 启动。若游戏窗口迟迟未出现，请查看 Steam 的登录或更新提示。".to_string());
        }

        let Some(exe) = locate_game_exe_with_cfg(cfg) else {
            return Err(
                "未定位到游戏本体（eFootball.exe），且 Steam 协议未注册：请确认已安装 Steam 版 eFootball"
                    .to_string(),
            );
        };
        Command::new(&exe)
            .current_dir(exe.parent().ok_or("游戏路径没有父目录")?)
            .spawn()
            .map_err(|e| format!("启动游戏失败：{e}"))?;
        Ok("已启动游戏，正在等待游戏窗口。".to_string())
    }
}


pub(super) fn open_game_settings_inner(host: &BotHost) -> Result<OkMessage, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = host;
        Err("打开游戏设置工具仅支持 Windows".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        let Some(settings) = locate_settings_exe(host) else {
            return Err(
                "未定位到游戏设置工具（Settings.exe）：请先启动一次游戏，或在设置里手动指定路径"
                    .to_string(),
            );
        };
        Command::new(&settings)
            .spawn()
            .map_err(|e| format!("打开设置工具失败：{e}"))?;
        Ok(OkMessage {
            ok: true,
            message: format!("已打开游戏设置工具：{}", settings.display()),
        })
    }
}


pub(super) fn open_game_dir_inner(host: &BotHost) -> Result<OkMessage, String> {
    let Some(exe) = locate_game_exe(host) else {
        return Err("未定位到游戏本体（eFootball.exe），打不开游戏目录".to_string());
    };
    let dir = exe.parent().ok_or("游戏路径没有父目录")?;
    open_with_system(&dir.to_string_lossy())?;
    Ok(OkMessage {
        ok: true,
        message: format!("已打开游戏目录：{}", dir.display()),
    })
}


/// 通用打开文件/文件夹（`open_path`）：`reveal=true` 时在文件管理器中
/// 定位文件（Windows 用 `explorer /select,`；Linux 退到打开父目录）。
#[cfg(any(target_os = "windows", test))]
pub(super) fn normalize_explorer_path(path: &str) -> String {
    path.replace('/', "\\")
}

