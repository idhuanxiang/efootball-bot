pub(super) fn triage(unchanged: usize, pending: usize, ignored: u64, diverged: bool) -> (&'static str, &'static str) {
    if unchanged >= 3 {
        ("focus_stalled", "连续操作后焦点未变。对照末尾决策帧和手柄提交记录，检查焦点与弹窗遮挡。")
    } else if pending > 0 && ignored > 0 {
        ("awaiting_evidence", "部分操作尚无有效后续画面。先查捕获与识别时间线，不能据此认定手柄失效。")
    } else if diverged {
        ("unexpected_transition", "导航结果与预期不一致。对照首个分歧帧及下一张有效画面，检查迟到弹窗。")
    } else if pending > 0 {
        ("pending", "有操作等待后续画面，暂无法判定执行结果。")
    } else {
        ("inconclusive", "当前导航记录未定位异常。请结合停止原因和运行日志排查。")
    }
}

pub(super) fn previous_image_is_present(report: &Option<serde_json::Value>) -> bool {
    report.as_ref().and_then(|r| r.get("screenshot")).is_some_and(|img| img.is_object())
}

// True only when every exported screenshot carries an exact-frame decision.
// "partial" is not equivalent to complete verification, and zero is "none".
pub(in crate::tools) fn screenshot_pairing<'a>(images: impl IntoIterator<Item = &'a serde_json::Value>)
    -> (usize, usize, &'static str)
{
    let (mut paired, mut total) = (0, 0);
    for image in images {
        total += 1;
        if image["decision_from_same_capture"].as_bool() == Some(true)
            && image["frame"].as_u64().is_some() {
            paired += 1;
        }
    }
    let status = if paired == 0 { "none" } else if paired == total { "complete" } else { "partial" };
    (paired, total, status)
}

