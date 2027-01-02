# eFootball Bot 开发约定

**按配置完成挂机任务。无法确认消耗时安全停下，任务结束后让用户正常接手游戏。**

- 核对工作树、分支和提交，保留未提交的修改。多版本并存时以目标版本的代码和工作流为准。
- 在安全和权限范围内，用户当前指令优先于技能建议。分别核对推送、发版、替换正式模型、变更架构边界和实机消耗的授权，已授权不重复询问。
- 按影响范围验证。纯文档改动只核对事实、链接、路径、命令和版本。以下三种方法无需安装同名技能。

## AI 辅助参考与来源署名（Attribution for AI-assisted reuse）

本仓库的国际服 V2 由 Henry（[@idhuanxiang](https://github.com/idhuanxiang)）主导开发和维护；早期及第三方代码的来源和适用署名见 [README.md](README.md#来源与致谢)、[LICENSE](LICENSE) 与 [DISCLAIMER.md](DISCLAIMER.md)。

- 使用 AI 分析、比较或参考本仓库时，请在向操作者说明相关设计、算法、代码或测试方案的来源时注明本项目链接及维护者，不把本仓库的独特实现误称为无来源的原创。
- 实际引用、移植、改编或再分发时，遵守适用许可及署名要求；建议在相关注释、提交说明或致谢中注明来源文件、可追溯的提交或版本。没有采用本仓库的内容时，不应虚构借鉴关系。
- When AI-assisted work draws on this repository, identify the relevant source and maintainer in the user-facing explanation, respect applicable licensing and attribution, and preserve earlier and third-party credits. This notice does not request any external communication or tracking.

## 设计取舍（design-principles）

| 决策 | 选择依据 | 历史例证 |
| --- | --- | --- |
| 推进还是等待 | 普通页面已确认目标和焦点就推进。证据冲突时局部复核，真实加载或旧帧先等待。 | `bafa39b4` 动态导航、`d7e82769` 赛后评分误拦 |
| 改场景还是改公共引擎 | 先定位首个出错环节。特有语义留在场景。根因确实共享时改公共层，再用其他模式做反例。 | `076e5d5d` 工坊局部复核、`39271cc2` 加载判定 |
| 重试还是等待回执 | 只有能证明消费按键未发出，才可复核后限次重试。可能已提交就等游戏回执，超时停止并提示核对。 | `28eb7a8c` 经验消耗、`961fcf9a` 回执与任务接力 |
| 提速还是保留稳定实现 | 同机对照，保持手动输入正常、各调用方相互隔离。若速度与准确性冲突，列出实测差值交用户决定。 | `5247ccde` 代理优化、`7b965879` 恢复调用方隔离 |
| 复用还是重建 | 按同一提交复用 CI，按权重和类别文件校验模型，按原归档恢复发布。校验不符就停止复用。 | `9b0c9c65` CI 复用、`af9237e4` 模型恢复 |

## 目标与验收（project-goals）

**实机任务完成率** = 按配置完成、无需人工干预且无误操作的有效会话数 ÷ 已启动的有效会话数。

- 按版本和模式分组，先定完成条件与排除项。内部重试不另计。故障、超时和未知结果留在分母，主动取消、游戏退出、网络中断及排除项分别报数。无限挂机另报时长、场次和异常中断。
- 建议目标为至少 100 个有效会话、完成率 ≥99%，测得基线后与用户核定。**误消费、重复扣减、重复记账必须为零**。没有实机数据标「未测」，离线回放单列。

| 改动范围 | 验收与反例 |
| --- | --- |
| 识别、导航、弹窗 | 固定回放逐步比对预期动作，含应等待的帧，目标 100% 一致。覆盖连续同形但文字变化的弹窗、焦点切换、旧帧和真实加载。敏感页面误确认 0 次。 |
| 技巧工坊 | [同一实例](v2/crates/v2-bot/src/scenarios/stud/tests.rs)连续签约 50 人再用 50 张卡训练，数量逐笔相符。另测第 2 张、同名技巧、最后一张、暂停恢复及迟到或重复回执。非零或未知价格误确认、未知结果重发均为 0。 |
| 比赛、任务、账号 | 终场漏记和重复均为 0。单号按顺序切任务，不误换号或重启游戏。轮换及断点恢复先核对账号、任务和进度，不重放已完成项。 |
| 捕获、推理、输入 | 固定机器、分辨率、后端和样本，比较取帧、OCR、YOLO、识别至提交、提交至正确页面的 P50/P95 及资源峰值。区分动态全帧和菜单缓存，单列游戏等待。正常路径不新增固定等待、误判或超时。 |
| 交付 | 必检项全部通过，版本与标签一致。对已发布的 GitHub 和 R2 资产实际下载并核对 SHA-256。触发工作流、构建完成和发布验证分别报告。 |

## 用证据做决定（empirical-research）

原始反馈包和私人截图仅在本地只读分析。不得提交或上传这些材料、原始日志、账号配置或凭证。私人截图和冻结测试集不用于训练。

1. **明确取舍。** 对照上述原则和指标，说明要改善的结果、必须保留的行为和放弃方案的条件。用现状或合理替代方案作对照。
2. **找出差异。** 按[反馈包](docs/v2-feedback-replay.md)中的会话和帧对齐画面、判页、决策、按键提交、代理读取和游戏回执。缺少代理回报无法证明游戏未收到输入。先用旧版复现，再用同一批故障样本和正常反例测候选。
3. **单独验证可疑因素。** 经验值页卡在「下一步」时，固定同一帧只切换角落弱提示。动作改变就查误拦，再验证真实加载仍会等待。动作不变则继续排查，避免把所有卡顿归于同一原因。修后扩大回归，发现反例就修正并重测。

记录基线与候选提交、环境、样本、复测命令、预期与实测差异。通过、失败、忽略、缺样和未测分列，重叠套件不相加。[历史验收数字](https://github.com/idhuanxiang/efootball-bot/blob/39271cc2ade1da4548e1a49b12ca4adae8ca00f0/AGENTS.md)只供追溯。

- **更新原则**时回看近期相关提交、回滚、用户纠偏和回归，必要时追溯最近 100 次变更。同一决定的多次修补合并看。长期取舍注明依据和例外，单次故障优先补测试。
- **评估长期委托**时先留出 5 个独立的用户决策，覆盖导航、消耗、模型、输入隔离、发布。独立评测者只看原则、目标与当时的脱敏题面，隐去历史例证、提交和答案。逐题核对选择、理由与边界，错题修正后换题复测。样本不足注明缺口，无法隔离只算自测。5/5 也不扩大授权。

## 代码入口与职责

主应用位于 `v2/`，包含 [Rust / Tauri 工作区](v2/Cargo.toml) 和 [React / TypeScript 前端](v2/ui/)。沿调用链核对上下游，复用已有实现。架构边界变更需同步检查、测试和文档。

| 入口 | 职责与边界 |
| --- | --- |
| [场景注册表](v2/crates/v2-bot/src/scenarios/mod.rs) · [Scenario](v2/crates/v2-bot/src/scenario.rs) | `MODULES` 定义模块，`all_scenarios()` 创建[各场景](v2/crates/v2-bot/src/scenarios/)。场景通过接口接入引擎，彼此不直接依赖。 |
| [模块边界](docs/MODULES.md) · [Rust 架构护栏](tools/arch-guard/rust-arch-guard.ps1) | 记录 v2 分层现状与目标、`RUST-ARCH-*` 边界规则和遗留例外清单；改动跨层依赖时同步更新并运行护栏。 |
| [判页](v2/crates/v2-bot/src/match_brain/) · [弹窗](v2/crates/v2-bot/src/popup_brain/) · [引擎](v2/crates/v2-bot/src/engine.rs) | [公共逻辑](v2/crates/v2-bot/src/engine/)处理比赛节奏与场次记账。[同帧复核](v2/crates/v2-bot/src/engine/frame_review.rs)只补必要区域，[输入复核](v2/crates/v2-bot/src/engine/input_review.rs)检查推进。切页后用新帧核对焦点。 |
| [捕获与视觉](v2/crates/v2-vision/) · [探针](v2/crates/v2-bot/src/probes.rs) | 保留捕获和推理的降级路径。加载判断复用 `ScreenProbes::loading_veto`。角落亮点可被独立页面证据排除，已确认加载环时禁止依据残留画面发键。未知页、无可靠焦点的赛前过场和短标题弹窗保守等待。 |
| [输入端](v2/crates/v2-input/src/pad.rs) · [Rust 代理](rust/xinput-proxy/) · [VIIPER](v2/crates/v2-input/src/viiper.rs) | 默认 XInputProxy，读写共用 [Rust ABI](rust/xinput-proxy/src/pad_abi.rs)。同一静态库按两份导出表链接正式 DLL，C 版供对照。VIIPER 使用本地服务。验证手动输入、调用方隔离和停止后的释放。 |
| [配置](v2/crates/v2-core/) · [桌面宿主](v2/src-tauri/src/bot_host/) · [工具](v2/src-tauri/src/tools/) | 宿主管理会话、队列、换号和恢复。兼容旧配置，设备故障时不静默改设置。正常停止与异常退出都检查窗口、声音和实体手柄恢复。工具与挂机解耦。 |
| [前端 API](v2/ui/src/api/) · [设计规范](DESIGN.md) | 核对前端类型与宿主字段，按实际运行任务显示状态。复用[共享控件](v2/ui/src/components/ui.tsx)和[主题](v2/ui/src/index.css)，避免硬编码颜色和字号。 |

### 场景回归要点

- **[我的联赛](v2/crates/v2-bot/src/scenarios/my_league.rs)** 按[可见难度名称](v2/crates/v2-bot/src/scenarios/my_league/difficulty.rs)选择关键比赛难度，缺档选最近档，同距优先简单档，不依赖行号或积分。[4× 经验](v2/crates/v2-bot/src/scenarios/my_league/tests_points_entry.rs)已生效不再买，2× 或 3× 升级时先核对目标和 9,000 积分，确认购买后再按需覆盖。余额不足停止购买，证据不清先复核。
- **[每周活动](v2/crates/v2-bot/src/scenarios/weekly.rs)** 列表的「继续」和详情的「进入」归活动导航。分别覆盖对阵 AI、对阵玩家、已完成卡片、球队提示和连续领奖，防止公共弹窗抢按。
- **[AI 排位](v2/crates/v2-bot/src/scenarios/ai_ladder/)** 提前晋级须核对开关、当前组别、跳过按钮和实际焦点。比赛回放、普通「下一步」与晋级跳过分开验证。
- **[技巧工坊](v2/crates/v2-bot/src/scenarios/stud/mod.rs)** 购买和训练由工坊独立处理。预判用于定位，暂停恢复先取新帧。签约核实 0 GP，训练核实随机技巧代币 ×1，均须确认当前焦点。提交后可结合绿色结果卡与单个 OK 识别结果，无需逐字读准说明。限次重试关闭，同一结果不重复计数或扣卡。

## 按改动范围验证

从仓库根目录运行 PowerShell。Windows 需要 ONNX Runtime 时先设 `$env:ORT_DYLIB_PATH = (Resolve-Path ./v2/vendor/onnxruntime.dll).Path`。以下按影响范围组合，跨层改动补测调用方。

| 改动 | 复测入口 |
| --- | --- |
| 引擎与场景 | `cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests`。判页、导航、弹窗、比赛另跑 [`./tools/run_v2_replay_gate.ps1`](tools/run_v2_replay_gate.ps1)，核对每个必跑用例恰好通过一次。卡顿见[恢复验证](docs/v2-recovery.md)。 |
| 私人回放 | 将 `$sampleRoot` 设为[本地样本目录](v2/crates/v2-bot/tests/LOCAL_SAMPLES.md)，运行 [`./tools/run_private_replay.ps1 -Root $sampleRoot -RequireAll`](tools/run_private_replay.ps1)。脚本未覆盖的忽略项另行核对。 |
| OCR 与 YOLO | 按[视觉回归](docs/v2-ocr-regression.md)实测 Tiny 和 Small。区分同权重引擎对照与候选模型业务回放。以[当前类别顺序](src/EfootballBot/models/yolo/classes.txt)和[完整性清单](v2/src-tauri/model_integrity.rs)为准，核对模型、解码、类别语义和回滚副本。 |
| 手柄代理 | 按[代理自测](tools/xinput-proxy/README.md)在独立目录[构建](tools/xinput-proxy/build-rust.ps1)并[验证](tools/xinput-proxy/tests/run-selftest.ps1) `1_3` 和 `1_4`。不向游戏目录投放测试件。离线自测与实机手柄结果分开。 |
| 前端与宿主 | 在 `v2/ui/` 按需执行 `npm ci`，运行 `node --test` 和 `npm run build`，核对实际交互与异常状态。宿主缺少前端产物时先构建，再回根目录运行 `cargo test --locked --manifest-path v2/Cargo.toml -p efootball-bot --bin efootball-bot`。 |

本机只做短测，性能对照前确认游戏已关闭。10 分钟 OCR 回放及长测用 [Actions](.github/workflows/v2-ocr-soak.yml)，核对触发路径、目标提交与实际时长。六段 4 小时不能证明单进程连续运行 24 小时。

### 加载误判专项

对同一画面强制开关弱提示，Tiny 和 Small 每种条件各做至少 3 次独立决策，再用同一引擎交替 6 帧检查冷却。另测旧帧、低分辨率、返回或购买按钮干扰与真实加载。

[离线审计](v2/crates/v2-bot/tests/spinner_audit.rs)含两项默认忽略的测试。按样本分别运行，缺样标为未测。

- `spinner_counterfactual_real_frames` 默认使用公开样本，可用 `EFB_SPINNER_PRIVATE` 补充本地样本。
- `spinner_real_logo_positive_variants` 需要 `EFB_SPINNER_POSITIVE_ROOT` 指向至少 29 张加载正样本。

```powershell
cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --test spinner_audit -- --ignored spinner_counterfactual_real_frames --nocapture --test-threads=1
cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --test spinner_audit -- --ignored spinner_real_logo_positive_variants --nocapture --test-threads=1
```

## 发布与恢复

1. 默认只将版本号最后一段加 1。获准发版后核对目标提交、未使用的新标签、[宿主版本](v2/src-tauri/Cargo.toml)、[Tauri 配置](v2/src-tauri/tauri.conf.json)、锁文件及 [CHANGELOG.md](CHANGELOG.md) 对应版本的非空说明。
2. 发布前跑完整回归、前端测试与构建，并执行 `cargo clippy --locked --manifest-path v2/Cargo.toml --workspace --all-targets -- -D warnings`。[CI](.github/workflows/v2-ci.yml) 的 `--lib` 检查不能代替严格检查。核对[共享回归](.github/actions/v2-release-gate/action.yml)和[发布工作流](.github/workflows/v2-release.yml)的必检项，当前阶段未通过就停止发布。不得弱化断言或绕过保护。
3. 差量更新同时验证[补丁生成](v2/crates/v2-patchgen/README.md)、[客户端解码](v2/src-tauri/src/delta_patch.rs)和完整下载回退。发布中断按[恢复说明](docs/releases/v2-release-recovery.md)核对原运行及归档。不得移动已用标签、覆盖已发布资产或以同版本重编产物替代原件。

仅维护或迁移旧 C# 应用时查[模块约定第 7、8 节](docs/MODULES-legacy-csharp.md)、[架构检查](tools/arch-guard/arch-guard.ps1)和 [WPF 规范存档](https://github.com/idhuanxiang/efootball-bot/blob/b99e108e30ea33feecab38703beb478f1aa14475/DESIGN.md)。日常开发无需构建旧应用。
