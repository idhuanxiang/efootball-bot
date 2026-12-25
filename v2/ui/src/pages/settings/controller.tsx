import { friendlyInvokeError, openUrl, pickDir } from "../../api";
import type { PadBackendStatus } from "../../api";
import { AccentButton, GhostButton, InlineNotice, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { Select, TextInput } from "./fields";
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

function Panel({
  c, backend,
}: {
  c: Context;
  backend: "XInputProxy" | "Viiper";
}) {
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
    return (
      <div className="surface-stat min-w-0 space-y-3 rounded-lg p-3" aria-label="VIIPER 虚拟手柄">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-sm font-semibold">VIIPER 虚拟手柄 <span className="text-mut text-xs font-normal">备用</span></h3>
          {refreshButton}
        </div>
        <p className="text-sec text-sm">通过 USB/IP 创建虚拟 Xbox 360 手柄，占用玩家 1。无需投放进程内代理。</p>
        {status || !c.padMsg ? (
          <InlineNotice level={display.level}>
            <div className="min-w-0 [overflow-wrap:anywhere]">
              <span className="font-medium">{display.title}</span>
              {status?.message && status.viiper_state !== "unsupported" ? (
                <p className="mt-1">{status.message}</p>
              ) : null}
            </div>
          </InlineNotice>
        ) : null}
        <div className="flex flex-wrap gap-2">
          {display.showDriverDownload ? (
            <>
              <GhostButton small onClick={() => link(DRIVER)}>下载 USB/IP 驱动</GhostButton>
              <GhostButton small onClick={() => link(DRIVER_SOURCE)}>官方备用下载</GhostButton>
            </>
          ) : null}
          <GhostButton small onClick={() => link(VIIPER)}>查看 VIIPER 项目</GhostButton>
        </div>
        {c.padMsg ? <p role="status" className="text-sec text-xs [overflow-wrap:anywhere]">{c.padMsg}</p> : null}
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

  return (
    <div className="surface-stat min-w-0 space-y-3 rounded-xl p-4" aria-label="XInput 进程内代理">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="text-sm font-semibold">
            XInput 进程内代理 <span className="text-mut text-xs font-normal">推荐</span>
          </h3>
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
        {refreshButton}
      </div>
      <p className="text-sec text-xs leading-5">只向 eFootball 发送按键，不新建系统虚拟手柄。</p>

      {status ? (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2" role="status">
          <div
            className="min-w-0 rounded-lg px-3 py-2"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>代理文件</div>
            <div className="mt-0.5 text-xs font-medium [overflow-wrap:anywhere]">
              {status.program_proxy}
            </div>
          </div>
          <div
            className="min-w-0 rounded-lg px-3 py-2"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>游戏目录</div>
            <div className="mt-0.5 font-mono text-xs [overflow-wrap:anywhere]">
              {status.game_dir ?? "未自动定位"}
            </div>
          </div>
        </div>
      ) : !c.padMsg ? (
        <p className="text-sec text-xs" role="status">正在读取代理状态…</p>
      ) : null}

      {status?.proxy_outdated_reason ? (
        <InlineNotice level="warn">{status.proxy_outdated_reason}</InlineNotice>
      ) : status?.game_running && status.proxy_installed && status.proxy_loaded !== true ? (
        <InlineNotice level="warn">投放或替换后需重启游戏才会加载新代理。</InlineNotice>
      ) : status && !status.proxy_installed && status.message ? (
        <InlineNotice level="warn">{status.message}</InlineNotice>
      ) : null}

      <div className="space-y-1.5">
        <label className="block text-xs" style={{ color: "var(--text-muted)" }}>
          自定义游戏目录（留空自动定位）
        </label>
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <TextInput value={c.gameDir} onChange={c.setGameDir} ariaLabel="游戏目录（手动输入）"
            placeholder="留空自动定位 Steam 游戏目录" widthClass="min-w-0 grow basis-44" />
          <GhostButton small disabled={busy} onClick={browse}>{c.padBusy === "browse" ? "选择中…" : "浏览…"}</GhostButton>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        {needsInstall ? (
          <AccentButton disabled={busy} onClick={() => void c.onProxyInstall()}>
            {c.padBusy === "install" ? "投放中…" : status?.proxy_outdated_reason ? "更新代理" : "投放代理"}
          </AccentButton>
        ) : (
          <GhostButton disabled={busy} onClick={() => void c.onProxyInstall()}>
            {c.padBusy === "install" ? "投放中…" : "重新投放"}
          </GhostButton>
        )}
        <GhostButton
          disabled={busy || !status?.proxy_installed}
          onClick={() => void c.onProxyRemove()}
        >
          {c.padBusy === "remove" ? "撤回中…" : "撤回代理"}
        </GhostButton>
      </div>
      {c.padMsg ? <p role="status" className="text-sec text-xs [overflow-wrap:anywhere]">{c.padMsg}</p> : null}
      <details className="border-t pt-2.5 text-sec text-xs leading-5" style={{ borderColor: "var(--border)" }}>
        <summary className="cursor-pointer select-none font-medium">代理排查</summary>
        <ul className="mt-1.5 list-disc space-y-1 pl-4">
          <li>找不到目录或无法写入：检查游戏路径和文件夹权限。</li>
          <li>已投放但无反应：Steam 库 → eFootball「属性」→「控制器」→「禁用 Steam 输入」，然后重启游戏。</li>
        </ul>
      </details>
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
      desc: "选择下次开始挂机时使用的输入方式。默认推荐进程内代理。",
      keywords: "手柄 后端 代理 viiper xinput pad",
      paths: ["Pad.Backend"],
      render: (d, p) => {
        const selection = (d.Pad?.Backend ?? 1) === 0 ? 0 : 1;
        return (
          <div className="w-full min-w-0 max-w-[56rem] space-y-3">
            <Select value={selection} ariaLabel="手柄输入方式"
              options={[{ value: 1, label: "XInput 进程内代理" }, { value: 0, label: "VIIPER 虚拟手柄" }]}
              onChange={(v) => p((config) => {
                config.Pad = { ...(config.Pad ?? {}), Backend: Number(v) };
              })} />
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