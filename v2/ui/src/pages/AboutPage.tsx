import { useEffect, useState } from "react";
import { THEMES, useTheme } from "../theme";
import { useMotion } from "../motion";
import { friendlyInvokeError, getAppVersion, openUrl } from "../api";
import { Card, GhostButton, Muted, PageContainer, SectionTitle } from "../components/ui";

/**
 * K1 关于页：按 C# AboutPage.xaml 改写——适配范围 / 画面与运行建议 /
 * 免责 / 来源与致谢 + 外链（走 open_url）。顶部保留可验证的事实行
 * （应用版本、当前主题、减弱动态、运行环境），M0–M4 诊断阶段说明已移除。
 */
function LinkButton({ url, label }: { url: string; label: string }) {
  const [msg, setMsg] = useState<string | null>(null);
  return (
    <span>
      <button
        type="button"
        onClick={() => {
          setMsg(null);
          void openUrl(url).catch((err: unknown) =>
            setMsg(friendlyInvokeError(err)),
          );
        }}
        className="text-sm font-medium underline underline-offset-2"
        style={{ color: "var(--accent-glow)" }}
      >
        {label}
      </button>
      {msg ? (
        <span className="ml-2 text-xs" style={{ color: "var(--danger)" }}>
          {msg}
        </span>
      ) : null}
    </span>
  );
}

function Bullet({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex gap-2.5">
      <span
        className="mt-2 block h-1.5 w-1.5 shrink-0 rounded-full"
        style={{ background: "var(--accent-glow)" }}
      />
      <p className="text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
        {children}
      </p>
    </div>
  );
}

export default function AboutPage({ onFeedback }: { onFeedback: () => void }) {
  const { theme } = useTheme();
  const { mode, reduced } = useMotion();
  const currentTheme = THEMES.find((t) => t.id === theme) ?? THEMES[0];
  const [appVer, setAppVer] = useState<string | null>(null);

  useEffect(() => {
    void getAppVersion()
      .then((v) => {
        if (v) setAppVer(v);
      })
      .catch(() => {});
  }, []);

  return (
    <PageContainer maxWidth={760}>
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <SectionTitle>关于</SectionTitle>
          <GhostButton small onClick={onFeedback}>问题反馈</GhostButton>
        </div>
        <Muted>
          面向 Steam 国际服的桌面挂机控制台：适配说明、运行建议、免责声明与开源致谢。
        </Muted>
        <div className="mt-3 flex flex-col gap-2 text-sm">
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>应用版本</span>
            <span className="text-right font-medium">{appVer ?? "未读取"}</span>
          </div>
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>当前主题</span>
            <span className="text-right font-medium">
              {currentTheme.name} · {currentTheme.en}
            </span>
          </div>
          <div className="flex justify-between gap-4">
            <span style={{ color: "var(--text-secondary)" }}>减弱动态</span>
            <span className="text-right font-medium">
              {mode === "system"
                ? "跟随系统"
                : mode === "reduced"
                  ? "强制关闭"
                  : "强制开启"}
              {reduced ? "（当前已减弱）" : "（当前完整动态）"}
            </span>
          </div>
          <div className="mt-1 flex items-center justify-between gap-4 border-t pt-2.5" style={{ borderColor: "var(--border)" }}>
            <span style={{ color: "var(--text-secondary)" }}>开源支持</span>
            <LinkButton
              url="https://github.com/idhuanxiang/efootball-bot"
              label="★ 支持项目 · GitHub 开源主页"
            />
          </div>
        </div>
      </Card>

      <Card>
        <SectionTitle>适配与建议</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <div>
            <div className="text-sm font-semibold">适用范围</div>
            <p className="mt-1 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
              eFootball™ 国际服 PC 版（Steam）。仅适配 Steam
              国际服桌面端（进程 eFootball），支持 Windows 10 / 11
              x64；游戏界面语言需设为简体中文。
            </p>
          </div>
          <div>
            <div className="text-sm font-semibold">画面与运行建议</div>
            <div className="mt-2 flex flex-col gap-2">
              <Bullet>
                理论支持全分辨率，强烈建议游戏以「窗口化
                1280×720（720p）」并关闭系统 HDR
                运行：高分辨率与 HDR 会拖慢后台捕获、导致 OCR/色块识别偏移。
              </Bullet>
              <Bullet>
                如使用进程内手柄代理，投放后需重启一次游戏生效；需要临时手动操作时，按全局热键或点暂停即可释放 XInput 代理接管（开启后台停靠时需先关闭停靠）。
              </Bullet>
            </div>
          </div>
        </div>
      </Card>

      <Card>
        <SectionTitle>免责与版权声明</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <div>
            <div className="text-sm font-semibold">风险提示</div>
            <div className="mt-2">
              <Bullet>
                本项目为非官方个人学习项目，与 KONAMI 及 eFootball
                官方无任何关联；使用自动化工具
                <span style={{ color: "var(--warn)" }} className="font-semibold">
                  存在账号受限或封禁的风险
                </span>
                ，一切后果由使用者自行承担。
              </Bullet>
            </div>
          </div>
          <div>
            <div className="text-sm font-semibold">免费与分发</div>
            <div className="mt-2">
              <Bullet>
                本软件完全免费开源，
                <span style={{ color: "var(--warn)" }} className="font-semibold">
                  严禁任何形式的倒卖、付费分发
                </span>
                ，或篡改/移除作者信息后二次发布。
              </Bullet>
            </div>
          </div>
        </div>
      </Card>

      <Card>
        <SectionTitle>来源与致谢</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <div>
            <div className="text-sm font-semibold">项目来源</div>
            <p className="mt-1 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
              基于 Dabao#1392 的开源项目衍生，现面向 Steam 国际服独立维护。
            </p>
          </div>
          <div
            className="flex flex-col gap-2 border-t pt-3 text-sm"
            style={{ borderColor: "var(--border)" }}
          >
            <div className="flex justify-between gap-4">
              <span style={{ color: "var(--text-secondary)" }}>当前维护</span>
              <span className="text-right font-medium">Henry</span>
            </div>
            <div className="flex items-center justify-between gap-4">
              <span style={{ color: "var(--text-secondary)" }}>开源仓库</span>
              <LinkButton
                url="https://github.com/idhuanxiang/efootball-bot"
                label="GitHub · eFootball Bot"
              />
            </div>
            <div className="flex items-center justify-between gap-4">
              <span style={{ color: "var(--text-secondary)" }}>反馈与建议</span>
              <LinkButton
                url="https://github.com/idhuanxiang/efootball-bot/issues"
                label="GitHub Issues"
              />
            </div>
            <p className="pt-0.5 text-xs" style={{ color: "var(--text-muted)" }}>
              Issues 为公开页面，提交前请先确认截图与日志不含隐私信息。
            </p>
          </div>
        </div>
      </Card>
    </PageContainer>
  );
}
