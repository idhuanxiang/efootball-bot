import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";
const source = await readFile(new URL("../src/steamQueueSaveGate.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createSteamQueueSaveGate } = await import(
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
