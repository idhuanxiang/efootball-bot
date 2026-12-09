import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/guardedPolling.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createGuardedPolling, createPollLane, waitForPoll } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test("a slow preview status suppresses repeated ticks, and pause/resume skips its obsolete frame step", async () => {
  const reader = createGuardedPolling();
  const pause = reader.connect();
  const status = deferred();
  const invocations = [];
  const old = reader.run(async (current) => {
    invocations.push("old-status");
    await status.promise;
    if (current()) invocations.push("old-frame");
  });
  await Promise.resolve();
  for (let i = 0; i < 30; i++) {
    assert.equal(reader.run(async () => assert.fail("overlapping tick")), old);
  }
  pause();
  const dispose = reader.connect();
  const resumed = reader.run(async (current) => {
    if (current()) invocations.push("fresh-frame");
  }, true);
  status.resolve();
  await resumed;
  assert.deepEqual(invocations, ["old-status", "fresh-frame"]);
  dispose();
});

test("reset, repeated refresh and mutations ignore late results and send only the newest query", async () => {
  const reader = createGuardedPolling();
  reader.connect();
  const slow = deferred();
  const values = [];
  const old = reader.run(async (current) => {
    try {
      await slow.promise;
    } catch {
      if (current()) values.push("late error");
    }
  });
  await Promise.resolve();
  const release = reader.hold();
  await reader.run(async () => assert.fail("read during mutation"), true);
  release();
  release();
  const superseded = reader.run(async () => assert.fail("obsolete refresh"), true);
  const latest = reader.run(async (current) => {
    if (current()) values.push("new snapshot");
  }, true);
  await superseded;
  slow.reject(new Error("late"));
  await Promise.all([old, latest]);
  assert.deepEqual(values, ["new snapshot"]);
});

test("reopening a page waits for the prior real IPC and ignores its result", async () => {
  const lane = createPollLane();
  const old = createGuardedPolling(lane);
  const opened = old.connect();
  const ipc = deferred();
  const values = [];
  const requests = [];
  const previous = old.run(async (current) => {
    requests.push("old");
    const value = await ipc.promise;
    if (current()) values.push(value);
  });
  await Promise.resolve();
  opened();
  const next = createGuardedPolling(lane);
  next.connect();
  const fresh = next.run(async (current) => {
    requests.push("new");
    if (current()) values.push("new result");
  });
  await Promise.resolve();
  assert.deepEqual(requests, ["old"]);
  ipc.resolve("old result");
  await Promise.all([previous, fresh]);
  assert.deepEqual(requests, ["old", "new"]);
  assert.deepEqual(values, ["new result"]);
});

test("a visible timeout does not unlock the actual network request", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const reader = createGuardedPolling();
  reader.connect();
  const ipc = deferred();
  const events = [];
  const previous = reader.run(async (current) => {
    const result = await waitForPoll(() => ipc.promise, 15_000, () => {
      if (current()) events.push("timeout");
    });
    if (current()) events.push(result);
  });
  await Promise.resolve();
  t.mock.timers.tick(15_000);
  assert.equal(reader.run(async () => assert.fail("timeout released the slot")), previous);
  assert.deepEqual(events, ["timeout"]);
  ipc.resolve("settled");
  await previous;
  assert.deepEqual(events, ["timeout", "settled"]);
});
