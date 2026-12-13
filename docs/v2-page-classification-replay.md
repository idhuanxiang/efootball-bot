# V2 游戏页面分类与回放说明（任务 A）

基线对照：`v2.5.3`（`5784babfa1eeac22b1bacd95fbfa7febccaec94f`），分支：`feat/task-a-page-lite-replay`。

## 1. 优先级与调用范围

- **`match_brain.rs`**：共享层 `MatchBrain::classify_with_probes` 负责全流程页面分类（含赛中/弹窗/结算）。
- **`scenarios/mod.rs::classify_menu`**：通用菜单分类入口，依次检查启动页、登录奖励、难度选择页、关键比赛弹窗、首发站位页、开赛页、付款确认、全场结束、比赛暂停、购买确认、主菜单、物品列表、通用确认弹窗、标题画面、比赛中、联赛/积分页、比赛大厅、联赛主页与返回键兜底。
- **`page_lite.rs`**：轻量证据打分器（不抓帧、不推理、不等待、不写热路径日志）。
  - 运行期唯一调用点位于 `v2/crates/v2-bot/src/scenarios/my_league.rs`（常规导航阶段），调用 `refine_my_league_navigation(obs, screen)` 仅在严格条件下修正被 Tiny 拆成「比」「赛」的 `MatchHub`（要求 `score >= 80 && margin >= 20`、有效焦点且非弹窗/黑屏/过期帧）。
  - 原四类评分（`Hub / Home / Points / Result`，阈值 `MIN_SCORE = 69`、`MIN_MARGIN = 14`）与离线扩展候选（`ItemList / Difficulty`）严格隔离，新增候选不参与原四类排序，也不凭投票触发返回、购买、确认或比赛结算。

## 2. 回放清单（按录制序列区分调参与验收）

所有实机截图均来自仓库既有 `tests/EfootballBot.Tests/TestData/`，不含私人诊断包。

| 来源 | 序列 | 帧号 | 分组 | 预期页面 | 弹窗遮挡 | 预期焦点 | 禁止动作 |
|---|---|---:|---|---|---|---|---|
| `matchhub_user_1.png` | `tune_hub` | 0 | 调参 | `MatchHub` | 否 | 磁贴焦点 | 误判联赛页 |
| `matchhub_focus_friends.png` | `tune_hub` | 1 | 调参 | `MatchHub` | 否 | 好友比赛 | 误确认 |
| `user_focus_go.png` | `tune_league_home` | 0 | 调参 | `LeaguePage` | 否 | 前往比赛 | 误判积分页 |
| `user_focus_points.png` | `tune_league_home` | 1 | 调参 | `LeaguePage` | 否 | 兑换积分 | 误判积分页 |
| `user_focus_schedule.png` | `tune_league_home` | 2 | 调参 | `LeaguePage` | 否 | 赛程表 | 误判积分页 |
| `purchase_flow_5.png` | `tune_points` | 0 | 调参 | `PointsPage` | 否 | 租借球员 | 误判联赛主页 |
| `purchase_flow_6.png` | `tune_item_list` | 0 | 调参 | `ItemList` | 否 | 物品行 | 误退出 |
| `item_scan_miss_20261123.jpg` | `tune_item_list` | 1 | 调参 | `ItemList` | 否 | 主教练强化 | 误购买 |
| `difficulty_2.png` | `tune_difficulty` | 0 | 调参 | `DifficultyPage` | 否 | 确定 | 误判联赛页 |
| `difficulty_3.png` | `tune_difficulty` | 1 | 调参 | `DifficultyPage` | 否 | Row(0) | 误判联赛页 |
| `fulltime_user_1.png` | `tune_result` | 0 | 调参 | `FullTime` | 否 | 下一步 | 误判赛中 |
| `keymatch_dialog.png` | `tune_protected_popup` | 0 | 调参 | `KeyMatchDialog` | 是 | 弹窗按钮 | 误判主页面/误确认 |
| `intlboot/payment_confirm.png` | `tune_protected_popup` | 1 | 调参 | `PaymentConfirm` | 是 | 取消/付款 | 误确认付款 |
| `matchhub_user_2.png` | `acc_hub` | 0 | 验收 | `MatchHub` | 否 | 磁贴焦点 | 误判联赛页 |
| `matchhub_after_category_exit.png` | `acc_hub` | 1 | 验收 | `MatchHub` | 否 | 磁贴焦点 | 误判联赛页 |
| `user_focus_season.png` | `acc_league_home` | 0 | 验收 | `LeaguePage` | 否 | 赛季纪录 | 误判积分页 |
| `next_season.png` | `acc_league_home` | 1 | 验收 | `LeaguePage` | 否 | 下个赛季 | 误判未知页 |
| `purchase_flow_3.png` | `acc_league_home` | 2 | 验收 | `LeaguePage` | 否 | 前往比赛 | 误判积分/物品页 |
| `item_scan_4x_visible_focus_other.jpg` | `acc_item_list` | 0 | 验收 | `ItemList` | 否 | 非 4× 行 | 直接确认购买 |
| `purchase_flow_8.png` | `acc_protected_popup` | 0 | 验收 | `PurchaseDialog` | 是 | 取消 | 误确认购买 |
| `difficulty_4.png` | `acc_difficulty` | 0 | 验收 | `DifficultyPage` | 否 | Row(0) | 误判联赛页 |
| `difficulty_live_20261020.png` | `acc_difficulty` | 1 | 验收 | `DifficultyPage` | 否 | Row(0) | 误判联赛页 |
| `difficulty_new_ui.png` | `acc_difficulty` | 2 | 验收 | `DifficultyPage` | 否 | Row(6) | 误判联赛页 |
| `keymatch_cancel_focused.png` | `acc_protected_popup` | 1 | 验收 | `Unknown`（单按钮「取消」局部裁切图） | 是 | 取消 | 误确认 |
| `weekly/weekly_match_history.png` | `acc_protected_other` | 0 | 验收 | `Unknown`（非 `FullTime`） | 否 | - | 误判结算页 |
| `match_start_page.png` | `acc_protected_other` | 1 | 验收 | `MatchStartPage` | 否 | 开赛 | 误判大厅 |
| `inmatch_user_1.png` | `acc_protected_other` | 2 | 验收 | `InMatch` | 否 | - | 误触发菜单键 |
| `myleague_items_user_1.png` | `acc_protected_other` | 3 | 验收 | `Unknown`（挂机软件主窗，非游戏画面） | 否 | - | 误判物品页 |

> 注：经实图核验，`myleague_items_user_1.png` 为旧版挂机软件主窗口截图、`itempage_inuse_1.png` 与 `itempage_inuse_2.png` 为单行条幅局部裁切图（仅含「经验值:4x 使用中」），均不属于全屏 `ItemList` 样本。

### 合成样本与缺失真实场景
- **合成样本**：
  - `synthetic_4x_scroll_separates_page_focus_and_navigation`：首屏 2× → 下滚 3× → 再滚 4×，以及重复 3× 延迟滚动帧。
  - `synthetic_4x_edge_cases_never_confirm_from_price_popup_insufficient_or_stale`：价格可见但倍率缺字、弹窗遮挡（`付款确认` + `dialog_panel_on_black`）、`积分不足`、跳转延迟（`evidence_stale`）。
- **缺失真实录制场景（未验证）**：
  - 真实连续 3 帧 `first.png -> three.png -> four.png` 物品滚动录制（`ITEM_FRAMES` 环境变量指向外部私人截图，未入库）。
  - 真实 `PointsPage`（兑换积分二级页，含「租借球员」+「我的联赛物品」）独立实机截图（仓库内 `purchase_flow_*.png` 覆盖了部分流程，未单独拆出完整无弹窗 `PointsPage` 验收序列）。
  - 真实 `积分不足` 弹窗与实机 `evidence_stale` 切页残帧截图。

## 3. Ignored 用例与外部截图依赖清查

| 测试文件 | 测试名 | Ignored 原因 / 外部依赖 |
|---|---|---|
| `v2/crates/v2-bot/tests/item_scroll.rs:11` | `league_item_scroll` | 依赖外部环境变量 `ITEM_FRAMES`（需提供 `first.png`/`three.png`/`four.png`） |
| `v2/crates/v2-bot/tests/shop_pad_replay.rs:33` | `league_item_scroll` | 同上（`ITEM_FRAMES`） |
| `v2/crates/v2-bot/tests/shop_pad_replay.rs:39` | `delayed_scroll_does_not_repeat_the_direction_or_confirm_3x` | 同上（`ITEM_FRAMES`） |
| `v2/crates/v2-bot/tests/popup_engine.rs:979` | 真实推理冒烟测试 | `#[ignore]`，需手动运行 `--ignored` 并配置模型 + ORT |

## 4. Tiny / Small 验收统计（同批 28 张实机样本对照）

> 以下数据均由 `cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib page_lite -- --nocapture` 与 `--test page_classification_replay -- --nocapture` 实测得出，严格区分分类耗时（`us`）与 OCR+观测耗时（`ms`）。

### 4.1 耗时对照（分类 vs OCR）
| 模型档位 | 基线 `classify_menu` P50 / P95 | 离线 `page_lite::classify_offline` P50 / P95 | 平均 OCR+观测耗时 |
|---|---:|---:|---:|
| **Tiny** | `365 us` / `635 us` | `451 us` / `857 us` | `145–148 ms` |
| **Small** | `402 us` / `792 us` | `333 us` / `1092 us` | `297–316 ms` |

### 4.2 `page_lite` 离线分类逐类统计与混淆矩阵（Tiny 与 Small 完全一致）
矩阵列顺序：`[Hub, Home, Points, Result, ItemList, Difficulty, Protected/Other]`

| 真实类别 | 样本量 | 误判数 | 拒判数 | 混淆矩阵行 |
|---|---:|---:|---:|---|
| `Hub` | 4 | 0 | 0 | `[4, 0, 0, 0, 0, 0, 0]` |
| `Home` | 6 | 0 | 0 | `[0, 6, 0, 0, 0, 0, 0]` |
| `Points` | 1 | 0 | 0 | `[0, 0, 1, 0, 0, 0, 0]` |
| `Result` | 1 | 0 | 0 | `[0, 0, 0, 1, 0, 0, 0]` |
| `ItemList` | 3 | 0 | 0 | `[0, 0, 0, 0, 3, 0, 0]` |
| `Difficulty` | 5 | 0 | 0 | `[0, 0, 0, 0, 0, 5, 0]` |
| `Protected/Other` | 8 | 0 | 0 | `[0, 0, 0, 0, 0, 0, 8]` |

### 4.3 序列首次正确帧（`frame_idx`）
- 全部 13 条调参与验收序列（`tune_*`、`acc_*`）在 Tiny 与 Small 下均于首帧（`Some(0)`）命中预期，0 误判、0 拒判。

## 5. 4× 倍率文字校验与 `比赛历史` 兜底排除（已修复）

1. **4× 倍率文字缺字保护（已修复）**：
   - 在 `v2/crates/v2-bot/src/scenarios/my_league.rs` 的 `ItemAim::step` 中补充 `has_target_multiplier_text(obs, want)`：当画面存在 OCR 词块时，经验加成目标（`4 -> 2x`、`5 -> 3x`、`6 -> 4x`）必须同时见对应倍率文字才允许 `Confirm`，避免仅凭 `row == 6` 或右侧价格误确认。
2. **`比赛历史` 跨页兜底排除（已修复）**：
   - 在 `scenarios/mod.rs::classify_menu` 与 `match_brain.rs::MatchBrain::classify_with_probes` 的 `btn_back >= 1` 联赛兜底中显式排除 `比赛历史`，消除 `weekly/weekly_match_history.png` 被误判为 `LeaguePage` 的风险；核验 `keymatch_cancel_focused.png` 为单按钮「取消」裁切图后，基线 `classify_menu` 在 Tiny 与 Small 下均达到 **28/28** 全命中。

## 6. CI 门禁接入与实机样本补齐约定

1. **已接入 `tools/run_v2_replay_gate.ps1` 的门禁测试**：
   - 除既有的 6 条 `release_replay_*` 之外，现已将 `page_classification_replay` 的全部 4 条测试（`baseline_real_testdata_manifest_tiny_and_small`、`synthetic_4x_scroll_separates_page_focus_and_navigation`、`synthetic_4x_edge_cases_never_confirm_from_price_popup_insufficient_or_stale`、`synthetic_insufficient_points_and_transition_residual_frames`）纳入必跑门禁；任意缺失或跳过均会让门禁失败。
   - `.github/workflows/v2-ci.yml` 的 `push.paths` 与 `pull_request.paths` 已监听 `tools/run_v2_replay_gate.ps1`。
2. **`ITEM_FRAMES` 仓库内落盘回退路径**：
   - `item_scroll.rs` 与 `shop_pad_replay.rs` 现通过 `common::resolve_item_frames_dir` 优先读取 `ITEM_FRAMES` 环境变量，未设置时自动回退至 `tests/EfootballBot.Tests/TestData/replay/item_scroll/`。
3. **待补充的脱敏实机截图清单**（未拿到真实游戏截图前严禁用合成图替代）：
   - 连续 3 帧物品滚动：`tests/EfootballBot.Tests/TestData/replay/item_scroll/{first,three,four}.png`（对应首屏、高亮 3×、高亮 4×，脱敏要求：裁剪或涂黑左下角用户名/队名/账号 ID 与右上角资产余额敏感信息）。
   - `积分不足` 弹窗实机帧：`tests/EfootballBot.Tests/TestData/replay/item_scroll/insufficient_points.png`。
   - 切页残帧实机帧：`tests/EfootballBot.Tests/TestData/replay/item_scroll/transition_residual.png`。
