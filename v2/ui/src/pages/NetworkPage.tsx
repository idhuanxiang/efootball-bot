import { useCallback, useEffect, useState } from "react";
import {
  friendlyInvokeError,
  netAddTarget,
  netMeasureAll,
  netOverlaySetVisible,
  netP2pDisable,
  netP2pEnable,
  netP2pStatus,
  netRecentMatches,
  netRemoveTarget,
  netSetMonitor,
  netStartMonitor,
  netStatus,
  netStopMonitor,
  netTargets,
} from "../api";
import type { MatchSummaryDto, P2pStatus, TargetDto } from "../api";
import type { NetStatus } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
  Toggle,
} from "../components/ui";

/**
 * 网络页（M4）：net_status 真实数据，1 秒轮询；目标表 CRUD、监控启停、
 * 最近对局、强制 P2P、游戏内覆盖层开关。未知值（延迟类 -1、loss -1）
 * 一律显示 "—"，不编造数据；后端命令未接入时友好降级。
 */

/** 延迟类字段：-1 表示未知。 */
function ms(v: number): string {
  return v < 0 ? "—" : `${v} ms`;
}

/** 丢包：-1 表示未知，不显示 0%/100%。 */
function loss(v: number): string {
  return v < 0 ? "—" : `${v}%`;
}

function text(v: string): string {
  return v ? v : "—";
}

const TARGET_KINDS = ["game", "update", "candidate", "domain", "manual"] as const;

/** 延迟曲线：取最近 60 个点画 inline SVG 折线（-1 的点跳过）。 */
function DelayCurve({ curve }: { curve: number[] }) {
  const pts = curve.slice(-60).filter((v) => v >= 0);
  if (pts.length < 2) {
    return (
      <p className="mt-3 text-sm" style={{ color: "var(--text-muted)" }}>
        暂无曲线数据
      </p>
    );
  }
  const W = 120;
  const H = 40;
  const max = Math.max(...pts);
  const step = pts.length > 1 ? W / (pts.length - 1) : W;
  const points = pts
    .map((v, i) => `${(i * step).toFixed(1)},${(H - 2 - (v / max) * (H - 4)).toFixed(1)}`)
    .join(" ");
  return (
    <svg
      viewBox={`0 0 ${W} ${H}`}
      preserveAspectRatio="none"
      className="mt-3 h-20 w-full"
      role="img"
      aria-label={`最近延迟曲线，最高 ${max} 毫秒`}
    >
      <polyline
        points={points}
        fill="none"
        stroke="var(--accent)"
        strokeWidth={1.5}
        vectorEffect="non-scaling-stroke"
        strokeLinejoin="round"
        strokeLinecap="round"
      />
    </svg>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <div className="text-xl font-bold">{value}</div>
      <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
        {label}
      </div>
    </div>
  );
}

export default function NetworkPage() {
  const [status, setStatus] = useState<NetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [targets, setTargets] = useState<TargetDto[]>([]);
  const [targetsError, setTargetsError] = useState<string | null>(null);
  const [matches, setMatches] = useState<MatchSummaryDto[]>([]);
  const [matchesError, setMatchesError] = useState<string | null>(null);
  const [p2p, setP2p] = useState<P2pStatus | null>(null);
  const [p2pError, setP2pError] = useState<string | null>(null);
  const [p2pMsg, setP2pMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [overlayMsg, setOverlayMsg] = useState<string | null>(null);

  // 新增目标表单
  const [newIp, setNewIp] = useState("");
  const [newPort, setNewPort] = useState("");
  const [newKind, setNewKind] = useState<string>("game");
  const [newLabel, setNewLabel] = useState("");
  // 强制 P2P：exe 路径 + 是否同时开 TCP
  const [exePath, setExePath] = useState("");
  const [tcpToo, setTcpToo] = useState(false);

  const loadStatus = useCallback(async () => {
    try {
      const s = await netStatus();
      setStatus(s);
      setError(null);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  const loadTargets = useCallback(async () => {
    try {
      setTargets(await netTargets());
      setTargetsError(null);
    } catch (err) {
      setTargetsError(friendlyInvokeError(err));
    }
  }, []);

  const loadMatches = useCallback(async () => {
    try {
      setMatches(await netRecentMatches());
      setMatchesError(null);
    } catch (err) {
      setMatchesError(friendlyInvokeError(err));
    }
  }, []);

  const loadP2p = useCallback(async () => {
    try {
      setP2p(await netP2pStatus());
      setP2pError(null);
    } catch (err) {
      setP2pError(friendlyInvokeError(err));
    }
  }, []);

  // 1 秒轮询 net_status；最近对局每 10 秒刷新一次；卸载时清理。
  useEffect(() => {
    void loadStatus();
    void loadTargets();
    void loadMatches();
    void loadP2p();
    const statusTimer = window.setInterval(() => void loadStatus(), 1000);
    const matchesTimer = window.setInterval(() => void loadMatches(), 10000);
    return () => {
      window.clearInterval(statusTimer);
      window.clearInterval(matchesTimer);
    };
  }, [loadStatus, loadTargets, loadMatches, loadP2p]);

  /** 通用动作包装：忙态 + 友好错误，成功后可刷新指定数据。 */
  const runAction = useCallback(
    async (key: string, fn: () => Promise<void>, after?: () => Promise<void>) => {
      setBusy(key);
      setActionError(null);
      try {
        await fn();
        if (after) await after();
      } catch (err) {
        setActionError(friendlyInvokeError(err));
      } finally {
        setBusy(null);
      }
    },
    [],
  );

  const connected = status?.connected === true;
  const monitoring = status?.monitoring === true;

  const onMeasureAll = () =>
    runAction("measure", async () => {
      await netMeasureAll();
    }, loadTargets);

  const onToggleMonitor = () =>
    runAction(
      "monitor",
      async () => {
        if (monitoring) await netStopMonitor();
        else await netStartMonitor(true);
      },
      async () => {
        await loadStatus();
        await loadMatches();
      },
    );

  const onAddTarget = () => {
    const ip = newIp.trim();
    const port = Number(newPort);
    if (!ip) {
      setActionError("请填写 IP 或域名");
      return;
    }
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      setActionError("端口需为 1–65535 的整数");
      return;
    }
    void runAction(
      "add",
      async () => {
        await netAddTarget({
          label: newLabel.trim(),
          kind: newKind,
          ip,
          port,
          // 与 C# NetworkToolkit 同口径：443/80 走 TCP 建连，其余走 ICMP。
          use_icmp: port !== 443 && port !== 80,
        });
      },
      async () => {
        await loadTargets();
        setNewIp("");
        setNewPort("");
        setNewLabel("");
      },
    );
  };

  const onRemoveTarget = (t: TargetDto) => {
    if (!window.confirm(`确定删除目标「${t.label || t.ip}」吗？`)) return;
    void runAction("remove", async () => {
      await netRemoveTarget(t.id);
    }, loadTargets);
  };

  const onSetMonitor = (t: TargetDto, on: boolean) =>
    runAction(`monitor-${t.id}`, async () => {
      await netSetMonitor(t.id, on);
    }, loadTargets);

  const onP2pEnable = () => {
    const path = exePath.trim();
    if (!path) {
      setP2pMsg("请先填写 eFootball.exe 的完整路径");
      return;
    }
    setP2pMsg(null);
    setBusy("p2p-enable");
    netP2pEnable(path, tcpToo)
      .then((msg) => {
        setP2pMsg(msg || "已开启");
        return loadP2p();
      })
      .catch((err: unknown) => setP2pMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  const onP2pDisable = () => {
    setP2pMsg(null);
    setBusy("p2p-disable");
    netP2pDisable()
      .then((msg) => {
        setP2pMsg(msg || "已关闭");
        return loadP2p();
      })
      .catch((err: unknown) => setP2pMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  const onOverlay = (visible: boolean) => {
    setOverlayMsg(null);
    setBusy("overlay");
    netOverlaySetVisible(visible)
      .then(() => setOverlayMsg(visible ? "覆盖层已显示" : "覆盖层已隐藏"))
      .catch((err: unknown) => setOverlayMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  const inputStyle = {
    background: "var(--side-left)",
    color: "var(--text-primary)",
    border: "1px solid var(--border)",
  } as const;

  return (
    <PageContainer>
      <Card>
        <SectionTitle>网络状态</SectionTitle>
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
            {connected ? "已连接" : "未连接"}
          </span>
          <AccentButton
            onClick={() => void onToggleMonitor()}
            disabled={busy !== null}
          >
            {busy === "monitor"
              ? "处理中…"
              : monitoring
                ? "停止监控"
                : "开始监控"}
          </AccentButton>
          <GhostButton onClick={onMeasureAll} disabled={busy !== null}>
            {busy === "measure" ? "测速中…" : "测速全部"}
          </GhostButton>
        </div>
        {status ? (
          <>
            <div className="mt-4 grid grid-cols-3 gap-3 text-center">
              <Stat label={`延迟（${text(status.delay_source)}）`} value={ms(status.delay_ms)} />
              <Stat label="丢包" value={loss(status.loss_pct)} />
              <Stat label="抖动" value={ms(status.jitter_ms)} />
              <Stat label="远端" value={text(status.remote)} />
              <Stat label="地区" value={text(status.region)} />
              <Stat label="模式" value={text(status.mode)} />
              <Stat label="上行" value={`${status.up_pps} pps · ${status.up_kbps} kbps`} />
              <Stat label="下行" value={`${status.down_pps} pps · ${status.down_kbps} kbps`} />
              <Stat label="对端数" value={`${status.peers}`} />
              <Stat label="STUN RTT" value={ms(status.stun_rtt_ms)} />
              <Stat
                label={`服务器 RTT（${text(status.server_label)}）`}
                value={ms(status.server_rtt_ms)}
              />
              <Stat label="信号格数" value={status.bars.toFixed(1)} />
            </div>
            <div
              className="mt-4 grid grid-cols-2 gap-3 text-sm"
              style={{ color: "var(--text-secondary)" }}
            >
              <div>
                <span style={{ color: "var(--text-muted)" }}>测速：</span>
                {text(status.speed_tests)}
              </div>
              <div>
                <span style={{ color: "var(--text-muted)" }}>Ping：</span>
                {text(status.ping_status)}
                {status.tcping_ms >= 0 ? ` · TCPing ${status.tcping_ms} ms` : ""}
              </div>
              <div>
                <span style={{ color: "var(--text-muted)" }}>方向：</span>
                {text(status.direction)}
              </div>
              <div>
                <span style={{ color: "var(--text-muted)" }}>中继：</span>
                {status.via_relay ? "经中继" : "直连"}
              </div>
              <div className="col-span-2">
                <span style={{ color: "var(--text-muted)" }}>原因：</span>
                {text(status.reason)}
              </div>
              {status.note ? (
                <div className="col-span-2">
                  <span style={{ color: "var(--text-muted)" }}>备注：</span>
                  {status.note}
                </div>
              ) : null}
              <div className="col-span-2">
                <span style={{ color: "var(--text-muted)" }}>已测节点：</span>
                {status.servers_tested} / {status.servers_total}
              </div>
            </div>
            <div className="mt-4">
              <div className="text-sm font-medium">延迟曲线（最近 60 点）</div>
              <DelayCurve curve={status.curve ?? []} />
            </div>
          </>
        ) : (
          <p className="mt-4 text-sm" style={{ color: "var(--text-secondary)" }}>
            {error ?? "读取中…"}
          </p>
        )}
        {error && status ? (
          <p className="mt-3 text-xs" style={{ color: "var(--text-muted)" }}>
            轮询失败：{error}
          </p>
        ) : null}
        {actionError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {actionError}
          </p>
        ) : null}
      </Card>

      <Card>
        <SectionTitle>目标</SectionTitle>
        <Muted>测速目标：标签 / IP / 端口 / 类型 / 国家·城市 / 最近延迟。</Muted>
        {targetsError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {targetsError}
          </p>
        ) : targets.length === 0 ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            暂无目标
          </p>
        ) : (
          <div className="mt-3 flex flex-col gap-2">
            {targets.map((t) => (
              <div
                key={t.id}
                className="flex flex-wrap items-center gap-3 rounded-xl px-3 py-2.5 text-sm"
                style={{
                  background: "var(--side-left)",
                  border: "1px solid var(--border)",
                }}
              >
                <div className="min-w-0 flex-1">
                  <div className="font-medium">{t.label || t.ip}</div>
                  <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                    {t.ip}:{t.port} · {t.kind}
                    {t.country || t.region
                      ? ` · ${[t.country, t.region].filter(Boolean).join(" ")}`
                      : ""}
                    {t.use_icmp ? " · ICMP" : ""}
                  </div>
                </div>
                <span className="font-semibold">{ms(t.last_ms)}</span>
                <span className="flex items-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
                  监控
                  <Toggle
                    checked={t.monitor}
                    label={`监控目标 ${t.label || t.ip}`}
                    onChange={(next) => void onSetMonitor(t, next)}
                  />
                </span>
                <GhostButton
                  onClick={() => onRemoveTarget(t)}
                  disabled={busy !== null}
                >
                  删除
                </GhostButton>
              </div>
            ))}
          </div>
        )}
        <div className="mt-4 flex flex-wrap items-end gap-2">
          <label className="flex flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
            IP / 域名
            <input
              value={newIp}
              onChange={(e) => setNewIp(e.target.value)}
              placeholder="如 203.0.113.1"
              className="w-40 rounded-lg px-2 py-1.5 text-sm outline-none"
              style={inputStyle}
            />
          </label>
          <label className="flex flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
            端口
            <input
              value={newPort}
              onChange={(e) => setNewPort(e.target.value)}
              placeholder="如 5730"
              inputMode="numeric"
              className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
              style={inputStyle}
            />
          </label>
          <label className="flex flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
            类型
            <select
              value={newKind}
              onChange={(e) => setNewKind(e.target.value)}
              className="rounded-lg px-2 py-1.5 text-sm outline-none"
              style={inputStyle}
            >
              {TARGET_KINDS.map((k) => (
                <option key={k} value={k}>
                  {k}
                </option>
              ))}
            </select>
          </label>
          <label className="flex flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
            标签（可选）
            <input
              value={newLabel}
              onChange={(e) => setNewLabel(e.target.value)}
              placeholder="如 日本节点"
              className="w-32 rounded-lg px-2 py-1.5 text-sm outline-none"
              style={inputStyle}
            />
          </label>
          <AccentButton onClick={onAddTarget} disabled={busy !== null}>
            {busy === "add" ? "添加中…" : "新增目标"}
          </AccentButton>
        </div>
      </Card>

      <Card>
        <SectionTitle>最近对局</SectionTitle>
        {matchesError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {matchesError}
          </p>
        ) : matches.length === 0 ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            暂无对局记录
          </p>
        ) : (
          <div className="mt-3 flex flex-col gap-2">
            {matches.map((m, i) => (
              <div
                key={`${m.started_at}-${i}`}
                className="rounded-xl px-3 py-2.5 text-sm"
                style={{
                  background: "var(--side-left)",
                  border: "1px solid var(--border)",
                }}
              >
                <div className="flex flex-wrap justify-between gap-2">
                  <span className="font-medium">
                    {m.mode || "—"} · {m.remote || "—"}
                    {m.region ? `（${m.region}）` : ""}
                  </span>
                  <span style={{ color: "var(--text-secondary)" }}>
                    {m.started_at}
                  </span>
                </div>
                <div className="mt-1 text-xs" style={{ color: "var(--text-secondary)" }}>
                  平均 {ms(m.avg_ms)} · 最小 {ms(m.min_ms)} · 最大 {ms(m.max_ms)} ·
                  P95 {ms(m.p95_ms)} · 抖动 {ms(m.jitter_ms)} · 丢包 {loss(m.loss_pct)} ·
                  采样 {m.samples} · 时长 {m.duration_sec}s · 评级 {m.grade || "—"} ·
                  信号 {m.bars.toFixed(1)} 格
                  {m.tcping_ms >= 0 ? ` · TCPing ${m.tcping_ms} ms` : ""}
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card>
        <SectionTitle>强制 P2P</SectionTitle>
        <Muted>直连失败时强制走 P2P；仅 Windows 可用。</Muted>
        {p2pError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {p2pError}
          </p>
        ) : p2p ? (
          <div className="mt-3 flex flex-col gap-2 text-sm">
            <div className="flex justify-between gap-4">
              <span style={{ color: "var(--text-secondary)" }}>P2P</span>
              <span className="font-medium">{p2p.enabled ? "已开启" : "未开启"}</span>
            </div>
            <div className="flex justify-between gap-4">
              <span style={{ color: "var(--text-secondary)" }}>TCP</span>
              <span className="font-medium">{p2p.tcp_enabled ? "已开启" : "未开启"}</span>
            </div>
            {p2p.diagnose ? (
              <p style={{ color: "var(--text-secondary)" }}>{p2p.diagnose}</p>
            ) : null}
          </div>
        ) : (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            读取中…
          </p>
        )}
        <label className="mt-4 flex flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
          eFootball.exe 完整路径
          <input
            value={exePath}
            onChange={(e) => setExePath(e.target.value)}
            placeholder="如 C:\Program Files\eFootball\eFootball.exe"
            className="w-full rounded-lg px-2 py-1.5 text-sm outline-none"
            style={inputStyle}
          />
        </label>
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={tcpToo}
              onChange={(e) => setTcpToo(e.target.checked)}
            />
            同时开启 TCP
          </label>
          <AccentButton onClick={onP2pEnable} disabled={busy !== null}>
            {busy === "p2p-enable" ? "开启中…" : "开启 P2P"}
          </AccentButton>
          <GhostButton onClick={onP2pDisable} disabled={busy !== null}>
            {busy === "p2p-disable" ? "关闭中…" : "关闭 P2P"}
          </GhostButton>
        </div>
        {p2pMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {p2pMsg}
          </p>
        ) : null}
      </Card>

      <Card>
        <SectionTitle>游戏内覆盖层</SectionTitle>
        <Muted>
          覆盖层为置顶透明小窗；独占全屏下会被游戏盖住，请用无边框/窗口化运行游戏。
        </Muted>
        <div className="mt-4 flex flex-wrap gap-3">
          <AccentButton onClick={() => onOverlay(true)} disabled={busy !== null}>
            {busy === "overlay" ? "处理中…" : "显示覆盖层"}
          </AccentButton>
          <GhostButton onClick={() => onOverlay(false)} disabled={busy !== null}>
            隐藏覆盖层
          </GhostButton>
        </div>
        {overlayMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {overlayMsg}
          </p>
        ) : null}
      </Card>
    </PageContainer>
  );
}
