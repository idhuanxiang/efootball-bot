//! 系统级通知（B5 / C5，Tauri notification 插件）。
//!
//! - Windows：走系统通知中心（后台挂机时右下角弹出）；
//! - Linux：走 D-Bus `org.freedesktop.Notifications`（notify-rust）。
//!   本机无通知服务（如无图形会话、无通知守护进程）时 `show()` 返回 Err，
//!   调用方只记日志、不谎报已发——诚实降级。
//! - 事件源复用 `notifier::Feed`（合并窗口 + 每日配额 + 各类开关与
//!   `NotifyConfig.SystemNotifications` 总开关联动）；“开始”事件是用户
//!   主动操作、每会话一次，不走合并/配额，由 `BotHost::notify_system`
//!   在启动路径直发，总开关同样管它。

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// 发一条系统通知。成功返回 `Ok(())`；失败返回 Err（原因直接透传，
/// 调用方记日志，不谎报已发）。
pub fn show_system_notification(app: &AppHandle, title: &str, body: &str) -> Result<(), String> {
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .map_err(|e| format!("系统通知发送失败：{e}"))
}

/// 供 `Feed` 的系统通知钩子用：失败只记文件日志，不影响挂机、不抛错。
pub fn show_system_notification_logged(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = show_system_notification(app, title, body) {
        crate::file_log::write("warn", &format!("{e}（{title}）"));
    }
}
