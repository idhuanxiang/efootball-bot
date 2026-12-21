import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/steamQueuePlan.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { checkQueueProgress, resumeLabel, CORE_TASKS, taskOrderLabel, missingTaskGoals, coreKey, moveCard, taskSummary, effectiveAccountOrder, moveQueuedAccount, queueProgress } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("only selected tasks need goals, weekly can finish naturally", () => {
  assert.deepEqual(missingTaskGoals({}, ["intlweekly", "intl"]), ["intl"]);
  assert.deepEqual(missingTaskGoals({ MyLeague: { StopAfterKeyMatches: 1 } }, ["intl", "intlladder"]), ["intlladder"]);
  assert.deepEqual(missingTaskGoals({ AiLadder: { StopAtDivision: 3 } }, ["intlladder"]), []);
});

test("single-account summary preserves the actual order and training mode", () => {
  assert.equal(taskOrderLabel(["intlweekly", "intl", "intlstudbuy"]), "每周活动 → 我的联赛 → 种马购买");
  assert.equal(taskOrderLabel(["intlladder", "intlstudtrain"]), "AI排位 → 种马培训");
  assert.equal(taskOrderLabel([]), "");
});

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
  assert.equal(taskSummary({}, "intlweekly", "intlstudtrain"), "刷完每周活动");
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

test("queue progress retains skipped accounts in the original total", () => {
  assert.equal(queueProgress(0, 0, 0, 0), "");
  assert.equal(queueProgress(2, 2, 0, 0), "已完成 2/2 个账号");
  assert.equal(queueProgress(1, 1, 1, 1), "已完成 1/2 个账号 · 已跳过 1 · 其中 1 个登录未确认");
  assert.equal(queueProgress(0, 0, 2, 0), "已完成 0/2 个账号 · 已跳过 2");
});

test("resume preview distinguishes finished key matches from blocked progress", () => {
  assert.equal(resumeLabel({resume_issue:"账号变化"}), "账号变化");
  const p = {account:2, task:"intl", played:5, games:10, key:2, keys:2, settled:true};
  assert.match(resumeLabel({resume_preview:p}), /账号 2 · 我的联赛 · 已完成 5\/10 场 · 关键场 2\/2 · 已达标/);
});

test("late or cancelled queue checks cannot replace the active plan", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const results = [];
  const old = Promise.withResolvers();
  checkQueueProgress(old.promise, v => results.push(v));
  t.mock.timers.tick(8000);
  old.resolve("expired");
  const cancel = checkQueueProgress(Promise.resolve("cancelled"), v => results.push(v));
  cancel();
  checkQueueProgress(Promise.resolve("current"), v => results.push(v));
  await Promise.resolve();
  t.mock.timers.tick(8000);
  assert.deepEqual(results, [null, "current"]);
});
