import { WebviewWindow } from "@tauri-apps/api/webviewWindow";

/**
 * B7 独立窗口：前端创建 Tauri WebviewWindow（log-window / preview-window），
 * 新窗口加载同一前端，App.tsx 按窗口 label 分流渲染（日志页 / 预览面板）。
 *
 * 前置条件（Rust 侧，见汇报遗留）：`v2/src-tauri/capabilities/default.json`
 * 的 windows 白名单目前只有 ["main", "net-overlay"]，新窗口不在其中时
 * 建窗或调命令会被权限拦下——需 Rust 代理把新 label 加进白名单后
 * 真机验证；建窗后 1s 内查不到该 label 即报明确错误，不静默。
 */
export async function openStandaloneWindow(
  label: "log-window" | "preview-window",
  title: string,
  width: number,
  height: number,
): Promise<void> {
  const existing = await WebviewWindow.getByLabel(label);
  if (existing) {
    await existing.setFocus();
    return;
  }
  // 构造即发起建窗 IPC；构造本身不同步抛错，建完后用 label 反查确认。
  const win = new WebviewWindow(label, {
    title: `eFootball Bot · ${title}`,
    url: "index.html",
    width,
    height,
    minWidth: 480,
    minHeight: 320,
  });
  void win;
  await new Promise((resolve) => window.setTimeout(resolve, 1000));
  const created = await WebviewWindow.getByLabel(label);
  if (!created) {
    throw new Error(
      "创建独立窗口失败：窗口未建出（可能需把该窗口 label 加进 capabilities 白名单，见设置页说明）",
    );
  }
}
