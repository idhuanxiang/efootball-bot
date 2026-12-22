import { useState } from "react";
import { friendlyInvokeError, openUrl } from "../api";
import type { ViiperSetupPrompt } from "../viiperSetup";
import { Modal } from "./Modal";
import { GhostButton, InlineNotice } from "./ui";

const DRIVER = "https://github.com/vadimgrn/usbip-win2/releases/tag/v.0.9.8.1";
const SERVER = "https://github.com/Alia5/VIIPER/releases/tag/v0.10.1";

export function ViiperSetupDialog({
  issue,
  onClose,
}: {
  issue: ViiperSetupPrompt;
  onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const driverMissing = issue.kind === "driver";
  const download = async (url: string) => {
    setError(null);
    try { await openUrl(url); }
    catch (err) { setError(friendlyInvokeError(err)); }
  };
  return (
    <Modal
      title={driverMissing ? "VIIPER 备用手柄需要驱动" : "VIIPER 本地服务尚未就绪"}
      confirmLabel={driverMissing ? "下载 USB/IP 驱动" : "我知道了"}
      cancelLabel="关闭"
      onConfirm={driverMissing ? () => void download(DRIVER) : onClose}
      onClose={onClose}
    >
      <p className="leading-relaxed">{issue.message}</p>
      {driverMissing ? (
        <>
          <p className="mt-2 leading-relaxed">请先安装官方签名的 USB/IP 驱动，再安装并启动 VIIPER。</p>
          <div className="mt-3 flex flex-wrap gap-2">
            <GhostButton onClick={() => void download(SERVER)}>下载 VIIPER</GhostButton>
          </div>
        </>
      ) : (
        <>
          <p className="mt-2 leading-relaxed">驱动已正常检测到，无需重装。已安装 VIIPER 时，启动本机服务即可：</p>
          <code className="surface-stat my-2 block select-all break-all rounded p-2 text-xs">viiper server --api.addr=127.0.0.1:3242 --usb.addr=127.0.0.1:3241</code>
          <GhostButton onClick={() => void download(SERVER)}>尚未安装？下载 VIIPER</GhostButton>
        </>
      )}
      <p className="mt-3 text-xs leading-relaxed">处理完成后重新点击开始挂机；正常就绪时不会再弹窗。也可在设置中切回默认 XInputProxy 代理，无需安装驱动。</p>
      {error ? <InlineNotice level="error">{error}</InlineNotice> : null}
    </Modal>
  );
}
