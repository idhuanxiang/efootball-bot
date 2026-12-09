<div align="center">

# eFootball Bot V2

**实况足球（eFootball）Steam 国际服自动化助手**

[下载正式版](https://github.com/idhuanxiang/efootball-bot/releases/latest) · [更新说明](CHANGELOG.md) · [旧 C 版](https://github.com/idhuanxiang/efootball-bot/tree/c-legacy)

</div>

## 下载与使用

1. 打开 [GitHub Releases](https://github.com/idhuanxiang/efootball-bot/releases/latest)，下载 Windows x64 安装包 `EfootballBot-<版本>-x64-setup.exe`，也可以下载单文件便携版 `EfootballBot-<版本>.exe`。
2. 启动 Steam 国际服 eFootball 和助手。在首页检查游戏窗口、抓屏、手柄与识别是否就绪。
3. 选择模式并开始。需要排查时，可在「运行日志」切换精简、标准与详细；详细日志有识别与操作的时序信息。

## V2 有什么

| 功能 | 说明 |
| --- | --- |
| 挂机模式 | 我的联赛、周活动、AI 排位和种马模式 |
| 本地识别 | Rust 进程内运行 OCR，提供 Tiny 和 Small 两档；结合 YOLO 和画面特征判断界面 |
| 抓屏与预览 | 支持 WGC、DXGI 等抓屏方式；实时画面旁可查看运行状态与比赛统计 |
| 弹窗和回放 | 先核对当前按钮焦点再确认；回放后可提前识别新画面，不提前发下一次按键 |
| 在线更新 | 在应用内检查 V2 更新；完整改动见 [更新说明](CHANGELOG.md) |

## 仓库分支

- **`main`**：V2 主线，主程序基于 Rust / Tauri，界面基于 React / TypeScript，源码在 [`v2/`](v2/)。
- **[`v2-tauri`](https://github.com/idhuanxiang/efootball-bot/tree/v2-tauri)**：保留的 V2 开发分支。
- **[`c-legacy`](https://github.com/idhuanxiang/efootball-bot/tree/c-legacy)**：归档原 C#/WPF 版。需要旧版可下载 [v1.3.9](https://github.com/idhuanxiang/efootball-bot/releases/tag/v1.3.9)。旧客户端兼容更新清单仍留在 [`main/update/`](update/)。

## 开发

```sh
npm --prefix v2/ui ci
npm --prefix v2/ui run build
cargo check --locked --manifest-path v2/Cargo.toml --workspace
```

Windows 构建和测试以 [V2 CI](.github/workflows/v2-ci.yml) 为准。识别模型、回放测试图和差量补丁工具保留在构建需要的原路径。

## 免责与许可

这是非官方个人学习项目，与 KONAMI 或 eFootball 官方无关。使用自动化可能导致账号被处罚，请先了解游戏规则。本项目免费，禁止售卖或付费分发。见 [LICENSE](LICENSE) 与 [免责声明](DISCLAIMER.md)。
