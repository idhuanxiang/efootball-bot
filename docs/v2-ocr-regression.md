# Rust OCR 离线回归与长时间测试

从仓库根目录打开 Windows PowerShell。基础回放只读取仓库中的六张截图，无需启动游戏，也不会发送按键。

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

## 离线长测

完成上面的编译后运行以下命令。短测可将 86400 换为 360，每次使用新目录。

```powershell
$out = Join-Path $env:TEMP ("ocr-soak-" + (Get-Date -Format yyyyMMdd-HHmmss))
./tools/test_ocr_soak.ps1 -OutputDirectory $out -Seconds 86400
Get-Content (Join-Path $out 'status.txt')
```

回放交替运行 Tiny 和 Small，目标每秒一帧。每六帧切换截图，两个模型各先执行一次完整识别。每帧都与启动时的参考结果比对。

- 从 `status.txt` 确认完成状态，检查 `latency.csv` 末行是否为 complete。
- 从 `resources.csv` 查看线程数、CPU 和进程私有内存。脚本以运行满五分钟后的首次采样为基线，私有内存增长超过 512 MiB 时终止。
- 若比对失败，保留 `engine.log` 中的帧号、模型和截图名，再针对对应模型运行上面的对照测试。

资源检查每 30 秒采样一次。预热 5 分钟后，连续 3 次进程 CPU 占整机比例达到 85%，或连续 3 次线程数超过基线 16 个以上，都会停止测试。超过私有内存上限则立即停止。用 `./tools/test_ocr_resource_guard.ps1` 验证边界与短暂波动。

GitHub Actions 中的 `v2 OCR soak` 工作流在相关脚本改动时跑 10 分钟，每周日北京时间 03:17 计划跑 60 分钟。手动运行可选 10 到 300 分钟。下载运行产物中的状态、延迟、资源记录和引擎日志，保留期为 14 天。24 小时连续验收仍用上面的本机命令。

离线长测不覆盖窗口捕获、手柄输入和真实菜单切换。这些环节需要在游戏中另行验证。

## 场景切换和跨版本对照

`ocr_matrix` 使用 26 张不同的仓库实图。在相同 CPU 后端和相同模型下，先得到每张图的完整识别参考，再预热一轮。只统计推理调用，不把读图、加载模型、校验和 CSV 输出计入单帧耗时。每帧核对完整输出，包含文字、顺序、坐标和得分。出现非预期的关键词缺失、档位回退或增量结果不一致时会失败。

| 模式 | 每轮帧数 | 用途 |
|---|---:|---|
| full | 20 | 每帧强制执行检测与识别 |
| switch | 20 | 增量模式依次切换难度、登录、付款提示、比赛和结算等页面 |
| focus | 7 | 联赛主页在七个不同焦点之间切换 |
| static | 1 | 同一张联赛主页反复提交给 OCR，单测引擎缓存 |

`postmatch_popup_2.png` 中 Tiny 可能把「比赛回放」拆成连续的「比赛」和「回放」。精确命中数仍记作缺失。只允许这一已知分词差异，缺少任一半、次序颠倒、与本轮完整识别不一致均失败。游戏端另有结算回放测试。每张图中的选定字段不能代表任意分辨率或所有按钮的准确率。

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

对照旧版本时，在两个独立源码目录使用相同的 `ocr_matrix.rs` 分别编译，保持工具链、模型、截图与运行时一致。若旧版本没有这个示例，只需在旧源码的 `v2/crates/v2-vision/examples/` 下添加同一份基准源码。保留两个源码目录，因为程序根据编译时路径读取资源。仅运行自己信任的本机程序。

```powershell
$baseline = '../baseline/v2/target/release/examples/ocr_matrix.exe'
$out = Join-Path $env:TEMP ("ocr-matrix-" + (Get-Date -Format yyyyMMdd-HHmmss))
python tools/compare_ocr_matrix.py $baseline $matrix $out --rounds 4 --passes 4
if ($LASTEXITCODE) { throw 'Cross-version regression' }
Import-Csv (Join-Path $out 'summary.csv') | Format-Table
```

每轮交换两份程序的先后顺序。检查结果摘要、命中数和样本集合，相同输入的识别变化会停止对比，保留原始记录供定位。摘要仅用于发现变化，不能替代人工标注。性能结果按平均值、中位数及 P95 分别汇总，不以单次机器耗时作为 CI 失败条件。以上测试均不启动游戏或操作手柄。
