//! 便携单文件内嵌资源解包器（`embed-resources` feature）。
//!
//! 发布便携单文件 `EfootballBot-<ver>.exe` 时，build.rs 会把全部运行时资源
//! （`models/v6/*`、`models/v6_tiny/*`、`models/yolo/*`、`onnxruntime.dll`、
//! `vigem_client.dll`、`xinput1_3.dll`、`xinput1_4.dll`、`ViGEmBusSetup.exe`、
//! `CHANGELOG.md`）打进 `embedded_resources.zip`。
//! 首次启动时按内嵌 SHA-256 校验解出到 exe 同级目录（不可写时自动回退到
//! `%LOCALAPPDATA%\efootball-bot\resources`），后续同版本启动秒级跳过。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const SIMD_SENTINELS: &[&str] = &[
    "simd-paddle/SimdPaddleWorker.exe",
    "models/v5/ch_PP-LCNet_x0_25_textline_ori_cls_mobile.onnx",
];

static EXTRACTED_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(feature = "embed-resources")]
const EMBEDDED_ZIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded_resources.zip"));
#[cfg(feature = "embed-resources")]
const EMBEDDED_SHA256: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_resources.sha256"));

const MARKER_FILE: &str = ".embedded_bundle.sha256";
const SENTINELS: &[&str] = &[
    "models/yolo/yolo26n.onnx",
    "models/v6/PP-OCRv6_det_small.onnx",
    "models/v6_tiny/PP-OCRv6_det_tiny.onnx",
    "onnxruntime.dll",
    "vigem_client.dll",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "ViGEmBusSetup.exe",
    "CHANGELOG.md",
];

/// 返回本次启动解包落盘的资源根目录（未开启 `embed-resources` 或未解包时返回 `None`）。
pub fn extracted_dir() -> Option<&'static Path> {
    EXTRACTED_DIR.get().map(PathBuf::as_path)
}

/// Resolve only app-owned bundle locations, never custom model dirs or PATH.
#[cfg(target_os = "windows")]
pub(crate) fn verified_simd_worker() -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let expected = option_env!("EFOOTBALL_SIMD_WORKER_SHA256")?;
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let dirs = [extracted_dir(), Some(exe_dir)];
    for dir in dirs.into_iter().flatten() {
        let path = dir.join("simd-paddle").join("SimdPaddleWorker.exe");
        let Ok(file) = std::fs::File::open(&path) else { continue };
        let mut digest = Sha256::new();
        let mut bytes = 0;
        let mut buf = [0; 65536];
        let mut file = file.take(96 * 1024 * 1024);
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    digest.update(&buf[..n]);
                    bytes += n;
                }
                Err(_) => { bytes = 0; break; }
            }
        }
        if bytes > 0 && bytes < 96 * 1024 * 1024 {
            let hex: String = digest.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if hex == expected {
                return Some(path);
            }
        }
    }
    None
}

/// 确保随单文件内嵌的资源已解包就绪；未开启 `embed-resources` 时直接返回 `Ok(None)`。
pub fn ensure_extracted() -> Result<Option<PathBuf>, String> {
    #[cfg(feature = "embed-resources")]
    {
        let target = ensure_extracted_from_bytes(EMBEDDED_ZIP, EMBEDDED_SHA256)?;
        let _ = EXTRACTED_DIR.set(target.clone());
        Ok(Some(target))
    }
    #[cfg(not(feature = "embed-resources"))]
    {
        Ok(None)
    }
}

#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn fallback_resources_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("efootball-bot").join("resources");
        }
    }
    std::env::temp_dir().join("efootball-bot").join("resources")
}

#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn ensure_extracted_from_bytes(zip_bytes: &[u8], expected_sha: &str) -> Result<PathBuf, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let expected = expected_sha.trim();

    if let Some(ref dir) = exe_dir {
        if is_bundle_intact(dir, expected) {
            return Ok(dir.clone());
        }
        if extract_zip_to(zip_bytes, dir, expected).is_ok() {
            return Ok(dir.clone());
        }
    }

    let fb = fallback_resources_dir();
    if is_bundle_intact(&fb, expected) {
        register_dll_search_dir(&fb);
        return Ok(fb);
    }
    extract_zip_to(zip_bytes, &fb, expected)?;
    register_dll_search_dir(&fb);
    Ok(fb)
}

#[cfg(target_os = "windows")]
#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn register_dll_search_dir(dir: &Path) {
    use std::os::windows::ffi::OsStrExt;

    extern "system" {
        fn SetDllDirectoryW(lpPathName: *const u16) -> i32;
    }

    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = SetDllDirectoryW(wide.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn register_dll_search_dir(_dir: &Path) {}

fn is_bundle_intact(dir: &Path, expected_sha: &str) -> bool {
    let Ok(marker) = std::fs::read_to_string(dir.join(MARKER_FILE)) else {
        return false;
    };
    if marker.trim() != expected_sha.trim() {
        return false;
    }
    SENTINELS.iter().all(|rel| dir.join(rel).is_file())
        && (option_env!("EFOOTBALL_SIMD_WORKER_SHA256").is_none()
            || SIMD_SENTINELS.iter().all(|rel| dir.join(rel).is_file()))
}

fn safe_rel_path(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::Normal(s) => clean.push(s),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn extract_zip_to(zip_bytes: &[u8], target_dir: &Path, expected_sha: &str) -> Result<(), String> {
    use std::io::Read;

    std::fs::create_dir_all(target_dir)
        .map_err(|e| format!("创建资源目录失败 {}：{e}", target_dir.display()))?;

    let cursor = std::io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| format!("读取内嵌资源包失败：{e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取内嵌条目 #{i} 失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        let entry_name = entry
            .name()
            .map_err(|e| format!("读取内嵌条目路径失败：{e}"))?
            .into_owned();
        let Some(rel) = safe_rel_path(&entry_name) else {
            return Err(format!("内嵌资源包包含非法路径：{entry_name}"));
        };
        let dst = target_dir.join(rel);
        let mut content = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut content)
            .map_err(|e| format!("解压 {entry_name} 失败：{e}"))?;

        if let Ok(meta) = std::fs::metadata(&dst) {
            if meta.len() == content.len() as u64 {
                if let Ok(existing) = std::fs::read(&dst) {
                    if existing == content {
                        continue;
                    }
                }
            }
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录失败 {}：{e}", parent.display()))?;
        }
        std::fs::write(&dst, &content)
            .map_err(|e| format!("写入资源失败 {}：{e}", dst.display()))?;
    }

    std::fs::write(target_dir.join(MARKER_FILE), expected_sha.trim())
        .map_err(|e| format!("写入资源校验标记失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_test_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in files {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn extract_zip_writes_sentinels_and_skips_when_intact() {
        let dir = std::env::temp_dir().join(format!("v2-embed-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut files: Vec<(&str, &[u8])> = SENTINELS.iter().map(|s| (*s, b"ok" as &[u8])).collect();
        if option_env!("EFOOTBALL_SIMD_WORKER_SHA256").is_some() {
            files.extend(SIMD_SENTINELS.iter().map(|s| (*s, b"ok" as &[u8])));
        }
        files.push(("extra/test.txt", b"hello"));
        let zip_bytes = build_test_zip(&files);

        extract_zip_to(&zip_bytes, &dir, "deadbeef").unwrap();
        assert!(is_bundle_intact(&dir, "deadbeef"));
        assert!(!is_bundle_intact(&dir, "other_sha"));
        assert_eq!(std::fs::read(dir.join("extra/test.txt")).unwrap(), b"hello");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn extract_zip_rejects_path_traversal() {
        let dir = std::env::temp_dir().join(format!("v2-embed-trav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let zip_bytes = build_test_zip(&[("../evil.txt", b"bad")]);
        let err = extract_zip_to(&zip_bytes, &dir, "sha").unwrap_err();
        assert!(err.contains("非法路径"), "unexpected err: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }
}
