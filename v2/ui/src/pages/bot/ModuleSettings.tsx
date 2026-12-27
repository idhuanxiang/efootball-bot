import { memo } from "react";
import type { AppConfig } from "../../api";
import {
  LadderRunSettings,
  MyLeagueRunSettings,
  StudBuySettings,
  StudTrainSettings,
  WeeklyRunSettings,
} from "../../components/ModuleForms";
import { SegmentedControl } from "../../components/ui";
import { inferStudTask } from "../../steamQueuePlan";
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
    const mode = inferStudTask(draft) ?? "intlstudtrain";
    const setMode = (next: "intlstudbuy" | "intlstudtrain" | "intlstud") => {
      patch((d) => {
        d.StudTraining = d.StudTraining ?? {};
        d.StudTraining.BuyEnabled = next === "intlstudbuy" || next === "intlstud";
        d.StudTraining.TrainEnabled = next === "intlstudtrain" || next === "intlstud";
      });
    };
    return (
      <div className="stud-workshop space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl px-3 py-2" style={{ background: "var(--side-left)" }}>
          <span className="text-xs font-medium" style={{ color: "var(--text-secondary)" }}>技巧工坊模式</span>
          <SegmentedControl
            value={mode}
            onChange={setMode}
            ariaLabel="技巧工坊模式"
            layoutId="stud-submode"
            options={[
              { value: "intlstudbuy", label: "只买胚子" },
              { value: "intlstudtrain", label: "只练技巧" },
              { value: "intlstud", label: "先买后训" },
            ]}
          />
        </div>
        {(mode === "intlstudbuy" || mode === "intlstud") && <StudBuySettings draft={draft} patch={patch} />}
        {(mode === "intlstudtrain" || mode === "intlstud") && <StudTrainSettings draft={draft} patch={patch} />}
      </div>
    );
  }
  return null;
});
