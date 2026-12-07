using EfootballBot.Core.UI;
using Xunit;

namespace EfootballBot.Tests;

public class ThemePaletteTests
{
    [Fact]
    public void ThemeOrderAndWorldsMatchExpectedDefaults()
    {
        Assert.Equal(
            [ThemeManager.Obsidian, ThemeManager.Silver, ThemeManager.Violet, ThemeManager.Emerald, ThemeManager.Crimson, ThemeManager.Sky],
            ThemeManager.All);
        Assert.Equal([ThemeManager.WorldGlass, ThemeManager.WorldFluent], ThemeManager.Worlds);
        Assert.True(ThemeManager.IsGlassWorld(null));
        Assert.True(ThemeManager.IsGlassWorld(""));
        Assert.Equal(ThemeManager.WorldGlass, ThemeManager.NormalizeWorld(null));
        Assert.Equal(ThemeManager.Obsidian, ThemeManager.NormalizeTheme("Dark"));
        Assert.Equal(ThemeManager.Obsidian, ThemeManager.NormalizeTheme("Light"));
        Assert.Equal(ThemeManager.Obsidian, ThemeManager.NormalizeTheme("DeepBlue"));
        Assert.Equal(ThemeManager.Obsidian, ThemeManager.NormalizeTheme("Amber"));
        Assert.Equal(ThemeManager.Obsidian, ThemeManager.NormalizeTheme(null));
        foreach (var theme in ThemeManager.All)
            Assert.Equal(4, ThemeManager.DisplayName(theme).Length);
        Assert.Equal("玄夜幻紫", ThemeManager.DisplayName(ThemeManager.Violet));
    }

    [Fact]
    public void AllPalettesHaveIdenticalTokenKeys()
    {
        var problems = ThemePalette.Validate();
        Assert.Empty(problems);
    }

    [Fact]
    public void SemanticTokensExistAndZeroBlueOrPurpleResidualInAllCombinations()
    {
        var required = new[] { "TextOnDanger", "ToggleThumbOn", "DialogBg", "LogTime", "LogTag", "TextOnAccent" };
        var bannedBlueColors = new[] { "#FF2563EB", "#FF3B82F6", "#FF60A5FA", "#FF0A84FF", "#FF60CDFF" };
        var bannedPurpleColors = new[] { "#FF9333EA", "#FFA855F7", "#FFC084FC", "#FF7E22CE", "#FFD8B4FE" };

        foreach (var world in ThemeManager.Worlds)
        {
            foreach (var theme in ThemeManager.All)
            {
                var dict = ThemePalette.For(theme, world);
                foreach (var key in required)
                    Assert.True(dict.ContainsKey(key), $"{world}/{theme} missing token {key}");

                Assert.NotEqual(dict["ToggleOff"], dict["ToggleOn"]);
                foreach (var banned in bannedBlueColors)
                    Assert.DoesNotContain(banned, dict.Values);
                if (theme != ThemeManager.Violet)
                {
                    foreach (var banned in bannedPurpleColors)
                        Assert.DoesNotContain(banned, dict.Values);
                }
            }
        }
    }

    [Fact]
    public void EachThemeHasDistinctTintedGlassBackground()
    {
        var windowBgs = ThemeManager.All.Select(t => ThemePalette.For(t, ThemeManager.WorldGlass)["WindowBg"]).ToList();
        var sideBgs = ThemeManager.All.Select(t => ThemePalette.For(t, ThemeManager.WorldGlass)["SideLeftBg"]).ToList();

        Assert.Equal(6, windowBgs.Distinct().Count());
        Assert.Equal(6, sideBgs.Distinct().Count());
        Assert.Equal("#FF090A0C", windowBgs[0]);
    }

    [Fact]
    public void HighContrastTextOnAccentMatchesThemeLuminance()
    {
        foreach (var world in ThemeManager.Worlds)
        foreach (var theme in ThemeManager.All)
        {
            var colors = ThemePalette.For(theme, world);
            double light = Luminance(colors["Accent"]);
            double dark = Luminance(colors["TextOnAccent"]);
            Assert.True((light + 0.05) / (dark + 0.05) >= 4.5, $"{world}/{theme}");
        }

        static double Luminance(string hex)
        {
            double Channel(int offset)
            {
                double srgb = Convert.ToInt32(hex.Substring(offset, 2), 16) / 255.0;
                return srgb <= 0.04045 ? srgb / 12.92 : Math.Pow((srgb + 0.055) / 1.055, 2.4);
            }
            return 0.2126 * Channel(3) + 0.7152 * Channel(5) + 0.0722 * Channel(7);
        }
    }

    [Theory]
    [InlineData(ThemeManager.Obsidian, "#FF090A0C", "#FFEDF0F5")]
    [InlineData(ThemeManager.Silver, "#FF0B0E14", "#FFBBCBE4")]
    [InlineData(ThemeManager.Violet, "#FF0B0812", "#FFB894FF")]
    [InlineData(ThemeManager.Emerald, "#FF070F0D", "#FF58E0AD")]
    [InlineData(ThemeManager.Crimson, "#FF10090E", "#FFF184AB")]
    [InlineData(ThemeManager.Sky, "#FF080C14", "#FF65ADFF")]
    public void WindowsAndAccentsMatchV2(string theme, string background, string accent)
    {
        foreach (var world in ThemeManager.Worlds)
        {
            var palette = ThemePalette.For(theme, world);
            Assert.Equal(background, palette["WindowBg"]);
            Assert.Equal(accent, palette["Accent"]);
        }
    }

    [Theory]
    [InlineData(-1, 61)]
    [InlineData(0, 61)]
    [InlineData(50, 95)]
    [InlineData(100, 128)]
    [InlineData(101, 128)]
    public void LiquidGlassShellUsesSharedTintRangeWithoutChangingMica(int slider, int expected)
    {
        Assert.Equal(expected, (int)ThemePalette.ShellOpacity(slider, ThemeManager.WorldGlass));
        Assert.Equal(0xF2, (int)ThemePalette.ShellOpacity(slider, ThemeManager.WorldFluent));
    }

    [Fact]
    public void PrimaryButtonIsTranslucentAndReadableAcrossAllThemes()
    {
        foreach (var world in ThemeManager.Worlds)
        {
            foreach (var theme in ThemeManager.All)
            {
                var dict = ThemePalette.For(theme, world);
                foreach (var key in new[] { "PrimaryBtnFrom", "PrimaryBtnMid", "PrimaryBtnTo" })
                {
                    var hex = dict[key];
                    Assert.False(hex.StartsWith("#FF", StringComparison.OrdinalIgnoreCase), $"{world}/{theme}/{key} should be translucent, got {hex}");
                    Assert.False(hex.StartsWith("#00", StringComparison.OrdinalIgnoreCase), $"{world}/{theme}/{key} should not be invisible, got {hex}");
                }
                Assert.Equal("#FFFFFFFF", dict["TextOnPrimary"]);
                Assert.NotEqual("#3DFFFFFF", dict["GlassFillTop"]);
            }
        }
    }
}
