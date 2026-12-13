import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/readinessView.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext } });
const { buildReadinessView } = await import(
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
