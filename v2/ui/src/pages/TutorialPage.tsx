import { useEffect, useRef } from "react";
import swapFormationReference from "../assets/swap-formation-reference.png";
import { Card, GhostButton, Muted, PageContainer, SectionTitle } from "../components/ui";

const CAPABILITIES = ["我的联赛", "每周活动", "AI排位", "技巧工坊"] as const;

const topics = [
  {
    question: "找不到游戏窗口、预览黑屏或卡在旧画面",
    answer:
      "确认打开的是 Steam 国际服 eFootball，游戏语言设为简体中文并关闭系统 HDR。建议用 1280×720 窗口化并取消最小化；若窗口停靠在屏幕外，可点顶栏右上角的「窗口救援」按钮找回。全屏模式无法移出屏幕，请改用窗口或无边框。切换捕获方式或停靠模式后，需要停止并重新开始挂机。",
  },
  {
    question: "代理投放失败，或已投放但手柄没反应",
    answer:
      "先核对游戏目录和写入权限；首次投放 XInput 代理后需重启一次游戏生效。若仍无响应，在 Steam 库右键 eFootball 打开「属性 → 控制器」，尝试设为「禁用 Steam 输入」后重启游戏（只改该游戏即可），也可在「工具 → 设置 → 手柄」切换 VIIPER 虚拟手柄。",
  },
  {
    question: "菜单容易跳过选项，或一直停在同一页 / 反复进出",
    answer:
      "菜单跳选项时，可在「工具 → 设置」将「按键模式」切为「稳定」（每次松开菜单键多等 100ms，不影响比赛中速度）。若持续卡页或误操作，可点「发现问题手动停止」，或在「工具 → 问题反馈」生成带图反馈包 / 仅文字报告（仅保存本机，不会自动上传），分享前请检查截图与日志隐私。",
  },
  {
    question: "为什么自动切换没进入下一项？",
    answer:
      "检查「挂机 → 任务顺序」是否已开启并勾选排序；「我的联赛」和「AI排位」需先在对应页面设好结束目标。若同时开启自动换号，需在「换号」勾选至少两个 Steam 已记住的有效账号。",
  },
  {
    question: "技巧工坊为什么提示拦截或中途自动停止？",
    answer:
      "技巧工坊启动前会核验账本与当前配置，技能卡不足或达到设定上限时会自动保护停止，防止误消耗资源；按界面提示核对后重新开始即可。",
  },
] as const;

function SwapRouteFigure() {
  return (
    <figure className="mt-3">
      <img
        src={swapFormationReference}
        alt="游戏比赛计划实机截图：4-4-2 阵型，光标停在门将"
        className="block h-auto w-full rounded-xl border border-[var(--border)]"
      />
      <figcaption className="mt-2 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
        4-4-2 实机示例：蓝色选框在门将位置。按上方方向键逐格检查，以自己阵型中的光标移动为准。
      </figcaption>
    </figure>
  );
}

export default function TutorialPage({
  onViewLegal,
  focusSwap,
}: {
  onViewLegal: () => void;
  focusSwap: boolean;
}) {
  const swapSection = useRef<HTMLElement>(null);
  useEffect(() => {
    if (focusSwap) swapSection.current?.scrollIntoView({ block: "start" });
  }, [focusSwap]);

  return (
    <PageContainer maxWidth={760}>
      <Card>
        <SectionTitle>使用教程</SectionTitle>
        <Muted>
          首次使用建议先单跑一个任务，确认画面识别与手柄控制正常后，再配置任务接力或自动换号。
        </Muted>
        <div className="mt-3 flex flex-wrap gap-1.5">
          {CAPABILITIES.map((name) => (
            <span
              key={name}
              className="rounded-full border px-2.5 py-0.5 text-xs"
              style={{
                background: "var(--surface-subtle)",
                borderColor: "var(--border)",
                color: "var(--text-secondary)",
              }}
            >
              {name}
            </span>
          ))}
        </div>
      </Card>

      <Card>
        <SectionTitle>首次运行</SectionTitle>
        <ol
          className="mt-3 list-decimal space-y-2 pl-5 text-sm leading-6"
          style={{ color: "var(--text-secondary)" }}
        >
          <li>
            在 Steam 打开 eFootball 国际服，游戏界面语言设为<strong>简体中文</strong>，关闭系统
            HDR。建议以 <strong>1280×720 窗口化</strong>运行并保持窗口未最小化（也可在「挂机 →
            赛前快捷设置」中开启挂机时自动调窗）。
          </li>
          <li>
            回到「首页」查看就绪状态（游戏窗口、画面捕获、OCR、手柄代理）。首次投放 XInput
            代理后需<strong>重启一次游戏</strong>生效；任意一项未就绪请先按提示处理。
          </li>
          <li>
            进入「挂机」选择任务并设置目标（<strong>所有改动自动保存</strong>，无需手动点保存），点击「
            <strong>开始挂机</strong>」。开始后可在右侧面板查看实时进度、执行详情与运行日志。
          </li>
        </ol>
      </Card>

      <Card>
        <SectionTitle>任务接力、自动换号与运行控制</SectionTitle>
        <ul
          className="mt-3 list-disc space-y-2 pl-5 text-sm leading-6"
          style={{ color: "var(--text-secondary)" }}
        >
          <li>
            <strong>单刷当前任务：</strong>关闭「挂机 → 任务顺序」中的自动切换后，在对应功能页点「开始挂机」即只运行该任务。
          </li>
          <li>
            <strong>多任务依次接力：</strong>在「挂机 → 任务顺序」勾选并拖拽排序，设好「我的联赛」「AI排位」的结束目标后开启；当前账号全部跑完自动停止。
          </li>
          <li>
            <strong>多账号自动换号：</strong>在「换号」勾选至少两个 Steam 已记住的有效账号并启用，软件会依次切换账号执行当前任务或任务顺序；最后一个账号完成后仅停止挂机，不退出软件。
          </li>
          <li>
            <strong>技巧工坊：</strong>支持「只买胚子」「只练技巧」「先买后训」，按价格升序购入 0 GP 球员并自动培训练技，内置技能卡余量与账本核验保护。
          </li>
          <li>
            <strong>挂机中常用操作：</strong>比赛中可点「<strong>打完本场停止</strong>」等结算后收尾；需要临时手动操作时，按全局热键或点暂停可释放 XInput 代理接管（开启后台停靠时需先关闭停靠，VIIPER 模式需停止挂机恢复实体手柄）；窗口移出屏幕后可随时点顶栏右上角的<strong>窗口救援</strong>按钮找回。
          </li>
        </ul>
      </Card>

      <section ref={swapSection} className="scroll-mt-3">
        <Card>
          <SectionTitle>满级换人：先验证路线</SectionTitle>
          <ol
            className="mt-3 list-decimal space-y-2 pl-5 text-sm leading-6"
            style={{ color: "var(--text-secondary)" }}
          >
            <li>先停止挂机，在游戏里手动打开「比赛计划」，把光标放到门将（GK）。</li>
            <li>
              从门将按 <strong className="whitespace-normal">↑ ← ↑ → → → → → ↓ ←</strong>
              ，一次只按一格。连同门将在内，要依次选中 11 名不同的首发，不能跳到替补席。走不完就保持关闭。
            </li>
            <li>验证通过后，回到「我的联赛 → 高级设置 → 满级换人」开启功能，选择检查频率（自动保存）。</li>
          </ol>
          <SwapRouteFigure />
          <ul
            className="mt-3 list-disc space-y-1 pl-5 text-sm leading-6"
            style={{ color: "var(--text-secondary)" }}
          >
            <li>达到设定场次后，回到联赛主页时检查首发。替补席不参与巡检。</li>
            <li>
              发现满级首发后，有剩余能力点时先尝试推荐分配，再从符合筛选条件的后备球员中换入；需要培养普通卡时，请手动处理。
            </li>
            <li>一键测试会执行一次换人流程，可能实际调整阵容。换阵型后，请重新验证路线。</li>
          </ul>
        </Card>
      </section>

      <Card>
        <SectionTitle>常见问题</SectionTitle>
        <div className="mt-3 flex flex-col gap-2">
          {topics.map(({ question, answer }) => (
            <details
              key={question}
              className="group overflow-hidden rounded-xl border text-sm"
              style={{
                background: "var(--surface-subtle)",
                borderColor: "var(--border)",
              }}
            >
              <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-3.5 py-2.5 font-medium select-none [&::-webkit-details-marker]:hidden">
                <span>{question}</span>
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 12 12"
                  fill="none"
                  aria-hidden="true"
                  className="shrink-0 transition-transform duration-150 group-open:rotate-180"
                  style={{ color: "var(--text-muted)" }}
                >
                  <path
                    d="M3 4.5L6 7.5L9 4.5"
                    stroke="currentColor"
                    strokeWidth="1.4"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
              </summary>
              <p
                className="border-t px-3.5 py-2.5 leading-6"
                style={{
                  borderColor: "var(--border)",
                  color: "var(--text-secondary)",
                }}
              >
                {answer}
              </p>
            </details>
          ))}
        </div>
      </Card>

      <Card>
        <SectionTitle>使用前提醒</SectionTitle>
        <Muted>
          本工具并非游戏官方产品，自动化操作可能带来账号处罚风险。使用前请阅读游戏规则和本软件的免责声明。
        </Muted>
        <div className="mt-3">
          <GhostButton onClick={onViewLegal}>查看法律与隐私</GhostButton>
        </div>
      </Card>
    </PageContainer>
  );
}
