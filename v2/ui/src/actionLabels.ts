import type { BotStatus } from "./api";

/**
 * P1-7：把 Rust 侧 `BotAction` 的 Debug 串（`bot_status.last_action`，
 * 见 bot_host.rs `format!("{action:?}")`）译成用户看得懂的中文。
 *
 * 全部 15 个变体见 v2/crates/v2-bot/src/action.rs：
 * Confirm / Back / DpadUp / DpadDown / DpadLeft / DpadRight / PressX /
 * PressY / Start / Wait(u64) / IdleTap / Nothing /
 * WaitAfter(Box<BotAction>, u64) / RsFlickLeft / RsFlickRight。
 * `WaitAfter` 不嵌套（`with_wait` 会拍平），内层只会是按键动作。
 * 未知串原样返回，不吞信息。
 */

/** 不带参数的基础动作 → 中文。 */
const BASE_LABELS: Record<string, string> = {
  Confirm: "确认（A）",
  Back: "返回（B）",
  DpadUp: "方向键上",
  DpadDown: "方向键下",
  DpadLeft: "方向键左",
  DpadRight: "方向键右",
  PressX: "按 X",
  PressY: "按 Y",
  Start: "按 Start",
  IdleTap: "场内轻点",
  Nothing: "待机",
  RsFlickLeft: "右摇杆左拨",
  RsFlickRight: "右摇杆右拨",
};

/** 等待毫秒 → 中文（≥1 秒用秒，其余用毫秒）。 */
function formatWaitMs(ms: number): string {
  if (ms >= 1000) {
    const s = ms / 1000;
    return `${Number.isInteger(s) ? s : s.toFixed(1)} 秒`;
  }
  return `${ms} 毫秒`;
}

export function formatLastAction(raw: string | null | undefined): string {
  if (!raw) return "—";
  // WaitAfter(Confirm, 200) → “确认（A）（随后等待 200 毫秒）”。
  const after = raw.match(/^WaitAfter\((.+),\s*(\d+)\)$/);
  if (after) {
    return `${formatLastAction(after[1])}（随后等待 ${formatWaitMs(Number(after[2]))}）`;
  }
  // Wait(4000) → “等待 4 秒”。
  const wait = raw.match(/^Wait\((\d+)\)$/);
  if (wait) return `等待 ${formatWaitMs(Number(wait[1]))}`;
  return BASE_LABELS[raw] ?? raw;
}

/** The title bar only shows input actions, not the engine's polling/wait cadence. */
export function formatRunBarAction(raw: string | null | undefined): string {
  if (!raw) return "";
  const action = raw.match(/^WaitAfter\(([^,]+),\s*\d+\)$/)?.[1] ?? raw;
  if (action === "Nothing" || !Object.hasOwn(BASE_LABELS, action)) return "";
  return BASE_LABELS[action];
}

export function describeRunStep(
  status: BotStatus | null,
  moduleName?: string,
  transition?: "starting" | "stopping" | null,
): string {
  if (transition === "starting") return "正在启动挂机";
  if (transition === "stopping" && (!status || status.running || status.stop_pending || status.session_phase !== "idle")) return "正在停止挂机";
  if (!status) return "正在读取运行状态";
  if (status.stop_pending) return "正在停止（等待后台退出）";
  if (status.session_phase === "starting") return "正在启动挂机";
  if (status.session_phase === "waiting_for_game") return "正在等待游戏就绪";
  if (status.session_phase === "restarting") return "正在重启游戏";
  if (status.session_phase === "updating") return "正在安装更新";
  if (status.scenario_pending) return "正在切换挂机模块";
  if (status.pause_pending === true) return "正在暂停（等待后台确认）";
  if (status.pause_pending === false) return "正在恢复（等待后台确认）";
  if (status.paused) return "已暂停";
  if (!status.running) return status.stopped ? "已停止" : "就绪";
  if (status.last_error) return "运行遇到异常";

  const kind = status.page_kind;
  const page = status.current_screen;
  if (kind === "match_pause" || page === "比赛暂停菜单") return "比赛已暂停";
  if (kind === "full_time" || page === "全场结束") return "正在处理比赛结果";
  if (kind === "in_match" || page === "比赛中" || status.match_id) return "比赛进行中";
  if (status.navigation && status.navigation.observed_frame === null) {
    return status.navigation.expected === "模块入口" && moduleName
      ? `正在核对${moduleName}入口`
      : `正在核对${status.navigation.expected}`;
  }
  if (kind === "main_menu" || kind === "match_hub" || page === "主菜单" || page === "比赛页") {
    return moduleName ? `正在定位${moduleName}` : "正在定位游戏入口";
  }
  if (kind === "match_start" || page === "开赛确认页") return "正在准备开赛";
  if (kind === "boot_splash" || kind === "title_screen" || page === "启动标题页" || page === "登录标题页") {
    return "正在等待游戏登录";
  }
  if (
    kind === "black" ||
    kind === "watermark" ||
    status.last_action_info?.kind === "Wait" ||
    (status.last_action_info?.wait_ms ?? 0) > 0 ||
    page === "黑屏" ||
    page === "水印加载页" ||
    /^Wait(?:After)?\(/.test(status.last_action ?? "")
  ) {
    return "等待游戏响应";
  }
  if (kind && kind !== "unknown" && page) return `正在处理${page}`;
  if (page && page !== "识别中") return `正在处理${page}`;
  return "正在识别游戏画面";
}
