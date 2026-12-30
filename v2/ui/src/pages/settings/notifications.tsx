import type { AppConfig } from "../../api";
import { LanPanel } from "../../components/LanPanel";
import { GhostButton, InlineNotice, NumberField, Toggle } from "../../components/ui";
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
      title: "消息推送",
      stack: true,
      desc: "把挂机事件推送到聊天工具或系统通知。Webhook 地址留空时仅使用系统通知；改动在下次开始挂机生效。",
      keywords: "通知 webhook 推送 远程 监控 notify Server酱 PushPlus 企微 飞书 钉钉 GET POST JSON 系统通知 每日上限",
      paths: [
        "Notify.WebhookUrl", "Notify.InstanceName", "Notify.OnStop", "Notify.OnError",
        "Notify.OnMatchDone", "Notify.OnMaxLevel", "Notify.OnWarnLog",
        "Notify.OnRunningSummary", "Notify.SummaryIntervalMinutes",
        "Notify.DailySendLimit", "Notify.MergeMinutes", "Notify.SystemNotifications",
      ],
      render: (d, p) => {
        const n = d.Notify ?? {};
        const events: {
          key: "OnStop" | "OnError" | "OnMatchDone" | "OnMaxLevel" | "OnWarnLog" | "OnRunningSummary";
          label: string;
        }[] = [
          { key: "OnStop", label: "停止时" },
          { key: "OnError", label: "异常时" },
          { key: "OnMatchDone", label: "每场完成" },
          { key: "OnMaxLevel", label: "满级检出" },
          { key: "OnWarnLog", label: "警告日志" },
          { key: "OnRunningSummary", label: "运行摘要" },
        ];
        const hasWebhook = Boolean((n.WebhookUrl ?? "").trim());
        const badge = hasWebhook
          ? { label: "Webhook 已配置", color: "var(--success)" }
          : (n.SystemNotifications ?? true)
            ? { label: "仅系统通知", color: "var(--text-secondary)" }
            : { label: "未启用通知", color: "var(--text-muted)" };
        return (
          <div className="apple-group w-full min-w-0">
            <div className="apple-row">
              <span
                className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium"
                style={{
                  color: badge.color,
                  border: "1px solid var(--border)",
                  background: "var(--side-left)",
                }}
              >
                <span
                  aria-hidden="true"
                  className="h-1.5 w-1.5 shrink-0 rounded-full"
                  style={{ background: badge.color }}
                />
                {badge.label}
              </span>
              <div className="flex flex-wrap items-center gap-2">
                <GhostButton small disabled={notifyBusy} onClick={() => void onNotifyTest(d)}>
                  {notifyBusy ? "发送中…" : "测试推送"}
                </GhostButton>
                <GhostButton small disabled={notifyBusy} onClick={() => void onSystemNotifyTest(d)}>
                  {notifyBusy ? "发送中…" : "测试系统通知"}
                </GhostButton>
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <label htmlFor="notify-webhook-url" className="shrink-0 text-[13.5px] font-medium">
                Webhook 地址
              </label>
              <div className="min-w-[14rem] max-w-md flex-1">
                <TextInput
                  value={n.WebhookUrl ?? ""}
                  ariaLabel="Webhook URL"
                  placeholder="留空不发送 Webhook"
                  widthClass="w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), WebhookUrl: v };
                    })
                  }
                />
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <span className="shrink-0 text-[13.5px] font-medium">实例名称</span>
              <div className="min-w-[12rem] max-w-xs flex-1">
                <TextInput
                  value={n.InstanceName ?? ""}
                  ariaLabel="实例名"
                  placeholder="选填，区分多台设备"
                  widthClass="w-full"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), InstanceName: v };
                    })
                  }
                />
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <div className="min-w-0">
                <div className="text-[13.5px] font-medium">系统通知</div>
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  不填 Webhook 也能弹窗提醒
                </div>
              </div>
              <Toggle
                label="系统通知"
                checked={n.SystemNotifications ?? true}
                onChange={(v) =>
                  p((c) => {
                    c.Notify = { ...(c.Notify ?? {}), SystemNotifications: v };
                  })
                }
              />
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <span className="shrink-0 text-[13.5px] font-medium">推送事件</span>
              <div className="flex flex-wrap items-center justify-end gap-1.5" role="group" aria-label="推送事件">
                {events.map(({ key, label }) => {
                  const active = (n[key] as boolean | undefined) ?? false;
                  return (
                    <button
                      key={key}
                      type="button"
                      aria-pressed={active}
                      onClick={() =>
                        p((c) => {
                          c.Notify = { ...(c.Notify ?? {}), [key]: !active };
                        })
                      }
                      className="h-7 cursor-pointer rounded-full px-3 text-xs font-medium transition-all duration-150 active:scale-95"
                      style={{
                        background: active
                          ? "color-mix(in srgb, var(--accent) 18%, var(--surface-elevated))"
                          : "var(--side-left)",
                        color: active ? "var(--text-primary)" : "var(--text-secondary)",
                        border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                      }}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <span className="shrink-0 text-[13.5px] font-medium">发送频率</span>
              <div className="flex flex-wrap items-center justify-end gap-x-3 gap-y-2 text-xs" style={{ color: "var(--text-secondary)" }}>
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
            </div>

            {notifyMsg ? (
              <>
                <div className="apple-divider" />
                <div className="px-4 py-2.5">
                  <InlineNotice level={notifyMsg.includes("失败") ? "warn" : "info"}>
                    <span className="[overflow-wrap:anywhere]">{notifyMsg}</span>
                  </InlineNotice>
                </div>
              </>
            ) : null}

            <div className="apple-divider" />
            <div className="px-4 py-2.5 text-xs" style={{ color: "var(--text-muted)" }}>
              <details className="leading-5" style={{ color: "var(--text-secondary)" }}>
                <summary className="cursor-pointer select-none font-medium">
                  支持的平台与测试说明
                </summary>
                <ul className="mt-1.5 list-disc space-y-1 pl-4">
                  <li>Webhook 按当前输入测试（不会自动保存）；系统通知按已保存配置测试。</li>
                  <li>Server酱、PushPlus：可用 GET 占位符，例如 <code>{"{msg}"}</code> 或 <code>{"{title}/{body}/{instance}"}</code>。</li>
                  <li>飞书、钉钉无占位符时默认发送 POST JSON；企微机器人自动使用企微格式。</li>
                  <li>系统通知包含开始、停止、异常、完赛和满级，开始提醒每次运行只发一次。</li>
                </ul>
              </details>
            </div>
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
      desc: "手机和电脑连同一网络即可查看状态、对局和日志。开启并保存后，下次挂机会自动启动。",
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
