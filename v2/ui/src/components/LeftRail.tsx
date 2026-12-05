/**
 * 全局左导航轨道（原版 `MainWindow.xaml` 的 `LeftRailBorder`）：
 * 196px 宽、圆角 16、SideLeftBg 底 + LiquidGlassStroke 描边、外边距 8,8,4,8，
 * 内部三组 —— 游戏模块（5）/ 工具（7）/ 关于（2）。
 *
 * 与 v1.2.5 的样式口径一致：导航项高 38（工具项 36）、圆角 9、字号 13
 * （工具 12.5）、默认 TextSecondary；选中时 SelBg（accent 14% 底 + 38%
 * 描边）+ 左侧 3×18 accent 竖条 + 文字转 accent 并加粗，而不是整块实色
 * 填充 —— 后者是之前 v2 自己发明的写法，和原版观感差得远。
 *
 * 交互与 App 的页内深链同源：点游戏模块 → 挂机页对应模块；点工具 → 工具
 * 页对应子页；点关于 → 关于页对应标签。
 */
import type { ReactNode } from "react";
import { ModuleIcon } from "./ModuleIcon";

export type RailPage = "home" | "bot" | "tools" | "about";

const GAME_MODULES: { id: string; name: string; icon: string }[] = [
  { id: "prematch", name: "赛前快捷设置", icon: "sliders" },
  { id: "intl", name: "我的联赛", icon: "trophy" },
  { id: "intlweekly", name: "周活动", icon: "calendar" },
  { id: "intlladder", name: "AI 天梯联赛", icon: "trend" },
  { id: "stud", name: "种马培训", icon: "user" },
];

/** 工具项图标：path data 逐字取自原版 `MainWindow.xaml` 的 NavToolBtn。 */
const TOOL_ICONS: Record<string, string> = {
  settings:
    "M4 7h4.5 M13.5 7H20 M4 12h7.5 M16.5 12H20 M4 17h2.5 M11.5 17H20 M11 5v4 M17 10v4 M9 15v4",
  developer: "M8 6 3 12l5 6 M16 6l5 6-5 6 M13.5 5 10.5 19",
  update: "M12 3.5v10 M7.8 9.6L12 13.8l4.2-4.2 M4.5 18.5h15",
  github:
    "M6.5 3.5v9a3.5 3.5 0 0 0 3.5 3.5h6 M6.5 3.5a2 2 0 1 1 .01 0Z M17.5 5.5a2 2 0 1 1 .01 0Z M17.5 16a2 2 0 1 1 .01 0Z M17.5 5.5v9",
  network:
    "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z M3.4 9.4h17.2 M3.4 14.6h17.2 M12 3a15 15 0 0 1 0 18 M12 3a15 15 0 0 0 0 18",
  logs: "M5.5 4h13v16h-13Z M9 8.5h6 M9 12h6 M9 15.5h4",
  feedback:
    "M21 11.5a8.5 8.5 0 0 1-8.5 8.5c-1.5 0-2.9-.35-4.1-1L4 20.2l1.2-4.3A8.5 8.5 0 1 1 21 11.5Z M8.8 9.6h6.4 M8.8 13h4.2",
  about: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z M12 11.2v5 M12 7.4v.4",
  legal:
    "M12 3l7 3v5.2c0 4.3-2.9 7.4-7 8.8-4.1-1.4-7-4.5-7-8.8V6l7-3Z M9.3 12.1l1.9 1.9 3.6-3.7",
};

function ToolIcon({ name }: { name: string }) {
  return (
    <svg
      width={18}
      height={18}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={TOOL_ICONS[name] ?? TOOL_ICONS.settings} />
    </svg>
  );
}

function SectionLabel({
  children,
  first,
}: {
  children: ReactNode;
  first?: boolean;
}) {
  return (
    <div
      style={{
        marginTop: first ? 0 : 16,
        marginBottom: 8,
        padding: "0 4px",
        fontSize: 10.5,
        fontWeight: 600,
        letterSpacing: "0.04em",
        color: "var(--text-muted)",
      }}
    >
      {children}
    </div>
  );
}

function RailItem({
  active,
  height,
  fontSize,
  onClick,
  label,
  icon,
}: {
  active: boolean;
  height: number;
  fontSize: number;
  onClick: () => void;
  label: string;
  icon: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      style={{
        position: "relative",
        display: "flex",
        alignItems: "center",
        gap: 10,
        height,
        width: "100%",
        paddingLeft: 11,
        paddingRight: 8,
        borderRadius: 9,
        border: `1px solid ${
          active ? "color-mix(in srgb, var(--accent) 38%, transparent)" : "transparent"
        }`,
        background: active
          ? "color-mix(in srgb, var(--accent) 14%, transparent)"
          : "transparent",
        color: active ? "var(--accent)" : "var(--text-secondary)",
        fontSize,
        fontWeight: active ? 600 : 500,
        textAlign: "left",
        cursor: "pointer",
        outline: "none",
      }}
    >
      {active ? (
        <span
          aria-hidden="true"
          style={{
            position: "absolute",
            left: 2,
            top: "50%",
            transform: "translateY(-50%)",
            width: 3,
            height: 18,
            borderRadius: 1.5,
            background: "var(--accent)",
          }}
        />
      ) : null}
      <span
        className="flex shrink-0 items-center justify-center"
        style={{
          width: 18,
          height: 18,
          color: active ? "var(--accent)" : "var(--text-secondary)",
        }}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
    </button>
  );
}

export function LeftRail({
  page,
  botModule,
  toolItem,
  aboutTab,
  onGoBot,
  onGoTools,
  onGoAbout,
}: {
  page: RailPage;
  botModule: string | null;
  toolItem: string;
  aboutTab: "about" | "legal";
  onGoBot: (id: string) => void;
  onGoTools: (id: string) => void;
  onGoAbout: (id: "about" | "legal") => void;
}) {
  const tools: { id: string; name: string }[] = [
    { id: "settings", name: "设置" },
    { id: "developer", name: "开发者" },
    { id: "update", name: "更新" },
    { id: "github", name: "GitHub" },
    { id: "network", name: "网络监测" },
    { id: "logs", name: "日志历史" },
    { id: "feedback", name: "反馈" },
  ];

  return (
    <aside
      aria-label="侧边导航"
      style={{
        width: 196,
        flexShrink: 0,
        margin: "8px 4px 8px 8px",
        borderRadius: 16,
        background: "var(--side-left)",
        border: "1px solid var(--border)",
        overflowY: "auto",
      }}
    >
      <div style={{ padding: "8px 6px" }}>
        <SectionLabel first>游戏模块</SectionLabel>
        {GAME_MODULES.map((m) => (
          <RailItem
            key={m.id}
            active={page === "bot" && botModule === m.id}
            height={38}
            fontSize={13}
            label={m.name}
            icon={<ModuleIcon icon={m.icon} size={18} />}
            onClick={() => onGoBot(m.id)}
          />
        ))}

        <SectionLabel>工具</SectionLabel>
        {tools.map((t) => (
          <RailItem
            key={t.id}
            active={page === "tools" && toolItem === t.id}
            height={36}
            fontSize={12.5}
            label={t.name}
            icon={<ToolIcon name={t.id} />}
            onClick={() => onGoTools(t.id)}
          />
        ))}

        <SectionLabel>关于</SectionLabel>
        <RailItem
          active={page === "about" && aboutTab === "about"}
          height={36}
          fontSize={12.5}
          label="关于"
          icon={<ToolIcon name="about" />}
          onClick={() => onGoAbout("about")}
        />
        <RailItem
          active={page === "about" && aboutTab === "legal"}
          height={36}
          fontSize={12.5}
          label="法律与隐私"
          icon={<ToolIcon name="legal" />}
          onClick={() => onGoAbout("legal")}
        />
      </div>
    </aside>
  );
}
