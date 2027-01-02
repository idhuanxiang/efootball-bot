/** 延迟曲线：取最近 60 个点画 inline SVG 折线（-1 的点跳过）。 */
export function DelayCurve({ curve }: { curve: number[] }) {
  const pts = curve.slice(-60).filter((v) => v >= 0);
  if (pts.length < 2) {
    return (
      <p className="mt-3 text-sm" style={{ color: "var(--text-muted)" }}>
        暂无曲线数据
      </p>
    );
  }
  const W = 120;
  const H = 40;
  const max = Math.max(...pts);
  const safeMax = max > 0 ? max : 1;
  const step = pts.length > 1 ? W / (pts.length - 1) : W;
  const points = pts
    .map((v, i) => `${(i * step).toFixed(1)},${(H - 2 - (v / safeMax) * (H - 4)).toFixed(1)}`)
    .join(" ");
  return (
    <svg
      viewBox={`0 0 ${W} ${H}`}
      preserveAspectRatio="none"
      className="mt-3 h-20 w-full"
      role="img"
      aria-label={`最近延迟曲线，最高 ${max} 毫秒`}
    >
      <polyline
        points={points}
        fill="none"
        stroke="var(--accent)"
        strokeWidth={1.5}
        vectorEffect="non-scaling-stroke"
        strokeLinejoin="round"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0 rounded-xl border border-[var(--border)] bg-[var(--side-left)] px-3 py-3 sm:px-4">
      <div className="text-xs" style={{ color: "var(--text-secondary)" }}>{label}</div>
      <div
        className="mt-1 break-words text-xl font-semibold tabular-nums sm:text-2xl"
        style={{ color: value === "—" ? "var(--text-muted)" : undefined }}
      >
        {value}
      </div>
    </div>
  );
}
