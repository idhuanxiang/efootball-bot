import { useEffect, useRef } from "react";
import swapFormationReference from "../assets/swap-formation-reference.png";
import { Card, GhostButton, Muted, PageContainer, SectionTitle } from "../components/ui";

const topics = [
  {
    question: "找不到游戏窗口、预览黑屏或卡在旧画面",
    answer: "确认打开的是 Steam 国际服 eFootball，先还原游戏窗口。用 1280×720 窗口化复试；WGC 用于捕获游戏窗口，测试 DXGI 时保持游戏窗口可见。改完捕获方式后，停止再重新开始挂机。",
  },
  {
    question: "代理投放失败，或已投放但手柄没反应",
    answer: "找不到目录或无法写入时，先核对游戏目录和写入权限。若已投放但游戏没有响应，在 Steam 库右键 eFootball，打开「属性 → 控制器」，尝试选择「禁用 Steam 输入」，再重启游戏。只修改 eFootball，不必改全局设置。",
  },
  {
    question: "一直停在同一页，或者反复进出同一画面",
    answer: "卡住时点「发现问题手动停止」，填写现象并按需附图。也可在「工具 → 问题反馈」选择「生成带图反馈包」或「仅生成文字报告」，无需停止挂机。解压后先读 00-start-here.txt，分享前检查个人信息。",
  },
  {
    question: "为什么自动切换没进入下一项？",
    answer: "检查「启用自动切换任务」和任务勾选顺序。我的联赛与 AI排位要先在对应功能页设好结束目标，否则无法知道什么时候进入下一项。若还开启了自动换号，至少勾选两个 Steam 已记住的有效账号。",
  },
] as const;

function SwapRouteFigure() {
  return (
    <figure className="mt-3">
      <img src={swapFormationReference} alt="游戏比赛计划实机截图：4-4-2 阵型，光标停在门将"
        className="block h-auto w-full rounded-xl border border-[var(--border)]" />
      <figcaption className="mt-2 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
        4-4-2 实机示例：蓝色选框在门将位置。按上方方向键逐格检查，以自己阵型中的光标移动为准。
      </figcaption>
    </figure>
  );
}

export default function TutorialPage({ onViewLegal, focusSwap }: { onViewLegal: () => void; focusSwap: boolean }) {
  const swapSection = useRef<HTMLElement>(null);
  useEffect(() => {
    if (focusSwap) swapSection.current?.scrollIntoView({ block: "start" });
  }, [focusSwap]);
  return (
    <PageContainer maxWidth={760}>
      <Card>
        <SectionTitle>使用教程</SectionTitle>
        <Muted>第一次用，先跑单个功能确认画面和手柄正常，再配置任务接力或换号。</Muted>
      </Card>

      <Card>
        <SectionTitle>首次运行</SectionTitle>
        <ol className="mt-3 list-decimal space-y-2 pl-5 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
          <li>在 Steam 打开 eFootball 国际服。建议先用 1280×720 窗口化，并让游戏窗口保持非最小化。</li>
          <li>回到软件首页，检查游戏窗口、画面捕获、OCR 和手柄状态。有一项没就绪，先处理再开始。</li>
          <li>进「挂机」选择要跑的功能，设置目标并保存，再点「开始」。先看运行日志确认软件进到了正确的页面。</li>
        </ol>
      </Card>

      <Card>
        <SectionTitle>单刷、任务接力和自动换号</SectionTitle>
        <ul className="mt-3 list-disc space-y-2 pl-5 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
          <li><strong>只跑一个功能：</strong>关闭「启用自动切换任务」。在哪个功能页点「开始」，就只跑那个功能。</li>
          <li><strong>依次跑多个功能：</strong>在「挂机 → 任务顺序」勾选并排序，设好各项结束目标后开启。关闭自动换号时，只用当前账号依次执行，全部完成后停止。</li>
          <li><strong>多个账号轮流跑：</strong>在「换号」选择至少两个账号，再启用自动换号。每个账号跑当前功能或已选任务，最后一个账号跑完只停止挂机，不关闭软件。</li>
        </ul>
      </Card>

      <section ref={swapSection} className="scroll-mt-3">
        <Card>
          <SectionTitle>满级换人：先验证路线</SectionTitle>
          <ol className="mt-3 list-decimal space-y-2 pl-5 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
            <li>先停止挂机，在游戏里手动打开「比赛计划」，把光标放到门将（GK）。</li>
            <li>从门将按 <strong className="whitespace-normal">↑ ← ↑ → → → → → ↓ ←</strong>，一次只按一格。连同门将在内，要依次选中 11 名不同的首发，不能跳到替补席。走不完就保持关闭。</li>
            <li>验证通过后，回到「我的联赛 → 高级设置 → 满级换人」开启功能，选择检查频率并保存。</li>
          </ol>
          <SwapRouteFigure />
          <ul className="mt-3 list-disc space-y-1 pl-5 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
            <li>达到设定场次后，回到联赛主页时检查首发。替补席不参与巡检。</li>
            <li>发现满级首发后，有剩余能力点时先尝试推荐分配，再从符合筛选条件的后备球员中换入；需要培养普通卡时，请手动处理。</li>
            <li>一键测试会执行一次换人流程，可能实际调整阵容。换阵型后，请重新验证路线。</li>
          </ul>
        </Card>
      </section>

      <Card>
        <SectionTitle>常见问题</SectionTitle>
        <div className="mt-3 flex flex-col gap-2">
          {topics.map(({ question, answer }) => (
            <details key={question} className="rounded-xl border border-[var(--border)] px-3 py-2.5 text-sm">
              <summary className="cursor-pointer font-medium">{question}</summary>
              <p className="mt-2 leading-6" style={{ color: "var(--text-secondary)" }}>{answer}</p>
            </details>
          ))}
        </div>
      </Card>

      <Card>
        <SectionTitle>使用前提醒</SectionTitle>
        <Muted>本工具并非游戏官方产品，自动化操作可能带来账号处罚风险。使用前请阅读游戏规则和本软件的免责声明。</Muted>
        <div className="mt-3"><GhostButton onClick={onViewLegal}>查看法律与隐私</GhostButton></div>
      </Card>
    </PageContainer>
  );
}
