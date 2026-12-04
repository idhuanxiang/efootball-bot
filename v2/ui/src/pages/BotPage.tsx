import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStart,
  botStatus,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  getConfig,
  getLogs,
  listModules,
  manualStopReport,
  setConfig,
} from "../api";
import type { AppConfig, BotModule, BotStatus, LogEntry } from "../api";
import { useBotStatus } from "../botStatus";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
  Toggle,
} from "../components/ui";
import { TextInputModal } from "../components/Modal";
import { formatLastAction } from "../actionLabels";
import { PreMatch } from "../components/PreMatch";
import { PreviewPanel } from "../components/PreviewPanel";
import {
  HotkeyChip,
  LadderRunSettings,
  MyLeagueRunSettings,
  MyLeagueSwapSection,
  StartConfirmDialog,
  StudBuySettings,
  StudTrainSettings,
  WeeklyRunSettings,
  hotkeySpecDisplay,
} from "../components/ModuleForms";

/**
 * 挂机页（原版 v1.2.0 三栏版式 1:1）：左栏游戏模块 / 中栏模块内容 /
 * 右栏全部·画面·统计·日志。模块清单来自后端 list_modules；后端未接入
 * 时显示约定清单（与 C# BotModuleCatalog.Registry 的 5 个场景一致），
 * 并明确标注未接入，启动等操作会如实报错——不编造运行状态。
 * 顶部赛前快捷设置（D1）+ 选中模块配置表单（D2–D5）+ 手动停止（D8）
 * + 开始前确认（D9）+ 热键徽标（D11，Ctrl+T 直接写在按钮上）。
 */
const FALLBACK_MODULES: BotModule[] = [
  {
    id: "intl",
    display_name: "我的联赛",
    summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
    handoff_eligible: true,
  },
  {
    id: "intlweekly",
    display_name: "周活动",
    summary: "周活动：活动列表/介绍页/挑战清单/阵容挑战/赛后活动地图",
    handoff_eligible: false,
  },
  {
    id: "intlladder",
    display_name: "AI天梯联赛",
    summary: "AI 天梯联赛：组别主页→比赛循环",
    handoff_eligible: true,
  },
  {
    id: "intlstudbuy",
    display_name: "种马购买",
    summary: "种马购买：合同页筛选/购买/到手确认",
    handoff_eligible: false,
  },
  {
    id: "intlstudtrain",
    display_name: "种马培训",
    summary: "种马培训：筛选 + 技巧训练",
    handoff_eligible: false,
  },
];

/** C3：后端目前恒填 0 的字段按未知显示为 —，不要显示成真实 0。 */
function unknownNum(v: number | undefined): string {
  return typeof v === "number" && v > 0 ? String(v) : "—";
}

const START_CONFIRMED_KEY = "efootball-bot.start-confirmed";

type LeftId = "prematch" | "intl" | "intlweekly" | "intlladder" | "stud";

const LEFT_ITEMS: { id: LeftId; name: string; icon: string }[] = [
  { id: "prematch", name: "赛前快捷设置", icon: "sliders" },
  { id: "intl", name: "我的联赛", icon: "trophy" },
  { id: "intlweekly", name: "周活动", icon: "calendar" },
  { id: "intlladder", name: "AI 天梯联赛", icon: "trend" },
  { id: "stud", name: "种马培训", icon: "user" },
];

/** 左栏小图标（描边线稿，与原版图标一一对应）。 */
function ModuleIcon({ icon }: { icon: string }) {
  const common = {
    width: 18,
    height: 18,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (icon) {
    case "sliders":
      return (
        <svg {...common}>
          <line x1="4" y1="6" x2="20" y2="6" />
          <circle cx="9" cy="6" r="2.2" />
          <line x1="4" y1="12" x2="20" y2="12" />
          <circle cx="15" cy="12" r="2.2" />
          <line x1="4" y1="18" x2="20" y2="18" />
          <circle cx="7" cy="18" r="2.2" />
        </svg>
      );
    case "trophy":
      return (
        <svg {...common}>
          <path d="M8 4h8v5a4 4 0 0 1-8 0V4z" />
          <path d="M8 5H5a3 3 0 0 0 3 4M16 5h3a3 3 0 0 1-3 4" />
          <path d="M12 13v4M8 20h8M10 17h4" />
        </svg>
      );
    case "calendar":
      return (
        <svg {...common}>
          <rect x="3" y="5" width="18" height="16" rx="2" />
          <line x1="3" y1="10" x2="21" y2="10" />
          <line x1="8" y1="3" x2="8" y2="7" />
          <line x1="16" y1="3" x2="16" y2="7" />
        </svg>
      );
    case "trend":
      return (
        <svg {...common}>
          <polyline points="3 17 9 11 13 15 21 7" />
          <polyline points="15 7 21 7 21 13" />
        </svg>
      );
    default:
      return (
        <svg {...common}>
          <circle cx="12" cy="8" r="3.5" />
          <path d="M5 20a7 7 0 0 1 14 0" />
        </svg>
      );
  }
}

const MODULE_META: Record<
  string,
  { title: string; desc: string; bullets: string[] }
> = {
  intl: {
    title: "我的联赛挂机",
    desc: "自动核对难度、按需购买加成道具，全程打完「我的联赛」并支持满级换人",
    bullets: [],
  },
  intlweekly: {
    title: "周活动挂机",
    desc: "自动刷完各类周活动，拿满主要奖励后无缝切换到下一活动或接力其他模块",
    bullets: [
      "开赛前自动核验活动设置，等级不一致会自动改选",
      "主要奖励拿满自动下一个，已完成的自动跳过",
      "达到设定场次自动停止；需要连接虚拟手柄",
    ],
  },
  intlladder: {
    title: "AI天梯联赛挂机",
    desc: "自动进行「eFootball™联赛·对阵 AI」循环冲分，达到目标组别自动停止",
    bullets: [
      "可设置到指定组别自动停止，也可按完成场次停止",
      "需要连接虚拟手柄，真实手柄占用时自动让步，停手后恢复",
    ],
  },
  intlstudbuy: {
    title: "种马球员培训（购买）",
    desc: "批量签下 0GP 种马（按价格升序取前两张，第 1 张留给门将）",
    bullets: [
      "购买：按价格升序取前两张，第 1 张留给门将",
      "培训：筛选门将、未完成培育、评价不是最低的球员",
      "开始前请先回到游戏主菜单，全程自动模拟手柄操作",
    ],
  },
  intlstudtrain: {
    title: "种马球员培训（培训）",
    desc: "对筛选出的种马做技巧训练，练满自动换下一名",
    bullets: [
      "培训：筛选门将、未完成培育、评价不是最低的球员",
      "开始前请先回到游戏主菜单，全程自动模拟手柄操作",
    ],
  },
};

function levelRank(level: string): number {
  switch (level.toLowerCase()) {
    case "trace": return 0;
    case "debug": return 1;
    case "info": return 2;
    case "warn": case "warning": return 3;
    case "error": case "fatal": return 4;
    default: return 2;
  }
}

function levelColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

/** 右栏运行日志（原版格式：时间 [级别] 文案；2s 轮询，内容不变不换引用）。 */
function BotRailLog({ tall }: { tall?: boolean }) {
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [filter, setFilter] = useState<"All" | "Key" | "Warn">("All");
  const [query, setQuery] = useState("");
  const [onlyAbnormal, setOnlyAbnormal] = useState(false);
  const [copyMsg, setCopyMsg] = useState<string | null>(null);
  const fpRef = useRef<string | null>(null);
  const clearedKeysRef = useRef<Set<string>>(new Set());

  const load = useCallback(async () => {
    try {
      const entries = await getLogs(100);
      const fp = entries
        .map((e) => `${e.ts}|${e.level}|${e.message}`)
        .join("\n");
      if (fpRef.current === fp) return;
      fpRef.current = fp;
      setLogs(entries);
    } catch {
      /* 右栏日志读不到时静默留空，不刷屏 */
    }
  }, []);

  useEffect(() => {
    void load();
    const t = window.setInterval(load, 2000);
    return () => window.clearInterval(t);
  }, [load]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return logs.filter((e) => {
      if (clearedKeysRef.current.has(`${e.ts}|${e.level}|${e.message}`))
        return false;
      if (onlyAbnormal && levelRank(e.level) < 3) return false;
      if (filter === "Key" && levelRank(e.level) < 2) return false;
      if (filter === "Warn" && levelRank(e.level) < 3) return false;
      if (q && !`${e.ts} ${e.level} ${e.message}`.toLowerCase().includes(q))
        return false;
      return true;
    });
  }, [logs, filter, query, onlyAbnormal]);

  const onCopy = () => {
    const text = visible
      .map((e) => `${e.ts} [${e.level}] ${e.message}`)
      .join("\n");
    if (!text) {
      setCopyMsg("暂无可见日志可复制");
      return;
    }
    void navigator.clipboard
      .writeText(text)
      .then(() => setCopyMsg(`已复制 ${visible.length} 行可见日志`))
      .catch(() => setCopyMsg("复制失败：浏览器未授予剪贴板权限"));
  };

  const onClear = () => {
    clearedKeysRef.current = new Set(
      logs.map((e) => `${e.ts}|${e.level}|${e.message}`),
    );
    setCopyMsg("已清空界面缓冲（文件未动）");
    setLogs((prev) => [...prev]);
  };

  return (
    <div>
      <div className="flex flex-wrap items-center gap-2">
        <select
          value={filter}
          aria-label="日志级别过滤"
          onChange={(e) =>
            setFilter(e.target.value as "All" | "Key" | "Warn")
          }
          className="rounded-lg px-2 py-1.5 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        >
          <option value="All">全部</option>
          <option value="Key">关键</option>
          <option value="Warn">警告</option>
        </select>
        <GhostButton onClick={onCopy}>复制</GhostButton>
        <GhostButton onClick={onClear}>清空</GhostButton>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="筛选日志…"
          aria-label="筛选日志"
          className="min-w-0 flex-1 rounded-lg px-3 py-1.5 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <label className="flex cursor-pointer items-center gap-1.5 text-xs">
          <Toggle
            label="只看异常"
            checked={onlyAbnormal}
            onChange={setOnlyAbnormal}
          />
          只看异常
        </label>
      </div>
      <div
        className={`mt-2 overflow-y-auto rounded-xl p-3 font-mono text-[13px] leading-6 ${tall ? "max-h-[62vh]" : "max-h-[38vh]"}`}
        style={{
          background: "var(--side-left)",
          border: "1px solid var(--border)",
        }}
      >
        {visible.length === 0 ? (
          <p style={{ color: "var(--text-muted)" }}>暂无日志</p>
        ) : (
          visible.map((e, i) => (
            <div
              key={`${e.ts}|${e.level}|${e.message}#${i}`}
              className="whitespace-pre-wrap break-words"
            >
              <span style={{ color: "var(--text-muted)" }}>{e.ts}</span>{" "}
              <span style={{ color: levelColor(e.level) }}>[{e.level}]</span>{" "}
              <span>{e.message}</span>
            </div>
          ))
        )}
      </div>
      {copyMsg ? (
        <p className="mt-2 text-xs" style={{ color: "var(--text-secondary)" }}>
          {copyMsg}
        </p>
      ) : null}
    </div>
  );
}

export default function BotPage({
  initialModule,
}: {
  initialModule?: string | null;
}) {
  const [modules, setModules] = useState<BotModule[]>([]);
  const [modulesFromBackend, setModulesFromBackend] = useState(false);
  const [modulesLoading, setModulesLoading] = useState(true);
  const [selected, setSelected] = useState<LeftId>("intl");
  // 种马页内购买/培训两页签（原版同一模块内的两个子页）。
  const [studTab, setStudTab] = useState<"buy" | "train">("buy");
  // 右栏页签：全部 = 画面 + 日志；统计接现有 bot_status，不造数据。
  const [railTab, setRailTab] = useState<"all" | "preview" | "stats" | "log">("all");
  const [previewOn, setPreviewOn] = useState(false);
  // 状态来自共享 BotStatusProvider（全应用唯一的 1s 轮询），本页
  // 不再自己轮询 bot_status；动作返回的状态经 updateStatus 并入共享态。
  const { status, error: statusError, updateStatus } = useBotStatus();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);

  // 模块配置草稿（D2–D5，直写 set_config 对应段；保存才回写后端）。
  const [config, setConfigDraft] = useState<AppConfig | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const [configMsg, setConfigMsg] = useState<string | null>(null);
  const [configSaving, setConfigSaving] = useState(false);

  // D9：首次确认状态放前端本地（localStorage），不污染配置。
  const [firstTime, setFirstTime] = useState(() => {
    try {
      return localStorage.getItem(START_CONFIRMED_KEY) !== "1";
    } catch {
      return true;
    }
  });
  const [showConfirm, setShowConfirm] = useState(false);
  const [showManualStop, setShowManualStop] = useState(false);
  const [manualStopMsg, setManualStopMsg] = useState<string | null>(null);

  // F2：1s 轮询不再每秒覆盖用户选择。只有在后端 active_scenario
  // 真的变化（或 running 状态变化）时才同步；且用户刚点过 5s 内
  // 一律不覆盖，给“切换场景”按钮留出操作窗口。
  const lastUserPickRef = useRef(0);
  const prevScenarioRef = useRef<string | null | undefined>(undefined);
  const prevRunningRef = useRef<boolean | undefined>(undefined);

  const pickModule = useCallback((id: LeftId) => {
    lastUserPickRef.current = Date.now();
    setSelected(id);
  }, []);

  // 首页快捷卡 / 上次模块切换跳过来时选中对应模块；"prematch" 为赛前设置。
  useEffect(() => {
    if (!initialModule) return;
    if (initialModule === "prematch") pickModule("prematch");
    else if (initialModule === "intlstudbuy") {
      setStudTab("buy");
      pickModule("stud");
    } else if (initialModule === "intlstudtrain") {
      setStudTab("train");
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
      status.active_scenario &&
      !pickedRecently &&
      (scenarioChanged || runningChanged)
    ) {
      if (status.active_scenario === "intlstudbuy") {
        setStudTab("buy");
        setSelected("stud");
      } else if (status.active_scenario === "intlstudtrain") {
        setStudTab("train");
        setSelected("stud");
      } else if (
        status.active_scenario === "intl" ||
        status.active_scenario === "intlweekly" ||
        status.active_scenario === "intlladder"
      ) {
        setSelected(status.active_scenario);
      }
    }
  }, [status]);

  const loadConfig = useCallback(async () => {
    try {
      setConfigDraft(await getConfig());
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

  const saveConfig = useCallback(async () => {
    if (!config) return;
    setConfigSaving(true);
    setConfigMsg(null);
    try {
      await setConfig(config);
      setConfigMsg("模块设置已保存");
    } catch (err) {
      setConfigMsg(`保存失败：${friendlyInvokeError(err)}`);
    } finally {
      setConfigSaving(false);
    }
  }, [config]);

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
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(null);
    }
  };

  /** 左栏选中项对应的实际启动场景 id（种马按页签分购买/培训两个入口）。 */
  const effectiveModuleId =
    selected === "prematch"
      ? null
      : selected === "stud"
        ? studTab === "buy"
          ? "intlstudbuy"
          : "intlstudtrain"
        : selected;
  const selectedModule =
    modules.find((m) => m.id === effectiveModuleId) ??
    FALLBACK_MODULES.find((m) => m.id === effectiveModuleId) ??
    null;
  const meta = effectiveModuleId ? MODULE_META[effectiveModuleId] : null;

  // D9：首次启动先弹确认（5 秒倒计时），确认后记“首次已读”，之后直接启动。
  const requestStart = () => {
    if (!selectedModule) return;
    if (firstTime) setShowConfirm(true);
    else void run("start", () => botStart(selectedModule.id), "启动");
  };

  const confirmStart = () => {
    setShowConfirm(false);
    setFirstTime(false);
    try {
      localStorage.setItem(START_CONFIRMED_KEY, "1");
    } catch {
      /* 本地记忆写失败不影响本次启动 */
    }
    if (selectedModule) {
      void run("start", () => botStart(selectedModule.id), "启动");
    }
  };

  const onSwitch = async () => {
    if (!selectedModule) return;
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

  // D8：发现问题手动停止——先由后端停止并生成反馈包，再补说明。
  const onManualStop = async (note: string) => {
    setShowManualStop(false);
    setBusy("manual-stop");
    setManualStopMsg(null);
    try {
      const r = await manualStopReport(note);
      updateStatus(await botStatus());
      setManualStopMsg(
        r.shot_path
          ? `已停止并生成反馈包：${r.zip_path}（截图：${r.shot_path}）`
          : `已停止并生成反馈包：${r.zip_path}（无可用画面帧，未附截图）`,
      );
    } catch (err) {
      setManualStopMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
    }
  };

  const running = status?.running === true;
  const paused = status?.paused === true;
  const hotkeySpec = config?.Hotkey
    ? hotkeySpecDisplay(
        config.Hotkey.VirtualKey ?? 0x54,
        config.Hotkey.Modifiers ?? 2,
        config.Hotkey.IsMouse ?? false,
      )
    : "Ctrl+T";

  const railTabs: { id: typeof railTab; name: string }[] = [
    { id: "all", name: "全部" },
    { id: "preview", name: "画面" },
    { id: "stats", name: "统计" },
    { id: "log", name: "日志" },
  ];

  const previewBlock = (
    <div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm font-semibold">实时画面</span>
        <GhostButton onClick={() => setPreviewOn((v) => !v)}>
          {previewOn ? "关闭预览" : "开启预览"}
        </GhostButton>
      </div>
      <div className="mt-2">
        {previewOn ? (
          <PreviewPanel bare intervalMs={config?.PreviewIntervalMs} />
        ) : (
          <div
            className="flex min-h-40 flex-col items-center justify-center gap-2 rounded-xl"
            style={{
              background: "#000",
              border: "1px solid var(--border)",
            }}
          >
            <svg
              width="40"
              height="40"
              viewBox="0 0 24 24"
              fill="none"
              stroke="var(--text-muted)"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="2" y="4" width="20" height="13" rx="2" />
              <line x1="8" y1="21" x2="16" y2="21" />
              <line x1="12" y1="17" x2="12" y2="21" />
              <line x1="3" y1="3" x2="21" y2="21" />
            </svg>
            <span className="text-sm" style={{ color: "var(--text-muted)" }}>
              预览未开启
            </span>
            <span className="text-xs" style={{ color: "var(--text-muted)" }}>
              当前画面：—
            </span>
          </div>
        )}
      </div>
    </div>
  );

  const statsBlock = status ? (
    <div>
      <div className="grid grid-cols-3 gap-3 text-center">
        <div>
          <div className="text-xl font-bold">{status.matches_done}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>场次</div>
        </div>
        <div>
          <div className="text-xl font-bold">{status.key_matches}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>关键场</div>
        </div>
        <div>
          <div className="text-xl font-bold">{status.skipped_matches}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>已跳过</div>
        </div>
        <div>
          <div className="text-xl font-bold">{unknownNum(status.maxed_count)}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>满级球员</div>
        </div>
        <div>
          <div className="text-xl font-bold">{unknownNum(status.division)}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>天梯组别</div>
        </div>
        <div>
          <div className="text-xl font-bold">{unknownNum(status.rating)}</div>
          <div className="text-xs" style={{ color: "var(--text-secondary)" }}>实力评分</div>
        </div>
      </div>
      <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
        状态：
        {status.paused ? "已暂停" : status.running ? "运行中" : "已停止"}
        {status.active_scenario ? ` · 当前场景 ${status.active_scenario}` : ""}
      </p>
      {status.last_action && (
        <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
          最近动作：{formatLastAction(status.last_action)}
        </p>
      )}
      {status.last_error && (
        <p className="mt-1 text-sm" style={{ color: "var(--danger)" }}>
          最近错误：{status.last_error}
        </p>
      )}
      {status.warnings && status.warnings.length > 0 ? (
        <p className="mt-1 text-sm" style={{ color: "var(--warn)" }}>
          {status.warnings.join("；")}
        </p>
      ) : null}
      {/* 热键只在会话启动时注册，初始态与停机时后端 hotkey_available
          恒为 false——停止态显示此提示属于误报。只在运行中才提示。 */}
      {status.running && status.hotkey_available === false && (
        <p className="mt-1 text-sm" style={{ color: "var(--warn)" }}>
          全局热键不可用（Ctrl+T），请用界面按钮控制
        </p>
      )}
      <div className="mt-3 flex flex-wrap gap-2">
        <HotkeyChip config={config} />
      </div>
    </div>
  ) : (
    <Muted>{error ?? statusError ?? "读取中…"}</Muted>
  );

  return (
    <PageContainer>
      <div className="flex flex-col items-start gap-4 lg:flex-row">
        {/* 左栏：游戏模块 */}
        <aside className="w-full shrink-0 lg:w-56">
          <Card className="p-4">
            <div
              className="px-1 pb-2 text-xs font-semibold"
              style={{ color: "var(--text-muted)" }}
            >
              游戏模块
            </div>
            <div className="flex flex-col gap-1">
              {modulesLoading && modules.length === 0 ? (
                <Muted>模块加载中…</Muted>
              ) : null}
              {LEFT_ITEMS.map((item) => {
                const active = item.id === selected;
                const itemRunning =
                  running &&
                  status?.active_scenario &&
                  (item.id === "stud"
                    ? status.active_scenario === "intlstudbuy" ||
                      status.active_scenario === "intlstudtrain"
                    : status.active_scenario === item.id);
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => pickModule(item.id)}
                    aria-pressed={active}
                    className="flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-left text-sm font-medium outline-none"
                    style={{
                      background: active ? "var(--accent)" : "transparent",
                      color: active
                        ? "var(--on-accent)"
                        : "var(--text-primary)",
                      border: active
                        ? "1px solid transparent"
                        : "1px solid transparent",
                    }}
                  >
                    <span
                      className="flex h-5 w-5 shrink-0 items-center justify-center"
                      style={{
                        color: active
                          ? "var(--on-accent)"
                          : "var(--text-secondary)",
                      }}
                    >
                      <ModuleIcon icon={item.icon} />
                    </span>
                    <span className="min-w-0 flex-1 truncate">{item.name}</span>
                    {itemRunning ? (
                      <span
                        className="shrink-0 text-xs"
                        style={{
                          color: active
                            ? "var(--on-accent)"
                            : "var(--text-secondary)",
                        }}
                      >
                        运行中
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
            {!modulesFromBackend && !modulesLoading ? (
              <p
                className="mt-2 px-1 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                场景清单暂时读不到，启动时会提示原因
              </p>
            ) : null}
          </Card>
        </aside>

        {/* 中栏：模块内容 */}
        <div className="flex min-w-0 flex-1 flex-col gap-4 self-stretch">
          {selected === "prematch" ? (
            <Card>
              <SectionTitle>赛前快捷设置</SectionTitle>
              <Muted>
                挂机前快速启动游戏或打开官方 Settings 工具，调好 720p 窗口化与键位
              </Muted>
              <div className="mt-3">
                <PreMatch />
              </div>
            </Card>
          ) : meta && selectedModule ? (
            <>
              <Card>
                <h2 className="text-lg font-bold">{meta.title}</h2>
                <p
                  className="mt-1 text-sm"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {meta.desc}
                </p>
                <div className="mt-4 flex flex-wrap items-center gap-2">
                  {!running ? (
                    <AccentButton
                      disabled={busy !== null || !selectedModule}
                      onClick={requestStart}
                    >
                      {busy === "start" ? "启动中…" : "开始"}
                    </AccentButton>
                  ) : (
                    <AccentButton
                      disabled={busy !== null}
                      onClick={() => void run("stop", botStop, "停止")}
                    >
                      {busy === "stop" ? "停止中…" : "停止"}
                    </AccentButton>
                  )}
                  {paused ? (
                    <GhostButton
                      disabled={busy !== null}
                      onClick={() => void run("resume", botResume, "恢复")}
                    >
                      恢复（{hotkeySpec}）
                    </GhostButton>
                  ) : (
                    <GhostButton
                      disabled={busy !== null || !running}
                      onClick={() => void run("pause", botPause, "暂停")}
                    >
                      暂停（{hotkeySpec}）
                    </GhostButton>
                  )}
                  <button
                    type="button"
                    onClick={() => setShowManualStop(true)}
                    disabled={busy !== null || !running}
                    className="rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-50"
                    style={{
                      background: "transparent",
                      color: "var(--danger)",
                      border: "1px solid var(--danger)",
                    }}
                  >
                    {busy === "manual-stop" ? "处理中…" : "发现问题手动停止"}
                  </button>
                  <span className="flex items-center gap-2 text-sm">
                    <Toggle
                      label="挂机时静音游戏"
                      checked={config?.Audio?.MuteGame ?? true}
                      onChange={(v) =>
                        patch((c) => {
                          c.Audio = { ...(c.Audio ?? {}), MuteGame: v };
                        })
                      }
                    />
                    挂机时静音游戏
                  </span>
                  <span
                    className="rounded-full px-2.5 py-1 text-xs font-medium"
                    style={{
                      background: "var(--side-left)",
                      color: "var(--text-secondary)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    暂停/终止热键 {hotkeySpec}
                  </span>
                </div>
                {running &&
                  selectedModule &&
                  status?.active_scenario !== selectedModule.id && (
                    <div className="mt-3">
                      <GhostButton
                        disabled={busy !== null || switching}
                        onClick={() => void onSwitch()}
                        title={`切换到「${selectedModule.display_name}」`}
                      >
                        {switching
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
                {manualStopMsg ? (
                  <p
                    className="mt-2 break-all text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {manualStopMsg}
                  </p>
                ) : null}
                {meta.bullets.length > 0 ? (
                  <div
                    className="mt-4 flex flex-col gap-1 border-t pt-3 text-sm"
                    style={{
                      borderColor: "var(--border)",
                      color: "var(--text-secondary)",
                    }}
                  >
                    {meta.bullets.map((b) => (
                      <span key={b}>· {b}</span>
                    ))}
                  </div>
                ) : null}
              </Card>

              {selected === "stud" ? (
                <div
                  className="flex gap-1 rounded-full p-1"
                  style={{
                    background: "var(--side-left)",
                    border: "1px solid var(--border)",
                    width: "fit-content",
                  }}
                  role="tablist"
                  aria-label="种马页签"
                >
                  {(["buy", "train"] as const).map((t) => {
                    const active = studTab === t;
                    return (
                      <button
                        key={t}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        onClick={() => {
                          lastUserPickRef.current = Date.now();
                          setStudTab(t);
                        }}
                        className="rounded-full px-4 py-1.5 text-sm font-medium outline-none"
                        style={{
                          background: active ? "var(--accent)" : "transparent",
                          color: active
                            ? "var(--on-accent)"
                            : "var(--text-primary)",
                        }}
                      >
                        {t === "buy" ? "购买" : "培训"}
                      </button>
                    );
                  })}
                </div>
              ) : null}

              <Card>
                <SectionTitle>
                  {selected === "stud"
                    ? "买入设置"
                    : "运行设置"}
                </SectionTitle>
                {configError ? (
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    配置读取失败：{configError}
                  </p>
                ) : config ? (
                  <div className="mt-1">
                    {selected === "intl" ? (
                      <MyLeagueRunSettings draft={config} patch={patch} />
                    ) : selected === "intlweekly" ? (
                      <WeeklyRunSettings
                        draft={config}
                        patch={patch}
                        modules={modules}
                      />
                    ) : selected === "intlladder" ? (
                      <LadderRunSettings draft={config} patch={patch} />
                    ) : selected === "stud" && studTab === "buy" ? (
                      <StudBuySettings draft={config} patch={patch} />
                    ) : selected === "stud" ? (
                      <StudTrainSettings draft={config} patch={patch} />
                    ) : null}
                    {selected === "intlweekly" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>· 开赛前自动核对活动设置：等级不一致会自动改选；强制开 / 强制关由程序弹性控制，无需手动设置</span>
                        <span>· 达到设定场次（本次挂机累计）自动停止并还原窗口；0 = 刷到主要奖励全部完成或手动停止</span>
                      </div>
                    ) : null}
                    {selected === "intlladder" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>· 组别 10 最低、1 最高：达到设定组别（含更高）自动停止；不启用则一直打到完成场次或手动停止</span>
                        <span>· 达到实力评分（组别主页读到，含更高）自动停止；0 = 不启用；仅组别 1~3 有评分</span>
                        <span>· 达到设定场次（本次挂机累计）自动停止并还原窗口；0 = 一直挂机，自定义请输入正整数</span>
                      </div>
                    ) : null}
                    {selected === "stud" && studTab === "buy" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>两类可分别设置、可同时购买（0 = 不买）。每买 1 个都会重新归页并按「价格升序」选人；门将取第 1 张，非门将取第 2 张。</span>
                        <span>· 购买预算按 0GP 设计：付款弹窗会自动上移焦点再确认，不会碰到取消</span>
                        <span>· 列表没有可买球员时会停在普通球员页并写日志，满页时自动停止</span>
                      </div>
                    ) : null}
                  </div>
                ) : (
                  <Muted>正在读取配置…</Muted>
                )}
              </Card>

              {selected === "intl" ? (
                <Card>
                  <div className="flex items-center gap-2">
                    <SectionTitle>满级换人</SectionTitle>
                    <span
                      className="rounded-full px-2 py-0.5 text-xs font-medium"
                      style={{
                        background: "var(--danger)",
                        color: "#fff",
                      }}
                    >
                      有风险
                    </span>
                  </div>
                  {configError ? (
                    <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                      配置读取失败：{configError}
                    </p>
                  ) : config ? (
                    <div className="mt-1">
                      <MyLeagueSwapSection draft={config} patch={patch} />
                    </div>
                  ) : (
                    <Muted>正在读取配置…</Muted>
                  )}
                </Card>
              ) : null}

              <div className="flex flex-wrap items-center gap-3">
                <AccentButton
                  onClick={() => void saveConfig()}
                  disabled={configSaving || !config}
                >
                  {configSaving ? "保存中…" : "保存模块设置"}
                </AccentButton>
                {configMsg ? (
                  <span
                    className="text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {configMsg}
                  </span>
                ) : null}
              </div>
            </>
          ) : (
            <Card>
              <Muted>正在加载模块…</Muted>
            </Card>
          )}
        </div>

        {/* 右栏：全部 / 画面 / 统计 / 日志 */}
        <aside className="w-full shrink-0 lg:w-[340px]">
          <Card className="p-4">
            <div
              className="flex gap-1 rounded-full p-1"
              style={{
                background: "var(--side-left)",
                border: "1px solid var(--border)",
                width: "fit-content",
              }}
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
                    className="rounded-full px-3.5 py-1.5 text-sm font-medium outline-none"
                    style={{
                      background: active ? "var(--accent)" : "transparent",
                      color: active
                        ? "var(--on-accent)"
                        : "var(--text-primary)",
                    }}
                  >
                    {t.name}
                  </button>
                );
              })}
            </div>
            <div className="mt-3 flex flex-col gap-4">
              {(railTab === "all" || railTab === "preview") && previewBlock}
              {railTab === "all" || railTab === "log" ? (
                <div>
                  <div className="mb-2 text-sm font-semibold">运行日志</div>
                  <BotRailLog tall={railTab === "log"} />
                </div>
              ) : null}
              {railTab === "stats" ? (
                <div>
                  <div className="mb-2 text-sm font-semibold">统计</div>
                  {statsBlock}
                </div>
              ) : null}
            </div>
          </Card>
        </aside>
      </div>

      {showConfirm && selectedModule ? (
        <StartConfirmDialog
          moduleName={selectedModule.display_name}
          firstTime={firstTime}
          onConfirm={confirmStart}
          onClose={() => setShowConfirm(false)}
        />
      ) : null}
      {showManualStop ? (
        <TextInputModal
          title="发现问题，手动停止"
          intro="将立即停止挂机并生成反馈包（日志 + 环境信息）。可补充一句当时看到的现象，方便定位。"
          placeholder="例如：画面卡在选队界面不动…"
          confirmLabel="停止并生成反馈包"
          onConfirm={(note) => void onManualStop(note)}
          onClose={() => setShowManualStop(false)}
        />
      ) : null}
    </PageContainer>
  );
}
