import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/actionLabels.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "actionLabels.ts");
const { describeRunStep } = await import(
  `data:text/javascript;base64,${Buffer.from(code).toString("base64")}`
);

test("describeRunStep prefers typed page_kind and last_action_info over Chinese text matching", () => {
  const base = { running: true, paused: false, stopped: false, active_scenario: "intl", matches_done: 0, key_matches: 0, skipped_matches: 0, last_action: null, last_error: null };
  assert.equal(describeRunStep({ ...base, page_kind: "match_pause", current_screen: "自定义文案" }), "比赛已暂停");
  assert.equal(describeRunStep({ ...base, page_kind: "full_time", current_screen: "自定义文案" }), "正在处理比赛结果");
  assert.equal(describeRunStep({ ...base, page_kind: "in_match", current_screen: "自定义文案" }), "比赛进行中");
  assert.equal(describeRunStep({ ...base, page_kind: "match_hub", current_screen: "自定义文案" }, "我的联赛"), "正在定位我的联赛");
  assert.equal(describeRunStep({ ...base, page_kind: "unknown", last_action_info: { kind: "Wait", wait_ms: 500 } }), "等待游戏响应");
});

test("describeRunStep does not stay stuck on stopping once host reports idle", () => {
  const idle = {
    running: false, paused: false, stopped: false, stop_pending: false,
    session_phase: "idle", active_scenario: null, matches_done: 0,
    key_matches: 0, skipped_matches: 0, last_action: null, last_error: null,
  };
  assert.equal(describeRunStep(idle, "我的联赛", "stopping"), "就绪");
  assert.equal(describeRunStep({ ...idle, running: true }, "我的联赛", "stopping"), "正在停止挂机");
  assert.equal(describeRunStep({ ...idle, stop_pending: true }, "我的联赛", "stopping"), "正在停止挂机");
  assert.equal(describeRunStep({ ...idle, session_phase: "starting" }, "我的联赛", "stopping"), "正在停止挂机");
});
