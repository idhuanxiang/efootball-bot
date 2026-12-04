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
