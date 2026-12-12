# Rust OCR 离线回归与长时间测试

从仓库根目录打开 Windows PowerShell。回放只读取仓库中的六张截图，无需启动游戏，也不会发送按键。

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

离线长测不覆盖窗口捕获、手柄输入和真实菜单切换。这些环节需要在游戏中另行验证。
