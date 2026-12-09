import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/readinessPolling.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createReadinessPolling, READINESS_TIMEOUT_MESSAGE } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

function fixture(timeoutMs) {
  const calls = [];
  const poller = createReadinessPolling((force) => new Promise((resolve, reject) => {
    calls.push({ force, resolve, reject });
  }), (err) => err.message, (a, b) => a === b, timeoutMs);
  return { calls, poller };
}

test("homepage/status bar, visibility and timer all share the pending IPC", async () => {
  const { calls, poller } = fixture();
  const drawn = [];
  const unsubscribe = poller.subscribe(() => drawn.push(poller.getSnapshot()));
  const a = poller.refresh();
  for (let i = 0; i < 20; i++) assert.equal(poller.refresh(), a);
  await Promise.resolve();
  assert.deepEqual(calls.map((c) => c.force), [false]);
  calls[0].resolve("same");
  await a;
  const b = poller.refresh();
  await Promise.resolve();
  calls[1].resolve("same");
  await b;
  assert.deepEqual(drawn, [{ ready: "same", error: null, refreshing: false }]);
  unsubscribe();
});

test("manual refresh waits for one physical request; its obsolete success never publishes", async () => {
  const { calls, poller } = fixture();
  const drawn = [];
  poller.subscribe(() => drawn.push(poller.getSnapshot().ready));
  const a = poller.refresh();
  await Promise.resolve();
  const b = poller.refresh("refresh");
  assert.equal(poller.refresh("refresh"), b);
  assert.equal(poller.refresh(), b);
  assert.equal(calls.length, 1);
  assert.equal(poller.getSnapshot().refreshing, true);
  calls[0].resolve("stale");
  await a;
  assert.deepEqual(calls.map((c) => c.force), [false, true]);
  calls[1].resolve("fresh");
  await b;
  assert.ok(!drawn.includes("stale"));
  assert.deepEqual(poller.getSnapshot(), { ready: "fresh", error: null, refreshing: false });
});

test("a game launch invalidates a running forced probe; failure preserves last known state", async () => {
  const { calls, poller } = fixture();
  const a = poller.refresh();
  await Promise.resolve();
  calls[0].resolve("last good");
  await a;
  const b = poller.refresh("refresh");
  await Promise.resolve();
  const c = poller.refresh("after-change");
  calls[1].reject(new Error("obsolete error"));
  await b;
  assert.equal(poller.getSnapshot().error, null);
  assert.deepEqual(calls.map((x) => x.force), [false, true, true]);
  calls[2].reject(new Error("new failure"));
  await c;
  assert.deepEqual(poller.getSnapshot(), { ready: "last good", error: "new failure", refreshing: false });
  const d = poller.refresh();
  await Promise.resolve();
  calls[3].resolve("recovered");
  await d;
  assert.deepEqual(poller.getSnapshot(), { ready: "recovered", error: null, refreshing: false });
});

test("timeout stops the spinner, retains the last reading, and does not release the physical IPC", async () => {
  const { calls, poller } = fixture(15);
  const first = poller.refresh();
  await Promise.resolve();
  calls[0].resolve("last good");
  await first;

  const delayed = poller.refresh("refresh");
  await Promise.resolve();
  assert.equal(poller.getSnapshot().refreshing, true);
  await delayed;
  assert.deepEqual(poller.getSnapshot(), { ready: "last good", error: READINESS_TIMEOUT_MESSAGE, refreshing: false });
  for (let i = 0; i < 20; i++) assert.equal(poller.refresh(), delayed);
  assert.equal(calls.length, 2);

  // This current result can recover both surfaces when no newer check exists.
  calls[1].resolve("recovered");
  await Promise.resolve();
  assert.deepEqual(poller.getSnapshot(), { ready: "recovered", error: null, refreshing: false });
});

test("queued retry also stops waiting without starting a second IPC, then discards stale late status", async () => {
  const { calls, poller } = fixture(15);
  const seen = [];
  poller.subscribe(() => seen.push(poller.getSnapshot().ready));
  const old = poller.refresh("refresh");
  await old;
  assert.equal(calls.length, 1);
  const retry = poller.refresh("refresh");
  assert.notEqual(old, retry);
  assert.equal(poller.refresh("refresh"), retry);
  assert.equal(poller.getSnapshot().refreshing, true);
  await retry;
  assert.deepEqual(poller.getSnapshot(), { ready: null, error: READINESS_TIMEOUT_MESSAGE, refreshing: false });
  assert.equal(calls.length, 1);
  assert.equal(poller.refresh("refresh"), retry);

  calls[0].resolve("obsolete");
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(calls.map((c) => c.force), [true, true]);
  assert.equal(poller.getSnapshot().refreshing, false);
  calls[1].resolve("current");
  await Promise.resolve();
  assert.ok(!seen.includes("obsolete"));
  assert.deepEqual(poller.getSnapshot(), { ready: "current", error: null, refreshing: false });
});

test("a cold automatic check also times out and recovers without overlapping", async () => {
  const { calls, poller } = fixture(15);
  const initial = poller.refresh();
  await initial;
  assert.deepEqual(poller.getSnapshot(), { ready: null, error: READINESS_TIMEOUT_MESSAGE, refreshing: false });
  assert.equal(poller.refresh(), initial);
  assert.equal(calls.length, 1);
  calls[0].resolve("available");
  await Promise.resolve();
  assert.deepEqual(poller.getSnapshot(), { ready: "available", error: null, refreshing: false });
});
