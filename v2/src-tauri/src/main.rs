#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bot_host;
mod fastgithub;
mod file_log;
mod frame_ring;
mod gpu;
mod http_client;
mod lan_server;
mod notifier;
mod parker;
mod restart;
mod sampling;
mod tools;

use std::time::{SystemTime, UNIX_EPOCH};

use bot_host::BotHost;
use tauri::Manager;

/// M0 IPC smoke test: returns `pong` plus the server-side unix timestamp.
#[tauri::command(rename_all = "snake_case")]
fn ping() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("pong {secs}")
}

/// Windows 11 only: Mica first, fall back to Acrylic when Mica fails
/// (e.g. pre-Win11 or Mica unavailable). Failures are swallowed: the
/// window simply stays a plain window, never a startup error.
#[cfg(target_os = "windows")]
fn apply_windows_vibrancy(window: &tauri::WebviewWindow) {
    // window-vibrancy 0.5: apply_mica(window: impl HasWindowHandle, dark: Option<bool>).
    // tauri::WebviewWindow implements HasWindowHandle.
    if window_vibrancy::apply_mica(window, Some(true)).is_err() {
        // apply_acrylic(window: impl HasWindowHandle, color: Option<Color>);
        // None keeps the default acrylic tint.
        let _ = window_vibrancy::apply_acrylic(window, None);
    }
}

fn main() {
    // G31 panic hook（主线程的最后一道网）：panic 时把 panic 文本 + 发生位置
    // 写进文件日志。先走默认钩子（stderr 仍有记录），再写文件；hook 内只调
    // `file_log::write`（它内部有锁、有降级，不会二次 panic），绝不碰
    // `BotHost` / `state` 锁（panic 时锁可能已毒化或正被持有）。
    // 注意：hook 只覆盖 Rust panic；worker 线程的 panic 由每拍 `catch_unwind`
    // 捕获后走终态行；Windows 原生崩溃（访问违规、栈溢出）仍然抓不到，
    // 那是下一阶段（崩溃转储 / SetUnhandledExceptionFilter）的事。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        file_log::write("error", &format!("主线程 panic（未捕获）：{info}"));
    }));
    // N14：原来末尾是 `.expect("error while running tauri application")`——
    // 标准 Tauri 样板，只在应用构建/运行失败时触发（窗口创建失败等）。
    // 改成温和处理：打印错误后以非零码退出，不再 panic（行为等价，只是
    // 不走 panic 路径；启动失败本身无法“继续运行”，退出码不变）。
    let result = tauri::Builder::default()
        .manage(BotHost::new())
        .setup(|app| {
            // B2 事件流：把 AppHandle 交给宿主，日志进环的同时发 `bot-event`。
            // G10-③：启动时恢复上次崩溃留下的真实手柄禁用记录。
            let host = app.state::<BotHost>();
            host.set_app_handle(app.handle().clone());
            host.restore_pending_pads();
            // (3)：onnxruntime.dll 路径在第一次建 ort 会话之前定好；
            // 工作循环开头还会再调一次（幂等），这里先定是给将来其它
            // 可能建 Vision 的命令留的（目前只有工作循环建 Vision）。
            #[cfg(target_os = "windows")]
            let _ = bot_host::setup_ort_dylib();
            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main") {
                apply_windows_vibrancy(&window);
            }
            // M4：游戏内网络覆盖层（第二窗口，默认隐藏；与主窗口同 URL，
            // 前端按窗口 label 识别后渲染覆盖层页，不靠 URL 区分）。
            // 鼠标穿透；独占全屏下会被游戏盖掉是已知限制。
            // 覆盖层窗口本来就是 decorations=false，C 组决定保持不变
            //（主窗口去装饰后，覆盖层仍无装饰、无任务栏图标）。
            let overlay = tauri::WebviewWindowBuilder::new(
                app,
                "net-overlay",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .inner_size(320.0, 140.0)
            .build()?;
            let _ = overlay.set_ignore_cursor_events(true);
            // Linux/macOS: nothing to do — plain window, no error.
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            bot_host::list_modules,
            bot_host::bot_start,
            bot_host::bot_stop,
            bot_host::bot_pause,
            bot_host::bot_resume,
            bot_host::bot_step_once,
            bot_host::bot_switch_scenario,
            bot_host::bot_status,
            bot_host::get_daily_stats,
            bot_host::get_config,
            bot_host::set_config,
            bot_host::get_logs,
            bot_host::preview_frame,
            bot_host::test_swap,
            bot_host::lan_start,
            bot_host::lan_stop,
            bot_host::lan_status,
            fastgithub::fastgithub_apply,
            fastgithub::fastgithub_verify,
            fastgithub::fastgithub_restore,
            fastgithub::fastgithub_status,
            bot_host::net_status,
            bot_host::net_measure_all,
            bot_host::net_targets,
            bot_host::net_add_target,
            bot_host::net_remove_target,
            bot_host::net_set_monitor,
            bot_host::net_start_monitor,
            bot_host::net_stop_monitor,
            bot_host::net_recent_matches,
            bot_host::net_p2p_status,
            bot_host::net_p2p_enable,
            bot_host::net_p2p_disable,
            bot_host::net_measure_cancel,
            bot_host::net_overlay_set_visible,
            tools::get_readiness,
            tools::launch_game,
            tools::open_game_settings,
            tools::open_game_dir,
            tools::detect_game_path,
            tools::open_path,
            tools::open_url,
            tools::rescue_game_window,
            tools::check_update,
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
            tools::manual_sample_stop
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("Tauri 应用运行失败：{e}");
        std::process::exit(1);
    }
}
