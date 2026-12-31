import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/decisionHint.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const { decisionHint } = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));

test("match entry shows real retries and waits without implying progression", () => {
  const decision = { code: "match_entry_review", task: "intlweekly", fresh: true, frame: 14,
    input_session_id: 7, notice: "比赛入口 · 已重试 1/2", detail: "等待目标页或配对画面。" };
  const recent_input = { task: decision.task, session_id: 7, frame: 13, submitted: true,
    accepted: true, game_read: true, page_before: "比赛页", page_after: "联赛主页", observed_frame: 14 };
  const view = decisionHint({ decision, recent_input });
  assert.equal(view.target, "每周活动 · 比赛入口 · 已重试 1/2");
  assert.equal(view.hint, decision.detail);
  assert.equal(view.stage, "waiting_game");
  assert.equal(view.receipt.observedPage, null);
  assert.equal(decisionHint({ decision: { ...decision, fresh: false } }).target, undefined);
  assert.equal(decisionHint({ decision: { ...decision, task: "intlstud" } }).target, undefined);
  for (const code of ["weekly_reset_wait", "weekly_retreat_wait"]) {
    const wait = decisionHint({ decision: { ...decision, code }, recent_input });
    assert.equal(wait.stage, "waiting_game");
    assert.ok(wait.hint);
  }
});

test("receipt detail never turns stale, cross-task, invalid or unsubmitted observation into verified movement", () => {
  const decision = { code:"post_input_wait", fresh:true, frame:10, task:"intl", input_session_id:5 };
  const recent_input = {frame:8, session_id:5, task:"intl", submitted:true, accepted:true,
    game_read:true, page_before:"主菜单", page_after:"比赛页", observed_frame:9};
  const good = decisionHint({decision,recent_input});
  assert.match(good.receipt.submission,/不代表游戏已执行/);
  assert.equal(good.receipt.observedPage, "主菜单 → 比赛页");
  for (const modified of [
    {decision:{...decision, fresh:false}}, {decision:{...decision, code:"black_frame"}},
    {recent_input:{...recent_input, page_after:"加载中"}}, {recent_input:{...recent_input, observed_frame:8}},
    {recent_input:{...recent_input, observed_frame:12}}, {recent_input:{...recent_input, submitted:false}},
    {recent_input:{...recent_input, accepted:false}},
  ]) assert.equal(decisionHint({decision,recent_input,...modified}).receipt.observedPage,null);
  assert.equal(decisionHint({decision,recent_input:{...recent_input,task:"intlweekly"}}).receipt,null);
  assert.equal(decisionHint({decision,recent_input:{...recent_input,session_id:9}}).receipt,null);
  assert.match(decisionHint({decision,recent_input:{...recent_input,accepted:false}}).receipt.submission,/未确认/);
});

test("same-task focus changes require the exact submitted input and fresh observation", () => {
  const nav = { frame: 8, scenario: "intl", from: "比赛页", observed: "比赛页", observed_frame: 9,
    fresh_ocr: true, focus_before: 0, focus_after: 1 };
  const status = { decision: { code: "menu_transition_review", task: "intl", frame: 10, fresh: true, input_session_id: 2 },
    recent_input: { frame: 8, submitted: true, accepted: true, task: "intl", session_id: 2, page_before: "比赛页" }, navigation: nav };
  assert.equal(decisionHint(status).hint, "等待目标页面出现");
  assert.match(decisionHint(status).focus, /移动/);
  assert.equal(decisionHint(status).stage, "progressed");
  assert.equal(decisionHint(status).stageLabel, "已观察到变化");
  for (const change of [{ frame: 7 }, { scenario: "intlweekly" }, { observed_frame: 11 },
    { fresh_ocr: false }, { focus_after: null }, { observed: "主菜单" }]) {
    assert.equal(decisionHint({ ...status, navigation: { ...nav, ...change } }).focus, null);
  }
  status.recent_input.submitted = false;
  assert.equal(decisionHint(status).focus, null);
  assert.equal(decisionHint({}).focus, null);
});

test("five-state classification separates waiting, insufficient evidence, submitted, proxy_read, and progressed", () => {
  // Waiting game (no input submitted / black frame).
  assert.equal(decisionHint({}).stage, "waiting_game");
  assert.equal(decisionHint({ decision: { code: "black_frame", fresh: true, frame: 1, task: "intl" } }).stageLabel, "等待游戏");

  // Insufficient evidence.
  assert.equal(decisionHint({ decision: { code: "stale_evidence", fresh: false, frame: 2, task: "intl" } }).stage, "insufficient_evidence");
  assert.equal(decisionHint({ decision: { code: "hub_confirm_without_focus", fresh: true, frame: 2, task: "intl" } }).stageLabel, "证据不足");

  // Submitted (no proxy_read yet, no page change).
  const submitted = decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 3, task: "intl", input_session_id: 2 },
    recent_input: { frame: 3, submitted: true, accepted: true, task: "intl", session_id: 2, game_read: null, page_before: "主菜单", page_after: "" },
  });
  assert.equal(submitted.stage, "submitted");
  assert.equal(submitted.stageLabel, "已提交");

  // Proxy read on unchanged page is NOT progressed!
  const proxyRead = decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 5, task: "intl", input_session_id: 2 },
    recent_input: { frame: 4, submitted: true, accepted: true, task: "intl", session_id: 2, game_read: true, page_before: "半场", page_after: "半场", observed_frame: 5 },
  });
  assert.equal(proxyRead.stage, "proxy_read");
  assert.equal(proxyRead.stageLabel, "已读取");

  // Progressed via page change or delayed page.
  assert.equal(decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 6, task: "intl", input_session_id: 2 },
    recent_input: { frame: 5, submitted: true, accepted: true, task: "intl", session_id: 2, game_read: true, page_before: "主菜单", page_after: "比赛页", observed_frame: 6 },
  }).stage, "progressed");
  assert.equal(decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 8, task: "intl", input_session_id: 2 },
    recent_input: { frame: 6, submitted: true, accepted: true, task: "intl", session_id: 2, game_read: true, page_before: "主菜单", page_after: "主菜单", observed_frame: 7, delayed_page: "比赛页", delayed_frame: 8 },
  }).stage, "progressed");

  // New taxonomy hints.
  assert.equal(decisionHint({ decision: { code: "stud_not_submitted", frame: 7, fresh: true } }).hint, "工坊确认未送出，正在复核");
  assert.equal(decisionHint({ decision: { code: "league_debit_focus_review", frame: 7, fresh: true } }).hint, "正在核对消费弹窗焦点");
  assert.equal(decisionHint({ decision: { code: "weekly_settings_level_unread", frame: 7, fresh: true } }).stage, "insufficient_evidence");
  assert.equal(decisionHint({ decision: { code: "weekly_open_settings", frame: 7, fresh: true } }).hint, "准备打开周活动设置");
  assert.equal(
    decisionHint({ decision: { code: "league_postmatch_footer", frame: 7, fresh: true } }).hint,
    "赛后积分榜或比赛日结果页，核验底栏后推进"
  );

  // Stale recent_input must NOT lock stage on suppressed/idle/paused or far-future frames.
  const oldProgressed = { frame: 5, submitted: true, accepted: true, task: "intl", session_id: 2, game_read: true, page_before: "主菜单", page_after: "比赛页", observed_frame: 6 };
  assert.equal(decisionHint({
    decision: { code: "dialog_not_submitted", fresh: true, frame: 6, task: "intl" },
    recent_input: oldProgressed,
  }).stage, "insufficient_evidence");
  assert.equal(decisionHint({
    decision: { code: "match_idle", fresh: true, frame: 6, task: "intl" },
    recent_input: oldProgressed,
  }).stage, "waiting_game");
  assert.equal(decisionHint({
    decision: { code: "engine_paused", fresh: true, frame: 6, task: "intl" },
    recent_input: oldProgressed,
  }).stage, "waiting_game");
  assert.equal(decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 20, task: "intl", input_session_id: 2 },
    recent_input: oldProgressed,
  }).stage, "waiting_game");
});

test("placeholder, missing observation, wrong task or late session cannot imply progress", () => {
  const decision = { code: "unknown_menu_review", task: "intl", frame: 9, fresh: true, input_session_id: 7 };
  const receipt = { frame: 8, submitted: true, accepted: true, task: "intl", session_id: 7, game_read: null,
    page_before: "主菜单", page_after: "联赛主页", observed_frame: 9 };
  assert.equal(decisionHint({ decision, recent_input: receipt }).stage, "progressed");
  for (const page of ["识别中", "未知", "未知页", "黑屏", "水印加载页"]) {
    assert.equal(decisionHint({ decision, recent_input: { ...receipt, page_after: page } }).stage, "submitted");
    assert.equal(decisionHint({ decision, recent_input: { ...receipt, page_before: page } }).stage, "submitted");
  }
  for (const patch of [{ observed_frame: null }, { observed_frame: 8 }, { observed_frame: 10 }]) {
    assert.equal(decisionHint({ decision, recent_input: { ...receipt, ...patch } }).stage, "submitted");
  }
  for (const patch of [{ accepted: false }, { submitted: false }, { task: "intlweekly" }, { session_id: 6 }]) {
    assert.equal(decisionHint({ decision, recent_input: { ...receipt, ...patch } }).stage, "waiting_game");
  }
  assert.equal(decisionHint({ decision: { ...decision, fresh: false }, recent_input: receipt }).stage, "insufficient_evidence");
});
