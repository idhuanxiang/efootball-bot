import { useCallback, useEffect, useState } from "react";
import { friendlyInvokeError, getReadiness } from "../api";
import type { Readiness } from "../api";

/**
 * A7 底部状态栏：环境四点（手柄驱动 / 后台捕获 / OCR / 游戏窗口）
 * + 作息调度胶囊（点进设置）+ 版本芯片（点进更新页）。
 * 环境区点击 = 重新检测；数据走 get_readiness，10 秒轮询。
 */
export function StatusBar({
  onGoSettings,
  onGoUpdate,
}: {
  onGoSettings: (section: string) => void;
  onGoUpdate: () => void;
}) {
  const [ready, setReady] = useState<Readiness | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const load = useCallback(async () => {
    try {
      const r = await getReadiness();
      setReady(r);
      setError(null);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void load();
    const t = window.setInterval(load, 10000);
    return () => window.clearInterval(t);
  }, [load]);

  const dots: { label: string; ok: boolean }[] = ready
    ? [
        { label: "手柄驱动", ok: ready.pad_ok },
        { label: "后台捕获", ok: ready.capture_ok },
        { label: "OCR", ok: ready.ocr_ok },
        { label: "游戏窗口", ok: ready.game_found },
      ]
    : [];

  const okCount = dots.filter((d) => d.ok).length;

  return (
    <footer
      className="flex shrink-0 flex-wrap items-center gap-x-4 gap-y-1 px-4 py-2 text-xs"
      style={{
        background: "var(--side-left)",
        borderTop: "1px solid var(--border)",
        color: "var(--text-secondary)",
      }}
    >
      <button
        type="button"
        onClick={() => {
          setRefreshing(true);
          void load().finally(() => setRefreshing(false));
        }}
        title="点击重新检测环境"
        className="flex items-center gap-2 rounded-lg px-1 py-0.5 outline-none"
      >
        {error ? (
          <span style={{ color: "var(--danger)" }}>
            环境检测失败：{error}
          </span>
        ) : ready ? (
          <>
            <span style={{ color: "var(--text-muted)" }}>
              环境 {okCount}/4
            </span>
            {dots.map((d) => (
              <span key={d.label} className="flex items-center gap-1">
                <span
                  className="block h-2 w-2 rounded-full"
                  style={{
                    background: d.ok ? "var(--toggle)" : "var(--danger)",
                  }}
                />
                {d.label}
              </span>
            ))}
            {refreshing ? <span>检测中…</span> : null}
          </>
        ) : (
          <span>环境检测中…</span>
        )}
      </button>
      <button
        type="button"
        onClick={() => onGoSettings("重要设定")}
        title="点击进入设置 · 作息调度"
        className="rounded-full px-2.5 py-1 outline-none"
        style={{
          background: "var(--card)",
          border: "1px solid var(--border)",
        }}
      >
        {ready?.schedule_summary ? `作息：${ready.schedule_summary}` : "作息调度"}
      </button>
      <span className="min-w-0 flex-1" />
      {ready?.note ? (
        <span style={{ color: "var(--text-muted)" }}>{ready.note}</span>
      ) : null}
      <button
        type="button"
        onClick={onGoUpdate}
        title="点击进入更新页"
        className="rounded-full px-2.5 py-1 font-medium outline-none"
        style={{
          background: "var(--card)",
          border: "1px solid var(--border)",
          color: "var(--text-primary)",
        }}
      >
        v2.0.0
      </button>
    </footer>
  );
}
