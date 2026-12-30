#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bot_host;
mod delta_patch;
mod dwm_preview;
mod elevation;
mod embedded_assets;
mod fastgithub;
mod app_version;
mod file_log;
mod frame_ring;
mod gpu;
mod http_client;
mod lan_server;
#[cfg(any(windows, test))]
mod legacy_pad;
#[cfg(target_os = "windows")]
mod main_window_dpi;
mod notification;
mod notifier;
mod overlay;
mod parker;
#[cfg(windows)]
mod window720;
mod restart;
#[cfg(any(windows, test))]
mod steam_rotation;
mod sampling;
mod yolo_lab;
mod single_instance;
mod tools;
mod update_handoff;
/// 托盘最小化只在 Windows 编译（钩子在 Windows 真机循环里；Linux 是
/// 降级循环，引擎不会自停到这里）。
#[cfg(target_os = "windows")]
mod tray;

use std::time::{SystemTime, UNIX_EPOCH};

use bot_host::BotHost;
use tauri::Manager;

/// 关闭主窗口时只跑一次收尾（连点关闭会连进两次事件）。
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The old updater instance retains the singleton lock and its executable until
/// the replacement reports readiness; a simultaneous UI close cannot kill that watchdog.
pub(crate) fn begin_update_watch() -> bool {
    CLOSING.compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst,
        std::sync::atomic::Ordering::SeqCst).is_ok()
}

pub(crate) fn cancel_update_watch() {
    CLOSING.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// 关闭应用：先让宿主把后台线程、停靠、手柄都收干净，再退出进程。
///
/// 只调 `app.exit(0)` 是不够的：工作循环、独立预览、LAN 服务都是后台线程，
/// 直接杀进程会跳过停靠还原与手柄恢复（游戏窗口留在屏外）。而且只要还有
/// 别的窗口（预览/日志）没关，Tauri 的"最后一个窗口关闭即退出"就不会触发，
/// 进程会一直挂在任务管理器里。工作循环 join 最长 5s，所以放后台线程做。
fn shutdown_and_exit(app: &tauri::AppHandle) {
    if CLOSING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(host) = app.try_state::<BotHost>() {
            host.shutdown();
        }
        crate::audio::restore_game_audio_before_exit();
        app.exit(0);
    });
}

/// M0 IPC smoke test: returns `pong` plus the server-side unix timestamp.
#[tauri::command(rename_all = "snake_case")]
fn ping() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("pong {secs}")
}

/// 按 `Appearance.World` + `Appearance.Backdrop` 选窗口材质。
///
/// 对应 C# `ThemeManager.ApplyWindowBackdrop(preference, world)`：
/// 偏好决定想要 Acrylic 还是 Mica（`none` = 明确不要材质），世界再兜一层——
/// Glass 世界下 Mica 会被换成 Acrylic（Mica 是壁纸采样，跟“玻璃”观感冲突），
/// Fluent 世界下 Acrylic 换成 Mica。两者都没有时按世界给默认。
///
/// 2026-12-05 之前只读 `world`：主题对话框里切 Acrylic/Mica 存进配置
/// 却完全没效果（`Backdrop` 只在 set_config 里当变化触发条件）。
/// 失败静默：窗口保持旧材质，不挡保存/启动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackdropStrategy {
    None,
    /// Windows 11 22H2+ (Build >= 22621) native `DWMWA_SYSTEMBACKDROP_TYPE` value
    /// (`2 = DWMSBT_MAINWINDOW` Mica, `3 = DWMSBT_TRANSIENTWINDOW` Acrylic).
    Win11SystemBackdrop(i32),
    LegacyMica,
    LegacyAcrylic,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn choose_backdrop_strategy(
    build: Option<u32>,
    world: &str,
    backdrop: &str,
) -> BackdropStrategy {
    let glass = world.eq_ignore_ascii_case("Glass");
    let want = backdrop.trim().to_ascii_lowercase();
    if want == "none" {
        return BackdropStrategy::None;
    }
    let use_mica = match want.as_str() {
        "mica" | "tabbed" => !glass,
        "acrylic" => false,
        _ => !glass,
    };
    match build {
        Some(b) if b >= 22621 => BackdropStrategy::Win11SystemBackdrop(if use_mica { 2 } else { 3 }),
        Some(b) if b >= 22000 => {
            if use_mica {
                BackdropStrategy::LegacyMica
            } else {
                BackdropStrategy::LegacyAcrylic
            }
        }
        // Windows 10: `SetWindowCompositionAttribute` Acrylic causes severe drag lag
        // on many GPUs; only enable it if the user explicitly picked "acrylic".
        Some(_) => {
            if want == "acrylic" {
                BackdropStrategy::LegacyAcrylic
            } else {
                BackdropStrategy::None
            }
        }
        None => {
            if use_mica {
                BackdropStrategy::LegacyMica
            } else {
                BackdropStrategy::LegacyAcrylic
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn set_win11_system_backdrop(window: &tauri::WebviewWindow, backdrop_type: i32) -> Result<(), String> {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWM_SYSTEMBACKDROP_TYPE,
    };
    let hwnd = window.hwnd().map_err(|e| format!("取窗口句柄失败：{e}"))?;
    if backdrop_type != 1 {
        let dark: i32 = 1;
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            )
        };
    }
    let value = DWM_SYSTEMBACKDROP_TYPE(backdrop_type);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&value as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        )
        .map_err(|e| format!("DwmSetWindowAttribute 失败：{e}"))
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn apply_appearance_vibrancy(
    window: &tauri::WebviewWindow,
    world: &str,
    backdrop: &str,
) {
    let build = bot_host::windows_build_number();
    match choose_backdrop_strategy(build, world, backdrop) {
        BackdropStrategy::None => {
            let _ = window_vibrancy::clear_acrylic(window);
            let _ = window_vibrancy::clear_mica(window);
            if build.is_some_and(|b| b >= 22621) {
                let _ = set_win11_system_backdrop(window, 1); // DWMSBT_NONE
            }
        }
        BackdropStrategy::Win11SystemBackdrop(val) => {
            let _ = window_vibrancy::clear_acrylic(window);
            let _ = window_vibrancy::clear_mica(window);
            if set_win11_system_backdrop(window, val).is_err() {
                if val == 2 {
                    if window_vibrancy::apply_mica(window, Some(true)).is_err() {
                        let _ = window_vibrancy::apply_acrylic(window, None);
                    }
                } else {
                    let _ = window_vibrancy::apply_acrylic(window, None);
                }
            }
        }
        BackdropStrategy::LegacyMica => {
            if window_vibrancy::apply_mica(window, Some(true)).is_err() {
                let _ = window_vibrancy::apply_acrylic(window, None);
            }
        }
        BackdropStrategy::LegacyAcrylic => {
            let _ = window_vibrancy::apply_acrylic(window, None);
        }
    }
}

/// `--pad-config <pad-hide|pad-restore|tasks>`：提权计划任务的执行入口
///（与 C# `PadConfigJob` 同款；任务以 `/RL HIGHEST` 运行本 exe）。
/// 在建 Tauri 应用之前拦截：不建窗口、不跑前端，做完就退出。
/// 返回 `Some(exit_code)` 表示已处理，`None` 表示正常启动应用。
#[cfg(target_os = "windows")]
fn run_pad_config_mode() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--pad-config") {
        return None;
    }
    let mode = args.next().unwrap_or_default();
    let data_dir = bot_host::resolve_data_dir();
    let code = match mode.as_str() {
        "pad-hide" => run_pad_hide_job(&data_dir),
        "pad-restore" => run_pad_restore_job(&data_dir),
        "tasks" => {
            // 成功/失败都写进 pad-control.log，且点名是哪个任务没注册上
            //（只写“注册失败”排障时还得再查一遍 schtasks；复验 3 任务 4
            // 要求注册失败明说，不许静默当成功）。
            let ok = v2_input::ensure_pad_tasks_registered();
            let detail = if ok {
                "提权计划任务注册成功（EfootballBotV2PadHide / EfootballBotV2PadRestore）"
                    .to_string()
            } else if !v2_input::is_elevated() {
                "提权计划任务注册失败：当前进程未提权（--pad-config tasks 必须以管理员身份运行）"
                    .to_string()
            } else {
                let missing: Vec<&str> = [
                    (
                        v2_input::PAD_HIDE_TASK_NAME,
                        v2_input::task_registered(v2_input::PAD_HIDE_TASK_NAME),
                    ),
                    (
                        v2_input::PAD_RESTORE_TASK_NAME,
                        v2_input::task_registered(v2_input::PAD_RESTORE_TASK_NAME),
                    ),
                ]
                .iter()
                .filter(|(_, registered)| !registered)
                .map(|(name, _)| *name)
                .collect();
                if missing.is_empty() {
                    "提权计划任务注册失败（注册调用返回失败，但两个任务查询均已注册）".to_string()
                } else {
                    format!("提权计划任务注册失败：未注册：{}", missing.join("、"))
                }
            };
            v2_input::append_pad_control_log(&data_dir, "tasks", ok, &detail);
            i32::from(!ok)
        }
        _ => {
            eprintln!("未知的 --pad-config 模式：{mode}");
            2
        }
    };
    Some(code)
}

/// 任务侧 pad-hide：无凭证＝ONLOGON 触发的误调用，跳过（与 C# `RunPadHide` 同款）；
/// 未提权也跳过——任务本应以 /RL HIGHEST 运行，掉提权说明任务损坏，
/// 宿主侧下次提权运行会补注册，不在这里自触发（会无限递归触发任务）。
#[cfg(target_os = "windows")]
fn run_pad_hide_job(data_dir: &std::path::Path) -> i32 {
    if !v2_input::is_elevated() {
        v2_input::append_pad_control_log(data_dir, "pad-hide", false, "提权任务未提权运行，跳过");
        return 1;
    }
    if !v2_input::consume_hide_request(data_dir) {
        v2_input::append_pad_control_log(data_dir, "pad-hide", true, "无请求凭证，跳过");
        return 0;
    }
    match v2_input::hide_physical_pads(data_dir) {
        Ok(r) => {
            v2_input::append_pad_control_log(data_dir, "pad-hide", r.success, &r.message);
            i32::from(!r.success)
        }
        Err(e) => {
            v2_input::append_pad_control_log(data_dir, "pad-hide", false, &e.to_string());
            1
        }
    }
}

/// 任务侧 pad-restore：未提权跳过（同 pad-hide，不自触发）。
#[cfg(target_os = "windows")]
fn run_pad_restore_job(data_dir: &std::path::Path) -> i32 {
    if !v2_input::is_elevated() {
        v2_input::append_pad_control_log(
            data_dir,
            "pad-restore",
            false,
            "提权任务未提权运行，跳过",
        );
        return 1;
    }
    match v2_input::restore_physical_pads(data_dir) {
        Ok(r) => {
            v2_input::append_pad_control_log(data_dir, "pad-restore", r.success, &r.message);
            i32::from(!r.success)
        }
        Err(e) => {
            v2_input::append_pad_control_log(data_dir, "pad-restore", false, &e.to_string());
            1
        }
    }
}

fn main() {
    // Packaging smoke check: validate and extract portable resources without
    // opening the UI, acquiring a game session or sending controller input.
    if std::env::args().nth(1).as_deref() == Some("--verify-embedded-resources") {
        let code = match embedded_assets::ensure_extracted() {
            Ok(Some(_)) => 0,
            Ok(None) => 2,
            Err(err) => { eprintln!("{err}"); 1 }
        };
        std::process::exit(code);
    }
    std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
    // `--pad-config` 任务模式先拦截：提权子进程不建窗口、不跑前端。
    #[cfg(target_os = "windows")]
    if let Some(code) = run_pad_config_mode() {
        std::process::exit(code);
    }
    // Standard launches must never overlap. A replacement may overlap the
    // stopped old instance only after claiming its matching, one-time ticket.
    let args: Vec<_> = std::env::args().collect();
    let handoff = args.iter().position(|a| a == update_handoff::ARG);
    let got_lock = if let Some(index) = handoff {
        let valid = args.get(index + 1)
            .ok_or_else(|| std::io::Error::other("missing update nonce"))
            .and_then(|nonce| update_handoff::claim_startup(nonce, &tools::current_version()));
        if let Err(err) = valid {
            eprintln!("拒绝无效的更新接管：{err}");
            std::process::exit(2);
        }
        single_instance::acquire_update_handoff()
    } else if args.iter().any(|a| a == "--updated" || a == "--relaunch") {
        single_instance::acquire_waiting(15_000)
    } else {
        single_instance::acquire()
    };
    if !got_lock {
        single_instance::activate_existing();
        file_log::write("info", "已有一个实例在运行，本次启动已退出并把原窗口叫到前台");
        std::process::exit(0);
    }
    // No age-based backup deletion: a legacy launcher cannot distinguish
    // process creation from completed startup. Keep the backup for recovery.
    // G31 panic hook（主线程的最后一道网）：panic 时把 panic 文本 + 发生位置
    // 写进文件日志。先走默认钩子（stderr 仍有记录），再写文件；hook 内只调
    // `file_log::write`（它内部有锁、有降级，不会二次 panic），绝不碰
    // `BotHost` / `state` 锁（panic 时锁可能已毒化或正被持有）。
    // 注意：hook 只覆盖 Rust panic；worker 线程的 panic 由每拍 `catch_unwind`
    // 捕获后走终态行；Windows 原生崩溃（访问违规、栈溢出）仍然抓不到，
    // 那是下一阶段（崩溃转储 / SetUnhandledExceptionFilter）的事。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        parker::emergency_restore_transparent_window();
        default_hook(info);
        file_log::write("error", &format!("主线程 panic（未捕获）：{info}"));
    }));
    parker::install_crash_rescue_filter();
    // N14：原来末尾是 `.expect("error while running tauri application")`——
    // 标准 Tauri 样板，只在应用构建/运行失败时触发（窗口创建失败等）。
    // 改成温和处理：打印错误后以非零码退出，不再 panic（行为等价，只是
    // 不走 panic 路径；启动失败本身无法“继续运行”，退出码不变）。
    // 任务 6：分阶段启动日志（写文件日志，不只 eprintln）。
    // 白屏复验 3 的现场只有“应用启动”一行，定位不到卡在哪一步：
    // 宿主已建（BotHost::new 内写“应用启动”）→ 建 Tauri 应用 →
    // setup（主窗口已建）→ 前端加载开始/完成，各落一行；白屏时看
    // 最后停在哪一行，就知道是窗口没建出来、setup 挂了、还是页面
    // 没加载完。file_log 由 BotHost::new 内 init_once，new 之后可用。
    let host = BotHost::new();
    // Recover parking only from the verified journal after the singleton
    // guard below, never by guessing whether legitimate game styles are ours.
    match embedded_assets::ensure_extracted() {
        Ok(Some(dir)) => file_log::write(
            "info",
            &format!("内嵌资源包已就绪：{}", dir.display()),
        ),
        Ok(None) => {}
        Err(err) => file_log::write("error", &format!("内嵌资源包解包失败：{err}")),
    }
    file_log::write(
        "info",
        "启动阶段：宿主已建（配置/文件日志就绪），开始建 Tauri 应用",
    );
    // 上次若是崩溃/强杀/更新中断，停靠记录还留着，游戏窗口可能停在屏外。
    // 正常退出时 Parker::stop 已还原并清记录，这里会拿到 NoRecord；
    // 正常重启（游戏没开）拿到 GameClosed 并清掉陈旧记录。
    // 放在单实例检查之后：二次启动不该去动已有实例的窗口。
    #[cfg(target_os = "windows")]
    {
        if let Err(e) = window720::recover_pending_windows(host.data_dir()) {
            file_log::write("warn", &format!("启动恢复游戏窗口失败：{e}"));
        }
    }
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(host)
        // 主窗口关闭 = 退出应用（不再留进程）：见 `shutdown_and_exit`。
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                dwm_preview::detach(window.label());
            }
            if window.label() != "main" {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // 先藏窗口（用户看到的就是"关掉了"），再在后台收尾；
                // 不 prevent_close 的话窗口先销毁，若此时只有它一个窗口，
                // 进程会在收尾跑完前自行退出。
                api.prevent_close();
                let _ = window.hide();
                shutdown_and_exit(window.app_handle());
            }
        })
        .on_page_load(|webview, payload| {
            // 前端加载开始/完成各一行：白屏时若只有 Started 没有
            // Finished，就是页面没加载完（资源/JS/渲染问题）；若连
            // Started 都没有，就是 WebView2 根本没开始导航。
            // 注意：Tauri 只报 Started/Finished，不报加载失败——
            // Finished 不等于渲染成功，React 挂载失败仍是白屏，
            // 那一步要看前端控制台（复验指令里有抓法）。
            let stage = match payload.event() {
                tauri::webview::PageLoadEvent::Started => "前端加载开始",
                tauri::webview::PageLoadEvent::Finished => "前端加载完成",
            };
            file_log::write(
                "info",
                &format!(
                    "启动阶段：{stage}（窗口 {} · {})",
                    webview.label(),
                    payload.url()
                ),
            );
        })
        .setup(|app| {
            file_log::write("info", "启动阶段：setup 开始（主窗口已建）");
            // B2 事件流：把 AppHandle 交给宿主，日志进环的同时发 `bot-event`。
            // G10-③：启动时恢复上次崩溃留下的真实手柄禁用记录。
            let host = app.state::<BotHost>();
            host.set_app_handle(app.handle().clone());
            // B5：系统通知钩子——Feed 的事件（停止/出错/场次/满级/摘要）经
            // 合并窗口与每日配额后，除 Webhook 外再发一条 OS 级通知；
            // 失败只记日志（notification.rs 内处理），不谎报已发。
            {
                let app_handle = app.handle().clone();
                host.set_system_hook(std::sync::Arc::new(move |_kind, title, body| {
                    crate::notification::show_system_notification_logged(
                        &app_handle,
                        &title,
                        &body,
                    );
                }));
            }
            #[cfg(windows)]
            legacy_pad::on_startup();
            host.restore_pending_pads("启动时");
            host.spawn_startup_lexicon_sync();
            // (3)：onnxruntime.dll 路径在第一次建 ort 会话之前定好；
            // 工作循环开头还会再调一次（幂等），这里先定是给将来其它
            // 可能建 Vision 的命令留的（目前只有工作循环建 Vision）。
            #[cfg(target_os = "windows")]
            let _ = bot_host::setup_ort_dylib();
            #[cfg(target_os = "windows")]
            host.start_inference_calibration();
            yolo_lab::start_assistant(app.handle().clone());
            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main") {
                main_window_dpi::install(&window);
                // Gap-C1：启动时按配置的 `Appearance.World` 选材质
                //（Glass→Acrylic，Fluent→Mica，与 set_config 后同款），
                // 不要再永远 Mica 优先——Glass 用户启动后不应等到第一次
                // set_config 才见到玻璃效果。
                let cfg_now = host.load_config();
                let world = cfg_now.appearance.world.clone();
                let backdrop = cfg_now.appearance.backdrop.clone();
                apply_appearance_vibrancy(&window, &world, &backdrop);
                file_log::write(
                    "info",
                    &format!("启动阶段：主窗口已取到，窗口材质已按 {world} 应用"),
                );
            }
            #[cfg(target_os = "windows")]
            if app.get_webview_window("main").is_none() {
                file_log::write("warn", "启动阶段：setup 里取不到 main 窗口");
            }
            file_log::write("info", "启动阶段：setup 完成（主窗口就绪），等前端加载");
            // Linux/macOS: nothing to do — plain window, no error.
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            bot_host::list_modules,
            bot_host::bot_start,
            bot_host::stud_guard_summary,
            bot_host::stud_guard_reconcile,
            bot_host::stud_guard_discard,
            bot_host::rotation::steam_queue_accounts,
            bot_host::rotation::steam_queue_avatar,
            bot_host::rotation::steam_queue_save,
            bot_host::rotation::steam_queue_status,
            bot_host::rotation::steam_queue_stop,
            bot_host::bot_stop,
            bot_host::bot_finish_current_match,
            bot_host::bot_cancel_power_action,
            bot_host::bot_pause,
            bot_host::bot_resume,
            bot_host::bot_step_once,
            bot_host::bot_switch_scenario,
            bot_host::bot_status,
            bot_host::get_daily_stats,
            bot_host::get_config,
            bot_host::set_config,
            bot_host::set_right_panel_width,
            bot_host::get_logs,
            file_log::get_file_log_health,
            bot_host::preview_frame,
            bot_host::preview_frame_if_new,
            bot_host::preview_start,
            bot_host::preview_stop,
            bot_host::preview_status,
            dwm_preview::preview_dwm_sync,
            dwm_preview::preview_dwm_detach,
            dwm_preview::preview_dwm_status,
            dwm_preview::preview_dwm_set_visible,
            bot_host::test_swap,
            bot_host::lan_start,
            bot_host::lan_stop,
            bot_host::lan_status,
            bot_host::lexicon_overrides_open,
            bot_host::lexicon_overrides_reload,
            bot_host::lexicon_overrides_sync,
            bot_host::lexicon_overrides_status,
            bot_host::lexicon_overrides_reset,
            bot_host::config_export_file,
            bot_host::config_pick_import_file,
            bot_host::config_import,
            fastgithub::fastgithub_apply,
            fastgithub::fastgithub_verify,
            fastgithub::fastgithub_restore,
            fastgithub::fastgithub_status,
            fastgithub::measure_github_hosts,
            fastgithub::measure_github_hosts_cancel,
            bot_host::net_cmds::net_status,
            bot_host::net_cmds::net_measure_all,
            bot_host::net_cmds::net_targets,
            bot_host::net_cmds::net_add_target,
            bot_host::net_cmds::net_remove_target,
            bot_host::net_cmds::net_set_monitor,
            bot_host::net_cmds::net_start_monitor,
            bot_host::net_cmds::net_stop_monitor,
            bot_host::net_cmds::net_recent_matches,
            bot_host::net_cmds::net_p2p_status,
            bot_host::net_cmds::net_p2p_enable,
            bot_host::net_cmds::net_p2p_disable,
            bot_host::net_cmds::net_measure_cancel,
            overlay::overlay_open,
            overlay::overlay_close,
            overlay::overlay_status,
            tools::get_readiness,
            tools::launch_game,
            tools::open_game_settings,
            tools::open_game_dir,
            tools::detect_game_path,
            tools::open_path,
            tools::open_url,
            tools::rescue_game_window,
            app_version::get_app_version,
            gpu::inference_adapters,
            bot_host::rerun_inference_calibration,
            tools::updates::check_update,
            tools::updates::startup_update_check,
            tools::updates::apply_update,
            tools::system_notify_test,
            tools::ensure_model_pack,
            tools::prematch,
            tools::get_changelog,
            tools::pad_backend_status,
            tools::proxy_install,
            tools::proxy_remove,
            tools::pick_dir,
            tools::notify_test,
            tools::manual_stop_report,
            tools::generate_diag_report,
            tools::list_log_files,
            tools::read_log_file,
            tools::delete_log_file,
            tools::fix_fullscreen,
            tools::manual_sample_start,
            bot_host::collection::collection_start,
            bot_host::collection::collection_status,
            bot_host::collection::collection_cancel,
            tools::manual_sample_stop,
            tools::manual_sample_snap,
            tools::manual_sample_status,
            tools::open_sampling_dir,
            tools::clear_training_samples,
            tools::list_samples,
            yolo_lab::yolo_review,
            yolo_lab::yolo_assist,
            elevation::get_elevation,
            elevation::park_preflight,
            elevation::relaunch_elevated,
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        // 任务 6：启动失败也写文件日志（之前只 eprintln；release 下
        // windows_subsystem = "windows"，stderr 无处可看，白屏现场
        // 什么都留不下）。file_log 已由 BotHost::new 初始化；若 new
        // 本身就失败，写日志是空操作，仍保留 eprintln。
        file_log::write_sync("error", &format!("启动阶段：Tauri 应用运行失败：{e}"));
        eprintln!("Tauri 应用运行失败：{e}");
        std::process::exit(1);
    }
    file_log::write("info", "启动阶段：Tauri 应用正常退出");
}

#[cfg(test)]
mod backdrop_tests {
    use super::{choose_backdrop_strategy, BackdropStrategy};

    #[test]
    fn win11_22h2_uses_native_system_backdrop() {
        assert_eq!(
            choose_backdrop_strategy(Some(22621), "Glass", "auto"),
            BackdropStrategy::Win11SystemBackdrop(3)
        );
        assert_eq!(
            choose_backdrop_strategy(Some(26300), "Glass", ""),
            BackdropStrategy::Win11SystemBackdrop(3)
        );
        assert_eq!(
            choose_backdrop_strategy(Some(26300), "Fluent", "auto"),
            BackdropStrategy::Win11SystemBackdrop(2)
        );
        assert_eq!(
            choose_backdrop_strategy(Some(26300), "Fluent", "mica"),
            BackdropStrategy::Win11SystemBackdrop(2)
        );
        assert_eq!(
            choose_backdrop_strategy(Some(26300), "Glass", "none"),
            BackdropStrategy::None
        );
    }

    #[test]
    fn win10_skips_legacy_acrylic_unless_explicitly_selected() {
        assert_eq!(
            choose_backdrop_strategy(Some(19045), "Glass", "auto"),
            BackdropStrategy::None
        );
        assert_eq!(
            choose_backdrop_strategy(Some(19045), "Fluent", "auto"),
            BackdropStrategy::None
        );
        assert_eq!(
            choose_backdrop_strategy(Some(19045), "Glass", "acrylic"),
            BackdropStrategy::LegacyAcrylic
        );
    }

    #[test]
    fn win11_21h2_uses_legacy_vibrancy() {
        assert_eq!(
            choose_backdrop_strategy(Some(22000), "Glass", "auto"),
            BackdropStrategy::LegacyAcrylic
        );
        assert_eq!(
            choose_backdrop_strategy(Some(22000), "Fluent", "auto"),
            BackdropStrategy::LegacyMica
        );
    }
}
