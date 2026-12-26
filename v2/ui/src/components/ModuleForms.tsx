import { resolveStudFlags } from "../steamQueuePlan";
import { Dropdown } from "./Dropdown";
import type { ReactNode } from "react";
import { useEffect, useState } from "react";
import { friendlyInvokeError, testSwap } from "../api";
import type { AppConfig } from "../api";
import { GhostButton, InsetGroup, NumberField, SegmentedControl, SettingRow, Toggle } from "./ui";
import { Modal } from "./Modal";

/** C# HotkeyConfig.SpecDisplay（与 SettingsPage 同款，修饰键顺序 Win/Ctrl/Shift/Alt）。 */
export function keyName(vk: number): string {
  if ((vk >= 0x41 && vk <= 0x5a) || (vk >= 0x30 && vk <= 0x39))
    return String.fromCharCode(vk);
  if (vk >= 0x70 && vk <= 0x87) return `F${vk - 0x6f}`;
  switch (vk) {
    case 0x0d: return "Enter";
    case 0x1b: return "Esc";
    case 0x09: return "Tab";
    case 0x20: return "空格";
    case 0x21: return "PageUp";
    case 0x22: return "PageDown";
    case 0x23: return "End";
    case 0x24: return "Home";
    case 0x2d: return "Insert";
    case 0x2e: return "Delete";
    default: return `0x${vk.toString(16).toUpperCase().padStart(2, "0")}`;
  }
}

export function hotkeySpecDisplay(
  vk: number,
  modifiers: number,
  isMouse: boolean,
): string {
  let out = "";
  if (modifiers & 8) out += "Win+";
  if (modifiers & 2) out += "Ctrl+";
  if (modifiers & 4) out += "Shift+";
  if (modifiers & 1) out += "Alt+";
  if (isMouse) {
    out +=
      vk === 1 ? "鼠标左键"
      : vk === 2 ? "鼠标右键"
      : vk === 4 ? "鼠标中键"
      : vk === 5 ? "鼠标侧键1"
      : vk === 6 ? "鼠标侧键2"
      : `鼠标键${vk}`;
  } else {
    out += keyName(vk);
  }
  return out;
}

/** D11：模块行热键芯片（读 get_config 的 Hotkey 段）。 */
export function HotkeyChip({ config, active }: { config: AppConfig | null; active?: string | null }) {
  if (active === undefined && !config?.Hotkey) return null;
  const hk = config?.Hotkey;
  const spec = active === undefined
    ? hk?.Enabled === false ? null : hotkeySpecDisplay(hk?.VirtualKey ?? 0x54, hk?.Modifiers ?? 2, hk?.IsMouse ?? false)
    : active;
  return (
    <span
      className="rounded-full px-2.5 py-1 text-xs font-medium"
      style={{
        background: "var(--side-left)",
        color: "var(--text-secondary)",
        border: "1px solid var(--border)",
      }}
      title={spec ? "主热键：第一次按暂停，暂停中再按彻底停止" : "全局热键已关闭"}
    >
      {spec ? `热键 ${spec}` : "热键已关闭"}
    </span>
  );
}

function StringSelect({
  value,
  onChange,
  options,
  ariaLabel,
}: {
  value: string;
  onChange: (v: string) => void;
  options: { value: string; label: string }[];
  ariaLabel: string;
}) {
  return (
    <Dropdown
      value={value}
      ariaLabel={ariaLabel}
      onChange={onChange}
      className="rounded-lg px-2 py-1.5 text-sm"
      options={options}
    />
  );
}

const STOP_CHIP_VALUES = [0, 3, 5, 10, 20];

/**
 * D2–D4 停止条件 chips：无限（0）/ 3 / 5 / 10 / 20 + 自定义数字框。
 * 0 = 无限跑，与后端 StopAfterMatches 口径一致。
 */
export function StopChips({
  value,
  onChange,
  label,
}: {
  value: number;
  onChange: (v: number) => void;
  label: string;
}) {
  return (
    <span className="flex flex-wrap items-center gap-1.5">
      {STOP_CHIP_VALUES.map((v) => {
        const active = value === v;
        return (
          <button
            key={v}
            type="button"
            onClick={() => onChange(v)}
            aria-pressed={active}
            aria-label={`${label}${v === 0 ? "无限" : `${v} 场`}`}
            className="rounded-lg px-2.5 py-1.5 text-sm font-medium"
            style={{
              background: active ? "var(--accent)" : "var(--side-left)",
              color: active ? "var(--on-accent)" : "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          >
            {v === 0 ? "无限" : `${v} 场`}
          </button>
        );
      })}
      <NumberField
        value={value}
        ariaLabel={`${label}自定义场次`}
        min={0}
        max={999}
        suffix="场"
        onChange={onChange}
      />
    </span>
  );
}

const DIFFICULTIES = [
  "新手",
  "业余",
  "标准",
  "职业",
  "顶尖球员",
  "超级球星",
  "传奇",
];

type Patch = (fn: (d: AppConfig) => void) => void;

/**
 * D2–D5：选中模块的配置表单。字段直写 set_config 对应段；
 * BotPage 的草稿 +「保存模块设置」统一回写，表单本身不直接调后端。
 */
/** G36：满级换人一次性测试按钮（接后端 test_swap，启动 intlswaptest 场景）。 */
function SwapTestButton() {
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  const onTest = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const s = await testSwap();
      setMsg(
        `换人测试已启动（场景 ${s.active_scenario ?? "intlswaptest"}，${s.running ? "运行中" : "已停止"}）`,
      );
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <span className="flex flex-col items-start gap-1">
      <GhostButton onClick={() => void onTest()} disabled={busy}>
        {busy ? "启动中…" : "一键测试换人"}
      </GhostButton>
      {msg ? (
        <span
          className="max-w-64 text-left text-xs"
          style={{ color: "var(--text-secondary)" }}
        >
          {msg}
        </span>
      ) : null}
    </span>
  );
}

/**
 * 以下分段表单（原版挂机页中栏卡片结构）：每段只写自己模块的字段，
 * 直写 set_config 对应段；BotPage 按卡片（运行设置 / 满级换人）拼装——
 * 同一份行定义，不做两份（ModuleForm 已删：BotPage 中栏与它不等价，
 * 接回会丢每模块提示 bullets 与满级换人独立卡片，见 Gap-C1 报告）。
 */
function AdvancedSettings({ children }: { children: ReactNode }) {
  return (
    <details className="bot-advanced">
      <summary>高级设置</summary>
      <div>{children}</div>
    </details>
  );
}
export function MyLeagueRunSettings({
  draft,
  patch,
  onSwapTutorial,
}: {
  draft: AppConfig;
  patch: Patch;
  onSwapTutorial: () => void;
}) {
  const ml = draft.MyLeague ?? {};
  return (
    <div>
      <SettingRow title="普通比赛难度" desc="普通比赛开始前自动选择。">
        <StringSelect
          value={ml.Difficulty ?? "新手"}
          ariaLabel="普通比赛难度"
          options={DIFFICULTIES.map((d) => ({ value: d, label: d }))}
          onChange={(v) =>
            patch((c) => {
              c.MyLeague = { ...(c.MyLeague ?? {}), Difficulty: v };
            })
          }
        />
      </SettingRow>
      <SettingRow title="关键比赛难度" desc="仅对关键比赛生效。指定难度不可选时选最接近的一档，距离相同优先较简单的。">
        <StringSelect
          value={ml.KeyMatchDifficulty ?? ""}
          ariaLabel="关键比赛难度"
          options={[{ value: "", label: "跟随游戏" }, ...DIFFICULTIES.map((d) => ({ value: d, label: d }))]}
          onChange={(v) => patch((c) => {
            c.MyLeague = { ...(c.MyLeague ?? {}), KeyMatchDifficulty: v };
          })}
        />
      </SettingRow>
      <SettingRow title="场次上限" desc="完成指定场次后停止，填 0 不限场次。">
        <StopChips
          value={ml.StopAfterMatches ?? 0}
          label="打满场次后停止"
          onChange={(v) =>
            patch((c) => {
              c.MyLeague = { ...(c.MyLeague ?? {}), StopAfterMatches: v };
            })
          }
        />
      </SettingRow>
      <AdvancedSettings>
        <SettingRow title="关键比赛上限" desc="达到上限后停止。填 0 不限制关键场次。">
          <StopChips
            value={ml.StopAfterKeyMatches ?? 0}
            label="打满关键场后停止"
            onChange={(v) =>
              patch((c) => {
                c.MyLeague = {
                  ...(c.MyLeague ?? {}),
                  StopAfterKeyMatches: v,
                };
              })
            }
          />
        </SettingRow>
        <SettingRow title="只打关键比赛" desc="每跳过一场需重启游戏（约 1~2 分钟），连续 3 次失败自动停用。">
          <Toggle
            label="只打关键比赛"
            checked={ml.OnlyKeyMatches ?? false}
            onChange={(v) =>
              patch((c) => {
                c.MyLeague = { ...(c.MyLeague ?? {}), OnlyKeyMatches: v };
              })
            }
          />
        </SettingRow>
        {ml.OnlyKeyMatches ? (
        <SettingRow title="普通比赛等待秒数" desc="判定为普通比赛后，等比赛时钟走满该秒数再重启游戏。">
            <NumberField
              value={ml.SkipNormalMatchDelaySeconds ?? 60}
              ariaLabel="普通比赛等待秒数"
              min={0}
              max={3600}
              suffix="秒"
              onChange={(v) =>
                patch((c) => {
                  c.MyLeague = {
                    ...(c.MyLeague ?? {}),
                    SkipNormalMatchDelaySeconds: v,
                  };
                })
              }
            />
        </SettingRow>
        ) : null}
        <div
          className="mt-4 text-sm font-semibold"
          style={{ color: "var(--text-primary)" }}
        >
          赛前道具
        </div>
        <SettingRow title="购买经验加成" desc="开赛前自动购买经验加成道具。">
          <span className="flex items-center gap-2">
            <Toggle
              label="购买经验加成"
              checked={ml.BuyExpBoost ?? false}
              onChange={(v) =>
                patch((c) => {
                  c.MyLeague = { ...(c.MyLeague ?? {}), BuyExpBoost: v };
                })
              }
            />
            <StringSelect
              value={ml.ExpBoostLevel ?? "2x"}
              ariaLabel="经验加成档位"
              options={["2x", "3x", "4x"].map((d) => ({ value: d, label: d }))}
              onChange={(v) =>
                patch((c) => {
                  c.MyLeague = { ...(c.MyLeague ?? {}), ExpBoostLevel: v };
                })
              }
            />
          </span>
        </SettingRow>
        <SettingRow title="购买教练强化" desc="开赛前自动购买教练强化道具。">
          <Toggle
            label="购买教练强化"
            checked={ml.BuyCoachBoost ?? false}
            onChange={(v) =>
              patch((c) => {
                c.MyLeague = { ...(c.MyLeague ?? {}), BuyCoachBoost: v };
              })
            }
          />
        </SettingRow>
        <SettingRow title="购买状态加成" desc="开赛前自动购买状态加成道具。">
          <span className="flex items-center gap-2">
            <Toggle
              label="购买状态加成"
              checked={ml.BuyConditionBoost ?? false}
              onChange={(v) =>
                patch((c) => {
                  c.MyLeague = {
                    ...(c.MyLeague ?? {}),
                    BuyConditionBoost: v,
                  };
                })
              }
            />
            <StringSelect
              value={ml.ConditionLevel ?? "普通+"}
              ariaLabel="状态加成档位"
              options={["普通+", "好+", "杰出"].map((d) => ({
                value: d,
                label: d,
              }))}
              onChange={(v) =>
                patch((c) => {
                  c.MyLeague = { ...(c.MyLeague ?? {}), ConditionLevel: v };
                })
              }
            />
          </span>
        </SettingRow>
        <MyLeagueSwapSection draft={draft} patch={patch} onSwapTutorial={onSwapTutorial} />
      </AdvancedSettings>
    </div>
  );
}

/** 原版「满级换人」卡：有风险徽标由卡片标题带；间隔用“每 N 场”下拉。 */
function MyLeagueSwapSection({
  draft,
  patch,
  onSwapTutorial,
}: {
  draft: AppConfig;
  patch: Patch;
  onSwapTutorial: () => void;
}) {
  const ml = draft.MyLeague ?? {};
  const [showConfirm, setShowConfirm] = useState(false);
  const setSwapEnabled = (enabled: boolean) => patch((c) => {
    c.MyLeague = { ...(c.MyLeague ?? {}), AutoSwapMaxLevel: enabled };
  });
  const every = ml.AutoSwapEveryMatches ?? 5;
  // 原版档位：每1/2/3/5/10场（无每20场）。
  const everyOptions = [...new Set([1, 2, 3, 5, 10, every])]
    .sort((a, b) => a - b)
    .map((v) => ({ value: String(v), label: `每${v}场` }));
  return (
    <section aria-label="满级换人" className="mt-4 rounded-xl border border-[var(--border)] px-3 py-3 sm:px-4">
      <h4 className="flex items-center gap-2 text-sm font-semibold">
        满级换人
        <span className="rounded-md border border-[var(--warn)] px-1.5 py-0.5 text-xs font-normal"
          style={{ color: "var(--warn)" }}>有风险</span>
      </h4>
      <p className="mt-1 text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
        每到设定场次，回到联赛主页时检查首发 11 人。开启前先手动验证路线。
      </p>
      <div className="mt-3 flex flex-wrap items-start gap-2.5">
        <div className="flex min-h-9 flex-wrap items-center gap-2 text-sm">
          <Toggle
            label="满级自动换人"
            checked={ml.AutoSwapMaxLevel ?? false}
            onChange={(enabled) => enabled ? setShowConfirm(true) : setSwapEnabled(false)}
          />
          <span>满级自动换人</span>
          <StringSelect
            value={String(every)}
            ariaLabel="满级换人间隔场次"
            options={everyOptions}
            onChange={(v) =>
              patch((c) => {
                c.MyLeague = {
                  ...(c.MyLeague ?? {}),
                  AutoSwapEveryMatches: Number(v),
                };
              })
            }
          />
        </div>
        <SwapTestButton />
        <GhostButton onClick={onSwapTutorial}>查看教程</GhostButton>
      </div>
      <p className="mt-2 text-xs leading-5" style={{ color: "var(--text-muted)" }}>一键测试可能实际换人。请先停止当前挂机，再测试。</p>
      {showConfirm && (
        <Modal title="开启满级自动换人" confirmLabel="我已验证路径，开启"
          onClose={() => setShowConfirm(false)}
          onConfirm={() => { setSwapEnabled(true); setShowConfirm(false); }}>
          <p className="leading-6">请在游戏「比赛计划」里从门将开始走完巡检路线，确认能依次选到全部 11 名首发。走不完就不要开启。</p>
          <div className="mt-2">
            <GhostButton onClick={() => { setShowConfirm(false); onSwapTutorial(); }}>查看教程</GhostButton>
          </div>
        </Modal>
      )}
    </section>
  );
}

export function WeeklyRunSettings({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const w = draft.Weekly ?? {};
  return (
    <div>
      <SettingRow title="赛事等级" desc="按活动设置中的七档难度选择。">
        <StringSelect
          value={w.EventLevel ?? "传奇"}
          ariaLabel="赛事等级"
          options={DIFFICULTIES.map((d) => ({ value: d, label: d }))}
          onChange={(v) =>
            patch((c) => {
              c.Weekly = { ...(c.Weekly ?? {}), EventLevel: v };
            })
          }
        />
      </SettingRow>
      <SettingRow title="场次上限" desc="完成指定场次后停止，填 0 不限场次。">
        <StopChips
          value={w.StopAfterMatches ?? 0}
          label="打满场次后停止"
          onChange={(v) =>
            patch((c) => {
              c.Weekly = { ...(c.Weekly ?? {}), StopAfterMatches: v };
            })
          }
        />
      </SettingRow>
    </div>
  );
}

export function LadderRunSettings({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const a = draft.AiLadder ?? {};
  return (
    <div>
      <SettingRow title="提前晋级" desc="组别 10 至 4 出现「跳过」时，自动跳过本轮剩余比赛。达到目标组别后停止。">
        <Toggle
          label="提前晋级"
          checked={a.AutoSkipDivision ?? false}
          onChange={(v) => patch((c) => {
            c.AiLadder = { ...c.AiLadder, AutoSkipDivision: v };
          })}
        />
      </SettingRow>
      <SettingRow title="达到组别停止" desc="组别 1 最高。达到目标或更高组别后停止。">
        <StringSelect
          value={String(a.StopAtDivision ?? 0)}
          ariaLabel="目标组别"
          options={[
            { value: "0", label: "不启用" },
            ...[10, 9, 8, 7, 6, 5, 4, 3, 2, 1].map((d) => ({
              value: String(d),
              label: `组别 ${d}`,
            })),
          ]}
          onChange={(v) =>
            patch((c) => {
              c.AiLadder = {
                ...(c.AiLadder ?? {}),
                StopAtDivision: Number(v),
              };
            })
          }
        />
      </SettingRow>
      <SettingRow title="场次上限" desc="完成指定场次后停止，填 0 不限场次。">
        <StopChips
          value={a.StopAfterMatches ?? 0}
          label="打满场次后停止"
          onChange={(v) =>
            patch((c) => {
              c.AiLadder = { ...(c.AiLadder ?? {}), StopAfterMatches: v };
            })
          }
        />
      </SettingRow>
      <AdvancedSettings>
        <SettingRow title="达到分数停止" desc="仅组别 1 至 3 显示评分。达到目标后停止，填 0 关闭。">
          <NumberField
            value={a.StopAtRating ?? 0}
            ariaLabel="目标实力评分"
            min={0}
            max={3200}
            suffix="分（0=无限）"
            onChange={(v) =>
              patch((c) => {
                c.AiLadder = { ...(c.AiLadder ?? {}), StopAtRating: v };
              })
            }
          />
        </SettingRow>
      </AdvancedSettings>
    </div>
  );
}

function QtyStepper({
  value,
  ariaLabel,
  onChange,
  min = 0,
  max = 999,
}: {
  value: number;
  ariaLabel: string;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
}) {
  const clamp = (n: number) => {
    const safe = Number.isFinite(n) ? Math.floor(n) : min;
    return Math.max(min, Math.min(max, safe));
  };
  const current = clamp(value);
  const [raw, setRaw] = useState(String(current));
  useEffect(() => {
    setRaw(String(current));
  }, [current]);
  return (
    <div
      className="inline-flex h-8 items-center rounded-full px-0.5"
      style={{
        border: "1px solid var(--border)",
        background: "var(--side-left)",
        boxShadow: "inset 0 1px 2px rgba(0, 0, 0, 0.2)",
      }}
    >
      <button
        type="button"
        aria-label={`减少${ariaLabel}`}
        disabled={current <= min}
        onClick={() => onChange(clamp(current - 1))}
        className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-full text-sm font-medium transition-all duration-150 hover:bg-white/10 active:scale-90 disabled:cursor-default disabled:opacity-35"
      >
        −
      </button>
      <input
        type="number"
        inputMode="numeric"
        min={min}
        max={max}
        value={raw}
        aria-label={ariaLabel}
        onChange={(e) => {
          const text = e.currentTarget.value;
          setRaw(text);
          if (text.trim() === "") return;
          const num = Number(text);
          if (Number.isFinite(num) && num >= min && num <= max) {
            onChange(Math.floor(num));
          }
        }}
        onBlur={() => {
          const next = raw.trim() === "" ? current : clamp(Number(raw));
          setRaw(String(next));
          if (next !== current) onChange(next);
        }}
        className="h-7 w-11 bg-transparent text-center text-xs font-semibold tabular-nums outline-none [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
      />
      <button
        type="button"
        aria-label={`增加${ariaLabel}`}
        disabled={current >= max}
        onClick={() => onChange(clamp(current + 1))}
        className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-full text-sm font-medium transition-all duration-150 hover:bg-white/10 active:scale-90 disabled:cursor-default disabled:opacity-35"
      >
        +
      </button>
    </div>
  );
}

export function StudBuySettings({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const s = draft.StudTraining ?? {};
  const gk = s.BuyGoalkeeperCount ?? 0;
  const outfield = s.BuyOutfieldCount ?? 1;
  const total = gk + outfield;
  const buyOn = resolveStudFlags(draft).buy;
  const setOutfield = (v: number) =>
    patch((c) => {
      c.StudTraining = {
        ...(c.StudTraining ?? {}),
        BuyOutfieldCount: v,
      };
    });

  return (
    <InsetGroup
      title="购买胚子"
      disabled={!buyOn}
      meta={
        <span className="inline-flex items-center gap-2.5">
          <span
            style={{
              color: !buyOn
                ? "var(--text-muted)"
                : total > 0
                  ? "var(--success)"
                  : "var(--warn)",
            }}
          >
            {!buyOn ? "已关闭" : total > 0 ? `共 ${total} 名` : "请至少买 1 名"}
          </span>
          <Toggle
            label="启用购买胚子"
            checked={buyOn}
            onChange={(on) =>
              patch((c) => {
                const cur = c.StudTraining ?? {};
                const curGk = cur.BuyGoalkeeperCount ?? 0;
                const curOut = cur.BuyOutfieldCount ?? 1;
                c.StudTraining = {
                  ...cur,
                  TrainEnabled: resolveStudFlags(c).train,
                  BuyEnabled: on,
                  ...(on && curGk + curOut <= 0 ? { BuyOutfieldCount: 1 } : {}),
                };
              })
            }
          />
        </span>
      }
      footer="按价格升序购入 0 GP 球员卡，优先购买门将。"
    >
      <div className="apple-row">
        <div className="min-w-0">
          <div className="text-[13.5px] font-medium">门将胚子</div>
          <div className="text-xs" style={{ color: "var(--text-muted)" }}>GK · 0 表示不买</div>
        </div>
        <QtyStepper
          value={gk}
          ariaLabel="买入门将胚子数量"
          onChange={(v) =>
            patch((c) => {
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                BuyGoalkeeperCount: v,
              };
            })
          }
        />
      </div>
      <div className="apple-divider" />
      <div className="apple-row">
        <div className="min-w-0">
          <div className="text-[13.5px] font-medium">非门将胚子</div>
          <div className="text-xs" style={{ color: "var(--text-muted)" }}>常用位置</div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <div className="hidden items-center gap-1 sm:inline-flex" role="group" aria-label="非门将快捷数量">
            {[1, 5, 10].map((preset) => {
              const active = outfield === preset;
              return (
                <button
                  key={preset}
                  type="button"
                  onClick={() => setOutfield(preset)}
                  className="h-7 cursor-pointer rounded-full px-2.5 text-xs font-medium tabular-nums transition-all duration-150 active:scale-95"
                  style={{
                    background: active ? "var(--surface-elevated)" : "transparent",
                    color: active ? "var(--accent)" : "var(--text-secondary)",
                    border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                  }}
                >
                  {preset}
                </button>
              );
            })}
          </div>
          <QtyStepper
            value={outfield}
            ariaLabel="买入非门将胚子数量"
            onChange={setOutfield}
          />
        </div>
      </div>
    </InsetGroup>
  );
}

export function StudTrainSettings({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const s = draft.StudTraining ?? {};
  const isAll = Boolean(s.SkillCardAll);
  const count = s.SkillCardCount ?? 0;
  const trainGk = Boolean(s.TrainGoalkeepers);
  const trainOn = resolveStudFlags(draft).train;
  const setCount = (v: number) =>
    patch((c) => {
      const safe = Number.isFinite(v) ? Math.floor(v) : 1;
      c.StudTraining = {
        ...(c.StudTraining ?? {}),
        SkillCardAll: false,
        SkillCardCount: Math.max(1, Math.min(999, safe)),
      };
    });

  return (
    <InsetGroup
      title="技巧培训"
      disabled={!trainOn}
      meta={
        <span className="inline-flex items-center gap-2.5">
          <span
            style={{
              color: !trainOn
                ? "var(--text-muted)"
                : isAll || count > 0
                  ? "var(--accent)"
                  : "var(--warn)",
            }}
          >
            {!trainOn ? "已关闭" : isAll ? "训练全部" : count > 0 ? `${count} 张` : "请设张数"}
          </span>
          <Toggle
            label="启用技巧培训"
            checked={trainOn}
            onChange={(on) =>
              patch((c) => {
                const cur = c.StudTraining ?? {};
                const curAll = Boolean(cur.SkillCardAll);
                const curCount = cur.SkillCardCount ?? 0;
                c.StudTraining = {
                  ...cur,
                  BuyEnabled: resolveStudFlags(c).buy,
                  TrainEnabled: on,
                  ...(on && !curAll && curCount <= 0 ? { SkillCardCount: 1 } : {}),
                };
              })
            }
          />
        </span>
      }
      footer={
        trainGk && trainOn
          ? "注意：开启后筛选将保留全部位置（含 GK），无法单独限定只训练几名门将。"
          : "每名球员执行 1 次随机技巧训练，默认排除 GK；技能卡不足自动停止。"
      }
      footerTone={trainGk && trainOn ? "warn" : "muted"}
    >
      <div className="apple-row">
        <div className="text-[13.5px] font-medium">训练方式</div>
        <SegmentedControl<"count" | "all">
          layoutId="stud-train-mode-seg"
          ariaLabel="训练数量模式"
          value={isAll ? "all" : "count"}
          options={[
            { value: "count", label: "指定张数" },
            { value: "all", label: "训练全部" },
          ]}
          onChange={(mode) =>
            patch((c) => {
              const nextAll = mode === "all";
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                SkillCardAll: nextAll,
                SkillCardCount: nextAll ? 0 : Math.max(1, count || 1),
              };
            })
          }
        />
      </div>
      {!isAll ? (
        <>
          <div className="apple-divider" />
          <div className="apple-row">
            <div className="text-[13.5px] font-medium">消耗技能卡</div>
            <div className="flex flex-wrap items-center gap-2">
              <div className="inline-flex items-center gap-1" role="group" aria-label="技能卡快捷张数">
                {[1, 5, 10, 20].map((preset) => {
                  const active = count === preset;
                  return (
                    <button
                      key={preset}
                      type="button"
                      onClick={() => setCount(preset)}
                      className="h-7 cursor-pointer rounded-full px-2.5 text-xs font-medium tabular-nums transition-all duration-150 active:scale-95"
                      style={{
                        background: active ? "var(--surface-elevated)" : "transparent",
                        color: active ? "var(--accent)" : "var(--text-secondary)",
                        border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                      }}
                    >
                      {preset}
                    </button>
                  );
                })}
              </div>
              <QtyStepper
                value={count}
                ariaLabel="技能卡消耗张数"
                min={1}
                max={999}
                onChange={setCount}
              />
            </div>
          </div>
        </>
      ) : null}
      <div className="apple-divider" />
      <div className="apple-row">
        <div className="text-[13.5px] font-medium">包含门将胚子</div>
        <Toggle
          label="培训门将胚子"
          checked={trainGk}
          onChange={(v) =>
            patch((c) => {
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                TrainGoalkeepers: v,
              };
            })
          }
        />
      </div>
    </InsetGroup>
  );
}

/**
 * D9 StartConfirmDialog：开始前确认（手柄接管 + 720p 提醒）。
 * 首次确定键 5 秒倒计时禁用，之后直接确认；“首次已读”放前端本地状态。
 */
export function StartConfirmDialog({
  firstTime,
  onConfirm,
  onClose,
}: {
  firstTime: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const [countdown, setCountdown] = useState(firstTime ? 5 : 0);

  useEffect(() => {
    if (countdown <= 0) return;
    const t = window.setTimeout(() => setCountdown((c) => c - 1), 1000);
    return () => window.clearTimeout(t);
  }, [countdown]);

  return (
    <Modal
      title="开始挂机前确认"
      confirmLabel={
        countdown > 0 ? `确定（${countdown}s）` : "确定开始"
      }
      confirmDisabled={countdown > 0}
      onConfirm={onConfirm}
      onClose={onClose}
    >
      <div className="flex flex-col gap-2">
        <p className="font-semibold">开始前请确认两件事：</p>
        <p>
          ① 挂机期间物理手柄将被接管——默认开启物理手柄接管：挂机启动后会自动禁用真实手柄直至停止挂机，避免双柄冲突；如需随时使用真实手柄，可在「设置 → 手柄与输入」关闭接管。
        </p>
        <p>
          ② 游戏最好以 720p 窗口模式运行——无边框窗口 1280×720
          最稳定；独占全屏下挂机无法窗口化且定位易失效。
        </p>
        {firstTime ? (
          <p style={{ color: "var(--text-muted)" }}>
            首次确认需等待 5 秒，之后不再倒计时。
          </p>
        ) : null}
      </div>
    </Modal>
  );
}
