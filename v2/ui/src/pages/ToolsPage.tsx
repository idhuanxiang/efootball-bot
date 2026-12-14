import { Suspense, lazy, useState } from "react";
import type { ReactNode } from "react";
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

/**
 * 工具页（原版版式）：左栏 设置 / 开发者 / 更新 / GitHub / 网络监测 /
 * 日志历史 / 反馈；中栏顶部子页签（设置 7 个、更新 2 个、GitHub 2 个、
 * 反馈 2 个）。内容全部复用现有页面，只按原版切分子页签：
 * 设置子页签用 SettingsPage 的行级过滤（onlySections/onlyRowIds），
 * 更新与反馈用 view 分支；FastGithub 内核（单文件 44MB）与镜像测速/
 * 设为默认按钮原版有、v2 无等价物，保持缺失、不造假功能。
 */
export type ToolItem =
  | "settings"
  | "network"
  | "diagnostics"
  | "update";

export type SettingsTab =
  | "anti"
  | "capture"
  | "pad"
  | "log";
export type NetworkTab = "ping" | "monitor" | "line" | "accel" | "speed";
export type DiagnosticsTab = "logs" | "diag" | "issues" | "developer";
export type UpdateTab = "auto" | "log";

const TOOL_ITEMS: { id: ToolItem; name: string; icon: string }[] = [
  { id: "settings", name: "设置", icon: "sliders" },
  { id: "network", name: "网络与加速", icon: "globe" },
  { id: "diagnostics", name: "诊断与日志", icon: "doc" },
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
            className={`min-h-[32px] rounded-[7px] px-[13px] py-1.5 text-[13px] outline-none transition-colors ${
              isActive ? "" : "hover:bg-white/8 hover:text-[var(--text-primary)]"
            }`}
            style={{
              background: isActive
                ? "color-mix(in srgb, var(--card) 140%, rgba(255,255,255,0.12))"
                : "transparent",
              border: isActive
                ? "1px solid rgba(255,255,255,0.28)"
                : "1px solid transparent",
              color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
              fontWeight: isActive ? 600 : 500,
            }}
          >
            {t.name}
          </button>
        );
      })}
    </div>
  );
}

/**
 * 设置子页签 → SettingsPage 行过滤（原版六个子页的实际内容）：
 * - 防检测：重要设定 4 行（剔掉“赛后活动任务”，它独占一个子页签）+ 全局热键 2 行
 * - 赛后活动任务：仅 post-match-activity 一行
 * - 挂机节奏：仅 idle-tap 一行
 * - 画面与性能：捕获/侧车/OCR 引擎/识别频率/性能档/预览间隔/页面动效（F1 顺序）
 * - 手柄与输入：手柄后端/接管 2 行（热键行已移到防检测，G5）
 * - 挂机与日志：启动与结束/通知与远程监控/日志各行
 * - 外观：视觉世界/窗口材质/玻璃浓度/主题/页面动效（F10，独立成组）
 */
const SETTINGS_TABS: {
  id: SettingsTab;
  name: string;
  onlySections?: string[];
  onlyRowIds?: string[];
  excludeRowIds?: string[];
}[] = [
  {
    id: "anti",
    name: "重要设定",
    // C# 1.2.6 的「重要设定」一页装四组：防检测保护 / 赛后活动任务 /
    // 挂机节奏 / 全局热键。v2 之前拆成三个页签，同一件事要在三个页签之间
    // 来回切，页签数也比原版多。
    onlySections: ["重要设定", "赛后活动任务", "挂机节奏", "热键"],
  },
  {
    id: "capture",
    name: "画面与性能",
    onlyRowIds: [
      "capture",
      "ocr-engine",
      "ocr-interval",
      "ocr-perf",
      "preview-interval",
      "motion",
    ],
  },
  {
    id: "pad",
    name: "手柄与输入",
    onlyRowIds: ["pad-backend", "pad-takeover"],
  },
  {
    id: "log",
    name: "挂机与日志",
    onlyRowIds: [
      "auto-close",
      "minimize-tray",
      "notify",
      "lan",
      "file-log",
      "log-retention",
      "file-log-level",
      "show-runtime-log",
    ],
  },
];

/**
 * 卡片级标题/副标题/引言（按原版卡片标题；搜索模式下不生效）：
 * - 防检测：“重要设定”卡片标题改为“防检测保护”+ 引言 bullet（C1），
 *   “热键”卡片标题改为“全局热键”+ 副标题（G5/G6）
 * - 赛后活动任务：“重要设定”卡片标题改为“赛后活动任务”+ 副标题（D1/D2）
 * - 挂机节奏：“挂机节奏”卡片副标题（E1）
 * - 挂机与日志：“启动与结束”→“结束行为”、“日志与预览”→“日志”（H2）
 */
const SETTINGS_CARD_META: Record<
  SettingsTab,
  Record<string, { title?: string; sub?: string; intro?: ReactNode }>
> = {
  anti: {
    重要设定: {
      title: "防检测保护",
      intro: (
        <>
          • 封号风险来自服务端
          <span style={{ color: "var(--warn)" }}>行为检测</span>
          （7×24 在线、恒定节奏），与窗口摆放无关；三项保护建议保持开启
        </>
      ),
    },
    赛后活动任务: {
      title: "赛后活动任务",
      sub: "比赛结束后 / 开始前会出现的全屏活动地图（活动名与图标每周随服务器推送变化）",
    },
    挂机节奏: { sub: "比赛中挂机点按的间隔区间" },
    热键: {
      title: "全局热键",
      sub: "单热键：第一次暂停，第二次终止；游戏全屏时也能响应",
    },
  },
  capture: {},
  pad: {},
  log: {
    结束行为: {
      sub: "流程全部走完后程序做什么；与「完成后自动关闭」同时开启时以后者为准",
    },
    日志: {
      sub: "所有改动自动保存。文件日志全量落盘，界面上的日志卡只做显示过滤",
    },
  },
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
  diagnosticsTab,
  onDiagnosticsTabChange,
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
  diagnosticsTab: DiagnosticsTab;
  onDiagnosticsTabChange: (tab: DiagnosticsTab) => void;
  updateTab: UpdateTab;
  onUpdateTabChange: (tab: UpdateTab) => void;
  onGoUpdate: () => void;
}) {
  const [focusSettingRowId, setFocusSettingRowId] = useState<string | null>(null);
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
    <div className="flex h-full min-h-0 flex-col lg:flex-row">
      {/* 左栏：工具（196px 全高停靠，只列本页 7 项；选中为淡底+左竖条） */}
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
        {item === "diagnostics" ? (
          <SubTabs
            label="诊断与日志子页签"
            tabs={[
              { id: "logs", name: "日志文件" },
              { id: "diag", name: "诊断报告" },
              { id: "issues", name: "问题反馈" },
              { id: "developer", name: "开发者工具" },
            ]}
            active={diagnosticsTab}
            onChange={(id) => onDiagnosticsTabChange(id as DiagnosticsTab)}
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

        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-[18px]">
          <Suspense fallback={<SubpageFallback />}>
            <div className="flex min-w-0 flex-col gap-3">
          {item === "settings" ? (
            <SettingsPage
              onlySections={settingsTabDef.onlySections ?? null}
              onlyRowIds={settingsTabDef.onlyRowIds ?? null}
              excludeRowIds={settingsTabDef.excludeRowIds ?? null}
              cardMeta={SETTINGS_CARD_META[settingsTab]}
              focusRowId={focusSettingRowId}
              onFocusRowHandled={() => setFocusSettingRowId(null)}
              onJumpToTab={(tab, rowId) => {
                setFocusSettingRowId(rowId ?? null);
                onSettingsTabChange(tab);
              }}
            />
          ) : null}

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
            diagnosticsTab === "logs" ? (
              <LogViewerPage />
            ) : diagnosticsTab === "diag" ? (
              <FeedbackPage view="diag" />
            ) : diagnosticsTab === "issues" ? (
              <FeedbackPage view="issues" />
            ) : (
              <>
                <StepCard />
                <FlowCollectionCard />
                <SettingsPage onlySections={["影子模式", "开发者"]} hideSearch />
              </>
            )
          ) : null}
            </div>
          </Suspense>
        </div>
      </div>
    </div>
  );
}
