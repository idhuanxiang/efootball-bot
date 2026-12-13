import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/eta.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { computeMatchEta, taskPresentation } = await import(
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

test("progress separates checkpoint history, recovery and key-match limits", () => {
  const task = { completed: 8, initial_completed: 7, target: 10, key_completed: 2, key_target: 0,
    capture_attempts: 0, started_ms: 1_000, recovery: null };
  const view = taskPresentation(task, false, 601_000);
  assert.equal(view.percent, 80);
  assert.match(view.eta, /20 分钟/);
  assert.equal(taskPresentation({...task, target: 0}, false).percent, null);
  assert.equal(taskPresentation({...task, key_target: 3}, false).eta, undefined);
  assert.equal(taskPresentation({...task, capture_attempts: 1}, true).review, null);
  for (const [patch, text] of [[{capture_attempts: 2}, /第 2 次/],
    [{recovery: ["step_retry", 4]}, /连续失败 4/], [{recovery: ["menu_review", 3]}, /复核菜单/]]) {
    const recovering = taskPresentation({...task, ...patch}, false, 601_000);
    assert.match(recovering.review, text);
    assert.equal(recovering.eta, undefined);
  }
});
