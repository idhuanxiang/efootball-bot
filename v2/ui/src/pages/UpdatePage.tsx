import { useCallback, useEffect, useState } from "react";
import {
  checkUpdate,
  friendlyInvokeError,
  getChangelog,
  getConfig,
} from "../api";
import type { Changelog, UpdateInfo } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

/**
 * G 更新页：当前版本 / 仓库 / 下载通道说明 / 检查更新 / 状态文本 /
 * 本次更新内容（get_changelog）+ 版本下拉 + 离线 changelog 浏览。
 * 立即更新：apply_update 后端尚未落地，按钮只展示状态并注明
 * “更新安装待后续版本”，不调不存在的命令（A8）。
 */
export default function UpdatePage() {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [infoError, setInfoError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [repo, setRepo] = useState("idhuanxiang/efootball-bot");
  const [changelog, setChangelog] = useState<Changelog | null>(null);
  const [changelogError, setChangelogError] = useState<string | null>(null);
  const [version, setVersion] = useState("");
  const [loadingLog, setLoadingLog] = useState(false);
  const [applyMsg, setApplyMsg] = useState<string | null>(null);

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

  const loadChangelog = useCallback(async (v?: string) => {
    setLoadingLog(true);
    setChangelogError(null);
    try {
      const c = await getChangelog(v);
      setChangelog(c);
      if (!v && c.versions.length > 0) setVersion(c.versions[0]);
    } catch (err) {
      setChangelogError(friendlyInvokeError(err));
    } finally {
      setLoadingLog(false);
    }
  }, []);

  useEffect(() => {
    void doCheck();
    void loadChangelog();
    void getConfig()
      .then((cfg) => {
        if (cfg.Update?.Repository) setRepo(cfg.Update.Repository);
      })
      .catch(() => {
        /* 仓库名读不到时用默认，不阻塞更新页 */
      });
  }, [doCheck, loadChangelog]);

  const onVersionChange = (v: string) => {
    setVersion(v);
    void loadChangelog(v);
  };

  return (
    <PageContainer>
      <Card>
        <SectionTitle>更新</SectionTitle>
        <Muted>
          当前版本 {info?.current_version ?? "2.0.0"} · 仓库 {repo}
        </Muted>
        <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
          下载通道：GitHub Releases 为主源；检查更新走 GitHub Releases
          API，失败时如实报错，不谎报“已是最新”。
        </p>
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <AccentButton onClick={() => void doCheck()} disabled={checking}>
            {checking ? "检查中…" : "检查更新"}
          </AccentButton>
          <GhostButton
            onClick={() =>
              setApplyMsg(
                "更新安装待后续版本：自动下载 + 校验 + 安装 + 重启（apply_update）尚未落地，本波只做检查与更新日志浏览。",
              )
            }
          >
            立即更新
          </GhostButton>
        </div>
        <div className="mt-3 text-sm">
          {infoError ? (
            <span style={{ color: "var(--danger)" }}>
              检查更新失败：{infoError}
            </span>
          ) : info ? (
            <span style={{ color: "var(--text-secondary)" }}>
              {info.available
                ? `发现新版本 ${info.latest_version}${info.is_prerelease ? "（预发布）" : ""}，当前 ${info.current_version}。`
                : info.is_prerelease
                  ? `最新为预发布 ${info.latest_version}，当前 ${info.current_version} 已是最新正式版。`
                  : `已是最新版本（${info.current_version}）。`}
              {info.available && info.notes ? (
                <span className="mt-2 block whitespace-pre-wrap">
                  {info.notes}
                </span>
              ) : null}
            </span>
          ) : (
            <span style={{ color: "var(--text-muted)" }}>正在检查更新…</span>
          )}
        </div>
        {applyMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--warn)" }}>
            {applyMsg}
          </p>
        ) : null}
        <p className="mt-3 text-xs" style={{ color: "var(--text-muted)" }}>
          说明：v2 声明版本为 2.0.0，而 1.x 正式版线最新为 1.2.x——按版本号比较，2.0.0
          不低于最新正式版时会报“无更新”，这是版本号口径的诚实结果，不是漏检。
        </p>
      </Card>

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
                  {v}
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
          <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
            {changelogError}
          </p>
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
    </PageContainer>
  );
}
