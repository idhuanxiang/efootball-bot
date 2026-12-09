/** Sharing the underlying operation, not a timed-out wrapper, is essential:
 * the Tauri IPC has no cancellation. A slow request must occupy the only slot
 * until its actual response (including errors). */
export function singleFlight<T>(request: () => Promise<T>): () => Promise<T> {
  let pending: Promise<T> | undefined;
  return () => {
    if (pending) return pending;
    pending = Promise.resolve().then(request).finally(() => {
      pending = undefined;
    });
    return pending;
  };
}

/** Returns one poll/cleanup pair. Delay is informational, never a cancellation. */
export function createStatusPoll<T>(
  request: () => Promise<T>,
  callbacks: {
    accept: (status: T) => void;
    failed: (error: unknown) => void;
    delayed: () => void;
  },
  delayMs: number,
) {
  let busy = false;
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function poll() {
    if (busy || disposed) return;
    busy = true;
    timer = setTimeout(() => {
      if (!disposed) callbacks.delayed();
    }, delayMs);
    try {
      const status = await request();
      if (!disposed) callbacks.accept(status);
    } catch (error) {
      if (!disposed) callbacks.failed(error);
    } finally {
      clearTimeout(timer);
      busy = false;
    }
  }

  function dispose() {
    disposed = true;
    clearTimeout(timer);
  }

  return { poll, dispose };
}
