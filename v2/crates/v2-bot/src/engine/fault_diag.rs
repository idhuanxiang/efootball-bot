//! 导航与输入异常 6 类根因诊断（v3.6.4）。
//!
//! 仅在停滞告警/重建/停机或导出反馈包时按既有运行状态懒计算，不增加正常导航路径耗时。

/// 区分 6 类常见故障根因，避免把所有异常笼统归为 OCR 失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultCause {
    /// 1. 页面识别错误（跨页抖动 / 主菜单分歧 / 误入子页返回）。
    PageMisclassified,
    /// 2. 决策未发出按键（焦点未确认、保护门控、等待中）。
    NoKeyEmitted,
    /// 3. 输入提交失败（手柄后端发布失败 / 代理掉线）。
    InputSubmitFailed,
    /// 4. 游戏未读取输入（代理读取未推进，输入已提交但游戏未消费）。
    GameDidNotReadInput,
    /// 5. 输入后页面没有变化（游戏收到了或触发了视觉变动/循环，但仍停留在原页）。
    PageUnchangedAfterInput,
    /// 6. 游戏处于加载或动画阶段（黑帧、帧过期、动画未静止）。
    LoadingOrAnimation,
    /// 7. 官方服务器维护或持续连接/网络异常。
    ServerOutage,
}

impl FaultCause {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PageMisclassified => "page_misclassified",
            Self::NoKeyEmitted => "no_key_emitted",
            Self::InputSubmitFailed => "input_submit_failed",
            Self::GameDidNotReadInput => "game_did_not_read_input",
            Self::PageUnchangedAfterInput => "page_unchanged_after_input",
            Self::LoadingOrAnimation => "loading_or_animation",
            Self::ServerOutage => "server_outage",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PageMisclassified => "页面识别错误",
            Self::NoKeyEmitted => "决策未发出按键",
            Self::InputSubmitFailed => "输入提交失败",
            Self::GameDidNotReadInput => "游戏未读取输入",
            Self::PageUnchangedAfterInput => "输入后页面未变化",
            Self::LoadingOrAnimation => "游戏处于加载或动画阶段",
            Self::ServerOutage => "服务器维护或连接异常",
        }
    }
}

/// 最近一次弹窗判定依据与拦截原因（供反馈包与诊断面板读取）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupDecisionInfo {
    pub kind: &'static str,
    pub basis: &'static str,
    pub blocked_reason: Option<String>,
}

/// 计算故障根因的只读上下文（全部来自既有状态，零额外推理）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FaultInputs {
    pub loading_or_black: bool,
    pub evidence_stale: bool,
    pub in_motion: bool,
    pub submit_failed: bool,
    pub actions_sent: u32,
    pub post_input_frame_seen: bool,
    pub proxy_read_advanced: Option<bool>,
    pub visual_changed: bool,
    pub loop_detected: bool,
    pub page_misclassified: bool,
}

/// 按证据确定性优先级归类 6 类根因。
#[must_use]
pub fn classify_fault(input: FaultInputs) -> FaultCause {
    if input.submit_failed {
        return FaultCause::InputSubmitFailed;
    }
    if input.loading_or_black || input.evidence_stale || input.in_motion {
        return FaultCause::LoadingOrAnimation;
    }
    if input.page_misclassified {
        return FaultCause::PageMisclassified;
    }
    if input.actions_sent == 0 {
        return FaultCause::NoKeyEmitted;
    }
    if input.post_input_frame_seen && input.proxy_read_advanced == Some(false) {
        return FaultCause::GameDidNotReadInput;
    }
    // Static pixels alone cannot prove a missed read.
    FaultCause::PageUnchangedAfterInput
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_page_does_not_prove_a_missed_read() {
        for read in [Some(true), None] {
            assert_eq!(classify_fault(FaultInputs {
                actions_sent: 1, post_input_frame_seen: true, proxy_read_advanced: read,
                ..Default::default()
            }), FaultCause::PageUnchangedAfterInput);
        }
    }

    #[test]
    fn classifies_all_six_fault_causes_distinctly() {
        assert_eq!(
            classify_fault(FaultInputs {
                submit_failed: true,
                actions_sent: 1,
                ..Default::default()
            }),
            FaultCause::InputSubmitFailed
        );
        assert_eq!(
            classify_fault(FaultInputs {
                loading_or_black: true,
                ..Default::default()
            }),
            FaultCause::LoadingOrAnimation
        );
        assert_eq!(
            classify_fault(FaultInputs {
                page_misclassified: true,
                actions_sent: 2,
                ..Default::default()
            }),
            FaultCause::PageMisclassified
        );
        assert_eq!(
            classify_fault(FaultInputs {
                actions_sent: 0,
                ..Default::default()
            }),
            FaultCause::NoKeyEmitted
        );
        assert_eq!(
            classify_fault(FaultInputs {
                actions_sent: 3,
                post_input_frame_seen: true,
                proxy_read_advanced: Some(false),
                ..Default::default()
            }),
            FaultCause::GameDidNotReadInput
        );
        assert_eq!(
            classify_fault(FaultInputs {
                actions_sent: 3,
                post_input_frame_seen: true,
                proxy_read_advanced: Some(true),
                visual_changed: true,
                ..Default::default()
            }),
            FaultCause::PageUnchangedAfterInput
        );
    }

    #[test]
    fn server_outage_has_distinct_code_and_label() {
        assert_eq!(FaultCause::ServerOutage.code(), "server_outage");
        assert!(FaultCause::ServerOutage.label().contains("维护"));
    }
}
