type Snapshot<T> = { ready: T | null; error: string | null; refreshing: boolean };
type Priority = "poll" | "refresh" | "after-change";

export function createReadinessPolling<T>(
  request: (force: boolean) => Promise<T>,
  errorText: (error: unknown) => string,
  equal: (a: T, b: T) => boolean,
) {
  let state: Snapshot<T> = { ready: null, error: null, refreshing: false };
  const listeners = new Set<() => void>();
  let active: { force: boolean; done: Promise<void> } | undefined;
  let queued: { done: Promise<void>; resolve: () => void } | undefined;
  let revision = 0;

  function publish(next: Snapshot<T>) {
    if (next.ready === state.ready && next.error === state.error && next.refreshing === state.refreshing) return;
    state = next;
    listeners.forEach((listener) => listener());
  }

  function start(force: boolean): Promise<void> {
    const started = revision;
    const done = Promise.resolve().then(async () => {
      try {
        const next = await request(force);
        if (started === revision) {
          const ready = state.ready !== null && equal(state.ready, next) ? state.ready : next;
          publish({ ...state, ready, error: null });
        }
      } catch (error) {
        if (started === revision) publish({ ...state, error: errorText(error) });
      } finally {
        active = undefined;
        const followup = queued;
        queued = undefined;
        if (followup) void start(true).then(followup.resolve, followup.resolve);
        else if (force) publish({ ...state, refreshing: false });
      }
    });
    active = { force, done };
    if (force) publish({ ...state, refreshing: true });
    return done;
  }

  function refresh(priority: Priority = "poll"): Promise<void> {
    if (queued) return queued.done;
    if (!active) return start(priority !== "poll");
    if (priority === "poll" || (active.force && priority !== "after-change")) return active.done;
    // A forced probe must actually bypass the backend cache, but it must wait
    // for the physical IPC currently in progress. Its older result is obsolete.
    revision++;
    let resolve!: () => void;
    const done = new Promise<void>((complete) => { resolve = complete; });
    queued = { done, resolve };
    publish({ ...state, refreshing: true });
    return done;
  }

  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    refresh,
  };
}
