import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/readinessView.ts", import.meta.url), "utf8");
const { code: outputText } = await transformWithOxc(source, "fixture.ts");
const { buildReadinessDots, buildReadinessView } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("readiness distinguishes detecting, request error, and unknown without blaming driver", () => {
  const detecting = buildReadinessView(null, null, true);
  assert.equal(detecting.kind, "detecting");
  assert.equal(detecting.envSub, "环境状态 · 检测中…");

  const failed = buildReadinessView(null, "未在 Tauri 内运行", false);
  assert.equal(failed.kind, "error");
  assert.equal(failed.envSub, "环境状态 · 获取失败");
  assert.ok(!failed.headline.includes("缺手柄驱动"));
  assert.ok(failed.suggestion?.includes("重新检测"));

  const unknown = buildReadinessView(null, null, false);
  assert.equal(unknown.kind, "unknown");
  assert.equal(unknown.envSub, "环境状态 · 未知");
  assert.equal(unknown.headline, "环境状态未知");
});

test("readiness shows compact message when ready and actionable advice when missing", () => {
  const ok = buildReadinessView(
    { pad_ok: true, capture_ok: true, ocr_ok: true, game_found: true },
    null,
    false,
  );
  assert.equal(ok.kind, "ready");
  assert.equal(ok.allOk, true);
  assert.equal(ok.suggestion, null);

  const noGame = buildReadinessView(
    { pad_ok: true, capture_ok: true, ocr_ok: true, game_found: false },
    null,
    false,
  );
  assert.equal(noGame.kind, "not_ready");
  assert.equal(noGame.envHard, false);
  assert.ok(noGame.headline.includes("游戏窗口未找到"));
  assert.ok(noGame.suggestion?.includes("启动游戏"));

  const noCapture = buildReadinessView(
    { pad_ok: true, capture_ok: false, ocr_ok: true, game_found: false },
    null,
    false,
  );
  assert.equal(noCapture.kind, "not_ready");
  assert.equal(noCapture.envHard, true);
  assert.ok(noCapture.suggestion?.includes("捕获"));
});

test("a failed recheck supersedes both successful and missing cached components", () => {
  for (const pad_ok of [true, false]) {
    const cached = { pad_ok, capture_ok: true, ocr_ok: true, game_found: true };
    const failed = buildReadinessView(cached, "检测超时", false);
    assert.equal(failed.kind, "error");
    assert.equal(failed.allOk, false);
    assert.equal(failed.envHard, false);
    assert.equal(buildReadinessView(cached, null, false).allOk, pad_ok);
  }
});

test("buildReadinessDots uses semantic --success and unified missing colors", () => {
  const okView = buildReadinessView(
    { pad_ok: true, capture_ok: true, ocr_ok: true, game_found: true },
    null,
    false,
  );
  assert.equal(okView.envColor, "var(--success)");

  const dots = buildReadinessDots({
    pad_ok: false,
    pad_label: "XInput 代理",
    pad_detail: "代理未部署",
    capture_ok: false,
    ocr_ok: true,
    game_found: false,
  });
  assert.deepEqual(
    dots.map((d) => [d.key, d.label, d.color, d.textColor, d.statusBarLabel, d.missingText, d.title]),
    [
      ["pad", "XInput 代理", "var(--warn)", "var(--warn)", "XInput 代理", "未就绪", "代理未部署"],
      ["capture", "后台捕获", "var(--danger)", "var(--danger)", "后台捕获", "未就绪", undefined],
      ["ocr", "OCR", "var(--success)", "var(--text-muted)", "OCR", "未就绪", undefined],
      ["game", "游戏窗口", "var(--text-muted)", "var(--text-muted)", "游戏窗口（未找到）", "未找到", undefined],
    ],
  );
  const flipped = buildReadinessDots({
    pad_ok: true,
    capture_ok: true,
    ocr_ok: false,
    game_found: true,
  });
  assert.deepEqual(
    flipped.map((d) => [d.key, d.color, d.textColor, d.statusBarLabel]),
    [
      ["pad", "var(--success)", "var(--text-muted)", "手柄"],
      ["capture", "var(--success)", "var(--text-muted)", "后台捕获"],
      ["ocr", "var(--danger)", "var(--danger)", "OCR"],
      ["game", "var(--success)", "var(--text-muted)", "游戏窗口"],
    ],
  );
});
