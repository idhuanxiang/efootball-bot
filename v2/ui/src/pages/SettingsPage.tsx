import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import {
  friendlyInvokeError,
  getConfig,
  listLogFiles,
  manualSampleStart,
  manualSampleStop,
  notifyTest,
  openPath,
  padBackendStatus,
  pickDir,
  proxyInstall,
  proxyRemove,
  changedConfigFields,
  patchConfig,
  systemNotifyTest,
} from "../api";
import type { AppConfig, PadBackendStatus } from "../api";
import { useTheme } from "../theme";
import { rememberTheme, THEME_NAME_TO_ID } from "../theme";
import { useMotion } from "../motion";
import { useBotStatus } from "../botStatus";
import { LanPanel } from "../components/LanPanel";
import { useToast } from "../components/toast";
import {
  Card,
  Checkbox,
  Dropdown,
  GhostButton,
  Muted,
  NumberField,
  PageContainer,
  SectionTitle,
  SettingRow,
  Toggle,
} from "../components/ui";
import { MotionGate } from "../components/ThemeControls";
import {
  MOTION_ID_TO_MODE,
  MOTION_MODE_TO_ID,
  ROW_TAB,
  SCHEMA_DEFAULTS,
  TAB_NAMES,
  getByPath,
  keyName,
  mergeDirty,
  modifiersFromEvent,
  parseKeyCode,
  parseKeyText,
  setByPath,
  specDisplay,
} from "./settings/helpers";
import type { RowDef, SettingsTabId } from "./settings/helpers";
import { DecimalField, Select, TextInput } from "./settings/fields";
export type { SettingsTabId } from "./settings/helpers";

const CAPTURE_NOTES = [
  "WGC · Windows Graphics Capture（窗口捕获）：直接抓游戏窗口，其他窗口盖在上面时通常仍能抓到。推荐默认使用。",
  "DXGI · Desktop Duplication（屏幕捕获）：从屏幕取游戏区域，游戏需保持可见；被挡住时也会抓到遮挡内容。",
  "建议游戏使用无边框窗口。保存后，下次开始挂机时生效。",
];

const OCR_INTERVAL_NOTES = [
  "此项是常规识别间隔。比赛平稳时至少间隔 4 秒；检测到关键弹窗或过场可提前识别。",
  "菜单画面完全不变且上次识别成功时，会复用结果；焦点仍按当前画面判断。",
];

const SETTING_LABELS: Record<string, string> = {
  capture_mode: "捕获方式",
  ocr_tier: "OCR 档位",
  ocr_perf: "OCR 性能选项",
  notify: "订阅通知",
  pad_backend: "手柄后端",
};

let cachedDraft: AppConfig | null = null;
let cachedSnapshot: AppConfig | null = null;
let saveSettled: Promise<void> = Promise.resolve();

function SettingsApplyStatus() {
  const { status } = useBotStatus();
  if (!status?.running) return null;
  return (
    <div className="text-sm text-sec" role="status">
      {status.capture_active && <span>当前捕获 {status.capture_active.toUpperCase()} · </span>}
      {status.ocr_tier_active && <span>OCR {status.ocr_tier_active} · </span>}
      <span>暂停／停止 {status.hotkey_active ?? "关闭"}</span>
      {status.resume_hotkey_active && <span> · 继续 {status.resume_hotkey_active}</span>}
      {status.config_pending ? <span> · 等待后台应用设置</span> : null}
      {status.config_applied?.error ? <span className="block" style={{ color: "var(--warn)" }}>{status.config_applied.error}</span> : null}
      {!!status.config_applied?.needs_restart.length && (
        <span className="block">
          下次启动挂机生效 · {status.config_applied.needs_restart.map((name) => SETTING_LABELS[name] ?? name).join("、")}
        </span>
      )}
    </div>
  );
}

export default function SettingsPage({
  focusSection,
  onlySections,
  onlyRowIds,
  excludeRowIds,
  cardMeta,
  hideSearch,
  onJumpToTab,
}: {
  /** 外部导航带入的分组（如底部状态栏作息胶囊 → “重要设定”）；只作初始过滤，可手动清除。 */
  focusSection?: string | null;
  /**
   * 工具页子页签过滤（与 focusSection 的单分组互补）：只显示这些分组；
   * onlyRowIds 只留这些行，excludeRowIds 剔掉这些行（如防检测页签剔掉
   * “赛后活动任务”行，它独占一个子页签）。三者都为空时不过滤。
   * 注意：全局搜索命中时三者全部失效（B2），搜全量行。
   */
  onlySections?: string[] | null;
  onlyRowIds?: string[] | null;
  excludeRowIds?: string[] | null;
  /**
   * 卡片级标题/副标题/引言覆盖（按原版卡片标题，如防检测页签的
   * “重要设定”卡片标题改为“防检测保护”；搜索模式下不生效）。
   */
  cardMeta?: Record<string, { title?: string; sub?: string; intro?: ReactNode }> | null;
  /** J4：开发者/更新页不显示搜索行（保存行保留，页内编辑仍可保存）。 */
  hideSearch?: boolean;
  /** B2：全局搜索命中行的“前往「X」页签”跳转（由 ToolsPage 切页签并清空搜索）。 */
  onJumpToTab?: (tab: SettingsTabId) => void;
}) {
  const { theme, setTheme } = useTheme();
  const { mode: motionMode, setMode: setMotionMode } = useMotion();
  const { pushToast } = useToast();
  const [draft, setDraft] = useState<AppConfig | null>(null);
  const [snapshot, setSnapshot] = useState<AppConfig | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [hotkeyText, setHotkeyText] = useState("T");
  const [hotkeyInvalid, setHotkeyInvalid] = useState(false);
  const [showDirtyOnly, setShowDirtyOnly] = useState(false);
  const [sectionOnly, setSectionOnly] = useState<string | null>(null);
  // F7 捕获式录制
  const [capturing, setCapturing] = useState(false);
  const [captureMsg, setCaptureMsg] = useState<string | null>(null);
  // F11 手柄后端
  const [padStatus, setPadStatus] = useState<PadBackendStatus | null>(null);
  const [padMsg, setPadMsg] = useState<string | null>(null);
  const [padBusy, setPadBusy] = useState<string | null>(null);
  const [gameDir, setGameDir] = useState("");
  // F13 通知测试（带草稿值测，不脏写配置）
  const [notifyMsg, setNotifyMsg] = useState<string | null>(null);
  const [notifyBusy, setNotifyBusy] = useState(false);
  // F17 打开采样目录
  const [samplingMsg, setSamplingMsg] = useState<string | null>(null);
  const [samplingBusy, setSamplingBusy] = useState(false);
  const [manualSampleBusy, setManualSampleBusy] = useState(false);
  // H9 打开日志文件夹
  const [logFolderMsg, setLogFolderMsg] = useState<string | null>(null);
  const [logFolderBusy, setLogFolderBusy] = useState(false);

  const load = useCallback(async () => {
    // P2-31：先等上一页卸载时刷出的保存落盘，再读盘（见 saveSettled）。
    // 保存链可能在等待期间又续一轮（如防抖窗口内又改了一笔触发补保存），
    // 所以循环等到信号不再变化为止；失败的保存也会 resolve，见 save()。
    for (;;) {
      const s = saveSettled;
      await s;
      if (saveSettled === s) break;
    }
    try {
      const cfg = await getConfig();
      // 有未保存草稿时，把「用户改过的字段」合并回新读到的配置（见 mergeDirty）。
      const next =
        cachedDraft && cachedSnapshot
          ? mergeDirty(cfg, cachedSnapshot, cachedDraft)
          : cfg;
      setDraft(next);
      setSnapshot(structuredClone(cfg));
      setLoadError(null);
      // 配置里的主题与动效和本地同步（配置为准，只在不一致时应用一次）。
      if (cfg.Theme && THEME_NAME_TO_ID[cfg.Theme]) {
        const id = THEME_NAME_TO_ID[cfg.Theme];
        if (id !== theme) {
          setTheme(id, { persist: false });
          rememberTheme(id);
        }
      }
      const mm = cfg.Appearance?.MotionMode;
      if (typeof mm === "number" && MOTION_MODE_TO_ID[mm]) {
        const id = MOTION_MODE_TO_ID[mm];
        if (id !== motionMode) setMotionMode(id);
      }
      const vk = cfg.Hotkey?.VirtualKey;
      if (typeof vk === "number") setHotkeyText(keyName(vk));
    } catch (err) {
      setLoadError(friendlyInvokeError(err));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 卸载（切页）时记住草稿与快照；已保存时两者相等，缓存等于没有。
  useEffect(() => {
    return () => {
      if (draft && snapshot && JSON.stringify(draft) !== JSON.stringify(snapshot)) {
        cachedDraft = draft;
        cachedSnapshot = snapshot;
      } else {
        cachedDraft = null;
        cachedSnapshot = null;
      }
    };
  }, [draft, snapshot]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (focusSection) setSectionOnly(focusSection);
  }, [focusSection]);

  const loadPadStatus = useCallback(async () => {
    try {
      setPadStatus(await padBackendStatus());
    } catch {
      setPadStatus(null);
    }
  }, []);

  useEffect(() => {
    void loadPadStatus();
  }, [loadPadStatus]);

  // F7：捕获式录制监听（keydown / mousedown，支持鼠标键；Esc 取消）。
  useEffect(() => {
    if (!capturing) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.key === "Escape" && e.code === "Escape") {
        setCapturing(false);
        setCaptureMsg("已取消录制");
        return;
      }
      const vk = parseKeyCode(e.code);
      if (vk === null) {
        setCaptureMsg(`该按键无法录制（${e.code}），请换一个键或按 Esc 取消`);
        return;
      }
      const mods = modifiersFromEvent(e);
      setDraft((prev) => {
        if (!prev) return prev;
        const next = structuredClone(prev);
        next.Hotkey = { ...(next.Hotkey ?? {}), VirtualKey: vk, IsMouse: false, Modifiers: mods };
        return next;
      });
      setHotkeyText(keyName(vk));
      setHotkeyInvalid(false);
      setCapturing(false);
      setCaptureMsg(`已录制：${specDisplay(vk, mods, false)}`);
    };
    const onMouse = (e: MouseEvent) => {
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-ui]")) return;
      e.preventDefault();
      const vk = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 4 : null;
      if (vk === null) {
        setCaptureMsg("该鼠标键无法录制，请换一个键或按 Esc 取消");
        return;
      }
      const mods = modifiersFromEvent(e);
      setDraft((prev) => {
        if (!prev) return prev;
        const next = structuredClone(prev);
        next.Hotkey = { ...(next.Hotkey ?? {}), VirtualKey: vk, IsMouse: true, Modifiers: mods };
        return next;
      });
      setHotkeyText("");
      setCapturing(false);
      setCaptureMsg(`已录制：${specDisplay(vk, mods, true)}`);
    };
    const onCtx = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onMouse, true);
    window.addEventListener("contextmenu", onCtx, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onMouse, true);
      window.removeEventListener("contextmenu", onCtx, true);
    };
  }, [capturing]);

  // 搜索防抖 150ms（与 C# SettingsSearch 同款）。
  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(query.trim()), 150);
    return () => window.clearTimeout(t);
  }, [query]);

  // 自动保存（对齐 C# 1.2.6）：设置项改完 500ms 即写盘，页面上不再有“保存”
  // 按钮——原版就是即时保存，多一个按钮反而会让人以为不改按钮就不生效。
  // 用 ref 拿最新 draft/snapshot，避开防抖窗口里的闭包旧值；保存期间又有改动
  // 时置 pending、写完补一次，且**不回写 draft**（旧实现保存成功会
  // `setDraft(toSave)`，会把防抖窗口内的新改动覆盖掉）。
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const motionRef = useRef(motionMode);
  motionRef.current = motionMode;
  const savingRef = useRef(false);
  const savePendingRef = useRef(false);
  const saveTimerRef = useRef<number | null>(null);

  const save = useCallback(async (): Promise<boolean> => {
    const current = draftRef.current;
    if (!current) return false;
    if (savingRef.current) {
      savePendingRef.current = true;
      await saveSettled;
      return save();
    }
    // 主题与减弱动态是本地状态，保存时同步写入配置（与 C# 回写 PageTransition 镜像同理）。
    const payload: AppConfig = structuredClone(current);
    const baseline = snapshotRef.current;
    if (!baseline) return false;
    payload.Appearance = {
      ...(payload.Appearance ?? {}),
      MotionMode: MOTION_ID_TO_MODE[motionRef.current],
    };
    if (
      snapshotRef.current &&
      JSON.stringify(payload) === JSON.stringify(snapshotRef.current)
    ) {
      return true;
    }
    savingRef.current = true;
    // P2-31：换一个新的落盘信号，finally 里 resolve（补保存会再换一个，
    // load() 的循环会接着等它）。
    let resolveSave: () => void = () => {};
    saveSettled = new Promise<void>((resolve) => {
      resolveSave = resolve;
    });
    try {
      const receipt = await patchConfig(changedConfigFields(baseline, payload));
      setSnapshot(structuredClone(payload));
      setDraft((prev) => prev ? {
        ...prev,
        Appearance: { ...prev.Appearance, MotionMode: payload.Appearance?.MotionMode },
      } : prev);
      cachedDraft = null;
      cachedSnapshot = null;
      setSaveMsg(null);
      pushToast({ level: "success", title: "设置已保存", body: receipt?.pending ? receipt.message : undefined });
      return true;
    } catch (err) {
      const msg = friendlyInvokeError(err);
      setSaveMsg(`保存失败：${msg}`);
      pushToast({ level: "error", title: "设置保存失败", body: msg });
      return false;
    } finally {
      savingRef.current = false;
      if (savePendingRef.current) {
        savePendingRef.current = false;
        void save();
      }
      // P2-31：无论成功失败都放行等在 load() 里的读盘；失败时缓存的草稿
      // 还在，mergeDirty 会把改动盖回去，不会丢值。
      resolveSave();
    }
  }, []);

  const scheduleSave = useCallback(() => {
    if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void save();
    }, 500);
  }, [save]);

  /** 改一项：更新草稿并排一次自动保存。 */
  const patch = useCallback(
    (fn: (d: AppConfig) => void) => {
      setDraft((prev) => {
        if (!prev) return prev;
        const next = structuredClone(prev);
        fn(next);
        return next;
      });
      scheduleSave();
    },
    [scheduleSave],
  );

  // 动效模式变更后走同一套自动保存（跳过首屏挂载，避免把 config.json 覆写成默认值；
  // 主题由 ThemeContext / ThemeDialog 自行持久化，不在这里监听，以免预览误落盘）。
  const motionMountedRef = useRef(false);
  useEffect(() => {
    if (!motionMountedRef.current) {
      motionMountedRef.current = true;
      return;
    }
    scheduleSave();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [motionMode]);

  // 卸载时把还没落盘的改动立即写掉（防抖 500ms 内切页不丢）。
  useEffect(() => {
    return () => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
        void save();
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // T2：LAN 启动前若草稿 dirty，先保存再启动（否则后端读落盘旧值，
  // 刚拨开的开关会被“LAN 监控未启用”打回）。未改动时直接放行。
  const saveIfDirty = useCallback(async (): Promise<boolean> => {
    if (!draft || !snapshot) return false;
    if (JSON.stringify(draft) === JSON.stringify(snapshot)) return true;
    return save();
  }, [draft, snapshot, save]);

  // rows 用 useMemo([]) 只建一次，闭包里不能直接抓 saveIfDirty（会是
  // 首渲染的旧版本，draft/snapshot 还是 null）——用 ref 始终指最新版。
  const saveIfDirtyRef = useRef(saveIfDirty);
  saveIfDirtyRef.current = saveIfDirty;

  const isDirty = useCallback(
    (row: RowDef): boolean => {
      if (!draft || !snapshot || !row.paths) return false;
      return row.paths.some(
        (p) =>
          JSON.stringify(getByPath(draft, p)) !==
          JSON.stringify(getByPath(snapshot, p)),
      );
    },
    [draft, snapshot],
  );

  const resetRow = useCallback(
    (row: RowDef) => {
      if (!row.paths) return;
      patch((c) => {
        for (const p of row.paths ?? []) {
          const def = getByPath(SCHEMA_DEFAULTS, p);
          if (def !== undefined) setByPath(c, p, structuredClone(def));
        }
      });
      if (row.paths.some((p) => p.startsWith("Hotkey"))) {
        const defVk = SCHEMA_DEFAULTS.Hotkey?.VirtualKey;
        if (typeof defVk === "number") {
          setHotkeyText(keyName(defVk));
          setHotkeyInvalid(false);
        }
      }
    },
    [patch],
  );

  const onProxyInstall = async () => {
    setPadBusy("install");
    setPadMsg(null);
    try {
      const r = await proxyInstall(gameDir.trim() ? gameDir : undefined);
      setPadMsg(r.message);
      await loadPadStatus();
    } catch (err) {
      setPadMsg(friendlyInvokeError(err));
    } finally {
      setPadBusy(null);
    }
  };

  const onProxyRemove = async () => {
    setPadBusy("remove");
    setPadMsg(null);
    try {
      const r = await proxyRemove();
      setPadMsg(r.message);
      await loadPadStatus();
    } catch (err) {
      setPadMsg(friendlyInvokeError(err));
    } finally {
      setPadBusy(null);
    }
  };

  const onNotifyTest = async (d: AppConfig) => {
    const url = d.Notify?.WebhookUrl?.trim() ?? "";
    if (!url) {
      setNotifyMsg("请先填写 Webhook URL");
      return;
    }
    setNotifyBusy(true);
    setNotifyMsg(null);
    try {
      const r = await notifyTest(url, d.Notify?.InstanceName ?? "");
      setNotifyMsg(r.message || "测试通知已发送");
    } catch (err) {
      setNotifyMsg(friendlyInvokeError(err));
    } finally {
      setNotifyBusy(false);
    }
  };

  // B5：系统通知测试——按已保存的配置发送（改动先点保存），开关未开启
  // 时后端直接拒绝；Linux 无通知后端时后端如实报失败，不谎报已发。
  const onSystemNotifyTest = async (d: AppConfig) => {
    if (!(d.Notify?.SystemNotifications ?? true)) {
      setNotifyMsg("系统通知开关未开启（先开启并保存）");
      return;
    }
    setNotifyBusy(true);
    setNotifyMsg(null);
    try {
      const r = await systemNotifyTest();
      setNotifyMsg(r.message || "系统通知已发送");
    } catch (err) {
      setNotifyMsg(friendlyInvokeError(err));
    } finally {
      setNotifyBusy(false);
    }
  };

  const onOpenSamplingDir = async () => {
    setSamplingBusy(true);
    setSamplingMsg(null);
    try {
      const files = await listLogFiles();
      const first = files[0]?.path ?? "";
      const i = Math.max(first.lastIndexOf("/"), first.lastIndexOf("\\"));
      // 日志在 data/logs 下；data 目录 = 日志目录的上级。
      const logsDir = i > 0 ? first.slice(0, i) : "";
      const j = Math.max(logsDir.lastIndexOf("/"), logsDir.lastIndexOf("\\"));
      const dataDir = j > 0 ? logsDir.slice(0, j) : "";
      if (!dataDir) throw new Error("暂无日志文件，无法定位 data 目录");
      try {
        const r = await openPath(`${dataDir}/captures`, false);
        setSamplingMsg(r.message || "已打开采样目录（data/captures）");
      } catch {
        try {
          const r = await openPath(`${dataDir}/suspicious`, false);
          setSamplingMsg(`captures 不存在，已打开可疑帧目录：${r.message || ""}`);
        } catch {
          const r = await openPath(dataDir, false);
          setSamplingMsg(`采样目录不存在，已打开 data 目录：${r.message || ""}`);
        }
      }
    } catch (err) {
      setSamplingMsg(friendlyInvokeError(err));
    } finally {
      setSamplingBusy(false);
    }
  };

  const onOpenLogFolder = async () => {
    setLogFolderBusy(true);
    setLogFolderMsg(null);
    try {
      const files = await listLogFiles();
      const first = files[0]?.path ?? "";
      const i = Math.max(first.lastIndexOf("/"), first.lastIndexOf("\\"));
      const dir = i > 0 ? first.slice(0, i) : "";
      if (!dir) throw new Error("暂无日志文件，无法定位日志目录");
      const r = await openPath(dir, false);
      setLogFolderMsg(r.message || "已打开日志文件夹");
    } catch (err) {
      setLogFolderMsg(friendlyInvokeError(err));
    } finally {
      setLogFolderBusy(false);
    }
  };

  const rows: RowDef[] = useMemo(
    () => [
      // ---- 重要设定 F1–F5 ----
      {
        id: "background-parking",
        section: "重要设定",
        title: "后台停靠",
        desc: "挂机时窗口整体移出屏幕，停止时自动还原（异常退出下次启动也会还原）。",
        badge: "建议保持",
        warn: "全屏模式无法移出，请用无边框窗口",
        keywords: "后台 停靠 移出屏幕 background parking",
        paths: ["BackgroundParking.Enabled"],
        render: (d, p) => (
          <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
            <Toggle
              label="后台停靠"
              checked={d.BackgroundParking?.Enabled ?? true}
              onChange={(v) =>
                p((c) => {
                  c.BackgroundParking = { ...(c.BackgroundParking ?? {}), Enabled: v };
                })
              }
            />
          </span>
        ),
      },
      {
        id: "human-pacing",
        section: "重要设定",
        title: "拟人节奏：按键时长/间隔对数正态随机化",
        desc: "按键时长/间隔按真人节奏随机化，并随机插入「犹豫」停顿，消除恒定节奏这一机器签名。",
        badge: "建议保持",
        keywords: "拟人 节奏 抖动 human pacing",
        paths: ["Timing.HumanPacingEnabled"],
        render: (d, p) => (
          <Toggle
            label="拟人节奏"
            checked={d.Timing?.HumanPacingEnabled ?? true}
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), HumanPacingEnabled: v };
              })
            }
          />
        ),
      },
      {
        id: "schedule",
        section: "重要设定",
        title: "作息调度",
        stack: true,
        desc: "只在活跃时段挂机，每日累计到上限自动休息；启停时间每日随机漂移，运行中会随机短暂离开。支持跨午夜时段（如 22:00–02:00）；到点自动暂停/恢复，无需人工干预。",
        badge: "建议开启",
        keywords: "作息 调度 时间 上限 漂移 schedule 休息",
        paths: ["Schedule.Enabled", "Schedule.StartTime", "Schedule.EndTime", "Schedule.DailyCapHours", "Schedule.DriftMinutes"],
        render: (d, p) => (
          <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
            <Toggle
              label="作息调度"
              checked={d.Schedule?.Enabled ?? false}
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), Enabled: v };
                })
              }
            />
            <span className="flex flex-wrap items-center gap-x-3 gap-y-2 text-sm">
              <span className="flex items-center gap-1">
                <span style={{ color: "var(--text-muted)" }}>活跃时段</span>
                <TextInput
                  value={d.Schedule?.StartTime ?? "09:00"}
                  ariaLabel="作息开始时间"
                  placeholder="09:00"
                  widthClass="w-20"
                  onChange={(v) =>
                    p((c) => {
                      c.Schedule = { ...(c.Schedule ?? {}), StartTime: v };
                    })
                  }
                />
                <span style={{ color: "var(--text-muted)" }}>至</span>
                <TextInput
                  value={d.Schedule?.EndTime ?? "23:30"}
                  ariaLabel="作息结束时间"
                  placeholder="23:30"
                  widthClass="w-20"
                  onChange={(v) =>
                    p((c) => {
                      c.Schedule = { ...(c.Schedule ?? {}), EndTime: v };
                    })
                  }
                />
              </span>
              <span className="flex items-center gap-1">
                <span style={{ color: "var(--text-muted)" }}>每日上限</span>
                <DecimalField
                  value={d.Schedule?.DailyCapHours ?? 6}
                  ariaLabel="每日挂机上限小时"
                  min={0}
                  max={24}
                  suffix="小时"
                  onChange={(v) =>
                    p((c) => {
                      c.Schedule = { ...(c.Schedule ?? {}), DailyCapHours: v };
                    })
                  }
                />
              </span>
              <span className="flex items-center gap-1">
                <span style={{ color: "var(--text-muted)" }}>启停漂移</span>
                <NumberField
                  value={d.Schedule?.DriftMinutes ?? 20}
                  ariaLabel="漂移分钟"
                  min={0}
                  max={120}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Schedule = { ...(c.Schedule ?? {}), DriftMinutes: v };
                    })
                  }
                />
              </span>
            </span>
          </span>
        ),
      },
      {
        id: "virtual-display-park",
        section: "重要设定",
        title: "虚拟显示器后台",
        desc: (
          <>
            游戏跑在
            <span style={{ color: "var(--warn)" }}>控制台会话</span>
            （非远程登录，游戏不拒绝），渲染/捕获/手柄全部正常，物理屏幕完全看不到。
            仅测试版构建生效，正式版忽略该项；首次使用需安装 WHQL 签名的虚拟显示器驱动（自动静默安装）。
          </>
        ),
        descText:
          "游戏跑在控制台会话（非远程登录，游戏不拒绝），渲染/捕获/手柄全部正常，物理屏幕完全看不到。仅测试版构建生效，正式版忽略该项；首次使用需安装 WHQL 签名的虚拟显示器驱动（自动静默安装）。",
        badge: "仅测试版",
        keywords: "虚拟显示器 后台 virtual display",
        paths: ["VirtualDisplayPark.Enabled"],
        render: (d, p) => (
          <Toggle
            label="虚拟显示器后台"
            checked={d.VirtualDisplayPark?.Enabled ?? false}
            onChange={(v) =>
              p((c) => {
                c.VirtualDisplayPark = { ...(c.VirtualDisplayPark ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "post-match-activity",
        section: "赛后活动任务",
        title: "自动完成（推进）周任务",
        desc: "开启后在活动地图上按 Y 回初始位置 → ↑ → 下一步，循环左侧小图标旁的数字次数并领取奖励后退出；关闭（默认）时只执行退出（→ 下一步），不推进任何任务。",
        keywords: "赛后 活动 任务 周任务 post match activity",
        paths: ["PostMatchActivity.AutoAdvanceWeeklyTasks"],
        render: (d, p) => (
          <Toggle
            label="自动完成（推进）周任务"
            checked={d.PostMatchActivity?.AutoAdvanceWeeklyTasks ?? false}
            onChange={(v) =>
              p((c) => {
                c.PostMatchActivity = { ...(c.PostMatchActivity ?? {}), AutoAdvanceWeeklyTasks: v };
              })
            }
          />
        ),
      },
      // ---- 挂机节奏 F6 ----
      {
        id: "idle-tap",
        section: "挂机节奏",
        title: "比赛中点按间隔",
        desc: "越小点得越勤，越大越像真人；必须立即响应的按钮不受影响。",
        keywords: "点按 间隔 比赛 idle tap",
        paths: ["Timing.IdleTapMinMs", "Timing.IdleTapMaxMs"],
        render: (d, p) => (
          <span className="flex items-center gap-2 text-sm">
            <span style={{ color: "var(--text-muted)" }}>最小</span>
            <NumberField
              value={Math.round((d.Timing?.IdleTapMinMs ?? 1000) / 1000)}
              ariaLabel="比赛中点按间隔下限秒"
              min={0}
              max={30}
              suffix="秒"
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), IdleTapMinMs: v * 1000 };
                })
              }
            />
            <span style={{ color: "var(--text-muted)" }}>最大</span>
            <NumberField
              value={Math.round((d.Timing?.IdleTapMaxMs ?? 4000) / 1000)}
              ariaLabel="比赛中点按间隔上限秒"
              min={0}
              max={30}
              suffix="秒"
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), IdleTapMaxMs: v * 1000 };
                })
              }
            />
          </span>
        ),
      },
      // ---- 捕获与识别 F8–F10 ----
      {
        id: "capture",
        section: "捕获与识别",
        badge: "下次启动挂机",
        title: "画面捕获后端",
        desc: (
          <>
            {CAPTURE_NOTES.map((note) => (
              <span className="block" key={note}>{note}</span>
            ))}
          </>
        ),
        descText: CAPTURE_NOTES.join(" "),
        keywords: "捕获 后端 dxgi wgc 画面 截图 窗口捕获 屏幕捕获 capture desktop duplication",
        paths: ["CaptureMode"],
        render: (d, p) => (
          <Select
            value={d.CaptureMode ?? 1}
            ariaLabel="画面捕获后端"
            options={[
              { value: 1, label: "窗口捕获 / WGC（默认）" },
              { value: 0, label: "屏幕捕获 / DXGI" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.CaptureMode = Number(v);
              })
            }
          />
        ),
      },
      {
        id: "ocr-engine",
        section: "捕获与识别",
        badge: "下次启动挂机",
        title: "GoRustOcr 模型档位",
        desc: "GoRustOcr 是 V2 内置的 Rust 离线识别引擎。Tiny 更快、更省资源（默认）；Small 优先保障小字和长文本的识别。保存后，下次开始挂机时生效。",
        keywords: "ocr 瞬读 flashread rust 识别 引擎 模型 离线 tiny small",
        paths: ["OcrTier", "OcrTierMigrated"],
        render: (d, patch) => (
          <Dropdown
            value={String(d.OcrTier ?? 0)}
            ariaLabel="GoRustOcr 模型档位"
            width={230}
            options={[
              { value: "0", label: "PP-OCRv6 Tiny（更快，默认）" },
              { value: "1", label: "PP-OCRv6 Small（精度优先）" },
            ]}
            onChange={(v) =>
              patch((c) => {
                c.OcrTier = Number(v);
                c.OcrTierMigrated = true;
              })
            }
          />
        ),
      },
      {
        id: "ocr-interval",
        section: "捕获与识别",
        title: "OCR 识别频率",
        desc: (
          <>
            {OCR_INTERVAL_NOTES.map((note) => (
              <span className="block" key={note}>• {note}</span>
            ))}
          </>
        ),
        descText: OCR_INTERVAL_NOTES.join(" "),
        keywords: "识别 间隔 ocr 屏幕 帧率",
        paths: ["Timing.OcrIntervalMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.OcrIntervalMs ?? 900}
            ariaLabel="屏幕识别间隔（毫秒）"
            min={100}
            max={10000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), OcrIntervalMs: v };
              })
            }
          />
        ),
      },
      {
        id: "ocr-perf",
        section: "捕获与识别",
        title: "OCR 性能档",
        desc: "默认检测长边上限：Tiny 800、Small 832 像素。640 档只降低文字检测分辨率，不换模型；可能提速，也可能漏读小字。保存后，下次开始挂机时生效。",
        keywords: "ocr 性能 提速 640 检测",
        paths: ["OcrPerf.DetLimitSideLength"],
        render: (d, p) => (
          <Select
            value={d.OcrPerf?.DetLimitSideLength ?? 0}
            ariaLabel="OCR 性能档"
            options={[
              { value: 0, label: "默认（随模型）" },
              { value: 640, label: "提速（检测长边 640）" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.OcrPerf = { ...(c.OcrPerf ?? {}), DetLimitSideLength: Number(v) };
              })
            }
          />
        ),
      },
      // ---- 按键时序（已有） ----
      {
        id: "tap-hold",
        section: "按键时序",
        title: "单键保持时长",
        desc: "每次按键按住的时间。",
        keywords: "按键 保持 时长 tap hold 按住",
        paths: ["Timing.TapHoldMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapHoldMs ?? 130}
            ariaLabel="单键保持时长（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                // F3：clamp 不在这里做（NumberField 失焦时才 clamp），
                // 否则逐位输入 130 会被每敲一键截断。
                c.Timing = { ...(c.Timing ?? {}), TapHoldMs: v };
              })
            }
          />
        ),
      },
      {
        id: "tap-gap",
        section: "按键时序",
        title: "按键间隔",
        desc: "两次按键之间的间隔。",
        keywords: "按键 间隔 tap gap",
        paths: ["Timing.TapGapMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapGapMs ?? 220}
            ariaLabel="按键间隔（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), TapGapMs: v };
              })
            }
          />
        ),
      },
      // ---- 启动与结束（已有） ----
      {
        id: "auto-close",
        section: "结束行为",
        title: "完成后自动关闭",
        desc: "挂机全部完成后自动关闭程序。",
        keywords: "关闭 完成 结束 自动 close",
        paths: ["AutoCloseWhenDone"],
        render: (d, p) => (
          <Toggle
            label="完成后自动关闭"
            checked={d.AutoCloseWhenDone ?? false}
            onChange={(v) => p((c) => { c.AutoCloseWhenDone = v; })}
          />
        ),
      },
      {
        id: "minimize-tray",
        section: "结束行为",
        title: "结束后最小化到托盘",
        desc: "达标停机后将窗口最小化到系统托盘。",
        keywords: "托盘 最小化 结束 tray minimize",
        paths: ["MinimizeToTrayOnDone"],
        render: (d, p) => (
          <Toggle
            label="结束后最小化到托盘"
            checked={d.MinimizeToTrayOnDone ?? false}
            onChange={(v) => p((c) => { c.MinimizeToTrayOnDone = v; })}
          />
        ),
      },
      // ---- 手柄 F11–F12 ----
      {
        id: "pad-backend",
        section: "手柄",
        title: "手柄后端",
        stack: true,
        desc: "进程内代理：不创建设备、不占 XInput 槽位，按键只出现在目标游戏进程里，前台其他应用收不到；需要把 xinput1_3.dll 放到游戏 Binaries\\Win64（下方按钮可直接投放）。ViGEmBus 托管：传统方式，会占用玩家 1，真实手柄需要让位。切换后下次开始挂机生效。",
        keywords: "手柄 后端 代理 vigem xinput pad",
        paths: ["Pad.Backend"],
        render: (d, p) => (
          <span className="flex w-full min-w-0 max-w-[56rem] flex-col items-start gap-2">
            <Select
              value={d.Pad?.Backend ?? 1}
              ariaLabel="手柄后端"
              options={[
                { value: 1, label: "进程内代理（不占设备）" },
                { value: 0, label: "ViGEmBus 接管" },
              ]}
              onChange={(v) =>
                p((c) => {
                  c.Pad = { ...(c.Pad ?? {}), Backend: Number(v) };
                })
              }
            />
            {padStatus ? (
              <span
                className="surface-stat text-sec w-full rounded-lg px-3 py-2 text-left text-xs leading-5 [overflow-wrap:anywhere]"
              >
                <span className="block">
                  当前后端：{padStatus.backend_display}（切换后下次开始挂机生效）
                </span>
                <span className="block">程序目录代理：{padStatus.program_proxy}</span>
                {padStatus.game_running ? (
                  <span className="block">
                    游戏正在运行：投放/替换代理后需要重启游戏才会加载新的 xinput1_3.dll
                  </span>
                ) : null}
                <span className="block">
                  游戏：
                  {padStatus.game_dir
                    ? padStatus.proxy_installed
                      ? `已投放 — ${padStatus.game_dir}`
                      : `未投放 — ${padStatus.game_dir}`
                    : "未定位到游戏目录"}
                </span>
              </span>
            ) : (
              <span
                className="max-w-full break-words text-left text-xs"
                style={{ color: "var(--text-secondary)" }}
              >
                正在读取手柄后端状态…
              </span>
            )}
            <span className="flex w-full min-w-0 flex-wrap items-center gap-2">
              <TextInput
                value={gameDir}
                onChange={setGameDir}
                ariaLabel="游戏目录（手动输入）"
                placeholder="游戏目录（留空自动定位，如 …\Binaries\Win64）"
                widthClass="w-72 min-w-0 max-w-full"
              />
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => {
                  setPadBusy("browse");
                  setPadMsg(null);
                  void pickDir()
                    .then((r) => {
                      setGameDir(r.path);
                      setPadMsg(`已选目录：${r.path}`);
                    })
                    .catch((err) => setPadMsg(friendlyInvokeError(err)))
                    .finally(() => setPadBusy(null));
                }}
              >
                {padBusy === "browse" ? "选择中…" : "浏览…"}
              </GhostButton>
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => void onProxyInstall()}
              >
                {padBusy === "install" ? "投放中…" : "投放代理"}
              </GhostButton>
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => void onProxyRemove()}
              >
                {padBusy === "remove" ? "撤回中…" : "撤回代理"}
              </GhostButton>
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => {
                  setPadBusy("status");
                  void loadPadStatus().finally(() => setPadBusy(null));
                }}
              >
                重新检测
              </GhostButton>
            </span>
            {padMsg ? (
              <span
                className="max-w-full break-words text-left text-xs"
                style={{ color: "var(--text-secondary)" }}
              >
                {padMsg}
              </span>
            ) : null}
            <span className="text-sec max-w-full text-left text-xs leading-5">
              <span className="block font-medium">投放代理失败或手柄没反应？</span>
              <span className="block">
                如果提示找不到目录或无法写入，先检查游戏目录和写入权限。
              </span>
              <span className="block">
                如果已投放但游戏没反应，可在 Steam 库右键 eFootball，打开「属性 → 控制器」，
                选「禁用 Steam 输入」，然后重启游戏再试。只改 eFootball，不用关闭全局 Steam 输入。
              </span>
            </span>
          </span>
        ),
      },
      {
        id: "pad-takeover",
        section: "手柄",
        title: "手柄接管",
        desc: "虚拟手柄为 Xbox 360 形态，必须占用玩家 1：开始挂机时自动禁用真实手柄，停止挂机自动恢复；中途崩溃下次启动也会恢复。挂机运行中请勿同时玩其他手柄游戏——玩之前请先停止挂机，真实手柄立即恢复可用。",
        warn: "首次启用需要管理员授权一次",
        keywords: "手柄 接管 真实手柄 禁用 hide pad takeover",
        paths: ["HidHide.HidePhysicalGamepad"],
        render: (d, p) => (
          <Toggle
            label="挂机时禁止真实手柄输入"
            checked={d.HidHide?.HidePhysicalGamepad ?? true}
            onChange={(v) =>
              p((c) => {
                c.HidHide = { ...(c.HidHide ?? {}), HidePhysicalGamepad: v };
              })
            }
          />
        ),
      },
      // ---- 热键 F7 ----
      {
        id: "hotkey-enabled",
        section: "热键",
        title: "启用全局热键",
        badge: "保存后生效",
        desc: "主热键：第一次按暂停，暂停中再按彻底停止。",
        keywords: "热键 全局 暂停 停止 hotkey ctrl t",
        paths: ["Hotkey.Enabled"],
        render: (d, p) => (
          <Toggle
            label="启用全局热键"
            checked={d.Hotkey?.Enabled ?? true}
            onChange={(v) =>
              p((c) => {
                c.Hotkey = { ...(c.Hotkey ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "hotkey-main",
        section: "热键",
        title: "主热键",
        badge: "保存后生效",
        stack: true,
        desc: "输入键名并勾选修饰键，或用「点击记录」录入键盘和鼠标。挂机时按一次暂停，暂停时再按停止。",
        keywords: "热键 主热键 按键 ctrl shift alt win 录制 鼠标",
        paths: ["Hotkey.VirtualKey", "Hotkey.IsMouse", "Hotkey.Modifiers"],
        render: (d, p) => {
          const mods = d.Hotkey?.Modifiers ?? 2;
          const vk = d.Hotkey?.VirtualKey ?? 0x54;
          const isMouse = d.Hotkey?.IsMouse ?? false;
          const toggleMod = (bit: number) =>
            p((c) => {
              const cur = c.Hotkey?.Modifiers ?? 2;
              c.Hotkey = { ...(c.Hotkey ?? {}), Modifiers: cur ^ bit };
            });
          return (
            <span className="flex flex-wrap items-center gap-2">
              <input
                value={hotkeyText}
                aria-label="主热键键名"
                onChange={(e) => {
                  const text = e.target.value;
                  setHotkeyText(text);
                  const parsed = parseKeyText(text);
                  if (parsed !== null) {
                    setHotkeyInvalid(false);
                    p((c) => {
                      c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: parsed, IsMouse: false };
                    });
                  } else {
                    setHotkeyInvalid(text.trim().length > 0);
                  }
                }}
                className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
                style={{
                  background: "var(--side-left)",
                  color: "var(--text-primary)",
                  border: hotkeyInvalid
                    ? "1px solid var(--danger)"
                    : "1px solid var(--border)",
                }}
              />
              {hotkeyInvalid ? (
                <span className="text-xs" style={{ color: "var(--danger)" }}>
                  无法识别该键名（示例：T / F9 / Space）
                </span>
              ) : null}
              {(
                [
                  ["Ctrl", 2],
                  ["Shift", 4],
                  ["Alt", 1],
                  ["Win", 8],
                ] as const
              ).map(([label, bit]) => (
                <label
                  key={label}
                  className="flex cursor-pointer items-center gap-1 text-sm"
                >
                  <Checkbox
                    checked={(mods & bit) !== 0}
                    onChange={() => toggleMod(bit)}
                    label={label}
                  />
                  {label}
                </label>
              ))}
              <span data-capture-ui>
                <GhostButton
                  onClick={() => {
                    setCaptureMsg(null);
                    setCapturing((c) => !c);
                  }}
                >
                  {capturing ? "录制中…点此取消" : "点击记录"}
                </GhostButton>
              </span>
              <span
                className="text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {capturing
                  ? "请按一次键或点一次鼠标键（Esc 取消）…"
                  : specDisplay(vk, mods, isMouse)}
              </span>
              {captureMsg ? (
                <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  {captureMsg}
                </span>
              ) : null}
            </span>
          );
        },
      },
      {
        id: "hotkey-resume",
        section: "热键",
        title: "继续挂机热键",
        badge: "保存后生效",
        desc: "暂停时按下可继续挂机。留空关闭，需与主热键使用不同组合。",
        keywords: "热键 恢复 继续",
        paths: ["Hotkey.ResumeVirtualKey", "Hotkey.ResumeModifiers", "Hotkey.ResumeIsMouse"],
        render: (d, patch) => {
          const vk = d.Hotkey?.ResumeVirtualKey ?? 0;
          const mods = d.Hotkey?.ResumeModifiers ?? 6;
          return (
            <span className="flex flex-wrap items-center gap-2">
              <input
                key={vk}
                defaultValue={vk ? keyName(vk) : ""}
                placeholder="未设置"
                className="surface-stat w-24 rounded-lg px-2 py-1.5"
                aria-label="继续挂机热键键名"
                onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
                onBlur={(e) => {
                  const text = e.currentTarget.value.trim();
                  if (text === (vk ? keyName(vk) : "")) return;
                  const key = text ? parseKeyText(text) : 0;
                  if (key === null) {
                    e.currentTarget.value = vk ? keyName(vk) : "";
                    setSaveMsg("无法识别继续热键，请输入 T、F9 或 Space 等键名");
                    return;
                  }
                  patch((c) => {
                    c.Hotkey = { ...c.Hotkey, ResumeVirtualKey: key, ResumeIsMouse: false };
                  });
                }}
              />
              {([["Ctrl", 2], ["Shift", 4], ["Alt", 1], ["Win", 8]] as const).map(([label, bit]) => (
                <label key={label} className="flex items-center gap-1">
                  <Checkbox checked={(mods & bit) !== 0} label={`继续热键 ${label}`} onChange={() => patch((c) => {
                    c.Hotkey = { ...c.Hotkey, ResumeModifiers: (c.Hotkey?.ResumeModifiers ?? 6) ^ bit };
                  })} />
                  {label}
                </label>
              ))}
            </span>
          );
        },
      },
      // ---- 通知 F13 ----
      {
        id: "notify",
        section: "通知与远程监控",
        title: "Webhook 通知",
        stack: true,
        desc: "把选中的挂机事件推送到聊天工具。地址留空就不发送 Webhook；改动在下次开始挂机时生效。",
        keywords: "通知 webhook 推送 远程 监控 notify Server酱 PushPlus 企微 飞书 钉钉 GET POST JSON 系统通知 每日上限",
        paths: [
          "Notify.WebhookUrl", "Notify.InstanceName", "Notify.OnStop", "Notify.OnError",
          "Notify.OnMatchDone", "Notify.OnMaxLevel", "Notify.OnWarnLog",
          "Notify.OnRunningSummary", "Notify.SummaryIntervalMinutes",
          "Notify.DailySendLimit", "Notify.MergeMinutes", "Notify.SystemNotifications",
        ],
        render: (d, p) => {
          const n = d.Notify ?? {};
          const sw = (
            key: "OnStop" | "OnError" | "OnMatchDone" | "OnMaxLevel" | "OnWarnLog" | "OnRunningSummary",
            label: string,
          ) => (
            <label className="flex cursor-pointer items-center gap-1.5 text-sm">
              <Checkbox
                checked={(n[key] as boolean | undefined) ?? false}
                onChange={(v) =>
                  p((c) => {
                    c.Notify = { ...(c.Notify ?? {}), [key]: v };
                  })
                }
                label={label}
              />
              {label}
            </label>
          );
          return (
            <div className="flex w-full min-w-0 max-w-[680px] flex-col items-start gap-3">
              <span className="flex flex-wrap items-end gap-2">
                <label
                  className="flex flex-col gap-1 text-xs"
                  style={{ color: "var(--text-muted)" }}
                >
                  Webhook URL
                  <TextInput
                    value={n.WebhookUrl ?? ""}
                    ariaLabel="Webhook URL"
                    placeholder="Webhook URL（留空不发送）"
                    widthClass="w-72 max-w-full"
                    onChange={(v) =>
                      p((c) => {
                        c.Notify = { ...(c.Notify ?? {}), WebhookUrl: v };
                      })
                    }
                  />
                </label>
                <label
                  className="flex flex-col gap-1 text-xs"
                  style={{ color: "var(--text-muted)" }}
                >
                  实例名
                  <TextInput
                    value={n.InstanceName ?? ""}
                    ariaLabel="实例名"
                    placeholder="用于区分多个实例"
                    widthClass="w-44 max-w-full"
                    onChange={(v) =>
                      p((c) => {
                        c.Notify = { ...(c.Notify ?? {}), InstanceName: v };
                      })
                    }
                  />
                </label>
              </span>
              <div className="space-y-2">
                <div className="text-xs font-medium">推送事件</div>
                <div className="flex flex-wrap gap-x-3 gap-y-2">
                  {sw("OnStop", "停止时推送")}
                  {sw("OnError", "异常时推送")}
                  {sw("OnMatchDone", "每场完成推送")}
                  {sw("OnMaxLevel", "满级检出推送")}
                  {sw("OnWarnLog", "警告日志推送")}
                  {sw("OnRunningSummary", "运行摘要推送")}
                </div>
                <label className="flex cursor-pointer items-center gap-1.5 text-sm">
                  <Checkbox
                    checked={n.SystemNotifications ?? true}
                    onChange={(v) =>
                      p((c) => {
                        c.Notify = { ...(c.Notify ?? {}), SystemNotifications: v };
                      })
                    }
                    label="系统通知"
                  />
                  系统通知
                  <span className="text-xs" style={{ color: "var(--text-muted)" }}>不填 Webhook 也能提醒</span>
                </label>
              </div>
              <span className="flex flex-wrap items-center gap-2 text-sm" style={{ color: "var(--text-secondary)" }}>
                合并
                <NumberField
                  value={n.MergeMinutes ?? 5}
                  ariaLabel="同类事件合并分钟"
                  min={0}
                  max={60}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), MergeMinutes: v };
                    })
                  }
                />
                每日上限
                <NumberField
                  value={n.DailySendLimit ?? 50}
                  ariaLabel="每日推送上限条数"
                  min={0}
                  max={1000}
                  suffix="条"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), DailySendLimit: v };
                    })
                  }
                />
                摘要间隔
                <NumberField
                  value={n.SummaryIntervalMinutes ?? 60}
                  ariaLabel="运行摘要间隔分钟"
                  min={1}
                  max={1440}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), SummaryIntervalMinutes: v };
                    })
                  }
                />
              </span>
              <span className="flex flex-wrap items-center gap-2">
                <GhostButton
                  disabled={notifyBusy}
                  onClick={() => void onNotifyTest(d)}
                >
                  {notifyBusy ? "发送中…" : "测试发送"}
                </GhostButton>
                <GhostButton
                  disabled={notifyBusy}
                  onClick={() => void onSystemNotifyTest(d)}
                >
                  {notifyBusy ? "发送中…" : "测试系统通知"}
                </GhostButton>
              </span>
              {notifyMsg ? (
                  <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
                    {notifyMsg}
                  </span>
                ) : (
                  <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-muted)" }}>
                    Webhook 按当前输入测试，不会保存设置。系统通知按已保存的配置测试。
                  </span>
                )}
              <details className="w-full rounded-lg border border-[var(--border)] px-3 py-2 text-xs leading-5"
                style={{ color: "var(--text-secondary)" }}>
                <summary className="cursor-pointer font-medium">支持的平台与发送规则</summary>
                <ul className="mt-2 list-disc space-y-1 pl-4">
                  <li>Server酱、PushPlus：可用 GET 占位符，例如 <code>{"{msg}"}</code> 或 <code>{"{title}/{body}/{instance}"}</code>。</li>
                  <li>飞书、钉钉：没有占位符时默认发送 POST JSON。企业微信机器人地址会自动使用企微格式。</li>
                  <li>免费通道可能限制发送次数，可用「合并」和「每日上限」控制频率。</li>
                  <li>系统通知使用系统原生提醒，包含开始、停止、异常、完赛和满级；开始提醒每次运行只发一次。</li>
                </ul>
              </details>
            </div>
          );
        },
      },
      // ---- 局域网监控 F14（第四波；服务由后端 lan_server.rs 提供） ----
      {
        id: "lan",
        section: "通知与远程监控",
        title: "局域网监控",
        stack: true,
        desc: "手机和电脑连同一网络，即可查看运行状态、对局和日志。开启并保存后，下次挂机会自动启动监控。",
        keywords: "局域网 LAN 监控 手机 远程 monitor",
        paths: ["Monitor.Enabled", "Monitor.Port", "Monitor.Token"],
        render: (d, p) => (
          <LanPanel
            monitor={d.Monitor}
            onPatch={(fn) =>
              p((c) => {
                c.Monitor = fn({ ...(c.Monitor ?? {}) });
              })
            }
            onSaveBeforeStart={() => saveIfDirtyRef.current()}
          />
        ),
      },
      // ---- 日志与预览 F15 ----
      {
        id: "file-log",
        section: "日志",
        title: "文件日志",
        desc: "把运行日志写入 data/logs 文件。",
        keywords: "日志 文件 log",
        paths: ["FileLogEnabled"],
        render: (d, p) => (
          <Toggle
            label="文件日志"
            checked={d.FileLogEnabled ?? true}
            onChange={(v) => p((c) => { c.FileLogEnabled = v; })}
          />
        ),
      },
      {
        id: "log-retention",
        section: "日志",
        title: "日志保留",
        desc: "超出后自动删除最早的日志文件；文件日志级别低于所选级别的不写入文件。",
        keywords: "日志 保留 天数 文件数 log",
        paths: ["MaxLogFiles", "LogRetentionDays"],
        render: (d, p) => (
          <span className="flex flex-wrap items-center gap-2">
            <NumberField
              value={d.MaxLogFiles ?? 10}
              ariaLabel="最大日志文件数"
              min={1}
              max={100}
              suffix="个文件"
              onChange={(v) => p((c) => { c.MaxLogFiles = v; })}
            />
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              超过
            </span>
            <NumberField
              value={d.LogRetentionDays ?? 7}
              ariaLabel="日志保留天数"
              min={1}
              max={365}
              suffix="天"
              onChange={(v) => p((c) => { c.LogRetentionDays = v; })}
            />
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              自动清理
            </span>
          </span>
        ),
      },
      {
        id: "file-log-level",
        section: "日志",
        title: "文件日志级别",
        desc: "低于该级别的日志只留在界面，不写文件。Debug 最详细，排查问题用。",
        keywords: "日志 级别 debug info warn error level",
        paths: ["FileLogLevel"],
        render: (d, p) => (
          <span className="flex flex-wrap items-center gap-2">
            <Select
              value={d.FileLogLevel ?? "Debug"}
              ariaLabel="文件日志级别"
              options={["Debug", "Info", "Warn", "Error"].map((l) => ({
                value: l,
                label: l,
              }))}
              onChange={(v) => p((c) => { c.FileLogLevel = v; })}
            />
            <GhostButton
              disabled={logFolderBusy}
              onClick={() => void onOpenLogFolder()}
            >
              {logFolderBusy ? "打开中…" : "打开日志文件夹"}
            </GhostButton>
            {logFolderMsg ? (
              <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
                {logFolderMsg}
              </span>
            ) : null}
          </span>
        ),
      },
      {
        id: "preview-interval",
        section: "画面与性能",
        title: "预览刷新间隔",
        desc: "右侧实时画面的刷新间隔，50ms ≈ 20fps。",
        keywords: "预览 刷新 间隔 画面 preview",
        paths: ["PreviewIntervalMs"],
        render: (d, p) => (
          <NumberField
            value={d.PreviewIntervalMs ?? 50}
            ariaLabel="预览刷新间隔（毫秒）"
            min={16}
            max={1000}
            suffix="ms"
            onChange={(v) =>
              p((c) => { c.PreviewIntervalMs = v; })
            }
          />
        ),
      },
      {
        id: "show-runtime-log",
        section: "日志",
        title: "显示运行日志",
        desc: "界面上显示实时运行日志。",
        keywords: "日志 显示 运行 runtime",
        paths: ["ShowRuntimeLog"],
        render: (d, p) => (
          <Toggle
            label="显示运行日志"
            checked={d.ShowRuntimeLog ?? true}
            onChange={(v) => p((c) => { c.ShowRuntimeLog = v; })}
          />
        ),
      },
      // ---- 影子模式 F16 ----
      {
        id: "dry-run",
        section: "影子模式",
        title: "影子模式（干跑验证）",
        desc: (
          <span className="block space-y-1">
            <span className="block">识别和判断照常运行，只记录「本来会按什么」，不实际发送虚拟手柄按键。</span>
            <span className="block">保存后，下次开始挂机时生效。适合更新后先检查识别和动作。</span>
          </span>
        ),
        keywords: "影子 dry run 干跑 测试 虚拟手柄",
        paths: ["DryRun"],
        render: (d, p) => (
          <Toggle
            label="影子模式"
            checked={d.DryRun ?? false}
            onChange={(v) => p((c) => { c.DryRun = v; })}
          />
        ),
      },
      // ---- 开发者 F17–F18 ----
      {
        id: "frame-dump",
        section: "开发者",
        title: "智能素材与路径采样",
        stack: true,
        desc: (
          <span className="block space-y-1">
            <span className="block"><strong>保存内容：</strong>无损 PNG 和 YOLO/OCR 标注，按日期放到 <code>data\samples</code>。</span>
            <span className="block"><strong>自动整理：</strong>过滤黑屏过渡、静止重复帧和误标为返回的「跳过」。未知页面归类后生成识别提示和路径图。</span>
            <span className="block"><strong>手动采样：</strong>由你操作手柄或键盘，只记录目标画面和跳转路径，不接管手柄，也不自动点击。</span>
          </span>
        ),
        keywords: "采样 素材 帧 收集 frame dump 开发者 YOLO OCR PNG 路径 黑屏",
        paths: ["FrameDump.Enabled", "FrameDump.IntervalMs", "Learning.CollectSuspicious", "Learning.ThrottleSeconds", "Learning.DiagnosticReplay"],
        render: (d, p) => (
          <span className="flex w-full min-w-0 max-w-[56rem] flex-col items-start gap-2">
            <span className="flex w-full min-w-0 flex-wrap items-center gap-x-3 gap-y-2">
              <label className="flex cursor-pointer items-center gap-1.5 text-sm">
                <Checkbox
                  checked={d.FrameDump?.Enabled ?? false}
                  onChange={(v) =>
                    p((c) => {
                      c.FrameDump = { ...(c.FrameDump ?? {}), Enabled: v };
                    })
                  }
                  label="自动存帧"
                />
                自动存帧
              </label>
              <NumberField
                value={d.FrameDump?.IntervalMs ?? 10000}
                ariaLabel="存帧间隔毫秒"
                min={2000}
                max={600000}
                suffix="ms"
                onChange={(v) =>
                  p((c) => {
                    c.FrameDump = { ...(c.FrameDump ?? {}), IntervalMs: v };
                  })
                }
              />
              <label className="flex cursor-pointer items-center gap-1.5 text-sm">
                <Checkbox
                  checked={d.Learning?.CollectSuspicious ?? false}
                  onChange={(v) =>
                    p((c) => {
                      c.Learning = { ...(c.Learning ?? {}), CollectSuspicious: v };
                    })
                  }
                  label="收集可疑帧（可随时热生效）"
                />
                收集可疑帧（可随时热生效）
              </label>
              <label className="flex cursor-pointer items-center gap-1.5 text-sm" title="在内存中保留最近几帧，发生异常时保存到诊断转储目录">
                <Checkbox
                  checked={d.Learning?.DiagnosticReplay ?? false}
                  onChange={(v) => p((c) => { c.Learning = { ...c.Learning, DiagnosticReplay: v }; })}
                  label="多帧故障回放"
                />
                多帧故障回放
              </label>
              <span className="flex items-center gap-1 text-sm">
                <span style={{ color: "var(--text-muted)" }}>同类节流</span>
                <NumberField
                  value={d.Learning?.ThrottleSeconds ?? 60}
                  ariaLabel="转储节流秒数"
                  min={0}
                  max={3600}
                  suffix="秒节流"
                  onChange={(v) =>
                    p((c) => {
                      c.Learning = { ...(c.Learning ?? {}), ThrottleSeconds: v };
                    })
                  }
                />
              </span>
            </span>
            <span className="flex w-full min-w-0 flex-wrap items-center gap-2">
              <GhostButton
                disabled={samplingBusy}
                onClick={() => void onOpenSamplingDir()}
              >
                {samplingBusy ? "打开中…" : "打开采样目录"}
              </GhostButton>
              <GhostButton
                disabled={manualSampleBusy}
                onClick={() => {
                  setManualSampleBusy(true);
                  void manualSampleStart()
                    .then((r) => setSamplingMsg(r.message || "手动采样已开始"))
                    .catch((err) => setSamplingMsg(friendlyInvokeError(err)))
                    .finally(() => setManualSampleBusy(false));
                }}
              >
                {manualSampleBusy ? "开始中…" : "开始手动采样"}
              </GhostButton>
              <GhostButton
                disabled={manualSampleBusy}
                onClick={() => {
                  setManualSampleBusy(true);
                  void manualSampleStop()
                    .then((r) => setSamplingMsg(r.message || "手动采样已停止"))
                    .catch((err) => setSamplingMsg(friendlyInvokeError(err)))
                    .finally(() => setManualSampleBusy(false));
                }}
              >
                停止手动采样
              </GhostButton>
              {samplingMsg ? (
                <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
                  {samplingMsg}
                </span>
              ) : null}
            </span>
          </span>
        ),
      },
      {
        id: "teaching",
        section: "开发者",
        title: "自学习",
        stack: true,
        desc: (
          <span className="block space-y-1">
            <span className="block"><strong>录制：</strong>仅游戏在前台时记录支持的实体手柄按键（含 RT）。</span>
            <span className="block"><strong>保存：</strong>在 <code>data\traces</code> 保存识别文字、检测数量和按键，不保存截图、不上传。</span>
            <span className="block"><strong>复现：</strong>画面不匹配就停手；达到下方设定的连续失配次数后，交回正常挂机。</span>
          </span>
        ),
        keywords: "自学习 轨迹 录制 复现 teaching 开发者 手柄 失配",
        paths: [
          "Learning.TeachingEnabled",
          "Learning.TeachingMode",
          "Learning.TeachingTraceName",
          "Learning.TeachingSimilarity",
          "Learning.TeachingMaxMisses",
        ],
        render: (d, p) => (
          <span className="flex w-full min-w-0 max-w-[56rem] flex-wrap items-center gap-x-3 gap-y-2">
            <Toggle
              label="自学习"
              checked={d.Learning?.TeachingEnabled ?? false}
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingEnabled: v };
                })
              }
            />
            <Select
              value={d.Learning?.TeachingMode ?? "Off"}
              ariaLabel="自学习模式"
              options={[
                { value: "Off", label: "关闭" },
                { value: "Record", label: "录制（Record）" },
                { value: "ReplaySequential", label: "顺序复现（Sequential）" },
                { value: "ReplayRuleBook", label: "规则库复现（RuleBook）" },
              ]}
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingMode: v };
                })
              }
            />
            <span className="flex items-center gap-1 text-sm">
              <span style={{ color: "var(--text-muted)" }}>轨迹名</span>
              <TextInput
                value={d.Learning?.TeachingTraceName ?? "demo"}
                ariaLabel="轨迹名"
                placeholder="轨迹名"
                widthClass="w-32"
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), TeachingTraceName: v };
                  })
                }
              />
            </span>
            {/* 复现时的两道门：画面相似度低于阈值就停手；连续不匹配
                `TeachingMaxMisses` 次自动交回正常挂机。默认 0.82 / 3 与
                C# 一致，之前这两项只能改配置文件。 */}
            <span className="flex items-center gap-1 text-sm">
              <span style={{ color: "var(--text-muted)" }}>相似度</span>
              <DecimalField
                value={d.Learning?.TeachingSimilarity ?? 0.82}
                ariaLabel="画面相似度阈值"
                min={0.5}
                max={1}
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), TeachingSimilarity: v };
                  })
                }
              />
            </span>
            <span className="flex items-center gap-1 text-sm">
              <span style={{ color: "var(--text-muted)" }}>连续失配</span>
              <NumberField
                value={d.Learning?.TeachingMaxMisses ?? 3}
                ariaLabel="连续失配次数上限"
                min={1}
                max={20}
                suffix="次后交回"
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), TeachingMaxMisses: v };
                  })
                }
              />
            </span>
          </span>
        ),
      },
      // ---- 更新（已有） ----
      {
        id: "update-startup",
        section: "更新",
        title: "启动时自动检查更新",
        desc: "启动时自动检查新版本。",
        keywords: "更新 检查 启动 update",
        paths: ["Update.CheckOnStartup"],
        render: (d, p) => (
          <Toggle
            label="启动时自动检查更新"
            checked={d.Update?.CheckOnStartup ?? true}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), CheckOnStartup: v };
              })
            }
          />
        ),
      },
      {
        id: "update-prerelease",
        section: "更新",
        title: "包含测试版（pre-release）",
        desc: "检查更新时使用 pre-release tag。",
        keywords: "更新 预发布 prerelease beta",
        paths: ["Update.IncludePrerelease"],
        render: (d, p) => (
          <Toggle
            label="包含测试版（pre-release）"
            checked={d.Update?.IncludePrerelease ?? false}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), IncludePrerelease: v };
              })
            }
          />
        ),
      },
      {
        id: "update-auto",
        section: "更新",
        title: "发现更新后自动下载安装",
        desc: "发现新版本后自动下载并安装，无需手动点更新。",
        keywords: "更新 自动 下载 安装 auto",
        paths: ["Update.AutoDownloadInstall"],
        render: (d, p) => (
          <Toggle
            label="发现更新后自动下载安装"
            checked={d.Update?.AutoDownloadInstall ?? false}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), AutoDownloadInstall: v };
              })
            }
          />
        ),
      },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [
      hotkeyText, hotkeyInvalid, capturing, captureMsg,
      padStatus, padMsg, padBusy, gameDir,
      notifyMsg, notifyBusy, samplingMsg, samplingBusy, manualSampleBusy,
      logFolderMsg, logFolderBusy,
    ],
  );

  // 页面动效（无障碍项）：主题已由顶栏齿轮面板独占，这里不再重复一份主题选择器。
  const appearanceRows: RowDef[] = useMemo(
    () => [
      {
        id: "motion",
        section: "画面与性能",
        title: "页面动效",
        desc: "三档可选：跟随系统 / 强制开启 / 强制关闭。",
        keywords: "减弱动态 动画 动效 motion 动画开关",
        render: () => <MotionGate />,
      },
    ],
    [],
  );

  // F1：外观行排在最后——画面与性能页签的顺序是
  // 捕获 → OCR 模型档位 → 识别频率 → 性能档 → 预览间隔 → 页面动效。
  const allRows = useMemo(
    () => [...rows, ...appearanceRows],
    [appearanceRows, rows],
  );

  const tokens = useMemo(
    () =>
      debouncedQuery
        .split(/\s+/)
        .map((t) => t.toLowerCase())
        .filter(Boolean),
    [debouncedQuery],
  );

  const dirtyCount = useMemo(
    () => (draft && snapshot ? allRows.filter((r) => isDirty(r)).length : 0),
    [allRows, draft, snapshot, isDirty],
  );

  const searching = tokens.length > 0;

  const visibleRows = useMemo(() => {
    let list = allRows;
    // B2：搜索命中时忽略页签过滤（onlySections / onlyRowIds /
    // excludeRowIds / sectionOnly），搜全量行；否则按页签过滤。
    if (!searching) {
      if (onlySections && onlySections.length > 0)
        list = list.filter((r) => onlySections.includes(r.section));
      if (onlyRowIds && onlyRowIds.length > 0)
        list = list.filter((r) => onlyRowIds.includes(r.id));
      if (excludeRowIds && excludeRowIds.length > 0)
        list = list.filter((r) => !excludeRowIds.includes(r.id));
      if (sectionOnly) list = list.filter((r) => r.section === sectionOnly);
    }
    if (draft) list = list.filter((r) => !r.show || r.show(draft));
    if (showDirtyOnly) list = list.filter((r) => isDirty(r));
    if (!searching) return list;
    return list.filter((r) => {
      const descText =
        r.descText ?? (typeof r.desc === "string" ? r.desc : "");
      const hay = `${r.section} ${r.title} ${descText} ${r.keywords}`.toLowerCase();
      return tokens.every((t) => hay.includes(t));
    });
  }, [allRows, tokens, searching, showDirtyOnly, sectionOnly, draft, isDirty, onlySections, onlyRowIds, excludeRowIds]);

  const sections = useMemo(() => {
    const order: string[] = [];
    const map = new Map<string, RowDef[]>();
    for (const r of visibleRows) {
      if (!map.has(r.section)) {
        map.set(r.section, []);
        order.push(r.section);
      }
      map.get(r.section)?.push(r);
    }
    return order.map((s) => ({ name: s, rows: map.get(s) ?? [] }));
  }, [visibleRows]);

  return (
    <PageContainer>
      <SettingsApplyStatus />
      {/* B1：原版是子页签下的通栏搜索行，无“设置”卡片头、无说明文字；
          搜索框通栏 + “仅看已修改”同行右；保存按钮保留在下方行
          （自动保存是 Gap-B 的 T1/T2，不在本任务范围）。 */}
      {!hideSearch && (
        <div className="flex items-center gap-3">
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索设置，例如：热键 OCR 更新…"
            aria-label="搜索设置"
            className="h-8 min-w-0 flex-1 rounded-lg px-3 py-1 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          />
          <label className="flex shrink-0 cursor-pointer items-center gap-2 text-sm">
            <Toggle
              label="仅显示改动"
              checked={showDirtyOnly}
              onChange={setShowDirtyOnly}
            />
            仅看已修改
            {dirtyCount > 0 ? (
              <span style={{ color: "var(--text-secondary)" }}>
                （{dirtyCount} 项）
              </span>
            ) : null}
          </label>
        </div>
      )}
      {/* 原版没有「保存设置」按钮（即时保存）：这里只留失败提示与
          「仅看某分组」的返回入口，不再占一整行。 */}
      {saveMsg || sectionOnly ? (
        <div className="flex flex-wrap items-center gap-3">
          {saveMsg ? (
            <span className="text-sm" style={{ color: "var(--danger)" }}>
              {saveMsg}
            </span>
          ) : null}
          {sectionOnly ? (
            <span className="flex items-center gap-2 text-sm">
              <span style={{ color: "var(--text-secondary)" }}>
                仅看「{sectionOnly}」分组
              </span>
              <GhostButton onClick={() => setSectionOnly(null)}>
                显示全部
              </GhostButton>
            </span>
          ) : null}
        </div>
      ) : null}
      {loadError && (
        <>
          <p className="text-sm" style={{ color: "var(--danger)" }}>
            {loadError}
          </p>
          <div>
            <GhostButton onClick={() => void load()}>重试</GhostButton>
          </div>
        </>
      )}
      {!draft && !loadError && <Muted>正在读取配置…</Muted>}

      {draft &&
        (visibleRows.length === 0 ? (
          <Card>
            <Muted>
              {showDirtyOnly
                ? "没有改动项（与加载时的配置一致）。"
                : `没有匹配「${debouncedQuery || sectionOnly}」的设置。`}
            </Muted>
          </Card>
        ) : (
          sections.map((sec) => {
            // 搜索模式下不用 cardMeta（卡片来自多个页签，标题用原分组名）。
            const meta = searching ? undefined : cardMeta?.[sec.name];
            const title = meta?.title ?? sec.name;
            // B2：搜索命中行的所属页签（去重），卡片头给“前往「X」”跳转。
            const jumpTabs = searching
              ? Array.from(
                  new Set(
                    sec.rows
                      .map((r) => ROW_TAB[r.id])
                      .filter((t): t is SettingsTabId => t !== undefined),
                  ),
                )
              : [];
            return (
              <Card key={sec.name}>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <SectionTitle>{title}</SectionTitle>
                  {jumpTabs.length > 0 && onJumpToTab ? (
                    <span className="flex flex-wrap items-center gap-2">
                      {jumpTabs.map((t) => (
                        <GhostButton
                          key={t}
                          small
                          onClick={() => {
                            onJumpToTab(t);
                            setQuery("");
                          }}
                        >
                          前往「{TAB_NAMES[t]}」
                        </GhostButton>
                      ))}
                    </span>
                  ) : null}
                </div>
                {meta?.sub ? (
                  <Muted>{meta.sub}</Muted>
                ) : null}
                {meta?.intro ? (
                  <div
                    className="mt-1 text-xs leading-5"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {meta.intro}
                  </div>
                ) : null}
                <div className={sec.name === "影子模式" ? "max-w-[56rem]" : undefined}>
                  {sec.rows.map((r) =>
                    r.id === "motion" ? (
                      <div
                        key={r.id}
                        className="border-b py-3 last:border-b-0"
                        style={{ borderColor: "var(--border)" }}
                      >
                        {r.render(draft, patch)}
                      </div>
                    ) : (
                      <SettingRow key={r.id} title={r.title} desc={r.desc} badge={r.badge} warn={r.warn} stack={r.stack}>
                        {r.render(draft, patch)}
                        {isDirty(r) ? (
                          <GhostButton
                            onClick={() => resetRow(r)}
                            title="恢复为默认值"
                          >
                            恢复默认
                          </GhostButton>
                        ) : null}
                      </SettingRow>
                    ),
                  )}
                </div>
              </Card>
            );
          })
        ))}

    </PageContainer>
  );
}
