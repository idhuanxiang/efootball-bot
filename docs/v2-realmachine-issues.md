# eFootball Bot v2 (Tauri) 实机问题清单

> 用途：交接给后续重构 / 继续开发的 AI。
> 代码位置：`D:/x/efootball-bot-v2`（git worktree，分支 `v2-tauri`）。
> **重要：以下所有修复目前只存在于本地工作区，尚未 commit。远程 `v2-tauri` HEAD 仍是 `7fe18ed`。**
> 若从远程拉代码，看不到这些修复，会重复踩坑。接手前先 `git status` 确认。

---

## 一、P0 阻断级（已修，仅本地工作区）

### P0-1 release 版 exe 打开全白 / 空白窗口

- **现象**：`cargo build --release` 产出的 exe 启动后窗口一片白，无任何 UI。
- **根因**：Tauri 2 的 release 构建必须把前端资源内嵌进二进制。未启用 `custom-protocol` feature 时，WebView 请求 `tauri://localhost` 拿不到 asset，页面空白且控制台无报错（很容易误判成前端崩溃）。
- **改法**：构建命令加 `--features tauri/custom-protocol`。用 `tauri build` 时该 feature 由 CLI 自动注入，直接 `cargo build --release` 不会。
- **验证**：exe 双击后六页 UI 正常渲染。

### P0-2 前端数据全部 undefined，按钮点了没反应

- **现象**：首页、设置页、网络页所有字段显示 undefined / 空白；点「启动」无反应也无报错。
- **根因**：Tauri 2 的命令参数与返回值**默认按 camelCase** 映射到 JS。`ui/src/api.ts` 用的是 snake_case（与 Rust serde 一致），invoke 时字段名对不上，参数被丢弃、返回值反序列化失败。
- **改法**：所有 `#[tauri::command]` 加 `rename_all = "snake_case"`。
- **位置**：`v2/src-tauri/src/bot_host.rs`（约 30 个命令）。
- **给接手方**：新增命令必须带这个属性，否则立刻复现同一 bug。这是本项目最容易反复踩的一条。

### P0-3 安装版缺 onnxruntime.dll 与 models 目录，视觉全废

- **现象**：安装后能开 UI，但 OCR / YOLO 初始化失败，挂机立刻报错退出。
- **根因**：① ORT 是动态加载，需要 dll 在 exe 同级或 `ORT_DYLIB_PATH` 指向；② `bundle.resources` 默认不打包模型目录。
- **改法**：`tauri.conf.json` 的 `bundle.resources` 增加映射 `vendor/onnxruntime.dll` → `onnxruntime.dll`、`../src/EfootballBot/models` → `models`；dll 来自 NuGet `microsoft.ml.onnxruntime/1.31.0/runtimes/win-x64/native/`，已复制到 `v2/vendor/`（17MB）；启动时把 `ORT_DYLIB_PATH` 指向 exe 同级。
- **验证**：安装目录同时存在 `onnxruntime.dll` 与 `models/{v5,v6,yolo}`，实机抓帧推理正常。

### P0-4 点「启动挂机」后窗口变「未响应」

- **现象**：点启动，标题栏出现「未响应」，UI 卡死数秒甚至永久，期间无法停止。
- **根因**：同步 `#[tauri::command]` 在窗口消息线程执行。`bot_start` 内部要起 worker、初始化引擎、加载模型，全是阻塞操作，直接把消息循环堵死。另外 `status()` 每次都去锁引擎，而 worker 正持锁，前端轮询 status 等于反复堵。
- **改法**（两处配合，缺一不可）：
  1. 长任务命令改 `async fn`：`bot_start` / `bot_stop` / `bot_pause` / `bot_resume` / `bot_step_once` / `bot_switch_scenario` / `net_measure_all`。
  2. `HostState` 增加缓存字段（`paused`、`matches_done`、`active_scenario`、`last_action`、`last_error` 等），`status()` 只读缓存、**不碰引擎锁**；worker 循环内回写这些缓存。
- **给接手方**：不要再让命令直接长持引擎锁；新增会阻塞的命令一律 async。

---

## 二、P1 功能性 Bug（已修，仅本地工作区）

### P1-1 网络页「暂无目标」，已测计数 160/155

- **现象**：目标列表为空；「已测」显示 160/155（分子大于分母）。
- **根因**：① `net_target_list` 只读监控统计，测速没跑过就是空表；② `net_tested` 把非 server 行也计入分子，分母只数 server 行。
- **改法**：新增 `net_last_ms: HashMap<String, i32>` + `net_tested` 内存缓存，测速结果逐目标写回，列表优先取缓存；`tested` 只统计 server 行并 `min(servers_total)` 兜底。

### P1-2 capture_mode 配置不生效

- **现象**：设置里切换 WGC / DXGI，实际捕获方式不变。
- **根因**：`open_capturer` 没读 `capture_mode`，硬编码单一后端。
- **改法**：按配置分支（`1` = wgc，其他 = dxgi），`auto` 单独处理。
- **位置**：`v2/crates/v2-bot/src/engine.rs`。

### P1-3 安装版读不到安装目录的 data

- **现象**：用户把 v1 的 `config.json` 放进安装目录 `data/`，程序却在 AppData 新建空 data，配置不生效。
- **根因**：`resolve_data_dir` 只查 cwd 和 AppData。
- **改法**：优先 exe 同级 `data/`，其次 cwd，最后 AppData。
- **验证**：v1 真实 `config.json`（4095 字节）放入 `D:/bot/eFootball Bot\data\` 后能被正确读取。

### P1-4 网络测速覆盖层窗口不显示

- **现象**：点测速，浮层不出。
- **根因**：`net-overlay` 窗口的 `WebviewUrl` 标签与实际 label 不一致；`capabilities` 未授予该窗口权限，窗口创建被静默拒绝。
- **改法**：`main.rs` 修正 `WebviewUrl`；`capabilities/default.json` 补 overlay 窗口所需权限。

### P1-5 ORT 相关测试在无 dylib 环境直接失败

- **现象**：干净环境跑 `cargo test`，`popup_engine` 用例 panic（找不到 onnxruntime）。
- **改法**：相关用例加 `#[ignore]` / 检测 dylib 存在再执行。
- **位置**：`v2/crates/v2-bot/tests/popup_engine.rs`。

---

## 三、尚未处理 / 需要接手方推进

### A. 真机场景覆盖严重不足（最大风险）

只验证过：六页 UI 渲染、六套主题与减动效三档切换、挂机启动/停止、单帧视觉探针（抓帧 → YOLO/OCR → MatchBrain 决策）。
**没有跑完整一轮对局的场景**：联赛、周活动、天梯、买马、练马。这五条是核心业务路径，目前只有单元测试覆盖，不等于实机可用。

### B. 代码未提交

上述 9 项修复全在本地工作区（`git status`：6 个修改 + `v2/vendor/` + 两个 examples 目录）。未提交意味着无法 CI 验证、无法给他人复现、换机即丢。

### C. CI 工作流缺失

`v2-tauri.yml` 尚未推送 —— 本机 gh 令牌缺 `workflow` scope，push 被拒。当前只能本机构建安装包。

### D. daily-stats.json 兼容性未验证

只验了 `config.json` 能读能跑。统计文件的读取与写回（跨天切分、字段完整性）还没实机跑过一天。

### E. 安装包体积

约 115MB（内嵌模型 + 17MB onnxruntime）。未做按需下载或模型量化瘦身。

### F. 多显示器 / 首帧时序未验证

覆盖层在多显示器、不同 DPI 下的定位；测速首帧的目标列表填充时序。

---

## 四、环境坑（不是代码 bug，但会误判成 bug）

1. **Git Bash 后台跑 exe，进程被 Stop 后返回 `exit code 127`** —— 看着像崩溃，实际只是工具对被杀进程的返回码约定。有窗口、可交互就是正常。
2. **首次 `cargo build` 可能静默卡死**（`target/` 为空）—— rustc/cargo 残留进程导致，清掉残留、`-j 6` 重跑即可。
3. **`ORT_DYLIB_PATH` 必须显式指向 dll** —— 否则 release 版能启动但视觉全废，报错信息还很隐晦。
4. **本机 dotnet**：`C:/Users/20603/AppData/Local/Microsoft/dotnet/dotnet.exe`（`which dotnet` 指向空壳）。C# 基线只做只读对照，不要改 `src/EfootballBot/`。

---

## 五、复现与验证命令

```bash
cd D:/x/efootball-bot-v2/v2

# 前端构建 + 类型检查
cd ui && npm run build && cd ..

# clippy（必须 0 警告）
cargo clippy --workspace --all-targets -- -D warnings

# 测试（需 dylib）
export ORT_DYLIB_PATH=D:/x/efootball-bot-v2/v2/vendor/onnxruntime.dll
cargo test --workspace --release

# 打包（产出 msi + nsis）
cargo tauri build --features tauri/custom-protocol
```

产物路径：
- `v2/target/release/bundle/msi/eFootball Bot_2.0.0_x64_en-US.msi`
- `v2/target/release/bundle/nsis/eFootball Bot_2.0.0_x64-setup.exe`
