import { memo, useEffect, useRef, useState } from "react";
import {
  detectGamePath,
  friendlyInvokeError,
  launchGame,
  openGameDir,
  openGameSettings,
  padBackendStatus,
  type PadBackendStatus,
} from "../api";
import { AccentButton, GhostButton, Muted } from "./ui";

/**
 * A1/D1 赛前快捷设置：启动游戏 / 打开设置工具 / 打开游戏目录 / 定位路径。
 * BotPage 顶部用（独立 PreMatch 分区）；首页“赛前设置”跳到挂机页即见此区。
 * 每次操作给明确的进行中与结果反馈；失败时展示后端原话，不编造成功。
 */
let cachedGamePath: string | null = null;
let cachedChecked = false;
let cachedPadStatus: PadBackendStatus | null = null;

export const PreMatch = memo(function PreMatch() {
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [foundPath, setFoundPath] = useState<string | null>(cachedGamePath);
  const [autoDetecting, setAutoDetecting] = useState(!cachedChecked);
  const [padStatus, setPadStatus] = useState<PadBackendStatus | null>(cachedPadStatus);
  const [padLoadError, setPadLoadError] = useState(false);

  const mountedRef = useRef(true);
  const detectSeqRef = useRef(0);
  const padSeqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    if (!cachedChecked) {
      const detectSeq = ++detectSeqRef.current;
      detectGamePath()
        .then((r) => {
          if (detectSeq !== detectSeqRef.current) return;
          cachedChecked = true;
          cachedGamePath = r.found ? r.path : null;
          if (mountedRef.current) {
            setFoundPath(cachedGamePath);
            setAutoDetecting(false);
          }
        })
        .catch(() => {
          if (mountedRef.current && detectSeq === detectSeqRef.current) {
            setAutoDetecting(false);
          }
        });
    }
    const padSeq = ++padSeqRef.current;
    padBackendStatus()
      .then((s) => {
        if (padSeq !== padSeqRef.current) return;
        cachedPadStatus = s;
        if (mountedRef.current) {
          setPadStatus(s);
          setPadLoadError(false);
        }
      })
      .catch(() => {
        if (mountedRef.current && padSeq === padSeqRef.current) {
          setPadLoadError(true);
        }
      });
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const run = async (key: string, fn: () => Promise<{ message: string } | void>) => {
    setBusy(key);
    setMsg(null);
    try {
      const r = await fn();
      if (mountedRef.current) {
        setMsg(r && "message" in r && r.message ? r.message : "已执行");
      }
    } catch (err) {
      if (mountedRef.current) {
        setMsg(friendlyInvokeError(err));
      }
    } finally {
      if (mountedRef.current) {
        setBusy(null);
      }
    }
  };

  const onDetect = async () => {
    const detectSeq = ++detectSeqRef.current;
    const padSeq = ++padSeqRef.current;
    setBusy("detect");
    setMsg(null);
    try {
      const r = await detectGamePath();
      if (detectSeq !== detectSeqRef.current) return;
      const nextPath = r.found ? r.path : null;
      cachedChecked = true;
      cachedGamePath = nextPath;
      if (mountedRef.current) {
        setFoundPath(nextPath);
        setAutoDetecting(false);
        setMsg(r.message);
      }
      padBackendStatus()
        .then((s) => {
          if (padSeq !== padSeqRef.current) return;
          cachedPadStatus = s;
          if (mountedRef.current) {
            setPadStatus(s);
            setPadLoadError(false);
          }
        })
        .catch(() => {
          if (mountedRef.current && padSeq === padSeqRef.current) {
            setPadLoadError(true);
          }
        });
    } catch (err) {
      if (mountedRef.current && detectSeq === detectSeqRef.current) {
        setMsg(friendlyInvokeError(err));
      }
    } finally {
      if (mountedRef.current && detectSeq === detectSeqRef.current) {
        setBusy(null);
      }
    }
  };

  return (
    <div>
      <div className="flex flex-wrap gap-2">
        <AccentButton
          disabled={busy !== null}
          onClick={() => void run("launch", launchGame)}
        >
          {busy === "launch" ? "等待游戏启动…" : "快捷打开游戏"}
        </AccentButton>
        <GhostButton
          disabled={busy !== null}
          onClick={() => void run("settings", openGameSettings)}
        >
          {busy === "settings" ? "打开中…" : "打开设置工具"}
        </GhostButton>
        <GhostButton
          disabled={busy !== null}
          onClick={() => void run("dir", openGameDir)}
        >
          {busy === "dir" ? "打开中…" : "打开游戏目录"}
        </GhostButton>
        <GhostButton disabled={busy !== null} onClick={() => void onDetect()}>
          {busy === "detect" ? "定位中…" : "定位游戏路径"}
        </GhostButton>
      </div>
      <p
        className="mt-3 break-words rounded-lg px-3 py-2 text-sm"
        style={{
          background: "var(--side-left)",
          border: "1px solid var(--border)",
          color: "var(--text-secondary)",
        }}
      >
        定位路径　{foundPath ?? (autoDetecting ? "正在自动定位…" : "未检测到游戏路径（可点击上方「定位游戏路径」重试）")}
      </p>
      <p
        className="mt-2 break-words rounded-lg px-3 py-2 text-sm"
        style={{
          background: "var(--side-left)",
          border: "1px solid var(--border)",
          color: "var(--text-secondary)",
        }}
      >
        手柄状态　{padStatus
          ? `${padStatus.backend_display}${
              padStatus.backend === "XInputProxy"
                ? ` · ${
                    padStatus.proxy_loaded === true
                      ? "代理已注入游戏"
                      : padStatus.proxy_installed
                        ? "代理已投放"
                        : "代理未投放"
                  }`
                : ""
            } · ${padStatus.game_running ? "游戏运行中" : "游戏未启动"}`
          : padLoadError
            ? "检测失败（可点击上方「定位游戏路径」重试）"
            : "正在检测手柄状态…"}
      </p>
      <p
        className="mt-2 break-words rounded-lg px-3 py-2 text-sm"
        style={{
          background: "var(--side-left)",
          border: "1px solid var(--border)",
          color: "var(--text-secondary)",
        }}
      >
        窗口状态　{padStatus
          ? (padStatus.game_window_mode ?? (padStatus.game_running ? "未读取到窗口信息" : "游戏未启动"))
          : padLoadError
            ? "检测失败（可点击上方「定位游戏路径」重试）"
            : "正在检测窗口状态…"}
      </p>
      <div
        className="mt-3 flex flex-col gap-1 text-sm"
        style={{ color: "var(--text-secondary)" }}
      >
        <span>· 一键启动游戏本体，或直接打开游戏自带的设置工具</span>
        <span>· 支持自动定位安装目录；若未找到请先启动一次游戏再试</span>
      </div>
      {msg ? (
        <Muted>{msg}</Muted>
      ) : (
        <Muted>启动前先确认游戏已装好、界面语言为简体中文。</Muted>
      )}
    </div>
  );
});
