import { friendlyInvokeError, pickDir } from "../../api";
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
      title: "手柄后端",
      stack: true,
      desc: "进程内代理：不创建设备、不占 XInput 槽位，按键只出现在目标游戏进程里，前台其他应用收不到；需要把 xinput1_3.dll 放到游戏 Binaries\\Win64（下方按钮可直接投放）。ViGEmBus 托管：传统方式，会占用玩家 1，真实手柄需要让位。切换后下次开始挂机生效。",
      keywords: "手柄 后端 代理 vigem xinput pad",
      paths: ["Pad.Backend"],
      render: (d, p) => (
        <span className="flex w-full min-w-0 max-w-[56rem] flex-col items-start gap-2">
          <Select
            value={d.Pad?.Backend ?? 1}
            ariaLabel="手柄后端"
            options={[
              { value: 1, label: "进程内代理（不占设备）" },
              { value: 0, label: "ViGEmBus 接管" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.Pad = { ...(c.Pad ?? {}), Backend: Number(v) };
              })
            }
          />
          {padStatus ? (
            <span
              className="surface-stat text-sec w-full rounded-lg px-3 py-2 text-left text-xs leading-5 [overflow-wrap:anywhere]"
            >
              <span className="block">
                当前后端：{padStatus.backend_display}（切换后下次开始挂机生效）
              </span>
              <span className="block">程序目录代理：{padStatus.program_proxy}</span>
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
              正在读取手柄后端状态…
            </span>
          )}
          <span className="flex w-full min-w-0 flex-wrap items-center gap-2">
            <TextInput
              value={gameDir}
              onChange={setGameDir}
              ariaLabel="游戏目录（手动输入）"
              placeholder="游戏目录（留空自动定位，如 …\Binaries\Win64）"
              widthClass="w-72 min-w-0 max-w-full"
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
            <span className="block font-medium">投放代理失败或手柄没反应？</span>
            <span className="block">
              如果提示找不到目录或无法写入，先检查游戏目录和写入权限。
            </span>
            <span className="block">
              如果已投放但游戏没反应，可在 Steam 库右键 eFootball，打开「属性 → 控制器」，
              选「禁用 Steam 输入」，然后重启游戏再试。只改 eFootball，不用关闭全局 Steam 输入。
            </span>
          </span>
        </span>
      ),
    },
    {
      id: "pad-takeover",
      section: "手柄",
      title: "手柄接管",
      desc: "虚拟手柄为 Xbox 360 形态，必须占用玩家 1：开始挂机时自动禁用真实手柄，停止挂机自动恢复；中途崩溃下次启动也会恢复。挂机运行中请勿同时玩其他手柄游戏——玩之前请先停止挂机，真实手柄立即恢复可用。",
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
