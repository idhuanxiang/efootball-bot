//! v2-input：efootball-bot v2 的虚拟手柄 / 键盘输入。
//!
//! M1 落地内容：
//! - [`pad`]：`PadSharedV1` seqlock 写侧（与 `tools/xinput-proxy/pad_shared.h`
//!   的 ABI 逐字节对齐，104 字节）+ 读侧快照；平台无关，可在 Linux 上单测；
//! - [`shm`]（Windows-only）：命名共享内存 `Local\EfootballBot-Intl.Pad.v1`
//!   的创建/打开与映射，复用 `rust/vision-svc/src/shm.rs` 的 `FrameRing` 模式；
//! - [`vigem`]（Windows-only）：ViGEmBus 兜底后端的 API 形态与行为约定，
//!   原生客户端绑定是 M2 的事；
//! - [`hotkey`]：全局热键配置（默认 Ctrl+T）与暂停/停止/恢复纯状态机；
//!   真正的 WH_KEYBOARD_LL 钩子安装是 M2 的事。

pub mod error;
pub mod hotkey;
pub mod pad;
#[cfg(target_os = "windows")]
pub mod shm;
#[cfg(target_os = "windows")]
pub mod vigem;

pub use error::InputError;
pub use hotkey::{HotkeyAction, HotkeyConfig, HotkeyState, MainPressOutcome};
pub use pad::buttons;
pub use pad::{PadReader, PadSharedV1, PadState, PadWriter};
#[cfg(target_os = "windows")]
pub use shm::PadSharedMapping;
#[cfg(target_os = "windows")]
pub use vigem::VigemPad;
