import { useSyncExternalStore } from "react";
import { friendlyInvokeError, getReadiness } from "./api";
import { createReadinessPolling } from "./readinessPolling";

const store = createReadinessPolling(getReadiness, friendlyInvokeError, (a, b) =>
  a.pad_ok === b.pad_ok &&
  a.pad_label === b.pad_label &&
  a.pad_detail === b.pad_detail &&
  a.capture_ok === b.capture_ok &&
  a.ocr_ok === b.ocr_ok &&
  a.game_found === b.game_found &&
  a.schedule_summary === b.schedule_summary &&
  a.note === b.note,
);

export const refreshReadiness = store.refresh;

export function useReadiness() {
  return useSyncExternalStore(store.subscribe, store.getSnapshot);
}
