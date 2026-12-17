import { readFile } from "node:fs/promises";
import test from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const src = await readFile(new URL("../src/components/toastEventHistory.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(src, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { collectNewToastEvents } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);
const now = Date.parse("2026-12-17T14:35:00Z");
const event = (id, age = 0) => ({ ts: new Date(now - age).toISOString(), level: "warn", message: `event ${id}` });

test("a full 1200-event buffer does not replay warnings on later updates", () => {
  const replay = Array.from({ length: 1200 }, (_, i) => event(i));
  const first = collectNewToastEvents(replay, new Set(), now);
  assert.equal(first.nextKeys.size, 1200);
  assert.deepEqual(collectNewToastEvents(replay, first.nextKeys, now + 5300).freshEvents, []);
  const next = event("new");
  const updated = collectNewToastEvents([next, ...replay.slice(0, -1)], first.nextKeys, now + 5300);
  assert.deepEqual(updated.freshEvents, [next]);
  assert.equal(updated.nextKeys.size, 1200);
});

test("historical notices stay in the log without popping again on mount; new ones remain ordered", () => {
  const oldest = event("historical", 16000);
  const prior = event("prior", 200);
  const latest = event("latest", 100);
  const r = collectNewToastEvents([latest, latest, prior, oldest], new Set(), now);
  assert.equal(r.nextKeys.size, 3);
  assert.deepEqual(r.freshEvents, [prior, latest]);
});
