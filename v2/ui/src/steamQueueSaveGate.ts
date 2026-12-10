/** Serialize queue writes across page navigation. Starting waits for the most
 * recent write and doesn't silently use stale values after a failed save. */
type QueueField = "enabled" | "accounts" | "tasks" | "manualOrder";

export function createSteamQueueSaveGate() {
  let tail: Promise<void> = Promise.resolve();
  const failed = new Set<QueueField>();

  function write<T>(fields: readonly QueueField[], commit: () => Promise<T>): Promise<T> {
    const result = tail.then(commit);
    tail = result.then(
      () => { for (const field of fields) failed.delete(field); },
      () => { for (const field of fields) failed.add(field); },
    );
    return result;
  }

  async function wait(): Promise<ReadonlySet<QueueField>> {
    let observed: Promise<void>;
    do {
      observed = tail;
      await observed;
    } while (observed !== tail);
    return new Set(failed);
  }

  return { write, wait };
}
