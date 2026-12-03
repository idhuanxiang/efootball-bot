import { useCallback, useEffect, useState } from "react";
import { friendlyInvokeError, netStatus } from "../api";
import type { NetStatus } from "../api";
import { AccentButton, Card, Muted, PageContainer, SectionTitle } from "../components/ui";

/**
 * 网络页：调用 net_status；后端 v2-net 在 M4，当前命令未接入时
 * 诚实显示“未连接（v2-net 在 M4 接入）”，不许造假数据。
 * “游戏内覆盖层”一节只写规划文案，随 M4 的 v2-net 一起落地。
 */
export default function NetworkPage() {
  const [status, setStatus] = useState<NetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setBusy(true);
    try {
      const s = await netStatus();
      setStatus(s);
      setError(null);
    } catch (err) {
      setStatus(null);
      setError(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const connected = status?.connected === true;

  return (
    <PageContainer>
      <Card>
        <SectionTitle>网络状态</SectionTitle>
        <Muted>
          后端 v2-net 在 M4 接入；此前本页只显示 net_status 返回的真实状态。
        </Muted>
        <div className="mt-4 flex flex-wrap items-center gap-3">
          <span
            className="flex items-center gap-2 rounded-full px-3 py-1.5 text-sm font-semibold"
            style={{
              background: "var(--side-left)",
              color: connected ? "var(--toggle)" : "var(--text-muted)",
              border: "1px solid var(--border)",
            }}
          >
            <span
              className="block h-2 w-2 rounded-full"
              style={{
                background: connected ? "var(--toggle)" : "var(--text-muted)",
              }}
            />
            {connected ? "已连接" : "未连接（v2-net 在 M4 接入）"}
          </span>
          <AccentButton onClick={() => void load()} disabled={busy}>
            {busy ? "刷新中…" : "刷新"}
          </AccentButton>
        </div>
        {status ? (
          <div className="mt-4 grid grid-cols-3 gap-3 text-center">
            <div>
              <div className="text-xl font-bold">{status.servers_tested}</div>
              <div
                className="text-xs"
                style={{ color: "var(--text-secondary)" }}
              >
                已测节点 / {status.servers_total}
              </div>
            </div>
            <div className="col-span-2 text-left">
              <div className="text-sm font-medium">原因</div>
              <div
                className="text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {status.reason || "—"}
              </div>
            </div>
          </div>
        ) : (
          <p className="mt-4 text-sm" style={{ color: "var(--text-secondary)" }}>
            {error ?? "读取中…"}
          </p>
        )}
      </Card>

      <Card>
        <SectionTitle>游戏内覆盖层</SectionTitle>
        <Muted>
          规划中，随 M4 的 v2-net 一起落地。
        </Muted>
        <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
          覆盖层将在游戏画面内以浮窗形式展示当前节点的延迟档位与连接状态，
          与网络页共用同一份 net_status 数据。本页暂不展示实时数据，
          覆盖层的开关与样式随 M4 接入后再定。
        </p>
      </Card>
    </PageContainer>
  );
}
