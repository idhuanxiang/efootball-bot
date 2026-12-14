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

  const onGenerate = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await generateDiagReport(note.trim() ? note : undefined);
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
        <SectionTitle>诊断报告</SectionTitle>
        <Muted>
          无需停止挂机。生成本地 ZIP，包含运行日志、脱敏配置、系统信息和导航时间线，不含截图。若正在卡住，可在挂机页选「发现问题手动停止」保留停止前的状态。
        </Muted>
        <label
          className="mt-3 block text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          补充说明（选填，写入包内，请勿填写账号或密码） {note.length}/500
        </label>
        <textarea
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
        <div className="mt-3 flex flex-wrap gap-2">
          <AccentButton onClick={() => void onGenerate()} disabled={busy}>
            {busy ? "生成中…" : "生成反馈包"}
          </AccentButton>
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
        <SectionTitle>问题反馈</SectionTitle>
        <Muted>
          请说明发生时间、复现步骤、实际表现和预期结果。公开提交前请检查摘要和附件中的个人信息。
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-3 [&>button]:h-10 [&>button]:w-28 [&>button]:shrink-0">
          {!report && <AccentButton onClick={() => void openFeedbackLink(NEW_ISSUE, "已在浏览器中打开 Issues 页")}>
            新建 Issue
          </AccentButton>}
          <span className="break-all text-sm" style={{ color: "var(--text-secondary)" }}>
            {NEW_ISSUE}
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
