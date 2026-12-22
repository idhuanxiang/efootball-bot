import { invoke } from "@tauri-apps/api/core";
import { viiperSetupIssue, shouldShowViiperSetup, VIIPER_SETUP_EVENT } from "../viiperSetup";

/**
 * v2 M3 — 全部 Tauri 命令集中在这里，页面只调 api.ts，不直接散写 invoke。
 * 命令名与字段名与后端工人约定一致（见任务书），一字不差。
 *
 * invoke 失败时抛错，
 * 页面捕获后友好降级，绝不白屏、绝不编造数据。
 */

/** 是否在 Tauri webview 内运行（纯浏览器打开时为 false）。 */
export function isTauri(): boolean {
  return (
    typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
  );
}

/** Local build version, identical to the updater and startup log. No network. */
export function getAppVersion(): Promise<string> {
  return call<string>("get_app_version");
}

/** C 组工具命令的 DTO（snake_case，与 v2/src-tauri/src/tools.rs 1:1）。 */
export interface OkMessage {
  ok: boolean;
  message: string;
}

/** 把 invoke 失败翻译成一句人话；调用方直接展示。 */
export function friendlyInvokeError(err: unknown): string {
  if (!isTauri()) return "未在 Tauri 内运行（纯浏览器打开，后端命令不可用）";
  const msg = viiperSetupIssue(err)?.message ?? (err instanceof Error ? err.message : String(err));
  if (/not found|no command|unknown/i.test(msg))
    return "后端命令尚未接入（M3 后端接线中）";
  return `后端调用失败：${msg}`;
}

export async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    const setup = shouldShowViiperSetup(cmd, err);
    if (setup && typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent(VIIPER_SETUP_EVENT, { detail: setup }));
    }
    throw err;
  }
}

/**
 * 带超时的调用：后端个别命令可能一直不返回（更新检查走网络，目标表
 * 懒加载播种、P2P 检测都可能 hang 住），前端此前会无限停在
 * “检查中… / 读取中… / 目标加载中…”。
 * 超时只结束“等待”，不等到的后端调用本身不取消；调用方按失败处理，
 * 显示原因 + 重试按钮。轮询类（bot_status / net_status / get_logs /
 * preview_frame）不走这里：它们失败静默、下一轮重试，超时反而刷屏。
 */
export async function callTimed<T>(
  cmd: string,
  ms: number,
  args?: Record<string, unknown>,
): Promise<T> {
  let timer: number | undefined;
  try {
    return await Promise.race([
      invoke<T>(cmd, args),
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(
          () => reject(new Error(`请求超时（${Math.round(ms / 1000)} 秒无响应），请检查网络后重试`)),
          ms,
        );
      }),
    ]);
  } finally {
    if (timer !== undefined) window.clearTimeout(timer);
  }
}
