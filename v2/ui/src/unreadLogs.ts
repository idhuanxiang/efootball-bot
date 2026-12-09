interface LogIdentity {
  ts: string;
  level: string;
  message: string;
}

/** The same identity used to reconcile the polling and event-stream copies. */
export function unreadLogKey(row: LogIdentity): string {
  return JSON.stringify([row.ts, row.level, row.message]);
}

function timeOrder(a: string, b: string): number {
  const ams = Date.parse(a);
  const bms = Date.parse(b);
  if (!Number.isFinite(ams) || !Number.isFinite(bms)) return a.localeCompare(b);
  if (ams !== bms) return ams - bms;
  // Rust's RFC3339 timestamps can be more precise than Date.parse's milliseconds.
  const fraction = (ts: string) => (ts.match(/\.(\d+)(?:Z|[+-]\d{2}:\d{2})$/i)?.[1] ?? "")
    .padEnd(9, "0").slice(0, 9);
  return fraction(a).localeCompare(fraction(b));
}

/**
 * Count arrivals, not changes in list length or filter membership. A watermark
 * prevents an older polling backfill from becoming a new arrival after the
 * capped event window rotates. Filters are evaluated only when a row arrives.
 */
export function createUnreadLogTracker() {
  let newest: string | undefined;
  let newestKeys = new Set<string>();
  let count = 0;
  let previousSnapshot: readonly LogIdentity[] | undefined;

  function markRead() {
    count = 0;
  }

  function update(all: readonly LogIdentity[], visible: readonly LogIdentity[], follow: boolean): number {
    if (follow) markRead();
    if (previousSnapshot === all) return count;
    previousSnapshot = all;
    const visibleKeys = !follow && newest !== undefined ? new Set(visible.map(unreadLogKey)) : undefined;
    const previousNewest = newest;
    const previousKeys = newestKeys;
    const arrivals = new Set<string>();
    let latest = previousNewest;
    let latestKeys = new Set(previousKeys);

    for (const row of all) {
      const key = unreadLogKey(row);
      const order = previousNewest === undefined ? -1 : timeOrder(row.ts, previousNewest);
      if (visibleKeys?.has(key) && (order > 0 || (order === 0 && !previousKeys.has(key)))) {
        arrivals.add(key);
      }

      const latestOrder = latest === undefined ? 1 : timeOrder(row.ts, latest);
      if (latestOrder > 0) {
        latest = row.ts;
        latestKeys = new Set([key]);
      } else if (latestOrder === 0) {
        latestKeys.add(key);
      }
    }
    newest = latest;
    newestKeys = latestKeys;
    count += arrivals.size;
    return count;
  }

  return { update, markRead };
}
