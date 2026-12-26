//! Official model pair shared by release staging and recovery.
pub const YOLO_ONNX_SHA256: &str =
    "9768da6c1c610b29c57f9edc37191c747be35083f785eeb12b8a120f7449275f";
pub const YOLO_CLASSES_SHA256: &str =
    "b1041ef8c5709573ff2f5d7e84d3c1c11e7576b7b91fac89c3af49569f3419ec";

// The first public release carrying this exact model pair. Keep it unchanged
// for subsequent application versions; change it only when the pair changes.
#[allow(dead_code)]
pub const YOLO_RECOVERY_TAG: &str = "v4.5.2";

#[allow(dead_code)]
pub fn yolo_recovery_urls(base: &str, repo: &str) -> [String; 3] {
    let base = base.trim_end_matches('/');
    [
        format!("{base}/models/yolo/{YOLO_ONNX_SHA256}/{YOLO_CLASSES_SHA256}/yolo.zip"),
        format!("https://github.com/{repo}/releases/download/{YOLO_RECOVERY_TAG}/yolo.zip"),
        format!("{base}/models/{YOLO_RECOVERY_TAG}/yolo.zip"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_recovery_is_bound_to_both_hashes_and_anchor_not_app_version() {
        let urls = yolo_recovery_urls("https://models.example/", "owner/repo");
        assert_eq!(urls[0], format!("https://models.example/models/yolo/{YOLO_ONNX_SHA256}/{YOLO_CLASSES_SHA256}/yolo.zip"));
        assert_eq!(urls[1], format!("https://github.com/owner/repo/releases/download/{YOLO_RECOVERY_TAG}/yolo.zip"));
        assert_eq!(urls[2], format!("https://models.example/models/{YOLO_RECOVERY_TAG}/yolo.zip"));
        assert_ne!(YOLO_ONNX_SHA256, YOLO_CLASSES_SHA256);
    }
}
