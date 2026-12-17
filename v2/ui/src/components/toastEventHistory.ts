import type { BotEvent } from "../api";

// The provider already bounds its visible event history. Keep keys for that
// entire snapshot; resetting halfway through it replays old notifications.
const MAX_TOAST_EVENT_AGE_MS = 15_000;

export function collectNewToastEvents(events: readonly BotEvent[], seen: ReadonlySet<string>, now: number) {
  const nextKeys = new Set<string>();
  const freshEvents: BotEvent[] = [];
  for (const event of events) {
    const key = `${event.ts}|${event.level}|${event.kind ?? ""}|${event.message}`;
    if (nextKeys.has(key)) continue;
    nextKeys.add(key);
    if (seen.has(key)) continue;
    const time = Date.parse(event.ts);
    if (Number.isFinite(time) && now - time <= MAX_TOAST_EVENT_AGE_MS) freshEvents.push(event);
  }
  // The provider lists newest first. Present old-to-new so the newest alert
  // remains visible when the toast viewport caps the stack to four.
  return { nextKeys, freshEvents: freshEvents.reverse() };
}
