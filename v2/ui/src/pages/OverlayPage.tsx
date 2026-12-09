import { useEffect, useState } from "react";
import { friendlyInvokeError, netStatus, overlayClose } from "../api";
import type { NetStatus } from "../api";
import { createGuardedPolling, createPollLane } from "../guardedPolling";

/**
 * 游戏内延迟悬浮窗（label = `overlay`，由 `App.tsx` 分流渲染）。
 *
 * 这块地方很小（196×72）、压在游戏画面右上角，只放三个数：延迟、丢包、抖动。
 * 数据走 `net_status`（与网络页同一份，1s 轮询——悬浮窗不该自己再开探测）。
 * 右上角 × 关闭悬浮窗；颜色按延迟档位，和网络页的配色同一套语义（绿/黄/红）。
 *
 * 注意：窗口本身是 `WS_EX_NOACTIVATE`，点击不会把游戏切到后台，
 * 但也不会抢焦点——所以这里不用任何输入框。
 */

/** 延迟档位配色（与网络页一致：好=主色绿、一般=黄、差=红）。 */
function delayColor(ms: number, connected: boolean): string {
  if (!connected || ms <= 0) return "var(--text-muted)";
  if (ms <= 60) return "var(--success, #3ddc84)";
  if (ms <= 120) return "var(--warn, #f2b13e)";
  return "var(--danger, #e5484d)";
}

const overlayReadLane = createPollLane();

export default function OverlayPage() {
  const [net, setNet] = useState<NetStatus | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const [reader] = useState(() => createGuardedPolling(overlayReadLane));
  useEffect(() => {
    const dispose = reader.connect();
    const load = (refresh = false) => reader.run(async (isCurrent) => {
      try {
        const next = await netStatus();
        if (!isCurrent()) return;
        setNet(next);
        setErr(null);
      } catch (e) {
        // 监控没开/后端忙时静默保留上一次读数。
        if (isCurrent()) setErr(friendlyInvokeError(e));
      }
    }, refresh);
    void load(true);
    const timer = window.setInterval(() => void load(), 1000);
    return () => {
      dispose();
      window.clearInterval(timer);
    };
  }, [reader]);

  const connected = net?.connected ?? false;
  const delay = net?.delay_ms ?? -1;
  const loss = net?.loss_pct ?? -1;
  const jitter = net?.jitter_ms ?? -1;
  const delayText =
    !connected || !Number.isFinite(delay) || delay < 0
      ? "—"
      : delay === 0
        ? "<1"
        : String(delay);
  const lossText =
    Number.isFinite(loss) && loss >= 0 ? `${loss.toFixed(1)}%` : "—";
  const jitterText =
    Number.isFinite(jitter) && jitter >= 0 ? `${jitter}ms` : "—";

  return (
    <div
      className="relative flex h-screen w-screen select-none flex-col justify-center gap-1 px-3"
      style={{
        background: "rgba(8,8,10,0.72)",
        border: "1px solid rgba(255,255,255,0.10)",
        borderRadius: 10,
        backdropFilter: "blur(10px)",
      }}
    >
      <button
        type="button"
        aria-label="关闭悬浮窗"
        onClick={() => void overlayClose()}
        className="absolute right-1 top-1 flex h-5 w-5 items-center justify-center rounded text-xs opacity-40 transition-opacity hover:opacity-100"
        style={{ color: "var(--text-secondary)" }}
      >
        ×
      </button>
      <div className="flex items-baseline gap-1.5">
        <span
          className="text-2xl font-semibold tabular-nums leading-none"
          style={{ color: delayColor(delay, connected) }}
        >
          {delayText}
        </span>
        <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
          ms
        </span>
        {net?.via_relay ? (
          <span className="ml-1 text-[10px]" style={{ color: "var(--warn, #f2b13e)" }}>
            中继
          </span>
        ) : null}
      </div>
      <div className="flex items-center gap-2 text-[11px] tabular-nums">
        <span style={{ color: "var(--text-secondary)" }}>丢包 {lossText}</span>
        <span style={{ color: "var(--text-secondary)" }}>抖动 {jitterText}</span>
      </div>
      {err && !net ? (
        <div className="text-[10px]" style={{ color: "var(--text-muted)" }}>
          未连接
        </div>
      ) : null}
    </div>
  );
}
