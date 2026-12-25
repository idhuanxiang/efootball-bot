import { memo, useEffect, useState } from "react";
import type { RailStat } from "../../botRailStats";
import { NumberTicker } from "../../components/ui";
import { formatElapsedMs } from "./helpers";

export const BotStatsGrid = memo(function BotStatsGrid({
  cells,
}: {
  cells: readonly RailStat[];
}) {
  if (cells.length === 0) return null;
  return (
    <div className="run-metrics grid grid-cols-2 gap-2" aria-label="本次挂机统计">
      {cells.map((c) => (
        <div
          key={c.label}
          className="surface-stat flex min-w-0 flex-col gap-1 rounded-xl px-3 py-2.5"
          style={{ gridColumn: c.slot % 2 + 1, gridRow: Math.floor(c.slot / 2) + 1 }}
        >
          <span className="text-sec min-w-0 truncate text-xs" title={c.label}>
            {c.label}
          </span>
          <span className="shrink-0 text-lg font-semibold tabular-nums">
            {c.startedAt
              ? <SessionElapsed startedAt={c.startedAt} />
              : /^\d+$/.test(c.value)
                ? <NumberTicker value={Number(c.value)} />
                : c.value}
          </span>
        </div>
      ))}
    </div>
  );
});

export const SessionElapsed = memo(function SessionElapsed({ startedAt }: { startedAt: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [startedAt]);
  return <>{formatElapsedMs(now - startedAt)}</>;
});

export const RunStepIndicator = memo(function RunStepIndicator({ active, label, meta }: {
  active: boolean;
  label: string;
  meta?: string | null;
}) {
  return (
    <div className="bot-step justify-between" role="status" aria-live="polite">
      <span className="flex min-w-0 items-center gap-2">
        <span className="bot-step-dot" data-activity={active ? "active" : "idle"} />
        <span className="min-w-0 break-words">{label}</span>
      </span>
      {meta ? (
        <span className="shrink-0 text-xs tabular-nums" style={{ color: "var(--text-secondary)" }}>
          {meta}
        </span>
      ) : null}
    </div>
  );
});
