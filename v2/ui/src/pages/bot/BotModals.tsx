import type { BotModule } from "../../api";
import { TextInputModal } from "../../components/Modal";
import { StartConfirmDialog } from "../../components/ModuleForms";
import { ProxyUpdateDialog, type ProxyUpdatePrompt } from "../../components/ProxyUpdateDialog";
import QueueGoalDialog, { type QueueGoalIssue } from "../../components/QueueGoalDialog";
import type { LeftId } from "./helpers";

export interface BotModalsProps {
  queueIssue: QueueGoalIssue | null;
  onCloseQueueIssue: () => void;
  onPickModule: (id: LeftId) => void;
  showConfirm: boolean;
  selectedModule: BotModule | null | undefined;
  firstTime: boolean;
  onConfirmStart: () => void;
  onCloseConfirm: () => void;
  proxyPrompt: ProxyUpdatePrompt | null;
  onCloseProxyPrompt: () => void;
  onContinueWithoutProxyUpdate: () => void;
  onProxyUpdated: () => void;
  showManualStop: boolean;
  includeScreenshot: boolean;
  onIncludeScreenshotChange: (checked: boolean) => void;
  onConfirmManualStop: (note: string) => void;
  onCloseManualStop: () => void;
}

export function BotModals({
  queueIssue,
  onCloseQueueIssue,
  onPickModule,
  showConfirm,
  selectedModule,
  firstTime,
  onConfirmStart,
  onCloseConfirm,
  proxyPrompt,
  onCloseProxyPrompt,
  onContinueWithoutProxyUpdate,
  onProxyUpdated,
  showManualStop,
  includeScreenshot,
  onIncludeScreenshotChange,
  onConfirmManualStop,
  onCloseManualStop,
}: BotModalsProps) {
  return (
    <>
      {queueIssue && (
        <QueueGoalDialog
          issue={queueIssue}
          onClose={onCloseQueueIssue}
          onGo={(target) => {
            onCloseQueueIssue();
            if (target === "intlstud" || target === "intlstudbuy" || target === "intlstudtrain") {
              onPickModule("stud");
            } else {
              onPickModule(target);
            }
          }}
        />
      )}
      {showConfirm && selectedModule ? (
        <StartConfirmDialog
          firstTime={firstTime}
          onConfirm={onConfirmStart}
          onClose={onCloseConfirm}
        />
      ) : null}
      {proxyPrompt ? (
        <ProxyUpdateDialog
          {...proxyPrompt}
          allowContinue
          onClose={onCloseProxyPrompt}
          onContinue={onContinueWithoutProxyUpdate}
          onUpdated={onProxyUpdated}
        />
      ) : null}
      {showManualStop ? (
        <TextInputModal
          title="停止挂机并生成反馈包"
          intro="确认时记录当前状态并停止挂机，反馈包只保存在本机。请写下卡住的步骤和预期结果。"
          extra={
            <label className="mt-2 flex items-start gap-2 text-sm">
              <input
                type="checkbox"
                checked={includeScreenshot}
                onChange={(e) => onIncludeScreenshotChange(e.target.checked)}
              />
              附上最近的游戏窗口画面（最多 8 张，按包体积筛选，可能含账号信息）
            </label>
          }
          placeholder="例如：画面卡在选队界面不动…"
          confirmLabel="停止并生成反馈包"
          onConfirm={onConfirmManualStop}
          onClose={onCloseManualStop}
        />
      ) : null}
    </>
  );
}
