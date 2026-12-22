import type { PadBackendStatus } from "../../api";

export function visiblePadStatus(selected: "Viiper" | "XInputProxy", status: PadBackendStatus | null) {
  return status?.backend === selected ? status : null;
}

export function viiperPresentation(state?: PadBackendStatus["viiper_state"]) {
  switch (state) {
    case "ready": return { title: "本地服务已连接", level: "success", showDriverDownload: false } as const;
    case "on_demand": return { title: "驱动已就绪 · 服务按需启动", level: "info", showDriverDownload: false } as const;
    case "driver_missing": return { title: "需要 USB/IP 驱动", level: "warn", showDriverDownload: true } as const;
    case "bundle_missing": return { title: "缺少内置服务", level: "error", showDriverDownload: false } as const;
    case "service_error": return { title: "本地服务异常", level: "error", showDriverDownload: false } as const;
    case "unsupported": return { title: "仅支持 Windows", level: "warn", showDriverDownload: false } as const;
    default: return { title: "正在检测 VIIPER", level: "info", showDriverDownload: false } as const;
  }
}