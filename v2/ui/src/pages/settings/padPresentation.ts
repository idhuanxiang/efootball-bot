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
/** A missing module enumeration result is unknown, not a restart diagnosis. */
export function xinputPresentation(status: PadBackendStatus | null) {
  if (!status) return { label: "检测中…", level: "info", hint: "正在读取代理状态…" } as const;
  if (status.proxy_outdated_reason) return {
    label: "需要更新代理", level: "warn",
    hint: "检测到旧版本代理文件，请点击「更新代理」并重启游戏。",
  } as const;
  if (status.proxy_installed && status.game_running && status.proxy_restart_required) return {
    label: "已投放 · 需重启游戏", level: "warn",
    hint: "检测到游戏启动后才修改代理，请完全退出 eFootball 后重新启动。",
  } as const;
  if (status.proxy_installed && status.proxy_loaded === true) return {
    label: "已投放 · 已生效", level: "success",
    hint: "已确认当前游戏进程加载过代理；实际输入以挂机回报为准。",
  } as const;
  if (status.proxy_installed && status.game_running && status.proxy_loaded === false) return {
    label: "已投放 · 未检测到加载", level: "warn",
    hint: "当前游戏未检测到代理模块。请核对游戏目录；如刚投放，可尝试重启。",
  } as const;
  if (status.proxy_installed && status.game_running) return {
    label: "已投放 · 加载状态待确认", level: "info",
    hint: "当前无法核实游戏模块或代理回报，不代表需要重启。可重新检测。",
  } as const;
  if (status.proxy_installed) return {
    label: "已投放", level: "success", hint: "仅向 eFootball 发送按键，启动游戏后将自动加载。",
  } as const;
  return {
    label: "未投放", level: "info", hint: "点击「投放代理」写入游戏目录，无需创建系统虚拟手柄。",
  } as const;
}
