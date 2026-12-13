/// Initialize once before parallel screenshot tests load ONNX Runtime.
pub fn ensure_ort_dylib() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        if std::env::var_os("ORT_DYLIB_PATH").is_some() {
            return;
        }
        #[cfg(windows)]
        let candidate = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/onnxruntime.dll");
        #[cfg(not(windows))]
        let candidate = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join(".cache/ort-1.31.0-linux-x64/lib/libonnxruntime.so");
        if candidate.is_file() {
            std::env::set_var("ORT_DYLIB_PATH", candidate);
        }
    });
}

/// Resolve the 3-frame item scroll directory: `ITEM_FRAMES` env var first, then
/// the repo-local drop-in folder `tests/EfootballBot.Tests/TestData/replay/item_scroll`.
#[allow(dead_code)]
pub fn resolve_item_frames_dir(root: &std::path::Path) -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("ITEM_FRAMES").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(dir);
    }
    let drop_in = root.join("tests/EfootballBot.Tests/TestData/replay/item_scroll");
    if drop_in.is_dir() {
        return drop_in;
    }
    panic!(
        "ITEM_FRAMES is not set and repo-local drop-in directory does not exist: {}",
        drop_in.display()
    );
}
