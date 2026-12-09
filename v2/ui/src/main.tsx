import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import App from "./App";
import { applyAppearanceFromConfig } from "./appearance";

/**
 * Mica 底纹开关：只有在 Tauri 内运行时才给 <html> 加 in-tauri，
 * index.css 据此把 html/body 背景改透明，让 Windows 的 Mica/Acrylic 透出来；
 * 纯浏览器打开时保留主题 --bg 实色背景。
 */
if ("__TAURI_INTERNALS__" in window) {
  document.documentElement.classList.add("in-tauri");
}

// Glass：启动时按配置定卡片世界（glass/fluent）与浓度（见 appearance.ts）。
void applyAppearanceFromConfig();

const root = document.getElementById("root");
if (root === null) {
  throw new Error("找不到 #root 挂载点");
}

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
