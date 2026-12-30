import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { startVisibilityInterval } from "../visibilityInterval";
import type { ReactNode } from "react";
import {
  clearTrainingSamples,
  friendlyInvokeError,
  getConfig,
  exportConfigFile,
  pickConfigImportFile,
  importConfigJson,
  listLogFiles,
  manualSampleStatus,
  notifyTest,
  openPath,
  openSamplingDir,
  padBackendStatus,
  proxyInstall,
  proxyRemove,
  changedConfigFields,
  patchConfig,
  systemNotifyTest,
} from "../api";
import type { AppConfig, ManualSampleStatus, PadBackendStatus } from "../api";
import { useTheme } from "../theme";
import { rememberTheme, THEME_NAME_TO_ID } from "../theme";
import { useMotion } from "../motion";
import {
  decideAutosaveSuccessToast,
  resolveSearchJump,
  scrollBehaviorForMotion,
} from "../settingsJumpAndSave";
import { SettingsApplyStatus } from "./settings/recognition";
import { useToast } from "../components/toast";
import { Card, GhostButton, Muted, PageContainer, SectionTitle, SettingRow, Toggle } from "../components/ui";
import { Modal } from "../components/Modal";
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
  setByPath,
  specDisplay,
} from "./settings/helpers";
import type { RowDef, SettingsTabId } from "./settings/helpers";
import { generalRows } from "./settings/general";
import { controllerRows } from "./settings/controller";
import { hotkeysRows, type CaptureNotice, type HotkeyTarget } from "./settings/hotkeys";
import { notificationsRows } from "./settings/notifications";
import { diagnosticsRows } from "./settings/diagnostics";
import { updatesRows } from "./settings/updates";
export type { SettingsTabId } from "./settings/helpers";

let cachedDraft: AppConfig | null = null;
let cachedSnapshot: AppConfig | null = null;
let saveSettled: Promise<void> = Promise.resolve();

export default function SettingsPage({
  focusSection,
  onlySections,
  onlyRowIds,
  excludeRowIds,
  cardMeta,
  hideSearch,
  focusRowId,
  onFocusRowHandled,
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
   * 分组标题及说明仅在当前页签生效。
   */
  cardMeta?: Record<string, { title?: string; sub?: string; intro?: ReactNode }> | null;
  /** J4：开发者/更新页不显示搜索行（保存行保留，页内编辑仍可保存）。 */
  hideSearch?: boolean;
  /** B2：全局搜索命中行的“前往「X」页签”跳转（由 ToolsPage 切页签并清空搜索）。 */
  onJumpToTab?: (tab: SettingsTabId, rowId?: string | null) => void;
  /** 单项命中跳转后需要定位并短暂高亮的设置行 id。 */
  focusRowId?: string | null;
  onFocusRowHandled?: () => void;
}) {
  const { theme, setTheme } = useTheme();
  const { mode: motionMode, setMode: setMotionMode } = useMotion();
  const { pushToast } = useToast();
  const [draft, setDraft] = useState<AppConfig | null>(null);
  // 自动保存会更新 snapshot；筛选使用本次打开设置时的配置。
  const [openedConfig, setOpenedConfig] = useState<AppConfig | null>(null);
  const [snapshot, setSnapshot] = useState<AppConfig | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [hotkeyText, setHotkeyText] = useState("T");
  const [hotkeyInvalid, setHotkeyInvalid] = useState(false);
  const [resumeHotkeyText, setResumeHotkeyText] = useState("");
  const [resumeHotkeyInvalid, setResumeHotkeyInvalid] = useState(false);
  const [showDirtyOnly, setShowDirtyOnly] = useState(false);
  const [sectionOnly, setSectionOnly] = useState<string | null>(null);
  const [highlightedRowId, setHighlightedRowId] = useState<string | null>(null);
  // F7 捕获式录制（主热键 / 继续挂机热键共用）
  const [captureTarget, setCaptureTarget] = useState<HotkeyTarget | null>(null);
  const [captureNotice, setCaptureNotice] = useState<CaptureNotice>(null);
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
  const [clearSamplesBusy, setClearSamplesBusy] = useState(false);
  const clearSamplesBusyRef = useRef(false);
  const [confirmClearSamples, setConfirmClearSamples] = useState(false);
  const [manualSampleBusy, setManualSampleBusy] = useState(false);
  const [snapBusy, setSnapBusy] = useState(false);
  const [manualSampleState, setManualSampleState] = useState<ManualSampleStatus | null>(null);
  // H9 打开日志文件夹
  const [logFolderMsg, setLogFolderMsg] = useState<string | null>(null);
  const [logFolderBusy, setLogFolderBusy] = useState(false);

  const [transferring, setTransferring] = useState(false);
  const load = useCallback(async (afterImport = false) => {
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
      setOpenedConfig(structuredClone(cfg));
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
      const vk = next.Hotkey?.VirtualKey;
      if (typeof vk === "number") setHotkeyText(keyName(vk));
      setHotkeyInvalid(false);
      const rvk = next.Hotkey?.ResumeVirtualKey;
      setResumeHotkeyText(typeof rvk === "number" && rvk !== 0 ? keyName(rvk) : "");
      setResumeHotkeyInvalid(false);
    } catch (err) {
      if (afterImport) setDraft(null);
      setLoadError((afterImport ? "配置已导入，但界面未能刷新。请重试读取。" : "") + friendlyInvokeError(err));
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

  const padRequest = useRef(0);
  const selectedPadBackend = (draft?.Pad?.Backend ?? 1) === 0 ? "Viiper" : "XInputProxy";
  const loadPadStatus = useCallback(async () => {
    const request = ++padRequest.current;
    try {
      const status = await padBackendStatus(selectedPadBackend);
      if (request === padRequest.current) setPadStatus(status);
    } catch (err) {
      if (request !== padRequest.current) return;
      setPadStatus(null);
      setPadMsg(friendlyInvokeError(err));
    }
  }, [selectedPadBackend]);
  const hasDraft = draft !== null;
  const searchActive = debouncedQuery.trim().length > 0;
  const showPadSettings = searchActive
    || ((!onlyRowIds || onlyRowIds.includes("pad-backend"))
      && !excludeRowIds?.includes("pad-backend")
      && (!onlySections || onlySections.includes("手柄")));
  useLayoutEffect(() => {
    if (!hasDraft || !showPadSettings) return;
    setPadStatus(null);
    setPadMsg(null);
    void loadPadStatus();
    return () => { ++padRequest.current; };
  }, [hasDraft, showPadSettings, loadPadStatus]);

  // Returning from Steam/game may mean the process was restarted. Refresh
  // only while this settings pane is visible, and bound unresolved retries.
  useEffect(() => {
    if (!hasDraft || !showPadSettings || selectedPadBackend !== "XInputProxy") return;
    const refresh = () => { void loadPadStatus(); };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [hasDraft, showPadSettings, selectedPadBackend, loadPadStatus]);
  const proxyPending = selectedPadBackend === "XInputProxy" && !!padStatus?.proxy_installed
    && !!padStatus.game_running && (padStatus.proxy_loaded !== true || !!padStatus.proxy_restart_required);
  useEffect(() => {
    if (!hasDraft || !showPadSettings || !proxyPending) return;
    let remaining = 6;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const retry = async () => {
      await loadPadStatus();
      if (!cancelled && --remaining > 0) timer = setTimeout(retry, 5000);
    };
    timer = setTimeout(retry, 5000);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [hasDraft, showPadSettings, proxyPending, loadPadStatus]);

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
  const lastSuccessToastAtRef = useRef<number | null>(null);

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
      const nextSnapshot = structuredClone(payload);
      snapshotRef.current = nextSnapshot;
      setSnapshot(nextSnapshot);
      setDraft((prev) => prev ? {
        ...prev,
        Appearance: { ...prev.Appearance, MotionMode: payload.Appearance?.MotionMode },
      } : prev);
      cachedDraft = null;
      cachedSnapshot = null;
      setSaveMsg(null);
      const toastDecision = decideAutosaveSuccessToast(
        savePendingRef.current,
        lastSuccessToastAtRef.current,
        Date.now(),
        Boolean(receipt?.pending),
      );
      lastSuccessToastAtRef.current = toastDecision.nextLastSuccessAt;
      if (toastDecision.emitSuccessToast) {
        pushToast({
          level: "success",
          title: "设置已保存",
          body: receipt?.pending ? receipt.message : undefined,
        });
      }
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

  // F7：捕获式录制监听（keydown / mousedown，支持鼠标键；Esc 取消；录制结果走 patch 自动保存）。
  useEffect(() => {
    if (!captureTarget) return;
    const applyRecorded = (vk: number, mods: number, isMouse: boolean) => {
      if (captureTarget === "main") {
        patch((c) => {
          c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: vk, IsMouse: isMouse, Modifiers: mods };
        });
        setHotkeyText(isMouse ? "" : keyName(vk));
        setHotkeyInvalid(false);
      } else {
        patch((c) => {
          c.Hotkey = {
            ...(c.Hotkey ?? {}),
            ResumeVirtualKey: vk,
            ResumeIsMouse: isMouse,
            ResumeModifiers: mods,
          };
        });
        setResumeHotkeyText(isMouse ? "" : keyName(vk));
        setResumeHotkeyInvalid(false);
      }
      setCaptureTarget(null);
      setCaptureNotice({ target: captureTarget, text: `已录制：${specDisplay(vk, mods, isMouse)}` });
    };
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.key === "Escape" && e.code === "Escape") {
        setCaptureTarget(null);
        setCaptureNotice({ target: captureTarget, text: "已取消录制" });
        return;
      }
      const vk = parseKeyCode(e.code);
      if (vk === null) {
        setCaptureNotice({
          target: captureTarget,
          text: `该按键无法录制（${e.code}），请换一个键或按 Esc 取消`,
        });
        return;
      }
      applyRecorded(vk, modifiersFromEvent(e), false);
    };
    const onMouse = (e: MouseEvent) => {
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-ui]")) return;
      e.preventDefault();
      const vk = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 4 : null;
      if (vk === null) {
        setCaptureNotice({
          target: captureTarget,
          text: "该鼠标键无法录制，请换一个键或按 Esc 取消",
        });
        return;
      }
      applyRecorded(vk, modifiersFromEvent(e), true);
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
  }, [captureTarget, patch]);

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

  const transfer = useMemo(() => {
    const flush = async () => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      if (!(await saveIfDirtyRef.current())) {
        throw new Error("当前设置未能保存，已取消操作。请检查设置后重试。");
      }
    };
    return {
      exportSettings: async () => {
        setTransferring(true);
        try {
          await flush();
          return await exportConfigFile();
        } finally {
          setTransferring(false);
        }
      },
      importSettings: async () => {
        setTransferring(true);
        try {
          const text = await pickConfigImportFile();
          if (text === null) return null;
          await flush();
          const pending = importConfigJson(text);
          // 切页后重新打开设置也要等本次导入完成，再读取配置。
          saveSettled = pending.then(() => {}, () => {});
          const result = await pending;
          if (!result.ok) throw new Error(result.message);
          cachedDraft = null;
          cachedSnapshot = null;
          await load(true);
          return result.message;
        } finally {
          setTransferring(false);
        }
      },
    };
  }, [load]);

  const isDirty = useCallback(
    (row: RowDef): boolean => {
      if (!draft || !openedConfig || !row.paths) return false;
      return row.paths.some(
        (p) =>
          JSON.stringify(getByPath(draft, p)) !==
          JSON.stringify(getByPath(openedConfig, p)),
      );
    },
    [draft, openedConfig],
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
      if (row.paths.includes("Hotkey.VirtualKey")) {
        const defVk = SCHEMA_DEFAULTS.Hotkey?.VirtualKey;
        if (typeof defVk === "number") {
          setHotkeyText(keyName(defVk));
          setHotkeyInvalid(false);
        }
      }
      if (row.paths.includes("Hotkey.ResumeVirtualKey")) {
        const defRvk = SCHEMA_DEFAULTS.Hotkey?.ResumeVirtualKey;
        setResumeHotkeyText(typeof defRvk === "number" && defRvk !== 0 ? keyName(defRvk) : "");
        setResumeHotkeyInvalid(false);
      }
    },
    [patch],
  );

  const runProxyAction = async (action: "install" | "remove") => {
    if (selectedPadBackend !== "XInputProxy") return;
    const request = ++padRequest.current;
    const isCurrent = () => request === padRequest.current;
    setPadBusy(action);
    setPadMsg(null);
    try {
      const result = action === "install"
        ? await proxyInstall(gameDir.trim() || undefined)
        : await proxyRemove();
      if (!isCurrent()) return;
      setPadMsg(result.message);
      await loadPadStatus();
    } catch (err) {
      if (isCurrent()) setPadMsg(friendlyInvokeError(err));
    } finally {
      setPadBusy(null);
    }
  };
  const onProxyInstall = () => runProxyAction("install");
  const onProxyRemove = () => runProxyAction("remove");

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

  const refreshManualSampleStatus = useCallback(async () => {
    try {
      const next = await manualSampleStatus();
      setManualSampleState(next);
    } catch {
      // 非 Tauri 预览或暂不可达时静默忽略，不打断设置页。
    }
  }, []);

  const showDeveloperSection =
    searchActive || Boolean(onlySections?.includes("开发者")) || focusSection === "开发者";

  useEffect(() => {
    if (!showDeveloperSection) return;
    return startVisibilityInterval(() => void refreshManualSampleStatus(), 2000);
  }, [showDeveloperSection, refreshManualSampleStatus]);

  const onOpenSamplingDir = async () => {
    setSamplingBusy(true);
    setSamplingMsg(null);
    try {
      const r = await openSamplingDir();
      setSamplingMsg(r.message || "已打开采样目录（data/captures）");
    } catch (err) {
      setSamplingMsg(friendlyInvokeError(err));
    } finally {
      setSamplingBusy(false);
    }
  };

  const onClearTrainingSamples = async () => {
    if (clearSamplesBusyRef.current) return;
    clearSamplesBusyRef.current = true;
    setClearSamplesBusy(true);
    setSamplingMsg(null);
    try {
      const r = await clearTrainingSamples();
      setSamplingMsg(r.message || "已清理训练样本");
      setConfirmClearSamples(false);
      await refreshManualSampleStatus();
    } catch (err) {
      setSamplingMsg(friendlyInvokeError(err));
      setConfirmClearSamples(false);
    } finally {
      clearSamplesBusyRef.current = false;
      setClearSamplesBusy(false);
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
      ...controllerRows({
        padStatus,
        padMsg,
        padBusy,
        gameDir,
        setGameDir,
        setPadBusy,
        setPadMsg,
        loadPadStatus,
        onProxyInstall,
        onProxyRemove,
      }),
      ...generalRows(transfer),
      ...hotkeysRows({
        hotkeyText,
        hotkeyInvalid,
        resumeHotkeyText,
        resumeHotkeyInvalid,
        captureTarget,
        captureNotice,
        setHotkeyText,
        setHotkeyInvalid,
        setResumeHotkeyText,
        setResumeHotkeyInvalid,
        setCaptureTarget,
        setCaptureNotice,
      }),
      ...notificationsRows({
        notifyBusy,
        notifyMsg,
        onNotifyTest,
        onSystemNotifyTest,
        saveIfDirtyRef,
      }),
      ...diagnosticsRows({
        samplingMsg,
        samplingBusy,
        clearSamplesBusy,
        manualSampleBusy,
        snapBusy,
        manualSampleStatus: manualSampleState,
        logFolderMsg,
        logFolderBusy,
        onOpenLogFolder,
        onOpenSamplingDir,
        onRequestClearSamples: () => setConfirmClearSamples(true),
        onRefreshManualSampleStatus: refreshManualSampleStatus,
        setManualSampleBusy,
        setSnapBusy,
        setSamplingMsg,
      }),
      ...updatesRows,
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [
      transfer, hotkeyText, hotkeyInvalid, resumeHotkeyText, resumeHotkeyInvalid, captureTarget, captureNotice,
      padStatus, padMsg, padBusy, gameDir, loadPadStatus,
      notifyMsg, notifyBusy, samplingMsg, samplingBusy, clearSamplesBusy, manualSampleBusy, snapBusy, manualSampleState,
      logFolderMsg, logFolderBusy,
    ],
  );

  // 页面动效（无障碍项）：主题已由顶栏齿轮面板独占，这里不再重复一份主题选择器。
  const appearanceRows: RowDef[] = useMemo(
    () => [
      {
        id: "motion",
        section: "界面与兼容性",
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

  const searching = tokens.length > 0;
  const rowScopeKey = onlyRowIds?.join(",") ?? "";
  useEffect(() => {
    if (focusRowId) return;
    setQuery("");
    setSectionOnly(null);
  }, [rowScopeKey, focusRowId]);

  const scopedRows = useMemo(() => {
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
    if (!searching) return list;
    return list.filter((r) => {
      const descText =
        r.descText ?? (typeof r.desc === "string" ? r.desc : "");
      const hay = `${TAB_NAMES[ROW_TAB[r.id]] ?? ""} ${r.section} ${r.title} ${descText} ${r.keywords}`.toLowerCase();
      return tokens.every((t) => hay.includes(t));
    });
  }, [allRows, tokens, searching, sectionOnly, draft, onlySections, onlyRowIds, excludeRowIds]);

  const modifiedRows = useMemo(() => scopedRows.filter(isDirty), [scopedRows, isDirty]);
  const dirtyCount = modifiedRows.length;
  const visibleRows = showDirtyOnly ? modifiedRows : scopedRows;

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

  useEffect(() => {
    if (!focusRowId || searching || !draft) return;
    if (!visibleRows.some((r) => r.id === focusRowId)) return;
    const el = document.querySelector<HTMLElement>(
      `[data-setting-row="${CSS.escape(focusRowId)}"]`,
    );
    if (!el) return;
    const prefersReduced =
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    el.scrollIntoView({
      behavior: scrollBehaviorForMotion(motionMode, prefersReduced),
      block: "center",
    });
    setHighlightedRowId(focusRowId);
    onFocusRowHandled?.();
    const timer = window.setTimeout(() => {
      setHighlightedRowId((cur) => (cur === focusRowId ? null : cur));
    }, 1800);
    return () => window.clearTimeout(timer);
  }, [focusRowId, searching, draft, visibleRows, motionMode, onFocusRowHandled]);

  return (
    <PageContainer>
      {!onlySections && <SettingsApplyStatus />}
      {!hideSearch && (
        <div className="tools-search flex flex-wrap items-center gap-3">
          <div className="relative flex min-w-0 flex-1 items-center">
            <svg className="absolute left-3 text-mut" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
              <circle cx="10" cy="10" r="7" /><path d="m15 15 6 6" />
            </svg>
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            type="search"
            placeholder="搜索全部设置，如热键、OCR、更新"
            aria-label="搜索设置"
            className="h-9 min-w-0 flex-1 rounded-xl pl-9 pr-3 text-sm"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          />
          </div>
          <label className="flex shrink-0 cursor-pointer items-center gap-2 text-sm">
            <Toggle
              label="仅看本次修改"
              checked={showDirtyOnly}
              onChange={setShowDirtyOnly}
            />
            仅看本次修改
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
                ? "当前范围内没有本次修改的设置。"
                : `没有匹配「${debouncedQuery || sectionOnly}」的设置。`}
            </Muted>
          </Card>
        ) : (
          <div className="tools-groups" inert={transferring} aria-busy={transferring}>
          {sections.map((sec) => {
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
              <Card key={sec.name} className={["窗口与后台", "界面与兼容性", "挂机节奏", "赛后活动任务"].includes(sec.name) ? "tools-half" : ""}>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <SectionTitle>{title}</SectionTitle>
                  {jumpTabs.length > 0 && onJumpToTab ? (
                    <span className="flex flex-wrap items-center gap-2">
                      {jumpTabs.map((t) => (
                        <GhostButton
                          key={t}
                          small
                          onClick={() => {
                            const plan = resolveSearchJump(
                              sec.rows.map((r) => r.id),
                              ROW_TAB,
                              t,
                            );
                            if (plan.tab) {
                              onJumpToTab(plan.tab, plan.rowId);
                              setQuery("");
                            }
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
                <div>
                  {sec.rows.map((r) => {
                    const isHighlighted = highlightedRowId === r.id;
                    const highlightStyle = isHighlighted
                      ? {
                          background:
                            "color-mix(in srgb, var(--accent) 14%, transparent)",
                          boxShadow:
                            "inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent)",
                          borderRadius: "8px",
                        }
                      : undefined;
                    return r.id === "motion" ? (
                      <div
                        key={r.id}
                        data-setting-row={r.id}
                        className="py-3 transition-colors"
                        style={{ borderColor: "var(--border)", ...highlightStyle }}
                      >
                        {r.render(draft, patch)}
                      </div>
                    ) : (
                      <div
                        key={r.id}
                        data-setting-row={r.id}
                        className="transition-colors"
                        style={highlightStyle}
                      >
                        <SettingRow title={r.title} desc={r.desc} badge={r.badge} warn={r.warn} stack={r.stack}>
                          {r.render(draft, patch)}
                          {!r.hideReset && isDirty(r) && r.paths?.every((path) => getByPath(SCHEMA_DEFAULTS, path) !== undefined) ? (
                            <GhostButton
                              onClick={() => resetRow(r)}
                              title="恢复为默认值"
                            >
                              恢复默认
                            </GhostButton>
                          ) : null}
                        </SettingRow>
                        {r.details?.(draft, patch)}
                      </div>
                    );
                  })}
                </div>
              </Card>
            );
          })}
          </div>
        ))}

    {confirmClearSamples ? (
      <Modal
        title="清理训练样本"
        confirmLabel={clearSamplesBusy ? "清理中…" : "确认清理"}
        confirmDisabled={clearSamplesBusy}
        onClose={() => {
          if (!clearSamplesBusy) setConfirmClearSamples(false);
        }}
        onConfirm={() => void onClearTrainingSamples()}
      >
        <p className="text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
          将永久删除以下原始样本目录中的文件，删除后无法恢复：
        </p>
        <ul className="mt-2 list-disc space-y-1 pl-5 font-mono text-xs" style={{ color: "var(--text-secondary)" }}>
          <li>data/captures</li>
          <li>data/suspicious</li>
          <li>data/flow-captures</li>
          <li>data/diagnostics/unpaired-sampling</li>
        </ul>
        <p className="mt-2 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
          不会影响配置文件、运行日志或 yolo11 / yolo16 中已归档的标注数据。
        </p>
      </Modal>
    ) : null}
    </PageContainer>
  );
}
