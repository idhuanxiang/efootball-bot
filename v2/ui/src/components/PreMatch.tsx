import { memo, useState } from "react";
import {
  detectGamePath,
  friendlyInvokeError,
  launchGame,
  openGameDir,
  openGameSettings,
} from "../api";
import { AccentButton, GhostButton, Muted } from "./ui";

/**
 * A1/D1 赛前快捷设置：启动游戏 / 打开设置工具 / 打开游戏目录 / 定位路径。
 * BotPage 顶部用（独立 PreMatch 分区）；首页“赛前设置”跳到挂机页即见此区。
 * 每次操作给明确的进行中与结果反馈；失败时展示后端原话，不编造成功。
 */
export const PreMatch = memo(function PreMatch() {
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [foundPath, setFoundPath] = useState<string | null>(null);

  const run = async (key: string, fn: () => Promise<{ message: string } | void>) => {
    setBusy(key);
    setMsg(null);
    try {
      const r = await fn();
      setMsg(r && "message" in r && r.message ? r.message : "已执行");
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
    }
  };

  const onDetect = async () => {
    setBusy("detect");
    setMsg(null);
    try {
      const r = await detectGamePath();
      setFoundPath(r.found ? r.path : null);
      setMsg(r.message);
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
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
        定位路径　{foundPath ?? "尚未定位（点击上方按钮后显示结果）"}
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
