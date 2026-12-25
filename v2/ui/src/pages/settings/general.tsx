import { useRef, useState } from "react";
import { friendlyInvokeError } from "../../api";
import { recognitionRows } from "./recognition";
import { GhostButton, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { DecimalField, TextInput } from "./fields";

interface ConfigTransfer {
  exportSettings: () => Promise<string | null>;
  importSettings: () => Promise<string | null>;
}

function ConfigBackupControl({ exportSettings, importSettings }: ConfigTransfer) {
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);

  const transfer = async (action: () => Promise<string | null>, kind: string) => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setMsg(`正在打开${kind}窗口…`);
    try {
      setMsg((await action()) ?? `已取消${kind}。`);
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      running.current = false;
      setBusy(false);
    }
  };

  return (
    <span className="flex min-w-0 max-w-full flex-col items-end gap-1.5">
      <span className="flex flex-wrap items-center justify-end gap-2">
        <GhostButton disabled={busy} onClick={() => void transfer(exportSettings, "导出")}>
          导出脱敏配置
        </GhostButton>
        <GhostButton disabled={busy} onClick={() => void transfer(importSettings, "导入")}>
          导入配置
        </GhostButton>
      </span>
      {msg && (
        <span role="status" className="max-w-xs break-all text-right text-xs" style={{ color: "var(--text-muted)" }}>
          {msg}
        </span>
      )}
    </span>
  );
}

export const generalRows = (transfer: ConfigTransfer): RowDef[] => [
  // ---- 重要设定 F1–F5 ----
  {
    id: "background-parking",
    section: "窗口与后台",
    title: "后台停靠",
    desc: "挂机时将游戏窗口移到屏幕外。停止时自动还原，异常退出后会在下次启动时尝试还原。",
    badge: "建议保持",
    warn: "全屏模式无法移出，请用无边框窗口",
    keywords: "后台 停靠 移出屏幕 透明穿透 background parking",
    paths: ["BackgroundParking.Enabled", "BackgroundParking.TransparentClickThrough"],
    render: (d, p) => {
      const enabled = d.BackgroundParking?.Enabled ?? true;
      const mode = d.BackgroundParking?.TransparentClickThrough ? "透明穿透" : "移出屏幕";
      return (
        <div className="flex items-center gap-2">
          {enabled ? (
            <span
              className="rounded-full px-2 py-0.5 text-[11px] font-medium"
              style={{
                color: "var(--success)",
                border: "1px solid var(--border)",
                background: "var(--surface-subtle)",
              }}
            >
              {mode}
            </span>
          ) : null}
          <Toggle
            label="后台停靠"
            checked={enabled}
            onChange={(v) =>
              p((c) => {
                c.BackgroundParking = { ...(c.BackgroundParking ?? {}), Enabled: v };
              })
            }
          />
        </div>
      );
    },
    details: (d, p) => (d.BackgroundParking?.Enabled ?? true) && (
      <div className="tools-details flex flex-wrap items-center justify-between gap-3 text-sm">
        <span>透明穿透停靠 <span className="text-xs text-mut">实验功能 · 仅支持 WGC。持续黑屏时自动退出停靠。</span></span>
        <Toggle
            label="透明穿透停靠（实验性，不移窗、减少 Win11 恢复白边，需 WGC）"
            checked={d.BackgroundParking?.TransparentClickThrough ?? false}
            onChange={(v) =>
              p((c) => {
                c.BackgroundParking = {
                  ...(c.BackgroundParking ?? {}),
                  TransparentClickThrough: v,
                };
              })
            }
          />
      </div>
    ),
  },
  {
    id: "menu-input-pace",
    section: "按键响应",
    title: "按键模式",
    desc: "菜单容易跳过选项时，选「稳定」。每次松开菜单按键后多等 100 毫秒，比赛中按键速度不变。",
    keywords: "丝滑 稳定 低帧率 按键 间隔 菜单",
    paths: ["Timing.MenuInputPace"],
    render: (d, p) => {
      const current = d.Timing?.MenuInputPace ?? "Smooth";
      const options: { value: "Smooth" | "Stable"; label: string }[] = [
        { value: "Smooth", label: "丝滑（默认）" },
        { value: "Stable", label: "稳定" },
      ];
      return (
        <div
          className="inline-flex rounded-lg p-0.5"
          style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          role="radiogroup"
          aria-label="按键模式"
        >
          {options.map((opt) => {
            const active = current === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => p((c) => { c.Timing = { ...(c.Timing ?? {}), MenuInputPace: opt.value }; })}
                className="rounded-md px-3 py-1 text-xs font-medium transition-colors"
                style={{
                  background: active
                    ? "color-mix(in srgb, var(--accent) 20%, var(--card))"
                    : "transparent",
                  color: active ? "var(--text-primary)" : "var(--text-secondary)",
                }}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      );
    },
  },
  {
    id: "compat-mode",
    section: "界面与兼容性",
    title: "兼容模式",
    desc: "游戏加载较慢时建议开启。切换页面时会多等一会儿，连续黑屏的等待时间从 12 秒延长到 24 秒。",
    keywords: "兼容 黑帧 黑屏 加载 老电脑 集显 低帧率 30帧 省电 慢机 compat",
    paths: ["Timing.CompatMode"],
    render: (d, p) => (
      <Toggle
        label="兼容模式"
        checked={d.Timing?.CompatMode ?? false}
        onChange={(v) =>
          p((c) => {
            c.Timing = { ...(c.Timing ?? {}), CompatMode: v };
          })
        }
      />
    ),
  },
  {
    id: "human-pacing",
    section: "按键响应",
    title: "拟人节奏",
    desc: "随机调整按键时长和间隔，偶尔短暂停顿。",
    badge: "建议保持",
    keywords: "拟人 节奏 抖动 human pacing",
    paths: ["Timing.HumanPacingEnabled"],
    render: (d, p) => (
      <Toggle
        label="拟人节奏"
        checked={d.Timing?.HumanPacingEnabled ?? true}
        onChange={(v) =>
          p((c) => {
            c.Timing = { ...(c.Timing ?? {}), HumanPacingEnabled: v };
          })
        }
      />
    ),
  },
  {
    id: "schedule",
    section: "运行计划",
    title: "作息调度",
    desc: "按时段自动暂停和恢复，可跨午夜。达到每日上限后休息，启停时间会随机偏移。",
    badge: "建议开启",
    keywords: "作息 调度 时间 上限 漂移 schedule 休息",
    paths: ["Schedule.Enabled", "Schedule.StartTime", "Schedule.EndTime", "Schedule.DailyCapHours", "Schedule.DriftMinutes"],
    render: (d, p) => {
      const enabled = d.Schedule?.Enabled ?? false;
      const start = d.Schedule?.StartTime ?? "09:00";
      const end = d.Schedule?.EndTime ?? "23:30";
      const cap = d.Schedule?.DailyCapHours ?? 6;
      return (
        <div className="flex items-center gap-2">
          {enabled ? (
            <span
              className="rounded-full px-2 py-0.5 text-[11px] font-medium tabular-nums"
              style={{
                color: "var(--accent)",
                border: "1px solid var(--border)",
                background: "var(--surface-subtle)",
              }}
            >
              {start}–{end} · 上限 {cap}h
            </span>
          ) : null}
          <Toggle
            label="作息调度"
            checked={enabled}
            onChange={(v) =>
              p((c) => {
                c.Schedule = { ...(c.Schedule ?? {}), Enabled: v };
              })
            }
          />
        </div>
      );
    },
    details: (d, p) => d.Schedule?.Enabled && (
      <span className="tools-details flex flex-wrap items-center gap-x-4 gap-y-3 text-sm">
          <span className="flex flex-wrap items-center gap-1">
            <span style={{ color: "var(--text-muted)" }}>活跃时段</span>
            <TextInput
              value={d.Schedule?.StartTime ?? "09:00"}
              ariaLabel="作息开始时间"
              placeholder="09:00"
              widthClass="w-20"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), StartTime: v };
                })
              }
            />
            <span style={{ color: "var(--text-muted)" }}>至</span>
            <TextInput
              value={d.Schedule?.EndTime ?? "23:30"}
              ariaLabel="作息结束时间"
              placeholder="23:30"
              widthClass="w-20"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), EndTime: v };
                })
              }
            />
          </span>
          <span className="flex flex-wrap items-center gap-1">
            <span style={{ color: "var(--text-muted)" }}>每日上限</span>
            <DecimalField
              value={d.Schedule?.DailyCapHours ?? 6}
              ariaLabel="每日挂机上限小时"
              min={0}
              max={24}
              suffix="小时"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), DailyCapHours: v };
                })
              }
            />
          </span>
          <span className="flex flex-wrap items-center gap-1">
            <span style={{ color: "var(--text-muted)" }}>启停漂移</span>
            <NumberField
              value={d.Schedule?.DriftMinutes ?? 20}
              ariaLabel="漂移分钟"
              min={0}
              max={120}
              suffix="分钟"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), DriftMinutes: v };
                })
              }
            />
          </span>
        </span>
    ),
  },
  {
    id: "prevent-sleep",
    section: "运行计划",
    title: "挂机期间防止电脑休眠",
    desc: "挂机运行期间阻止系统自动休眠（不影响正常息屏）。停止挂机、退出助手或触发「完成后进入睡眠」时自动恢复。",
    keywords: "休眠 睡眠 防休眠 电源 通宵 sleep awake",
    paths: ["PreventSleep"],
    render: (d, p) => (
      <Toggle
        label="挂机期间防止电脑休眠"
        checked={d.PreventSleep ?? false}
        onChange={(v) => p((c) => { c.PreventSleep = v; })}
      />
    ),
  },
  {
    id: "virtual-display-park",
    section: "窗口与后台",
    title: "虚拟显示器后台",
    desc: "在虚拟显示器中运行游戏，需本机控制台会话。首次使用会自动安装签名驱动，正式版不生效。",
    badge: "仅测试版",
    keywords: "虚拟显示器 后台 virtual display",
    paths: ["VirtualDisplayPark.Enabled"],
    render: (d, p) => (
      <Toggle
        label="虚拟显示器后台"
        checked={d.VirtualDisplayPark?.Enabled ?? false}
        onChange={(v) =>
          p((c) => {
            c.VirtualDisplayPark = { ...(c.VirtualDisplayPark ?? {}), Enabled: v };
          })
        }
      />
    ),
  },
  {
    id: "post-match-activity",
    section: "赛后活动任务",
    title: "自动推进周任务",
    desc: "在活动地图上推进周任务并领取奖励。关闭时直接退出地图。",
    keywords: "赛后 活动 任务 周任务 post match activity",
    paths: ["PostMatchActivity.AutoAdvanceWeeklyTasks"],
    render: (d, p) => (
      <Toggle
        label="自动完成（推进）周任务"
        checked={d.PostMatchActivity?.AutoAdvanceWeeklyTasks ?? false}
        onChange={(v) =>
          p((c) => {
            c.PostMatchActivity = { ...(c.PostMatchActivity ?? {}), AutoAdvanceWeeklyTasks: v };
          })
        }
      />
    ),
  },
  // ---- 挂机节奏 F6 ----
  {
    id: "idle-tap",
    section: "挂机节奏",
    title: "比赛中点按间隔",
    desc: "间隔越短，点按越频繁。需要立即响应的操作不受影响。",
    keywords: "点按 间隔 比赛 idle tap",
    paths: ["Timing.IdleTapMinMs", "Timing.IdleTapMaxMs"],
    render: (d, p) => (
      <span className="flex items-center gap-2 text-sm">
        <span style={{ color: "var(--text-muted)" }}>最小</span>
        <NumberField
          value={Math.round((d.Timing?.IdleTapMinMs ?? 1000) / 1000)}
          ariaLabel="比赛中点按间隔下限秒"
          min={0}
          max={30}
          suffix="秒"
          onChange={(v) =>
            p((c) => {
              c.Timing = { ...(c.Timing ?? {}), IdleTapMinMs: v * 1000 };
            })
          }
        />
        <span style={{ color: "var(--text-muted)" }}>最大</span>
        <NumberField
          value={Math.round((d.Timing?.IdleTapMaxMs ?? 4000) / 1000)}
          ariaLabel="比赛中点按间隔上限秒"
          min={0}
          max={30}
          suffix="秒"
          onChange={(v) =>
            p((c) => {
              c.Timing = { ...(c.Timing ?? {}), IdleTapMaxMs: v * 1000 };
            })
          }
        />
      </span>
    ),
  },
  ...recognitionRows,
  // ---- 按键时序（已有） ----
  {
    id: "tap-hold",
    section: "按键时序",
    title: "单键保持时长",
    desc: "每次按键按住的时间。",
    keywords: "按键 保持 时长 tap hold 按住",
    paths: ["Timing.TapHoldMs"],
    render: (d, p) => {
      const current = d.Timing?.TapHoldMs ?? 130;
      const presets = [
        { value: 100, label: "100ms 快" },
        { value: 130, label: "130ms 默认" },
        { value: 180, label: "180ms 稳" },
      ];
      return (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="单键保持时长预设">
            {presets.map((preset) => {
              const active = current === preset.value;
              return (
                <button
                  key={preset.value}
                  type="button"
                  onClick={() => p((c) => { c.Timing = { ...(c.Timing ?? {}), TapHoldMs: preset.value }; })}
                  className="rounded-md px-2.5 py-1 text-xs font-medium transition-colors"
                  style={{
                    background: active
                      ? "color-mix(in srgb, var(--accent) 18%, var(--surface-subtle))"
                      : "var(--surface-subtle)",
                    color: active ? "var(--text-primary)" : "var(--text-secondary)",
                    border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                  }}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
          <NumberField
            value={current}
            ariaLabel="单键保持时长（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                // F3：clamp 不在这里做（NumberField 失焦时才 clamp），
                // 否则逐位输入 130 会被每敲一键截断。
                c.Timing = { ...(c.Timing ?? {}), TapHoldMs: v };
              })
            }
          />
        </div>
      );
    },
  },
  {
    id: "tap-gap",
    section: "按键时序",
    title: "按键间隔",
    desc: "两次按键之间的间隔。",
    keywords: "按键 间隔 tap gap",
    paths: ["Timing.TapGapMs"],
    render: (d, p) => {
      const current = d.Timing?.TapGapMs ?? 220;
      const presets = [
        { value: 180, label: "180ms 快" },
        { value: 220, label: "220ms 默认" },
        { value: 320, label: "320ms 稳" },
      ];
      return (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="按键间隔预设">
            {presets.map((preset) => {
              const active = current === preset.value;
              return (
                <button
                  key={preset.value}
                  type="button"
                  onClick={() => p((c) => { c.Timing = { ...(c.Timing ?? {}), TapGapMs: preset.value }; })}
                  className="rounded-md px-2.5 py-1 text-xs font-medium transition-colors"
                  style={{
                    background: active
                      ? "color-mix(in srgb, var(--accent) 18%, var(--surface-subtle))"
                      : "var(--surface-subtle)",
                    color: active ? "var(--text-primary)" : "var(--text-secondary)",
                    border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                  }}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
          <NumberField
            value={current}
            ariaLabel="按键间隔（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), TapGapMs: v };
              })
            }
          />
        </div>
      );
    },
  },
  // ---- 启动与结束（已有） ----
  {
    id: "auto-close",
    section: "结束行为",
    title: "完成后退出助手",
    desc: "达到目标后退出助手。同时开启最小化到托盘时，优先退出助手。",
    keywords: "关闭 完成 结束 自动 close",
    paths: ["AutoCloseWhenDone"],
    render: (d, p) => (
      <Toggle
        label="完成后退出助手"
        checked={d.AutoCloseWhenDone ?? false}
        onChange={(v) => p((c) => { c.AutoCloseWhenDone = v; })}
      />
    ),
  },
  {
    id: "minimize-tray",
    section: "结束行为",
    title: "结束后最小化到托盘",
    desc: "达到目标后将助手收起到系统托盘。若选择退出助手、睡眠或关机，此项不生效。",
    keywords: "托盘 最小化 结束 tray minimize",
    paths: ["MinimizeToTrayOnDone"],
    render: (d, p) => (
      <Toggle
        label="结束后最小化到托盘"
        checked={d.MinimizeToTrayOnDone ?? false}
        onChange={(v) => p((c) => { c.MinimizeToTrayOnDone = v; })}
      />
    ),
  },
  {
    id: "close-game-done",
    section: "结束行为",
    title: "完成后关闭游戏",
    desc: "达到目标后关闭 eFootball。手动停止挂机不会关闭游戏。",
    keywords: "关闭 游戏 结束 退出 通宵 game close",
    paths: ["CloseGameWhenDone"],
    render: (d, p) => (
      <Toggle
        label="完成后关闭游戏"
        checked={d.CloseGameWhenDone ?? false}
        onChange={(v) => p((c) => { c.CloseGameWhenDone = v; })}
      />
    ),
  },
  {
    id: "power-action-done",
    section: "结束行为",
    title: "完成后电源动作",
    desc: "达到目标后倒计时 60 秒，再让电脑睡眠或关机。请提前保存其他工作。",
    keywords: "关机 睡眠 电源 通宵 完成 结束 shutdown sleep",
    paths: ["PowerActionWhenDone"],
    render: (d, p) => {
      const current = d.PowerActionWhenDone ?? "";
      const options = [
        { value: "", label: "不执行" },
        { value: "sleep", label: "60秒睡眠" },
        { value: "shutdown", label: "60秒关机" },
      ];
      return (
        <div
          className="inline-flex rounded-lg p-0.5"
          style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          role="radiogroup"
          aria-label="完成后电源动作"
        >
          {options.map((opt) => {
            const active = current === opt.value;
            return (
              <button
                key={opt.value || "none"}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => p((c) => { c.PowerActionWhenDone = opt.value; })}
                className="rounded-md px-3 py-1 text-xs font-medium transition-colors"
                style={{
                  background: active
                    ? "color-mix(in srgb, var(--accent) 20%, var(--card))"
                    : "transparent",
                  color: active ? "var(--text-primary)" : "var(--text-secondary)",
                }}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      );
    },
  },
  {
    id: "sleep-on-outage",
    section: "结束行为",
    title: "维护停机后自动睡眠",
    desc: "夜间挂机遇到服务器持续维护或断网被环境守卫自动停机时，倒计时 60 秒后进入睡眠（可随时取消，默认关闭）。",
    keywords: "维护 断网 睡眠 电源 夜间 通宵 outage sleep",
    paths: ["SleepOnOutage"],
    render: (d, p) => (
      <Toggle
        label="维护停机后自动睡眠"
        checked={d.SleepOnOutage ?? false}
        onChange={(v) => p((c) => { c.SleepOnOutage = v; })}
      />
    ),
  },
  {
    id: "config-backup",
    section: "配置管理",
    title: "配置导出与导入",
    desc: "导出文件不含 Webhook 地址和监控令牌。导入会先备份当前配置，再替换设置并保留本机地址和令牌。",
    keywords: "导出 导入 备份 迁移 配置 json backup export import",
    render: () => <ConfigBackupControl {...transfer} />,
  },
];
