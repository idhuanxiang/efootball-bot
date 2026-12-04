# v2 复验 3 报告（目标提交 `23711236`）

- 验证机：Windows x86_64，单屏 2560×1440 @125%（窗口 1280×800 逻辑 = 1600×1000 物理），游戏 eFootball（Steam，`D:\SteamLibrary\steamapps\common\eFootball`），ViGEmBus 服务 Running（驱动 1.21.442.0，2022-08-30），**无物理手柄**。
- 被测提交：`2371123619244f7af576ba7361c6fc2729d3e143`（`2371123`），`v2-tauri` 分支，`git pull --ff-only` 干净快进。
- 被测包：本机构建 `efootball-bot.exe` 29,648,047 B；`nsis` 39.04 MiB / `msi` 44.40 MiB。
- 范围说明：推送本报告时远端已前进到 `fdb6536`（`2a88c87` 图标与顶栏按钮换装、`fdb6536` 底栏/首页/RunBar 布置），这两个提交在本轮验证之后才出现，**未被本轮覆盖**，下面所有结论只对 `23711236` 有效。
- 安装：**本轮 `setup.exe /S` 未被沙箱拦**，`exit=0`，装到 `%LOCALAPPDATA%\eFootball Bot`，`vigem_client.dll` 952,320 B 已在位（`tauri.conf` resources 生效）。
- 本轮只做验证：**没有改一行代码**，没有打 tag、没有发 Release。为测 ViGEm 把 `Pad.Backend` 由 1 改成 0、为测 PerfTrace 临时关过 `VisionSidecar`，测完已把 `config.json` 整体还原（`Theme=Violet`、`Pad=1`、`Sidecar.Enabled=true`）。
- 结论：**卡顿项的 UI 冻结确实没有了，但更新检查换来了一个新的 P0**——`ureq` 缺 rustls provider，所有 HTTPS 请求 panic，更新检查 100% 失败；ViGEm 与提权任务两项仍不通过，根因均已定位到「v2 以 asInvoker 运行」这一条。

## 一、结论摘要

| 项 | 结论 | 关键证据 |
|---|---|---|
| 1-1 更新页检查更新 | **不通过（P0）** | 无 curl 黑窗、UI 阻塞 1.8ms，但后端 `ureq` panic，界面报"请求超时（20 秒无响应）"（与真实原因不符） |
| 1-2 GitHub 页检查更新 | **不通过（P1）** | 同样 panic，且按钮永久卡在"检查中…"，30s 后未恢复 |
| 1-3 设置页保存 | **通过** | 最大单次 `WM_NULL` 1.6ms，出现"已保存" |
| 1-4 P2P 开关 | **通过** | 1.7ms，提示"请先填写 eFootball.exe 的完整路径" |
| 1-5 拒绝启动 toast | **通过** | 只有 1 条（标题"启动失败"，带"查看日志"） |
| 1-6 日志页 200 行 | **通过（有抖动）** | 滚动峰值 75.1ms，6 次 60–75ms，无 >150ms |
| 1-7 挂机中 UI/资源 | **通过** | UI 峰值 63.1ms；CPU 均值 549.7%（≈5.5 核），内存 451.7MB / 峰 461.7MB |
| 2 布局（1280×800@125%） | **通过** | 17 个页面/子页 UIA 检出 **0** 个控件越右边界；主题弹窗 6 卡 + 外观两选 + 单滑杆；`暂停（Ctrl+T）` 在按钮上 |
| 3 ViGEm | **不通过** | dll 已随包，能进 `vigem_connect`，但返回 `0x20000000`；根因＝普通权限打不开 `\\.\ViGEmBus`（err=5） |
| 4 管理员任务 | **不通过** | 系统里只有 v1 的 `EfootballBot*PadHide/Restore`，**没有 `EfootballBotV2PadHide/Restore`** |
| 5 Ctrl+T | **待人工** | 低级键盘钩子不接收注入，需用户按一次 |
| 6 PerfTrace | **已取到** | 1909 / 1691 / 1751ms，**执行段 1516ms 主导** |

## 二、逐项复验

### 1. 卡顿复验

**1-1 更新页检查更新 —— 不通过（新 P0）。**

点击"检查更新"后：没有 curl/cmd 黑窗（12 秒监控内 `无 curl/cmd 窗口`），窗口消息阻塞峰值 1.8ms，2.9 秒后出结果——但结果不是"已是最新"，而是：

```
检查更新失败：后端调用失败：请求超时（20 秒无响应），请检查网络后重试
```

文件日志里是真正的死因，每次点都落两条：

```
[error] 主线程 panic（未捕获）：panicked at ...\ureq-3.5.2\src\unversioned\transport\mod.rs:517:17:
        uri scheme is https, provider is Rustls but feature is not enabled: rustls
[error] 主线程 panic（未捕获）：panicked at src-tauri\src\tools.rs:1314:6:
        更新检查任务 panic: JoinError(JoinError::Panic(Id(837), "...provider is Rustls but feature is not enabled: rustls..."))
```

`src-tauri/Cargo.toml:37` 写的是 `ureq = { version = "3", default-features = false, features = ["native-tls"] }`，而 `http_client.rs` 的 `agent()` 只设了超时、没设 `tls_provider`，ureq 3 默认仍是 Rustls provider，于是每一跳 HTTPS 都在建传输层时 panic。影响面不止更新检查：`http_get` / `http_post_json` 的使用者（通知推送、模型包下载）走的是同一条路。

顺带两个次生问题：界面文案"请求超时（20 秒无响应）"是错的（真实是 panic，且 2.9s 就返回了），排查时会把人往网络上带；`tools.rs:1314` 的 `.expect("更新检查任务 panic")` 把 `JoinError` 又 panic 了一次，日志里因此成对出现两条"主线程 panic"，其中第二条的"主线程"是误标（hook 文案对所有线程写死）。

**1-2 GitHub 页检查更新 —— 不通过（P1）。**

同一个命令、同样的两条 panic。区别在于更新页至少把按钮复位并显示了失败文案，GitHub 页的"检查中…"一直不回来：20:56:27 panic 之后 30 秒截屏，按钮仍是灰的"检查中…"，下方仍是"正在检查更新…"。原因是 panic 发生在 command 的 runtime 任务里，前端 `await` 既不 resolve 也不 reject，`setBusy(null)` 永远走不到。用户此时既不能重试、也看不到原因。

**1-3 设置页保存 —— 通过。** 点击"保存设置"，`WM_NULL` 峰值 1.6ms、无超时；按钮右侧出现"已保存"。

**1-4 网络页 P2P 开关 —— 通过。** 点"开启 P2P"，峰值 1.7ms；因 exe 路径为空，页面回"请先填写 eFootball.exe 的完整路径"，不再冻。

**1-5 拒绝启动 toast —— 通过。** 把 `Binaries\Win64\xinput1_3.dll` 改成 `.bak` 后点开始 → 确认弹窗 → 确定，右下角**只有 1 条** toast（标题"启动失败"，正文是完整的代理 DLL 缺失说明，带"查看日志"），页内另有 1 行红字（行内错误，不是 toast）。5 秒窗口内没有第二条。测完 DLL 已还原。

**1-6 日志页 200 行 —— 通过（有抖动）。** 日志历史页固定 `getLogs(200)`、2s 轮询；连续滚动 5 屏，`WM_NULL` 峰值 75.1ms，6 次落到 60–75ms（±1.1s、4.2s、7.2s 三处成对出现，对应两次重绘），没有 >150ms 的卡顿，也没有"未响应"。切日志文件（11 个选项）瞬间完成。

**1-7 挂机中 UI 与资源 —— 通过。** 会话运行 2m54s 期间滚轮操作，`WM_NULL` 峰值 63.1ms。进程 60 秒均值：CPU **549.7%**（≈5.5 个逻辑核，主要来自进程内 OCR/YOLO 的 CPU EP 推理），工作集 451.7MB、峰值 461.7MB。

### 2. 布局复验（1280×800 逻辑 @125%）

用 UIA 遍历每个页面的全部可访问控件矩形，与窗口右边界比对（`right > window.right + 2` 记为溢出），覆盖：首页、挂机（5 个模块）、工具（6 个顶部子页 + 7 个左侧子页）、关于，共 17 个视图——**全部 0 溢出**。主窗口 `documentElement.clientWidth` 实测 1280。

逐项：

- **主题弹窗**：6 张卡（黑曜极夜 / 霜银流光 / 玄夜幻紫 / 翡翠绿茵 / 绯焰流火 / 天蓝晴空）+ 外观风格两选（Liquid Glass 深海透透镜砂 / Windows 11 云母）+ 单个浓度滑杆（左"透明"右"色调"，"液态玻璃 50%"）+ 保存应用 / 取消。与要求一致。
- **Ctrl+T**：挂机页主按钮文字就是 `暂停（Ctrl+T）`，下方另有一行 `暂停/终止热键 Ctrl+T`，同屏可见。
- **设置页手柄状态行**：`手柄后端` / `手柄接管` 两段说明文字完整到行尾（无截断、无横向滚动），UIA 也未检出越界。

两个观感问题记在这里（不影响判定）：

- 在游戏未运行时点"救援窗口"，顶栏左侧会插入一条很长的失败说明，把居中导航整体右推、logo 文字被挤成"eF…"；消息 4 秒后消失，但布局**没有自动恢复**，需要切页或改窗口尺寸才复位。
- 主题弹窗是毛玻璃，下层设置页的"关键字搜索"输入框会透出来，观感上像弹窗里多了一个搜索框。

### 3. ViGEm —— 不通过（根因已定位）

干净安装后 `vigem_client.dll` 确实在安装目录（952,320 B，20:42），不再是"第一跳 LoadLibraryW 返回 0"。设置页把"手柄后端"切到 `ViGEmBus`、保存（`config.Pad.Backend=0`）后启动，会话起来了，但虚拟手柄绑定失败：

```
[error] 虚拟手柄（ViGEm）连接失败：ViGEm 客户端绑定失败（vigem_connect 失败
        （0x20000000：总线驱动未运行或已被占用）），ViGEm 兜底当前不可用；
        请按上述原因处理，或把手柄后端切回 XInputProxy
```

`0x20000000` 是 `VIGEM_ERROR_BUS_NOT_FOUND`。驱动侧是好的：`ViGEmBus` 服务 Running、设备 `ROOT\SYSTEM\0003` 状态 OK。真正的差别在权限——用同样的普通权限进程直接开设备：

```
\\.\ViGEmBus        -> handle=INVALID, GetLastError=5（拒绝访问）
\\.\ViGEmBusClient  -> handle=INVALID, GetLastError=5
elevated: 0
```

v2 的 `app.manifest` 明确选了 `asInvoker`（注释里也写了"不强制每次启动弹 UAC"），而 ViGEm 的总线设备要求管理员才能 `CreateFile`。所以只要 v2 不提权，选 ViGEm 必然失败——**dll 分发这一步已经修好，卡在了权限这一层**。同机上的 PitchConsole（`requireAdministrator`）能正常用 ViGEm，反过来印证了这一点。

另外，失败之后运行条仍显示"运行中·我的联赛 0 场"，直到我手动点停止；日志把它记成"会话结束：原因=降级退出"，也就是说它自己不会退，是用户手动停的。

### 4. 管理员授权与计划任务 —— 不通过

查询系统任务（`Get-ScheduledTask`，`schtasks.exe` 被本机安全策略拉黑，无法直接调用）：

```
EfootballBotIntlPadHide     Ready
EfootballBotIntlPadRestore  Ready
EfootballBotPadHide         Ready
EfootballBotPadRestore      Ready
```

四个全是 v1/Intl 的旧名，**没有 `EfootballBotV2PadHide` / `EfootballBotV2PadRestore`**（v2 代码里 `v2-input/src/physical_pad.rs:187,189` 用的正是这两个带 V2 后缀的名字）。启动与两次启动挂机的日志里也没有任何注册尝试或失败记录。

原因与 §3 同源：`schtasks /Create` 要提权，v2 以 `asInvoker` 起，注册必然失败（或根本没走到）。所以"首次提权运行注册两个任务"这个前提在本轮不成立——**从来没有一次提权运行**，也就不存在"之后非提权启动静默、slot0 8 秒释放、停止恢复静默"这些后续观察。`pad-control.log` 因缺少任务触发，本轮没有产生新记录。

### 5. Ctrl+T —— 待人工

低级键盘钩子收不到 `SendInput` 注入（前两轮已确认），这一项只能人工按。挂机会话已就绪过，结果待用户回报后补进本节。

### 6. PerfTrace

`PerfTrace` 走 `eprintln!`（引擎无 logger），GUI 无控制台时默认丢弃；本轮用 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 加旗标并重定向 stderr 才拿到。三条采样：

```
捕获 7ms   / 感知 360ms / 决策 16ms / 执行 1524ms  → 总 1909ms
捕获 4ms   / 感知 170ms / 决策 0ms  / 执行 1516ms  → 总 1691ms
捕获 3ms   / 感知 229ms / 决策 1ms  / 执行 1516ms  → 总 1751ms
```

中位 1751ms、峰值 1909ms。**执行段 1516ms 是主导项**，捕获与决策都已可忽略，感知 170–360ms 在既往区间内。这与前几轮"动作 hold 327–566ms"的口径差得较多，值得单独看（本轮无物理手柄、游戏停在菜单、窗口停靠在屏外，XInputProxy 没有真实消费者，执行段可能在等 `proxy_seen` 的确认超时）。

日志条目数对响应的影响见 §1-6；DevTools Performance 录制未做——本轮 CDP 通道只在带 `--disable-gpu` 启动时才稳定，挂机页的合成帧拿不到可靠的 trace。

## 三、D 五大场景

未跑。本机仍无物理手柄（`XInputGetState` 四个槽位全部 `1167 ERROR_DEVICE_NOT_CONNECTED`），ViGEm 又因权限不可用，没有可用的输入通道，联赛/周活动/天梯/买马/练马五个场景都无法开局。

## 四、本轮新发现汇总

按严重度排：

1. **P0 · 所有 HTTPS 请求 panic。** `ureq` 只开了 `native-tls` feature，但没在 `agent()` 里指定 `tls_provider`，默认走 Rustls → `uri scheme is https, provider is Rustls but feature is not enabled: rustls`。更新检查必失败，通知推送/模型下载同路径。修法二选一：加 `rustls` feature，或 `TlsConfig::builder().provider(TlsProvider::NativeTls)`。顺带把 `tools.rs:1314` 的 `.expect(...)` 换成 `Err` 传播，别再二次 panic。
2. **P1 · GitHub 页"检查中…"永久卡死。** 后端 panic → 前端 `await` 不结算 → 按钮不复位、无错误文案。
3. **P1 · ViGEm 在 asInvoker 下必然失败。** 设备 `\\.\ViGEmBus` 需管理员（err=5）。建议：检测到后端=ViGEm 且未提权时，启动前直接拦下并给出"以管理员身份运行"的明确处置，而不是抛 `0x20000000` 让人以为驱动没装。
4. **P1 · 提权任务未注册。** `EfootballBotV2PadHide/Restore` 不存在，`schtasks /Create` 需要提权；连带"禁用真实手柄需要管理员权限"每轮必报。
5. **P1 · 执行段 1516ms。** 占整轮 87%，需要确认是不是 XInputProxy 无消费者时的确认超时。
6. **P2 · 偶发白屏，无任何提示。** 本轮复现 4 次（普通启动、换 WebView2 数据目录、换 exe 副本、干净配置均白屏，DOM 只剩窗口按钮 7 个控件，日志只有"应用启动"一行）。加 `--no-sandbox --disable-gpu` 后恢复。期间同机有 PitchConsole（提权、`Zed::Window`）在跑且无法结束，不能完全排除它的干扰，但用户侧看到的就是"双击打开一片白"。
7. **P2 · 救援失败后顶栏不还原。** 长文案把导航推偏、logo 被裁，消息消失后布局仍错位。
8. **P2 · PerfTrace 用户看不到。** `eprintln!` 在 GUI 模式丢弃，"记录 tick 耗时"这件事只有开发者重定向 stderr 才做得到。
9. **P3 · 主题值两种写法并存。** 弹窗保存写入的是中文名（`Theme="翡翠绿茵"`），而 `THEME_ID_TO_NAME` 用英文名（`Violet`），手改配置时容易两套值混用。

## 五、构建与清单

- 构建：`npm run build`（tsc 0 错，bundle 573.28 kB）→ `tauri build --features tauri/custom-protocol`。
- 链接器告警：`ld.exe: .rsrc merge failure: multiple non-default manifests`（MinGW）。可执行文件里因此有 **2 份 `RT_MANIFEST/ID1/ID1033`**；实测第一份生效（`GetProcessDpiAwareness=2` Per-Monitor、`requestedExecutionLevel=asInvoker`），DPI 与提权行为都正常，但这条告警本身与 `app.manifest` 注释里"发布必须用 MSVC"的约定冲突，建议发布构建固定 MSVC。
- `vigem_client.dll` 952,320 B 已随包；`onnxruntime.dll` 仍为 CPU-only 构建（已知项，未重复报）。

## 六、与上一轮的差异

上一轮的三条通过项（拒绝启动单 toast、保存/P2P 不冻、17 页布局）本轮复验仍然成立。新增的 P0 是"用 ureq 替 curl"这次改动带进来的，属于回归而非遗留；ViGEm 的失败点从"dll 加载不了"前移到"权限不够"，是实质进步，但对外仍是不可用。
