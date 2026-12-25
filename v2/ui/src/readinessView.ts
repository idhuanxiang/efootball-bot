export interface ReadinessSnapshot {
  pad_ok: boolean;
  pad_label?: string | null;
  pad_detail?: string | null;
  capture_ok: boolean;
  ocr_ok: boolean;
  game_found: boolean;
  note?: string | null;
}

export interface ReadinessDot {
  key: "pad" | "capture" | "ocr" | "game";
  label: string;
  statusBarLabel: string;
  color: string;
  textColor: string;
  ok: boolean;
  missingText: string;
  title?: string;
}

/**
 * Single source of truth for the 4 environment readiness dots shared by
 * StatusBar and HomePage:
 * - OK -> var(--success)
 * - Missing pad -> var(--warn)
 * - Missing capture / OCR -> var(--danger)
 * - Game window not found -> var(--text-muted)
 */
export function buildReadinessDots(ready: ReadinessSnapshot): ReadinessDot[] {
  const padLabel = ready.pad_label || "手柄";
  return [
    {
      key: "pad",
      label: padLabel,
      statusBarLabel: padLabel,
      title: ready.pad_detail ?? undefined,
      color: ready.pad_ok ? "var(--success)" : "var(--warn)",
      textColor: ready.pad_ok ? "var(--text-muted)" : "var(--warn)",
      ok: ready.pad_ok,
      missingText: "未就绪",
    },
    {
      key: "capture",
      label: "后台捕获",
      statusBarLabel: "后台捕获",
      color: ready.capture_ok ? "var(--success)" : "var(--danger)",
      textColor: ready.capture_ok ? "var(--text-muted)" : "var(--danger)",
      ok: ready.capture_ok,
      missingText: "未就绪",
    },
    {
      key: "ocr",
      label: "OCR",
      statusBarLabel: "OCR",
      color: ready.ocr_ok ? "var(--success)" : "var(--danger)",
      textColor: ready.ocr_ok ? "var(--text-muted)" : "var(--danger)",
      ok: ready.ocr_ok,
      missingText: "未就绪",
    },
    {
      key: "game",
      label: "游戏窗口",
      statusBarLabel: ready.game_found ? "游戏窗口" : "游戏窗口（未找到）",
      color: ready.game_found ? "var(--success)" : "var(--text-muted)",
      textColor: "var(--text-muted)",
      ok: ready.game_found,
      missingText: "未找到",
    },
  ];
}

export type ReadinessKind =
  | "detecting"
  | "error"
  | "unknown"
  | "ready"
  | "not_ready";

export interface ReadinessView {
  kind: ReadinessKind;
  envHard: boolean;
  envColor: string;
  envSub: string;
  headline: string;
  suggestion: string | null;
  allOk: boolean;
}

/**
 * Derive HomePage readiness presentation without conflating request errors,
 * detecting, unknown state, and confirmed missing components.
 */
export function buildReadinessView(
  ready: ReadinessSnapshot | null,
  readyError: string | null,
  readyBusy: boolean,
): ReadinessView {
  if (!ready || readyError) {
    if (readyError) {
      return {
        kind: "error",
        envHard: false,
        envColor: "var(--warn)",
        envSub: "环境状态 · 获取失败",
        headline: `获取环境状态失败：${readyError}`,
        suggestion: "请点击「重新检测」重试。",
        allOk: false,
      };
    }
    if (readyBusy) {
      return {
        kind: "detecting",
        envHard: false,
        envColor: "var(--text-primary)",
        envSub: "环境状态 · 检测中…",
        headline: "正在检测环境…",
        suggestion: null,
        allOk: false,
      };
    }
    return {
      kind: "unknown",
      envHard: false,
      envColor: "var(--text-muted)",
      envSub: "环境状态 · 未知",
      headline: "环境状态未知",
      suggestion: "点击「重新检测」获取当前状态。",
      allOk: false,
    };
  }

  const allOk =
    ready.pad_ok && ready.capture_ok && ready.ocr_ok && ready.game_found;
  if (allOk) {
    return {
      kind: "ready",
      envHard: false,
      envColor: "var(--success)",
      envSub: "环境状态 · 全部就绪",
      headline: "环境就绪，可以开始挂机。",
      suggestion: null,
      allOk: true,
    };
  }

  const envHard = !ready.capture_ok || !ready.ocr_ok;
  const envSub = !ready.capture_ok
    ? "环境状态 · 未检测到 WGC 支持"
    : !ready.ocr_ok
      ? "环境状态 · OCR 不可用"
      : !ready.pad_ok
        ? "环境状态 · 缺手柄驱动"
        : "环境状态 · 未找到游戏";

  const problems = [
    !ready.capture_ok ? "未检测到 WGC 后台捕获支持" : "",
    !ready.ocr_ok ? "OCR 不可用" : "",
    !ready.pad_ok ? "手柄驱动未就绪" : "",
    !ready.game_found ? "游戏窗口未找到" : "",
  ].filter(Boolean);

  const suggestion = !ready.capture_ok
    ? "请在设置 → 捕获与识别切换捕获模式"
    : !ready.ocr_ok
      ? "请检查内置模型或重新安装程序"
      : !ready.pad_ok
        ? "请在设置 → 手柄检查驱动或代理状态"
        : "请先启动游戏";

  return {
    kind: "not_ready",
    envHard,
    envColor: envHard ? "var(--danger)" : "var(--warn)",
    envSub,
    headline: problems.join(" · "),
    suggestion,
    allOk: false,
  };
}
