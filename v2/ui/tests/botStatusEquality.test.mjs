import { test } from "node:test";
import assert from "node:assert/strict";
import { sameBotStatus } from "../src/botStatusEquality.ts";

const base = {
  running: true, paused: false, stopped: false, steam_rotation_active: true,
  active_scenario: "intl", matches_done: 2, key_matches: 0, skipped_matches: 0,
  last_action: "wait", last_error: null, next_task_label: "每周活动",
  task_status: { completed: 2, target: 10, key_completed: 0, key_target: 0,
    initial_completed: 0, started_ms: 1000, capture_attempts: 1,
    capture_reason: "等待游戏窗口", recovery: null },
};

test("pressure source alone refreshes stats even when the pressure level is unchanged", () => {
  const snapshot = pressure_sources => ({...base, task_status: {...base.task_status, pressure_sources}});
  const normal = snapshot([false, false, false]);
  assert.equal(sameBotStatus(base, normal), false);
  assert.equal(sameBotStatus(normal, structuredClone(normal)), true);
  for (const source of [[true,false,false], [false,true,false], [false,false,true]]) {
    assert.equal(sameBotStatus(normal, snapshot(source)), false);
  }
  assert.equal(sameBotStatus(snapshot([false,true,false]), snapshot([false,false,true])), false);
});

test("identical status retains the shared reference without a spurious UI update", () => {
  assert.equal(sameBotStatus(base, structuredClone(base)), true);
  assert.equal(sameBotStatus(null, base), false);
  assert.equal(sameBotStatus(null, null), true);
});

test("queue next label and capture reason refresh even when all other status is unchanged", () => {
  assert.equal(sameBotStatus(base, {...base, next_task_label: "AI排位"}), false);
  assert.equal(sameBotStatus(base, {...base, next_task_label: null}), false);
  assert.equal(sameBotStatus(base, {...base, task_status: {...base.task_status,
    capture_reason: "等待可用首帧"}}), false);
  assert.equal(sameBotStatus(base, {...base, task_status: {...base.task_status,
    capture_reason: null}}), false);
});
