import { memo, useEffect, useState } from "react";
import { friendlyInvokeError, testSwap } from "../api";
import type { AppConfig, BotModule } from "../api";
import {
  GhostButton,
  Muted,
  NumberField,
  SettingRow,
  Toggle,
} from "./ui";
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
export function HotkeyChip({ config }: { config: AppConfig | null }) {
  if (!config?.Hotkey) return null;
  const hk = config.Hotkey;
  const spec = hotkeySpecDisplay(
    hk.VirtualKey ?? 0x54,
    hk.Modifiers ?? 2,
    hk.IsMouse ?? false,
  );
  return (
    <span
      className="rounded-full px-2.5 py-1 text-xs font-medium"
      style={{
        background: "var(--side-left)",
        color: "var(--text-secondary)",
        border: "1px solid var(--border)",
      }}
      title={hk.Enabled === false ? "全局热键已关闭" : "主热键：第一次按暂停，暂停中再按彻底停止"}
    >
      热键 {spec}
      {hk.Enabled === false ? "（已关闭）" : ""}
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
    <select
      value={value}
      aria-label={ariaLabel}
      onChange={(e) => onChange(e.target.value)}
      className="rounded-lg px-2 py-1.5 text-sm outline-none"
      style={{
        background: "var(--side-left)",
        color: "var(--text-primary)",
        border: "1px solid var(--border)",
      }}
    >
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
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

/** D6：每模块“挂机时静音游戏”开关，四处同步写同一 Audio.MuteGame 字段。
 * N3：与挂机页头部开关同款——拨动即写配置（`saveNow` 有值时立即落盘，
 * 不等“保存模块设置”）；落盘日志行由后端 `save_config` 记。 */
export function MuteRow({
  draft,
  patch,
  saveNow,
}: {
  draft: AppConfig;
  patch: (fn: (d: AppConfig) => void) => void;
  saveNow?: (next: AppConfig) => void;
}) {
  return (
    <SettingRow title="挂机时静音游戏" desc="开始挂机后把游戏声音静音，停止后恢复。">
      <Toggle
        label="挂机时静音游戏"
        checked={draft.Audio?.MuteGame ?? true}
        onChange={(v) => {
          const next = structuredClone(draft);
          next.Audio = { ...(next.Audio ?? {}), MuteGame: v };
          patch((c) => {
            c.Audio = { ...(c.Audio ?? {}), MuteGame: v };
          });
          saveNow?.(next);
        }}
      />
    </SettingRow>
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
    <span className="flex flex-col items-end gap-1">
      <GhostButton onClick={() => void onTest()} disabled={busy}>
        {busy ? "启动中…" : "测试换人（一次性）"}
      </GhostButton>
      {msg ? (
        <span
          className="max-w-64 text-right text-xs"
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
 * 直写 set_config 对应段；BotPage 按卡片（运行设置 / 满级换人）拼装，
 * ModuleForm（下方）同样组合它们——同一份行定义，不做两份。
 */
export function MyLeagueRunSettings({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const ml = draft.MyLeague ?? {};
  return (
    <div>
      <SettingRow title="比赛难度" desc="与游戏内难度下拉一致。">
        <StringSelect
          value={ml.Difficulty ?? "新手"}
          ariaLabel="比赛难度"
          options={DIFFICULTIES.map((d) => ({ value: d, label: d }))}
          onChange={(v) =>
            patch((c) => {
              c.MyLeague = { ...(c.MyLeague ?? {}), Difficulty: v };
            })
          }
        />
      </SettingRow>
      {/* 原版顺序：停止条件紧跟难度，在“只打关键比赛”之前。 */}
      <SettingRow title="打满场次后停止" desc="本次挂机累计场次，0 = 无限跑。">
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
      <SettingRow title="打满关键场后停止" desc="本次挂机累计关键场次，0 = 无限跑。">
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
        物品页自动购买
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
    </div>
  );
}

/** 原版「满级换人」卡：有风险徽标由卡片标题带；间隔用“每 N 场”下拉。 */
export function MyLeagueSwapSection({
  draft,
  patch,
}: {
  draft: AppConfig;
  patch: Patch;
}) {
  const ml = draft.MyLeague ?? {};
  const every = ml.AutoSwapEveryMatches ?? 5;
  // 原版档位：每1/2/3/5/10场（无每20场）。
  const everyOptions = [...new Set([1, 2, 3, 5, 10, every])]
    .sort((a, b) => a - b)
    .map((v) => ({ value: String(v), label: `每${v}场` }));
  return (
    <div>
      <SettingRow title="满级自动换人" desc="每 N 场结束后巡检一次，把满级球员换下。">
        <span className="flex items-center gap-2">
          <Toggle
            label="满级自动换人"
            checked={ml.AutoSwapMaxLevel ?? false}
            onChange={(v) =>
              patch((c) => {
                c.MyLeague = { ...(c.MyLeague ?? {}), AutoSwapMaxLevel: v };
              })
            }
          />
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
        </span>
      </SettingRow>
      <SettingRow
        title="一键测试换人"
        desc="一次性测试：启动换人测试场景做一次满级换人巡检（不改配置）。会切换当前运行场景，挂机运行时请先停止。"
      >
        <SwapTestButton />
      </SettingRow>
    </div>
  );
}

export function WeeklyRunSettings({
  draft,
  patch,
  modules,
}: {
  draft: AppConfig;
  patch: Patch;
  modules: BotModule[];
}) {
  const w = draft.Weekly ?? {};
  const handoffOptions = [
    { value: "", label: "不跳转（停止）" },
    ...modules
      .filter((m) => m.handoff_eligible)
      .map((m) => ({ value: m.id, label: m.display_name })),
  ];
  return (
    <div>
      <SettingRow title="赛事等级" desc="与游戏内活动设置下拉一致的 7 档。">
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
      <SettingRow title="打满场次后停止" desc="本次挂机累计场次，0 = 无限跑。">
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
      <SettingRow title="全部完成后" desc="周活动刷完后自动接力到另一模块；不选则停止。">
        <StringSelect
          value={w.AfterCompleteModule ?? ""}
          ariaLabel="全部完成后接力"
          options={handoffOptions}
          onChange={(v) =>
            patch((c) => {
              c.Weekly = { ...(c.Weekly ?? {}), AfterCompleteModule: v };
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
      <SettingRow title="达到组别停止" desc="组别 10 最低、1 最高；达到设定组别（含更高）自动停止；不启用则一直打到完成场次或手动停止。">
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
      <SettingRow title="达到分数停止" desc="达到实力评分（组别主页读到，含更高）自动停止；0 = 不启用；仅组别 1~3 有评分。">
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
      <SettingRow title="打满场次后停止" desc="本次挂机累计场次，0 = 无限跑。">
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
  return (
    <div>
      <SettingRow title="门将数量" desc="本次买入门将种马数量，0 = 不买。">
        <NumberField
          value={s.BuyGoalkeeperCount ?? 0}
          ariaLabel="买入门将种马数量"
          min={0}
          max={99}
          suffix="个"
          onChange={(v) =>
            patch((c) => {
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                BuyGoalkeeperCount: v,
              };
            })
          }
        />
      </SettingRow>
      <SettingRow title="非门将数量（默认）" desc="本次买入非门将种马数量，0 = 不买。">
        <NumberField
          value={s.BuyOutfieldCount ?? 1}
          ariaLabel="买入非门将种马数量"
          min={0}
          max={99}
          suffix="个"
          onChange={(v) =>
            patch((c) => {
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                BuyOutfieldCount: v,
              };
            })
          }
        />
      </SettingRow>
    </div>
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
  return (
    <div>
      <SettingRow
        title="培训门将种马"
        desc="培训时是否也培训门将种马。"
        warn="注意：开启「培训门将种马」后，筛选会保留全部位置（不再排除 GK）；游戏内无法单独设定只培训几个门将种马，请谨慎开启。"
      >
        <Toggle
          label="培训门将种马"
          checked={s.TrainGoalkeepers ?? false}
          onChange={(v) =>
            patch((c) => {
              c.StudTraining = {
                ...(c.StudTraining ?? {}),
                TrainGoalkeepers: v,
              };
            })
          }
        />
      </SettingRow>
      <SettingRow
        title="技能卡消耗"
        desc="每名球员执行一次随机技巧训练（消耗 1 张随机技巧卡）；0 = 只筛选不训练，「全部」= 训练筛选后的所有球员。"
      >
        <span className="flex items-center gap-2">
          <StringSelect
            value={
              s.SkillCardAll
                ? "all"
                : ["0", "1", "5", "10"].includes(String(s.SkillCardCount ?? 0))
                  ? String(s.SkillCardCount ?? 0)
                  : "custom"
            }
            ariaLabel="技能卡消耗"
            options={[
              { value: "0", label: "0 张" },
              { value: "1", label: "1 张" },
              { value: "5", label: "5 张" },
              { value: "10", label: "10 张" },
              { value: "custom", label: "自定义" },
              { value: "all", label: "全部" },
            ]}
            onChange={(v) => {
              if (v === "custom") {
                // 自定义：张数由旁边的数字框定，先落到 1 张。
                patch((c) => {
                  c.StudTraining = {
                    ...(c.StudTraining ?? {}),
                    SkillCardAll: false,
                    SkillCardCount: 1,
                  };
                });
                return;
              }
              patch((c) => {
                const all = v === "all";
                c.StudTraining = {
                  ...(c.StudTraining ?? {}),
                  SkillCardAll: all,
                  SkillCardCount: all ? 0 : Number(v),
                };
              });
            }}
          />
          {!s.SkillCardAll &&
          !["0", "1", "5", "10"].includes(String(s.SkillCardCount ?? 0)) ? (
            <NumberField
              value={s.SkillCardCount ?? 1}
              ariaLabel="技能卡自定义张数"
              min={0}
              max={99}
              suffix="张"
              onChange={(v) =>
                patch((c) => {
                  c.StudTraining = {
                    ...(c.StudTraining ?? {}),
                    SkillCardAll: false,
                    SkillCardCount: v,
                  };
                })
              }
            />
          ) : null}
        </span>
      </SettingRow>
    </div>
  );
}

/**
 * 模块配置表单（memo）：父级 BotPage 每秒状态刷新时，只要 draft /
 * patch / modules 引用没变就不重渲染——表单里几十个受控输入，
 * 每秒全量重渲染是挂机页卡顿的大头之一。
 */
export const ModuleForm = memo(function ModuleForm({
  moduleId,
  draft,
  patch,
  modules,
  saveNow,
}: {
  moduleId: string;
  draft: AppConfig;
  patch: Patch;
  modules: BotModule[];
  /** N3：静音开关拨动即落盘（见 MuteRow）；不传则只改草稿。 */
  saveNow?: (next: AppConfig) => void;
}) {
  if (moduleId === "intl") {
    return (
      <div>
        <MyLeagueRunSettings draft={draft} patch={patch} />
        <MyLeagueSwapSection draft={draft} patch={patch} />
        <MuteRow draft={draft} patch={patch} saveNow={saveNow} />
      </div>
    );
  }

  if (moduleId === "intlweekly") {
    return (
      <div>
        <WeeklyRunSettings draft={draft} patch={patch} modules={modules} />
        <MuteRow draft={draft} patch={patch} saveNow={saveNow} />
      </div>
    );
  }

  if (moduleId === "intlladder") {
    return (
      <div>
        <LadderRunSettings draft={draft} patch={patch} />
        <MuteRow draft={draft} patch={patch} saveNow={saveNow} />
      </div>
    );
  }

  if (moduleId === "intlstudbuy" || moduleId === "intlstudtrain") {
    const isBuy = moduleId === "intlstudbuy";
    return (
      <div>
        <Muted>
          {isBuy
            ? "种马购买：按筛选买入指定数量的种马，买完即停。"
            : "种马培训：对筛选出的种马做技巧训练，可选是否培训门将。"}
        </Muted>
        {isBuy ? (
          <StudBuySettings draft={draft} patch={patch} />
        ) : (
          <StudTrainSettings draft={draft} patch={patch} />
        )}
        <MuteRow draft={draft} patch={patch} saveNow={saveNow} />
      </div>
    );
  }

  return <Muted>该模块暂无可配置项。</Muted>;
});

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
