//! XInput 槽位探测与槽位归属判定（C# `PadBackendProbe` + `PadSlotWitness` 的移植）。
//!
//! 背景：XInput 按设备给槽位，程序无法直接问“0 号槽是谁”；eFootball 只认
//! 玩家 1（slot0）。真实手柄占着 slot0 时虚拟手柄只能落到 slot1，bot 按键
//! 全部被游戏无视。判定手法（零副作用）：让虚拟手柄在左摇杆上打一个只有
//! 我们知道的微码（[`crate::viiper::IDENTITY_CODE`]），再在 slot0 读回来——
//! 读回 = 微码 → slot0 就是我们的虚拟手柄；否则是别的设备。
//! 不用“按一下真键”探测：那会真的触发游戏操作。
//!
//! 纯逻辑部分（归属判定、描述、重试/退出条件、微码轮询）与平台无关，
//! 可在 Linux 上单测；读槽位本身（`XInputGetState`）是 Windows-only，
//! Linux 上返回“空闲/无状态”（宿主侧不得据此做真机决策）。

use crate::error::InputError;

/// XInput 状态（与 C# `PadBackendProbe.XINPUT_STATE` 同布局）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XInputState {
    pub packet_number: u32,
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

#[cfg(target_os = "windows")]
#[cfg_attr(target_env = "msvc", link(name = "xinput"))]
#[cfg_attr(not(target_env = "msvc"), link(name = "xinput1_4"))]
extern "system" {
    fn XInputGetState(dw_user_index: u32, p_state: *mut XInputState) -> u32;
}

/// 指定 XInput 槽位（0–3）当前是否连接了设备（与 C# `IsSlotOccupied` 一致）。
/// Linux 上恒返回 `false`（无 XInput；仅作占位，宿主侧不得据此决策）。
#[must_use]
pub fn is_slot_occupied(user_index: u32) -> bool {
    try_read_slot(user_index).is_some()
}

/// 读取指定槽位的原始状态；未连接返回 `None`（与 C# `TryRead` 一致）。
/// Linux 上恒返回 `None`。
#[must_use]
pub fn try_read_slot(user_index: u32) -> Option<XInputState> {
    #[cfg(target_os = "windows")]
    {
        let mut state = XInputState::default();
        let rc = unsafe { XInputGetState(user_index, &mut state) };
        if rc == 0 {
            Some(state)
        } else {
            None
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = user_index;
        None
    }
}

/// 读回是否等于虚拟手柄微码（与 C# `IsVirtualPadInSlot0` 一致，纯函数）。
#[must_use]
pub fn is_virtual_pad_in_slot0(slot0: &XInputState, code: i16) -> bool {
    slot0.thumb_lx == code && slot0.thumb_ly == code
}

/// 把槽位探测结果翻译成给用户的结论（与 C# `Describe` 一致，纯函数）。
/// `virtual_connected` = false 表示虚拟手柄还没连上（此时 slot0 上必然是别的设备）。
#[must_use]
pub fn describe_slot(
    slot0_occupied: bool,
    virtual_in_slot0: bool,
    virtual_connected: bool,
) -> &'static str {
    if !slot0_occupied {
        "玩家 1（slot 0）空闲"
    } else if virtual_in_slot0 {
        "玩家 1 是虚拟手柄（游戏会响应 bot 输入）"
    } else if !virtual_connected {
        "玩家 1 被真实手柄/其他手柄设备占用（虚拟手柄接不进来，bot 无法操作游戏）"
    } else {
        "玩家 1 被真实手柄占用（虚拟手柄落在后面的槽位，游戏不响应 bot 输入）"
    }
}

/// 单轮微码保持基准时长（ms，保留供诊断/兼容性参考，与 C# `WitnessDurationMs` 一致）。
pub const WITNESS_DURATION_MS: u64 = 120;
/// 微码轮询步长（ms，与 C# `WitnessPollIntervalMs` 一致）。
pub const WITNESS_POLL_INTERVAL_MS: u64 = 40;
/// 单次探测最长等待微码回读窗口（ms，与 C# `WitnessMaxWaitMs` 一致）。
pub const WITNESS_MAX_WAIT_MS: u64 = 480;

/// 一次性微码探测的结果（与 C# `WitnessResult` 一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WitnessResult {
    pub slot0_occupied: bool,
    pub virtual_in_slot0: bool,
    pub slot0_state: Option<XInputState>,
}

/// 日志行（把微码读回的具体数值打出来，便于排查是“没打进去”还是“被抢槽”，
/// 与 C# `DescribeWitness` 一致，纯函数）。
#[must_use]
pub fn describe_witness(r: &WitnessResult, code: i16) -> String {
    match r.slot0_state {
        None => "玩家 1 探测：空闲".to_string(),
        Some(s) => {
            let verdict = if r.virtual_in_slot0 {
                "虚拟手柄在玩家 1"
            } else {
                "玩家 1 是别的设备"
            };
            format!(
                "玩家 1 探测：占用=是，摇杆微码读回=({},{}) 期望({code},{code}) → {verdict}",
                s.thumb_lx, s.thumb_ly
            )
        }
    }
}

/// 纯逻辑：slot0 实际空闲但虚拟手柄尚未落入时，允许断开重连再试一次
///（与 C# `ShouldRetryEmptySlot0` 一致）。
#[must_use]
pub fn should_retry_empty_slot0(r: &WitnessResult, attempt: u32) -> bool {
    !r.virtual_in_slot0 && r.slot0_state.is_none() && attempt < 1
}

/// 纯逻辑：等待禁用真实手柄生效时何时可结束轮询（与 C# `ShouldExitHideWait` 一致）。
/// slot0 空闲立即结束；若设备节点全已禁用且宽限满 6s（父设备/驱动注销窗口）
/// 也可结束，不得在物理节点刚变为禁用、slot0 尚未释放的那一毫秒提前跳出。
#[must_use]
pub fn should_exit_hide_wait(
    slot0_occupied: bool,
    enabled_physical_nodes: usize,
    elapsed_since_nodes_zero_ms: u64,
) -> bool {
    if !slot0_occupied {
        return true;
    }
    enabled_physical_nodes == 0 && elapsed_since_nodes_zero_ms >= 6000
}

/// 一次性微码探测（与 C# `PadSlotWitness.Witness` 同流程，纯逻辑 + 注入的 IO）：
/// 先读基线，再打微码并多次轮询读回（40ms 间隔，最长 480ms），
/// 一旦确认在 slot0 立即返回，最后把摇杆打回中位（`clear` 在任何路径下都执行）。
/// `stomp`/`clear`/`read` 由调用方注入：Windows 上 `stomp`/`clear` 调
/// `ViiperPad::submit`，`read` 调 [`try_read_slot`]；单测可注入假实现。
pub fn witness(
    code: i16,
    mut stomp: impl FnMut(i16, i16),
    clear: impl FnMut(),
    mut read: impl FnMut() -> Option<XInputState>,
) -> WitnessResult {
    let before = read();
    let result = WitnessResult {
        slot0_occupied: before.is_some(),
        virtual_in_slot0: false,
        slot0_state: None,
    };
    // 微码提交失败也不应跳过 clear：`clear` 在 finally 位置执行。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stomp(code, code);
        let mut waited = 0u64;
        let mut r = result;
        while waited < WITNESS_MAX_WAIT_MS {
            std::thread::sleep(std::time::Duration::from_millis(WITNESS_POLL_INTERVAL_MS));
            waited += WITNESS_POLL_INTERVAL_MS;
            let during = read();
            let in_slot0 = matches!(during, Some(s) if is_virtual_pad_in_slot0(&s, code));
            r = WitnessResult {
                slot0_occupied: before.is_some() || during.is_some(),
                virtual_in_slot0: in_slot0,
                slot0_state: during,
            };
            if in_slot0 {
                break;
            }
        }
        r
    }));
    // clear 必须执行：即使 stomp/read 抛了异常也要把摇杆打回中位。
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(clear));
    match outcome {
        Ok(r) => r,
        Err(_) => WitnessResult {
            slot0_occupied: before.is_some(),
            virtual_in_slot0: false,
            slot0_state: None,
        },
    }
}

/// 用已连接的 VIIPER 手柄做一次性微码探测（Windows-only；见 [`witness`]）。
/// 失败时返回“未确认在 slot0”的结果，不抛错（调用方按结果决策）。
#[cfg(target_os = "windows")]
pub fn witness_with_pad(pad: &mut crate::viiper::ViiperPad, code: i16) -> WitnessResult {
    use crate::pad::PadState;
    // 两个闭包都要可变借用同一块手柄：包一层 `RefCell` 共享（提交本身是串行的）。
    let pad = std::cell::RefCell::new(pad);
    witness(
        code,
        |lx, ly| {
            let mut s = PadState::neutral();
            s.thumb_lx = lx;
            s.thumb_ly = ly;
            let _ = pad.borrow_mut().submit(&s);
        },
        || {
            let _ = pad.borrow_mut().submit(&PadState::neutral());
        },
        || try_read_slot(0),
    )
}

/// slot0 被占用时等待释放（VIIPER 连接前的宽限，与 C# `Connect` 里的循环一致）：
/// 每 150ms 查一次，最长 `grace_ms`；超时返回 [`InputError::SlotZeroOccupied`]。
/// Linux 上直接返回占用错误（无 XInput 可查，宿主侧不得在 Linux 上调它）。
pub fn wait_slot0_free(grace_ms: u64) -> Result<(), InputError> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = grace_ms;
        Err(InputError::SlotZeroOccupied(
            "Linux 上无 XInput，无法确认 slot0 是否空闲".to_string(),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let started = std::time::Instant::now();
        while is_slot_occupied(0) {
            if started.elapsed().as_millis() as u64 >= grace_ms {
                return Err(InputError::SlotZeroOccupied(format!(
                    "已等待 {} 秒仍未释放",
                    grace_ms / 1000
                )));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_sticks(lx: i16, ly: i16) -> XInputState {
        XInputState {
            thumb_lx: lx,
            thumb_ly: ly,
            ..XInputState::default()
        }
    }

    #[test]
    fn witness_identity_code_matches_only_exact_pair() {
        let s = state_with_sticks(-31000, -31000);
        assert!(is_virtual_pad_in_slot0(&s, -31000));
        assert!(!is_virtual_pad_in_slot0(
            &state_with_sticks(-31000, 0),
            -31000
        ));
        assert!(!is_virtual_pad_in_slot0(&state_with_sticks(0, 0), -31000));
    }

    #[test]
    fn describe_slot_covers_all_four_cases() {
        assert_eq!(describe_slot(false, false, false), "玩家 1（slot 0）空闲");
        assert_eq!(
            describe_slot(true, true, true),
            "玩家 1 是虚拟手柄（游戏会响应 bot 输入）"
        );
        assert_eq!(
            describe_slot(true, false, false),
            "玩家 1 被真实手柄/其他手柄设备占用（虚拟手柄接不进来，bot 无法操作游戏）"
        );
        assert_eq!(
            describe_slot(true, false, true),
            "玩家 1 被真实手柄占用（虚拟手柄落在后面的槽位，游戏不响应 bot 输入）"
        );
    }

    #[test]
    fn witness_reads_code_back_from_slot0() {
        // 假实现：stomp 后 read 返回带微码的状态 → 应确认在 slot0。
        let stamped = std::cell::Cell::new(false);
        let r = witness(
            -31000,
            |_, _| stamped.set(true),
            || stamped.set(false),
            || {
                if stamped.get() {
                    Some(state_with_sticks(-31000, -31000))
                } else {
                    None
                }
            },
        );
        assert!(r.virtual_in_slot0);
        assert!(r.slot0_occupied);
        assert!(!stamped.get(), "探测结束必须把摇杆打回中位");
        assert_eq!(
            describe_witness(&r, -31000),
            "玩家 1 探测：占用=是，摇杆微码读回=(-31000,-31000) 期望(-31000,-31000) → 虚拟手柄在玩家 1"
        );
    }

    #[test]
    fn witness_times_out_when_code_never_comes_back() {
        let r = witness(-31000, |_, _| {}, || {}, || Some(state_with_sticks(0, 0)));
        assert!(!r.virtual_in_slot0);
        assert!(r.slot0_occupied);
    }

    #[test]
    fn should_retry_empty_slot0_and_exit_hide_wait() {
        let empty = WitnessResult {
            slot0_occupied: false,
            virtual_in_slot0: false,
            slot0_state: None,
        };
        assert!(should_retry_empty_slot0(&empty, 0));
        assert!(!should_retry_empty_slot0(&empty, 1));
        assert!(should_exit_hide_wait(false, 3, 0));
        assert!(!should_exit_hide_wait(true, 1, 9000));
        assert!(!should_exit_hide_wait(true, 0, 5999));
        assert!(should_exit_hide_wait(true, 0, 6000));
    }
}
