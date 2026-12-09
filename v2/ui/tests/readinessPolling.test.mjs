import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/readinessPolling.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createReadinessPolling } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

function fixture() {
  const calls = [];
  const poller = createReadinessPolling((force) => new Promise((resolve, reject) => {
    calls.push({ force, resolve, reject });
  }), (err) => err.message, (a, b) => a === b);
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
