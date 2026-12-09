/** One actual request per reader. Invalidation does not cancel IPC or free its
 * slot: only physical settlement does. Explicit refreshes coalesce to one
 * follow-up; interval ticks never queue work. */
type Request = (isCurrent: () => boolean) => Promise<void>;

/** A slot may outlive a component. Replacements wait for old IPC without
 * inheriting its response; stale queued work checks generation before invoking. */
export function createPollLane() {
  let tail = Promise.resolve();
  return (task: () => Promise<void> | undefined): Promise<void> => {
    const next = tail.then(task);
    tail = next.catch(() => {});
    return next;
  };
}

export function createGuardedPolling(lane = createPollLane()) {
  let generation = 0;
  let lease: object | undefined;
  let holds = 0;
  let inFlight: Promise<void> | undefined;
  let queued: { request: Request; done: () => void } | undefined;

  function invalidate() {
    generation++;
    queued?.done();
    queued = undefined;
  }

  function connect() {
    invalidate();
    const attached = {};
    lease = attached;
    return () => {
      if (lease !== attached) return;
      lease = undefined;
      invalidate();
    };
  }

  function hold() {
    holds++;
    invalidate();
    let released = false;
    return () => {
      if (!released) {
        released = true;
        holds--;
      }
    };
  }

  function run(request: Request, refresh = false): Promise<void> {
    if (!lease || holds) return Promise.resolve();
    if (refresh) invalidate();
    if (inFlight) {
      if (!refresh) return inFlight;
      return new Promise((done) => {
        queued = { request, done };
      });
    }
    const version = generation;
    const isCurrent = () => lease !== undefined && version === generation;
    inFlight = lane(() => isCurrent() ? request(isCurrent) : undefined)
      .finally(() => {
        inFlight = undefined;
        const next = queued;
        queued = undefined;
        if (next) void run(next.request).then(next.done, next.done);
      });
    return inFlight;
  }

  return { connect, invalidate, hold, run };
}

/** Keep the real IPC active until its response, but show a timeout while the
 * current screen is still waiting. A timeout never permits an overlapping retry. */
export async function waitForPoll<T>(
  request: () => Promise<T>,
  delay: number,
  delayed: () => void,
): Promise<T> {
  const timer = setTimeout(delayed, delay);
  try {
    return await request();
  } finally {
    clearTimeout(timer);
  }
}
