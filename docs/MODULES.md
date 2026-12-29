# v2 模块边界

这份文档描述当前 Rust/Tauri v2 运行时的模块边界以及 P0/P1/P2 已落地的收敛项。旧 C# 工程的分层规则与第 7、8 节原文已完整保留在 [docs/MODULES-legacy-csharp.md](MODULES-legacy-csharp.md)，其权威检查脚本仍为 `tools/arch-guard/arch-guard.ps1`，仅用于历史工程维护。

## 1. 目标

模块边界服务三个结果：

- 改变一个场景时，不改变其他场景的判定顺序与记账时点；
- 感知结果、决策动作和手柄提交有稳定的共享数据契约；
- 旧九类历史模型不会进入生产推理路径，生产只使用正式 11 类模型。

## 2. 分层

```text
v2/src-tauri
  宿主层：Tauri 命令、生命周期、配置、预览、诊断和发布入口

v2/crates/v2-bot
  决策层
  contracts          跨层共享数据契约（叶子模块）
  perception         OCR、YOLO、像素探针的单帧结果
  screen_predicates  无副作用共享页面判定谓词与几何 helper
  post_match         赛后活动进度与地图状态机
  popup_brain        弹窗分类和弹窗动作策略
  match_brain        比赛页分类和比赛内动作策略
  scenarios          周活动、我的联赛、AI 排位、技巧工坊等任务状态机
  engine             观测、决策派发、恢复和动作执行编排

v2/crates/v2-vision
  视觉基础层：捕获、OCR、YOLO、推理后端、模型完整性和性能测量

v2/crates/v2-input
  输入基础层：XInput 代理、VIIPER、共享内存、物理手柄、热键和输入探针

v2/crates/v2-core
  无界面基础层：配置、迁移、日统计和可持久化的通用数据
```

## 3. 共享契约

- `[现状]` `v2-bot/src/contracts.rs` 为叶子模块，定义 `PopupButton`、`DecisionReason` 与 `InputReceipt`，不反向依赖 `popup_brain`、`match_brain`、`scenarios`、`engine`、`perception` 或 `post_match`。
- `[现状]` `PopupButton` 由 `perception.rs` 直接引用，并在 `popup_brain/mod.rs` 原路径重导出，彻底消除 `perception -> popup_brain -> perception` 循环依赖。
- `[现状]` `DecisionReason` 在 `scenario.rs` 原路径重导出，仅允许稳定诊断码与短描述，不携带 OCR 原文或账号信息；已通过 JSON 字段兼容测试。
- `[现状]` `InputReceipt` 已扩展并打通宿主提交、代理读取与游戏页面变化三个独立阶段（`session_id` / `sequence` / `proxy_read` / `pad_sequence` / `game_observed_frame` / `game_changed`），由 `InputReceiptTracker` 按会话和序号严格关联，隔离迟到、重复、断线与切场景回执。

`Observation` 只描述当前帧。旧帧标记、YOLO 超时和慢帧降级必须继续保留，高风险动作不能使用过期证据。

## 4. 场景边界与共享谓词

- `[现状]` 场景实现 `Scenario` trait，由 `scenarios/mod.rs` 统一注册；`engine.rs` 的暂停无跳过判定、评分结算回执覆盖判定和界面覆盖标签均已通过 `Scenario` trait 动态派发（`is_pause_without_skip`、`is_rating_receipt_override`、`describe_screen`）。
- `[现状]` `engine/side_channels.rs` 直接读取 `Scenario::goal_completed()`，不再引用 `scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON`（`WeeklyScenario` 已实现 `goal_completed()`）。
- `[现状]` 纯无副作用共享谓词已集中到 `v2-bot/src/screen_predicates.rs`（`cx`、`cy`、`norm`、`word_contains`、`has_ocr_ok_button`、`LEAGUE_HOME_FIXED_WORDS`、`LEAGUE_HOME_STRONG_WORDS`、`looks_like_league_home`、`has_ai_ladder_evidence`、`is_tournament_page`、`verified_footer_notice`、`is_weekly_reward_track` 及其前置守卫），原模块保留重导出以兼容旧路径；`screen_predicates.rs` 不再反向依赖 `scenarios` 或 `engine`。
- `[现状]` `post_match.rs` 已不再直接调用 `scenarios::weekly`。

### 4.1 跨场景只读残留判定白名单（P0 现状例外）

以下调用仅用于只读识别「别的模块的残留页」，严禁跨场景构造 `*Scenario` 或调用任何推进状态/动作的方法：

| 调用方 | 允许引用的只读符号 | 用途 |
| --- | --- | --- |
| `scenarios/my_league.rs` | `weekly::{classify_weekly, is_weekly_only, WkScreen}`、`ai_ladder::{classify_ai_ladder, AlScreen}` | 识别周活动/AI 排位残留页 |
| `scenarios/weekly.rs` | `ai_ladder::{classify_ai_ladder, AlScreen}` | 识别 AI 排位残留页 |
| `scenarios/ai_ladder/mod.rs` | `weekly::{classify_weekly, is_weekly_only}` | 识别周活动残留页 |

### 4.2 遗留到 P1 的只读例外

- `[现状例外 → 目标 (P1.1)]` `engine.rs::collection_blocked` 仍直接调用 `scenarios::stud::classify_stud` 作为未注册场景时也能拦截敏感交易页的安全兜底。
- `[现状例外 → 目标 (P1.1)]` `engine/decision.rs`、`engine/frame_review.rs`、`engine/input_review.rs`、`engine/queue_return.rs` 中仍有按场景 ID 分支或调用只读分类器的代码，将在 P1.1 拆分 `engine.rs` / `bot_host/mod.rs` / `BotPage.tsx` 时进一步收敛。
- `[现状例外 → 目标 (P1.1)]` `match_brain/mod.rs` 仍只读调用 `scenarios::ai_ladder::{parse_division, popup_on_top}` 与 `engine::popup_safety`，`popup_brain/mod.rs` 仍只读调用 `engine::popup_safety`。

## 5. 视觉、输入与模型契约

```text
捕获 → 帧健康检查 → OCR / YOLO / 像素探针 → Observation
                                      ↓
                                  场景决策
                                      ↓
                                  BotAction
                                      ↓
                           PadBackend / InputReceipt
```

- `[现状]` `v2-vision` 生产运行时仅导出 `YOLO_CLASSES_11`，已移除 `YOLO_CLASSES`（旧九类）导出与 `legacy_live_id` 运行时映射。`compatible_yolo_classes` 仅放行严格按 `src/EfootballBot/models/yolo/classes.txt` 顺序排列的 11 类，且 `v2-vision` 运行时校验 ONNX 输入/输出规格为 `640×640 / 11 类`。
- `[现状]` 已通过单测与集成测试验证：真实旧九类表、十六类表、错序十一类、缺标签、多余标签、缺少 `classes.txt` 以及错误维度合成 ONNX 都会被拒载并安全降级；`model_pack.rs` 同样校验本地包类别；16 类仅限离线研究。
- `[现状]` 同帧视觉证据（像素、OCR、YOLO）按新鲜度、超时和降级标记共享复用，弹窗外形相同但文字变化会触发重新判定，右下角蓝色按钮框仅提供候选。

## 6. 宿主边界与 UI 状态契约

- `[现状]` `engine.rs`、`v2/src-tauri/src/bot_host/mod.rs` 与 `v2/ui/src/pages/BotPage.tsx` 已按职责拆分（`engine/{types,telemetry,lifecycle}.rs`、`bot_host/{config_ops,commands}.rs`、`bot/{botPageConstants,BotRightRail,BotModals}.tsx`），完整保留原 IPC 命令名、事件载荷与旧版 JSON 配置兼容。
- `[现状]` `v2/ui/src/decisionHint.ts` 已覆盖全部 `DecisionReason` 原因码，并以五态语义清晰区分「等待游戏 / 证据不足 / 已提交 / 已读取 / 真正推进」，绝不把 `proxy_read` 当成 `progressed`；`rotation.rs` 与 `p2_safety_and_recovery.rs` 覆盖单账号/正常衔接/跨任务/交易与低风险单按钮安全回归。

## 7. Rust 架构护栏（`tools/arch-guard/rust-arch-guard.ps1`）

护栏脚本会剥离 `//` 与 `/* */` 注释并截断单文件内 `#[cfg(test)]` 之后的测试代码，跳过 `tests*.rs`，仅检查生产代码：

| 规则 ID | 断言 |
| --- | --- |
| `RUST-ARCH-CONTRACTS-LEAF` | `contracts.rs` 不得依赖 `popup_brain`、`match_brain`、`scenarios`、`engine`、`perception`、`post_match` |
| `RUST-ARCH-NO-PERCEPTION-POPUP-CYCLE` | `perception.rs` 不得依赖 `popup_brain`、`scenarios`、`engine` |
| `RUST-ARCH-SCREEN-PREDICATES-PURE` | `screen_predicates.rs` 不得依赖 `scenarios`、`engine` |
| `RUST-ARCH-POST-MATCH-NO-SCENARIO` | `post_match.rs` 不得依赖 `scenarios::{weekly,my_league,ai_ladder,stud}` |
| `RUST-ARCH-SCENARIO-NO-CROSS-WRITE` | 场景间不得引用其他 `*Scenario` 类型或调用构造/状态方法；仅放行 §4.1 白名单只读符号 |
| `RUST-ARCH-ENGINE-TRAIT-DISPATCH` | `engine.rs`、`engine/side_channels.rs` 不得出现具体 `*Scenario` 类型或已迁出的直接场景调用 |
| `RUST-ARCH-VISION-11-CLASS-ONLY` | `v2-vision/src/` 强制暴露并校验 `YOLO_CLASSES_11`，禁止生产代码引用旧 `YOLO_CLASSES`、`legacy_live_id`、`YOLO_CLASSES_16` |
| `RUST-ARCH-DOCS-AND-LEGACY-GUARD` | `docs/MODULES.md`、`docs/MODULES-legacy-csharp.md` 与 `tools/arch-guard/arch-guard.ps1` 均必须存在 |

## 8. 验收命令

```powershell
$env:ORT_DYLIB_PATH = (Resolve-Path 'v2/vendor/onnxruntime.dll').Path
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\arch-guard\rust-arch-guard.ps1
cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --test architecture_contracts
cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests
cargo test --locked --manifest-path v2/Cargo.toml -p v2-vision --lib
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\run_v2_replay_gate.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\run_private_replay.ps1 -Root <private-replay-dir> -RequireAll
```

架构重构必须保持原有导航、购买、技能、赛后回放和手柄代理逻辑。未在真实 Windows 游戏环境验证的部分必须明确标记为未验证。
