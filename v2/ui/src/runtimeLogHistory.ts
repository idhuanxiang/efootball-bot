import { useEffect, useState } from "react";
import { getLogs } from "./api";
import type { BotEvent } from "./api";
import { createLogHistoryReader } from "./logHistory";
import { RUNTIME_LOG_HISTORY_LIMIT } from "./runtimeLogFilter";
import { createSerialPolling } from "./serialPolling";

// Shared between the homepage and the log rail, including in-flight requests
// during navigation. Normally moves 120 rows, not 1,200, per fallback read.
const readHistory = createLogHistoryReader(getLogs, RUNTIME_LOG_HISTORY_LIMIT, 120);

export function useRuntimeLogHistory(connected: boolean, interval: number): BotEvent[] {
  const [history, setHistory] = useState<BotEvent[]>([]);
  const [poll] = useState(() => createSerialPolling<BotEvent[]>());
  useEffect(() => poll({
    request: readHistory,
    accept: setHistory,
    failed: () => { /* Keep the last snapshot when IPC is unavailable. */ },
    // Keep one backfill even after listening connects; the live stream supplies
    // later events, but history before subscription must still be visible.
    delay: connected ? null : interval,
  }), [connected, interval, poll]);
  return history;
}
