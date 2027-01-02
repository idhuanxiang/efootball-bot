import { Dropdown } from "../components/Dropdown";
import { useCallback, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";
import { listen } from "@tauri-apps/api/event";
import {
  applyUpdate,
  checkUpdate,
  friendlyInvokeError,
  getAppVersion,
  getChangelog,
  getConfig,
  openUrl,
  patchConfig,
} from "../api";
import type { Changelog, UpdateInfo, UpdateProgress } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  InlineNotice,
  Kbd,
  Muted,
  PageContainer,
  SectionTitle,
  SettingRow,
  SkeletonLine,
  Toggle,
  cardStyle,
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

function isFallbackNote(notes: string): boolean {
  const trimmed = notes.trim();
  return /^v2 线最新版本\s+\S+（.+）$/.test(trimmed);
}

/** 安全地渲染简版 Markdown 更新说明（不走 dangerouslySetInnerHTML）。 */
function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let k = 0;
  while ((m = pattern.exec(text)) !== null) {
    if (m.index > last) {
      nodes.push(text.slice(last, m.index));
    }
    const token = m[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      nodes.push(
        <strong key={k++} className="font-semibold" style={{ color: "var(--text-primary)" }}>
          {renderInline(token.slice(2, -2))}
        </strong>,
      );
    } else if (token.startsWith("`") && token.endsWith("`")) {
      nodes.push(
        <code
          key={k++}
          className="rounded px-1 py-0.5 font-mono text-[12px]"
          style={{
            background: "var(--surface-subtle)",
            border: "1px solid var(--border)",
            color: "var(--text-primary)",
          }}
        >
          {token.slice(1, -1)}
        </code>,
      );
    }
    last = m.index + token.length;
  }
  if (last < text.length) nodes.push(text.slice(last));
  return nodes;
}

function ReleaseNotesView({
  text,
  maxHeightClass = "max-h-[44vh]",
}: {
  text: string;
  maxHeightClass?: string;
}) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let listItems: string[] = [];
  let k = 0;

  const flushList = () => {
    if (listItems.length === 0) return;
    blocks.push(
      <ul key={`ul-${k++}`} className="my-1.5 space-y-1.5 pl-1">
        {listItems.map((item, idx) => (
          <li key={idx} className="flex items-start gap-2 text-[13px] leading-5" style={{ color: "var(--text-secondary)" }}>
            <span
              className="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full"
              style={{ background: "var(--accent)" }}
            />
            <span className="min-w-0 break-words">{renderInline(item)}</span>
          </li>
        ))}
      </ul>,
    );
    listItems = [];
  };

  for (const raw of lines) {
    const line = raw.trim();
    if (!line) {
      flushList();
      continue;
    }
    if (line.startsWith("### ")) {
      flushList();
      blocks.push(
        <h4
          key={`h3-${k++}`}
          className="mt-3 mb-1 text-[13px] font-semibold"
          style={{ color: "var(--text-primary)" }}
        >
          {renderInline(line.slice(4))}
        </h4>,
      );
      continue;
    }
    if (line.startsWith("## ") || line.startsWith("# ")) {
      flushList();
      const title = line.startsWith("## ") ? line.slice(3) : line.slice(2);
      blocks.push(
        <h3
          key={`h2-${k++}`}
          className="mt-3 mb-1.5 border-b pb-1 text-sm font-semibold"
          style={{ color: "var(--text-primary)", borderColor: "var(--border)" }}
        >
          {renderInline(title)}
        </h3>,
      );
      continue;
    }
    const bullet = line.match(/^[-*•]\s+(.*)$/);
    if (bullet) {
      listItems.push(bullet[1]);
      continue;
    }
    flushList();
    blocks.push(
      <p key={`p-${k++}`} className="my-1.5 text-[13px] leading-6 break-words" style={{ color: "var(--text-secondary)" }}>
        {renderInline(line)}
      </p>,
    );
  }
  flushList();

  return (
    <div
      className={`${maxHeightClass} overflow-y-auto rounded-xl px-4 py-3`}
      style={{
        background: "var(--side-left)",
        border: "1px solid var(--border)",
      }}
    >
      {blocks.length > 0 ? blocks : (
        <p className="text-xs" style={{ color: "var(--text-muted)" }}>（暂无更新说明）</p>
      )}
    </div>
  );
}
export default function UpdatePage({
  view = "all",
}: {
  view?: "auto" | "log" | "all";
}) {
  const { reduced } = useMotion();
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const currentVersion = appVersion ?? info?.current_version ?? null;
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
  const [notesOpen, setNotesOpen] = useState(false);

  useEffect(() => {
    if (!notesOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setNotesOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [notesOpen]);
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
    setUpd((prev) => (prev ? { ...prev, [key]: value } : prev));
    setUpdMsg(null);
    void patchConfig({ Update: { [key]: value } })
      .then(() => {
        if (key === "IncludePrerelease") void doCheck();
      })
      .catch((err) => {
        setUpd((prev) => (prev ? { ...prev, [key]: !value } : prev));
        setUpdMsg(`保存失败：${friendlyInvokeError(err)}`);
      });
  };

  const mountedRef = useRef(true);
  const checkSeqRef = useRef(0);
  const logSeqRef = useRef(0);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const doCheck = useCallback(async () => {
    const seq = ++checkSeqRef.current;
    setChecking(true);
    setInfoError(null);
    try {
      const r = await checkUpdate();
      if (!mountedRef.current || seq !== checkSeqRef.current) return;
      setInfo(r);
    } catch (err) {
      if (!mountedRef.current || seq !== checkSeqRef.current) return;
      setInfoError(friendlyInvokeError(err));
    } finally {
      if (mountedRef.current && seq === checkSeqRef.current) {
        setChecking(false);
      }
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
      setApplyMsg(info?.latest_version ? "所选通道暂无更高版本。" : "未找到所选通道的发布版本。");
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
    const seq = ++logSeqRef.current;
    setLoadingLog(true);
    setChangelogError(null);
    try {
      const c = await getChangelog(v);
      if (!mountedRef.current || seq !== logSeqRef.current) return;
      setChangelog(c);
      if (v) setVersion(v);
    } catch (err) {
      if (!mountedRef.current || seq !== logSeqRef.current) return;
      setChangelogError(friendlyInvokeError(err));
    } finally {
      if (mountedRef.current && seq === logSeqRef.current) {
        setLoadingLog(false);
      }
    }
  }, []);

  // U1：默认选中当前版本对应的节（有才选，没有回落最新节）；用户手动选过后不再抢。
  const manualVersionRef = useRef(false);
  useEffect(() => {
    if (!changelog || changelog.versions.length === 0 || manualVersionRef.current) return;
    const preferred = currentVersion !== null && changelog.versions.includes(currentVersion)
      ? currentVersion
      : changelog.versions[0];
    if (version === preferred) return;
    setVersion(preferred);
    if (preferred !== changelog.versions[0]) {
      void loadChangelog(preferred);
    }
  }, [changelog, currentVersion, version, loadChangelog]);

  useEffect(() => {
    void getAppVersion()
      .then((v) => { if (v) setAppVersion(v); })
      .catch(() => { /* Browser previews have no desktop backend. */ });
    if (view !== "log") {
      void doCheck();
    }
    void loadChangelog(manualVersionRef.current && version ? version : undefined);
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
    manualVersionRef.current = true;
    setVersion(v);
    void loadChangelog(v);
  };

  const hasRealRemoteNotes = Boolean(info?.available && info.notes && !isFallbackNote(info.notes));
  const autoNotesTitle = hasRealRemoteNotes
    ? `v${info?.latest_version} 更新内容`
    : changelog?.body
      ? `当前版本 v${version || currentVersion || changelog.versions[0] || ""} 更新内容`
      : "本次更新内容";
  const autoNotesBody = hasRealRemoteNotes
    ? (info?.notes ?? "")
    : (changelog?.body ?? "");

  const statusTone = infoError
    ? "var(--danger)"
    : info?.available
      ? "var(--accent)"
      : info
        ? "var(--success)"
        : "var(--border-strong)";
  const statusLabel = checking
    ? "检查中…"
    : infoError
      ? "检查失败"
      : info?.available
        ? (info.is_prerelease ? "发现测试版" : "发现新版本")
        : info?.latest_version
          ? "已是最新版本"
          : "等待检查";

  return (
    <PageContainer>
      {view !== "log" ? (
      <Card>
        <div className="flex flex-wrap items-center gap-2">
          <SectionTitle>自动更新</SectionTitle>
          <span
            className="rounded-full px-2.5 py-0.5 text-xs font-medium"
            style={{
              color: statusTone,
              border: `1px solid ${statusTone}`,
              background: "var(--surface-subtle)",
            }}
          >
            {statusLabel}
          </span>
        </div>

        <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <div
            className="rounded-xl px-3.5 py-2.5"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>当前版本</div>
            <div className="mt-0.5 flex flex-wrap items-center gap-2 font-mono text-sm font-semibold tabular-nums">
              <span>{currentVersion ? `v${currentVersion}` : "未读取"}</span>
              {info?.available && info.latest_version ? (
                <>
                  <span style={{ color: "var(--text-muted)" }}>→</span>
                  <span style={{ color: "var(--accent)" }}>v{info.latest_version}</span>
                </>
              ) : null}
              {info?.size ? (
                <span
                  className="rounded-md px-1.5 py-0.5 text-xs font-normal"
                  style={{ background: "var(--side-left)", color: "var(--text-muted)", border: "1px solid var(--border)" }}
                >
                  {formatBytes(info.size)}
                </span>
              ) : null}
            </div>
          </div>
          <div
            className="rounded-xl px-3.5 py-2.5"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>GitHub 仓库</div>
            <div className="mt-0.5 truncate font-mono text-sm font-medium">{repo}</div>
            {info?.source ? (
              <div className="mt-0.5 text-xs" style={{ color: "var(--text-muted)" }}>
                来源：{info.source}
              </div>
            ) : null}
          </div>
          <div
            className="rounded-xl px-3.5 py-2.5 sm:col-span-2"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>下载通道</div>
            <div className="mt-0.5 text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
              首选下载源不可用时会尝试 GitHub，安装前会校验更新包完整性。
              {info ? (
                <span className="mt-0.5 block" style={{ color: "var(--text-muted)" }}>
                  {info.accelerated
                    ? `GitHub 加速：已加速（${info.accelerated_domains} 个域名，hosts 已写加速 IP）`
                    : "GitHub 加速：未加速（直连；可在「工具 > 访问加速」启用）"}
                </span>
              ) : null}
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
              title="接收测试版更新"
              desc="开启后也会检查测试版。日常使用建议只接收正式版。"
            >
              <Toggle
                label="接收测试版更新"
                checked={upd.IncludePrerelease}
                onChange={(v) => onUpdToggle("IncludePrerelease", v)}
              />
            </SettingRow>
            <SettingRow
              title="发现更新后自动下载安装"
              desc="发现新版本后自动下载并安装，安装完成后重启助手。"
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
          <GhostButton onClick={() => setNotesOpen(true)}>
            {hasRealRemoteNotes && info?.latest_version
              ? `查看 v${info.latest_version} 更新内容`
              : "查看更新内容"}
          </GhostButton>
          {info?.release_url ? (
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

        {infoError ? (
          <div
            className="mt-3 rounded-xl px-3.5 py-2.5 text-sm"
            style={{
              background: "var(--surface-subtle)",
              border: "1px solid var(--border)",
              borderLeft: "3px solid var(--danger)",
              color: "var(--danger)",
            }}
          >
            检查更新失败：{infoError}
          </div>
        ) : info?.available && !info.can_install ? (
          <div
            className="mt-3 rounded-xl px-3.5 py-2 text-xs"
            style={{
              background: "var(--surface-subtle)",
              border: "1px solid var(--border)",
              borderLeft: "3px solid var(--accent)",
              color: "var(--text-secondary)",
            }}
          >
            {info.release_url
              ? "此更新源只提供发布页，请点击「打开发布页」手动下载安装。"
              : "当前来源没有可安装的更新包，请稍后重试。"}
          </div>
        ) : null}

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
            <div
              className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full"
              style={{ background: "var(--surface-subtle)" }}
            >
              {applyProgress.downloaded > 0 && applyProgress.total !== null && applyProgress.total > 0 ? (
                <div
                  className="h-full rounded-full transition-all duration-150"
                  style={{
                    width: `${Math.min(100, Math.round((applyProgress.downloaded / applyProgress.total) * 100))}%`,
                    background: "var(--accent)",
                  }}
                />
              ) : (
                <div className="progress-indeterminate" />
              )}
            </div>
          </div>
        ) : null}

        {applyMsg ? (
          <div className="mt-3">
            <InlineNotice level={applyMsg.includes("失败") ? "warn" : "info"}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="min-w-0 break-words">{applyMsg}</span>
                {!applying && info?.can_install && applyMsg.includes("失败") ? (
                  <GhostButton small onClick={() => void onApply()}>
                    重试更新
                  </GhostButton>
                ) : null}
              </div>
            </InlineNotice>
          </div>
        ) : null}
      </Card>
      ) : null}

      {notesOpen ? (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          style={{ background: "rgba(0, 0, 0, 0.55)" }}
          onClick={() => setNotesOpen(false)}
          role="presentation"
        >
          {(() => {
            const modalBody = (
              <>
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0">
                    <SectionTitle>{autoNotesTitle}</SectionTitle>
                    {info?.source ? (
                      <p className="mt-1 text-xs" style={{ color: "var(--text-muted)" }}>
                        来源：{info.source}
                      </p>
                    ) : null}
                  </div>
                  <button
                    type="button"
                    aria-label="关闭"
                    onClick={() => setNotesOpen(false)}
                    className="inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2 py-1 text-xs leading-none transition-colors hover:bg-white/10"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <Kbd>Esc</Kbd>
                    <span className="text-sm">×</span>
                  </button>
                </div>
                <div className="mt-3">
                  {autoNotesBody ? (
                    <ReleaseNotesView text={autoNotesBody} maxHeightClass="max-h-[56vh]" />
                  ) : !infoError && (checking || loadingLog) ? (
                    <div
                      className="flex flex-col gap-2 rounded-xl px-4 py-3"
                      style={{ background: "var(--side-left)", border: "1px solid var(--border)" }}
                    >
                      <SkeletonLine width="42%" height={14} />
                      <SkeletonLine width="78%" height={12} />
                      <SkeletonLine width="64%" height={12} />
                    </div>
                  ) : changelogError ? (
                    <div
                      className="rounded-xl px-4 py-3 text-xs"
                      style={{
                        background: "var(--side-left)",
                        border: "1px solid var(--border)",
                        color: "var(--danger)",
                      }}
                    >
                      读取更新日志失败：{changelogError}
                    </div>
                  ) : (
                    <div
                      className="rounded-xl px-4 py-3 text-xs"
                      style={{
                        background: "var(--side-left)",
                        border: "1px solid var(--border)",
                        color: "var(--text-muted)",
                      }}
                    >
                      {info?.notes || "暂无更新说明，可切换到「更新日志」查看历史版本。"}
                    </div>
                  )}
                </div>
                <div className="mt-4 flex justify-end gap-2">
                  <GhostButton onClick={() => setNotesOpen(false)}>关闭</GhostButton>
                  {info?.available && info.can_install ? (
                    <AccentButton
                      onClick={() => {
                        setNotesOpen(false);
                        void onApply();
                      }}
                      disabled={applying || checking}
                    >
                      立即更新
                    </AccentButton>
                  ) : null}
                </div>
              </>
            );
            const panelStyle = {
              ...cardStyle(),
              background: "var(--surface-elevated)",
              backdropFilter: "blur(18px)",
              WebkitBackdropFilter: "blur(18px)",
            };
            return reduced ? (
              <div
                role="dialog"
                aria-modal="true"
                aria-label={autoNotesTitle}
                className="w-full max-w-xl p-5"
                style={panelStyle}
                onClick={(e) => e.stopPropagation()}
              >
                {modalBody}
              </div>
            ) : (
              <motion.div
                role="dialog"
                aria-modal="true"
                aria-label={autoNotesTitle}
                className="w-full max-w-xl p-5"
                style={panelStyle}
                initial={{ opacity: 0, scale: 0.96, y: 6 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
                onClick={(e) => e.stopPropagation()}
              >
                {modalBody}
              </motion.div>
            );
          })()}
        </div>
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
            <Dropdown
              value={version}
              ariaLabel="选择版本"
              onChange={onVersionChange}
              className="rounded-lg px-2 py-1.5 text-sm"
              options={changelog.versions.map((v) => ({
                value: v,
                label: v === currentVersion ? `${v}（当前版本）` : v,
              }))}
            />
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
          <div className="mt-3">
            <ReleaseNotesView
              text={changelog.body || "（该版本暂无日志正文）"}
              maxHeightClass="max-h-[54vh]"
            />
          </div>
        ) : (
          <Muted>读取中…</Muted>
        )}
      </Card>
      ) : null}
    </PageContainer>
  );
}
