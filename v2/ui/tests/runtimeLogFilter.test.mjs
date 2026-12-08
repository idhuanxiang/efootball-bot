import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/runtimeLogFilter.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { passesStandardRuntimeLog: show, formatStandardRuntimeLog: format, passesQuietRuntimeLog: quiet, formatQuietRuntimeLog: formatQuiet, detailedRuntimeLogMarker: marker } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("standard keeps ordinary progress, success, warnings and errors", () => {
  for (const [level, message] of [
    ["info", "[周活动] 正在定位目标卡片"],
    ["info", "[导航] 返回比赛页"],
    ["OK", "[性能] 容错恢复成功"],
    ["warning", "[v2-vision] 捕获停滞"],
    ["ERROR", "[OCR原文] 识别失败"],
  ]) {
    assert.equal(show({ level, message }), true, message);
  }
});

test("standard hides trace, debug, routine inputs and low-level metrics", () => {
  for (const [level, message] of [
    ["debug", "比赛完成"],
    ["Trace", "关键路径"],
    ["info", "[输入] 手柄 A"],
    ["info", "[导航] 等待 50ms"],
    ["info", "动作：向右"],
    ["info", "[性能] OCR 20ms"],
    ["info", "[OCR原文] 文本"],
  ]) {
    assert.equal(show({ level, message }), false, message);
  }
});

test("standard simplifies known progress without altering errors or original input", () => {
  const page = { level: "info", message: "界面：比赛页（OCR 21 词 / YOLO 3 框）" };
  assert.equal(format(page), "[界面] 当前画面：比赛页");
  assert.equal(page.message, "界面：比赛页（OCR 21 词 / YOLO 3 框）");
  assert.equal(
    format({ level: "info", message: "[感知] 持续等待同帧 OCR/YOLO，暂不发送按键" }),
    "[识别] 正在等待当前画面的识别结果，暂不发送按键",
  );
  assert.equal(
    format({ level: "info", message: "[感知] 同帧识别已恢复（等待 1320ms）" }),
    "[识别] 当前画面已重新识别（等待 1320 毫秒）",
  );
  for (const entry of [
    { ...page, level: "warn" },
    { level: "error", message: "[感知] 抓图失败：窗口无响应" },
    { level: "info", message: "[周活动] 正在定位目标卡片" },
  ]) {
    assert.equal(format(entry), entry.message);
  }
});

test("quiet keeps milestones and actionable faults without per-frame output", () => {
  const started = { level: "info", message: "[MatchSession] 比赛开始：match-42（本进程第 5 场，场景 intl）" };
  assert.equal(quiet(started), true);
  assert.equal(formatQuiet(started), "[比赛] 第 5 场开始");
  assert.equal(quiet({ level: "warn", message: "[根因告警] 页面没有推进" }), true);
  assert.equal(quiet({ level: "error", message: "识别失败" }), true);
  assert.equal(quiet({ level: "info", message: "[OCR原文] 比赛开始" }), false);
  assert.equal(quiet({ level: "debug", message: "比赛开始" }), false);
  assert.equal(quiet({ level: "info", message: "[周活动] 正在定位目标卡片" }), false);
});

test("detailed markers identify the source rather than incidental words", () => {
  assert.equal(marker("", "手柄 A"), "🎮 ");
  assert.equal(marker("", "键盘：Enter"), "⌨ ");
  assert.equal(marker("", "鼠标 左键"), "🖱 ");
  assert.equal(marker("[OCR原文]", "键盘：Enter"), "🔎 ");
  assert.equal(marker("", "正在检测鼠标设置"), "");
  assert.equal(show({ level: "info", message: "等待" }), false);
});
