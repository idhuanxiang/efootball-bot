import type { Dispatch, SetStateAction } from "react";
import { Checkbox, GhostButton, Toggle } from "../../components/ui";
import { keyName, parseKeyText, specDisplay } from "./helpers";
import type { RowDef } from "./helpers";

interface Context {
  hotkeyText: string;
  hotkeyInvalid: boolean;
  capturing: boolean;
  captureMsg: string | null;
  setHotkeyText: (value: string) => void;
  setHotkeyInvalid: (value: boolean) => void;
  setCapturing: Dispatch<SetStateAction<boolean>>;
  setCaptureMsg: (value: string | null) => void;
  setSaveMsg: (value: string | null) => void;
}

export function hotkeysRows({
  hotkeyText,
  hotkeyInvalid,
  capturing,
  captureMsg,
  setHotkeyText,
  setHotkeyInvalid,
  setCapturing,
  setCaptureMsg,
  setSaveMsg,
}: Context): RowDef[] {
  return [
    // ---- 热键 F7 ----
    {
      id: "hotkey-enabled",
      section: "热键",
      title: "启用全局热键",
      badge: "保存后生效",
      desc: "主热键：第一次按暂停，暂停中再按彻底停止。",
      keywords: "热键 全局 暂停 停止 hotkey ctrl t",
      paths: ["Hotkey.Enabled"],
      render: (d, p) => (
        <Toggle
          label="启用全局热键"
          checked={d.Hotkey?.Enabled ?? true}
          onChange={(v) =>
            p((c) => {
              c.Hotkey = { ...(c.Hotkey ?? {}), Enabled: v };
            })
          }
        />
      ),
    },
    {
      id: "hotkey-main",
      section: "热键",
      title: "主热键",
      badge: "保存后生效",
      stack: true,
      desc: "输入键名并勾选修饰键，或用「点击记录」录入键盘和鼠标。挂机时按一次暂停，暂停时再按停止。",
      keywords: "热键 主热键 按键 ctrl shift alt win 录制 鼠标",
      paths: ["Hotkey.VirtualKey", "Hotkey.IsMouse", "Hotkey.Modifiers"],
      render: (d, p) => {
        const mods = d.Hotkey?.Modifiers ?? 2;
        const vk = d.Hotkey?.VirtualKey ?? 0x54;
        const isMouse = d.Hotkey?.IsMouse ?? false;
        const toggleMod = (bit: number) =>
          p((c) => {
            const cur = c.Hotkey?.Modifiers ?? 2;
            c.Hotkey = { ...(c.Hotkey ?? {}), Modifiers: cur ^ bit };
          });
        return (
          <span className="flex flex-wrap items-center gap-2">
            <input
              value={hotkeyText}
              aria-label="主热键键名"
              onChange={(e) => {
                const text = e.target.value;
                setHotkeyText(text);
                const parsed = parseKeyText(text);
                if (parsed !== null) {
                  setHotkeyInvalid(false);
                  p((c) => {
                    c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: parsed, IsMouse: false };
                  });
                } else {
                  setHotkeyInvalid(text.trim().length > 0);
                }
              }}
              className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
              style={{
                background: "var(--side-left)",
                color: "var(--text-primary)",
                border: hotkeyInvalid
                  ? "1px solid var(--danger)"
                  : "1px solid var(--border)",
              }}
            />
            {hotkeyInvalid ? (
              <span className="text-xs" style={{ color: "var(--danger)" }}>
                无法识别该键名（示例：T / F9 / Space）
              </span>
            ) : null}
            {(
              [
                ["Ctrl", 2],
                ["Shift", 4],
                ["Alt", 1],
                ["Win", 8],
              ] as const
            ).map(([label, bit]) => (
              <label
                key={label}
                className="flex cursor-pointer items-center gap-1 text-sm"
              >
                <Checkbox
                  checked={(mods & bit) !== 0}
                  onChange={() => toggleMod(bit)}
                  label={label}
                />
                {label}
              </label>
            ))}
            <span data-capture-ui>
              <GhostButton
                onClick={() => {
                  setCaptureMsg(null);
                  setCapturing((c) => !c);
                }}
              >
                {capturing ? "录制中…点此取消" : "点击记录"}
              </GhostButton>
            </span>
            <span
              className="text-sm"
              style={{ color: "var(--text-secondary)" }}
            >
              {capturing
                ? "请按一次键或点一次鼠标键（Esc 取消）…"
                : specDisplay(vk, mods, isMouse)}
            </span>
            {captureMsg ? (
              <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                {captureMsg}
              </span>
            ) : null}
          </span>
        );
      },
    },
    {
      id: "hotkey-resume",
      section: "热键",
      title: "继续挂机热键",
      badge: "保存后生效",
      desc: "暂停时按下可继续挂机。留空关闭，需与主热键使用不同组合。",
      keywords: "热键 恢复 继续",
      paths: ["Hotkey.ResumeVirtualKey", "Hotkey.ResumeModifiers", "Hotkey.ResumeIsMouse"],
      render: (d, patch) => {
        const vk = d.Hotkey?.ResumeVirtualKey ?? 0;
        const mods = d.Hotkey?.ResumeModifiers ?? 6;
        return (
          <span className="flex flex-wrap items-center gap-2">
            <input
              key={vk}
              defaultValue={vk ? keyName(vk) : ""}
              placeholder="未设置"
              className="surface-stat w-24 rounded-lg px-2 py-1.5"
              aria-label="继续挂机热键键名"
              onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
              onBlur={(e) => {
                const text = e.currentTarget.value.trim();
                if (text === (vk ? keyName(vk) : "")) return;
                const key = text ? parseKeyText(text) : 0;
                if (key === null) {
                  e.currentTarget.value = vk ? keyName(vk) : "";
                  setSaveMsg("无法识别继续热键，请输入 T、F9 或 Space 等键名");
                  return;
                }
                patch((c) => {
                  c.Hotkey = { ...c.Hotkey, ResumeVirtualKey: key, ResumeIsMouse: false };
                });
              }}
            />
            {([["Ctrl", 2], ["Shift", 4], ["Alt", 1], ["Win", 8]] as const).map(([label, bit]) => (
              <label key={label} className="flex items-center gap-1">
                <Checkbox checked={(mods & bit) !== 0} label={`继续热键 ${label}`} onChange={() => patch((c) => {
                  c.Hotkey = { ...c.Hotkey, ResumeModifiers: (c.Hotkey?.ResumeModifiers ?? 6) ^ bit };
                })} />
                {label}
              </label>
            ))}
          </span>
        );
      },
    },
  ];
}
