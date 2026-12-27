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
  for (const change of [{ frame: 7 }, { scenario: "intlweekly" }, { observed_frame: 11 },
    { fresh_ocr: false }, { focus_after: null }, { observed: "主菜单" }]) {
    assert.equal(decisionHint({ ...status, navigation: { ...nav, ...change } }).focus, null);
  }
  status.recent_input.submitted = false;
  assert.equal(decisionHint(status).focus, null);
  assert.equal(decisionHint({}).focus, null);
});
