import type { Dispatch, SetStateAction } from "react";
import { GhostButton, Toggle } from "../../components/ui";
import { keyName, parseKeyText, specDisplay } from "./helpers";
import type { RowDef } from "./helpers";

export type HotkeyTarget = "main" | "resume";
export type CaptureNotice = { target: HotkeyTarget; text: string } | null;

interface Context {
  hotkeyText: string;
  hotkeyInvalid: boolean;
  resumeHotkeyText: string;
  resumeHotkeyInvalid: boolean;
  captureTarget: HotkeyTarget | null;
  captureNotice: CaptureNotice;
  setHotkeyText: (value: string) => void;
  setHotkeyInvalid: (value: boolean) => void;
  setResumeHotkeyText: (value: string) => void;
  setResumeHotkeyInvalid: (value: boolean) => void;
  setCaptureTarget: Dispatch<SetStateAction<HotkeyTarget | null>>;
  setCaptureNotice: (value: CaptureNotice) => void;
}

const MOD_OPTIONS = [
  ["Ctrl", 2],
  ["Shift", 4],
  ["Alt", 1],
  ["Win", 8],
] as const;

function HotkeyEditor({
  ariaLabel,
  text,
  invalid,
  allowEmpty,
  vk,
  mods,
  isMouse,
  capturing,
  notice,
  duplicateWarning,
  onTextChange,
  onToggleMod,
  onToggleCapture,
  onClear,
}: {
  ariaLabel: string;
  text: string;
  invalid: boolean;
  allowEmpty?: boolean;
  vk: number;
  mods: number;
  isMouse: boolean;
  capturing: boolean;
  notice: string | null;
  duplicateWarning?: boolean;
  onTextChange: (value: string) => void;
  onToggleMod: (bit: number) => void;
  onToggleCapture: () => void;
  onClear?: () => void;
}) {
  return (
    <div className="flex w-full min-w-0 flex-col gap-1.5">
      <div
        className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border px-3 py-2 transition-colors"
        style={{
          background: "var(--surface-subtle)",
          borderColor: capturing ? "var(--accent-glow)" : "var(--border)",
        }}
      >
        <div className="flex flex-wrap items-center gap-2">
          <input
            value={text}
            placeholder={allowEmpty ? "未设置" : "键名"}
            aria-label={ariaLabel}
            onChange={(e) => onTextChange(e.target.value)}
            className="w-20 rounded-lg px-2.5 py-1 text-center text-sm font-medium outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: invalid
                ? "1px solid var(--danger)"
                : "1px solid var(--border)",
            }}
          />
          <span
            aria-hidden="true"
            className="hidden h-4 w-px sm:block"
            style={{ background: "var(--border)" }}
          />
          <div className="flex flex-wrap items-center gap-1.5">
            {MOD_OPTIONS.map(([label, bit]) => {
              const active = (mods & bit) !== 0;
              return (
                <button
                  key={label}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onToggleMod(bit)}
                  className="rounded-lg border px-2.5 py-1 text-xs font-medium transition-colors"
                  style={{
                    borderColor: active ? "var(--accent-glow)" : "var(--border)",
                    background: active
                      ? "color-mix(in srgb, var(--accent) 18%, transparent)"
                      : "transparent",
                    color: active ? "var(--text-primary)" : "var(--text-secondary)",
                  }}
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {capturing ? (
            <span
              className="rounded-lg border px-2.5 py-1 text-xs font-medium"
              style={{
                borderColor: "color-mix(in srgb, var(--accent-glow) 45%, transparent)",
                background: "color-mix(in srgb, var(--accent) 14%, transparent)",
                color: "var(--accent-glow)",
              }}
            >
              请按键或鼠标（Esc 取消）
            </span>
          ) : vk !== 0 ? (
            <span
              className="rounded-lg border px-2.5 py-1 font-mono text-xs"
              style={{
                background: "var(--side-left)",
                borderColor: "var(--border)",
                color: "var(--text-primary)",
              }}
            >
              {specDisplay(vk, mods, isMouse)}
            </span>
          ) : (
            <span
              className="rounded-lg border px-2.5 py-1 text-xs"
              style={{
                background: "var(--side-left)",
                borderColor: "var(--border)",
                color: "var(--text-muted)",
              }}
            >
              已关闭
            </span>
          )}
          <span data-capture-ui>
            <GhostButton small onClick={onToggleCapture}>
              {capturing ? "取消录制" : "点击记录"}
            </GhostButton>
          </span>
          {allowEmpty && vk !== 0 && onClear ? (
            <GhostButton small onClick={onClear}>
              关闭
            </GhostButton>
          ) : null}
        </div>
      </div>

      {invalid || duplicateWarning || notice ? (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 px-1 text-xs">
          {invalid ? (
            <span style={{ color: "var(--danger)" }}>
              无法识别该键名（示例：T / F9 / Space）
            </span>
          ) : null}
          {!invalid && duplicateWarning ? (
            <span style={{ color: "var(--warn)" }}>
              与主热键组合相同，请修改其中一项。
            </span>
          ) : null}
          {notice ? (
            <span style={{ color: "var(--text-secondary)" }}>{notice}</span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function hotkeysRows({
  hotkeyText,
  hotkeyInvalid,
  resumeHotkeyText,
  resumeHotkeyInvalid,
  captureTarget,
  captureNotice,
  setHotkeyText,
  setHotkeyInvalid,
  setResumeHotkeyText,
  setResumeHotkeyInvalid,
  setCaptureTarget,
  setCaptureNotice,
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
      desc: "输入键名并切换修饰键，或用「点击记录」录入键盘和鼠标。挂机时按一次暂停，暂停时再按停止。",
      keywords: "热键 主热键 按键 ctrl shift alt win 录制 鼠标",
      paths: ["Hotkey.VirtualKey", "Hotkey.IsMouse", "Hotkey.Modifiers"],
      render: (d, p) => {
        const mods = d.Hotkey?.Modifiers ?? 2;
        const vk = d.Hotkey?.VirtualKey ?? 0x54;
        const isMouse = d.Hotkey?.IsMouse ?? false;
        return (
          <HotkeyEditor
            ariaLabel="主热键键名"
            text={hotkeyText}
            invalid={hotkeyInvalid}
            vk={vk}
            mods={mods}
            isMouse={isMouse}
            capturing={captureTarget === "main"}
            notice={captureNotice?.target === "main" ? captureNotice.text : null}
            onTextChange={(text) => {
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
            onToggleMod={(bit) =>
              p((c) => {
                const cur = c.Hotkey?.Modifiers ?? 2;
                c.Hotkey = { ...(c.Hotkey ?? {}), Modifiers: cur ^ bit };
              })
            }
            onToggleCapture={() => {
              setCaptureNotice(null);
              setCaptureTarget((cur) => (cur === "main" ? null : "main"));
            }}
          />
        );
      },
    },
    {
      id: "hotkey-resume",
      section: "热键",
      title: "继续挂机热键",
      badge: "保存后生效",
      stack: true,
      desc: "暂停时按下可继续挂机。留空关闭，需与主热键使用不同组合。",
      keywords: "热键 恢复 继续 录制 鼠标",
      paths: ["Hotkey.ResumeVirtualKey", "Hotkey.ResumeModifiers", "Hotkey.ResumeIsMouse"],
      render: (d, p) => {
        const mainVk = d.Hotkey?.VirtualKey ?? 0x54;
        const mainMods = d.Hotkey?.Modifiers ?? 2;
        const mainIsMouse = d.Hotkey?.IsMouse ?? false;
        const vk = d.Hotkey?.ResumeVirtualKey ?? 0;
        const mods = d.Hotkey?.ResumeModifiers ?? 6;
        const isMouse = d.Hotkey?.ResumeIsMouse ?? false;
        const duplicateWarning =
          vk !== 0 && vk === mainVk && mods === mainMods && isMouse === mainIsMouse;
        return (
          <HotkeyEditor
            ariaLabel="继续挂机热键键名"
            text={resumeHotkeyText}
            invalid={resumeHotkeyInvalid}
            allowEmpty
            vk={vk}
            mods={mods}
            isMouse={isMouse}
            capturing={captureTarget === "resume"}
            notice={captureNotice?.target === "resume" ? captureNotice.text : null}
            duplicateWarning={duplicateWarning}
            onTextChange={(text) => {
              setResumeHotkeyText(text);
              const trimmed = text.trim();
              if (!trimmed) {
                setResumeHotkeyInvalid(false);
                p((c) => {
                  c.Hotkey = { ...(c.Hotkey ?? {}), ResumeVirtualKey: 0, ResumeIsMouse: false };
                });
                return;
              }
              const parsed = parseKeyText(trimmed);
              if (parsed !== null) {
                setResumeHotkeyInvalid(false);
                p((c) => {
                  c.Hotkey = { ...(c.Hotkey ?? {}), ResumeVirtualKey: parsed, ResumeIsMouse: false };
                });
              } else {
                setResumeHotkeyInvalid(true);
              }
            }}
            onToggleMod={(bit) =>
              p((c) => {
                const cur = c.Hotkey?.ResumeModifiers ?? 6;
                c.Hotkey = { ...(c.Hotkey ?? {}), ResumeModifiers: cur ^ bit };
              })
            }
            onToggleCapture={() => {
              setCaptureNotice(null);
              setCaptureTarget((cur) => (cur === "resume" ? null : "resume"));
            }}
            onClear={() => {
              setResumeHotkeyText("");
              setResumeHotkeyInvalid(false);
              setCaptureNotice(null);
              if (captureTarget === "resume") setCaptureTarget(null);
              p((c) => {
                c.Hotkey = { ...(c.Hotkey ?? {}), ResumeVirtualKey: 0, ResumeIsMouse: false };
              });
            }}
          />
        );
      },
    },
  ];
}

// Re-export helper for symmetry if callers ever need it; unused check avoided.
export { keyName };
