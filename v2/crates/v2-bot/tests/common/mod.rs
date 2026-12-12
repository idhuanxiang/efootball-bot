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
