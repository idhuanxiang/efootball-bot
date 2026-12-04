import { useEffect, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  listModules,
} from "../api";
import type { BotModule, BotStatus } from "../api";
import { useBotStatus } from "../botStatus";
import { formatLastAction } from "../actionLabels";
import { syncOverlayWithBot } from "../overlayAuto";

/**
 * A4 全局 RunBar：运行中常驻、任何页面可见可控。
 * 状态点 / 模式名 / 场次 / 暂停·恢复 / 停止 / 切换下拉菜单。
 * 未运行时不占位（返回 null）；状态来自共享 BotStatusProvider
 *（全应用唯一的 1s bot_status 轮询），本组件不再自己轮询。
 */
export function RunBar() {
  const { status, updateStatus } = useBotStatus();
  const [modules, setModules] = useState<BotModule[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // 浮层接线：记上一次“会话是否活动”，只在启停边沿同步一次覆盖层显隐
  //（启动→显示，停止→隐藏；暂停/恢复不触发；首轮只记不触发）。
  const prevActiveRef = useRef<boolean | null>(null);

  useEffect(() => {
    if (!status) return;
    const active = status.running || status.paused;
    if (prevActiveRef.current !== null && prevActiveRef.current !== active) {
      syncOverlayWithBot(active);
    }
    prevActiveRef.current = active;
  }, [status]);

  useEffect(() => {
    void listModules()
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

  if (!status || (!status.running && !status.paused)) return null;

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
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="flex shrink-0 flex-wrap items-center gap-2 px-4 py-2"
      style={{
        background: "var(--side-left)",
        borderBottom: "1px solid var(--border)",
      }}
      aria-label="全局运行条"
    >
      <span
        className="flex items-center gap-2 text-sm font-semibold"
        style={{ color: status.paused ? "var(--accent-glow)" : "var(--toggle)" }}
      >
        <span
          className="block h-2 w-2 rounded-full"
          style={{
            background: status.paused ? "var(--accent-glow)" : "var(--toggle)",
          }}
        />
        {status.paused ? "已暂停" : "运行中"} · {activeName}
      </span>
      <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
        {status.matches_done} 场 · 关键 {status.key_matches} 场
      </span>
      {status.last_action ? (
        <span
          className="min-w-0 flex-1 truncate text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          {formatLastAction(status.last_action)}
        </span>
      ) : (
        <span className="min-w-0 flex-1" />
      )}
      {error ? (
        <span className="text-xs" style={{ color: "var(--danger)" }}>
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
            className="absolute right-0 z-40 mt-1 w-48 overflow-hidden rounded-xl py-1"
            style={{
              background: "var(--card)",
              border: "1px solid var(--border)",
              backdropFilter: "blur(14px)",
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
                  className="block w-full px-3 py-2 text-left text-sm disabled:opacity-50"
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
          onClick={() => void run(botStop, "停止")}
        >
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
            <rect x="2" y="2" width="8" height="8" rx="1.5" fill="currentColor" />
          </svg>
        </button>
      </div>
    </div>
  );
}
