import { useEffect } from "react";
import type { AppConfig } from "../../api";
import { keyName, modifiersFromEvent, parseKeyCode, specDisplay } from "./helpers";
import type { CaptureNotice, HotkeyTarget } from "./hotkeys";

/**
 * 捕获式快捷键录制监听（keydown / mousedown，支持鼠标键；Esc 取消；录制结果走 patch 自动保存）。
 */
export function useHotkeyCapture({
  captureTarget,
  setCaptureTarget,
  setCaptureNotice,
  setHotkeyText,
  setHotkeyInvalid,
  setResumeHotkeyText,
  setResumeHotkeyInvalid,
  patch,
}: {
  captureTarget: HotkeyTarget | null;
  setCaptureTarget: (target: HotkeyTarget | null) => void;
  setCaptureNotice: (notice: CaptureNotice | null) => void;
  setHotkeyText: (text: string) => void;
  setHotkeyInvalid: (invalid: boolean) => void;
  setResumeHotkeyText: (text: string) => void;
  setResumeHotkeyInvalid: (invalid: boolean) => void;
  patch: (fn: (d: AppConfig) => void) => void;
}) {
  useEffect(() => {
    if (!captureTarget) return;
    const applyRecorded = (vk: number, mods: number, isMouse: boolean) => {
      if (captureTarget === "main") {
        patch((c) => {
          c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: vk, IsMouse: isMouse, Modifiers: mods };
        });
        setHotkeyText(isMouse ? "" : keyName(vk));
        setHotkeyInvalid(false);
      } else {
        patch((c) => {
          c.Hotkey = {
            ...(c.Hotkey ?? {}),
            ResumeVirtualKey: vk,
            ResumeIsMouse: isMouse,
            ResumeModifiers: mods,
          };
        });
        setResumeHotkeyText(isMouse ? "" : keyName(vk));
        setResumeHotkeyInvalid(false);
      }
      setCaptureTarget(null);
      setCaptureNotice({ target: captureTarget, text: `已录制：${specDisplay(vk, mods, isMouse)}` });
    };
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.key === "Escape" && e.code === "Escape") {
        setCaptureTarget(null);
        setCaptureNotice({ target: captureTarget, text: "已取消录制" });
        return;
      }
      const vk = parseKeyCode(e.code);
      if (vk === null) {
        setCaptureNotice({
          target: captureTarget,
          text: `该按键无法录制（${e.code}），请换一个键或按 Esc 取消`,
        });
        return;
      }
      applyRecorded(vk, modifiersFromEvent(e), false);
    };
    const onMouse = (e: MouseEvent) => {
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-ui]")) return;
      e.preventDefault();
      const vk = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 4 : null;
      if (vk === null) {
        setCaptureNotice({
          target: captureTarget,
          text: "该鼠标键无法录制，请换一个键或按 Esc 取消",
        });
        return;
      }
      applyRecorded(vk, modifiersFromEvent(e), true);
    };
    const onCtx = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onMouse, true);
    window.addEventListener("contextmenu", onCtx, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onMouse, true);
      window.removeEventListener("contextmenu", onCtx, true);
    };
  }, [
    captureTarget,
    setCaptureTarget,
    setCaptureNotice,
    setHotkeyText,
    setHotkeyInvalid,
    setResumeHotkeyText,
    setResumeHotkeyInvalid,
    patch,
  ]);
}
