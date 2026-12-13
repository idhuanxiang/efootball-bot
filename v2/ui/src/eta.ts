export interface MatchEtaInput {
  matchesDone: number;
  targetMatches?: number | null;
  startedAtMs?: number | null;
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
  const { matchesDone, targetMatches, startedAtMs, nowMs = Date.now() } = input;
  if (!startedAtMs || !Number.isFinite(matchesDone) || matchesDone < 1) {
    return null;
  }
  const elapsedMs = nowMs - startedAtMs;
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
