import { readFile } from "node:fs/promises";
import { test } from "node:test";
import assert from "node:assert/strict";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/steamQueuePlan.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { checkQueueProgress, resumeLabel, CORE_TASKS, resolveStudFlags, inferStudTask, studFlowLabel, taskOrderLabel, missingTaskGoals, coreKey, moveCard, queueDropTarget, restoreTaskDisplayOrder, taskSummary, effectiveAccountOrder, moveQueuedAccount, queueProgress } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("queue resume labels show the effective task after a settled account and preserve skip history", () => {
  const preview = { account: 1, task: "intl", played: 2, games: 2, settled: true, next_account: 3, next_task: "intlweekly", skipped_count: 1 };
  const label = resumeLabel({ resume_preview: preview });
  assert.match(label, /账号 3.*每周活动/);
  assert.match(label, /已跳过 1 项/);
  assert.match(resumeLabel({ resume_preview: { ...preview, next_task: null } }), /所有任务均已处理/);
});

test("workshop training modes initialize only empty finite quotas", async () => {
  const { setStudMode } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);
  for (const mode of ["intlstudtrain", "intlstud"]) {
    const cfg = { StudTraining: { BuyOutfieldCount: 1, SkillCardCount: 0 } };
    setStudMode(cfg, mode);
    assert.equal(inferStudTask(cfg), mode);
    assert.equal(cfg.StudTraining.SkillCardCount, 1);
    assert.match(taskSummary(cfg, "stud", mode), /1 次/);
    cfg.StudTraining.SkillCardCount = 5;
    setStudMode(cfg, "intlstudbuy");
    setStudMode(cfg, mode);
    assert.equal(cfg.StudTraining.SkillCardCount, 5);
    cfg.StudTraining.SkillCardCount = 0;
    cfg.StudTraining.SkillCardAll = true;
    setStudMode(cfg, mode);
    assert.equal(cfg.StudTraining.SkillCardCount, 0);
    assert.match(taskSummary(cfg, "stud", mode), /全部/);
  }
});

test("legacy workshop mode overrides dormant counts until explicitly changed", () => {
  for (const mode of ["intlstudbuy", "intlstudtrain", "intlstud"]) {
    const cfg = { SteamRotationTasks: ["intlweekly", mode], StudTraining: { BuyOutfieldCount: 1, SkillCardCount: 3 } };
    assert.equal(inferStudTask(cfg), mode);
    cfg.StudTraining.SkillCardAll = true;
    assert.equal(inferStudTask(cfg), mode);
    cfg.StudTraining.BuyEnabled = false;
    cfg.StudTraining.TrainEnabled = true;
    assert.equal(inferStudTask(cfg), "intlstudtrain");
  }
});

test("only selected tasks need goals, weekly can finish naturally", () => {
  assert.deepEqual(missingTaskGoals({}, ["intlweekly", "intl"]), ["intl"]);
  assert.deepEqual(missingTaskGoals({ MyLeague: { StopAfterKeyMatches: 1 } }, ["intl", "intlladder"]), ["intlladder"]);
  assert.deepEqual(missingTaskGoals({ AiLadder: { StopAtDivision: 3 } }, ["intlladder"]), []);
});

test("single-account summary preserves the actual order and training mode", () => {
  assert.equal(taskOrderLabel(["intlweekly", "intl", "intlstudbuy"]), "每周活动 → 我的联赛 → 胚子购买");
  assert.equal(taskOrderLabel(["intlladder", "intlstudtrain"]), "AI排位 → 技巧工坊");
  assert.equal(taskOrderLabel(["intlweekly", "intlstud"]), "每周活动 → 技巧买+训");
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
  assert.equal(coreKey("intlstud"), "stud");
  assert.equal(taskSummary({ StudTraining: { BuyGoalkeeperCount: 0, BuyOutfieldCount: 1, SkillCardCount: 2 } }, "stud", "intlstud"), "购买 1 人 → 最多训练 2 次");
  assert.equal(taskSummary({ StudTraining: { BuyGoalkeeperCount: 0, BuyOutfieldCount: 1, SkillCardCount: 0 } }, "stud", "intlstud"), "");
  assert.deepEqual(missingTaskGoals({ StudTraining: { BuyGoalkeeperCount: 0, BuyOutfieldCount: 0, SkillCardAll: true } }, ["intlstud"]), ["intlstud"]);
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

test("captured drag picks the card under the pointer, handles gaps, and rejects release outside", () => {
  const rows = [
    {key:"intl",left:20,right:300,top:100,bottom:140},
    {key:"intlweekly",left:20,right:300,top:148,bottom:202},
    {key:"intlladder",left:20,right:300,top:210,bottom:260},
    {key:"stud",left:20,right:300,top:268,bottom:340},
  ];
  assert.equal(queueDropTarget(rows,210,150),"intlweekly");
  assert.equal(queueDropTarget(rows,210,146),"intlweekly");
  assert.equal(queueDropTarget(rows,210,141),"intl");
  assert.equal(queueDropTarget(rows,10,150),undefined);
  assert.equal(queueDropTarget(rows,210,341),undefined);
  assert.equal(queueDropTarget(rows,210,99),undefined);
  assert.deepEqual(moveCard(rows.map(r=>r.key),"stud",queueDropTarget(rows,210,150)),
    ["intl","stud","intlweekly","intlladder"]);
});
test("unchecked cards retain local display order without overriding backend execution order", () => {
  const display = ["stud","intlladder","intl","intlweekly"];
  assert.deepEqual(restoreTaskDisplayOrder([],display),display);
  assert.deepEqual(restoreTaskDisplayOrder(["intlweekly","stud"],display),
    ["intlweekly","intlladder","intl","stud"]);
  assert.deepEqual(restoreTaskDisplayOrder(["intlweekly","stud"],["missing","stud","stud","intl"]),
    ["intlweekly","stud","intl","intlladder"]);
});

test("stud switches infer flow and override preserved counts when disabled", () => {
  assert.deepEqual(resolveStudFlags({ StudTraining: { BuyOutfieldCount: 2, SkillCardCount: 3 } }), { buy: true, train: true });
  assert.equal(inferStudTask({ StudTraining: { BuyOutfieldCount: 2, SkillCardCount: 3 } }), "intlstud");
  assert.equal(studFlowLabel("intlstud"), "先买后训");

  assert.equal(inferStudTask({ StudTraining: { BuyEnabled: true, TrainEnabled: false, BuyOutfieldCount: 2, SkillCardCount: 3 } }), "intlstudbuy");
  assert.equal(studFlowLabel("intlstudbuy"), "采购胚子");

  assert.equal(inferStudTask({ StudTraining: { BuyEnabled: false, TrainEnabled: true, BuyOutfieldCount: 2, SkillCardCount: 3 } }), "intlstudtrain");
  assert.equal(studFlowLabel("intlstudtrain"), "技巧训练");

  assert.equal(inferStudTask({ StudTraining: { BuyEnabled: false, TrainEnabled: false, BuyOutfieldCount: 2, SkillCardCount: 3 } }), null);
  assert.equal(studFlowLabel(null), "未启用");

  assert.equal(taskSummary({ StudTraining: { BuyEnabled: false, BuyOutfieldCount: 2 } }, "stud", "intlstudbuy"), "");
  assert.equal(taskSummary({ StudTraining: { TrainEnabled: false, SkillCardCount: 5 } }, "stud", "intlstudtrain"), "");
  assert.equal(taskSummary({ StudTraining: { BuyEnabled: false, TrainEnabled: true, BuyOutfieldCount: 2, SkillCardAll: true } }, "stud", "intlstud"), "");
  assert.equal(taskSummary({ StudTraining: { BuyEnabled: true, TrainEnabled: true, BuyGoalkeeperCount: 1, BuyOutfieldCount: 2, SkillCardCount: 5 } }, "stud", "intlstud"), "购买 3 人 → 最多训练 5 次");
});


test("workshop task summaries describe actual purchase and training goals in plain Chinese", () => {
  const summary = (options, mode) => taskSummary({ StudTraining: options }, "stud", mode);
  assert.equal(summary({ BuyGoalkeeperCount: 0, BuyOutfieldCount: 1, SkillCardAll: true }, "intlstud"),
    "购买 1 人 → 训练全部");
  assert.equal(summary({ BuyGoalkeeperCount: 2, BuyOutfieldCount: 0, SkillCardAll: true }, "intlstud"),
    "购买 2 人 → 训练全部");
  assert.equal(summary({ BuyGoalkeeperCount: 2, BuyOutfieldCount: 3 }, "intlstudbuy"),
    "购买 5 人");
  assert.equal(summary({ BuyGoalkeeperCount: 0, BuyOutfieldCount: 1 }, "intlstudbuy"),
    "购买 1 人");
  assert.equal(summary({ BuyGoalkeeperCount: 1, BuyOutfieldCount: 0 }, "intlstudbuy"),
    "购买 1 人");
  assert.equal(summary({ BuyGoalkeeperCount: 0, BuyOutfieldCount: 0 }, "intlstudbuy"), "");
  assert.equal(summary({ SkillCardAll: true, SkillCardCount: 0 }, "intlstudtrain"), "训练全部");
  assert.equal(summary({ SkillCardCount: 3 }, "intlstudtrain"), "最多训练 3 次");
  assert.equal(summary({ SkillCardAll: false, SkillCardCount: 0 }, "intlstudtrain"), "");
});
