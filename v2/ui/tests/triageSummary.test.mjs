import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/triageSummary.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { extractTriageHint } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("extractTriageHint returns null for empty or normal summaries", () => {
  assert.equal(extractTriageHint(null), null);
  assert.equal(extractTriageHint(""), null);
  assert.equal(extractTriageHint("当前状态：待机中；已完成场次 3"), null);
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
