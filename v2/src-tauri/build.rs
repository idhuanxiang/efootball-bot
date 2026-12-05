//! 构建脚本：DPI 清单 + 打包资源归位。
//!
//! 资源归位（2026-12-05）：`tauri.conf.json` 的 `bundle.resources` 原来
//! 直接指向 `../../src/EfootballBot/models/` 与 `../../tools/xinput-proxy/`，
//! 也就是**v2 的安装包依赖 C# 工程目录**——v2 单独检出、或者哪天 C# 目录
//! 挪走/改名，`tauri build` 就在打包阶段报一句语焉不详的“资源不存在”。
//! 现在改成：构建期把模型与三个 DLL 复制到 `src-tauri/resources/`
//!（gitignore，产物目录），配置只引用 v2 自己的相对路径。
//!
//! 源仍是 C# 工程里那一份（模型只训练/更新一次，不复制两份进版本库）；
//! 只有路径耦合被收进这一个函数，以后模型搬家只改这里。

use std::path::{Path, PathBuf};

fn main() {
    stage_resources();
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

/// 把打包要用的模型与 DLL 复制到 `src-tauri/resources/`。
///
/// 只做「缺了才复制 / 大小变了才覆盖」，同一份源重复构建不会反复搬 35MB。
/// 源目录找不到时只告警不中断：`cargo check` 不该因为资源缺失而失败，
/// 真正打不出包时 `tauri build` 会在打包阶段点名缺哪个文件。
fn stage_resources() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let Some(v2) = manifest.parent() else {
        return;
    };
    let Some(repo) = v2.parent() else {
        return;
    };
    let stage = manifest.join("resources");

    // 模型（C# 工程是唯一真源；这里只搬路径，不产生第二份维护点）。
    stage_dir(
        &repo.join("src/EfootballBot/models/v6"),
        &stage.join("models/v6"),
    );
    stage_dir(
        &repo.join("src/EfootballBot/models/yolo"),
        &stage.join("models/yolo"),
    );

    // 运行时 DLL：ORT / ViGEm 走 v2 自己的 vendor，手柄代理走 tools。
    stage_file(
        &v2.join("vendor/onnxruntime.dll"),
        &stage.join("onnxruntime.dll"),
    );
    stage_file(
        &v2.join("vendor/vigem_client.dll"),
        &stage.join("vigem_client.dll"),
    );
    stage_file(
        &repo.join("tools/xinput-proxy/xinput1_3.dll"),
        &stage.join("xinput1_3.dll"),
    );
    stage_file(
        &repo.join("tools/xinput-proxy/xinput1_4.dll"),
        &stage.join("xinput1_4.dll"),
    );
}

fn stage_dir(src: &Path, dst: &Path) {
    println!("cargo:rerun-if-changed={}", src.display());
    if !src.is_dir() {
        println!(
            "cargo:warning=打包资源源目录不存在：{}（安装包里的模型会缺文件）",
            src.display()
        );
        return;
    }
    if let Err(e) = copy_dir_if_needed(src, dst) {
        println!("cargo:warning=复制模型目录失败 {}：{e}", src.display());
    }
}

fn copy_dir_if_needed(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_if_needed(&from, &to)?;
        } else {
            copy_file_if_needed(&from, &to)?;
        }
    }
    Ok(())
}

fn stage_file(src: &Path, dst: &Path) {
    println!("cargo:rerun-if-changed={}", src.display());
    if !src.is_file() {
        println!(
            "cargo:warning=打包资源不存在：{}（安装包会缺这个文件）",
            src.display()
        );
        return;
    }
    if let Err(e) = copy_file_if_needed(src, dst) {
        println!("cargo:warning=复制 {} 失败：{e}", src.display());
    }
}

/// 目标不存在或大小不同才复制（模型文件改版必定大小不同）。
fn copy_file_if_needed(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let (Ok(a), Ok(b)) = (std::fs::metadata(src), std::fs::metadata(dst)) {
        if a.len() == b.len() {
            return Ok(());
        }
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(src, dst).map(|_| ())
}
