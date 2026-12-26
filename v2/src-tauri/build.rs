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

#[cfg(not(test))]
mod model_integrity;

#[cfg(not(test))]
fn verify_official_yolo(repo: &Path) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    for (name, expected) in [
        ("yolo26n.onnx", model_integrity::YOLO_ONNX_SHA256),
        ("classes.txt", model_integrity::YOLO_CLASSES_SHA256),
    ] {
        let path = repo.join("src/EfootballBot/models/yolo").join(name);
        let bytes = std::fs::read(&path).map_err(|e| format!("read official YOLO {name}: {e}"))?;
        let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if got != expected {
            return Err(format!("official YOLO {name} SHA-256 mismatch: expected {expected}, got {got}"));
        }
    }
    Ok(())
}

/// `#[cfg(not(test))]`：`#[cfg(test)]` 单测用 `rustc --test build.rs` 跑，
/// 那时没有 tauri-build 可链接——单测只覆盖纯函数（复制/比对/剪枝），
/// 不走构建入口。
#[cfg(not(test))]
fn native_mingw_manifest() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.ends_with("-windows-gnu") || std::env::var("HOST").as_deref() != Ok(&target) {
        return;
    }
    let linker = std::env::var("RUSTC_LINKER").unwrap_or_else(|_| "gcc".into());
    let name = std::path::Path::new(&linker).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if name != "gcc" && !name.ends_with("-gcc") { return; }
    let Ok(output) = std::process::Command::new(&linker).arg("-dumpspecs").output() else { return };
    if !output.status.success() { return; }
    let specs = String::from_utf8_lossy(&output.stdout);
    let mut lines = specs.lines();
    if !lines.any(|line| line == "*endfile:") { return; }
    let Some(end) = lines.next() else { return };
    let default = "%{!shared:%:if-exists(default-manifest.o%s)}";
    if !end.contains(default) || !end.contains("crtend.o") { return; }
    let path = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tauri-manifest.specs");
    std::fs::write(&path, format!("*endfile:\n{}\n\n", end.replace(default, "")))
        .expect("write local MinGW manifest override");
    println!("cargo:rustc-link-arg=-specs={}", path.display());
}

#[cfg(not(test))]
fn main() {
    println!("cargo:rustc-check-cfg=cfg(bundled_directml)");
    println!("cargo:rustc-check-cfg=cfg(bundled_viiper)");
    stage_resources();
    // Pin both packaging formats to the bytes staged for this host.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && (std::env::var("PROFILE").as_deref() == Ok("release")
            || std::env::var_os("CARGO_FEATURE_EMBED_RESOURCES").is_some())
    {
        use sha2::{Digest, Sha256};
        let stage = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("resources");
        for (name, key) in [("xinput1_3.dll", "PAD13_SHA"), ("xinput1_4.dll", "PAD14_SHA")] {
            let bytes = std::fs::read(stage.join(name)).expect("missing staged XInput DLL");
            let digest: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
            println!("cargo:rustc-env={key}={digest}");
        }
    }
    if std::env::var_os("CARGO_FEATURE_EMBED_RESOURCES").is_some() {
        let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
        let stage = manifest.join("resources");
        let changelog = manifest
            .parent()
            .and_then(|v2| v2.parent())
            .map(|repo| repo.join("CHANGELOG.md"));
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        pack_embedded_resources(&stage, changelog.as_deref(), &out_dir);
    }
    // PerMonitorV2 DPI 清单（`app.manifest`）：嵌进 Windows exe。
    // 注意：`app_manifest()` 要的是清单内容本身，不是文件路径——传
    // `"app.manifest"` 只会把这 13 个字符当成清单，是错的；这里用
    // `include_str!` 读入文件内容（tauri-build 文档的推荐写法）。
    // `try_build` 内部只在 target 含 windows 时才写清单资源，Linux 目标
    // 不受影响，不用再包一层 cfg。
    //
    // Tauri embeds our DPI/UAC manifest. Some native MinGW distributions
    // additionally link default-manifest.o through GCC's endfile spec.
    native_mingw_manifest();
    let manifest_raw = include_str!("app.manifest");
    let manifest_xml = if std::env::var("PROFILE").as_deref() == Ok("release") {
        manifest_raw.to_string()
    } else {
        manifest_raw.replace("level=\"requireAdministrator\"", "level=\"asInvoker\"")
    };
    println!("cargo:rerun-if-env-changed=PROFILE");
    tauri_build::try_build(
        tauri_build::Attributes::new().windows_attributes(
            tauri_build::WindowsAttributes::new_without_app_manifest()
                .app_manifest(manifest_xml),
        ),
    )
    .expect("tauri build failed");
}

const REQUIRED_RESOURCES: &[(&str, &str)] = &[
    ("src/EfootballBot/models/v6/PP-OCRv6_det_small.onnx", "models/v6/PP-OCRv6_det_small.onnx"),
    ("src/EfootballBot/models/v6/PP-OCRv6_rec_small.onnx", "models/v6/PP-OCRv6_rec_small.onnx"),
    ("src/EfootballBot/models/v6/ppocrv6_small_dict.txt", "models/v6/ppocrv6_small_dict.txt"),
    ("src/EfootballBot/models/v6_tiny/PP-OCRv6_det_tiny.onnx", "models/v6_tiny/PP-OCRv6_det_tiny.onnx"),
    ("src/EfootballBot/models/v6_tiny/PP-OCRv6_rec_tiny.onnx", "models/v6_tiny/PP-OCRv6_rec_tiny.onnx"),
    ("src/EfootballBot/models/v6_tiny/ppocrv6_tiny_dict.txt", "models/v6_tiny/ppocrv6_tiny_dict.txt"),
    ("src/EfootballBot/models/yolo/yolo26n.onnx", "models/yolo/yolo26n.onnx"),
    ("src/EfootballBot/models/yolo/classes.txt", "models/yolo/classes.txt"),
    ("v2/vendor/onnxruntime.dll", "onnxruntime.dll"),
    ("tools/xinput-proxy/xinput1_3.dll", "xinput1_3.dll"),
    ("tools/xinput-proxy/xinput1_4.dll", "xinput1_4.dll"),
];
const VIIPER_RESOURCES: &[(&str, &str)] = &[
    ("v2/vendor/viiper-release/viiper.exe", "viiper.exe"),
    ("legal/VIIPER-LICENSE.txt", "VIIPER-LICENSE.txt"),
    ("legal/VIIPER-SOURCE.txt", "VIIPER-SOURCE.txt"),
];
const DML_RESOURCES: &[(&str, &str)] = &[
    ("v2/vendor/dml-release/onnxruntime.dll", "onnxruntime.dll"),
    ("v2/vendor/dml-release/DirectML.dll", "DirectML.dll"),
    ("v2/vendor/dml-release/onnxruntime_providers_shared.dll", "onnxruntime_providers_shared.dll"),
    ("v2/vendor/dml-release/ONNXRuntime-LICENSE.txt", "ONNXRuntime-LICENSE.txt"),
    ("v2/vendor/dml-release/ONNXRuntime-ThirdPartyNotices.txt", "ONNXRuntime-ThirdPartyNotices.txt"),
    ("v2/vendor/dml-release/DirectML-LICENSE.txt", "DirectML-LICENSE.txt"),
    ("v2/vendor/dml-release/DirectML-ThirdPartyNotices.txt", "DirectML-ThirdPartyNotices.txt"),
];
const INT8_RESOURCES: &[(&str, &str)] = &[
    ("src/EfootballBot/models/v6/int8/PP-OCRv6_det_small_int8.onnx", "models/v6/int8/PP-OCRv6_det_small_int8.onnx"),
    ("src/EfootballBot/models/v6/int8/PP-OCRv6_rec_small_int8.onnx", "models/v6/int8/PP-OCRv6_rec_small_int8.onnx"),
];

fn validate_release_input(path: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Read};
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() || meta.len() == 0 {
        return Err(Error::new(ErrorKind::InvalidData, "must be a nonempty regular file"));
    }
    let mut header = [0u8; 64];
    let mut file = std::fs::File::open(path)?;
    let read = file.read(&mut header)?;
    if header[..read].starts_with(b"version https://git-lfs.github.com/spec/v1") {
        return Err(Error::new(ErrorKind::InvalidData, "not hydrated: Git LFS pointer"));
    }
    if path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| matches!(ext, "dll" | "exe"))
        && !header[..read].starts_with(b"MZ")
    {
        return Err(Error::new(ErrorKind::InvalidData, "expected a Windows binary"));
    }
    Ok(())
}

/// Prune only build-owned staging, without following directory links. Leave only the
/// explicit manifest so old workers or unrelated files cannot enter either package.
fn prune_release_stage(
    dir: &Path, root: &Path, expected: &[PathBuf],
) -> std::io::Result<()> {
    if dir == root {
        if let Ok(meta) = std::fs::symlink_metadata(dir) {
            if !meta.file_type().is_dir() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "staging root must be a real directory"));
            }
        }
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let abs = entry.path();
        let rel = abs.strip_prefix(root).expect("stage traversal");
        let kind = entry.file_type()?;
        if kind.is_dir() && expected.iter().any(|p| p != rel && p.starts_with(rel)) {
            prune_release_stage(&abs, root, expected)?;
        } else if kind.is_file() && expected.iter().any(|p| p == rel) {
            // Expected files will be copied and verified below.
        } else if kind.is_dir() {
            std::fs::remove_dir_all(&abs)?;
        } else {
            // directory symlinks require remove_dir on Windows; never recurse into them.
            std::fs::remove_file(&abs).or_else(|err| {
                if kind.is_symlink() && cfg!(windows) { std::fs::remove_dir(&abs) } else { Err(err) }
            })?;
        }
    }
    Ok(())
}

fn stage_release_resources(repo: &Path, stage: &Path) -> Result<(), String> {
    let mut mapping = REQUIRED_RESOURCES.to_vec();
    if INT8_RESOURCES.iter().any(|(src, _)| std::fs::symlink_metadata(repo.join(src)).is_ok()) {
        mapping.extend_from_slice(INT8_RESOURCES);
    }
    println!("cargo:rerun-if-env-changed=EFOOTBALL_BUNDLE_DML");
    if std::env::var_os("EFOOTBALL_BUNDLE_DML").is_some() {
        mapping.retain(|(_, dst)| *dst != "onnxruntime.dll");
        mapping.extend_from_slice(DML_RESOURCES);
        println!("cargo:rustc-cfg=bundled_directml");
    }
    println!("cargo:rerun-if-env-changed=EFOOTBALL_BUNDLE_VIIPER");
    if std::env::var_os("EFOOTBALL_BUNDLE_VIIPER").is_some() {
        mapping.extend_from_slice(VIIPER_RESOURCES);
        #[cfg(not(test))]
        {
            use sha2::{Digest, Sha256};
            let exe = repo.join(VIIPER_RESOURCES[0].0);
            let bytes = std::fs::read(&exe).map_err(|e| format!("read VIIPER: {e}"))?;
            let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            if hash != "813509c17016934e0ed9349c4ff03ab1ad8ba23503aa8c3a9c1b4120f4abdd7f" {
                return Err("bundled VIIPER SHA-256 mismatch".into());
            }
        }
        println!("cargo:rustc-cfg=bundled_viiper");
    }
    for (src, _) in REQUIRED_RESOURCES.iter().chain(INT8_RESOURCES).chain(DML_RESOURCES).chain(VIIPER_RESOURCES) {
        println!("cargo:rerun-if-changed={}", repo.join(src).display());
    }
    let changelog = repo.join("CHANGELOG.md");
    println!("cargo:rerun-if-changed={}", changelog.display());
    validate_release_input(&changelog).map_err(|e| format!("CHANGELOG.md: {e}"))?;
    for (src, _) in &mapping {
        validate_release_input(&repo.join(src)).map_err(|e| format!("{src}: {e}"))?;
    }
    // Both the release source and official recovery manifest must agree.
    // The staging loop below additionally verifies exact staged bytes.
    #[cfg(not(test))]
    verify_official_yolo(repo)?;
    std::fs::create_dir_all(stage).map_err(|e| format!("create resource staging: {e}"))?;
    let expected: Vec<_> = mapping.iter().map(|(_, dst)| PathBuf::from(dst)).collect();
    prune_release_stage(stage, stage, &expected).map_err(|e| format!("clean resource staging: {e}"))?;
    for (src, dst) in mapping {
        let source = repo.join(src);
        let target = stage.join(dst);
        copy_file_if_needed(&source, &target).map_err(|e| format!("copy {src}: {e}"))?;
        let source_bytes = std::fs::read(&source).map_err(|e| format!("verify {src}: {e}"))?;
        let staged_bytes = std::fs::read(&target).map_err(|e| format!("verify {dst}: {e}"))?;
        if source_bytes != staged_bytes {
            return Err(format!("staged bytes do not match {src}"));
        }
    }
    Ok(())
}

/// 把打包要用的模型与 DLL 复制到 `src-tauri/resources/`。
///
/// 只做「内容一致才跳过」：大小相同且逐字节相同才不复制；
/// 模型/DLL 改版后字节数恰好不变时，旧实现（只比大小）会静默打包旧文件（P1-15）。
/// 暂存目录里源已删除的残留文件会被剪掉（同上）。
fn stage_resources() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let Some(v2) = manifest.parent() else {
        return;
    };
    let Some(repo) = v2.parent() else {
        return;
    };
    let stage = manifest.join("resources");

    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    if windows && release {
        stage_release_resources(repo, &stage).unwrap_or_else(|why| panic!("发布打包资源不完整或校验失败：{why}"));
        return;
    }

    // 模型（C# 工程是唯一真源；这里只搬路径，不产生第二份维护点）。
    stage_dir(
        &repo.join("src/EfootballBot/models/v6"),
        &stage.join("models/v6"),
    );
    // P2-3：Tiny 档模型（三件套；缺失时 `Vision::from_models_dir` 回退 Small，
    // 但打包时源目录缺失即构建失败——见 `stage_dir` 的注释）。
    stage_dir(
        &repo.join("src/EfootballBot/models/v6_tiny"),
        &stage.join("models/v6_tiny"),
    );
    stage_dir(
        &repo.join("src/EfootballBot/models/yolo"),
        &stage.join("models/yolo"),
    );

    // 运行时 DLL：ORT 走 v2 自己的 vendor，手柄代理走 tools。
    stage_file(
        &v2.join("vendor/onnxruntime.dll"),
        &stage.join("onnxruntime.dll"),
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

/// 暂存一个模型目录。源目录是版本库里的固定内容，`tauri.conf.json` 的
/// `bundle.resources` 也声明了它——缺了就是检出不完整/路径被改：
/// 继续构建只会打一个缺模型的包（且打包阶段的报错语焉不详），因此直接
/// 让构建失败并点名缺哪个目录，而不是只告警。
fn stage_dir(src: &Path, dst: &Path) {
    println!("cargo:rerun-if-changed={}", src.display());
    if !src.is_dir() {
        panic!(
            "打包资源源目录不存在：{}（安装包里的模型会缺文件；请确认 C# 工程目录完整，或检查 build.rs 里的源路径）",
            src.display()
        );
    }
    if let Err(e) = copy_dir_if_needed(src, dst) {
        panic!("复制模型目录失败 {}：{e}", src.display());
    }
}

fn copy_dir_if_needed(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    let mut src_names = std::collections::HashSet::new();
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        src_names.insert(entry.file_name());
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_if_needed(&from, &to)?;
        } else {
            copy_file_if_needed(&from, &to)?;
        }
    }
    // 剪掉暂存目录里源已删除的残留文件：否则删掉的模型会继续进安装包。
    for entry in std::fs::read_dir(dst)? {
        let entry = entry?;
        if !src_names.contains(&entry.file_name()) {
            let p = entry.path();
            if p.is_dir() {
                std::fs::remove_dir_all(&p)?;
            } else {
                std::fs::remove_file(&p)?;
            }
        }
    }
    Ok(())
}

/// 暂存一个 DLL。`v2/vendor/*.dll` 与 `tools/xinput-proxy/*.dll` 都
/// **不在版本库里**（本地构建/拷入的产物，全新检出里没有），`cargo check`
/// 必须在没有它们的情况下也能跑——缺了只告警（文案点明安装包会缺这个文件），
/// 真正打包时 `tauri build` 会在资源阶段再拦一次。
fn stage_file(src: &Path, dst: &Path) {
    println!("cargo:rerun-if-changed={}", src.display());
    if !src.is_file() {
        println!(
            "cargo:warning=打包资源不存在：{}（安装包会缺这个文件；DLL 是本地产物，不在版本库里——全新检出需先构建/拷入，见 build.rs 注释）",
            src.display()
        );
        return;
    }
    if let Err(e) = copy_file_if_needed(src, dst) {
        println!("cargo:warning=复制 {} 失败：{e}", src.display());
    }
}

/// 将 `src-tauri/resources/` 下全部文件及 `CHANGELOG.md` 打包成确定性 zip，
/// 供 `embed-resources` feature 通过 `include_bytes!` 内嵌进单文件 exe。
#[cfg(not(test))]
fn pack_embedded_resources(stage: &Path, changelog: Option<&Path>, out_dir: &Path) {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    collect_files_rel(stage, stage, &mut entries);
    // Defensive filter: the V2 package uses in-process vision. Never embed a
    // standalone worker left behind when reusing a staging directory.
    entries.retain(|(rel, _)| {
        !rel.starts_with("simd-paddle/")
            && !rel.starts_with("models/v5/")
            && !rel.eq_ignore_ascii_case("vision-svc.exe")
            && !rel.eq_ignore_ascii_case("vigem_client.dll")
            && !rel.eq_ignore_ascii_case("ViGEmBusSetup.exe")
    });
    if let Some(cl) = changelog {
        println!("cargo:rerun-if-changed={}", cl.display());
        if cl.is_file() {
            entries.push(("CHANGELOG.md".to_string(), cl.to_path_buf()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let zip_path = out_dir.join("embedded_resources.zip");
    let sha_path = out_dir.join("embedded_resources.sha256");

    let file = std::fs::File::create(&zip_path).expect("create embedded_resources.zip");
    let mut writer = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());

    let mut buf = Vec::new();
    for (rel, abs) in &entries {
        writer.start_file(rel, opts).expect("zip start_file");
        buf.clear();
        std::fs::File::open(abs)
            .and_then(|mut f| f.read_to_end(&mut buf))
            .expect("read staged resource");
        writer.write_all(&buf).expect("zip write_all");
    }
    writer.finish().expect("zip finish");

    let zip_bytes = std::fs::read(&zip_path).expect("read embedded_resources.zip");
    let digest = Sha256::digest(&zip_bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(&sha_path, hex).expect("write embedded_resources.sha256");
}

#[cfg(not(test))]
fn collect_files_rel(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files_rel(root, &p, out);
        } else if p.is_file() {
            if let Ok(rel) = p.strip_prefix(root) {
                let norm = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((norm, p));
            }
        }
    }
}

/// 内容一致才跳过复制：大小不同直接复制；大小相同再逐字节比对——
/// 只比大小会在“同尺寸不同内容”时静默打包旧文件（P1-15：模型/DLL
/// 改版后字节数恰好不变，安装包与源码不一致且全程无报错）。
/// 不依赖大小或 mtime；模型 35MB 量级，大小相同时读两遍可接受。
fn copy_file_if_needed(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let (Ok(a), Ok(b)) = (std::fs::metadata(src), std::fs::metadata(dst)) {
        if a.len() == b.len() {
            let same = std::fs::read(src)
                .and_then(|sa| std::fs::read(dst).map(|db| sa == db))
                .unwrap_or(false);
            if same {
                return Ok(());
            }
        }
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(src, dst).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("v2-buildrs-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copy_file_if_needed_copies_same_size_different_content() {
        let dir = tmpdir("same-size");
        let src = dir.join("a.bin");
        let dst = dir.join("b.bin");
        std::fs::write(&src, b"AAAA").unwrap();
        std::fs::write(&dst, b"BBBB").unwrap(); // 同尺寸、不同内容
        copy_file_if_needed(&src, &dst).unwrap();
        assert_eq!(
            std::fs::read(&dst).unwrap(),
            b"AAAA",
            "同尺寸不同内容必须复制，不能按大小跳过（P1-15）"
        );
        // 内容一致后再次调用不再复制（mtime 不变可佐证）。
        let before = std::fs::metadata(&dst).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        copy_file_if_needed(&src, &dst).unwrap();
        assert_eq!(
            std::fs::metadata(&dst).unwrap().modified().unwrap(),
            before,
            "内容一致时应跳过复制"
        );
        assert_eq!(std::fs::read(&dst).unwrap(), b"AAAA");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copy_file_if_needed_copies_when_missing_or_size_differs() {
        let dir = tmpdir("missing");
        let src = dir.join("a.bin");
        let dst = dir.join("sub/b.bin");
        std::fs::write(&src, b"hello").unwrap();
        copy_file_if_needed(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello");
        std::fs::write(&src, b"hello world!").unwrap(); // 大小变了
        copy_file_if_needed(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello world!");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copy_dir_prunes_stale_files() {
        let dir = tmpdir("prune");
        let src = dir.join("src");
        let dst = dir.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("keep.txt"), b"1").unwrap();
        std::fs::create_dir_all(dst.join("sub")).unwrap();
        std::fs::write(dst.join("stale.txt"), b"x").unwrap();
        std::fs::write(dst.join("sub").join("old.txt"), b"y").unwrap();
        copy_dir_if_needed(&src, &dst).unwrap();
        assert!(dst.join("keep.txt").is_file());
        assert!(!dst.join("stale.txt").exists(), "源已删的文件要剪掉");
        assert!(!dst.join("sub").exists(), "源已删的目录要剪掉");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn mock_release_sources(root: &Path) {
        for (src, _) in REQUIRED_RESOURCES {
            let path = root.join(src);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"MZ-synthetic-fixture").unwrap();
        }
        std::fs::write(root.join("CHANGELOG.md"), b"synthetic notes").unwrap();
    }

    #[test]
    fn release_never_substitutes_stale_files_for_missing_sources() {
        let root = tmpdir("release-missing");
        let stage = root.join("stage");
        mock_release_sources(&root);
        std::fs::create_dir(&stage).unwrap();
        let (src, dst) = REQUIRED_RESOURCES[0];
        std::fs::remove_file(root.join(src)).unwrap();
        let stale = stage.join(dst);
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, b"old file").unwrap();
        assert!(stage_release_resources(&root, &stage).unwrap_err().contains(src));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn release_staging_prunes_unlisted_files_and_verifies_copy() {
        let root = tmpdir("release-allowlist");
        let stage = root.join("stage");
        mock_release_sources(&root);
        std::fs::create_dir_all(stage.join("models/v6")).unwrap();
        std::fs::write(stage.join("vision-svc.exe"), b"old").unwrap();
        std::fs::write(stage.join("models/v6/unrelated"), b"old").unwrap();
        stage_release_resources(&root, &stage).unwrap();
        assert!(!stage.join("vision-svc.exe").exists());
        assert!(!stage.join("models/v6/unrelated").exists());
        for (src, dst) in REQUIRED_RESOURCES {
            assert_eq!(std::fs::read(root.join(src)).unwrap(), std::fs::read(stage.join(dst)).unwrap());
        }
        let (binary, _) = REQUIRED_RESOURCES.iter().find(|(_, dst)| dst.ends_with(".dll")).unwrap();
        std::fs::write(root.join(binary), b"version https://git-lfs.github.com/spec/v1").unwrap();
        assert!(stage_release_resources(&root, &stage).unwrap_err().contains("Git LFS pointer"));
        std::fs::remove_dir_all(root).unwrap();
    }

}
