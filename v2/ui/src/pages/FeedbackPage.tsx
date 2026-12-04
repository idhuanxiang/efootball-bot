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

const ISSUES_URL = "https://github.com/idhuanxiang/efootball-bot/issues";

/**
 * I1/I2 反馈页：生成诊断报告（日志 + 环境 + 崩溃记录 zip）/
 * 打开报告目录 / 补充说明 + 提交 Issue 按钮（open_url 打开 Issues 链接）。
 */
export default function FeedbackPage() {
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

  const onOpenIssues = async () => {
    setUrlMsg(null);
    try {
      await openUrl(ISSUES_URL);
      setUrlMsg("已在浏览器中打开 Issues 页");
    } catch (err) {
      setUrlMsg(friendlyInvokeError(err));
    }
  };

  return (
    <PageContainer>
      <Card>
        <SectionTitle>诊断报告</SectionTitle>
        <Muted>
          生成反馈包（运行日志 + 环境信息 + 崩溃记录，打包为 zip；
          Webhook 地址等敏感值已打码）。只在你手动点生成时才打包，不自动上传。
        </Muted>
        <textarea
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder="补充说明（可选）：当时在做什么、看到什么现象…"
          rows={3}
          aria-label="补充说明"
          className="mt-3 w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <div className="mt-3 flex flex-wrap gap-2">
          <AccentButton onClick={() => void onGenerate()} disabled={busy}>
            {busy ? "生成中…" : "生成诊断报告"}
          </AccentButton>
          {zipPath ? (
            <GhostButton onClick={() => void onOpenReport()} disabled={busy}>
              打开报告所在目录
            </GhostButton>
          ) : null}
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

      <Card>
        <SectionTitle>问题反馈</SectionTitle>
        <Muted>
          在 GitHub Issues 提交问题或建议；附上上面生成的诊断报告会更快定位。
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <AccentButton onClick={() => void onOpenIssues()}>
            提交 Issue
          </AccentButton>
          <span className="break-all text-sm" style={{ color: "var(--text-secondary)" }}>
            {ISSUES_URL}
          </span>
        </div>
        {urlMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {urlMsg}
          </p>
        ) : null}
      </Card>
    </PageContainer>
  );
}
