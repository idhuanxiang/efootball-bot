//! Shared in-process vision primitives used by v2-vision. No standalone executable or IPC sidecar.
pub mod imgio;
pub mod infer;
pub mod ocr;
pub mod preproc;
pub mod frame_hash;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod capture_wgc;
