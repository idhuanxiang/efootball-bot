import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/serialPolling.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createSerialPolling } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test("slow old stats are discarded, and only the newest day/mode can call IPC next", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const subscribe = createSerialPolling();
  const oldDays = deferred();
  const newest = deferred();
  const calls = [];
  const values = [];
  const fail = () => assert.fail("a disposed error must not reach the UI");
  function select(key, promise) {
    return subscribe({
      request: () => {
        calls.push(key);
        return promise;
      },
      accept: (value) => values.push(value),
      failed: fail,
      delay: 5000,
    });
  }
  const leaveSeven = select("7:all", oldDays.promise);
  leaveSeven();
  const leaveThirty = select("30:all", Promise.resolve("intermediate"));
  leaveThirty();
  const leaveFinal = select("30:intlweekly", newest.promise);
  t.mock.timers.tick(50_000);
  assert.deepEqual(calls, ["7:all"]);
  oldDays.reject(new Error("old filter rejected late"));
  await oldDays.promise.catch(() => {});
  assert.deepEqual(calls, ["7:all", "30:intlweekly"]);
  assert.deepEqual(values, []);
  newest.resolve("latest");
  await newest.promise;
  assert.deepEqual(values, ["latest"]);
  leaveFinal();
  t.mock.timers.tick(50_000);
  assert.equal(calls.length, 2);
});

test("fallback polls wait an interval after real settlement; live mode backfills only once", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const subscribe = createSerialPolling();
  const slow = deferred();
  const snapshots = [];
  let requests = 0;
  const base = {
    request: () => ++requests === 1 ? slow.promise : Promise.resolve("fresh"),
    accept: (value) => snapshots.push(value),
    failed: () => assert.fail("request should not fail"),
  };
  const stopFallback = subscribe({ ...base, delay: 2000 });
  t.mock.timers.tick(40_000);
  assert.equal(requests, 1);
  slow.resolve("initial");
  await slow.promise;
  t.mock.timers.tick(1999);
  assert.equal(requests, 1);
  t.mock.timers.tick(1);
  await Promise.resolve();
  assert.equal(requests, 2);
  stopFallback();
  const stopLive = subscribe({ ...base, delay: null });
  await Promise.resolve();
  t.mock.timers.tick(40_000);
  assert.equal(requests, 3);
  assert.deepEqual(snapshots, ["initial", "fresh", "fresh"]);
  stopLive();
});
