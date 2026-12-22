# 免责声明

最后更新：2026-12-22  
适用范围：eFootball Steam 国际服 V2（Rust/Tauri 主线）

本文件是 eFootball 挂机助手（下称「本项目」）的使用条款与免责声明。**下载、安装或使用本项目，即表示你已阅读、理解并同意以下全部内容。** 若不同意，请立即停止使用并删除本项目全部文件。

---

## 一、非官方产品

本项目 Steam 国际服 V2 由 **Henry** 主导重构、开发与维护，采用 Rust、Tauri 与 React，与 KONAMI 株式会社、eFootball 官方以及任何地区的游戏代理运营方**没有任何隶属、合作、授权或背书关系**。项目中出现的「eFootball」「实况足球」等名称与标识，其商标与著作权归各自权利人所有，仅用于说明本工具的适用对象。

V2 面向 Steam 国际服，OCR 引擎为独立维护的 [GoRustOcr](https://github.com/idhuanxiang/GoRustOcr)。旧版及继承代码的历史来源、署名与适用条款仍保留于[对应项目历史声明](https://github.com/idhuanxiang/efootball-bot/blob/d481e5c76cde0a3db6fe1ea6e1030b4d4be82195/LICENSE)，不因重构而改变。

本项目不提供、不分发、不修改游戏本体及其任何资源文件，全部功能均通过识别屏幕画面与模拟输入实现。

## 二、封号风险（请务必读完）

本项目通过模拟输入与屏幕识别的方式自动操作游戏客户端，这类行为可能违反游戏的用户协议（ToS）。**使用本项目存在账号被警告、封禁、数据被清除的风险，风险与后果完全由使用者自行承担；作者不承担任何责任，也不提供申诉协助或补偿。**

请勿在主账号、付费账号或你无法承受损失风险的账号上使用。是否使用、在什么账号上使用，是使用者自己的决定。

## 三、免费与禁止转售

本项目为无偿免费作品，不含任何付费功能、激活码或会员制。

**禁止**：

- 二次售卖、付费分发，或以本项目招揽付费代练 / 代打业务
- 篡改、移除作者信息后重新发布
- 未经授权用于商业用途
- 将本项目打包进任何收费产品或服务中

引用或转载时，请注明维护者 **Henry**、项目名称及本仓库来源链接，并保留所使用代码对应的历史来源和第三方许可要求。完整使用条款见 [LICENSE](LICENSE)。

## 四、无担保

本项目按「现状」提供（AS IS），不附带任何明示或暗示的担保，包括但不限于适销性、特定用途适用性与不侵权担保。作者不保证：

- 功能持续可用——游戏改版、反作弊更新、系统或驱动变更都可能导致失效
- 识别与操作完全正确——可能出现误点、误判、卡在某个页面
- 长时间挂机的稳定性——网络、游戏服务器、系统休眠等因素都会影响结果

## 五、责任限制

在适用法律允许的最大范围内，作者不对因使用或无法使用本项目而产生的任何直接、间接、附带、特殊或后果性损失承担责任，包括但不限于：游戏账号损失、虚拟财产损失、数据丢失、设备故障、第三方索赔、利润损失。使用者应自行评估风险，并自行承担使用本项目的全部后果。

## 六、系统权限与数据

本项目需要以管理员身份运行，以便捕获游戏窗口画面并模拟手柄或键盘输入。V2 支持 WGC / DXGI 捕获、XInputProxy 输入及可选 VIIPER (USB/IP)。防火墙规则与 hosts 等网络增强功能按需手动开启，默认关闭，并提供还原入口。

程序产生的配置、日志、截图与采样帧存储于本地数据目录。自动更新、Webhook 推送、局域网监控、GitHub 访问加速等联网功能的数据流向由实际配置及启用功能决定。项目不会主动向维护者发送诊断反馈包。

反馈包可在挂机期间或事后生成，可能包含日志、环境摘要、识别决策、输入记录及选填的游戏窗口截图。生成不等同于上传；请在分享前自行检查并移除敏感内容，如账号、访问令牌或 Webhook 地址。

## 七、第三方组件

本项目使用了若干开源组件与第三方二进制（如 Rust/Tauri、React、ONNX Runtime、ort、Rayon、GoRustOcr、VIIPER (USB/IP)、可选 Npcap、FastGithub 内核、PP-OCRv6 与 YOLO26n 模型等），其版权与许可归各自项目所有，遵循其原始许可协议。若你所在地区的法律不允许本项目的部分功能（例如强制 P2P 匹配涉及的防火墙规则修改），请勿使用该部分功能——合规使用是使用者的责任。

## 八、条款变更

作者可随时更新本免责声明，更新后随仓库一并发布，不另行单独通知。继续使用即视为接受更新后的条款。

---

## English Summary

This is an unofficial, free, personal-learning project. The Steam International V2 is rebuilt and maintained by Henry using Rust, Tauri and React; applicable historical source and third-party terms are retained. It is **not affiliated with, endorsed by, or authorized by KONAMI** or any regional publisher of eFootball. Automating the game may violate its Terms of Service and **may result in your account being banned — you assume all risk**. The software is provided **"AS IS"**, without warranty of any kind. Reselling, paid redistribution, and commercial use are prohibited. The author accepts no liability for any loss arising from the use of this software. By downloading or using this software you agree to these terms.

---

*问题与反馈：[Issues](https://github.com/idhuanxiang/efootball-bot/issues) · V2 重构与维护：[Henry](https://github.com/idhuanxiang) · [完整使用条款](LICENSE)*
