import { netOverlaySetVisible } from "./api";

/**
 * 游戏内覆盖层自动显隐偏好（浮层前端接线）。
 *
 * 背景：Rust 侧 main.rs 建 net-overlay 窗口时 `.visible(false)` 是有意
 * 默认隐藏，`net_overlay_set_visible` 命令已暴露，但此前除网络页手动
 * “显示/隐藏覆盖层”按钮外，前端没有任何地方调过它传 true——这就是
 * 浮层进程里存在（418×185，IsWindowVisible=0）却始终不显示的原因。
 *
 * 接线：RunBar 每秒轮询 bot_status，在挂机“启停边沿”同步一次显隐
 * （启动→显示，停止→隐藏；暂停/恢复不触发）。手动按钮仍是一次性覆盖，
 * 不改偏好；偏好默认开启（用户把“浮层不显示”作为 Bug 报上来），
 * 可在网络页覆盖层卡片里关掉。
 *
 * R1-②：显示时的定位由 Rust 侧 `net_overlay_set_visible` 接管——每次显示
 * 都按游戏窗口客户区左上角重新对齐（物理像素），前端不用传坐标；停机时
 * Rust 侧 `BotHost::stop` / `finish_worker` 也会藏一次兜底，不只靠这里的边沿同步。
 */

const STORAGE_KEY = "efootball-bot.overlay-auto";

export function isOverlayAutoEnabled(): boolean {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    // 未设置过默认开启；只认 "0" 为关闭。
    return raw !== "0";
  } catch {
    return true;
  }
}

export function setOverlayAutoEnabled(on: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, on ? "1" : "0");
  } catch {
    /* 持久化失败不影响本次会话 */
  }
}

/**
 * 按挂机是否处于活动会话同步覆盖层显隐。仅自动模式开启时调用命令；
 * 命令失败（窗口不存在等）静默忽略，不打扰挂机流程。
 * 调用方只在启停边沿调一次，不要每秒轮询调。
 */
export function syncOverlayWithBot(active: boolean): void {
  if (!isOverlayAutoEnabled()) return;
  void netOverlaySetVisible(active).catch(() => {
    /* 覆盖层显隐失败不阻塞挂机 */
  });
}
