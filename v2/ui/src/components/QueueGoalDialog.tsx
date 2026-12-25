import { Modal } from "./Modal";

const prefix = "[自动换号/结束条件]";
export interface QueueGoalIssue {
  messages: string[];
  target: "intl" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud";
}
export function queueGoalIssue(error: string): QueueGoalIssue | null {
  const start = error.indexOf(prefix);
  if (start === -1) return null;
  const messages = error.slice(start + prefix.length).trim().split("；").filter(Boolean);
  const first = messages[0] ?? "";
  const target = /AI\s*天梯联赛|AI\s*排位/.test(first) ? "intlladder"
    : (first.includes("购买") && first.includes("训练")) || first.includes("同时设置") ? "intlstud"
    : first.includes("购买") ? "intlstudbuy"
    : first.includes("技巧工坊") || first.includes("种马") ? "intlstudtrain" : "intl";
  return { messages: messages.map((message) => message.replace(/AI\s*天梯联赛/g, "AI排位")), target };
}

export default function QueueGoalDialog({ issue, onClose, onGo }: {
  issue: QueueGoalIssue;
  onClose: () => void;
  onGo: (target: QueueGoalIssue["target"]) => void;
}) {
  return (
    <Modal title="请先设定任务结束条件" confirmLabel="前往设定" cancelLabel="返回"
      onClose={onClose} onConfirm={() => onGo(issue.target)}>
      <ul className="list-disc space-y-1 pl-4">
        {issue.messages.map((message) => <li key={message}>{message}</li>)}
      </ul>
    </Modal>
  );
}
