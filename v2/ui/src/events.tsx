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
import { listen } from "@tauri-apps/api/event";
import type { BotEvent } from "./api";

/**
 * B2 结构化事件流：订阅后端 `bot-event`（LogEntry 扩展
 * {ts, level, module, kind, action, session/match_id, message}）。
 *
 * 后端在 `HostState::push_log_full`（`bot_host.rs`）每条日志都 emit，
 * 不是“尚无 emit 调用”（旧注释已过期）。突发节流：事件先攒进 buffer，
 * 每 500ms 最多 flush 一次到 state，攒满 25 条立即 flush——突发不再
 * 每条都逼全树重渲染。
 * 非 Tauri 环境（纯浏览器预览）下 listen 不可用，同样回退轮询。
 */

const MAX_EVENTS = 1200;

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
    session: str(r.session_id) ?? str(r.session),
    match_id: str(r.match_id),
  };
}

interface BotEventContextValue {
  /** 事件流是否已连上（listen 成功且收到过事件不作为必要条件）。 */
  connected: boolean;
  /** 最新在前，最多 1200 条。 */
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
  // 突发节流：先攒进 buffer，不直接 setState；flush 时把攒的（旧→新）
  // 倒序拼到 state 前面，截断到 MAX_EVENTS。
  const bufferRef = useRef<BotEvent[]>([]);
  const flushTimerRef = useRef<number | null>(null);
  const eventsRef = useRef<BotEvent[]>([]);
  eventsRef.current = events;

  const flush = useCallback(() => {
    flushTimerRef.current = null;
    const pending = bufferRef.current;
    if (pending.length === 0) return;
    bufferRef.current = [];
    const merged = [...pending]
      .reverse()
      .concat(eventsRef.current)
      .slice(0, MAX_EVENTS);
    eventsRef.current = merged;
    setEvents(merged);
  }, []);

  const scheduleFlush = useCallback(() => {
    if (bufferRef.current.length >= 25) {
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
      flush();
      return;
    }
    if (flushTimerRef.current === null) {
      flushTimerRef.current = window.setTimeout(flush, 500);
    }
  }, [flush]);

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
      bufferRef.current.push(e);
      scheduleFlush();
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
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
      // 卸载时丢弃未 flush 的残留事件，不再 setState。
      bufferRef.current = [];
    };
  }, [scheduleFlush]);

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
