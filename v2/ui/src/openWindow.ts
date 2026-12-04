import { WebviewWindow } from "@tauri-apps/api/webviewWindow";

/**
 * B7 独立窗口：前端创建 Tauri WebviewWindow（log-window / preview-window），
 * 新窗口加载同一前端，App.tsx 按窗口 label 分流渲染（日志页 / 预览面板）。
 *
 * P1-2：建窗时必须传 `theme: "dark"` + `backgroundColor` 深色。之前
 * 不传时窗口跟随系统主题：用户 Windows 是浅色主题，于是独立窗口是
 * 白标题栏 + 白底（html/body 在 Tauri 内是透明的，见 index.css，
 * 透出的是窗口默认白色底），与主窗口（decorations=false + 自定义深色
 * 标题栏 + Acrylic）完全脱节。6 套应用主题全是深色底，强制深色窗口
 * 主题与深色 webview 底色即与之一致。`theme` / `backgroundColor` 都是
 * WindowConfig 的创建期字段（tauri-utils），走已授权的
 * `core:webview:allow-create-webview-window` 创建命令生效，不需要
 * 额外加 `core:window:allow-set-theme` 权限。
 *
 * 前置条件（已满足）：`v2/src-tauri/capabilities/default.json` 的 windows
 * 白名单已有 ["main", "net-overlay", "log-window", "preview-window"]；
 * 若后续加新 label，需 Rust 侧同步加进白名单。建窗后 1s 内查不到该
 * label 即报明确错误，不静默。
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
  // P1-2：强制深色窗口主题 + 深色 webview 底色（见文件头注释）。
  const win = new WebviewWindow(label, {
    title: `eFootball Bot · ${title}`,
    url: "index.html",
    width,
    height,
    minWidth: 480,
    minHeight: 320,
    theme: "dark",
    backgroundColor: "#08080a",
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
