export interface TriageHint {
  title: string;
  advice: string;
}

const RULES: { match: RegExp; hint: TriageHint }[] = [
  {
    match: /透明穿透.*(?:黑屏|黑帧|还原失败)|TransparentClickThrough.*(?:black|fail)/i,
    hint: {
      title: "透明穿透停靠时出现黑屏",
      advice:
        "若只有加载时短暂黑屏，可在「工具 → 设置 → 通用」开启兼容模式。若仍反复黑屏，请在同页的「后台停靠」下关闭「透明穿透停靠」。",
    },
  },
  {
    match: /DirectML.*回退|回退\s*CPU|fallback.*cpu/i,
    hint: {
      title: "DirectML 不可用，已回退 CPU 推理",
      advice:
        "当前显卡加速不可用，已自动回退到纯 CPU 推理；若感觉鼠标或桌面卡顿，建议开启「工具 → 设置 → 画面与识别 → 桌面流畅优先（低占用模式）」并检查显卡驱动。",
    },
  },
  {
    match: /换号.*超时|登录未确认|login_unconfirmed|Steam.*切换.*失败|账号.*未确认/i,
    hint: {
      title: "Steam 自动换号登录未确认或超时",
      advice:
        "请确认该 Steam 账号已勾选记住密码、未触发令牌/二次验证弹窗，并在「换号」核对账号顺序与状态。",
    },
  },
  {
    match: /(?<!非|无|不是|未见|没有)黑屏|(?<!非|无|不是|未见|没有)黑帧|捕获停滞|无可用画面|捕获不可用|捕获失败|WGC.*失败|DXGI.*失败|GDI.*失败/i,
    hint: {
      title: "画面捕获停滞或黑屏",
      advice:
        "请确认游戏窗口未被最小化或遮挡；可在「工具 → 设置 → 画面与识别」切换 WGC / DXGI，并检查最近一次「窗口防卡死」恢复状态。",
    },
  },
  {
    match: /焦点未移动|手柄无响应|按键未生效|InputNotResponding|手柄驱动|ViGEm|VIIPER/i,
    hint: {
      title: "焦点未移动或手柄输入未生效",
      advice:
        "请确认本程序以管理员身份运行，并在「设置 → 手柄与输入」检查进程内代理或 VIIPER 本地服务及 USB/IP 驱动连接；若使用实体手柄请先开启 HidHide。",
    },
  },
  {
    match: /跨页循环|来回跳|反复退出|未推进|停滞超时|连续.*未推进/i,
    hint: {
      title: "菜单停滞或跨页往返循环",
      advice:
        "请核对当前游戏界面语言为简体中文（推荐 1280×720 窗口化），并查看包内 timeline.json 中首个异常动作对应的页面与焦点变化。",
    },
  },
  {
    match: /hub_confirm_without_focus|未核验到高亮焦点/i,
    hint: {
      title: "比赛页焦点未核验（已安全拦截确认）",
      advice:
        "助手在未确认目标卡片高亮时主动拦截了 A 键以防误操作。请确认游戏窗口为 1280×720 且无悬浮窗/通知遮挡比赛大厅。",
    },
  },
  {
    match: /dangerous_popup_guard|命中敏感词/i,
    hint: {
      title: "命中敏感操作弹窗（已安全拦截）",
      advice:
        "检测到购买、消耗、解约或退出等敏感操作提示，助手已拒绝自动确认并尝试安全返回；请人工核对当前弹窗。",
    },
  },
  {
    match: /stale_evidence|stale_or_black_suppressed|识别证据未与当前画面对应/i,
    hint: {
      title: "等待当前画面与识别结果同步",
      advice:
        "上一帧的识别结果已过期或画面正在切换，助手暂缓按键等待新识别完成；若持续出现请降低 OCR 负荷或切换捕获后端。",
    },
  },
  {
    match: /OCR.*失败|模型缺失|VisionMissing|模型.*损坏/i,
    hint: {
      title: "OCR 识别或视觉模型异常",
      advice:
        "请检查程序同级 models 目录文件是否完整，或在「工具 → 设置 → 画面与识别」切换 Tiny / Small 模型档位后重启挂机重试。",
    },
  },
];

/**
 * Derive a concise, grounded troubleshooting hint from a generated feedback
 * summary without fabricating causes when no known failure pattern is present.
 */
export function extractTriageHint(summary?: string | null): TriageHint | null {
  const text = summary?.trim();
  if (!text) return null;
  for (const rule of RULES) {
    if (rule.match.test(text)) {
      return rule.hint;
    }
  }
  return null;
}
