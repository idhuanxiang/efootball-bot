//! v2-input：efootball-bot v2 的虚拟手柄 / 键盘输入。
//!
//! M1 落地内容：
//! - [`pad`]：`PadSharedV1` seqlock 写侧（与 `tools/xinput-proxy/pad_shared.h`
//!   的 ABI 逐字节对齐，104 字节）+ 读侧快照；平台无关，可在 Linux 上单测；
//! - [`shm`]（Windows-only）：命名共享内存 `Local\EfootballBot-Intl.Pad.v1`
//!   的创建/打开与映射，复用 `rust/vision-svc/src/shm.rs` 的 `FrameRing` 模式；
//! - [`vigem`]（Windows-only）：ViGEmBus 兜底后端，`vigem_client.dll`
//!   动态加载 + 连接/提交（`VigemPad::connect` / `submit`），
//!   驱动未装时返回 `VigemDriverMissing`；
//! - [`hotkey`]：全局热键配置（默认 Ctrl+T）与暂停/停止/恢复纯状态机，
//!   Windows 上是 WH_KEYBOARD_LL / WH_MOUSE_LL 钩子 + 消息泵线程
//!   （`GlobalHotkey::register` / `poll_outcome`），鼠标键随钩子一并支持；
//! - [`pad_probe`]：XInput 槽位探测与槽位归属判定（微码见证，`witness`）；
//! - [`physical_pad`]：真实手柄禁用/恢复（设备节点级，需管理员；
//!   首次启用时提权助手重起一次（`runas` 弹 UAC）注册提权计划任务，
//!   之后未提权走任务静默执行，仅首次未授权时返回明确错误；
//!   禁用清单落 `{data_dir}/disabled-pads.txt`）。

pub mod error;
pub mod hotkey;
pub mod pad;
pub mod pad_probe;
pub mod physical_pad;
#[cfg(target_os = "windows")]
pub mod shm;
#[cfg(target_os = "windows")]
pub mod vigem;

pub use error::InputError;
pub use hotkey::{
    match_hotkey, mouse_msg_to_button, should_accept_key_down, should_accept_mouse_down,
    HotkeyAction, HotkeyConfig, HotkeyOutcome, HotkeyState, MainPressOutcome,
};
pub use pad::buttons;
pub use pad::{PadReader, PadSharedV1, PadSink, PadState, PadWriter};
#[cfg(target_os = "windows")]
pub use pad_probe::witness_with_pad;
pub use pad_probe::{
    describe_slot, describe_witness, is_slot_occupied, is_virtual_pad_in_slot0,
    should_exit_hide_wait, should_retry_empty_slot0, try_read_slot, wait_slot0_free, witness,
    WitnessResult, XInputState, WITNESS_MAX_WAIT_MS, WITNESS_POLL_INTERVAL_MS,
};
#[cfg(target_os = "windows")]
pub use physical_pad::{launch_elevated_task_registration, repair_stale_legacy_pad_logon_tasks};
pub use physical_pad::{
    append_pad_control_log, build_query_task_args, build_register_task_args,
    build_register_tasks_args, build_run_task_args, consume_hide_request,
    ensure_pad_tasks_registered, find_physical_gamepad_dev_nodes, has_disabled_gamepad,
    has_pending_restore, hide_physical_pads, hide_request_path, is_elevated,
    is_physical_gamepad_instance, is_virtual_bus_child, pad_control_log_path,
    pad_takeover_tasks_registered, read_disabled_record, request_pad_hide, request_pad_restore,
    restore_physical_pads, task_registered, write_hide_request, ElevatedRegistration, HidInstance,
    HideResult, RestoreResult, ELEVATED_REGISTRATION_WAIT_MS, HIDE_REQUEST_FILE_NAME,
    PAD_CONTROL_LOG_FILE, PAD_HIDE_TASK_NAME, PAD_RESTORE_TASK_NAME,
};
#[cfg(target_os = "windows")]
pub use shm::PadSharedMapping;
#[cfg(target_os = "windows")]
pub use vigem::VigemPad;
