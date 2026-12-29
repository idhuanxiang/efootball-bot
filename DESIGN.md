# Pitch Console · eFootball Bot 界面设计规范

**正在运行什么？下一步会发生什么？怎样停下或恢复？** 打开任意页面，用户都应能找到答案。

适用于 [React / TypeScript 前端](v2/ui/)和 [Windows 桌面宿主](v2/src-tauri/)。业务保护、回归和发布要求见 [AGENTS.md](AGENTS.md)。维护旧版时查阅 [WPF 设计规范存档](https://github.com/idhuanxiang/efootball-bot/blob/b99e108e30ea33feecab38703beb478f1aa14475/DESIGN.md)。

## 设计取舍

| 遇到的问题 | 优先保留 | 验收示例 |
| --- | --- | --- |
| 跨任务查看设置 | 浏览不切换任务 | 每周活动运行时打开「我的联赛」，页面提示「查看设置」，运行栏仍显示每周活动 |
| 多个入口修改同一配置 | 共用编辑和校验逻辑 | 从「换号」修改任务顺序，进入「挂机」里的同一个编辑页 |
| 已发出操作，结果未知 | 区分提交与完成 | 按键提交后显示「等待新画面」，收到签约回执才增加人数 |
| 窗口变窄 | 优先保留任务名、停止和恢复入口 | 缩到最小窗口，装饰和次要数据先收起，长报错不挤走按钮 |
| 操作失败 | 让用户安全恢复 | 工具设置保存失败保留草稿。付款结果不明时提示核对，避免再次付款 |

## 入口与任务边界

[主导航](v2/ui/src/App.tsx)由 `PageId` 和 `TOP_TABS` 定义。按用户要完成的事选择入口。

| 入口 | 主要内容 | 交互边界 |
| --- | --- | --- |
| [首页](v2/ui/src/pages/HomePage.tsx) | 快速开始、就绪检查、近期趋势与事件 | 快捷卡打开任务。区分「继续剩余场次」与「继续队列」，重新开始前说明清除断点的后果 |
| [挂机](v2/ui/src/pages/BotPage.tsx) | 左侧选赛前快捷设置、任务顺序或任务模块，中间操作与配置，右侧看概览、画面、统计、日志 | [运行栏](v2/ui/src/components/RunBar.tsx)跟随实际会话。区分「停止」「踢完这场停止」「停止并反馈」，最后一项确认后生成本地反馈包 |
| [换号](v2/ui/src/pages/SteamQueuePage.tsx) | 选择账号和轮换顺序，查看每个账号将执行的任务 | 开启自动换号至少选两个有效账号。关闭后当前账号仍可按[任务顺序](v2/ui/src/pages/TaskQueuePanel.tsx)执行多项任务 |
| [工具](v2/ui/src/pages/ToolsPage.tsx) | 设置、问题反馈、网络与加速、诊断与日志、开发者、更新 | 开发者独立、按需加载。常规挂机无需采集或标注 |
| [关于](v2/ui/src/pages/AboutPage.tsx) | 适配范围、使用教程、法律与隐私 | 教程提供操作入口。底栏与工具共用[问题反馈](v2/ui/src/pages/FeedbackPage.tsx) |

### 运行状态

- **任务与场次。** 按 `active_scenario` 显示运行项，分清本次进度、下一项和上次记录。启动、暂停、停止等待宿主确认后再显示最终状态。
- **技巧工坊。** 用[分段控件](v2/ui/src/pages/bot/ModuleSettings.tsx)选择「只买胚子」「只练技巧」「先买后训」。[表单](v2/ui/src/components/ModuleForms.tsx)只展开相关配置。从 `stud_progress` 读取签约和训练人数，停止后标明「上次工坊记录」。
- **实时画面。** [预览](v2/ui/src/components/PreviewPanel.tsx)放在概览顶部，窄窗移到主内容上方。切到「画面」或收起侧栏时避免重复显示和空占位。区分未开启、等待首帧、画面未刷新和捕获失败。
- **设备就绪。** 首页和[底栏](v2/ui/src/components/StatusBar.tsx)共用[就绪判断](v2/ui/src/readinessView.ts)。「后台捕获」表示系统支持 WGC，实际出帧看预览。
- **手柄。** 只显示[所选后端](v2/ui/src/pages/settings/padPresentation.ts)的操作，默认 XInput 代理。VIIPER 的「驱动已就绪 · 服务按需启动」属于正常状态。缺驱动、缺文件和启动失败分别给出处理方法。

### 排障和样本复核

- [运行日志](v2/ui/src/pages/bot/BotRailLog.tsx)上翻后暂停跟随，显示未读数和「回到最新」。单击看详情，双击复制原文。「复制」取可见记录，「清空」只清界面缓冲。前后记录包含被筛掉的日志，需注明范围。
- 反馈页保留「生成带图反馈包」和「仅生成文字报告」。[生成结果](v2/ui/src/components/FeedbackResult.tsx)区分用户选择无图与未取得缓存截图。生成失败后若仍展示旧包，标明「上次成功生成」。文件留在本地，分享前提醒检查隐私。演示和测试使用脱敏样本。
- 开发者提供样本采集、[采集建议](v2/ui/src/pages/YoloLab.tsx)、流程采集、调试与复现。优先告诉用户哪些场景值得补拍，高级工具默认收起。
- [复核标签](v2/ui/src/pages/yoloLabels.ts)与[正式模型](src/EfootballBot/models/yolo/classes.txt)保持 11 类顺序一致。实线表示人工标注，虚线表示候选预测。空闲时可自动生成本地草稿，等待复审。无框或不确定的图片保留为待定，只有确认无目标才能记为负样本。

## 组件与视觉层级

先查[共享控件](v2/ui/src/components/ui.tsx)。单页布局放在对应页面和样式表，跨页重复的行为由共享控件处理。

| 用途 | 组件 | 使用约定 |
| --- | --- | --- |
| 内容分组 | `PageContainer`、`Card`、`SectionTitle`、`InsetGroup` | 一张卡片回答一个问题。卡片间用 `gap-3`，标题沿用 `SectionTitle` 的 15px 半粗体，组内用留白或细线分隔 |
| 设置 | `SettingRow`、`Toggle`、`Checkbox`、`NumberField` | 左侧说明名称、影响与生效时机，右侧放控件。单位紧跟数值，说明 0 等特殊值的含义 |
| 互斥选项 | `SegmentedControl`、[Dropdown](v2/ui/src/components/Dropdown.tsx) | 少量短选项并列，选项多时用下拉菜单。选中态配文字或轮廓 |
| 说明与数据 | `Muted`、`text-sec`、`text-mut` | 正文通常用 `text-sm`，短标签用 `text-xs`。场次和耗时用 `tabular-nums` 对齐，日志与路径可用等宽字体 |
| 操作与确认 | `AccentButton`、`GhostButton`、[Modal](v2/ui/src/components/Modal.tsx) | 同组只突出一个主操作。危险操作用 `GhostButton` 的 `danger` 属性。弹窗写清对象和后果，按钮用「恢复默认设置」等明确动词，保留取消入口 |
| 等待与结果 | `SkeletonLine`、`InlineNotice`、[Toast](v2/ui/src/components/toast.tsx) | 加载时保留布局。成功提示可自动消失，阻断操作的错误和恢复入口留在原处 |

**键盘与可读性。** 保留默认、悬停、按下、选中、键盘焦点与禁用的差别。告警配文字，图标按钮提供可访问名称。标题栏拖动区避开交互控件。下拉菜单支持 Enter 或空格打开、方向键及 Home / End 定位、Esc 退出。关闭弹层后应能从触发处继续键盘操作。

### 配色、材质与动效

- [主题](v2/ui/src/theme.tsx)通过 `html[data-theme]` 选择配色。默认黑曜极夜，另有霜银流光、玄夜幻紫、翡翠绿茵、绯焰流火、天蓝晴空。新增时同步 `ThemeId`、`THEMES`、配置名称双向映射和 CSS 变量，兼容旧名称。
- [外观](v2/ui/src/appearance.ts)将 `Appearance.World` 映射到 `html[data-world]`。Liquid Glass 使用 `glass` 和 Acrylic，Fluent Mica 使用 `fluent` 和 Mica。`GlassTint` 取 0–100 的整数，默认 50。[外观弹窗](v2/ui/src/components/ThemeDialog.tsx)仅临时预览，取消时还原，「保存应用」成功后才记住选择。
- [动效](v2/ui/src/motion.tsx)以透明度和位移为主。主导航切页淡入并上移 8px，耗时 150ms。`PageContainer` 的直接子卡片入场用 280ms，相邻错开 40ms。关闭动效时直接呈现最终状态，[七天趋势](v2/ui/src/components/WeekChart.tsx)仍可拖动查看数据。

页面优先复用 [index.css](v2/ui/src/index.css) 的类和语义变量，避免在组件里重复写色值、模糊滤镜或主题判断。下表数值用于核对默认样式，组件直接引用变量。

| 场景 | CSS 变量 |
| --- | --- |
| 窗口、卡片、内嵌区域 | `--bg`、`--card-glass`、`--surface-subtle`、`--surface-elevated` |
| 正文、说明、辅助文字 | `--text-primary`、`--text-secondary`、`--text-muted` |
| 主按钮 | `--accent` 与 `--on-accent` 成对使用 |
| 选中、焦点、告警 | `--selection`、`--selection-edge`、`--focus-ring`、`--warn`、`--danger` |
| 分隔与圆角 | `--border`、`--border-strong`、`--card-radius`（18px）、`--control-radius`（12px） |

## 窗口与高 DPI

[助手主窗口](v2/src-tauri/tauri.conf.json)默认 **1280 × 800**，最小 **720 × 680**，均为逻辑尺寸。游戏分辨率独立设置。预览跟随容器等比缩放，保留画面四边，尤其是角落的比分和按键提示。

| 判断依据 | 预期布局 |
| --- | --- |
| 窗口 ≤ 1120px | 精简标题栏运行信息，挂机左栏收为图标 |
| 窗口 ≤ 900px | 缩小主内容区卡片内边距 |
| 窗口 ≤ 800px | 挂机模块移到顶部三列网格，恢复文字。主内容与侧栏纵向排列，隐藏分隔拖柄。`BotPage` 的 `compact` 与 CSS 同步 |
| 窗口 ≤ 770px | 隐藏应用标题文字，给导航和窗口按钮留空间 |
| 窗口 < 64rem | [工具与关于](v2/ui/src/pages/tools.css)的侧栏改为横向滚动导航 |
| `tools` 容器 | ≥ 56rem 时相邻 `.tools-half` 卡片可并排，其余通栏。≤ 34rem 时搜索框独占一行 |
| [`run` 容器](v2/ui/src/pages/botWorkspace.css) ≤ 32rem | 静音控件换行，隐藏装饰图标，操作按钮分配剩余空间 |

先给弹性子项留出收缩空间（`min-w-0`），再换行或折叠次要信息。长错误允许换行，截断的日志提供全文入口。检查容器断点时，保持窗口宽度不变，拖动挂机侧栏分隔条观察操作区。

## 设置、保存与异步状态

### 增加设置项

以「工具 → 设置 → 手柄与输入」为例。两项设置定义在不同文件，都归入 `pad`，作用范围各自独立。

| 设置行 | 行 ID | 配置路径 | 作用范围 |
| --- | --- | --- | --- |
| [按键模式](v2/ui/src/pages/settings/general.tsx) | `menu-input-pace` | `Timing.MenuInputPace` | 菜单按键间隔 |
| [挂机按键拟人节奏](v2/ui/src/pages/settings/controller.tsx) | `pad-human-pacing` | `Timing.HumanPacingEnabled` | 挂机发出的按键，保留手动游戏透传 |

1. 在[所属分组](v2/ui/src/pages/settings/)声明行 ID、标题、关键词、控件与 `paths`。检查 [helpers.ts](v2/ui/src/pages/settings/helpers.ts) 的 `ROW_TAB`、`TAB_NAMES` 和 `SCHEMA_DEFAULTS`，让搜索、跳转和恢复默认指向同一项。
2. 新增字段时对照[前端类型](v2/ui/src/api/config.ts)、[Rust 配置](v2/crates/v2-core/src/config/sections.rs)和[兼容测试](v2/crates/v2-core/src/config/tests.rs)，核对类型、默认值、范围与旧配置缺字段时的行为。
3. 从用户入口搜索并修改一项，用「仅看本次修改」核对命中范围。恢复默认后检查另一项未被改动。

### 选择保存和刷新方式

- **[工具设置](v2/ui/src/pages/SettingsPage.tsx)** 在最后一次编辑 500ms 后自动保存。快速切页保留草稿，合并时仅带回已修改字段。读取失败提供重试，避免默认值覆盖用户配置。
- **挂机任务** 提供「保存设置」。启动时若有模块改动，先保存再启动。保存失败时说明原因并取消启动，防止沿用旧配置。
- **账号与任务顺序** 通过[队列保存逻辑](v2/ui/src/steamQueueSaveGate.ts)依次写入，与模块草稿分开。启动前等最近一次写入完成。
- **运行状态** 经 [api.ts](v2/ui/src/api.ts) 使用[分模块接口](v2/ui/src/api/)。新增可见字段时核对[状态类型](v2/ui/src/api/bot.ts)、[状态共享](v2/ui/src/botStatus.tsx)和[相等判断](v2/ui/src/botStatusEquality.ts)。单独改变这个字段，界面也应刷新。
- **提交期间** 防止连点重复触发。按需复用[可见性调度](v2/ui/src/visibilityInterval.ts)、[串行轮询](v2/ui/src/serialPolling.ts)和[过期结果保护](v2/ui/src/guardedPolling.ts)。用慢请求验证旧会话的迟到结果不会覆盖当前数据。

## 如何验收

**按改动范围选场景，在相同配置、窗口大小和缩放比例下对照新旧版本。** 记录预期与实测。比较效率时，从进入页面计时到确认结果，包含等待与恢复时间。误控任务、重复提交、旧结果覆盖新状态均应为零。

| 改动 | 操作与通过条件 |
| --- | --- |
| 导航与运行 | 每周活动运行时查看我的联赛，再切到工具。实际任务保持不变，暂停、继续、停止仍可达。关闭换号走单号队列，确认不触发换号 |
| 预览与布局 | 切换概览、画面和收起状态。试默认窗、最小窗和受影响断点两侧，例如 801px 与 800px。在 125% 和 150% 缩放下检查预览不重复、长文案可读、按钮可点 |
| 公共样式与控件 | 检查六套配色与两种材质的对比度、焦点、选中和禁用。预览后取消，再保存并重开。关闭动效，用键盘走完选择、确认和退出 |
| 设置与异步数据 | 搜索、修改、立即切页再返回。模拟读取失败、保存失败和乱序返回，检查提示、恢复方式与最终保存值。任务配置未保存成功时不启动 |
| 日志与反馈 | 上翻后追加新日志，阅读位置保持不变。分别测试带图、仅文字、缺少缓存和生成失败，确认文件与说明一致 |

前端代码改动在 [v2/ui/](v2/ui/) 验证，缺少依赖时先运行 `npm ci`。可先跑[相关测试](v2/ui/tests/)，例如 `node --test tests/settingsRoutes.test.mjs tests/settingsDefaults.test.mjs`。最后运行 `node --test` 和 `npm run build`。

`npm run dev` 可检查浏览器布局。[桌面模式](v2/ui/src/main.tsx)会启用透明背景。窗口材质、标题栏拖动、高 DPI、实际捕获和宿主调用要在 Windows 的 Tauri 窗口核验。交付时分别说明自动测试、浏览器检查和桌面实测结果，标明未测项。
