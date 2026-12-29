import { decisionHint } from "../decisionHint";
import { useQueueProgress } from "../useQueueProgress";
import { resumeLabel } from "../steamQueuePlan";
import "./botWorkspace.css";
import TaskQueuePanel from "./TaskQueuePanel";
import { inferStudTask, missingTaskGoals, studFlowLabel, taskOrderLabel, taskSummary } from "../steamQueuePlan";
import { botRailStats } from "../botRailStats";
import { recoveryText, scheduleText, taskPresentation } from "../eta";
import { resolveRecentIssue } from "../recentIssue";
import { useCallback, useEffect, useRef, useState } from "react";
import { motion } from "framer-motion";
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
import { ProxyUpdateDialog, type ProxyUpdatePrompt } from "../components/ProxyUpdateDialog";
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
import { TextInputModal } from "../components/Modal";
import QueueGoalDialog, { queueGoalIssue, type QueueGoalIssue } from "../components/QueueGoalDialog";
import { describeRunStep, formatLastAction } from "../actionLabels";
import { ModuleIcon } from "../components/ModuleIcon";
import { PreMatch } from "../components/PreMatch";
import { PreviewPanel } from "../components/PreviewPanel";
import { SideList } from "../components/SideList";
import {
  HotkeyChip,
  StartConfirmDialog,
  hotkeySpecDisplay,
} from "../components/ModuleForms";

// Module labels remain available while the host is connecting.
const FALLBACK_MODULES: BotModule[] = [
  {
    id: "intl",
    display_name: "我的联赛",
    summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
    handoff_eligible: true,
  },
  {
    id: "intlweekly",
    display_name: "每周活动",
    summary: "每周活动：活动列表/介绍页/挑战清单/阵容挑战/赛后活动地图",
    handoff_eligible: false,
  },
  {
    id: "intlladder",
    display_name: "AI排位",
    summary: "AI排位：组别主页→比赛循环",
    handoff_eligible: true,
  },
  {
    id: "intlstudbuy",
    display_name: "胚子购买",
    summary: "胚子购买：合同页筛选/购买/到手确认",
    handoff_eligible: false,
  },
  {
    id: "intlstudtrain",
    display_name: "技巧工坊",
    summary: "技巧工坊：筛选 + 技巧训练",
    handoff_eligible: true,
  },
  {
    id: "intlstud",
    display_name: "技巧买+训",
    summary: "技巧买+训：先购买 0GP 胚子，再自动筛选并技巧培训",
    handoff_eligible: true,
  },
];

import { BotRailLog } from "./bot/BotRailLog";
import { BotStatsGrid, RunStepIndicator } from "./bot/BotStatsGrid";
import type { LeftId } from "./bot/helpers";
import { ModuleSettings } from "./bot/ModuleSettings";

const START_CONFIRMED_KEY = "efootball-bot.start-confirmed";
const RAIL_WIDTH_KEY = "efootball-bot.rail-width";

const LEFT_ITEMS: { id: LeftId; name: string; icon: string }[] = [
  { id: "prematch", name: "赛前快捷设置", icon: "sliders" },
  { id: "task-queue", name: "任务顺序", icon: "arrows-right-left" },
  { id: "intl", name: "我的联赛", icon: "trophy" },
  { id: "intlweekly", name: "每周活动", icon: "calendar" },
  { id: "intlladder", name: "AI排位", icon: "trend" },
  { id: "stud", name: "技巧工坊", icon: "user" },
];

const MODULE_META: Record<
  string,
  { title: string; desc: string }
> = {
  intl: {
    title: "我的联赛",
    desc: "按设定难度进行比赛。可在高级设置中选择赛前加成和满级换人。",
  },
  intlweekly: {
    title: "每周活动",
    desc: "核对主要奖励和下一档积分奖励，完成后切换到下一个活动。",
  },
  intlladder: {
    title: "AI排位",
    desc: "对阵 AI，达到场次、组别或评分目标后停止。",
  },
  intlstudbuy: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
  intlstudtrain: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
  intlstud: {
    title: "技巧工坊",
    desc: "单独开启执行对应环节，同时开启自动先买后训。",
  },
};

async function saveModuleConfig(draft: AppConfig, baseline: string | null) {
  if (baseline === null) throw new Error("模块设置尚未读取");
  const changes = changedConfigFields(JSON.parse(baseline), draft);
  if (Object.keys(changes).length > 0) return patchConfig(changes);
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
  const [busy, setBusy] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);

  // 模块配置草稿（D2–D5，直写 set_config 对应段；保存才回写后端）。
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

  const loadConfig = useCallback(async () => {
    try {
      const cfg = await getConfig();
      setConfigDraft(cfg);
      savedRef.current = JSON.stringify(cfg);
      setConfigError(null);
    } catch (err) {
      setConfigError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void loadModules();
    void loadConfig();
  }, [loadModules, loadConfig]);

  const patch = useCallback((fn: (d: AppConfig) => void) => {
    setConfigDraft((prev) => {
      if (!prev) return prev;
      const next = structuredClone(prev);
      fn(next);
      return next;
    });
  }, []);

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
  const saveConfig = useCallback(async () => {
    if (!config) return;
    setConfigSaving(true);
    setConfigMsg(null);
    try {
      const receipt = await saveModuleConfig(config, savedRef.current);
      syncSavedStudQueue(config);
      savedRef.current = JSON.stringify(config);
      setConfigSaveTick((t) => t + 1);
      setConfigMsg(receipt?.pending ? receipt.message : "模块设置已保存");
    } catch (err) {
      setConfigMsg(`保存失败：${friendlyInvokeError(err)}`);
    } finally {
      setConfigSaving(false);
    }
  }, [config, syncSavedStudQueue]);

  /**
   * N3：拨动即保存的开关（如“挂机时静音游戏”）用的立即落盘——原版
   * `ChkMuteGame_Toggled` 拨动即写配置，不等“保存模块设置”。
   * 成功时同步已保存快照（T1 的 dirty 判断口径）；失败时从磁盘重读，
   * 草稿不与落盘值脱节。
   */
  const saveConfigNow = useCallback(
    async (next: AppConfig): Promise<boolean> => {
      setConfigSaving(true);
      setConfigMsg(null);
      try {
        const receipt = await saveModuleConfig(next, savedRef.current);
        syncSavedStudQueue(next);
        savedRef.current = JSON.stringify(next);
        setConfigSaveTick((t) => t + 1);
        setConfigMsg(receipt?.pending ? receipt.message : "模块设置已保存");
        return true;
      } catch (err) {
        setConfigMsg(`保存失败：${friendlyInvokeError(err)}`);
        void loadConfig();
        return false;
      } finally {
        setConfigSaving(false);
      }
    },
    [loadConfig, syncSavedStudQueue],
  );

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
  // T1：开始前草稿 dirty（草稿 ≠ 最近一次落盘快照），先自动 set_config
  // 再 bot_start——否则后台读的是落盘旧配置，刚拨的开关（如“只打关键比赛”）
  // 会被静默丢掉；保存失败则不启动（saveConfigNow 已显示错误并重读磁盘）。
  const resumeQueue = useRef(false);
  const autoTasks = plan?.enabled ?? config?.TaskQueueEnabled ?? false;
  const plannedTasks = plan?.tasks ?? config?.SteamRotationTasks ?? [];
  const orderLabel = taskOrderLabel(plannedTasks);
  const missingGoals = autoTasks && config ? missingTaskGoals(config, plannedTasks) : [];
  const queued = Boolean(autoTasks || config?.SteamRotationEnabled);
  const studBlocked = selected === "stud" && !autoTasks && (!inferredStud || !studGoalText);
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
    if (!selectedModule || busy !== null) return;
    setBusy("start");
    setError(null);
    if (
      config &&
      savedRef.current !== null &&
      JSON.stringify(config) !== savedRef.current
    ) {
      const ok = await saveConfigNow(config);
      if (!ok) {
        setBusy(null);
        return;
      }
      setConfigMsg("设置有未保存的改动，已自动保存，开始挂机");
    }
    if (!skipProxyCheck && !proxyDismissedRef.current) {
      try {
        const s = await padBackendStatus();
        if (s.backend === "XInputProxy" && s.proxy_outdated) {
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
    markTransition("starting");
    void run("start", () => botStart(selectedModule.id, false, resumeQueue.current), "启动");
  };

  const requestStart = (resume = false) => {
    resumeQueue.current = resume;
    if (!selectedModule) return;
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

  // 与 T1 同款：切场景前草稿 dirty，先自动 set_config 再切——
  // 否则后台用的还是旧配置；保存失败则不切换。
  const onSwitch = async () => {
    if (!selectedModule) return;
    if (
      config &&
      savedRef.current !== null &&
      JSON.stringify(config) !== savedRef.current
    ) {
      const ok = await saveConfigNow(config);
      if (!ok) return;
      setConfigMsg("设置有未保存的改动，已自动保存");
    }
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
                    desc="开始挂机后将游戏窗口调整为下方分辨率；仅支持窗口/无边框窗口模式，独占全屏会保留原画面。"
                  >
                    <Toggle
                      label="挂机时自动切换窗口模式"
                      checked={config?.AutoWindowMode ?? true}
                      disabled={!config || configSaving}
                      onChange={(v) => {
                        if (!config) return;
                        const next = { ...structuredClone(config), AutoWindowMode: v };
                        setConfigDraft(next);
                        void saveConfigNow(next);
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
                        setConfigDraft(next);
                        void saveConfigNow(next);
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
                        setConfigDraft(next);
                        void saveConfigNow(next);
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
                        disabled={configSaving}
                        onChange={(v) => {
                          if (!config) return;
                          const next = structuredClone(config);
                          next.Audio = { ...(next.Audio ?? {}), MuteGame: v };
                          patch((c) => {
                            c.Audio = { ...(c.Audio ?? {}), MuteGame: v };
                          });
                          void saveConfigNow(next);
                        }}
                      />
                      挂机时静音游戏
                    </span>
                  );
                  const primaryAction = isIdle ? (
                    <AccentButton
                      disabled={busy !== null || !selectedModule || status?.stop_pending || resumePending || !config || studBlocked}
                      title={studBlocked ? (!inferredStud ? "请至少开启「购买胚子」或「技巧培训」" : "请先设置有效的购买或训练数量") : undefined}
                      onClick={() => requestStart()}
                    >
                      {status?.stop_pending ? "停止中…" : busy === "start" ? "启动中…" : queued && (resumeCount > 0 || resumeError) ? "重新开始队列" : config?.SteamRotationEnabled ? "开始自动换号" : queued ? "开始任务队列" : "开始挂机"}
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
                      {running && !viewingOtherTask && !statusError && !status?.stop_pending && status?.decision && (
                        <details className="text-sm min-w-0">
                          <summary className="cursor-pointer">执行详情 · {evidence?.hint || status.decision.notice || status.current_screen || "正在识别"}</summary>
                          <div className="mt-2 space-y-1 break-words" style={{ color: "var(--text-secondary)" }}>
                            <p>第 {status.decision.frame} 帧 · {status.decision.fresh ? "本帧已识别" : "等待新识别结果"}</p>
                            {status.decision.detail && <p>{status.decision.detail}
                              {(status.decision.consecutive ?? 0) >= 3 && <span>（连续 {status.decision.consecutive} 帧）</span>}
                            </p>}
                            {status.recent_input && <>
                              <p>最近输入 · 第 {status.recent_input.frame} 帧 · {status.recent_input.action} · {
                                !status.recent_input.submitted ? "提交失败" : status.recent_input.game_read ? "代理已读取" :
                                status.recent_input.game_read === false ? "已提交，暂未观察到代理读取" : "已提交，读取状态未知"}</p>
                              <p>{status.recent_input.page_before} → {status.recent_input.page_after || (status.recent_input.submitted ? "等待新画面" : "未提交")}</p>
                              {evidence?.focus && <p>{evidence.focus}</p>}
                              {status.recent_input.delayed_page && <p>首帧同页，第 {status.recent_input.delayed_frame} 帧切换至{status.recent_input.delayed_page}</p>}
                            </>}
                          </div>
                        </details>
                      )}
                      {running && !statusError && !status?.stop_pending && status?.next_task_label && (
                        <p className="text-sm">当前账号下一项 · {status.next_task_label}</p>
                      )}
                      {showRunStep && !viewingOtherTask ? (
                        <RunStepIndicator
                          active={running && !paused && !pausePending && !status?.stop_pending && !recovery && !statusError}
                          label={statusError ?? recovery ?? (!running && !status?.steam_rotation_active && missingGoals.length > 0 && !transition
                            ? `还有 ${missingGoals.length} 项任务需要设置结束目标`
                            : describeRunStep(status, modules.find((m) => m.id === status?.active_scenario)?.display_name, transition))}
                          meta={
                            running &&
                            !paused &&
                            !statusError &&
                            status?.task_status &&
                            !status.active_scenario?.startsWith("intlstud")
                              ? (taskPresentation(status.task_status, status.paused).eta ?? null)
                              : null
                          }
                        />
                      ) : null}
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
                          {muteToggle}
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
                          {checkpoint?.resume_preview && <GhostButton disabled={busy !== null || !!status?.steam_rotation_active} onClick={() => requestStart(true)}>继续队列</GhostButton>}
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
                          {running && (status?.match_id || status?.finish_current_pending) && (
                            <GhostButton
                              disabled={busy !== null || paused || pausePending || status?.finish_current_pending}
                              onClick={() => void run("finish-current", botFinishCurrentMatch, "本场结束后停止")}
                            >
                              {status?.finish_current_pending ? "本场踢完后停止" : "踢完这场停止"}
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
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    {error}
                  </p>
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
                  {config && savedRef.current !== null && JSON.stringify(config) !== savedRef.current ? (
                    <AccentButton size="sm" onClick={() => void saveConfig()} disabled={configSaving}>
                      {configSaving ? "保存中…" : "保存设置"}
                    </AccentButton>
                  ) : (
                    <GhostButton small onClick={() => void saveConfig()} disabled={configSaving || !config}>
                      {configSaving ? "保存中…" : "保存设置"}
                    </GhostButton>
                  )}
                </div>
                {configMsg && <p role="status" className="mt-2 text-xs text-sec">{configMsg}</p>}
                {configError ? (
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    配置读取失败：{configError}
                  </p>
                ) : config ? (
                  <div className={selected === "stud" ? "mt-2.5" : "mt-1"}>
                    <ModuleSettings
                      selected={selected}
                      draft={config}
                      patch={patch}
                      onSwapTutorial={onSwapTutorial}
                    />
                  </div>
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
        <aside
          className="bot-rail" aria-label="运行概览与日志"
          style={
            {
              "--rail-w": `${railCollapsed ? 52 : railWidth}px`,
            } as React.CSSProperties
          }
        >
          {railCollapsed ? (
            <Card className="flex h-full flex-col items-center p-2">
              <button
                type="button"
                onClick={() => setRailCollapsed(false)}
                aria-label="展开右栏"
                title="展开右栏"
                className="rounded-lg px-2 py-2 text-sm outline-none transition-colors hover:bg-white/10"
                style={{ color: "var(--text-secondary)" }}
              >
                ‹
              </button>
            </Card>
          ) : (
          <Card className="flex h-full min-h-0 flex-col p-[14px]">
            <div
              className="rail-splitter absolute -left-1 top-0 h-full w-2 cursor-ew-resize"
              onPointerDown={onRailDragStart}
              title="拖动调整右栏宽度"
            />
            <div className="flex shrink-0 items-center justify-between gap-2">
            <div
              className="flex flex-wrap gap-1"
              role="tablist"
              aria-label="右栏页签"
            >
              {railTabs.map((t) => {
                const active = railTab === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => setRailTab(t.id)}
                    className="bot-tab relative px-3 py-1 text-[13px]"
                    style={{
                      color: active
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                      fontWeight: active ? 600 : 500,
                    }}
                  >
                    {active ? (
                      reduced ? (
                        <span
                          aria-hidden="true"
                          className="pointer-events-none absolute inset-0 rounded-[inherit]"
                          style={{ background: "var(--selection)" }}
                        />
                      ) : (
                        <motion.span
                          layoutId="bot-rail-pill"
                          aria-hidden="true"
                          transition={{ type: "spring", stiffness: 420, damping: 34 }}
                          className="pointer-events-none absolute inset-0 rounded-[inherit]"
                          style={{ background: "var(--selection)" }}
                        />
                      )
                    ) : null}
                    <span className="relative z-10">{t.name}</span>
                  </button>
                );
              })}
            </div>
            <button
              type="button"
              onClick={() => setRailCollapsed(true)}
              aria-label="收起右栏"
              title="收起右栏"
              className="shrink-0 rounded-lg px-2 py-1.5 text-sm outline-none transition-colors hover:bg-white/10"
              style={{ color: "var(--text-secondary)" }}
            >
              ›
            </button>
            </div>
            <div className={`bot-rail-body ${railTab === "log" ? "bot-rail-log" : ""}`}>
              {!topPreview && (railTab === "overview" || railTab === "preview") && previewBlock}
              {railTab === "overview" && <BotStatsGrid cells={statCells} />}
              {railTab === "overview" && (
                <>
                  {status?.stud_progress && (running ? status.active_scenario?.startsWith("intlstud") : selected === "stud") && (
                    <section className="bot-issue" aria-label="技巧工坊进度">
                      <h3 className="text-sm font-semibold">{running ? "技巧工坊进度" : "上次工坊记录"}</h3>
                      <p className="mt-1 text-sm tabular-nums">
                        {status.stud_progress.target > 0 && `已签约 ${status.stud_progress.bought}/${status.stud_progress.target} 人`}
                        {status.stud_progress.training && `${status.stud_progress.target ? " · " : ""}已训练 ${status.stud_progress.trained} 人`}
                      </p>
                      {running && <p className="mt-1 text-sm" role="status">
                        {status.stud_progress.expected} · {status.stud_progress.status}
                      </p>}
                      {status.stud_progress.skills && <p className="mt-1 text-sm break-words">{status.stud_progress.skills}</p>}
                    </section>
                  )}
                  {running && status?.task_status?.pre_match && (
                    <section className="bot-issue" aria-label="赛前检查">
                      <h3 className="text-sm font-semibold">赛前检查</h3>
                      <p className="mt-1 text-sm" role="status">{status.task_status.pre_match}</p>
                    </section>
                  )}
                  <section className="bot-issue">
                    {(() => {
                      const recentIssue = resolveRecentIssue({
                        recent_issue: status?.recent_issue,
                        last_error: status?.last_error,
                        warnings: status?.warnings,
                        statusError,
                        showRuntimeLog: config?.ShowRuntimeLog ?? true,
                      });
                      const expanded = issueExpanded && recentIssue.isLong;
                      return (
                        <>
                          <div className="flex items-center justify-between gap-2">
                            <h3 className="text-sm font-semibold">{recentIssue.hasIssue ? "最近异常" : "运行检查"}</h3>
                            <span className="flex items-center gap-2">
                              {recentIssue.isLong && (
                                <button
                                  type="button"
                                  aria-expanded={expanded}
                                  onClick={() => setIssueExpanded((v) => !v)}
                                  className="rounded px-1.5 py-0.5 text-xs outline-none transition-colors hover:bg-white/10 focus-visible:ring-1"
                                  style={{ color: "var(--accent)" }}
                                >
                                  {expanded ? "收起" : "展开"}
                                </button>
                              )}
                              {recentIssue.canJumpToLog && (
                                <button
                                  type="button"
                                  onClick={() => setRailTab("log")}
                                  className="rounded px-1.5 py-0.5 text-xs outline-none transition-colors hover:bg-white/10 focus-visible:ring-1"
                                  style={{ color: "var(--accent)" }}
                                >
                                  查看日志
                                </button>
                              )}
                            </span>
                          </div>
                          <p
                            className="mt-1 break-words text-sm"
                            data-issue={recentIssue.level}
                            title={recentIssue.hasIssue ? recentIssue.text : undefined}
                          >
                            {!recentIssue.hasIssue && recovery ? "恢复中，等待新画面验证" : expanded ? recentIssue.text : recentIssue.previewText}
                          </p>
                          {recentIssue.logsDisabledNote && (
                            <p className="mt-1 text-xs" style={{ color: "var(--text-muted)" }}>
                              {recentIssue.logsDisabledNote}
                            </p>
                          )}
                        </>
                      );
                    })()}
                  </section>
                  {!running && !status?.steam_rotation_active && config && selected !== "prematch" && selected !== "task-queue" && (
                    <section className="bot-issue" aria-label="本次执行摘要">
                      <h3 className="text-sm font-semibold">本次执行摘要</h3>
                      {(() => {
                        const coreKey = selected === "stud" ? "stud" : selected;
                        const summaryText = selected === "stud"
                          ? studGoalText
                          : taskSummary(config, coreKey, inferredStud ?? "intlstudtrain");
                        const gk = config.StudTraining?.BuyGoalkeeperCount ?? 0;
                        const outfield = config.StudTraining?.BuyOutfieldCount ?? 1;
                        return (
                          <div className="mt-1.5 space-y-1 text-xs" style={{ color: "var(--text-secondary)" }}>
                            <div className="flex items-center justify-between gap-2">
                              <span style={{ color: "var(--text-muted)" }}>当前任务</span>
                              <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                                {selected === "stud"
                                  ? (inferredStud ? `技巧工坊 · ${studFlowLabel(inferredStud)}` : "技巧工坊（未启用）")
                                  : (meta?.title ?? selected)}
                              </span>
                            </div>
                            <div className="flex items-center justify-between gap-2">
                              <span style={{ color: "var(--text-muted)" }}>结束目标</span>
                              <span className="text-right font-medium tabular-nums" style={{ color: summaryText ? "var(--text-primary)" : "var(--warn)" }}>
                                {selected === "stud" && !inferredStud ? "请先开启至少一项" : summaryText || "未设置目标"}
                              </span>
                            </div>
                            {selected === "stud" && (inferredStud === "intlstudbuy" || inferredStud === "intlstud") ? (
                              <div className="flex items-center justify-between gap-2">
                                <span style={{ color: "var(--text-muted)" }}>买入明细</span>
                                <span className="tabular-nums">门将 {gk} · 非门将 {outfield}</span>
                              </div>
                            ) : null}
                          </div>
                        );
                      })()}
                    </section>
                  )}
                </>
              )}
              {railTab === "stats" ? (
                <div className="shrink-0">
                  {statsBlock}
                  {running && !paused && status?.task_status?.pressure_sources && (
                    <p className="mt-2 text-sm">{scheduleText(status.task_status.pressure_sources)}</p>
                  )}
                  {status?.task_status?.inference_peak_ms?.some(ms => ms > 0) && (
                    <p className="mt-2 text-sm" style={{ color: "var(--text-muted)" }}>
                      本任务推理峰值 · {status.task_status.inference_peak_ms.map((ms, i) =>
                        (i === 0 ? "YOLO " : "OCR ") + (ms ? ms + " ms" : "暂无采样")).join(" · ")}
                    </p>
                  )}
                </div>
              ) : null}
              {railTab === "log" ? (
                <div className="flex min-h-0 flex-1 flex-col">
                  {/* 设置 → 通知与日志 → 显示运行日志（C 版同名开关）。 */}
                  {(config?.ShowRuntimeLog ?? true) ? (
                    <BotRailLog tall={railTab === "log"} />
                  ) : (
                    <p className="text-xs" style={{ color: "var(--text-muted)" }}>
                      运行日志已在设置里关闭（设置 → 通知与日志 → 显示运行日志）。文件日志照常写入。
                    </p>
                  )}
                </div>
              ) : null}
            </div>
          </Card>
          )}
        </aside>
      </div>

      {queueIssue && <QueueGoalDialog issue={queueIssue} onClose={() => setQueueIssue(null)}
        onGo={(target) => {
          setQueueIssue(null);
          if (target === "intlstud" || target === "intlstudbuy" || target === "intlstudtrain") {
            pickModule("stud");
          } else {
            pickModule(target);
          }
        }} />}
      {showConfirm && selectedModule ? (
        <StartConfirmDialog
          firstTime={firstTime}
          onConfirm={confirmStart}
          onClose={() => setShowConfirm(false)}
        />
      ) : null}
      {proxyPrompt ? (
        <ProxyUpdateDialog
          {...proxyPrompt}
          allowContinue
          onClose={() => {
            proxyDismissedRef.current = true;
            setProxyPrompt(null);
          }}
          onContinue={() => {
            proxyDismissedRef.current = true;
            setProxyPrompt(null);
            void doStart(true);
          }}
          onUpdated={() => {
            setProxyPrompt(null);
          }}
        />
      ) : null}
      {showManualStop ? (
        <TextInputModal
          title="停止挂机并生成反馈包"
          intro="确认时记录当前状态并停止挂机，反馈包只保存在本机。请写下卡住的步骤和预期结果。"
          extra={
            <label className="mt-2 flex items-start gap-2 text-sm">
              <input type="checkbox" checked={includeScreenshot} onChange={(e) => setIncludeScreenshot(e.target.checked)} />
              附上最近的游戏窗口画面（最多 8 张，按包体积筛选，可能含账号信息）
            </label>
          }
          placeholder="例如：画面卡在选队界面不动…"
          confirmLabel="停止并生成反馈包"
          onConfirm={(note) => void onManualStop(note)}
          onClose={() => { setShowManualStop(false); setIncludeScreenshot(false); }}
        />
      ) : null}
    </>
  );
}
