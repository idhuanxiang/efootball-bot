# Rust 共享组件

- **vision-core**：V2 进程内视觉基础库，提供 DXGI/WGC、图像处理与 ONNX 推理，由 v2-vision 直接链接。没有独立服务、管道、共享帧回传进程或安装步骤。
- **net-probe**：旧版独立网络解析库，V2 网络实现位于 v2-net。
- **xinput-proxy**：独立的手柄代理组件，与视觉库无关。

在仓库根目录执行（Windows）：

```powershell
$env:ORT_DYLIB_PATH = (Resolve-Path ./v2/vendor/onnxruntime.dll).Path
cargo test --locked --manifest-path rust/Cargo.toml -p vision-core --lib
cargo test --locked --manifest-path v2/Cargo.toml -p v2-vision --lib
```

旧 vision-svc.exe 独立侧车已经停用；历史源码在旧版本历史中可查。
正式九类模型与十六类候选保持隔离，不在此目录更换正式模型。
