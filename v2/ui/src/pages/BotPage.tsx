import { useCallback, useEffect, useState } from "react";
import {
  botPause,
  botResume,
  botStart,
  botStatus,
  botStepOnce,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  listModules,
} from "../api";
import type { BotModule, BotStatus } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

/**
 * 挂机页。模块清单来自后端 list_modules；后端未接入时显示约定清单
 * （id / 名称 / 简介与 C# BotModuleCatalog.Registry 的 5 个场景一致，
 * 见 src/EfootballBot/Core/Bot/Modules/BotModuleCatalog.cs），并明确标注
 * 未接入，启动等操作会如实报错——不编造运行状态。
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

export default function BotPage() {
  const [modules, setModules] = useState<BotModule[]>([]);
  const [modulesFromBackend, setModulesFromBackend] = useState(false);
  const [selected, setSelected] = useState<string>("intl");
  const [status, setStatus] = useState<BotStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const loadModules = useCallback(async () => {
    try {
      const list = await listModules();
      setModules(list);
      setModulesFromBackend(true);
    } catch {
      setModules(FALLBACK_MODULES);
      setModulesFromBackend(false);
    }
  }, []);

  const loadStatus = useCallback(async () => {
    try {
      const s = await botStatus();
      setStatus(s);
      if (s.active_scenario) setSelected(s.active_scenario);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void loadModules();
  }, [loadModules]);

  useEffect(() => {
    void loadStatus();
    const t = window.setInterval(loadStatus, 1000);
    return () => window.clearInterval(t);
  }, [loadStatus]);

  const run = async (fn: () => Promise<BotStatus>, label: string) => {
    setBusy(true);
    setError(null);
    try {
      const s = await fn();
      setStatus(s);
    } catch (err) {
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const running = status?.running === true;
  const paused = status?.paused === true;
  const selectedModule =
    modules.find((m) => m.id === selected) ?? modules[0] ?? null;

  return (
    <PageContainer>
      <Card>
        <SectionTitle>挂机场景</SectionTitle>
        <Muted>
          {modulesFromBackend
            ? "模块清单来自后端 list_modules"
            : "后端 list_modules 未接入：显示与 C# 注册表一致的约定清单，操作将如实报错"}
        </Muted>
        <div className="mt-4 flex flex-col gap-2">
          {modules.map((m) => {
            const active = m.id === selected;
            return (
              <button
                key={m.id}
                type="button"
                onClick={() => setSelected(m.id)}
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
              disabled={busy || !selectedModule}
              onClick={() =>
                selectedModule && void run(() => botStart(selectedModule.id), "启动")
              }
            >
              {busy ? "执行中…" : "▶ 启动"}
            </AccentButton>
          ) : (
            <>
              <AccentButton
                disabled={busy}
                onClick={() => void run(botStop, "停止")}
              >
                ⏹ 停止
              </AccentButton>
              {paused ? (
                <AccentButton
                  disabled={busy}
                  onClick={() => void run(botResume, "恢复")}
                >
                  ▶ 恢复
                </AccentButton>
              ) : (
                <AccentButton
                  disabled={busy}
                  onClick={() => void run(botPause, "暂停")}
                >
                  ⏸ 暂停
                </AccentButton>
              )}
              <GhostButton
                disabled={busy}
                onClick={() => void run(botStepOnce, "单步")}
              >
                单步
              </GhostButton>
            </>
          )}
          {running && selectedModule && status?.active_scenario !== selected && (
            <GhostButton
              disabled={busy}
              onClick={() =>
                void run(
                  () => botSwitchScenario(selected),
                  "切换场景",
                )
              }
              title={`切换到「${selectedModule.display_name}」`}
            >
              切换到「{selectedModule.display_name}」
            </GhostButton>
          )}
        </div>
        {error && (
          <p className="mt-3 text-sm" style={{ color: "#f87171" }}>
            {error}
          </p>
        )}
      </Card>

      <Card>
        <SectionTitle>状态面板</SectionTitle>
        {status ? (
          <div className="mt-3">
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
                最近动作：{status.last_action}
              </p>
            )}
            {status.last_error && (
              <p className="mt-1 text-sm" style={{ color: "#f87171" }}>
                最近错误：{status.last_error}
              </p>
            )}
          </div>
        ) : (
          <Muted>{error ?? "读取中…"}</Muted>
        )}
      </Card>
    </PageContainer>
  );
}
