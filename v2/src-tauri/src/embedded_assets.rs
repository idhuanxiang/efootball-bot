//! 便携单文件内嵌资源解包器（`embed-resources` feature）。
//!
//! 发布便携单文件 `EfootballBot-<ver>.exe` 时，build.rs 会把全部运行时资源
//! （`models/v6/*`、`models/v6_tiny/*`、`models/yolo/*`、`onnxruntime.dll`、
//! `xinput1_3.dll`、`xinput1_4.dll`、
//! `CHANGELOG.md`）打进 `embedded_resources.zip`。
//! Extract each resource bundle under an independent cache directory.
//! A newer executable never overwrites runtime files mapped by an older one.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static EXTRACTED_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(feature = "embed-resources")]
const EMBEDDED_ZIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded_resources.zip"));
#[cfg(feature = "embed-resources")]
const EMBEDDED_SHA256: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_resources.sha256"));

const MARKER_FILE: &str = ".embedded_bundle.sha256";
const KEEP_PREVIOUS_BUNDLES: usize = 2;
const STALE_STAGE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(3600);
const SENTINELS: &[&str] = &[
    "models/yolo/yolo26n.onnx",
    "models/v6/PP-OCRv6_det_small.onnx",
    "models/v6_tiny/PP-OCRv6_det_tiny.onnx",
    "onnxruntime.dll",
    #[cfg(bundled_directml)]
    "DirectML.dll",
    #[cfg(bundled_directml)]
    "onnxruntime_providers_shared.dll",
    #[cfg(bundled_viiper)]
    "viiper.exe",
    #[cfg(bundled_viiper)]
    "VIIPER-LICENSE.txt",
    #[cfg(bundled_viiper)]
    "VIIPER-SOURCE.txt",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "CHANGELOG.md",
];

/// 返回本次启动解包落盘的资源根目录（未开启 `embed-resources` 或未解包时返回 `None`）。
pub fn extracted_dir() -> Option<&'static Path> {
    EXTRACTED_DIR.get().map(PathBuf::as_path)
}

/// 确保随单文件内嵌的资源已解包就绪；未开启 `embed-resources` 时直接返回 `Ok(None)`。
pub fn ensure_extracted() -> Result<Option<PathBuf>, String> {
    #[cfg(feature = "embed-resources")]
    {
        let target = ensure_extracted_from_bytes(EMBEDDED_ZIP, EMBEDDED_SHA256)?;
        let _ = EXTRACTED_DIR.set(target.clone());
        Ok(Some(target))
    }
    #[cfg(all(not(feature = "embed-resources"), windows))]
    {
        let Some(resource) = portable_pe_resource()? else { return Ok(None) };
        let (zip, hash) = parse_portable_resource(resource)?;
        let target = ensure_extracted_from_bytes(zip, &hash)?;
        let _ = EXTRACTED_DIR.set(target.clone());
        Ok(Some(target))
    }
    #[cfg(all(not(feature = "embed-resources"), not(windows)))]
    {
        Ok(None)
    }
}

/// Portable packaging writes the deterministic ZIP to a named PE RCDATA
/// resource after the normal build. Installed EXEs do not contain that resource.
#[cfg(all(windows, not(feature = "embed-resources")))]
fn portable_pe_resource() -> Result<Option<&'static [u8]>, String> {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn FindResourceW(module: *mut c_void, name: *const u16, kind: *const u16) -> *mut c_void;
        fn SizeofResource(module: *mut c_void, resource: *mut c_void) -> u32;
        fn LoadResource(module: *mut c_void, resource: *mut c_void) -> *mut c_void;
        fn LockResource(resource: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
    }
    let name: Vec<u16> = "EFOOTBALL_BUNDLE_V1".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if module.is_null() { return Err(format!("GetModuleHandleW: {}", GetLastError())); }
        let resource = FindResourceW(module, name.as_ptr(), 10usize as *const u16);
        if resource.is_null() {
            let code = GetLastError();
            // ERROR_RESOURCE_TYPE_NOT_FOUND, NAME_NOT_FOUND, LANG_NOT_FOUND:
            // ordinary NSIS-installed binary has no embedded resource.
            if matches!(code, 1812..=1815) {
                return Ok(None);
            }
            return Err(format!("FindResourceW: {code}"));
        }
        let size = SizeofResource(module, resource) as usize;
        if size <= 40 || size > 512 * 1024 * 1024 + 40 {
            return Err("Invalid portable PE resource length".into());
        }
        let handle = LoadResource(module, resource);
        if handle.is_null() { return Err(format!("LoadResource: {}", GetLastError())); }
        let bytes = LockResource(handle).cast::<u8>();
        if bytes.is_null() { return Err("LockResource failed".into()); }
        // The main executable is mapped for the complete process lifetime.
        Ok(Some(std::slice::from_raw_parts(bytes, size)))
    }
}

#[cfg(any(all(windows, not(feature = "embed-resources")), test))]
fn parse_portable_resource(data: &[u8]) -> Result<(&[u8], String), String> {
    use sha2::{Digest, Sha256};
    if data.len() <= 40 || data.len() > 512 * 1024 * 1024 + 40 || &data[..8] != b"EFBZIP1\0" {
        return Err("Invalid portable PE resource header".into());
    }
    let zip = &data[40..];
    let hash = Sha256::digest(zip);
    if hash[..] != data[8..40] {
        return Err("Portable PE resource SHA-256 mismatch".into());
    }
    Ok((zip, hash.iter().map(|byte| format!("{byte:02x}")).collect()))
}

#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn bundle_cache_root() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("efootball-bot").join("bundles");
        }
    }
    std::env::temp_dir().join("efootball-bot").join("bundles")
}

#[cfg_attr(not(feature = "embed-resources"), allow(dead_code))]
fn ensure_extracted_from_bytes(zip_bytes: &[u8], expected_sha: &str) -> Result<PathBuf, String> {
    let root = bundle_cache_root();
    let target = install_bundle(&root, zip_bytes, expected_sha)?;
    prune_old_bundles(&root, &target, KEEP_PREVIOUS_BUNDLES);
    register_dll_search_dir(&target);
    Ok(target)
}

fn is_bundle_dir_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn bundle_last_used(dir: &Path) -> std::time::SystemTime {
    std::fs::metadata(dir.join(MARKER_FILE))
        .and_then(|m| m.modified())
        .or_else(|_| std::fs::metadata(dir).and_then(|m| m.modified()))
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
}

fn touch_bundle_marker(dir: &Path) {
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join(MARKER_FILE))
        .and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

/// Best-effort cleanup of old extracted portable bundles.
/// Keeps `active_dir` plus the `keep_previous` most recently used bundles.
/// Only removes a directory after an atomic rename succeeds so a bundle held
/// open by another running process is left completely intact.
fn prune_old_bundles(root: &Path, active_dir: &Path, keep_previous: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut previous: Vec<(PathBuf, String, std::time::SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == active_dir || !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if name.starts_with(".prune-") {
            let _ = std::fs::remove_dir_all(&path);
        } else if name.starts_with(".stage-") {
            let stale = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age > STALE_STAGE_MAX_AGE);
            if stale {
                let trash = root.join(format!(".prune-{name}-{}", std::process::id()));
                if std::fs::rename(&path, &trash).is_ok() {
                    let _ = std::fs::remove_dir_all(&trash);
                }
            }
        } else if is_bundle_dir_name(&name) {
            let last_used = bundle_last_used(&path);
            previous.push((path, name, last_used));
        }
    }
    previous.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));
    for (path, name, _) in previous.into_iter().skip(keep_previous) {
        let trash = root.join(format!(".prune-{name}-{}", std::process::id()));
        if std::fs::rename(&path, &trash).is_ok() {
            let _ = std::fs::remove_dir_all(&trash);
        }
    }
}

/// Publish a complete resource set at once; a previous process can keep its own DLLs mapped.
fn install_bundle(root: &Path, zip_bytes: &[u8], expected_sha: &str) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let expected = expected_sha.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid embedded bundle identifier".into());
    }
    let target = root.join(expected);
    if is_bundle_intact(&target, expected) {
        touch_bundle_marker(&target);
        return Ok(target);
    }
    std::fs::create_dir_all(root).map_err(|e| format!("Cannot create bundle cache: {e}"))?;
    let stage = loop {
        let nonce = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let p = root.join(format!(".stage-{expected}-{}-{nonce}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => break p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot stage embedded bundle: {e}")),
        }
    };
    if let Err(e) = extract_zip_to(zip_bytes, &stage, expected) {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(e);
    }
    if !is_bundle_intact(&stage, expected) {
        let _ = std::fs::remove_dir_all(&stage);
        return Err("Embedded bundle is missing required runtime files".into());
    }
    match std::fs::rename(&stage, &target) {
        Ok(()) => Ok(target),
        Err(_) if is_bundle_intact(&target, expected) => {
            let _ = std::fs::remove_dir_all(&stage);
            Ok(target)
        }
        // Do not replace a broken, locked directory. Use this verified, private copy.
        Err(_) if target.is_dir() => Ok(stage),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            Err(format!("Cannot publish embedded bundle: {e}"))
        }
    }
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
        files.push(("extra/test.txt", b"hello"));
        let zip_bytes = build_test_zip(&files);

        extract_zip_to(&zip_bytes, &dir, "deadbeef").unwrap();
        assert!(is_bundle_intact(&dir, "deadbeef"));
        assert!(!is_bundle_intact(&dir, "other_sha"));
        assert_eq!(std::fs::read(dir.join("extra/test.txt")).unwrap(), b"hello");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn new_bundle_leaves_previous_runtime_in_place() {
        let root = std::env::temp_dir().join(format!("v2-bundle-isolation-{}", std::process::id()));
        let old_hash = "1".repeat(64);
        let new_hash = "2".repeat(64);
        let files = |data: &'static [u8]| {
            SENTINELS.iter().map(|s| (*s, data)).collect::<Vec<_>>()
        };
        let old = install_bundle(&root, &build_test_zip(&files(b"old")), &old_hash).unwrap();
        let old_dll = old.join("onnxruntime.dll");
        let locked = {
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                opts.share_mode(1);
            }
            opts.open(&old_dll).unwrap()
        };
        let new_zip = build_test_zip(&files(b"new"));
        let new = install_bundle(&root, &new_zip, &new_hash).unwrap();
        assert_ne!(old, new);
        assert_eq!(std::fs::read(&old_dll).unwrap(), b"old");
        assert_eq!(std::fs::read(new.join("onnxruntime.dll")).unwrap(), b"new");
        assert_eq!(install_bundle(&root, &new_zip, &new_hash).unwrap(), new);
        drop(locked);
        let _ = std::fs::remove_dir_all(&root);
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
    #[test]
    fn portable_resource_header_verifies_exact_zip() {
        use sha2::{Digest, Sha256};
        let zip = b"synthetic ZIP";
        let mut resource = b"EFBZIP1\0".to_vec();
        resource.extend_from_slice(&Sha256::digest(zip));
        resource.extend_from_slice(zip);
        let (payload, hex) = parse_portable_resource(&resource).unwrap();
        assert_eq!(payload, zip);
        assert_eq!(hex.len(), 64);
        resource[40] ^= 1;
        assert!(parse_portable_resource(&resource).is_err());
        assert!(parse_portable_resource(b"short").is_err());
    }

    #[test]
    fn prune_old_bundles_keeps_active_and_recent_previous_and_skips_locked() {
        let root = std::env::temp_dir().join(format!("v2-bundle-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let files = |data: &'static [u8]| {
            SENTINELS.iter().map(|s| (*s, data)).collect::<Vec<_>>()
        };
        let active_sha = "a".repeat(64);
        let active = install_bundle(&root, &build_test_zip(&files(b"active")), &active_sha).unwrap();

        let base_time = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        let mut prev_dirs = Vec::new();
        for (i, ch) in ['1', '2', '3', '4'].into_iter().enumerate() {
            let sha = ch.to_string().repeat(64);
            let dir = install_bundle(&root, &build_test_zip(&files(b"prev")), &sha).unwrap();
            let marker_time = base_time + std::time::Duration::from_secs((i as u64 + 1) * 10);
            std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join(MARKER_FILE))
                .unwrap()
                .set_modified(marker_time)
                .unwrap();
            prev_dirs.push(dir);
        }

        let unrelated = root.join("user-folder");
        std::fs::create_dir_all(&unrelated).unwrap();
        let fresh_stage = root.join(".stage-live-1");
        std::fs::create_dir_all(&fresh_stage).unwrap();

        // Lock the oldest previous bundle ("1") so rename fails on Windows.
        let locked_dll = prev_dirs[0].join("onnxruntime.dll");
        let lock = {
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                opts.share_mode(1);
            }
            opts.open(&locked_dll).unwrap()
        };

        prune_old_bundles(&root, &active, 2);

        assert!(active.is_dir(), "active bundle must remain");
        assert!(prev_dirs[3].is_dir(), "newest previous (4) must remain");
        assert!(prev_dirs[2].is_dir(), "second newest previous (3) must remain");
        assert!(!prev_dirs[1].exists(), "third newest unlocked previous (2) must be pruned");
        assert!(unrelated.is_dir(), "unrelated folder must remain");
        assert!(fresh_stage.is_dir(), "fresh stage folder must remain");
        #[cfg(windows)]
        {
            assert!(prev_dirs[0].is_dir(), "locked previous (1) must remain intact");
            assert!(prev_dirs[0].join(MARKER_FILE).is_file(), "locked marker must remain intact");
            assert!(locked_dll.is_file(), "locked dll must remain intact");
        }

        drop(lock);
        prune_old_bundles(&root, &active, 2);
        assert!(!prev_dirs[0].exists(), "previously locked (1) must be pruned after release");

        let _ = std::fs::remove_dir_all(&root);
    }

}
