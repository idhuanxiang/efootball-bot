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
  studTab: "buy" | "train";
  onSwapTutorial: () => void;
}) {
  if (selected === "intl") return <MyLeagueRunSettings draft={draft} patch={patch} onSwapTutorial={onSwapTutorial} />;
  if (selected === "intlweekly") return <WeeklyRunSettings draft={draft} patch={patch} />;
  if (selected === "intlladder") return <LadderRunSettings draft={draft} patch={patch} />;
  if (selected === "stud") {
    return studTab === "buy"
      ? <StudBuySettings draft={draft} patch={patch} />
      : <StudTrainSettings draft={draft} patch={patch} />;
  }
  return null;
});
