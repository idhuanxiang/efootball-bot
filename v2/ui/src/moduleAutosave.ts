// One writer across page remounts. An edit arriving during IPC replaces only
// the waiting snapshot. The next diff is calculated after the last ACK.
export function createModuleAutosave(delay = 350) {
  type Job = () => Promise<void>;
  let waiting: Job | undefined;
  let active: Promise<boolean> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  function schedule(job: Job) {
    waiting = job;
    clearTimeout(timer);
    timer = setTimeout(flush, delay);
  }
  function flush(): Promise<boolean> {
    clearTimeout(timer);
    if (active) return active;
    if (!waiting) return Promise.resolve(true);
    active = Promise.resolve().then(async () => {
      try {
        while (waiting) {
          const write = waiting;
          waiting = undefined;
          try {
            await write();
          } catch {
            if (waiting) continue;
            waiting = write;
            return false;
          }
        }
        return true;
      } finally {
        clearTimeout(timer);
        active = undefined;
      }
    });
    return active;
  }
  function discard() {
    clearTimeout(timer);
    waiting = undefined;
  }
  return { schedule, flush, discard };
}

export const moduleAutosave = createModuleAutosave();
