import { useEffect, useState } from "react";
import { friendlyInvokeError, getAppVersion, openUrl } from "../api";
import { refreshReadiness, useReadiness } from "../readiness";
import { READINESS_TIMEOUT_MESSAGE } from "../readinessPolling";
import { useToast } from "./toast";
import { FEEDBACK_GROUP_URL } from "../feedback";

/**
 * 底部状态栏（按 C# 原版 StatusBarControl.xaml 布置）：
 * 通栏 28px 细条、单行不换行、左右 16px 内边距；
 * 左侧 4 个状态点（手柄驱动 / 后台捕获 / OCR / 游戏窗口），点色按原版：
 * 手柄缺失 = 琥珀（开始挂机时自动安装，黄灯而非红灯），
 * 捕获/OCR 缺失 = 红，游戏未找到 = 灰，标签随之改为“游戏窗口（未找到）”；
 * 右侧反馈 Q 群入口
 * 与版本胶囊；运行态不进底栏，延迟/最小化提示也不占底栏。
 * 环境区点击 = 重新检测；数据走 get_readiness，3 秒轮询 +
 * 切回窗口时立即补刷（还原游戏窗口后不等下一轮 tick）。
 * 后台捕获灯只表明 Windows 是否支持 WGC；实际出帧看实时画面。
 * 状态轮询不创建独立捕获会话；
 * 结果不变时不换引用，避免无意义重渲染。
 */
export function StatusBar({
  onGoUpdate,
}: {
  onGoUpdate: () => void;
}) {
  const { pushToast } = useToast();
  const { ready, error, refreshing } = useReadiness();
  const [appVer, setAppVer] = useState<string | null>(null);
  const timedOut = error === READINESS_TIMEOUT_MESSAGE;

  useEffect(() => {
    void getAppVersion()
      .then((v) => {
        if (v) setAppVer(v);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    const load = () => {
      if (!document.hidden) void refreshReadiness();
    };
    load();
    const t = window.setInterval(load, 3000);
    // 切回窗口立即发起检测；同一请求未返回时不排新的定时请求。
    const onFocus = load;
    const onVisible = load;
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearInterval(t);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, []);

  // 原版点色：手柄缺失琥珀、捕获/OCR 缺失红、游戏未找到灰。
  const dots: { label: string; color: string; textColor?: string; ok: boolean }[] = ready
    ? [
        {
          label: "手柄驱动",
          color: ready.pad_ok ? "var(--toggle)" : "var(--warn)",
          textColor: ready.pad_ok ? "var(--text-muted)" : "var(--warn)",
          ok: ready.pad_ok,
        },
        {
          label: "后台捕获",
          color: ready.capture_ok ? "var(--toggle)" : "var(--danger)",
          textColor: ready.capture_ok ? "var(--text-muted)" : "var(--danger)",
          ok: ready.capture_ok,
        },
        {
          label: "OCR",
          color: ready.ocr_ok ? "var(--toggle)" : "var(--danger)",
          textColor: ready.ocr_ok ? "var(--text-muted)" : "var(--danger)",
          ok: ready.ocr_ok,
        },
        {
          label: ready.game_found ? "游戏窗口" : "游戏窗口（未找到）",
          color: ready.game_found ? "var(--toggle)" : "var(--text-muted)",
          textColor: "var(--text-muted)",
          ok: ready.game_found,
        },
      ]
    : [];

  return (
    <footer
      className="flex h-7 shrink-0 flex-nowrap items-center overflow-hidden px-4 text-[11px]"
      style={{
        background: "var(--side-left)",
        borderTop: "1px solid var(--border)",
        color: "var(--text-secondary)",
      }}
    >
      <button
        type="button"
        onClick={() => void refreshReadiness("refresh")}
        title="点击重新检测环境；后台捕获灯表示 Windows 支持 WGC，实际取帧见实时画面"
        className="-ml-2 flex min-w-0 items-center whitespace-nowrap rounded-lg px-2 py-0.5 outline-none transition-colors hover:bg-white/8"
      >
        {error && !(ready && timedOut) ? (
          <span style={{ color: "var(--danger)" }}>
            环境检测失败：{error}
          </span>
        ) : ready ? (
          <>
            {dots.map((d, i) => (
              <span
                key={d.label}
                className="flex items-center gap-[5px]"
                style={{ marginRight: i < dots.length - 1 ? 14 : 0 }}
              >
                <span
                  className="block h-1.5 w-1.5 shrink-0 rounded-full"
                  style={{
                    background: d.color,
                    boxShadow: d.ok ? `0 0 6px ${d.color}` : undefined,
                  }}
                />
                <span style={{ color: d.textColor }}>{d.label}</span>
              </span>
            ))}
            {refreshing ? <span className="ml-2">检测中…</span> : timedOut ? (
              <span className="ml-2" style={{ color: "var(--warn)" }} title={READINESS_TIMEOUT_MESSAGE}>
                检测超时
              </span>
            ) : null}
          </>
        ) : (
          <span>环境检测中…</span>
        )}
      </button>
      <span className="min-w-0 flex-1" />
      <button
        type="button"
        onClick={() => {
          void openUrl(FEEDBACK_GROUP_URL).catch((err: unknown) =>
            pushToast({ title: "无法打开反馈Q群", body: friendlyInvokeError(err), level: "error" }),
          );
        }}
        title="在默认浏览器打开反馈Q群"
        className="mr-2 flex h-5 shrink-0 items-center whitespace-nowrap rounded-full px-2 outline-none transition-colors hover:brightness-125"
        style={{
          background: "var(--card)",
          border: "1px solid var(--border)",
        }}
      >
        反馈Q群
      </button>
      <button
        type="button"
        onClick={onGoUpdate}
        title="点击进入版本更新页面"
        className="flex h-5 shrink-0 items-center whitespace-nowrap rounded-full px-2 font-mono font-semibold tabular-nums outline-none transition-colors hover:brightness-125"
        style={{
          background: "var(--card)",
          border: "1px solid var(--border)",
          color: "var(--text-primary)",
        }}
      >
        {appVer ? `V${appVer}` : "版本未读取"}
      </button>
    </footer>
  );
}
