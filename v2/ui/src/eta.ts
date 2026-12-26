export interface MatchEtaInput {
  matchesDone: number;
  targetMatches?: number | null;
  startedAtMs?: number | null;
  lastCompletedAtMs?: number | null;
  pausedMs?: number | null;
  nowMs?: number;
}

export interface MatchEtaResult {
  avgMinPerMatch: number;
  remainingMatches: number | null;
  remainingMinutes: number | null;
  summary: string;
}

function formatMinutesLabel(totalMinutes: number): string {
  const mins = Math.max(1, Math.round(totalMinutes));
  if (mins < 60) return `${mins} 分钟`;
  const hours = Math.floor(mins / 60);
  const rem = mins % 60;
  return rem > 0 ? `${hours} 小时 ${rem} 分` : `${hours} 小时`;
}

/**
 * Compute average duration per match and optional remaining ETA.
 * Never fabricates remaining matches when `targetMatches` is unset or 0
 * (e.g. Weekly Tour Events where progress depends on variable match points).
 */
export function computeMatchEta(input: MatchEtaInput): MatchEtaResult | null {
  const { matchesDone, targetMatches, startedAtMs, lastCompletedAtMs, pausedMs, nowMs = Date.now() } = input;
  if (!startedAtMs || !Number.isFinite(matchesDone) || matchesDone < 1) {
    return null;
  }
  const endMs = lastCompletedAtMs && lastCompletedAtMs >= startedAtMs ? lastCompletedAtMs : nowMs;
  const elapsedMs = endMs - startedAtMs - Math.max(0, pausedMs ?? 0);
  if (elapsedMs < 30_000) {
    return null;
  }
  const avgMinPerMatch = elapsedMs / 60_000 / matchesDone;
  const avgLabel = `场均约 ${avgMinPerMatch.toFixed(1)} 分钟/场`;
  if (typeof targetMatches === "number" && Number.isFinite(targetMatches) && targetMatches > matchesDone) {
    const remainingMatches = targetMatches - matchesDone;
    const remainingMinutes = remainingMatches * avgMinPerMatch;
    return {
      avgMinPerMatch,
      remainingMatches,
      remainingMinutes,
      summary: `${avgLabel} · 预计还需约 ${formatMinutesLabel(remainingMinutes)}`,
    };
  }
  return {
    avgMinPerMatch,
    remainingMatches: null,
    remainingMinutes: null,
    summary: avgLabel,
  };
}

type Task = NonNullable<import("./api").BotStatus["task_status"]>;

export function scheduleText(sources: Task["pressure_sources"]) {
  if (!sources) return null;
  const busy = ["CPU", "YOLO（显卡）", "OCR（显卡）"].filter((_, i) => sources[i]);
  return busy.length ? "调度负载较高 · " + busy.join("、") : "调度负载正常";
}

export function recoveryText(task?: Task | null) {
  return !task ? null
    : task.capture_attempts > 0 ? `正在恢复画面${task.capture_reason ? " · " + task.capture_reason : ""} · 第 ${task.capture_attempts} 次尝试`
    : task.recovery?.[0] === "vision_reload" ? `正在恢复识别 · 第 ${task.recovery[1]} 次重载，等待新画面`
    : task.recovery?.[0] === "step_retry" ? `等待有效识别 · 连续失败 ${task.recovery[1]} 次`
    : task.recovery?.[0] === "menu_review" ? `正在复核菜单 · 已操作 ${task.recovery[1]} 次`
    : null;
}

export function taskPresentation(task: Task, paused: boolean, nowMs = Date.now()) {
  const { completed, target, key_completed, key_target, initial_completed } = task;
  const review = paused ? null : recoveryText(task);
  const counts = target > 0 ? `${completed} / ${target} 场` : `已完成 ${completed} 场`;
  const key = key_target > 0 ? `关键场 ${key_completed} / ${key_target}` : null;
  const eta = paused || review || key_target > 0 ? null : computeMatchEta({
    matchesDone: completed - initial_completed,
    targetMatches: target - initial_completed,
    startedAtMs: task.started_ms,
    lastCompletedAtMs: task.last_completed_ms,
    pausedMs: task.paused_ms,
    nowMs,
  });
  return { review, counts, key, eta: eta?.summary, percent: target > 0 ? Math.min(100, completed * 100 / target) : null };
}
