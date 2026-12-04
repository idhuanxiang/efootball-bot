import { useCallback, useEffect, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStatus,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  listModules,
} from "../api";
import type { BotModule, BotStatus } from "../api";
import { formatLastAction } from "../actionLabels";
import { syncOverlayWithBot } from "../overlayAuto";
import { AccentButton, GhostButton } from "./ui";

/**
 * A4 全局 RunBar：运行中常驻、任何页面可见可控。
 * 状态点 / 模式名 / 场次 / 暂停·恢复 / 停止 / 切换下拉菜单。
 * 未运行时不占位（返回 null）；1 秒轮询 bot_status。
 */
export function RunBar() {
  const [status, setStatus] = useState<BotStatus | null>(null);
  const [modules, setModules] = useState<BotModule[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // 浮层接线：记上一次“会话是否活动”，只在启停边沿同步一次覆盖层显隐
  //（启动→显示，停止→隐藏；暂停/恢复不触发；首轮只记不触发）。
  const prevActiveRef = useRef<boolean | null>(null);

  const load = useCallback(async () => {
    try {
      const s = await botStatus();
      setStatus(s);
      const active = s.running || s.paused;
      if (prevActiveRef.current !== null && prevActiveRef.current !== active) {
        syncOverlayWithBot(active);
      }
      prevActiveRef.current = active;
    } catch {
      /* 轮询失败不刷屏，RunBar 保持上次状态 */
    }
  }, []);

  useEffect(() => {
    void load();
    void listModules()
      .then(setModules)
      .catch(() => {
        /* 模块清单失败时切换菜单为空，RunBar 其余功能照常 */
      });
    const t = window.setInterval(load, 1000);
    return () => window.clearInterval(t);
  }, [load]);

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
      setStatus(await fn());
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
      {status.paused ? (
        <AccentButton disabled={busy} onClick={() => void run(botResume, "恢复")}>
          {busy ? "执行中…" : "恢复"}
        </AccentButton>
      ) : (
        <AccentButton disabled={busy} onClick={() => void run(botPause, "暂停")}>
          {busy ? "执行中…" : "暂停"}
        </AccentButton>
      )}
      <AccentButton disabled={busy} onClick={() => void run(botStop, "停止")}>
        {busy ? "执行中…" : "停止"}
      </AccentButton>
      <div className="relative" ref={menuRef}>
        <GhostButton disabled={busy} onClick={() => setMenuOpen((o) => !o)}>
          切换模块 ▾
        </GhostButton>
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
    </div>
  );
}
