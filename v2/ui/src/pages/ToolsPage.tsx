import { useState } from "react";
import type { ReactNode } from "react";
import { botStepOnce, fastgithubApply, fastgithubRestore, fastgithubStatus, fastgithubVerify, friendlyInvokeError } from "../api";
import type { BotStatus } from "../api";
import { useBotStatus } from "../botStatus";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";
import SettingsPage from "./SettingsPage";
import UpdatePage from "./UpdatePage";
import GitHubPage from "./GitHubPage";
import GithubSpeedPage from "./GithubSpeedPage";
import NetworkPage from "./NetworkPage";
import LogViewerPage from "./LogViewerPage";
import FeedbackPage from "./FeedbackPage";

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
  | "developer"
  | "update"
  | "github"
  | "network"
  | "logs"
  | "feedback";

export type SettingsTab =
  | "anti"
  | "postmatch"
  | "pace"
  | "capture"
  | "pad"
  | "log"
  | "appearance";
export type UpdateTab = "auto" | "log";
export type GithubTab = "accel" | "speed";
export type FeedbackTab = "diag" | "issues";

const TOOL_ITEMS: { id: ToolItem; name: string; icon: string }[] = [
  { id: "settings", name: "设置", icon: "sliders" },
  { id: "developer", name: "开发者", icon: "code" },
  { id: "update", name: "更新", icon: "download" },
  { id: "github", name: "GitHub", icon: "branch" },
  { id: "network", name: "网络监测", icon: "globe" },
  { id: "logs", name: "日志历史", icon: "doc" },
  { id: "feedback", name: "反馈", icon: "chat" },
];

function ToolIcon({ icon }: { icon: string }) {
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
    case "code":
      return (
        <svg {...common}>
          <polyline points="8 6 3 12 8 18" />
          <polyline points="16 6 21 12 16 18" />
        </svg>
      );
    case "download":
      return (
        <svg {...common}>
          <path d="M12 3v12" />
          <polyline points="6 11 12 17 18 11" />
          <line x1="4" y1="21" x2="20" y2="21" />
        </svg>
      );
    case "branch":
      return (
        <svg {...common}>
          <circle cx="6" cy="6" r="2.5" />
          <circle cx="6" cy="18" r="2.5" />
          <circle cx="18" cy="8" r="2.5" />
          <path d="M6 8.5v7M18 10.5c0 4-6 3-9 5" />
        </svg>
      );
    case "globe":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="9" />
          <line x1="3" y1="12" x2="21" y2="12" />
          <path d="M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18" />
        </svg>
      );
    case "doc":
      return (
        <svg {...common}>
          <path d="M6 2h9l5 5v15H6V2z" />
          <polyline points="15 2 15 7 20 7" />
          <line x1="9" y1="12" x2="15" y2="12" />
          <line x1="9" y1="16" x2="15" y2="16" />
        </svg>
      );
    case "chat":
      return (
        <svg {...common}>
          <path d="M21 12a8 8 0 0 1-8 8H4l2-3a8 8 0 1 1 15-5z" />
        </svg>
      );
    default:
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
  }
}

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
    <div className="flex flex-wrap gap-1" role="tablist" aria-label={label}>
      {tabs.map((t) => {
        const isActive = t.id === active;
        return (
          <button
            key={t.id}
            type="button"
            role="tab"
            aria-selected={isActive}
            onClick={() => onChange(t.id)}
            className="rounded-full px-4 py-1.5 text-sm font-medium outline-none"
            style={{
              background: isActive ? "var(--accent)" : "transparent",
              color: isActive ? "var(--on-accent)" : "var(--text-primary)",
              border: "1px solid var(--border)",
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
    name: "防检测",
    onlySections: ["重要设定", "热键"],
    excludeRowIds: ["post-match-activity"],
  },
  {
    id: "postmatch",
    name: "赛后活动任务",
    onlySections: ["重要设定"],
    onlyRowIds: ["post-match-activity"],
  },
  { id: "pace", name: "挂机节奏", onlyRowIds: ["idle-tap"] },
  {
    id: "capture",
    name: "画面与性能",
    onlyRowIds: [
      "capture",
      "vision-sidecar",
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
      "show-runtime-log",
    ],
  },
  {
    id: "appearance",
    name: "外观",
    onlySections: ["外观"],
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
    热键: {
      title: "全局热键",
      sub: "单热键：第一次暂停，第二次终止；游戏全屏时也能响应",
    },
  },
  postmatch: {
    重要设定: {
      title: "赛后活动任务",
      sub: "比赛结束后 / 开始前会出现的全屏活动地图（活动名与图标每周随服务器推送变化）",
    },
  },
  pace: {
    挂机节奏: { sub: "比赛中挂机点按的间隔区间" },
  },
  capture: {},
  pad: {},
  log: {
    启动与结束: { title: "结束行为" },
    日志与预览: { title: "日志" },
  },
  appearance: {},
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
  updateTab,
  onUpdateTabChange,
  githubTab,
  onGithubTabChange,
  feedbackTab,
  onFeedbackTabChange,
  onGoUpdate,
  hideRail = false,
}: {
  item: ToolItem;
  /** 外壳已渲染全局左导航轨道时置 true，页内不再重复一份工具列表。 */
  hideRail?: boolean;
  onItemChange: (item: ToolItem) => void;
  settingsTab: SettingsTab;
  onSettingsTabChange: (tab: SettingsTab) => void;
  updateTab: UpdateTab;
  onUpdateTabChange: (tab: UpdateTab) => void;
  githubTab: GithubTab;
  onGithubTabChange: (tab: GithubTab) => void;
  feedbackTab: FeedbackTab;
  onFeedbackTabChange: (tab: FeedbackTab) => void;
  onGoUpdate: () => void;
}) {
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
    <PageContainer>
      <div className="flex flex-col items-stretch gap-4 lg:flex-row">
        {/* 左栏：工具（外壳有全局左栏时隐藏，避免双份） */}
        <aside className={`w-full shrink-0 lg:w-56${hideRail ? " hidden" : ""}`}>
          <Card className="h-full p-4">
            <div
              className="px-1 pb-2 text-xs font-semibold"
              style={{ color: "var(--text-muted)" }}
            >
              工具
            </div>
            <div className="flex flex-col gap-1">
              {TOOL_ITEMS.map((t) => {
                const active = t.id === item;
                return (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => onItemChange(t.id)}
                    aria-pressed={active}
                    className="flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-left text-sm font-medium outline-none"
                    style={{
                      background: active ? "var(--accent)" : "transparent",
                      color: active
                        ? "var(--on-accent)"
                        : "var(--text-primary)",
                      border: "1px solid transparent",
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
                      <ToolIcon icon={t.icon} />
                    </span>
                    <span className="min-w-0 flex-1 truncate">{t.name}</span>
                  </button>
                );
              })}
            </div>
          </Card>
        </aside>

        {/* 中栏 */}
        <div className="flex min-w-0 flex-1 flex-col gap-4 self-stretch">
          {item === "settings" ? (
            <>
              <SubTabs
                label="设置子页签"
                tabs={SETTINGS_TABS.map((t) => ({ id: t.id, name: t.name }))}
                active={settingsTab}
                onChange={(id) => onSettingsTabChange(id as SettingsTab)}
              />
              <SettingsPage
                onlySections={settingsTabDef.onlySections ?? null}
                onlyRowIds={settingsTabDef.onlyRowIds ?? null}
                excludeRowIds={settingsTabDef.excludeRowIds ?? null}
                cardMeta={SETTINGS_CARD_META[settingsTab]}
                onJumpToTab={(tab) => onSettingsTabChange(tab)}
              />
            </>
          ) : null}

          {item === "developer" ? (
            <>
              <StepCard />
              <SettingsPage onlySections={["影子模式", "开发者"]} hideSearch />
            </>
          ) : null}

          {item === "update" ? (
            <>
              <SubTabs
                label="更新子页签"
                tabs={[
                  { id: "auto", name: "自动更新" },
                  { id: "log", name: "更新日志" },
                ]}
                active={updateTab}
                onChange={(id) => onUpdateTabChange(id as UpdateTab)}
              />
              {updateTab === "auto" ? (
                <UpdatePage view="auto" />
              ) : (
                <UpdatePage view="log" />
              )}
            </>
          ) : null}

          {item === "github" ? (
            <>
              <SubTabs
                label="GitHub 子页签"
                tabs={[
                  { id: "accel", name: "访问加速" },
                  { id: "speed", name: "域名测速" },
                ]}
                active={githubTab}
                onChange={(id) => onGithubTabChange(id as GithubTab)}
              />
              {githubTab === "accel" ? (
                <>
                  <GitHubPage onGoUpdate={onGoUpdate} />
                  <Card>
                    <SectionTitle>GitHub 访问加速</SectionTitle>
                    <div
                      className="mt-1 space-y-1 text-xs leading-5"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      <p>
                        • 把 github.com、api、raw、codeload 等 21 个域名指向实测最快边缘节点（TCP
                        初筛 + HTTPS 复验择优）：不改系统代理、不装证书，全程 HTTPS
                      </p>
                      <p>
                        • 内核来自开源项目 FastGithub（单文件 44 MB），首次使用下载一次；每次「一键加速」实测
                        21 个域名，约 20–60 秒
                      </p>
                      <p>
                        • 只改 hosts 的固定标记段，其它行原样保留；被其它加速器（Steam++ 等）占用的行会临时注释，点「停止还原」一起复原
                      </p>
                      <p>
                        • 镜像前缀套在原始链接前（Release / raw / archive 全适用），不依赖 hosts 是否已加速
                      </p>
                      <p>
                        • 本程序的更新下载与内核下载共用同一条镜像链：默认镜像 → 其余预设 → GitHub
                        直连兜底，任一通道失败自动换下一个
                      </p>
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
                      <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
                        {fgMsg}
                      </p>
                    ) : null}
                  </Card>
                </>
              ) : (
                <GithubSpeedPage />
              )}
            </>
          ) : null}

          {item === "network" ? (
            <NetworkPage
              onGoGithub={() => {
                onItemChange("github");
                onGithubTabChange("accel");
              }}
            />
          ) : null}
          {item === "logs" ? <LogViewerPage /> : null}

          {item === "feedback" ? (
            <>
              <SubTabs
                label="反馈子页签"
                tabs={[
                  { id: "diag", name: "诊断报告" },
                  { id: "issues", name: "反馈交流" },
                ]}
                active={feedbackTab}
                onChange={(id) => onFeedbackTabChange(id as FeedbackTab)}
              />
              <FeedbackPage view={feedbackTab} />
            </>
          ) : null}
        </div>
      </div>
    </PageContainer>
  );
}
