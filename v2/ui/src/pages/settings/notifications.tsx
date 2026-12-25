import type { AppConfig } from "../../api";
import { LanPanel } from "../../components/LanPanel";
import { Checkbox, GhostButton, InlineNotice, NumberField } from "../../components/ui";
import type { RowDef } from "./helpers";
import { TextInput } from "./fields";

interface Context {
  notifyBusy: boolean;
  notifyMsg: string | null;
  onNotifyTest: (d: AppConfig) => Promise<void>;
  onSystemNotifyTest: (d: AppConfig) => Promise<void>;
  saveIfDirtyRef: { current: () => Promise<boolean> };
}

export function notificationsRows({
  notifyBusy,
  notifyMsg,
  onNotifyTest,
  onSystemNotifyTest,
  saveIfDirtyRef,
}: Context): RowDef[] {
  return [
    // ---- 通知 F13 ----
    {
      id: "notify",
      section: "通知与远程监控",
      title: "Webhook 通知",
      stack: true,
      desc: "把选中的挂机事件推送到聊天工具。地址留空就不发送 Webhook；改动在下次开始挂机时生效。",
      keywords: "通知 webhook 推送 远程 监控 notify Server酱 PushPlus 企微 飞书 钉钉 GET POST JSON 系统通知 每日上限",
      paths: [
        "Notify.WebhookUrl", "Notify.InstanceName", "Notify.OnStop", "Notify.OnError",
        "Notify.OnMatchDone", "Notify.OnMaxLevel", "Notify.OnWarnLog",
        "Notify.OnRunningSummary", "Notify.SummaryIntervalMinutes",
        "Notify.DailySendLimit", "Notify.MergeMinutes", "Notify.SystemNotifications",
      ],
      render: (d, p) => {
        const n = d.Notify ?? {};
        const sw = (
          key: "OnStop" | "OnError" | "OnMatchDone" | "OnMaxLevel" | "OnWarnLog" | "OnRunningSummary",
          label: string,
        ) => (
          <label className="flex cursor-pointer items-center gap-1.5 text-sm">
            <Checkbox
              checked={(n[key] as boolean | undefined) ?? false}
              onChange={(v) =>
                p((c) => {
                  c.Notify = { ...(c.Notify ?? {}), [key]: v };
                })
              }
              label={label}
            />
            {label}
          </label>
        );
        const hasWebhook = Boolean((n.WebhookUrl ?? "").trim());
        const badge = hasWebhook
          ? { label: "Webhook 已配置", color: "var(--success)" }
          : (n.SystemNotifications ?? true)
            ? { label: "仅系统通知", color: "var(--text-muted)" }
            : { label: "未启用通知", color: "var(--text-muted)" };
        return (
          <div className="surface-stat flex w-full min-w-0 max-w-[56rem] flex-col gap-3 rounded-xl p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-semibold">推送通道</span>
                <span
                  className="rounded-full px-2 py-0.5 text-xs font-medium"
                  style={{
                    color: badge.color,
                    border: `1px solid ${badge.color}`,
                    background: "var(--surface-subtle)",
                  }}
                >
                  {badge.label}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <GhostButton small disabled={notifyBusy} onClick={() => void onNotifyTest(d)}>
                  {notifyBusy ? "发送中…" : "测试发送"}
                </GhostButton>
                <GhostButton small disabled={notifyBusy} onClick={() => void onSystemNotifyTest(d)}>
                  {notifyBusy ? "发送中…" : "测试系统通知"}
                </GhostButton>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <label
                className="flex flex-col gap-1 rounded-lg px-3 py-2 text-[11px]"
                style={{ color: "var(--text-muted)", background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
              >
                Webhook URL
                <TextInput
                  value={n.WebhookUrl ?? ""}
                  ariaLabel="Webhook URL"
                  placeholder="Webhook URL（留空不发送）"
                  widthClass="w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), WebhookUrl: v };
                    })
                  }
                />
              </label>
              <label
                className="flex flex-col gap-1 rounded-lg px-3 py-2 text-[11px]"
                style={{ color: "var(--text-muted)", background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
              >
                实例名
                <TextInput
                  value={n.InstanceName ?? ""}
                  ariaLabel="实例名"
                  placeholder="用于区分多个实例"
                  widthClass="w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), InstanceName: v };
                    })
                  }
                />
              </label>
            </div>

            <div
              className="space-y-2 rounded-lg px-3 py-2.5"
              style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
            >
              <div className="text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>推送事件</div>
              <div className="flex flex-wrap gap-x-4 gap-y-2">
                {sw("OnStop", "停止时推送")}
                {sw("OnError", "异常时推送")}
                {sw("OnMatchDone", "每场完成推送")}
                {sw("OnMaxLevel", "满级检出推送")}
                {sw("OnWarnLog", "警告日志推送")}
                {sw("OnRunningSummary", "运行摘要推送")}
              </div>
              <label className="flex cursor-pointer items-center gap-1.5 pt-1 text-sm">
                <Checkbox
                  checked={n.SystemNotifications ?? true}
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), SystemNotifications: v };
                    })
                  }
                  label="系统通知"
                />
                系统通知
                <span className="text-xs" style={{ color: "var(--text-muted)" }}>不填 Webhook 也能提醒</span>
              </label>
            </div>

            <div className="flex flex-wrap items-center gap-3 text-xs" style={{ color: "var(--text-secondary)" }}>
              <span className="flex items-center gap-1.5">
                合并
                <NumberField
                  value={n.MergeMinutes ?? 5}
                  ariaLabel="同类事件合并分钟"
                  min={0}
                  max={60}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), MergeMinutes: v };
                    })
                  }
                />
              </span>
              <span className="flex items-center gap-1.5">
                每日上限
                <NumberField
                  value={n.DailySendLimit ?? 50}
                  ariaLabel="每日推送上限条数"
                  min={0}
                  max={1000}
                  suffix="条"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), DailySendLimit: v };
                    })
                  }
                />
              </span>
              <span className="flex items-center gap-1.5">
                摘要间隔
                <NumberField
                  value={n.SummaryIntervalMinutes ?? 60}
                  ariaLabel="运行摘要间隔分钟"
                  min={1}
                  max={1440}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), SummaryIntervalMinutes: v };
                    })
                  }
                />
              </span>
            </div>

            {notifyMsg ? (
              <InlineNotice level={notifyMsg.includes("失败") ? "warn" : "info"}>
                <span className="[overflow-wrap:anywhere]">{notifyMsg}</span>
              </InlineNotice>
            ) : (
              <p className="text-xs" style={{ color: "var(--text-muted)" }}>
                Webhook 按当前输入测试，不会保存设置。系统通知按已保存的配置测试。
              </p>
            )}

            <details className="border-t pt-2.5 text-xs leading-5" style={{ borderColor: "var(--border)", color: "var(--text-secondary)" }}>
              <summary className="cursor-pointer select-none font-medium">支持的平台与发送规则</summary>
              <ul className="mt-1.5 list-disc space-y-1 pl-4">
                <li>Server酱、PushPlus：可用 GET 占位符，例如 <code>{"{msg}"}</code> 或 <code>{"{title}/{body}/{instance}"}</code>。</li>
                <li>飞书、钉钉：没有占位符时默认发送 POST JSON。企业微信机器人地址会自动使用企微格式。</li>
                <li>免费通道可能限制发送次数，可用「合并」和「每日上限」控制频率。</li>
                <li>系统通知使用系统原生提醒，包含开始、停止、异常、完赛和满级；开始提醒每次运行只发一次。</li>
              </ul>
            </details>
          </div>
        );
      },
    },
    // ---- 局域网监控 F14（第四波；服务由后端 lan_server.rs 提供） ----
    {
      id: "lan",
      section: "通知与远程监控",
      title: "局域网监控",
      stack: true,
      desc: "手机和电脑连同一网络，即可查看运行状态、对局和日志。开启并保存后，下次挂机会自动启动监控。",
      keywords: "局域网 LAN 监控 手机 远程 monitor",
      paths: ["Monitor.Enabled", "Monitor.Port", "Monitor.Token"],
      render: (d, p) => (
        <LanPanel
          monitor={d.Monitor}
          onPatch={(fn) =>
            p((c) => {
              c.Monitor = fn({ ...(c.Monitor ?? {}) });
            })
          }
          onSaveBeforeStart={() => saveIfDirtyRef.current()}
        />
      ),
    },
  ];
}
