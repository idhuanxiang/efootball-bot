import type { BotStatus } from "./api";

type MatchStatus = Pick<BotStatus,
  "running" | "active_scenario" | "match_id" | "paused" | "pause_pending" |
  "scenario_pending" | "stop_pending" | "finish_current_pending"
>;

// Visibility follows the running task. Only a live match ID can enable a request.
export function finishCurrentControl(status: MatchStatus | null | undefined) {
  if (!status?.running) return null;
  const mode = status.active_scenario;
  if (mode !== "intl" && mode !== "intlweekly" && mode !== "intlladder") return null;
  const pending = status.finish_current_pending === true;
  let reason = "";
  if (pending) reason = "已申请本场结束后停止";
  else if (status.stop_pending || status.scenario_pending) reason = "正在停止或切换任务";
  else if (status.paused || typeof status.pause_pending === "boolean") reason = "恢复挂机后可用";
  else if (!status.match_id) reason = "识别到进行中的比赛后可用";
  return {
    label: pending ? "本场踢完后停止" : "踢完这场停止",
    disabled: !!reason,
    title: reason || "本场结算后停止，不再开下一场",
  };
}
