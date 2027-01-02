import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { friendlyInvokeError, padBackendStatus, proxyInstall, proxyRemove } from "../../api";
import type { PadBackendStatus } from "../../api";

/**
 * 手柄后端状态探测与 XInput 代理安装/移除控制。
 * `padRequest` 与 `proxyActionSeq` 分离，避免窗口焦点刷新覆盖代理操作结果。
 */
export function usePadBackendControl({
  hasDraft,
  showPadSettings,
  selectedPadBackend,
  gameDir,
  padStatus,
  setPadStatus,
  setPadMsg,
  setPadBusy,
}: {
  hasDraft: boolean;
  showPadSettings: boolean;
  selectedPadBackend: "Viiper" | "XInputProxy";
  gameDir: string;
  padStatus: PadBackendStatus | null;
  setPadStatus: (status: PadBackendStatus | null) => void;
  setPadMsg: (msg: string | null) => void;
  setPadBusy: (busy: string | null) => void;
}) {
  const padRequest = useRef(0);
  const proxyActionSeq = useRef(0);

  const loadPadStatus = useCallback(async () => {
    const request = ++padRequest.current;
    try {
      const status = await padBackendStatus(selectedPadBackend);
      if (request === padRequest.current) setPadStatus(status);
    } catch (err) {
      if (request !== padRequest.current) return;
      setPadStatus(null);
      setPadMsg(friendlyInvokeError(err));
    }
  }, [selectedPadBackend, setPadStatus, setPadMsg]);

  useLayoutEffect(() => {
    if (!hasDraft || !showPadSettings) return;
    setPadStatus(null);
    setPadMsg(null);
    void loadPadStatus();
    return () => { ++padRequest.current; };
  }, [hasDraft, showPadSettings, loadPadStatus, setPadStatus, setPadMsg]);

  useEffect(() => {
    if (!hasDraft || !showPadSettings || selectedPadBackend !== "XInputProxy") return;
    const refresh = () => { void loadPadStatus(); };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [hasDraft, showPadSettings, selectedPadBackend, loadPadStatus]);

  const proxyPending = selectedPadBackend === "XInputProxy" && !!padStatus?.proxy_installed
    && !!padStatus.game_running && (padStatus.proxy_loaded !== true || !!padStatus.proxy_restart_required);

  useEffect(() => {
    if (!hasDraft || !showPadSettings || !proxyPending) return;
    let remaining = 6;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const retry = async () => {
      await loadPadStatus();
      if (!cancelled && --remaining > 0) timer = setTimeout(retry, 5000);
    };
    timer = setTimeout(retry, 5000);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [hasDraft, showPadSettings, proxyPending, loadPadStatus]);

  const runProxyAction = useCallback(async (action: "install" | "remove") => {
    if (selectedPadBackend !== "XInputProxy") return;
    const request = ++proxyActionSeq.current;
    const isCurrent = () => request === proxyActionSeq.current;
    setPadBusy(action);
    setPadMsg(null);
    try {
      const result = action === "install"
        ? await proxyInstall(gameDir.trim() || undefined)
        : await proxyRemove();
      if (!isCurrent()) return;
      setPadMsg(result.message);
      await loadPadStatus();
    } catch (err) {
      if (isCurrent()) setPadMsg(friendlyInvokeError(err));
    } finally {
      if (isCurrent()) setPadBusy(null);
    }
  }, [selectedPadBackend, gameDir, loadPadStatus, setPadBusy, setPadMsg]);

  return {
    loadPadStatus,
    onProxyInstall: () => runProxyAction("install"),
    onProxyRemove: () => runProxyAction("remove"),
  };
}
