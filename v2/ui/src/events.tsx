import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import type { BotEvent } from "./api";

/**
 * B2 结构化事件流：订阅后端 `bot-event`（LogEntry 扩展
 * {ts, level, module, kind, action, session/match_id, message}）。
 *
 * 现状（2026-12-04）：Rust 侧的 emit 由并行代理在做，全仓目前尚无
 * `emit("bot-event")` 调用——监听已按契约写好，emit 落地后自动联调，
 * 在此之前 connected 为 false，各消费方（首页事件、日志页、toast）
 * 全部回退到现有的 get_logs 轮询，不报错、不空白。
 * 非 Tauri 环境（纯浏览器预览）下 listen 不可用，同样回退轮询。
 */

const MAX_EVENTS = 200;

function eventKey(e: BotEvent): string {
  return `${e.ts}|${e.level}|${e.kind ?? ""}|${e.message}`;
}

/** 后端事件体是 unknown：只要 message 是字符串就收下，缺字段补默认值。 */
export function normalizeBotEvent(raw: unknown): BotEvent | null {
  if (raw === null || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (typeof r.message !== "string") return null;
  const str = (v: unknown): string | undefined =>
    typeof v === "string" && v ? v : undefined;
  return {
    ts: str(r.ts) ?? new Date().toISOString(),
    level: str(r.level) ?? "info",
    message: r.message,
    module: str(r.module),
    kind: str(r.kind),
    action: str(r.action),
    session: str(r.session),
    match_id: str(r.match_id),
  };
}

interface BotEventContextValue {
  /** 事件流是否已连上（listen 成功且收到过事件不作为必要条件）。 */
  connected: boolean;
  /** 最新在前，最多 200 条。 */
  events: BotEvent[];
}

const BotEventContext = createContext<BotEventContextValue>({
  connected: false,
  events: [],
});

export function BotEventProvider({ children }: { children: ReactNode }) {
  const [events, setEvents] = useState<BotEvent[]>([]);
  const [connected, setConnected] = useState(false);
  const seenRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    void listen<unknown>("bot-event", (ev) => {
      const e = normalizeBotEvent(ev.payload);
      if (!e) return;
      const key = eventKey(e);
      if (seenRef.current.has(key)) return;
      seenRef.current.add(key);
      if (seenRef.current.size > 2000) {
        // 集合只作去重用，定期清空防无限增长；重复事件最多再出现一次。
        seenRef.current = new Set([key]);
      }
      setEvents((prev) => [e, ...prev].slice(0, MAX_EVENTS));
    })
      .then((fn) => {
        if (cancelled) {
          fn();
          return;
        }
        unlisten = fn;
        setConnected(true);
      })
      .catch(() => {
        /* listen 不可用（后端未 emit / 非 Tauri 环境）：保持回退轮询 */
        setConnected(false);
      });
    return () => {
      cancelled = true;
      if (unlisten) unlisten();
    };
  }, []);

  const value = useMemo(
    () => ({ connected, events }),
    [connected, events],
  );
  return (
    <BotEventContext.Provider value={value}>
      {children}
    </BotEventContext.Provider>
  );
}

export function useBotEvents(): BotEventContextValue {
  return useContext(BotEventContext);
}
