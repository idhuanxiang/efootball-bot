import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { transformWithOxc } from "vite";

const source = await readFile(new URL("../src/viiperSetup.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(source, "fixture.ts");
const { shouldShowViiperSetup, viiperSetupIssue } = await import(
  `data:text/javascript;base64,${Buffer.from(code).toString("base64")}`
);

test("only a tagged missing-driver start failure opens the driver reminder", () => {
  const issue = "[VIIPER_SETUP:driver] 请安装 USB/IP 驱动";
  assert.deepEqual(shouldShowViiperSetup("bot_start", issue), {kind: "driver", message:"请安装 USB/IP 驱动"});
  for (const cmd of ["get_readiness", "pad_backend_status", "get_config", "bot_status", "bot_resume"]) {
    assert.equal(shouldShowViiperSetup(cmd, issue), null);
  }
  assert.equal(shouldShowViiperSetup("bot_start", "XInputProxy 代理未安装"), null);
  assert.equal(shouldShowViiperSetup("bot_start", "VIIPER 运行时连接中断"), null);
  assert.equal(shouldShowViiperSetup("bot_start", undefined), null);
});

test("service-only failures are distinct and unrelated or ready states do not prompt", () => {
  assert.deepEqual(viiperSetupIssue(new Error("[VIIPER_SETUP:service] 服务未启动")), {kind: "service", message:"服务未启动"});
  assert.equal(viiperSetupIssue("VIIPER 本地服务与 USB/IP 控制器已就绪"), null);
  assert.equal(viiperSetupIssue("[VIIPER_SETUP:other] 错误"), null);
});
