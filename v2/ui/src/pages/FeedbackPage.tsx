import { useState } from "react";
import {
  friendlyInvokeError,
  generateDiagReport,
  openPath,
  openUrl,
} from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

import { FEEDBACK_GROUP_NUMBER, FEEDBACK_GROUP_URL } from "../feedback";

const ISSUES_URL = "https://github.com/idhuanxiang/efootball-bot/issues";

/**
 * I1/I2 反馈页：生成诊断报告（日志 + 环境 + 崩溃记录 zip）/
 * 打开报告目录 / 补充说明 + 提交 Issue 按钮（open_url 打开 Issues 链接）。
 */
/**
 * 工具页 > 反馈分两个子页签（原版）：诊断报告 / 反馈交流。
 * view="diag" 只渲染诊断报告卡，view="issues" 只渲染问题反馈卡，
 * 默认 "all" 两张都渲染。
 */
export default function FeedbackPage({
  view = "all",
}: {
  view?: "diag" | "issues" | "all";
}) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [zipPath, setZipPath] = useState<string | null>(null);
  const [urlMsg, setUrlMsg] = useState<string | null>(null);

  const onGenerate = async () => {
    setBusy(true);
    setMsg(null);
    setZipPath(null);
    try {
      const r = await generateDiagReport(note.trim() ? note : undefined);
      setZipPath(r.zip_path);
      setMsg(`已生成诊断报告（${r.file_count} 个文件）：${r.zip_path}`);
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const onOpenReport = async () => {
    if (!zipPath) return;
    setBusy(true);
    try {
      const r = await openPath(zipPath, true);
      setMsg(r.message || "已在文件管理器中定位报告");
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const openFeedbackLink = async (url: string, openedMessage: string) => {
    setUrlMsg(null);
    try {
      await openUrl(url);
      setUrlMsg(openedMessage);
    } catch (err) {
      setUrlMsg(friendlyInvokeError(err));
    }
  };

  return (
    <PageContainer>
      {view !== "issues" ? (
      <Card>
        <SectionTitle>诊断报告</SectionTitle>
        <Muted>
          遇到卡死、识别异常或闪退时点这里：一键收集运行日志、环境信息与崩溃记录，打包后随
          Issue 提交即可快速定位。全程只读采集，不修改任何系统设置，也不含游戏账号密码，通常 1 分钟内生成。
        </Muted>
        <label
          className="mt-3 block text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          补充说明（可选）：描述遇到的现象，比如卡在哪一步、点了什么没反应、什么时候开始的——会写进反馈包，帮我们更快定位。
        </label>
        <textarea
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder="补充说明（可选）：当时在做什么、看到什么现象…"
          rows={3}
          maxLength={500}
          aria-label="补充说明"
          className="mt-2 w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <div className="mt-3 flex flex-wrap gap-2">
          <AccentButton onClick={() => void onGenerate()} disabled={busy}>
            {busy ? "生成中…" : "生成反馈包"}
          </AccentButton>
          <GhostButton
            onClick={() => void onOpenReport()}
            disabled={busy || !zipPath}
          >
            打开报告目录
          </GhostButton>
        </div>
        {msg ? (
          <p
            className="mt-3 break-all text-sm"
            style={{ color: "var(--text-secondary)" }}
          >
            {msg}
          </p>
        ) : null}
      </Card>
      ) : null}

      {view !== "diag" ? (
      <Card>
        <SectionTitle>问题反馈</SectionTitle>
        <Muted>
          遇到 Bug、流程卡住或有新功能想法，欢迎前往 GitHub Issue 反馈，顺手附上方生成的反馈包（zip）排查更快。简单说明「卡在哪个界面、当时在跑什么模块、大概什么时候发生的」，比单独发压缩包更容易一次定位。
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-3 [&>button]:h-10 [&>button]:w-28 [&>button]:shrink-0">
          <AccentButton onClick={() => void openFeedbackLink(ISSUES_URL, "已在浏览器中打开 Issues 页")}>
            提交 Issue
          </AccentButton>
          <span className="break-all text-sm" style={{ color: "var(--text-secondary)" }}>
            {ISSUES_URL}
          </span>
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-3 [&>button]:h-10 [&>button]:w-28 [&>button]:shrink-0">
          <GhostButton onClick={() => void openFeedbackLink(FEEDBACK_GROUP_URL, "已在浏览器中打开反馈Q群")}>
            反馈Q群
          </GhostButton>
          <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
            也可在 QQ 中搜索群号 {FEEDBACK_GROUP_NUMBER} 加入反馈群。
          </span>
        </div>
        {urlMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {urlMsg}
          </p>
        ) : null}
      </Card>
      ) : null}
    </PageContainer>
  );
}
