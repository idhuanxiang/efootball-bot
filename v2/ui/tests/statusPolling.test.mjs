import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

// Keep this test runnable with the Node 20 version used by Windows CI.
const source = await readFile(new URL("../src/statusPolling.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { singleFlight, createStatusPoll } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test("slow status reads do not overlap or drop last good state", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const pending = deferred();
  let requests = 0;
  let lastStatus = "last-known";
  const notices = [];
  const poller = createStatusPoll(() => {
    requests++;
    return requests === 1 ? pending.promise : Promise.resolve("recovered");
  }, {
    accept: (status) => { lastStatus = status; notices.push("ok"); },
    failed: () => assert.fail("timeout is not a rejection"),
    delayed: () => notices.push("delayed"),
  }, 5_000);
  const first = poller.poll();
  t.mock.timers.tick(5_001);
  for (let i = 0; i < 10; i++) await poller.poll();
  assert.equal(requests, 1);
  assert.equal(lastStatus, "last-known");
  assert.deepEqual(notices, ["delayed"]);
  pending.resolve("fresh");
  await first;
  assert.equal(lastStatus, "fresh");
  await poller.poll();
  assert.equal(lastStatus, "recovered");
  assert.equal(requests, 2);
  assert.deepEqual(notices, ["delayed", "ok", "ok"]);
  poller.dispose();
});

test("disposing a poll leaves the one in-flight IPC shared until it settles", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const pending = deferred();
  const offline = new Error("backend unavailable");
  let requests = 0;
  const request = singleFlight(() => {
    requests++;
    return requests === 1 ? pending.promise : Promise.resolve("ok");
  });
  const ignored = () => assert.fail("disposed subscriber must not receive events");
  const old = createStatusPoll(request, {
    accept: ignored, failed: ignored, delayed: ignored,
  }, 5_000);
  const original = old.poll();
  old.dispose();
  const accepted = [];
  const failures = [];
  const live = createStatusPoll(request, {
    accept: (result) => accepted.push(result),
    failed: (error) => failures.push(error),
    delayed: () => {},
  }, 5_000);
  const remount = live.poll();
  assert.equal(request(), request());
  await Promise.resolve();
  assert.equal(requests, 1);
  t.mock.timers.tick(5_001);
  pending.reject(offline);
  await Promise.all([original, remount]);
  assert.deepEqual(failures, [offline]);
  await live.poll();
  assert.deepEqual(accepted, ["ok"]);
  assert.equal(requests, 2);
  live.dispose();
});
