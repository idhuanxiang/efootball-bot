//! Human-readable diagnostic summary derived only from already cached state.

pub(super) struct Navigation<'a> {
    pub expected: &'a str,
    pub observed: Option<&'a str>,
    pub from: &'a str,
    pub focus_before: Option<usize>,
    pub focus_after: Option<usize>,
}

pub(super) struct Snapshot<'a> {
    pub phase: &'a str,
    pub screen: Option<&'a str>,
    pub action: Option<&'a str>,
    pub decision_code: Option<&'a str>,
    pub decision_detail: Option<&'a str>,
    pub navigation: Option<Navigation<'a>>,
    pub frame: &'a str,
    pub issue: Option<&'a str>,
}

pub(super) fn render(snapshot: Snapshot<'_>) -> String {
    let nav = snapshot.navigation.as_ref();
    let waiting = match snapshot.phase {
        "waiting_for_game" => "等待游戏窗口",
        "starting" => "等待挂机启动",
        "stopping" => "等待后台收尾",
        "restarting" => "等待游戏重启",
        "updating" => "等待更新完成",
        "paused" => "已暂停",
        "failed" | "degraded" => "查看最新异常",
        "idle" => "未运行",
        _ => match nav {
            Some(n) if n.observed.is_none() => n.expected,
            _ => "无已记录的待确认目标",
        },
    };
    let progress = match nav {
        Some(n) => match n.observed {
            None => "等待动作后的有效画面",
            Some(page)
                if page != n.from
                    || (n.focus_before.is_some()
                        && n.focus_after.is_some()
                        && n.focus_before != n.focus_after) =>
            {
                "观察到页面或焦点变化，未确认到达目标"
            }
            Some(_) => "已见新画面，未观察到页面或焦点变化",
        },
        None => "无可核对的导航记录",
    };
    let triage = if snapshot.issue.is_some() || matches!(snapshot.phase, "failed" | "degraded") {
        "需要介入（存在异常或降级）"
    } else if matches!(snapshot.phase, "restarting" | "waiting_for_game" | "updating" | "stopping") {
        "正在恢复或等待就绪"
    } else if snapshot.decision_code == Some("hub_confirm_without_focus") {
        "焦点未核验（已安全拦截确认）"
    } else if snapshot.decision_code == Some("dangerous_popup_guard") {
        "命中敏感弹窗（已安全拦截并返回）"
    } else if matches!(snapshot.decision_code, Some("stale_evidence" | "black_frame")) {
        "等待画面与识别同步"
    } else if nav.is_some_and(|n| n.observed.is_none()) {
        "等待新帧"
    } else if snapshot.phase == "idle" {
        "未运行"
    } else {
        "正常运行中"
    };
    let decision_line = match (snapshot.decision_detail, snapshot.decision_code) {
        (Some(detail), Some(code)) if !detail.is_empty() => format!("最近决策：{detail}（{code}）\n"),
        (Some(detail), None) if !detail.is_empty() => format!("最近决策：{detail}\n"),
        (None, Some(code)) => format!("最近决策：{code}\n"),
        _ => String::new(),
    };
    format!(
        "卡点摘要（生成报告时的缓存状态）\n状态分级：{triage}\n当前页面：{}\n上次动作：{}\n{decision_line}当前等待：{waiting}\n最近导航：{progress}\n最近预览帧：{}\n最近异常：{}\n",
        snapshot.screen.unwrap_or("尚未识别"),
        snapshot.action.unwrap_or("暂无"),
        snapshot.frame,
        snapshot.issue.unwrap_or("无"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_navigation(observed: Option<&'static str>, after: Option<usize>) -> Snapshot<'static> {
        Snapshot {
            phase: "running",
            screen: Some("比赛页"),
            action: Some("方向右"),
            decision_code: None,
            decision_detail: None,
            navigation: Some(Navigation {
                expected: "目标焦点",
                observed,
                from: "比赛页",
                focus_before: Some(0),
                focus_after: after,
            }),
            frame: "非黑帧",
            issue: None,
        }
    }

    #[test]
    fn missing_observation_shows_what_is_awaited() {
        let text = render(with_navigation(None, None));
        assert!(text.contains("当前等待：目标焦点"));
        assert!(text.contains("等待动作后的有效画面"));
    }

    #[test]
    fn a_focus_change_is_not_proof_of_reaching_the_target() {
        let text = render(with_navigation(Some("比赛页"), Some(1)));
        assert!(text.contains("观察到页面或焦点变化，未确认到达目标"));
        let same = render(with_navigation(Some("比赛页"), Some(0)));
        assert!(same.contains("未观察到页面或焦点变化"));
    }

    #[test]
    fn pause_takes_precedence_over_previous_navigation() {
        let mut snapshot = with_navigation(None, None);
        snapshot.phase = "paused";
        assert!(render(snapshot).contains("当前等待：已暂停"));
    }

    #[test]
    fn triage_distinguishes_waiting_recovering_and_needs_intervention() {
        assert!(render(with_navigation(None, None)).contains("状态分级：等待新帧"));

        let mut rec = with_navigation(Some("比赛页"), Some(1));
        rec.phase = "restarting";
        assert!(render(rec).contains("状态分级：正在恢复或等待就绪"));

        let mut issue = with_navigation(Some("比赛页"), Some(0));
        issue.issue = Some("捕获超时");
        assert!(render(issue).contains("状态分级：需要介入"));

        let mut focus_blocked = with_navigation(Some("比赛页"), Some(0));
        focus_blocked.decision_code = Some("hub_confirm_without_focus");
        focus_blocked.decision_detail = Some("比赛页未核验到高亮焦点，本次确认已拦截。");
        let rendered = render(focus_blocked);
        assert!(rendered.contains("焦点未核验（已安全拦截确认）"));
        assert!(rendered.contains("最近决策：比赛页未核验到高亮焦点，本次确认已拦截。（hub_confirm_without_focus）"));
    }
}
