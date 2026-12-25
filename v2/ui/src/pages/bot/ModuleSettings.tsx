import { memo } from "react";
import type { AppConfig } from "../../api";
import {
  LadderRunSettings,
  MyLeagueRunSettings,
  StudBuySettings,
  StudTrainSettings,
  WeeklyRunSettings,
} from "../../components/ModuleForms";
import type { LeftId } from "./helpers";

export const ModuleSettings = memo(function ModuleSettings({
  selected, draft, patch, studTab, onSwapTutorial,
}: {
  selected: LeftId;
  draft: AppConfig;
  patch: (update: (draft: AppConfig) => void) => void;
  studTab: "buy" | "train" | "both";
  onSwapTutorial: () => void;
}) {
  if (selected === "intl") return <MyLeagueRunSettings draft={draft} patch={patch} onSwapTutorial={onSwapTutorial} />;
  if (selected === "intlweekly") return <WeeklyRunSettings draft={draft} patch={patch} />;
  if (selected === "intlladder") return <LadderRunSettings draft={draft} patch={patch} />;
  if (selected === "stud") {
    if (studTab === "buy") return <StudBuySettings draft={draft} patch={patch} />;
    if (studTab === "train") return <StudTrainSettings draft={draft} patch={patch} />;
    return (
      <div className="space-y-3 pt-1">
        <div className="space-y-1.5">
          <div className="flex items-center gap-2 text-xs font-semibold" style={{ color: "var(--accent)" }}>
            <span className="rounded-full px-2 py-0.5" style={{ border: "1px solid var(--accent)", background: "var(--surface-subtle)" }}>
              步骤 1 · 购买种马
            </span>
          </div>
          <StudBuySettings draft={draft} patch={patch} />
        </div>
        <div className="space-y-1.5 border-t pt-3" style={{ borderColor: "var(--border)" }}>
          <div className="flex items-center gap-2 text-xs font-semibold" style={{ color: "var(--accent)" }}>
            <span className="rounded-full px-2 py-0.5" style={{ border: "1px solid var(--accent)", background: "var(--surface-subtle)" }}>
              步骤 2 · 技巧培训
            </span>
          </div>
          <StudTrainSettings draft={draft} patch={patch} />
        </div>
      </div>
    );
  }
  return null;
});
