import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/botRailStats.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { botRailStats } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);
const status = {
  running: true, paused: false, matches_done: 3, key_matches: 1,
  maxed_count: 0, started_at_ms: 1000, division: 2, rating: 1800,
};
const slots = (active_scenario, extras) =>
  botRailStats({ ...status, active_scenario, ...extras }).map(({ slot, label }) => [slot, label]);

test("league, stud buying and training share the C-version four cells", () => {
  for (const mode of ["intl", "intlstudbuy", "intlstudtrain"]) {
    assert.deepEqual(slots(mode), [[0, "完成场次"], [1, "关键比赛"], [2, "球员满级"], [3, "运行时长"]]);
    assert.equal(botRailStats({ ...status, active_scenario: mode })[2].value, "0");
  }
});

test("weekly shows two cells; the ladder preserves the given bottom-row slots", () => {
  assert.deepEqual(slots("intlweekly"), [[0, "完成场次"], [1, "运行时长"]]);
  assert.deepEqual(slots("intlladder"), [[0, "完成场次"], [1, "运行时长"], [2, "当前组别"], [3, "实力评分"]]);
  assert.deepEqual(slots("intlladder", { division: 11 }), [[0, "完成场次"], [1, "运行时长"], [3, "实力评分"]]);
  assert.deepEqual(slots("intlladder", { rating: 0, division: 0 }), [[0, "完成场次"], [1, "运行时长"]]);
});

test("an inactive session hides the grid despite previous totals; pause keeps it", () => {
  assert.deepEqual(slots("intl", { running: false }), []);
  assert.deepEqual(slots(null), []);
  assert.equal(slots("intl", { running: false, paused: true }).length, 4);
});
