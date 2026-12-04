# eFootball Bot v2 · 详细证据报告（日志 / 报错原文）

> 配套文件：`docs/evidence/` 下为**原始日志**，未经编辑。
> 采集时间 2026-12-04 09:50，环境见 `evidence/00-env.txt`。
> 本文所有报错均为原文粘贴，分析标注了「推断」的都是从原文推出来的。

---

## 证据 A（最关键）：onnxruntime 版本冲突，不是「缺 dll」

**我之前说「无 dylib 时测试 panic」是错的。** 真实报错是加载到了**错版本**：

```
---- load_vision_with_corrupt_model_reports_vision_missing stdout ----

thread 'load_vision_with_corrupt_model_reports_vision_missing' (4312) panicked at
C:/Users/20603/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ort-2.0.0-rc.15/src/lib.rs:236:58:
Failed to load ONNX Runtime dylib: ort 2.0.0-rc.15 is not compatible with the
ONNX Runtime binary found at `onnxruntime.dll`; expected version >= '1.31.x', but got '1.17.1'
```

**为什么是 1.17.1**：系统目录里就有一个旧版，DLL 搜索顺序会先命中它。

| 位置 | FileVersion | 大小 | 来源 |
|---|---|---|---|
| `C:/Windows/System32/onnxruntime.dll` | `1.17.260914-0959.1.os-germanium.2f9444f` | 10,675,504 | Microsoft，系统自带（日期 Nov 20） |
| `v2\vendor\onnxruntime.dll` | `1.31.0.20261008.6.402979a` | 17,253,176 | NuGet `microsoft.ml.onnxruntime/1.31.0` |

**结论（比「补 dll」更严格）**：
1. 光把 1.31 的 dll 放到 exe 同级**不保证生效** —— System32 里的 1.17 可能抢先，程序就会在启动瞬间炸在这条断言上。
2. 必须在**第一次建 ort 会话之前**显式 `set_var("ORT_DYLIB_PATH", 新 dll 绝对路径)`，不能依赖 DLL 搜索顺序。
3. 这就是 `setup_ort_dylib()` 放在 `worker_loop_windows` 最开头的原因，不是可选的容错。

**给重构方的验收点**：设 `ORT_DYLIB_PATH` 前打印一行「实际加载路径 + 版本」，比事后炸断言好排查一百倍。

---

## 证据 B：Windows 上跑全量测试必红

```
---- open_capturer_on_linux_reports_capture_unavailable stdout ----

thread 'open_capturer_on_linux_reports_capture_unavailable' (27824) panicked at
crates\v2-bot\tests\popup_engine.rs:523:18:
Linux 上应返回 CaptureUnavailable，实际却打开了捕获器
```

```
test result: FAILED. 25 passed; 2 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.50s
error: test failed, to rerun pass `-p v2-bot --test popup_engine`
```

**分析**：用例断言「Linux 上 open_capturer(0) 必须失败」，但 Windows 上 `open_capturer(0)` 会真的打开整屏 DXGI，于是断言翻车。**修法**：`#[cfg(not(target_os = "windows"))]`，不是改断言、也不是 `#[ignore]`。

---

## 证据 C：clippy `-D warnings` 拦下 2 处（我自己引入的）

```
error: redundant closure
  --> src-tauri\src\bot_host.rs:82:18
   |
82 |         .or_else(|| appdata_data_dir())
   |                  ^^^^^^^^^^^^^^^^^^^^^ help: replace the closure with the function itself: `appdata_data_dir`

error: matching on `Some` with `ok()` is redundant
   --> src-tauri\src\bot_host.rs:132:5
    |
132 |     if let Some(cwd) = std::env::current_dir().ok() {
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    = help: consider matching on `Ok(cwd)` and removing the call to `ok` instead
132 -     if let Some(cwd) = std::env::current_dir().ok() {
132 +     if let Ok(cwd) = std::env::current_dir() {

error: could not compile `efootball-bot` (bin "efootball-bot") due to 2 previous errors
```

**分析**：两处都是写 `resolve_data_dir` / `resolve_models_dir` 时引入的。`clippy 1.100` 的 `redundant_closure` 与 `match_result_ok` 都已进 `-D warnings` 默认集。
**价值**：说明这条门是硬的 —— 新写的路径解析代码很容易踩，提交前必须本地跑一遍。
修完的干净输出（`clippy3.log`）：

```
    Checking efootball-bot v2.0.0 (D:/x/efootball-bot-v2/v2/src-tauri)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.83s
```

---

## 证据 D：链接器警告 —— MinGW 多 manifest 合并失败

`cargo build --release` 与 `tauri build` 每次都会打这条：

```
warning: linker stderr: ...mingw64/bin/../lib/gcc/x86_64-w64-mingw32/16.2.0/
../../../../x86_64-w64-mingw32/bin/ld.exe: .rsrc merge failure:
multiple non-default manifests
  |
  = note: `#[warn(linker_messages)]` on by default

warning: `efootball-bot` (bin "efootball-bot") generated 1 warning
    Finished `release` profile [optimized] target(s) in 33.22s
```

**分析（推断）**：用 MinGW ld 链接，exe 的 `.rsrc` 段里同时有 Tauri 自带的 manifest 与工具链默认 manifest，`ld` 合并失败但只降级为 warning，产物照出。
**潜在影响**：manifest 决定 DPI 感知与 Windows 版本声明。若最终 exe 里丢了 Tauri 那份，可能出现高 DPI 下界面模糊、或者 `SetProcessDpiAwareness` 行为异常 —— 这与我列的「多显示器/DPI 未验证」是同一个风险点。
**建议**：改用 `x86_64-pc-windows-msvc` 工具链打包，或在 `build.rs` 里去掉冲突 manifest 后重验 `.rsrc`。

---

## 证据 E：打包实况与体积（更正我之前的数字）

```
   Compiling efootball-bot v2.0.0
    Finished `release` profile [optimized] target(s) in 1m 06s
       Built application at: D:/x/efootball-bot-v2/v2/target/release/efootball-bot.exe
        Info Patching ...efootball-bot.exe with bundle type information: msi
     Running candle for "...\wix\x64\main.wxs"
     Running light to produce ...\bundle\msi\eFootball Bot_2.0.0_x64_en-US.msi
        Info Patching ...efootball-bot.exe with bundle type information: nsis
     Running makensis to produce ...\bundle\nsis\eFootball Bot_2.0.0_x64-setup.exe
    Finished 2 bundles at:
        ...msi\eFootball Bot_2.0.0_x64_en-US.msi (43.70 MiB)
        ...nsis\eFootball Bot_2.0.0_x64-setup.exe (38.84 MiB)
```

| 对象 | 实测 |
|---|---|
| msi | 45,821,952 B = 43.70 MiB |
| nsis | 40,721,845 B = 38.84 MiB |
| 安装后目录 | 77 MB |

**更正**：我先前说「安装包约 115MB」是错的 —— 那是早期「侧车 + 模型重复打包」方案的 zip 体积。当前单文件内嵌方案实际是 44/39MB，已装目录 77MB。**「包体未瘦身」这条的严重性要下调**，但仍可优化（模型占大头）。

---

## 证据 F：运行期日志不落盘（新发现，未修）

代码证据（`bot_host.rs`）：

```rust
fn log(&self, level: &str, message: impl Into<String>) {
    lock(&self.state).push_log(level, message);
}
```

`push_log` 只往内存环形缓冲写，`logs(limit)` 也是从内存读。**全仓库没有把日志写文件的路径。**

**后果**：用户报「挂机跑着跑着停了」，除了当场截图日志页，事后拿不到任何东西；进程一退，证据全没。这也是这份报告只能给到「构建期/测试期」原文、给不出「运行期」原文的原因。
**建议（未做）**：加一个 `data\logs\v2-YYYYMMDD.log` 的追加写入，带大小上限与轮转；`last_error` 旁路同时落一条。优先级我认为高于包体瘦身。

---

## 附：原始日志清单

| 文件 | 内容 |
|---|---|
| `evidence/00-env.txt` | 环境、dll 版本对照、体积 |
| `evidence/01-clippy-errors.log` | clippy 2 处 error 全量输出 |
| `evidence/02-test-failures.log` | 测试 2 条 FAILED 全量输出（含 ort 版本报错） |
| `evidence/03-test-pass.log` | 修复后全量通过（各 crate test result 汇总） |
| `evidence/04-tauri-build.log` | tauri build 全量输出（含 linker 警告、双包体积） |
| `evidence/05-cargo-build.log` | 单 exe release 构建输出 |
