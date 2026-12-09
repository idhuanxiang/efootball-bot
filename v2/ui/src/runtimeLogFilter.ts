/** 首页「最近事件」与挂机页「运行日志」共享的标准档规则。 */
export const RUNTIME_LOG_HISTORY_LIMIT = 1200;

export function levelRank(level: string): number {
  switch (level.toLowerCase()) {
    case "trace": return 0;
    case "debug": return 1;
    case "info": return 2;
    case "warn": case "warning": return 3;
    case "error": case "fatal": return 4;
    default: return 2;
  }
}

function isLowLevel(level: string): boolean {
  const lv = level.toLowerCase();
  return lv === "debug" || lv === "trace";
}

export function isSuccessLevel(level: string): boolean {
  const lv = level.toLowerCase();
  return lv === "success" || lv === "ok";
}

const LOG_TAG_RE = /^(\[[^\]]+\])\s*(.*)$/s;

export function splitLogTag(msg: string): { tag: string; body: string } {
  const m = LOG_TAG_RE.exec(msg);
  if (!m) return { tag: "", body: msg };
  return { tag: m[1], body: m[2] };
}

export function isRoutineLogBody(body: string): boolean {
  return body === "等待" || /^(?:手柄\s|等待\s|键盘[\s：:]|鼠标[\s：:]|动作：)/.test(body);
}

export function isTechnicalLogTag(tag: string): boolean {
  return (
    tag === "[性能]" ||
    tag === "[PerfTrace]" ||
    tag === "[sidecar 耗时]" ||
    tag === "[sidecar]" ||
    tag === "[OCR原文]" ||
    tag === "[v2-vision]"
  );
}

export function passesStandardRuntimeLog(entry: { level: string; message: string }): boolean {
  if (isLowLevel(entry.level)) return false;
  if (levelRank(entry.level) >= 3 || isSuccessLevel(entry.level)) return true;
  const { tag, body } = splitLogTag(entry.message);
  return !isTechnicalLogTag(tag) && !isRoutineLogBody(body);
}

// 仅改标准档的显示文字；诊断、原文检索和详细档仍使用原始日志。
export function formatStandardRuntimeLog(entry: { level: string; message: string }): string {
  const original = entry.message;
  if (levelRank(entry.level) >= 3) return original;
  const { tag, body } = splitLogTag(original);
  if (tag === "[感知]") {
    if (body === "持续等待同帧 OCR/YOLO，暂不发送按键") {
      return "[识别] 正在等待当前画面的识别结果，暂不发送按键";
    }
    const recovery = /^同帧识别已恢复（等待 (\d+)ms）$/.exec(body);
    if (recovery) return `[识别] 当前画面已重新识别（等待 ${recovery[1]} 毫秒）`;
  }
  if (!tag) {
    const page = /^界面：(.+)（OCR \d+ 词 \/ YOLO \d+ 框）$/.exec(body);
    if (page) return `[界面] 当前画面：${page[1]}`;
  }
  return original;
}

const QUIET_MILESTONE_RE =
  /会话开始|会话结束|比赛开始|比赛结束|比赛完成|超时收尾|球员满级|接力|\[启动\]|\[停止\]|挂机已停止|已启动|已停止|自动停止/;

export function passesQuietRuntimeLog(entry: { level: string; message: string }): boolean {
  if (isLowLevel(entry.level)) return false;
  const rank = levelRank(entry.level);
  if (rank >= 4 || isSuccessLevel(entry.level)) return true;
  const { tag, body } = splitLogTag(entry.message);
  if (rank >= 3 && tag === "[根因告警]") return true;
  return !isTechnicalLogTag(tag) && !isRoutineLogBody(body) && QUIET_MILESTONE_RE.test(entry.message);
}

export function formatQuietRuntimeLog(entry: { level: string; message: string }): string {
  if (levelRank(entry.level) >= 3) return entry.message;
  const { tag, body } = splitLogTag(entry.message);
  const started = tag === "[MatchSession]" &&
    /^比赛开始：.+（本进程第 (\d+) 场，场景 .+）$/.exec(body);
  return started ? `[比赛] 第 ${started[1]} 场开始` : entry.message;
}

/** Detailed mode annotates lines without changing what is displayed or copied as the raw text. */
export function detailedRuntimeLogMarker(tag: string, body: string): string {
  if (tag === "[OCR原文]") return "🔎 ";
  if (tag === "[感知]" || /^界面：/.test(body)) return "▣ ";
  if (/^手柄\s/.test(body)) return "🎮 ";
  if (/^键盘[\s：:]/.test(body)) return "⌨ ";
  if (/^鼠标[\s：:]/.test(body)) return "🖱 ";
  return "";
}
