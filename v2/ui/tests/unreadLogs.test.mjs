import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/unreadLogs.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createUnreadLogTracker } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const row = (index, level = "info") => ({
  ts: `2026-12-09T02:00:00.${String(index).padStart(9, "0")}+00:00`,
  level,
  message: `line ${index}`,
});
const range = (start, count) => Array.from({ length: count }, (_, i) => row(start - i));

for (const cap of [200, 1200]) {
  test(`new arrivals count while the capped ${cap}-row history rotates`, () => {
    const tracker = createUnreadLogTracker();
    const baseline = range(4000, cap);
    assert.equal(tracker.update(baseline, baseline, true), 0);
    const first = range(4001, cap);
    assert.equal(tracker.update(first, first, false), 1);
    assert.equal(tracker.update(first, first, false), 1, "stream and poll don't count a row twice");
    const burst = range(4001 + cap, cap);
    assert.equal(tracker.update(burst, burst, false), 1 + cap, "even without overlap");
    assert.equal(tracker.update(burst, burst, true), 0);
  });
}

test("changing level or search filters doesn't count existing logs", () => {
  const tracker = createUnreadLogTracker();
  const previous = [row(3), row(2, "warn"), row(1)];
  assert.equal(tracker.update(previous, [previous[1]], true), 0);
  assert.equal(tracker.update(previous, previous, false), 0);
  const infoArrival = [row(4), ...previous];
  assert.equal(tracker.update(infoArrival, [previous[1]], false), 0);
  assert.equal(tracker.update(infoArrival, infoArrival, false), 0, "hidden arrivals aren't counted retroactively");
  const warnArrival = [row(5, "warn"), ...infoArrival];
  assert.equal(tracker.update(warnArrival, [warnArrival[0]], false), 1);
  tracker.markRead();
  assert.equal(tracker.update(warnArrival, warnArrival, false), 0);
});

test("backfills and out-of-order or duplicate deliveries do not inflate unread", () => {
  const tracker = createUnreadLogTracker();
  const head = row(10);
  assert.equal(tracker.update([head], [head], true), 0);
  const older = [row(9), row(8)];
  assert.equal(tracker.update(older, older, false), 0);
  const next = row(11);
  assert.equal(tracker.update([head, next, next, ...older], [next, ...older], false), 1);
  assert.equal(tracker.update([head, ...older], [head, ...older], false), 1);
  assert.equal(tracker.update([next], [next], false), 1);
});
