<div align="center">

# eFootball 挂机助手

**为实况足球（eFootball，Steam 国际服）端游打造的自动化挂机控制台：自动比赛、自动领奖、自动换人、自动切活动，解放双手。**

[![version](https://img.shields.io/github/v/release/idhuanxiang/efootball-bot?label=version&color=2ea44f)](https://github.com/idhuanxiang/efootball-bot/releases/latest)
![platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078d4)
![V2](https://img.shields.io/badge/V2-Rust%20%2B%20Tauri-de6a39)
[![C 版](https://img.shields.io/badge/C%20版-C%23%20%2F%20WPF-512bd4)](https://github.com/idhuanxiang/efootball-bot/tree/c-legacy)
![license](https://img.shields.io/badge/license-%E5%85%8D%E8%B4%B9%E4%B8%AA%E4%BA%BA%E4%BD%BF%E7%94%A8-lightgrey)

[快速开始](#快速开始) · [功能总览](#功能总览) · [挂机模块](#挂机模块) · [工具与增强](#工具与增强) · [后台与稳定性](#后台挂机与稳定性) · [通知与更新](#通知与远程监控) · [常见问题](#常见问题) · [开发者](#开发者指南) · [致谢与免责](#来源与致谢)

</div>

> [!CAUTION]
> 本项目是非官方的个人学习项目，与 KONAMI 及 eFootball 官方**无任何关联**。使用自动化工具存在**账号被封禁的风险，后果完全由使用者自负**；本项目**完全免费**，禁止售卖与付费分发。完整条款见 **[LICENSE](LICENSE)**（与 [DISCLAIMER.md](DISCLAIMER.md) 同源）。

---

> [!NOTE]
> **V2 是当前主线。** `main` 放 V2 源码，`v2-tauri` 保留 V2 开发分支，旧 C#/WPF 版归档在 [`c-legacy`](https://github.com/idhuanxiang/efootball-bot/tree/c-legacy)。本文保留原版说明；提到 .NET、旧侧车、C# 工程路径或 `1.x` 更新时，指的是旧 C 版。

## 功能总览

### V2 新增与优化

| 方向 | V2 能力 |
|---|---|
| **识别** | Rust 进程内离线 OCR，支持 Tiny 和 Small 两档；结合 YOLO、画面特征及局部补读，不再需要旧 OCR 侧车 |
| **操作流程** | 我的联赛难度、周活动入口及 AI 排位评分做了专项复核；关键比赛、重连和评分弹窗确认前先核对焦点 |
| **回放与诊断** | 回放松键后即可核对新画面；详细日志分开统计帧龄、整图 OCR、局部补读和画面推进 |
| **界面** | 保留六套主题与 Fluent Mica，提供实时预览、运行统计和精简 / 标准 / 详细日志 |

### 挂机模块

| 模块 | 核心能力 |
|---|---|
| **我的联赛** | 自动打联赛刷经验与积分，支持「只打关键比赛」、难度核对与「满级自动换人」 |
| **周活动** | 自动识别单场活动、挑战清单、阵容挑战与活动地图，打满自动切换下一活动或接力其他模块 |
| **AI 天梯联赛** | 联赛·对阵 AI 组别循环冲级，支持设定目标组别与目标实力评分自动停止 |
| **种马球员培训** | 支持 0GP 批量采购（门将 / 非门将分别计数）与自动化技巧训练筛选/汇总 |
| **赛前快捷设置** | 一键启动游戏或打开游戏自带 `Settings.exe`，快速调整画质、分辨率与键位 |

### 控制台与内置工具

| 工具 / 能力 | 说明 |
|---|---|
| **首页快速开始** | 首页主按钮随运行态联动（开始上次模块 / 停止 / 恢复），支持弹出菜单热切模块或快捷启动游戏 |
| **全局运行条 & 状态栏** | 顶栏胶囊实时展示状态、场次与耗时并支持跨页启停切换；底栏常驻 4 项环境灯、作息调度与版本胶囊 |
| **设置搜索与筛选** | 支持关键字检索、「仅看已修改」筛选与单项恢复默认（即时写盘并热生效） |
| **网络监测 & 对战线路** | 内置 155 条服务器延迟测速、Npcap 游戏内连接监控悬浮窗、防火墙强制 P2P 匹配与更新服测速加速 |
| **GitHub 加速** | 内置 FastGithub 1.2.0 内核，择优写 hosts 实现直连加速，支持域名测速与镜像下载链 |
| **窗口防卡死 & 诊断反馈** | 一键拉回屏幕外游戏窗口；支持历史日志筛选、一键环境诊断与脱敏崩溃反馈包导出 |

---

## 快速开始

1. **下载运行**：从 [正式版下载](https://github.com/idhuanxiang/efootball-bot/releases/latest) 选择 V2 安装包 `EfootballBot-<版本>-x64-setup.exe` 或便携包 `EfootballBot-<版本>.exe`。旧 C 版单文件见 [v1.3.9](https://github.com/idhuanxiang/efootball-bot/releases/tag/v1.3.9)。
2. **管理员启动**：游戏本体以提权模式运行，本程序**必须以管理员身份运行**，否则无法向游戏投递手柄输入或捕获部分状态。
3. **环境自检**：首次启动会自动检测手柄驱动 / 画面捕获 / OCR 引擎 / 游戏窗口，如需虚拟手柄会自动引导安装。
4. **窗口化 720p**：建议将游戏调为 **1280×720 窗口化**（关闭动态模糊、抗锯齿等后期特效），识别与定位准确率最高。
5. **一键开挂**：在首页点击「**开始：\<上次模块\>**」或进入左侧模块页点「开始」即可；运行中可随时使用全局热键（默认 `Ctrl+T`：首次暂停，再次终止）接管。

### 系统要求

| 项目 | 要求 |
|---|---|
| **游戏客户端** | eFootball（Steam 国际服，进程 `eFootball.exe`） |
| **操作系统** | Windows 10 / 11（x64） |
| **运行时** | V2 使用 WebView2（安装包按需引导），OCR 模型本地运行；旧 C 版自包含 .NET |
| **运行权限** | 管理员权限（游戏提权运行必需） |
| **手柄接管** | 默认进程内代理（无需装驱动）；兜底支持 ViGEmBus 虚拟手柄（程序内引导安装） |
| **抓包（可选）** | Npcap（仅「游戏内连接监控」需要，安装时勾选 WinPcap API 兼容模式） |
| **推荐分辨率** | 1280×720 窗口化（兼容带 Windows 标题栏整窗与纯客户区捕获） |

> [!NOTE]
> - **C 版绿色便携**：配置、日志、采样截图与诊断数据全部保存在程序同级 `data\` 目录，不写入 `%APPDATA%`，拷走整个文件夹即可迁移。
> - **旧版升级说明**：本仓库版本号自 `v1.0.0` 起算。若此前使用的是旧仓（[efootball-bot-legacy](https://github.com/idhuanxiang/efootball-bot-legacy)）的 `9.x`，旧版本内置规则不会自动提示升级，请手动下载新包覆盖 `EfootballBot.exe`（`data\` 会完整保留）；`1.x` 系列之间支持自动差量更新。

---

## 挂机模块

### 我的联赛

全自动推进联赛赛程并领取奖励，内置断点续跑与流程记忆。开启「**只打关键比赛**」时，遇到非关键场次会自动重进跳过并带熔断保护（跳过场次不计入完成数）；开启「**满级自动换人**」时，会在开赛前自动检查替补席，按整体评价优先替换低评亮卡，并配有独立的「一键测试」入口；进入「选择赛事等级」页面时会自动核对配置难度并在不一致时改选。

### 周活动

支持单场周活动、挑战清单、阵容挑战（Team Effort）以及活动地图等多种形态。状态机可自动完成地区与球队前置随机选队、识别已完成/绿勾或安慰奖（`100 GP`）完成态活动并批量跳过、自动配置加成阵容，以及在当前活动全部领满后自动接力跳转至「我的联赛」或「AI 天梯联赛」。

### AI 天梯联赛

面向「联赛·对阵 AI」的循环冲级模式，支持设定目标组别与达到目标实力评分自动停止；组别解析内置位置过滤与识别退化兜底，并在组别主页优先执行首轮直达开赛。

### 种马球员培训（购买与技巧训练）

购买模式支持对门将与非门将分别设置购买数量（预设或自定义），每购买一名球员都会自动按「价格」升序核验后签下；培训模式则自动按非门将、未完成培育与最低评价筛选球员，逐名进入技巧训练检查空槽、消耗随机道具并记录大字技巧结果，结束时输出消耗与获得技巧汇总。

### 赛前快捷设置

支持通过进程锚定、历史路径记忆与 Steam 库三级定位一键打开 `Settings.exe`，并在首页与赛前页提供「启动游戏」快捷入口（自动多段轮询等待游戏窗口就绪）。

---

## 工具与增强

- **网络监测**：内置 155 条中文名 eFootball 服务器清单（游戏服 ICMP / 更新服 TCP）一键测速与排序筛选；基于 Npcap 捕获本机 UDP 自动识别对战连接（支持 Rust 原生零分配抓包解析 `efootball_net.dll` 与托管自动回退），提供每秒延迟/丢包实时统计、游戏内**置顶悬浮窗**及 `data\network\matchlog.csv` 对战日志记录。
- **对战线路**：提供「强制 P2P 匹配」（通过 Windows 防火墙绑定 `eFootball.exe` 屏蔽测速端口，**零驱动、不触发杀软误报**，关闭即清理规则还原，可选同时屏蔽 TCP 服务器模式）与「更新服测速加速」（将最快 CDN 边缘 IP 写入独立 hosts 标记块）。
- **GitHub 加速**：内置开源 [FastGithub](https://github.com/Yoolk233/FastGithub) 1.2.0 内核（约 44 MB，首次按需从镜像链下载），通过「候选池 + DoH → TCP 初筛 → HTTPS 复验」择优写入 hosts，不接管系统代理也不安装根证书；同步支持镜像下载加速与 `--selftest` 域名测速。
- **窗口防卡死**：当游戏窗口被移出屏幕、停靠异常或难以找回时，一键拉回原位或主屏居中。

---

## 后台挂机与稳定性

| 能力 | 实现细节 |
|---|---|
| **视觉感知与一次定位** | 集成 `SimdPaddle` 离线 OCR 与重训 `yolo26n.onnx`（9 类 UI 目标检测，含空技巧槽与排序箭头）；比赛页 `HubTileLocator` 支持白框焦点 + 几何突出双路判读，自动补偿带 Windows 标题栏帧偏移（并避开 16:10/4:3 误判），实现多场景一次直达 |
| **三层捕获与 Rust 侧车** | 支持 `WGC → Vortice/DXGI → GDI` 三层自动降级；可选启用实验性 Rust `vision-svc` 侧车（独立进程隔离、`PerMonitorV2` DPI 感知、无锁双缓冲共享内存帧环与断连限次自愈，异常时自动无缝回退进程内） |
| **窗口停靠后台** | 支持将游戏窗口移出物理屏幕后继续捕获与操作（含停靠后自动缩窗复核），不改动游戏分辨率，方便前台办公娱乐 |
| **双链路手柄接管** | 默认使用进程内 `XInputProxy` 代理注入（不占系统手柄槽位，急停即刻透传）；兜底支持 ViGEmBus 虚拟手柄与管理员级实体手柄节点自动隐藏/恢复 |
| **防检测节拍与热键** | 按键时长与间隔支持拟人随机化与「犹豫」停顿，配合每日活跃时段/时长上限与随机漂移的作息调度；全局低级热键在游戏全屏前台下仍稳定响应 |
| **采样配额与共享预览** | 实时预览优先走零拷贝 DWM 缩略图，仅在 DWM 不可用或后台停靠时开启 Worker 共享内存帧环推流；智能采样支持跨午夜切分日期目录与单日上限（`Learning.MaxFramesPerDay`，默认 4000 帧）前置短路，避免占满磁盘 |
| **双外观世界与 6 套主题** | 支持 Apple Glass 液态玻璃（含「透明 ↔ 色调」实时浓度调节）与 Windows 11 云母双世界，内置黑曜极夜、霜银流光、玄夜幻紫、翡翠绿茵、绯焰流火、天蓝晴空 6 套暗黑毛玻璃主题，局域网监控页同步跟随主题配色 |

---

## 通知与远程监控

- **Webhook 实时推送**：支持挂机结束、异常告警、单场完成、球员满级、警告日志与运行摘要推送，兼容 Server酱、PushPlus、飞书、钉钉与企业微信群机器人，内置消息合并窗口与每日发送上限控制。
- **局域网监控页**：在同一局域网下用手机浏览器或微信打开 `http://本机IP:端口/?t=token`，即可实时查看运行状态、日志、画面感知与战绩，并远程控制暂停、继续或单步推进（仅监听本地网卡，不向外部上传数据）。

---

## 自动更新

**V2**：到「工具 → 更新」检查，使用独立的 V2 更新通道，R2 主源、GitHub 兜底，下载后校验 SHA256。安装包/便携包见 [Releases](https://github.com/idhuanxiang/efootball-bot/releases/latest)，每版变更见 [CHANGELOG.md](CHANGELOG.md)。

**旧 C 版**：继续使用原来的 1.x 更新通道。
支持多通道自动选路（**国内直连主源 → 加速镜像链 → GitHub 直连**），下载完成后立即执行 **SHA256 校验**，不匹配自动切换下一通道；常规版本升级优先下载几 MB 大小的**差量补丁**，并通过 rename-swap 安全替换自身（失败自动回滚）。

可在 `data\config.json` 中通过 `Update.PrimaryBaseUrl` 覆盖默认主源，或设置环境变量 `EFOOTBALL_UPDATE_BASE` 临时指定测试源。

<details>
<summary>维护者说明：Cloudflare R2 主源一次性配置指引</summary>

1. 在 Cloudflare R2 新建存储桶并开启 `r2.dev` 公开访问，创建具备 `Object Read & Write` 权限的 API Token。
2. 在 GitHub 仓库 Secrets 配置 `R2_ACCOUNT_ID`、`R2_ACCESS_KEY_ID`、`R2_SECRET_ACCESS_KEY` 与 `R2_BUCKET`。
3. 将公开访问地址填入 `Updater.BuiltInPrimaryBaseUrl` 后发版。之后每次打 tag，CI 会自动上传安装包、清单（`latest.json` / `latest-pre.json`）与差量补丁，并自动清理旧包（主包保留最近 3 个、补丁保留最近 6 个）。

</details>

---

## 常见问题

<details open>
<summary><b>Q：点了开始没反应 / 点击无效？</b></summary>

请以**管理员身份**运行本程序。游戏本体是提权进程，非管理员进程发出的键鼠与手柄输入会被 Windows UIPI 拦截。
</details>

<details>
<summary><b>Q：找不到游戏窗口 / 窗口被移出屏幕外找不回来？</b></summary>

点击左栏「窗口防卡死」即可一键移回主屏；若仍无法捕获，请确认游戏已切换为窗口化（不要使用独占全屏）。
</details>

<details>
<summary><b>Q：识别不准、偶发按错卡？</b></summary>

建议将游戏设为 **1280×720 窗口化**，画质设为「低」或「中」并关闭动态模糊、抗锯齿等后期效果。若开启了实验性 Rust 侧车且遇到异常，可先在设置中关闭侧车或关闭 `UseForYolo` 后重试。
</details>

<details>
<summary><b>Q：真实手柄被占用或游戏内不响应？</b></summary>

默认进程内手柄代理不占用系统设备槽位；若切换为 ViGEmBus 虚拟手柄模式，程序会在挂机期间自动隐藏实体手柄节点并在停止时恢复（兼容复合 USB/2.4GHz 与蓝牙手柄），可在「设置 → 手柄与输入」查看状态或手动恢复。
</details>

<details>
<summary><b>Q：连接监控启动失败 / 强制 P2P 后匹配变慢？</b></summary>

连接监控依赖 Npcap，安装时需勾选「Install Npcap in WinPcap API-compatible Mode」并以管理员身份运行。开启强制 P2P 后因屏蔽了测速服务器端口，匹配等待变长属于预期行为，不需要时在「网络监测 → 对战线路」一键关闭即可删除防火墙规则。
</details>

<details>
<summary><b>Q：是否支持国服（网易代理版）？</b></summary>

不支持。本仓库仅面向 Steam 国际服（进程 `eFootball.exe`），国服相关模块与适配已全部移除。
</details>

---

## 反馈

- **GitHub Issues**：[idhuanxiang/efootball-bot/issues](https://github.com/idhuanxiang/efootball-bot/issues)
- **一键诊断反馈包**：推荐直接使用程序内「反馈」页生成反馈包（自动打包脱敏后的配置、日志、最近截图与崩溃转储归因摘要），排查效率远高于纯文字描述。

---

## 开发者指南

V2 使用 Rust / Tauri 与 React / TypeScript。入口见 [v2/](v2/)，前端在 [v2/ui/](v2/ui/)，桌面宿主在 [v2/src-tauri/](v2/src-tauri/)，运行引擎和视觉层在 [v2/crates/](v2/crates/)。构建与回归测试见 [V2 CI](.github/workflows/v2-ci.yml)。

<details>
<summary>旧 C 版：架构分层、设计系统、命令行深链与测试门禁说明（点击展开）</summary>

界面结构与设计系统规范见 [DESIGN.md](DESIGN.md)，模块分层与新增模块配方见 [docs/MODULES.md](docs/MODULES.md)。

| 目录 | 职责说明 |
|---|---|
| `src/EfootballBot/Themes/` | 样式字典：`Tokens`（色板与材质）/ `Surfaces` / `Controls` / `Templates` |
| `src/EfootballBot/Views/` | 独立业务页面与外壳组件（`RunBarControl`、`StatusBarControl`、`LogViewerPage` 等） |
| `src/EfootballBot/Core/Bot/Modules/` | 模块注册表：新增模块只需注册表条目与工厂，引擎和界面自动联动 |
| `src/EfootballBot/Core/Bot/Match/` | 共享层：页面分类、共享决策、赛中状态 `MatchPlay`、`HubTileLocator` 与像素探针 |
| `src/EfootballBot/Core/Bot/Scenarios/` | 场景层：各挂机模式私有流程与状态机 |
| `src/EfootballBot/Core/Tools/` | 工具层：本地工具与 `ToolCatalog` 注册表，与挂机引擎解耦 |
| `rust/vision-svc/` | Rust 视觉侧车源码（DXGI/WGC 捕获、无锁共享内存帧环、ONNX 推理） |

- **深链与自检命令**：
  - `EfootballBot.exe --page settings:display`：直接打开指定页面/子页签（配合 `tools/ui-shots.ps1` 截图验证）。
  - `EfootballBot.exe --worker --list-modules`：打印模块注册表与自检结果。
- **架构护栏**：构建期通过 `tools/arch-guard/arch-guard.ps1` 强制校验 11 条分层规则（禁止跨层反向引用、工具层引用挂机层、UI 层直接起进程等），违反即编译失败。

</details>

---

## 来源与致谢

本项目的**原始作者是 Dabao#1392**，原始仓库：[https://github.com/abababaaaa/efootball-bot](https://github.com/abababaaaa/efootball-bot)。  
本仓库由 **Henry** 基于原始项目维护，剥离国服（网易代理版）后专注于 Steam 国际服的稳定性加固、视觉识别优化与现代化界面重构。

原始项目采用「免费个人使用、禁止售卖与付费分发、转载请注明原作者」的授权方式，本仓库完整继承该条款。谨向原作者致谢。

---

## 免责声明

以下为摘要，**完整条款见 [DISCLAIMER.md](DISCLAIMER.md)**（含封号风险、无担保、责任限制与第三方组件说明）。下载、安装或使用本项目，即视为已阅读并同意全部条款。

- **非官方声明**：本项目为个人独立开源学习作品，与 KONAMI 及 eFootball 官方无任何隶属、合作或授权关系；不提供、不分发、不修改游戏本体。
- **分辨率建议**：理论上支持多种分辨率，但强烈建议使用 **1280×720 窗口化**，过高分辨率会增加抓帧与 OCR 耗时。
- **封号风险**：使用自动化工具存在被官方封号的风险，一切后果由使用者自行承担，与作者无关。
- **授权与禁止事项**：本软件**完全免费**，仅供个人学习交流使用；严禁二次售卖、付费分发、篡改或移除作者信息后重新发布，以及任何未经授权的商业用途。如需转载请保留作者 **Henry** 与原作者 **Dabao#1392** 署名并附本仓库链接（[https://github.com/idhuanxiang/efootball-bot](https://github.com/idhuanxiang/efootball-bot)）。

---

<div align="center">
<sub>由 <a href="https://github.com/idhuanxiang">Henry</a> 维护 · 基于 <a href="https://github.com/abababaaaa/efootball-bot">Dabao#1392 / efootball-bot</a> · 无偿分享，请勿倒卖</sub>
</div>
