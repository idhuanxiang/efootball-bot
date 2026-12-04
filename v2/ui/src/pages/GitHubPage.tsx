import { useCallback, useEffect, useState } from "react";
import {
  checkUpdate,
  friendlyInvokeError,
  getChangelog,
  getConfig,
  openUrl,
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
 * GitHub 页（H1 的本波范围）：仓库入口 + 更新检查 + 发布说明浏览。
 * 接后端 check_update（更新通道）与 get_changelog（发布说明），与
 * 更新页共用同一后端；安装本身（apply_update）尚未落地，本页只做
 * 检查与说明入口，不调不存在的命令。
 *
 * 不在本波范围：FastGithub 内核下载 / hosts 加速 / 21 域名测速——
 * 那是 hosts 写操作 + 内核下载的后端大活，不属“更新检查/发布说明入口”。
 */
const REPO = "idhuanxiang/efootball-bot";

export default function GitHubPage({
  onGoUpdate,
}: {
  onGoUpdate: () => void;
}) {
  const [repo, setRepo] = useState(REPO);
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [infoError, setInfoError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [changelog, setChangelog] = useState<Changelog | null>(null);
  const [changelogError, setChangelogError] = useState<string | null>(null);
  const [version, setVersion] = useState("");
  const [loadingLog, setLoadingLog] = useState(false);
  const [linkMsg, setLinkMsg] = useState<string | null>(null);

  const doCheck = useCallback(async () => {
    setChecking(true);
    setInfoError(null);
    try {
      setInfo(await checkUpdate());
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
        /* 仓库名读不到时用默认，不阻塞本页 */
      });
  }, [doCheck, loadChangelog]);

  const openLink = (path: string) => {
    setLinkMsg(null);
    void openUrl(`https://github.com/${repo}${path}`).catch((err: unknown) =>
      setLinkMsg(friendlyInvokeError(err)),
    );
  };

  return (
    <PageContainer>
      <Card>
        <SectionTitle>GitHub</SectionTitle>
        <Muted>仓库 {repo} · 国际服专线（仅支持 Steam 国际服）</Muted>
        <div className="mt-4 flex flex-wrap gap-2">
          <AccentButton onClick={() => openLink("")}>打开仓库</AccentButton>
          <GhostButton onClick={() => openLink("/releases")}>
            发布页
          </GhostButton>
          <GhostButton onClick={() => openLink("/issues")}>
            提交 Issue
          </GhostButton>
        </div>
        {linkMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
            {linkMsg}
          </p>
        ) : null}
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <AccentButton onClick={() => void doCheck()} disabled={checking}>
            {checking ? "检查中…" : "检查更新"}
          </AccentButton>
          <GhostButton onClick={onGoUpdate}>去更新页</GhostButton>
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
      </Card>

      <Card>
        <SectionTitle>发布说明</SectionTitle>
        <Muted>
          离线浏览 CHANGELOG.md，不联网也可翻看各版本内容；新版本内容见更新页。
        </Muted>
        {changelog && changelog.versions.length > 0 ? (
          <div className="mt-3 flex items-center gap-2">
            <label className="text-sm" style={{ color: "var(--text-secondary)" }}>
              版本
            </label>
            <select
              value={version}
              aria-label="选择版本"
              onChange={(e) => {
                setVersion(e.target.value);
                void loadChangelog(e.target.value);
              }}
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
    </PageContainer>
  );
}
