import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/steamQueuePlan.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { CORE_TASKS, coreKey, moveCard, taskSummary } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("dragging reorders exactly four cards without mutating the prior order", () => {
  const order = CORE_TASKS.map(({ key }) => key);
  assert.equal(new Set(order).size, 4);
  assert.deepEqual(moveCard(order, "stud", "intlweekly"), ["intl", "stud", "intlweekly", "intlladder"]);
  assert.deepEqual(order, ["intl", "intlweekly", "intlladder", "stud"]);
  assert.deepEqual(moveCard(order, "missing", "intl"), order);
  assert.equal(coreKey("intlstudtrain"), "stud");
  assert.equal(coreKey("intlstudbuy"), "stud");
});

test("both unlimited leagues have no usable finish condition", () => {
  const config = { MyLeague: { StopAfterMatches: 0 }, AiLadder: { StopAtDivision: 11 } };
  assert.equal(taskSummary(config, "intl", "intlstudtrain"), "");
  assert.equal(taskSummary(config, "intlladder", "intlstudtrain"), "");
  assert.equal(taskSummary({ MyLeague: { StopAfterKeyMatches: 2 } }, "intl", "intlstudtrain"), "完成 2 场关键比赛");
  assert.equal(taskSummary({ AiLadder: { StopAtRating: 1600 } }, "intlladder", "intlstudtrain"), "实力评分达到 1600");
  assert.equal(taskSummary({}, "intlweekly", "intlstudtrain"), "刷完周活动");
});
