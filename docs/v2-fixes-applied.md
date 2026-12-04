# eFootball Bot v2 · 我实际改了什么（逐条修复清单）

> 给重构 AI：以下 11 条修复**只存在于本地工作区 `D:/x/efootball-bot-v2`，尚未 commit**。
> 远程 `v2-tauri` HEAD 是 `7fe18ed`，**不含这些改动**。你手上没有这些代码，需要照单重做。
> 每条给出：现象 → 真因 → 具体改法 → 文件位置。改法按实际 diff 写，不是猜测。

---

## 1. release 版 exe 白屏

- **现象**：`cargo build --release` 出的 exe 打开是纯白窗口，无 UI、无报错。
- **真因**：Tauri 2 的 release 必须把前端资源内嵌。没有 `custom-protocol` feature 时，WebView 请求 `tauri://localhost` 拿不到 asset，白屏且控制台无提示。
- **改法**：**不是代码改动**，是构建方式：
  - 直接 `cargo build --release` → 必须显式加 `--features tauri/custom-protocol`；
  - 用 `cargo tauri build` → CLI 自动注入，不用手加。
- **验证**：exe 双击后六页 UI 正常。

---

## 2. 前端所有字段 undefined、按钮点不动

- **现象**：首页/设置/网络页全是 undefined，点「启动」既无反应也无报错。
- **真因**：Tauri 2 命令参数与返回值**默认按 camelCase** 映射，`ui/src/api.ts` 用的是 snake_case，字段名对不上，参数被静默丢弃。
- **改法**：给**每一个** `#[tauri::command]` 加 `rename_all = "snake_case"`：

```rust
#[tauri::command(rename_all = "snake_case")]
pub fn bot_status(host: State<'_, BotHost>) -> BotStatus { ... }
```

- **位置**：`v2/src-tauri/src/bot_host.rs`，约 30 个命令全量加。
- **提醒**：以后新增命令忘了加，立刻复现此 bug。

---

## 3. 安装版视觉全废（缺 dll / models）

- **现象**：装完能开 UI，但 OCR/YOLO 初始化失败，挂机秒退。
- **真因**：① ort 是 load-dynamic，必须能找到 `onnxruntime.dll`；② `bundle.resources` 默认不打包模型。
- **改法**：
  1. `tauri.conf.json` 增 `bundle.resources`：

```json
"resources": {
  "../../src/EfootballBot/models/": "models/",
  "../vendor/onnxruntime.dll": "onnxruntime.dll"
}
```

  2. 把 NuGet `microsoft.ml.onnxruntime/1.31.0/runtimes/win-x64/native/onnxruntime.dll` 复制到 `v2/vendor/`（17MB，新增未跟踪目录）。
  3. 新增 `setup_ort_dylib()`（`bot_host.rs`，`#[cfg(target_os = "windows")]`）：若 `ORT_DYLIB_PATH` 未设，依次找 `exe 旁 / exe\resources\ / cwd / cwd\vendor\` 下的 dll，找到就 `set_var`。在**第一次建 ort 会话之前**调用（`worker_loop_windows` 开头 `let _ = setup_ort_dylib();`）。
- **另外**：`nsis.installMode` 设为 `"currentUser"`，避免 MSI 装进 Program Files 后写不了配置。

---

## 4. 点「启动挂机」窗口变「未响应」

- **现象**：一启动，标题栏变灰，日志页点不动，持续数秒甚至不恢复。
- **真因**：同步命令跑在窗口消息线程。`run_step` 持引擎锁一整拍（取帧+YOLO+OCR+按键，实测常 ≥1 秒），`stop` 还要 join 最多 2 秒；`bot_status` 每次轮询又去抢同一把锁，等于前端每秒把消息线程堵一次。
- **改法**（两处必须同时做）：
  1. 6 个命令改 `async` + 丢阻塞线程池：

```rust
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_start(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.start(&scenario_id)).await
}

async fn run_blocking<T, F>(app: AppHandle, f: F) -> T
where T: Send + 'static, F: FnOnce(&BotHost) -> T + Send + 'static {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        f(host.inner())
    }).await.expect("阻塞任务 panic")
}
```

  涉及：`bot_start / bot_stop / bot_pause / bot_resume / bot_step_once / bot_switch_scenario / net_measure_all`。

  2. 状态改读缓存，`bot_status` 不碰引擎锁。`HostState` 新增字段：
  `matches_done / key_matches / skipped_matches / active_scenario / paused / engine_stopped`。
  worker 每拍**在持锁时**把计数取一份（`counters` 元组），**出锁后**写回 state；`bot_status` 只读 state。
- **位置**：`bot_host.rs`（`HostState`、`status()`、`worker_loop_windows`、`worker_loop_degraded`、命令区）。

---

## 5. 网络页「暂无目标」，已测 160/155

- **现象**：目标列表空；已测数分子大于分母。
- **真因**：① `net_target_list` 只读监控统计，没跑过监控就是空；② 已测数用「测速结果总条数」，把 5 个 GitHub 验证域也算进去了，分母却只数服务器行。
- **改法**：
  1. `net_tested: Arc<Mutex<u32>>` 删掉，换成 `net_last_ms: Arc<Mutex<HashMap<u32, i32>>>`（目标 id → 毫秒，失败 -1）。只放内存不写盘，避免污染 v1 的 `servers.json`。
  2. `measure_all` 结束后把结果灌进 map。
  3. `net_target_list`：`last_ms` 优先取监控实时值，否则取 `measured.get(id)`，都没有才 `-1`；目标表读取失败要 `log("warn", ...)`，不能装作没目标。
  4. `net_status` 的已测数：只 `filter(|t| t.kind != TargetKind::Domain && map.contains_key(&t.id))` 再 count。
- **位置**：`bot_host.rs`（`BotHost` 字段、`measure_all`、`net_target_list`、`net_status_inner`）。
- **附带**：新增单测 `measured_latency_shows_on_target_list_and_counts_servers_only`。

---

## 6. capture_mode 切 WGC 挂机跑不起来

- **现象**：配置是默认 WGC，一启动就在捕获层反复降级/报错。
- **真因**（**注意：不是「没读配置」**，原代码已读）：WGC 必须要目标窗口句柄，但 v2 还没做窗口定位，调用方传的是 `hwnd = 0`；WGC 拿到 0 必然失败，默认配置一启动就掉进降级循环。
- **改法**：WGC + 无句柄时降级为 `auto`（无句柄的 auto 即 DXGI 整屏）：

```rust
let backend = match (self.cfg.capture_mode.as_i32() == 1, hwnd) {
    (true, 0) => "auto",
    (true, _) => "wgc",
    (false, _) => "dxgi",
};
```

- **位置**：`v2/crates/v2-bot/src/engine.rs` `open_capturer`。
- **遗留**：窗口定位做完后，这里应该改回真正传 hwnd。

---

## 7. 安装版读不到安装目录的 data

- **现象**：用户把 v1 的 `config.json` 放进安装目录 `data\`，程序却在别处建空 data。
- **真因**：目录选择只看「存在」，不看「可写」。MSI 装进 Program Files 时 exe 旁 `data\` 不可写，写盘全失败。
- **改法**：新增 `ensure_writable_dir()`（建目录 + 写 `.write-probe` 探针再删）+ `appdata_data_dir()` 兜底；`resolve_data_dir` 末尾改成
  `ensure_writable_dir(chosen).or_else(appdata_data_dir).unwrap_or(chosen)`。
- **位置**：`bot_host.rs` 顶部。
- **验证**：v1 真实 `config.json`（4095 字节）放入安装目录 `data\` 后可正常读取。

---

## 8. 模型目录在安装版/开发版都找不到

- **现象**：安装版启动报找不到 `yolo26n.onnx`。
- **真因**：原来只会取 `data 的父目录\models`，安装布局（`<安装目录>\models`）和开发布局（`v2\target\release` → 仓库根 `src\EfootballBot\models`）都对不上。
- **改法**：新增 `resolve_models_dir(configured, data_dir)`：配置有值直接用；否则按候选顺序找**包含 `yolo/yolo26n.onnx`** 的目录：
  `exe\models` → `exe\resources\models` → `exe\..\..\..\src\EfootballBot\models` → `cwd\models` → `cwd\src\EfootballBot\models` → `cwd\..\src\EfootballBot\models` → `data 父目录\models` → `data\models`。
  全找不到时返回 `exe\models`，让装配阶段报**带完整路径**的缺失错误。
- **位置**：`bot_host.rs`，`worker_loop_windows` 里替换原来的三元表达式。

---

## 9. 测速覆盖层不显示

- **现象**：点测速浮层不出。
- **真因**：① `WebviewUrl::App("/")` 指向目录而非入口文件；② capabilities 只授权了 `main` 窗口，`net-overlay` 创建被拒。
- **改法**：
  1. `main.rs`：`WebviewUrl::App("/".into())` → `WebviewUrl::App("index.html".into())`。
  2. `capabilities/default.json`：`"windows": ["main"]` → `["main", "net-overlay"]`。
- **位置**：`v2/src-tauri/src/main.rs`、`v2/src-tauri/capabilities/default.json`。

---

## 10. Windows 上跑全量测试必红

- **现象**：`cargo test` 在 Windows 上必挂一条。
- **真因**：`open_capturer_on_linux_reports_capture_unavailable` 是 Linux 专属断言；Windows 上 `open_capturer(0)` 会真的打开整屏 DXGI，不会报错。
- **改法**：该用例加 `#[cfg(not(target_os = "windows"))]`（**不是 `#[ignore]`**）。
- **位置**：`v2/crates/v2-bot/tests/popup_engine.rs`。

---

## 11. 新增的两个真机探针（可选保留）

- `v2/crates/v2-bot/examples/brainprobe.rs`：抓帧 → YOLO/OCR → MatchBrain 决策，打印耗时与动作。实机验证视觉链路用。
- `v2/crates/v2-vision/examples/probe.rs`：抓帧 + 检测 + OCR，并把 BGRA 另存供 Python 转 PNG 目视。
- 两者都只在显式 `cargo run --example` 时跑，不影响生产。

---

## 改完的验证口径

```bash
cd D:/x/efootball-bot-v2/v2
cd ui && npm run build && cd ..
cargo clippy --workspace --all-targets -- -D warnings     # 必须 0 警告
export ORT_DYLIB_PATH=D:/x/efootball-bot-v2/v2/vendor/onnxruntime.dll
cargo test --workspace --release
cargo tauri build                                          # 产出 msi + nsis
```

## 改动规模

`git status`：6 个文件修改（bot_host.rs +396/-95 为主），新增 `v2/vendor/`（17MB）与两个 examples。
未提交，未打 tag，未发 Release。
