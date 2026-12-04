import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  friendlyInvokeError,
  netOverlaySetVisible,
  netStatus,
  sameNetStatus,
} from "../api";
import type { NetStatus } from "../api";

/**
 * 游戏内覆盖层（窗口 label "net-overlay" 的专属页）：
 * 极简深色半透明，只显示延迟档位、丢包、远端/地区/模式、信号格数；
 * 挂载后 1 秒轮询 net_status；无导航、无标题栏、无按钮
 * （鼠标穿透由后端窗口设置）。
 *
 * J6：补状态点 + 延迟迷你曲线（复用 net_status.curve）；
 * 窗口交互用 @tauri-apps/api/window 前端实现：拖动移位（拖拽区）、
 * 双击贴回默认位置（居中）、右键关闭。API 不可用时静默降级，
 * 只保留状态点与曲线。
 *
 * 注意：本页故意用固定深色（不跟主题），因为它叠在游戏画面上，
 * 必须在任何游戏亮度下都可读。
 */
export default function OverlayPage() {
  const [status, setStatus] = useState<NetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const load = async () => {
      try {
        const s = await netStatus();
        if (alive) {
          // 覆盖层叠在游戏画面上：快照不变时不换引用、不重绘。
          setStatus((prev) => (sameNetStatus(prev, s) ? prev : s));
          setError(null);
        }
      } catch (err) {
        if (alive) setError(friendlyInvokeError(err));
      }
    };
    void load();
    const timer = window.setInterval(() => void load(), 1000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  const delay = status && status.delay_ms >= 0 ? `${status.delay_ms} ms` : "—";
  const loss =
    status && status.loss_pct >= 0 ? `${status.loss_pct.toFixed(1)}%` : "—";
  const remote = status?.remote || "—";
  const region = status?.region || "—";
  const mode = status?.mode || "—";
  // F5：信号格未知（<0）显示 —，不再是“-1.0 格”。
  const bars =
    status && typeof status.bars === "number" && Number.isFinite(status.bars) && status.bars >= 0
      ? status.bars.toFixed(1)
      : "—";
  const connected = status?.connected === true;

  // J6 迷你曲线：最近 30 点，-1 的点跳过，全 0 时分母保底 1。
  const curvePts = (status?.curve ?? []).slice(-30).filter((v) => v >= 0);
  const curveMax = curvePts.length > 0 ? Math.max(...curvePts, 1) : 1;
  const curvePoints =
    curvePts.length >= 2
      ? curvePts
          .map(
            (v, i) =>
              `${((i * 120) / (curvePts.length - 1)).toFixed(1)},${(28 - (v / curveMax) * 24).toFixed(1)}`,
          )
          .join(" ")
      : "";

  // 双击贴回默认位置（居中）；右键关闭覆盖层窗口。
  const onSnapBack = () => {
    try {
      void getCurrentWindow().center().catch(() => {
        /* 贴回失败时静默忽略 */
      });
    } catch {
      /* 非 Tauri 环境 */
    }
  };
  const onClose = (e: React.MouseEvent) => {
    e.preventDefault();
    try {
      void getCurrentWindow()
        .close()
        .catch(() => void netOverlaySetVisible(false).catch(() => {}));
    } catch {
      void netOverlaySetVisible(false).catch(() => {});
    }
  };

  return (
    <div
      data-tauri-drag-region
      onDoubleClick={onSnapBack}
      onContextMenu={onClose}
      title="拖动移位 · 双击贴回 · 右键关闭"
      className="flex h-full flex-col justify-center gap-1 px-3 py-2 text-sm"
      style={{
        background: "rgba(10, 10, 16, 0.55)",
        color: "rgba(255, 255, 255, 0.92)",
      }}
    >
      <div className="flex items-baseline gap-2">
        {/* J6 状态点：绿=已连接，灰=未连接/未知 */}
        <span
          className="block h-2 w-2 shrink-0 self-center rounded-full"
          style={{
            background: connected ? "#30d158" : "rgba(255,255,255,0.4)",
          }}
        />
        <span className="text-lg font-bold" style={{ fontVariantNumeric: "tabular-nums" }}>
          {delay}
        </span>
        <span style={{ color: "rgba(255, 255, 255, 0.65)" }}>
          丢包 {loss} · {bars} 格
        </span>
      </div>
      <div style={{ color: "rgba(255, 255, 255, 0.65)" }}>
        {remote} · {region} · {mode}
      </div>
      {curvePoints ? (
        <svg
          viewBox="0 0 120 30"
          preserveAspectRatio="none"
          className="h-6 w-full"
          role="img"
          aria-label="最近延迟迷你曲线"
        >
          <polyline
            points={curvePoints}
            fill="none"
            stroke="rgba(255,255,255,0.85)"
            strokeWidth={1.5}
            vectorEffect="non-scaling-stroke"
            strokeLinejoin="round"
            strokeLinecap="round"
          />
        </svg>
      ) : null}
      {error ? (
        <div className="text-xs" style={{ color: "rgba(255, 255, 255, 0.5)" }}>
          {error}
        </div>
      ) : null}
    </div>
  );
}
