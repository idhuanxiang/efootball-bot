import { friendlyInvokeError, openUrl, pickDir } from "../../api";
import type { PadBackendStatus } from "../../api";
import { GhostButton, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { Select, TextInput } from "./fields";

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

export function controllerRows({
  padStatus,
  padMsg,
  padBusy,
  gameDir,
  setGameDir,
  setPadBusy,
  setPadMsg,
  loadPadStatus,
  onProxyInstall,
  onProxyRemove,
}: Context): RowDef[] {
  return [
    // ---- 手柄 F11–F12 ----
    {
      id: "pad-backend",
      section: "手柄",
      title: "手柄输入方式",
      stack: true,
      desc: "进程内代理只向 eFootball 发送按键，需要先在游戏目录安装代理文件。VIIPER 会通过已安装的本地 USB/IP 服务创建虚拟 Xbox 360 手柄，占用玩家 1。切换后下次挂机生效。",
      keywords: "手柄 后端 代理 viiper xinput pad",
      paths: ["Pad.Backend"],
      render: (d, p) => (
        <span className="flex w-full min-w-0 max-w-[56rem] flex-col items-start gap-2">
          <Select
            value={d.Pad?.Backend ?? 1}
            ariaLabel="手柄输入方式"
            options={[
              { value: 1, label: "进程内代理（不占设备）" },
              { value: 0, label: "VIIPER 接管" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.Pad = { ...(c.Pad ?? {}), Backend: Number(v) };
              })
            }
          />
          {(d.Pad?.Backend ?? 1) === 0 ? (
            <span className="surface-stat text-sec w-full rounded-lg px-3 py-2 text-xs leading-5 [overflow-wrap:anywhere]">
              正式版已内置 VIIPER 0.10.1，选择备用后端并开始挂机时自动启动本地服务。只需另外安装官方签名 USB/IP 驱动。
              服务需要能连接 USB/IP 驱动；未连接时停止并提示，不会自动安装驱动。
              <span className="flex flex-wrap gap-2 mt-2">
                <GhostButton onClick={() => void openUrl("https://github.com/Alia5/VIIPER/releases/tag/v0.10.1").catch((e) => setPadMsg(friendlyInvokeError(e)))}>VIIPER 项目</GhostButton>
                <GhostButton onClick={() => void openUrl("https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev/drivers/usbip-win2/0.9.8.1/USBip-0.9.8.1-x64.exe").catch((e) => setPadMsg(friendlyInvokeError(e)))}>下载 USB/IP 驱动</GhostButton>
                <GhostButton onClick={() => void openUrl("https://github.com/vadimgrn/usbip-win2/releases/tag/v.0.9.8.1").catch((e) => setPadMsg(friendlyInvokeError(e)))}>GitHub 官方备用下载</GhostButton>
                <GhostButton onClick={() => void loadPadStatus()}>刷新状态</GhostButton>
              </span>
            </span>
          ) : null}
          {padStatus ? (
            <span
              className="surface-stat text-sec w-full rounded-lg px-3 py-2 text-left text-xs leading-5 [overflow-wrap:anywhere]"
            >
              <span className="block">
                当前后端：{padStatus.backend_display}（切换后下次开始挂机生效）
              </span>
              {padStatus.backend === "Viiper" ? <span className="block">{padStatus.message}</span> :
                <span className="block">程序目录代理：{padStatus.program_proxy}</span>}
              {padStatus.game_running ? (
                <span className="block">
                  游戏正在运行：投放/替换代理后需要重启游戏才会加载新的 xinput1_3.dll
                </span>
              ) : null}
              <span className="block">
                游戏：
                {padStatus.game_dir
                  ? padStatus.proxy_installed
                    ? `已投放 — ${padStatus.game_dir}`
                    : `未投放 — ${padStatus.game_dir}`
                  : "未定位到游戏目录"}
              </span>
            </span>
          ) : (
            <span
              className="max-w-full break-words text-left text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              正在读取手柄连接状态…
            </span>
          )}
          <span className="flex w-full min-w-0 flex-wrap items-center gap-2">
            <TextInput
              value={gameDir}
              onChange={setGameDir}
              ariaLabel="游戏目录（手动输入）"
              placeholder="游戏目录（留空自动定位，如 …\Binaries\Win64）"
              widthClass="min-w-[260px] flex-1 max-w-[380px]"
            />
            <GhostButton
              disabled={padBusy !== null}
              onClick={() => {
                setPadBusy("browse");
                setPadMsg(null);
                const initial = gameDir.trim() || padStatus?.game_dir || undefined;
                void pickDir(initial)
                  .then((r) => {
                    setGameDir(r.path);
                    setPadMsg(`已选目录：${r.path}`);
                  })
                  .catch((err) => {
                    const msg = friendlyInvokeError(err);
                    if (!msg.includes("未选择目录")) setPadMsg(msg);
                  })
                  .finally(() => setPadBusy(null));
              }}
            >
              {padBusy === "browse" ? "选择中…" : "浏览…"}
            </GhostButton>
            <GhostButton
              disabled={padBusy !== null}
              onClick={() => void onProxyInstall()}
            >
              {padBusy === "install" ? "投放中…" : "投放代理"}
            </GhostButton>
            <GhostButton
              disabled={padBusy !== null}
              onClick={() => void onProxyRemove()}
            >
              {padBusy === "remove" ? "撤回中…" : "撤回代理"}
            </GhostButton>
            <GhostButton
              disabled={padBusy !== null}
              onClick={() => {
                setPadBusy("status");
                void loadPadStatus().finally(() => setPadBusy(null));
              }}
            >
              重新检测
            </GhostButton>
          </span>
          {padMsg ? (
            <span
              className="max-w-full break-words text-left text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              {padMsg}
            </span>
          ) : null}
          <span className="text-sec max-w-full text-left text-xs leading-5">
            <span className="block font-medium">常见问题排查</span>
            <span className="block">
              • 找不到目录或无法写入：请检查游戏路径及文件夹写入权限。
            </span>
            <span className="block">
              • 已投放但游戏无反应：在 Steam 库右键 eFootball →「属性 → 控制器」→ 选「禁用 Steam 输入」，重启游戏即可（无需关闭全局设置）。
            </span>
          </span>
        </span>
      ),
    },
    {
      id: "pad-takeover",
      section: "手柄",
      title: "手柄接管",
      desc: "仅对 VIIPER 生效。挂机时暂时禁用实体手柄，让虚拟手柄使用玩家 1。停止挂机后会尝试恢复实体手柄，异常退出后会在下次启动时重试。",
      warn: "首次启用需要管理员授权一次",
      keywords: "手柄 接管 真实手柄 禁用 hide pad takeover",
      paths: ["HidHide.HidePhysicalGamepad"],
      render: (d, p) => (
        <Toggle
          label="挂机时禁止真实手柄输入"
          checked={d.HidHide?.HidePhysicalGamepad ?? true}
          onChange={(v) =>
            p((c) => {
              c.HidHide = { ...(c.HidHide ?? {}), HidePhysicalGamepad: v };
            })
          }
        />
      ),
    },
  ];
}
