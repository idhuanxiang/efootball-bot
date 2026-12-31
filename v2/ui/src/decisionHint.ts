import type { BotStatus } from "./api";

export type DecisionStage =
  | "waiting_game"
  | "insufficient_evidence"
  | "submitted"
  | "proxy_read"
  | "progressed";

const STAGE_LABELS: Record<DecisionStage, string> = {
  waiting_game: "等待游戏",
  insufficient_evidence: "证据不足",
  submitted: "已提交",
  proxy_read: "已读取",
  progressed: "已观察到变化",
};

const hints: Record<string, string> = {
  black_frame: "等待游戏画面恢复",
  stale_evidence: "等待新画面，暂不按键",
  own_window_visible: "当前显示本助手界面，等待切回游戏",
  post_input_wait: "等待按键间隔或页面复核",
  input_observation_pending: "等待按键后的画面与焦点复核",
  input_review_needs_current_ocr: "焦点复核缺少当前画面识别",
  field_review_pending: "局部识别结果待下帧复核",
  dialog_not_submitted: "确认未送出，正在复核",
  notice_not_submitted: "确认未送出，正在复核",
  stud_not_submitted: "工坊确认未送出，正在复核",
  navigation_loop: "正在重新定位入口",
  menu_transition_review: "等待目标页面出现",
  popup_option_unread: "等待弹窗选项显示完整",
  progress_review_reopen: "正在重新连接游戏画面",
  progress_guard_stopped: "长时间未推进，已保护性停止",
  progress_confirmation_pending: "正在复核页面推进，暂不操作",
  progress_holding_input: "进度保护暂缓按键，等待新画面",
  dangerous_popup_guard: "敏感操作已拦截",
  outage_guard_stopped: "检测到持续维护或断线，已停止",
  foreground_notice_timeout: "前景通知持续未关闭，已停止",
  foreground_notice_review: "正在复核前景通知确认按钮",
  league_debit_focus_review: "正在核对消费弹窗焦点",
  unrequested_item_replace: "无待购物品，返回保留当前效果",
  wrong_submenu: "非目标子菜单，返回重新定位",
  match_entry_review: "等待比赛入口画面",
  match_entry_relocate: "重新核对比赛入口焦点",
  match_entry_stalled: "比赛入口超时，已停止输入",
  weekly_challenge_failed: "挑战未完成，返回原卡重试",
  weekly_card_retry: "已核实原卡未完成，重新进入",
  weekly_challenge_reset: "胜场已重置，核对开赛焦点",
  weekly_reset_wait: "等待原卡出现或胜场重置",
  weekly_retreat_wait: "等待活动列表出现，暂不重复返回",
  weekly_card_focus: "焦点未到目标卡，重新定位",
  weekly_entry_needs_current_ocr: "活动入口等待本帧识别",
  hub_focus_unverified: "比赛页未确认高亮焦点，正在复核",
  hub_confirm_without_focus: "比赛页焦点未核验，已拦截确认",
  stale_or_black_suppressed: "画面过期或黑屏，已拦截操作",
  input_gap_suppressed: "按键最小间隔未到，本次操作已暂缓",
  step_interrupted: "收到暂停或停止信号，已取消提交",
  stud_skill_cards_insufficient: "技能卡数量不足，已停止培训",
  stud_training_menu: "由技巧工坊训练流程处理",
  ladder_promotion: "AI 排位提前晋级，按焦点逐步操作",
  post_match_replay_footer: "赛后回放或统计页准备下一步",
  league_postmatch_footer: "赛后积分榜或比赛日结果页，核验底栏后推进",
  campaign_reward_review: "正在复核赛后活动奖励",
  next_footer: "检测到右下角推进提示",
  dialog_review: "正在复核弹窗按钮与焦点",
  scenario_progress_stopped: "场景进度复核已停止挂机",
  popup_decision: "由通用弹窗逻辑决定",
  unknown_menu_review: "未知页仅按可见提示复核",
  match_flow_decision: "由通用比赛流程决定",
  match_idle: "比赛进行中，等待空闲节奏",
  no_action: "当前无需按键",
  engine_stopped: "挂机已停止",
  engine_paused: "挂机已暂停",
  degraded_high_risk_guard: "降级模式下已拦截高风险操作",
  scenario_requested_stop: "场景已完成或请求停止",
  scenario_decision: "由当前任务流程决策",
  weekly_settings_level_review: "正在复核周活动难度设置",
  weekly_home_unstable: "周活动主页识别未稳定，等待下帧",
  weekly_home_verified: "周活动主页已核验",
  weekly_open_settings: "准备打开周活动设置",
  weekly_popup_destination_unverified: "周活动弹窗确认后等待目标页面",
  weekly_home_wait_ok: "周活动主页等待确认按钮就绪",
  weekly_home_ok: "周活动主页准备确认",
  weekly_inbox_ok: "周活动收件箱奖励准备确认",
  weekly_settings_switch_unread: "周活动设置开关未读清，等待复核",
  weekly_settings_layout_unverified: "周活动设置布局未核验",
  weekly_settings_switch_focus_unverified: "周活动设置开关焦点未核验",
  weekly_settings_level_unread: "周活动难度选项未读清",
  weekly_settings_blocked: "周活动设置操作被安全拦截",
  weekly_settings_open_difficulty: "准备打开周活动难度列表",
  weekly_settings_move_to_difficulty: "正在移动到周活动难度项",
  weekly_settings_level_focus_unverified: "周活动难度焦点未核验",
};

const EVIDENCE_INSUFFICIENT_CODES = new Set([
  "stale_evidence",
  "popup_option_unread",
  "weekly_entry_needs_current_ocr",
  "weekly_card_focus",
  "match_entry_relocate",
  "hub_focus_unverified",
  "hub_confirm_without_focus",
  "stale_or_black_suppressed",
  "input_review_needs_current_ocr",
  "field_review_pending",
  "degraded_high_risk_guard",
  "weekly_settings_level_review",
  "weekly_home_unstable",
  "weekly_popup_destination_unverified",
  "weekly_settings_switch_unread",
  "weekly_settings_layout_unverified",
  "weekly_settings_switch_focus_unverified",
  "weekly_settings_level_unread",
  "weekly_settings_blocked",
  "weekly_settings_level_focus_unverified",
  "dialog_not_submitted",
  "notice_not_submitted",
  "stud_not_submitted",
]);

const WAITING_GAME_CODES = new Set([
  "match_entry_review",
  "match_entry_stalled",
  "weekly_reset_wait",
  "weekly_retreat_wait",
  "black_frame",
  "own_window_visible",
  "progress_review_reopen",
  "outage_guard_stopped",
  "input_gap_suppressed",
  "step_interrupted",
  "engine_paused",
  "engine_stopped",
  "match_idle",
  "no_action",
  "progress_guard_stopped",
  "scenario_progress_stopped",
  "scenario_requested_stop",
  "foreground_notice_timeout",
  "stud_skill_cards_insufficient",
  "dangerous_popup_guard",
  "unrequested_item_replace",
  "wrong_submenu",
]);

const UNCLASSIFIED_PAGES = new Set(["", "识别中", "未知", "未知页", "黑屏", "水印加载页", "加载中",
  "unknown", "Unknown", "black", "Black", "watermark", "Watermark", "loading", "Loading"]);

function trustedPage(page: string | null | undefined) {
  return page != null && !UNCLASSIFIED_PAGES.has(page.trim());
}

export function decisionHint(status: Pick<BotStatus, "decision" | "recent_input" | "navigation">) {
  const { decision, recent_input: input, navigation: nav } = status;
  const code = decision?.code ?? undefined;
  const task = decision?.task === "intlweekly" ? "每周活动" : decision?.task === "intl" ? "我的联赛"
    : decision?.task === "intlladder" ? "AI 排位" : null;
  const entry = task && (code === "match_entry_review" || code === "match_entry_stalled");
  const target = entry && decision?.fresh && decision.notice?.trim()
    ? [task, decision.notice.trim()].join(" · ") : undefined;
  const hint = entry && decision?.fresh && decision.detail?.trim()
    ? decision.detail.trim()
    : code ? hints[code] : undefined;
  // Input observations can only describe an exact task/session. A later known
  // page must not be used to turn a blocked or stale request into a success.
  const receiptRelevant = Boolean(decision && input
    && input.task === decision.task && input.session_id === decision.input_session_id
    && input.session_id != null && input.frame <= decision.frame
    && (decision.frame - input.frame <= 3
      || input.observed_frame === decision.frame || input.delayed_frame === decision.frame));
  const inputRelevant = Boolean(receiptRelevant && input?.submitted && input.accepted);
  const freshObservation = Boolean(inputRelevant && decision?.fresh === true);
  const sameInput = freshObservation && nav && input && decision && nav.frame === input.frame
    && nav.scenario === decision.task && nav.from === input.page_before
    && trustedPage(nav.from) && nav.observed_frame != null && nav.observed_frame > input.frame
    && nav.observed_frame - input.frame <= 3
    && nav.observed_frame <= decision.frame && nav.fresh_ocr && nav.from === nav.observed;
  const focusMoved = Boolean(
    sameInput && nav?.focus_before != null && nav?.focus_after != null
    && nav.focus_before !== nav.focus_after,
  );
  const focus = sameInput && nav.focus_before != null && nav.focus_after != null
    ? (nav.focus_before === nav.focus_after ? "同页焦点未变" : "已观察到同页焦点移动") : null;

  const validObservedFrame = (frame: number | null | undefined) =>
    Boolean(input && decision && frame != null && frame > input.frame
      && frame - input.frame <= 3 && frame <= decision.frame);
  const pageChanged = Boolean(freshObservation && trustedPage(input?.page_before) && (
    (validObservedFrame(input?.observed_frame) && trustedPage(input?.page_after) && input?.page_after !== input?.page_before)
    || (validObservedFrame(input?.delayed_frame) && trustedPage(input?.delayed_page) && input?.delayed_page !== input?.page_before)
    || focusMoved
  ));

  let stage: DecisionStage;
  if ((code && EVIDENCE_INSUFFICIENT_CODES.has(code)) || decision?.fresh === false) {
    stage = "insufficient_evidence";
  } else if (code && WAITING_GAME_CODES.has(code)) {
    stage = "waiting_game";
  } else if (inputRelevant) {
    if (pageChanged) {
      stage = "progressed";
    } else if (input?.game_read === true) {
      stage = "proxy_read";
    } else {
      stage = "submitted";
    }
  } else {
    stage = "waiting_game";
  }

  const receipt = receiptRelevant && input ? {
    submission: !input.submitted ? "已请求，未提交" : !input.accepted ? "已请求，提交回执未确认" :
      input.game_read === true ? "已提交，代理已读取（不代表游戏已执行）" :
      input.game_read === false ? "已提交，暂未观察到代理读取" : "已提交，读取状态未知",
    observedPage: stage !== "insufficient_evidence" && stage !== "waiting_game" && freshObservation
      && validObservedFrame(input.observed_frame) && trustedPage(input.page_before) && trustedPage(input.page_after)
      ? (input.page_before === input.page_after ? "已观察到同页" : input.page_before + " → " + input.page_after)
      : null,
    delayedPage: stage === "progressed" && validObservedFrame(input.delayed_frame)
      && trustedPage(input.page_before) && trustedPage(input.delayed_page) && input.delayed_page !== input.page_before
      ? "第 " + input.delayed_frame + " 帧观察到 " + input.delayed_page : null,
  } : null;
  return { hint, target, focus, stage, stageLabel: STAGE_LABELS[stage], receipt };
}
