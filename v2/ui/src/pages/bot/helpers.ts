import { isRoutineLogBody, isTechnicalLogTag, isSuccessLevel, levelRank } from "../../runtimeLogFilter";

export type LeftId = "prematch" | "task-queue" | "intl" | "intlweekly" | "intlladder" | "stud";

/** 运行时长 hh:mm:ss（与 RunBar 同款口径）。 */
export function formatElapsedMs(ms: number): string {
  const sec = Math.max(0, Math.floor(ms / 1000));
  const h = String(Math.floor(sec / 3600)).padStart(2, "0");
  const m = String(Math.floor((sec % 3600) / 60)).padStart(2, "0");
  const ss = String(sec % 60).padStart(2, "0");
  return `${h}:${m}:${ss}`;
}

export function levelColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

/**
 * 右栏运行日志三档切换：精简 / 标准（默认）/ 详细（少 → 多）。
 * - 精简：仅保留开赛/完赛/满级/接力/停机等关键节点与报错；
 * - 标准：屏蔽高频按键与底层技术指标，突出业务进度、根因告警与报错；
 * - 详细：完整输出识屏与动作（区分 🎮 手柄 / ⌨ 键盘 / 🖱 鼠标）。
 */
export type RailLogFilter = "Debug" | "Normal" | "Quiet";

export const RAIL_FILTERS: { id: RailLogFilter; name: string; hint: string }[] = [
  { id: "Quiet", name: "精简", hint: "仅显示开赛/完赛/停机等重要节点与报错" },
  { id: "Normal", name: "标准", hint: "隐藏高频按键与底层指标，突出业务进度与告警" },
  { id: "Debug", name: "详细", hint: "完整显示识屏、OCR 原文与逐步按键" },
];

/** RFC3339 → HH:mm:ss（C 版日志行就是 `[HH:mm:ss]` 前缀，不显示日期）。 */
export function hms(ts: string): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function logBodyColor(level: string, tag: string, body: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (isSuccessLevel(level)) return "var(--success)";
  return isRoutineLogBody(body) || isTechnicalLogTag(tag)
    ? "var(--text-muted)"
    : "var(--text-primary)";
}

export interface CollapsedLogRow {
  raw: string;
  ts: string;
  level: string;
  tag: string;
  body: string;
  count: number;
}
