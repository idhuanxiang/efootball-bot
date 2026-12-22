import { useState } from "react";
import { friendlyInvokeError, openUrl } from "../api";
import type { ViiperSetupPrompt } from "../viiperSetup";
import { Modal } from "./Modal";
import { GhostButton, InlineNotice } from "./ui";

const DRIVER = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev/drivers/usbip-win2/0.9.8.1/USBip-0.9.8.1-x64.exe";
const DRIVER_SOURCE = "https://github.com/vadimgrn/usbip-win2/releases/tag/v.0.9.8.1";
const DRIVER_LICENSE = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev/drivers/usbip-win2/0.9.8.1/LICENSE.txt";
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
          <p className="mt-2 leading-relaxed">请先安装官方签名的 USB/IP 驱动。VIIPER 本体已随正式版内置，开始使用时自动启动。安装可能短暂重新连接 USB 设备，请不要在重要操作期间安装。</p>
          <div className="mt-3 flex flex-wrap gap-2">
            <GhostButton onClick={() => void download(DRIVER_SOURCE)}>GitHub 官方备用下载</GhostButton>
            <GhostButton onClick={() => void download(DRIVER_LICENSE)}>驱动许可证</GhostButton>
          </div>
        </>
      ) : (
        <>
          <p className="mt-2 leading-relaxed">驱动已检测到，无需重装。如果正式版内置服务无法启动，请检查文件或端口。当使用独立服务时，可手动启动：</p>
          <code className="surface-stat my-2 block select-all break-all rounded p-2 text-xs">viiper server --api.addr=127.0.0.1:3242 --usb.addr=127.0.0.1:3241</code>
          <GhostButton onClick={() => void download(SERVER)}>官方 VIIPER 项目</GhostButton>
        </>
      )}
      <p className="mt-3 text-xs leading-relaxed">处理完成后重新点击开始挂机；正常就绪时不会再弹窗。也可在设置中切回默认 XInputProxy 代理，无需安装驱动。</p>
      {error ? <InlineNotice level="error">{error}</InlineNotice> : null}
    </Modal>
  );
}
