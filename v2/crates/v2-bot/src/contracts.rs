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

/// 输入边界的一次提交结果。
///
/// 这是“代理收到写入”与“游戏已经响应”的边界记录。`accepted` 只代表
/// 代理或共享内存接受了提交，不能被上层当作游戏确认。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct InputReceipt {
    pub submitted: bool,
    pub accepted: bool,
    pub sequence: u64,
    pub submitted_at_ms: u64,
}
