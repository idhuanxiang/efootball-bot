import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { useBotEvents } from "../events";
import type { BotEvent } from "../api";

/**
 * B5 应用内 toast：顶层轻量反馈层（C# 只有模态弹窗 + 日志 + 状态行，
 * 轻量事件没有不挡手的反馈通道；v2 此前也只有行内结果文案与 Modal）。
 * - info/warn 4s 自动消失，error 8s 后消失，均可手动关闭；
 * - 同时最多 4 条，超了丢最旧的；
 * - 可带一个跳转动作（如“查看日志”），点按后执行并关闭本条；
 * - 减弱动态开时无滑入动画，直接出现/消失。
 *
 * 事件源复用 B2（EventToastBridge）：error 级别、warn 级别与
 * 完成类 kind（打完一场 / 满级 / 停机）进 toast，常规日志不进。
 * OS 级系统通知（后台也弹）不在此做，需 @tauri-apps/plugin-notification
 * + Rust 注册，见遗留。
 */

export interface ToastItem {
  id: number;
  title: string;
  body?: string;
  level: "info" | "success" | "warn" | "error";
  actionLabel?: string;
  onAction?: () => void;
}

interface ToastContextValue {
  pushToast: (t: Omit<ToastItem, "id">) => void;
}

const ToastContext = createContext<ToastContextValue>({
  pushToast: () => {},
});

export function useToast(): ToastContextValue {
  return useContext(ToastContext);
}

let nextId = 1;

const AUTO_DISMISS_MS: Record<ToastItem["level"], number> = {
  info: 4000,
  success: 4000,
  warn: 4000,
  error: 8000,
};

function levelStyle(level: ToastItem["level"]): {
  border: string;
  dot: string;
} {
  if (level === "error")
    return { border: "var(--danger)", dot: "var(--danger)" };
  if (level === "warn") return { border: "var(--warn)", dot: "var(--warn)" };
  if (level === "success")
    return { border: "var(--toggle)", dot: "var(--toggle)" };
  return { border: "var(--border)", dot: "var(--accent)" };
}

function ToastLevelIcon({
  level,
  color,
}: {
  level: ToastItem["level"];
  color: string;
}) {
  const common = {
    width: 14,
    height: 14,
    viewBox: "0 0 16 16",
    fill: "none",
    stroke: color,
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    className: "mt-0.5 shrink-0",
    "aria-hidden": true,
  };
  if (level === "success") {
    return (
      <svg {...common}>
        <circle cx="8" cy="8" r="6.5" />
        <polyline points="5.2 8.2 7.2 10.2 11 6.2" />
      </svg>
    );
  }
  if (level === "error") {
    return (
      <svg {...common}>
        <circle cx="8" cy="8" r="6.5" />
        <line x1="5.7" y1="5.7" x2="10.3" y2="10.3" />
        <line x1="10.3" y1="5.7" x2="5.7" y2="10.3" />
      </svg>
    );
  }
  if (level === "warn") {
    return (
      <svg {...common}>
        <path d="M8 2.2 14 13H2L8 2.2Z" />
        <line x1="8" y1="6.4" x2="8" y2="9.4" />
        <circle cx="8" cy="11.3" r="0.6" fill={color} />
      </svg>
    );
  }
  return (
    <svg {...common}>
      <circle cx="8" cy="8" r="6.5" />
      <line x1="8" y1="7.4" x2="8" y2="11" />
      <circle cx="8" cy="5.2" r="0.6" fill={color} />
    </svg>
  );
}

export function ToastProvider({
  children,
}: {
  children: ReactNode;
}) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const timersRef = useRef<Map<number, number>>(new Map());

  const dismiss = useCallback((id: number) => {
    const t = timersRef.current.get(id);
    if (t !== undefined) {
      window.clearTimeout(t);
      timersRef.current.delete(id);
    }
    setToasts((prev) => prev.filter((x) => x.id !== id));
  }, []);

  const pushToast = useCallback(
    (t: Omit<ToastItem, "id">) => {
      const id = nextId++;
      const item: ToastItem = { ...t, id };
      setToasts((prev) => [...prev.slice(-3), item]);
      const timer = window.setTimeout(
        () => dismiss(id),
        AUTO_DISMISS_MS[item.level],
      );
      timersRef.current.set(id, timer);
    },
    [dismiss],
  );

  useEffect(() => {
    const timers = timersRef.current;
    return () => {
      timers.forEach((t) => window.clearTimeout(t));
      timers.clear();
    };
  }, []);

  const value = useMemo(() => ({ pushToast }), [pushToast]);

  return (
    <ToastContext.Provider value={value}>
      {children}
      <div
        aria-live="polite"
        className="pointer-events-none fixed bottom-10 right-4 z-50 flex w-80 max-w-[calc(100vw-2rem)] flex-col gap-2"
      >
        {toasts.map((t) => {
          const s = levelStyle(t.level);
          return (
            <div
              key={t.id}
              role="status"
              className="pointer-events-auto rounded-xl p-3 text-sm"
              style={{
                background: "var(--surface-elevated)",
                border: `1px solid ${s.border}`,
                backdropFilter: "blur(18px) saturate(1.25)",
                WebkitBackdropFilter: "blur(18px) saturate(1.25)",
                boxShadow: "0 10px 26px rgba(0,0,0,0.35)",
              }}
            >
              <div className="flex items-start gap-2">
                <ToastLevelIcon level={t.level} color={s.dot} />
                <div className="min-w-0 flex-1">
                  <div className="font-semibold">{t.title}</div>
                  {t.body ? (
                    <div
                      className="mt-0.5 break-words"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      {t.body}
                    </div>
                  ) : null}
                  {t.actionLabel && t.onAction ? (
                    <button
                      type="button"
                      onClick={() => {
                        t.onAction?.();
                        dismiss(t.id);
                      }}
                      className="mt-1.5 font-medium underline underline-offset-2"
                      style={{ color: "var(--accent-glow)" }}
                    >
                      {t.actionLabel}
                    </button>
                  ) : null}
                </div>
                <button
                  type="button"
                  aria-label="关闭提示"
                  onClick={() => dismiss(t.id)}
                  className="shrink-0 rounded px-1"
                  style={{ color: "var(--text-muted)" }}
                >
                  ✕
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </ToastContext.Provider>
  );
}

/** B2 → B5 桥接：结构化事件流里值得打扰人的才进 toast。 */
const NOTABLE_KINDS = new Set([
  "match_done",
  "match_complete",
  "match_end",
  "max_level",
  "stopped",
  "stopped_done",
  "error",
]);

export function EventToastBridge({
  onGoLogs,
}: {
  onGoLogs: () => void;
}) {
  const { events } = useBotEvents();
  const { pushToast } = useToast();
  const seenRef = useRef<Set<string>>(new Set());
  // §四-3 双 toast 去重：后端一次启动拒绝会写两遍同一条 error 日志
  //（refuse_start 里 note_error + log 各发一次 bot-event，ts 不同，
  // 事件层按 ts 去重拦不住），桥接这里按“内容”再拦一道：同一
  // level+kind+文案 5 秒内只弹一次。5 秒窗口外的真重复仍正常弹，
  // 不吞掉用户该看到的后续报错。
  const lastPushedRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    for (const e of events) {
      const key = `${e.ts}|${e.level}|${e.kind ?? ""}|${e.message}`;
      if (seenRef.current.has(key)) continue;
      seenRef.current.add(key);
      if (seenRef.current.size > 500) seenRef.current = new Set([key]);
      const level = e.level.toLowerCase();
      const notableKind = e.kind !== undefined && NOTABLE_KINDS.has(e.kind);
      if (level !== "error" && level !== "fatal" && level !== "warn" && level !== "warning" && !notableKind) {
        continue;
      }
      const dedupeKey = `${level}|${e.kind ?? ""}|${e.message}`;
      const now = Date.now();
      const last = lastPushedRef.current.get(dedupeKey);
      if (last !== undefined && now - last < 5000) continue;
      lastPushedRef.current.set(dedupeKey, now);
      if (lastPushedRef.current.size > 200) {
        // 只留最近 200 条的去重时间戳，防无限增长。
        const cutoff = now - 5000;
        for (const [k, t] of lastPushedRef.current) {
          if (t < cutoff) lastPushedRef.current.delete(k);
        }
      }
      if (level === "error" || level === "fatal") {
        pushToast({
          title: e.kind === "error" ? "运行出错" : "错误",
          body: e.message,
          level: "error",
          actionLabel: "查看日志",
          onAction: onGoLogs,
        });
      } else if (level === "warn" || level === "warning") {
        pushToast({ title: "警告", body: e.message, level: "warn" });
      } else if (notableKind) {
        pushToast({
          title: kindTitle(e),
          body: e.message,
          level: "info",
          actionLabel: "查看日志",
          onAction: onGoLogs,
        });
      }
      // 常规日志（info 且 kind 不在值得打扰之列）不进 toast。
    }
  }, [events, pushToast, onGoLogs]);

  return null;
}

function kindTitle(e: BotEvent): string {
  switch (e.kind) {
    case "match_done":
    case "match_complete":
    case "match_end":
      return "打完一场";
    case "max_level":
      return "满级检出";
    case "stopped":
    case "stopped_done":
      return "挂机已停止";
    default:
      return "事件";
  }
}
