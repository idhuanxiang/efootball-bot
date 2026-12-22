import { useCallback, useEffect, useState } from "react";
import { startVisibilityInterval } from "../visibilityInterval";
import {
  friendlyInvokeError,
  lanStart,
  lanStatus,
  lanStop,
  openUrl,
} from "../api";
import type { LanStatus, MonitorConfig } from "../api";
import { GhostButton, Muted, NumberField, Toggle } from "./ui";

/**
 * F14 局域网监控 UI（G29 的前端）：开关 + 端口 + Token（走 set_config 草稿，
 * 点设置页底部的保存才写盘）与 lan_start / lan_stop / lan_status
 *（地址展示 + 复制 + 浏览器打开）。
 *
 * 行为口径（与后端 bot_host.rs 一致）：
 * - lan_start 要求 Monitor.Enabled 已保存开启，否则明确报错；
 *   挂机启动时后端自动尝试启动 LAN 服务（未启用时静默跳过）。
 * - 地址形如 http://<本机IP>:<端口>/；手机同 WiFi 打开可看运行状态
 *   与日志（GET /api/log）并远程暂停/继续/单步（POST /api/command，
 *   Token 为空时只允许查看、禁止操作）。
 * - B2 的 LAN 推送入口即这条地址：手机页 3s 轮询同一事件/日志源。
 */
export function LanPanel({
  monitor,
  onPatch,
  onSaveBeforeStart,
}: {
  monitor?: MonitorConfig;
  onPatch: (fn: (m: MonitorConfig) => MonitorConfig) => void;
  /**
   * T2：启动前先保存草稿（由 SettingsPage 传入；未改动时直接放行）。
   * 返回 false（保存失败）时不启动。
   */
  onSaveBeforeStart?: () => Promise<boolean>;
}) {
  const [status, setStatus] = useState<LanStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const load = useCallback(async () => {
    try {
      const r = await lanStatus();
      // 2s 轮询：地址/端口/运行态不变时复用旧引用，不重渲染。
      setStatus((prev) =>
        prev &&
        prev.running === r.running &&
        prev.url === r.url &&
        prev.port === r.port
          ? prev
          : r,
      );
      setStatusError(null);
    } catch (err) {
      setStatusError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    return startVisibilityInterval(() => void load(), 2000);
  }, [load]);

  const onStart = async () => {
    setBusy(true);
    setMsg(null);
    try {
      // T2：草稿 dirty 先保存再启动——后端 lanStart 读的是落盘配置，
      // 刚拨开的 LAN 开关不保存会被“LAN 监控未启用”打回。
      if (onSaveBeforeStart) {
        const saved = await onSaveBeforeStart();
        if (!saved) {
          setMsg("保存设置失败，未启动 LAN 监控");
          return;
        }
      }
      await lanStart();
      setMsg("LAN 监控已启动");
      await load();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const onStop = async () => {
    setBusy(true);
    setMsg(null);
    try {
      await lanStop();
      setMsg("LAN 监控已停止");
      await load();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const onCopy = async () => {
    if (!status?.url) return;
    try {
      await navigator.clipboard.writeText(status.url);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      setMsg("复制失败：浏览器未授予剪贴板权限");
    }
  };

  const enabled = monitor?.Enabled ?? false;
  const port = monitor?.Port ?? 18321;
  const token = monitor?.Token ?? "";

  return (
    <div className="flex w-full min-w-0 max-w-[680px] flex-col items-start gap-2">
      <span className="flex flex-wrap items-end gap-2 text-sm">
        <Toggle
          label="局域网监控"
          checked={enabled}
          onChange={(v) => onPatch((m) => ({ ...m, Enabled: v }))}
        />
        <span style={{ color: "var(--text-secondary)" }}>
          端口
        </span>
        <NumberField
          value={port}
          ariaLabel="局域网监控端口"
          min={1}
          max={65535}
          onChange={(v) => onPatch((m) => ({ ...m, Port: v }))}
        />
      </span>
      <label
        className="flex flex-col items-start gap-1 text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        Token
        <input
          value={token}
          aria-label="局域网监控 Token"
          placeholder="选填"
          onChange={(e) =>
            onPatch((m) => ({ ...m, Token: e.target.value }))
          }
          className="w-72 max-w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <span>留空只能查看；设置后可用 Token 暂停、继续或单步。</span>
      </label>
      <span className="flex flex-wrap items-center gap-2">
        {status?.running ? (
          <GhostButton onClick={() => void onStop()} disabled={busy}>
            {busy ? "处理中…" : "停止服务"}
          </GhostButton>
        ) : (
          <GhostButton onClick={() => void onStart()} disabled={busy}>
            {busy ? "启动中…" : "启动服务"}
          </GhostButton>
        )}
        {status?.running && status.url ? (
          <>
            <GhostButton onClick={() => void onCopy()}>
              {copied ? "已复制" : "复制地址"}
            </GhostButton>
            <GhostButton
              onClick={() =>
                void openUrl(status.url).catch((err: unknown) =>
                  setMsg(friendlyInvokeError(err)),
                )
              }
            >
              浏览器打开
            </GhostButton>
          </>
        ) : null}
      </span>
      <span className="text-left text-sm" style={{ color: "var(--text-secondary)" }}>
        {statusError ??
          (status?.running
            ? `运行中：${status.url.split("?")[0]}（端口 ${status.port}）`
            : "未运行")}
      </span>
      {msg ? (
        <span className="text-left text-xs" style={{ color: "var(--text-secondary)" }}>
          {msg}
        </span>
      ) : null}
      <details className="w-full rounded-lg border border-[var(--border)] px-3 py-2 text-xs leading-5"
        style={{ color: "var(--text-secondary)" }}>
        <summary className="cursor-pointer font-medium">手机怎么打开？</summary>
        <p className="mt-2">启动后点「复制地址」，用同一网络下手机的浏览器打开。若已设置令牌，打开后手动输入，地址不含令牌。只在可信局域网使用，不会上传日志或对局数据。</p>
      </details>
      {!enabled ? (
        <Muted>
          服务未启用：先打开上方开关并保存设置，再点“启动服务”（挂机启动时也会自动尝试启动）。
        </Muted>
      ) : null}
    </div>
  );
}
