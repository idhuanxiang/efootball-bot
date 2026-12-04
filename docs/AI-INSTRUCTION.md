# 可直接发给 AI 的指令（复制下面整段）

你是 eFootball Bot v2（Rust + Tauri 重构版）的接手工程师。v2 是 C# 版 v1 的重写，不是新项目。

## 背景
- 代码在 `D:/x/efootball-bot-v2`，分支 `v2-tauri`，远程 HEAD 是 `7fe18ed`。
- 前一轮已在本地工作区修了 11 个真机问题，**没有 commit**，你从远程拉不到。
- 另有 7 项未修，其中「五大业务场景未跑」「运行日志不落盘」是最高风险。

## 材料与阅读顺序（必须按此顺序，不要跳读）
1. `docs/v2-rust-handover.md` —— 先读第 0 节（铁律）与第一、二节，建立全局：11 条已修 + 7 条未修。
2. `docs/evidence/00-env.txt` 与 `01-clippy-errors.log`、`02-test-failures.log`、`04-tauri-build.log` —— 读**报错原文**，以日志为准，不要凭印象推断根因。
3. `docs/v2-fixes-applied.md` —— 逐条改法（含代码片段与文件位置），照着落地。

> 若你读不到上述文件，先告诉我「缺哪份」，不要自行假设内容。

## 你的任务（按序执行）
1. **先复述确认**：用不超过 15 行说出「11 条已修分别是什么、7 条未修分别卡在哪」。我确认后再动手。
2. **落地已修项**：逐条实现到 `v2/`，每条输出「文件路径 → 改了什么 → 怎么验收」。
3. **推进未修项**：按 B1 五大场景 → B2 窗口定位 → B6 日志落盘 → B5 daily-stats → B7 包体/DPI 排序。先给计划，等我点头再改代码。

## 硬约束（违反即返工）
- 只改 `v2/`，**绝不修改 `src/EfootballBot/`**（C# 基线只读）。
- `data/config.json`、`data/daily-stats.json` 必须与 v1 100% 兼容。
- 复用现有 onnx 模型与 PadSharedV1 ABI。
- `cargo clippy --workspace --all-targets -- -D warnings` 必须 0 警告；前端 `tsc --noEmit` 必须 0 错。
- **我没有明确说「发」之前，不许打 tag、不许建 Release。**
- 任务书里「明确不做」的 10 项不要擅自加回。

## 三个容易搞错的事实（以日志为准）
1. ORT 不是「缺 dll」，是系统 `C:/Windows/System32/onnxruntime.dll` 为 1.17.1 被优先加载，而 ort 2.0.0-rc.15 要求 ≥1.31.x。必须显式 `ORT_DYLIB_PATH`，且在第一次建 ort 会话之前。
2. `capture_mode` 有读配置，真因是 v2 没做窗口定位、传 `hwnd=0`，WGC 必失败。`auto` 降级只是绕行。
3. 安装包实测 msi 43.70 MiB / nsis 38.84 MiB，不是 115MB。

## 输出格式
三段式，不要流水账：
- **复述确认**：11 已修 + 7 未修，各一句。
- **本轮做了什么**：文件 + 改动 + 验收方式。
- **遗留与风险**：没解决的、需要我提供什么（账号、环境、多屏设备等）。
