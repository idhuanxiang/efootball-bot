import type { AppConfig } from "../../api";
import { Dropdown } from "../../components/Dropdown";
import { Card, Muted, SectionTitle, SettingRow, Toggle } from "../../components/ui";
import { PreMatch } from "../../components/PreMatch";

export function BotPrematchView({
  config,
  configSaving,
  configMsg,
  saveDraft,
}: {
  config: AppConfig | null;
  configSaving: boolean;
  configMsg: string | null;
  saveDraft: (next: AppConfig, immediate?: boolean) => void;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <Card>
        <SectionTitle>赛前快捷设置</SectionTitle>
        <Muted>启动游戏，或打开官方设置工具调整窗口分辨率和按键。</Muted>
        <div className="mt-3">
          <PreMatch />
        </div>
      </Card>
      <Card>
        <SectionTitle>挂机画面设置</SectionTitle>
        <Muted>挂机时自动调整运行中的游戏窗口，不修改 settings.dat（不影响键位、手柄与音频）；下次开始挂机生效。</Muted>
        <div className="mt-3 flex flex-col divide-y" style={{ borderColor: "var(--border)" }}>
          <SettingRow
            title="挂机时自动切换窗口模式"
            desc="启动时核实画面稳定后调整到所选分辨率。比赛中接手也会检测，加载或画面不完整时等待。独占全屏保留原画面。"
          >
            <Toggle
              label="挂机时自动切换窗口模式"
              checked={config?.AutoWindowMode ?? true}
              disabled={!config || configSaving}
              onChange={(v) => {
                if (!config) return;
                const next = { ...structuredClone(config), AutoWindowMode: v };
                saveDraft(next, true);
              }}
            />
          </SettingRow>
          <SettingRow
            title="挂机分辨率"
            desc="支持游戏原生提供的四档 16:9 窗口分辨率。"
          >
            <Dropdown
              value={config?.BotWindowResolution ?? "1280x720"}
              ariaLabel="挂机分辨率"
              disabled={!config || configSaving || (config.AutoWindowMode ?? true) === false}
              onChange={(v) => {
                if (!config) return;
                const next = { ...structuredClone(config), BotWindowResolution: v };
                saveDraft(next, true);
              }}
              className="rounded-lg px-2 py-1.5 text-sm"
              options={[
                { value: "1280x720", label: "1280 × 720（推荐）" },
                { value: "1600x900", label: "1600 × 900" },
                { value: "1920x1080", label: "1920 × 1080" },
                { value: "2240x1260", label: "2240 × 1260" },
              ]}
            />
          </SettingRow>
          <SettingRow
            title="停止挂机后恢复原始窗口"
            desc="停止挂机或关闭软件后自动还原窗口大小、位置与样式；异常退出时下次启动也会自动恢复。"
          >
            <Toggle
              label="停止挂机后恢复原始窗口"
              checked={config?.RestoreWindowOnStop ?? true}
              disabled={!config || configSaving || (config.AutoWindowMode ?? true) === false}
              onChange={(v) => {
                if (!config) return;
                const next = { ...structuredClone(config), RestoreWindowOnStop: v };
                saveDraft(next, true);
              }}
            />
          </SettingRow>
        </div>
        {configMsg ? <div className="mt-2"><Muted>{configMsg}</Muted></div> : null}
      </Card>
    </div>
  );
}
