import { useState } from "react";
import { friendlyInvokeError, openPath, openUrl, pickDir } from "../../api";
import type { PadBackendStatus } from "../../api";
import { AccentButton, GhostButton, InlineNotice, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { TextInput } from "./fields";
import { viiperPresentation, visiblePadStatus } from "./padPresentation";

const DRIVER = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev/drivers/usbip-win2/0.9.8.1/USBip-0.9.8.1-x64.exe";
const DRIVER_SOURCE = "https://github.com/vadimgrn/usbip-win2/releases/tag/v.0.9.8.1";
const VIIPER = "https://github.com/Alia5/VIIPER/releases/tag/v0.10.1";

interface Context {
  padStatus: PadBackendStatus | null;
  padMsg: string | null;
  padBusy: string | null;
  gameDir: string;
  setGameDir: (value: string) => void;
  setPadBusy: (value: string | null) => void;
  setPadMsg: (value: string | null) => void;
  loadPadStatus: () => Promise<void>;
  onProxyInstall: () => Promise<void>;
  onProxyRemove: () => Promise<void>;
}

function StatusBadge({ label, color }: { label: string; color: string }) {
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium"
      style={{
        color,
        border: `1px solid color-mix(in srgb, ${color} 55%, var(--border))`,
        background: `color-mix(in srgb, ${color} 10%, var(--surface-subtle))`,
      }}
    >
      <span
        className="h-1.5 w-1.5 shrink-0 rounded-full"
        style={{ background: color }}
        aria-hidden="true"
      />
      {label}
    </span>
  );
}

function ModeCard({
  active,
  title,
  badge,
  desc,
  onSelect,
}: {
  active: boolean;
  title: string;
  badge: string;
  desc: string;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={active}
      onClick={onSelect}
      className="flex min-w-0 flex-col items-start gap-1 rounded-xl p-3.5 text-left transition-colors outline-none"
      style={{
        background: active
          ? "color-mix(in srgb, var(--accent) 14%, var(--surface-subtle))"
          : "var(--surface-subtle)",
        border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
      }}
    >
      <div className="flex w-full items-center justify-between gap-2">
        <span className="flex items-center gap-2 text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
          <span
            className="flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-full border"
            style={{ borderColor: active ? "var(--accent)" : "var(--text-muted)" }}
            aria-hidden="true"
          >
            {active ? (
              <span className="h-2 w-2 rounded-full" style={{ background: "var(--accent)" }} />
            ) : null}
          </span>
          {title}
        </span>
        <span
          className="shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium"
          style={{
            color: active ? "var(--accent)" : "var(--text-muted)",
            background: active
              ? "color-mix(in srgb, var(--accent) 14%, transparent)"
              : "transparent",
            border: "1px solid var(--border)",
          }}
        >
          {badge}
        </span>
      </div>
      <span className="pl-5 text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
        {desc}
      </span>
    </button>
  );
}

function levelColor(level: "info" | "success" | "warn" | "error") {
  switch (level) {
    case "success": return "var(--success)";
    case "warn": return "var(--warn)";
    case "error": return "var(--danger)";
    default: return "var(--text-secondary)";
  }
}

function Panel({
  c,
  backend,
}: {
  c: Context;
  backend: "XInputProxy" | "Viiper";
}) {
  const [dirEditorOpen, setDirEditorOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const status = visiblePadStatus(backend, c.padStatus);
  const busy = c.padBusy !== null;

  const refresh = () => {
    c.setPadBusy("status");
    c.setPadMsg(null);
    void c.loadPadStatus().finally(() => c.setPadBusy(null));
  };
  const link = (url: string) => {
    c.setPadMsg(null);
    void openUrl(url).catch((err) => c.setPadMsg(friendlyInvokeError(err)));
  };
  const openGameDir = (dir: string) => {
    c.setPadMsg(null);
    void openPath(dir, false).catch((err) => c.setPadMsg(friendlyInvokeError(err)));
  };
  const browse = () => {
    c.setPadBusy("browse");
    c.setPadMsg(null);
    void pickDir(c.gameDir.trim() || status?.game_dir || undefined)
      .then((r) => { c.setGameDir(r.path); c.setPadMsg("已选目录：" + r.path); })
      .catch((err) => {
        const msg = friendlyInvokeError(err);
        if (!msg.includes("未选择目录")) c.setPadMsg(msg);
      })
      .finally(() => c.setPadBusy(null));
  };
  const refreshButton = (
    <GhostButton small disabled={busy} onClick={refresh}>
      {c.padBusy === "status" ? "正在检测…" : "重新检测"}
    </GhostButton>
  );

  if (backend === "Viiper") {
    const display = viiperPresentation(status?.viiper_state);
    const badgeColor = levelColor(display.level);
    return (
      <div
        className="surface-stat min-w-0 space-y-3 rounded-xl p-4"
        aria-label="VIIPER 虚拟手柄"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="flex min-w-0 items-stretch gap-2.5">
            <span className="w-1 shrink-0 self-stretch rounded-full" style={{ background: badgeColor }} aria-hidden="true" />
            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <StatusBadge label={display.title} color={badgeColor} />
              </div>
              <p className="text-sec text-xs leading-5">
                USB/IP 虚拟 Xbox 360 手柄，占用玩家 1。
              </p>
            </div>
          </div>
          {refreshButton}
        </div>

        {status?.message && status.viiper_state !== "unsupported" ? (
          <InlineNotice level={display.level}>
            <div className="min-w-0 [overflow-wrap:anywhere]">{status.message}</div>
          </InlineNotice>
        ) : null}

        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
          <div className="flex flex-wrap items-center gap-2">
            {display.showDriverDownload ? (
              <>
                <AccentButton onClick={() => link(DRIVER)}>下载 USB/IP 驱动</AccentButton>
                <GhostButton small onClick={() => link(DRIVER_SOURCE)}>官方备用下载</GhostButton>
              </>
            ) : null}
          </div>
          <GhostButton small onClick={() => link(VIIPER)}>查看 VIIPER 项目</GhostButton>
        </div>

        {c.padMsg ? (
          <p role="status" className="text-sec text-xs [overflow-wrap:anywhere]">{c.padMsg}</p>
        ) : null}
      </div>
    );
  }

  const needsInstall = !status || !status.proxy_installed || Boolean(status.proxy_outdated_reason);
  const badge = !status
    ? { label: "检测中…", color: "var(--text-muted)" }
    : status.proxy_outdated_reason
      ? { label: "需要更新代理", color: "var(--warn)" }
      : status.proxy_installed && status.proxy_loaded === true
        ? { label: "已就绪 · 游戏已加载", color: "var(--success)" }
        : status.proxy_installed && status.game_running
          ? { label: "已投放 · 需重启游戏", color: "var(--warn)" }
          : status.proxy_installed
            ? { label: "已投放", color: "var(--success)" }
            : { label: "未投放", color: "var(--text-muted)" };

  const hint = !status
    ? "正在读取代理状态…"
    : status.proxy_outdated_reason
      ? "检测到旧版本代理文件，请点击「更新代理」并重启游戏。"
      : status.proxy_installed && status.proxy_loaded === true
        ? "当前游戏进程已加载代理，可以直接开始挂机。"
        : status.proxy_installed && status.game_running
          ? "投放或替换后，请重启 eFootball 使新代理生效。"
          : status.proxy_installed
            ? "代理已就绪，启动 eFootball 后将自动加载。"
            : "点击「投放代理」将 XInput 代理写入游戏目录，无需创建系统虚拟手柄。";

  const effectiveDir = c.gameDir.trim() || status?.game_dir || "";
  const showDirEditor = dirEditorOpen || Boolean(c.gameDir.trim()) || Boolean(status && !status.game_dir);

  return (
    <div
      className="surface-stat min-w-0 space-y-3 rounded-xl p-4"
      aria-label="XInput 进程内代理"
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 items-stretch gap-2.5">
          <span className="w-1 shrink-0 self-stretch rounded-full" style={{ background: badge.color }} aria-hidden="true" />
          <div className="min-w-0 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <StatusBadge label={badge.label} color={badge.color} />
            </div>
            <p className="text-sec text-xs leading-5" role="status">{hint}</p>
          </div>
        </div>
        {refreshButton}
      </div>

      {status?.proxy_outdated_reason ? (
        <InlineNotice level="warn">{status.proxy_outdated_reason}</InlineNotice>
      ) : status && !status.proxy_installed && status.message ? (
        <InlineNotice level="warn">{status.message}</InlineNotice>
      ) : null}

      {status ? (
        <div
          className="divide-y rounded-lg text-xs"
          style={{
            background: "var(--surface-subtle)",
            border: "1px solid var(--border)",
            borderColor: "var(--border)",
          }}
        >
          <div className="flex min-w-0 items-center gap-3 px-3 py-2">
            <span className="w-14 shrink-0" style={{ color: "var(--text-muted)" }}>代理副本</span>
            <span className="min-w-0 flex-1 truncate font-medium" title={status.program_proxy}>
              {status.program_proxy}
            </span>
          </div>
          <div
            className="flex min-w-0 items-center gap-3 px-3 py-2"
            style={{ borderColor: "var(--border)" }}
          >
            <span className="w-14 shrink-0" style={{ color: "var(--text-muted)" }}>游戏目录</span>
            <span
              className="min-w-0 flex-1 truncate font-mono"
              title={effectiveDir || undefined}
            >
              {effectiveDir || "未自动定位"}
            </span>
            <button
              type="button"
              onClick={() => setDirEditorOpen((prev) => !prev)}
              className="shrink-0 rounded px-1.5 py-0.5 text-[11px] font-medium transition-colors hover:bg-white/10"
              style={{ color: "var(--accent)" }}
            >
              {showDirEditor && !c.gameDir.trim() && status.game_dir ? "收起" : "更改目录"}
            </button>
          </div>
        </div>
      ) : null}

      {showDirEditor ? (
        <div className="space-y-1.5 rounded-lg p-2.5" style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}>
          <label className="block text-[11px]" style={{ color: "var(--text-muted)" }}>
            自定义游戏目录（留空自动定位）
          </label>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <TextInput
              value={c.gameDir}
              onChange={c.setGameDir}
              ariaLabel="游戏目录（手动输入）"
              placeholder="留空自动定位 Steam 游戏目录"
              widthClass="min-w-0 grow basis-44"
            />
            <GhostButton small disabled={busy} onClick={browse}>
              {c.padBusy === "browse" ? "选择中…" : "浏览…"}
            </GhostButton>
            {c.gameDir.trim() ? (
              <GhostButton small disabled={busy} onClick={() => { c.setGameDir(""); setDirEditorOpen(false); }}>
                恢复自动定位
              </GhostButton>
            ) : null}
          </div>
        </div>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
        <div className="flex flex-wrap items-center gap-2">
          {needsInstall ? (
            <AccentButton disabled={busy} onClick={() => void c.onProxyInstall()}>
              {c.padBusy === "install" ? "投放中…" : status?.proxy_outdated_reason ? "更新代理" : "投放代理"}
            </AccentButton>
          ) : (
            <GhostButton small disabled={busy} onClick={() => void c.onProxyInstall()}>
              {c.padBusy === "install" ? "投放中…" : "重新投放"}
            </GhostButton>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {effectiveDir ? (
            <GhostButton small disabled={busy} onClick={() => openGameDir(effectiveDir)}>
              打开目录
            </GhostButton>
          ) : null}
          <button
            type="button"
            disabled={busy || !status?.proxy_installed}
            onClick={() => void c.onProxyRemove()}
            className="h-8 rounded-lg px-3 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-45"
            style={{
              color: !busy && status?.proxy_installed ? "var(--danger)" : "var(--text-muted)",
              background: "var(--surface-subtle)",
              border: "1px solid var(--border)",
            }}
          >
            {c.padBusy === "remove" ? "撤回中…" : "撤回代理"}
          </button>
        </div>
      </div>

      {c.padMsg ? (
        <p role="status" className="text-sec text-xs [overflow-wrap:anywhere]">{c.padMsg}</p>
      ) : null}

      <div className="border-t pt-2.5" style={{ borderColor: "var(--border)" }}>
        <button
          type="button"
          onClick={() => setHelpOpen((prev) => !prev)}
          aria-expanded={helpOpen}
          className="flex w-full items-center justify-between text-left text-xs font-medium transition-colors hover:text-[var(--text-primary)]"
          style={{ color: "var(--text-secondary)" }}
        >
          <span>常见问题与 Steam 输入排查（2 条）</span>
          <span aria-hidden="true" className="text-[11px]">{helpOpen ? "▾" : "▸"}</span>
        </button>
        {helpOpen ? (
          <ul
            className="mt-2 list-disc space-y-1 rounded-lg px-5 py-2.5 text-xs leading-5"
            style={{
              background: "var(--surface-subtle)",
              color: "var(--text-secondary)",
              border: "1px solid var(--border)",
            }}
          >
            <li>找不到目录或无法写入：检查游戏路径和文件夹权限。</li>
            <li>已投放但无反应：Steam 库 → eFootball「属性」→「控制器」→「禁用 Steam 输入」，然后重启游戏。</li>
          </ul>
        ) : null}
      </div>
    </div>
  );
}

export function controllerRows(c: Context): RowDef[] {
  return [
    {
      id: "pad-backend",
      section: "手柄",
      title: "手柄输入方式",
      stack: true,
      desc: "下次开始挂机生效。",
      keywords: "手柄 后端 代理 viiper xinput pad",
      paths: ["Pad.Backend"],
      render: (d, p) => {
        const selection = (d.Pad?.Backend ?? 1) === 0 ? 0 : 1;
        const setBackend = (next: 0 | 1) =>
          p((config) => {
            config.Pad = { ...(config.Pad ?? {}), Backend: next };
          });
        return (
          <div className="w-full min-w-0 max-w-[56rem] space-y-3">
            <div
              className="grid grid-cols-1 gap-2.5 sm:grid-cols-2"
              role="radiogroup"
              aria-label="手柄输入方式"
            >
              <ModeCard
                active={selection === 1}
                title="XInput 进程内代理"
                badge="推荐"
                desc="只向 eFootball 发送按键，不新建系统虚拟手柄"
                onSelect={() => setBackend(1)}
              />
              <ModeCard
                active={selection === 0}
                title="VIIPER 虚拟手柄"
                badge="备用"
                desc="通过 USB/IP 创建虚拟 Xbox 360 手柄，占用玩家 1"
                onSelect={() => setBackend(0)}
              />
            </div>
            <Panel c={c} backend={selection === 0 ? "Viiper" : "XInputProxy"} />
          </div>
        );
      },
    },
    {
      id: "pad-takeover",
      section: "手柄",
      title: "挂机时接管玩家 1",
      desc: "仅对 VIIPER 生效。挂机时暂时禁用实体手柄，让虚拟手柄使用玩家 1。停止后会尝试恢复实体手柄；异常退出后会在下次启动时重试。",
      warn: "首次启用需要管理员授权一次",
      keywords: "手柄 接管 真实手柄 禁用 hide pad takeover",
      paths: ["HidHide.HidePhysicalGamepad"],
      show: (d) => (d.Pad?.Backend ?? 1) === 0,
      render: (d, p) => (
        <Toggle
          label="挂机时禁止真实手柄输入"
          checked={d.HidHide?.HidePhysicalGamepad ?? true}
          onChange={(v) =>
            p((config) => {
              config.HidHide = { ...(config.HidHide ?? {}), HidePhysicalGamepad: v };
            })
          }
        />
      ),
    },
  ];
}
