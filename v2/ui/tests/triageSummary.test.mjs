import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/triageSummary.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { extractTriageHint } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("extractTriageHint returns null for empty or normal summaries", () => {
  assert.equal(extractTriageHint(null), null);
  assert.equal(extractTriageHint(""), null);
  assert.equal(extractTriageHint("当前状态：待机中；已完成场次 3"), null);
  assert.equal(extractTriageHint("预览 非黑帧，373 毫秒前"), null);
  assert.equal(extractTriageHint("无黑帧"), null);
  assert.equal(extractTriageHint("不是黑屏"), null);
  assert.equal(extractTriageHint("未见黑帧"), null);
  assert.equal(extractTriageHint("没有黑屏"), null);
});

test("extractTriageHint classifies capture, focus/pad, navigation loop, and OCR faults", () => {
  const cap = extractTriageHint("最近异常：连续 3 帧黑屏，捕获停滞");
  assert.ok(cap?.title.includes("捕获"));

  const pad = extractTriageHint("根因告警：画面有变化但焦点未移动，疑似手柄无响应");
  assert.ok(pad?.title.includes("手柄"));

  const nav = extractTriageHint("警告：检测到跨页循环（MatchHub <-> LeaguePage）");
  assert.ok(nav?.title.includes("循环"));

  const ocr = extractTriageHint("错误：VisionMissing，OCR 识别失败");
  assert.ok(ocr?.title.includes("OCR"));
});

test("extractTriageHint classifies transparent parking recovery, DirectML fallback, and Steam rotation timeout", () => {
  const park = extractTriageHint("透明穿透停靠连续黑屏已自动恢复窗口");
  assert.ok(park?.title.includes("透明穿透"));

  const dml = extractTriageHint("DirectML 初始化失败，已回退 CPU 推理");
  assert.ok(dml?.title.includes("DirectML"));

  const steam = extractTriageHint("Steam 自动换号登录未确认，已超时停止");
  assert.ok(steam?.title.includes("Steam"));
});

test("transparent parking advice uses actual black-frame evidence, not just a setting", () => {
  const hint = extractTriageHint("透明穿透停靠出现连续黑帧：已自动还原游戏窗口");
  assert.match(hint.advice, /通用.*兼容模式/);
  assert.equal(extractTriageHint('{"TransparentClickThrough":true}'), null);
  assert.doesNotMatch(extractTriageHint("透明穿透停靠后持续黑屏，未能确认窗口已还原").advice, /已自动恢复/);
});

test("extractTriageHint classifies hub focus suppression, sensitive popup, and stale evidence", () => {
  const focus = extractTriageHint("最近决策：比赛页未核验到高亮焦点，本次确认已拦截。（hub_confirm_without_focus）");
  assert.ok(focus?.title.includes("焦点未核验"));

  const sensitive = extractTriageHint("dangerous_popup_guard: 命中敏感词，拒绝确认并返回");
  assert.ok(sensitive?.title.includes("敏感操作弹窗"));

  const stale = extractTriageHint("stale_evidence: 识别证据未与当前画面对应");
  assert.ok(stale?.title.includes("同步"));
});
