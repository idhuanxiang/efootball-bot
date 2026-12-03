import { useEffect, useState } from "react";
import { friendlyInvokeError, netStatus } from "../api";
import type { NetStatus } from "../api";

/**
 * 游戏内覆盖层（窗口 label "net-overlay" 的专属页）：
 * 极简深色半透明，只显示延迟档位、丢包、远端/地区/模式、信号格数；
 * 挂载后 1 秒轮询 net_status；无导航、无标题栏、无按钮
 * （鼠标穿透由后端窗口设置）。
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
          setStatus(s);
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
    status && status.loss_pct >= 0 ? `${status.loss_pct}%` : "—";
  const remote = status?.remote || "—";
  const region = status?.region || "—";
  const mode = status?.mode || "—";
  const bars = status ? status.bars.toFixed(1) : "—";

  return (
    <div
      className="flex h-full flex-col justify-center gap-1 px-3 py-2 text-sm"
      style={{
        background: "rgba(10, 10, 16, 0.55)",
        color: "rgba(255, 255, 255, 0.92)",
      }}
    >
      <div className="flex items-baseline gap-2">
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
      {error ? (
        <div className="text-xs" style={{ color: "rgba(255, 255, 255, 0.5)" }}>
          {error}
        </div>
      ) : null}
    </div>
  );
}
