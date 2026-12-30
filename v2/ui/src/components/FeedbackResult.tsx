import { useState } from "react";
import { friendlyInvokeError, openPath, openUrl, type DiagReport, type ManualStopReport } from "../api";
import { extractTriageHint } from "../triageSummary";
import { FEEDBACK_GROUP_URL } from "../feedback";
import { GhostButton } from "./ui";

export const NEW_ISSUE = "https://github.com/idhuanxiang/efootball-bot/issues/new";

export default function FeedbackResult({ report }: { report: DiagReport | ManualStopReport }) {
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const triageHint = extractTriageHint(report.summary);
  const status = "file_count" in report
    ? `已生成本地反馈包（${report.file_count} 个文件，${report.screenshot_count
        ? `含 ${report.screenshot_count} 张游戏预览图`
        : report.screenshot_requested ? "未取得缓存截图" : "无截图"}）`
    : report.message;
  const hasImages = "file_count" in report ? report.screenshot_count > 0 : report.has_screenshot;
  const run = async (action: "copy" | "folder" | "issue" | "qq") => {
    setBusy(true);
    setMessage("");
    try {
      if (action === "copy" && report.summary) {
        await navigator.clipboard.writeText(report.summary);
        setMessage("已复制诊断摘要，可粘贴到反馈Q群或 GitHub 反馈页。");
      } else if (action === "folder") {
        await openPath(report.zip_path, true);
        setMessage("已打开反馈包所在文件夹。");
      } else if (action === "issue") {
        await openUrl(NEW_ISSUE);
        setMessage("已打开 GitHub 反馈页面，请检查内容后自行提交。");
      } else if (action === "qq") {
        await openUrl(FEEDBACK_GROUP_URL);
        setMessage("已在浏览器中打开反馈Q群。");
      }
    } catch (error) {
      setMessage(action === "copy" ? "复制失败，请选中上方摘要手动复制。" : friendlyInvokeError(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section aria-label="反馈结果" className="mt-3 min-w-0 space-y-2 text-sm" style={{ color: "var(--text-secondary)" }}>
      <p role="status">{status}</p>
      {report.summary && (
        <div className="select-text whitespace-pre-wrap break-words rounded-lg p-3" style={{ background: "var(--side-left)" }}>
          {report.summary}
        </div>
      )}
      {triageHint && (
        <div
          className="rounded-lg p-3 text-xs leading-5"
          style={{
            background: "color-mix(in srgb, var(--accent) 10%, var(--side-left))",
            border: "1px solid color-mix(in srgb, var(--accent) 35%, transparent)",
          }}
        >
          <p className="font-semibold" style={{ color: "var(--text-primary)" }}>
            初步排查建议：{triageHint.title}
          </p>
          <p className="mt-1" style={{ color: "var(--text-secondary)" }}>
            {triageHint.advice}
          </p>
        </div>
      )}
      <p className="select-text break-all">{report.zip_path}</p>
      <p>解压后先看 00-start-here.txt。{hasImages && "附图及会话归属见 evidence.json；当前会话可能无图，previous-failure.png 仅供前次故障参考。"}分享前请检查隐私，程序不会自动上传。</p>
      <div className="flex flex-wrap gap-2">
        {report.summary && <GhostButton disabled={busy} onClick={() => void run("copy")}>复制诊断摘要</GhostButton>}
        <GhostButton disabled={busy} onClick={() => void run("folder")}>打开所在文件夹</GhostButton>
        <GhostButton disabled={busy} onClick={() => void run("issue")}>去 GitHub 提交反馈</GhostButton>
        <GhostButton disabled={busy} onClick={() => void run("qq")}>反馈Q群</GhostButton>
      </div>
      <p role="status">{message}</p>
    </section>
  );
}
