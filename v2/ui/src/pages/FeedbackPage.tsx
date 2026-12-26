import { useState } from "react";
import {
  friendlyInvokeError,
  generateDiagReport,
  type DiagReport,
  openUrl,
} from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  InlineNotice,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

import { FEEDBACK_GROUP_NUMBER, FEEDBACK_GROUP_URL } from "../feedback";

import FeedbackResult, { NEW_ISSUE } from "../components/FeedbackResult";

export default function FeedbackPage({
  view = "all",
}: {
  view?: "diag" | "issues" | "all";
}) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [report, setReport] = useState<DiagReport | null>(null);
  const [urlMsg, setUrlMsg] = useState<string | null>(null);

  const onGenerate = async (includeScreenshot: boolean) => {
    if (busy) return;
    setBusy(true);
    setMsg(null);
    try {
      const r = await generateDiagReport(note.trim() ? note : undefined, includeScreenshot);
      setReport(r);
    } catch (err) {
      setMsg(friendlyInvokeError(err) + (report ? " 上方仍是上次成功生成的反馈包。" : ""));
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
      {report && !busy && <Card><FeedbackResult key={report.zip_path} report={report} /></Card>}
      {view !== "issues" ? (
      <Card>
        <div className="flex flex-wrap items-center gap-2">
          <SectionTitle>生成反馈包</SectionTitle>
          <span
            className="rounded-full px-2 py-0.5 text-xs font-medium"
            style={{
              color: "var(--success)",
              border: "1px solid var(--success)",
              background: "var(--surface-subtle)",
            }}
          >
            仅保存本机 · 不会自动上传
          </span>
        </div>
        <Muted>
          挂机时也能生成。日志、脱敏配置、系统信息和操作记录只保存在本机。
        </Muted>
        <label htmlFor="feedback-note"
          className="mt-3 block text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          <span className="flex flex-wrap justify-between gap-2">
            <span>补充说明（选填，请勿填写账号或密码）</span>
            <span className="tabular-nums">{note.length}/500</span>
          </span>
        </label>
        <textarea id="feedback-note"
          disabled={busy}
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder="例如，21:20 在我的联赛购买 4× 经验时，列表没有下滚，反复退出重进。"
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
        <div className="mt-3">
          <Muted>带图反馈会附上最近的游戏窗口画面，最多 8 张并按包体积筛选。无可用缓存时只生成文字报告。分享前请检查截图中的账号信息。</Muted>
        </div>
        <div className="mt-3 flex flex-wrap gap-2">
          <AccentButton onClick={() => void onGenerate(true)} disabled={busy}>
            {busy ? "生成中…" : "生成带图反馈包"}
          </AccentButton>
          <GhostButton onClick={() => void onGenerate(false)} disabled={busy}>
            仅生成文字报告
          </GhostButton>
        </div>
        {msg ? (
          <div className="mt-3">
            <InlineNotice level="warn">
              <span className="break-words">{msg}</span>
            </InlineNotice>
          </div>
        ) : null}
      </Card>
      ) : null}

      {view !== "diag" ? (
      <Card>
        <SectionTitle>提交问题</SectionTitle>
        <Muted>
          请说明发生时间、复现步骤、实际表现和预期结果。公开提交前请检查摘要和附件中的个人信息。
        </Muted>
        <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          {!report ? (
            <div
              className="flex flex-col justify-between gap-3 rounded-xl p-3.5"
              style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
            >
              <div>
                <div className="text-sm font-semibold">GitHub Issue</div>
                <p className="mt-1 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
                  描述问题并附上检查过的反馈包，方便长期追踪。
                </p>
              </div>
              <div>
                <AccentButton onClick={() => void openFeedbackLink(NEW_ISSUE, "已在浏览器中打开 Issues 页")}>
                  新建 Issue
                </AccentButton>
              </div>
            </div>
          ) : null}
          <div
            className="flex flex-col justify-between gap-3 rounded-xl p-3.5"
            style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          >
            <div>
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-semibold">反馈 Q 群</span>
                <span
                  className="rounded-md px-1.5 py-0.5 font-mono text-xs tabular-nums"
                  style={{ background: "var(--side-left)", border: "1px solid var(--border)", color: "var(--text-secondary)" }}
                >
                  {FEEDBACK_GROUP_NUMBER}
                </span>
              </div>
              <p className="mt-1 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
                可直接点击跳转加群，或在 QQ 中搜索群号反馈问题。
              </p>
            </div>
            <div>
              <GhostButton onClick={() => void openFeedbackLink(FEEDBACK_GROUP_URL, "已在浏览器中打开反馈Q群")}>
                打开反馈Q群
              </GhostButton>
            </div>
          </div>
        </div>
        {urlMsg ? (
          <div className="mt-3">
            <InlineNotice level={urlMsg.includes("已在浏览器") ? "info" : "warn"}>{urlMsg}</InlineNotice>
          </div>
        ) : null}
      </Card>
      ) : null}
    </PageContainer>
  );
}
