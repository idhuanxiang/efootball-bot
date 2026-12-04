# eFootball Bot v2 实机验证 · 修了 / 没修 汇总

- 仓库：`D:/x/efootball-bot-v2`（worktree，分支 `v2-tauri`）
- 基线：`f2829e2`（已推送到 `origin/v2-tauri`，pull 即可）
- 状态：**11 条已修并推送；6 项未修。未打 tag / 未发 Release**
- 未触碰：`src/EfootballBot/`（C# 基线）0 改动；任务书里「十项不做」一条没加

---

## 一、已修（11 条）

| # | 问题 | 一句话改法 | 文件 |
|---|---|---|---|
| 1 | release exe 白屏 | 构建加 `--features tauri/custom-protocol`（非代码改动） | 构建命令 |
| 2 | 前端字段全 undefined、按钮无反应 | 约 30 个命令加 `rename_all = "snake_case"` | `bot_host.rs` |
| 3 | 安装版缺 dll/models，视觉全废 | `bundle.resources` 打 models + dll；`setup_ort_dylib()` 自动定位；NSIS 改 currentUser | `tauri.conf.json`、`bot_host.rs`、`v2/vendor/` |
| 4 | 点启动窗口「未响应」 | 7 个命令改 async + `spawn_blocking`；状态改读缓存不抢引擎锁 | `bot_host.rs` |
| 5 | 网络页无目标、已测 160/155 | `net_last_ms` 内存表存测速结果；已测数只算服务器行 | `bot_host.rs` |
| 6 | 默认 WGC 挂机跑不起来 | `(WGC, hwnd==0) => "auto"` 降级（无句柄时的绕行方案） | `engine.rs` |
| 7 | 安装版写不进安装目录 data | 可写探针 `ensure_writable_dir()` + AppData 兜底 | `bot_host.rs` |
| 8 | 模型目录定位失败 | `resolve_models_dir()` 按安装/开发多布局找 `yolo/yolo26n.onnx` | `bot_host.rs` |
| 9 | 测速覆盖层不显示 | `WebviewUrl::App("index.html")`；capabilities 加 `net-overlay` | `main.rs`、`capabilities/default.json` |
| 10 | Windows 跑全量测试必红 | Linux 专属用例加 `#[cfg(not(target_os = "windows"))]` | `popup_engine.rs` |
| 11 | 缺真机探针 | 新增 `brainprobe`（感知+决策）、`probe`（抓帧+检测+OCR） | 两个 `examples/` |

**验证结论**：clippy `-D warnings` 0 警告；`cargo test --workspace --release`（带 `ORT_DYLIB_PATH`）通过；`cargo tauri build` 出 msi + nsis；六页 UI、主题切换、挂机启停、单帧视觉链路在真机跑通。

---

## 二、没修（6 项）

| # | 未修项 | 现状 / 影响 | 需要什么 |
|---|---|---|---|
| 1 | **五大业务场景未实机跑**：联赛 / 周活动 / 天梯 / 买马 / 练马 | 最大风险。只有单测覆盖，一轮完整对局都没跑过 | 实机 + 对应游戏账号与时段 |
| 2 | **窗口定位没做**（`hwnd=0`） | 第 6 条只是降级绕行，WGC 实际用不上；整屏捕获效率与遮挡都差 | 拿到游戏 HWND 的寻窗逻辑 |
| 3 | **CI `v2-tauri.yml` 未推送** | 本机 gh 令牌缺 `workflow` scope，工作流文件推不上（代码已推送） | 有 workflow 权限的令牌 |
| 4 | **`daily-stats.json` 兼容未验** | 只验了 `config.json` 能读；统计读写、跨天切分没跑过一天 | 实机跑满一天或造跨天数据 |
| 5 | **运行日志不落盘** | `fn log` 只写内存环形缓冲，事后零证据 | 加 `data\logs` 追加写 + 轮转 |
| 6 | **包体与 DPI 未处理** | 实测 msi 43.70 / nsis 38.84 MiB（不是 115MB）；MinGW manifest 冲突，多屏/非 100% DPI 未验 | 瘦身决策 + msvc 工具链重验 |

---

## 三、优先级建议

1. **先提交推送**（第 3、4 项）—— 不落地等于没修，别人也看不到。
2. **再跑五大场景**（第 1 项）—— 决定 v2 能不能替代 v1 的唯一硬指标。
3. **补窗口定位**（第 2 项）—— 做完把 `engine.rs` 的 `auto` 降级改回传真实 hwnd。
4. 其余（daily-stats、体积、多屏）按发版节奏排。

---

## 四、环境坑（避免误判）

1. Git Bash 后台跑 exe 被 Stop 返回 `127` —— 工具行为，不是崩溃。
2. 首次 `cargo build` 可能静默卡死（`target/` 空）—— rustc 残留，清理后 `-j 6` 重跑。
3. `ORT_DYLIB_PATH` 未设 → 能启动但视觉全废，报错隐晦。
4. 本机 dotnet 是 `C:/Users/20603/AppData/Local/Microsoft/dotnet/dotnet.exe`。
