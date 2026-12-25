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
  selected, draft, patch, onSwapTutorial,
}: {
  selected: LeftId;
  draft: AppConfig;
  patch: (update: (draft: AppConfig) => void) => void;
  onSwapTutorial: () => void;
}) {
  if (selected === "intl") return <MyLeagueRunSettings draft={draft} patch={patch} onSwapTutorial={onSwapTutorial} />;
  if (selected === "intlweekly") return <WeeklyRunSettings draft={draft} patch={patch} />;
  if (selected === "intlladder") return <LadderRunSettings draft={draft} patch={patch} />;
  if (selected === "stud") {
    return (
      <div className="stud-workshop">
        <StudBuySettings draft={draft} patch={patch} />
        <StudTrainSettings draft={draft} patch={patch} />
      </div>
    );
  }
  return null;
});
