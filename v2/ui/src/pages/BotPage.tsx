import { useCallback, useEffect, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStart,
  botStatus,
  botStepOnce,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  getConfig,
  listModules,
  manualStopReport,
  setConfig,
} from "../api";
import type { AppConfig, BotModule, BotStatus } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";
import { TextInputModal } from "../components/Modal";
import { formatLastAction } from "../actionLabels";
import { PreMatch } from "../components/PreMatch";
import { PreviewPanel } from "../components/PreviewPanel";
import { AnnotationQueue } from "../components/AnnotationQueue";
import {
  HotkeyChip,
  ModuleForm,
  StartConfirmDialog,
} from "../components/ModuleForms";

/**
 * 挂机页。模块清单来自后端 list_modules；后端未接入时显示约定清单
 * （id / 名称 / 简介与 C# BotModuleCatalog.Registry 的 5 个场景一致），
 * 并明确标注未接入，启动等操作会如实报错——不编造运行状态。
 * 顶部赛前快捷设置（D1）+ 选中模块配置表单（D2–D5）+ 手动停止（D8）
 * + 开始前确认（D9）+ 热键芯片（D11）。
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

export default function BotPage({
  initialModule,
}: {
  initialModule?: string | null;
}) {
  const [modules, setModules] = useState<BotModule[]>([]);
  const [modulesFromBackend, setModulesFromBackend] = useState(false);
  const [modulesLoading, setModulesLoading] = useState(true);
  const [selected, setSelected] = useState<string>("intl");
  const [status, setStatus] = useState<BotStatus | null>(null);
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

  const pickModule = useCallback((id: string) => {
    lastUserPickRef.current = Date.now();
    setSelected(id);
  }, []);

  // 首页快捷卡 / 上次模块切换跳过来时选中对应模块。
  useEffect(() => {
    if (initialModule) pickModule(initialModule);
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

  const loadStatus = useCallback(async () => {
    try {
      const s = await botStatus();
      setStatus(s);
      const scenarioChanged = s.active_scenario !== prevScenarioRef.current;
      const runningChanged = s.running !== prevRunningRef.current;
      prevScenarioRef.current = s.active_scenario;
      prevRunningRef.current = s.running;
      const pickedRecently = Date.now() - lastUserPickRef.current < 5000;
      if (
        s.active_scenario &&
        !pickedRecently &&
        (scenarioChanged || runningChanged)
      ) {
        setSelected(s.active_scenario);
      }
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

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

  useEffect(() => {
    void loadStatus();
    const t = window.setInterval(loadStatus, 1000);
    return () => window.clearInterval(t);
  }, [loadStatus]);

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
      setStatus(s);
    } catch (err) {
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(null);
    }
  };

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
      const s = await botSwitchScenario(selected);
      setStatus(s);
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
      setStatus(await botStatus());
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
  const selectedModule =
    modules.find((m) => m.id === selected) ?? modules[0] ?? null;

  return (
    <PageContainer>
      <Card>
        <SectionTitle>赛前快捷设置</SectionTitle>
        <div className="mt-3">
          <PreMatch />
        </div>
      </Card>

      <Card>
        <SectionTitle>挂机场景</SectionTitle>
        <Muted>
          {modulesFromBackend
            ? "模块清单来自后端 list_modules"
            : "后端 list_modules 未接入：显示与 C# 注册表一致的约定清单，操作将如实报错"}
        </Muted>
        <div className="mt-3 flex flex-col gap-2">
          {modulesLoading && modules.length === 0 ? (
            <Muted>模块加载中…</Muted>
          ) : null}
          {modules.map((m) => {
            const active = m.id === selected;
            return (
              <button
                key={m.id}
                type="button"
                onClick={() => pickModule(m.id)}
                aria-pressed={active}
                className="rounded-xl p-3 text-left outline-none"
                style={{
                  background: active ? "var(--accent)" : "var(--side-left)",
                  color: active
                    ? "var(--on-accent)"
                    : "var(--text-primary)",
                  border: "1px solid var(--border)",
                }}
              >
                <span className="flex items-center justify-between gap-2">
                  <span className="text-sm font-semibold">
                    {m.display_name}
                  </span>
                  <span
                    className="text-xs"
                    style={{
                      color: active
                        ? "var(--on-accent)"
                        : "var(--text-secondary)",
                    }}
                  >
                    {m.handoff_eligible ? "可接力" : ""}
                    {running && status?.active_scenario === m.id
                      ? " · 运行中"
                      : ""}
                  </span>
                </span>
                <span
                  className="mt-1 block text-xs"
                  style={{
                    color: active
                      ? "var(--on-accent)"
                      : "var(--text-secondary)",
                  }}
                >
                  {m.summary}
                </span>
              </button>
            );
          })}
        </div>

        <div className="mt-4 flex flex-wrap gap-2">
          {!running ? (
            <AccentButton
              disabled={busy !== null || !selectedModule}
              onClick={requestStart}
            >
              {busy === "start" ? "启动中…" : "▶ 启动"}
            </AccentButton>
          ) : (
            <>
              <AccentButton
                disabled={busy !== null}
                onClick={() => void run("stop", botStop, "停止")}
              >
                {busy === "stop" ? "停止中…" : "⏹ 一键结束"}
              </AccentButton>
              {paused ? (
                <AccentButton
                  disabled={busy !== null}
                  onClick={() => void run("resume", botResume, "恢复")}
                >
                  ▶ 恢复
                </AccentButton>
              ) : (
                <AccentButton
                  disabled={busy !== null}
                  onClick={() => void run("pause", botPause, "暂停")}
                >
                  ⏸ 暂停
                </AccentButton>
              )}
              <GhostButton
                disabled={busy !== null}
                onClick={() => void run("step", botStepOnce, "单步")}
              >
                单步
              </GhostButton>
            </>
          )}
          {running && selectedModule && status?.active_scenario !== selected && (
            <GhostButton
              disabled={busy !== null || switching}
              onClick={() => void onSwitch()}
              title={`切换到「${selectedModule.display_name}」`}
            >
              {switching
                ? "切换中…"
                : `切换到「${selectedModule.display_name}」`}
            </GhostButton>
          )}
        </div>
        {error && (
          <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
            {error}
          </p>
        )}
        {running ? (
          <div className="mt-3">
            <button
              type="button"
              onClick={() => setShowManualStop(true)}
              disabled={busy !== null}
              className="rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-50"
              style={{
                background: "var(--danger)",
                color: "#fff",
              }}
            >
              {busy === "manual-stop" ? "处理中…" : "发现问题，手动停止"}
            </button>
            <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
              发现画面异常、卡死或误操作时点此：立即停止挂机并生成反馈包（可附补充说明）。
            </p>
            {manualStopMsg ? (
              <p
                className="mt-2 break-all text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {manualStopMsg}
              </p>
            ) : null}
          </div>
        ) : null}
      </Card>

      {/* D2–D5 模块配置表单 */}
      {selectedModule ? (
        <Card>
          <SectionTitle>
            {selectedModule.display_name}设置
          </SectionTitle>
          <Muted>
            改动后点「保存模块设置」写入后端 set_config；
            {selectedModule.id === "intlstudbuy" ||
            selectedModule.id === "intlstudtrain"
              ? "种马购买与培训共用同一配置段，子页签对应两个启动入口。"
              : ""}
            我的联赛表单里有“测试满级换人”按钮（接后端 test_swap，一次性巡检）。
          </Muted>
          {configError ? (
            <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
              配置读取失败：{configError}
            </p>
          ) : config ? (
            <div>
              <ModuleForm
                moduleId={selectedModule.id}
                draft={config}
                patch={patch}
                modules={modules}
              />
              <div className="mt-4 flex flex-wrap items-center gap-3">
                <AccentButton
                  onClick={() => void saveConfig()}
                  disabled={configSaving}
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
            </div>
          ) : (
            <Muted>正在读取配置…</Muted>
          )}
        </Card>
      ) : null}

      {/* 实时预览（G30）+ 标注队列（B6） */}
      <PreviewPanel intervalMs={config?.PreviewIntervalMs} />
      <AnnotationQueue />

      <Card>
        <SectionTitle>状态面板</SectionTitle>
        {status ? (
          <div className="mt-4">
            <div className="grid grid-cols-3 gap-3 text-center">
              <div>
                <div className="text-xl font-bold">{status.matches_done}</div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  场次
                </div>
              </div>
              <div>
                <div className="text-xl font-bold">{status.key_matches}</div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  关键场
                </div>
              </div>
              <div>
                <div className="text-xl font-bold">{status.skipped_matches}</div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  已跳过
                </div>
              </div>
              <div>
                <div className="text-xl font-bold">
                  {unknownNum(status.maxed_count)}
                </div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  满级球员
                </div>
              </div>
              <div>
                <div className="text-xl font-bold">
                  {unknownNum(status.division)}
                </div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  天梯组别
                </div>
              </div>
              <div>
                <div className="text-xl font-bold">
                  {unknownNum(status.rating)}
                </div>
                <div
                  className="text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  实力评分
                </div>
              </div>
            </div>
            <p
              className="mt-3 text-sm"
              style={{ color: "var(--text-secondary)" }}
            >
              状态：
              {status.paused
                ? "已暂停"
                : status.running
                  ? "运行中"
                  : "已停止"}
              {status.active_scenario
                ? ` · 当前场景 ${status.active_scenario}`
                : ""}
            </p>
            {status.last_action && (
              <p
                className="mt-1 text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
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
            {/* 热键只在会话启动时注册（bot_host.rs register_hotkey），
                初始态与停机时后端 hotkey_available 恒为 false——停止态
                显示此提示属于误报。只在运行中（注册失败）才提示。 */}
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
          <Muted>{error ?? "读取中…"}</Muted>
        )}
      </Card>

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
