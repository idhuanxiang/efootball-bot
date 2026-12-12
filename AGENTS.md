# eFootball Bot 项目约定

在平台安全和权限边界内，我当前的指令优先于 skill 里的指令。项目要求与具体任务冲突时说明冲突，涉及业务约定变更时以用户明确授权为准。

## V2 开发

当前主工程在 `v2/`。按涉及的层读取相关实现和文档。

- 模块清单以 `v2/crates/v2-bot/src/scenarios/mod.rs` 的 `MODULES` 为准，场景通过注册表创建。引擎使用场景接口，模块之间不直接依赖对方的具体实现。共享判页留在共享层，比赛节奏和场次记账由共同流程负责。
- 捕获、OCR 和检测位于 `v2-vision`。修改这些路径时保留已有降级路径。用真实截图检查准确性和耗时，分别报告全画面变化与菜单复用结果，不用微小提速交换正确性。
- 工具与挂机逻辑保持解耦。前端通过宿主接口请求系统操作。修改界面时沿用 `v2/ui/src/index.css` 和 `theme.tsx` 的主题变量、现有排版与路由约定，避免硬编码颜色和字号。
- 更换以上架构约定需用户明确要求，并同步适用的守卫、测试、文档及本文件。保留发布、权限、凭证、用户配置和数据安全边界。

## 完成标准

从仓库根目录执行与改动相符的检查。提交前保留 CI 和发布工作流已有的必检项，说明实际执行结果、跳过项和剩余风险。

- 文档改动核对路径、链接、示例与版本。仅改文档时不要求编译程序。
- Rust 改动运行受影响包的测试，例如 `cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests`。涉及跨层接口时扩大覆盖。修改宿主时验证 `efootball-bot` 的二进制测试。
- 导航或比赛逻辑变更运行 `tools/run_v2_replay_gate.ps1`。视觉变更核对 `docs/v2-ocr-regression.md` 的 Tiny 和 Small 回归。区分离线验证与实机结果。
- 界面变更在 `v2/ui` 运行 `node --test` 和 `npm run build`。

## 旧版 C# 工程

以下约定只在恢复、维护或迁移对应 C# 工程时适用。当前 V2 工作区不含原应用与测试的 .csproj 文件，无须为执行旧命令而重建旧工程。

### C# 模块分层

```
Core/Bot/Modules     注册表层：模块清单（id / 场景或工具 / 工厂 / 是否可接力）
Core/Bot/Match       共享层：界面分类、共享决策、赛中匹配 MatchPlay、流程记忆、探针、弹窗
Core/Bot/Scenarios   模块层：每个模块自己的菜单流程与私有状态机
Core/Tools           工具层：赛前设置 / 打开路径 / 窗口防卡死（与挂机完全解耦）
```

- **注册表是模块的唯一来源**：加模块 = `ModuleIds` 加常量 + `BotModuleCatalog` 加一条记录。
  引擎、GUI 按钮接线、接力下拉候选、注册表自检全部由它派生，**不得**再出现第二份清单。
- **共享能力只能下沉到 `Core/Bot/Match`**：模块之间要共用什么，就加在共享层，
  不得 `using` 另一个模块的命名空间（只读借用 `*Brain.Classify` 认残留页面是唯一例外）。
- **比赛相关的一切只走 `MatchPlay`**：开赛/终场/超时判定、场内挂机节奏、场次记账。
  模块里出现 `Stats.MatchesDone++` 或自己算 `IdleTapMinMs` 随机间隔 = 违规。
- **引擎不认识具体场景**：场景由 `BotModuleCatalog` 造，模块复位走 `IModuleLifecycle`。
- **工具与挂机同构**：工具唯一清单是 `Core/Tools/ToolCatalog`，界面只按 `(ToolIds.X, ToolAction.Y, ctx)` 派发；
  工具层不得引用 `EfootballBot.Core.Bot`（公共件放 `Core/**`：`LogLevel` / `GameProcesses`）。
- **界面层不起进程**：`MainWindow*.cs` 里不得出现 `Process.Start`/`ProcessStartInfo`，
  打开路径/URL/定位文件一律走 `ToolIds.Shell`。

### C# 架构检查

| 规则 | 含义 |
|---|---|
| `ARCH-MATCH-DEP` | 共享层不得反向依赖模块（`using ...Scenarios.*`） |
| `ARCH-SCENARIO-CROSS` | 模块之间不得引用别的模块的 `*Scenario` |
| `ARCH-ID-LITERAL` | 模块 id 字面量只许出现在 `Core/Bot/Modules`，别处用 `ModuleIds` 常量 |
| `ARCH-ENGINE-KNOWLEDGE` | `BotEngine.cs` 不得出现任何具体场景类型 |
| `ARCH-SCENARIO-CREATE` | 场景只许在注册表里 `new`（工厂唯一入口） |
| `ARCH-MATCHPLAY-OWNED` | 场次记账只许在 `Core/Bot/Match` |
| `ARCH-IDLE-OWNED` | 比赛内挂机节奏只许在 `MatchPlay.IdleTapAsync` |
| `ARCH-TOOL-DEP` | 工具层不得引用挂机层（`EfootballBot.Core.Bot`） |
| `ARCH-TOOL-ID-LITERAL` | 工具 id 字面量只许在 `Core/Tools/ToolIds.cs` |
| `ARCH-TOOL-CREATE` | 具体工具只许在 `ToolCatalog` 里实例化 |
| `ARCH-UI-NO-PROCESS` | `MainWindow*.cs` 不得直接 `Process.Start` |

实现：`tools/arch-guard/arch-guard.ps1`（11 条规则），由根目录 `Directory.Build.targets` 在 `CoreCompile` 前调用。
单测 `ArchitectureTests`（含「跑一次 arch-guard 脚本」）覆盖同一批规则，方便 IDE 内跑。

用户明确要求调整 C# 约定时，同步以下内容。

1. 改规则表 `tools/arch-guard/arch-guard.ps1`（并在文件里写清「为什么改、什么时候」）；
2. 同步 `docs/MODULES.md` §7 与本文件；
3. 单次排障可 `dotnet build -p:SkipArchGuard=true`，**不要**把这个参数写进任何脚本或 CI。

### C# 界面设计

见 `DESIGN.md`：改颜色只动 `Themes/Tokens.xaml` + `Core/UI/ThemePalette.cs`；
加页面 = `Views/XxxPage.xaml` + `MainWindow.Shell.cs` 一行路由；
页面里不写颜色字面量、不手写 FontSize。

### C# 工程提交前验证

```powershell
dotnet build src\EfootballBot\EfootballBot.csproj -c Debug -v q      # 0 警告 0 错误（含 arch-guard）
dotnet test tests\EfootballBot.Tests                                 # 全量（含实机帧 OCR 用例）
```

现场核对模块清单：`EfootballBot.exe --worker --list-modules`（不建会话、不碰游戏）。