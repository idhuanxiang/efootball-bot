import type { PadBackendStatus } from "./api";

// Steam can return before the process, window and proxy are ready.
export function watchPadStatus(
  read: () => Promise<PadBackendStatus>,
  publish: (status: PadBackendStatus | null) => void,
  launching: boolean,
) {
  let cancelled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let remaining = launching ? 20 : 0;
  const probe = async () => {
    const status = await read().catch(() => null);
    if (cancelled) return;
    publish(status);
    const ready = status?.game_running && status.game_window_mode &&
      (status.backend !== "XInputProxy" || status.proxy_loaded === true);
    if (!ready && remaining-- > 0) timer = setTimeout(probe, 3000);
  };
  void probe();
  return () => {
    cancelled = true;
    clearTimeout(timer);
  };
}
