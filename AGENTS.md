# eFootball Bot 开发约定

主应用位于 `v2/`，包含 [Rust / Tauri 工作区](v2/Cargo.toml) 和 [React / TypeScript 前端](v2/ui/)。

- 在安全和权限边界内，用户当前指令优先于 Skill。分别核对推送、发版和替换正式模型的授权范围。
- 核对当前分支、提交和已有改动，保留未提交的工作。按任务查阅相关代码，跨层修改时同步检查调用方。

## 代码入口与职责

| 任务 | 入口与职责 |
| --- | --- |
| 挂机模块 | [场景注册表](v2/crates/v2-bot/src/scenarios/mod.rs) 的 `MODULES` 定义模块信息，`all_scenarios()` 创建挂机场景。引擎通过 [Scenario](v2/crates/v2-bot/src/scenario.rs) 调用，场景之间不直接依赖对方的实现。 |
| 判页、导航、弹窗 | [共享判页](v2/crates/v2-bot/src/match_brain/) 和 [引擎](v2/crates/v2-bot/src/engine/) 负责通用决策、比赛节奏和场次记账。同帧文字与像素复核集中在 [frame_review.rs](v2/crates/v2-bot/src/engine/frame_review.rs)，菜单复核节奏由 [input_review.rs](v2/crates/v2-bot/src/engine/input_review.rs) 管理。专属页面和导航状态留在[各场景](v2/crates/v2-bot/src/scenarios/)。 |
| 捕获与识别 | [v2-vision](v2/crates/v2-vision/) 处理捕获、GoRustOcr 和 YOLO，保留捕获和推理的降级路径。 |
| 手柄输入 | 默认使用 XInputProxy。[正式 Rust 代理](rust/xinput-proxy/)通过 [构建脚本](tools/xinput-proxy/build-rust.ps1)链接两个导出表，C 版保留做同机对照。[Rust 端](v2/crates/v2-input/src/pad.rs)与[代理端](rust/xinput-proxy/src/pad_abi.rs)的共享数据布局须一致。[VIIPER 后端](v2/crates/v2-input/src/viiper.rs)通过本地服务提供虚拟手柄。 |
| 配置、队列、恢复 | [v2-core](v2/crates/v2-core/) 管理配置，[bot_host](v2/src-tauri/src/bot_host/) 管理会话、换号和断点。兼容旧配置，识别或设备故障时不静默改写用户设置。 |
| 界面与系统工具 | 前端通过 [API](v2/ui/src/api/) 调用宿主，[工具](v2/src-tauri/src/tools/) 与挂机流程解耦。按[界面设计规范](DESIGN.md)安排导航和排版，复用[共享控件](v2/ui/src/components/ui.tsx)和[主题样式](v2/ui/src/index.css)，避免硬编码颜色和字号。 |

变更架构边界需用户明确授权，并同步相关检查、测试、文档和本文件。

## 容易回归的行为

- 改动**公共弹窗**时，测试连续弹窗、延迟弹窗和旧帧。切页后用新画面复核焦点，限制重试次数。
- **周活动**卡片的「继续」和详情页的「进入」由活动导航处理。**种马购买与训练**保留独立流程。
- **联赛关键比赛**按当页可见名称定位难度，不依赖固定行号或积分。
- **经验道具**未读清时先复核。只有专属流程核对用户目标和价格后才能确认消费。回放 [4× 购买](v2/crates/v2-bot/src/scenarios/my_league/tests_points_entry.rs)时，已有 4× 不重复购买，从 2× 或 3× 升级时先确认 9,000 积分再按需覆盖，积分不足时停止购买。
- 改动**任务恢复**时，分别验证单号任务顺序和多账号轮换。恢复前核对账号、任务与进度，避免重放已完成的操作。
- 改动**窗口或输入**时，分别检查正常停止和异常退出后的窗口还原、输入释放和实体手柄恢复。

## 按改动范围验证

只改文档时，核对路径、链接、命令和版本描述即可。修复缺陷时用原案例对照改动前后，补测容易误判的相邻场景。除前端外，以下命令在仓库根目录用 PowerShell 执行。

| 改动 | 检查 |
| --- | --- |
| Rust | 测试受影响的包。引擎用 `cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests`。 |
| 导航、弹窗或比赛 | 加跑 `./tools/run_v2_replay_gate.ps1`，确认目标用例实际执行。排查卡顿或停滞时参考[恢复验证](docs/v2-recovery.md)。 |
| 视觉与推理 | 按 [OCR 回归指南](docs/v2-ocr-regression.md) 用真实截图验证 Tiny 和 Small。比较性能时固定样本和后端，分开报告动态全帧与菜单复用的耗时和准确性，优先保证正确性。 |
| 桌面宿主 | 缺少 `v2/ui/dist` 时先构建前端。运行 `cargo test --locked --manifest-path v2/Cargo.toml -p efootball-bot --bin efootball-bot`。 |
| 前端 | 在 `v2/ui/` 内按需用 `npm ci` 安装依赖，再运行 `node --test` 和 `npm run build`。改动交互时核对实际入口和异常状态。 |

Windows 测试需要 ONNX Runtime 时，先在仓库根目录设置 `$env:ORT_DYLIB_PATH = (Resolve-Path ./v2/vendor/onnxruntime.dll).Path`。

本机只做短测，长测用 [GitHub Actions](.github/workflows/v2-ocr-soak.yml)。分段回放时长不能算作单进程连续运行。交付时区分离线回放与实机结果，说明通过项、未验证项和剩余风险。

## 诊断与发布

- 按[反馈包说明](docs/v2-feedback-replay.md)在本地分析，原始诊断包、私人截图、账号配置和凭证不进仓库。对齐同一会话的画面、决策和输入记录，区分已证实原因与推断。
- 修改差量更新时，对照 [v2-patchgen](v2/crates/v2-patchgen/README.md) 和[客户端补丁逻辑](v2/src-tauri/src/delta_patch.rs)，验证格式兼容与完整下载回退。
- 保留 [CI](.github/workflows/v2-ci.yml) 和[发布工作流](.github/workflows/v2-release.yml)的必检项。获准发版后，核对目标提交、标签与 [CHANGELOG.md](CHANGELOG.md) 的版本标题。中断时按[发布恢复说明](docs/releases/v2-release-recovery.md)核对原归档，不移动已用标签或覆盖已发布文件。

> **旧 C# 应用**仅在维护、恢复或迁移时参考[模块约定](docs/MODULES.md)第 7、8 节、[架构检查脚本](tools/arch-guard/arch-guard.ps1)和[旧版 WPF 界面规范](https://github.com/idhuanxiang/efootball-bot/blob/b99e108e30ea33feecab38703beb478f1aa14475/DESIGN.md)。日常 Rust 开发无需重建旧应用工程。
