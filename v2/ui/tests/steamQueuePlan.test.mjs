import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import ts from "typescript";

const source = await readFile(new URL("../src/steamQueuePlan.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { CORE_TASKS, coreKey, moveCard, taskSummary, effectiveAccountOrder, moveQueuedAccount, toggleQueuedAccount } = await import(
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

test("current-first mode does not enroll unchecked accounts or overwrite manual order", () => {
  const raw = ["B", "A", "C"];
  assert.deepEqual(effectiveAccountOrder(raw, "A"), ["A", "B", "C"]);
  assert.deepEqual(effectiveAccountOrder(raw, "D"), raw);
  assert.deepEqual(moveQueuedAccount(raw, "A", "B", "A"), raw);
  assert.deepEqual(moveQueuedAccount(raw, "C", "A", "A"), raw);
  assert.deepEqual(moveQueuedAccount(raw, "C", "B", "A"), ["C", "A", "B"]);
  assert.deepEqual(effectiveAccountOrder(raw), raw);
});


test("selecting a fifth account is rejected, but a full queue remains editable", () => {
  const remembered = new Set(["A", "B", "C", "D", "E"]);
  const full = ["A", "B", "C", "D"];
  assert.deepEqual(toggleQueuedAccount(full, "E", true, remembered), full);
  assert.deepEqual(toggleQueuedAccount(full, "B", false, remembered), ["A", "C", "D"]);
  assert.deepEqual(toggleQueuedAccount(["A", "lost", "C", "D"], "E", true, remembered), ["A", "C", "D", "E"]);
  assert.deepEqual(toggleQueuedAccount(["A"], "unknown", true, remembered), ["A"]);
});
