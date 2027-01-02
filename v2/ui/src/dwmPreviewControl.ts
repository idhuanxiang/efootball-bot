type Listener = (suspended: boolean) => void;

let baseSuspended = false;
let overlayLocks = 0;
const listeners = new Set<Listener>();

function effectiveSuspended(): boolean {
  return baseSuspended || overlayLocks > 0;
}

function notify(prev: boolean): void {
  const next = effectiveSuspended();
  if (prev === next) return;
  for (const listener of listeners) {
    listener(next);
  }
}

export function isMainDwmPreviewSuspended(): boolean {
  return effectiveSuspended();
}

export function setMainDwmPreviewSuspended(next: boolean): void {
  const prev = effectiveSuspended();
  baseSuspended = next;
  notify(prev);
}

export function acquireMainDwmPreviewOverlay(): () => void {
  const prev = effectiveSuspended();
  overlayLocks += 1;
  notify(prev);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const prevEffective = effectiveSuspended();
    overlayLocks = Math.max(0, overlayLocks - 1);
    notify(prevEffective);
  };
}

export function subscribeMainDwmPreviewSuspend(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
