import { useRef, useState } from "react";
import { exportConfigSanitized, friendlyInvokeError, importConfigJson } from "../../api";
import { recognitionRows } from "./recognition";
import { GhostButton, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { DecimalField, Select, TextInput } from "./fields";

function ConfigBackupControl() {
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  const handleExport = async () => {
    setBusy(true);
    try {
      const json = await exportConfigSanitized();
      const blob = new Blob([json], { type: "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = "efootball-bot-config-sanitized.json";
      a.click();
      URL.revokeObjectURL(url);
      setMsg("已导出脱敏配置（Webhook 与 LAN 令牌已自动清除）");
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleImport = async (file: File) => {
    setBusy(true);
    try {
      const text = await file.text();
      const res = await importConfigJson(text);
      setMsg(res.message);
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
      if (fileRef.current) fileRef.current.value = "";
    }
  };

  return (
    <span className="flex min-w-0 max-w-full flex-col items-end gap-1.5">
      <span className="flex flex-wrap items-center justify-end gap-2">
        <GhostButton disabled={busy} onClick={() => void handleExport()}>
          导出脱敏配置
        </GhostButton>
        <GhostButton disabled={busy} onClick={() => fileRef.current?.click()}>
          导入配置
        </GhostButton>
        <input
          ref={fileRef}
          type="file"
          accept=".json,application/json"
          className="hidden"
          onChange={(e) => {
            const f = e.target.files?.[0];
            if (f) void handleImport(f);
          }}
        />
      </span>
      {msg && (
        <span className="max-w-xs break-all text-right text-xs" style={{ color: "var(--text-muted)" }}>
          {msg}
        </span>
      )}
    </span>
  );
}

export const generalRows: RowDef[] = [
  // ---- 重要设定 F1–F5 ----
  {
    id: "background-parking",
    section: "重要设定",
    title: "后台停靠",
    desc: "挂机时窗口整体移出屏幕，停止时自动还原（异常退出下次启动也会还原）。",
    badge: "建议保持",
    warn: "全屏模式无法移出，请用无边框窗口",
    keywords: "后台 停靠 移出屏幕 透明穿透 background parking",
    paths: ["BackgroundParking.Enabled", "BackgroundParking.TransparentClickThrough"],
    render: (d, p) => (
      <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
        <Toggle
          label="后台停靠"
          checked={d.BackgroundParking?.Enabled ?? true}
          onChange={(v) =>
            p((c) => {
              c.BackgroundParking = { ...(c.BackgroundParking ?? {}), Enabled: v };
            })
          }
        />
        {(d.BackgroundParking?.Enabled ?? true) && (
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
        )}
      </span>
    ),
  },
  {
    id: "menu-input-pace",
    section: "重要设定",
    title: "按键模式",
    desc: "丝滑（默认）保持原速度。稳定在菜单按键松开后多等 100 毫秒，不影响比赛中按键。",
    keywords: "丝滑 稳定 低帧率 按键 间隔 菜单",
    paths: ["Timing.MenuInputPace"],
    render: (d, p) => (
      <Select
        value={d.Timing?.MenuInputPace ?? "Smooth"}
        ariaLabel="按键模式"
        options={[
          { value: "Smooth", label: "丝滑（默认）" },
          { value: "Stable", label: "稳定" },
        ]}
        onChange={(v) => {
          if (v !== "Smooth" && v !== "Stable") return;
          p((c) => {
            c.Timing = { ...(c.Timing ?? {}), MenuInputPace: v };
          });
        }}
      />
    ),
  },
  {
    id: "compat-mode",
    section: "重要设定",
    title: "兼容模式",
    desc: "老电脑、集显或低帧率（30 帧）挂机时开启：难度确认等页面转换核验等待更久，避免误判停机。核验成功即提前退出，快机开不开都不影响速度。",
    keywords: "兼容 老电脑 集显 低帧率 30帧 省电 慢机 compat",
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
    section: "重要设定",
    title: "拟人节奏：按键时长/间隔对数正态随机化",
    desc: "按键时长/间隔按真人节奏随机化，并随机插入「犹豫」停顿，消除恒定节奏这一机器签名。",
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
    section: "重要设定",
    title: "作息调度",
    stack: true,
    desc: "只在活跃时段挂机，每日累计到上限自动休息；启停时间每日随机漂移，运行中会随机短暂离开。支持跨午夜时段（如 22:00–02:00）；到点自动暂停/恢复，无需人工干预。",
    badge: "建议开启",
    keywords: "作息 调度 时间 上限 漂移 schedule 休息",
    paths: ["Schedule.Enabled", "Schedule.StartTime", "Schedule.EndTime", "Schedule.DailyCapHours", "Schedule.DriftMinutes"],
    render: (d, p) => (
      <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
        <Toggle
          label="作息调度"
          checked={d.Schedule?.Enabled ?? false}
          onChange={(v) =>
            p((c) => {
              c.Schedule = { ...(c.Schedule ?? {}), Enabled: v };
            })
          }
        />
        <span className="flex flex-wrap items-center gap-x-3 gap-y-2 text-sm">
          <span className="flex items-center gap-1">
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
          <span className="flex items-center gap-1">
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
          <span className="flex items-center gap-1">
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
      </span>
    ),
  },
  {
    id: "virtual-display-park",
    section: "重要设定",
    title: "虚拟显示器后台",
    desc: (
      <>
        游戏跑在
        <span style={{ color: "var(--warn)" }}>控制台会话</span>
        （非远程登录，游戏不拒绝），渲染/捕获/手柄全部正常，物理屏幕完全看不到。
        仅测试版构建生效，正式版忽略该项；首次使用需安装 WHQL 签名的虚拟显示器驱动（自动静默安装）。
      </>
    ),
    descText:
      "游戏跑在控制台会话（非远程登录，游戏不拒绝），渲染/捕获/手柄全部正常，物理屏幕完全看不到。仅测试版构建生效，正式版忽略该项；首次使用需安装 WHQL 签名的虚拟显示器驱动（自动静默安装）。",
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
    title: "自动完成（推进）周任务",
    desc: "开启后在活动地图上按 Y 回初始位置 → ↑ → 下一步，循环左侧小图标旁的数字次数并领取奖励后退出；关闭（默认）时只执行退出（→ 下一步），不推进任何任务。",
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
    desc: "越小点得越勤，越大越像真人；必须立即响应的按钮不受影响。",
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
    render: (d, p) => (
      <NumberField
        value={d.Timing?.TapHoldMs ?? 130}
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
    ),
  },
  {
    id: "tap-gap",
    section: "按键时序",
    title: "按键间隔",
    desc: "两次按键之间的间隔。",
    keywords: "按键 间隔 tap gap",
    paths: ["Timing.TapGapMs"],
    render: (d, p) => (
      <NumberField
        value={d.Timing?.TapGapMs ?? 220}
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
    ),
  },
  // ---- 启动与结束（已有） ----
  {
    id: "auto-close",
    section: "结束行为",
    title: "完成后自动关闭",
    desc: "挂机全部完成后自动关闭程序。",
    keywords: "关闭 完成 结束 自动 close",
    paths: ["AutoCloseWhenDone"],
    render: (d, p) => (
      <Toggle
        label="完成后自动关闭"
        checked={d.AutoCloseWhenDone ?? false}
        onChange={(v) => p((c) => { c.AutoCloseWhenDone = v; })}
      />
    ),
  },
  {
    id: "minimize-tray",
    section: "结束行为",
    title: "结束后最小化到托盘",
    desc: "达标停机后将窗口最小化到系统托盘。",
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
    desc: "挂机达标自动停止后，顺带关闭 eFootball 游戏进程。",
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
    desc: "挂机达标自动停止后执行 60 秒倒计时睡眠或关机（关机倒计时内可用 shutdown /a 取消）。",
    keywords: "关机 睡眠 电源 通宵 完成 结束 shutdown sleep",
    paths: ["PowerActionWhenDone"],
    render: (d, p) => (
      <Select
        value={d.PowerActionWhenDone ?? ""}
        ariaLabel="完成后电源动作"
        options={[
          { value: "", label: "不执行" },
          { value: "sleep", label: "完成后 60 秒进入睡眠" },
          { value: "shutdown", label: "完成后 60 秒自动关机" },
        ]}
        onChange={(v) => p((c) => { c.PowerActionWhenDone = String(v); })}
      />
    ),
  },
  {
    id: "config-backup",
    section: "结束行为",
    title: "配置导出与导入",
    desc: "导出配置会自动清除 Webhook 与 LAN 令牌方便换机或分享；导入时会校验格式、备份旧配置并保留本机私密字段。",
    keywords: "导出 导入 备份 迁移 配置 json backup export import",
    render: () => <ConfigBackupControl />,
  },
];
