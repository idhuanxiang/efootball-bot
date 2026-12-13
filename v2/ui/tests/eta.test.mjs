import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/eta.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { computeMatchEta } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("computeMatchEta returns null before first match or 30s elapsed", () => {
  const now = 1_000_000;
  assert.equal(computeMatchEta({ matchesDone: 0, startedAtMs: now - 600_000, nowMs: now }), null);
  assert.equal(computeMatchEta({ matchesDone: 1, startedAtMs: now - 10_000, nowMs: now }), null);
});

test("computeMatchEta shows average only when targetMatches is unset (Weekly)", () => {
  const now = 2_000_000;
  const res = computeMatchEta({
    matchesDone: 3,
    targetMatches: 0,
    startedAtMs: now - 30 * 60_000,
    nowMs: now,
  });
  assert.ok(res);
  assert.equal(res.remainingMatches, null);
  assert.equal(res.summary, "场均约 10.0 分钟/场");
});

test("computeMatchEta includes remaining ETA when StopAfterMatches target is set", () => {
  const now = 3_000_000;
  const res = computeMatchEta({
    matchesDone: 4,
    targetMatches: 12,
    startedAtMs: now - 40 * 60_000,
    nowMs: now,
  });
  assert.ok(res);
  assert.equal(res.remainingMatches, 8);
  assert.equal(res.summary, "场均约 10.0 分钟/场 · 预计还需约 1 小时 20 分");
});
