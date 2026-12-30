use super::*;

// ---------------------------------------------------------------------------
// 就绪检查 / 游戏启动类
// ---------------------------------------------------------------------------

/// 就绪检查（`get_readiness`）。
/// Windows 上做真实检测；Linux 上做不到的项返回 false，并在 note 中注明
/// “当前平台不支持检测”，不返回编造的 true。
pub(super) const READINESS_TTL: Duration = Duration::from_secs(15);

/// 同进程只允许一次实际设备探测。15 秒缓存按配置和游戏窗口失效；
/// 手动检测绕过已有缓存，但可共享尚未完成的同条件探测。
pub(super) type ReadinessKey = (PathBuf, Option<isize>, bool, (bool, bool), String);
pub(super) static READINESS_CACHE: readiness_probe::ProbeCache<ReadinessKey, Readiness> =
    readiness_probe::ProbeCache::new();

pub(super) fn readiness_cached(
    host: &BotHost,
    app: Option<&AppHandle>,
    requested: Instant,
    force: bool,
) -> Readiness {
    READINESS_CACHE.get(requested, force, READINESS_TTL, || {
        let cfg = host.load_config();
        #[cfg(target_os = "windows")]
        let hwnd = find_game_window().map(|h| h.0 as isize);
        #[cfg(not(target_os = "windows"))]
        let hwnd = None;
        #[cfg(target_os = "windows")]
        let minimized = hwnd.is_none() && game_window_minimized();
        #[cfg(not(target_os = "windows"))]
        let minimized = false;
        let pending = window_recovery_pending(host);
        let key = (
            host.data_dir().to_path_buf(), hwnd, minimized, pending,
            serde_json::to_string(&cfg).unwrap_or_default(),
        );
        (key, (cfg, (hwnd, minimized), pending))
    }, |(cfg, window, pending)| readiness_inner(host, app, &cfg, window, pending))
}


// A live worker legitimately owns recovery journals; only advertise them as
// outstanding recovery work when no session/rotation/update is in progress.
fn window_recovery_pending(host: &BotHost) -> (bool, bool) {
    #[cfg(target_os = "windows")]
    {
        let s = host.status();
        if !s.running && !s.stop_pending && !s.steam_rotation_active
            && matches!(s.session_phase, "idle" | "failed")
        {
            return (crate::parker::recovery_pending(host.data_dir()),
                    crate::window720::recovery_pending(host.data_dir()));
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = host;
    (false, false)
}

fn pending_window_note(pending: (bool, bool)) -> Option<&'static str> {
    match pending {
        (true, true) => Some("停靠与原窗口恢复记录待核验，请使用「窗口防卡死」按顺序恢复；找到游戏窗口不代表已恢复"),
        (true, false) => Some("停靠恢复记录待核验，请使用「窗口防卡死」恢复并核验"),
        (false, true) => Some("原游戏窗口恢复记录待核验，请使用「窗口防卡死」恢复并核验"),
        _ => None,
    }
}

#[test]
fn pending_window_note_distinguishes_recovery_stages() {
    assert!(pending_window_note((false,false)).is_none());
    assert!(pending_window_note((true,false)).unwrap().contains("停靠"));
    assert!(pending_window_note((false,true)).unwrap().contains("原游戏窗口"));
    assert!(pending_window_note((true,true)).unwrap().contains("按顺序"));
}

/// `get_readiness` 的核心逻辑（无 State，可单测）。
///
/// `game_found` 的口径是**运行中的游戏窗口**（Windows 上
/// `find_game_window()` 是否找得到），不是磁盘上有没有 `eFootball.exe`：
/// 前端把这一位显示为“游戏窗口”（`StatusBar` / `HomePage` 的“未找到游戏
/// 窗口”文案也是这个语义）。磁盘 exe 只用于手柄代理 DLL 定位与
/// “游戏装没装”的区分（见 `game_not_found_note`）。
pub(super) fn readiness_inner(
    host: &BotHost,
    app: Option<&AppHandle>,
    cfg: &AppConfig,
    window: (Option<isize>, bool),
    pending_window: (bool, bool),
) -> Readiness {
    let game_exe = locate_game_exe_with_cfg(cfg);
    #[cfg(target_os = "windows")]
    let (game_hwnd, minimized) = window;
    #[cfg(not(target_os = "windows"))]
    let _ = window;
    #[cfg(target_os = "windows")]
    let game_found = game_hwnd.is_some();
    #[cfg(not(target_os = "windows"))]
    let game_found = game_exe.is_some();
    let mut notes: Vec<String> = Vec::new();
    if let Some(note) = pending_window_note(pending_window) {
        notes.push(note.into());
    }

    // 手柄：Viiper 看驱动是否安装；XInputProxy 看游戏目录里是否已有代理 DLL
    //（或程序目录有可投放的源）。Linux 无法检测。
    #[cfg(target_os = "windows")]
    let (pad_ok, pad_label, pad_detail) = {
        use v2_core::config::PadBackendKind;
        use v2_input::viiper::{service_readiness, ServiceReadiness, SetupIssue};
        match cfg.pad.backend {
            PadBackendKind::Viiper => match service_readiness(crate::bot_host::bundled_viiper_path().as_deref()) {
                Ok(ServiceReadiness::Ready) => (true, "VIIPER 已连接", Some("本地服务已响应；开始挂机时仍会核对玩家 1。".to_string())),
                Ok(ServiceReadiness::OnDemand) => (true, "VIIPER 待启动", Some("USB/IP 驱动已就绪；开始挂机时自动启动内置服务。".to_string())),
                Err(issue) => {
                    let label = match &issue {
                        SetupIssue::DriverMissing => "USB/IP 驱动",
                        _ => "VIIPER 异常",
                    };
                    let detail = issue.message();
                    notes.push(detail.clone());
                    (false, label, Some(detail))
                }
            },
            PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
                // R1-①：只认“代理 DLL 已在游戏目录里”——程序目录旁边的源文件
                // 游戏加载不到，之前把它也算 OK 是复验 §六-1 里“手柄驱动绿点
                // 但无输入”的误报来源；未投放时在 note 里明说原因。
                let bin = game_exe.as_ref().and_then(|e| e.parent());
                let installed = bin.is_some_and(|d| d.join(PROXY_DLLS[0]).is_file());
                let detail = if installed {
                    None
                } else {
                    let detail = if bin.is_none() {
                        "未定位到游戏目录，无法确认代理 DLL 是否已投放"
                    } else if proxy_source(PROXY_DLLS[0], app).is_some() {
                        "代理 DLL 未投放（安装目录自带源文件，可一键投放）"
                    } else {
                        "代理 DLL 未投放：游戏目录里没有 xinput1_3.dll"
                    }.to_string();
                    notes.push(detail.clone());
                    Some(detail)
                };
                (installed, "XInput 代理", detail)
            }
        }
    };
    #[cfg(not(target_os = "windows"))]
    let (pad_ok, pad_label, pad_detail) = {
        let detail = "手柄检测仅适用于 Windows".to_string();
        notes.push(detail.clone());
        (false, "手柄", Some(detail))
    };

    // C# parity: this lamp reports Windows WGC support only. The game
    // window has its own indicator; real frame health belongs to the worker/preview.
    #[cfg(target_os = "windows")]
    let capture_ok = {
        let supported = v2_vision::wgc_is_supported();
        if !supported {
            notes.push("当前 Windows 环境不支持 WGC 后台捕获；实际取帧状态请在实时画面查看".to_string());
        }
        supported
    };
    #[cfg(not(target_os = "windows"))]
    let capture_ok = {
        notes.push("后台捕获支持检测仅适用于 Windows".to_string());
        false
    };

    // OCR：只查模型文件在不在（平台无关的文件检查，不跑推理）。
    #[cfg(target_os = "windows")]
    let models = crate::bot_host::resolve_models_dir(&cfg.vision_runtime.models_dir, host.data_dir());
    #[cfg(not(target_os = "windows"))]
    let models = models_dir(host);
    let yolo = models.join("yolo").join("yolo26n.onnx");
    let det_fp32 = models.join("v6").join("PP-OCRv6_det_small.onnx");
    let rec_fp32 = models.join("v6").join("PP-OCRv6_rec_small.onnx");
    let det_int8 = models.join("v6").join("int8").join("PP-OCRv6_det_small_int8.onnx");
    let rec_int8 = models.join("v6").join("int8").join("PP-OCRv6_rec_small_int8.onnx");
    let dict = models.join("v6").join("ppocrv6_small_dict.txt");
    let ocr_ok = yolo.is_file() && (det_fp32.is_file() || det_int8.is_file()) && (rec_fp32.is_file() || rec_int8.is_file()) && dict.is_file();
    if !ocr_ok {
        notes.push(format!("OCR 模型不完整（{} 缺失）", models.display()));
    }

    let schedule_summary = if cfg.schedule.enabled {
        format!(
            "作息调度已启用：{}–{}，每日上限 {} 小时",
            cfg.schedule.start_time, cfg.schedule.end_time, cfg.schedule.daily_cap_hours
        )
    } else {
        "作息调度未启用".to_string()
    };
    if !game_found {
        #[cfg(target_os = "windows")]
        let note = game_not_found_note(game_exe.is_some(), minimized);
        #[cfg(not(target_os = "windows"))]
        let note = game_not_found_note(game_exe.is_some(), false);
        notes.push(note.to_string());
    }

    Readiness {
        pad_ok,
        pad_label,
        pad_detail,
        capture_ok,
        ocr_ok,
        game_found,
        schedule_summary,
        note: notes.join("；"),
    }
}

