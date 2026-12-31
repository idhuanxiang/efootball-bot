import { moduleAutosave } from "../moduleAutosave";
import { studConfigKey } from "../studGuard";
import { decisionHint, type DecisionStage } from "../decisionHint";
import { isWindowRecoveryIssue } from "../windowRecovery";
import { useQueueProgress } from "../useQueueProgress";
import { resumeLabel } from "../steamQueuePlan";
import "./botWorkspace.css";
import TaskQueuePanel from "./TaskQueuePanel";
import { inferStudTask, missingTaskGoals, studFlowLabel, taskOrderLabel, taskSummary } from "../steamQueuePlan";
import { botRailStats } from "../botRailStats";
import { finishCurrentControl } from "../finishCurrentMatch";
import { recoveryText, taskPresentation } from "../eta";
import { useCallback, useEffect, useRef, useState } from "react";
import { useMotion } from "../motion";
import {
  botPause,
  botResume,
  botStart,
  botStop,
  botFinishCurrentMatch,
  botSwitchScenario,
  friendlyInvokeError,
  getConfig,
  listModules,
  manualStopReport,
  type ManualStopReport,
  padBackendStatus,
  previewStart,
  previewStatus,
  previewStop,
  changedConfigFields,
  patchConfig,
  setRightPanelWidth,
} from "../api";
import type { AppConfig, BotModule, BotStatus } from "../api";
import type { ProxyUpdatePrompt } from "../components/ProxyUpdateDialog";
import { useBotStatus } from "../botStatus";
import {
  AccentButton,
  Card,
  GhostButton,
  Kbd,
  Muted,
  SectionTitle,
  SettingRow,
  Toggle,
} from "../components/ui";
import { Dropdown } from "../components/Dropdown";
import FeedbackResult from "../components/FeedbackResult";
import { queueGoalIssue, type QueueGoalIssue } from "../components/QueueGoalDialog";
import { describeRunStep, formatLastAction } from "../actionLabels";
import { ModuleIcon } from "../components/ModuleIcon";
import { PreMatch } from "../components/PreMatch";
import { PreviewPanel } from "../components/PreviewPanel";
import { SideList } from "../components/SideList";
import {
  HotkeyChip,
  hotkeySpecDisplay,
} from "../components/ModuleForms";
import { BotStatsGrid, RunStepIndicator } from "./bot/BotStatsGrid";
import type { LeftId } from "./bot/helpers";
import { ModuleSettings } from "./bot/ModuleSettings";
import {
  FALLBACK_MODULES,
  LEFT_ITEMS,
  MODULE_META,
  RAIL_WIDTH_KEY,
  START_CONFIRMED_KEY,
} from "./bot/botPageConstants";
import { BotModals } from "./bot/BotModals";
import { BotRightRail } from "./bot/BotRightRail";
import { StudGuardPanel, useStudGuard } from "./bot/StudGuardPanel";

async function saveModuleConfig(draft: AppConfig, baseline: string | null) {
  if (baseline === null) throw new Error("模块设置尚未读取");
  const changes = changedConfigFields(JSON.parse(baseline), draft);
  if (Object.keys(changes).length > 0) return patchConfig(changes);
}

function decisionStageTone(stage?: DecisionStage): {
  dot: string;
  text: string;
  bg: string;
  border: string;
} {
  if (stage === "progressed") {
    return {
      dot: "var(--success)",
      text: "var(--success)",
      bg: "color-mix(in srgb, var(--success) 14%, transparent)",
      border: "color-mix(in srgb, var(--success) 32%, transparent)",
    };
  }
  if (stage === "insufficient_evidence") {
    return {
      dot: "var(--warn)",
      text: "var(--warn)",
      bg: "color-mix(in srgb, var(--warn) 14%, transparent)",
      border: "color-mix(in srgb, var(--warn) 32%, transparent)",
    };
  }
  if (stage === "submitted" || stage === "proxy_read") {
    return {
      dot: "var(--accent-glow)",
      text: "var(--accent-glow)",
      bg: "color-mix(in srgb, var(--accent-glow) 14%, transparent)",
      border: "color-mix(in srgb, var(--accent-glow) 32%, transparent)",
    };
  }
  return {
    dot: "var(--text-secondary)",
    text: "var(--text-secondary)",
    bg: "var(--surface-hover)",
    border: "var(--border)",
  };
}

export default function BotPage({
  initialModule,
  onSelectedChange,
  onSwapTutorial,
}: {
  initialModule?: string | null;
  /** 外壳已渲染全局左导航轨道时置 true，页内不再重复一份模块列表。 */
  /** 上报当前选中的模块，供全局左栏高亮（页内切模块时也要同步）。 */
  onSelectedChange?: (id: string) => void;
  onSwapTutorial: () => void;
}) {
  const { reduced } = useMotion();
  const [modules, setModules] = useState<BotModule[]>([]);
  // 模块清单来源/加载态只用于内部判定，左栏按原版不再显示加载提示。
  const [, setModulesFromBackend] = useState(false);
  const [, setModulesLoading] = useState(true);
  const [selected, setSelected] = useState<LeftId>("intl");
  // 概览展示预览、场次和最近异常。
  const [railTab, setRailTab] = useState<"overview" | "preview" | "stats" | "log">("overview");
  const [issueExpanded, setIssueExpanded] = useState(false);
  // Match the single-column breakpoint in index.css. Mount only one preview.
  const [compact, setCompact] = useState(() => window.matchMedia("(max-width: 800px)").matches);
  useEffect(() => {
    const query = window.matchMedia("(max-width: 800px)");
    const sync = () => setCompact(query.matches);
    query.addEventListener("change", sync);
    sync();
    return () => query.removeEventListener("change", sync);
  }, []);
  const [previewOn, setPreviewOn] = useState(false);
  const [previewMsg, setPreviewMsg] = useState<string | null>(null);
  // 状态来自共享 BotStatusProvider（全应用唯一的 1s 轮询），本页
  // 不再自己轮询 bot_status；动作返回的状态经 updateStatus 并入共享态。
  const {
    status,
    error: statusError,
    transition,
    updateStatus,
    markTransition,
    clearTransition,
    rescueBusy,
    rescueAllowed,
    rescueWindow,
    isRescueBusy,
  } = useBotStatus();

  // 独立预览：开关拨动即调后端 preview_start / preview_stop（不只是
  // 本地 state——旧版开关只改本地态，点“开启预览”实际什么都没做）。
  // 会话在跑时 preview_start 只回提示、不另开线程（后端已处理）。
  const previewOnRef = useRef(previewOn);
  const previewPreference = useRef<boolean | null>(null);
  const startedPreviewHereRef = useRef(false);
  previewOnRef.current = previewOn;

  useEffect(() => {
    let cancelled = false;
    void previewStatus()
      .then((s) => {
        if (!cancelled && previewPreference.current === null && s.running) setPreviewOn(true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      if (previewOnRef.current && startedPreviewHereRef.current) {
        startedPreviewHereRef.current = false;
        void previewStop().catch(() => {});
      }
    };
  }, []);

  const togglePreview = useCallback(async () => {
    const next = !previewOn;
    previewPreference.current = next;
    setPreviewOn(next);
    if (next) {
      try {
        startedPreviewHereRef.current = true;
        setPreviewMsg(await previewStart());
      } catch (err) {
        startedPreviewHereRef.current = false;
        setPreviewMsg(friendlyInvokeError(err));
        setPreviewOn(false);
      }
    } else {
      try {
        startedPreviewHereRef.current = false;
        await previewStop();
        setPreviewMsg(null);
      } catch (err) {
        setPreviewMsg(friendlyInvokeError(err));
      }
    }
  }, [previewOn]);

  // 独立预览：会话结束（running true→false）时开关还开着，重新拉起
  // 独立预览线程——`start` 成功时后端已先停掉它，会话一停画面就断，
  // 必须接回来；会话在跑期间帧环由 worker 喂，不用管。
  const prevRunningForPreviewRef = useRef<boolean | undefined>(undefined);
  useEffect(() => {
    const was = prevRunningForPreviewRef.current;
    prevRunningForPreviewRef.current = status?.running;
    if (status?.running === true && was !== true && previewPreference.current === null) {
      setPreviewOn(true);
      startedPreviewHereRef.current = true;
      void previewStart().catch(() => {});
    }
    if (was === true && status?.running === false && previewPreference.current === null) {
      setPreviewOn(false);
    } else if (was === true && status?.running === false && previewOn) {
      void (async () => {
        try {
          startedPreviewHereRef.current = true;
          setPreviewMsg(await previewStart());
        } catch (err) {
          setPreviewMsg(friendlyInvokeError(err));
        }
      })();
    }
  }, [status?.running, previewOn]);
  const [error, setError] = useState<string | null>(null);
  const [rescueFeedback, setRescueFeedback] = useState<{ message: string; failed: boolean } | null>(null);
  const onRescue = async () => {
    setRescueFeedback(null);
    try {
      setRescueFeedback({ message: await rescueWindow(), failed: false });
      setError(null);
    } catch (err) {
      setRescueFeedback({ message: friendlyInvokeError(err), failed: true });
    }
  };
  useEffect(() => { setRescueFeedback(null); }, [status?.session_generation]);
  const [busy, setBusy] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);

  const draftRef = useRef<AppConfig | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  const [waitingForApply, setWaitingForApply] = useState(false);
  const [config, setConfigDraft] = useState<AppConfig | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const [configMsg, setConfigMsg] = useState<string | null>(null);
  const [configSaving, setConfigSaving] = useState(false);
  /** 最近一次落盘成功的配置快照（T1 dirty 判断口径：草稿 ≠ 快照即有未保存改动）。 */
  const savedRef = useRef<string | null>(null);

  // D9：首次确认状态放前端本地（localStorage），不污染配置。
  const [firstTime, setFirstTime] = useState(() => {
    try {
      return localStorage.getItem(START_CONFIRMED_KEY) !== "1";
    } catch {
      return true;
    }
  });
  const [showConfirm, setShowConfirm] = useState(false);
  const [proxyPrompt, setProxyPrompt] = useState<ProxyUpdatePrompt | null>(null);
  const proxyDismissedRef = useRef(false);
  const [showManualStop, setShowManualStop] = useState(false);
  const [includeScreenshot, setIncludeScreenshot] = useState(false);
  const [stopReport, setStopReport] = useState<ManualStopReport | null>(null);
  const [manualStopMsg, setManualStopMsg] = useState<string | null>(null);

  // F2：1s 轮询不再每秒覆盖用户选择。只有在后端 active_scenario
  // 真的变化（或 running 状态变化）时才同步；且用户刚点过 5s 内
  // 一律不覆盖，给“切换场景”按钮留出操作窗口。
  const lastUserPickRef = useRef(0);
  const prevScenarioRef = useRef<string | null | undefined>(undefined);
  const prevRunningRef = useRef<boolean | undefined>(undefined);

  const pickModule = useCallback(
    (id: LeftId) => {
      lastUserPickRef.current = Date.now();
      setSelected(id);
      onSelectedChange?.(id);
    },
    [onSelectedChange],
  );

  // 首页快捷卡 / 上次模块切换跳过来时选中对应模块；"prematch" 为赛前设置。
  useEffect(() => {
    if (!initialModule) return;
    if (initialModule === "prematch" || initialModule === "task-queue" || initialModule === "stud") pickModule(initialModule);
    else if (initialModule === "intlstudbuy" || initialModule === "intlstudtrain" || initialModule === "intlstud") {
      pickModule("stud");
    } else if (
      initialModule === "intl" ||
      initialModule === "intlweekly" ||
      initialModule === "intlladder"
    ) {
      pickModule(initialModule);
    }
  }, [initialModule, pickModule]);

  const loadModules = useCallback(async () => {
    try {
      const list = await listModules();
      setModules(list);
      setModulesFromBackend(true);
    } catch {
      setModules(FALLBACK_MODULES);
      setModulesFromBackend(false);
    } finally {
      setModulesLoading(false);
    }
  }, []);

  // F2：共享状态变化时才同步用户选择。种马的两个启动入口映射回同一左栏项。
  useEffect(() => {
    if (!status) return;
    const scenarioChanged = status.active_scenario !== prevScenarioRef.current;
    const runningChanged = status.running !== prevRunningRef.current;
    prevScenarioRef.current = status.active_scenario;
    prevRunningRef.current = status.running;
    const pickedRecently = Date.now() - lastUserPickRef.current < 5000;
    if (
      selected !== "prematch" && selected !== "task-queue" && status.active_scenario &&
      !pickedRecently &&
      (scenarioChanged || runningChanged)
    ) {
      if (
        status.active_scenario === "intlstudbuy" ||
        status.active_scenario === "intlstudtrain" ||
        status.active_scenario === "intlstud"
      ) {
        setSelected("stud");
      } else if (
        status.active_scenario === "intl" ||
        status.active_scenario === "intlweekly" ||
        status.active_scenario === "intlladder"
      ) {
        setSelected(status.active_scenario);
      }
    }
  }, [selected, status]);

  useEffect(() => {
    let current = true;
    void loadModules();
    void (async () => {
      try {
        if (!await moduleAutosave.flush()) throw new Error("上次修改尚未保存，请重试");
        const cfg = await getConfig();
        if (!current) return;
        draftRef.current = cfg;
        savedRef.current = JSON.stringify(cfg);
        setConfigDraft(cfg);
        setConfigError(null);
      } catch (err) {
        if (current) setConfigError(friendlyInvokeError(err));
      }
    })();
    const flush = () => { void moduleAutosave.flush(); };
    window.addEventListener("pagehide", flush);
    return () => {
      current = false;
      window.removeEventListener("pagehide", flush);
      flush();
    };
  }, [loadModules]);

  // Queue writes use their own save gate. Keep them out of the module draft.
  const [plan, setPlan] = useState<{ enabled: boolean; tasks: string[] }>();
  const onPlan = useCallback((enabled: boolean, tasks: string[]) => setPlan({ enabled, tasks }), []);
  const planRef = useRef<{ enabled: boolean; tasks: string[] } | undefined>(undefined);
  planRef.current = plan;

  const syncSavedStudQueue = useCallback((savedCfg: AppConfig) => {
    const before = savedRef.current ? (JSON.parse(savedRef.current) as AppConfig).StudTraining : undefined;
    if (before?.BuyEnabled === savedCfg.StudTraining?.BuyEnabled &&
        before?.TrainEnabled === savedCfg.StudTraining?.TrainEnabled) return;
    const inferred = inferStudTask(savedCfg);
    if (!inferred) return;
    const enabled = planRef.current?.enabled ?? savedCfg.TaskQueueEnabled ?? false;
    const tasks = planRef.current?.tasks ?? savedCfg.SteamRotationTasks ?? [];
    if (!Array.isArray(tasks)) return;
    let changed = false;
    const nextTasks = tasks.map((t) => {
      if (t === "intlstud" || t === "intlstudbuy" || t === "intlstudtrain") {
        if (t !== inferred) changed = true;
        return inferred;
      }
      return t;
    });
    if (!changed) return;
    // The host commits mode and queue together under the config write lock.
    onPlan(enabled, nextTasks);
  }, [onPlan]);

  const [configSaveTick, setConfigSaveTick] = useState(0);
  const saveDraft = useCallback((next: AppConfig, immediate = false) => {
    draftRef.current = next;
    setConfigDraft(next);
    setConfigSaving(true);
    setSaveFailed(false);
    setConfigMsg(null);
    moduleAutosave.schedule(async () => {
      try {
        const receipt = await saveModuleConfig(next, savedRef.current);
        syncSavedStudQueue(next);
        savedRef.current = JSON.stringify(next);
        if (receipt) {
          setConfigSaveTick((t) => t + 1);
          setWaitingForApply(receipt.pending === true);
        }
        if (draftRef.current === next) {
          setConfigMsg("已自动保存");
          setSaveFailed(false);
        }
      } catch (err) {
        if (draftRef.current === next) {
          setSaveFailed(true);
          setConfigMsg(`自动保存失败：${friendlyInvokeError(err)}`);
        }
        throw err;
      } finally {
        if (draftRef.current === next) setConfigSaving(false);
      }
    });
    if (immediate) void moduleAutosave.flush();
  }, [syncSavedStudQueue]);

  const patch = useCallback((fn: (d: AppConfig) => void) => {
    if (!draftRef.current) return;
    const next = structuredClone(draftRef.current);
    fn(next);
    saveDraft(next);
  }, [saveDraft]);

  const [queueIssue, setQueueIssue] = useState<QueueGoalIssue | null>(null);

  const run = async (
    key: string,
    fn: () => Promise<BotStatus>,
    label: string,
  ) => {
    setBusy(key);
    setError(null);
    try {
      const s = await fn();
      updateStatus(s);
    } catch (err) {
      clearTransition();
      const reason = friendlyInvokeError(err);
      const goal = key === "start" ? queueGoalIssue(reason) : null;
      if (goal) setQueueIssue(goal);
      else setError(`${label}失败：${reason}`);
    } finally {
      setBusy(null);
    }
  };

  /** 左栏选中项对应的实际启动场景 id（技巧工坊由购买/培训双开关自动推断）。 */
  const inferredStud = inferStudTask(config);
  const effectiveModuleId =
    selected === "prematch" || selected === "task-queue"
      ? null
      : selected === "stud"
        ? (inferredStud ?? "intlstud")
        : selected;
  const selectedModule =
    modules.find((m) => m.id === effectiveModuleId) ??
    FALLBACK_MODULES.find((m) => m.id === effectiveModuleId) ??
    null;
  const meta = effectiveModuleId ? MODULE_META[effectiveModuleId] : null;
  const studGoalText = config && inferredStud ? taskSummary(config, "stud", inferredStud) : "";

  // D9：首次启动先弹确认（5 秒倒计时），确认后记“首次已读”，之后直接启动。
  // 启动和切换都要等最后一次写入，包含写入中又改回原值的情况。
  const resumeQueue = useRef(false);
  const autoTasks = plan?.enabled ?? config?.TaskQueueEnabled ?? false;
  const plannedTasks = plan?.tasks ?? config?.SteamRotationTasks ?? [];
  const orderLabel = taskOrderLabel(plannedTasks);
  const missingGoals = autoTasks && config ? missingTaskGoals(config, plannedTasks) : [];
  const queued = Boolean(autoTasks || config?.SteamRotationEnabled);
  const studBlocked = selected === "stud" && !autoTasks && (!inferredStud || !studGoalText);
  const studGuardEnabled = selected === "stud" && !!status && !status.running && !status.paused
    && !status.stop_pending && !status.steam_rotation_active && !statusError && !transition && !rescueBusy
    && (status.session_phase === "idle" || status.session_phase === "failed");
  const guardConfig = studConfigKey(config);
  const studGuardSessionKey = String(status?.session_generation ?? "");
  const studGuard = useStudGuard(studGuardEnabled, studGuardSessionKey, JSON.stringify([studGuardSessionKey, inferredStud, guardConfig, queued]), inferredStud, guardConfig, queued);
  const studGuardBlocked = selected === "stud" && (!studGuardEnabled || !!studGuard.blockReason);
  const studGuardVisualBlocked = selected === "stud" && (!studGuardEnabled || !!studGuard.displayBlockReason);
  const openTask = (id: string) => {
    if (id === "intlstudbuy" || id === "intlstudtrain" || id === "intlstud") {
      pickModule("stud");
    } else if (id === "intl" || id === "intlweekly" || id === "intlladder") {
      pickModule(id);
    }
  };
  const { checkpoint, pending: resumePending, failed: resumeError, retry: retryResume } = useQueueProgress(
    queued && !status?.running && !status?.steam_rotation_active,
    effectiveModuleId || "intl",
    JSON.stringify([autoTasks, plannedTasks, config?.SteamRotationEnabled, configSaveTick]),
  );
  const resumeCount = checkpoint?.resume_count ?? 0;
  const doStart = async (skipProxyCheck = false) => {
    if (!selectedModule || busy !== null || isRescueBusy() || studGuardBlocked || studGuard.isBusy()) return;
    if (!config || !await moduleAutosave.flush() || draftRef.current !== config) return;
    const studStartToken = selected === "stud" ? await studGuard.verifyBeforeStart() : null;
    if (selected === "stud" && !studStartToken) return;
    if (isRescueBusy() || draftRef.current !== config) return;
    markTransition("starting");
    setRescueFeedback(null);
    setBusy("start");
    setError(null);
    if (!skipProxyCheck && !proxyDismissedRef.current) {
      try {
        const s = await padBackendStatus();
        if (s.backend === "XInputProxy" && s.proxy_outdated) {
          clearTransition();
          setBusy(null);
          setProxyPrompt({
            reason: s.proxy_outdated_reason ?? "游戏目录中的代理 DLL 版本较旧，建议更新。",
            gameRunning: s.game_running,
            gameDir: s.game_dir,
          });
          return;
        }
      } catch {
        /* 探测失败不阻断挂机启动 */
      }
    }
    if (isRescueBusy() || draftRef.current !== config) {
      clearTransition();
      setBusy(null);
      return;
    }
    markTransition("starting");
    void run("start", () => botStart(selectedModule.id, false, resumeQueue.current, studStartToken), "启动");
  };

  const requestStart = (resume = false) => {
    if (!selectedModule || isRescueBusy() || studGuardBlocked || studGuard.isBusy()) return;
    resumeQueue.current = resume;
    if (firstTime) setShowConfirm(true);
    else void doStart();
  };

  const confirmStart = () => {
    setShowConfirm(false);
    setFirstTime(false);
    try {
      localStorage.setItem(START_CONFIRMED_KEY, "1");
    } catch {
      /* 本地记忆写失败不影响本次启动 */
    }
    void doStart();
  };

  const onSwitch = async () => {
    if (!selectedModule || !config || !await moduleAutosave.flush() || draftRef.current !== config) return;
    setSwitching(true);
    setError(null);
    try {
      const s = await botSwitchScenario(selectedModule.id);
      updateStatus(s);
    } catch (err) {
      setError(`切换场景失败：${friendlyInvokeError(err)}`);
    } finally {
      setSwitching(false);
    }
  };

  // D8：停止并反馈——确认后采集停止前的缓存状态。
  const onManualStop = async (note: string) => {
    setShowManualStop(false);
    setBusy("manual-stop");
    setManualStopMsg(null);
    try {
      setStopReport(await manualStopReport(note, includeScreenshot));
      setIncludeScreenshot(false);
    } catch (err) {
      setManualStopMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
    }
  };

  const running = status?.running === true;
  const finishControl = finishCurrentControl(status);
  const paused = status?.paused === true;
  const pausePending = typeof status?.pause_pending === "boolean";
  // 右栏宽（拖动调宽，落本地记忆 + 写回配置）与折叠态。
  // 本地记忆负责“立刻可用”（不用等配置读完），配置里的
  // `Appearance.RightPanelWidth` 才是跨机器/清缓存后仍生效的那份。
  const [railWidth, setRailWidth] = useState(() => {
    try {
      const v = Number(localStorage.getItem(RAIL_WIDTH_KEY));
      return Number.isFinite(v) && v >= 280 && v <= 520 ? v : 360;
    } catch {
      return 360;
    }
  });
  const railWidthRef = useRef(railWidth);
  const [railCollapsed, setRailCollapsed] = useState(false);
  const topPreview = compact && !railCollapsed && railTab === "overview";
  // 配置到手且本地没有记忆时，用配置里的宽度（换机器/清缓存后还原）。
  useEffect(() => {
    if (!config) return;
    let hasLocal = false;
    try {
      hasLocal = localStorage.getItem(RAIL_WIDTH_KEY) !== null;
    } catch {
      /* 读不到 localStorage 就当没有记忆 */
    }
    if (hasLocal) return;
    const v = Number(config.Appearance?.RightPanelWidth ?? 0);
    if (Number.isFinite(v) && v >= 280 && v <= 520) {
      railWidthRef.current = v;
      setRailWidth(v);
    }
  }, [config]);
  // 拖动结束：先落本地，再回写配置（失败只影响跨机器记忆，不影响本次宽度）。
  const persistRailWidth = useCallback(async (w: number) => {
    try {
      localStorage.setItem(RAIL_WIDTH_KEY, String(w));
    } catch {
      /* 本地写失败不影响本次宽度 */
    }
    try {
      // 只写这一个字段：整份 set_config 会把设置页正在编辑的其他字段
      // 一起回写，和这里形成「谁最后保存谁赢」的覆盖竞态。
      await setRightPanelWidth(w);
    } catch {
      /* 配置回写失败不打扰用户：下次拖动会再试 */
    }
  }, []);
  const railDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    railDragCleanupRef.current?.();
  }, []);
  const onRailDragStart = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault();
      railDragCleanupRef.current?.();
      const startX = e.clientX;
      const startW = railWidthRef.current;
      const onMove = (ev: PointerEvent) => {
        const w = Math.min(520, Math.max(280, startW + (startX - ev.clientX)));
        railWidthRef.current = w;
        setRailWidth(w);
      };
      const cleanup = () => {
        document.removeEventListener("pointermove", onMove);
        document.removeEventListener("pointerup", onUp);
        document.removeEventListener("pointercancel", onUp);
        if (railDragCleanupRef.current === cleanup) {
          railDragCleanupRef.current = null;
        }
      };
      const onUp = () => {
        cleanup();
        void persistRailWidth(railWidthRef.current);
      };
      railDragCleanupRef.current = cleanup;
      document.addEventListener("pointermove", onMove);
      document.addEventListener("pointerup", onUp);
      document.addEventListener("pointercancel", onUp);
    },
    [persistRailWidth],
  );
  const hotkeySpec = config?.Hotkey
    ? hotkeySpecDisplay(
        config.Hotkey.VirtualKey ?? 0x54,
        config.Hotkey.Modifiers ?? 2,
        config.Hotkey.IsMouse ?? false,
      )
    : "Ctrl+T";

  const pauseKey = status?.hotkey_active === undefined ? hotkeySpec : status.hotkey_active;
  const resumeKey = status?.resume_hotkey_active;
  const railTabs: { id: typeof railTab; name: string }[] = [
    { id: "overview", name: "概览" },
    { id: "preview", name: "画面" },
    { id: "stats", name: "统计" },
    { id: "log", name: "日志" },
  ];

  const previewBlock = (
    <div className="shrink-0">
      <div className="flex flex-nowrap items-center justify-between gap-2">
        <span className="flex items-center gap-1.5 whitespace-nowrap text-sm font-semibold">
          <span
            aria-hidden="true"
            className="block h-3 w-[3px] shrink-0 rounded-full"
            style={{ background: "var(--accent)" }}
          />
          实时画面
        </span>
        <GhostButton small onClick={() => void togglePreview()}>
          {previewOn ? "关闭预览" : "开启预览"}
        </GhostButton>
      </div>
      {previewMsg && previewMsg.includes("失败") ? (
        <p className="mt-1 text-xs" style={{ color: "var(--danger)" }}>
          {previewMsg}
        </p>
      ) : null}
      <div className="mt-1.5">
        {previewOn ? (
          <PreviewPanel
            bare
            intervalMs={config?.PreviewIntervalMs}
            captureEpoch={`${running}:${paused}:${status?.started_at_ms ?? ""}`}
          />
        ) : (
          <div
            className="run-preview-empty flex w-full items-center justify-center gap-2 rounded-xl"
            style={{
              background: "var(--surface-subtle)",
              border: "1px solid var(--border)",
            }}
          >
            <span className="text-sec">
              <ModuleIcon icon="monitor" size={30} />
            </span>
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              开启预览后可查看游戏画面
            </span>
          </div>
        )}
      </div>
    </div>
  );

  // Both rail views use the same active-session slots.
  const statCells = botRailStats(status);
  const recovery = running && !paused && !pausePending && !status?.stop_pending && !transition &&
    status?.session_phase === "running" && !statusError ? recoveryText(status.task_status) : null;
  const task = running && status?.task_status && !status.active_scenario?.startsWith("intlstud")
    ? taskPresentation(status.task_status, paused) : null;
  const viewingOtherTask = running && selectedModule && status?.active_scenario &&
    status.active_scenario !== selectedModule.id;
  const stateLabel = viewingOtherTask ? "查看设置" : statusError ? "连接异常" : status?.stop_pending ? "停止中" :
    pausePending ? "切换中" : paused ? "已暂停" : recovery ? "恢复中" :
    running ? "运行中" : status?.steam_rotation_active ? "队列切换中" : busy === "start" ? "启动中" : "待机";
  const evidence = status && !paused && !transition ? decisionHint(status) : null;
  const statsBlock = (() => {
    if (!status) return <Muted>{error ?? statusError ?? "读取中…"}</Muted>;
    if (statCells.length === 0 && !status.stop_reason && !status.last_error && status.matches_done === 0) {
      return <Muted>{statusError ?? "尚未开始挂机，统计会在开始后出现。"}</Muted>;
    }
    return (
      <div>
        {/* 2×2 统计格：对齐 C# RightStatsBox（紧凑单行，独立 memo 隔离高频刷新） */}
        <BotStatsGrid cells={statCells} />
        {railTab === "stats" ? (
          <>
            <p className="mt-2.5 text-xs" style={{ color: "var(--text-secondary)" }}>
              状态：
              {pausePending ? describeRunStep(status) : status.paused ? "已暂停" : recovery ? "恢复中" : status.running ? "运行中" : "已停止"}
              {status.active_scenario ? ` · 当前场景 ${status.active_scenario}` : ""}
            </p>
            {status.last_action && (
              <p className="mt-1 text-xs" style={{ color: "var(--text-secondary)" }}>
                最近动作：{formatLastAction(status.last_action)}
              </p>
            )}
            <div className="mt-2.5 flex flex-wrap gap-2">
              <HotkeyChip config={config} active={status.running ? status.hotkey_active : undefined} />
            </div>
          </>
        ) : null}
        {statusError && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }} role="status">{statusError}</p>
        )}
        {status.last_error && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--danger)" }}>
            最近错误：{status.last_error}
          </p>
        )}
        {!status.running && status.stop_reason ? (
          <p className="mt-1.5 whitespace-pre-wrap text-xs" style={{ color: "var(--text-secondary)" }}>
            停止原因：{status.stop_reason}
          </p>
        ) : null}
        {!status.running && isWindowRecoveryIssue(status.last_error, status.stop_reason) && (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
            <GhostButton small disabled={!rescueAllowed || rescueBusy || busy !== null} onClick={() => void onRescue()}>
              {rescueBusy ? "恢复核验中…" : "恢复并核验"}
            </GhostButton>
            <span style={{ color: "var(--text-secondary)" }}>恢复成功后可重新开始；原停止原因留供排查。</span>
          </div>
        )}
        {rescueFeedback && <p className="mt-1.5 text-xs break-words" role="status"
          style={{ color: rescueFeedback.failed ? "var(--danger)" : "var(--text-secondary)" }}>
          {rescueFeedback.message}
        </p>}
        {status.warnings && status.warnings.length > 0 ? (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }}>
            {status.warnings.join("；")}
          </p>
        ) : null}
        {status.running && status.hotkey_available === false && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }}>
            全局热键不可用（Ctrl+T），请用界面按钮控制
          </p>
        )}
      </div>
    );
  })();

  return (
    <>
    <div className="bot-layout">
        {/* 左栏：赛前快捷设置与四个功能模块 */}
        <SideList
          title="选择任务"
          responsive
          active={selected}
          onSelect={(id) => pickModule(id as LeftId)}
          items={LEFT_ITEMS.map((item) => {
            const itemRunning =
              running &&
              status?.active_scenario &&
              (item.id === "stud"
                ? status.active_scenario === "intlstud" ||
                  status.active_scenario === "intlstudbuy" ||
                  status.active_scenario === "intlstudtrain"
                : status.active_scenario === item.id);
            return {
              id: item.id,
              name: item.name,
              icon: <ModuleIcon icon={item.icon} />,
              badge: itemRunning ? "运行中" : undefined,
            };
          })}
        />
        {/* 中栏：模块内容（独立纵向滚动） */}
        <div className="bot-content">
          {topPreview && <Card className="p-3">{previewBlock}</Card>}
          {selected === "prematch" ? (
            <div className="flex min-w-0 flex-col gap-3">
              <Card>
                <SectionTitle>赛前快捷设置</SectionTitle>
                <Muted>启动游戏，或打开官方设置工具调整窗口分辨率和按键。</Muted>
                <div className="mt-3">
                  <PreMatch />
                </div>
              </Card>
              <Card>
                <SectionTitle>挂机画面设置</SectionTitle>
                <Muted>挂机时自动调整运行中的游戏窗口，不修改 settings.dat（不影响键位、手柄与音频）；下次开始挂机生效。</Muted>
                <div className="mt-3 flex flex-col divide-y" style={{ borderColor: "var(--border)" }}>
                  <SettingRow
                    title="挂机时自动切换窗口模式"
                    desc="启动时核实画面稳定后调整到所选分辨率。比赛中接手也会检测，加载或画面不完整时等待。独占全屏保留原画面。"
                  >
                    <Toggle
                      label="挂机时自动切换窗口模式"
                      checked={config?.AutoWindowMode ?? true}
                      disabled={!config || configSaving}
                      onChange={(v) => {
                        if (!config) return;
                        const next = { ...structuredClone(config), AutoWindowMode: v };
                        saveDraft(next, true);
                      }}
                    />
                  </SettingRow>
                  <SettingRow
                    title="挂机分辨率"
                    desc="支持游戏原生提供的四档 16:9 窗口分辨率。"
                  >
                    <Dropdown
                      value={config?.BotWindowResolution ?? "1280x720"}
                      ariaLabel="挂机分辨率"
                      disabled={!config || configSaving || (config.AutoWindowMode ?? true) === false}
                      onChange={(v) => {
                        if (!config) return;
                        const next = { ...structuredClone(config), BotWindowResolution: v };
                        saveDraft(next, true);
                      }}
                      className="rounded-lg px-2 py-1.5 text-sm"
                      options={[
                        { value: "1280x720", label: "1280 × 720（推荐）" },
                        { value: "1600x900", label: "1600 × 900" },
                        { value: "1920x1080", label: "1920 × 1080" },
                        { value: "2240x1260", label: "2240 × 1260" },
                      ]}
                    />
                  </SettingRow>
                  <SettingRow
                    title="停止挂机后恢复原始窗口"
                    desc="停止挂机或关闭软件后自动还原窗口大小、位置与样式；异常退出时下次启动也会自动恢复。"
                  >
                    <Toggle
                      label="停止挂机后恢复原始窗口"
                      checked={config?.RestoreWindowOnStop ?? true}
                      disabled={!config || configSaving || (config.AutoWindowMode ?? true) === false}
                      onChange={(v) => {
                        if (!config) return;
                        const next = { ...structuredClone(config), RestoreWindowOnStop: v };
                        saveDraft(next, true);
                      }}
                    />
                  </SettingRow>
                </div>
                {configMsg ? <div className="mt-2"><Muted>{configMsg}</Muted></div> : null}
              </Card>
            </div>
          ) : selected === "task-queue" ? (
            <TaskQueuePanel running={!!status?.running || !!status?.steam_rotation_active}
              botBusy={busy !== null || status?.session_phase === "starting" || !!status?.stop_pending}
              draft={config} onPlan={onPlan} onOpenTask={openTask} />
          ) : meta && selectedModule ? (
            <>
              <Card className={`run-console ${running && !paused && !statusError && !recovery ? "run-console-live" : ""}`}>
                {(() => {
                  const isIdle = !running && !status?.steam_rotation_active;
                  const showRunStep = Boolean(
                    !isIdle || statusError || recovery || missingGoals.length > 0 || transition,
                  );
                  const muteToggle = (
                    <span className="run-mute flex items-center gap-2 text-sm">
                      <Toggle
                        label="挂机时静音游戏"
                        checked={config?.Audio?.MuteGame ?? true}
                        disabled={!config}
                        onChange={(v) => {
                          if (!config) return;
                          const next = structuredClone(config);
                          next.Audio = { ...(next.Audio ?? {}), MuteGame: v };
                          saveDraft(next, true);
                        }}
                      />
                      挂机时静音游戏
                    </span>
                  );
                  const hasReconciledOldBatch = selected === "stud" && Boolean(studGuard.displaySummary && !studGuard.displaySummary.pending);
                  const resumeOldBatchActive = hasReconciledOldBatch && studGuard.resumeOldBatch;
                  const primaryAction = isIdle ? (
                    <AccentButton
                      disabled={busy !== null || rescueBusy || !selectedModule || status?.stop_pending || resumePending || !config || studBlocked || studGuardVisualBlocked}
                      title={studGuardVisualBlocked ? studGuard.displayBlockReason || "暂不能读取当前账号的工坊记录" : studBlocked ? (!inferredStud ? "请至少开启「购买胚子」或「技巧培训」" : "请先设置有效的购买或训练数量") : undefined}
                      onClick={() => requestStart()}
                    >
                      {status?.stop_pending ? "停止中…" : busy === "start" ? "启动中…" : selected === "stud" && studGuard.displaySummary?.pending ? "请先核账" : queued && (resumeCount > 0 || resumeError) ? "重新开始队列" : config?.SteamRotationEnabled ? "开始自动换号" : queued ? "开始任务队列" : resumeOldBatchActive ? "继续旧批次" : "开始挂机"}
                    </AccentButton>
                  ) : (
                    <AccentButton
                      disabled={busy !== null}
                      onClick={() => {
                        markTransition("stopping");
                        void run("stop", botStop, "停止");
                      }}
                    >
                      {busy === "stop" ? "停止中…" : "停止"}
                    </AccentButton>
                  );
                  return (
                    <>
                      <div className="run-heading">
                        <span className="run-symbol"><ModuleIcon icon={LEFT_ITEMS.find(it => it.id === selected)?.icon ?? "monitor"} size={25} /></span>
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <h2 className="text-xl font-bold">{meta.title}</h2>
                            <span className="run-state text-xs" data-tone={viewingOtherTask ? "idle" : statusError || recovery || paused ? "warn" : running ? "live" : "idle"}>{stateLabel}</span>
                          </div>
                          <p
                            className="mt-0.5 text-sm"
                            style={{ color: "var(--text-secondary)" }}
                          >
                            {meta.desc}
                          </p>
                        </div>
                        {isIdle ? <div className="shrink-0 self-center">{primaryAction}</div> : null}
                      </div>
                      <StudGuardPanel guard={studGuard} />
                      {(() => {
                        const runStepLabel =
                          statusError ??
                          recovery ??
                          (!running && !status?.steam_rotation_active && missingGoals.length > 0 && !transition
                            ? `还有 ${missingGoals.length} 项任务需要设置结束目标`
                            : describeRunStep(
                                status,
                                modules.find((m) => m.id === status?.active_scenario)?.display_name,
                                transition,
                              ));
                        const runStepEta =
                          running &&
                          !paused &&
                          !statusError &&
                          status?.task_status &&
                          !status.active_scenario?.startsWith("intlstud")
                            ? (taskPresentation(status.task_status, status.paused).eta ?? null)
                            : null;
                        const showUnifiedDetails = Boolean(
                          running &&
                            !paused &&
                            !pausePending &&
                            !viewingOtherTask &&
                            !statusError &&
                            !recovery &&
                            !transition &&
                            !status?.stop_pending &&
                            status?.decision,
                        );
                        return (
                          <>
                            {showUnifiedDetails && status?.decision && (() => {
                              const inSteadyMatch =
                                (status.page_kind === "in_match" || status.current_screen === "比赛中") &&
                                (!status.decision.code ||
                                  status.decision.code === "stale_evidence" ||
                                  status.decision.code === "match_idle");
                              const stageTone = decisionStageTone(
                                inSteadyMatch ? "waiting_game" : evidence?.stage,
                              );
                              const stageLabel = inSteadyMatch
                                ? "比赛中"
                                : (evidence?.stageLabel ?? "运行中");
                              const summaryText = inSteadyMatch
                                ? "比赛进行中，低频巡检画面"
                                : (evidence?.hint ||
                                  status.decision.notice ||
                                  status.current_screen ||
                                  "正在识别");
                              const detailText = status.decision.detail?.trim() ?? "";
                              const showDetail =
                                !inSteadyMatch &&
                                detailText.length > 0 &&
                                detailText !== summaryText &&
                                !(status.decision.fresh === false && detailText.includes("等待新识别"));
                              const showFocus = Boolean(
                                evidence?.focus &&
                                  evidence.stage !== "insufficient_evidence" &&
                                  evidence.stage !== "waiting_game",
                              );
                              const hasPageObservation = Boolean(
                                evidence?.receipt?.observedPage || evidence?.receipt?.delayedPage,
                              );
                              return (
                                <details
                                  className="group min-w-0 overflow-hidden rounded-xl border"
                                  style={{
                                    background: "var(--surface-subtle)",
                                    borderColor: "var(--border)",
                                  }}
                                >
                                  <summary className="flex cursor-pointer list-none items-center justify-between gap-2.5 px-3 py-2 text-xs select-none [&::-webkit-details-marker]:hidden">
                                    <div className="flex min-w-0 flex-1 items-center gap-2">
                                      <span
                                        className="inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium"
                                        style={{
                                          color: stageTone.text,
                                          background: stageTone.bg,
                                          borderColor: stageTone.border,
                                        }}
                                      >
                                        <span
                                          className="h-1.5 w-1.5 shrink-0 rounded-full"
                                          style={{ background: stageTone.dot }}
                                        />
                                        {stageLabel}
                                      </span>
                                      {evidence?.target ? (
                                        <span className="min-w-0 break-words text-xs leading-5">
                                          <strong className="block tabular-nums" style={{ color: "var(--text-primary)" }}>
                                            {evidence.target}
                                          </strong>
                                          <span style={{ color: "var(--text-secondary)" }}>{summaryText}</span>
                                        </span>
                                      ) : (
                                        <span className="min-w-0 truncate text-[13px]" style={{ color: "var(--text-primary)" }}>
                                          {summaryText}
                                        </span>
                                      )}
                                    </div>
                                    <div className="flex shrink-0 items-center gap-2 text-[11px]">
                                      {runStepEta && !evidence?.target ? (
                                        <span
                                          className="tabular-nums"
                                          style={{ color: "var(--text-secondary)" }}
                                        >
                                          {runStepEta}
                                        </span>
                                      ) : null}
                                      <span
                                        className="flex items-center gap-1"
                                        style={{ color: "var(--text-muted)" }}
                                      >
                                        详情
                                        <svg
                                          width="12"
                                          height="12"
                                          viewBox="0 0 12 12"
                                          fill="none"
                                          aria-hidden="true"
                                          className="transition-transform duration-150 group-open:rotate-180"
                                        >
                                          <path
                                            d="M3 4.5L6 7.5L9 4.5"
                                            stroke="currentColor"
                                            strokeWidth="1.4"
                                            strokeLinecap="round"
                                            strokeLinejoin="round"
                                          />
                                        </svg>
                                      </span>
                                    </div>
                                  </summary>
                                  <div
                                    className="space-y-2 border-t px-3 py-2.5 text-xs"
                                    style={{
                                      borderColor: "var(--border)",
                                      color: "var(--text-secondary)",
                                    }}
                                  >
                                    <div className="flex flex-wrap items-center justify-between gap-2">
                                      <div className="flex items-center gap-2">
                                        <span style={{ color: "var(--text-muted)" }}>识别状态</span>
                                        <span
                                          className="font-medium"
                                          style={{
                                            color: status.decision.fresh
                                              ? "var(--text-primary)"
                                              : inSteadyMatch
                                                ? "var(--text-secondary)"
                                                : "var(--warn)",
                                          }}
                                        >
                                          {status.decision.fresh
                                            ? "本帧已识别"
                                            : inSteadyMatch
                                              ? "低频巡检（省电跳过）"
                                              : "等待新识别"}
                                        </span>
                                      </div>
                                      <div className="flex items-center gap-1.5 tabular-nums">
                                        <span>第 {status.decision.frame} 帧</span>
                                        {(status.decision.consecutive ?? 0) >= 3 && (
                                          <span
                                            className="rounded-full border px-1.5 py-0.5 text-[10px] font-medium"
                                            style={{
                                              borderColor: "var(--border)",
                                              background: "var(--surface-hover)",
                                              color: "var(--text-secondary)",
                                            }}
                                          >
                                            连续 {status.decision.consecutive} 帧
                                          </span>
                                        )}
                                      </div>
                                    </div>
                                    {!inSteadyMatch && runStepLabel && runStepLabel !== summaryText && (
                                      <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                                        当前步骤：{runStepLabel}
                                      </p>
                                    )}
                                    {showDetail && (
                                      <p className="break-words leading-5">{detailText}</p>
                                    )}
                                    {status.recent_input && evidence?.receipt && (
                                      <div
                                        className="space-y-1.5 border-t pt-2"
                                        style={{ borderColor: "var(--border)" }}
                                      >
                                        <div className="flex flex-wrap items-center justify-between gap-2">
                                          <span
                                            className="text-[11px] font-medium"
                                            style={{ color: "var(--text-muted)" }}
                                          >
                                            最近按键
                                          </span>
                                          <span
                                            className="tabular-nums"
                                            style={{ color: "var(--text-primary)" }}
                                          >
                                            {status.recent_input.action} · 第 {status.recent_input.frame} 帧
                                          </span>
                                        </div>
                                        <p className="break-words">
                                          回执：{evidence.receipt.submission}
                                        </p>
                                        {evidence.receipt.observedPage && (
                                          <p className="break-words">
                                            后续画面：{evidence.receipt.observedPage}
                                          </p>
                                        )}
                                        {showFocus && (
                                          <p className="break-words">{evidence.focus}</p>
                                        )}
                                        {evidence.receipt.delayedPage && (
                                          <p className="break-words">
                                            延迟复核：{evidence.receipt.delayedPage}
                                          </p>
                                        )}
                                        {hasPageObservation && (
                                          <p
                                            className="text-[11px]"
                                            style={{ color: "var(--text-muted)" }}
                                          >
                                            仅表示画面观测结果，不代表业务完成。
                                          </p>
                                        )}
                                      </div>
                                    )}
                                  </div>
                                </details>
                              );
                            })()}
                            {isIdle && !statusError && !transition && status?.stop_reason &&
                              status.active_scenario === selectedModule.id && selected !== "stud" && (
                              <p className="break-words text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
                                上次停止原因 · {status.stop_reason}
                              </p>
                            )}
                            {running && paused && !pausePending && (
                              <Muted>已暂停；是否已归还实体手柄须另行核实。若仍无法手动操作，请停止挂机。</Muted>
                            )}
                            {running && !statusError && !status?.stop_pending && status?.next_task_label && (
                              <p className="text-sm">当前账号下一项 · {status.next_task_label}</p>
                            )}
                            {showRunStep && !viewingOtherTask && !showUnifiedDetails ? (
                              <RunStepIndicator
                                active={running && !paused && !pausePending && !status?.stop_pending && !recovery && !statusError}
                                label={runStepLabel}
                                meta={runStepEta}
                              />
                            ) : null}
                          </>
                        );
                      })()}
                      {running && !paused && !statusError && status?.last_fault_hint && (
                        <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }}>
                          当前卡点提示：{status.last_fault_hint}
                        </p>
                      )}
                      {task && (
                        <div className="run-progress text-sm">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <strong>{status?.active_scenario !== selectedModule.id ? modules.find(m => m.id === status?.active_scenario)?.display_name : "本次进度"}</strong>
                            <span className="tabular-nums">{[task.counts, task.key].filter(Boolean).join(" · ")}</span>
                          </div>
                          {task.percent != null && <progress aria-label="已完成场次" max={100} value={task.percent} />}
                        </div>
                      )}
                      {isIdle ? (
                        <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 border-t pt-2.5 text-sm" style={{ borderColor: "var(--border)" }}>
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-xs" style={{ color: "var(--text-muted)" }}>{autoTasks
                              ? `${config?.SteamRotationEnabled ? "每个账号" : "当前账号"} · ${orderLabel || "请先选择任务"}`
                              : config?.SteamRotationEnabled ? "每个账号只运行当前任务" : "当前账号 · 只运行当前任务"}</span>
                            <GhostButton small onClick={() => pickModule("task-queue")}>任务顺序</GhostButton>
                          </div>
                          <div className="flex flex-wrap items-center gap-4">
                            {selected === "stud" && (
                              <span
                                className="run-mute flex items-center gap-2 text-sm"
                                style={{ color: resumeOldBatchActive ? undefined : "var(--text-muted)" }}
                              >
                                <Toggle
                                  label="继续旧批次"
                                  checked={resumeOldBatchActive}
                                  disabled={busy !== null || studGuard.busy || !resumeOldBatchActive}
                                  onChange={(v) => {
                                    if (!v) studGuard.setResumeOldBatch(false);
                                  }}
                                />
                                继续旧批次
                              </span>
                            )}
                            {muteToggle}
                          </div>
                          {missingGoals.length > 0 && (
                            <div className="flex w-full flex-wrap items-center gap-2" role="status">
                              <span style={{ color: "var(--warn)" }}>前往设置</span>
                              {missingGoals.map(id => (
                                <GhostButton key={id} small onClick={() => openTask(id)}>{taskOrderLabel([id])} →</GhostButton>
                              ))}
                            </div>
                          )}
                        </div>
                      ) : null}
                      {isIdle && queued && !checkpoint && (
                        <div className="run-resume text-sm" role="status">
                          {resumeError ? <>
                            <span>未能读取队列进度。重新开始可能清除原断点。</span>
                            <GhostButton small onClick={retryResume}>重新检查</GhostButton>
                          </> : "正在核对账号和任务进度…"}
                        </div>
                      )}
                      {isIdle && queued && resumeCount > 0 && (
                        <div className="run-resume text-sm">
                          <span>{resumeLabel(checkpoint)}。重新开始会清除断点。</span>
                          {checkpoint?.resume_preview && <GhostButton disabled={busy !== null || rescueBusy || !!status?.steam_rotation_active || studGuardBlocked} onClick={() => requestStart(true)}>继续队列</GhostButton>}
                        </div>
                      )}
                      {!isIdle ? (
                        <div className="run-actions flex flex-wrap items-center gap-2">
                          {primaryAction}
                          {running && (paused ? (
                            <GhostButton
                              disabled={busy !== null || pausePending}
                              onClick={() => void run("resume", botResume, "继续")}
                            >
                              {busy === "resume" || pausePending ? "恢复中…" : <>继续 {resumeKey ? <Kbd>{resumeKey}</Kbd> : null}</>}
                            </GhostButton>
                          ) : (
                            <GhostButton
                              disabled={busy !== null || !running || pausePending}
                              onClick={() => void run("pause", botPause, "暂停")}
                            >
                              {busy === "pause" || pausePending ? "暂停中…" : <>暂停 {pauseKey ? <Kbd>{pauseKey}</Kbd> : null}</>}
                            </GhostButton>
                          ))}
                          {finishControl && (
                            <GhostButton
                              title={finishControl.title}
                              disabled={busy !== null || finishControl.disabled}
                              onClick={() => void run("finish-current", botFinishCurrentMatch, "本场结束后停止")}
                            >
                              {finishControl.label}
                            </GhostButton>
                          )}
                          {running && <button
                            type="button"
                            onClick={() => setShowManualStop(true)}
                            disabled={busy !== null || !running}
                            className="rounded-lg px-4 py-2 text-sm font-medium transition-colors hover:bg-red-500/15 disabled:opacity-50"
                            style={{
                              background: "transparent",
                              color: "var(--danger)",
                              border: "1px solid var(--danger)",
                            }}
                          >
                            {busy === "manual-stop" ? "处理中…" : "停止并反馈"}
                          </button>}
                          {muteToggle}
                        </div>
                      ) : null}
                    </>
                  );
                })()}
                {running &&
                  selectedModule &&
                  status?.active_scenario !== selectedModule.id && (
                    <div className="mt-3">
                      <GhostButton
                        disabled={busy !== null || switching || !!status?.scenario_pending}
                        onClick={() => void onSwitch()}
                        title={`切换到「${selectedModule.display_name}」`}
                      >
                        {switching || status?.scenario_pending
                          ? "切换中…"
                          : `切换到「${selectedModule.display_name}」`}
                      </GhostButton>
                    </div>
                  )}
                {error && (
                  <div className="mt-3 text-sm space-y-2" style={{ color: "var(--danger)" }}>
                    <p>{error}</p>
                    {!running && isWindowRecoveryIssue(error) && (
                      <GhostButton small disabled={!rescueAllowed || rescueBusy || busy !== null} onClick={() => void onRescue()}>
                        {rescueBusy ? "恢复核验中…" : "恢复并核验"}
                      </GhostButton>
                    )}
                  </div>
                )}
                {stopReport && busy !== "manual-stop" && <FeedbackResult key={stopReport.zip_path} report={stopReport} />}
                {manualStopMsg ? (
                  <p
                    className="mt-2 break-words text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {manualStopMsg}
                  </p>
                ) : null}
              </Card>

              <Card className="run-form">
                <div className="run-form-head flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <SectionTitle>任务设置</SectionTitle>
                    {selected === "stud" ? (
                      <span
                        className="rounded-full px-2.5 py-0.5 text-xs font-medium"
                        style={{
                          color: inferredStud ? "var(--accent)" : "var(--warn)",
                          background: inferredStud
                            ? "color-mix(in srgb, var(--accent) 12%, transparent)"
                            : "color-mix(in srgb, var(--warn) 12%, transparent)",
                          border: `1px solid ${inferredStud ? "color-mix(in srgb, var(--accent) 30%, transparent)" : "color-mix(in srgb, var(--warn) 35%, transparent)"}`,
                        }}
                      >
                        {inferredStud ? `本次流程：${studFlowLabel(inferredStud)}` : "未启用 · 请开启至少一项"}
                      </span>
                    ) : null}
                  </div>
                  {saveFailed && config ? (
                    <GhostButton small onClick={() => saveDraft(config, true)}>重试保存</GhostButton>
                  ) : config ? (
                    <span role="status" className="text-xs text-sec">
                      {configSaving ? "自动保存中…" : configMsg ?? "修改后自动保存"}
                    </span>
                  ) : null}
                </div>
                {saveFailed && <p role="alert" className="mt-2 text-xs" style={{ color: "var(--danger)" }}>{configMsg}</p>}
                {running && config && (
                  <p role="status" className="mt-2 text-xs text-sec">
                    {status?.steam_rotation_active ? "队列运行中，停止后可修改任务设置"
                      : selected === "stud" ? "工坊设置在新批次生效，当前批次不变"
                      : waitingForApply && status?.config_pending ? "已保存，等待挂机线程应用"
                      : waitingForApply && status?.config_applied?.error ? status.config_applied.error
                      : "运行中可修改，下一次相关判断时生效"}
                  </p>
                )}
                {configError ? (
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    配置读取失败：{configError}
                  </p>
                ) : config ? (
                  <fieldset disabled={status?.steam_rotation_active} className={selected === "stud" ? "mt-2.5" : "mt-1"}>
                    <ModuleSettings
                      selected={selected}
                      draft={config}
                      patch={patch}
                      onSwapTutorial={onSwapTutorial}
                    />
                  </fieldset>
                ) : (
                  <Muted>正在读取配置…</Muted>
                )}
              </Card>

            </>
          ) : (
            <Card>
              <Muted>正在加载模块…</Muted>
            </Card>
          )}
        </div>

        {/* 宽窗口下可拖动分隔线并保存右栏宽度。 */}
        <BotRightRail
          railCollapsed={railCollapsed}
          onExpandRail={() => setRailCollapsed(false)}
          onCollapseRail={() => setRailCollapsed(true)}
          railWidth={railWidth}
          onRailDragStart={onRailDragStart}
          railTabs={railTabs}
          railTab={railTab}
          onRailTabChange={setRailTab}
          reduced={reduced}
          topPreview={topPreview}
          previewBlock={previewBlock}
          statsBlock={statsBlock}
          statCells={statCells}
          status={status}
          statusError={statusError}
          config={config}
          running={running}
          paused={paused}
          recovery={Boolean(recovery)}
          selected={selected}
          meta={meta}
          inferredStud={inferredStud}
          studGoalText={studGoalText}
          issueExpanded={issueExpanded}
          onToggleIssueExpanded={() => setIssueExpanded((v) => !v)}
        />
      </div>

      <BotModals
        queueIssue={queueIssue}
        onCloseQueueIssue={() => setQueueIssue(null)}
        onPickModule={pickModule}
        showConfirm={showConfirm}
        selectedModule={selectedModule}
        firstTime={firstTime}
        onConfirmStart={confirmStart}
        onCloseConfirm={() => setShowConfirm(false)}
        proxyPrompt={proxyPrompt}
        onCloseProxyPrompt={() => {
          proxyDismissedRef.current = true;
          setProxyPrompt(null);
        }}
        onContinueWithoutProxyUpdate={() => {
          proxyDismissedRef.current = true;
          setProxyPrompt(null);
          void doStart(true);
        }}
        onProxyUpdated={() => setProxyPrompt(null)}
        showManualStop={showManualStop}
        includeScreenshot={includeScreenshot}
        onIncludeScreenshotChange={setIncludeScreenshot}
        onConfirmManualStop={(note) => void onManualStop(note)}
        onCloseManualStop={() => {
          setShowManualStop(false);
          setIncludeScreenshot(false);
        }}
      />
    </>
  );
}
