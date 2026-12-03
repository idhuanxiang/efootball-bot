import { THEMES, useTheme } from "../theme";
import { useMotion } from "../motion";
import { Card, Muted, PageContainer, SectionTitle } from "../components/ui";
import { PingCard } from "../components/ThemeControls";

/**
 * 诊断 / 关于页：只写可验证的事实（应用版本、当前主题、门控状态、
 * 后端 ping 实测结果）；各阶段说明按 M0–M3 的实际交付写，
 * Windows 真机才能验证的项明确标注“待 Windows 验证”，不写无法验证的断言。
 */
const STAGES: { id: string; title: string; desc: string; state: string }[] = [
  {
    id: "m0",
    title: "M0 · 骨架",
    desc: "Tauri 2 + React 19 + Vite，6 套主题、减弱动态三态门控、IPC ping；Windows 上 Mica/Acrylic 底纹（Linux 上不可见）。",
    state: "已完成（本机验证：tsc 0 错误、npm run build 通过）",
  },
  {
    id: "m1",
    title: "M1 · 核心与视觉",
    desc: "v2-core（AppConfig 1:1 + 迁移 + 每日统计）、v2-vision（YOLO26n 9 类 + PP-OCR v6）、v2-input（PadSharedV1、手柄、Ctrl+T 热键）。",
    state: "已完成（Rust 侧验证，见 M1 汇报）",
  },
  {
    id: "m2",
    title: "M2 · 引擎",
    desc: "v2-bot：MatchBrain、PopupBrain、BotEngine（200ms tick）、5 个场景（我的联赛 / 周活动 / AI 天梯 / 种马购买 / 种马培训）。",
    state: "已完成（Rust 侧验证，见 M2 汇报）",
  },
  {
    id: "m3",
    title: "M3 · 前端页面",
    desc: "本页所在的前端：左侧导航 + 路由壳、首页 7 天曲线、挂机页、设置页（搜索）、日志页、网络页、诊断页；Mica 透明背景修复。",
    state: "本次交付；tauri dev 真机运行与 Mica 视觉待 Windows 验证",
  },
  {
    id: "m4",
    title: "M4 · 联网",
    desc: "v2-net 接入：net_status 真实数据、游戏内覆盖层。",
    state: "已完成（前端接线：网络页 1 秒轮询 + 目标表 + 最近对局 + 强制 P2P + 覆盖层窗口；覆盖层真机置顶与独占全屏行为待 Windows 验证）",
  },
];

export default function AboutPage() {
  const { theme } = useTheme();
  const { mode, reduced } = useMotion();
  const currentTheme = THEMES.find((t) => t.id === theme) ?? THEMES[0];

  return (
    <PageContainer>
      <Card>
        <SectionTitle>关于</SectionTitle>
        <div className="mt-3 flex flex-col gap-2 text-sm">
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>应用版本</span>
            <span className="font-medium">2.0.0</span>
          </div>
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>当前主题</span>
            <span className="font-medium">
              {currentTheme.name} · {currentTheme.en}
            </span>
          </div>
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>减弱动态</span>
            <span className="font-medium">
              {mode === "system"
                ? "跟随系统"
                : mode === "reduced"
                  ? "强制关闭"
                  : "强制开启"}
              {reduced ? "（当前已减弱）" : "（当前完整动态）"}
            </span>
          </div>
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>运行环境</span>
            <span className="font-medium">
              {"__TAURI_INTERNALS__" in window
                ? "Tauri 内"
                : "纯浏览器（后端命令不可用）"}
            </span>
          </div>
        </div>
      </Card>

      <PingCard />

      <Card>
        <SectionTitle>各阶段说明</SectionTitle>
        <Muted>只写已交付或已验证的内容；未验证的项如实标注。</Muted>
        <div className="mt-3 flex flex-col gap-3">
          {STAGES.map((s) => (
            <div
              key={s.id}
              className="rounded-xl p-3"
              style={{
                background: "var(--side-left)",
                border: "1px solid var(--border)",
              }}
            >
              <div className="text-sm font-semibold">{s.title}</div>
              <p
                className="mt-1 text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {s.desc}
              </p>
              <p className="mt-1 text-xs" style={{ color: "var(--text-muted)" }}>
                {s.state}
              </p>
            </div>
          ))}
        </div>
      </Card>
    </PageContainer>
  );
}
