//! vision-svc 作为库的入口：把 sidecar 的推理/预处理/图片 IO 模块导出给
//! v2-vision（`v2/crates/v2-vision`）复用，避免重复造轮子。
//!
//! 只有与平台无关的模块在所有目标上导出；捕获（DXGI/WGC）、命名管道、
//! 共享内存帧环是 Windows-only（用 `windows` crate 与
//! `std::os::windows`），只在 Windows 上导出。Linux 上 `cargo check -p
//! vision-svc --lib` 通过；`[[bin]]` 仍是 Windows 程序，行为不变。
//!
//! 注意：`src/main.rs` 仍用 `mod capture;` 等私有声明，与本库互不干扰。

pub mod imgio;
pub mod infer;
pub mod ocr;
pub mod preproc;
pub mod proto;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod capture_wgc;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod shm;
