fn main() {
    // PerMonitorV2 DPI 清单（`app.manifest`）：嵌进 Windows exe。
    // 注意：`app_manifest()` 要的是清单内容本身，不是文件路径——传
    // `"app.manifest"` 只会把这 13 个字符当成清单，是错的；这里用
    // `include_str!` 读入文件内容（tauri-build 文档的推荐写法）。
    // `try_build` 内部只在 target 含 windows 时才写清单资源，Linux 目标
    // 不受影响，不用再包一层 cfg。
    // 发布构建必须用 MSVC：MinGW ld 合并 .rsrc 段会失败（见包体评估 §5）；
    // CI Windows 作业用 MSVC（见 .github/workflows/v2-tauri.yml）。
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(
        tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest")),
    ))
    .expect("tauri build failed");
}
