# V2 UI 微调交付与验证说明（任务 B）

基线对照：`v2.5.3`（`5784babfa1eeac22b1bacd95fbfa7febccaec94f`），分支：`feat/task-b-ui-polish`。

## 1. 单独提交清单

1. **首页就绪检查状态区分与可执行建议**
   - 改动：`v2/ui/src/readinessView.ts`、`v2/ui/src/pages/HomePage.tsx`、`v2/ui/tests/readinessView.test.mjs`
   - 效果：保留色点、三项标签、四张统计卡与双栏布局；区分「正在检测」「获取失败（不误报为缺驱动）」「确认未就绪（补文字+一条建议，如 `游戏窗口未找到 · 请先启动游戏`）」和「未知」；复用现有「重新检测 / 快速打开游戏」按钮，不自动启动/安装/修复。
2. **挂机页最近异常展开收起与日志跳转**
   - 改动：`v2/ui/src/recentIssue.ts`、`v2/ui/src/pages/BotPage.tsx`、`v2/ui/tests/recentIssue.test.mjs`
   - 效果：保留 `recent_issue > last_error > warnings[0] > statusError` 优先级；超长文本默认单行截断，支持键盘可聚焦按钮（`aria-expanded`）展开/收起；启用运行日志时提供「查看日志」按钮切至 `railTab = "log"`（关闭运行日志时保留原说明），不重启预览、不改运行状态、不自动发反馈。
3. **设置页全局搜索跳转高亮与自动保存提示防竞态**
   - 改动：`v2/ui/src/settingsJumpAndSave.ts`、`v2/ui/src/pages/ToolsPage.tsx`、`v2/ui/src/pages/SettingsPage.tsx`、`v2/ui/tests/settingsJumpAndSave.test.mjs`
   - 效果：单一命中点击「前往「X」」后清空搜索并定位滚入可视区、短暂高亮 1.8s（`reduced` / `off` 或系统减弱动态时使用 `behavior: "auto"` 立即定位），多项命中保持用户选择，隐藏项不误跳；保留 500ms 自动保存、草稿合并与失败重试语义，存在 `savePendingRef` 补保存时推迟「设置已保存」提示并合并 1500ms 内的连续成功提示，失败时保留草稿并显示错误。

## 2. 验证结果

- `node --test tests/*.test.mjs`（于 `v2/ui`）：**46 passed; 0 failed**
- `npm.cmd run build`（于 `v2/ui`）：**通过**（`tsc --noEmit && vite build`，退出码 0，512 modules）

## 3. 浏览器模拟与 Tauri 实机差异说明（未验证项）

- **测试方式**：通过 Vite 本地开发服务器（`http://localhost:1420`）在浏览器沙箱中进行 `1280×800`、`720×680` 以及等效 125% 缩放（`1024×640` CSS 视口）的改前/改后对比检查，均无横向溢出或关键按钮遮挡，`查看日志` 与设置搜索框键盘焦点可见。
- **主机核验截图（浏览器证据）**：
  - 改前：`browser_evidence/df442f44-c230-4a00-85fe-2a3259479f79/final_step_14.png`（及沙箱分步截图）
  - 改后：`browser_evidence/df442f44-c230-4a00-85fe-2a3259479f79/final_step_28.png`（及沙箱分步截图）
- **未在本次纯浏览器模拟中验证的实机项**（不能用模拟截图声称实机通过）：
  - Tauri 真实 IPC 下的浅色主题（`霜银流光`）切换与系统 `125%` Windows DPI 原生缩放；
  - 真实配置加载/保存竞态（设置页在浏览器中因无 Tauri 后端处于 `loadError` 状态，500ms 防抖与 `savePendingRef` 竞态由 `node --test` 覆盖，尚未在 Tauri 实机窗口交互中复测）；
  - 数据断开再恢复时的轮询重连实机表现。
