# v2-vision 离线样本推理对照单

> 当前共享库已重命名为 vision-core，以下旧名称仅为历史测试记录。

Rust 管线（`v2-vision` → `vision-svc`）vs C# 单测期望的逐项对照。
测试：`v2/crates/v2-vision/tests/offline_samples.rs`（`cargo test -p v2-vision --release`）。

## 样本

- TestData：`tests/EfootballBot.Tests/TestData/` 全量 **173 张**（png/jpg），YOLO + OCR 全跑。
- val 集：`training/dataset/images/val/` 全量 **63 张**，YOLO 全跑；框对照以
  `training/dataset/labels/val/` 的 YOLO 标签为真值（IoU 阈值 0.5）。
- 任务书说的 169 张与实际不符：TestData 实际 173 张（含 `weekly/` 47 张、
  `stud/` 34 张、`intlboot/` 12 张、`swap/` 15 张、`cnmatch/` 8 张等）。

## 结果（2026-12-04 第二轮，--release）

- C# 期望断言：**19/19 一致**。
- val IoU 对照：GT 框 **103/103 匹配**（IoU ≥ 0.5），0 漏检，多余预测 9 个。
- 总耗时约 11 分钟（本 VM 1.5 核共享 CPU；引擎加载 1.3s）。

| # | 期望（来源） | 结果 |
|---|---|---|
| 1 | val/225603_680：item_row≥2、btn_back≥1、coin_bar≥1（YoloRealImageValTests） | 一致：item_row=4，btn_back=1，coin_bar=1（0.91~0.96） |
| 2 | val/224710_125：main_menu≥1、player_card≥1（同上） | 一致：main_menu=1，player_card=3（0.89~0.92） |
| 3 | val/231402_084：总数 ≤2（同上） | 一致：0 框 |
| 4 | val/233412_804：btn_confirm≥1（MyLeagueRealFrameTests，HasConfirm 前置） | 一致：btn_confirm=1（0.96） |
| 5 | inmatch_user_1：左上读出比分板时钟（InMatchRealFrameTests） | 一致：`0:31` @（0.239, 0.067），另有 `AME` / `GS` |
| 6 | weekly_hub：锦标赛在左、活动在右（磁贴偏移 1）且含「参加锦标赛形制的活动。」 | 一致 |
| 7 | weekly_reward_done：含「获得的主要奖励」 | 一致 |
| 8 | weekly_home_titani_done：含「获得的主要奖励」 | 一致 |
| 9 | weekly_event_home：不含「获得的主要奖励」（进行中） | 一致（另含「离获得主要奖励还差3,000点积分」） |
| 10 | weekly_intro_vsai_body：含「对阵AI」 | 一致（经长行重读修掉，见下） |
| 11 | weekly_event_intro：含进入按钮 | 一致（读出「进入详情」） |
| 12 | weekly_advice_panel：含「建议」 | 一致 |
| 13 | weekly_events_list / weekly_events_list_1029：含「活动」 | 一致 |
| 14 | match_start_page：含球场词 + 推进词 | 一致（「球场」「下一步」） |
| 15 | fulltime_user_1：含「全场」 | 一致（另有 `2-2`、`球员评价`） |
| 16 | swap/sort_arrow_up.png：检出 sort_arrow_up | 一致（0.76） |
| 17 | swap/sort_arrow_down.png：检出 sort_arrow_down | 一致（0.56） |
| 18 | weekly_match_history：OCR 含「比赛历史」 | 一致；YOLO 见下（不做断言） |

## 首轮 4 项不一致的定位与处理

首轮 15/19，4 项不一致全部定位，无一放过；其中 1 项是真管线差异，已修掉。

### 1. `weekly_intro_vsai_body`：「对阵AI」读成「对阵A」——真差异，已修

- 原因（预处理/后处理）：vision-svc 的 `OcrEngine` 把每行 rec 输入宽压到 320
  （`rec_preprocess(img, b, 48, 320)`）。该行 508×25px，按高 48 缩放后应为 975 宽，
  被压到 320（3 倍），`AI` 的 `I`（1~2px 竖画）淹没在 rec 下采样里。
  探针验证：同一行框 `max_w=320` → `对阵A`，`max_w=960` → `对阵AI`。
- 修法（v2-vision 层，未动 vision-svc）：`Vision::recognize` 增加保守长行重读——
  行按高 48 缩放后宽 > 320 时，用同一 rec 模型、同一 EP 的独立会话以宽 1024 重认，
  只在读出**更多字**时替换原文（与 C# `LineReread` 同一条“只做加法”规则），
  坐标不变。重读会话建不出时自动关闭，只出 base 结果。
- 副作用：全量 173 张图的长行 OCR 普遍变完整（如 advice 面板整句、
  hub 的英文描述句），无一处已通过的断言回退。

### 2. `weekly_match_history`：YOLO `btn_confirm` 0.87，C# 注释称最高 0.299——注释过期

- Rust：底栏 B 返回蓝框 `btn_confirm 0.870 @(0.039,0.899,0.185,0.057)`，`item_row=0`。
- 定位：不是预处理差异。C# `YoloDetector` 的 letterbox（`Math.Round`、整数 pad、
  双线性 `(x+0.5)*inv-0.5`）与 Rust `preproc::letterbox_rgb` 逐行同口径；
  Python onnxruntime + 同款 letterbox 独立交叉验证：`btn_confirm 0.855`，
  同框（分数差 0.015 为 float/double 双线性数值噪声），`titani_done` 的
  `btn_back 0.945` 也与 Rust 的 0.942 一致。
- 结论：注释（“v8.0.13 重训后实测最高 0.299，检出 item_row 0.72”）来自
  2026-11-29 的初始导入，早于 2026-12-03 换上的 20261203 版 9 类模型
  （`0cba7cc`），已过期。现模型的真实行为就是底栏蓝框 ≈ 0.87。
  C# 断言本身（`Classify == MatchHistory`，靠 OCR「比赛历史」标题）不受影响，
  Rust 的 OCR 也读出「比赛历史」，故测试断言 OCR、YOLO 只记录。

### 3. `fulltime_user_1`：期望写错了

- 我初版按 `RecogWalkHardeningTests` 的合成用例断言「比赛结束」，但那张实机帧的
  终场标题是「全场」。C# `MatchBrain.Classify` 的 FullTime 规则正是顶部「全场」
  （`比赛结束/终场` 是另一写法，y<0.45）。已按 C# 规则改为断言「全场」。

### 4. `weekly_event_intro`：期望张冠李戴

- C# 注释「这是一个对阵AI活动…」指的是 `weekly_intro_vsai_body.png`，不是这张。
  这张是巡回活动介绍页（无「对阵AI」句），改为断言进入按钮「进入」（读出「进入详情」）。

## val IoU 多余预测（9 个，非漏检）

GT 标签是稀疏标注（只标目标类），多出的都是标签外的真实 UI 元素：

- 底栏按钮 3 个：`225050_708 btn_confirm 0.84`、`new_sus_222147_668 btn_back 0.91`、
  `s20261127_HasConfirm_212842_805 btn_back 0.35`（均在 y≈0.91 的底栏，x≈0.03）；
- `player_card` 4 个：match_hub 帧背景里的球员卡（0.85~0.92）；
- `s20261128_LeaguePage_032034_389 main_menu 0.73`（顶部通栏）；
- `new_sus_212254_720 item_row 0.29`（低于 `MatchBrain.MinScore` 0.45，生产分类已过滤）。

## 残留（未修，原因）

- 同字数误读：重读只接受“更长文本”，等长误读不动。如
  `weekly_events_list.png` 的 `Titani cdel calcio`（`del`→`cdel`）、
  `weekly_events_list_1029.png` 的 `ItDortmundChampionship`。要修需放宽接受规则，
  有把读对的行改坏的风险，留待后续 A/B 再定。
- C# 分类断言（`MatchScreen` / `WkScreen`）属于 v2-bot 的 Brain 层，不在本 crate
  对照；这里只对照视觉层输出（框 + OCR 词）。

## 运行要求（Linux）

ORT 1.31.0 Linux 动态库（ort 2.0.0-rc.15 配 `api-31`）：测试先读
`ORT_DYLIB_PATH`，否则找 `~/.cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so`
（NuGet `Microsoft.ML.OnnxRuntime 1.31.0` 的 `runtimes/linux-x64/native/`）。
找不到时测试直接失败并说明获取方式。Windows 上走 `onnxruntime.dll`（与
vision-svc 主程序同口径）。

## Linux 上无法验证的项

- DXGI / WGC 捕获：`DxgiCapturer` / `WgcCapturer` 只在 Windows 编译；
  Linux 上 `open_capturer` 返回 `Unsupported`（有单测锁定），本对照全部走图片文件。
- DirectML：`resolve_ep("dml")` 在 Linux 上落到 CPU（有单测锁定）；
  Windows 上的 DML 会话建立与回落只做了交叉编译检查，未实机跑过。
- Windows 交叉检查：`cargo clippy --target x86_64-pc-windows-gnu -p v2-vision --all-targets`
  0 警告；vision-svc `--lib --bins` 同目标编译通过。
