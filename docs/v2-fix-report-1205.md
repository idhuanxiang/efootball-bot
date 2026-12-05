# v2 上机修复报告（2026-12-05）

基线 `22f9af4`（打磨完成版）。本轮只动 `v2/**` 与 `tools/xinput-proxy/` 的两个 DLL，
没碰 `src/EfootballBot/`、`tests/`、main 分支、CI。

## 一、结论摘要

| # | 项 | 状态 | 一句话 |
|---|---|---|---|
| 1 | 代理 DLL 未随包 | **已修** | 打进 resources；且发现分支里的 DLL 是旧构建，已换成 main 的 283,241 空闲透传版 |
| 2 | 重启后代理仍未加载 | **主因已修，末环待游戏在跑时复核** | `PadWriter::init()` 从未被调用，共享内存 magic 一直是 0 |
| 3 | 设置自动复原 | **已修一半 + 待复现** | 切页会丢未保存草稿（原版页面常驻，v2 是条件渲染）；后端无回写覆盖 |
| 4 | 桌面还是旧图标 | **已处理** | 旧快捷方式（C# 版，蓝色 eB）已删到回收站，只剩 v2 的 |
| 5 | 感觉会卡 | **未复现** | 本轮会话期间界面无阻塞；需要用户说明卡在什么时候 |
| 6 | UI 擅自加的布局 | **已按原版对齐** | 补了 196px 全局左导航轨道，顶栏结构、边距、选中态全部照 C# 改 |
| 7 | 停靠失败 + 抓帧警告 | **识别已修，根因是权限** | `SetWindowPos` 回的是 HRESULT `0x80070005`（UIPI），代码只比 `code == 5`，永远不命中 |
| 8 | D 五场景 + Ctrl+T | **阻塞** | 无物理手柄（四槽 1167）、ViGEm 需管理员，没有输入通道 |
| 9 | 已知项 | **部分修** | `kill_game_tree` 15s 等待改成可中断；DirectML / SimdPaddle 两项环境不改修不了 |

## 二、逐项

### 1. 代理 DLL 没打进安装包

`tauri.conf.json` 的 `bundle.resources` 补了 `xinput1_3.dll` / `xinput1_4.dll`；
`tools.rs` 的 `proxy_source()` 改成先查 `app.path().resource_dir()`、查不到再退回 exe 同级，
`proxy_install` / `pad_backend_status` / `get_readiness` 三处调用一并接上 `AppHandle`。
状态文案也改了，不再写“v2 未内嵌代理 DLL”。

**顺带发现一件更要紧的事**：`v2-tauri` 分支上的 `tools/xinput-proxy/*.dll` 是 **66,477 字节**
（来自 `53a7391`，11-30），而带空闲透传修复的 v1.2.5 产物在 `main` 的 `87cd396`，**283,241 字节**。
分支从 `53a7391` 分出去之后没再合并过这个文件，所以按原计划直接打包会把旧 DLL 带进去。
已从 `87cd396` 取出两个 DLL 覆盖到工作区，md5 `1f92ab676451b88f4e4c68fe46e9d39e` 与用户手放到
游戏目录、投放成功的那份**逐字节一致**。DLL 本身没改。

验证：`7z l` 列出安装包内容，`xinput1_3.dll` / `xinput1_4.dll` 均为 283,241 字节；
静默安装后 `%LOCALAPPDATA%\eFootball Bot\` 下两个 DLL 在位（程序目录 = resource_dir）。

### 2. 重启游戏后代理仍未加载（proxy_seen 陈旧）

不是路径、不是时序、不是权限。根因在 `bot_host.rs` 原来只做了
`mapping.writer()`（即 `PadWriter::new()`），**从头到尾没调用过 `init()`**——
`init` 全仓库只出现在单测里。于是共享内存头一直是 `magic = 0`。

代理 DLL 的 `BotOwns()` 第一关就是 `magic != 'EPAD'` 直接返回 FALSE，后果是双份的：
既不把合成状态喂给 slot0，也**永远不写 `proxy_seen_ms`**。这就是“投放成功、游戏完全重启、
仍然报代理未加载”的完整解释——Worker 活着、心跳在涨，但代理认为这块内存不是它的。

改动：起会话建映射时补上 `init(pid)` + `set_targets(TARGET_GLOBAL)` + `set_active(true, false)`。

验证（本机实测，起会话后直接读共享内存）：

```
magic=0x44415045 (期望 0x44415045)  version=1 structSize=104
seq=1574  writerPid=16108  flags=0x0001  targetMask=0x1
proxySeenMs=0  proxyPid=0  proxyCalls=0
```

magic / writerPid / ACTIVE / targetMask 全部正确，`seq` 在涨（372 → 1574），
说明 Worker 侧这条链通了。**`proxySeenMs` 仍是 0 是因为游戏当时已经不在跑**：
本次会话日志里写着“未定位到游戏窗口（游戏可能未启动），捕获器用 hwnd=0 启动”，
`tasklist` 里那个 `eFootball.exe` 已经没有窗口、也没有轮询手柄，代理自然不会回写。
这一环要等游戏正常启动后复核。

### 3. 设置改了自动复原

后端侧先排除了两个猜测：`save_config` 是整份校验后写盘的，全仓库只有 `bot_host.rs:2048`
一处 `save_to`，没有任何后台回写/热更新把内存配置倒灌到磁盘；`resolve_data_dir()` 在
currentUser 安装下稳定落在安装目录 `data\`，不存在两个 data 目录互写。

真正会让用户觉得“自动变回旧值”的是前端结构差异：原版 `SettingsPage` 是常驻的 WPF 页面，
切走再回来草稿还在；v2 用 `page === "tools"` 条件渲染，切页就卸载，`draft` 连同未保存的
修改一起丢掉，回来 `load()` 重新读盘 → 看到旧值。

已改成模块级草稿缓存：卸载时记住「草稿 + 当次快照」，挂载时读到的配置与快照逐字段比对，
只把**用户确实改过**的字段盖回去。这样既不会丢刚改的值，也不会把别处已保存的新值顶回旧的。
保存成功后缓存清空。

剩下的可能性（保存了但没落盘、或某个具体控件回写）需要用户给一句复现步骤：改的是哪一项、
改完立刻变回还是切页/重启后变回，`data\config.json` 的落盘值是否也变回。

### 4. 桌面图标

桌面原有两个快捷方式：`EfootballBot.lnk`（11-30，指向 `D:\新建文件夹` 的 C# 版，蓝色 eB）和
`eFootball Bot.lnk`（12-05，v2 安装器新建）。用户看到的旧图标是前者。已把它送进回收站
（`SHFileOperationW` + `FOF_ALLOWUNDO`，可还原），现在桌面只剩指向
`%LOCALAPPDATA%\eFootball Bot\efootball-bot.exe` 的那一个。exe 本身与图标资源没动。

### 5. 卡顿

本轮会话（43 秒）期间界面可正常截图、CDP 可点、无“未响应”。PerfTrace 记到
`捕获 8ms / 感知 489ms / 决策 0ms / 执行 0ms`，感知偏高是因为没有游戏窗口、全黑帧也在跑 OCR，
不代表有画面时的真实开销。**这一项没测出真因，不敢说修好了**，需要用户说明卡在什么时候
（点按、滚动、拖窗口，还是挂机跑着的时候），再对照测。

### 6. UI 布局按 C# 版对齐

逐页读了 `src/EfootballBot/MainWindow.xaml` 与各 `Views/*.xaml`，按原版结构改：

- **新增 196px 全局左导航轨道**（原版 `LeftRailBorder`）：圆角 16、`margin 8,8,4,8`、
  三组 —— 游戏模块（赛前快捷设置 / 我的联赛 / 周活动 / AI 天梯联赛 / 种马培训）、
  工具（设置 / 开发者 / 更新 / GitHub / 网络监测 / 日志历史 / 反馈）、关于（关于 / 法律与隐私）。
  之前在 v2 里这三组分散在三个页面的页内左栏，切到工具页就看不到游戏模块了，与原版不符。
- **左栏选中态改回原版写法**：圆角 9、`SelectFill` 淡底 + `SelectBorder` 描边 +
  左侧 3×18 accent 竖条 + 文字转 accent 并加粗。之前 v2 是整块实色 accent 填充，观感差得远。
  项高 38（工具项 36）、字号 13（工具 12.5）、图标 18px，均按 `LeftGameNavRadio` / `NavToolBtn`。
- **顶栏**：高度 52（原 56）、左内边距 14、品牌区 28px 徽标 + 两行标题（副标题“自动化控制站”
  → 原版的“自动化控制台”）、品牌区右留 26px、胶囊**紧贴品牌区左对齐**（原先是居中，原版不是）。
- **运行条并回顶栏**：原版 `RunBarControl` 是顶栏内的胶囊（`Grid.Column=2` 靠右），
  v2 之前是独立一整行。现在 `RunBar` 支持 `inline` 形态，圆角胶囊、`maxWidth 560`、贴顶栏右侧。
- **内容区边距** 20/18（原版 `CenterContentGrid Margin="20,18,20,18"`），原 `p-6` 是 24。
- 页内重复左栏（工具页、挂机页、关于页）全部移除，导航统一由全局左轨道承担。

截图复核：首页、设置页、挂机页三页的左栏/顶栏/内容区结构正常，无重复列表、无空白错位。
挂机页右侧保留了 v2 原有的「全部 / 画面 / 统计 / 日志 + 实时画面」，与原版 `RightPanel` 对应。

### 7. 停靠失败 + 抓帧警告

`parker.rs` 判断 `SetWindowPos` 失败时只比了 `code == 5`，但 `windows` crate 交回的是
HRESULT `0x80070005`（i32 = `-2147024891`），永远不相等，于是真实的 UIPI 拒绝被降级成
一句看不懂的“停靠失败，SetWindowPos 错误码 -2147024891”。已改成两个值都认，并按当前是否
提权给两种可执行处置（提权 → 让游戏别以管理员跑；未提权 → 以管理员重启本程序）。

根因实测：`eFootball.exe` 的 `TokenIsElevated=1`，v2 是 `0`。UIPI 不允许普通完整性级别的进程
移动提权窗口，所以停靠注定失败。C# 版能停靠是因为它清单是 `requireAdministrator`；
ViGEm 的 `0x20000000`（`CreateFile("\\.\ViGEmBus")` 返回 err=5）也是同一条。

### 8. D 五场景 + Ctrl+T

本轮做不了：`XInputGetState` 四个槽位全部 `1167`（设备未连接），ViGEm 后端要管理员才能开
`\\.\ViGEmBus`，两条输入通道都没有。

### 9. 已知项

- `kill_game_tree` 的 15 秒等待改成可中断：新增 `kill_game_tree_stop_aware(should_stop)`，
  等进程退出的循环里每 300ms 查一次停止信号，命中立刻返回“已取消”。原 `kill_game_tree()`
  保留为包装，调用点不受影响。
- DirectML 仍不可用：`onnxruntime.dll` 是 CPU-only 构建，日志里
  `DirectML 可用=false（建会话实测）`。要做只能换 1.31.0 DML 版 dll，需要一个不被墙的环境。
- `SimdPaddle` 回退 `RapidV6` 的原因日志已写明：`SimdPaddle 无原生 Rust 推理运行时`。

## 三、未解决清单

| 项 | 原因 | 需要什么 |
|---|---|---|
| MSVC 打包 | 本机没有 VS Build Tools；`winget` 三次都失败——沙箱禁止提权启动进程（`Start-Process -Verb RunAs` 直接“拒绝访问”），走 `--quiet` 时 UAC 无人可点（`0x80070642 User may have declined`） | 用户手动装 VS 2022 Build Tools + Windows SDK，或授权我在有交互的会话里点 UAC |
| D 五场景 / Ctrl+T | 无物理手柄、ViGEm 需管理员 | 接手柄，或以管理员运行 v2 |
| 提权链路（任务注册、停靠、ViGEm） | 全程非提权，`--pad-config tasks` 已确认会明确报“当前进程未提权”并写 `pad-control.log`，没有静默 | 以管理员运行一次 `efootball-bot.exe --pad-config tasks` |
| 代理 `proxy_seen` 末环 | 游戏进程无窗口、不轮询手柄 | 游戏正常启动后起会话复核 |
| 设置“自动复原”剩余可能 | 只覆盖了切页丢草稿这一条 | 用户给复现步骤（改哪项、何时变回） |
| 卡顿真因 | 本轮未复现 | 用户说明卡在什么时候 |

## 四、交付物

- 安装包：`v2/target/release/bundle/nsis/eFootball Bot_2.0.0_x64-setup.exe`
  （MinGW gnu 交叉编译；MSVC 见上表阻塞）
- 内容核对（`7z l`）：`efootball-bot.exe` 33,748,598 B、`models/v6/`（det 9.9MB / rec 21.2MB / dict）、
  `models/yolo/`（yolo26n.onnx 4.97MB + classes.txt）、**`xinput1_3.dll` / `xinput1_4.dll` 283,241 B**、
  `onnxruntime.dll` 17,253,176 B、`vigem_client.dll` 952,320 B、`WebView2Loader.dll` 160,880 B、`uninstall.exe`
- 链警告仍在：`ld: .rsrc merge failure: multiple non-default manifests`（MinGW 下 `.rsrc` 有 2 份
  RT_MANIFEST，第一份是 `app.manifest`，生效的是它 —— `GetProcessDpiAwareness=2`、asInvoker）。
  正式版按仓库惯例用 MSVC 就不会有这条。
