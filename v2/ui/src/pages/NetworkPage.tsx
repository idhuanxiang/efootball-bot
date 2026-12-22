import { Dropdown } from "../components/Dropdown";
import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  fastgithubApply,
  fastgithubRestore,
  fastgithubStatus,
  fixFullscreen,
  friendlyInvokeError,
  netAddTarget,
  netMeasureAll,
  netMeasureCancel,
  netP2pDisable,
  netP2pEnable,
  netP2pStatus,
  netRecentMatches,
  netRemoveTarget,
  netSetMonitor,
  netStartMonitor,
  netStatus,
  overlayClose,
  overlayOpen,
  overlayStatus,
  netStopMonitor,
  netTargets,
  sameNetStatus,
} from "../api";
import type { MatchSummaryDto, P2pStatus, TargetDto } from "../api";
import type { NetStatus } from "../api";
import {
  AccentButton,
  Card,
  Checkbox,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
  Toggle,
} from "../components/ui";
import { Modal } from "../components/Modal";
import { createGuardedPolling, createPollLane, waitForPoll } from "../guardedPolling";
import { startVisibilityInterval } from "../visibilityInterval";

/**
 * 网络页（M4）：net_status 真实数据，1 秒轮询；目标表 CRUD、监控启停、
 * 最近对局、强制 P2P、游戏内覆盖层开关。未知值（延迟类 -1、loss -1）
 * 一律显示 "—"，不编造数据；后端命令未接入时友好降级。
 */

/** 延迟类字段：-1 或非有限数表示未知。P1-4：0 不显示成 “0 ms”——
 * 本机 ping 全是 <1ms（ICMP 被本地/代理应答），0 是取整后的亚毫秒值，
 * 显示 “<1ms” 才诚实；游戏服目标全部为 0 时另有“延迟不可信”提示
 *（见目标表下方）。 */
function ms(v: number): string {
  if (typeof v !== "number" || !Number.isFinite(v) || v < 0) return "—";
  if (v === 0) return "<1ms";
  return `${v} ms`;
}

/** 丢包：-1 表示未知，不显示 0%/100%。F10：一位小数。 */
function loss(v: number): string {
  return typeof v !== "number" || !Number.isFinite(v) || v < 0
    ? "—"
    : `${v.toFixed(1)}%`;
}

/** F5：信号格数，<0 或非有限数显示 —，不再是“-1.0 格”。 */
function bars(v: number): string {
  return typeof v !== "number" || !Number.isFinite(v) || v < 0
    ? "—"
    : v.toFixed(1);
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
  // F17：全 0 点位时 max=0 会让 v/max 得 NaN，分母保底 1。
  const safeMax = max > 0 ? max : 1;
  const step = pts.length > 1 ? W / (pts.length - 1) : W;
  const points = pts
    .map((v, i) => `${(i * step).toFixed(1)},${(H - 2 - (v / safeMax) * (H - 4)).toFixed(1)}`)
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
    <div className="min-w-0 rounded-xl border border-[var(--border)] bg-[var(--side-left)] px-3 py-3 sm:px-4">
      <div className="text-xs" style={{ color: "var(--text-secondary)" }}>{label}</div>
      <div className="mt-1 break-words text-xl font-semibold tabular-nums sm:text-2xl"
        style={{ color: value === "—" ? "var(--text-muted)" : undefined }}>{value}</div>
    </div>
  );
}

/**
 * 目标行（memo）：net_status 每秒轮询引起父级重渲染时，只要 targets
 * 数组里的对象引用没变（测速/增删才换），155 行都不重渲染。
 */
const TargetRow = memo(function TargetRow({
  t,
  disabled,
  onSetMonitor,
  onRemoveTarget,
}: {
  t: TargetDto;
  disabled: boolean;
  onSetMonitor: (t: TargetDto, on: boolean) => void;
  onRemoveTarget: (t: TargetDto) => void;
}) {
  return (
    <div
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
      <span className="w-16 shrink-0 text-right font-semibold" style={{ fontVariantNumeric: "tabular-nums" }}>{ms(t.last_ms)}</span>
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
        disabled={disabled}
      >
        删除
      </GhostButton>
    </div>
  );
});

const lanes = {
  status: createPollLane(), targets: createPollLane(), matches: createPollLane(),
  p2p: createPollLane(), fg: createPollLane(), overlay: createPollLane(),
};
const READ_DELAY_MS = 15_000;
const READ_DELAY_ERROR = new Error("请求超时（15 秒无响应），请检查网络后重试");

export default function NetworkPage({
  onGoGithub,
  view = "all",
}: {
  /** L1：跳到工具 > GitHub > 访问加速。 */
  onGoGithub?: () => void;
  view?: "ping" | "monitor" | "line" | "all";
}) {
  const [status, setStatus] = useState<NetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [targets, setTargets] = useState<TargetDto[]>([]);
  // P1-3：目标表三态——加载中 / 空且有错 / 已加载。此前没有加载态，
  // 首个 net_targets 请求还在飞时 targets 仍是初始 []，直接渲染
  // “暂无目标”，与“真的没有目标”无法区分（上机实测启动 16 秒内
  // 进网络页即见此问题）。targetsLoading 只在首次请求落定前为真。
  const [targetsLoading, setTargetsLoading] = useState(true);
  const [targetsError, setTargetsError] = useState<string | null>(null);
  const [matches, setMatches] = useState<MatchSummaryDto[]>([]);
  const [matchesError, setMatchesError] = useState<string | null>(null);
  const [p2p, setP2p] = useState<P2pStatus | null>(null);
  const [p2pError, setP2pError] = useState<string | null>(null);
  const [p2pMsg, setP2pMsg] = useState<string | null>(null);
  const [fgMsg, setFgMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  // 游戏内延迟悬浮窗（贴游戏画面右上角；开着时按钮变「关闭悬浮窗」）。
  const [overlayOn, setOverlayOn] = useState(false);
  // F4：测速结果反馈；F8：待删除目标（Modal 确认用）
  const [measureMsg, setMeasureMsg] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<TargetDto | null>(null);
  // J3：延迟筛选（只看 ≤ N ms）+ 服务器文本筛选（纯前端）。
  const [maxMs, setMaxMs] = useState("150");
  const [targetQuery, setTargetQuery] = useState("");
  // J4：全屏兼容结果反馈。
  const [fullscreenMsg, setFullscreenMsg] = useState<string | null>(null);

  // 新增目标表单
  const [newIp, setNewIp] = useState("");
  const [newPort, setNewPort] = useState("");
  const [newKind, setNewKind] = useState<string>("game");
  const [newLabel, setNewLabel] = useState("");
  // 强制 P2P：exe 路径 + 是否同时开 TCP
  const [exePath, setExePath] = useState("");
  const [tcpToo, setTcpToo] = useState(false);
  // W6：更新服加速状态（fastgithub_status 标记段是否非空）。
  const [fgApplied, setFgApplied] = useState<boolean | null>(null);

  const [readers] = useState(() => ({
    status: createGuardedPolling(lanes.status),
    targets: createGuardedPolling(lanes.targets),
    matches: createGuardedPolling(lanes.matches),
    p2p: createGuardedPolling(lanes.p2p),
    fg: createGuardedPolling(lanes.fg),
    overlay: createGuardedPolling(lanes.overlay),
  }));
  const targetsCountRef = useRef(0);
  const loadFgApplied = useCallback((refresh = true) => readers.fg.run(async (isCurrent) => {
    try {
      const map = await fastgithubStatus();
      if (isCurrent()) setFgApplied(Object.keys(map).length > 0);
    } catch {
      if (isCurrent()) setFgApplied(null);
    }
  }, refresh), [readers]);

  const loadStatus = useCallback((refresh = true) => readers.status.run(async (isCurrent) => {
    if (document.hidden) return;
    try {
      const next = await netStatus();
      if (!isCurrent()) return;
      // 停止监控时保留同一引用，不重渲染整张目标表。
      setStatus((prev) => (sameNetStatus(prev, next) ? prev : next));
      setError(null);
    } catch (err) {
      if (isCurrent()) setError(friendlyInvokeError(err));
    }
  }, refresh), [readers]);

  const loadTargets = useCallback((refresh = true) => readers.targets.run(async (isCurrent) => {
    try {
      const next = await waitForPoll(netTargets, READ_DELAY_MS, () => {
        if (!isCurrent()) return;
        setTargetsError(friendlyInvokeError(READ_DELAY_ERROR));
        setTargetsLoading(false);
      });
      if (!isCurrent()) return;
      targetsCountRef.current = next.length;
      setTargets(next);
      setTargetsError(null);
    } catch (err) {
      if (isCurrent()) setTargetsError(friendlyInvokeError(err));
    } finally {
      if (isCurrent()) setTargetsLoading(false);
    }
  }, refresh), [readers]);

  const loadMatches = useCallback((refresh = true) => readers.matches.run(async (isCurrent) => {
    try {
      const next = await netRecentMatches();
      if (!isCurrent()) return;
      setMatches(next);
      setMatchesError(null);
    } catch (err) {
      if (isCurrent()) setMatchesError(friendlyInvokeError(err));
    }
  }, refresh), [readers]);

  const loadP2p = useCallback((refresh = true) => readers.p2p.run(async (isCurrent) => {
    try {
      const next = await waitForPoll(netP2pStatus, READ_DELAY_MS, () => {
        if (isCurrent()) setP2pError(friendlyInvokeError(READ_DELAY_ERROR));
      });
      if (!isCurrent()) return;
      setP2p(next);
      setP2pError(null);
    } catch (err) {
      if (isCurrent()) setP2pError(friendlyInvokeError(err));
    }
  }, refresh), [readers]);

  const loadOverlay = useCallback((refresh = true) => readers.overlay.run(async (isCurrent) => {
    try {
      const active = await overlayStatus();
      if (isCurrent()) setOverlayOn(active);
    } catch {
      if (isCurrent()) setOverlayOn(false);
    }
  }, refresh), [readers]);

  useEffect(() => {
    const cleanups: Array<() => void> = [];
    if (view !== "line") {
      cleanups.push(readers.status.connect(), readers.targets.connect(), readers.overlay.connect());
      void loadStatus();
      void loadTargets();
      void loadOverlay();
      cleanups.push(
        startVisibilityInterval(() => void loadStatus(false), 1000, { immediate: false }),
      );
      // 空表可能还在懒加载播种；有结果后不再每 5 秒重复拉。
      const targetsTimer = window.setInterval(() => {
        if (!document.hidden && targetsCountRef.current === 0) void loadTargets(false);
      }, 5000);
      cleanups.push(() => window.clearInterval(targetsTimer));
    }
    if (view === "all" || view === "monitor") {
      cleanups.push(readers.matches.connect());
      void loadMatches();
      const matchesTimer = window.setInterval(() => {
        if (!document.hidden) void loadMatches(false);
      }, 10000);
      cleanups.push(() => window.clearInterval(matchesTimer));
    }
    if (view === "all" || view === "line") {
      cleanups.push(readers.p2p.connect(), readers.fg.connect());
      void loadP2p();
      void loadFgApplied();
    }
    return () => cleanups.forEach((dispose) => dispose());
  }, [view, readers, loadStatus, loadTargets, loadMatches, loadP2p, loadFgApplied, loadOverlay]);

  /** 通用动作包装：忙态 + 友好错误，成功后可刷新指定数据。 */
  const runAction = useCallback(
    async (
      key: string,
      fn: () => Promise<void>,
      after?: () => Promise<void>,
      affected: Array<{ hold: () => () => void }> = [],
    ) => {
      const release = affected.map((reader) => reader.hold());
      setBusy(key);
      setActionError(null);
      try {
        try {
          await fn();
        } finally {
          release.forEach((resume) => resume());
        }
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

  // F4：测速结果不再丢弃——把返回的 {id, ms}[] 合并进 targets 显示出来。
  const onMeasureAll = () =>
    runAction("measure", async () => {
      const results = await netMeasureAll();
      const hit = new Map(results.map((r) => [r.id, r.ms]));
      setTargets((prev) =>
        prev.map((t) => {
          const r = hit.get(t.id);
          return r !== undefined && r >= 0 ? { ...t, last_ms: r } : t;
        }),
      );
      // 口径：toast 只计服务端行，与页面「已测节点 x / servers_total」
      // 一致。后端测速会把 5 个 GitHub 验证域（kind=domain）一起测掉，
      // 照结果条数报会说 160，而 servers_total 只计 155 条服务器行
      //（bot_host.rs net_status_inner；验证域不是服务器）。
      const serverIds = new Set(
        targets.filter((t) => t.kind !== "domain").map((t) => t.id),
      );
      // 目标表尚未加载完时无法区分验证域，退回全量计数（只影响
      // 进页头几秒就点测速的极端情况；列表一到即按服务端行计）。
      const shown = results.filter(
        (r) => r.ms >= 0 && (serverIds.size === 0 || serverIds.has(r.id)),
      ).length;
      setMeasureMsg(
        results.length === 0
          ? "测速完成，未返回任何结果"
          : `测速完成，已更新 ${shown} 个目标的延迟`,
      );
    }, undefined, [readers.targets]);

  const onToggleMonitor = () =>
    runAction(
      "monitor",
      async () => {
        if (monitoring) await netStopMonitor();
        else await netStartMonitor(true);
      },
      async () => {
        await Promise.all([loadStatus(), loadMatches()]);
      },
      [readers.status, readers.matches],
    );

  // J2：测速取消（net_measure_cancel 置位，后端提前返回已测部分）。
  const onMeasureCancel = async () => {
    try {
      await netMeasureCancel();
      setMeasureMsg("已取消测速（保留已测出的结果）");
    } catch (err) {
      setMeasureMsg(friendlyInvokeError(err));
    }
  };

  // J4：全屏兼容（把游戏窗口切无边框窗口化，Windows-only）。
  const onFixFullscreen = async () => {
    setFullscreenMsg(null);
    setBusy("fullscreen");
    try {
      const r = await fixFullscreen();
      setFullscreenMsg(r.message || "已切换");
    } catch (err) {
      setFullscreenMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
    }
  };

  // J3：纯前端过滤后的目标列表。
  const maxMsNum = maxMs.trim() === "" ? null : Number(maxMs);
  const q = targetQuery.trim().toLowerCase();
  // P1-4：游戏服目标延迟全为 0（显示 <1ms）→ 提示“延迟不可信”。
  // 旧条件是“全部已测目标均为 0”，但更新源目标总有 2~5ms 非零值，
  // 条件永不成立；而真正该提示的是游戏服——它们全是 <1ms（ICMP 被
  // 本地/代理应答所致；-1 是未测，不计入）。
  const measuredGameTargets = targets.filter(
    (t) => t.kind === "game" && t.last_ms >= 0,
  );
  const allGameLatencyZero =
    measuredGameTargets.length > 0 &&
    measuredGameTargets.every((t) => t.last_ms === 0);
  const shownTargets = targets.filter((t) => {
    if (maxMsNum !== null && Number.isFinite(maxMsNum)) {
      if (t.last_ms < 0 || t.last_ms > maxMsNum) return false;
    }
    if (q) {
      const hay = `${t.label} ${t.ip} ${t.kind} ${t.country} ${t.region}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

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
      [readers.targets],
    );
  };

  // F8：删除确认改用应用内 Modal，不再用 window.confirm。
  const onRemoveTarget = useCallback((t: TargetDto) => {
    setPendingDelete(t);
  }, []);

  const confirmRemoveTarget = () => {
    const t = pendingDelete;
    if (!t) return;
    setPendingDelete(null);
    void runAction("remove", async () => {
      await netRemoveTarget(t.id);
    }, loadTargets, [readers.targets]);
  };

  const onSetMonitor = useCallback(
    (t: TargetDto, on: boolean) =>
      runAction(`monitor-${t.id}`, async () => {
        await netSetMonitor(t.id, on);
      }, loadTargets, [readers.targets]),
    [runAction, loadTargets, readers],
  );

  const onP2pEnable = () => {
    const path = (exePath.trim() || p2p?.exe_path || "").trim();
    if (!path) {
      setP2pMsg("请先填写 eFootball.exe 的完整路径");
      return;
    }
    setP2pMsg(null);
    setBusy("p2p-enable");
    const resume = readers.p2p.hold();
    netP2pEnable(path, tcpToo).finally(resume)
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
    const resume = readers.p2p.hold();
    netP2pDisable().finally(resume)
      .then((msg) => {
        setP2pMsg(msg || "已关闭");
        return loadP2p();
      })
      .catch((err: unknown) => setP2pMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  // W4：更新服测速加速 / 还原 hosts（接 fastgithub_apply / restore，反馈显示在更新服加速卡片）。
  const onFgApply = () => {
    setFgMsg(null);
    setBusy("fg-apply");
    const resume = readers.fg.hold();
    fastgithubApply().finally(resume)
      .then((r) => {
        setFgMsg(`更新服加速已应用 ${r.count} 条：${r.notes.join("；")}`);
        return loadFgApplied();
      })
      .catch((err: unknown) => setFgMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  const onFgRestore = () => {
    setFgMsg(null);
    setBusy("fg-restore");
    const resume = readers.fg.hold();
    fastgithubRestore().finally(resume)
      .then((msg) => {
        setFgMsg(msg);
        return loadFgApplied();
      })
      .catch((err: unknown) => setFgMsg(friendlyInvokeError(err)))
      .finally(() => setBusy(null));
  };

  const inputStyle = {
    background: "var(--side-left)",
    color: "var(--text-primary)",
    border: "1px solid var(--border)",
  } as const;

  const showServerTests = view === "all" || view === "ping";
  const showLiveMonitor = view === "all" || view === "monitor";
  const p2pLines = (p2p?.diagnose ?? "").split("\n").filter(Boolean);
  const acceleratorWarning = p2pLines.find((line) => line.startsWith("加速器：") && line.includes("正在运行"));
  const measureButton = (
    <GhostButton onClick={onMeasureAll} disabled={busy !== null}>
      {busy === "measure" ? "测速中…" : "测速全部"}
    </GhostButton>
  );
  const cancelMeasureButton = busy === "measure" ? (
    <GhostButton onClick={() => void onMeasureCancel()}>取消测速</GhostButton>
  ) : null;

  return (
    <PageContainer>
      {view === "all" ? (
        <div>
          <h1 className="text-base font-semibold">国际服网络监测</h1>
          <Muted>
            内置 eFootball 服务器清单（游戏服走 ICMP、更新服/候选服走 TCP，与 ETK
            工具同源）：测哪个服务器离你最近、当前能不能连。也可手动添加 IP。
          </Muted>
        </div>
      ) : null}
      {showServerTests || showLiveMonitor ? (
      <Card>
        <SectionTitle>{view === "monitor" ? "游戏内连接监控" : "网络状态"}</SectionTitle>
        {/* J1 顶部总览行：游戏服 / GitHub / 更新源三通道状态 + 刷新总览 + GitHub 加速入口（L1）。 */}
        {showServerTests && status ? (
          <div className="mt-3 flex flex-wrap items-center gap-3 text-sm">
            {(
              [
                ["游戏服", status.game_channel],
                ["GitHub", status.github_channel],
                ["更新源", status.update_source_channel],
              ] as const
            ).map(([label, ch]) => (
              <span key={label} className="flex items-center gap-1.5">
                <span
                  className="block h-2 w-2 rounded-full"
                  style={{
                    background:
                      ch === "ok"
                        ? "var(--toggle)"
                        : ch === "down"
                          ? "var(--danger)"
                          : "var(--text-muted)",
                  }}
                />
                {label}：
                {ch === "ok" ? "正常" : ch === "down" ? "异常" : "未知"}
              </span>
            ))}
            <GhostButton onClick={() => void loadStatus()}>
              刷新总览
            </GhostButton>
            {onGoGithub ? (
              <GhostButton onClick={onGoGithub}>GitHub 加速</GhostButton>
            ) : null}
          </div>
        ) : null}
        {showLiveMonitor ? (
        <>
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
            {connected ? "已连接" : monitoring ? "等待对局" : status ? "监控未启动" : "读取中"}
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
          {showServerTests ? measureButton : null}
          <GhostButton
            disabled={busy !== null}
            onClick={() => void runAction("overlay", async () => {
              if (overlayOn) await overlayClose();
              else await overlayOpen();
            }, loadOverlay, [readers.overlay])}
          >
            {overlayOn ? "关闭悬浮窗" : "游戏内悬浮窗"}
          </GhostButton>
          {showServerTests ? cancelMeasureButton : null}
        </div>
        {status ? (
          <>
            <div className="mt-4 grid grid-cols-3 gap-2 sm:gap-3" aria-label="实时网络指标">
              <Stat label={connected && status.delay_source ? `延迟 · ${status.delay_source}` : "延迟"}
                value={connected ? ms(status.delay_ms) : "—"} />
              <Stat label="丢包" value={connected ? loss(status.loss_pct) : "—"} />
              <Stat label="抖动" value={connected ? ms(status.jitter_ms) : "—"} />
            </div>
            <section className="mt-3 rounded-xl border border-[var(--border)] bg-[var(--side-left)] px-3 py-3 sm:px-4">
              <div className="text-sm font-medium">延迟曲线（最近 60 点）</div>
              {connected ? <DelayCurve curve={status.curve ?? []} /> : (
                <p className="mt-2 text-sm" style={{ color: "var(--text-muted)" }}>
                  {monitoring ? "检测到对局连接后显示曲线" : "点击「开始监控」后，在对局中采集数据"}
                </p>
              )}
            </section>
            <details className="mt-3 rounded-xl border border-[var(--border)] px-3 py-2.5 sm:px-4"
              style={{ color: "var(--text-secondary)" }}>
              <summary className="cursor-pointer select-none text-sm font-medium">连接详情</summary>
              <dl className="mt-3 grid grid-cols-2 gap-x-4 gap-y-2 text-sm lg:grid-cols-3">
                {[
                  ["远端", connected ? text(status.remote) : "—"],
                  ["地区", connected ? text(status.region) : "—"],
                  ["模式", connected ? text(status.mode) : "—"],
                  ["上行", connected ? `${status.up_pps} pps · ${status.up_kbps} kbps` : "—"],
                  ["下行", connected ? `${status.down_pps} pps · ${status.down_kbps} kbps` : "—"],
                  ["对端数", connected ? String(status.peers) : "—"],
                  ["STUN RTT", connected ? ms(status.stun_rtt_ms) : "—"],
                  [`服务器 RTT${status.server_label ? ` · ${status.server_label}` : ""}`, connected ? ms(status.server_rtt_ms) : "—"],
                  ["信号格数", connected ? bars(status.bars) : "—"],
                  ["测速", connected ? text(status.speed_tests) : "—"],
                  ["Ping", connected ? `${text(status.ping_status)}${status.tcping_ms >= 0 ? ` · TCPing ${ms(status.tcping_ms)}` : ""}` : "—"],
                  ["方向", connected ? text(status.direction) : "—"],
                  ["中继", connected ? (status.via_relay ? "经中继" : "直连") : "—"],
                  ["已测节点", `${status.servers_tested} / ${status.servers_total}`],
                  ["原因", text(status.reason)],
                  ...(status.note ? [["备注", status.note]] : []),
                ].map(([label, value]) => (
                  <div className="min-w-0" key={label}>
                    <dt className="text-xs" style={{ color: "var(--text-muted)" }}>{label}</dt>
                    <dd className="break-words tabular-nums">{value}</dd>
                  </div>
                ))}
              </dl>
            </details>
          </>
        ) : (
          <p className="mt-4 text-sm" style={{ color: "var(--text-secondary)" }}>
            {error ?? "读取中…"}
          </p>
        )}
        </>
        ) : (
          <div className="mt-3 flex flex-wrap items-center gap-3 text-sm">
            {measureButton}
            {cancelMeasureButton}
            {status ? (
              <span style={{ color: "var(--text-secondary)" }}>
                已测节点：{status.servers_tested} / {status.servers_total}
              </span>
            ) : (
              <span style={{ color: "var(--text-secondary)" }}>{error ?? "读取中…"}</span>
            )}
          </div>
        )}
        {error && status ? (
          <p className="mt-3 text-xs" style={{ color: "var(--text-muted)" }}>
            轮询失败：{error}
          </p>
        ) : null}
        {showServerTests && measureMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {measureMsg}
          </p>
        ) : null}
        {actionError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {actionError}
          </p>
        ) : null}
      </Card>
      ) : null}

      {showServerTests ? (
      <Card>
        <SectionTitle>目标</SectionTitle>
        <Muted>测速目标：标签 / IP / 端口 / 类型 / 国家·城市 / 最近延迟。</Muted>
        {/* J3：延迟筛选 + 服务器文本筛选（纯前端）。 */}
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <label className="flex items-center gap-1.5 text-sm" style={{ color: "var(--text-secondary)" }}>
            只看 ≤
            <input
              value={maxMs}
              onChange={(e) => setMaxMs(e.target.value)}
              placeholder="不限"
              inputMode="numeric"
              aria-label="只看延迟不超过多少毫秒"
              className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
              style={inputStyle}
            />
            ms
          </label>
          <input
            value={targetQuery}
            onChange={(e) => setTargetQuery(e.target.value)}
            placeholder="筛选服务器：标签 / IP / 地区…"
            aria-label="筛选服务器"
            className="w-56 rounded-lg px-2 py-1.5 text-sm outline-none"
            style={inputStyle}
          />
          {targets.length > 0 ? (
            <span className="text-xs" style={{ color: "var(--text-muted)" }}>
              显示 {shownTargets.length} / {targets.length}
            </span>
          ) : null}
        </div>
        {/* L3：延迟图例（原版同款阈值）。 */}
        <div className="mt-2 flex flex-wrap items-center gap-3 text-xs" style={{ color: "var(--text-secondary)" }}>
          {(
            [
              ["<60", "var(--toggle)"],
              ["<150", "var(--warn)"],
              ["高", "var(--danger)"],
              ["无响应", "var(--text-muted)"],
            ] as const
          ).map(([label, color]) => (
            <span key={label} className="flex items-center gap-1.5">
              <span
                className="block h-2 w-2 rounded-full"
                style={{ background: color }}
              />
              {label}
            </span>
          ))}
        </div>
        {targetsLoading ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            目标加载中…
          </p>
        ) : targetsError ? (
          <div className="mt-3">
            <p className="text-sm" style={{ color: "var(--danger)" }}>
              目标列表加载失败：{targetsError}
            </p>
            <div className="mt-2">
              <GhostButton onClick={() => void loadTargets()}>
                重试
              </GhostButton>
            </div>
          </div>
        ) : targets.length === 0 ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            暂无目标
          </p>
        ) : shownTargets.length === 0 ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            没有符合筛选条件的目标
          </p>
        ) : (
          <div className="mt-3 flex flex-col gap-2">
            {shownTargets.map((t) => (
              <TargetRow
                key={t.id}
                t={t}
                disabled={busy !== null}
                onSetMonitor={onSetMonitor}
                onRemoveTarget={onRemoveTarget}
              />
            ))}
          </div>
        )}
        {allGameLatencyZero ? (
          <p className="mt-3 text-sm" style={{ color: "var(--warn)" }}>
            游戏服目标延迟全部小于 1ms：本机 ping 均小于 1ms（ICMP 被本地/代理应答），延迟不可信，仅供参考。
          </p>
        ) : null}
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
            <Dropdown
              value={newKind}
              ariaLabel="类型"
              onChange={setNewKind}
              className="rounded-lg px-2 py-1.5 text-sm"
              options={TARGET_KINDS.map((kind) => ({ value: kind, label: kind }))}
            />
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
      ) : null}

      {showLiveMonitor ? (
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
                  信号 {bars(m.bars)} 格
                  {m.tcping_ms >= 0 ? ` · TCPing ${ms(m.tcping_ms)}` : ""}
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>
      ) : null}

      {view === "all" || view === "line" ? (
        <>
          <Card>
            <SectionTitle>强制 P2P</SectionTitle>
            <Muted>用于调整 eFootball 对战线路。仅限 Windows，需要管理员权限，开启后可能延长匹配时间。</Muted>

            {p2pError ? (
              <div className="mt-3 flex flex-wrap items-center gap-2 text-sm" style={{ color: "var(--text-secondary)" }}>
                <span>{p2pError}</span>
                <GhostButton onClick={() => void loadP2p()}>重试</GhostButton>
              </div>
            ) : p2p ? (
              <div className="mt-3 grid max-w-lg grid-cols-2 gap-2" aria-label="对战线路状态">
                <Stat label="P2P" value={p2p.enabled ? "已开启" : "未开启"} />
                <Stat label="TCP" value={p2p.tcp_enabled ? "已开启" : "未开启"} />
              </div>
            ) : (
              <Muted>正在读取线路状态…</Muted>
            )}

            <div className="mt-3 rounded-xl border border-[var(--border)] px-3 py-2.5 text-sm">
              <p className="font-medium" style={{ color: "var(--warn)" }}>
                {acceleratorWarning ? "检测到加速器正在运行" : "使用加速器时请勿开启强制 P2P"}
              </p>
              <p className="mt-1 text-xs leading-5 [overflow-wrap:anywhere]" style={{ color: "var(--text-secondary)" }}>
                {acceleratorWarning
                  ? `${acceleratorWarning.split("——")[0]}。请先退出加速器，再开启强制 P2P。`
                  : "UU、迅游等加速器的线路可能与 P2P 规则冲突。"}
              </p>
            </div>

            <label className="mt-4 flex max-w-3xl flex-col gap-1 text-xs" style={{ color: "var(--text-secondary)" }}>
              eFootball.exe 完整路径
              <input
                value={exePath}
                onChange={(e) => setExePath(e.target.value)}
                placeholder={p2p?.exe_path || "留空时使用自动检测到的路径"}
                className="w-full min-w-0 rounded-lg px-2 py-1.5 text-sm outline-none"
                style={inputStyle}
              />
            </label>
            <div className="mt-3 flex flex-wrap items-center gap-3">
              <label className="flex items-center gap-2 text-sm">
                <Checkbox checked={tcpToo} onChange={setTcpToo} label="同时开启 TCP" />
                同时开启 TCP
              </label>
              <AccentButton onClick={onP2pEnable} disabled={busy !== null}>
                {busy === "p2p-enable" ? "开启中…" : "开启 P2P"}
              </AccentButton>
              <GhostButton onClick={onP2pDisable} disabled={busy !== null}>
                {busy === "p2p-disable" ? "关闭中…" : "关闭 P2P"}
              </GhostButton>
            </div>
            {p2pMsg && <p className="mt-3 text-sm [overflow-wrap:anywhere]" role="status">{p2pMsg}</p>}

            <details className="mt-3 rounded-xl border border-[var(--border)] px-3 py-2.5 text-sm"
              style={{ color: "var(--text-secondary)" }}>
              <summary className="cursor-pointer font-medium">线路诊断与规则说明</summary>
              <p className="mt-2 text-xs leading-5">
                规则只绑定 eFootball.exe，屏蔽指定测速服 UDP 端口（5521、10000、30000、50000）。可通过「关闭 P2P」还原。
              </p>
              <ul className="mt-2 space-y-1 text-xs leading-5 [overflow-wrap:anywhere]">
                {p2pLines.map((line, i) => (
                  <li key={i}>
                    {line.startsWith("游戏本体：")
                      ? `游戏本体：${exePath.trim() || p2p?.exe_path || "没定位到 eFootball.exe"}${line.includes("正在运行") ? "（正在运行）" : ""}`
                      : line}
                  </li>
                ))}
              </ul>
            </details>
          </Card>

          <Card>
            <div className="flex flex-wrap items-center gap-2">
              <SectionTitle>更新服加速</SectionTitle>
              <span className="rounded-full border border-[var(--border)] px-2 py-0.5 text-xs font-medium"
                style={{ color: fgApplied ? "var(--toggle)" : "var(--text-secondary)" }}>
                {fgApplied === null ? "状态未确认" : fgApplied ? "已应用" : "未应用"}
              </span>
            </div>
            <Muted>测速后将可用节点写入 hosts，与「GitHub → 访问加速」共用配置，可随时还原。</Muted>
            <div className="mt-3 flex flex-wrap items-center gap-3">
              <GhostButton onClick={onFgApply} disabled={busy !== null}>
                {busy === "fg-apply" ? "加速中…" : "更新服测速加速"}
              </GhostButton>
              <GhostButton onClick={onFgRestore} disabled={busy !== null}>
                {busy === "fg-restore" ? "还原中…" : "还原 hosts"}
              </GhostButton>
            </div>
            {fgMsg && <p className="mt-3 text-sm [overflow-wrap:anywhere]" role="status">{fgMsg}</p>}
          </Card>
        </>
      ) : null}

      {view === "all" || view === "monitor" ? (
      <Card>
        <SectionTitle>全屏兼容</SectionTitle>
        <Muted>
          游戏以全屏独占运行时，覆盖在游戏上的窗口与热键都会失效；切一次无边框窗口化即可，
          设置会写进游戏配置。
        </Muted>
        <div className="mt-3 flex flex-wrap gap-3">
          {/* J4：全屏兼容（切无边框窗口化）。 */}
          <GhostButton onClick={() => void onFixFullscreen()} disabled={busy !== null}>
            {busy === "fullscreen" ? "处理中…" : "全屏兼容（切无边框）"}
          </GhostButton>
        </div>
        {fullscreenMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {fullscreenMsg}
          </p>
        ) : null}
      </Card>
      ) : null}

      {pendingDelete ? (
        <Modal
          title="删除目标"
          confirmLabel="删除"
          onConfirm={confirmRemoveTarget}
          onClose={() => setPendingDelete(null)}
        >
          确定删除目标「{pendingDelete.label || pendingDelete.ip}」吗？
        </Modal>
      ) : null}
    </PageContainer>
  );
}
