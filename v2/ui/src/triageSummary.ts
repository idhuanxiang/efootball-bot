export interface TriageHint {
  title: string;
  advice: string;
}

const RULES: { match: RegExp; hint: TriageHint }[] = [
  {
    match: /黑屏|捕获停滞|无可用画面|捕获不可用|捕获失败|WGC.*失败|DXGI.*失败|GDI.*失败/i,
    hint: {
      title: "画面捕获停滞或黑屏",
      advice:
        "请确认游戏窗口未被最小化或遮挡；可在「设置 → 捕获与识别」切换 WGC / DXGI，并检查最近一次「窗口防卡死」恢复状态。",
    },
  },
  {
    match: /焦点未移动|手柄无响应|按键未生效|InputNotResponding|手柄驱动|ViGEm/i,
    hint: {
      title: "焦点未移动或手柄输入未生效",
      advice:
        "请确认本程序以管理员身份运行，并在「设置 → 手柄与输入」检查进程内代理或 ViGEmBus 驱动连接；若使用实体手柄请先开启 HidHide。",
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
    match: /OCR.*失败|模型缺失|VisionMissing|模型.*损坏/i,
    hint: {
      title: "OCR 识别或视觉模型异常",
      advice:
        "请检查程序同级 models 目录文件是否完整，或在「设置 → 捕获与识别」切换 Tiny / Small 模型档位后重启挂机重试。",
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
