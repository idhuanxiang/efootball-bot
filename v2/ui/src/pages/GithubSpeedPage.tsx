import { useRef, useState } from "react";
import {
  friendlyInvokeError,
  measureGithubHosts,
  measureGithubHostsCancel,
} from "../api";
import type { GithubHostResult } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  InlineNotice,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

/**
 * 域名测速页（D1–D5）：5 个域名（C# `NetworkToolkit.cs` 的
 * `MeasureHosts` 同款：konami.net、efootball.konami.net、github.com、
 * api.github.com、raw.githubusercontent.com）。测量接后端 DNS 解析 +
 * TCP 443 测速；「内核测速」追加 HTTPS 复验（FastGithub `--selftest`
 * 的等价做法：TCP 初筛 + HTTPS 复验），只测速不改 hosts。
 * 测速表固定 5 行；21 个域名是内核一键加速的域名数（后端
 * `fastgithub.rs` 的 `KERNEL_DOMAINS`，与上游内核一致），
 * 访问加速与校验修复按 21 个走。
 */
const SPEED_DOMAINS = [
  "konami.net",
  "efootball.konami.net",
  "github.com",
  "api.github.com",
  "raw.githubusercontent.com",
];

function statusDot(status: string): string {
  if (status === "正常") return "var(--success)";
  if (status === "无响应" || status.startsWith("复验失败")) return "var(--danger)";
  return "var(--text-muted)";
}

export default function GithubSpeedPage() {
  const [rows, setRows] = useState<GithubHostResult[] | null>(null);
  const [measuring, setMeasuring] = useState(false);
  const [probing, setProbing] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const cancelledRef = useRef(false);

  const run = async (probe: boolean) => {
    cancelledRef.current = false;
    setMeasuring(true);
    setProbing(probe);
    setMsg(null);
    // 未测延迟显示 "—"：先摆出 5 行空表。
    setRows(
      SPEED_DOMAINS.map((d) => ({
        domain: d,
        ip: null,
        latency_ms: null,
        status: "未测",
      })),
    );
    try {
      const r = await measureGithubHosts(SPEED_DOMAINS, probe);
      setRows(r);
      if (!cancelledRef.current) {
        setMsg(
          probe
            ? "内核测速完成（TCP 初筛 + HTTPS 复验，只测速不改 hosts）。"
            : "测量完成。",
        );
      }
    } catch (err) {
      setRows(null);
      setMsg(friendlyInvokeError(err));
    } finally {
      setMeasuring(false);
      setProbing(false);
    }
  };

  const onCancel = async () => {
    cancelledRef.current = true;
    try {
      await measureGithubHostsCancel();
      setMsg("已取消（当前域名测完后停下）。");
    } catch (err) {
      cancelledRef.current = false;
      setMsg(friendlyInvokeError(err));
    }
  };

  const okCount = rows ? rows.filter((r) => r.status === "正常").length : 0;
  const badge = measuring
    ? { label: "测速中…", color: "var(--accent)" }
    : rows
      ? {
          label: `${okCount}/${rows.length} 正常`,
          color: okCount === rows.length ? "var(--success)" : okCount > 0 ? "var(--warn)" : "var(--danger)",
        }
      : { label: "未测", color: "var(--text-muted)" };

  return (
    <PageContainer>
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <SectionTitle>域名测速</SectionTitle>
          <span
            className="rounded-full px-2.5 py-0.5 text-xs font-medium tabular-nums"
            style={{
              color: badge.color,
              border: `1px solid ${badge.color}`,
              background: "var(--surface-subtle)",
            }}
          >
            {badge.label}
          </span>
        </div>
        <Muted>
          先看这张表：域名延迟都在 200ms 以上或大量无响应 =
          该开加速了；加速后再测一遍对比。「内核测速」走 FastGithub 的 TCP+HTTPS
          复验，比纯 ping 更接近真实可用性。
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <AccentButton onClick={() => void run(false)} disabled={measuring}>
            {measuring && !probing ? "测量中…" : "测量 GitHub"}
          </AccentButton>
          <GhostButton onClick={() => void onCancel()} disabled={!measuring}>
            取消
          </GhostButton>
          <GhostButton
            onClick={() => void run(true)}
            disabled={measuring}
            title="TCP 初筛 + HTTPS 复验，只测速不改 hosts（v2 无 FastGithub 内核，等价做法）"
          >
            {measuring && probing ? "测速中…" : "内核测速"}
          </GhostButton>
        </div>
        {msg ? (
          <div className="mt-3">
            <InlineNotice level={msg.includes("失败") ? "error" : msg.includes("取消") ? "warn" : "info"}>
              {msg}
            </InlineNotice>
          </div>
        ) : null}
        {rows ? (
          <div className="mt-3 overflow-x-auto">
          <table className="w-full text-sm">
            <thead>
              <tr
                className="text-left"
                style={{ color: "var(--text-muted)" }}
              >
                <th className="py-1 pr-2 font-medium">域名</th>
                <th className="py-1 pr-2 font-medium">IP</th>
                <th className="py-1 pr-2 font-medium">延迟</th>
                <th className="py-1 font-medium">状态</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr
                  key={r.domain}
                  className="border-t"
                  style={{ borderColor: "var(--border)" }}
                >
                  <td className="py-2 pr-2">{r.domain}</td>
                  <td className="py-2 pr-2" style={{ color: "var(--text-secondary)" }}>
                    {r.ip ?? "—"}
                  </td>
                  <td
                    className="py-2 pr-2 tabular-nums"
                    style={{
                      color: r.latency_ms === null
                        ? "var(--text-muted)"
                        : r.latency_ms >= 200
                          ? "var(--warn)"
                          : "var(--success)",
                    }}
                  >
                    {r.latency_ms === null ? "—" : `${r.latency_ms}ms`}
                  </td>
                  <td className="py-2">
                    <span className="flex items-center gap-1.5">
                      <span
                        className="block h-2 w-2 rounded-full"
                        style={{ background: statusDot(r.status) }}
                      />
                      {r.status}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          </div>
        ) : (
          <Muted>点「测量 GitHub」开始测速（5 个域名）。</Muted>
        )}
      </Card>
    </PageContainer>
  );
}
