import type { AppConfig } from "../../api";
import { LanPanel } from "../../components/LanPanel";
import { Checkbox, GhostButton, NumberField } from "../../components/ui";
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
        return (
          <div className="flex w-full min-w-0 max-w-[680px] flex-col items-start gap-3">
            <span className="flex flex-wrap items-end gap-2">
              <label
                className="flex flex-col gap-1 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                Webhook URL
                <TextInput
                  value={n.WebhookUrl ?? ""}
                  ariaLabel="Webhook URL"
                  placeholder="Webhook URL（留空不发送）"
                  widthClass="w-72 max-w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), WebhookUrl: v };
                    })
                  }
                />
              </label>
              <label
                className="flex flex-col gap-1 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                实例名
                <TextInput
                  value={n.InstanceName ?? ""}
                  ariaLabel="实例名"
                  placeholder="用于区分多个实例"
                  widthClass="w-44 max-w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), InstanceName: v };
                    })
                  }
                />
              </label>
            </span>
            <div className="space-y-2">
              <div className="text-xs font-medium">推送事件</div>
              <div className="flex flex-wrap gap-x-3 gap-y-2">
                {sw("OnStop", "停止时推送")}
                {sw("OnError", "异常时推送")}
                {sw("OnMatchDone", "每场完成推送")}
                {sw("OnMaxLevel", "满级检出推送")}
                {sw("OnWarnLog", "警告日志推送")}
                {sw("OnRunningSummary", "运行摘要推送")}
              </div>
              <label className="flex cursor-pointer items-center gap-1.5 text-sm">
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
            <span className="flex flex-wrap items-center gap-2 text-sm" style={{ color: "var(--text-secondary)" }}>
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
            <span className="flex flex-wrap items-center gap-2">
              <GhostButton
                disabled={notifyBusy}
                onClick={() => void onNotifyTest(d)}
              >
                {notifyBusy ? "发送中…" : "测试发送"}
              </GhostButton>
              <GhostButton
                disabled={notifyBusy}
                onClick={() => void onSystemNotifyTest(d)}
              >
                {notifyBusy ? "发送中…" : "测试系统通知"}
              </GhostButton>
            </span>
            {notifyMsg ? (
                <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
                  {notifyMsg}
                </span>
              ) : (
                <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-muted)" }}>
                  Webhook 按当前输入测试，不会保存设置。系统通知按已保存的配置测试。
                </span>
              )}
            <details className="w-full rounded-lg border border-[var(--border)] px-3 py-2 text-xs leading-5"
              style={{ color: "var(--text-secondary)" }}>
              <summary className="cursor-pointer font-medium">支持的平台与发送规则</summary>
              <ul className="mt-2 list-disc space-y-1 pl-4">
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
