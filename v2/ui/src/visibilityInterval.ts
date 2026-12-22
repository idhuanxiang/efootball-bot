export interface VisibilityIntervalTarget {
  hidden: boolean;
  addEventListener: (type: "visibilitychange", listener: () => void) => void;
  removeEventListener: (type: "visibilitychange", listener: () => void) => void;
}

export interface VisibilityIntervalTimers {
  setInterval: (fn: () => void, ms: number) => number;
  clearInterval: (id: number) => void;
}

export interface VisibilityIntervalOptions {
  /** Defaults to calling immediately when currently visible. */
  immediate?: boolean;
  doc?: VisibilityIntervalTarget;
  timers?: VisibilityIntervalTimers;
}

/**
 * Polls `callback` only while the document is visible and triggers an
 * immediate refresh when the window returns to the foreground.
 */
export function startVisibilityInterval(
  callback: () => void,
  intervalMs: number,
  options: VisibilityIntervalOptions = {},
): () => void {
  const doc = options.doc ?? (typeof document !== "undefined" ? document : undefined);
  const timers = options.timers ?? {
    setInterval: (fn: () => void, ms: number) => window.setInterval(fn, ms),
    clearInterval: (id: number) => window.clearInterval(id),
  };
  let disposed = false;

  const runIfVisible = () => {
    if (disposed) return;
    if (doc && doc.hidden) return;
    callback();
  };

  if (options.immediate !== false) {
    runIfVisible();
  }

  const timerId = timers.setInterval(runIfVisible, intervalMs);
  doc?.addEventListener("visibilitychange", runIfVisible);

  return () => {
    if (disposed) return;
    disposed = true;
    timers.clearInterval(timerId);
    doc?.removeEventListener("visibilitychange", runIfVisible);
  };
}
