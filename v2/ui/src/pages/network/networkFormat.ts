/** 延迟类字段：-1 或非有限数表示未知；0 显示为 "<1ms"。 */
export function ms(v: number): string {
  if (typeof v !== "number" || !Number.isFinite(v) || v < 0) return "—";
  if (v === 0) return "<1ms";
  return `${v} ms`;
}

/** 丢包：-1 表示未知，不显示 0%/100%。一位小数。 */
export function loss(v: number): string {
  return typeof v !== "number" || !Number.isFinite(v) || v < 0
    ? "—"
    : `${v.toFixed(1)}%`;
}

/** 信号格数，<0 或非有限数显示 —。 */
export function bars(v: number): string {
  return typeof v !== "number" || !Number.isFinite(v) || v < 0
    ? "—"
    : v.toFixed(1);
}

export function text(v: string): string {
  return v ? v : "—";
}

export const TARGET_KINDS = ["game", "update", "candidate", "domain", "manual"] as const;
export const READ_DELAY_MS = 15_000;
export const READ_DELAY_ERROR = new Error("请求超时（15 秒无响应），请检查网络后重试");
