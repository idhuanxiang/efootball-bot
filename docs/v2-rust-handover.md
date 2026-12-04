# eFootball Bot v2（Rust + Tauri 重构版）交接文档

> 读者：接手继续重构 / 完善 Rust 版的 AI。
> 代码：`D:/x/efootball-bot-v2`（git worktree，分支 `v2-tauri`）。
> 基线：远程 HEAD `7fe18ed`，**下列已修项均未 commit**，你从远程拉不到。
> 姊妹文档：`v2-status-summary.md`（一页汇总）、`v2-fixes-applied.md`（改法详解）、
> `v2-evidence-report.md` + `docs/evidence/`（日志原文）。本文是三者的合并版。

---

## 0. 先明确你在改什么

**v2 是 C# 版（v1）的 Rust 重写**，不是新项目：

| 层 | v1（只读基线） | v2（你的战场） |
|---|---|---|
| 语言 | C# / WPF | Rust + Tauri 2 + React 19 |
| 位置 | `src/EfootballBot/` | `v2/` |
| 视觉 | onnxruntime + PP-OCR + YOLO | 同模型，`v2/crates/v2-vision` |
| 输入 | 键鼠模拟 | `v2/crates/v2-input`，PadSharedV1 104B seqlock |
| 大脑 | MatchBrain | `v2/crates/v2-bot` |

**铁律（违反即返工）**：
1. 只在 `v2-tauri` 分支工作，**绝不改 `src/EfootballBot/`**。
2. 与 `data/config.json`、`data/daily-stats.json` **100% 兼容**（读出能跑、写回 v1 能读）。
3. 复用现有 onnx 模型与 PadSharedV1 ABI，不另起一套。
4. `cargo clippy -- -D warnings` 必须 0 警告；前端 `tsc --noEmit` 必须 0 错。
5. **用户没说「发」之前，不打 tag、不建 Release。**

**明确不做的 10 项**（原任务书列的，不要擅自加回）：像素级探针、OCR 繁简归一、`wait` 字段扩展、TitleScreen 宽限、`set_config` 热更新等。

---

## 一、已修 11 条（你要照做，否则同样的坑会重踩）

### A1. release exe 白屏 —— 构建方式问题，不是代码

- 现象：`cargo build --release` 的 exe 打开纯白，无报错。
- 真因：未内嵌前端资源，WebView 请求 `tauri://localhost` 拿不到 asset。
- 做法：`cargo build --release` 必须加 `--features tauri/custom-protocol`；`cargo tauri build` 自动注入。
- 验收：exe 双击出六页 UI。

### A2. 前端字段全 undefined、按钮无反应

- 真因：Tauri 2 命令参数/返回值**默认 camelCase**，而 `ui/src/api.ts` 用 snake_case。
- 做法：**每个** `#[tauri::command]` 加 `rename_all = "snake_case"`（`bot_host.rs` 约 30 个）。
- 验收：首页/设置/网络页字段有值，点启动有反馈。
- 提醒：新增命令漏写立刻复现。

### A3. 安装版视觉全废（dll / models）

- 真因两层：① `bundle.resources` 默认不打模型；② **系统 `C:/Windows/System32/onnxruntime.dll` 是 1.17.1，会被优先加载，而 ort 2.0.0-rc.15 要求 ≥1.31.x**（日志原文见证据 A）。
- 做法：
  1. `tauri.conf.json` 增 `bundle.resources`：`../../src/EfootballBot/models/` → `models/`，`../vendor/onnxruntime.dll` → `onnxruntime.dll`。
  2. 1.31 版 dll 放 `v2/vendor/`（17.2MB，来自 NuGet `microsoft.ml.onnxruntime/1.31.0`）。
  3. 新增 `setup_ort_dylib()`，在**第一次建 ort 会话之前**调用：环境变量已设就尊重，否则依次找 `exe\ / exe\resources\ / cwd\ / cwd\vendor\`，找到即 `set_var("ORT_DYLIB_PATH", abs_path)`。
  4. NSIS `installMode: currentUser`，避免装 Program Files 写不了配置。
- 验收：安装目录同时有 `onnxruntime.dll` 与 `models/{v5,v6,yolo}`，实机推理正常。
- 强化建议：加载前打一行「实际 dll 路径 + 版本」，比事后炸断言好查。

### A4. 点「启动挂机」窗口「未响应」

- 真因：同步命令跑在窗口消息线程；`run_step` 持引擎锁一整拍（≥1 秒），`stop` 还要 join；`bot_status` 每秒又抢同一把锁。
- 做法（两处缺一不可）：
  1. 7 个命令改 `async` + `spawn_blocking`：
     `bot_start / bot_stop / bot_pause / bot_resume / bot_step_once / bot_switch_scenario / net_measure_all`

```rust
async fn run_blocking<T, F>(app: AppHandle, f: F) -> T
where T: Send + 'static, F: FnOnce(&BotHost) -> T + Send + 'static {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        f(host.inner())
    }).await.expect("阻塞任务 panic")
}
```

  2. `HostState` 增缓存字段 `matches_done / key_matches / skipped_matches / active_scenario / paused / engine_stopped`；worker **持锁时取数、出锁后写回**；`bot_status` 只读缓存，不碰引擎锁。
- 验收：启动/停止/暂停期间窗口可拖动、日志页可翻。

### A5. 网络页「暂无目标」、已测 160/155

- 真因：① 列表只读监控统计，没跑监控就是空；② 已测数用「结果总条数」，含 5 个 GitHub 验证域，分母却只数服务器行。
- 做法：`net_tested: u32` 换成 `net_last_ms: HashMap<u32, i32>`（id→ms，失败 -1，**只内存不写盘**，不污染 v1 `servers.json`）；`measure_all` 灌表；`net_target_list` 优先监控值→测速值→-1；已测数只 `filter(kind != Domain && map.contains_key(id))`。
- 附带单测：`measured_latency_shows_on_target_list_and_counts_servers_only`。

### A6. 默认 WGC 挂机跑不起来

- 真因（**不是没读配置**）：WGC 必须要窗口句柄，而 v2 还没做窗口定位，调用方传 `hwnd = 0`，WGC 必失败 → 掉进降级循环。
- 做法（`engine.rs` `open_capturer`）：

```rust
let backend = match (self.cfg.capture_mode.as_i32() == 1, hwnd) {
    (true, 0) => "auto",   // 无句柄时 auto 即 DXGI 整屏
    (true, _) => "wgc",
    (false, _) => "dxgi",
};
```

- **这是绕行，不是修好**。窗口定位做完后必须改回传真实 hwnd。

### A7. 安装版写不进安装目录 `data`

- 真因：目录选择只看「存在」不看「可写」；装 Program Files 时 exe 旁不可写。
- 做法：`ensure_writable_dir()`（建目录 + 写 `.write-probe` 再删）+ `appdata_data_dir()` 兜底；
  `resolve_data_dir` 末尾 → `ensure_writable_dir(chosen).or_else(appdata_data_dir).unwrap_or(chosen)`。
- 验收：v1 的 4095 字节 `config.json` 放进安装目录 `data\` 能读到。

### A8. 模型目录定位失败

- 真因：原来只会取 `data 父目录\models`，安装布局与开发布局都不匹配。
- 做法：`resolve_models_dir(configured, data_dir)`：配置有值直接用；否则按候选找**含 `yolo/yolo26n.onnx`** 的目录：
  `exe\models` → `exe\resources\models` → `exe\..\..\..\src\EfootballBot\models` → `cwd\models` → `cwd\src\...` → `cwd\..\src\...` → `data 父\models` → `data\models`。
  全找不到返回 `exe\models`，让装配期报**带完整路径**的错。

### A9. 测速覆盖层不显示

- 真因：`WebviewUrl::App("/")` 指向目录；capabilities 只授权 `main`。
- 做法：`App("/")` → `App("index.html")`；`capabilities/default.json` 的 `windows` → `["main", "net-overlay"]`。

### A10. Windows 跑全量测试必红

- 原文：`Linux 上应返回 CaptureUnavailable，实际却打开了捕获器`
- 做法：该用例加 `#[cfg(not(target_os = "windows"))]`（**不是** `#[ignore]`，也不是改断言）。

### A11. 两个真机探针

- `v2-bot/examples/brainprobe.rs`：抓帧 → YOLO/OCR → MatchBrain 决策，打印耗时与动作。
- `v2-vision/examples/probe.rs`：抓帧 + 检测 + OCR，另存 BGRA 供 Python 转 PNG 目视。
- 仅 `cargo run --example` 触发，不进生产。

---

## 二、未修 7 项（你要继续做）

### B1. 五大业务场景一轮都没跑过 ⚠️ 最高优先级

- 现状：只验了六页 UI、六套主题 + 减动效三档、挂机启停、**单帧**视觉探针。
- 未跑：**联赛 / 周活动 / 天梯 / 买马 / 练马**。
- 风险：这是 v2 能否替代 v1 的唯一硬指标，单测绿不等于能跑完一局。
- 建议：用 `brainprobe` 逐场景采样，先记录每个场景的页面状态机轨迹，再跑整轮。

### B2. 窗口定位没做（`hwnd = 0`）

- 现状：A6 是降级绕行，WGC 实际用不上，只能整屏 DXGI（效率低、易被遮挡干扰）。
- 要做：按进程名/标题找游戏 HWND（参考 v1 的 `GameWindow`），带 HWND 复用校验（IsWindow + 属主进程存活）。
- 做完：`engine.rs` 的 `(true, 0) => "auto"` 改回传真实 hwnd。

### B3. 代码未提交

- 11 条修复全在工作区，`git status`：6 改 + `v2/vendor/`（17MB）+ 2 examples。
- 影响：换机即丢、CI 验不了、别人复现不了。
- 要做：一次 commit（建议按「修复 + 文档」拆两个 commit）后 push。

### B4. CI `v2-tauri.yml` 未推送

- 现状：本机 gh 令牌缺 `workflow` scope，push 被拒。
- 要做：换有 workflow 权限的令牌，或走网页端上传。

### B5. `daily-stats.json` 兼容未验

- 现状：只验了 `config.json` 能读能跑。
- 未验：统计文件读、写回、跨天切分、字段完整性。
- 要做：实机跑满一天，或用造好的跨天数据喂 `DailyStatsStore`。

### B6. 运行日志不落盘 ⚠️ 新发现

- 代码证据：`fn log` 只 `push_log` 进内存环形缓冲，`logs()` 也只读内存，**全仓库无写文件路径**。
- 后果：用户报「挂着挂着停了」，事后零证据。
- 要做：加 `data\logs\v2-YYYYMMDD.log` 追加写 + 大小上限轮转；`last_error` 同时落一条。
- 我认为优先级高于包体瘦身。

### B7. 包体与 DPI 两项次要

- 包体：实测 msi 43.70 MiB / nsis 38.84 MiB / 装后 77MB。**不是 115MB**（那是早期侧车方案的 zip）。此前「未瘦身」严重性下调。
- DPI：MinGW ld 报 `.rsrc merge failure: multiple non-default manifests`，manifest 决定 DPI 感知；多屏/非 100% 缩放未验。建议改 msvc 工具链打包后重验。

---

## 三、证据摘要（原文见 `docs/evidence/`）

**ORT 版本冲突**：
```
Failed to load ONNX Runtime dylib: ort 2.0.0-rc.15 is not compatible with the
ONNX Runtime binary found at `onnxruntime.dll`; expected version >= '1.31.x', but got '1.17.1'
```
`C:/Windows/System32/onnxruntime.dll` = 1.17.260914-0959.1（10.6MB，微软签名）
`v2\vendor\onnxruntime.dll` = 1.31.0.20261008.6（17.2MB）

**clippy 两处**（`bot_host.rs:82` redundant_closure、`:132` match_result_ok）——`-D warnings` 是硬门。

**Linux 用例翻车**：`Linux 上应返回 CaptureUnavailable，实际却打开了捕获器`。

**链接器**：`ld.exe: .rsrc merge failure: multiple non-default manifests`。

日志文件清单：`00-env.txt` / `01-clippy-errors.log` / `02-test-failures.log` / `03-test-pass.log` / `04-tauri-build.log` / `05-cargo-build.log`。

---

## 四、构建 / 验证 / 打包口径

```bash
cd D:/x/efootball-bot-v2/v2
cd ui && npm run build && cd ..
cargo clippy --workspace --all-targets -- -D warnings      # 必须 0
export ORT_DYLIB_PATH=D:/x/efootball-bot-v2/v2/vendor/onnxruntime.dll
cargo test --workspace --release
cargo tauri build                                          # msi + nsis
```

产物：`v2/target/release/bundle/{msi,nsis}/`。

## 五、环境坑（别误判成 bug）

1. Git Bash 后台跑 exe 被 Stop 返回 `127` —— 工具行为，有窗口即正常。
2. 首次 `cargo build` 可能静默卡死（`target/` 空）—— rustc 残留，清掉后 `-j 6`。
3. 不设 `ORT_DYLIB_PATH` → 能启动但视觉全废，报错隐晦（见 B/A3）。
4. 本机 dotnet：`C:/Users/20603/AppData/Local/Microsoft/dotnet/dotnet.exe`（`which dotnet` 是空壳）。

## 六、建议顺序

1. 提交推送（B3、B4）
2. 跑五大场景（B1）
3. 窗口定位（B2），随后把 A6 降级改回真实 hwnd
4. 日志落盘（B6）
5. daily-stats 兼容（B5）→ 包体/DPI（B7）
