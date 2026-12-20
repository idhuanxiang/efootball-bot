import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";
const source = await readFile(new URL("../src/steamQueueSaveGate.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { createSteamQueueSaveGate, hasBlockingQueueSaveFailure } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("start waits for the earlier write and the newer ordering toggle", async () => {
  const gate = createSteamQueueSaveGate();
  let release;
  const parked = new Promise((done) => { release = done; });
  const events = [];
  void gate.write(["accounts"], async () => { await parked; events.push("accounts"); });
  const start = gate.wait().then((failures) => { assert.equal(failures.size, 0); events.push("start"); });
  void gate.write(["manualOrder"], async () => { events.push("priority"); });
  await Promise.resolve();
  assert.deepEqual(events, []);
  release();
  await start;
  assert.deepEqual(events, ["accounts", "priority", "start"]);
});

test("an unrelated successful save does not hide a failed ordering change", async () => {
  const gate = createSteamQueueSaveGate();
  await assert.rejects(gate.write(["manualOrder"], async () => { throw Error("disk error"); }));
  await gate.write(["accounts"], async () => {});
  assert.deepEqual([...await gate.wait()], ["manualOrder"]);
  await gate.write(["manualOrder"], async () => {});
  assert.equal((await gate.wait()).size, 0);
});

test("only settings for active queues can block a start; an unsaved switch always blocks", () => {
  const tasks = new Set(["tasks"]);
  const accounts = new Set(["accounts", "manualOrder"]);
  const policy = new Set(["queueFailurePolicy"]);
  assert.equal(hasBlockingQueueSaveFailure(policy, true, false), true);
  assert.equal(hasBlockingQueueSaveFailure(policy, false, true), true);
  assert.equal(hasBlockingQueueSaveFailure(policy, false, false), false);
  assert.equal(hasBlockingQueueSaveFailure(tasks, true, false), false);
  assert.equal(hasBlockingQueueSaveFailure(tasks, false, true), true);
  assert.equal(hasBlockingQueueSaveFailure(accounts, false, true), false);
  assert.equal(hasBlockingQueueSaveFailure(accounts, true, false), true);
  assert.equal(hasBlockingQueueSaveFailure(new Set(["taskQueueEnabled"]), false, false), true);
});
