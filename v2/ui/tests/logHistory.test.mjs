import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/logHistory.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { createLogHistoryReader } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);
const row = (n) => ({ ts: String(n), level: "info", message: `row ${n}` });
const range = (hi, low) => Array.from({ length: hi - low + 1 }, (_, i) => row(hi - i));

test("full backfill, small follow-up poll, and retained scrolling/filter history", async () => {
  const calls = [];
  let backend = range(8, 1);
  const read = createLogHistoryReader(async (limit) => {
    calls.push(limit);
    return backend.slice(0, limit);
  }, 6, 3);

  const first = read();
  assert.strictEqual(read(), first, "both pages share the real request");
  const snapshot = await first;
  assert.deepEqual(snapshot, range(8, 3));
  assert.strictEqual(await read(), snapshot, "unchanged snapshot keeps its reference");
  backend = range(10, 1);
  assert.deepEqual(await read(), range(10, 5));
  assert.deepEqual(calls, [6, 3, 3]);
});

test("a burst beyond the small window resyncs all history, and a cleared ring drops old entries", async () => {
  const calls = [];
  let backend = range(8, 1);
  const read = createLogHistoryReader(async (limit) => {
    calls.push(limit);
    return backend.slice(0, limit);
  }, 6, 3);
  await read();
  backend = range(12, 1);
  assert.deepEqual(await read(), range(12, 7));
  backend = [row(13)];
  assert.deepEqual(await read(), [row(13)]);
  backend = [];
  assert.deepEqual(await read(), []);
  assert.deepEqual(calls, [6, 3, 6, 3, 3]);
});

test("a failed poll preserves the existing history and releases the shared slot", async () => {
  let calls = 0;
  const read = createLogHistoryReader(async (limit) => {
    if (++calls === 2) throw new Error("IPC unavailable");
    return range(8, 1).slice(0, limit);
  }, 6, 3);
  const prior = await read();
  await assert.rejects(read(), /IPC unavailable/);
  assert.strictEqual(await read(), prior);
  assert.equal(calls, 3);
});
