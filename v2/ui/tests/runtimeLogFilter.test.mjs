import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/runtimeLogFilter.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { visionTimingLog, passesStandardRuntimeLog: show, formatStandardRuntimeLog: format, passesQuietRuntimeLog: quiet, formatQuietRuntimeLog: formatQuiet, detailedRuntimeLogMarker: marker, formatRecentTime, recentRuntimeRows } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("benchmark summary keeps independent choices and full per-device detail", () => {
  const raw = "[视觉] 逐帧测速(ms) YOLO 10帧 / OCR Tiny 20帧 CPU init=437.1; YOLO[P50=23.3 P95=24.5 MAX=24.5 warm-up MAX=32.0] OCR[未测]; RTX 5060 init=928.9; RTX 5060 YOLO[P50=2.2 P95=2.4 MAX=2.4 warm-up MAX=3.5]; Intel 初始化失败； YOLO 选择 GPU 1 OCR 选择 CPU";
  assert.equal(format({ level: "info", message: raw }), "[测速] YOLO → GPU 1 · OCR → CPU");
  const details = visionTimingLog(raw).detail;
  for (const part of ["CPU · 初始化 437.1", "RTX 5060 · 初始化 928.9", "预热峰值 3.5", "Intel 初始化失败", "OCR[未测]"]) assert.ok(details.includes(part));
  assert.equal(visionTimingLog(raw.replace(" YOLO 选择 GPU 1", "")).summary, "[测速] OCR → CPU");
  assert.equal(format({ level: "warn", message: raw }), raw);
  assert.equal(visionTimingLog("[视觉] 测速失败"), null);
});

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
  assert.equal(format({ level: "info", message: "界面：比赛页" }), "[界面] 当前画面：比赛页");
  assert.equal(format({ level: "info", message: "界面：每周活动·活动主页" }), "[界面] 当前画面：每周活动·活动主页");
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
  const observed = { level: "warn", message: "[进度告警] 界面识别结果交替，原因未确认" };
  assert.equal(quiet(observed), true);
  assert.equal(formatQuiet(observed), observed.message);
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

test("homepage shows compact local time, includes a date only across days", () => {
  const sameDay = new Date(2026, 11, 10, 23, 0, 0);
  const iso = new Date(2026, 11, 10, 22, 7, 36, 123).toISOString();
  assert.equal(formatRecentTime(iso, sameDay), "22:07:36");
  assert.equal(formatRecentTime(iso, new Date(2026, 11, 11)), "2026-12-10 22:07:36");
  assert.equal(formatRecentTime("22:07:36", sameDay), "22:07:36");
  assert.equal(formatRecentTime("bad timestamp", sameDay), "—");
});

test("homepage shows C-style milestones and V2 events, with short-window dedup", () => {
  const event = (sec, message, level = "info") => ({
    ts: `2026-12-10T22:07:${sec}.088997+08:00`, message, level,
  });
  const finished = event(39, "[任务接力] 周活动已完成（1/2）");
  const rows = recentRuntimeRows([
    finished, finished, event(38, "界面：识别中"),
    event(37, "界面：比赛中"),
    event(37, "界面：确认/下一步页"),
    event(36, "已恢复 1 个手柄节点（记录 1 + 扫描 0）"),
    event(35, "检测到仍被禁用的真实手柄，正在恢复（Worker 断开时）…"),
    event(34, "已恢复 1 个手柄节点（记录 1 + 扫描 0）"),
    event(33, "界面：识别中", "warn"),
    event(30, "捕获已恢复：WGC 已收到可用画面"),
    event(28, "[Steam 换号] 正在切换到第 2 个账号"),
    event(18, "已恢复 1 个手柄节点（记录 1 + 扫描 0）"),
    event(16, "启动场景 intlladder"),
  ]);
  assert.deepEqual(rows.map(({ tag, count }) => [tag, count]), [
    ["[任务接力]", 1], ["[手柄]", 2], ["", 1], ["[画面捕获]", 1],
    ["[Steam 换号]", 1], ["[手柄]", 1], ["[AI排位]", 1],
  ]);
  assert.equal(rows[1].message, "已恢复 1 个手柄");
  assert.equal(rows[2].message, "界面：识别中"); // warnings are not suppressed
  assert.equal(rows.at(-1).message, "开始挂机");
});

test("homepage translates session end, formats match milestones, and filters plumbing", () => {
  const event = (sec, message, level = "info") => ({
    ts: `2026-12-10T22:08:${sec}.000000+08:00`, message, level,
  });
  const rows = recentRuntimeRows([
    event(50, "=== 会话结束：原因=GameWindowGone 场次=3 ==="),
    event(48, "停止挂机：游戏进程已退出，自动停止挂机", "warn"),
    event(45, "[词典] 启动静默同步跳过：timeout", "warn"),
    event(42, "LAN 监控已启动（端口 18321）"),
    event(40, "检测到 2 张显卡，已为本程序设置独显偏好（高性能）"),
    event(38, "右栏宽度已保存：320"),
    event(36, "[MatchSession] 比赛开始：match-1（本进程第 3 场，场景 intl）"),
    event(34, "接力：切换到场景 intlweekly"),
    event(30, "=== 会话开始：场景=intl ==="),
  ]);
  assert.deepEqual(
    rows.map(({ tag, message }) => [tag, message]),
    [
      ["[停止]", "游戏进程关闭，自动停止（本轮 3 场）"],
      ["[停止]", "游戏进程已退出，自动停止挂机"],
      ["[比赛]", "第 3 场开始"],
      ["[任务接力]", "切换到 每周活动"],
    ],
  );
});

test("standard simplifies session/match/power milestones and recent events hide R8 audio noise", () => {
  assert.equal(
    format({ level: "info", message: "[MatchSession] 比赛开始：M1（本进程第 2 场，场景 intlweekly）" }),
    "[比赛] 第 2 场开始（每周活动）",
  );
  assert.equal(
    format({ level: "info", message: "=== 会话结束：原因=EngineStop 场次=5 ===" }),
    "[停止] 任务完成，自动停止（本轮 5 场）",
  );
  assert.equal(
    format({ level: "info", message: "达标完成，60 秒后执行关机（应用内倒计时）。启动新任务会取消本次关机" }),
    "[电源] 达标完成，60 秒后执行关机（应用内倒计时）。启动新任务会取消本次关机",
  );

  const event = (sec, message, level = "info") => ({
    ts: `2026-12-10T22:09:${sec}.000000+08:00`, message, level,
  });
  const rows = recentRuntimeRows([
    event(40, "用户已取消待执行的自动关机/睡眠倒计时"),
    event(35, "已恢复游戏音频状态（取消静音 1 个会话）"),
    event(30, "游戏音频会话原本已静音或状态不可读，未改动"),
    event(25, "已静音游戏（1 个音频会话）"),
    event(20, "启动场景 intl"),
  ]);
  assert.deepEqual(
    rows.map(({ tag, message }) => [tag, message]),
    [
      ["[电源]", "用户已取消待执行的自动关机/睡眠倒计时"],
      ["[我的联赛]", "开始挂机"],
    ],
  );
});
