import { useCallback, useEffect, useRef, useState } from "react";
import {
  getConfig,
  parkPreflight,
  relaunchElevated,
  setConfig,
  type ParkPreflight,
} from "../api";
import { AccentButton, GhostButton, SectionTitle, cardStyle } from "./ui";

/**
 * 开跑前的停靠预检闸门。
 *
 * 背景：游戏 `eFootball.exe` 以管理员启动，v2 是 `asInvoker`（不强制每次
 * 弹 UAC 是有意的——主推的进程内代理不需要管理员）。但 UIPI 不允许低权限
 * 进程移动高权限窗口，于是「开了后台停靠」时停靠必然失败，过去只会在会话
 * 启动后往日志里写一句「停靠失败（继续前台挂机）」，用户看到的只是游戏
 * 窗口没被移走。
 *
 * 现在改成开跑前就问：`guard()` 返回 true 才继续启动；被拦时弹自家对话框，
 * 让用户在「以管理员身份重启 / 关掉后台停靠 / 就前台挂着」之间选，而不是
 * 事后翻日志。
 *
 * 预检本身失败（command 报错）不阻断启动——宁可前台挂机，也不要因为一个
 * 检查把功能挡死。
 */
export function useParkGate() {
  const [blocked, setBlocked] = useState<ParkPreflight | null>(null);
  const resolverRef = useRef<((ok: boolean) => void) | null>(null);

  const guard = useCallback(async (): Promise<boolean> => {
    let info: ParkPreflight;
    try {
      info = await parkPreflight();
    } catch {
      return true;
    }
    if (!info.blocked) return true;
    return await new Promise<boolean>((resolve) => {
      resolverRef.current = resolve;
      setBlocked(info);
    });
  }, []);

  const settle = useCallback((ok: boolean) => {
    resolverRef.current?.(ok);
    resolverRef.current = null;
    setBlocked(null);
  }, []);

  const dialog = blocked ? (
    <ParkGateDialog info={blocked} onSettle={settle} />
  ) : null;

  return { guard, dialog };
}

function ParkGateDialog({
  info,
  onSettle,
}: {
  info: ParkPreflight;
  onSettle: (ok: boolean) => void;
}) {
  const [busy, setBusy] = useState<"relaunch" | "disable" | null>(null);
  const [err, setErr] = useState<string | null>(null);

  // Esc 等同于「就前台挂着」：不挡用户，直接把当前选择当继续。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && busy === null) onSettle(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onSettle]);

  const doRelaunch = () => {
    setBusy("relaunch");
    setErr(null);
    void relaunchElevated()
      .then(() => {
        // 新实例已在启动，本进程约 1.2 秒后退出；不再继续本次启动。
        onSettle(false);
      })
      .catch((e) => {
        setErr(String(e));
        setBusy(null);
      });
  };

  const doDisablePark = () => {
    setBusy("disable");
    setErr(null);
    void getConfig()
      .then((cfg) => {
        const next = {
          ...cfg,
          BackgroundParking: { ...(cfg.BackgroundParking ?? {}), Enabled: false },
        };
        return setConfig(next).then(() => next);
      })
      .then(() => {
        onSettle(true);
      })
      .catch((e) => {
        setErr(String(e));
        setBusy(null);
      });
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.55)" }}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="后台停靠需要管理员权限"
        className="w-full max-w-md p-5"
        style={{
          ...cardStyle(),
          background: "var(--surface-elevated)",
          backdropFilter: "blur(18px)",
          WebkitBackdropFilter: "blur(18px)",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <SectionTitle>后台停靠需要管理员权限</SectionTitle>
        <div
          className="mt-3 text-sm leading-6"
          style={{ color: "var(--text-secondary)" }}
        >
          <p>{info.reason}</p>
          <p className="mt-2">
            以管理员身份重启后，后台停靠、ViGEm 手柄和重启游戏都会恢复正常。
            不重启也不影响前台挂机，只是游戏窗口会留在屏幕上。
          </p>
          {err ? (
            <p className="mt-2 text-xs" style={{ color: "var(--danger)" }}>
              {err}
            </p>
          ) : null}
        </div>
        <div className="mt-4 flex flex-wrap items-center justify-end gap-2">
          <GhostButton
            disabled={busy !== null}
            onClick={() => onSettle(true)}
            title="保持当前权限，游戏窗口留在屏幕上继续挂机"
          >
            前台挂机
          </GhostButton>
          <GhostButton
            disabled={busy !== null}
            onClick={doDisablePark}
            title="关掉「后台停靠」后再开始，下次启动不再提示"
          >
            {busy === "disable" ? "正在关闭…" : "关闭后台停靠"}
          </GhostButton>
          <AccentButton disabled={busy !== null} onClick={doRelaunch}>
            {busy === "relaunch" ? "正在提权…" : "以管理员身份重启"}
          </AccentButton>
        </div>
      </div>
    </div>
  );
}

/**
 * 设置页用的一行提示：未提权时说明「这项功能需要管理员」并给一键提权。
 * 已提权时什么都不渲染（不占地方）。
 */
export function ElevationHint({
  text,
  elevated,
  compact = false,
}: {
  text: string;
  elevated: boolean | null;
  /** 紧凑版：只一行小字 + 文字按钮（嵌在设置行右侧用）。 */
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  if (elevated !== false) return null;

  const doRelaunch = () => {
    setBusy(true);
    setErr(null);
    void relaunchElevated().catch((e) => {
      setErr(String(e));
      setBusy(false);
    });
  };

  return (
    <span
      className="flex max-w-full flex-wrap items-center gap-2 rounded-lg px-3 py-2 text-xs leading-5"
      style={{
        background: "var(--side-left)",
        border: "1px solid var(--border)",
        color: "var(--text-secondary)",
      }}
    >
      <span className="min-w-0 flex-1">
        {text}
        {err ? (
          <span className="ml-1" style={{ color: "var(--danger)" }}>
            {err}
          </span>
        ) : null}
      </span>
      <GhostButton
        small={compact}
        disabled={busy}
        onClick={doRelaunch}
        title="重启本程序并请求管理员权限（弹一次 UAC）"
      >
        {busy ? "正在提权…" : "以管理员身份重启"}
      </GhostButton>
    </span>
  );
}
