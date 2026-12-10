import { useEffect, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  listSwitchableModules,
} from "../api";
import type { BotModule, BotStatus } from "../api";
import { useBotStatus } from "../botStatus";
import { formatRunBarAction } from "../actionLabels";

/**
 * A4 全局 RunBar：运行中常驻、任何页面可见可控。
 * 状态点 / 模式名 / 场次 / 暂停·恢复 / 停止 / 切换下拉菜单。
 * 未运行时不占位（返回 null）；状态来自共享 BotStatusProvider
 *（全应用唯一的 1s bot_status 轮询），本组件不再自己轮询。
 */
/**
 * 全局运行条。`inline` = 原版顶栏内的胶囊形态（`RunBarControl`：圆角、
 * ControlFill 底、贴顶栏右侧）；不给 `inline` 时是整行占位条（独立窗口与
 * 旧布局用）。
 */
export function RunBar({ inline = false }: { inline?: boolean }) {
  const { status, updateStatus, transition, markTransition, clearTransition } = useBotStatus();
  const [modules, setModules] = useState<BotModule[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // 运行时长本地 1s 滴答（后端 started_at_ms 变化时共享态已比对，不多轮询）。
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!status?.running) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [status?.running]);

  useEffect(() => {
    void listSwitchableModules()
      .then(setModules)
      .catch(() => {
        /* 模块清单失败时切换菜单为空，RunBar 其余功能照常 */
      });
  }, []);

  useEffect(() => {
    if (!menuOpen) return;
    const onDoc = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    document.addEventListener("mousedown", onDoc);
    return () => document.removeEventListener("mousedown", onDoc);
  }, [menuOpen]);

  // D3：启动/停止过渡期也不消失（原版 RunBar 在启动中/停止中仍可见，
  // 状态点琥珀 + “启动中…/停止中…”）；过渡态来自共享 provider。
  if (
    !status ||
    (!status.running && !status.paused && !transition)
  )
    return null;

  // 原版 RunStateViewModel.StateText / DotKey：启动中/停止中/已暂停琥珀，
  // 运行中绿；模式名最宽 112px 截断；运行时长 hh:mm:ss 等宽数字。
  const stateLabel =
    transition === "starting"
      ? "启动中…"
      : transition === "stopping"
        ? "停止中…"
        : status.paused
          ? "已暂停"
          : "运行中";
  const stateColor =
    transition || status.paused ? "var(--warn)" : "var(--toggle)";
  const elapsedMs =
    status.running && status.started_at_ms
      ? Math.max(0, now - status.started_at_ms)
      : null;
  const elapsedText =
    elapsedMs === null
      ? null
      : (() => {
          const sec = Math.floor(elapsedMs / 1000);
          const h = String(Math.floor(sec / 3600)).padStart(2, "0");
          const m = String(Math.floor((sec % 3600) / 60)).padStart(2, "0");
          const ss = String(sec % 60).padStart(2, "0");
          return `${h}:${m}:${ss}`;
        })();

  const action = formatRunBarAction(status.last_action);
  const activeName =
    modules.find((m) => m.id === status.active_scenario)?.display_name ??
    status.active_scenario ??
    "未知模块";

  const run = async (fn: () => Promise<BotStatus>, label: string) => {
    setBusy(true);
    setError(null);
    try {
      updateStatus(await fn());
    } catch (err) {
      clearTransition();
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className={
        inline
          ? "runbar-inline flex min-w-0 shrink items-center gap-2 rounded-full px-3 py-1"
          : "flex shrink-0 flex-wrap items-center gap-2 px-4 py-2"
      }
      style={
        inline
          ? {
              background: "var(--card)",
              border: "1px solid var(--border)",
              maxWidth: 560,
            }
          : {
              background: "var(--side-left)",
              borderBottom: "1px solid var(--border)",
            }
      }
      aria-label="全局运行条"
    >
      <span
        className="flex shrink-0 items-center gap-2 text-sm font-semibold"
        style={{ color: stateColor }}
      >
        <span
          className={`block h-2 w-2 rounded-full ${
            status.running && !status.paused && !transition ? "status-pulse" : ""
          }`}
          style={{ background: stateColor }}
        />
        {stateLabel}
      </span>
      <span
        className="runbar-detail block h-3 w-px shrink-0"
        style={{ background: "var(--border)" }}
        aria-hidden="true"
      />
      <span
        className="runbar-detail max-w-[112px] min-w-0 truncate text-sm"
        style={{ color: "var(--text-secondary)" }}
        title={activeName}
      >
        {activeName}
      </span>
      <span
        className="runbar-detail hidden shrink-0 text-sm tabular-nums xl:inline"
        style={{ color: "var(--text-muted)" }}
      >
        {status.matches_done} 场
      </span>
      {action ? (
        <span
          className="runbar-detail min-w-0 truncate text-xs"
          style={{ color: "var(--text-secondary)" }}
          title={`操作动作：${action}`}
        >
          {action}
        </span>
      ) : null}
      {elapsedText ? (
        <span
          className="runbar-detail hidden shrink-0 text-sm tabular-nums lg:inline"
          style={{ color: "var(--text-muted)" }}
          title="本次运行时长"
        >
          {elapsedText}
        </span>
      ) : null}
      <span className="min-w-0 flex-1" />
      {error ? (
        <span className="runbar-detail text-xs" style={{ color: "var(--danger)" }}>
          {error}
        </span>
      ) : null}
      <div className="flex shrink-0 items-center gap-1">
        <div className="relative" ref={menuRef}>
          <button
            type="button"
            className="runbar-circle-btn"
            aria-label="切换挂机模式"
            title="切换模式：直接切到另一个挂机模式（先停当前再启动目标，不二次确认）"
            disabled={busy}
            onClick={() => setMenuOpen((o) => !o)}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 14 14"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.35"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M2.5,4.8 H11.5 M9,2.3 L11.5,4.8 L9,7.3 M11.5,9.2 H2.5 M5,6.7 L2.5,9.2 L5,11.7" />
            </svg>
          </button>
          {menuOpen ? (
          <div
            className="absolute right-0 z-40 mt-1 max-h-64 w-48 overflow-y-auto rounded-xl py-1"
            style={{
              background: "var(--surface-elevated)",
              border: "1px solid var(--border)",
              backdropFilter: "blur(18px)",
              WebkitBackdropFilter: "blur(18px)",
              boxShadow: "0 12px 28px rgba(0, 0, 0, 0.45)",
            }}
            role="menu"
          >
            {modules.length === 0 ? (
              <div
                className="px-3 py-2 text-sm"
                style={{ color: "var(--text-muted)" }}
              >
                模块清单读取中…
              </div>
            ) : (
              modules.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  role="menuitem"
                  disabled={busy || m.id === status.active_scenario}
                  onClick={() => {
                    setMenuOpen(false);
                    void run(() => botSwitchScenario(m.id), "切换场景");
                  }}
                  className="block w-full px-3 py-2 text-left text-sm transition-colors hover:bg-white/10 disabled:opacity-50"
                  style={{ color: "var(--text-primary)" }}
                >
                  {m.display_name}
                  {m.id === status.active_scenario ? "（当前）" : ""}
                </button>
              ))
            )}
          </div>
        ) : null}
        </div>
        <button
          type="button"
          className="runbar-circle-btn"
          aria-label={status.paused ? "继续挂机" : "暂停挂机"}
          title={status.paused ? "继续挂机" : "暂停挂机"}
          disabled={busy}
          onClick={() =>
            void run(
              status.paused ? botResume : botPause,
              status.paused ? "恢复" : "暂停",
            )
          }
        >
          {status.paused ? (
            <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
              <path
                d="M3.2,2.2 L10.2,6 L3.2,9.8 Z"
                fill="currentColor"
                stroke="currentColor"
                strokeWidth="1"
                strokeLinejoin="round"
              />
            </svg>
          ) : (
            <svg
              width="12"
              height="12"
              viewBox="0 0 12 12"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              aria-hidden="true"
            >
              <path d="M3,2 V10 M9,2 V10" />
            </svg>
          )}
        </button>
        <button
          type="button"
          className="runbar-circle-btn runbar-circle-btn-stop"
          aria-label="停止挂机"
          title="停止挂机"
          disabled={busy}
          onClick={() => {
            markTransition("stopping");
            void run(botStop, "停止");
          }}
        >
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
            <rect x="2" y="2" width="8" height="8" rx="1.5" fill="currentColor" />
          </svg>
        </button>
      </div>
    </div>
  );
}
