import type { BotStatus } from "./api";

type StatsStatus = Pick<BotStatus,
  "running" | "paused" | "active_scenario" | "matches_done" | "key_matches" |
  "maxed_count" | "started_at_ms" | "division" | "rating"
>;

export type RailStat = {
  slot: 0 | 1 | 2 | 3;
  label: string;
  value: string;
  startedAt?: number;
};

/** Mirrors the C version's slots; the browsed settings page is not the active session. */
export function botRailStats(status: StatsStatus | null): RailStat[] {
  if (!status || !(status.running || status.paused) || !status.active_scenario) return [];
  const matches: RailStat = { slot: 0, label: "完成场次", value: String(status.matches_done) };
  const weekly = status.active_scenario === "intlweekly";
  const ladder = status.active_scenario === "intlladder";
  const elapsed: RailStat = {
    slot: weekly || ladder ? 1 : 3,
    label: "运行时长",
    value: "—",
    startedAt: status.started_at_ms ?? undefined,
  };
  if (weekly) return [matches, elapsed];
  if (ladder) {
    const cells = [matches, elapsed];
    const { division, rating } = status;
    if (typeof division === "number" && Number.isInteger(division) && division >= 1 && division <= 10) {
      cells.push({ slot: 2, label: "当前组别", value: String(division) });
    }
    if (typeof rating === "number" && Number.isFinite(rating) && rating > 0) {
      cells.push({ slot: 3, label: "实力评分", value: String(rating) });
    }
    return cells;
  }
  return [
    matches,
    { slot: 1, label: "关键比赛", value: String(status.key_matches) },
    { slot: 2, label: "球员满级", value: String(status.maxed_count ?? "—") },
    elapsed,
  ];
}
