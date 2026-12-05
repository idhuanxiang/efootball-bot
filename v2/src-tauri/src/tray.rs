//! 结束后最小化到托盘（H3/C 组托盘项）。
//!
//! 配置 `MinimizeToTrayOnDone` 开启且引擎自停（非用户点停止）时，
//! 主窗口藏进托盘而不是关闭程序：托盘图标常驻，左键单击（或菜单
//! 「显示窗口」）恢复主窗口，「退出」关闭应用。
//! 与 C# 原版的区别：原版这项是禁用复选框（未实现）；v2 按用户要求
//! 真做出来。托盘图标只在第一次最小化时创建，平时不占托盘。
//!
//! 平台限制：Linux AppIndicator 后端不发左键单击事件（菜单右键仍可用），
//! Windows 上单击恢复正常。

use std::sync::Mutex;

use tauri::tray::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

/// 已创建的托盘图标（只建一次；`TrayIcon` 随 `AppHandle` 存活，
/// 丢弃实例会销毁图标，所以必须留在这里）。
static TRAY: Mutex<Option<TrayIcon>> = Mutex::new(None);

/// 恢复主窗口（显示 + 聚焦；窗口已显示时仅聚焦）。
fn restore_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 确保托盘图标存在（不存在就建一个：图标用应用默认图标，菜单两项）。
fn ensure_tray(app: &AppHandle) -> Result<(), String> {
    let mut guard = TRAY.lock().map_err(|e| format!("托盘锁异常：{e}"))?;
    if guard.is_some() {
        return Ok(());
    }
    let icon = app.default_window_icon().cloned();
    let show = tauri::menu::MenuItemBuilder::with_id("tray-show", "显示窗口")
        .build(app)
        .map_err(|e| format!("托盘菜单创建失败：{e}"))?;
    let quit = tauri::menu::MenuItemBuilder::with_id("tray-quit", "退出")
        .build(app)
        .map_err(|e| format!("托盘菜单创建失败：{e}"))?;
    let menu = tauri::menu::MenuBuilder::new(app)
        .items(&[&show, &quit])
        .build()
        .map_err(|e| format!("托盘菜单创建失败：{e}"))?;
    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .tooltip("eFootball Bot（已最小化到托盘，点图标恢复）")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-show" => restore_main(app),
            // 托盘「退出」与关窗口同一条收尾路径（停工作循环/预览/LAN、
            // 还原停靠窗口与物理手柄），不能直接 exit(0) 了事。
            "tray-quit" => crate::shutdown_and_exit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button, .. } = event {
                if button == MouseButton::Left {
                    restore_main(tray.app_handle());
                }
            }
        });
    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }
    let tray = builder
        .build(app)
        .map_err(|e| format!("托盘图标创建失败：{e}"))?;
    *guard = Some(tray);
    Ok(())
}

/// 最小化到托盘：确保托盘图标存在，隐藏主窗口。
pub fn minimize_to_tray(app: &AppHandle) -> Result<(), String> {
    ensure_tray(app)?;
    match app.get_webview_window("main") {
        Some(window) => window.hide().map_err(|e| format!("隐藏主窗口失败：{e}")),
        None => Err("找不到主窗口，无法最小化到托盘".to_string()),
    }
}
