namespace EfootballBot.Core.UI;

/// <summary>
/// 6 套主题 × 2 种外观世界（Liquid Glass 毛玻璃 / Windows 11 云母）调色板数据：
/// 六套主题共用近黑背景、清亮点缀；每个主题保留独立色相。
/// 1. Obsidian（黑曜极夜 · 默认，珍珠白点缀）
/// 2. Silver（霜银流光 · 冷调银灰毛玻璃，极简工业质感）
/// 3. Violet（玄夜幻紫 · 幽邃暗紫毛玻璃，幻紫霓虹点缀）
/// 4. Emerald（翡翠绿茵 · 深翡翠绿茵毛玻璃，战术仪表盘）
/// 5. Crimson（绯焰流火 · 暗酒红绯焰毛玻璃，电竞锋芒）
/// 6. Sky（天蓝晴空 · 深海军蓝毛玻璃，天蓝霓虹点缀）
/// </summary>
public static class ThemePalette
{
    private static readonly Dictionary<string, string> ObsidianPalette = BuildDarkPalette(
        windowBg: "#FF090A0C",
        contentBg: "#F2090A0C",
        dialogBg: "#F5161A20",
        glassBg: "#D9111319",
        comboPopupBg: "#F0161A20",
        chromeGlass: "#A8090A0C",
        accent: "#FFEDF0F5",
        accentHover: "#FFFFFFFF",
        accentGlow: "#FFD4DBE6",
        accentLight: "#26EDF0F5",
        accentBorder: "#55FFFFFF",
        accentSoft: "#1DEDF0F5",
        accentBorderStrong: "#88D4DBE6",
        textOnAccent: "#FF090A0C",
        logTag: "#FFD4DBE6",
        brandFrom: "#FFFFFFFF",
        brandTo: "#FF242A33",
        bannerFrom: "#FF242A33",
        bannerTo: "#FF111319",
        heroGlowFrom: "#24EDF0F5",
        heroGlowFade: "#00EDF0F5",
        heroTitleMid: "#FFFFFFFF",
        heroTitleTo: "#FFD4DBE6",
        toggleOn: "#FF30D158",
        toggleThumbOn: "#FFFFFFFF",
        primaryBtnFrom: "#57FFFFFF",
        primaryBtnMid: "#42EDF0F5",
        primaryBtnTo: "#33242A33",
        primaryBtnStroke: "#84D4DBE6",
        sideLeftBg: "#BC161A20",
        sideRightBg: "#B6111319",
        cardBg: "#20EDF0F5",
        cardBorder: "#2FD4DBE6",
        glassFillTop: "#1ED4DBE6",
        glassFillMid: "#13EDF0F5",
        glassFillBottom: "#0B090A0C",
        liquidTop: "#22FFFFFF",
        liquidMid: "#12EDF0F5",
        liquidLow: "#0A090A0C",
        liquidEdge: "#70D4DBE6",
        liquidEdgeLow: "#23EDF0F5",
        liquidEdgeHover: "#A4FFFFFF",
        textMuted: "#FFB4BDCB");

    private static readonly Dictionary<string, string> SilverPalette = BuildDarkPalette(
        windowBg: "#FF0B0E14",
        contentBg: "#F20B0E14",
        dialogBg: "#F5141C28",
        glassBg: "#D9121821",
        comboPopupBg: "#F0141C28",
        chromeGlass: "#A80B0E14",
        accent: "#FFBBCBE4",
        accentHover: "#FFD9E5F8",
        accentGlow: "#FFD6E3F8",
        accentLight: "#26BBCBE4",
        accentBorder: "#55D9E5F8",
        accentSoft: "#1DBBCBE4",
        accentBorderStrong: "#88D6E3F8",
        textOnAccent: "#FF0B0E14",
        logTag: "#FFD6E3F8",
        brandFrom: "#FFD9E5F8",
        brandTo: "#FF28374B",
        bannerFrom: "#FF28374B",
        bannerTo: "#FF121821",
        heroGlowFrom: "#24BBCBE4",
        heroGlowFade: "#00BBCBE4",
        heroTitleMid: "#FFD9E5F8",
        heroTitleTo: "#FFD6E3F8",
        toggleOn: "#FFBBCBE4",
        toggleThumbOn: "#FF0B0E14",
        primaryBtnFrom: "#57D9E5F8",
        primaryBtnMid: "#42BBCBE4",
        primaryBtnTo: "#3328374B",
        primaryBtnStroke: "#84D6E3F8",
        cardBorder: "#2FD6E3F8",
        glassFillTop: "#1ED6E3F8",
        glassFillMid: "#13BBCBE4",
        glassFillBottom: "#0B0B0E14",
        sideLeftBg: "#BC141C28",
        sideRightBg: "#B6121821",
        cardBg: "#20BBCBE4",
        liquidTop: "#22D9E5F8",
        liquidMid: "#12BBCBE4",
        liquidLow: "#0A0B0E14",
        liquidEdge: "#70D6E3F8",
        liquidEdgeLow: "#23BBCBE4",
        liquidEdgeHover: "#A4D9E5F8",
        textMuted: "#FFADBCD1");

    private static readonly Dictionary<string, string> VioletPalette = BuildDarkPalette(
        windowBg: "#FF0B0812",
        contentBg: "#F20B0812",
        dialogBg: "#F51B1429",
        glassBg: "#D9170F22",
        comboPopupBg: "#F01B1429",
        chromeGlass: "#A80B0812",
        accent: "#FFB894FF",
        accentHover: "#FFCFB7FF",
        accentGlow: "#FFDEC9FF",
        accentLight: "#26B894FF",
        accentBorder: "#55CFB7FF",
        accentSoft: "#1DB894FF",
        accentBorderStrong: "#88DEC9FF",
        textOnAccent: "#FF0B0812",
        logTag: "#FFDEC9FF",
        brandFrom: "#FFCFB7FF",
        brandTo: "#FF392557",
        bannerFrom: "#FF392557",
        bannerTo: "#FF170F22",
        heroGlowFrom: "#24B894FF",
        heroGlowFade: "#00B894FF",
        heroTitleMid: "#FFCFB7FF",
        heroTitleTo: "#FFDEC9FF",
        toggleOn: "#FFB894FF",
        toggleThumbOn: "#FF0B0812",
        primaryBtnFrom: "#57CFB7FF",
        primaryBtnMid: "#42B894FF",
        primaryBtnTo: "#33392557",
        primaryBtnStroke: "#84DEC9FF",
        cardBorder: "#2FDEC9FF",
        glassFillTop: "#1EDEC9FF",
        glassFillMid: "#13B894FF",
        glassFillBottom: "#0B0B0812",
        sideLeftBg: "#BC1B1429",
        sideRightBg: "#B6170F22",
        cardBg: "#20B894FF",
        liquidTop: "#22CFB7FF",
        liquidMid: "#12B894FF",
        liquidLow: "#0A0B0812",
        liquidEdge: "#70DEC9FF",
        liquidEdgeLow: "#23B894FF",
        liquidEdgeHover: "#A4CFB7FF",
        textMuted: "#FFBAADCA");

    private static readonly Dictionary<string, string> EmeraldPalette = BuildDarkPalette(
        windowBg: "#FF070F0D",
        contentBg: "#F2070F0D",
        dialogBg: "#F510231D",
        glassBg: "#D90C1D17",
        comboPopupBg: "#F010231D",
        chromeGlass: "#A8070F0D",
        accent: "#FF58E0AD",
        accentHover: "#FF8CEEC9",
        accentGlow: "#FFADF3D9",
        accentLight: "#2658E0AD",
        accentBorder: "#558CEEC9",
        accentSoft: "#1D58E0AD",
        accentBorderStrong: "#88ADF3D9",
        textOnAccent: "#FF070F0D",
        logTag: "#FFADF3D9",
        brandFrom: "#FF8CEEC9",
        brandTo: "#FF1C3E33",
        bannerFrom: "#FF1C3E33",
        bannerTo: "#FF0C1D17",
        heroGlowFrom: "#2458E0AD",
        heroGlowFade: "#0058E0AD",
        heroTitleMid: "#FF8CEEC9",
        heroTitleTo: "#FFADF3D9",
        toggleOn: "#FF58E0AD",
        toggleThumbOn: "#FF070F0D",
        primaryBtnFrom: "#578CEEC9",
        primaryBtnMid: "#4258E0AD",
        primaryBtnTo: "#331C3E33",
        primaryBtnStroke: "#84ADF3D9",
        cardBorder: "#2FADF3D9",
        glassFillTop: "#1EADF3D9",
        glassFillMid: "#1358E0AD",
        glassFillBottom: "#0B070F0D",
        sideLeftBg: "#BC10231D",
        sideRightBg: "#B60C1D17",
        cardBg: "#2058E0AD",
        liquidTop: "#228CEEC9",
        liquidMid: "#1258E0AD",
        liquidLow: "#0A070F0D",
        liquidEdge: "#70ADF3D9",
        liquidEdgeLow: "#2358E0AD",
        liquidEdgeHover: "#A48CEEC9",
        textMuted: "#FFA4C2B6");

    private static readonly Dictionary<string, string> CrimsonPalette = BuildDarkPalette(
        windowBg: "#FF10090E",
        contentBg: "#F210090E",
        dialogBg: "#F5261720",
        glassBg: "#D91E1219",
        comboPopupBg: "#F0261720",
        chromeGlass: "#A810090E",
        accent: "#FFF184AB",
        accentHover: "#FFFFA9C6",
        accentGlow: "#FFFFD0DF",
        accentLight: "#26F184AB",
        accentBorder: "#55FFA9C6",
        accentSoft: "#1DF184AB",
        accentBorderStrong: "#88FFD0DF",
        textOnAccent: "#FF10090E",
        logTag: "#FFFFD0DF",
        brandFrom: "#FFFFA9C6",
        brandTo: "#FF4A2938",
        bannerFrom: "#FF4A2938",
        bannerTo: "#FF1E1219",
        heroGlowFrom: "#24F184AB",
        heroGlowFade: "#00F184AB",
        heroTitleMid: "#FFFFA9C6",
        heroTitleTo: "#FFFFD0DF",
        toggleOn: "#FFF184AB",
        toggleThumbOn: "#FF10090E",
        primaryBtnFrom: "#57FFA9C6",
        primaryBtnMid: "#42F184AB",
        primaryBtnTo: "#334A2938",
        primaryBtnStroke: "#84FFD0DF",
        danger: "#FFFF5C3A",
        dangerHover: "#FFFF7A5C",
        dangerText: "#FFFF8A70",
        dangerBorder: "#66FF5C3A",
        dangerSoft: "#26FF5C3A",
        cardBorder: "#2FFFD0DF",
        glassFillTop: "#1EFFD0DF",
        glassFillMid: "#13F184AB",
        glassFillBottom: "#0B10090E",
        sideLeftBg: "#BC261720",
        sideRightBg: "#B61E1219",
        cardBg: "#20F184AB",
        liquidTop: "#22FFA9C6",
        liquidMid: "#12F184AB",
        liquidLow: "#0A10090E",
        liquidEdge: "#70FFD0DF",
        liquidEdgeLow: "#23F184AB",
        liquidEdgeHover: "#A4FFA9C6",
        textMuted: "#FFC7AAB7");

    private static readonly Dictionary<string, string> SkyPalette = BuildDarkPalette(
        windowBg: "#FF080C14",
        contentBg: "#F2080C14",
        dialogBg: "#F5122034",
        glassBg: "#D9101A29",
        comboPopupBg: "#F0122034",
        chromeGlass: "#A8080C14",
        accent: "#FF65ADFF",
        accentHover: "#FF91C8FF",
        accentGlow: "#FFBBDFFF",
        accentLight: "#2665ADFF",
        accentBorder: "#5591C8FF",
        accentSoft: "#1D65ADFF",
        accentBorderStrong: "#88BBDFFF",
        textOnAccent: "#FF080C14",
        logTag: "#FFBBDFFF",
        brandFrom: "#FF91C8FF",
        brandTo: "#FF213B5A",
        bannerFrom: "#FF213B5A",
        bannerTo: "#FF101A29",
        heroGlowFrom: "#2465ADFF",
        heroGlowFade: "#0065ADFF",
        heroTitleMid: "#FF91C8FF",
        heroTitleTo: "#FFBBDFFF",
        toggleOn: "#FF65ADFF",
        toggleThumbOn: "#FF080C14",
        primaryBtnFrom: "#5791C8FF",
        primaryBtnMid: "#4265ADFF",
        primaryBtnTo: "#33213B5A",
        primaryBtnStroke: "#84BBDFFF",
        cardBorder: "#2FBBDFFF",
        glassFillTop: "#1EBBDFFF",
        glassFillMid: "#1365ADFF",
        glassFillBottom: "#0B080C14",
        sideLeftBg: "#BC122034",
        sideRightBg: "#B6101A29",
        cardBg: "#2065ADFF",
        liquidTop: "#2291C8FF",
        liquidMid: "#1265ADFF",
        liquidLow: "#0A080C14",
        liquidEdge: "#70BBDFFF",
        liquidEdgeLow: "#2365ADFF",
        liquidEdgeHover: "#A491C8FF",
        textMuted: "#FFACBCD0");

    /// <summary>按 (主题名, 外观世界) 取调色板；默认回落到黑曜极夜 / Liquid Glass。</summary>
    public static IReadOnlyDictionary<string, string> For(string? themeName, string? world = null)
    {
        var baseDict = ThemeManager.NormalizeTheme(themeName) switch
        {
            ThemeManager.Silver => SilverPalette,
            ThemeManager.Violet => VioletPalette,
            ThemeManager.Emerald => EmeraldPalette,
            ThemeManager.Crimson => CrimsonPalette,
            ThemeManager.Sky => SkyPalette,
            _ => ObsidianPalette,
        };
        var colors = new Dictionary<string, string>(baseDict, StringComparer.Ordinal);
        if (!ThemeManager.IsGlassWorld(world))
        {
            // Fluent（Win11 云母）外观世界：扁平卡片、透明顶栏、主题色分类边框（主按钮保持通透玻璃渐变与高亮描边）
            colors["SelectBorder"] = "#00000000";
            colors["SubTabSelFill"] = colors["Surface2"];
            colors["SubTabSelStroke"] = colors["AccentBorder"];
            colors["GlassFillTop"] = colors["CardBg"];
            colors["GlassFillMid"] = colors["CardBg"];
            colors["GlassFillBottom"] = colors["CardBg"];
            // 云母世界不用液态玻璃：渐变退化为单色、描边回落到普通卡片描边
            colors["LiquidGlassTop"] = colors["CardBg"];
            colors["LiquidGlassMid"] = colors["CardBg"];
            colors["LiquidGlassLow"] = colors["CardBg"];
            colors["LiquidGlassEdge"] = colors["CardBorder"];
            colors["LiquidGlassEdgeFade"] = colors["CardBorder"];
            colors["LiquidGlassEdgeLow"] = colors["CardBorder"];
            colors["LiquidGlassEdgeHover"] = colors["HairlineStrong"];
            colors["TopBarBg"] = "#00000000";
            colors["ChromeGlass"] = "#00000000";
        }
        return colors;
    }

    /// <summary>Liquid Glass 外壳 24%–50% 不透明，默认 37%；云母维持原有浓度。</summary>
    public static byte ShellOpacity(int tint, string? world) =>
        ThemeManager.IsGlassWorld(world)
            ? (byte)(61 + (Math.Clamp(tint, 0, 100) * 67 + 50) / 100)
            : (byte)0xF2;

    /// <summary>自检：2 世界 × 6 主题共 12 组调色板的 Token 键集必须完全一致。返回空数组表示完整。</summary>
    public static string[] Validate()
    {
        var reference = For(ThemeManager.Obsidian, ThemeManager.WorldGlass);
        var problems = new List<string>();
        foreach (var world in ThemeManager.Worlds)
        {
            foreach (var theme in ThemeManager.All)
            {
                var other = For(theme, world);
                string label = $"{ThemeManager.WorldDisplayName(world)}/{ThemeManager.DisplayName(theme)}";
                problems.AddRange(reference.Keys.Except(other.Keys).Select(k => $"{label} 缺 {k}"));
                problems.AddRange(other.Keys.Except(reference.Keys).Select(k => $"{label} 多 {k}"));
            }
        }
        return [.. problems];
    }

    private static Dictionary<string, string> BuildDarkPalette(
        string windowBg,
        string contentBg,
        string dialogBg,
        string glassBg,
        string comboPopupBg,
        string chromeGlass,
        string accent,
        string accentHover,
        string accentGlow,
        string accentLight,
        string accentBorder,
        string accentSoft,
        string accentBorderStrong,
        string textOnAccent,
        string logTag,
        string brandFrom,
        string brandTo,
        string bannerFrom,
        string bannerTo,
        string heroGlowFrom,
        string heroGlowFade,
        string heroTitleMid,
        string heroTitleTo,
        string toggleOn,
        string toggleThumbOn,
        string textMuted,
        string? primaryBtnFrom = null,
        string? primaryBtnMid = null,
        string? primaryBtnTo = null,
        string? primaryBtnStroke = null,
        string textOnPrimary = "#FFFFFFFF",
        string danger = "#FFEF4444",
        string dangerHover = "#FFF87171",
        string dangerText = "#FFFCA5A5",
        string dangerBorder = "#66EF4444",
        string dangerSoft = "#26EF4444",
        string cardBorder = "#20FFFFFF",
        string glassFillTop = "#14FFFFFF",
        string glassFillMid = "#0DFFFFFF",
        string glassFillBottom = "#09FFFFFF",
        string sideLeftBg = "#59000000",
        string sideRightBg = "#42000000",
        string cardBg = "#12FFFFFF",
        // 液态玻璃（Liquid Glass）：镜面高光 → 薄雾 → 底部微反光；描边左上有反光、右下有弱边光
        string liquidTop = "#3AFFFFFF",
        string liquidMid = "#1EFFFFFF",
        string liquidLow = "#0AFFFFFF",
        string liquidEdge = "#B4FFFFFF",
        string liquidEdgeFade = "#0AFFFFFF",
        string liquidEdgeLow = "#3AFFFFFF",
        string liquidEdgeHover = "#D9FFFFFF")
    {
        return new Dictionary<string, string>(StringComparer.Ordinal)
        {
            ["WindowBg"] = windowBg,
            ["ContentBg"] = contentBg,
            ["CardBg"] = cardBg,
            ["ComboBg"] = "#2A242428",
            ["ComboPopupBg"] = comboPopupBg,
            ["CardBorder"] = cardBorder,
            ["SideLeftBg"] = sideLeftBg,
            ["SideRightBg"] = sideRightBg,
            ["Surface2"] = "#1CFFFFFF",
            ["InsetBg"] = "#0A000000",
            ["TrackBg"] = "#4D000000",
            ["GlassBg"] = glassBg,
            ["GlassStroke"] = "#24FFFFFF",
            ["DialogBg"] = dialogBg,
            ["ControlFill"] = "#18FFFFFF",
            ["ControlStroke"] = "#2EFFFFFF",
            ["ChipFill"] = "#3D000000",
            ["ChipStroke"] = "#3DFFFFFF",
            ["ChromeGlass"] = chromeGlass,
            ["TopBarBg"] = chromeGlass,

            ["TextPrimary"] = "#FFFFFFFF",
            ["TextSecondary"] = "#FFE2E8F0",
            ["TextMuted"] = textMuted,
            ["NavLabelFg"] = textMuted,
            ["NavDescFg"] = "#FFB8B8BF",
            ["SegTabFg"] = "#FFE5E5EA",
            ["SegTabHover"] = "#1AFFFFFF",
            ["SegTabHoverFg"] = "#FFFFFFFF",
            ["LogInfo"] = "#FFE5E5EA",
            ["LogTime"] = "#FF7E8694",
            ["LogTag"] = logTag,

            ["SelectFill"] = "#26FFFFFF",
            ["SelectFillStrong"] = "#36FFFFFF",
            ["SelectBorder"] = "#38FFFFFF",
            ["SelectFg"] = "#FFFFFFFF",
            ["SelectBar"] = accent,
            ["SubTabSelFill"] = "#5C42424A",
            ["SubTabSelStroke"] = "#4DFFFFFF",

            ["Accent"] = accent,
            ["AccentHover"] = accentHover,
            ["AccentGlow"] = accentGlow,
            ["AccentLight"] = accentLight,
            ["AccentBorder"] = accentBorder,
            ["AccentSoft"] = accentSoft,
            ["AccentBorderStrong"] = accentBorderStrong,
            ["TextOnAccent"] = textOnAccent,

            ["PrimaryBtnFrom"] = primaryBtnFrom ?? accent,
            ["PrimaryBtnMid"] = primaryBtnMid ?? accent,
            ["PrimaryBtnTo"] = primaryBtnTo ?? brandTo,
            ["TextOnPrimary"] = textOnPrimary,
            ["PrimaryBtnStroke"] = primaryBtnStroke ?? "#78FFFFFF",
            ["BtnFlash"] = "#FFFFFFFF",

            ["GlassFillTop"] = glassFillTop,
            ["GlassFillMid"] = glassFillMid,
            ["GlassFillBottom"] = glassFillBottom,

            ["LiquidGlassTop"] = liquidTop,
            ["LiquidGlassMid"] = liquidMid,
            ["LiquidGlassLow"] = liquidLow,
            ["LiquidGlassEdge"] = liquidEdge,
            ["LiquidGlassEdgeFade"] = liquidEdgeFade,
            ["LiquidGlassEdgeLow"] = liquidEdgeLow,
            ["LiquidGlassEdgeHover"] = liquidEdgeHover,

            ["Danger"] = danger,
            ["DangerHover"] = dangerHover,
            ["DangerText"] = dangerText,
            ["DangerBorder"] = dangerBorder,
            ["DangerSoft"] = dangerSoft,
            ["TextOnDanger"] = "#FFFFFFFF",
            ["Warning"] = "#FFF59E0B",
            ["Success"] = "#FF10B981",
            ["Info"] = accentGlow,
            ["Amber"] = "#FFF59E0B",
            ["Orange"] = "#FFFB923C",
            ["Teal"] = "#FF2DD4BF",

            ["InputBg"] = "#1FFFFFFF",
            ["InputBorder"] = "#33FFFFFF",
            ["HoverOverlay"] = "#1AFFFFFF",
            ["ScrollThumb"] = "#66FFFFFF",
            ["ToggleOff"] = "#38FFFFFF",
            ["ToggleOn"] = toggleOn,
            ["ToggleThumbOn"] = toggleThumbOn,
            ["ModuleDot"] = "#FF8E8E93",
            ["EnvDotIdle"] = "#FF8E8E93",

            ["Divider"] = "#29FFFFFF",
            ["HairlineStrong"] = "#3DFFFFFF",
            ["Scrim"] = "#F0000000",
            ["ScrimSoft"] = "#CC000000",
            ["PreviewBg"] = "#FF000000",
            ["NavSectionBg"] = "#33FFFFFF",
            ["NavSectionBorder"] = "#1FFFFFFF",
            ["TabTrackBg"] = "#4D000000",
            ["IntlTabBg"] = "#4D000000",
            ["IntlTabBorder"] = "#1FFFFFFF",

            ["BrandFrom"] = brandFrom,
            ["BrandTo"] = brandTo,
            ["BannerFrom"] = bannerFrom,
            ["BannerTo"] = bannerTo,
            ["TextOnBanner"] = "#FFFFFFFF",
            ["HeroGlowFrom"] = heroGlowFrom,
            ["HeroGlowFade"] = heroGlowFade,
            ["HeroTitleFrom"] = "#FFFFFFFF",
            ["HeroTitleMid"] = heroTitleMid,
            ["HeroTitleTo"] = heroTitleTo,

            ["TooltipBg"] = "#F2242428",
            ["TooltipBorder"] = "#33FFFFFF",
            ["TooltipFg"] = "#FFFFFFFF",
        };
    }
}
