import { useState } from "react";
import { friendlyInvokeError, proxyInstall } from "../api";
import { useToast } from "./toast";
import { AccentButton, GhostButton, InlineNotice, cardStyle } from "./ui";

export interface ProxyUpdatePrompt {
  reason: string;
  gameRunning: boolean;
  gameDir: string | null;
}

export function ProxyUpdateDialog({
  reason,
  gameRunning,
  gameDir,
  allowContinue = false,
  onClose,
  onContinue,
  onUpdated,
}: ProxyUpdatePrompt & {
  allowContinue?: boolean;
  onClose: () => void;
  onContinue?: () => void;
  onUpdated?: (message: string) => void;
}) {
  const { pushToast } = useToast();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const onUpdate = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const res = await proxyInstall(gameDir ?? undefined);
      pushToast({ title: res.message, level: "success" });
      onUpdated?.(res.message);
      onClose();
    } catch (err) {
      setError(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "rgba(0, 0, 0, 0.55)" }}
      onClick={busy ? undefined : onClose}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="需要更新手柄代理文件"
        className="w-full max-w-md p-5"
        style={{
          ...cardStyle(),
          background: "var(--surface-elevated)",
          backdropFilter: "blur(18px)",
          WebkitBackdropFilter: "blur(18px)",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <h2 className="text-base font-bold">发现旧版手柄代理 DLL</h2>
        <p className="mt-2 text-sm leading-relaxed" style={{ color: "var(--text-secondary)" }}>
          {reason}
        </p>
        <p className="mt-2 text-xs leading-relaxed" style={{ color: "var(--text-muted)" }}>
          新版代理支持「仅在挂机激活期间接管 Steam Input、停机立即原子还原原 hook 字节」，以及完整的 System32 兼容回退链。
        </p>
        {gameRunning ? (
          <div className="mt-3">
            <InlineNotice level="warn">
              检测到游戏正在运行：若文件被占用请先退出游戏再更新，更新后需重启游戏生效。
            </InlineNotice>
          </div>
        ) : null}
        {error ? (
          <div className="mt-3">
            <InlineNotice level="error">{error}</InlineNotice>
          </div>
        ) : null}
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <GhostButton onClick={onClose} disabled={busy}>
            稍后再说
          </GhostButton>
          {allowContinue && onContinue ? (
            <GhostButton onClick={onContinue} disabled={busy}>
              忽略并继续挂机
            </GhostButton>
          ) : null}
          <AccentButton onClick={() => void onUpdate()} disabled={busy}>
            {busy ? "正在更新…" : "立即更新代理文件"}
          </AccentButton>
        </div>
      </div>
    </div>
  );
}
