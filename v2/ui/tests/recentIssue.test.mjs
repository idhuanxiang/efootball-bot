import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/recentIssue.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { recentIssueTitle, resolveRecentIssue } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("skill card shortage keeps its warning and log link without labelling errors as shortages", () => {
  const message = "停止挂机：技能卡数量不足，已停止本次培训";
  const warning = resolveRecentIssue({ recent_issue: { message, level: "warn" } });
  assert.equal(recentIssueTitle(warning), "技能卡不足");
  assert.equal(warning.previewText, message);
  assert.equal(warning.canJumpToLog, true);
  assert.equal(recentIssueTitle(resolveRecentIssue({ last_error: message })), "最近异常");
  assert.equal(recentIssueTitle(resolveRecentIssue({ recent_issue: { message, level: "error" } })), "最近异常");
  assert.equal(recentIssueTitle(resolveRecentIssue({ recent_issue: { message: "技能卡数量未核实", level: "warn" } })), "最近异常");
  assert.equal(recentIssueTitle(resolveRecentIssue({})), "运行检查");
});

test("recentIssue preserves exact precedence recent_issue > last_error > warnings > statusError", () => {
  const a = resolveRecentIssue({
    recent_issue: { message: "最近异常A", level: "warn" },
    last_error: "错误B",
    warnings: ["警告C"],
    statusError: "状态错误D",
  });
  assert.equal(a.source, "recent_issue");
  assert.equal(a.text, "最近异常A");
  assert.equal(a.level, "warn");

  const b = resolveRecentIssue({
    last_error: "错误B",
    warnings: ["警告C"],
    statusError: "状态错误D",
  });
  assert.equal(b.source, "last_error");
  assert.equal(b.level, "error");

  const c = resolveRecentIssue({
    warnings: ["警告C"],
    statusError: "状态错误D",
  });
  assert.equal(c.source, "warning");
  assert.equal(c.text, "警告C");

  const d = resolveRecentIssue({ statusError: "状态错误D" });
  assert.equal(d.source, "status_error");
  assert.equal(d.text, "状态错误D");

  const none = resolveRecentIssue({});
  assert.equal(none.hasIssue, false);
  assert.equal(none.text, "暂无异常");
  assert.equal(none.canJumpToLog, false);
});

test("recentIssue supports long-text collapse and respects ShowRuntimeLog=false", () => {
  const longText = "这是一条超过七十二个字符的非常长的中文异常说明，用于验证在挂机页右栏摘要中能够先收起显示，并在键盘回车或空格操作后完整展开查看详细堆栈与上下文信息。";
  const view = resolveRecentIssue({
    last_error: longText,
    showRuntimeLog: true,
  });
  assert.equal(view.isLong, true);
  assert.ok(view.previewText.endsWith("…"));
  assert.ok(view.previewText.length < longText.length);
  assert.equal(view.canJumpToLog, true);
  assert.equal(view.logsDisabledNote, null);

  const logsOff = resolveRecentIssue({
    last_error: longText,
    showRuntimeLog: false,
  });
  assert.equal(logsOff.canJumpToLog, false);
  assert.ok(logsOff.logsDisabledNote?.includes("运行日志已在设置里关闭"));
});
