import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/decisionHint.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const { decisionHint } = await import("data:text/javascript;base64," + Buffer.from(code).toString("base64"));

test("same-task focus changes require the exact submitted input and fresh observation", () => {
  const nav = { frame: 8, scenario: "intl", from: "比赛页", observed: "比赛页", observed_frame: 9,
    fresh_ocr: true, focus_before: 0, focus_after: 1 };
  const status = { decision: { code: "menu_transition_review", task: "intl", frame: 10 },
    recent_input: { frame: 8, submitted: true, page_before: "比赛页" }, navigation: nav };
  assert.equal(decisionHint(status).hint, "等待目标页面出现");
  assert.match(decisionHint(status).focus, /移动/);
  assert.equal(decisionHint(status).stage, "progressed");
  assert.equal(decisionHint(status).stageLabel, "真正推进");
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
    decision: { code: "post_input_wait", fresh: true, frame: 3, task: "intl" },
    recent_input: { frame: 3, submitted: true, game_read: null, page_before: "主菜单", page_after: "" },
  });
  assert.equal(submitted.stage, "submitted");
  assert.equal(submitted.stageLabel, "已提交");

  // Proxy read on unchanged page is NOT progressed!
  const proxyRead = decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 4, task: "intl" },
    recent_input: { frame: 4, submitted: true, game_read: true, page_before: "半场", page_after: "半场" },
  });
  assert.equal(proxyRead.stage, "proxy_read");
  assert.equal(proxyRead.stageLabel, "已读取");

  // Progressed via page change or delayed page.
  assert.equal(decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 5, task: "intl" },
    recent_input: { frame: 5, submitted: true, game_read: true, page_before: "主菜单", page_after: "比赛页" },
  }).stage, "progressed");
  assert.equal(decisionHint({
    decision: { code: "post_input_wait", fresh: true, frame: 6, task: "intl" },
    recent_input: { frame: 6, submitted: true, game_read: true, page_before: "主菜单", page_after: "主菜单", delayed_page: "比赛页" },
  }).stage, "progressed");

  // New taxonomy hints.
  assert.equal(decisionHint({ decision: { code: "stud_not_submitted", frame: 7, fresh: true } }).hint, "工坊确认未送出，正在复核");
  assert.equal(decisionHint({ decision: { code: "league_debit_focus_review", frame: 7, fresh: true } }).hint, "正在核对消费弹窗焦点");
  assert.equal(decisionHint({ decision: { code: "weekly_settings_level_unread", frame: 7, fresh: true } }).stage, "insufficient_evidence");
  assert.equal(decisionHint({ decision: { code: "weekly_open_settings", frame: 7, fresh: true } }).hint, "准备打开周活动设置");

  // Stale recent_input must NOT lock stage on suppressed/idle/paused or far-future frames.
  const oldProgressed = { frame: 5, submitted: true, game_read: true, page_before: "主菜单", page_after: "比赛页" };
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
    decision: { code: "post_input_wait", fresh: true, frame: 20, task: "intl" },
    recent_input: oldProgressed,
  }).stage, "waiting_game");
});
