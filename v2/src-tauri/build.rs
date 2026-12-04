fn main() {
    // PerMonitorV2 DPI 清单（`app.manifest`）：嵌进 Windows exe。
    // 注意：`app_manifest()` 要的是清单内容本身，不是文件路径——传
    // `"app.manifest"` 只会把这 13 个字符当成清单，是错的；这里用
    // `include_str!` 读入文件内容（tauri-build 文档的推荐写法）。
    // `try_build` 内部只在 target 含 windows 时才写清单资源，Linux 目标
    // 不受影响，不用再包一层 cfg。
    //
    // 任务 9（MinGW 双 manifest 告警 `ld.exe: .rsrc merge failure:
    // multiple non-default manifests`，exe 里 2 份 RT_MANIFEST）：
    // 逐项排除后，第二份清单不在本仓库——
    // - tauri.conf.json 没有 windows 清单配置（bundle.windows 只有 nsis）；
    // - 工作区只有一个 build.rs，没有别的嵌资源代码；依赖树里只有
    //   tauri-winres 嵌资源（tauri/wry/tao/webview2-com 均无 build.rs
    //   资源操作），embed-resource 3.0.12 本身不注入默认清单
    //  （`manifest_required()` 只是 Result 门，不补清单）；
    // - tauri-build 2.8.0 的 `WindowsAttributes::new()` 自带一份默认清单，
    //   但 `app_manifest()` 是覆盖式赋值（setter 直接换掉 `Some`），
    //   不是追加——生成的 resource.rc 里只有一份 `1 24`；
    //   这里仍用 `new_without_app_manifest()` 起手，明说“只要我们这一份”，
    //   防以后 tauri-build 改语义时默认清单又悄悄回来。
    // 实测（2026-12-04，本机真 MinGW 交叉构建）：
    // `cargo build --target x86_64-pc-windows-gnu` 链接成功，产出 exe
    // 的 .rsrc 里 Type 24 只有 1 个叶节点（id 1），内容逐字就是
    // app.manifest（PerMonitorV2 + dpiAware true/pm + asInvoker +
    // Common-Controls v6 + Win10/11 supportedOS）。
    // 同一份资源对象被链接两次时 ld 会报出完全相同的报错（已用 windres
    // + gcc 单独复现），所以历史上的“2 份”最可能是某次构建把资源链了
    // 两次（例如陈旧 OUT_DIR 的 resource.lib 被重复引用），不是两份
    // 不同的清单——当前链路只有一次 `cargo:rustc-link-arg`，已无此问题。
    // 发布构建必须用 MSVC 工具链：MinGW ld 合并 .rsrc 段会失败（见包体评估 §5）；
    // CI Windows 作业用 MSVC（见 .github/workflows/v2-tauri.yml）。
    tauri_build::try_build(
        tauri_build::Attributes::new().windows_attributes(
            tauri_build::WindowsAttributes::new_without_app_manifest()
                .app_manifest(include_str!("app.manifest")),
        ),
    )
    .expect("tauri build failed");
}
