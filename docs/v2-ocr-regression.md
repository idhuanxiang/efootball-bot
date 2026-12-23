# Rust OCR 离线回归与长时间测试

从仓库根目录打开 Windows PowerShell。基础回放只读取仓库中的六张截图，无需启动游戏，也不会发送按键。

## v3.6.0 主线视觉对照

推送 main 或手动在 main 运行 v2 CI 时，vision-comparison 作业分别构建 v3.5.5 和当前提交的 Release 示例。两个版本使用同一台 Windows 运行器和同一份 ONNX Runtime，按旧、新、新、旧顺序运行。原始 CSV 和 summary.csv 保留 14 天。

本地短测使用 PowerShell 7。为两个源码目录分别构建 ocr_matrix 和 yolo_matrix 示例，保持两个目录可读，示例会从各自编译时的源码路径读取样本和模型。设置 ORT_DYLIB_PATH 后运行以下命令，输出目录须为新目录。

~~~powershell
./tools/compare_vision.ps1 -Baseline ../baseline-355/v2/target/release/examples -Candidate ./v2/target/release/examples -OutputDirectory ./vision-comparison
~~~

Tiny 和 Small 各按四线程 CPU 测试，输出摘要和标签命中必须跨两版完全一致。YOLO 按八线程 CPU 测试，分为两个独立门禁：

- `yolo`：两版引擎使用旧版基线的同一份权重和类别文件，原有逐位检测摘要一致性检查保留。基线模型目录可通过 `-BaselineModels` 指定，默认根据基线示例的构建路径推导。
- `yolo-formal`：当前提交实际部署的权重必须通过独立人工阅读的五张公开 fixture：比赛开始页仅检出右下「下一步」（class 2、置信度 ≥55%、与人工框 IoU ≥0.75），两张比赛负样本和两张非游戏/裁剪诊断图无额外检测。每张图预热后 12 次输出摘要严格一致，跨同模型两轮也须一致；不得要求不同权重的置信度和坐标逐位相同。

每版每档 OCR 192 条记录，YOLO 两组各 120 条记录。缺行、重复行、错误类别、漏检、误检、低置信度、错误位置或同权重输出变化均使作业失败。耗时只作参考，跨机器结果不能直接比较。该五图门禁保留原有场景覆盖，不能证明全部九类精度；正式业务回放及模型专项验收仍独立执行。

## 对照完整识别与增量识别

```powershell
$env:ORT_DYLIB_PATH = (Resolve-Path ./v2/vendor/onnxruntime.dll).Path
cargo build --release --locked --manifest-path v2/Cargo.toml -p v2-vision --example ocr_regression
if ($LASTEXITCODE) { throw 'OCR build failed' }
$exe = './v2/target/release/examples/ocr_regression.exe'
foreach ($tier in 'tiny','small') {
    & $exe $tier 8 > "$tier-full.csv"
    if ($LASTEXITCODE) { throw "$tier full failed" }
    & $exe $tier 8 incremental > "$tier-incremental.csv"
    if ($LASTEXITCODE) { throw "$tier incremental failed" }
}
```

每张图先建立两份无缓存参考结果，再交替改变角落的一个像素。四组各输出 48 行数据。先检查每行的 `identical` 为 true 且 `hits` 等于 `expected`，再按同一模型和截图比较 `total_us` 的中位数与 P95。耗时单位为微秒，`reused` 记录复用量。

参考结果用于发现增量识别偏差。关键词命中只覆盖选定字段。这个场景适合评估菜单基本静止时的收益，无法衡量整场比赛的准确率和速度。

## 菜单重复帧

首次进入增量识别时，连续存放且不超过 1920 × 1080 像素的 BGRA 图像可以保留一份快照。下一帧尺寸和原始像素完全一致时跳过缩放和检测输入比较。原图变化后必须重新验证文字区域。连续切页时，除布局改变外，只有检测输入相同才重新保存整帧。非连续存放或超出预算的帧不保留此快照。完整识别不使用这条路径。

## 动态切页与周活动复核

识别批次按宽度和行数分配给已有工作线程。缓存命中前先核对整批的边界、顺序与原始像素，任一行不符时直接重算整批，避免先复制一部分旧词再丢弃。并行完成后按原顺序合并文字。回归时检查联赛主页切换到空白帧再返回，确保文字不会跨帧残留，返回后重新核对像素。

周活动仅在本帧有主页或介绍页的配套文字、且目标短语疑似残缺时复读该行。Tiny 的单行结果为空或分数低于 0.85 时，可延迟加载 Small 对同一区域再读一次。只有分数达到 0.92 且符合「获得的主要奖励」或「这是一个对阵AI活动」的既有匹配条件才采用。明确的玩家活动、读数冲突或模型不可用时保留原始结果。该逻辑不切换全屏模型，也不对购买或付款按钮做文字推断。


### 完全相同菜单的文字复核复用

周活动弱标签和可选碎片合并在全帧 OCR 之后可能再调用单行识别。普通增量菜单读取已成功保存的紧密 BGRA 快照时，针对该快照只复用成功的单行识别结果（最多 8 行、每行最多 4096 字节文本）。键包含实际裁剪边界和当前 OCR / Small 复核的区分。变化帧、未完成快照或强制读取不使用该结果；空识别、失败的推理和不可用的 Small 会话不缓存。原始像素、匹配阈值以及复核后的判断不变。

短测可运行 `cargo build --release --locked --offline --manifest-path v2/Cargo.toml -p v2-vision --example ocr_postprocess`，然后依次运行 `./v2/target/release/examples/ocr_postprocess.exe tiny cpu 5` 和 `./v2/target/release/examples/ocr_postprocess.exe small cpu 5`。如具备 DirectML 运行库，可把后端改成 `dml:0` 或 `dml:1`；后端不一致时测试退出。每张截图先建立无缓存参考再比较完整文字、坐标和分数，不以延迟作为硬门槛。强制读与重复菜单分别汇总，不将静态标签优化推算为实际挂机整体加速。

## 离线长测

完成上面的编译后运行以下命令。短测可将 86400 换为 360，每次使用新目录。

```powershell
$out = Join-Path $env:TEMP ("ocr-soak-" + (Get-Date -Format yyyyMMdd-HHmmss))
./tools/test_ocr_soak.ps1 -OutputDirectory $out -Seconds 86400
Get-Content (Join-Path $out 'status.txt')
```

回放交替运行 Tiny 和 Small，目标每秒一帧。每六帧切换截图，两个模型各先执行一次完整识别。每帧都与启动时的参考结果比对。

- 从 `status.txt` 确认完成状态，检查 `latency.csv` 末行是否为 complete。
- 从 `resources.csv` 查看句柄数（`handles`）、线程数、CPU 和进程私有内存。脚本以运行满五分钟后的首次采样为基线，私有内存增长超过 512 MiB 时终止。
- 若比对失败，保留 `engine.log` 中的帧号、模型和截图名，再针对对应模型运行上面的对照测试。

资源检查每 30 秒采样一次。预热 5 分钟后，连续 3 次进程 CPU 占整机比例达到 85%，或连续 3 次线程数超过基线 16 个以上，都会停止测试。进程句柄数连续 3 次超过预热基线 128 个也会停止测试，短暂波动恢复后重新计数。超过私有内存上限则立即停止。用 `./tools/test_ocr_resource_guard.ps1` 验证边界与短暂波动。

GitHub Actions 中的 `v2 OCR soak` 工作流在相关脚本改动时跑 10 分钟，每周日北京时间 03:17 计划跑 60 分钟。手动运行可选 10 到 300 分钟。下载运行产物中的状态、延迟、资源记录和引擎日志，保留期为 14 天。24 小时连续验收使用下方的独立运行器，日常开发无需在本机长测。

离线长测不覆盖窗口捕获、手柄输入和真实菜单切换。这些环节需要在游戏中另行验证。

## 场景切换和跨版本对照

`ocr_matrix` 使用 26 张不同的仓库实图。在相同 CPU 后端和相同模型下，先得到每张图的完整识别参考，再预热一轮。只统计推理调用，不把读图、加载模型、校验和 CSV 输出计入单帧耗时。每帧核对完整输出，包含文字、顺序、坐标和得分。出现非预期的关键词缺失、档位回退或增量结果不一致时会失败。

| 模式 | 每轮帧数 | 用途 |
|---|---:|---|
| full | 20 | 每帧强制执行检测与识别 |
| switch | 20 | 增量模式依次切换难度、登录、付款提示、比赛和结算等页面 |
| focus | 7 | 联赛主页在七个不同焦点之间切换 |
| static | 1 | 同一张联赛主页反复提交给 OCR，单测引擎缓存 |

Tiny 与 Small 都必须完整命中 `postmatch_popup_2.png` 的「比赛回放」。Tiny 只在标题区域把同一行、距离足够近、置信度均不低于 0.95 的「比赛」和「回放」合并，保留两框外接范围和较低的置信度。不得根据单个词补齐标题。与 v2.4.3 跨版本比较时，这一帧 Tiny 输出摘要会变化，应单独核对，其他变化仍需排查。每张图中的选定字段不能代表任意分辨率或所有按钮的准确率。

Tiny 的大图预处理复用现有识别线程池分段缩放。Small、小图和无线程池时走串行路径，检测尺寸、识别批次和推理线程配置保持不变。比较动态画面时分别看 `pre_us` 和 `total_us`，静止画面单独报告。增量缓存只存放得下的完整批次，像素缓存预算仍为 2 MiB。

```powershell
$env:ORT_DYLIB_PATH = (Resolve-Path ./v2/vendor/onnxruntime.dll).Path
cargo build --locked --release --manifest-path v2/Cargo.toml -p v2-vision --example ocr_matrix
if ($LASTEXITCODE) { throw 'OCR matrix build failed' }
$matrix = './v2/target/release/examples/ocr_matrix.exe'
foreach ($tier in 'tiny','small') {
    & $matrix $tier 3 all
    if ($LASTEXITCODE) { throw "$tier matrix failed" }
}
```

### 短暂离开菜单后返回

使用上面的 Release 示例运行 `& $matrix tiny 4 return` 和 `& $matrix small 4 return`。联赛焦点切换和周活动难度页各按 A → B → A 顺序回放。每组三行中只取第三行计算返回帧耗时。预热时改变一个像素的透明通道，并检查强制复核，两者均应重新执行检测。计时轮检查返回帧的文字、坐标和分数与全量结果一致，同时验证命中缓存。

只保留一份紧密排列、不超过 1080p 像素数的菜单快照。中间允许一次同尺寸菜单检测变化，返回时逐字节比较整帧。第二次连续变化、强制读取、尺寸变化和推理失败会使旧快照失效。动态切页、焦点移动、静止页面和全量识别仍用 `all` 单独比较。返回帧结果不能推算整场挂机的加速比例。

### 跨版本对照

对照旧版本时，在两个独立源码目录使用相同的 `ocr_matrix.rs` 分别编译，保持工具链、模型、截图与运行时一致。若旧版本没有这个示例，只需在旧源码的 `v2/crates/v2-vision/examples/` 下添加同一份基准源码。保留两个源码目录，因为程序根据编译时路径读取资源。仅运行自己信任的本机程序。

```powershell
$baseline = '../baseline/v2/target/release/examples/ocr_matrix.exe'
$out = Join-Path $env:TEMP ("ocr-matrix-" + (Get-Date -Format yyyyMMdd-HHmmss))
python tools/compare_ocr_matrix.py $baseline $matrix $out --rounds 4 --passes 4
if ($LASTEXITCODE) { throw 'Cross-version regression' }
Import-Csv (Join-Path $out 'summary.csv') | Format-Table
```

只测动态切页时，在对比命令末尾加 `--mode switch`。每遍仍需覆盖 20 张不同画面，两个版本均须命中全部指定字段且输出摘要一致。其他可选值为 `full`、`focus` 和 `static`，默认 `all`。单项对比仅用于定位性能问题，发布前仍运行完整回归。

每轮交换两份程序的先后顺序。检查结果摘要、命中数和样本集合，相同输入的识别变化会停止对比，保留原始记录供定位。摘要仅用于发现变化，不能替代人工标注。性能结果按平均值、中位数及 P95 分别汇总，不以单次机器耗时作为 CI 失败条件。以上测试均不启动游戏或操作手柄。

## 动态画面对照实验

在仓库根目录使用上面编译的 Release 示例。可在模式后依次指定检测长边上限、CPU 线程数和独立模型根目录。上限 0 沿用默认值，线程数为 1 到 8。实验参数不写入应用设置。

```powershell
./v2/target/release/examples/ocr_matrix.exe small 2 switch 0 8
./v2/target/release/examples/ocr_matrix.exe small 2 switch 704 8
./v2/target/release/examples/ocr_matrix.exe small 2 switch 0 8 ../all247-models
```

最后一条需要准备独立模型目录，量化模型位于其下的 `v6/int8`。检查标准错误中的 `int8=true` 确认量化生效。每项单独检查退出码和失败字段，漏读的配置不可仅凭平均耗时采用。

应用仅在比赛中心能由另外两个标题确定唯一缺失卡片时尝试单卡复核，检测长边上限为 704。标题冲突或置信度不足时沿用原范围复核。静止积分页复用需要页面和探针一致，画面变化会提前唤醒识别，静止时仍定期重读。物品定位失败仅在开启 `learning.collect_suspicious` 时走已有的本地可疑样本采集流程，受节流和每日配额限制。

## 联赛焦点移动回归

在上面的跨版本命令中使用 `--mode focus --rounds 2 --passes 12`，让两版交替处理七张联赛焦点截图。核对输出摘要、指定文字、平均值和 P95，同时查看 `reused / lines`。再分别运行整屏、切页和静态菜单。焦点回放只计视觉识别时间，不能据此估算手柄输入到页面响应的总耗时。

Tiny 与每个识别会话使用两线程的常规 Small FP32 模型支持增量菜单逐行复用。只有画面尺寸、文字框坐标、填充宽度和裁剪像素完全一致时才复用。至少四分之一的文字行命中上一份缓存且仍有未命中行时，才检查更早一份缓存中的相同行。两份缓存各最多保存 128 行、2 MiB 裁剪像素。画面无足够重合时不查询更早缓存。

首个混合帧及之后每 64 个混合帧使用完整批次校验，按原顺序比较文字、位置及置信度。校验帧返回完整结果，出现差异或增量推理错误时，本次会话退回原批次。强制读取、操作复核、Small INT8 和其他未经验证的 Small 批次配置不使用逐行合并。该优化针对普通菜单焦点切换，不减少全画面检测模型的工作量。

Windows 自动线程预算受进程允许运行的逻辑处理器数量限制。此检查不会绑定处理器，也不会随游戏实时 CPU 占用改变。诊断时核对启动日志中的实际线程数。

## v3.1.0 导航诊断回归

使用本机反馈包生成新的脱敏文件。示例中的文件名需替换为实际路径。

~~~powershell
python -B tools/triage_v2_feedback.py diag.zip --save-case navigation.json
python -B tools/triage_v2_feedback.py navigation.json --check-case
python -B -m unittest discover -s tools -p test_triage_v2_feedback.py
~~~

工具按 navigation_summary 选择连续的任务记录。旧包缺少该字段时沿用时间过滤。没有有效决策或诊断无法复现时，导出失败。已有目标文件不会被覆盖。

样本使用相对时间、页面与焦点代号和有限的动作类别，不复制截图、原始 OCR 文本或账号。回归检查异常信号及最近 8 次导航结果，不启动游戏或发送按键。通过只代表诊断结果可复现，仍需用标注截图验证视觉识别。

## 单进程连续验收

在 GitHub Actions 的 v2 OCR soak 中选择 main 分支，手动勾选 continuous。此模式优先于 endurance 和 minutes。它只在带有 ocr-soak-isolated 标签的独立 Windows x64 自托管运行器上运行，需提前安装 Rust stable、MSVC 构建工具及 PowerShell 7。使用一次性隔离环境，限制运行器组只执行受信任的 main 工作流，避免共享开发机、凭证和持久缓存。没有可用运行器时任务会排队。

下载 ocr-continuous 产物，核对同一进程的 status.txt、latency.csv 的 complete 行和 resources.csv。只有资源检查通过、运行满 86400 秒且工作流成功才算通过。这是离线 OCR 验收，不代表真实游戏连续挂机结果。

## 云端资源检查

v2 OCR soak 在运行前验证真实回放画面的提前唤醒和高负载下的复核策略。主分支相关路径变更触发 10 分钟离线检查，每周运行 60 分钟，手动运行可指定 10 至 300 分钟。离线结果不能证明实机连续挂机 24 小时稳定。

## v3.1.3 复核与分段验收

运行 `./tools/run_v2_replay_gate.ps1` 会检查奖励、设置、弹窗与暂停菜单。奖励回放会对两张真实主页截图分别执行 Tiny、Small，验证首次命中不会提前返回，二次识别即使画面像素相同也会走金额行复核。全帧检测与单行复核都无法消除固定画面中两次相同的误识别，需要持续补充实机样本。

将已导出的脱敏样本放到独立目录后，运行 `python -B tools/triage_v2_feedback.py ./cases --check-suite`。空目录和任一结果不符均返回非零退出码。连续三次当前帧空 OCR，或同一页面连续三次同向移动后仍无焦点读数，都会生成诊断提示。检查真实轨迹后再更新样本预期。

在 GitHub Actions 的 v2 OCR soak 手动勾选 endurance，或在触发该工作流的 main 推送末次提交中加入 `[soak-24h]`，会分配六个独立的 240 分钟任务，最多同时运行两个。每个任务独立记录内存基线、耗时与完成状态，检查六份报告才可判定累计 24 小时结果。每段预热后，若十个连续采样间隔内私有内存持续上涨、历时至少五分钟且增量超过 128 MiB，测试失败。保留原有的 512 MiB 增长限制。分段测试无法验证单进程跨越四小时后的内存趋势。
