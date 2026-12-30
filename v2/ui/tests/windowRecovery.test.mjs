import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
import { transformWithOxc } from "vite";
const source = await readFile(new URL("../src/windowRecovery.ts", import.meta.url), "utf8");
const {code} = await transformWithOxc(source,"fixture.ts");
const {canRecoverWindow,isWindowRecoveryIssue,createWindowRecoveryLease} =
  await import("data:text/javascript;base64,"+Buffer.from(code).toString("base64"));
test("window recovery is only admitted in fresh idle or failed host state", () => {
  const idle = {running:false,paused:false,session_phase:"idle"};
  assert.equal(canRecoverWindow(idle,null,null),true);
  assert.equal(canRecoverWindow({...idle,session_phase:"failed"},null,null),true);
  for(const field of ["running","paused","stop_pending","steam_rotation_active"]) {
    assert.equal(canRecoverWindow({...idle,[field]:true},null,null),false);
  }
  for(const session_phase of ["starting","stopping","running","restarting","waiting_for_game","degraded","updating"])
    assert.equal(canRecoverWindow({...idle,session_phase},null,null),false);
  assert.equal(canRecoverWindow(idle,"starting",null),false);
  assert.equal(canRecoverWindow(idle,null,"连接异常"),false);
  assert.equal(canRecoverWindow(null,null,null),false);
});
test("toolbar and inline recovery share a synchronous lease and classify window-specific errors", () => {
  const lease=createWindowRecoveryLease();
  assert.ok(lease.acquire());
  assert.ok(lease.busy());
  assert.equal(lease.acquire(),false);
  lease.release();
  assert.ok(lease.acquire());
  assert.ok(isWindowRecoveryIssue("存在尚未核实的停靠恢复记录"));
  assert.ok(isWindowRecoveryIssue(null,"游戏窗口不可用"));
  assert.equal(isWindowRecoveryIssue("技能卡不足"),false);
});
