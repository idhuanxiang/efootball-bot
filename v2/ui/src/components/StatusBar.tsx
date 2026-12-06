import { useCallback, useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { friendlyInvokeError, getReadiness } from "../api";
import type { Readiness } from "../api";

/**
 * 底部状态栏（按 C# 原版 StatusBarControl.xaml 布置）：
 * 通栏 28px 细条、单行不换行、左右 16px 内边距；
 * 左侧 4 个状态点（手柄驱动 / 后台捕获 / OCR / 游戏窗口），点色按原版：
 * 手柄缺失 = 琥珀（开始挂机时自动安装，黄灯而非红灯），
 * 捕获/OCR 缺失 = 红，游戏未找到 = 灰，标签随之改为“游戏窗口（未找到）”；
 * 右侧作息调度胶囊（5.5px 点 + “作息调度” + 分隔线 + 未启用/已开启）
 * 与版本胶囊；运行态不进底栏，延迟/最小化提示也不占底栏。
 * 环境区点击 = 重新检测；数据走 get_readiness，3 秒轮询 +
 * 切回窗口时立即补刷（还原游戏窗口后不等下一轮 tick）。
 * 未改成 1 秒：后端每次检测都要枚举窗口并实测建捕获器
 *（tools.rs readiness_inner → open_capturer），高频轮询烧 IPC；
 * 结果不变时不换引用，避免无意义重渲染。
 */
export function StatusBar({
  onGoSettings,
  onGoUpdate,
}: {
  onGoSettings: (section: string) => void;
  onGoUpdate: () => void;
}) {
  const [ready, setReady] = useState<Readiness | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [appVer, setAppVer] = useState("2.0.0");

  useEffect(() => {
    void getVersion()
      .then((v) => {
        if (v) setAppVer(v);
      })
      .catch(() => {});
  }, []);

  const load = useCallback(async (force = false) => {
    if (!force && document.hidden) return;
    try {
      const r = await getReadiness(force);
      // 结果不变时复用旧引用，不触发重渲染。
      setReady((prev) =>
        prev &&
        prev.pad_ok === r.pad_ok &&
        prev.capture_ok === r.capture_ok &&
        prev.ocr_ok === r.ocr_ok &&
        prev.game_found === r.game_found &&
        prev.note === r.note &&
        prev.schedule_summary === r.schedule_summary
          ? prev
          : r,
      );
      setError(null);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void load(false);
    const t = window.setInterval(() => void load(false), 3000);
    // 切回本窗口时立即补刷：用户还原游戏窗口后点回应用，
    // 状态栏当即重测，不必等下一轮 tick。
    const onFocus = () => void load();
    const onVisible = () => {
      if (!document.hidden) void load();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearInterval(t);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [load]);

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

  // schedule_summary 后端口径：启用时“作息调度已启用：09:00–23:30，每日上限 6 小时”，
  // 未启用时“作息调度未启用”。胶囊只显示 未启用/已开启，窗口写进 Tooltip。
  const scheduleOn = ready
    ? !ready.schedule_summary.startsWith("作息调度未启用")
    : false;
  const scheduleTip = ready
    ? scheduleOn
      ? `${ready.schedule_summary}（点击进入设置）`
      : "作息调度未启用，点击进入设置"
    : "作息调度，点击进入设置";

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
        onClick={() => {
          setRefreshing(true);
          void load(true).finally(() => setRefreshing(false));
        }}
        title="点击重新检测环境"
        className="-ml-2 flex min-w-0 items-center whitespace-nowrap rounded-lg px-2 py-0.5 outline-none transition-colors hover:bg-white/8"
      >
        {error ? (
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
            {refreshing ? <span className="ml-2">检测中…</span> : null}
          </>
        ) : (
          <span>环境检测中…</span>
        )}
      </button>
      <span className="min-w-0 flex-1" />
      <button
        type="button"
        onClick={() => onGoSettings("防检测")}
        title={scheduleTip}
        className="mr-2 flex h-5 shrink-0 items-center whitespace-nowrap rounded-full px-2 outline-none transition-colors hover:brightness-125"
        style={{
          background: "var(--card)",
          border: "1px solid var(--border)",
        }}
      >
        <span
          className="block h-[5.5px] w-[5.5px] shrink-0 rounded-full"
          style={{
            background: scheduleOn ? "var(--toggle)" : "var(--text-muted)",
            marginRight: 5,
          }}
        />
        <span style={{ color: "var(--text-secondary)" }}>作息调度</span>
        <span
          className="block h-[9px] w-px shrink-0"
          style={{ background: "var(--border)", margin: "0 6px 0 5px" }}
        />
        <span
          className="font-semibold"
          style={{ color: scheduleOn ? "var(--toggle)" : "var(--text-muted)" }}
        >
          {scheduleOn ? "已开启" : "未启用"}
        </span>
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
        V{appVer}
      </button>
    </footer>
  );
}
