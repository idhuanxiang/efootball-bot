/** Replacing a subscription keeps the real IPC slot occupied until settlement.
 * Only the latest selection can publish (or request the next read). */
export function createSerialPolling<T>() {
  type Subscription = {
    request: () => Promise<T>;
    accept: (value: T) => void;
    failed: (error: unknown) => void;
    delay: number | null;
  };
  let current: Subscription | undefined;
  let pending = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function cancelTimer() {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  }

  async function run() {
    const active = current;
    if (!active || pending) return;
    pending = true;
    try {
      const value = await active.request();
      if (current === active) active.accept(value);
    } catch (error) {
      if (current === active) active.failed(error);
    } finally {
      pending = false;
      if (current !== active) {
        void run();
      } else if (active.delay !== null) {
        timer = setTimeout(() => {
          timer = undefined;
          void run();
        }, active.delay);
      }
    }
  }

  return function subscribe(subscription: Subscription) {
    cancelTimer();
    current = subscription;
    void run();
    return () => {
      if (current !== subscription) return;
      current = undefined;
      cancelTimer();
    };
  };
}
