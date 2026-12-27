import type { BotStatus } from "./api";

const hints: Record<string, string> = {
  black_frame: "等待游戏画面恢复",
  stale_evidence: "等待新画面，暂不按键",
  dialog_not_submitted: "确认未送出，正在复核",
  notice_not_submitted: "确认未送出，正在复核",
  navigation_loop: "正在重新定位入口",
  menu_transition_review: "等待目标页面出现",
  popup_option_unread: "等待弹窗选项显示完整",
  progress_review_reopen: "正在重新连接游戏画面",
  dangerous_popup_guard: "敏感操作已拦截",
};

export function decisionHint(status: Pick<BotStatus, "decision" | "recent_input" | "navigation">) {
  const { decision, recent_input: input, navigation: nav } = status;
  const hint = decision?.code ? hints[decision.code] : undefined;
  const sameInput = decision && nav && input?.submitted && nav.frame === input.frame
    && nav.scenario === decision.task && nav.from === input.page_before
    && nav.observed_frame != null && nav.observed_frame > input.frame
    && nav.observed_frame <= decision.frame && nav.fresh_ocr && nav.from === nav.observed;
  const focus = sameInput && nav.focus_before != null && nav.focus_after != null
    ? (nav.focus_before === nav.focus_after ? "同页焦点未变" : "已观察到同页焦点移动") : null;
  return { hint, focus };
}
