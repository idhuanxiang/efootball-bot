type Listener = (suspended: boolean) => void;

let suspended = false;
const listeners = new Set<Listener>();

export function isMainDwmPreviewSuspended(): boolean {
  return suspended;
}

export function setMainDwmPreviewSuspended(next: boolean): void {
  if (suspended === next) return;
  suspended = next;
  for (const listener of listeners) {
    listener(next);
  }
}

export function subscribeMainDwmPreviewSuspend(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
