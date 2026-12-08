import type { BotEvent } from "./api";

export function sameLog(a: BotEvent, b: BotEvent): boolean {
  return a.ts === b.ts && a.level === b.level && a.message === b.message &&
    a.module === b.module && a.kind === b.kind && a.action === b.action &&
    a.session === b.session && a.match_id === b.match_id;
}

/** Read the full history once. A small newest-first window normally suffices for
 * subsequent polls. A burst covering the whole window requires a new full read. */
export function createLogHistoryReader(
  read: (limit: number) => Promise<BotEvent[]>,
  historyLimit: number,
  deltaLimit: number,
) {
  let history: BotEvent[] | undefined;
  let pending: Promise<BotEvent[]> | undefined;
  const sameSlice = (a: BotEvent[], b: BotEvent[]) =>
    a.length === b.length && a.every((entry, i) => sameLog(entry, b[i]));
  function replace(next: BotEvent[]) {
    if (history === undefined || !sameSlice(history, next)) history = next;
    return history;
  }

  async function refresh() {
    const previous = history;
    if (!previous) return replace(await read(historyLimit));
    const recent = await read(deltaLimit);
    // A short page is the complete ring, including the empty ring.
    if (recent.length < deltaLimit) return replace(recent);
    const head = previous[0];
    const overlap = head ? recent.findIndex((entry) => sameLog(entry, head)) : -1;
    // Verify the suffix against the cached head before grafting. If the ring
    // only had a few rows, its old contents could end inside the new window.
    if (overlap >= 0) {
      const suffix = recent.slice(overlap);
      if (suffix.length <= previous.length &&
          suffix.every((entry, i) => sameLog(entry, previous[i]))) {
        if (overlap === 0) return previous;
        return replace(recent.slice(0, overlap).concat(previous).slice(0, historyLimit));
      }
    }
    return replace(await read(historyLimit));
  }

  return () => {
    if (!pending) {
      pending = refresh().finally(() => { pending = undefined; });
    }
    return pending;
  };
}
