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

// Only reformat the benchmark emitted by inference_selection. Never infer GPU
// indices from enumeration order, or treat the benchmark as the active backend.
export function visionTimingLog(message: string) {
  if (!message.startsWith("[视觉] 逐帧测速(ms)")) return null;
  const selected = [...message.matchAll(/(YOLO|OCR) 选择 (GPU \d+|CPU)/g)];
  if (!selected.length) return null;
  const summary = "[测速] " + selected.map(([, model, device]) => model + " → " + device).join(" · ");
  const lines = [summary];
  const header = /逐帧测速\(ms\) (.+?) CPU init=/.exec(message);
  if (!header) return null;
  lines.push(header[1] + " · 单位 ms");
  let device = "";
  for (const segment of message.slice(header.index + header[0].length - "CPU init=".length).split(/[;；]/)) {
    let line = segment.trim().replace(/(?:\s*(?:YOLO|OCR) 选择 (?:GPU \d+|CPU))+$/, "").trim();
    if (!line) continue;
    const init = /^(.+) init=([\d.]+)$/.exec(line);
    if (init) {
      device = init[1];
      lines.push("", device + " · 初始化 " + init[2]);
      continue;
    }
    if (device && line.startsWith(device + " ")) line = line.slice(device.length + 1);
    lines.push(line.replace(/\] OCR\[/g, "]\nOCR[").replace(
      /(YOLO|OCR)\[P50=([\d.]+) P95=([\d.]+) MAX=([\d.]+) warm-up MAX=([\d.]+)\]/g,
      "$1   P50 $2   P95 $3   峰值 $4   预热峰值 $5",
    ));
  }
  return { summary, detail: lines.join("\n") };
}

// 仅改标准档的显示文字；诊断、原文检索和详细档仍使用原始日志。
export function formatStandardRuntimeLog(entry: { level: string; message: string }): string {
  const original = entry.message;
  if (levelRank(entry.level) >= 3) return original;
  const timing = visionTimingLog(original);
  if (timing) return timing.summary;
  const { tag, body } = splitLogTag(original);
  if (tag === "[感知]") {
    if (body === "持续等待同帧 OCR/YOLO，暂不发送按键") {
      return "[识别] 正在等待当前画面的识别结果，暂不发送按键";
    }
    const recovery = /^同帧识别已恢复（等待 (\d+)ms）$/.exec(body);
    if (recovery) return `[识别] 当前画面已重新识别（等待 ${recovery[1]} 毫秒）`;
  }
  if (!tag) {
    const page = /^界面：(.+?)(?:（OCR \d+ 词 \/ YOLO \d+ 框）)?$/.exec(body);
    if (page) return `[界面] 当前画面：${page[1]}`;
    const started = /^启动场景 (\S+)$/.exec(body);
    if (started && recentModuleNames[started[1]]) {
      return `[${recentModuleNames[started[1]]}] 开始挂机`;
    }
    const handoff = /^接力：切换到场景\s+(\S+)$/.exec(body);
    if (handoff) {
      return `[任务接力] 切换到 ${recentModuleNames[handoff[1]] ?? handoff[1]}`;
    }
    if (/^=== 会话结束：/.test(body)) {
      return `[停止] ${formatSessionEndBody(body)}`;
    }
    if (/^(?:达标完成，60 秒后|用户已取消待执行的自动关机)/.test(body)) {
      return `[电源] ${body}`;
    }
  }
  if (tag === "[MatchSession]") {
    const m = /^比赛开始：.+（本进程第\s*(\d+)\s*场，场景\s+([^）]+)）$/.exec(body);
    if (m) {
      const name = recentModuleNames[m[2]] ?? m[2];
      return `[比赛] 第 ${m[1]} 场开始（${name}）`;
    }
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
  if (rank >= 3 && (tag === "[进度告警]" || tag === "[根因告警]")) return true;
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

type RecentEvent = { ts: string; level: string; message: string; module?: string };
type RecentRow = RecentEvent & { key: string; tag: string; count: number };

const recentModuleNames: Record<string, string> = {
  intl: "我的联赛",
  intlweekly: "每周活动",
  intlladder: "AI排位",
  intlstudbuy: "胚子购买",
  intlstudtrain: "技巧工坊",
  intlstud: "技巧买+训",
  bot_host: "系统",
  capture: "画面捕获",
  navigation: "导航",
  steam: "Steam 换号",
};

const SESSION_END_REASON_LABELS: Record<string, string> = {
  UserStop: "手动停止",
  EngineStop: "任务完成，自动停止",
  GameWindowGone: "游戏进程关闭，自动停止",
  SteamAccountChanged: "Steam 账号变更，已停止",
  WorkerPanic: "后台异常停止",
};

function formatSessionEndBody(raw: string): string {
  const reasonMatch = /原因=([^\s=]+)/.exec(raw);
  const matchesMatch = /场次=(\d+)/.exec(raw);
  const reasonCode = reasonMatch?.[1] ?? "";
  const reasonLabel = SESSION_END_REASON_LABELS[reasonCode]
    ?? (reasonCode ? reasonCode : raw.replace(/^=== 会话结束：/, "").replace(/ ===$/, ""));
  const matches = matchesMatch ? Number(matchesMatch[1]) : 0;
  return matches > 0 ? `${reasonLabel}（本轮 ${matches} 场）` : reasonLabel;
}

export function formatRecentTime(ts: string, now = new Date()): string {
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) {
    return /\b\d{2}:\d{2}:\d{2}\b/.exec(ts)?.[0] ?? "—";
  }
  const two = (part: number) => String(part).padStart(2, "0");
  const day = (d: Date) => `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  const time = `${two(date.getHours())}:${two(date.getMinutes())}:${two(date.getSeconds())}`;
  return day(date) === day(now) ? time : `${day(date)} ${time}`;
}

function summarizeRecent(event: RecentEvent): { tag: string; body: string } | null {
  if (!passesStandardRuntimeLog(event)) return null;
  const { tag, body } = splitLogTag(formatStandardRuntimeLog(event));
  const module = event.module ? recentModuleNames[event.module] ?? event.module : "";
  const withModule = tag || (module ? `[${module}]` : "");
  // Home shows milestones rather than continuous recognition, per-key input,
  // internal plumbing, or non-impactful housekeeping warnings.
  if (levelRank(event.level) < 3) {
    if (
      tag === "[词典]" ||
      /^(?:界面：|当前画面：|检测到仍被禁用的真实手柄|热更新已应用：|=== 会话开始：|已停止$|场景请求停止$|右栏宽度已保存|配置已保存|检测到 \d+ 张显卡|游戏静音|取消静音|已静音游戏|已恢复游戏音频状态|游戏音频会话原本已静音|无需取消静音|重启后游戏静音：|LAN 监控|等待 eFootball 窗口打开|以下配置需重启挂机才生效)/.test(body)
    ) {
      return null;
    }
    const restored = /^已恢复 (\d+) 个手柄节点/.exec(body);
    if (restored) return { tag: "[手柄]", body: `已恢复 ${restored[1]} 个手柄` };
    const started = /^启动场景 (\S+)$/.exec(body);
    if (started && recentModuleNames[started[1]]) {
      return { tag: `[${recentModuleNames[started[1]]}]`, body: "开始挂机" };
    }
    const handoff = /^接力：切换到场景\s+(\S+)$/.exec(body);
    if (handoff) {
      const targetName = recentModuleNames[handoff[1]] ?? handoff[1];
      return { tag: "[任务接力]", body: `切换到 ${targetName}` };
    }
    const switched = /^切换场景：(.+)$/.exec(body);
    if (switched) return { tag: "[切换]", body: switched[1] };
    if (/^捕获已恢复：/.test(body)) return { tag: withModule || "[画面捕获]", body };
    if (/^=== 会话结束：/.test(body)) {
      return { tag: "[停止]", body: formatSessionEndBody(body) };
    }
    if (tag === "[停止]" && /^(?:UserStop|EngineStop|GameWindowGone|SteamAccountChanged|WorkerPanic)/.test(body)) {
      return { tag: "[停止]", body };
    }
    if (/^(?:达标完成，60 秒后|用户已取消待执行的自动关机)/.test(body)) {
      return { tag: "[电源]", body };
    }
  } else if (
    (tag === "[词典]" && /启动静默同步跳过/.test(body)) ||
    /(?:最小化到托盘失败|对局未归档|虚拟显示器不可用，已回退|停靠失败（继续前台挂机）|自动拉起游戏失败（挂机继续）|等待首张可用画面)/.test(body)
  ) {
    return null;
  }
  const matchStarted = /^比赛开始：.*本进程第\s*(\d+)\s*场/.exec(body);
  if (matchStarted) return { tag: "[比赛]", body: `第 ${matchStarted[1]} 场开始` };
  if (tag === "[比赛]") {
    const simplified = /^(第\s*\d+\s*场开始)/.exec(body);
    if (simplified) return { tag: "[比赛]", body: simplified[1] };
  }
  const stopReason = /^停止挂机：(.+)$/.exec(body);
  if (stopReason) return { tag: "[停止]", body: stopReason[1] };
  return { tag: withModule, body };
}

export function recentRuntimeRows(input: RecentEvent[]): RecentRow[] {
  const sorted = [...input].sort((a, b) => (Date.parse(b.ts) - Date.parse(a.ts)) || b.ts.localeCompare(a.ts));
  const rows: RecentRow[] = [];
  const seen = new Set<string>();
  let prevTime = NaN;
  for (const event of sorted) {
    const key = JSON.stringify([event.ts, event.level, event.message]);
    if (seen.has(key)) continue; // Available both from the stream and from backfill.
    seen.add(key);
    const item = summarizeRecent(event);
    if (!item) continue;
    const time = Date.parse(event.ts);
    const prev = rows.at(-1);
    // Same four-second window as the C runtime log. Don't merge separate
    // actions, at different levels or with another visible event between them.
    if (prev && prev.level === event.level && prev.tag === item.tag && prev.message === item.body &&
      prevTime - time >= 0 && prevTime - time <= 4000) {
      prev.count++;
    } else {
      if (rows.length === 8) break;
      rows.push({ ...event, key, tag: item.tag, message: item.body, count: 1 });
    }
    prevTime = time;
  }
  return rows;
}
