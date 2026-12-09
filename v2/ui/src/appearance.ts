import { getConfig } from "./api";

/**
 * 液态玻璃（CSS 层，补缺口清单② + 液态玻璃核实结论）。
 *
 * 前端读 `Appearance.World` → `<html data-world="glass|fluent">`，再把
 * `GlassTint` 写进 `--glass-tint`（0–100，卡片渐变强度）：
 * - Glass 世界：卡片垂直渐变（各主题 `ThemePalette.cs` LiquidGlassTop/Mid/Low）
 *   + `backdrop-filter: blur(18px) saturate(1.4)` + 1px 高亮上描边（见 index.css）；
 * - Fluent 世界：扁平卡片（现有 `cardStyle()`，blur 14px saturate 1.25）。
 *
 * 绝对不做 HLSL 折射着色器——用户 2026-12-03 已叫停（「算了」）。
 * blur 取 18px：原版 LiquidGlass 卡片在深色底上的毛玻璃强度更接近 18px
 * 一档（14px 在小卡片上几乎看不出磨砂）；真机 A/B（14 vs 18）仍待用户
 * 实测确认，见遗留问题。
 */
export type AppearanceWorld = "Glass" | "Fluent";

export function applyAppearance(world: AppearanceWorld | string, tint: number) {
  const root = document.documentElement;
  root.dataset.world = world === "Fluent" ? "fluent" : "glass";
  root.style.setProperty(
    "--glass-tint",
    String(Math.max(0, Math.min(100, Math.round(tint)))),
  );
}

let startupAppearance: Promise<void> | undefined;

/** 启动时从配置读外观并应用（读不到时保持当前外观，不挡启动）。 */
export function applyAppearanceFromConfig(): Promise<void> {
  startupAppearance ??= getConfig()
    .then((cfg) => {
      applyAppearance(cfg.Appearance?.World ?? "Glass", cfg.Appearance?.GlassTint ?? 50);
    })
    .catch(() => {
      /* 配置读不到时保持当前外观，不挡启动 */
    });
  return startupAppearance;
}

/** 不让启动配置在弹窗开始预览后覆盖外观。 */
export async function getThemeDialogConfig() {
  await startupAppearance;
  return getConfig();
}
