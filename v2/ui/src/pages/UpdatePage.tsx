import { useCallback, useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import {
  applyUpdate,
  checkUpdate,
  friendlyInvokeError,
  getChangelog,
  getConfig,
  openUrl,
  setConfig,
} from "../api";
import type { Changelog, UpdateInfo, UpdateProgress } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
  SettingRow,
  SkeletonLine,
  Toggle,
} from "../components/ui";

/**
 * G 更新页：当前版本 / 仓库 / 下载通道说明 / 检查更新 / 状态文本 /
 * 本次更新内容（get_changelog）+ 版本下拉 + 离线 changelog 浏览。
 * 立即更新：调 `apply_update`（下载→SHA256 校验→安装→重启），进度走
 * `update-progress` 事件；成功时进程退出并拉起新实例。
 */
/**
 * 工具页 > 更新分两个子页签（原版）：自动更新 / 更新日志。
 * view="auto" 只渲染自动更新卡，view="log" 只渲染更新日志卡，
 * 默认 "all" 两张都渲染（独立更新页行为不变）。
 */
function formatBytes(n: number): string {
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}
export default function UpdatePage({
  view = "all",
}: {
  view?: "auto" | "log" | "all";
}) {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [appVersion, setAppVersion] = useState("...");
  const [infoError, setInfoError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [repo, setRepo] = useState("idhuanxiang/efootball-bot");
  const [changelog, setChangelog] = useState<Changelog | null>(null);
  const [changelogError, setChangelogError] = useState<string | null>(null);
  const [version, setVersion] = useState("");
  const [loadingLog, setLoadingLog] = useState(false);
  const [applyMsg, setApplyMsg] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [applyProgress, setApplyProgress] = useState<UpdateProgress | null>(
    null,
  );
  // J3：更新开关直接放在自动更新卡内（原版同款），切换立即写配置。
  const [upd, setUpd] = useState<{
    CheckOnStartup: boolean;
    IncludePrerelease: boolean;
    AutoDownloadInstall: boolean;
  } | null>(null);
  const [updMsg, setUpdMsg] = useState<string | null>(null);

  const onUpdToggle = (
    key: "CheckOnStartup" | "IncludePrerelease" | "AutoDownloadInstall",
    value: boolean,
  ) => {
    const prevUpd = upd;
    setUpd((prev) => (prev ? { ...prev, [key]: value } : prev));
    setUpdMsg(null);
    void getConfig()
      .then((cfg) =>
        setConfig({ ...cfg, Update: { ...(cfg.Update ?? {}), [key]: value } }),
      )
      .then(() => {
        if (key === "IncludePrerelease") void doCheck();
      })
      .catch((err) => {
        setUpd(prevUpd);
        setUpdMsg(`保存失败：${friendlyInvokeError(err)}`);
      });
  };

  const doCheck = useCallback(async () => {
    setChecking(true);
    setInfoError(null);
    try {
      const r = await checkUpdate();
      setInfo(r);
    } catch (err) {
      setInfoError(friendlyInvokeError(err));
    } finally {
      setChecking(false);
    }
  }, []);

  // B1：监听更新进度事件（下载中/校验中/安装中/重启中 + 字节数）。
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void listen<UpdateProgress>("update-progress", (ev) => {
      if (!cancelled) setApplyProgress(ev.payload);
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {
        /* 非 Tauri 环境下 listen 不可用，无进度事件也照常用 */
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // B1：立即更新——下载→SHA256 校验→安装→重启。成功时进程退出并拉起
  // 新实例，await 不会 resolve；失败时 reject，原因直接展示。
  const onApply = useCallback(async () => {
    if (!info?.available) {
      setApplyMsg("当前已是最新版本，无需更新。");
      return;
    }
    if (!info.can_install) {
      setApplyMsg(info.release_url ? "请打开发布页手动更新。" : "当前没有可安装的更新包。");
      return;
    }
    setApplying(true);
    setApplyMsg(null);
    setApplyProgress(null);
    try {
      await applyUpdate();
      setApplyMsg("更新已开始安装，应用即将重启。");
    } catch (err) {
      setApplyMsg(friendlyInvokeError(err));
    } finally {
      setApplying(false);
    }
  }, [info]);

  const loadChangelog = useCallback(async (v?: string) => {
    setLoadingLog(true);
    setChangelogError(null);
    try {
      const c = await getChangelog(v);
      setChangelog(c);
      if (v) setVersion(v);
    } catch (err) {
      setChangelogError(friendlyInvokeError(err));
    } finally {
      setLoadingLog(false);
    }
  }, []);

  // U1：默认选中当前版本对应的节（有才选，没有回落最新节）；用户手动选过后不再抢。
  useEffect(() => {
    if (!changelog || changelog.versions.length === 0 || version) return;
    const current = info?.current_version ?? appVersion;
    const target = changelog.versions.includes(current)
      ? current
      : changelog.versions[0];
    setVersion(target);
    if (target !== changelog.versions[0]) {
      void loadChangelog(target);
    }
  }, [changelog, info, appVersion, version, loadChangelog]);

  useEffect(() => {
    void getVersion()
      .then((v) => setAppVersion(v))
      .catch(() => setAppVersion("2.0.0"));
    if (view !== "log") {
      void doCheck();
    }
    if (view !== "auto") {
      void loadChangelog();
    }
    void getConfig()
      .then((cfg) => {
        if (cfg.Update?.Repository) setRepo(cfg.Update.Repository);
        setUpd({
          CheckOnStartup: cfg.Update?.CheckOnStartup ?? true,
          IncludePrerelease: cfg.Update?.IncludePrerelease ?? false,
          AutoDownloadInstall: cfg.Update?.AutoDownloadInstall ?? false,
        });
      })
      .catch(() => {
        /* 仓库名读不到时用默认，不阻塞更新页 */
      });
  }, [view, doCheck, loadChangelog]);

  const onVersionChange = (v: string) => {
    setVersion(v);
    void loadChangelog(v);
  };

  return (
    <PageContainer>
      {view !== "log" ? (
      <Card>
        <SectionTitle>自动更新</SectionTitle>
        <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <div
            className="rounded-xl px-3.5 py-2.5"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>当前版本</div>
            <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
              {info?.current_version ?? appVersion}
            </div>
          </div>
          <div
            className="rounded-xl px-3.5 py-2.5"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>GitHub 仓库</div>
            <div className="mt-0.5 truncate font-mono text-sm font-medium">{repo}</div>
          </div>
          <div
            className="rounded-xl px-3.5 py-2.5 sm:col-span-2"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>下载通道</div>
            <div className="mt-0.5 text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
              R2 主源 → GitHub 兜底，SHA256 完整性校验；检查失败时如实展示失败原因。
            </div>
          </div>
        </div>
        {upd ? (
          <div className="mt-3">
            <SettingRow
              title="启动时自动检查更新"
              desc="应用启动时立即检查新版本。"
            >
              <Toggle
                label="启动时自动检查更新"
                checked={upd.CheckOnStartup}
                onChange={(v) => onUpdToggle("CheckOnStartup", v)}
              />
            </SettingRow>
            <SettingRow
              title="包含测试版（pre-release）"
              desc="切换后立即重新检查，可接收 alpha / beta 预发布版。"
            >
              <Toggle
                label="包含测试版（pre-release）"
                checked={upd.IncludePrerelease}
                onChange={(v) => onUpdToggle("IncludePrerelease", v)}
              />
            </SettingRow>
            <SettingRow
              title="发现更新后自动下载安装"
              desc="发现可用更新时立即下载安装并重启，而非下次启动生效。"
            >
              <Toggle
                label="发现更新后自动下载安装"
                checked={upd.AutoDownloadInstall}
                onChange={(v) => onUpdToggle("AutoDownloadInstall", v)}
              />
            </SettingRow>
            {updMsg ? (
              <p className="mt-2 text-xs" style={{ color: "var(--danger)" }}>
                {updMsg}
              </p>
            ) : null}
          </div>
        ) : null}
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <GhostButton onClick={() => void doCheck()} disabled={checking || applying}>
            {checking ? "检查中…" : "检查更新"}
          </GhostButton>
          <AccentButton
            onClick={() => void onApply()}
            disabled={!info?.can_install || applying || checking}
          >
            {applying ? "更新中…" : "立即更新"}
          </AccentButton>
          {info?.available && info.release_url ? (
            <GhostButton
              disabled={checking}
              onClick={() => {
                const url = info.release_url;
                if (url) void openUrl(url).catch((err) =>
                  setApplyMsg(`打开链接失败：${friendlyInvokeError(err)}`),
                );
              }}
            >
              打开发布页
            </GhostButton>
          ) : null}
        </div>
        {applyProgress ? (
          <div className="mt-3">
            <div className="flex items-center justify-between text-xs" style={{ color: "var(--text-secondary)" }}>
              <span>{applyProgress.phase}</span>
              <span className="tabular-nums">
                {applyProgress.total
                  ? `${formatBytes(applyProgress.downloaded)} / ${formatBytes(applyProgress.total)}`
                  : applyProgress.downloaded > 0
                    ? formatBytes(applyProgress.downloaded)
                    : ""}
              </span>
            </div>
            {applyProgress.total !== null && applyProgress.total > 0 ? (
              <div
                className="mt-1.5 h-1 w-full overflow-hidden rounded-full"
                style={{ background: "var(--surface-subtle)" }}
              >
                <div
                  className="h-full rounded-full transition-all duration-150"
                  style={{
                    width: `${Math.min(100, Math.round((applyProgress.downloaded / applyProgress.total) * 100))}%`,
                    background: "var(--accent)",
                  }}
                />
              </div>
            ) : null}
          </div>
        ) : null}
        <div
          className="mt-3 rounded-xl px-3.5 py-2.5 text-sm"
          style={{
            background: "var(--surface-subtle)",
            border: "1px solid var(--border)",
            borderLeft: `3px solid ${
              infoError
                ? "var(--danger)"
                : info?.available
                  ? "var(--accent)"
                  : info
                    ? "var(--toggle)"
                    : "var(--border-strong)"
            }`,
          }}
        >
          {infoError ? (
            <div className="mb-1" style={{ color: "var(--danger)" }}>
              检查更新失败：{infoError}
            </div>
          ) : null}
          {info ? (
            <div style={{ color: "var(--text-secondary)" }}>
              <div>
                {info.available
                  ? `发现新版本 ${info.latest_version}${info.is_prerelease ? "（预发布）" : ""}，当前 ${info.current_version}。`
                  : info.is_prerelease
                    ? `最新为预发布 ${info.latest_version}，当前 ${info.current_version} 已是最新正式版。`
                    : `已是最新版本（${info.current_version}）。`}
              </div>
              {info.available && !info.can_install ? (
                <div className="mt-1 text-xs">
                  {info.release_url
                    ? "此来源只提供发布页，请手动下载更新。"
                    : "当前来源没有可安装的更新包，请稍后重试。"}
                </div>
              ) : null}
              {info.notes ? (
                <span className="mt-2 block whitespace-pre-wrap text-xs leading-5">
                  {info.notes}
                </span>
              ) : null}
              {/* B7：加速状态以 fastgithub_status（hosts 标记段）为准，不假装加速。 */}
              <span className="mt-2 block text-xs leading-5" style={{ color: "var(--text-muted)" }}>
                {info.accelerated
                  ? `GitHub 加速：已加速（${info.accelerated_domains} 个域名，hosts 已写加速 IP；GitHub 请求走加速通道）`
                  : "GitHub 加速：未加速（直连；去「工具 > 访问加速」应用后，GitHub 请求走加速 IP）"}
              </span>
            </div>
          ) : !infoError ? (
            <div className="flex flex-col gap-2 py-0.5">
              <SkeletonLine width="46%" height={14} />
              <SkeletonLine width="72%" height={12} />
            </div>
          ) : null}
        </div>
        {applyMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--warn)" }}>
            {applyMsg}
          </p>
        ) : null}
      </Card>
      ) : null}

      {view !== "auto" ? (
      <Card>
        <SectionTitle>更新日志</SectionTitle>
        <Muted>离线浏览 CHANGELOG.md，不联网也可翻看各版本内容。</Muted>
        {changelog && changelog.versions.length > 0 ? (
          <div className="mt-3 flex items-center gap-2">
            <label className="text-sm" style={{ color: "var(--text-secondary)" }}>
              版本
            </label>
            <select
              value={version}
              aria-label="选择版本"
              onChange={(e) => onVersionChange(e.target.value)}
              className="rounded-lg px-2 py-1.5 text-sm outline-none"
              style={{
                background: "var(--side-left)",
                color: "var(--text-primary)",
                border: "1px solid var(--border)",
              }}
            >
              {changelog.versions.map((v) => (
                <option key={v} value={v}>
                  {v === (info?.current_version ?? "2.0.0")
                    ? `${v}（当前版本）`
                    : v}
                </option>
              ))}
            </select>
            {loadingLog ? (
              <span className="text-sm" style={{ color: "var(--text-muted)" }}>
                读取中…
              </span>
            ) : null}
          </div>
        ) : null}
        {changelogError ? (
          <>
            <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
              {changelogError}
            </p>
            <div className="mt-2">
              <GhostButton onClick={() => void loadChangelog(version || undefined)}>
                重试
              </GhostButton>
            </div>
          </>
        ) : changelog ? (
          <pre
            className="mt-3 max-h-[52vh] overflow-y-auto whitespace-pre-wrap break-words rounded-xl p-3 text-[13px] leading-6"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
            }}
          >
            {changelog.body || "（该版本暂无日志正文）"}
          </pre>
        ) : (
          <Muted>读取中…</Muted>
        )}
      </Card>
      ) : null}
    </PageContainer>
  );
}
