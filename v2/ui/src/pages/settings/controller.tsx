import { useState } from "react";
import { friendlyInvokeError, openPath, openUrl, pickDir } from "../../api";
import type { PadBackendStatus } from "../../api";
import { AccentButton, GhostButton, InlineNotice, SegmentedControl, Toggle } from "../../components/ui";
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
      <div className="w-full min-w-0 space-y-2" aria-label="VIIPER 虚拟手柄">
        <div className="apple-group">
          <div className="apple-row">
            <div className="flex min-w-0 items-center gap-2 text-sm font-medium">
              <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: badgeColor }} aria-hidden="true" />
              <span className="truncate">{display.title}</span>
            </div>
            {refreshButton}
          </div>
          {status?.message && status.viiper_state !== "unsupported" ? (
            <>
              <div className="apple-divider" />
              <div className="px-4 py-2.5">
                <InlineNotice level={display.level}>
                  <div className="min-w-0 [overflow-wrap:anywhere]">{status.message}</div>
                </InlineNotice>
              </div>
            </>
          ) : null}
          <div className="apple-divider" />
          <div className="apple-row">
            <div className="flex flex-wrap items-center gap-2">
              {display.showDriverDownload ? (
                <>
                  <AccentButton size="sm" onClick={() => link(DRIVER)}>下载 USB/IP 驱动</AccentButton>
                  <GhostButton small onClick={() => link(DRIVER_SOURCE)}>官方备用下载</GhostButton>
                </>
              ) : (
                <span className="text-xs" style={{ color: "var(--text-muted)" }}>
                  通过 USB/IP 创建虚拟 Xbox 360 手柄，占用玩家 1。
                </span>
              )}
            </div>
            <GhostButton small onClick={() => link(VIIPER)}>查看 VIIPER 项目</GhostButton>
          </div>
        </div>
        {c.padMsg ? (
          <p role="status" className="px-1 text-xs [overflow-wrap:anywhere]" style={{ color: "var(--text-secondary)" }}>
            {c.padMsg}
          </p>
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
            ? "仅向 eFootball 发送按键，启动游戏后将自动加载。"
            : "点击「投放代理」写入游戏目录，无需创建系统虚拟手柄。";

  const effectiveDir = c.gameDir.trim() || status?.game_dir || "";
  const showDirEditor = dirEditorOpen || Boolean(c.gameDir.trim()) || Boolean(status && !status.game_dir);

  return (
    <div className="w-full min-w-0 space-y-2" aria-label="XInput 进程内代理">
      <div className="apple-group">
        <div className="apple-row">
          <div className="flex min-w-0 items-center gap-2 text-sm font-medium" role="status">
            <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: badge.color }} aria-hidden="true" />
            <span className="truncate">{badge.label}</span>
          </div>
          {refreshButton}
        </div>

        {status?.proxy_outdated_reason ? (
          <>
            <div className="apple-divider" />
            <div className="px-4 py-2.5">
              <InlineNotice level="warn">{status.proxy_outdated_reason}</InlineNotice>
            </div>
          </>
        ) : status && !status.proxy_installed && status.message ? (
          <>
            <div className="apple-divider" />
            <div className="px-4 py-2.5">
              <InlineNotice level="warn">{status.message}</InlineNotice>
            </div>
          </>
        ) : null}

        {status ? (
          <>
            <div className="apple-divider" />
            <div className="apple-row">
              <span className="shrink-0 text-[13.5px] font-medium">游戏目录</span>
              <div className="flex min-w-0 flex-1 items-center justify-end gap-2">
                <span className="min-w-0 truncate font-mono text-xs" style={{ color: "var(--text-secondary)" }} title={effectiveDir || undefined}>
                  {effectiveDir || "未自动定位"}
                </span>
                {status.game_dir || c.gameDir.trim() ? (
                  <button
                    type="button"
                    onClick={() => setDirEditorOpen((prev) => !prev)}
                    className="shrink-0 cursor-pointer text-xs font-medium transition-opacity hover:opacity-80"
                    style={{ color: "var(--accent)" }}
                  >
                    {showDirEditor && !c.gameDir.trim() && status.game_dir ? "收起" : "更改…"}
                  </button>
                ) : null}
                {effectiveDir ? (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => openGameDir(effectiveDir)}
                    className="shrink-0 cursor-pointer text-xs font-medium transition-opacity hover:opacity-80 disabled:opacity-40"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    打开
                  </button>
                ) : null}
              </div>
            </div>
          </>
        ) : null}

        {showDirEditor ? (
          <>
            <div className="apple-divider" />
            <div className="apple-row">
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
                  自动定位
                </GhostButton>
              ) : null}
            </div>
          </>
        ) : null}

        <div className="apple-divider" />
        <div className="apple-row">
          <span className="text-[13.5px] font-medium">代理管理</span>
          <div className="flex flex-wrap items-center gap-2">
            {needsInstall ? (
              <AccentButton size="sm" disabled={busy} onClick={() => void c.onProxyInstall()}>
                {c.padBusy === "install" ? "投放中…" : status?.proxy_outdated_reason ? "更新代理" : "投放代理"}
              </AccentButton>
            ) : (
              <GhostButton small disabled={busy} onClick={() => void c.onProxyInstall()}>
                {c.padBusy === "install" ? "投放中…" : "重新投放"}
              </GhostButton>
            )}
            <GhostButton small danger disabled={busy || !status?.proxy_installed} onClick={() => void c.onProxyRemove()}>
              {c.padBusy === "remove" ? "撤回中…" : "撤回代理"}
            </GhostButton>
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-xs" style={{ color: "var(--text-muted)" }}>
        <span role="status">{hint}</span>
        <button
          type="button"
          onClick={() => setHelpOpen((prev) => !prev)}
          aria-expanded={helpOpen}
          className="shrink-0 cursor-pointer font-medium transition-opacity hover:opacity-80"
          style={{ color: "var(--accent)" }}
        >
          排查指南 {helpOpen ? "▾" : "›"}
        </button>
      </div>

      {c.padMsg ? (
        <p role="status" className="px-1 text-xs [overflow-wrap:anywhere]" style={{ color: "var(--text-secondary)" }}>
          {c.padMsg}
        </p>
      ) : null}

      {helpOpen ? (
        <ul
          className="list-disc space-y-1 rounded-2xl px-6 py-2.5 text-xs leading-5"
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
          <div className="w-full min-w-0 space-y-3">
            <SegmentedControl<0 | 1>
              layoutId="pad-backend-seg"
              ariaLabel="手柄输入方式"
              value={selection}
              size="md"
              options={[
                { value: 1, label: "XInput 代理（推荐）" },
                { value: 0, label: "VIIPER 虚拟手柄" },
              ]}
              onChange={setBackend}
            />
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
    {
      id: "pad-human-pacing",
      section: "手柄",
      title: "挂机按键拟人节奏",
      desc: "仅影响挂机发出的按键。开启后按键会按下、保持、松开，并使用短间隔，减少轮询造成的重复输入。手动游戏仍走原生手柄透传。",
      badge: "建议开启",
      keywords: "手柄 输入 按键 拟人 节奏 按下 松开 human pacing",
      paths: ["Timing.HumanPacingEnabled"],
      render: (d, p) => (
        <Toggle
          label="启用挂机拟人节奏"
          checked={d.Timing?.HumanPacingEnabled ?? true}
          onChange={(v) =>
            p((config) => {
              config.Timing = { ...(config.Timing ?? {}), HumanPacingEnabled: v };
            })
          }
        />
      ),
    },
  ];
}
