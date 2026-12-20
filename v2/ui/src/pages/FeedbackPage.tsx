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
        <SectionTitle>生成反馈包</SectionTitle>
        <Muted>
          挂机时也能生成。日志、脱敏配置、系统信息和操作记录只保存在本机，不会自动上传。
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
          <Muted>带图反馈会附上最近的游戏画面。开启多帧故障回放后最多附 3 张，无缓存时只生成文字报告。分享前请检查截图中的账号信息。</Muted>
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
          <p
            className="mt-3 break-words text-sm"
            style={{ color: "var(--text-secondary)" }}
          >
            {msg}
          </p>
        ) : null}
      </Card>
      ) : null}

      {view !== "diag" ? (
      <Card>
        <SectionTitle>提交问题</SectionTitle>
        <Muted>
          请说明发生时间、复现步骤、实际表现和预期结果。公开提交前请检查摘要和附件中的个人信息。
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-3 [&>button]:h-10 [&>button]:w-28 [&>button]:shrink-0">
          {!report && <AccentButton onClick={() => void openFeedbackLink(NEW_ISSUE, "已在浏览器中打开 Issues 页")}>
            新建 Issue
          </AccentButton>}
          <span className="break-all text-sm" style={{ color: "var(--text-secondary)" }}>
            在 GitHub 上描述问题并附上检查过的反馈包。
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
