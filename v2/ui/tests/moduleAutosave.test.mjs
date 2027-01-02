import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";
import { setTimeout as wait } from "node:timers/promises";

const source = await readFile(new URL("../src/moduleAutosave.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const { createModuleAutosave } = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);

test("module edits coalesce and save without a button or starting the bot", async () => {
  const queue = createModuleAutosave(5);
  const writes = [];
  for (const count of [1, 10, 100]) queue.schedule(async () => writes.push(count));
  await wait(25);
  assert.deepEqual(writes, [100]);
});

test("start and switch wait for the latest edit even when reverting an in-flight write", async () => {
  const queue = createModuleAutosave();
  const writes = [];
  const gate = Promise.withResolvers();
  queue.schedule(async () => { await gate.promise; writes.push(4); });
  const start = queue.flush();
  await Promise.resolve();
  queue.schedule(async () => writes.push(5));
  queue.schedule(async () => writes.push(0));
  const switching = queue.flush();
  assert.deepEqual(writes, []);
  gate.resolve();
  assert.equal(await start, true);
  assert.deepEqual(writes, [4, 0]);
  assert.equal(await switching, true);
});

test("save failure blocks start and retains the latest snapshot for retry", async () => {
  const queue = createModuleAutosave();
  let tries = 0;
  queue.schedule(async () => { if (++tries === 1) throw Error("locked"); });
  assert.equal(await queue.flush(), false);
  assert.equal(await queue.flush(), true);
  assert.equal(tries, 2);
});

test("newer changes supersede an older failed write", async () => {
  const queue = createModuleAutosave();
  const gate = Promise.withResolvers();
  const writes = [];
  queue.schedule(async () => { await gate.promise; throw Error("old"); });
  const close = queue.flush();
  await Promise.resolve();
  queue.schedule(async () => writes.push("new"));
  gate.resolve();
  assert.equal(await close, true);
  assert.deepEqual(writes, ["new"]);
});

test("discard drops a failed queued write so subsequent flush succeeds without retrying", async () => {
  const queue = createModuleAutosave();
  let tries = 0;
  queue.schedule(async () => { ++tries; throw Error("locked"); });
  assert.equal(await queue.flush(), false);
  assert.equal(tries, 1);
  queue.discard();
  assert.equal(await queue.flush(), true);
  assert.equal(tries, 1);
});
