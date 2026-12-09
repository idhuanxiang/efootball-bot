type Snapshot<T> = { ready: T | null; error: string | null; refreshing: boolean };
type Priority = "poll" | "refresh" | "after-change";

export const READINESS_TIMEOUT_MESSAGE = "环境检测超时，仍在等待后台返回";

export function createReadinessPolling<T>(
  request: (force: boolean) => Promise<T>,
  errorText: (error: unknown) => string,
  equal: (a: T, b: T) => boolean,
  timeoutMs = 10_000,
) {
  let state: Snapshot<T> = { ready: null, error: null, refreshing: false };
  const listeners = new Set<() => void>();
  let active: { force: boolean; wait: VisibleWait } | undefined;
  let queued: VisibleWait | undefined;
  let revision = 0;

  type VisibleWait = {
    done: Promise<void>;
    expired: () => boolean;
    complete: () => void;
  };

  function publish(next: Snapshot<T>) {
    if (next.ready === state.ready && next.error === state.error && next.refreshing === state.refreshing) return;
    state = next;
    listeners.forEach((listener) => listener());
  }

  function visibleWait(): VisibleWait {
    const started = revision;
    let expired = false;
    let resolve!: () => void;
    const done = new Promise<void>((complete) => { resolve = complete; });
    const timer = setTimeout(() => {
      expired = true;
      if (started === revision) {
        publish({ ...state, error: READINESS_TIMEOUT_MESSAGE, refreshing: false });
      }
      resolve();
    }, timeoutMs);
    return {
      done,
      expired: () => expired,
      complete: () => {
        clearTimeout(timer);
        resolve();
      },
    };
  }

  function start(force: boolean, wait = visibleWait()): Promise<void> {
    const started = revision;
    active = { force, wait };
    void Promise.resolve().then(async () => {
      try {
        const next = await request(force);
        if (started === revision) {
          const ready = state.ready !== null && equal(state.ready, next) ? state.ready : next;
          publish({ ...state, ready, error: null });
        }
      } catch (error) {
        if (started === revision) publish({ ...state, error: errorText(error) });
      } finally {
        // A visible timeout only ends the button's wait. The lane is released
        // here, by actual IPC settlement, so timeouts never spawn duplicates.
        active = undefined;
        const followup = queued;
        queued = undefined;
        if (followup) void start(true, followup);
        else if (force) publish({ ...state, refreshing: false });
        wait.complete();
      }
    });
    if (force && !wait.expired()) publish({ ...state, refreshing: true });
    return wait.done;
  }

  function refresh(priority: Priority = "poll"): Promise<void> {
    if (queued) return queued.done;
    if (!active) return start(priority !== "poll");
    if (priority === "poll" || (active.force && !active.wait.expired() && priority !== "after-change")) {
      return active.wait.done;
    }
    // A forced probe must actually bypass the backend cache, but it must wait
    // for the physical IPC currently in progress. Its older result is obsolete.
    revision++;
    queued = visibleWait();
    publish({ ...state, refreshing: true });
    return queued.done;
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
