import { useEffect, useLayoutEffect, useState } from "react";
import type { ReactNode } from "react";
import { motion } from "framer-motion";
import { acquireMainDwmPreviewOverlay } from "../dwmPreviewControl";
import { useMotion } from "../motion";
import { AccentButton, GhostButton, Kbd, SectionTitle, cardStyle } from "./ui";

/**
 * F8：通用应用内 Modal（替代 window.confirm/alert，全应用唯一确认弹窗
 * 形态；后续 UI 迁移的 AppDialog 会复用它）。
 * 点遮罩或 Esc 关闭；确认按钮默认走 AccentButton。
 */
export function Modal({
  title,
  children,
  confirmLabel = "确定",
  cancelLabel = "取消",
  confirmDisabled,
  onConfirm,
  onClose,
}: {
  title: string;
  children: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  /** 确认键禁用（例如 StartConfirmDialog 首次 5 秒倒计时）。 */
  confirmDisabled?: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const { reduced } = useMotion();
  useLayoutEffect(() => acquireMainDwmPreviewOverlay(), []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const panelProps = {
    role: "dialog" as const,
    "aria-modal": true as const,
    "aria-label": title,
    className: "w-full max-w-sm p-5",
    style: {
      ...cardStyle(),
      background: "var(--surface-elevated)",
      backdropFilter: "blur(18px)",
      WebkitBackdropFilter: "blur(18px)",
    },
    onClick: (e: React.MouseEvent) => e.stopPropagation(),
  };
  const body = (
    <>
      <SectionTitle>{title}</SectionTitle>
      <div
        className="mt-3 text-sm"
        style={{ color: "var(--text-secondary)" }}
      >
        {children}
      </div>
      <div className="mt-4 flex justify-end gap-2">
        <GhostButton onClick={onClose}>
          {cancelLabel}
          <Kbd>Esc</Kbd>
        </GhostButton>
        <AccentButton onClick={onConfirm} disabled={confirmDisabled}>
          {confirmLabel}
        </AccentButton>
      </div>
    </>
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.55)" }}
      onClick={onClose}
      role="presentation"
    >
      {reduced ? (
        <div {...panelProps}>{body}</div>
      ) : (
        <motion.div
          {...panelProps}
          initial={{ opacity: 0, scale: 0.96, y: 6 }}
          animate={{ opacity: 1, scale: 1, y: 0 }}
          transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
        >
          {body}
        </motion.div>
      )}
    </div>
  );
}

/**
 * E2：带文本输入的 Modal 变体（NotePrompt：手动停止 / 反馈包的补充说明）。
 * 与 Modal 同壳（遮罩点击 / Esc 关闭），多一个多行输入框；确认时回传输入文本。
 */
export function TextInputModal({
  title,
  intro,
  placeholder = "补充说明（可选）",
  confirmLabel = "确定",
  cancelLabel = "取消",
  initialValue = "",
  extra,
  onConfirm,
  onClose,
}: {
  title: string;
  intro?: string;
  placeholder?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  initialValue?: string;
  extra?: ReactNode;
  onConfirm: (note: string) => void;
  onClose: () => void;
}) {
  const [value, setValue] = useState(initialValue);
  const { reduced } = useMotion();
  useLayoutEffect(() => acquireMainDwmPreviewOverlay(), []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const panelProps = {
    role: "dialog" as const,
    "aria-modal": true as const,
    "aria-label": title,
    className: "w-full max-w-sm p-5",
    style: {
      ...cardStyle(),
      background: "var(--surface-elevated)",
      backdropFilter: "blur(18px)",
      WebkitBackdropFilter: "blur(18px)",
    },
    onClick: (e: React.MouseEvent) => e.stopPropagation(),
  };
  const body = (
    <>
      <SectionTitle>{title}</SectionTitle>
      {intro ? (
        <div
          className="mt-3 text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          {intro}
        </div>
      ) : null}
      <textarea
        value={value}
        onChange={(e) => setValue(e.target.value)}
        placeholder={placeholder}
        rows={3}
        autoFocus
        aria-label={title}
        className="mt-3 w-full rounded-lg px-3 py-2 text-sm outline-none"
        style={{
          background: "var(--side-left)",
          color: "var(--text-primary)",
          border: "1px solid var(--border)",
        }}
      />
      {extra}
      <div className="mt-4 flex justify-end gap-2">
        <GhostButton onClick={onClose}>
          {cancelLabel}
          <Kbd>Esc</Kbd>
        </GhostButton>
        <AccentButton onClick={() => onConfirm(value)}>
          {confirmLabel}
        </AccentButton>
      </div>
    </>
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.55)" }}
      onClick={onClose}
      role="presentation"
    >
      {reduced ? (
        <div {...panelProps}>{body}</div>
      ) : (
        <motion.div
          {...panelProps}
          initial={{ opacity: 0, scale: 0.96, y: 6 }}
          animate={{ opacity: 1, scale: 1, y: 0 }}
          transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
        >
          {body}
        </motion.div>
      )}
    </div>
  );
}
