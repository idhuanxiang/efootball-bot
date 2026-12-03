#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bot_host;

use std::time::{SystemTime, UNIX_EPOCH};

use bot_host::BotHost;

#[cfg(target_os = "windows")]
use tauri::Manager;

/// M0 IPC smoke test: returns `pong` plus the server-side unix timestamp.
#[tauri::command]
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
    tauri::Builder::default()
        .manage(BotHost::new())
        .setup(|_app| {
            #[cfg(target_os = "windows")]
            if let Some(window) = _app.get_webview_window("main") {
                apply_windows_vibrancy(&window);
            }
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
            bot_host::net_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
