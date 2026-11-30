# 法律与隐私

> 使用条款、风险披露、数据处理与第三方许可。**下载、安装或使用本项目，即表示你已阅读、理解并同意本页全部内容。** 若不同意，请立即停止使用并删除本项目全部文件。

**最后更新：2026-11-30 · 适用版本：v1.0.5**

---

## 一、非官方产品

本项目由个人开发者 **Henry** 独立开发与维护，与 KONAMI 株式会社、eFootball 官方以及任何地区的游戏代理运营方**没有任何隶属、合作、授权或背书关系**。文中出现的「eFootball」「实况足球」等名称与标识，其商标与著作权归各自权利人所有，仅用于说明本工具的适用对象。

本项目的原始作者为 **Dabao#1392**（[原始仓库](https://github.com/abababaaaa/efootball-bot)）；本仓库在其基础上剥离国服相关功能后，仅面向 Steam 国际服继续维护。

本项目不提供、不分发、不修改游戏本体及其任何资源文件，全部功能均通过识别屏幕画面与模拟输入实现。

---

## 二、使用条款

### 2.1 封号风险（请务必读完）

本项目通过模拟输入与屏幕识别的方式自动操作游戏客户端，这类行为可能违反游戏的用户协议（ToS）。**使用本项目存在账号被警告、封禁、数据被清除的风险，风险与后果完全由使用者自行承担；作者不承担任何责任，也不提供申诉协助或补偿。**

请勿在主账号、付费账号或你无法承受损失风险的账号上使用。是否使用、在什么账号上使用，是使用者自己的决定。

### 2.2 免费与禁止转售

本项目为无偿免费作品，不含任何付费功能、激活码或会员制。

禁止：

- 二次售卖、付费分发，或以本项目招揽付费代练 / 代打业务；
- 篡改、移除作者信息后重新发布；
- 未经授权用于商业用途，或将本项目打包进任何收费产品或服务中。

如需转载或引用，请注明原作者 **Dabao#1392** 并附[原始仓库链接](https://github.com/abababaaaa/efootball-bot)。

### 2.3 无担保

本项目按「现状」提供（AS IS），不附带任何明示或暗示的担保，包括但不限于适销性、特定用途适用性与不侵权担保。作者不保证：

- 功能持续可用——游戏改版、反作弊更新、系统或驱动变更都可能导致失效；
- 识别与操作完全正确——可能出现误点、误判、卡在某个页面；
- 长时间挂机的稳定性——网络、游戏服务器、系统休眠等因素都会影响结果。

### 2.4 责任限制

在适用法律允许的最大范围内，作者不对因使用或无法使用本项目而产生的任何直接、间接、附带、特殊或后果性损失承担责任，包括但不限于：游戏账号损失、虚拟财产损失、数据丢失、设备故障、第三方索赔、利润损失。

使用者应自行评估风险，并自行承担使用本项目的全部后果。

---

## 三、隐私与数据

### 3.1 数据存放在哪里

程序产生的配置、日志、截图与训练帧默认保存在程序目录的 `data\` 下，**不会上传到作者服务器**。各目录的用途与流向如下：

| 数据类型 | 默认位置 | 是否上传 |
| --- | --- | --- |
| 配置与账号无关的设置 | `data\config.json` | 否 |
| 运行日志 | `data\logs\` | 否 |
| 截图 / 训练帧（可选开启） | `data\samples\` | 否 |
| 反馈包（手动生成） | 由你选择保存位置 | 仅在你主动提交时 |
| Webhook / 局域网监控 | 由你的配置决定 | 由你的配置决定 |

### 3.2 不收集、不上报

程序不含统计或遥测上报；作者不收集、不经手任何使用者数据。游戏账号、密码、支付信息等敏感内容不会由本项目主动读取或上传。

### 3.3 可选联网功能

Webhook 推送、局域网监控页、自动更新检查、GitHub 访问加速与第三方镜像均属于可选功能。是否启用、填写什么地址、发送哪些内容，完全由你的配置决定；数据流向也由对应配置决定。

更新检查会访问 GitHub、Cloudflare R2 或镜像站点；连接游戏服务器产生的网络流量由游戏客户端本身发起。

### 3.4 反馈包与故障诊断

反馈包仅在用户主动生成时创建，用于排查问题。包内包含日志与脱敏后的诊断摘要；原始内存转储（可能含明文令牌或账号信息）**不会**被打入反馈包。提交前你可以自行检查并删除不希望公开的内容。

### 3.5 系统权限

本项目需要以管理员身份运行（游戏本身提权运行，否则模拟输入会被系统拦截），会读取游戏窗口画面、模拟键盘 / 手柄输入。修改 Windows 防火墙规则与 hosts 文件等网络功能默认关闭，需手动开启，且均提供一键还原。

---

## 四、第三方组件与许可

本项目使用了若干开源组件、第三方二进制与模型。其版权与许可归各自项目所有，遵循其原始许可协议。以下分组仅用于说明依赖关系，完整许可文本请见各上游仓库。

- **运行时与推理**：ONNX Runtime、RapidOcrNet、Sdcb.SimdPaddleOCR，以及 PP-OCR / YOLO 模型文件。
- **输入与画面捕获**：ViGEmBus 与 ViGEm Client（虚拟手柄）、Vortice Direct3D11 / DXGI（画面捕获）、SharpPcap（网络抓包）。
- **界面与框架**：.NET / WPF、WPF-UI，以及各主题使用的系统字体与本项目内置资源。
- **网络与加速**：FastGithub 内核（GitHub 访问加速）、Cloudflare R2（更新分发）、GitHub API 与镜像站点。

若你所在地区的法律不允许本项目的部分功能（例如修改防火墙规则或 hosts），请勿使用该部分功能——合规使用是使用者的责任。

如果你是上述组件的权利人，认为本项目对其使用方式不当，请通过[项目 Issue](https://github.com/idhuanxiang/efootball-bot/issues)与我们联系。

---

## 五、条款变更

作者可随时更新本页条款，更新后随版本一并发布，不另行单独通知。继续使用即视为接受更新后的内容。

---

## 六、联系方式

- 项目仓库：<https://github.com/idhuanxiang/efootball-bot>
- 问题反馈：<https://github.com/idhuanxiang/efootball-bot/issues>
- 版本发布：<https://github.com/idhuanxiang/efootball-bot/releases>
- 维护者：Henry　·　原始作者：Dabao#1392

---

## English Summary

This is an unofficial, free, personal-learning project. It is **not affiliated with, endorsed by, or authorized by KONAMI** or any regional publisher of eFootball. All trademarks and copyrights belong to their respective owners.

The software automates the game through screen recognition and simulated input. Such automation may violate the game's Terms of Service and **may result in your account being warned, banned, or having its data removed — you assume all risk**. Do not use it on primary, paid, or loss-sensitive accounts. The author provides no appeals assistance or compensation.

The software is provided **"AS IS"**, without warranty of any kind. To the maximum extent permitted by applicable law, the author accepts no liability for any loss arising from its use, including account loss, virtual property loss, data loss, device failure, or third-party claims.

Reselling, paid redistribution, paid boosting services, commercial use, and republishing with author information removed are prohibited. Credit the original author **Dabao#1392** when republishing.

Configuration, logs, screenshots, and training frames are stored locally under `data\`. The author does not collect or upload user data. Optional features such as webhooks, LAN monitoring, update checks, and GitHub acceleration are controlled entirely by your configuration. Diagnostics bundles are created only on request and exclude raw memory dumps.

---

> **本页为风险披露与使用说明，不构成法律意见。** 如对条款有疑问，请先停止使用并通过 Issue 联系维护者；在获得答复前，请不要继续使用本项目。
