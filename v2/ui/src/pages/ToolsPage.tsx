import { ROW_TAB, TAB_NAMES, type SettingsTabId } from "./settings/helpers";
import "./tools.css";

import { Suspense, lazy, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";
import { botStepOnce, fastgithubApply, fastgithubRestore, fastgithubStatus, fastgithubVerify, friendlyInvokeError, openUrl } from "../api";
import type { BotStatus } from "../api";
import { useBotStatus } from "../botStatus";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  SectionTitle,
} from "../components/ui";
import { ModuleIcon } from "../components/ModuleIcon";
import { SideList } from "../components/SideList";
const YoloLab = lazy(() => import("./YoloLab"));
const FlowCollectionCard = lazy(() => import("./FlowCollectionCard"));
const SettingsPage = lazy(() => import("./SettingsPage"));
const UpdatePage = lazy(() => import("./UpdatePage"));
const GithubSpeedPage = lazy(() => import("./GithubSpeedPage"));
const NetworkPage = lazy(() => import("./NetworkPage"));
const LogViewerPage = lazy(() => import("./LogViewerPage"));
const FeedbackPage = lazy(() => import("./FeedbackPage"));

function SubpageFallback() {
  return (
    <div className="flex min-h-[160px] items-center justify-center p-6 text-xs text-mut">
      加载模块中…
    </div>
  );
}

export type ToolItem = "settings" | "feedback" | "network" | "diagnostics" | "developer" | "update";
export type SettingsTab = SettingsTabId;
export type NetworkTab = "ping" | "monitor" | "line" | "accel" | "speed";
export type UpdateTab = "auto" | "log";

const TOOL_ITEMS: { id: ToolItem; name: string; icon: string }[] = [
  { id: "settings", name: "设置", icon: "sliders" },
  { id: "feedback", name: "问题反馈", icon: "chat" },
  { id: "network", name: "网络与加速", icon: "globe" },
  { id: "diagnostics", name: "诊断与日志", icon: "doc" },
  { id: "developer", name: "开发者", icon: "code" },
  { id: "update", name: "更新", icon: "download" },
];

function SubTabs({
  tabs,
  active,
  onChange,
  label,
}: {
  tabs: { id: string; name: string }[];
  active: string;
  onChange: (id: string) => void;
  label: string;
}) {
  const { reduced } = useMotion();
  return (
    <div
      className="flex flex-wrap items-center gap-1.5 border-b px-5 py-2"
      style={{ borderColor: "var(--border)" }}
      role="tablist"
      aria-label={label}
    >
      {tabs.map((t) => {
        const isActive = t.id === active;
        return (
          <button
            key={t.id}
            type="button"
            role="tab"
            aria-selected={isActive}
            onClick={() => onChange(t.id)}
            className={`relative min-h-[32px] rounded-[7px] px-[13px] py-1.5 text-[13px] outline-none transition-colors ${
              isActive ? "" : "hover:bg-white/8 hover:text-[var(--text-primary)]"
            }`}
            style={{
              color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
              fontWeight: isActive ? 600 : 500,
            }}
          >
            {isActive ? (
              reduced ? (
                <span
                  aria-hidden="true"
                  className="pointer-events-none absolute inset-0 rounded-[7px]"
                  style={{
                    background: "color-mix(in srgb, var(--card) 140%, rgba(255,255,255,0.12))",
                    border: "1px solid rgba(255,255,255,0.28)",
                  }}
                />
              ) : (
                <motion.span
                  layoutId={`tools-subtab-${label}`}
                  aria-hidden="true"
                  transition={{ type: "spring", stiffness: 420, damping: 34 }}
                  className="pointer-events-none absolute inset-0 rounded-[7px]"
                  style={{
                    background: "color-mix(in srgb, var(--card) 140%, rgba(255,255,255,0.12))",
                    border: "1px solid rgba(255,255,255,0.28)",
                  }}
                />
              )
            ) : null}
            <span className="relative z-10">{t.name}</span>
          </button>
        );
      })}
    </div>
  );
}

// 搜索跳转和实际可见行共用一份归属表。
const SETTINGS_TABS = (Object.keys(TAB_NAMES) as SettingsTab[]).map((id) => ({
  id,
  name: TAB_NAMES[id],
  onlyRowIds: Object.keys(ROW_TAB).filter((row) => ROW_TAB[row] === id),
}));

const SETTINGS_CARD_META: Record<
  SettingsTab,
  Record<string, { title?: string; sub?: string; intro?: ReactNode }>
> = {
  anti: { 热键: { title: "全局热键" } },
  tasks: {
    结束行为: { title: "任务完成后" },
    赛后活动任务: { title: "赛后活动" },
  },
  capture: {},
  pad: {},
  log: {},
};

/** 开发者 > 单步排障（试走一步）：挂机暂停时点一下，只对当前画面做一拍「观察 + 决策」。 */
function StepCard() {
  const { status, updateStatus } = useBotStatus();
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  const onStep = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const s: BotStatus = await botStepOnce();
      updateStatus(s);
      setMsg(
        s.last_action
          ? `已试走一步：${s.last_action}`
          : "已试走一步（无动作记录）",
      );
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card>
      <SectionTitle>单步排障（试走一步）</SectionTitle>
      <Muted>
        挂机暂停时点一下，让 Bot 只对当前画面做一拍「观察 + 决策」，随后继续保持暂停。用于排查卡在陌生界面时它到底看到了什么。
      </Muted>
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <AccentButton
          onClick={() => void onStep()}
          disabled={busy || !status?.paused}
        >
          {busy ? "执行中…" : "试走一步"}
        </AccentButton>
        <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
          {status?.paused
            ? "当前已暂停，可以试走"
            : "需先暂停挂机（Ctrl+T 或挂机页暂停按钮）"}
        </span>
      </div>
      {msg ? (
        <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
          {msg}
        </p>
      ) : null}
    </Card>
  );
}

export default function ToolsPage({
  item,
  onItemChange,
  settingsTab,
  onSettingsTabChange,
  networkTab,
  onNetworkTabChange,
  updateTab,
  onUpdateTabChange,
  onGoUpdate,
}: {
  item: ToolItem;
  /** 外壳已渲染全局左导航轨道时置 true，页内不再重复一份工具列表。 */
  onItemChange: (item: ToolItem) => void;
  settingsTab: SettingsTab;
  onSettingsTabChange: (tab: SettingsTab) => void;
  networkTab: NetworkTab;
  onNetworkTabChange: (tab: NetworkTab) => void;
  updateTab: UpdateTab;
  onUpdateTabChange: (tab: UpdateTab) => void;
  onGoUpdate: () => void;
}) {
  const [focusSettingRowId, setFocusSettingRowId] = useState<string | null>(null);
  const [developerTab, setDeveloperTab] = useState("capture");
  const scroller = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    scroller.current?.scrollTo(0, 0);
  }, [item, settingsTab, networkTab, developerTab, updateTab]);
  const settingsTabDef =
    SETTINGS_TABS.find((t) => t.id === settingsTab) ?? SETTINGS_TABS[0];

  // B2：访问加速四按钮（一键加速 / 校验修复 / 还原 hosts / 当前状态）。
  const [fgBusy, setFgBusy] = useState<string | null>(null);
  const [fgMsg, setFgMsg] = useState<string | null>(null);
  const runFg = async (kind: "apply" | "verify" | "restore" | "status") => {
    setFgBusy(kind);
    setFgMsg(null);
    try {
      if (kind === "apply") {
        const r = await fastgithubApply();
        setFgMsg(`已应用 ${r.count} 条：${r.notes.join("；")}`);
      } else if (kind === "verify") {
        const r = await fastgithubVerify();
        setFgMsg(`校验完成 ${r.count} 条：${r.notes.join("；")}`);
      } else if (kind === "restore") {
        setFgMsg(await fastgithubRestore());
      } else {
        const map = await fastgithubStatus();
        const keys = Object.keys(map);
        setFgMsg(
          keys.length === 0
            ? "未应用（hosts 里没有 FastGithub 标记段）"
            : `已应用 ${keys.length} 条：${keys.map((k) => `${k} → ${map[k]}`).join("；")}`,
        );
      }
    } catch (err) {
      setFgMsg(friendlyInvokeError(err));
    } finally {
      setFgBusy(null);
    }
  };

  return (
    <div className="tools-shell flex h-full min-h-0 flex-col lg:flex-row">
      {/* 宽屏侧栏，窄屏横向导航 */}
      <SideList
        title="工具"
        compact
        active={item}
        onSelect={(id) => onItemChange(id as ToolItem)}
        items={TOOL_ITEMS.map((t) => ({
          id: t.id,
          name: t.name,
          icon: <ModuleIcon icon={t.icon} />,
        }))}
      />
      {/* 中栏：顶部固定子页签 + 下方独立滚动内容 */}
      <div className="flex h-full min-h-0 min-w-0 flex-1 flex-col">
        {item === "settings" ? (
          <SubTabs
            label="设置子页签"
            tabs={SETTINGS_TABS.map((t) => ({ id: t.id, name: t.name }))}
            active={settingsTab}
            onChange={(id) => onSettingsTabChange(id as SettingsTab)}
          />
        ) : null}
        {item === "network" ? (
          <SubTabs
            label="网络与加速子页签"
            tabs={[
              { id: "ping", name: "服务器测速" },
              { id: "monitor", name: "游戏内监控" },
              { id: "line", name: "对战线路" },
              { id: "accel", name: "GitHub 加速" },
              { id: "speed", name: "域名测速" },
            ]}
            active={networkTab}
            onChange={(id) => onNetworkTabChange(id as NetworkTab)}
          />
        ) : null}
        {item === "developer" ? (
          <SubTabs
            label="开发者"
            tabs={[
              { id: "capture", name: "样本采集" },
              { id: "label", name: "采集建议" },
              { id: "flow", name: "流程采集" },
              { id: "debug", name: "调试与复现" },
            ]}
            active={developerTab}
            onChange={setDeveloperTab}
          />
        ) : null}
        {item === "update" ? (
          <SubTabs
            label="更新子页签"
            tabs={[
              { id: "auto", name: "自动更新" },
              { id: "log", name: "更新日志" },
            ]}
            active={updateTab}
            onChange={(id) => onUpdateTabChange(id as UpdateTab)}
          />
        ) : null}

        <div ref={scroller} className="tools-content min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <Suspense fallback={<SubpageFallback />}>
            <div className="flex min-w-0 flex-col gap-3">
          {item === "settings" ? (
            <SettingsPage
              onlyRowIds={settingsTabDef.onlyRowIds ?? null}
              cardMeta={SETTINGS_CARD_META[settingsTab]}
              focusRowId={focusSettingRowId}
              onFocusRowHandled={() => setFocusSettingRowId(null)}
              onJumpToTab={(tab, rowId) => {
                setFocusSettingRowId(rowId ?? null);
                onSettingsTabChange(tab);
              }}
            />
          ) : null}

          {item === "feedback" ? <FeedbackPage /> : null}

          {item === "update" ? (
            updateTab === "auto" ? (
              <UpdatePage view="auto" />
            ) : (
              <UpdatePage view="log" />
            )
          ) : null}

          {item === "network" ? (
            networkTab === "accel" ? (
              <>
                <Card>
                  <SectionTitle>GitHub 访问加速</SectionTitle>
                  <div
                    className="mt-2 space-y-1 text-xs leading-5"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <p>• 自动测速并写入 hosts（github.com 等 21 个域名），不改系统代理、不装证书</p>
                    <p>• 仅修改 hosts 固定标记段，「还原 hosts」可一键恢复原状</p>
                    <p>• 更新与资源下载默认走镜像链并在失败时自动回退直连，不依赖 hosts 加速</p>
                  </div>
                  <div className="mt-3 flex flex-wrap items-center gap-2">
                    <GhostButton
                      disabled={fgBusy !== null}
                      onClick={() => void runFg("apply")}
                    >
                      {fgBusy === "apply" ? "加速中…" : "一键加速"}
                    </GhostButton>
                    <GhostButton
                      disabled={fgBusy !== null}
                      onClick={() => void runFg("verify")}
                    >
                      {fgBusy === "verify" ? "校验中…" : "校验修复"}
                    </GhostButton>
                    <GhostButton
                      disabled={fgBusy !== null}
                      onClick={() => void runFg("restore")}
                    >
                      {fgBusy === "restore" ? "还原中…" : "还原 hosts"}
                    </GhostButton>
                    <GhostButton
                      disabled={fgBusy !== null}
                      onClick={() => void runFg("status")}
                    >
                      {fgBusy === "status" ? "读取中…" : "当前状态"}
                    </GhostButton>
                  </div>
                  {fgMsg ? (
                    <p className="mt-3 break-words text-sm" style={{ color: "var(--text-secondary)" }}>
                      {fgMsg}
                    </p>
                  ) : null}
                </Card>
                <Card>
                  <SectionTitle>仓库与下载通道</SectionTitle>
                  <Muted>仓库 idhuanxiang/efootball-bot · 国际服专线（仅支持 Steam 国际服）</Muted>
                  <div className="mt-3 flex flex-wrap items-center gap-2">
                    <GhostButton
                      onClick={() =>
                        void openUrl("https://github.com/idhuanxiang/efootball-bot").catch((err) =>
                          setFgMsg(`打开链接失败：${friendlyInvokeError(err)}`),
                        )
                      }
                    >
                      打开仓库
                    </GhostButton>
                    <GhostButton
                      onClick={() =>
                        void openUrl("https://github.com/idhuanxiang/efootball-bot/releases").catch((err) =>
                          setFgMsg(`打开链接失败：${friendlyInvokeError(err)}`),
                        )
                      }
                    >
                      发布页
                    </GhostButton>
                    <GhostButton
                      onClick={() =>
                        void openUrl("https://github.com/idhuanxiang/efootball-bot/issues").catch((err) =>
                          setFgMsg(`打开链接失败：${friendlyInvokeError(err)}`),
                        )
                      }
                    >
                      提交 Issue
                    </GhostButton>
                    <GhostButton onClick={onGoUpdate}>去更新页</GhostButton>
                  </div>
                </Card>
              </>
            ) : networkTab === "speed" ? (
              <GithubSpeedPage />
            ) : (
              <NetworkPage
                view={networkTab}
                onGoGithub={() => onNetworkTabChange("accel")}
              />
            )
          ) : null}

          {item === "diagnostics" ? (
              <>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <Muted>遇到卡住或误操作？可附上最近的游戏画面。</Muted>
                  <GhostButton small onClick={() => onItemChange("feedback")}>前往问题反馈</GhostButton>
                </div>
                <LogViewerPage />
              </>
          ) : null}
          {item === "developer" && developerTab === "capture" && (
            <SettingsPage onlySections={["开发者"]} hideSearch />
          )}
          {item === "developer" && developerTab === "label" && <YoloLab />}
          {item === "developer" && developerTab === "flow" && <FlowCollectionCard />}
          {item === "developer" && developerTab === "debug" && (
            <>
              <StepCard />
              <SettingsPage onlySections={["影子模式", "轨迹录制"]} hideSearch />
            </>
          )}
            </div>
          </Suspense>
        </div>
      </div>
    </div>
  );
}
