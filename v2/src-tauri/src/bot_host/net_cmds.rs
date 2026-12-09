//! 网络与局域网命令层（从 `bot_host` 拆出，2026-12-05）。
//!
//! 这里的函数全是**薄壳**：参数转换 + `run_blocking` 把重活甩到阻塞线程池，
//! 真正的逻辑在 `BotHost` 的 `net_*` 方法里（目标表、监控线程、P2P 规则）。
//! 单独成文件的原因：`bot_host/mod.rs` 5000+ 行，网络这组命令与挂机主循环
//! 毫无关系，混在一起看不出「哪些命令属于网络」。
//!
//! 注意：`net_status_inner` 仍留在 `mod.rs`——它直接读 `BotHost` 的私有
//! 字段（`state` / `net`），兄弟模块访问不到；这里只调用它。

use tauri::{AppHandle, State};

use super::{
    net_status_inner, run_blocking, BotHost, MatchSummaryDto, NetStatus, NewTarget, P2pStatus,
    TargetDto, TargetResult,
};

/// 联网状态（M4：`NetMonitor` 真实快照，未知一律 -1/空串/false）。
/// async：每次调用都克隆 160 条目标表 + 逐目标查监控统计，网络页与覆盖层
/// 每秒各调一次，放阻塞线程池（`net_status_inner` 本身也已改成不克隆整表）。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_status(app: AppHandle) -> Result<NetStatus, String> {
    run_blocking(app, net_status_inner).await
}

/// 批量测速：目标表全部目标分批并行测一次，失败记 -1；测完更新已测计数。
/// async：160 个目标要跑十几秒，同步执行会把窗口卡死。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_measure_all(app: AppHandle) -> Result<Vec<TargetResult>, String> {
    run_blocking(app, BotHost::measure_all).await?
}

/// 取消正在进行的批量测速（无测速在跑时也是 Ok，幂等）。
#[tauri::command(rename_all = "snake_case")]
pub fn net_measure_cancel(host: State<'_, BotHost>) -> Result<(), String> {
    host.cancel_measure();
    Ok(())
}

/// 目标表清单；`last_ms` 优先取监控实时值，监控停着时用最近一次批量测速
/// 的结果，从没测过才是 -1。
/// 加载失败返回 Err（N7），不再吞掉错误返回空数组。
/// async + `spawn_blocking`：返回 160 行 DTO 的全量序列化 + 首次调用时
/// `TargetStore::open` 的读盘/播种/写盘都跑在 UI 线程上；目标表写操作
///（增/删/改 monitor 标志）还要全量克隆 + 全量写盘，同样移出 UI 线程。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_targets(app: AppHandle) -> Result<Vec<TargetDto>, String> {
    run_blocking(app, BotHost::net_target_list).await?
}

/// 新增目标并写盘（`label` 为空时用 `ip:port` 补；`kind` 非法时返回中文错误）。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_add_target(app: AppHandle, input: NewTarget) -> Result<TargetDto, String> {
    run_blocking(app, move |host| host.add_net_target(input)).await?
}

/// 按 id 删除目标并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_remove_target(app: AppHandle, id: u32) -> Result<(), String> {
    run_blocking(app, move |host| host.remove_net_target(id)).await?
}

/// 改目标的 monitor 标志并写盘；不存在时返回中文错误。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_set_monitor(app: AppHandle, id: u32, on: bool) -> Result<(), String> {
    run_blocking(app, move |host| host.set_net_monitor_flag(id, on)).await?
}

/// 启动实时监控（用目标表中 monitor=true 的目标；已在运行时只记日志，不报错）。
/// async：首次调用要读目标表文件，`NetMonitor::start` 还要起监控线程 + 抓包。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_start_monitor(app: AppHandle, csv: bool) -> Result<(), String> {
    run_blocking(app, move |host| host.start_net_monitor(csv)).await?
}

/// 停止实时监控（未在跑时也是 Ok，幂等）。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_stop_monitor(app: AppHandle) -> Result<(), String> {
    run_blocking(app, BotHost::stop_net_monitor).await?
}

/// 对局小结：从监控的快照读，在阻塞池等待监控锁。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_recent_matches(app: AppHandle) -> Result<Vec<MatchSummaryDto>, String> {
    run_blocking(app, BotHost::recent_matches).await
}

/// 强制 P2P 状态（实读规则，不读配置）。
/// async：`show rule` 是 2 次 netsh 子进程调用（每次最长 3s），
/// 不能跑在 UI 线程上。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_status(app: AppHandle) -> Result<P2pStatus, String> {
    run_blocking(app, BotHost::p2p_status).await
}

/// 启用强制 P2P（Linux 上返回中文「仅 Windows」错误）。
/// async：删旧规则 + 加规则 + 校验是多次 netsh 串行调用，最坏约 20s。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_enable(
    app: AppHandle,
    exe_path: String,
    tcp_too: bool,
) -> Result<String, String> {
    run_blocking(app, move |host| host.p2p_enable(&exe_path, tcp_too)).await?
}

/// 关闭强制 P2P（Linux 上返回中文「仅 Windows」错误）。
/// async：同上，多次 netsh 串行调用。
#[tauri::command(rename_all = "snake_case")]
pub async fn net_p2p_disable(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::p2p_disable).await?
}

