# Pitch Console · eFootball Bot 界面设计规范

**正在运行什么？接下来能做什么？遇到问题怎么恢复？** 每个页面都应让用户快速找到答案。用位置、留白和文字建立层级，把最醒目的按钮留给当前操作。

本文适用于 [React / TypeScript 前端](v2/ui/)和 [Windows 桌面宿主](v2/src-tauri/)。业务约束和构建检查见 [AGENTS.md](AGENTS.md)。维护旧 C# 应用时查阅 [WPF 设计规范存档](https://github.com/idhuanxiang/efootball-bot/blob/b99e108e30ea33feecab38703beb478f1aa14475/DESIGN.md)。

## 入口与信息层级

[App.tsx](v2/ui/src/App.tsx) 的 `PageId` 和 `TOP_TABS` 定义主导航。先按用户目的选择入口，同一操作从多处进入时，共用一个编辑界面。

| 入口 | 用户要做的事 | 布局与边界 |
| --- | --- | --- |
| [首页](v2/ui/src/pages/HomePage.tsx) | 判断能否开跑，快速启动 | 先看状态、快捷操作和就绪检查，再看近期趋势与事件。快捷卡跳到对应任务。 |
| [挂机](v2/ui/src/pages/BotPage.tsx) | 选择任务、控制运行、观察进度 | 左侧放赛前快捷设置、任务顺序和各模块，中间放操作与设置，右侧放概览、画面、统计、日志。 |
| [换号](v2/ui/src/pages/SteamQueuePage.tsx) | 选择账号和轮换顺序 | 展示将执行的任务，编辑时转到「挂机 → [任务顺序](v2/ui/src/pages/TaskQueuePanel.tsx)」。关闭换号后，当前账号也能按顺序运行多项任务。 |
| [工具](v2/ui/src/pages/ToolsPage.tsx) | 调整设置、反馈、排障、更新 | 一级入口为设置、问题反馈、网络与加速、诊断与日志、开发者、更新。开发者下分样本采集、标注与验证、流程采集、调试与复现。 |
| [关于](v2/ui/src/pages/AboutPage.tsx) | 查适配范围、使用教程、法律与隐私 | 说明页提供相关操作的直达入口。问题反馈与底栏共用[反馈页](v2/ui/src/pages/FeedbackPage.tsx)。 |

**挂机页要分清选中项与运行项。** 用户查看其他模块时，[运行栏](v2/ui/src/components/RunBar.tsx)仍应反映实际会话。种马培训的「购买 / 培训」共用分段控件底框，各自保留操作和状态。

**实时画面放在概览顶部。** 宽窗先显示预览，再显示统计和最近异常。窄窗展开概览时，把同一块预览移到主内容上方。切换到「画面」或收起侧栏时，避免重复渲染或留下空位。

**排障入口随时可达。** [底部状态栏](v2/ui/src/components/StatusBar.tsx)显示环境就绪情况，点击「问题反馈」直达反馈页。「后台捕获」灯表示系统支持 WGC，实际出帧看实时画面。

**开发者入口独立且按需加载。** 样本采集、标注与验证、流程采集、调试与复现四个子页不改变普通挂机路径。标注页先显示采样概览和缺类，再按日期、类别、复核状态选择原图；明确保存首次复核或提交历史修订。候选预测仅用于本地人工对照，不自动写入标注或接管正式决策。详见 [十六类标注与导出说明](docs/v2-yolo16-annotation.md)。

**手柄设置跟随所选后端。** XInput 代理默认、VIIPER 备用；单独展示各自的设置和操作。USB/IP 驱动已就绪且内置服务可按需启动时，空闲状态不是错误；缺驱动、缺文件、实际连接/启动失败分别说明。首页和底栏使用相同的就绪口径。

## 组件与排版

优先复用 [components/ui.tsx](v2/ui/src/components/ui.tsx) 的控件。单页布局留在页面或配套样式里，跨页共用的行为放回共享组件。页面通过 [api.ts](v2/ui/src/api.ts) 使用[按功能划分的接口](v2/ui/src/api/)。

| 用途 | 选用 | 排版与交互 |
| --- | --- | --- |
| 内容分组 | `PageContainer`、`Card`、`SectionTitle` | 一张卡片讲清一件事。卡片间沿用 `gap-3`，标题用 `text-base font-semibold`。同组内容用间距和细线分隔。 |
| 设置行 | `SettingRow`、`Toggle`、`Checkbox`、`NumberField` | 左侧先写设置名，再写影响和生效条件，右侧放控件。单位紧跟数值。工具页和挂机页沿用各自的字号适配。 |
| 说明与数据 | `Muted`、`text-sec`、`text-mut` | 正文通常用 `text-sm`，短标签可用 `text-xs`。耗时、场次用 `tabular-nums` 对齐，日志和路径可用等宽字体。 |
| 执行动作 | `AccentButton`、`GhostButton` | 同一视图只突出一个实心主按钮。次要操作用描边，危险操作用 `GhostButton` 的 `danger` 属性并写清对象和后果。 |
| 选择与确认 | [Dropdown](v2/ui/src/components/Dropdown.tsx)、[Modal](v2/ui/src/components/Modal.tsx) | 下拉菜单沿用浮层定位和键盘导航。弹窗标题写明操作，按钮用「恢复默认设置」等具体动词，保留取消路径。 |
| 加载与结果 | `SkeletonLine`、`InlineNotice`、[Toast](v2/ui/src/components/toast.tsx) | 加载时保留布局。短暂成功提示可自动消失，阻断操作的错误和恢复入口留在原处。 |

控件要能区分默认、悬停、按下、选中、键盘焦点和禁用状态。图标按钮提供可访问名称，选中和告警配合文字、勾选或轮廓。标题栏拖动区避开按钮、页签和输入框。

## 主题、材质与动效

[主题](v2/ui/src/theme.tsx)决定配色，[外观](v2/ui/src/appearance.ts)决定卡片材质。两者共用同一套布局和控件。

- **配色**由 `html[data-theme]` 选择。当前有黑曜极夜（默认）、霜银流光、玄夜幻紫、翡翠绿茵、绯焰流火、天蓝晴空。增加主题时同步 `ThemeId`、`THEMES`、配置名称的双向映射和 CSS 变量，保留旧名称的读取兼容。
- **外观**由 `Appearance.World` 映射到 `html[data-world]`。[外观弹窗](v2/ui/src/components/ThemeDialog.tsx)提供 Liquid Glass（`glass`，Acrylic）和 Fluent Mica（`fluent`，Mica）。`GlassTint` 取 0–100 的整数，默认 50。预览只改当前显示，取消要还原，保存成功后再记住选择。
- **样式**集中在 [index.css](v2/ui/src/index.css)。先复用现有类，缺少合适的样式时再按用途选变量。页面里避免直接写主题色值、独立模糊滤镜或针对某个主题的分支。

| 场景 | CSS 变量 |
| --- | --- |
| 窗口、卡片与内嵌区域 | `--bg`、`--card-glass`、`--surface-subtle`、`--surface-elevated` |
| 正文、说明、辅助文字 | `--text-primary`、`--text-secondary`、`--text-muted` |
| 主按钮底色与文字 | `--accent` 与 `--on-accent` 成对使用 |
| 选中、焦点、告警 | `--selection`、`--selection-edge`、`--focus-ring`、`--warn`、`--danger` |
| 分隔与圆角 | `--border`、`--border-strong`、`--card-radius`（16px）、`--control-radius`（10px） |

主导航切页用 150ms 淡入、上移 8px。`PageContainer` 的直接子卡片入场用 280ms，相邻卡片错开 40ms。新增动效沿用[动效设置](v2/ui/src/motion.tsx)，优先改变透明度和位移，避免逐帧重排整页。关闭动画后直接呈现最终状态，[七天趋势](v2/ui/src/components/WeekChart.tsx)仍应能拖动查看数据。

## 窄窗与高 DPI

[主窗口](v2/src-tauri/tauri.conf.json)默认 **1280 × 800**，最小 **720 × 680**，均为逻辑尺寸。游戏画面分辨率独立设置。[主导航和挂机布局](v2/ui/src/index.css)按窗口宽度调整，卡片内部按实际可用宽度调整。

| 判断范围 | 当前布局 |
| --- | --- |
| 窗口 ≤ 1120px | 精简标题栏运行信息，挂机左栏收为图标。 |
| 窗口 ≤ 800px | 挂机模块改为顶部网格并恢复文字，内容与侧栏纵向排列。`BotPage` 的 `compact` 判断与 CSS 同步。 |
| 窗口 ≤ 770px | 隐藏应用标题文字，给主导航和窗口按钮留空间。 |
| 窗口 < 64rem | [工具与关于](v2/ui/src/pages/tools.css)的侧栏改为可横向滚动的导航。 |
| `tools` 内容区 | ≥ 56rem 时相邻的 `.tools-half` 卡片可并排，其余卡片通栏。≤ 34rem 时搜索框独占一行。 |
| [`run` 操作区](v2/ui/src/pages/botWorkspace.css) ≤ 32rem | 静音控件换行，隐藏装饰图标，操作按钮分配剩余空间。 |

缩窄时先换行、收起次要信息，再考虑截断。给弹性子项留出收缩空间（`min-w-0`），长错误允许换行，截断的日志要能查看全文。保留主操作、停止入口和焦点轮廓。

## 设置与运行状态

### 增加一个设置项

「按键模式」定义在 [general.tsx](v2/ui/src/pages/settings/general.tsx)。[工具页](v2/ui/src/pages/ToolsPage.tsx)根据行 ID `menu-input-pace` 把它放在「手柄与输入」（`pad`）下。判断是否改动和恢复默认时，设置页通过 `paths` 找到 `Timing.MenuInputPace`。

1. 在[所属分组](v2/ui/src/pages/settings/)声明行、搜索词、控件和相关配置路径。核对 [helpers.ts](v2/ui/src/pages/settings/helpers.ts) 中的 `ROW_TAB`、`TAB_NAMES` 和 `SCHEMA_DEFAULTS`，让搜索跳转、「仅看本次修改」和恢复默认指向同一项。
2. 新增配置字段时对照[前端类型](v2/ui/src/api/config.ts)和 [Rust 配置](v2/crates/v2-core/src/config/sections.rs)，核对类型、取值范围和[旧配置兼容测试](v2/crates/v2-core/src/config/tests.rs)。
3. 沿用[设置页](v2/ui/src/pages/SettingsPage.tsx)的草稿与自动保存。连续编辑时合并改动，旧请求返回不能覆盖新输入。读取失败时提供重试，避免用默认值覆盖用户配置。

### 显示异步结果

- 用「正在检测」「未找到游戏窗口」「检测失败」区分等待、有效结果和异常。报错时说明影响和下一步，例如「设置未保存，请检查数值后重试」。
- 提交期间防止重复触发。轮询按需复用[可见性调度](v2/ui/src/visibilityInterval.ts)、[串行请求](v2/ui/src/serialPolling.ts)或[过期结果保护](v2/ui/src/guardedPolling.ts)。快速切页或切换会话后，旧结果不能覆盖当前状态。
- 反馈页说明将收集的内容，保留「生成带图反馈包」和「仅生成文字报告」两种选择。提醒用户分享前检查账号信息。演示和回归使用脱敏样本，原始诊断包留在本机。

## 按改动验收

前端改动在 [v2/ui/](v2/ui/) 运行 `node --test` 和 `npm run build`，缺少依赖时先执行 `npm ci`。按影响范围选取下列场景。

| 改动 | 验收动作与预期 |
| --- | --- |
| 导航或任务 | 从首页进入挂机，切换模块后核对实际运行项。分别关闭、开启换号，确认两条入口指向同一个任务顺序编辑页。底栏点击一次即可进入反馈页。 |
| 布局或控件 | 在默认窗、最小窗及相关断点两侧调整宽度，检查 125% 和 150% 缩放。概览中的实时画面只出现一次，长文案不挤走按钮，键盘能打开、选择和退出下拉菜单。 |
| 主题或共享样式 | 检查六套配色与两种外观下的文字、选中、禁用和焦点。先切换并取消，确认恢复原外观。再保存并重开，确认选择已保留。关闭动效再走一次主要操作。 |
| 设置或异步数据 | 从搜索跳到目标项，连续修改后立即切页再返回。模拟加载失败、保存失败和请求乱序返回，检查修改保留、错误提示和重试。 |

`npm run dev` 可预览网页布局。[桌面模式](v2/ui/src/main.tsx)会启用透明背景，窗口材质、标题栏拖动、实际捕获和宿主调用需在 Windows 的 Tauri 窗口验收。交付时分别说明已检查的环境与仍待实测的项目。
