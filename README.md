# eFootball Bot V2

面向 Steam 国际服的非官方 Windows 挂机助手。V2 主程序使用 Rust / Tauri，界面使用 React / TypeScript。

- [下载最新版本](https://github.com/idhuanxiang/efootball-bot/releases/latest) · [更新说明](CHANGELOG.md)
- [V2 源码](v2/) · [V2 开发分支](https://github.com/idhuanxiang/efootball-bot/tree/v2-tauri)
- [旧 C#/WPF 版源码](https://github.com/idhuanxiang/efootball-bot/tree/c-legacy) · [C 版 v1.3.9 下载](https://github.com/idhuanxiang/efootball-bot/releases/tag/v1.3.9)

## 开发与兼容性

Windows 10/11 x64。前端在 `v2/ui`，执行 `npm ci` 后可用 `npm run build` 进行类型检查和构建。Rust 工作区从仓库根目录使用 `cargo check --locked --manifest-path v2/Cargo.toml --workspace` 检查，完整测试由 [V2 CI](.github/workflows/v2-ci.yml) 运行。

共享模型、识别测试截图、抓屏底层和差量补丁工具保留在原路径，供 V2 构建和测试使用。根目录的 `update/` 仍服务旧 C 版客户端，不是 V2 的更新渠道。

## 使用须知

本项目与 KONAMI 及 eFootball 官方无关，仅供个人学习使用。自动化可能触发游戏处罚，使用前请自行了解相关规则。项目免费，禁止售卖与付费分发。详见 [许可](LICENSE) 和 [免责声明](DISCLAIMER.md)。
