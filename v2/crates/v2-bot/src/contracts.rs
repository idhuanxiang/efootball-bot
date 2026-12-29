//! v5 运行时共享契约。
//!
//! 这里仅放跨感知、决策和宿主边界共享的数据结构。具体场景的分类器、
//! 弹窗策略和执行逻辑不得放进本模块，避免共享契约再次反向依赖业务模块。

/// 弹窗里识别到的一枚按钮。
///
/// 这个类型同时被感知结果、弹窗策略、场景复核和测试夹具使用，放在共享
/// 契约层可以避免 `perception -> popup_brain -> perception` 的模块环。
#[derive(Debug, Clone, PartialEq)]
pub struct PopupButton {
    /// 规范化后的标签（词芯）。
    pub label: String,
    /// 是否推进键。
    pub is_confirm: bool,
    /// 中心 x（归一化）。
    pub center_x: f32,
    /// 中心 y（归一化）。
    pub center_y: f32,
    /// 字宽（归一化，供青蓝/亮带探针使用）。
    pub w: f32,
    /// 字高（归一化）。
    pub h: f32,
    /// 按钮带亮度中位数。-1 表示没有像素输入。
    pub luma: i32,
    /// 青蓝填充占比。0 表示没有像素输入或没有读出。
    pub accent: f32,
}

/// 固定诊断词汇中的一次决策原因。
///
/// 只允许使用稳定代码和短描述，禁止把 OCR 原文、账号信息或原始异常
/// 直接塞进结构化状态，避免前端和日志形成隐式协议。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DecisionReason {
    pub code: &'static str,
    pub page: Option<&'static str>,
    pub detail: &'static str,
}

impl DecisionReason {
    pub const fn new(code: &'static str, page: Option<&'static str>, detail: &'static str) -> Self {
        Self { code, page, detail }
    }
}

/// 输入边界的三段关联回执：宿主提交 -> 代理读取 -> 游戏页面变化。
///
/// `accepted` 只代表宿主/共享内存接受了写入，`proxy_read == Some(true)` 只代表
/// 代理读取到了该序号；二者都**不能**被当作游戏已经响应。只有后续新帧观测到
/// 真实页面或焦点推进时，`game_changed` 才会被置为 `Some(true)`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct InputReceipt {
    pub submitted: bool,
    pub accepted: bool,
    pub sequence: u64,
    /// Frame and timestamp of the decision to request an input.
    pub request_frame: u64,
    pub requested_at_ms: u64,
    /// Actual non-neutral publication time; 0 means no confirmed submission.
    pub submitted_at_ms: u64,
    pub session_id: u64,
    pub proxy_read: Option<bool>,
    pub pad_sequence: Option<u64>,
    pub game_observed_frame: Option<u64>,
    pub game_changed: Option<bool>,
}

/// A classified page label may be used in input diagnostics; placeholders cannot.
#[must_use]
pub fn trusted_input_page(label: &str) -> bool {
    !matches!(label.trim(), "" | "识别中" | "未知" | "未知页" | "黑屏" | "水印加载页" | "加载中"
        | "unknown" | "Unknown" | "black" | "Black" | "watermark" | "Watermark" | "loading" | "Loading")
}

/// 按会话与序号严格关联三段输入回执的状态跟踪器。
///
/// 迟到（旧序号）、重复（已核销）以及断线/重启/切场景后遗留的旧会话回执
/// 一律被拒绝，防止旧回执驱动下一次动作。
#[derive(Clone, Debug, Default)]
pub struct InputReceiptTracker {
    session_id: u64,
    next_sequence: u64,
    pending: Option<InputReceipt>,
    last: Option<InputReceipt>,
}

impl InputReceiptTracker {
    /// 开始新会话（或重启/断线/切场景/捕获重连）：自增 `session_id` 并清空待核销回执。
    pub fn begin_session(&mut self) {
        self.session_id = self.session_id.saturating_add(1);
        self.pending = None;
        self.last = None;
    }

    #[must_use]
    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    #[must_use]
    pub fn last(&self) -> Option<InputReceipt> {
        self.last
    }

    #[must_use]
    pub fn pending(&self) -> Option<InputReceipt> {
        self.pending
    }

    /// 记录一次宿主提交（阶段 1）与可选的代理读取证据（阶段 2）。
    /// `game_changed` 恒为 `None`，绝不会因 `proxy_read == Some(true)` 而提前置真。
    pub fn record_submission(
        &mut self,
        submitted_at_ms: u64,
        accepted: bool,
        proxy_read: Option<bool>,
        pad_sequence: Option<u64>,
    ) -> InputReceipt {
        self.record_request(0, submitted_at_ms, accepted.then_some(submitted_at_ms), proxy_read, pad_sequence)
    }

    /// Record a request even when it was suppressed before publication.
    /// A proxy read can only belong to the same confirmed publication.
    pub fn record_request(
        &mut self,
        request_frame: u64,
        requested_at_ms: u64,
        submitted_at_ms: Option<u64>,
        proxy_read: Option<bool>,
        pad_sequence: Option<u64>,
    ) -> InputReceipt {
        if self.session_id == 0 {
            self.session_id = 1;
        }
        self.next_sequence = self.next_sequence.saturating_add(1);
        let submitted = submitted_at_ms.is_some();
        let receipt = InputReceipt {
            submitted,
            accepted: submitted,
            sequence: self.next_sequence,
            request_frame,
            requested_at_ms,
            submitted_at_ms: submitted_at_ms.unwrap_or_default(),
            session_id: self.session_id,
            proxy_read: submitted.then_some(proxy_read).flatten(),
            pad_sequence: submitted.then_some(pad_sequence).flatten(),
            game_observed_frame: None,
            game_changed: None,
        };
        self.pending = submitted.then_some(receipt);
        self.last = Some(receipt);
        receipt
    }

    /// 用后续新帧的观测结果核销待确认回执（阶段 3）。
    /// 仅当 `pending` 存在且 `(session_id, sequence)` 精确匹配、尚未核销时返回 `true`。
    pub fn reconcile_game_observation(
        &mut self,
        session_id: u64,
        sequence: u64,
        observed_frame: u64,
        changed: bool,
    ) -> bool {
        let Some(mut pending) = self.pending else {
            return false;
        };
        if pending.session_id != session_id
            || pending.sequence != sequence
            || pending.game_changed.is_some()
            || observed_frame <= pending.request_frame
        {
            return false;
        }
        pending.game_observed_frame = Some(observed_frame);
        pending.game_changed = Some(changed);
        self.pending = None;
        self.last = Some(pending);
        true
    }
}
